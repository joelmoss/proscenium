// node production.mjs [build rounds] [row counts...]. Run from the repository root.
import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { once } from 'node:events'
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { text } from 'node:stream/consumers'
import { gzipSync } from 'node:zlib'
import { buildSync } from 'esbuild'
import { chromium } from 'playwright'

const [rounds = 3, ...sizes] = process.argv.slice(2).map(Number)
if (!sizes.length) sizes.push(100, 400)
assert([rounds, ...sizes].every(n => Number.isSafeInteger(n) && n > 0))
const median = values => values.sort((a, b) => a - b)[values.length >> 1]
const summary = rows => Object.fromEntries(Object.keys(rows[0]).map(key =>
  [key, +median(rows.map(row => row[key])).toFixed(2)]))

// One prebuilt host for both compilers. Its bytes are excluded from the compiler output;
// the browser still downloads and executes it in every fresh context.
const host = buildSync({ stdin: { resolveDir: import.meta.dirname, contents: `
  import {createRoot} from 'react-dom/client'
  import {flushSync} from 'react-dom'
  import * as runtime from 'react/jsx-runtime'
  globalThis.ui = { runtime, render(elements) {
    const root = createRoot(document.querySelector('main'))
    flushSync(() => root.render(elements))
  } }` }, bundle: true, minify: true, write: false,
  define: { 'process.env.NODE_ENV': '"production"' } }).outputFiles[0].contents

function generate(root, count) {
  const put = (path, source) => writeFileSync(join(root, path), source)
  for (const dir of ['app/catalog', 'app/views/pages', 'public']) mkdirSync(join(root, dir), { recursive: true })
  put('public/host.js', host)
  put('app/views/pages/index.html.erb', `<!doctype html><html><head><title>Catalog</title>
    <script src="/host.js"></script><%= include_assets %></head><body><main></main></body></html>`)
  put('app/runtime.js', 'export const jsx = ui.runtime.jsx, jsxs = ui.runtime.jsxs')
  put('app/catalog/index.css', 'main { display: grid; grid-template-columns: repeat(4, 1fr) }')
  put('app/catalog/details.js', 'export const details = id => `Details for ${id}`')
  const rows = Array.from({ length: count }, (_, i) => i)
  for (const i of rows) {
    put(`app/catalog/row${i}.module.css`, `.item { --row: ${i}; padding: ${i % 8}px; color: #214263 }`)
    put(`app/catalog/row${i}.jsx`, `import style from './row${i}.module.css'
      export default function Row({open}) {
        return <button className={style.item} onClick={() => open(${i})}>Item ${i}</button>
      }`)
  }
  put('app/catalog/index.js', `${rows.map(i => `import Row${i} from './row${i}.jsx'`).join('\n')}
    async function open(id) {
      const {details} = await import('./details.js')
      document.title = details(id)
    }
    ui.render([${rows.map(i => `ui.runtime.jsx(Row${i}, {open}, ${i})`).join(',')}])
    performance.mark('ready')`)
}

async function visit(browser, origin, count) {
  const page = await browser.newPage()
  page.setDefaultTimeout(8000)
  const cdp = await page.context().newCDPSession(page)
  await cdp.send('Performance.enable')
  const errors = [], assets = []
  page.on('pageerror', e => errors.push(e.message))
  page.on('response', r => {
    if (!r.ok()) errors.push(`${r.status()} ${r.url()}`)
    if (['script', 'stylesheet'].includes(r.request().resourceType()) && !r.url().endsWith('/host.js')) assets.push(r)
  })
  try {
    const response = await page.goto(`${origin}/catalog`)
    assert.equal(response.status(), 200)
    assert.deepEqual(errors, [])
    await page.waitForFunction(() => performance.getEntriesByName('ready').length > 0)
    const { metrics } = await cdp.send('Performance.getMetrics')
    const script = metrics.find(m => m.name === 'ScriptDuration').value * 1000
    const ready = await page.evaluate(() => performance.getEntriesByName('ready')[0].startTime)
    assert.ok(await page.evaluate(n => {
      const buttons = [...document.querySelectorAll('button')]
      return getComputedStyle(document.querySelector('main')).display === 'grid' && buttons.length === n &&
        buttons.every((el, i) => el.textContent === `Item ${i}` && getComputedStyle(el).getPropertyValue('--row').trim() === String(i))
    }, count), 'Rendered rows or CSS module identities differ')
    const initial = assets.length
    const compressed = await Promise.all(assets.map(async r => gzipSync(await r.body()).length))
    await page.locator('button').last().click()
    await page.waitForFunction(n => document.title === `Details for ${n - 1}`, count)
    assert.deepEqual(errors, [])
    assert.ok(assets.length > initial, 'lazy import was not split')
    return { ready_ms: ready, script_ms: script, initial, lazy: assets.length - initial,
      initial_gzip: compressed.reduce((sum, bytes) => sum + bytes, 0) }
  } finally { await page.close() }
}

async function build(root, backend, browser, count) {
  const output = join(root, 'public/assets')
  rmSync(output, { recursive: true, force: true })
  const child = spawn('bundle', ['exec', 'ruby', join(import.meta.dirname, 'production.rb'), backend, root], {
    env: { ...process.env, RAILS_ENV: 'production' }, stdio: ['pipe', 'ignore', 'inherit', 'pipe']
  })
  const exited = once(child, 'exit')
  try {
    const { port, build_ms, before_bytes, peak_bytes, ...runtime } = JSON.parse(await text(child.stdio[3]))
    const files = readdirSync(output, { recursive: true }).filter(file => /\.(m?js|css)$/.test(file))
    const gzip = files.reduce((sum, file) => sum + gzipSync(readFileSync(join(output, file))).length, 0)
    const result = { build_ms, before_mib: before_bytes / 2**20, peak_mib: peak_bytes / 2**20, files: files.length, gzip }
    if (browser) {
      console.log(backend, runtime)
      const origin = `http://127.0.0.1:${port}`
      for (let i = 0; i < 30; i++) {
        const page = await fetch(`${origin}/catalog`)
        assert.ok(page.ok)
        await page.text()
      }
      const visits = []
      for (let i = 0; i < 9; i++) visits.push(await visit(browser, origin, count))
      console.log(backend, 'fresh browser medians', summary(visits))
    }
    return result
  } finally {
    child.stdin.end()
    assert.equal((await exited)[0], 0)
  }
}

const browser = await chromium.launch()
try {
  console.log({ chromium: browser.version(), rounds, host_gzip: gzipSync(host).length })
  for (const count of sizes) {
    const root = realpathSync(mkdtempSync(join(tmpdir(), 'flyrail-production-')))
    try {
      generate(root, count)
      console.log({ count })
      const results = { esbuild: [], flyrail: [] }
      for (let i = 0; i < rounds; i++) {
        const order = Object.keys(results)
        for (const backend of i % 2 ? order.reverse() : order) {
          results[backend].push(await build(root, backend, i === rounds - 1 && browser, count))
        }
      }
      for (const [backend, rows] of Object.entries(results)) console.log(backend, 'publication medians', summary(rows))
    } finally { rmSync(root, { recursive: true, force: true }) }
  }
} finally { await browser.close() }
