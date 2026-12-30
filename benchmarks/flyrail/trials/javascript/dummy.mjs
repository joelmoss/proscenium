import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { once } from 'node:events'
import { join } from 'node:path'
import { text } from 'node:stream/consumers'
import { chromium } from 'playwright'

async function withRails(run, backend = 'flyrail') {
  const child = spawn('bundle', ['exec', 'ruby', join(import.meta.dirname, 'dummy.rb'), backend], {
    env: { ...process.env, RAILS_ENV: backend.startsWith('published') ? 'production' : 'development',
      SECRET_KEY_BASE_DUMMY: '1', RAILS_SERVE_STATIC_FILES: '1' }, stdio: ['pipe', 'inherit', 'inherit', 'pipe']
  })
  const exited = once(child, 'exit')
  try {
    const ready = await text(child.stdio[3])
    assert.ok(ready, 'Rails failed to boot')
    const { port, ...runtime } = JSON.parse(ready)
    await run(`http://127.0.0.1:${port}`, runtime)
  } finally {
    child.stdin.end()
    const [code, signal] = await exited
    assert.equal(code, 0, `Rails failed (${signal ?? code})`)
  }
}

let lazyURL, etag, sheetURL, sheetText
const maps = new Map()
let requestedMaps = 0
await withRails(async origin => {
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage()
    page.setDefaultTimeout(5000)
    const assets = []
    const errors = []
    page.on('pageerror', error => errors.push(error.message))
    page.on('request', request => {
      if (request.url().includes('/_flyrail/maps/')) requestedMaps++
    })
    page.on('response', response => {
      if (['script', 'stylesheet'].includes(response.request().resourceType())) assets.push(response)
    })
    const result = await page.goto(`${origin}/flyrail`)
    assert.equal(result.status(), 200, (await result.text()).slice(0, 600))
    const button = page.getByRole('button', { name: 'Load details' })
    assert.deepEqual(errors, [])
    assert.equal(await page.locator('main').evaluate(el => getComputedStyle(el).color), 'rgb(22, 50, 79)')
    assert.equal(await button.evaluate(el => getComputedStyle(el).backgroundColor), 'rgb(23, 73, 133)')
    assert.ok(!assets.some(r => r.url().includes('details.json')))
    const sheets = assets.filter(r => r.request().resourceType() === 'stylesheet' && !r.url().endsWith('.mjs.css'))
    assert.equal(sheets.length, 1)
    assert.equal(assets.filter(r => r.url().endsWith('.mjs.css')).length, 1)
    sheetURL = new URL(sheets[0].url()).pathname
    sheetText = await sheets[0].text()
    // The view registers its CSS Module before Rails renders the enclosing layout.
    assert.match(sheetText, /\.panel_[\s\S]*body\s*\{[^}]*color:/)
    await button.click()
    await page.getByText('The browser requested this module when you clicked.').waitFor()
    assert.deepEqual(errors, [])
    for (const response of assets) {
      assert.equal(response.status(), 200, response.url())
      assert.equal(response.headers()['x-proscenium-middleware'], 'flyrail', response.url())
      const map = response.headers().sourcemap
      if (map) {
        assert.match(map, /^\/_flyrail\/maps\/.*\.map$/)
        assert.ok(!(await response.text()).includes('sourceMappingURL'))
        maps.set(new URL(response.url()).pathname, map)
      }
    }
    const lazy = assets.find(r => r.url().endsWith('/details.json.mjs'))
    lazyURL = new URL(lazy.url()).pathname
    assert.ok(!maps.has(lazyURL), 'generated JSON facades have no original JS positions')
    assert.ok(maps.has(sheetURL))
    assert.ok([...maps.keys()].some(path => /\.m?js$/.test(path)))
    assert.equal(requestedMaps, 0, 'ordinary page visits should not fetch debug data')
    etag = lazy.headers().etag
    assert.ok(etag)
    const invalid = lazyURL.replace('details.json', 'other.json')
    const forgedSheet = sheetURL.replace(/.(?=\.css$)/, c => c === 'a' ? 'b' : 'a')
    for (const path of [invalid, forgedSheet, '/_flyrail/config/settings.json.mjs', '/app/views/bare_pages/flyrail/details.json']) {
      assert.equal((await fetch(origin + path)).status, 404, path)
    }
  } finally {
    await browser.close()
  }
})

// The second server never saw the page or the importing script.
await withRails(async origin => {
  for (const [asset, path] of maps) {
    const response = await fetch(origin + path)
    assert.equal(response.status, 200, asset)
    const payload = await response.json()
    const entries = payload.sections?.map(s => s.map) ?? [payload]
    if (asset === sheetURL) assert.ok(entries.length >= 2)
    for (const map of entries) {
      assert.equal(map.version, 3)
      assert.ok(map.mappings.length > 0)
      assert.ok(map.sources.every(name => name.startsWith('/') && !name.startsWith('/_flyrail/')))
      assert.ok(map.sourcesContent.every(source => source.length))
    }
    const headers = { 'If-None-Match': response.headers.get('etag') }
    assert.equal((await fetch(origin + path, { headers })).status, 304)
  }
  assert.equal(await (await fetch(origin + sheetURL)).text(), sheetText)
  const url = origin + lazyURL
  const response = await fetch(url)
  assert.equal(response.status, 200)
  assert.match(await response.text(), /when you clicked/)
  assert.equal((await fetch(url, { headers: { 'If-None-Match': etag } })).status, 304)
  assert.equal((await fetch(url, { method: 'HEAD' })).status, 200)
})
console.log('Dummy Rails page, scoped styles, lazy JSON, signed URLs and cold worker revalidation passed')

// Time the same leaf assets without conflating esbuild bundles with a native graph.
// Include HTTP and body consumption, not Rails boot or the client's JSON decoding.
if (process.argv.includes('--maps')) {
  for (const backend of ['esbuild', 'flyrail']) {
    await withRails(async origin => {
      for (const path of ['/lib/foo.js', '/lib/foo.css', '/lib/styles.module.css']) {
        const samples = []
        for (let i = 0; i < 11; i++) {
          const start = performance.now()
          const asset = await fetch(origin + path)
          assert.equal(asset.status, 200)
          const bytes = (await asset.arrayBuffer()).byteLength
          const served = performance.now()
          const url = asset.headers.get('sourcemap')
          assert.ok(url, `${path}: missing map header`)
          const response = await fetch(new URL(url, asset.url))
          assert.equal(response.status, 200)
          const map = await response.text()
          const end = performance.now()
          assert.ok(JSON.parse(map).mappings.length)
          if (i >= 2) samples.push({ asset_ms: served - start, map_ms: end - served,
            total_ms: end - start, bytes, map_bytes: Buffer.byteLength(map) })
        }
        console.log(backend, path, Object.fromEntries(Object.keys(samples[0]).map(key =>
          [key, +samples.map(row => row[key]).sort((a, b) => a - b)[4].toFixed(3)])))
      }
    }, backend)
  }
}

if (process.argv.includes('--compare')) {
  const browser = await chromium.launch()
  const warmups = 30
  const samples = 9
  console.log({ chromium: browser.version(), warmups, samples })
  try {
    for (const backend of ['esbuild', 'flyrail', 'published-separate', 'published']) {
      await withRails(async (origin, runtime) => {
        console.log(backend, runtime)
        async function visit(page, phase) {
          const assets = []
          const collect = r => {
            if (['script', 'stylesheet'].includes(r.request().resourceType())) assets.push(r)
          }
          page.on('response', collect)
          const response = await page.goto(`${origin}/flyrail`)
          assert.equal(response.status(), 200)
          const button = page.getByRole('button', { name: 'Load details' })
          assert.equal(await button.isEnabled(), true)
          assert.equal(await page.locator('main').evaluate(el => getComputedStyle(el).color), 'rgb(22, 50, 79)')
          assert.equal(await button.evaluate(el => getComputedStyle(el).backgroundColor), 'rgb(23, 73, 133)')
          const { responseStart, loadEventEnd } = await page.evaluate(() => performance.getEntriesByType('navigation')[0].toJSON())
          if (phase === 'first') {
            const sheets = assets.filter(r => r.request().resourceType() === 'stylesheet')
            console.log(backend, 'initial assets', assets.length, 'stylesheets', sheets.length)
            if (backend === 'published') {
              const css = await Promise.all(sheets.map(sheet => sheet.text()))
              assert.ok(css.some(body => /\.panel_[\s\S]*body\s*\{[^}]*color:/.test(body)))
              assert.ok(css.some(body => body.includes('.action_')))
            }
          }
          await button.click()
          await page.getByText('The browser requested this module when you clicked.').waitFor()
          if (backend.startsWith('published')) {
            const revalidate = phase === 'repeat' || phase === 'warmup'
            for (const asset of assets) {
              assert.ok(asset.status() === 200 || (revalidate && asset.status() === 304), asset.url())
              assert.match(asset.url(), /\/(?:styles\/[a-f0-9]{64}\.css|[a-f0-9]{64}\/[a-f0-9]{64}(?:\.jsx)?\.mjs)$/)
            }
          }
          page.off('response', collect)
          return { load: loadEventEnd, firstByte: responseStart, afterFirstByte: loadEventEnd - responseStart }
        }

        // Rails is already listening. Measure first use, not process boot or precompilation.
        const warm = await browser.newPage()
        warm.setDefaultTimeout(5000)
        console.log(backend, 'first navigation ms', await visit(warm, 'first'))
        for (let i = 0; i < warmups; i++) await visit(warm, 'warmup')
        await warm.close()

        const fresh = [], repeat = []
        for (let i = 0; i < samples; i++) {
          const page = await browser.newPage()
          page.setDefaultTimeout(5000)
          fresh.push(await visit(page, 'fresh'))
          repeat.push(await visit(page, 'repeat'))
          await page.close()
        }
        for (const [label, rows] of [['fresh', fresh], ['repeat', repeat]]) {
          const median = key => rows.map(row => row[key]).sort((a, b) => a - b)[samples >> 1].toFixed(1)
          console.log(backend, label, 'median ms', {
            load: median('load'), firstByte: median('firstByte'), afterFirstByte: median('afterFirstByte')
          })
        }
      }, backend)
    }
  } finally {
    await browser.close()
  }
}
