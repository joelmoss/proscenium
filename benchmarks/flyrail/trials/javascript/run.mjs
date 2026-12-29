// Benchmark only. Never execute the input modules. Native timers start after JSON decoding.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { mkdir, readFile, readdir, writeFile } from 'node:fs/promises'
import { arch, cpus, platform, release } from 'node:os'
import { join, resolve } from 'node:path'

const dir = import.meta.dirname
const root = resolve(dir, '../../../..')
const target = resolve(root, 'tmp/flyrail-js')
const commands = { flyrail: ['flyrail-js', 'flyrail'], oxc: ['flyrail-js', 'oxc'], esbuild: ['esbuild'] }
const engines = Object.keys(commands)

async function build() {
  await mkdir(join(target, 'release'), { recursive: true })
  const go = { cwd: root, env: { ...process.env, GOWORK: 'off' } }
  execFileSync('go', ['build', '-o', binary('esbuild'), './benchmarks/flyrail/trials/javascript/esbuild'], { ...go, stdio: 'inherit' })
  execFileSync('cargo', ['build', '--locked', '--release', '--target-dir', target], { cwd: dir, stdio: 'inherit' })
  const lock = await readFile(join(dir, 'Cargo.lock'), 'utf8')
  return {
    cpu: cpus()[0].model, system: `${platform()} ${release()} ${arch()}`,
    go: execFileSync('go', ['version'], go).toString().trim(),
    esbuild: execFileSync('go', ['list', '-m', 'github.com/joelmoss/esbuild-internal'], go).toString().trim(),
    rust: execFileSync('rustc', ['--version'], { cwd: dir }).toString().trim(),
    oxc: lock.match(/name = "oxc_parser"\s+version = "([^"]+)"/)[1],
  }
}

function binary(name) {
  return join(target, 'release', name + (platform() === 'win32' ? '.exe' : ''))
}

function run(engine, input, iterations = 0) {
  const [name, ...args] = commands[engine]
  return JSON.parse(execFileSync(binary(name), [...args, String(iterations)], { input }))
}

async function load(directory, paths) {
  return Promise.all(paths.map(async path => ({ path, source: await readFile(join(directory, path), 'utf8') })))
}

async function corpus() {
  const app = resolve(dir, '../../app')
  const paths = (await readdir(app, { recursive: true })).filter(p => /\.jsx?$/.test(p)).sort()
  const packages = resolve(dir, '../../node_modules')
  return {
    javascript: await load(app, paths.filter(p => p.endsWith('.js'))),
    jsx: await load(app, paths.filter(p => p.endsWith('.jsx'))),
    rails: await load(join(root, 'fixtures/dummy/app'), [
      'views/layouts/application.js', 'views/pages/_side.js', 'views/pages/home.js',
      'components/css_import.js', 'components/css_module_import.js',
    ]),
    packages: await load(packages, [
      'match-sorter/dist/match-sorter.esm.js', 'react/index.js', 'react/cjs/react.production.min.js',
      'react/jsx-runtime.js', 'react/cjs/react-jsx-runtime.production.min.js',
    ]),
    reactDOM: await load(packages, ['react-dom/cjs/react-dom.production.min.js']),
  }
}

// Independent answers, not just agreement with another parser. Keep multiplicity and kind.
const probes = [
  ['side effect', `import './theme.css'; import './theme.css'`, ['static:./theme.css', 'static:./theme.css']],
  ['reexports', `export * as a from 'one'; export { x as y } from 'two'`, ['static:one', 'static:two']],
  ['attributes', `import data from './f.json' with { type: 'json' }`, ['static:./f.json']],
  ['namespace', `import main, * as helpers from 'lib'; export {main, helpers}`, ['static:lib']],
  ['dynamic', `const load = () => import(/* split */ './Details.jsx')`, ['dynamic:./Details.jsx']],
  ['meta', `const url = new URL('image.png', import.meta.url)`, []],
  ['template', 'const s = `import("fake") ${`${import("real")}`}`', ['dynamic:real']],
  ['literal template', 'import(`lazy`); require(`sync`)', ['dynamic:lazy', 'require:sync']],
  ['computed', 'import(`./${name}.js`); require(name)', []],
  ['escapes', String.raw`import './\x61.js'; import('\u0062'); require('c\u{2e}js')`, ['static:./a.js', 'dynamic:b', 'require:c.js']],
  ['false positives', `// import 'ghost'\nconst s = "require('no')"; /* import('no') */ obj.require('x'); obj.import('x')`, []],
  ['division and regexp', String.raw`if (ok) /import('bad')\/[a-z]/.test(s); const n = x / require('divisor') / 2`, ['require:divisor']],
  ['shadowed', `function f(require) { require('hidden') } require('shown')`, ['require:shown']],
  ['late binding', `{ require('hidden'); const require = other } require('shown')`, ['require:shown']],
  ['function var', `function f() { require('hidden'); if (ok) { var require = other } } require('shown')`, ['require:shown']],
  ['arrow binding', `const run = ({ require }) => require('hidden'); require('shown')`, ['require:shown']],
  ['default parameter', `const f = (load = require('local'), require) => load()`, []],
  ['parenthesized import', `import(('nested'))`, ['dynamic:nested']],
  ['import binding', `import { load as require } from 'custom'; require('hidden')`, ['static:custom']],
  ['jsx text', `<><X.Button data-x="import('no')">require('no'){/* gap */}</X.Button>{import('yes')}</>`, ['dynamic:yes']],
  ['jsx expression', `const node = <X {...props} child={<Y onClick={() => import('lazy')} />} />`, ['dynamic:lazy']],
  ['labelled loop', `again: do { if (ok) break again; import('x') } while (busy)`, ['dynamic:x']],
  ['numeric division', `const n = .5 / require('half') + 1.3e-2 + 0x1f`, ['require:half']],
  ['invalid number', `const bad = 1abc`, null],
  ['malformed import', `import {x from 'oops'`, null],
  ['malformed expression', `const x = a + ;`, null],
  ['unterminated literal', `import('unfinished)`, null],
  ['mismatched element', `const x = <A><B /></C>`, null],
  ['unterminated template', 'const label = `${foo`', null],
]

// These deliberately go beyond the common contract. Record differences; never time them.
const boundaries = [
  ['dead branch', `if (false) require('dead')`],
  ['folded argument', `import('./a' + '.js')`],
  ['computed alternatives', `require(flag ? 'a' : 'b')`],
  ['unicode identifier', `const café = () => import('coffee')`],
  ['class field', `class Controller { #view = import('view') }`],
  ['duplicate binding', `let a; let a;`],
  ['invalid arrow', `const f = (1) => 2`],
]

function inspect(files) {
  const input = JSON.stringify(files)
  return Object.fromEntries(engines.map(engine => {
    const results = run(engine, input)
    assert.equal(results.length, files.length)
    return [engine, results.map(r => r.ok ? r.edges.map(e => `${e.kind}:${e.path}`).sort() : null)]
  }))
}

function check(files, expected) {
  const outputs = inspect(files)
  for (const [i, file] of files.entries()) {
    const edges = expected ? expected[i] : outputs.oxc[i]
    if (!expected) assert.ok(edges, `Oxc rejected ${file.path}`)
    for (const engine of engines) {
      const actual = outputs[engine][i]
      if (actual === null && edges !== null) {
        const [result] = run(engine, JSON.stringify([file]))
        throw Error(`${engine} rejected ${file.path}: ${result.error}`)
      }
      assert.deepEqual(actual, edges?.toSorted() ?? null, `${engine}: ${file.path}`)
    }
  }
  return outputs.flyrail.reduce((n, edges) => n + (edges?.length ?? 0), 0)
}

function observeBoundaries() {
  const files = boundaries.map(([path, source]) => ({ path: `${path}.js`, source }))
  const results = inspect(files)
  return files.map(({ path }, i) => ({ path, ...Object.fromEntries(engines.map(engine => {
    const edges = results[engine][i]
    return [engine, edges === null ? 'rejected' : edges.join(', ') || 'accepted, no literal']
  })) }))
}

export async function compare(samples, json) {
  const environment = await build()
  const groups = await corpus()
  check(probes.map(([name, source]) => ({ path: `${name}.jsx`, source })), probes.map(([, , edges]) => edges))
  const timings = {}
  for (const [name, files] of Object.entries(groups)) {
    const bytes = files.reduce((sum, file) => sum + Buffer.byteLength(file.source), 0)
    const expected = name === 'reactDOM' ? [['require:react', 'require:scheduler']] : undefined
    timings[name] = { files: files.length, bytes, edges: check(files, expected), iterations: Math.ceil(400000 / bytes), us: {} }
  }
  const observations = observeBoundaries()
  console.log(environment, `\n${probes.length} probes passed. Untimed boundaries:`)
  console.table(observations)
  const rows = []
  for (const [name, files] of Object.entries(groups)) {
    const input = JSON.stringify(files)
    const { iterations, edges, us, bytes } = timings[name]
    for (let i = 0; i < samples; i++) {
      for (let j = 0; j < engines.length; j++) {
        const engine = engines[(i + j) % engines.length]
        const result = run(engine, input, iterations)
        assert.equal(result.count, edges * iterations, `${name} ${engine} timed edge count`)
        us[engine] ??= []
        us[engine].push(result.ns / iterations / 1000)
      }
    }
    for (const [engine, times] of Object.entries(us)) {
      const sorted = times.toSorted((a, b) => a - b)
      const median = (sorted[Math.floor(samples / 2)] + sorted[Math.floor((samples - 1) / 2)]) / 2
      rows.push({ name, engine, files: files.length, bytes, edges, 'median µs': +median.toFixed(2),
        'p95 µs': samples >= 20 ? +sorted[Math.ceil(samples * .95) - 1].toFixed(2) : 'n/a' })
    }
  }
  console.table(rows)
  if (json) await writeFile(json, JSON.stringify({ environment, observations, timings }, null, 2) + '\n', { flag: 'wx' })
}
