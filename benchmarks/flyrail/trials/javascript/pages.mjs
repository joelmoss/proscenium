// node pages.mjs /path/to/node_modules [rounds] [scale]
// Reproduce the sizes and overlaps of three account screens, not the application's source.
import assert from 'node:assert/strict'
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { gzipSync } from 'node:zlib'
import { buildSync } from 'esbuild'
import { builds, compile, install, modes as strategies, url } from './delivery-build.mjs'
import { coldPage, serve } from './transport.mjs'

const [, , modules, rounds = '7', scale = '1'] = process.argv
assert(modules && [+rounds, +scale].every(n => Number.isInteger(n) && n > 0))
const base = realpathSync(mkdtempSync(join(tmpdir(), 'flyrail-pages-')))
const screens = { schedule: ['shared', 'dates', 'schedule'], hours: ['shared', 'dates', 'hours'], places: ['shared', 'places'] }
const entries = Object.keys(screens).map(name => `app/${name}.js`)
const modes = [...strategies, 'sections']
const panel = url('app/panel/index.js')
// JS/JSX, CSS Modules, SVG. The first JS file in each set is its index.
const sets = { shared: [95, 23, 8], dates: [3, 1, 0], schedule: [34, 14, 5], hours: [2, 0, 0], places: [10, 3, 6], panel: [30, 14, 4] }
const range = n => Array.from({ length: n }, (_, i) => i)
const put = (path, source) => writeFileSync(join(base, 'app', path), source)

// As in the other React trials, the host supplies one runtime. Flyrail does not convert CommonJS.
function host() {
  const { outputFiles } = buildSync({ stdin: { resolveDir: import.meta.dirname, contents: `
    import {createRoot} from 'react-dom/client'
    import {flushSync} from 'react-dom'
    import * as runtime from 'react/jsx-runtime'
    globalThis.ui = {runtime, render(id, elements) {
      const root = createRoot(document.getElementById(id))
      flushSync(() => root.render(elements))
    }}
    document.addEventListener('DOMContentLoaded', () => {
      const root = document.getElementById('root')
      import(root.dataset.entry)
    })` }, bundle: true, write: false, minify: true, define: { 'process.env.NODE_ENV': '"production"' } })
  return gzipSync(outputFiles[0].contents)
}

function generate(version) {
  for (const [name, sizes] of Object.entries(sets)) {
    const [files, css, icons] = sizes.map(n => n * scale)
    const leaves = range(files - 1)
    mkdirSync(join(base, 'app', name), { recursive: true })
    for (const i of leaves) {
      const label = `${name}-${i}`
      const edited = i === 0 && ((version >= 1 && name === 'schedule') || (version === 2 && name === 'shared'))
      if (i < css) put(`${name}/${i}.module.css`, `.label { --source: ${label}; padding-inline: ${i % 5}px }`)
      if (i < icons) put(`${name}/${i}.svg`, `<svg viewBox="0 0 16 16"><circle cx="8" cy="8" r="${i % 7 + 1}"/></svg>`)
      put(`${name}/${i}.jsx`, `
        ${i < css ? `import styles from './${i}.module.css'` : ''}
        ${i < icons ? `import Icon from './${i}.svg'` : ''}
        export default function Item() {
          return <span data-item="${label}" ${i < css ? 'className={styles.label}' : ''}>${i < icons ? '<Icon/>' : ''}${edited ? 'updated' : 'original'}</span>
        }`)
    }
    put(`${name}/index.js`, `${leaves.map(i => `import Item${i} from './${i}.jsx'`).join('\n')}
      export default function items() { return [${leaves.map(i => `Item${i}()`).join(',')}] }`)
  }
  for (const [name, sections] of Object.entries(screens)) {
    put(`${name}.js`, `import tippy from 'tippy.js'
      ${sections.map(section => `import ${section} from './${section}/index.js'`).join('\n')}
      ui.render('root', [${sections.map(section => `...${section}()`).join(',')}])
      const button = document.querySelector('button')
      tippy(button, {content: 'Details', duration: 0})
      ${name === 'schedule' ? `button.onclick = async () => {
        performance.mark('open')
        const {default: items} = await import('./panel/index.js')
        ui.render('panel', items())
        performance.mark('shown')
      }` : ''}
      performance.mark('ready')`)
  }
  const outputs = builds(base, entries)
  // Trial only: the sections share nothing but the pure adapter to the host React instance.
  // Link them independently. Never duplicate user modules across these boundaries.
  const sections = new Map([...outputs.hybrid].filter(([path]) =>
    entries.some(entry => path === url(entry)) || path.startsWith('/_flyrail/node_modules/')))
  for (const name of Object.keys(sets)) {
    for (const [path, code] of compile(base, 'group', [`app/${name}/index.js`])) {
      assert(path.startsWith(`/_flyrail/app/${name}/`) || path === url('app/runtime.js'))
      if (sections.has(path)) assert.equal(sections.get(path), code)
      sections.set(path, code)
    }
  }
  return { ...outputs, sections }
}

// Version each modified output and its importers, including parents of lazy imports.
// The fixture only emits literal Flyrail URLs. No dynamic edges other than the panel.
const specifier = /\/_flyrail\/[^'"`\s]+?\.mjs/g
function prepare(files, previous, version, runtime) {
  const changed = new Set()
  const parents = new Map()
  for (const [path, source] of files) {
    if (source !== previous?.files.get(path)) changed.add(path)
    for (const dep of source.match(specifier) ?? []) {
      assert(files.has(dep), `Missing ${dep}`)
      if (!parents.has(dep)) parents.set(dep, new Set())
      parents.get(dep).add(path)
    }
  }
  for (const path of changed) for (const parent of parents.get(path) ?? []) changed.add(parent)
  const address = path => changed.has(path) ? `${path}?v=${version}` : previous.address(path)
  const assets = new Map([['/react.js', runtime]])
  for (const [path, source] of files) {
    const data = gzipSync(source.replace(specifier, address))
    const old = previous?.assets.get(address(path))
    if (old) assert(data.equals(old))
    assets.set(address(path), data)
  }
  const pages = {}
  for (const entry of entries) {
    const eager = new Set([url(entry)])
    for (const path of eager) {
      for (const dep of files.get(path).match(specifier) ?? []) if (dep !== panel) eager.add(dep)
    }
    const hints = [...eager].map(path => `<link rel="modulepreload" href="${address(path)}">`).join('')
    const html = gzipSync(`<!doctype html><link rel="icon" href="data:,">
      <script defer src="/react.js"></script>${hints}
      <body><button>Open</button><main id="root" data-entry="${address(url(entry))}"></main><aside id="panel"></aside></body>`)
    pages[entry] = { html, assets }
  }
  return { files, address, assets, pages }
}

function check(sectionNames, version) {
  return sectionNames.map(name => ({ name, count: sets[name][0] * scale - 1,
    styles: sets[name][1] * scale, icons: sets[name][2] * scale,
    first: (version >= 1 && name === 'schedule') || (version === 2 && name === 'shared') ? 'updated' : 'original' }))
}

function observe(id) {
  const container = document.getElementById(id)
  const sections = new Map()
  for (const span of container.querySelectorAll('[data-item]')) {
    const label = span.dataset.item
    const name = label.split('-')[0]
    if (!sections.has(name)) sections.set(name, { name, count: 0, styles: 0, icons: 0, first: span.textContent })
    const state = sections.get(name)
    state.count++
    if (getComputedStyle(span).getPropertyValue('--source').trim() === label) state.styles++
    if (span.querySelector('svg circle')) state.icons++
  }
  return [...sections.values()]
}

async function navigate({ browser, origin, select }, variants, latency) {
  const page = await coldPage(browser, latency)
  const errors = []
  page.on('pageerror', error => errors.push(error.message))
  const results = {}
  try {
    for (const [phase, index, version] of [['cold', 0, 0], ['second', 1, 0], ['third', 2, 0], ['warm', 0, 0], ['localEdit', 0, 1], ['sharedEdit', 0, 2], ['revisit', 1, 2]]) {
      const target = variants[version].pages[entries[index]]
      const stats = select(target)
      await page.goto(`${origin}/?${phase}`)
      await page.waitForFunction(() => performance.getEntriesByName('ready').length, null, { timeout: 5000 })
      assert.deepEqual(errors, [])
      if (phase === 'warm') assert.equal(stats.requests, 0)
      const ms = await page.evaluate(() => performance.getEntriesByName('ready')[0].startTime)
      assert.equal(await page.evaluate(() => performance.getEntriesByType('navigation')[0].nextHopProtocol), 'h2')
      assert.deepEqual(await page.evaluate(observe, 'root'), check(Object.values(screens)[index], version))
      results[phase] = { ms, ...stats }
      await page.locator('button').hover()
      assert.equal(await page.getByRole('tooltip').textContent({ timeout: 3000 }), 'Details')
      if (phase === 'cold') {
        assert(!await page.evaluate(() => performance.getEntriesByType('resource').some(r => r.name.includes('/panel/'))))
        const lazy = select(target)
        await page.locator('button').click()
        await page.waitForFunction(() => performance.getEntriesByName('shown').length, null, { timeout: 5000 })
        assert.deepEqual(await page.evaluate(observe, 'panel'), check(['panel'], version))
        assert(lazy.requests > 0)
        results.lazy = { ms: await page.evaluate(() => performance.measure('panel', 'open', 'shown').duration), ...lazy }
      }
      assert.deepEqual(errors, [])
    }
  } finally { await page.close() }
  return results
}

try {
  install(base, modules)
  mkdirSync(join(base, 'app'))
  writeFileSync(join(base, 'config.json'), JSON.stringify({ root: '.', aliases: { 'react/jsx-runtime': '/app/runtime.js' } }))
  put('runtime.js', 'export const jsx = ui.runtime.jsx, jsxs = ui.runtime.jsxs, Fragment = ui.runtime.Fragment')
  const runtime = host()
  const variants = Object.fromEntries(modes.map(mode => [mode, []]))
  for (const version of [0, 1, 2]) {
    const outputs = generate(version)
    for (const mode of modes) variants[mode].push(prepare(outputs[mode], variants[mode].at(-1), version, runtime))
  }
  console.log('Files', modes.map(mode => [mode, variants[mode][0].files.size]))
  await serve(base, async transport => {
    console.log({ chromium: transport.browser.version(), rounds, scale })
    console.log('latency mode phase median_ms requests gzip_body_bytes')
    for (const latency of [0, 50]) {
      const rows = Object.fromEntries(modes.map(mode => [mode, []]))
      for (let i = 0; i < +rounds; i++) {
        for (let j = 0; j < modes.length; j++) {
          const mode = modes[(i + j) % modes.length]
          rows[mode].push(await navigate(transport, variants[mode], latency))
        }
      }
      for (const mode of modes) {
        for (const phase of Object.keys(rows[mode][0])) {
          const values = rows[mode].map(row => row[phase]).sort((a, b) => a.ms - b.ms)
          const { ms, requests, bytes } = values[Math.floor(values.length / 2)]
          console.log(latency, mode, phase, ms.toFixed(1), requests, bytes)
        }
      }
    }
  })
} finally { rmSync(base, { recursive: true, force: true }) }
