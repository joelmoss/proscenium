// node delivery.mjs /path/to/node_modules [components] [rounds]
// Use an installation of tippy.js and its @popperjs/core peer. No app files are modified.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { once } from 'node:events'
import { cpSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { createSecureServer } from 'node:http2'
import { tmpdir } from 'node:os'
import { dirname, join, relative, resolve, sep } from 'node:path'
import { gzipSync } from 'node:zlib'
import { chromium } from 'playwright'

const [, , modules, count = '1', rounds = '7'] = process.argv
assert(modules && Number.isInteger(+count) && +count > 0 && Number.isInteger(+rounds) && +rounds > 0)
const base = realpathSync(mkdtempSync(join(tmpdir(), 'flyrail-delivery-')))
const bin = resolve(import.meta.dirname, '../../../../tmp/flyrail-js/release/flyrail-js')
const config = join(base, 'config.json')
const entry = 'app/main.js'
const url = name => `/_flyrail/${name}.mjs`
const vendor = '/_flyrail/node_modules/'
const modes = ['native', 'hybrid', 'group']
const components = Array.from({ length: +count }, (_, i) => i)

function setup() {
  const tippy = realpathSync(join(modules, 'tippy.js'))
  for (const [name, source] of [['tippy.js', tippy], ['@popperjs/core', join(dirname(tippy), '@popperjs/core')]]) {
    cpSync(realpathSync(source), join(base, 'node_modules', name), { recursive: true })
  }
  writeFileSync(config, JSON.stringify({ root: '.' }))
  mkdirSync(join(base, 'app'))
  writeFileSync(join(base, entry), `${components.map(i => `import {render as r${i}} from './card${i}.js'`).join('\n')}
    document.addEventListener('DOMContentLoaded', () => {
      ${components.map(i => `r${i}()`).join('\n')}
      performance.mark('ready')
    })`)
}

function compile(mode, version, entries) {
  const out = join(base, mode + version + entries.length + (entries[0] === entry ? 'app' : 'vendor'))
  mkdirSync(out)
  const args = mode === 'split' ? [entry, out] : [out, ...entries]
  execFileSync(bin, [mode, config, ...args])
  const files = new Map()
  for (const file of readdirSync(out, { recursive: true, withFileTypes: true })) {
    if (!file.isFile()) continue
    const path = join(file.parentPath, file.name)
    files.set('/' + relative(out, path).split(sep).join('/'), readFileSync(path, 'utf8'))
  }
  return files
}

function build(version) {
  for (const i of components) {
    writeFileSync(join(base, `app/card${i}.js`), `import tippy from 'tippy.js'
      export function render() {
        const button = document.createElement('button')
        button.textContent = 'Card ${i}'
        document.body.append(button)
        tippy(button, {content: 'Tip ${i === 0 ? version : 0}', duration: 0})
      }`)
  }
  const native = compile('split', version, [entry])
  const app = [...native].filter(([path]) => !path.startsWith(vendor))
  const roots = [...native.keys()].filter(path => path.startsWith(vendor) && app.some(([, code]) => code.includes(path)))
  assert.equal(roots.length, 1)
  const packages = compile('group', version, roots.map(path => path.slice('/_flyrail/'.length, -4)))
  const hybrid = new Map([...app, ...packages])
  const group = compile('group', version, [entry])
  return { native, hybrid, group }
}

// Only the edited card and its importer change. The package graph is immutable across both builds.
function prepare(files, mode, version) {
  const assets = new Map()
  const address = path => `/${mode}${path}`
  const paths = new Map([...files].map(([path]) => [path, address(path) +
    (version && [url(entry), url('app/card0.js')].includes(path) ? '?v=1' : '')]))
  for (const [path, source] of files) {
    const code = source.replace(/\/_flyrail\/[^'"`\s]+?\.mjs/g, target => {
      assert(paths.has(target), `Missing ${target}`)
      return paths.get(target)
    })
    assets.set(paths.get(path), gzipSync(code))
  }
  const hints = [...paths.values()].map(path => `<link rel="modulepreload" href="${path}">`).join('')
  const html = gzipSync(`<!doctype html><link rel="icon" href="data:,">${hints}<script type="module" src="${paths.get(url(entry))}"></script><body></body>`)
  return { assets, html }
}

async function measure(browser, origin, mode, latency, variants) {
  const page = await browser.newPage({ ignoreHTTPSErrors: true })
  const cdp = await page.context().newCDPSession(page)
  await cdp.send('Network.enable')
  await cdp.send('Network.emulateNetworkConditions', { offline: false, latency, downloadThroughput: 2500000, uploadThroughput: 1250000 })
  const errors = []
  page.on('pageerror', error => errors.push(error.message))
  const results = {}
  try {
    for (const phase of ['cold', 'warm', 'edit']) {
      const version = Number(phase === 'edit')
      current = variants[version][mode]
      requests = 0
      bytes = 0
      await page.mouse.move(1000, 600)
      await page.goto(`${origin}/?${phase}`)
      assert.deepEqual(errors, [])
      const observation = await page.evaluate(() => ({
        ready: performance.getEntriesByName('ready')[0]?.startTime,
        protocol: performance.getEntriesByType('navigation')[0].nextHopProtocol,
        cards: document.querySelectorAll('button').length
      }))
      assert.equal(observation.protocol, 'h2')
      assert.equal(observation.cards, +count)
      assert(observation.ready > 0)
      results[phase] = { ms: observation.ready, requests, bytes }
      await page.locator('button').first().hover()
      assert.equal(await page.getByRole('tooltip').textContent({ timeout: 3000 }), `Tip ${version}`)
      assert.deepEqual(errors, [])
    }
  } finally { await page.close() }
  return results
}

let browser, server, current, requests, bytes
try {
  setup()
  const variants = [0, 1].map(version => {
    const outputs = build(version)
    return Object.fromEntries(modes.map(mode => [mode, prepare(outputs[mode], mode, version)]))
  })
  for (const mode of modes) {
    for (const [path, data] of variants[1][mode].assets) {
      if (variants[0][mode].assets.has(path)) assert(data.equals(variants[0][mode].assets.get(path)))
    }
  }
  execFileSync('openssl', ['req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-subj', '/CN=localhost', '-days', '1', '-keyout', 'key', '-out', 'cert'], { cwd: base, stdio: 'pipe' })
  server = createSecureServer({ key: readFileSync(join(base, 'key')), cert: readFileSync(join(base, 'cert')) })
  server.on('request', (req, res) => {
    const document = req.url.startsWith('/?')
    const data = document ? current.html : current.assets.get(req.url)
    if (!data) return res.writeHead(404).end()
    if (!document) requests++
    bytes += data.length
    res.writeHead(200, { 'content-type': document ? 'text/html' : 'text/javascript', 'content-encoding': 'gzip',
      'cache-control': document ? 'no-store' : 'public,max-age=31536000,immutable' })
    res.end(data)
  })
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  const origin = `https://127.0.0.1:${server.address().port}`
  browser = await chromium.launch()
  console.log({ chromium: browser.version(), components: +count, rounds: +rounds })
  for (const latency of [0, 50]) {
    const rows = Object.fromEntries(modes.map(mode => [mode, []]))
    for (let i = 0; i < +rounds; i++) {
      for (let j = 0; j < modes.length; j++) {
        const mode = modes[(i+j)%modes.length]
        rows[mode].push(await measure(browser, origin, mode, latency, variants))
      }
    }
    for (const [mode, samples] of Object.entries(rows)) {
      for (const phase of ['cold', 'warm', 'edit']) {
        const values = samples.map(row => row[phase]).sort((a,b) => a.ms-b.ms)
        console.log(latency, mode, phase, values[Math.floor(values.length/2)])
      }
    }
  }
} finally {
  await browser?.close()
  server?.close()
  rmSync(base, { recursive: true, force: true })
}
