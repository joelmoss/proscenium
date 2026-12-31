// Load the separate-module output in Chromium, from a complete split build and then compiling each
// module on its first request. The graph is synthetic and requests are intercepted: no server.
import assert from 'node:assert/strict'
import { execFileSync, spawnSync } from 'node:child_process'
import { existsSync, mkdtempSync, mkdirSync, readFileSync, readdirSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { SourceMap } from 'node:module'
import { tmpdir } from 'node:os'
import { dirname, join, relative, resolve, sep } from 'node:path'
import { chromium } from 'playwright'

const base = realpathSync(mkdtempSync(join(tmpdir(), 'flyrail-split-')))
const bin = resolve(import.meta.dirname, '../../../../tmp/flyrail-js/release', process.platform === 'win32' ? 'flyrail-js.exe' : 'flyrail-js')
const origin = 'http://flyrail.test'
const urlFor = logical => `/_flyrail/${logical}.mjs`
const entry = 'app/main.js'

const site = {
  'app/main.js': `import './styles/base.css'
    import * as state from './state.js'
    import { count, increment } from './state.js'
    import { ready } from './ready.js'
    import settings from '/data/settings.rjs'
    export { state, increment, ready, settings }
    export let phase = 'starting'
    export function setPhase(value) { phase = value }
    export const readCount = () => count
    export const again = () => import('./state.js')
    export const one = (name = 'one') => import(\`./lazy/\${name}.js\`)
    export const two = () => {
      const target = \`/app/lazy/\${'two'}.js\`
      return import(target)
    }
    export const throws = () => import('./failures/throws.js')
    export const rejects = () => import('./failures/rejects.js')
    export const missing = () => import('/data/missing.rjs')
    increment()
    evaluations.push('main')
    phase = 'ready'`,
  'app/state.js': `export let count = 0
    export function increment() { count++ }
    evaluations.push('state')`,
  'app/ready.js': `evaluations.push('ready:start')
    export const ready = await new Promise(done => setTimeout(() => done('ready'), 10))
    evaluations.push('ready:end')`,
  'app/lazy/one.js': `import '../styles/shared.css'
    import './one.css'
    import styles, { panel } from './one.module.css'
    import * as state from '../state.js'
    import { count, increment } from '../state.js'
    import * as main from '../main.js'
    export { state, main, panel }
    export const color = getComputedStyle(document.body).color
    export const classes = [styles.panel, styles.active]
    export const readCount = () => count
    export const nested = () => import((\`./nested.js\`))
    export const awaited = await Promise.resolve('awaited')
    increment()
    evaluations.push('one')`,
  'app/lazy/nested.js': `import '../styles/shared.css'
    import './nested.css'
    import * as state from 'shared-state'
    import { count, increment } from 'shared-state'
    export { state }
    export const readCount = () => count
    export const parent = (dir = 'lazy') => import(\`../\${dir}/one.js\`)
    increment()
    evaluations.push('nested')`,
  'app/lazy/two.js': `import '../styles/shared.css'
    import './two.css'
    import tone from '@scope/tone'
    import { view } from './view.jsx'
    import messages from 'proscenium/i18n'
    if (messages.en.title !== 'Two' || messages.en.userNames[0].firstName !== 'Ada') throw Error('bad locales')
    if (view.type !== 'aside' || view.props.children !== 'OK') throw Error('bad JSX')
    import settings from '/data/settings.rjs'
    import * as state from '../state.js'
    export { count as total } from '../state.js'
    export { tone, settings, state }
    export const late = () => import('/data/late.rjs')
    state.increment()
    evaluations.push('two')`,
  // These match main.js's template. Compiling either fails: nothing resolves bun:test.
  'app/lazy/one.test.js': `import { test } from 'bun:test'; test('one', () => {})`,
  'app/lazy/deep/two.spec.js': `import { test } from 'bun:test'; test('two', () => {})`,
  'app/lazy/view.jsx': `import Icon from './icon.svg'
    const svg = Icon()
    if (svg !== Icon() || svg.type !== 'svg' || svg.props.className !== 'test' ||
      svg.props.children[0].props.children !== '{literal} & safe' ||
      svg.props.children[1].props['xlink:href'] !== '#local') throw Error('bad SVG')
    export const view = <aside>OK</aside>`,
  'app/lazy/icon.svg': `<svg class="test" xmlns:xlink="http://www.w3.org/1999/xlink">
    <title>{literal} &amp; safe</title>
    <use xlink:href="#local"/>
  </svg>`,
  'app/runtime.js': `export function jsx(type, props) { return {type, props} }
    export { jsx as jsxs }`,
  'app/bad.svg': '<svg><g></svg>',
  'group/a.js': `import { n, inc } from './shared.js'; export { n, inc }
    export { open } from './private.js'`,
  'group/private.js': `import './setup.js'
    export function open() { return import('./lazy.js') }`,
  'group/setup.js': `globalThis.setupCount = (globalThis.setupCount || 0) + 1`,
  'group/b.js': `export { n, inc } from './relay.js'`,
  'group/relay.js': `export { n, inc } from './shared.js'`,
  'json/main.js': `import obj, {label, nested, "x-y" as extra} from './object.json'
    import list from './list.json'
    import {version} from './package.json'
    globalThis.jsonResult = [label, Object.hasOwn(obj, '__proto__'), obj.__proto__, list[0],
      Object.is(list[1], -0), obj.nested === nested, extra, obj.default, Object.keys(obj), version]`,
  'json/object.json': '{"label":"old","__proto__":42,"nested":{"a":0},"default":1,"x-y":2,"label":"café"}',
  'json/package.json': '{"version":"1.2.3","irrelevant":"unused-json-marker"}',
  'json/list.json': '["example",-0]',
  'json/bad.json': '[1,]',
  'resources/main.js': `import raw from './brand.svg'
    import component from './brand.jsx'
    import settings from '../data/settings.rjs?lang=en'
    import messages, {en} from 'proscenium/i18n'
    export const read = async lang => {
      const locale = await import(\`./locale-\${lang}.json\`)
      if (lang === 'en') await import(\`./messages.\${lang}.js\`)
      return [raw, component().type, settings.theme, messages.en === en, locale.title]
    }`,
  'resources/brand.jsx': `export {default} from './brand.svg'`,
  'resources/brand.svg': '<svg><title>{danger()}</title></svg>',
  'resources/locale-en.json': '{"title":"English"}',
  'resources/locale-fr.json': '{"title":"French"}',
  'resources/locale-old/x.json': 'nested JSON must not be discovered',
  'resources/messages.test.js': `import 'bun:test'`,
  'resources/messages.en.js': `export default 'hello'`,
  'resources/unrelated.json': 'invalid JSON should never be loaded',
  'shared/first.js': `import { increment } from './counter.js'; increment()`,
  'shared/second.js': `export { value } from './counter.js'`,
  'shared/all.js': `import * as ns from './counter.js'; globalThis.all = ns`,
  'shared/lazy.js': `export const load = () => import('./counter.js')`,
  'shared/counter.js': `evaluations.push('counter')
    export let value = 0
    export function increment() { value++ }
    export function unused() { return 'dead shared function' }
    export const observed = evaluations.push('initializer')`,
  'effects/main.js': `import './before.js'; import './common.js'; import './after.js'`,
  'effects/before.js': `evaluations.push('before')`,
  'effects/common.js': `evaluations.push('common')`,
  'effects/after.js': `evaluations.push('after')`,
  'effects/other.js': `import './common.js'; import './last.js'`,
  'effects/last.js': `evaluations.push('last')`,
  'group/shared.js': `export { n, inc } from './store.js'`,
  'group/store.js': `export let n=1; export function inc(){n++}
    export function unused(){return 'unused sentinel'}`,
  'group/lazy.js': `import './a.css'; import styles from './b.module.css'
    import './observe.js'; import './c.css'; export const key=styles.box`,
  'group/observe.js': `globalThis.mid=getComputedStyle(document.body).color`,
  'group/a.css': `body{color:red}`,
  'group/b.module.css': `.box{color:blue} :global(body){color:green}`,
  'group/c.css': `body{color:purple}`,
  'maps/root.js': `import { read } from './child.jsx'; export const result = read()`,
  'maps/child.jsx': `export const dead = 123;
    export function read() {
      return ['😀', 'child-marker']
    }`,
  'maps/async.js': `export const open = () => import('./root.js')
    export const label = 'async-marker'`,
  'order/main.js': `import './red.css'; import './view.jsx'
    const local = process => { process.env.NODE_ENV = 'local'; return process.env.NODE_ENV }
    if (process.env.NODE_ENV !== 'production') { globalThis.deadGuardMarker = true }
    if ('production' === process.env.NODE_ENV) { globalThis.liveGuard = true }
    else { globalThis.deadGuardMarker = true }
    if (false) { globalThis.deadGuardMarker = true } else { globalThis.liveGuard &&= true }
    if (process.env.NODE_ENV === 'development') { var hoisted = deadGuardMarker(), another = 1 }
    globalThis.hoisted = [hoisted, another]
    function numeric() { if (process.env.NODE_ENV === 'production') { return 1 } return 2 }
    function flag() { if (process.env.NODE_ENV !== 'production') { return true } return false }
    globalThis.guards = [numeric(), flag()]
    function kept() { function unused() { return process.env.NODE_ENV } return 1 }
    globalThis.erased = [false && proscenium.env.LABEL, true || process.env.NODE_ENV, kept()]
    const scoped = proscenium => proscenium.env.LABEL
    globalThis.constants = [proscenium.env.RAILS_ENV, proscenium.env.NODE_ENV,
      proscenium.env.PRECOMPILED, proscenium.env.LABEL, proscenium.env.MISSING === undefined,
      scoped({env: {LABEL: 'local'}})]
    globalThis.modes = [process.env.NODE_ENV, local({env:{NODE_ENV:'local'}}), 'process.env.NODE_ENV']`,
  'order/view.jsx': `import './blue.css'; export const view = <aside/>`,
  'order/red.css': 'body {color:red}',
  'order/blue.css': 'body {color:blue}',
  'order/runtime.js': `globalThis.seen = getComputedStyle(document.body).color
    export function jsx(type, props) { return {type, props} }`,
  'discovery/main.js': `export { label } from './parts/static.test.js'
    export const direct = () => import('./parts/direct.spec.js')
    export const load = name => import(\`./parts/\${name}.js\`)
    export const spec = name => import(\`./parts/\${name}.spec.js\`)`,
  'discovery/parts/static.test.js': `export const label = 'static'`,
  'discovery/parts/direct.spec.js': `export const label = 'direct'`,
  'discovery/parts/plain.js': `export const label = 'plain'`,
  'discovery/parts/latest.js': `export const label = 'latest'`,
  'discovery/parts/one.test.js': `import { test } from 'bun:test'; test('one', () => {})`,
  'discovery/parts/one_test.js': `import { test } from 'bun:test'; test('one', () => {})`,
  'discovery/parts/one_spec.js': `import { test } from 'bun:test'; test('one', () => {})`,
  'cycle/a.js': `export { check } from './b.js'`,
  'cycle/b.js': `import * as root from './a.js'; export const check = x => x === root`,
  'config/locales/a.yml': 'en:\n  title: One\n  user_names:\n    - first-name: Ada\n',
  'config/locales/b.yml': 'en:\n  title: Two\n',
  'config/locales/nested/skip.yml': 'en:\n  title: Internal\n',
  'app/common.js': `import('./legacy.js')`,
  'app/legacy.js': `module.exports = 3`,
  'app/options.js': `import('./state.js', { with: { type: 'json' } })`,
  'app/computed.js': `export const load = name => import(name)
    export const joined = (base, name) => import(base + name)
    export const hosted = name => import(\`${origin}/data/\${name}.rjs?v=2\`)`,
  'app/concat.js': `export const load = name => import('./lazy/' + name + '.js')`,
  'app/alias.js': `const dir = './lazy/', path = dir + 'one.js'; export const load = () => import(path)`,
  'app/shadow.js': `const path = \`./lazy/\${'one'}.js\`; export const load = path => import(path)`,
  'app/mutable.js': `let path = \`./lazy/\${'one'}.js\`; export const load = () => import(path)`,
  'app/multiple.js': `export const load = (a,b) => import(\`./lazy/\${a}/\${b}.js\`)`,
  'app/externals.js': `import React from 'react'
    export const load = () => import('react/dom')
    export const data = () => import('/current.rjs?locale=en')
    export const source = import.meta.url`,
  'app/failures/throws.js': `evaluations.push('throws')
    throw new Error('synthetic failure')`,
  'app/failures/rejects.js': `evaluations.push('rejects')
    await Promise.reject(new Error('synthetic rejection'))`,
  'app/styles/reset.css': 'body { --mark: reset; color: rgb(1, 0, 0) }',
  'app/styles/base.css': '@import "./reset.css"; body { --mark: base; color: rgb(2, 0, 0) }',
  'app/styles/shared.css': 'body { --mark: shared; color: rgb(3, 0, 0) }',
  'app/lazy/one.css': 'body { --mark: one; color: rgb(4, 0, 0) }',
  'app/lazy/one.module.css': `.panel { --mark: panel; color: rgb(5, 0, 0) }
    .active { composes: panel; --mark: active; color: rgb(6, 0, 0) }`,
  'app/lazy/nested.css': 'body { --mark: nested; color: rgb(7, 0, 0) }',
  'app/lazy/two.css': 'body { --mark: two; color: rgb(8, 0, 0) }',
  'node_modules/@scope/tone/package.json': '{"module":"./index.js"}',
  'node_modules/@scope/tone/index.js': `export default 'tone'`,
  'app/fragile.js': `export const broken = () => import('./broken.js')
    export const state = () => import('./state.js')`,
  'app/broken.js': '/* never closed',
  'app/unresolved.js': `export const load = () => import('./absent.js')`,
  'config.json': '{"root":".","aliases":{"shared-state":"/app/state.js","react/jsx-runtime":"/app/runtime.js"},"external":["react/dom","react"]}',
}

const remote = {
  '/data/settings.rjs': `evaluations.push('settings'); export default { theme: 'dark' }`,
  '/data/late.rjs': `evaluations.push('late'); export default 'late'`,
}

const eager = ['app/main.js', 'app/state.js', 'app/ready.js', 'app/styles/base.css']
const oneFiles = ['app/lazy/one.js', 'app/lazy/one.css', 'app/lazy/one.module.css', 'app/styles/shared.css']
const nestedFiles = ['app/lazy/nested.js', 'app/lazy/nested.css']
const twoFiles = ['app/lazy/two.js', 'app/lazy/two.css', 'app/lazy/view.jsx', 'app/lazy/icon.svg',
  'app/runtime.js', 'node_modules/@scope/tone/index.js', '@proscenium/i18n']
const failureFiles = ['app/failures/throws.js', 'app/failures/rejects.js']
const graph = [...eager, ...oneFiles, ...nestedFiles, ...twoFiles, ...failureFiles]

for (const [path, content] of Object.entries(site)) {
  const file = join(base, 'site', path)
  mkdirSync(dirname(file), { recursive: true })
  writeFileSync(file, content)
}
writeFileSync(join(base, 'outside.js'), 'export default 1')

function compile(mode, logical, dir, config = join(base, 'site/config.json')) {
  const result = spawnSync(bin, [mode, config, logical, dir], { encoding: 'utf8', timeout: 30_000 })
  if (result.error) throw result.error
  assert.equal(result.signal, null, `${mode} ${logical} stopped`)
  return result
}

function directory(name) {
  const dir = join(base, name)
  mkdirSync(dir)
  return dir
}

const list = dir => readdirSync(dir, { recursive: true, withFileTypes: true })
  .filter(file => file.isFile())
  .map(file => `/${relative(dir, join(file.parentPath, file.name)).split(sep).join('/')}`)
  .sort()

function emitted(result, logical) {
  assert.equal(result.status, 0, `${logical}: ${result.stderr}`)
  assert.equal(result.stdout.trimEnd(), urlFor(logical))
}

// Both loaders return the module's text, or nothing when it cannot be served.
function splitLoader(dir) {
  return pathname => existsSync(join(dir, pathname)) ? readFileSync(join(dir, pathname), 'utf8') : undefined
}

function demandLoader(dir, config) {
  const compiled = new Map()
  const failures = []
  function load(pathname) {
    if (!compiled.has(pathname)) {
      const logical = pathname.slice('/_flyrail/'.length, -'.mjs'.length)
      const result = compile('module', logical, dir, config)
      if (result.status !== 0) {
        failures.push({ logical, stderr: result.stderr })
        return
      }
      emitted(result, logical)
      compiled.set(pathname, readFileSync(join(dir, pathname), 'utf8'))
      // The compiler must not emit a dependency before the browser asks for it.
      assert.deepEqual(list(dir), [...compiled.keys()].sort())
    }
    return compiled.get(pathname)
  }
  return { load, compiled, failures }
}

async function visit(browser, load, logical, check) {
  const page = await browser.newPage()
  const requests = []
  const errors = []
  page.on('pageerror', error => errors.push(error.message))
  await page.route('**/*', async route => {
    const url = new URL(route.request().url())
    const pathname = decodeURIComponent(url.pathname)
    requests.push(pathname + url.search)
    if (url.origin !== origin) {
      errors.push(`unexpected origin ${url.origin}`)
      return route.abort()
    }
    if (pathname === '/') {
      return route.fulfill({ contentType: 'text/html', body: `<!doctype html><link rel="icon" href="data:,">
        <script>globalThis.evaluations = []</script>
        <script type="module" src="${urlFor(logical)}"></script><body></body>` })
    }
    let body = remote[pathname]
    try {
      if (/^\/_flyrail\/.+\.mjs$/.test(pathname)) body = load(pathname)
    } catch (error) {
      errors.push(error.message)
    }
    if (body === undefined) return route.fulfill({ status: 404, contentType: 'text/plain', body: 'unavailable' })
    return route.fulfill({ contentType: 'text/javascript', body })
  })
  // Every request since the last call, so a repeated or early one fails the step that made it.
  function requested(logicals, others = []) {
    assert.deepEqual(errors, [])
    assert.deepEqual(requests.splice(0).sort(), [...logicals.map(urlFor), ...others].sort())
  }
  try {
    await page.goto(origin)
    // Joins the script's own load, waits for its top-level await and reports its failure.
    await page.evaluate(async url => { await import(url) }, urlFor(logical))
      .catch(cause => { throw new Error([...errors, cause.message].join('\n'), { cause }) })
    await check(page, requested)
    assert.deepEqual(errors, [])
  } finally {
    await page.close()
  }
}

const evaluations = page => page.evaluate(() => globalThis.evaluations)
const marks = page => page.evaluate(() => [...document.styleSheets, ...document.adoptedStyleSheets]
  .flatMap(sheet => [...sheet.cssRules])
  .map(rule => rule.style?.getPropertyValue('--mark').trim()).filter(Boolean))
const color = page => page.evaluate(() => getComputedStyle(document.body).color)

async function exercise(page, requested) {
  const url = urlFor(entry)
  requested(eager, ['/', '/data/settings.rjs'])
  assert.equal(await page.evaluate(async url => {
    const main = await import(url)
    return main.one('../state').then(() => false, error => error instanceof TypeError)
  }, url), true)
  requested([])
  const log = ['state', 'ready:start', 'settings', 'ready:end', 'main']
  const sheets = ['reset', 'base']
  // A sibling of the awaiting module runs before it settles; the importer runs after.
  assert.deepEqual(await evaluations(page), log)
  assert.deepEqual(await marks(page), sheets)
  assert.equal(await color(page), 'rgb(2, 0, 0)')
  assert.deepEqual(await page.evaluate(async ([url, stateUrl]) => {
    const main = await import(url)
    return {
      ready: main.ready, phase: main.phase, theme: main.settings.theme, count: main.readCount(),
      same: main.state === await main.again() && main.state === await import(stateUrl),
    }
  }, [url, urlFor('app/state.js')]), { ready: 'ready', phase: 'ready', theme: 'dark', count: 1, same: true })
  requested([])

  const one = await page.evaluate(async url => {
    const main = await import(url)
    const [one, repeat] = await Promise.all([main.one(), main.one()])
    const element = document.body.appendChild(document.createElement('p'))
    element.className = one.classes[0]
    const panel = getComputedStyle(element).color
    element.className = one.classes[1]
    const active = getComputedStyle(element).color
    main.setPhase('changed')
    return {
      same: one === repeat && one.state === main.state && one.main === main,
      counts: [main.readCount(), one.readCount(), main.state.count], phase: one.main.phase,
      awaited: one.awaited, color: one.color, panel, active,
      scoped: one.panel === one.classes[0] && one.panel !== 'panel' && one.classes[1].split(' ').includes(one.panel),
    }
  }, url)
  assert.deepEqual(one, {
    same: true, counts: [2, 2, 2], phase: 'changed', awaited: 'awaited', color: 'rgb(4, 0, 0)',
    panel: 'rgb(5, 0, 0)', active: 'rgb(6, 0, 0)', scoped: true,
  })
  requested(oneFiles)
  log.push('one')
  sheets.push('shared', 'one', 'panel', 'active')
  assert.deepEqual(await evaluations(page), log)
  assert.deepEqual(await marks(page), sheets)

  assert.deepEqual(await page.evaluate(async url => {
    const main = await import(url)
    const one = await main.one()
    const nested = await one.nested()
    return {
      same: nested.state === main.state && await nested.parent() === one,
      counts: [main.readCount(), one.readCount(), nested.readCount()],
    }
  }, url), { same: true, counts: [3, 3, 3] })
  requested(nestedFiles)
  log.push('nested')
  sheets.push('nested')
  assert.deepEqual(await evaluations(page), log)
  assert.deepEqual(await marks(page), sheets)
  assert.equal(await color(page), 'rgb(7, 0, 0)')

  assert.deepEqual(await page.evaluate(async url => {
    const main = await import(url)
    const two = await main.two()
    const before = two.total
    main.increment()
    const one = await main.one()
    const nested = await one.nested()
    return {
      same: two.state === main.state && two.settings === main.settings, tone: two.tone, before,
      counts: [main.readCount(), one.readCount(), nested.readCount(), two.total],
    }
  }, url), { same: true, tone: 'tone', before: 4, counts: [5, 5, 5, 5] })
  requested(twoFiles)
  log.push('two')
  sheets.push('two')
  assert.deepEqual(await evaluations(page), log)
  // The shared sheet stays where its first importer put it.
  assert.deepEqual(await marks(page), sheets)
  assert.equal(await color(page), 'rgb(8, 0, 0)')

  assert.equal(await page.evaluate(async url => {
    const two = await (await import(url)).two()
    return (await two.late()).default
  }, url), 'late')
  requested([], ['/data/late.rjs'])
  log.push('late')

  assert.deepEqual(await page.evaluate(async url => {
    const main = await import(url)
    const failure = load => load().then(() => 'loaded', error => error)
    const results = []
    for (const load of [main.throws, main.rejects]) {
      const first = await failure(load)
      results.push([first.message, first === await failure(load)])
    }
    results.push((await failure(main.missing)) instanceof TypeError)
    return { results, count: main.readCount(), usable: (await main.one()).readCount() }
  }, url), {
    results: [['synthetic failure', true], ['synthetic rejection', true], true], count: 5, usable: 5,
  })
  requested(failureFiles, ['/data/missing.rjs'])
  log.push('throws', 'rejects')
  assert.deepEqual(await evaluations(page), log)
  assert.deepEqual(await marks(page), sheets)
}

// A lazy module that does not compile fails its own import and leaves the page working.
async function exerciseBroken(page, requested) {
  requested(['app/fragile.js'], ['/'])
  assert.deepEqual(await page.evaluate(async url => {
    const fragile = await import(url)
    const rejected = await fragile.broken().then(() => false, error => error instanceof TypeError)
    return { rejected, count: (await fragile.state()).count }
  }, urlFor('app/fragile.js')), { rejected: true, count: 0 })
  requested(['app/broken.js', 'app/state.js'])
}

function rejects(mode, logical, message) {
  const result = compile(mode, logical, directory(`rejected-${mode}-${logical.replace(/\W/g, '-')}`))
  assert.notEqual(result.status, 0, `${mode} accepted ${logical}`)
  if (message) assert.ok(result.stderr.includes(message), result.stderr)
}

// The application process loads the library once. It needs neither a compiler subprocess nor
// a disk cache. Compare its return values with the entire prebuilt graph, then edit one source.
function inProcess(split) {
  const script = `
    config, output, *entries = ARGV
    compiler = Proscenium::Flyrail::Compiler.new(config)
    entries.each_slice(5).map do |group|
      Thread.new do
        group.each do |entry|
          code = compiler.compile(entry)
          abort "different: #{entry}" unless code.b == File.binread(File.join(output, '_flyrail', "#{entry}.mjs"))
        end
      end
    end.each(&:value)
    root = File.dirname(config)
    Dir.mkdir(File.join(root, '.proscenium'))
    marker = File.join(root, '.proscenium/installing')
    File.write(marker, '')
    begin
      compiler.compile('app/state.js')
      abort 'ignored installation in progress'
    rescue Proscenium::Flyrail::Compiler::Failure => e
      raise unless e.message.include?('installation in progress')
    ensure
      File.delete(marker)
    end
    begin
      compiler.compile('app/unresolved.js')
      abort 'accepted missing module'
    rescue Proscenium::Flyrail::Compiler::Failure => e
      raise unless e.message.include?('./absent.js')
    end
    File.write(File.join(root, 'app/absent.js'), 'export default 1')
    abort 'stale resolution' unless compiler.compile('app/unresolved.js').include?('absent.js.mjs')
    begin
      compiler.compile('app/legacy.js')
      abort 'accepted CommonJS'
    rescue Proscenium::Flyrail::Compiler::Failure => e
      raise unless e.message.include?('FLYRAIL001')
    end
    File.write(File.join(File.dirname(config), 'app/state.js'), "export const updated = 72")
    abort 'stale module' unless compiler.compile('app/state.js').include?('72')
    locales = File.join(File.dirname(config), 'config/locales/b.yml')
    File.write(locales, "en: [")
    begin
      compiler.compile('@proscenium/i18n')
      abort 'accepted malformed locale'
    rescue Proscenium::Flyrail::Compiler::Failure => e
      raise unless e.message.include?('b.yml')
    end
    File.write(locales, "en: {title: Changed}")
    abort 'stale locale' unless compiler.compile('@proscenium/i18n').include?('Changed')
    File.write(config, '{bad config')
    begin
      Proscenium::Flyrail::Compiler.new(config)
      abort 'accepted invalid config'
    rescue Proscenium::Flyrail::Compiler::Failure => e
      raise unless e.message.include?('line 1')
    end
  `
  execFileSync('bundle', ['exec', 'ruby', '-rproscenium/flyrail/compiler', '-e', script,
    join(base, 'site/config.json'), split, ...graph])
}

async function grouped(browser) {
  const config = join(base, 'site/config.json')
  const dir = directory('grouped')
  const entries = ['group/a.js', 'group/b.js']
  execFileSync(bin, ['group', config, dir, ...entries])
  const files = list(dir)
  assert.deepEqual(files, [...entries, 'group/shared.js', 'group/lazy.js'].map(urlFor).sort())
  const load = splitLoader(dir)
  assert.ok(!load(urlFor('group/shared.js')).includes('unused sentinel'))
  const script = `
    config = ARGV.shift
    compiler = Proscenium::Flyrail::Compiler.new(config)
    shared = %w[shared/first.js shared/second.js]
    [[], ['shared/all.js'], [], ['shared/lazy.js'], []].each do |extra|
      entries = shared + extra
      warm = compiler.group(*entries)
      abort 'stale shared namespace' unless warm == Proscenium::Flyrail::Compiler.new(config).group(*entries)
    end
    initial = compiler.group(*ARGV)
    abort 'warm mismatch' unless initial == compiler.group(*ARGV)
    puts JSON.generate(initial)
    root = File.dirname(config)
    verify = lambda do |*entries|
      result = compiler.group(*entries)
      abort 'stale group' unless result == Proscenium::Flyrail::Compiler.new(config).group(*entries)
      result
    end
    File.write(File.join(root,'group/store.js'), 'export let n=2;export function inc(){n++}')
    abort 'stale JS' if verify.call(*ARGV) == initial
    before = verify.call(*ARGV)
    signed = Proscenium::Flyrail::Compiler.new(JSON.generate(root: root, signing_key: 'test'))
    css = -> { signed.stylesheet('/group/lazy.js') }
    original = css.call
    abort 'missing lazy style' unless original.include?('body')
    File.write(File.join(root,'group/c.css'), 'body{color:orange}')
    abort 'stale CSS' if verify.call(*ARGV) == before
    fresh = Proscenium::Flyrail::Compiler.new(JSON.generate(root: root, signing_key: 'test'))
    abort 'stale entry stylesheet' unless css.call != original && css.call == fresh.stylesheet('/group/lazy.js')
    verify.call(*ARGV, 'group/store.js')
    verify.call(*ARGV)
    initial = verify.call('app/main.js')
    sheet = File.join(root,'app/styles/reset.css')
    locale = File.join(root,'config/locales/c.yml')
    originals = File.read(sheet)
    File.write(sheet, originals.sub('reset','other'))
    updated = verify.call('app/main.js')
    abort 'stale imported CSS' if updated == initial
    File.write(locale, 'en: {title: Added}')
    abort 'missing locale' if updated == verify.call('app/main.js')
    File.write(locale, 'en: {title: Other}')
    verify.call('app/main.js')
    File.delete(locale)
    File.write(sheet, originals)
    abort 'stale after removal' unless initial == verify.call('app/main.js')
    File.write(File.join(root,'app/lazy/extra.js'), 'export default 2')
    abort 'missing lazy candidate' unless verify.call('app/main.js').key?('/_flyrail/app/lazy/extra.js.mjs')
    File.delete(File.join(root,'app/lazy/extra.js'))
    verify.call('app/main.js')
  `
  const ruby = JSON.parse(execFileSync('bundle', ['exec', 'ruby', '-rproscenium/flyrail/compiler',
    '-e', script, config, ...entries]))
  assert.deepEqual(ruby, Object.fromEntries(files.map(path => [path, load(path)])))
  await visit(browser, load, entries[0], async (page, requested) => {
    requested([entries[0], 'group/shared.js'], ['/'])
    assert.equal(await page.evaluate(() => globalThis.setupCount), 1)
    const state = await page.evaluate(async ([a, b]) => {
      const first = await import(a)
      const second = await import(b)
      first.inc()
      return [second.n, first.inc === second.inc, document.styleSheets.length]
    }, entries.map(urlFor))
    assert.deepEqual(state, [2, true, 0])
    requested([entries[1]])
    const result = await page.evaluate(async url => {
      const {key} = await (await import(url)).open()
      return [mid, getComputedStyle(document.body).color, document.styleSheets.length, key.startsWith('box_')]
    }, urlFor(entries[0]))
    assert.deepEqual(result, ['rgb(0, 128, 0)', 'rgb(128, 0, 128)', 2, true])
    requested(['group/lazy.js'])
  })
}

function mapped() {
  const dir = directory('maps')
  const config = join(base, 'site/maps.json')
  writeFileSync(config, JSON.stringify({root: '.', source_maps: true}))
  execFileSync(bin, ['group', config, dir, 'maps/async.js'])
  for (const [output, source, marker] of [
    ['maps/root.js', 'maps/child.jsx', 'child-marker'],
    ['maps/async.js', 'maps/async.js', 'async-marker'],
  ]) {
    const code = splitLoader(dir)(urlFor(output))
    const payload = JSON.parse(Buffer.from(code.split('base64,').at(-1), 'base64'))
    const prefix = code.slice(0, code.indexOf(marker) - 1).split('\n')
    const entry = new SourceMap(payload).findEntry(prefix.length - 1, prefix.at(-1).length)
    const original = site[source].slice(0, site[source].indexOf(marker) - 1).split('\n')
    assert.deepEqual([entry.originalSource, entry.originalLine, entry.originalColumn],
      [`/${source}`, original.length - 1, original.at(-1).length])
    assert.ok(payload.sourcesContent.includes(site[source]))
  }
}

// Templates skip test files. Literal imports, and templates that name the marker, still reach them.
async function discovery(browser) {
  const entry = 'discovery/main.js'
  const config = join(base, 'site/config.json')
  const lazy = ['direct.spec', 'latest', 'plain'].map(name => `discovery/parts/${name}.js`)
  const split = directory('discovery-split')
  emitted(compile('split', entry, split), entry)
  assert.deepEqual(list(split), [entry, 'discovery/parts/static.test.js', ...lazy].map(urlFor).sort())
  const group = directory('discovery-group')
  execFileSync(bin, ['group', config, group, entry])
  assert.deepEqual(list(group), list(split))
  const demand = demandLoader(directory('discovery-demand'))
  for (const load of [splitLoader(split), splitLoader(group), demand.load]) {
    await visit(browser, load, entry, async page => {
      assert.deepEqual(await page.evaluate(async url => {
        const main = await import(url)
        const label = promise => promise.then(module => module.label, error => error.name)
        return {
          explicit: [main.label, await label(main.direct()), await label(main.spec('direct'))],
          found: [await label(main.load('plain')), await label(main.load('latest'))],
          skipped: await Promise.all(['static.test', 'direct.spec', 'one.test', 'one_test', 'one_spec']
            .map(name => label(main.load(name)))),
        }
      }, urlFor(entry)), {
        explicit: ['static', 'direct', 'direct'],
        found: ['plain', 'latest'],
        skipped: Array(5).fill('TypeError'),
      })
    })
  }
  assert.deepEqual(demand.failures, [])
}

// The browser resolves a URL that only exists at run time. No file is compiled for it.
async function runtime(browser) {
  for (const mode of ['group', 'split', 'module']) {
    for (const entry of ['app/computed.js', 'app/shadow.js']) {
      const dir = directory(`runtime-${mode}-${entry.replace(/\W/g, '-')}`)
      if (mode === 'group') execFileSync(bin, [mode, join(base, 'site/config.json'), dir, entry])
      if (mode === 'split') emitted(compile(mode, entry, dir), entry)
      const load = mode === 'module' ? demandLoader(dir).load : splitLoader(dir)
      await visit(browser, load, entry, async (page, requested) => {
        requested([entry], ['/'])
        const late = name => page.evaluate(async ([url, name, origin]) => {
          const main = await import(url)
          const args = {
            load: [`${origin}/data/late.rjs?v=1&q=a%20b`],
            joined: [`${origin}/data/`, 'late.rjs'],
            hosted: ['late'],
          }
          return (await main[name](...args[name])).default
        }, [urlFor(entry), name, origin])
        assert.equal(await late('load'), 'late')
        requested([], ['/data/late.rjs?v=1&q=a%20b'])
        if (entry === 'app/shadow.js') return
        assert.equal(await late('joined'), 'late')
        assert.equal(await late('hosted'), 'late')
        requested([], ['/data/late.rjs', '/data/late.rjs?v=2'])
      })
      assert.deepEqual(list(dir).filter(path => path.endsWith('.mjs')), [urlFor(entry)])
    }
  }
}

let browser
try {
  const split = directory('split')
  emitted(compile('split', entry, split), entry)
  assert.deepEqual(list(split).filter(path => path.endsWith('.mjs')), graph.map(urlFor).sort())

  rejects('split', 'app/fragile.js', 'app/broken.js')
  rejects('split', 'app/common.js', '/app/common.js -> /app/legacy.js: FLYRAIL001')
  const external = directory('external')
  emitted(compile('split', 'app/externals.js', external), 'app/externals.js')
  const body = splitLoader(external)(urlFor('app/externals.js'))
  for (const term of ['"react"', '"react/dom"', '"/current.rjs?locale=en"', 'import.meta.url']) {
    assert.ok(body.includes(term), body)
  }
  for (const mode of ['split', 'module']) {
    rejects(mode, 'app/unresolved.js', './absent.js')
    rejects(mode, '../outside.js')
    rejects(mode, 'app/concat.js', 'computed dynamic import')
    rejects(mode, 'app/alias.js', 'computed dynamic import')
    rejects(mode, 'app/mutable.js', 'computed dynamic import')
    rejects(mode, 'app/multiple.js', 'computed dynamic import')
    rejects(mode, 'app/options.js', 'import options')
    rejects(mode, 'app/bad.svg', 'app/bad.svg')
  }

  mapped()
  browser = await chromium.launch()
  await grouped(browser)
  for (const extra of ['', 'all', 'lazy']) {
    const dir = directory(`shared-${extra}`)
    const entries = ['shared/first.js', 'shared/second.js']
    if (extra) entries.push(`shared/${extra}.js`)
    execFileSync(bin, ['group', join(base, 'site/config.json'), dir, ...entries])
    const load = splitLoader(dir)
    assert.equal(load(urlFor('shared/counter.js')).includes('dead shared function'), !!extra)
    await visit(browser, load, entries[0], async page => {
      assert.deepEqual(await page.evaluate(async ([second, extra]) => {
        const counter = await import(second)
        const entry = extra && await import(extra)
        const ns = entry && (entry.load ? await entry.load() : globalThis.all)
        return [counter.value, evaluations, ns?.unused() ?? null]
      }, entries.slice(1).map(urlFor)), [1, ['counter', 'initializer'], extra ? 'dead shared function' : null])
    })
  }
  for (const mode of ['group', 'split']) {
    const dir = directory(`json-${mode}`)
    const args = mode === 'group' ? [dir, 'json/main.js'] : ['json/main.js', dir]
    execFileSync(bin, [mode, join(base, 'site/config.json'), ...args])
    await visit(browser, splitLoader(dir), 'json/main.js', async page => {
      assert.deepEqual(await page.evaluate(() => globalThis.jsonResult),
        ['café', true, 42, 'example', true, true, 2, 1, ['label', '__proto__', 'nested', 'default', 'x-y'], '1.2.3'])
      if (mode === 'group') {
        for (const file of list(dir)) {
          assert.doesNotMatch(readFileSync(join(dir, file), 'utf8'), /unused-json-marker/)
        }
      }
    })
  }
  assert.match(compile('module', 'json/bad.json', directory('invalid-json')).stderr, /bad.json.*line 1/)
  const effects = directory('effects')
  execFileSync(bin, ['group', join(base, 'site/config.json'), effects, 'effects/main.js', 'effects/other.js'])
  await visit(browser, splitLoader(effects), 'effects/main.js', async page => {
    assert.deepEqual(await page.evaluate(async url => {
      await import(url)
      return evaluations
    }, urlFor('effects/other.js')), ['before', 'common', 'after', 'last'])
  })
  await discovery(browser)
  await runtime(browser)
  for (const mode of ['group', 'split', 'module']) {
    const entry = 'resources/main.js'
    const dir = directory(`resources-${mode}`)
    if (mode === 'group') execFileSync(bin, [mode, join(base, 'site/config.json'), dir, entry])
    if (mode === 'split') emitted(compile(mode, entry, dir), entry)
    const load = mode === 'module' ? demandLoader(dir).load : splitLoader(dir)
    await visit(browser, load, entry, async page => {
      const read = lang => page.evaluate(async ([url, lang]) => {
        const app = await import(url)
        return app.read(lang).catch(error => error.name)
      }, [urlFor(entry), lang])
      const shared = [site['resources/brand.svg'], 'svg', 'dark', true]
      assert.deepEqual(await read('en'), [...shared, 'English'])
      if (mode === 'module') assert.ok(!list(dir).includes(urlFor('resources/locale-fr.json')))
      assert.deepEqual(await read('fr'), [...shared, 'French'])
      assert.equal(await read('../x'), 'TypeError')
      assert.equal(await read('de'), 'TypeError')
    })
  }
  for (const [i, target] of ['process.env.NODE_ENV = "x"', '(process.env.NODE_ENV) ||= "x"',
    '++process.env.NODE_ENV', 'process.env.NODE_ENV--', 'delete process.env.NODE_ENV',
    '[process.env.NODE_ENV] = ["x"]'].entries()) {
    writeFileSync(join(base, 'site/order/target.js'), target)
    for (const mode of ['group', 'split']) {
      const dir = directory(`target-${i}-${mode}`)
      const args = mode === 'group' ? [dir, 'order/target.js'] : ['order/target.js', dir]
      const result = spawnSync(bin, [mode, join(base, 'site/config.json'), ...args], {encoding: 'utf8'})
      assert.notEqual(result.status, 0, target)
      assert.match(result.stderr, /cannot write process\.env\.NODE_ENV/, target)
    }
  }
  const orderConfig = join(base, 'site/order.json')
  const label = 'a "quote"\n\\path ${literal}'
  for (const mode of ['group', 'split', 'module']) {
    writeFileSync(orderConfig, JSON.stringify({
      root: '.', environment: 'production', aliases: {'react/jsx-runtime': '/order/runtime.js'},
      env_vars: {LABEL: label}, precompiled: mode === 'group'
    }))
    const dir = directory(`order-${mode}`)
    if (mode !== 'module') {
      const args = mode === 'group' ? [dir, 'order/main.js'] : ['order/main.js', dir]
      execFileSync(bin, [mode, orderConfig, ...args])
    }
    const load = mode === 'module' ? demandLoader(dir, orderConfig).load : splitLoader(dir)
    await visit(browser, load, 'order/main.js', async page => {
      for (const file of list(dir)) {
        assert.doesNotMatch(readFileSync(join(dir, file), 'utf8'), /deadGuardMarker/)
      }
      assert.deepEqual(await page.evaluate(() => globalThis.modes), ['production', 'local', 'process.env.NODE_ENV'])
      assert.deepEqual(await page.evaluate(() => globalThis.guards), [1, false])
      assert.deepEqual(await page.evaluate(() => globalThis.erased), [false, true, 1])
      assert.deepEqual(await page.evaluate(() => globalThis.constants),
        ['production', 'production', mode === 'group', label, true, 'local'])
      assert.equal(await page.evaluate(() => globalThis.liveGuard && globalThis.hoisted.every(x => x === undefined)), true)
      assert.equal(await page.evaluate(() => globalThis.seen), 'rgb(255, 0, 0)')
      assert.equal(await color(page), 'rgb(0, 0, 255)')
    })
  }
  const cycle = directory('cycle')
  execFileSync(bin, ['group', join(base, 'site/config.json'), cycle, 'cycle/a.js'])
  await visit(browser, splitLoader(cycle), 'cycle/a.js', async page => {
    assert.equal(await page.evaluate(async url => {
      const root = await import(url)
      return root.check(root)
    }, urlFor('cycle/a.js')), true)
  })
  await visit(browser, splitLoader(split), entry, exercise)

  const demand = directory('demand')
  const { load, compiled, failures } = demandLoader(demand)
  await visit(browser, load, entry, exercise)
  assert.deepEqual([...compiled.keys()].sort(), graph.map(urlFor).sort())
  for (const [path, code] of compiled) {
    assert.equal(code, readFileSync(join(split, path), 'utf8'), `${path} differs between split and module`)
  }
  assert.deepEqual(failures, [])

  const fragile = demandLoader(directory('fragile'))
  await visit(browser, fragile.load, 'app/fragile.js', exerciseBroken)
  assert.deepEqual(fragile.failures.map(failure => failure.logical), ['app/broken.js'])
  assert.ok(fragile.failures[0].stderr.includes('app/broken.js'), fragile.failures[0].stderr)

  inProcess(split)
  console.log(`Split and on-demand modules passed in Chromium ${browser.version()}: ${compiled.size} modules, identical output`)
} finally {
  await browser?.close()
  rmSync(base, { recursive: true, force: true })
}
