import assert from 'node:assert/strict'
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { buildRust } from './run.mjs'

const modes = ['separate', 'combined', 'adaptive']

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
    requests: sheets.length, order, items,
    winner: getComputedStyle(document.documentElement).getPropertyValue('--winner').trim(),
    minimum: getComputedStyle(document.querySelector('li:nth-child(3)')).minInlineSize,
  }
}

async function edit(path, before, after) {
  const source = await readFile(path, 'utf8')
  assert.ok(source.includes(before), path)
  await writeFile(path, source.replace(before, after))
}

async function session(page, worker, count, mode, options, record) {
  const responses = await network(page, options.latency, options.mbps)
  const fifth = count / 5
  const first = Array.from({ length: count }, (_, i) => i)
  const second = first.map(i => i >= 2 * fifth && i < 4 * fifth ? i + 3 * fifth : i)
  let width = '80px'
  let radius = '9px'
  async function visit(step, section, ids, expected) {
    responses.length = 0
    const response = await page.goto(`${worker.origin}/roster?section=${section}&visit=${step}`)
    assert.equal(response.status(), 200)
    const { ms, html, requests, order, items, winner, minimum } = await page.evaluate(inspect)
    assert.ok(ms > 0)
    assert.deepEqual(order, ids.map(String))
    assert.equal(winner, String(ids.at(-1)))
    assert.deepEqual(items, ids.map(id => [String(id), id < fifth ? radius : '7px']))
    assert.equal(minimum, width)
    assert.equal(requests, responses.length, `${step}: CSS response count`)
    if (mode === 'separate') assert.equal(requests, count)
    if (mode === 'combined') assert.equal(requests, 1)
    if (mode === 'adaptive') assert.ok(requests > 1 && requests < count)
    const compiled = responses.reduce((sum, r) => sum + r.compiled, 0)
    const bytes = responses.reduce((sum, r) => sum + r.bytes, 0)
    const validated = responses.filter(r => r.statusCode === 304).length
    assert.ok(responses.every(r => r.statusCode === (r.bytes ? 200 : 304)))
    assert.equal(compiled, expected, `${step}: unexpected rebuilds`)
    if (step === 'return' || (step === 'revisit' && mode !== 'combined')) assert.equal(validated, requests)
    if (step === 'overlap' && mode !== 'combined') assert.ok(validated > 0 && validated < requests)
    if (step === 'cold') assert.equal(validated, 0)
    if (step === 'local') assert.equal(validated, requests - 1)
    record(`${count} ${mode} ${step}`, { ms, html, requests, validated, compiled, bytes })
  }

  await visit('cold', 'first', first, count)
  await visit('overlap', 'second', second, 2 * fifth)
  await visit('return', 'first', first, 0)
  // Choose a normal sized control, not the larger variant collection at the start of the page.
  await edit(join(worker.root, 'app/roster/m2.module.css'), '5rem', '6rem')
  width = '96px'
  await visit('local', 'first', first, 1)
  await edit(join(worker.root, 'app/accent.css'), '9px', '8px')
  radius = '8px'
  await visit('mixin', 'first', first, fifth)
  // Both changes affect the other page too. A stale page-sized cache must not mask them.
  await visit('revisit', 'second', second, 0)
}

export async function adaptive(browser, samples, withWorker, values, record) {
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
        for (const mode of order) {
          await withWorker('scale', async worker => {
            const page = await browser.newPage()
            try {
              await session(page, worker, count, mode, { latency, mbps }, record)
            } finally {
              await page.close()
            }
          }, library, mode, String(count))
        }
      }
    }
    return { compiler: 'rust', modes, sizes, latency, mbps }
  } finally {
    await rm(dir, { recursive: true, force: true })
  }
}
