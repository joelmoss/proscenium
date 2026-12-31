// node delivery.mjs /path/to/node_modules [components] [rounds]
// Use an installation of tippy.js and its @popperjs/core peer. No app files are modified.
import assert from 'node:assert/strict'
import { builds, install, modes, url } from './delivery-build.mjs'
import { coldPage, serve } from './transport.mjs'
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { gzipSync } from 'node:zlib'

const [, , modules, count = '1', rounds = '7'] = process.argv
assert(modules && Number.isInteger(+count) && +count > 0 && Number.isInteger(+rounds) && +rounds > 0)
const base = realpathSync(mkdtempSync(join(tmpdir(), 'flyrail-delivery-')))
const config = join(base, 'config.json')
const entry = 'app/main.js'
const components = Array.from({ length: +count }, (_, i) => i)

function setup() {
  install(base, modules)
  writeFileSync(config, JSON.stringify({ root: '.' }))
  mkdirSync(join(base, 'app'))
  writeFileSync(join(base, entry), `${components.map(i => `import {render as r${i}} from './card${i}.js'`).join('\n')}
    document.addEventListener('DOMContentLoaded', () => {
      ${components.map(i => `r${i}()`).join('\n')}
      performance.mark('ready')
    })`)
}

function build(version) {
  for (const i of components) {
    writeFileSync(join(base, `app/card${i}.js`), `import tippy from 'tippy.js'
      export function render() {
        const button = document.createElement('button')
        button.textContent = 'Card ${i}'
        document.body.append(button)
        tippy(button, {content: 'Tip ${i === 0 ? version : 0}', duration: 0})
      }`)
  }
  return builds(base, [entry])
}

// Only the edited card and its importer change. The package graph is immutable across both builds.
function prepare(files, mode, version) {
  const assets = new Map()
  const address = path => `/${mode}${path}`
  const paths = new Map([...files].map(([path]) => [path, address(path) +
    (version && [url(entry), url('app/card0.js')].includes(path) ? '?v=1' : '')]))
  for (const [path, source] of files) {
    const code = source.replace(/\/_flyrail\/[^'"`\s]+?\.mjs/g, target => {
      assert(paths.has(target), `Missing ${target}`)
      return paths.get(target)
    })
    assets.set(paths.get(path), gzipSync(code))
  }
  const hints = [...paths.values()].map(path => `<link rel="modulepreload" href="${path}">`).join('')
  const html = gzipSync(`<!doctype html><link rel="icon" href="data:,">${hints}<script type="module" src="${paths.get(url(entry))}"></script><body></body>`)
  return { assets, html }
}

async function measure({ browser, origin, select }, mode, latency, variants) {
  const page = await coldPage(browser, latency)
  const errors = []
  page.on('pageerror', error => errors.push(error.message))
  const results = {}
  try {
    for (const phase of ['cold', 'warm', 'edit']) {
      const version = Number(phase === 'edit')
      const stats = select(variants[version][mode])
      await page.mouse.move(1000, 600)
      await page.goto(`${origin}/?${phase}`)
      assert.deepEqual(errors, [])
      const observation = await page.evaluate(() => ({
        ready: performance.getEntriesByName('ready')[0]?.startTime,
        protocol: performance.getEntriesByType('navigation')[0].nextHopProtocol,
        cards: document.querySelectorAll('button').length
      }))
      assert.equal(observation.protocol, 'h2')
      assert.equal(observation.cards, +count)
      assert(observation.ready > 0)
      results[phase] = { ms: observation.ready, ...stats }
      await page.locator('button').first().hover()
      assert.equal(await page.getByRole('tooltip').textContent({ timeout: 3000 }), `Tip ${version}`)
      assert.deepEqual(errors, [])
    }
  } finally { await page.close() }
  return results
}

try {
  setup()
  const variants = [0, 1].map(version => {
    const outputs = build(version)
    return Object.fromEntries(modes.map(mode => [mode, prepare(outputs[mode], mode, version)]))
  })
  for (const mode of modes) {
    for (const [path, data] of variants[1][mode].assets) {
      if (variants[0][mode].assets.has(path)) assert(data.equals(variants[0][mode].assets.get(path)))
    }
  }
  await serve(base, transport => compare(transport, variants))
} finally {
  rmSync(base, { recursive: true, force: true })
}

async function compare(transport, variants) {
  console.log({ chromium: transport.browser.version(), components: +count, rounds: +rounds })
  for (const latency of [0, 50]) {
    const rows = Object.fromEntries(modes.map(mode => [mode, []]))
    for (let i = 0; i < +rounds; i++) {
      for (let j = 0; j < modes.length; j++) {
        const mode = modes[(i+j)%modes.length]
        rows[mode].push(await measure(transport, mode, latency, variants))
      }
    }
    for (const [mode, samples] of Object.entries(rows)) {
      for (const phase of ['cold', 'warm', 'edit']) {
        const values = samples.map(row => row[phase]).sort((a,b) => a.ms-b.ms)
        console.log(latency, mode, phase, values[Math.floor(values.length/2)])
      }
    }
  }
}
