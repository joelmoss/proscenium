import assert from 'node:assert/strict'
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { buildRust } from './run.mjs'

// Record what the browser requested, separately from the list the server said it covered.
async function observe(page, name, combined, cold) {
  const responses = []
  page.on('response', response => {
    if (response.request().resourceType() === 'stylesheet') responses.push(response)
  })
  if (name === 'board') {
    await page.addInitScript(() => {
      document.addEventListener('click', event => {
        if (event.target.closest('li button')) {
          const detail = getComputedStyle(document.documentElement).getPropertyValue('--winner').trim()
          performance.mark('open', { detail })
        }
      }, true)
      const observer = new MutationObserver(() => {
        const panel = document.querySelector('aside')
        if (!panel) return
        performance.mark('mounted', { detail: getComputedStyle(panel).borderTopColor })
        observer.disconnect()
      })
      observer.observe(document, { childList: true, subtree: true })
    })
  }
  return async () => {
    const { links, styles, winner, color, mounted, opened, eager, lazyStart, cssEnd } = await page.evaluate(() => ({
      links: Array.from(document.querySelectorAll('link[data-flyrail]'), link => ({
        url: link.href, paths: link.dataset.flyrail.split(' '),
      })),
      styles: document.querySelectorAll('style').length,
      winner: getComputedStyle(document.documentElement).getPropertyValue('--winner').trim(),
      color: performance.getEntriesByName('mounted')[0]?.detail,
      mounted: performance.getEntriesByName('mounted')[0]?.startTime,
      eager: performance.getEntriesByName('open')[0]?.detail,
      cssEnd: Math.max(...performance.getEntriesByType('resource')
        .filter(e => e.initiatorType === 'link' && !e.name.endsWith('/Details.module.css'))
        .map(e => e.responseEnd)),
      opened: performance.getEntriesByName('open')[0]?.startTime,
      lazyStart: performance.getEntriesByType('resource').find(e => e.name.endsWith('/Details.module.css'))?.startTime,
    }))
    assert.equal(styles, 0, 'JS injected a stylesheet')
    assert.deepEqual(responses.map(r => r.url()).sort(), links.map(l => l.url).sort())
    const misses = responses.flatMap(r => (r.headers()['x-flyrail-compiled'] || '').split(' ').filter(Boolean))
    assert.deepEqual(misses.sort(), cold ? links.flatMap(l => l.paths).sort() : [])
    assert.ok(cssEnd > 0)
    const metrics = { cssEnd }
    if (name === 'board') {
      assert.ok(lazyStart >= opened, 'Details stylesheet loaded before the first click')
      assert.equal(eager, 'Toolbar')
      assert.equal(color, 'rgb(124, 58, 237)', 'Unstyled first mount')
      assert.equal(winner, 'Details')
      metrics.lazyMs = mounted - opened
      assert.deepEqual(links.pop().paths, ['/app/board/Details.module.css'])
      assert.deepEqual(links.flatMap(l => l.paths), ['Board', 'Badge', 'Card', 'Column', 'Toolbar']
        .map(file => `/app/board/${file}.module.css`))
    } else {
      assert.equal(winner, 'illustration', 'Last registration must win the cascade')
      assert.equal(new Set(links.flatMap(l => l.paths)).size, 13)
    }
    assert.equal(links.length, combined ? 1 : name === 'board' ? 5 : 13)
    return { ...metrics, links }
  }
}

// Revalidate every link, as a browser with a cached copy would. Count actual miss identities,
// response bytes and 304s. The same URL must discover edits without a new HTML request.
async function edits(root, links, record) {
  const cached = new Map()
  async function fetchSheets(label, expected) {
    const start = performance.now()
    const results = await Promise.all(links.map(async ({ url, paths }) => {
      const old = cached.get(url)
      const response = await fetch(url, { headers: old ? { 'If-None-Match': old.etag } : {} })
      const body = await response.text()
      const etag = response.headers.get('etag')
      const changed = paths.filter(path => expected.includes(path))
      assert.equal(response.headers.get('x-flyrail-compiled'), changed.join(' '))
      assert.ok(etag)
      if (old && !changed.length) {
        assert.equal(response.status, 304)
        assert.equal(body, '')
        assert.equal(etag, old.etag)
      } else {
        assert.equal(response.status, 200)
        assert.notEqual(etag, old?.etag)
        cached.set(url, { etag, body })
      }
      return Buffer.byteLength(body)
    }))
    if (label) record(label, { ms: performance.now() - start, requests: links.length,
      bytes: results.reduce((sum, size) => sum + size, 0), compiled: expected.length })
    return links.map(({ url }) => cached.get(url).body).join('\n')
  }
  const original = await fetchSheets(null, [])
  assert.equal(await fetchSheets('unchanged', []), original)
  const printing = '/app/roster/printing.module.css'
  const slot = join(root, printing)
  await writeFile(slot, (await readFile(slot, 'utf8')).replace('5rem', '6rem'))
  const single = await fetchSheets('one edit', [printing])
  assert.equal(single, original.replace('5rem', '6rem'))
  await editMixin(root)
  const controls = links.flatMap(link => link.paths).filter(path => !path.endsWith('/session.module.css'))
  const shared = await fetchSheets('shared edit', controls)
  assert.equal(shared, single.replaceAll('border-radius: 7px', 'border-radius: 11px'))
  assert.equal(shared.match(/border-radius: 11px/g).length, 12)
  return original
}

async function editMixin(root) {
  const mixin = join(root, 'app/shared.css')
  await writeFile(mixin, (await readFile(mixin, 'utf8')).replace('7px', '11px'))
}

async function delayedPanel(browser, origin) {
  const page = await browser.newPage()
  page.setDefaultTimeout(8000)
  const gate = Promise.withResolvers()
  await page.route('**/Details.module.css', async route => {
    await gate.promise
    await route.continue()
  })
  try {
    await page.goto(`${origin}/board`)
    const waiting = page.waitForRequest('**/Details.module.css')
    const card = page.getByRole('button', { name: 'Design the billing export' })
    assert.equal(await card.evaluate(el => getComputedStyle(el).borderRadius), '11px')
    assert.equal(await page.getByLabel('Search tasks').evaluate(el => getComputedStyle(el).borderRadius), '11px')
    await card.click()
    await waiting
    await page.getByText('Loading details…').waitFor()
    assert.equal(await page.locator('aside').count(), 0)
    gate.resolve()
    await page.locator('aside').waitFor()
    assert.equal(await page.locator('aside button').evaluate(el => getComputedStyle(el).borderRadius), '11px')
    await page.locator('aside button').click()
    await page.getByRole('button', { name: 'Design the billing export' }).click()
    await page.locator('aside').waitFor()
    assert.equal(await page.locator('link[href$="/Details.module.css"]').count(), 1)
  } finally {
    gate.resolve()
    await page.close()
  }
}

export async function aggregate(browser, samples, withWorker, navigate, record) {
  const dir = await mkdtemp(join(tmpdir(), 'flyrail-'))
  try {
    const library = buildRust(dir)
    const modes = ['separate', 'combined']
    let standalone
    let expectedCSS
    for (let i = 0; i < samples; i++) {
      console.log(`Stylesheet comparison ${i + 1}/${samples}`)
      for (const mode of i % 2 ? modes.toReversed() : modes) {
        const combined = mode === 'combined'
        // Both pages start in a fresh worker. Otherwise the first page primes different amounts
        // of Rails and Ruby runtime work before the second page's HTML even arrives.
        for (const name of ['roster', 'board']) {
          await withWorker(mode, async ({ origin, root }) => {
            let roster
            for (const cold of [true, false]) {
              const result = await navigate(browser, origin, name, false, page => observe(page, name, combined, cold))
              const { links, lazyMs, cssEnd, ...metrics } = result
              const label = `${mode} ${name} ${cold ? 'cold' : 'warm'}`
              record(label, { ...metrics, sheets: links.length })
              record(`${label} HTML received`, { ms: metrics.html, requests: 1 })
              record(`${label} CSS received`, { ms: cssEnd, requests: links.length })
              if (name === 'board') record(`${label} lazy`, { ms: lazyMs, requests: 1 })
              else roster = links
            }
            if (name === 'roster') {
              if (combined) standalone = new URL(roster[0].url).pathname
              const css = await edits(root, roster, (label, result) => record(`${mode} ${label}`, result))
              expectedCSS ??= css
              assert.equal(css, expectedCSS, 'Different rules, class names or order between workers')
            } else if (i === 0) {
              await editMixin(root)
              await delayedPanel(browser, origin)
            }
          }, library)
        }
      }
    }
    // No prior registration, page request or shared cache on this worker.
    await withWorker('combined', async ({ origin }) => {
      const response = await fetch(origin + standalone)
      assert.equal(response.status, 200)
      assert.equal(response.headers.get('x-flyrail-compiled').split(' ').length, 13)
      assert.equal(await response.text(), expectedCSS)
    }, library)
    return { compiler: 'rust', modes }
  } finally {
    await rm(dir, { recursive: true, force: true })
  }
}
