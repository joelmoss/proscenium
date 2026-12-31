// Publish into the same temporary public directory while an earlier page stays open.
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { chromium } from 'playwright'
import { publish } from './publish.mjs'

const browser = await chromium.launch()
const root = realpathSync(mkdtempSync(join(tmpdir(), 'flyrail-versions-')))
const put = (path, source) => writeFileSync(join(root, 'app', path), source)
const logical = `./${createHash('sha256').update('/app/shared.js').digest('hex')}.mjs`
const catalog = label => put('catalog/index.js', `import {common} from '../shared.js'
  document.title = common + '${label}'
  globalThis.data = '${logical}'
  globalThis.openDetails = () => import('./details.js').then(m => m.read())`)

async function visit(origin, route, title) {
  const page = await browser.newPage()
  const scripts = []
  page.on('response', r => { if (r.request().resourceType() === 'script') scripts.push(new URL(r.url()).pathname) })
  const response = await page.goto(`${origin}/${route}`)
  assert.equal(response.status(), 200)
  assert.equal(await page.title(), title)
  const css = await page.locator('link[rel=stylesheet]').getAttribute('href')
  const entry = await page.locator('script[src]').getAttribute('src')
  assert.equal(scripts.length, 2)
  const shared = scripts.find(path => path !== entry)
  assert.deepEqual(await page.locator('link[rel=modulepreload]').evaluateAll(links =>
    links.map(link => new URL(link.href).pathname)), [shared])
  assert.ok(shared && scripts.includes(entry))
  return { page, urls: { css, entry, shared } }
}

async function release(label, common, details, color) {
  return publish(root, 'flyrail', async origin => {
    const a = await visit(origin, 'catalog', common + label)
    const b = await visit(origin, 'board', common + 'board')
    assert.equal(a.urls.shared, b.urls.shared)
    assert.equal(await a.page.evaluate(() => globalThis.data), logical)
    assert.equal(await a.page.evaluate(() => openDetails()), details)
    assert.equal(await a.page.evaluate(() => getComputedStyle(document.body).color), color)
    // Same origin and browser cache. Rails may revalidate; distinguish that from a local hit.
    const network = await a.page.context().newCDPSession(a.page)
    await network.send('Network.enable')
    const statuses = new Map()
    let sharedRequest
    network.on('Network.requestWillBeSent', ({ requestId, request }) => {
      if (new URL(request.url).pathname === a.urls.shared) sharedRequest = requestId
    })
    network.on('Network.responseReceivedExtraInfo', ({ requestId, statusCode }) => statuses.set(requestId, statusCode))
    await a.page.goto(`${origin}/board`)
    assert.equal(await a.page.title(), common + 'board')
    const transfer = await a.page.evaluate(path => {
      const [resource] = performance.getEntriesByName(new URL(path, location.href).href)
      return resource.transferSize
    }, a.urls.shared)
    const status = statuses.get(sharedRequest)
    assert.ok(transfer === 0 || status === 304, `shared chunk transferred again: ${transfer} bytes, HTTP ${status}`)
    console.log('catalog -> board, shared chunk:', transfer === 0 ? 'local hit' : 'HTTP 304', transfer, 'transfer bytes')
    await a.page.close()
    await b.page.close()
    return { catalog: a.urls, board: b.urls }
  })
}

try {
  for (const dir of ['app/catalog', 'app/board', 'app/views/pages', 'public']) mkdirSync(join(root, dir), { recursive: true })
  put('views/pages/index.html.erb', '<!doctype html><title>start</title><%= include_assets %><body></body>')
  put('shared.js', `export const common = 'one:'`)
  put('board/index.js', `import { common } from '../shared.js'; document.title = common + 'board'`)
  put('board/index.css', 'body { color: green }')
  put('catalog/index.css', 'body { color: red }')
  catalog('catalog')
  put('catalog/details.js', `import { suffix } from './cycle.js'; export function prefix(){return 'detail'}
    export function read(){return suffix()}`)
  const cycle = n => put('catalog/cycle.js', `import {prefix} from './details.js'; export function suffix(){return prefix()+${n}}`)
  cycle(1)
  const red = 'rgb(255, 0, 0)'
  await publish(root, 'flyrail', async origin => {
    const old = await visit(origin, 'catalog', 'one:catalog')
    const initial = await release('catalog', 'one:', 'detail1', red)
    assert.deepEqual(old.urls, initial.catalog)
    catalog('edited')
    const edited = await release('edited', 'one:', 'detail1', red)
    assert.deepEqual(edited.board, initial.board)
    assert.notEqual(edited.catalog.entry, initial.catalog.entry)
    assert.equal(edited.catalog.css, initial.catalog.css)
    cycle(2)
    const lazy = await release('edited', 'one:', 'detail2', red)
    assert.deepEqual(lazy.board, edited.board)
    assert.notEqual(lazy.catalog.entry, edited.catalog.entry)
    put('shared.js', `export const common = 'two:'`)
    const shared = await release('edited', 'two:', 'detail2', red)
    for (const route of ['board', 'catalog']) {
      assert.notEqual(shared[route].entry, lazy[route].entry)
      assert.notEqual(shared[route].shared, lazy[route].shared)
      assert.equal(shared[route].css, lazy[route].css)
    }
    put('catalog/index.css', 'body { color: blue }')
    const styled = await release('edited', 'two:', 'detail2', 'rgb(0, 0, 255)')
    assert.deepEqual(styled.board, shared.board)
    assert.notEqual(styled.catalog.css, shared.catalog.css)
    assert.equal(styled.catalog.entry, shared.catalog.entry)
    assert.equal(await old.page.evaluate(() => openDetails()), 'detail1')
    await old.page.close()
  })
  console.log('Stable releases, private edits, shared chunks, cyclic lazy imports, old tabs and CSS passed')
} finally {
  await browser.close()
  rmSync(root, { recursive: true, force: true })
}
