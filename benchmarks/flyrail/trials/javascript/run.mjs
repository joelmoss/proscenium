// Benchmark only. Native timers start after JSON decoding and exclude browser verification.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { copyFile, mkdir, readFile, readdir, writeFile } from 'node:fs/promises'
import { arch, cpus, platform, release } from 'node:os'
import { join, resolve } from 'node:path'
import { brotliCompressSync, constants } from 'node:zlib'

const dir = import.meta.dirname
const root = resolve(dir, '../../../..')
const target = resolve(root, 'tmp/flyrail-js')
const commands = { flyrail: ['flyrail-js', 'flyrail'], oxc: ['flyrail-js', 'oxc'], esbuild: ['esbuild'] }
const engines = Object.keys(commands)

// Only trials that run the oxc engine need `comparison`.
export async function build({ profiler, comparison = false } = {}) {
  await mkdir(join(target, 'release'), { recursive: true })
  const go = { cwd: root, env: { ...process.env, GOWORK: 'off' } }
  execFileSync('go', ['build', '-o', binary('esbuild'), './benchmarks/flyrail/trials/javascript/esbuild'], { ...go, stdio: 'inherit' })
  const compiler = join(root, 'flyrail')
  const cargo = ['build', '--locked', '--release', '--target-dir', target, '--manifest-path', join(compiler, 'Cargo.toml')]
  if (profiler) {
    execFileSync('cargo', [...cargo, '--features', 'profile'], { cwd: dir, stdio: 'inherit' })
    await copyFile(binary('flyrail-js'), profiler)
  }
  // Always leave the regular binary in place, including for the timed profile comparisons.
  if (comparison) cargo.push('--features', 'comparison')
  execFileSync('cargo', cargo, { cwd: dir, stdio: 'inherit' })
  const lock = await readFile(join(compiler, 'Cargo.lock'), 'utf8')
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

export function run(engine, input, iterations = 0, mode, workers) {
  const [name, ...args] = commands[engine]
  args.push(String(iterations))
  if (mode || workers !== undefined) args.push(mode ?? 'discovery')
  if (workers !== undefined) args.push(String(workers))
  return JSON.parse(execFileSync(binary(name), args, { input, maxBuffer: 64 * 1024 * 1024 }))
}

async function load(directory, paths) {
  return Promise.all(paths.map(async path => ({ path, source: await readFile(join(directory, path), 'utf8') })))
}

export async function application() {
  const app = resolve(dir, '../../app')
  const paths = (await readdir(app, { recursive: true })).filter(p => /\.jsx?$/.test(p)).sort()
  return {
    javascript: await load(app, paths.filter(p => p.endsWith('.js'))),
    jsx: await load(app, paths.filter(p => p.endsWith('.jsx'))),
  }
}

async function corpus() {
  const packages = resolve(dir, '../../node_modules')
  return {
    ...await application(),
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
  ['forward bindings', `export { value, tail, fromBlock, run };
    { var fromBlock = 3 }
    export default function run() {}
    const { [require('key')]: [value, ...tail] = [] } = source`, ['require:key']],
  ['re-export names', `export { default as item, missing as 'other name' } from 'dep';
    export * from 'a'; export * from 'b'`, ['static:dep', 'static:a', 'static:b']],
  ['named default binding', `require('hidden'); export default function require() {}`,
    []],
  ['dynamic', `const load = () => import(/* split */ './Details.jsx')`, ['dynamic:./Details.jsx']],
  ['constructors', `new (await import('lib')).C(); new import.meta.C(); new C(import('arg'))`,
    ['dynamic:lib', 'dynamic:arg']],
  ['meta', `const url = new URL('image.png', import.meta.url)`, []],
  ['template', 'const s = `import("fake") ${`${import("real")}`}`', ['dynamic:real']],
  ['literal template', 'import(`lazy`); require(`sync`)', ['dynamic:lazy', 'require:sync']],
  ['tagged escapes', 'tag`\\x${import(`la\\u007ay`)}\\08`; require("sy\\\r\nnc")', ['dynamic:lazy', 'require:sync']],
  ['computed', 'import(`./${name}.js`); require(name)', []],
  ['escapes', String.raw`import './\x61.js'; import('\u0062'); require('c\u{2e}js')`, ['static:./a.js', 'dynamic:b', 'require:c.js']],
  ['false positives', `// import 'ghost'\nconst s = "require('no')"; /* import('no') */ obj.require('x'); obj.import('x')`, []],
  ['division and regexp', String.raw`if (ok) /import('bad')\/[a-z]/.test(s); const n = x / require('divisor') / 2`, ['require:divisor']],
  ['switch clauses', `switch (require('key')) {
    case 0: import('first'); break
    default: switch (x) { default: throw require('error') }
    case require('last'): <X load={() => import('lazy')} />
  }`, ['require:key', 'dynamic:first', 'require:error', 'require:last', 'dynamic:lazy']],
  ['shadowed', `function f(require) { require('hidden') } require('shown')`, ['require:shown']],
  ['catch scope', `try { throw value } catch ({ load: require }) { require('hidden') }
    try { throw value } catch (error) { require('visible') } require('outside')`,
    ['require:visible', 'require:outside']],
  // Force module semantics in parsers that also support sloppy script hoisting.
  ['switch scope', `switch (x) { case 1: require('hidden'); break; default: function require() {} }
    export default require('visible')`, ['require:visible']],
  ['late binding', `{ require('hidden'); const require = other } require('shown')`, ['require:shown']],
  ['function var', `function f() { require('hidden'); if (ok) { var require = other } } require('shown')`, ['require:shown']],
  ['arrow binding', `const run = ({ require }) => require('hidden'); require('shown')`, ['require:shown']],
  ['default parameter', `const f = (load = require('local'), require) => load()`, []],
  ['parenthesized import', `import(('nested'))`, ['dynamic:nested']],
  ['suspension', `async function* load() {
    yield* require('items'); yield await import('lazy')
    const read = (f = async () => await import('nested')) => f()
    return (yield require('last')) + 1
  }`, ['require:items', 'dynamic:lazy', 'dynamic:nested', 'require:last']],
  ['prototype keys', `const o = { __proto__: require('base'), ['__proto__']: import('own') };
    let a, b; ({ __proto__: a, "__proto__": b } = require('source'))`,
    ['require:base', 'dynamic:own', 'require:source']],
  ['grouped require', `function load() { return ((require))('nested') }
    function hidden(require) { return (require)('local') }
    delete (require('object')).key`, ['require:nested', 'require:object']],
  ['import binding', `import { load as require } from 'custom'; require('hidden')`, ['static:custom']],
  ['jsx text', `<><X.Button data-x="import('no')">require('no'){/* gap */}</X.Button>{import('yes')}</>`, ['dynamic:yes']],
  ['jsx expression', `const node = <X {...props} child={<Y onClick={() => import('lazy')} />} />`, ['dynamic:lazy']],
  ['jsx attribute comments', `const node = <X
    // import("ignore")
    title /* require("ignore") */ = "/* literal */"
    icon=<Él view={import('icon')} />
    action=<>go &raquo; {require('next')}</>
  />`, ['dynamic:icon', 'require:next']],
  ['unicode identifier', `const café = () => import('coffee')`, ['dynamic:coffee']],
  ['labelled loop', `again: do { if (ok) break again; import('x') } while (busy)`, ['dynamic:x']],
  ['class field', `class Controller { #view = import('view') }`, ['dynamic:view']],
  ['class initialization', `export default class extends mix(require("base")) {
    [require("key")] = import("value")
    static { require("setup") }
    async #load() { return import("next") }
  }`, ['require:base', 'require:key', 'dynamic:value', 'require:setup', 'dynamic:next']],
  ['class scopes', `const Controller = class require { static view = require("hidden") };
    class View {
      static { var require = local; require("local") }
      run(require) { require("parameter") }
      render() { return require("view") }
    }
    require("outside")`, ['require:view', 'require:outside']],
  ['class declaration shadows require', `require('early'); class require { load() { require('late') } }`, []],
  ['method parameter scope', `class C {
    read(input = require('default')) { var require = local; return require(input) }
  }`, ['require:default']],
  ['numeric division', `const n = .5 / require('half') + 1.3e-2 + 0x1f`, ['require:half']],
  ['invalid number', `const bad = 1abc`, null],
  ['malformed import', `import {x from 'oops'`, null],
  ['malformed expression', `const x = a + ;`, null],
  ['assignment pattern', `let target = {};
    ({ [require('key')]: target.value = import('default'), ...target.rest } = source)
    for (target[require('index')] of items) target.value++`, ['require:key', 'dynamic:default', 'require:index']],
  ['unterminated literal', `import('unfinished)`, null],
  ['mismatched element', `const x = <A><B /></C>`, null],
  ['unterminated template', 'const label = `${foo`', null],
]

// These deliberately go beyond the common contract. Record differences; never time them.
const boundaries = [
  ['dead branch', `if (false) require('dead')`],
  ['folded argument', `import('./a' + '.js')`],
  ['computed alternatives', `require(flag ? 'a' : 'b')`],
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
  const environment = await build({ comparison: true })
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

const expressionProbe = {
  path: 'expressions.jsx',
  source: `
    const $jsx = '$jsx'; /* café */
    function render(label, extra) {
      const View = { Header: 'h2' };
      const child = (<View.Header key="x" {...extra} data-title="data">
        first &amp; second
      </View.Header>);
      const nested = (label) => (<span>{label}</span>);
      return<>{child}{/* ignored */}<i {...extra} key="y">&#x2713;</i>{label}{nested('inner')}</>;
    }
    const [first, second, outer, inner] = render("outer", { title: "value" }).props.children;
    export default [first.key, second.key, first.props["data-title"], first.props.children,
      second.props.children, outer, inner.props.children, $jsx, first.props.title];`,
}

const scopeProbes = [
  [`const first = 1
    const second = first + 1
    export const publicValue = second;
    const hidden = publicValue + 1;
    const {value} = {value: hidden + 1};
    function read(n) {
      let x = n; let y = x + 1
      if (x === 1) { return first }
      if (y === 3) return second
      return value
    }
    export default [read(1), read(2), read(3)]`, [1, 2, 4]],
  [`function choose(x, y) {
      const a = x ? x : y
      const b = x ? y : x
      return [a, b, x ? x : y ?? 9]
    } export default [choose(0, null), choose(2, 5)]`, [[null, 0, 9], [2, 5, 2]]],
  [`function read() {
      const first = (local = later) => local + later;
      const second = (local = later + 1) => () => local + later;
      { var later = 7 }
      return [first(), second()()];
    } export default read()`, [14, 15]],
  [`function update(source) {
      let hits = 0;
      const key = () => (hits++, 'count');
      const old = (source?.child)[key()]++;
      const next = --(source?.child).count;
      source.child.count ??= 100;
      source.child.count &&= 9;
      return [old, next, hits, source.child.count];
    }
    export default update({child: {count: 4}})`, [4, 4, 1, 9]],
  [`class Box {
      #value = 2;
      change() { this.#value **= 2; return this.#value++ + this.#value }
    }
    const box = new Box();
    const target = {};
    let rest;
    [{ value: (target.n) = 3 }, ...[target.x, ...rest]] = [{}, 4, 5, 6];
    const direct = new Box().count = 7;
    export default [box.change(), target.n, target.x, rest, direct]`, [9, 3, 4, [5, 6], 7]],
  [`const output = {}, log = [];
    for ({ n: output.n = 2 } of [{}, { n: 5 }]) log.push(output.n);
    for (output.key in { first: 1, last: 2 }) log.push(output.key);
    for (let yes = ('n' in output); yes; yes = false) log.push(yes);
    export default log`, [2, 5, 'first', 'last', true]],
  [`function create(value, property) {
      const Parent = class { constructor(input) { this.input = input } };
      const Child = class Named extends Parent {
        #stored = value;
        static { var value = 10; this.seed = value; }
        get [property]() { return this.#stored + this.input }
        set [property](next) { this.#stored = next }
        async read() { return [this[property], Named.seed, Child === Named] }
      };
      return Child;
    }
    const Item = create(3, 'count');
    const instance = new Item(2);
    const before = instance.count;
    instance.count = 7;
    export default [before, ...await instance.read()]`, [5, 9, 10, true]],
  [`function create(value) {
      return class {
        read(initial = value, other = 9) {
          var value = 20, other;
          return [initial, value, other];
        }
      }
    }
    const Item = create(7);
    export default new Item().read()`, [7, 20, 9]],
  [`class Outer {
      read() {
        const host = this;
        return new class {
          #local = 4;
          get #item() { return host.#value + this.#local }
          result() { return this.#item }
        }().result();
      }
      #value = 6;
    }
    export default new Outer().read()`, 10],
  [`function run(outer) {
      const read = () => outer;
      let inner;
      { const outer = 5; inner = { outer }; }
      return [read(), inner.outer, ((outer) => outer + 1)(6)];
    } export default run(3)`, [3, 5, 7]],
  [`function pick({ title: caption, count = 2 }, suffix = caption) {
      const row = { caption, count };
      return [row.caption, row.count, suffix, Object.keys(row).join(',')];
    } export default pick({ title: 'entry' })`, ['entry', 2, 'entry', 'caption,count']],
  [`function later() {
      const read = () => message;
      const message = '☃';
      return \`before \${read()} after\`;
    } export default later()`, 'before ☃ after'],
  [`function caught(message) {
      try { throw 'inside' } catch (message) { return { message } }
    } export default caught('outside').message`, 'inside'],
  [`function probe(longName) { return eval('longName') } export default probe(9)`, 9],
  [`function split() { return /* line
     break */ 'not returned' } export default [split() === undefined, 3 + +2, 5 - -2, /a b/.test('a b')]`, [true, 5, 7, true]],
  [`function start(longName) { if (longName) { var result = longName } return result }
    export default start(4)`, 4],
  [`function run(value) {
      const next = function value(count) { return count ? value(count - 1) : "ok" };
      return [value, next(2)];
    } export default run(10)`, [10, 'ok']],
  [`function read(key, fallback) {
      const { [key]: selected = fallback, ...other } = { last: 5 };
      const [first, second = first] = [selected];
      return [first, second, other.last];
    } export default read('missing', 8)`, [8, 8, 5]],
]

function validateLocations(input, result) {
  const source = Buffer.from(input.source)
  for (const mode of ['readable', 'compact']) {
    const output = Buffer.from(result[mode])
    const locations = result[`${mode}Map`]
    assert.ok(locations.length)
    let last = -1
    for (const [generated, original] of locations) {
      assert.ok(generated > last && generated < output.length && original < source.length, input.path)
      last = generated
    }
    if (input === expressionProbe) {
      const original = source.indexOf('<View.Header')
      const [at] = locations.find(([, offset]) => offset === original)
      const helper = result[mode].match(/\bjsx(?: as ([$\w]+))?[,}]/)[1] ?? 'jsx'
      assert.ok(output.subarray(at).toString().startsWith(`${helper}(`))
      const offset = source.indexOf('View.Header')
      const [tag] = locations.find(([, pos]) => pos === offset)
      const component = output.subarray(tag).toString().split('.')[0]
      if (mode === 'compact') assert.equal(component.length, 1)
      else assert.equal(component, 'View')
      assert.ok(result[mode].includes(`const ${component}`))
      const atUnicode = source.indexOf('second.props.children')
      const [access] = locations.find(([, offset]) => offset === atUnicode)
      const binding = source.indexOf('second, outer')
      const [declared] = locations.find(([, pos]) => pos === binding)
      const second = output.subarray(declared).toString().split(',')[0]
      assert.equal(output.subarray(access).toString().split('.')[0], second)
    }
  }
}

async function candidates(groups) {
  const files = [...groups.javascript, ...groups.jsx, expressionProbe]
  const probes = scopeProbes.map(([source], i) => ({ source, path: `scope-${i}.js` }))
  const names = `export const format = () => 'module'
  function render(format) { return format(1) }
  const load = async function* () {}
  let action
  function initialize() { action ??= class extends Object {} }
  initialize()
  function run() {
    const handleClick = () => 1;
    const handleChange = function () {};
    const Controller = class {};
    const Parent = class Named {};
    return [handleClick.name, handleChange.name, Controller.name, Parent.name, format.name,
      render(n => n + 1), load.name, action.name];
  } export default run()`
  const [named] = run('flyrail', JSON.stringify([{ source: names, path: 'names.js' }]), 0, 'both')
  for (const mode of ['readable', 'compact']) {
    const mod = await import(`data:text/javascript;base64,${Buffer.from(named[mode]).toString('base64')}`)
    assert.deepEqual(mod.default, ['handleClick', 'handleChange', 'Controller', 'Named',
      'format', 2, 'load', 'action'])
    assert.equal(mod.format(), 'module')
  }
  const invalidModules = [
    'export {missing}; export {missing} from "other"',
    'export {onlyThere} from "other"; export {onlyThere as local}',
    'export {inner}; { let inner = 1 }',
    'export {hidden}; class C { static { var hidden = 1 } }',
    'export {hidden}; const make = () => { var hidden = 1 }',
    'export {key}; const {[key]: value} = data',
    'export {fallback}; const {value = fallback} = data',
    'export default function run() {} export {run as default}',
    'export const { item: [x, ...rest] } = data; export {x as rest}',
    'export * as x from "a"; export {y as x} from "b"',
    'import {x as local} from "a"; {var local}',
    'import {default} from "a"', 'import {"item"} from "a"',
    String.raw`import "x" with {type: "json", "t\u0079pe": "json"}`,
    String.raw`export {x as "na\x6de", y as name} from "x"`,
    String.raw`export {x as "\ud835\udc00", y as "𝐀"} from "x"`,
    String.raw`export {"\ud800" as x} from "x"`,
  ].map((source, i) => ({ source, path: `invalid-module-${i}.js` }))
  const invalidWrites = [
    'a?.b.c = 1', 'a?.[key]++', '--a?.().b', 'a?.b().c ??= 1', '(a?.b) ||= 1',
    '({ value: a?.b } = source)', '[...a?.b] = source', 'for (a?.b in source);',
    'for (let a = 0 of items);', 'for (a, b of items);', 'for ([...a,] of items);',
    'call() += 1', 'new Box()++', '++a++', '({ x = 1 })', 'let { x: a.b } = source',
    '(<X />) = 3', '({ value: <X /> } = source)', 'for (<X /> of items);',
  ].map((source, i) => ({ source, path: `invalid-write-${i}.jsx` }))
  const rejected = [...invalidWrites, ...invalidModules]
  const rejectionInput = JSON.stringify(rejected)
  for (const mode of [undefined, 'differential']) {
    const results = run('flyrail', rejectionInput, 0, mode)
    for (const [i, file] of rejected.entries()) assert.ok(results[i].error, file.source)
  }
  const invalid = 'const icon = <i>☃</b>'
  const [diagnostic] = run('flyrail', JSON.stringify([{ source: invalid, path: 'mismatch.jsx' }]))
  assert.equal(diagnostic.error, `mismatched closing tag for i at byte ${Buffer.from(invalid).indexOf('</b>')}`)
  const input = JSON.stringify([...files, ...probes])
  const both = run('flyrail', input, 0, 'both')
  for (const [i, file] of files.entries()) validateLocations(file, both[i])
  const variants = []
  for (const engine of engines) {
    for (const mode of ['readable', 'compact']) {
      const label = `${engine}/${mode}`
      const outputs = run(engine, input, 0, mode)
      if (engine === 'flyrail') assert.deepEqual(outputs, both.map(pair => pair[mode]))
      for (const [i, [, expected]] of scopeProbes.entries()) {
        const module = await import(`data:text/javascript;base64,${Buffer.from(outputs[files.length + i]).toString('base64')}#${label}`)
        assert.deepEqual(module.default, expected, `${label} scope ${i}`)
      }
      const emitted = Object.fromEntries(files.map(({ path }, i) => [path, outputs[i]]))
      const asJS = files.map(({ path }) => ({ path: `${path}.js`, source: emitted[path] }))
      for (const result of run('oxc', JSON.stringify(asJS))) assert.ok(result.ok, `${label}: ${result.error}`)
      variants.push({ engine, mode, label, files: emitted })
    }
  }
  const facts = {}
  for (const [i, file] of files.entries()) {
    if (file === expressionProbe) continue
    const { bindings, references } = both[i]
    facts[file.path] = { bindings, references }
  }
  return { variants, facts }
}

function measureOutput(files, variants, facts, samples) {
  const input = JSON.stringify(files)
  const rows = variants.map(({ engine, mode, label, files: output }) => {
    const sources = files.map(file => output[file.path])
    const bytes = sources.reduce((n, code) => n + Buffer.byteLength(code), 0)
    const compression = { params: { [constants.BROTLI_PARAM_QUALITY]: 9 } }
    const br = sources.reduce((n, code) => n + brotliCompressSync(code, compression).length, 0)
    return { engine, mode, label, bytes, br, us: [] }
  })
  const bytes = rows.filter(r => r.engine === 'flyrail').reduce((n, r) => n + r.bytes, 0)
  rows.push({ engine: 'flyrail', mode: 'both', label: 'flyrail/both', bytes, us: [] })
  const plan = files.reduce((n, file) => n + facts[file.path].bindings + facts[file.path].references, 0)
  const edges = run('flyrail', input).reduce((n, result) => n + result.edges.length, 0)
  rows.push({ engine: 'flyrail', mode: 'plan', label: 'flyrail/plan', units: plan, us: [] })
  rows.push({ engine: 'flyrail', label: 'flyrail/discovery', units: edges, us: [] })
  for (let i = 0; i < samples; i++) {
    for (let j = 0; j < rows.length; j++) {
      const row = rows[(i + j) % rows.length]
      // Batch enough passes for the fast in-process parsers without timing seconds of API setup.
      const iterations = row.engine === 'esbuild' ? 3 : 32
      const result = run(row.engine, input, iterations, row.mode)
      assert.equal(result.count, (row.bytes ?? row.units) * iterations, row.label)
      row.us.push(result.ns / iterations / 1000)
    }
  }
  return rows
}

export async function compareJSX(browser, samples, json) {
  const { verify } = await import('./browser.mjs')
  const environment = await build({ comparison: true })
  const groups = await application()
  const { variants, facts } = await candidates(groups)
  const behavior = await verify(browser, variants)
  console.log(environment, `${behavior.checks} Chromium checks and ${variants.length * scopeProbes.length} scope probes passed`)
  const timings = {}
  for (const [name, files] of Object.entries(groups)) {
    const rows = measureOutput(files, variants, facts, samples)
    timings[name] = rows
    console.log(name, files.length, 'files')
    console.table(rows.map(({ label, bytes, br, us }) => {
      const sorted = us.toSorted((a, b) => a - b)
      const median = (sorted[Math.floor(samples / 2)] + sorted[Math.floor((samples - 1) / 2)]) / 2
      return { label, bytes: bytes ?? '', br: br ?? '', 'median µs': +median.toFixed(2),
        'p95 µs': samples >= 20 ? +sorted[Math.ceil(samples * .95) - 1].toFixed(2) : 'n/a' }
    }))
  }
  if (json) await writeFile(json, JSON.stringify({ environment, behavior, facts, timings }, null, 2) + '\n', { flag: 'wx' })
}
