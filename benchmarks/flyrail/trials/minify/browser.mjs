import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { once } from 'node:events'
import { createServer } from 'node:http'

const key = file => createHash('sha256').update(file.body).digest('hex')

// Benchmark transport only. Entry URLs identify the actual response. Shared and lazy chunks
// already carry esbuild's graph hash. A fresh browser context separates different minifiers.
async function serve(pages, run) {
  let assets
  const hits = []
  const server = createServer((request, response) => {
    const path = new URL(request.url, 'http://localhost').pathname.slice(1)
    if (Object.hasOwn(pages, path)) {
      const url = ext => `/assets/${path}.${ext}?v=${key(assets[`${path}.${ext}`])}`
      response.writeHead(200, { 'content-type': 'text/html; charset=utf-8', 'cache-control': 'no-cache' })
      response.end(`<!doctype html><html lang="en"><head><meta charset="utf-8">
        <link rel="stylesheet" href="${url('css')}"><script type="module" src="${url('js')}"></script>
        </head><body>${pages[path].body}</body></html>`)
      return
    }
    const name = path.slice('assets/'.length)
    if (!path.startsWith('assets/') || !Object.hasOwn(assets, name)) {
      response.writeHead(path === 'favicon.ico' ? 204 : 404).end()
      return
    }
    const { br } = assets[name]
    hits.push({ name, bytes: br.length })
    response.writeHead(200, {
      'content-type': name.endsWith('.js') ? 'text/javascript' : 'text/css',
      'cache-control': 'public, max-age=31536000, immutable', 'content-encoding': 'br', 'content-length': br.length,
    })
    response.end(br)
  })
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  try {
    return await run(`http://127.0.0.1:${server.address().port}`, (js, css) => {
      assets = { ...js, ...css }
      hits.length = 0
      return hits
    })
  } finally {
    server.close()
    server.closeAllConnections()
  }
}

async function inspectBoard(page, suffix) {
  // The low variant has no selector. A static map of names found by a CSS minifier loses it.
  const low = page.locator('li').getByText('low', { exact: true }).first()
  const classes = await low.evaluate(node => [...node.classList])
  assert.ok(classes.includes(`priority_low${suffix}`), `Missing computed class: ${classes}`)
}

async function coldBoard(browser, origin) {
  const page = await browser.newPage()
  try {
    const cdp = await page.context().newCDPSession(page)
    // Performance.getMetrics reports zero V8CompileDuration for these streamed modules.
    // Sum only one level of each trace category, and only in the board's renderer.
    const events = []
    cdp.on('Tracing.dataCollected', ({ value }) => {
      for (const event of value) if (event.ph === 'X') events.push(event)
    })
    await cdp.send('Tracing.start', { categories: '-*,v8,devtools.timeline' })
    await page.goto(`${origin}/board`)
    await page.waitForFunction(() => performance.getEntriesByName('ready').length, null, { timeout: 5000 })
    const complete = once(cdp, 'Tracing.tracingComplete')
    await cdp.send('Tracing.end')
    await complete
    const entry = events.find(e => e.name === 'v8.evaluateModule' && e.args.data?.url?.startsWith(`${origin}/assets/board.js`))
    assert.ok(entry, 'Missing board evaluation trace')
    const ms = name => {
      const spans = events.filter(e => e.pid === entry.pid && e.name === name)
      assert.ok(spans.length, `Missing Chromium trace: ${name}`)
      return spans.reduce((sum, e) => sum + e.dur, 0) / 1000
    }
    return {
      background: ms('v8.parseOnBackgroundParsing'), compile: ms('v8.compileModule'),
      evaluate: ms('v8.evaluateModule'), style: ms('ParseAuthorStyleSheet'),
      ready: await page.evaluate(() => performance.getEntriesByName('ready')[0].startTime),
    }
  } finally {
    await page.close()
  }
}

async function revisit(browser, origin, select, js, css, suffix) {
  const context = await browser.newContext()
  try {
    // New tabs share only the HTTP cache. Open the dynamically imported panel every time.
    async function visit(scripts, styles, owner, colour) {
      const hits = select(scripts, styles)
      const page = await context.newPage()
      page.setDefaultTimeout(5000)
      await page.goto(`${origin}/board`)
      await page.getByRole('button', { name: 'Design the billing export' }).click()
      await page.getByRole('complementary').getByText(owner, { exact: true }).waitFor()
      await inspectBoard(page, suffix)
      const badge = page.locator('li').getByText('high', { exact: true }).first()
      assert.equal(await badge.evaluate(node => getComputedStyle(node).backgroundColor), colour)
      await page.close()
      return { files: hits.map(h => h.name).sort(), br: hits.reduce((sum, hit) => sum + hit.bytes, 0) }
    }
    const before = 'rgb(254, 226, 226)'
    const cold = await visit(js.files, css.files, 'Owner', before)
    const repeat = await visit(js.files, css.files, 'Owner', before)
    const lazyEdit = await visit(js.edited, css.files, 'Assigned to', before)
    const cssEdit = await visit(js.edited, css.edited, 'Assigned to', 'rgb(252, 165, 165)')
    assert.ok(cold.files.length > 3)
    assert.deepEqual(repeat.files, [])
    assert.deepEqual(lazyEdit.files, [Object.keys(js.edited).find(name => name.startsWith('Details-')), 'board.js'].sort())
    assert.deepEqual(cssEdit.files, ['board.css'])
    return { cold, repeat, lazyEdit, cssEdit }
  } finally {
    await context.close()
  }
}

export async function verify(browser, navigate, inputs, js, css, samples) {
  const suffix = inputs.suffixes['board/Badge.module.css']
  return serve(inputs.pages, async (origin, select) => {
    const variants = [
      ...js.map(row => [row, css[0]]),
      ...css.slice(1).map(row => [js[0], row]),
    ]
    let checks = 0
    for (const [scripts, styles] of variants) {
      select(scripts.files, styles.files)
      try {
        for (const name of Object.keys(inputs.pages)) {
          await navigate(browser, origin, name, true)
          checks++
        }
      } catch (e) {
        throw new Error(`Failed ${scripts.label} / ${styles.label}`, { cause: e })
      }
    }
    const cache = {}
    for (const row of js.filter(r => r.profile === 'full')) {
      const sheet = css.find(r => r.profile === 'full' && r.engine === (row.engine === 'esbuild' ? 'esbuild' : 'lightningcss'))
      cache[row.label] = await revisit(browser, origin, select, row, sheet, suffix)
    }
    const measured = variants.filter(([a, b]) => a.profile === 'full' || b.profile === 'full' || (a === js[0] && b === css[0]))
    for (let i = 0; i < samples; i++) {
      for (let j = 0; j < measured.length; j++) {
        const [scripts, styles] = measured[(i + j) % measured.length]
        select(scripts.files, styles.files)
        const row = styles === css[0] ? scripts : styles
        row.browser.push(await coldBoard(browser, origin))
      }
    }
    return { checks, cache }
  })
}
