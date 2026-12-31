import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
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
    linkMs: navigation.serverTiming.find(entry => entry.name === 'links').duration,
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

// Outside the timings. First request another worker's links without rendering any HTML here.
async function race(page, worker, links) {
  const module = join(worker.root, 'app/roster/m2.module.css')
  const mixin = join(worker.root, 'app/accent.css')
  const affected = id => links.find(link => new URL(link).pathname.split(/[/,.]/).includes(`m${id}`))
  for (const [file, before, after, id] of [[module, '5rem', '6rem', 2], [mixin, '9px', '8px', 0]]) {
    const link = affected(id)
    const response = await fetch(link)
    assert.equal(response.status, 200)
    assert.match(response.headers.get('cache-control'), /immutable/)
    assert.ok((await response.text()).includes(`--module: ${id};`))
    await edit(file, before, after)
    const stale = await fetch(link)
    assert.equal(stale.status, 409)
    assert.equal(stale.headers.get('cache-control'), 'no-store')
    assert.equal(await stale.text(), '')
    await edit(file, after, before)
  }

  // Routing disables the browser cache. Hold every CSS request until both inputs have changed.
  let change
  await page.route(/\.css\?v=/, async route => {
    change ??= Promise.all([edit(module, '5rem', '6rem'), edit(mixin, '9px', '8px')])
    await change
    await route.continue()
  })
  const url = `${worker.origin}/roster?section=first`
  await page.goto(`${url}&visit=paused`)
  assert.ok(change)
  const old = await page.evaluate(inspect)
  assert.deepEqual(old.links, links)
  assert.equal(old.minimum, '80px')
  assert.equal(old.items[0][1], '9px')
  await page.goto(`${url}&visit=changed`)
  const current = await page.evaluate(inspect)
  assert.equal(current.minimum, '96px')
  assert.equal(current.items[0][1], '8px')
  assert.ok(!current.links.includes(affected(2)))
  assert.ok(!current.links.includes(affected(0)))
  // Once both snapshots have been displaced, do not put the new bytes under the original URL.
  await page.goto(`${url}&visit=evict`)
  assert.equal((await fetch(affected(0))).status, 409)
}

async function session(page, count, mode, options, withWorker, library, record) {
  const { layout, pageLocal, restart, compareVersions, references } = options
  const immutable = mode.endsWith('-versioned')
  const cached = new Set()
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
    const { ms, html, linkMs, links, order, items, winner, minimum } = await page.evaluate(inspect)
    const requests = responses.length
    const work = {}
    if (references) {
      // The same library and public paths must produce identical links in two unrelated roots,
      // including after both edits. Compare every link, not just how many requests were made.
      const key = `${mode.split('-')[0]} ${step}`
      const paths = links.map(link => link.slice(worker.origin.length))
      if (references.has(key)) assert.deepEqual(paths, references.get(key), key)
      else references.set(key, paths)
      if (mode.includes('-cached-')) {
        work.reads = Number(response.headers()['x-flyrail-reads'])
        work.digests = Number(response.headers()['x-flyrail-digests'])
        const reads = { cold: count + 2, overlap: newModules, local: 1, mixin: 1 }
        assert.equal(work.reads, reads[step] ?? 0, `${step}: source reads`)
        assert.equal(work.digests, expected, `${step}: module fingerprints`)
      }
    }
    if (immutable) {
      assert.ok(links.every(link => /\?v=[a-f0-9]{64}$/.test(link)))
      const misses = links.filter(link => !cached.has(link))
      assert.equal(requests, misses.length, `${step}: unexpected CSS traffic`)
      for (const link of misses) cached.add(link)
      if (step === 'local') assert.equal(requests, 1)
      if (step === 'mixin') assert.ok(requests > 0)
    } else {
      assert.equal(requests, links.length, `${step}: CSS response count`)
      if (urls.has(section)) assert.deepEqual(links, urls.get(section), `${step}: group URLs changed`)
    }
    if (!urls.has(section)) urls.set(section, links)
    assert.ok(ms > 0)
    assert.deepEqual(order, ids.map(String))
    assert.equal(winner, String(ids.at(-1)))
    assert.deepEqual(items, ids.map(id => [String(id), accent(id) ? radius : '7px']))
    if (ids[2] === 2) assert.equal(minimum, width)
    if (mode === 'separate') assert.equal(requests, count)
    if (mode.startsWith('combined')) assert.equal(links.length, 1)
    if (mode === 'adaptive') assert.ok(requests > 1 && requests < count)
    const compiled = responses.reduce((sum, r) => sum + r.compiled, 0)
    const bytes = responses.reduce((sum, r) => sum + r.bytes, 0)
    const validated = responses.filter(r => r.statusCode === 304).length
    assert.ok(responses.every(r => r.statusCode === (r.bytes ? 200 : 304)))
    assert.equal(compiled, expected, `${step}: unexpected rebuilds`)
    if (['return', 'repeat', 'freshB', 'freshA'].includes(step)) assert.equal(validated, requests)
    if (immutable) assert.equal(validated, 0)
    if (step === 'overlap' && !immutable) {
      const prior = new Set(urls.get('first'))
      assert.equal(validated, links.filter(link => prior.has(link)).length)
    }
    if (step === 'cold') assert.equal(validated, 0)
    if (step === 'local' && !immutable) assert.equal(validated, requests - 1)
    if (step === 'revisit' && !pageLocal && mode !== 'combined') assert.equal(validated, requests)
    const result = { ms, html, linkMs, sheets: links.length, requests, validated, compiled, bytes, ...work }
    if (!pageLocal) record(`${count} ${mode} ${step}`, result)
    return result
  }

  async function edits(worker) {
    // Choose a normal sized control, not the larger variant collection at the start of the page.
    await edit(join(worker.root, 'app/roster/m2.module.css'), '5rem', '6rem')
    width = '96px'
    const local = await visit(worker, 'local', 'first', 1)
    await edit(join(worker.root, 'app/accent.css'), '9px', '8px')
    radius = '8px'
    const mixin = await visit(worker, 'mixin', 'first', count / 5)
    // Only B's own consumers of the edited mixin have not already rebuilt on A.
    const pending = pages.second.filter(id => id >= count && accent(id)).length
    const revisit = await visit(worker, 'revisit', 'second', pending)
    return { local, mixin, revisit }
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
    const changes = compareVersions ? await edits(worker) : undefined
    const editMs = changes && changes.local.ms + changes.mixin.ms + changes.revisit.ms
    record(`${count} ${layout} ${mode}`, { visits, changes, editMs, ms: sum('ms'), bytes: sum('bytes'),
      linkMs: sum('linkMs'), requests: sum('requests'), validated: sum('validated'), compiled: sum('compiled') })
    return worker
  }, ...args)

  if (!restart) return
  // Shut the first process down, reuse only its origin and Chromium cache, and request B first.
  // A cold server must rebuild the bytes, yet every URL should validate against the prior ETag.
  await withWorker('scale', async worker => {
    assert.notEqual(worker.root, original.root)
    assert.equal(worker.origin, original.origin)
    if (immutable) return race(page, worker, urls.get('first'))
    await visit(worker, 'freshB', 'second', count)
    await visit(worker, 'freshA', 'first', newModules)
    await edits(worker)
  }, ...args, new URL(original.origin).port)
}

async function checkGraph(browser, withWorker, library) {
  const cases = await withWorker('graph', null, library)
  const page = await browser.newPage()
  try {
    for (const { label, css, styles, error } of cases) {
      if (error) continue
      const actual = await page.evaluate(({ css, styles }) => {
        const sheet = new CSSStyleSheet()
        sheet.replaceSync(css)
        document.adoptedStyleSheets = [sheet]
        document.body.replaceChildren()
        const result = {}
        for (const [selector, properties] of Object.entries(styles)) {
          const node = document.createElement(selector.startsWith('.') ? 'div' : selector)
          if (selector.startsWith('.')) node.className = selector.slice(1)
          document.body.append(node)
          const computed = getComputedStyle(node)
          result[selector] = Object.fromEntries(Object.keys(properties).map(key => [key, computed.getPropertyValue(key)]))
        }
        return result
      }, { css, styles })
      assert.deepEqual(actual, styles, label)
    }
  } finally {
    await page.close()
  }
  return { cases: cases.length, errors: cases.filter(c => c.error).length }
}

export async function adaptive(browser, samples, withWorker, values, record) {
  const compareVersions = Boolean(values.versioned || values.incremental || values.graph)
  const pageLocal = Boolean(values['page-local']) || compareVersions
  let modes = pageLocal ? ['combined', 'adaptive', 'local'] : ['separate', 'combined', 'adaptive']
  if (compareVersions) modes = ['combined', 'local', 'combined-versioned', 'local-versioned']
  if (values.incremental) {
    modes = ['combined-versioned', 'local-versioned', 'combined-cached-versioned', 'local-cached-versioned']
  }
  if (values.graph) {
    modes = ['combined-graph-versioned', 'local-graph-versioned',
      'combined-graph-cached-versioned', 'local-graph-cached-versioned']
  }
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
    const graph = values.graph && await checkGraph(browser, withWorker, library)
    const invalidation = values.incremental && JSON.parse(execFileSync(process.env.RUBY,
      [join(import.meta.dirname, 'invalidation.rb')], { encoding: 'utf8' }))
    for (let i = 0; i < samples; i++) {
      const order = [...modes.slice(i % modes.length), ...modes.slice(0, i % modes.length)]
      for (const count of sizes) {
        console.log(`Sample ${i + 1}/${samples}: ${count} modules at ${latency} ms, ${mbps || 'unlimited'} Mbps`)
        for (const layout of layouts) {
          const references = (values.incremental || values.graph) && new Map()
          for (const mode of order) {
            let checkWorker = compareVersions ? mode.endsWith('-versioned') : mode === 'local'
            if (references) checkWorker = mode.includes('-cached-')
            const restart = checkWorker && i === 0
            const page = await browser.newPage()
            try {
              const options = { latency, mbps, layout, pageLocal, restart, compareVersions, references }
              await session(page, count, mode, options, withWorker, library, record)
            } finally {
              await page.close()
            }
          }
        }
      }
    }
    return { compiler: 'rust', modes, layouts, sizes, latency, mbps, invalidation, graph }
  } finally {
    await rm(dir, { recursive: true, force: true })
  }
}
