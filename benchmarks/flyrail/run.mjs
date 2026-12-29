import assert from 'node:assert/strict'
import { spawn, execFileSync } from 'node:child_process'
import { once } from 'node:events'
import { readFile, stat, writeFile } from 'node:fs/promises'
import { arch, cpus, platform, release } from 'node:os'
import { join } from 'node:path'
import { text } from 'node:stream/consumers'
import { setTimeout as delay } from 'node:timers/promises'
import { parseArgs } from 'node:util'
import { chromium } from 'playwright'
import { assetMeasurements } from './assets.mjs'

const { values } = parseArgs({ options: {
  samples: { type: 'string', default: '5' },
  idle: { type: 'boolean' },
  json: { type: 'string' },
} })
const samples = Number(values.samples)
assert.ok(Number.isSafeInteger(samples) && samples > 0, '--samples must be a positive integer')
const pages = ['disclosure', 'catalog', 'counter', 'board', 'roster']
const timings = {}
const binary = platform() === 'win32' ? 'proscenium.dll' : 'proscenium'
const library = join(import.meta.dirname, '../../lib/proscenium/ext', binary)
const buildInfo = JSON.parse(execFileSync('go', ['version', '-m', '-json', library]))
const engine = buildInfo.Deps.find(dep => dep.Path === 'github.com/joelmoss/esbuild-internal')
const environment = {
  os: `${platform()} ${release()} ${arch()}`, cpu: cpus()[0].model, cores: cpus().length,
  node: process.version, samples, gomaxprocs: process.env.GOMAXPROCS ?? 'auto',
  go: buildInfo.GoVersion, esbuild: engine.Version, libraryBytes: (await stat(library)).size,
}

// Use a separate pipe for startup details so that server logs cannot corrupt the results.
async function withWorker(mode, measure) {
  const worker = spawn(process.env.RUBY, [join(import.meta.dirname, 'worker.rb'), mode], {
    env: { ...process.env, RAILS_ENV: mode === 'production' ? 'production' : 'development' },
    stdio: ['pipe', 'inherit', 'inherit', 'pipe'],
  })
  const exited = once(worker, 'exit')
  try {
    const json = await text(worker.stdio[3])
    assert.ok(json, 'Rails failed to start')
    const { port, root, build, ruby, rails, puma, native } = JSON.parse(json)
    if (mode === 'native') return native
    Object.assign(environment, { ruby, rails, puma })
    return await measure({ origin: `http://127.0.0.1:${port}`, root, build, pid: worker.pid })
  } finally {
    worker.stdin.end()
    const [code, signal] = await exited
    assert.equal(code, 0, `Rails worker failed (${signal ?? code})`)
  }
}

// Always start with a new browser cache. Only the server is warm on the second navigation.
async function navigate(browser, origin, name, published = false) {
  const { default: check } = await import(`./app/${name}/check.mjs`)
  const page = await browser.newPage()
  page.setDefaultTimeout(8000)
  const errors = []
  page.on('pageerror', error => errors.push(error.message))
  page.on('requestfailed', req => errors.push(`${req.url()}: ${req.failure().errorText}`))
  page.on('response', response => {
    if (response.status() >= 400) errors.push(`${response.url()}: ${response.status()}`)
    if (published && ['script', 'stylesheet'].includes(response.request().resourceType())) {
      if (!response.url().startsWith(`${origin}/assets/`)) errors.push(`Unpublished: ${response.url()}`)
    }
  })
  try {
    const response = await page.goto(`${origin}/${name}`)
    assert.equal(response.status(), 200)
    await page.waitForFunction(() => performance.getEntriesByName('ready').length > 0)
    const metrics = await page.evaluate(() => {
      const resources = performance.getEntriesByType('resource')
      const [navigation] = performance.getEntriesByType('navigation')
      return {
        ready: performance.getEntriesByName('ready')[0].startTime,
        html: navigation.responseEnd,
        requests: resources.length,
        bytes: resources.reduce((sum, entry) => sum + entry.transferSize, 0),
      }
    })
    await check(page)
    assert.deepEqual(errors, [])
    return metrics
  } catch (error) {
    throw new Error(`${name} at ${origin}: ${errors.join(', ')}`, { cause: error })
  } finally {
    await page.close()
  }
}

async function usage(pid) {
  if (platform() === 'linux') {
    const status = await readFile(`/proc/${pid}/status`, 'utf8')
    return { rssKiB: Number(status.match(/VmRSS:\s+(\d+)/)[1]), threads: Number(status.match(/Threads:\s+(\d+)/)[1]) }
  }
  assert.equal(platform(), 'darwin', '--idle requires Linux or macOS')
  const ps = (...args) => execFileSync('ps', [...args, '-p', String(pid)], { encoding: 'utf8' }).trim()
  return { rssKiB: Number(ps('-o', 'rss=')), threads: ps('-M').split('\n').length - 1 }
}

function record(label, result) {
  (timings[label] ??= []).push(result)
}

function report() {
  console.log(environment)
  const rows = {}
  for (const [name, results] of Object.entries(timings)) {
    const times = results.map(r => r.ready ?? r.ms).sort((a, b) => a - b)
    const middle = Math.floor(times.length / 2)
    const median = times.length % 2 ? times[middle] : (times[middle - 1] + times[middle]) / 2
    rows[name] = {
      n: times.length, 'median ms': median.toFixed(2),
      'p95 ms': times[Math.ceil(times.length * 0.95) - 1].toFixed(2),
      'min ms': times[0].toFixed(2), 'max ms': times.at(-1).toFixed(2),
      'requests (first)': results[0].requests ?? '', 'bytes (first)': results[0].bytes ?? '',
    }
  }
  console.table(rows)
}

const browser = await chromium.launch()
environment.chromium = browser.version()
let memory
try {
  for (let i = 0; i < samples; i++) {
    console.log(`Sample ${i + 1}/${samples}`)
    for (const name of i % 2 ? pages.toReversed() : pages) {
      await withWorker('development', async ({ origin, root }) => {
        record(`${name} cold`, await navigate(browser, origin, name))
        record(`${name} warm`, await navigate(browser, origin, name))
        if (name === 'roster') await assetMeasurements(origin, root, record)
      })
    }
    for (const [label, result] of Object.entries(await withWorker('native'))) record(label, result)
    await withWorker('production', async ({ origin, build }) => {
      // Check every published entry in the browser. Don't compare delivery here with a cold worker.
      for (const name of pages) await navigate(browser, origin, name, true)
      record('full precompile', build)
    })
  }
  report()
  if (values.idle) {
    memory = await withWorker('development', async ({ pid, origin }) => {
      const boot = await usage(pid)
      for (const name of pages) await navigate(browser, origin, name)
      const loaded = await usage(pid)
      // main.go releases idle threads after 30s and retries at 5s intervals.
      await delay(36_000)
      return { boot, loaded, after36s: await usage(pid) }
    })
    console.table(memory)
  }
  if (values.json) {
    await writeFile(values.json, JSON.stringify({ environment, timings, memory }, null, 2) + '\n', { flag: 'wx' })
  }
} finally {
  await browser.close()
}
