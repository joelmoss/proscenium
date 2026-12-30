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
    const port = (await text(child.stdio[3])).trim()
    assert.ok(port, 'Rails failed to boot')
    await run(`http://127.0.0.1:${port}`)
  } finally {
    child.stdin.end()
    const [code, signal] = await exited
    assert.equal(code, 0, `Rails failed (${signal ?? code})`)
  }
}

let lazyURL, etag, sheetURL, sheetText
await withRails(async origin => {
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage()
    page.setDefaultTimeout(5000)
    const assets = []
    const errors = []
    page.on('pageerror', error => errors.push(error.message))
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
    const sheets = assets.filter(r => r.request().resourceType() === 'stylesheet')
    assert.equal(sheets.length, 1)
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
      assert.ok(!response.headers().sourcemap)
    }
    const lazy = assets.find(r => r.url().endsWith('/details.json.mjs'))
    lazyURL = new URL(lazy.url()).pathname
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
  assert.equal(await (await fetch(origin + sheetURL)).text(), sheetText)
  const url = origin + lazyURL
  const response = await fetch(url)
  assert.equal(response.status, 200)
  assert.match(await response.text(), /when you clicked/)
  assert.equal((await fetch(url, { headers: { 'If-None-Match': etag } })).status, 304)
  assert.equal((await fetch(url, { method: 'HEAD' })).status, 200)
})
console.log('Dummy Rails page, scoped styles, lazy JSON, signed URLs and cold worker revalidation passed')

if (process.argv.includes('--compare')) {
  const browser = await chromium.launch()
  try {
    for (const backend of ['esbuild', 'flyrail', 'published-separate', 'published']) {
      await withRails(async origin => {
        const times = []
        const ttfb = [], after = []
        for (let i = 0; i < 10; i++) {
          const page = await browser.newPage()
          page.setDefaultTimeout(5000)
          const assets = []
          page.on('response', r => {
            if (['script', 'stylesheet'].includes(r.request().resourceType())) assets.push(r)
          })
          const response = await page.goto(`${origin}/flyrail`)
          assert.equal(response.status(), 200)
          const button = page.getByRole('button', { name: 'Load details' })
          assert.equal(await button.isEnabled(), true)
          assert.equal(await page.locator('main').evaluate(el => getComputedStyle(el).color), 'rgb(22, 50, 79)')
          assert.equal(await button.evaluate(el => getComputedStyle(el).backgroundColor), 'rgb(23, 73, 133)')
          const { responseStart, loadEventEnd } = await page.evaluate(() => performance.getEntriesByType('navigation')[0].toJSON())
          if (i) {
            times.push(loadEventEnd)
            ttfb.push(responseStart)
            after.push(loadEventEnd - responseStart)
          } else {
            const sheets = assets.filter(r => r.request().resourceType() === 'stylesheet')
            console.log(backend, 'initial assets', assets.length, 'stylesheets', sheets.length)
            if (backend === 'published') {
              assert.equal(sheets.length, 1)
              assert.match(await sheets[0].text(), /\.panel_[\s\S]*body\s*\{[^}]*color:/)
            }
          }
          await button.click()
          await page.getByText('The browser requested this module when you clicked.').waitFor()
          if (backend === 'published') {
            for (const asset of assets) {
              assert.equal(asset.status(), 200)
              assert.match(asset.url(), /\/[a-f0-9]{64}\/[a-f0-9]{64}\./)
            }
          }
          await page.close()
        }
        const median = values => values.sort((a, b) => a - b)[4].toFixed(1)
        console.log(backend, 'median ms', { load: median(times), firstByte: median(ttfb), afterFirstByte: median(after) })
      }, backend)
    }
  } finally {
    await browser.close()
  }
}
