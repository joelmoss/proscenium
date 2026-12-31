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
  trials: { type: 'boolean' },
  javascript: { type: 'boolean' },
  jsx: { type: 'boolean' },
  parallel: { type: 'boolean' },
  link: { type: 'boolean' },
  shake: { type: 'boolean' },
  profile: { type: 'boolean' },
  differential: { type: 'boolean' },
  minify: { type: 'boolean' },
  aggregate: { type: 'boolean' },
  adaptive: { type: 'boolean' },
  'page-local': { type: 'boolean' },
  versioned: { type: 'boolean' },
  incremental: { type: 'boolean' },
  graph: { type: 'boolean' },
  identity: { type: 'boolean' },
  parity: { type: 'boolean' },
  rollout: { type: 'boolean' },
  modules: { type: 'string' },
  latency: { type: 'string' },
  mbps: { type: 'string' },
  json: { type: 'string' },
} })
const compareVersions = values.versioned || values.incremental || values.graph
const scale = values.adaptive || values['page-local'] || compareVersions
const experiments = [values.differential, values.parallel, values.link, values.shake, values.profile, values.jsx, values.minify, values.javascript, values.trials, values.aggregate, values.adaptive, values['page-local'],
  values.versioned, values.incremental, values.graph, values.identity, values.parity, values.rollout].filter(Boolean)
const standalone = experiments.length && !values.trials
assert.ok(experiments.length <= 1 && !(standalone && values.idle),
  'Run each experiment separately')
assert.ok(scale || !(values.modules || values.latency || values.mbps), 'Network and module options require a scale experiment')
const samples = Number(values.samples)
assert.ok(Number.isSafeInteger(samples) && samples > 0, '--samples must be a positive integer')
if (values.differential || values.link || values.shake || values.profile) {
  const trial = values.profile ? 'shake' : ['differential', 'link', 'shake'].find(name => values[name])
  const script = join(import.meta.dirname, 'trials/javascript', `${trial}.mjs`)
  const args = ['--experimental-vm-modules', script, String(samples)]
  if (values.profile) args.push('--profile')
  if (values.json) args.push(values.json)
  execFileSync(process.execPath, args, { stdio: 'inherit', env: { ...process.env, NODE_ENV: 'production' } })
  process.exit(0)
}
if (values.parallel) {
  const { compareParallel } = await import('./trials/javascript/parallel.mjs')
  await compareParallel(samples, values.json)
  process.exit(0)
}
if (values.javascript) {
  const { compare } = await import('./trials/javascript/run.mjs')
  await compare(samples, values.json)
  process.exit(0)
}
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
async function withWorker(mode, measure, ...args) {
  const worker = spawn(process.env.RUBY, [join(import.meta.dirname, 'worker.rb'), mode, ...args], {
    env: { ...process.env, RAILS_ENV: ['production', 'publish', 'published'].includes(mode) ? 'production' : 'development' },
    stdio: ['pipe', 'inherit', 'inherit', 'pipe'],
  })
  const exited = once(worker, 'exit')
  try {
    const json = await text(worker.stdio[3])
    assert.ok(json, 'Rails failed to start')
    const { port, root, build, ruby, rails, puma, native, graph, source } = JSON.parse(json)
    if (mode === 'publish') return source
    if (mode === 'graph') return graph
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
async function navigate(browser, origin, name, published = false, observe) {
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
    const inspect = await observe?.(page)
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
    if (inspect) Object.assign(metrics, await inspect())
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

function median(sorted) {
  const middle = Math.floor(sorted.length / 2)
  return sorted.length % 2 ? sorted[middle] : (sorted[middle - 1] + sorted[middle]) / 2
}

function report() {
  console.log(environment)
  const rows = {}
  const native = {}
  const processes = {}
  for (const [name, results] of Object.entries(timings)) {
    const ordered = read => results.map(read).sort((a, b) => a - b)
    if (results[0].after) {
      processes[name] = {
        'load + first sheet ms': (median(ordered(r => r.first.ns)) / 1e6).toFixed(3),
        'load RSS KiB': median(ordered(r => r.loaded.rss_kib - r.before.rss_kib)),
        'batch RSS KiB': median(ordered(r => r.after.rss_kib - r.before.rss_kib)),
        'extra threads': median(ordered(r => r.after.threads - r.before.threads)),
      }
      continue
    }
    if (results[0].ns != null) {
      const ns = ordered(r => r.ns)
      native[name] = { bytes: results[0].bytes, 'median ns': median(ns).toFixed(0),
        'p95 ns': ns[Math.ceil(ns.length * 0.95) - 1].toFixed(0),
        'Ruby objects': median(ordered(r => r.ruby_objects)).toFixed(2) }
      continue
    }
    const times = ordered(r => r.ready ?? r.ms)
    rows[name] = {
      n: times.length, 'median ms': median(times).toFixed(2),
      'p95 ms': times[Math.ceil(times.length * 0.95) - 1].toFixed(2),
      'min ms': times[0].toFixed(2), 'max ms': times.at(-1).toFixed(2),
      'requests (first)': results[0].requests ?? '', 'bytes (first)': results[0].bytes ?? '',
      ...(values.rollout && { 'asset 404s': results[0].missing.length }),
      ...(scale && { '304s': results[0].validated, compiled: results[0].compiled }),
      ...((values.incremental || values.graph) && {
        'warm links ms': median(ordered(r => (r.visits.back.linkMs + r.visits.repeat.linkMs) / 2)).toFixed(2),
      }),
      ...(compareVersions && { 'links ms/visit': (median(ordered(r => r.linkMs)) / 4).toFixed(2),
        'with edits ms': median(ordered(r => r.ms + r.editMs)).toFixed(2) }),
    }
  }
  if (values.trials) {
    console.table(native)
    console.table(processes)
  }
  console.table(rows)
}

const browser = await chromium.launch()
environment.chromium = browser.version()
async function run() {
  if (values.jsx) {
    const { compareJSX } = await import('./trials/javascript/run.mjs')
    return compareJSX(browser, samples, values.json)
  }
  if (values.minify) {
    const { minify } = await import('./trials/minify/run.mjs')
    return minify(browser, navigate, samples, values.json, environment)
  }
  let memory
  if (values.trials) {
    const { trials } = await import('./trials/run.mjs')
    environment.trials = await trials(browser, samples, withWorker, navigate, record)
  }
  if (values.aggregate) {
    const { aggregate } = await import('./trials/aggregate.mjs')
    environment.aggregate = await aggregate(browser, samples, withWorker, navigate, record)
  }
  if (values.rollout) {
    const { rollout } = await import('./trials/rollout.mjs')
    environment.rollout = await rollout(browser, samples, withWorker, record)
  }
  if (values.identity || values.parity) {
    const { identity } = await import('./trials/identity.mjs')
    environment.identity = await identity(browser, samples, withWorker, record, values.parity)
  }
  if (scale) {
    const { adaptive } = await import('./trials/adaptive.mjs')
    environment.adaptive = await adaptive(browser, samples, withWorker, values, record)
  }
  const baseline = experiments.length === 0
  for (let i = 0; baseline && i < samples; i++) {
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
}

try {
  await run()
} finally {
  await browser.close()
}
