import assert from 'node:assert/strict'
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { buildRust } from './run.mjs'

function entries(count, layout) {
  const fifth = count / 5
  const first = Array.from({ length: count }, (_, i) => i)
  let second
  if (layout === 'interleaved') {
    second = first.map(i => i % 5 < 3 ? i : count + 2 * Math.floor(i / 5) + i % 5 - 3)
  } else if (layout === 'shifted') {
    const unique = first.slice(fifth).map(i => count + i - fifth)
    second = [...unique.slice(0, 2 * fifth), ...first.slice(-fifth), ...unique.slice(2 * fifth)]
  } else {
    second = first.map(i => i >= 2 * fifth && i < 4 * fifth ? i + 3 * fifth : i)
  }
  return { first, second }
}

async function network(page, latency, mbps) {
  // Playwright routing would disable the HTTP cache. Observe actual network responses instead.
  const client = await page.context().newCDPSession(page)
  await client.send('Network.enable')
  await client.send('Network.emulateNetworkConditionsByRule', {
    offline: false,
    matchedNetworkConditions: [{ urlPattern: '', latency,
      downloadThroughput: mbps ? mbps * 125000 : -1, uploadThroughput: -1 }],
  })
  const responses = []
  client.on('Network.responseReceivedExtraInfo', ({ headers, statusCode }) => {
    const work = headers['x-flyrail-work'] ?? headers['X-Flyrail-Work']
    if (!work) return
    const [compiled, bytes] = work.split(',').map(Number)
    responses.push({ statusCode, compiled, bytes })
  })
  return responses
}

// Run in Chromium after load. Verify every local class, the winning global declaration and
// actual stylesheet order, not just the order of tags or the work claimed by the server.
function inspect() {
  const [navigation] = performance.getEntriesByType('navigation')
  const sheets = Array.from(document.styleSheets)
  const order = sheets.flatMap(sheet => Array.from(sheet.cssRules)
    .filter(rule => rule.selectorText === ':root').map(rule => rule.style.getPropertyValue('--winner').trim()))
  const items = Array.from(document.querySelectorAll('li'), item => {
    const style = getComputedStyle(item)
    return [style.getPropertyValue('--module').trim(), style.borderRadius]
  })
  return {
    ms: navigation.loadEventEnd, html: navigation.responseEnd,
    links: sheets.map(sheet => sheet.href), order, items,
    winner: getComputedStyle(document.documentElement).getPropertyValue('--winner').trim(),
    minimum: getComputedStyle(document.querySelector('li:nth-child(3)')).minInlineSize,
  }
}

async function edit(path, before, after) {
  const source = await readFile(path, 'utf8')
  assert.ok(source.includes(before), path)
  await writeFile(path, source.replace(before, after))
}

async function session(page, count, mode, options, withWorker, library, record) {
  const { layout, pageLocal, restart } = options
  const responses = await network(page, options.latency, options.mbps)
  const pages = entries(count, layout)
  const newModules = pages.second.filter(id => id >= count).length
  const accent = id => layout === 'interleaved' ? id % 5 === 0 : id < count / 5
  const urls = new Map()
  let width = '80px'
  let radius = '9px'
  async function visit(worker, step, section, expected) {
    const ids = pages[section]
    responses.length = 0
    const response = await page.goto(`${worker.origin}/roster?section=${section}&visit=${step}`)
    assert.equal(response.status(), 200)
    const { ms, html, links, order, items, winner, minimum } = await page.evaluate(inspect)
    const requests = links.length
    if (urls.has(section)) assert.deepEqual(links, urls.get(section), `${step}: group URLs changed`)
    else urls.set(section, links)
    assert.ok(ms > 0)
    assert.deepEqual(order, ids.map(String))
    assert.equal(winner, String(ids.at(-1)))
    assert.deepEqual(items, ids.map(id => [String(id), accent(id) ? radius : '7px']))
    if (ids[2] === 2) assert.equal(minimum, width)
    assert.equal(requests, responses.length, `${step}: CSS response count`)
    if (mode === 'separate') assert.equal(requests, count)
    if (mode === 'combined') assert.equal(requests, 1)
    if (mode === 'adaptive') assert.ok(requests > 1 && requests < count)
    const compiled = responses.reduce((sum, r) => sum + r.compiled, 0)
    const bytes = responses.reduce((sum, r) => sum + r.bytes, 0)
    const validated = responses.filter(r => r.statusCode === 304).length
    assert.ok(responses.every(r => r.statusCode === (r.bytes ? 200 : 304)))
    assert.equal(compiled, expected, `${step}: unexpected rebuilds`)
    if (['return', 'repeat', 'freshB', 'freshA'].includes(step)) assert.equal(validated, requests)
    if (step === 'overlap') {
      const prior = new Set(urls.get('first'))
      assert.equal(validated, links.filter(link => prior.has(link)).length)
    }
    if (step === 'cold') assert.equal(validated, 0)
    if (step === 'local') assert.equal(validated, requests - 1)
    if (step === 'revisit' && !pageLocal && mode !== 'combined') assert.equal(validated, requests)
    const result = { ms, html, requests, validated, compiled, bytes }
    if (!pageLocal) record(`${count} ${mode} ${step}`, result)
    return result
  }

  async function edits(worker) {
    // Choose a normal sized control, not the larger variant collection at the start of the page.
    await edit(join(worker.root, 'app/roster/m2.module.css'), '5rem', '6rem')
    width = '96px'
    await visit(worker, 'local', 'first', 1)
    await edit(join(worker.root, 'app/accent.css'), '9px', '8px')
    radius = '8px'
    await visit(worker, 'mixin', 'first', count / 5)
    // Only B's own consumers of the edited mixin have not already rebuilt on A.
    const pending = pages.second.filter(id => id >= count && accent(id)).length
    await visit(worker, 'revisit', 'second', pending)
  }

  const args = [library, mode, String(count), layout]
  const original = await withWorker('scale', async worker => {
    const cold = await visit(worker, 'cold', 'first', count)
    const overlap = await visit(worker, 'overlap', 'second', newModules)
    const back = await visit(worker, 'return', 'first', 0)
    if (!pageLocal) return edits(worker)

    const repeat = await visit(worker, 'repeat', 'second', 0)
    const visits = { cold, overlap, back, repeat }
    const sum = key => Object.values(visits).reduce((n, v) => n + v[key], 0)
    record(`${count} ${layout} ${mode}`, { visits, ms: sum('ms'), bytes: sum('bytes'),
      requests: sum('requests'), validated: sum('validated'), compiled: sum('compiled') })
    return worker
  }, ...args)

  if (!restart) return
  // Shut the first process down, reuse only its origin and Chromium cache, and request B first.
  // A cold server must rebuild the bytes, yet every URL should validate against the prior ETag.
  await withWorker('scale', async worker => {
    assert.notEqual(worker.root, original.root)
    assert.equal(worker.origin, original.origin)
    await visit(worker, 'freshB', 'second', count)
    await visit(worker, 'freshA', 'first', newModules)
    await edits(worker)
  }, ...args, new URL(original.origin).port)
}

export async function adaptive(browser, samples, withWorker, values, record) {
  const pageLocal = Boolean(values['page-local'])
  const modes = pageLocal ? ['combined', 'adaptive', 'local'] : ['separate', 'combined', 'adaptive']
  const layouts = pageLocal ? ['shared', 'shifted', 'interleaved'] : ['shared']
  const sizes = (values.modules ?? '100,250,500').split(',').map(Number)
  const latency = Number(values.latency ?? 20)
  const mbps = Number(values.mbps ?? 10)
  assert.ok(sizes.every(n => Number.isInteger(n) && n >= 15 && n <= 500 && n % 5 === 0),
    '--modules takes comma-separated multiples of five from 15 to 500')
  assert.ok(Number.isFinite(latency) && latency >= 0, '--latency must be nonnegative')
  assert.ok(Number.isFinite(mbps) && mbps >= 0, '--mbps must be nonnegative')
  const dir = await mkdtemp(join(tmpdir(), 'flyrail-'))
  try {
    const library = buildRust(dir)
    for (let i = 0; i < samples; i++) {
      const order = [...modes.slice(i % modes.length), ...modes.slice(0, i % modes.length)]
      for (const count of sizes) {
        console.log(`Sample ${i + 1}/${samples}: ${count} modules at ${latency} ms, ${mbps || 'unlimited'} Mbps`)
        for (const layout of layouts) {
          for (const mode of order) {
            const restart = mode === 'local' && i === 0
            const page = await browser.newPage()
            try {
              await session(page, count, mode, { latency, mbps, layout, pageLocal, restart },
                withWorker, library, record)
            } finally {
              await page.close()
            }
          }
        }
      }
    }
    return { compiler: 'rust', modes, layouts, sizes, latency, mbps }
  } finally {
    await rm(dir, { recursive: true, force: true })
  }
}
