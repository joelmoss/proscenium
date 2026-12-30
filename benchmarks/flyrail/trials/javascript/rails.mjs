// The only JavaScript evaluated here is the synthetic graph below. Private
// checkouts contribute aggregate timings and counts, never paths or diagnostics.
import assert from 'node:assert/strict'
import { execFileSync, spawnSync } from 'node:child_process'
import { mkdtempSync, mkdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import { runInNewContext } from 'node:vm'
import { chromium } from 'playwright'

const base = realpathSync(mkdtempSync(join(tmpdir(), 'flyrail-rails-')))
const output = join(base, 'out.js')
const bin = resolve(import.meta.dirname, '../../../../tmp/flyrail-js/release', process.platform === 'win32' ? 'flyrail-js.exe' : 'flyrail-js')
const compile = (config, entry) => spawnSync(bin, ['rails', config, entry, output], { encoding: 'utf8' })
const read = ext => readFileSync(join(base, `out.${ext}`), 'utf8')

async function probes() {
  function put(path, content) {
    const file = join(base, path)
    mkdirSync(dirname(file), { recursive: true })
    writeFileSync(file, typeof content === 'string' ? content : JSON.stringify(content))
    return file
  }
  const config = put('config.json', { root: 'app', gems: { ui: '../ui', 'ui-tools': '../ui/tools' }, contexts: { ui: '.proscenium/packages/ui' },
    aliases: { theme: '/styles/main.module.css', '/lib/old.js': '/lib/new.js', components: 'unbundle:@rubygems/ui/index' }, conditions: ['development'] })
  const checkConfig = put('check.json', { root: 'app' })
  put('app/check.js', `import 'missing-first'; import 'bad'; import('./other.js'); import 'missing-last'`)
  put('app/node_modules/bad/package.json', { name: 'bad', version: '1.2.3', main: 'index.js' })
  put('app/node_modules/bad/index.js', 'module.exports = 42')
  put('app/other.js', `import 'bad'; import './third.cjs'; import './check.js'`)
  put('app/third.cjs', 'module.exports = 1')
  put('app/good.js', `throw Error('must not run')`)
  const check = (...args) => spawnSync('bundle', ['exec', 'ruby', 'exe/proscenium', 'check', checkConfig, ...args], {
    cwd: resolve(import.meta.dirname, '../../../..'), encoding: 'utf8', env: { ...process.env, FLYRAIL_BIN: bin }
  })
  const broken = check('check.js', 'missing-entry.js', '--json')
  assert.equal(broken.status, 1, broken.stderr || broken.stdout)
  const { modules, failures } = JSON.parse(broken.stdout)
  assert.equal(modules, 4)
  assert.equal(failures.length, 5)
  assert.deepEqual(failures.filter(f => f.package === 'bad@1.2.3').map(f => f.chain),
    [['/check.js', '/node_modules/bad/index.js']])
  assert.ok(failures.some(f => f.chain.join(' ') === '/check.js /other.js /third.cjs'))
  assert.match(check('check.js').stdout, /bad@1\.2\.3[\s\S]*FLYRAIL001/)
  const good = check('good.js')
  assert.equal(good.status, 0, good.stderr)
  assert.match(good.stdout, /1 module checked, 0 problems/)
  const context = 'app/.proscenium/packages/ui'
  put('ui/tools/package.json', { peerDependencies: { hoisted: '*' } })
  put(`${context}/package.json`, { name: '@rubygems/ui', dependencies: { '@scope/color': '*' } })
  for (const [dir, value] of [['app', 'app'], [context, 'gem']]) {
    const pkg = `${dir}/node_modules/@scope/color`
    put(`${pkg}/package.json`, { exports: { './token': { development: './dev.js', default: './other.js' } } })
    put(`${pkg}/dev.js`, `export default '${value}'`)
    put(`${pkg}/other.js`, `export default 'wrong condition'`)
  }
  put('app/node_modules/choice/package.json', { module: './esm.js', main: './other.js' })
  put('app/node_modules/choice/esm.js', 'export default 42')
  put('app/lib/old.js', 'export default 0')
  put('app/lib/new.js', 'export default 7')
  put('ui/index.js', `import token from '@scope/color/token'; import s from './gem.module.css'; export const value = [token, s.head]`)
  const gem = put('ui/gem.module.css', '.head { color: blue }')
  put('app/styles/reset.css', '@import "./parts/base.css"; .reset{color:black}')
  put('app/styles/parts/base.css', '.base{background:url(../icon.svg)}')
  const main = put('app/styles/main.module.css', '.title { color: red } .active { composes: title; display: flex }')
  put('app/view.js', `import '/styles/reset.css'; import {value} from 'components'; import '/styles/reset.css';
    import styles, {title} from 'theme'; import app from '@scope/color/token';import old from './lib/old';
    import choice from 'choice'; export const result = [app, ...value, old, choice, title, styles.title, styles.active]`)
  const result = compile(config, '/view.js')
  assert.equal(result.status, 0, result.stderr)
  const [head, title] = JSON.parse(execFileSync('ruby', ['-rjson', '-rpathname', '-rdigest', '-r' + resolve(import.meta.dirname, '../../../../lib/proscenium/utils.rb'), '-e', `
    root = Pathname(ARGV.shift)
    puts JSON.generate(ARGV.map { |file| Proscenium::Utils.css_module_digest(file) + '_' + Proscenium::Utils.css_module_suffix(Pathname(file).relative_path_from(root)) })`, join(base, 'app'), gem, main]))
  const values = Array.from(runInNewContext(`${read('js')};FlyrailBundle.result`))
  assert.deepEqual(values.slice(0, 7), ['app', 'gem', `head_${head}`, 7, 42, `title_${title}`, `title_${title}`])
  assert.equal(values[7], `active_${title} title_${title}`)
  const css = read('css')
  assert.equal(css.match(/\.reset\{/g)?.length, 1)
  assert.ok(css.includes('/styles/icon.svg'), css)
  const order = ['.base', '.reset', `.head_${head}`, `.title_${title}`].map(s => css.indexOf(s))
  assert.ok(order.every((n, i) => n >= 0 && (!i || n > order[i - 1])), css)
  assert.ok(!read('js.map').includes(base))
  assert.ok(JSON.parse(read('js.map')).sources.every(path => !path.endsWith('.css')),
    'CSS facades must not appear as original JS sources')
  for (const request of ['@scope/color/hidden', '@rubygems/missing/x', '/../../outside.js', '/bad.css']) {
    put('outside.js', 'export default 1')
    put('outside.css', '.outside{}')
    put('app/bad.css', '@import "../outside.css";')
    put('app/bad.js', `import '${request}'`)
    assert.notEqual(compile(config, 'bad.js').status, 0, request)
  }
  put('app/node_modules/other/item.js', 'export default 9')
  put(`${context}/node_modules/other/package.json`, { name: 'other' })
  put('ui/bad.js', `import 'other/item.js'`)
  assert.notEqual(compile(config, '@rubygems/ui/bad.js').status, 0)
  put('app/node_modules/hoisted/index.js', 'export default 3')
  put(`${context}/node_modules/main/index.js`, `export {default} from 'nested'`)
  put(`${context}/node_modules/main/node_modules/nested/index.js`, 'export default 4')
  put('ui/tools/node_modules/hoisted/index.js', 'export default 0')
  put('ui/tools/index.js', `export {default as peer} from 'hoisted'`)
  put('ui/deps.js', `export {default as hoisted} from 'hoisted'; export {default as nested} from 'main';
    export {peer} from '/node_modules/@rubygems/ui-tools/index'`)
  const deps = compile(config, '@rubygems/ui/deps')
  assert.equal(deps.status, 0, deps.stderr)
  assert.deepEqual(Array.from(runInNewContext(`${read('js')};[FlyrailBundle.hoisted,FlyrailBundle.nested,FlyrailBundle.peer]`)), [3, 4, 3])
  assert.equal(read('css'), '')
  put('app/node_modules/react/package.json', { exports: { './jsx-runtime': { proscenium: './runtime.js', default: './missing.js' } } })
  put('app/node_modules/react/runtime.js', 'export const jsx = (tag, props) => props.className')
  put('app/styles/shared.module.css', '.shared { display: flex }')
  put('app/styles/card.module.css', '.card { composes: shared from \"./shared.module.css\"; color: red }')
  put('app/card.jsx', `import s from './styles/card.module.css'; export const card = <div className={s.card}/>`)
  const jsx = compile(config, 'card.jsx')
  assert.equal(jsx.status, 0, jsx.stderr)
  const classes = runInNewContext(`${read('js')};FlyrailBundle.card`).split(' ')
  assert.equal(classes.length, 2)
  for (const name of classes) assert.ok(read('css').includes(`.${name}{`), name)
  put('app/styles/inner.module.css', ':global { .imported { top: 1px } } .inner { top: 2px }')
  put('app/styles/global.module.css', `@import "./inner.module.css";
    .panel { color: red;
      :global { .example { color: blue; .deep:is(.x, #id) { top: 3px } } .theme & { top: 4px } }
      .local { top: 5px } }
    .list :global { .item { top: 6px; :local(.mine) { top: 7px } } }
    .after { top: 8px }`)
  put('app/global.js', `import s from './styles/global.module.css'; export const local = s.local`)
  const globals = compile(config, 'global.js')
  assert.equal(globals.status, 0, globals.stderr)
  // Native nesting preserves the order of declarations and nested rules. Check what the
  // browser applies rather than requiring a compiler to flatten the selectors.
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage()
    const css = read('css')
    const suffix = css.match(/\.panel(_[0-9a-f]{8}_[\w-]+)/)[1]
    const inner = css.match(/\.inner(_[0-9a-f]{8}_[\w-]+)/)[1]
    await page.setContent(`<style>${css}</style><main class="theme">
      <div class="imported"></div><div class="inner${inner}"></div>
      <div class="panel${suffix}"><div class="example"><div class="deep x"></div></div>
        <div class="local${suffix}"></div></div>
      <div class="list${suffix}"><div class="item"><div class="mine${suffix}"></div></div></div>
      <div class="after${suffix}"></div></main>`)
    const result = await page.locator('main div').evaluateAll(nodes => nodes.map(node => {
      const style = getComputedStyle(node)
      return [style.top, style.color]
    }))
    assert.deepEqual(result.map(([top]) => top), ['1px','2px','4px','auto','3px','5px','auto','6px','7px','8px'])
    assert.equal(result[2][1], 'rgb(255, 0, 0)')
    assert.equal(result[3][1], 'rgb(0, 0, 255)')
  } finally { await browser.close() }
  put('app/styles/global.module.css', '.panel > :global { .example { color: blue } }')
  assert.notEqual(compile(config, 'global.js').status, 0)
  put('app/start.js', `import './bridge.js'`)
  put('app/bridge.js', `import 'legacy'`)
  for (const [file, source] of [
    ['index.js', 'module.exports = () => 1'],
    ['index.js', 'exports.value = 1'],
    ['index.js', 'require(\"other\")'],
    ['index.js', 'const load = require; load(name)'],
    ['index.cjs', 'console.log(1)'],
  ]) {
    put('app/node_modules/legacy/package.json', { main: file })
    put(`app/node_modules/legacy/${file}`, source)
    const rejected = compile(config, 'start.js')
    assert.equal(rejected.status, 1)
    assert.ok(rejected.stderr.includes(`/start.js -> /bridge.js -> /node_modules/legacy/${file}: FLYRAIL001`), rejected.stderr)
    assert.match(rejected.stderr, /explicit alias/)
  }
  put('app/modern.js', `export function value(require, module, exports) {
    return require(module.exports) + exports
  }`)
  put('app/bridge.js', `export {value} from 'legacy'`)
  put('app/start.js', `export {value} from './bridge.js'`)
  const explicit = put('explicit.json', { root: 'app', aliases: { legacy: '/modern.js' } })
  const modern = compile(explicit, 'start.js')
  assert.equal(modern.status, 0, modern.stderr)
  assert.equal(runInNewContext(`${read('js')};FlyrailBundle.value(x=>x,{exports:4},3)`), 7)
  belowGemfile(put)
  put('app/.proscenium/installing', '')
  assert.match(compile(config, 'view.js').stderr, /installation in progress/)
  console.log('Rails aliases, scoped conditions, context isolation, CSS ordering, Ruby class names and boundaries passed')
}

// The Gemfile, the install and the contexts are in `project`; the Rails app is in project/apps/web.
function belowGemfile(put) {
  const app = 'project/apps/web'
  const context = 'project/.proscenium/packages/kit'
  const settings = { root: app, project_root: join(base, 'project'),
    gems: { kit: join(base, 'kit'), plain: join(base, 'plain') }, contexts: { kit: join(base, context) } }
  const config = put('project.json', settings)
  const build = (entry, file = config) => {
    const result = compile(file, entry)
    assert.equal(result.status, 0, result.stderr)
    return Array.from(runInNewContext(`${read('js')};FlyrailBundle.result`))
  }
  const rejects = (entry, message, file = config) => {
    const result = compile(file, entry)
    assert.equal(result.status, 1, entry)
    assert.ok(result.stderr.includes(message), result.stderr)
  }

  put(`${context}/package.json`, { name: '@rubygems/kit' })
  put(`${context}/node_modules/own/index.js`, `export {default} from 'dep'`)
  put(`${context}/node_modules/dep/index.js`, `export default 'context dep'`)
  put('project/node_modules/dep/index.js', `export default 'project dep'`)
  put('project/node_modules/hoisted/index.js', `export {default} from 'dep'`)
  put('project/node_modules/shared/index.js', `export default 'project shared'`)
  put(`${app}/node_modules/shared/index.js`, `export default 'app shared'`)
  put('project/node_modules/peer/index.js', `export default 'project peer'`)
  put('plain/node_modules/peer/index.js', `export default 'gem peer'`)
  put('plain/package.json', { peerDependencies: { peer: '*' } })
  put('plain/index.js', `export {default} from 'peer'`)
  put('kit/index.js', `import own from 'own'; import hoisted from 'hoisted'; import shared from 'shared'
    export const kit = [own, hoisted, shared]`)
  put(`${app}/lib/local.js`, `export default 'app file'`)
  put(`${app}/view.js`, `import local from '/lib/local.js'; import hoisted from 'hoisted'; import shared from 'shared'
    import {kit} from '@rubygems/kit/index'; import peer from '@rubygems/plain/index'
    export const result = [local, hoisted, shared, ...kit, peer]`)
  assert.deepEqual(build('view.js'),
    ['app file', 'project dep', 'app shared', 'context dep', 'project dep', 'project shared', 'project peer'])

  // Rejected CommonJS names the file, so these also pin the identity of project packages.
  put('project/node_modules/legacy/index.js', 'module.exports = 1')
  put(`${context}/node_modules/old/index.js`, 'module.exports = 1')
  put(`${app}/legacy.js`, `import 'legacy'`)
  put('kit/old.js', `import 'old'`)
  rejects('legacy.js', '/legacy.js -> /@project/node_modules/legacy/index.js: FLYRAIL001')
  rejects('@rubygems/kit/old', '/@project/.proscenium/packages/kit/node_modules/old/index.js: FLYRAIL001')

  // Only installed packages are reachable outside the Rails root, not the rest of the project.
  for (const file of ['project/lib/sibling.js', 'project/apps/api/node_modules/pkg/index.js',
    'project/node_modules-old/pkg/index.js', `${context}/index.js`,
    'project/.proscenium/other/kit/node_modules/pkg/index.js', 'project-old/node_modules/pkg/index.js']) {
    put(file, 'export default 1')
    put(`${app}/sibling.js`, `import '../../../${file}'`)
    rejects('sibling.js', 'outside application')
  }
  put('node_modules/above/index.js', 'export default 1')
  put(`${app}/above.js`, `import 'above'`)
  put('kit/above.js', `import 'above'`)
  rejects('above.js', 'outside application')
  rejects('@rubygems/kit/above', 'package missing from dependency context')
  put('project-old/.proscenium/packages/kit/package.json', {})
  rejects('view.js', 'invalid context', put('sibling.json',
    { ...settings, contexts: { kit: join(base, 'project-old/.proscenium/packages/kit') } }))

  // The project can itself be a mapped gem. It owns neither the app's files nor installed packages.
  put('project/.proscenium/packages/host/package.json', { name: '@rubygems/host' })
  put(`${app}/shared.js`, `import shared from 'shared'; export const result = [shared]`)
  const host = put('host.json', { ...settings, gems: { host: join(base, 'project') },
    contexts: { host: join(base, 'project/.proscenium/packages/host') } })
  assert.deepEqual(build('shared.js', host), ['app shared'])
  rejects('legacy.js', '/legacy.js -> /@project/node_modules/legacy/index.js: FLYRAIL001', host)

  // The install marker belongs to the project, not the app.
  put(`${app}/.proscenium/installing`, '')
  build('view.js')
  put('project/.proscenium/installing', '')
  rejects('view.js', 'installation in progress')
}

function classify(message) {
  if (message.includes('FLYRAIL001')) return 'commonjs'
  if (/dynamic import|import\.meta|only static/.test(message)) return 'nonstatic'
  if (/top-level await/.test(message)) return 'async'
  if (/unknown gem/.test(message)) return 'gem'
  if (/\.rjs\b/.test(message)) return 'rjs'
  if (/Cannot find|not found|resolve/i.test(message)) return 'resolution'
  return 'other'
}

const native = createRequire(import.meta.resolve('esbuild')).resolve(
  `@esbuild/${process.platform}-${process.arch}/${process.platform === 'win32' ? 'esbuild.exe' : 'bin/esbuild'}`)

function sample(config, entry, cwd) {
  const flyrail = () => compile(config, entry)
  const esbuild = () => spawnSync(native, [entry, '--bundle', '--minify', '--target=esnext', '--jsx=automatic',
    '--format=iife', '--global-name=FlyrailBundle', '--sourcemap=external', '--log-level=error',
    `--outfile=${join(base, 'esbuild.js')}`], { cwd, encoding: 'utf8' })
  const first = flyrail()
  if (first.error) throw first.error
  if (first.signal) throw Error(`compiler stopped: ${first.signal}`)
  if (first.status !== 0) return classify(first.stderr)
  const modules = Number(first.stdout)
  assert.ok(Number.isInteger(modules) && modules > 0)
  const tools = [flyrail]
  const comparison = esbuild()
  if (comparison.error) throw comparison.error
  if (comparison.status === 0) tools.push(esbuild)
  const times = { flyrail: [], esbuild: [] }
  for (let i = 0; i < 12; i++) {
    for (const tool of tools) {
      const start = performance.now()
      const result = tool()
      times[tool.name].push(performance.now() - start)
      assert.equal(result.status, 0, 'inconsistent application build')
    }
    tools.reverse()
  }
  return { modules, times, cssBytes: Buffer.byteLength(read('css')) }
}

function benchmark(config) {
  config = resolve(config)
  const { root } = JSON.parse(readFileSync(config))
  const cwd = resolve(dirname(config), root)
  const files = execFileSync('git', ['ls-files', '-z', '--', 'app', 'lib'], { cwd, encoding: 'utf8' }).split('\0')
  const entries = files.filter(p => /(?:\/layouts\/.*|\/application)\.(?:m?js|jsx)$/.test(p) && !/\/(?:node_modules|vendor)\//.test(p))
  const builds = []
  const failures = {}
  for (const entry of entries) {
    const result = sample(config, entry, cwd)
    if (typeof result === 'string') failures[result] = (failures[result] || 0) + 1
    else builds.push(result)
  }
  return { candidates: entries.length, builds, failures }
}

try {
  const configs = process.argv.slice(2)
  if (configs.length) console.log(JSON.stringify(configs.map(benchmark)))
  else await probes()
} finally {
  rmSync(base, { recursive: true, force: true })
}
