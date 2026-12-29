import assert from 'node:assert/strict'
import { once } from 'node:events'
import { copyFile, readdir, stat } from 'node:fs/promises'
import { createServer, get } from 'node:http'
import { join } from 'node:path'
import { withIdentityTools } from './identity.mjs'
import { serveRelease } from './parity.mjs'

// A loopback load balancer, not an asset server. Forward Rails responses unchanged. Playwright
// request interception would disable the HTTP cache and hide the difference between visits.
async function withRouter(run) {
  let route
  const server = createServer((request, response) => {
    const { html, assets, leavesOnly, trace } = route
    const url = new URL(request.url, 'http://localhost')
    const document = url.pathname === '/identity'
    const leaf = /\.(svg|ttf)$/.test(url.pathname)
    const worker = document || (leavesOnly && !leaf) ? html : assets
    if (document) url.searchParams.set('step', worker.step)
    const target = worker.origin + url.pathname + url.search
    const headers = { ...request.headers, host: new URL(worker.origin).host }
    get(target, { headers }, upstream => {
      trace.push({ worker: worker.name, path: url.pathname + url.search, status: upstream.statusCode })
      response.writeHead(upstream.statusCode, upstream.headers)
      upstream.pipe(response)
    }).on('error', error => response.destroy(error))
  })
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  try {
    const origin = `http://127.0.0.1:${server.address().port}`
    await run((html, assets, leavesOnly) => {
      route = { html, assets, leavesOnly, trace: [] }
      return { origin, trace: route.trace }
    })
  } finally {
    server.close()
    server.closeAllConnections()
    await once(server, 'close')
  }
}

async function snapshot() {
  await document.fonts.ready
  const resources = performance.getEntriesByType('resource')
  const cards = ['left', 'right'].map(name => {
    const span = document.getElementById(`rails-${name}`)
    const button = document.getElementById(name)
    const style = getComputedStyle(span)
    return { rails: span.className, react: button?.className, color: style.color,
      radius: style.borderRadius, image: style.backgroundImage }
  })
  const fonts = Array.from(document.fonts, face => `${face.family}:${face.status}`).sort()
  const winner = getComputedStyle(document.documentElement).getPropertyValue('--winner').trim()
  return {
    view: { cards, fonts, winner },
    bytes: resources.reduce((sum, entry) => sum + entry.transferSize, 0),
    ms: performance.now(),
  }
}

async function visit(page, route, mode, html, assets, scenario, record, label) {
  const { origin, trace } = route(html, assets, scenario === 'leaves')
  const response = await page.goto(`${origin}/identity?mode=${mode}&visit=${scenario}`)
  assert.equal(response.status(), 200)
  const missingEntry = scenario === 'cold' && !assets.covers.has(html.name)
  if (!missingEntry) await page.locator('button#right').waitFor()
  const { view, bytes, ms } = await page.evaluate(snapshot)
  assert.equal(trace[0].worker, html.name)
  const requests = trace.slice(1)
  const missing = requests.filter(item => item.status === 404).map(item => item.path).sort()
  assert.ok(requests.every(item => item.status === 200 || item.status === 404))
  const paths = requests.map(item => item.path).sort()
  const entry = path => /\.(css|js)$/.test(path)
  if (scenario === 'control') {
    assert.equal(paths.filter(entry).length, mode === 'combined' ? 2 : 3)
    assert.equal(paths.filter(path => !entry(path)).length, 4)
    assert.deepEqual(missing, [])
    assert.equal(view.winner, 'right')
    assert.deepEqual(view.cards.map(card => card.color), ['rgb(255, 0, 0)', 'rgb(0, 0, 255)'])
    assert.ok(view.cards.every(card => card.rails === card.react && card.radius === '7px'))
    assert.deepEqual(view.fonts, ['FlyrailLeft:loaded', 'FlyrailRight:loaded'])
    html.controls[mode] = { view, paths }
  } else {
    const control = html.controls[mode]
    if (scenario === 'warm') {
      assert.deepEqual(paths, [], 'The already cached assets should not reach either worker')
      assert.equal(bytes, 0)
    } else {
      assert.deepEqual(paths, missingEntry ? control.paths.filter(entry) : control.paths)
      for (const item of requests) {
        const local = scenario === 'leaves' && entry(item.path)
        assert.equal(item.worker, local ? html.name : assets.name)
      }
    }
    if (missingEntry) {
      assert.deepEqual(missing, paths)
      assert.equal(view.winner, '')
      assert.ok(view.cards.every(card => !card.react && card.image === 'none'))
    } else if (scenario === 'leaves' && !assets.covers.has(html.name)) {
      const absent = html.name === 'old' ? ['svg'] : ['svg', 'ttf']
      assert.deepEqual(missing.map(path => path.split('?')[0].split('.').at(-1)).sort(), absent)
      assert.ok(missing.some(path => path.endsWith('.svg?side=right')))
      if (html.name === 'new') assert.ok(missing.some(path => path.endsWith('.ttf?side=left')))
      assert.deepEqual(view.cards, control.view.cards)
      assert.equal(view.fonts.includes('FlyrailLeft:error'), html.name === 'new')
    } else {
      assert.deepEqual(missing, [])
      assert.deepEqual(view, control.view)
    }
  }
  record(label, { ms, bytes, requests: requests.length, missing, trace, view })
}

async function compare(browser, route, html, other, stage, record) {
  for (const mode of ['separate', 'combined']) {
    const prefix = `${stage} ${html.name} HTML ${mode}`
    if (stage === 'isolated') {
      const page = await browser.newPage()
      try {
        await visit(page, route, mode, html, html, 'control', record, `${prefix} control`)
        await visit(page, route, mode, html, other, 'warm', record, `${prefix} warm`)
      } finally {
        await page.close()
      }
    }
    for (const scenario of ['cold', 'leaves']) {
      const page = await browser.newPage()
      try {
        await visit(page, route, mode, html, other, scenario, record, `${prefix} ${scenario}`)
      } finally {
        await page.close()
      }
    }
  }
}

// Copy only immutable files, never a manifest or cache. Each worker still renders its own HTML.
async function retain(target, source) {
  const existing = new Set(await readdir(target.dir))
  let bytes = 0
  for (const name of await readdir(source.dir)) {
    if (existing.has(name)) continue
    const file = join(source.dir, name)
    await copyFile(file, join(target.dir, name))
    bytes += (await stat(file)).size
  }
  target.covers.add(source.name)
  return bytes
}

export async function rollout(browser, samples, withWorker, record) {
  return withIdentityTools(async (dir, library, font) => {
    const extraBytes = []
    for (let i = 0; i < samples; i++) {
      console.log(`Rolling releases ${i + 1}/${samples}`)
      const start = (name, step, run) => serveRelease(withWorker, join(dir, `${name}-${i}`), library,
        font, [step], (origin, root) => run({ name, step, origin, dir: join(root, 'public/assets'),
          covers: new Set([name]), controls: {} }))
      await start('old', 0, old => start('new', 9, next => withRouter(async route => {
        assert.notEqual(old.origin, next.origin)
        assert.notEqual(old.dir, next.dir)
        const compareBoth = async stage => {
          await compare(browser, route, old, next, stage, record)
          await compare(browser, route, next, old, stage, record)
        }
        await compareBoth('isolated')
        const onNew = await retain(next, old)
        await compareBoth('new retains old')
        const onOld = await retain(old, next)
        await compareBoth('both retain both')
        extraBytes.push({ onNew, onOld })
      })))
    }
    return { extraBytes }
  })
}
