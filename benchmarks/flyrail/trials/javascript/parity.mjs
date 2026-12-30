// node benchmarks/flyrail/trials/javascript/production.mjs --parity
import assert from 'node:assert/strict'
import { appendFileSync, existsSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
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

export async function compare(browser, generate) {
  const root = realpathSync(mkdtempSync(join(tmpdir(), 'flyrail-parity-')))
  try {
    generate(root, 12)
    const file = name => join(root, 'app/catalog', name)
    const put = (name, body) => writeFileSync(file(name), body)
    put('red.css', 'body { color: red }')
    put('blue.css', 'body { color: blue }')
    put('green.css', 'body { color: green }')
    put('observer.js', `import './red.css'; globalThis.effects = [getComputedStyle(document.body).color]`)
    put('state.js', `export let n = 0; export function inc(){ n++ }
      export function unused(){ throw new Error('unused export') }`)
    appendFileSync(file('index.js'), `
      import './observer.js'; import './blue.css'; import {n} from './state.js'
      globalThis.readState = () => n
      globalThis.loadDetails = () => import('./details.js')
      globalThis.effects.push('start')
      globalThis.fail = () => import('./failure.js')`)
    appendFileSync(file('details.js'), `
      import './green.css'; import {inc} from './state.js'; inc(); globalThis.effects.push('detail')`)
    put('failure.js', `globalThis.effects.push('failed'); throw new TypeError('bad panel')`)
    const run = origin => observe(browser, origin)
    const development = await publish(root, 'flyrail', run, 'development')
    assert.equal(existsSync(join(root, 'public/assets')), false)
    const production = await publish(root, 'flyrail', run)
    assert.deepEqual(production, development)
    const assets = join(root, 'public/assets')
    const maps = join(root, 'tmp/flyrail/maps')
    const files = readdirSync(assets, { recursive: true })
    assert.equal(existsSync(maps), process.env.PRIVATE_MAPS === '1')
    assert.ok(!files.some(name => name.endsWith('.map')))
    let mapped = false
    for (const name of files.filter(name => name.endsWith('.mjs'))) {
      const code = readFileSync(join(assets, name), 'utf8')
      assert.ok(!code.includes('sourceMappingURL='))
      if (process.env.PRIVATE_MAPS !== '1' || !code.includes('loadDetails')) continue
      const payload = JSON.parse(readFileSync(join(maps, name + '.map')))
      const prefix = code.slice(0, code.indexOf('loadDetails')).split('\n')
      const position = new SourceMap(payload).findEntry(prefix.length - 1, prefix.at(-1).length)
      assert.equal(position.originalSource, '/app/catalog/index.js')
      assert.ok(readFileSync(file('index.js'), 'utf8').split('\n')[position.originalLine].includes('loadDetails'))
      mapped = true
    }
    assert.equal(mapped, process.env.PRIVATE_MAPS === '1')
    console.log('Rails parity passed: React DOM, CSS order, live state, lazy effects and cached rejection')
  } finally { rmSync(root, { recursive: true, force: true }) }
}
