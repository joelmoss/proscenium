// node benchmarks/flyrail/trials/javascript/production.mjs --parity
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { appendFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, renameSync, rmSync, writeFileSync } from 'node:fs'
import { SourceMap } from 'node:module'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { publish } from './publish.mjs'

async function observe(browser, origin) {
  const page = await browser.newPage()
  page.setDefaultTimeout(5000)
  const errors = []
  page.on('pageerror', e => errors.push(e.message))
  page.on('response', r => { if (!r.ok()) errors.push(`${r.status()} ${r.url()}`) })
  try {
    await page.route('**/catalog', async route => {
      const response = await route.fetch()
      await route.fulfill({ response, headers: { ...response.headers(), 'Content-Security-Policy': "style-src 'self'" } })
    })
    await page.goto(`${origin}/catalog`)
    assert.deepEqual(errors, [])
    const snapshot = () => page.evaluate(() => ({
      html: document.querySelector('main').innerHTML,
      rows: [...document.querySelectorAll('button')].map(button => {
        const style = getComputedStyle(button)
        return [button.textContent, style.color, style.padding, style.getPropertyValue('--row').trim()]
      }),
      title: document.title, effects: [...globalThis.effects], state: globalThis.readState(),
      color: getComputedStyle(document.body).color
    }))
    const before = await snapshot()
    assert.equal(before.rows.length, 12)
    assert.deepEqual(before.rows[3], ['Item 3', 'rgb(33, 66, 99)', '3px', '3'])
    assert.deepEqual(before.effects, ['rgb(0, 0, 255)', 'start'])
    assert.equal(before.color, 'rgb(0, 0, 255)')
    await page.route('**/*.css', route => route.abort(), { times: 1 })
    const failed = await page.evaluate(() => globalThis.loadDetails().catch(error => error.message))
    assert.match(failed, /^Stylesheet failed:/)
    assert.deepEqual(await snapshot(), before)
    await page.getByRole('button', { name: 'Item 3', exact: true }).click()
    await page.waitForFunction(() => document.title === 'Details for 3')
    const after = await snapshot()
    assert.equal(after.state, 1)
    assert.equal(after.color, 'rgb(0, 128, 0)')
    const failures = await page.evaluate(async () => {
      const first = await globalThis.fail().catch(error => error)
      const second = await globalThis.fail().catch(error => error)
      return [first.name, first.message, first === second, globalThis.effects]
    })
    assert.deepEqual(failures, ['TypeError', 'bad panel', true, ['rgb(0, 0, 255)', 'start', 'detail', 'failed']])
    assert.deepEqual(errors, [])
    return { before, after, failures }
  } finally { await page.close() }
}

function trace(code, map, offset) {
  const prefix = code.slice(0, offset).split('\n')
  const entry = new SourceMap(map).findEntry(prefix.length - 1, prefix.at(-1).length)
  return [entry.originalSource, entry.originalLine, entry.originalColumn]
}

// Read the live index and check it against its immutable copy, its maps and the public files.
function readIndex(maps, assets) {
  const latest = readFileSync(join(maps, 'latest.json'), 'utf8')
  const index = JSON.parse(latest)
  assert.deepEqual(Object.keys(index), ['build', 'assets'])
  assert.match(index.build, /^[0-9a-f]{64}$/)
  assert.equal(readFileSync(join(maps, 'builds', `${index.build}.json`), 'utf8'), latest)
  for (const [name, file] of Object.entries(index.assets)) {
    assert.ok(existsSync(join(assets, name)), name)
    const digest = createHash('sha256').update(readFileSync(join(maps, file))).digest('hex')
    assert.equal(file, `${digest}.map`)
  }
  return index
}

export async function compare(browser, generate) {
  const enabled = process.env.PRIVATE_MAPS === '1'
  const root = realpathSync(mkdtempSync(join(tmpdir(), 'flyrail-parity-')))
  try {
    generate(root, 12)
    const file = name => join(root, 'app/catalog', name)
    const put = (name, body) => writeFileSync(file(name), body)
    put('red.css', 'body { color: red }')
    put('blue.css', 'body { color: blue }')
    put('green.css', '/* lazy */\n  body { color: green }')
    put('twin.css', 'body { color: green }')
    put('twin.js', `import './twin.css'; export const twin = true`)
    put('row3.module.css', '/* row */\n  .item { --row: 3; padding: 3px; color: #214263 }')
    put('index.css', '/* grid */\n  main { display: grid; grid-template-columns: repeat(4, 1fr) }')
    // The page never loads this one. It gives the published stylesheet group a second member.
    mkdirSync(join(root, 'app/extra'))
    writeFileSync(join(root, 'app/extra/index.css'), '/* extra */\n\n    aside { display: flex }')
    put('observer.js', `import './red.css'; globalThis.effects = [getComputedStyle(document.body).color]`)
    put('state.js', `export let n = 0; export function inc(){ n++ }
      export function unused(){ throw new Error('unused export') }`)
    appendFileSync(file('index.js'), `
      import './observer.js'; import './blue.css'; import {n} from './state.js'
      globalThis.readState = () => n
      globalThis.loadDetails = () => import('./details.js')
      globalThis.loadTwin = () => import('./twin.js')
      globalThis.effects.push('start')
      globalThis.fail = () => import('./failure.js')
      globalThis.trail = [() => import('./details.js'), () => import('./failure.js'), 'map-tail']`)
    appendFileSync(file('details.js'), `
      import './green.css'; import {inc} from './state.js'; inc(); globalThis.effects.push('detail')`)
    put('failure.js', `globalThis.effects.push('failed'); throw new TypeError('bad panel')`)
    const run = origin => observe(browser, origin)
    const development = await publish(root, 'flyrail', run, 'development')
    await publish(root, 'flyrail', async origin => {
      const page = await browser.newPage()
      try {
        await page.goto(`${origin}/catalog`)
        await page.waitForFunction(() => globalThis.readState)
        const unchanged = await page.evaluate(async () => {
          const read = globalThis.readState
          await globalThis.loadDetails()
          for (const header of ['X-Fragment', 'X-Fragments']) {
            const response = await fetch('/catalog', { headers: { [header]: 'panel' } })
            const doc = new DOMParser().parseFromString(await response.text(), 'text/html')
            const entry = doc.querySelector('script[type=module][src]')
            await import(entry.src)
            if (globalThis.readState !== read || read() !== 1) return false
          }
          return true
        })
        assert.ok(unchanged, 'A fragment evaluated the entry twice')
      } finally { await page.close() }
    }, 'development')
    await publish(root, 'flyrail', run, 'development', ['--group'])
    assert.equal(existsSync(join(root, 'public/assets')), false)
    const assets = join(root, 'public/assets')
    const maps = join(root, 'tmp/flyrail/maps')
    const production = await publish(root, 'flyrail', async origin => {
      const result = await run(origin)
      const urls = readdirSync(assets, { recursive: true }).filter(name => /\.(mjs|css)$/.test(name))
        .map(name => `/assets/${name}.map`)
      for (const url of [...urls, '/tmp/flyrail/maps/latest.json', '/assets/latest.json']) {
        assert.ok(!(await fetch(origin + url)).ok, url)
      }
      return result
    })
    assert.deepEqual(production, development)
    // Boot a fresh worker without the build directory or another precompile.
    const moved = `${root}-relocated`
    renameSync(root, moved)
    try {
      const served = await publish(moved, 'flyrail', run, 'production', ['--serve-only'])
      assert.deepEqual(served, development)
      assert.deepEqual(await publish(moved, 'flyrail', run, 'development'), development)
    } finally { renameSync(moved, root) }
    const files = readdirSync(assets, { recursive: true })
    assert.equal(existsSync(maps), enabled)
    assert.ok(!files.some(name => name.endsWith('.map')))
    assert.ok(!readFileSync(join(assets, '.manifest.json'), 'utf8').includes('.map"'))
    for (const name of files.filter(name => name.endsWith('.css'))) {
      assert.ok(!readFileSync(join(assets, name), 'utf8').includes('sourceMappingURL='), name)
    }
    const index = enabled && readIndex(maps, assets)
    const twins = files.filter(name => name.endsWith('.css') &&
      readFileSync(join(assets, name), 'utf8').trim() === 'body{color:green}')
    assert.equal(twins.length, 2)
    const mapFor = (build, name) => JSON.parse(readFileSync(join(maps, build.assets[`/${name}`]), 'utf8'))
    let mapped = false
    let tail
    for (const name of files.filter(name => name.endsWith('.mjs'))) {
      const code = readFileSync(join(assets, name), 'utf8')
      assert.ok(!code.includes('sourceMappingURL='))
      if (!enabled || !code.includes('loadDetails')) continue
      const payload = mapFor(index, name)
      const prefix = code.slice(0, code.indexOf('loadDetails')).split('\n')
      const position = new SourceMap(payload).findEntry(prefix.length - 1, prefix.at(-1).length)
      assert.equal(position.originalSource, '/app/catalog/index.js')
      assert.ok(readFileSync(file('index.js'), 'utf8').split('\n')[position.originalLine].includes('loadDetails'))
      // The stylesheet loader and both versioned URLs precede this string on the same line.
      const offset = code.indexOf('map-tail') - 1
      const line = code.slice(code.lastIndexOf('\n', offset) + 1, offset)
      assert.ok(line.includes('Stylesheet failed: '))
      assert.ok(line.match(/import\(["'`]\.\.\/[0-9a-f]{64}\//g)?.length >= 2)
      const source = readFileSync(file('index.js'), 'utf8')
      const original = source.slice(0, source.indexOf('map-tail') - 1).split('\n')
      const expected = ['/app/catalog/index.js', original.length - 1, original.at(-1).length]
      assert.deepEqual(trace(code, payload, offset), expected)
      tail = { name, code, offset, expected }
      mapped = true
    }
    assert.equal(mapped, enabled)
    if (enabled) {
      // Expected positions of the selectors above, wherever a published sheet includes them.
      const rules = [
        [/\.[\w-]+\s*\{\s*--row:\s*3;/, ['/app/catalog/row3.module.css', 1, 2]],
        [/main\s*\{/, ['/app/catalog/index.css', 1, 2]],
        [/aside\s*\{/, ['/app/extra/index.css', 2, 4]]
      ]
      const origins = twins.map(name => trace(readFileSync(join(assets, name), 'utf8'), mapFor(index, name), 0))
      assert.deepEqual(origins.sort(), [['/app/catalog/green.css', 1, 2], ['/app/catalog/twin.css', 0, 0]])
      const found = rules.map(() => 0)
      let grouped = false
      for (const name of files.filter(name => name.endsWith('.css'))) {
        const code = readFileSync(join(assets, name), 'utf8')
        const payload = mapFor(index, name)
        const hits = rules.map(([pattern, expected], i) => {
          const offset = code.search(pattern)
          if (offset < 0) return false
          assert.deepEqual(trace(code, payload, offset), expected, name)
          found[i]++
          return true
        })
        grouped ||= hits[1] && hits[2]
      }
      assert.ok(found.every(Boolean), `Unmapped rules: ${found}`)
      assert.ok(grouped, 'Missing the published stylesheet group')

      // A comment moves every original line but no public byte. Both builds stay readable.
      put('index.js', `// Comment\n${readFileSync(file('index.js'), 'utf8')}`)
      await publish(root, 'flyrail', () => {})
      assert.deepEqual(readdirSync(assets, { recursive: true }).sort(), files.toSorted())
      const next = readIndex(maps, assets)
      assert.notEqual(next.build, index.build)
      assert.deepEqual(Object.keys(next.assets), Object.keys(index.assets))
      const previous = JSON.parse(readFileSync(join(maps, 'builds', `${index.build}.json`), 'utf8'))
      assert.deepEqual(previous, index)
      const [source, line, column] = tail.expected
      assert.deepEqual(trace(tail.code, mapFor(previous, tail.name), tail.offset), tail.expected)
      assert.deepEqual(trace(tail.code, mapFor(next, tail.name), tail.offset), [source, line + 1, column])

      // Turning maps off changes no public file. It drops the live index and keeps old builds.
      process.env.PRIVATE_MAPS = '0'
      try {
        await publish(root, 'flyrail', () => {})
      } finally { process.env.PRIVATE_MAPS = '1' }
      assert.deepEqual(readdirSync(assets, { recursive: true }).sort(), files.toSorted())
      assert.equal(existsSync(join(maps, 'latest.json')), false)
      assert.deepEqual(readdirSync(join(maps, 'builds')).sort(),
        [index, next].map(({ build }) => `${build}.json`).sort())
    }
    console.log('Rails parity passed: React DOM, CSS order, live state, lazy effects and cached rejection')
  } finally { rmSync(root, { recursive: true, force: true }) }
}
