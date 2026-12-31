// Benchmark only. Link synthetic static module graphs and compare the executed bundle with V8's own
// module linker. Every input is written or generated here, so reports hold no application source.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { SourceMap } from 'node:module'
import { availableParallelism, platform, tmpdir } from 'node:os'
import { join, posix, resolve } from 'node:path'
import { SourceTextModule, createContext, runInContext } from 'node:vm'
import { parseSync } from '@swc/core'
import * as esbuild from 'esbuild'
import { build, run } from './run.mjs'

const root = resolve(import.meta.dirname, '../../../..')
const cli = join(root, 'tmp/flyrail-js/release', platform() === 'win32' ? 'flyrail-js.exe' : 'flyrail-js')
const cores = availableParallelism()
const timeout = 5000

const attempt = `export const attempt = read => { try { return read() } catch (error) { return error.name } }`
const state = `log.push('state'); export let count = 1; export const bump = (by = 1) => { count += by; return count }`

const letters = 'abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ$_'
const free = [...letters].filter(c => c !== 't').map(c => `typeof ${c}`).join(',')

function bundleStatements(code) {
  const script = parseSync(code, { syntax: 'ecmascript' })
  return script.body[0].declarations[0].init.callee.expression.body.stmts
}

// Leave one short spelling available. Neither alias individually outweighs warm. Together
// they do, unless a closure reading the second alias would capture that spelling.
function allocationCase(shadowed) {
  const repeat = (name, count) => Array(count).fill(name).join(',')
  return {
    name: `frequency through aliases, ${shadowed ? 'captured' : 'available'} short name`,
    files: {
      'entry.js': `
        import { left } from './left.js'; import { right } from './right.js';
        const warm = 201;
        const unrelated = t => t * 2;
        export const result = [[${free}], unrelated(5), ${repeat('warm', 8)}, left(), right(7)()];`,
      'left.js': `import { hot as first } from './data.js'; export const left = () => [${repeat('first', 6)}]`,
      'right.js': `import { alias as second } from './barrel.js';
        export const right = ${shadowed ? 'parameter' : 'x'} => () => [${shadowed ? 'parameter' : 'x'}, ${repeat('second', 6)}]`,
      'barrel.js': `export { hot as alias } from './data.js'`,
      'data.js': `export const hot = 202`,
    },
    probe: 'B.result',
    inspect(code) {
      const declarations = bundleStatements(code).flatMap(stmt => stmt.declarations ?? [])
      const width = value => declarations.find(decl => decl.init?.value === value).id.value.length
      assert.equal(width(shadowed ? 201 : 202), 1, 'the highest frequency eligible binding should fit in one byte')
      assert.ok(width(shadowed ? 202 : 201) > 1)
    },
  }
}

// The first file is the entry. Modules append to a global log; the probe then reads the entry
// namespace B in strict code. `reference` replaces a source which V8 cannot parse.
const cases = [
  allocationCase(false),
  allocationCase(true),

  { name: 'declaration order, dead heads, split exports and ASI', pass: 'declarations', files: {
    'entry.js': `
      const unused = 'dead-top'
      export const first = log.push('one'), second = log.push('two');
      export const third = log.push('three');
      const deadBetween = 'dead-middle';
      export const final = first + second + third;
      function collect() {
        const gone = 'dead-local'; const before = log.push('before')
        const discarded = 'dead-asi'
        const { value } = { value: before + final };
        let step = value; let seen = ++step;
        var x = 3; var y = x + seen;
        if (false) var guarded = 1; var outside = 2;
        return [before, value, seen, y, guarded, outside];
      }
      export const result = collect();`,
  }, probe: '[B.first, B.second, B.third, B.final, B.result]', absent: ['dead-top', 'dead-middle', 'dead-local', 'dead-asi'] },

  { name: 'conditional returns preserve test order, lazy arms and sequences', pass: 'conditional', files: {
    'entry.js': `
      function choose(x) { if (log.push(x) && x) { return log.push('yes') } else { return log.push('no') } }
      function guard(x) { if (x) return 1
        return 2 }
      function sequence(x) { if (x) return (log.push('a'), 3); return log.push('b'), 4 }
      function outer(x, y) { if (x) if (y) return 5; return 6 }
      function nested(x) { if (x) { if (x > 1) return 7; else return 8 } else return 9 }
      export const result = [choose(0), choose(1), guard(0), guard(1), sequence(0), sequence(1),
        outer(0, 1), outer(1, 1), nested(0), nested(1), nested(2)];`,
  }, probe: 'B.result' },

  { name: 'guard chains evaluate only the winning arm and stop at statement boundaries', files: {
    'entry.js': `
      function tier(n) {
        if (log.push('one') && n === 1) { return 'first' }
        if (log.push('two') && n === 2) return 'second'
        if (n === 3) { return 'third' } else { return 'last' }
      }
      function sequence(n) {
        if (n === 1) return log.push('seq'), 11
        if (n === 2) return 22
        return 33
      }
      function incomplete(n) {
        if (n === 1) return 1
        if (n === 2) return 2
        log.push('other')
        return 3
      }
      function outer(a,b) { if (a) if (b) return 4; if (b) return 5; return 6 }
      export const result = [tier(1), tier(2), tier(3), tier(0), sequence(1), sequence(2), sequence(3),
        incomplete(0), incomplete(1), outer(0,1), outer(1,1), outer(1,0)]`,
  }, probe: 'B.result', absent: ["return'first'", "return'second'"] },

  { name: 'braces keep dangling else, lexical scope, labels and statement boundaries', pass: 'braces', files: {
    'entry.js': `
      function run(a, b) {
        if (a) { if (b) log.push('both') } else { log.push('neither') }
        if (a) { let local = b; log.push(local) }
        let x = 0;
        do { x++ } while (x < 2);
        while (x < 4) { ++x }
        exit: for (let i = 0; i < 3; i++) { if (i === 1) { break exit } log.push(i) }
        if (a) { return x } else { return -x }
      }
      export const result = [run(true, false), run(false, true), run(true, true)];`,
  }, probe: 'B.result' },

  { name: 'group removal respects optional chains, for headers and sequence operands', pass: 'parentheses', files: {
    'entry.js': `
      function collect(...args) { return args }
      const x = (3 + 4); const result = collect((x), (log.push('once'), x + 1), [(x * 2)]);
      const where = { key: true };
      for (let seen = ('key' in where); seen; seen = false) log.push('in');
      let failure; try { failure = (null?.x).y } catch (error) { failure = error.name }
      export const values = [result, failure, (x + 1) * 2, (null ?? x) || 0];`,
  }, probe: 'B.values' },

  { name: 'boolean coercion keeps object truthiness and evaluates the test once', pass: 'booleans', files: {
    'entry.js': `
      function truth(value) { if (log.push('read') && value) return true; return false }
      function inverse(value) { if (value) { return false } else { return true } }
      function test(value) { if (!!value) log.push('truthy'); switch (!!value) { case true: return 1; default: return 2 } }
      export const result = [truth(0), truth({}), inverse(''), inverse([]), test(0), test('yes'), !true, !false];`,
  }, probe: 'B.result' },

  { name: 'repeated local reads preserve falsy values, ASI and branch precedence', files: {
    'entry.js': `
      export function choose(value, fallback) {
        const left = value ? value : fallback
        const right = value ? fallback : value
        const mixed = value ? value : fallback ?? 7
        return [left, right, mixed, value ? value : () => fallback, value ? 0 : value]
      }
      let reads = 0;
      Object.defineProperty(globalThis, 'changing', {get() { return ++reads }})
      export const observed = changing ? changing : 'missing'
      const o = {get x() { return ++reads }}
      export const member = o.x ? o.x : null`,
  }, probe: `[B.choose(0, null), B.choose('', 3), B.choose(false, 2), B.choose(1, 2),
    B.choose(null, 4)[3](), B.observed, B.member]` },

  { name: 'comparison arms keep side effects, coercion, names and unordered values', files: {
    'entry.js': `
      const read = v => { log.push('read'); return v };
      class Card {}
      const object = { [Symbol.toPrimitive]() { log.push('coerced'); return 'number' } };
      const flag = null;
      export const result = [
        typeof read(42) === 'number' ? true : false,
        'undefined' !== typeof neverDeclared ? false : true,
        (typeof read(Card) === typeof read(read)) ? false : true,
        typeof read(42) === object, object !== typeof read(42),
        read(0) === '0' ? false : true, read(0) == '0' ? false : true,
        NaN < 1 ? false : true, NaN >= 1 ? true : false,
        flag && read(1) === 1 ? true : false, typeof read(1) + '!' === 'number!',
        read.name, Card.name
      ]`,
  }, probe: 'B.result', absent: ["==='number'?", "'undefined'!==typeof"] },

  { name: 'trailing separators never erase an array hole or skip an iterator step', files: {
    'entry.js': `
      import {item,} from './values.js'
      function collect(first, second,) { return [first, second, arguments.length,] }
      const show = (value,) => value;
      const sparse = [item,,];
      function* values() { log.push('first'); yield 1; log.push('second'); yield 2 }
      const [first,,] = values();
      const {second,} = {second: 2,};
      export const result = [collect(first, show(second,),), sparse.length, 1 in sparse, [,,].length, show.name,]`,
    'values.js': `const item = 4; export {item,}`,
  }, probe: 'B.result', absent: [',)', ',}'] },

  { name: 'concise returns keep objects, sequence results, directives and line breaks', pass: 'returns', files: {
    'entry.js': `
      const object = value => { return { value } };
      const pair = value => { return log.push('once'), value + 1 };
      const compute = value => { return value * 3 };
      function done(flag) { if (flag) return 4; log.push('done'); return; }
      const stop = () => { return
        log.push('never') };
      function strict() { 'use strict'; return this }
      function read(undefined) { return undefined }
      function local() { return undefined; var undefined = 2 }
      function early(flag) { if (flag) { return undefined } log.push('later'); return undefined }
      const empty = () => { return undefined };
      export const result = [object(2), pair(3), compute(7), done(0), done(1), stop(), strict(),
        read(42), local(), early(true), early(false), empty()];`,
  }, probe: 'B.result' },

  { name: 'live parameter and body references compete for the last letter', files: {
    'entry.js': `
      export function parameter(cold, hot) {
        function discarded() { return [cold, cold, cold, cold, cold, cold, cold] }
        const local = 321;
        return [[${free}], hot, hot, hot, hot, local, cold];
      }
      export function body(cold, warm) {
        const local = 322;
        return [[${free}], local, local, local, local, cold, warm, warm];
      }
      export const unrelated = t => t;`,
  }, probe: '[B.parameter(1, 2), B.body(3, 4), B.unrelated(5)]', absent: ['discarded'],
  inspect(code) {
    const statements = bundleStatements(code)
    const [parameter, body] = statements.filter(stmt => stmt.type === 'FunctionDeclaration')
    const hot = parameter.params[1].pat.value
    const local = body.body.stmts[0].declarations[0].id.value
    assert.equal(hot.length, 1, 'dead reads must not outrank the hot parameter')
    assert.equal(local, hot, 'the hotter body binding can reuse the same short spelling')
  } },

  { name: 'independent closures reuse a letter, capturing closures cannot', files: {
    'entry.js': `
      export function outer(parameter) {
        log.push([${free}]);
        return [inner => [inner, inner], inner => [inner, parameter]];
      }`,
  }, probe: 'B.outer(9).map(read => read(4))',
  inspect(code) {
    const statements = bundleStatements(code)
    const outer = statements.find(stmt => stmt.type === 'FunctionDeclaration')
    const [independent, capture] = outer.body.stmts.at(-1).argument.elements
    const name = outer.params[0].pat.value
    assert.equal(name.length, 1)
    assert.equal(independent.expression.params[0].value, name)
    assert.notEqual(capture.expression.params[0].value, name)
  } },

  { name: 'reparented default closures, hoisted vars and fixed letters', files: {
    'entry.js': `
      const factory = (original, read = (inner = () => original) => inner()) => {
        var original;
        { let t = 7; var value = t + original; }
        try { throw 3 } catch (e) { const detail = e + value; log.push(detail) }
        return [read(), original, value, typeof \\u0024, typeof \\u005f];
      };
      export const result = factory(11);`,
  }, probe: 'B.result' },

  { name: 'a wide parameter list gives the last parameter priority over unused ones', files: {
    'entry.js': `
      export function wide(${Array.from({ length: 80 }, (_, i) => `parameter${i}`).join(',')}) {
        return [parameter79, parameter79, parameter79, parameter0];
      }`,
  }, probe: 'B.wide(...Array.from({length:80}, (_, i) => i))',
  inspect(code) {
    const statements = bundleStatements(code)
    const wide = statements.find(stmt => stmt.type === 'FunctionDeclaration')
    assert.equal(wide.params.at(-1).pat.value.length, 1)
  } },

  { name: 'all short names shadowed inside nested defaults and a class', files: {
    'entry.js': `
      import { answer } from './values.js';
      const make = (${[...letters].join(',')}) => class View {
        field = answer;
        read(get = () => answer) { try { throw answer } catch (caught) { return [caught, get(), this.field, a, t] } }
      };
      const View = make(${[...letters].map((_, i) => i).join(',')});
      export const result = new View().read();`,
    'values.js': `export const answer = 824;`,
  }, probe: 'B.result' },

  { name: 'short names cannot capture namespace or generator references', files: {
    'entry.js': `
      import * as values from './values.js'; import { read } from './isolated.js';
      const fetch = (${[...letters].join(',')}) => [values.answer, read(), read.name];
      export const result = fetch(7);`,
    'values.js': `export const answer = 314;`,
    'isolated.js': `
      import { answer } from './values.js';
      using a = { [Symbol.dispose]() { log.push('disposed') } };
      export function read() { return answer }`,
  }, probe: 'B.result' },

  { name: 'a hoisted var avoids inner lexical declarations even at the write site', files: {
    'entry.js': `
      { const t = 12; var result = t + 3; log.push(t) }
      export { result };
      export const reads = [${free}, result, result, result];`,
  }, probe: '[B.result, B.reads]' },

  { name: 'JSX runtime references avoid parameter capture', files: {
    'entry.jsx': `export const view = (${[...letters].join(',')}) => <section><p>{a}</p><p>{t}</p></section>`,
    'react/jsx-runtime': `export const jsx = (type, props) => [type, props.children]; export { jsx as jsxs }`,
  }, reference: { 'entry.jsx': `export const view = (a, ...rest) => ['section', [['p', a], ['p', rest[18]]]]` },
    probe: 'B.view(...Array.from({length:54}, (_, i) => i))' },

  { name: 'wide graph skips reserved words, escaped free names and unrenamed locals', files: {
    'entry.js': `
      import { value } from './local.js';
      ${Array.from({ length: 900 }, (_, i) => `const item${i} = ${i};`).join('')}
      export const all = [${Array.from({ length: 900 }, (_, i) => `item${i}`).join(',')}];
      export const result = [typeof \\u0061a, typeof ab, typeof ac, value()];`,
    'local.js': `function longer() { return 42 } export function value() { function da() { return longer() } return da() }`,
  }, probe: '[B.all, B.result]' },

  { name: 'shared state through a diamond', files: {
    'entry.js': `
      import { left } from './left.js'; import { right } from './right.js'; import { count, bump } from './state.js';
      log.push(['entry', count]); export { left, right, count, bump };`,
    'left.js': `import { bump, count } from './state.js'; log.push(['left', bump()]); export const left = () => count;`,
    'right.js': `import { bump as raise, count as total } from './state.js'; log.push(['right', raise(2)]); export { total as right };`,
    'state.js': state,
  }, probe: `[B.count, B.left(), B.right, B.bump(5), B.count, B.left(), B.right]` },

  { name: 'cyclic hoisted functions', files: {
    'entry.js': `
      import { odd, early, before } from './odd.js';
      export function even(n) { return n === 0 || odd(n - 1) }
      export var assigned = 'set'; log.push(['entry', before]); export { early, odd };`,
    'odd.js': `
      import { even, assigned } from './entry.js';
      export const early = [typeof even, even(0)]; export const before = assigned;
      export function odd(n) { return n !== 0 && even(n - 1) }
      export const later = () => assigned; log.push(['odd', odd(3)]);`,
  }, probe: `[B.even(6), B.odd(6), B.early, B.assigned]` },

  { name: 'hoisted anonymous default function', files: {
    'entry.js': `
      import { early } from './peer.js'; export { early };
      export default function (n) { return this === undefined ? n * 2 : 'bound' }`,
    'peer.js': `import twice from './entry.js'; export const early = twice(21); log.push(early);`,
  }, probe: `[B.early, B.default(4), typeof B.default]` },

  { name: 'self import', files: {
    'entry.js': `
      import * as self from './entry.js'; import { one as alias } from './entry.js';
      export let one = 1; export const step = () => { one += 1; return [self.one, alias, one] }; export { self };`,
  }, probe: `[B.step(), B.step(), B.self.self === B.self, B.self.one]` },

  { name: 'namespace identity and live reads', files: {
    'entry.js': `
      import * as direct from './state.js'; import { state as first } from './first.js';
      import { state as second } from './second.js'; import * as wrapper from './first.js';
      const key = 'count';
      const write = () => { try { direct[key] = 90; return 'written' } catch (error) { return error.name } };
      export const same = [direct === first, first === second, wrapper.state === direct];
      export const read = () => [direct.count, first[key], second?.count, wrapper.state.count, key in direct, 'none' in direct];
      export { first as state, write }; export const keys = Object.keys(direct);
      const { count: copied } = direct; export { copied };`,
    'first.js': `export * as state from './state.js';`,
    'second.js': `import * as state from './state.js'; export { state };`,
    'state.js': state,
  }, probe: `[B.same, B.read(), B.state.bump(4), B.read(), B.write(), B.state.count, B.keys, B.copied]` },

  { name: 'namespace keys include prototype setters and arbitrary export names', files: {
    'entry.js': `export * from './data.js'; import * as data from './data.js'; export {data}`,
    'data.js': `let value = 1; export function increment() { value++ }
      export {value as __proto__, value as class, value as "", value as "a-b", value as "1two"}`,
  }, probe: `[B.__proto__, B.increment(), B.data.__proto__, B.class, B[''], B['a-b'], B['1two']]` },

  { name: 'aliases and star re-exports', files: {
    'entry.js': `
      import * as all from './relay.js'; import { renamed as alias, 'quoted name' as quoted, own } from './relay.js';
      export * from './relay.js'; export { alias, quoted, own as 'own name' };
      export const keys = Object.keys(all); export const missing = ['shared' in all, 'default' in all, all.shared];`,
    'relay.js': `
      export * from './a.js'; export * from './b.js'; export const own = 'relay';
      export { default as 'quoted name', onlyA as renamed } from './a.js';`,
    'a.js': `export const shared = 'a', onlyA = 'A'; export default 'a default';`,
    'b.js': `export const shared = 'b', onlyB = 'B', own = 'b own';`,
  }, probe: `[B.alias, B.quoted, B['own name'], B.keys, B.missing, B.onlyA, B.onlyB, B.own]` },

  { name: 'one binding through two stars, and a star cycle', files: {
    'entry.js': `
      import { same, change } from './both.js'; import * as cycle from './p.js';
      change(); export { same }; export const names = Object.keys(cycle); export { fromP, fromQ } from './q.js';`,
    'both.js': `export * from './one.js'; export * from './two.js';`,
    'one.js': `export * from './origin.js';`,
    'two.js': `export { same, change } from './origin.js';`,
    'origin.js': `export let same = 'before'; export const change = () => { same = 'after' };`,
    'p.js': `export * from './q.js'; export const fromP = 'p';`,
    'q.js': `export * from './p.js'; export const fromQ = 'q';`,
  }, probe: `[B.same, B.names, B.fromP, B.fromQ]` },

  { name: 'default exports', files: {
    'entry.js': `
      import snapshot, { change as changeValue } from './value.js'; import live, { change as changeLive } from './live.js';
      import run, { swap } from './function.js'; import Kind from './class.js'; import { default as Named } from './named.js';
      import arrow from './arrow.js';
      const before = [snapshot, live, run()]; changeValue(); changeLive(); swap();
      export const values = [before, snapshot, live, run(), new Kind().read(), Kind.kind, new Named().self(), arrow(3)];
      export default values.length`,
    'value.js': `let value = 1; export default value; export const change = () => { value = 2 };`,
    'live.js': `let value = 1; export { value as default }; export const change = () => { value = 2 };`,
    'function.js': `export default function run() { return 'first' } export function swap() { run = () => 'second' }`,
    'class.js': `export default class { static kind = 'kind'; #value = 5; read() { return this.#value } }`,
    'named.js': `export default class Named { self() { return this instanceof Named } }`,
    'arrow.js': `export default (value, by = value) => value * by`,
  }, probe: `[B.values, B.default]` },

  { name: 'evaluation order', files: {
    'entry.js': `
      log.push('entry'); import './a.js'; export { late } from './late.js'; import './b.js'; import './a.js';
      import * as again from './b.js'; export * from './star.js'; log.push(Object.keys(again).length);`,
    'a.js': `import './deep/c.js'; log.push('a');`,
    'b.js': `log.push('b');`,
    'deep/c.js': `import '../b.js'; import './d.js'; log.push('c');`,
    'deep/d.js': `import '../a.js'; log.push('d');`,
    'late.js': `log.push('late'); export const late = true;`,
    'star.js': `log.push('star');`,
  }, probe: `B.late` },

  { name: 'shadowing, shorthand and colliding names', files: {
    'entry.js': `
      import { value, make, read as fetch } from './one.js'; import { value as other, read } from './two.js';
      const local = 'entry local', FlyrailBundle = 'entry bundle';
      const nested = (value = 'default', { other: inner = value } = {}) => { const read = { value, inner }; return { ...read, other } };
      const block = () => { const seen = [value]; { let value = 'block'; seen.push({ value }) } return seen };
      const caught = () => { try { throw 'thrown' } catch (value) { return { value } } };
      const loop = () => { const out = []; for (const value of [1, 2]) out.push(() => value); return out.map(f => f()) };
      const hoist = () => { const early = typeof read; var read = 'var'; return [early, read] };
      export const all = [{ value, other, local, FlyrailBundle }, nested(), nested('given', { other: 'x' }), block(), caught(),
        loop(), hoist(), make('made'), { fetch: fetch(), read: read(), value: { value } }];`,
    'one.js': `
      const local = 'one local'; export const value = 'one';
      export const make = value => { const inner = local; return { value, inner, local } }; export const read = () => ({ local, value });`,
    'two.js': `const local = 'two local'; export const value = 'two'; export function read() { return { local, value } }`,
  }, probe: `B.all` },

  { name: 'free globals beside renamed bindings', files: {
    'entry.js': `
      import './globals.js'; import { names } from './names.js'; import * as builtins from './builtins.js';
      const first = 'first', second = 'second', third = 'third';
      export const result = [first, second, third, a, b, c, e, t, $, _, typeof missing, names, builtins.Object, Object.keys({ kept: 1 })];`,
    'globals.js': `for (const name of ['a', 'b', 'c', 'e', 't', '$', '_']) globalThis[name] = 'global ' + name;`,
    'names.js': `const a = 'module a', b = 'module b', $ = 'module $'; export const names = { a, b, $, c, t };`,
    'builtins.js': `const Object = 'local Object', Symbol = 'local Symbol'; export { Object, Symbol };`,
  }, probe: `B.result` },

  { name: 'receiver of imported calls', files: {
    'entry.js': `
      import who, { receiver, box } from './receiver.js'; import * as ns from './receiver.js';
      const top = this, arrow = () => this;
      export const calls = [receiver(), receiver\`tag\`, (0, receiver)(), receiver?.(), who(), top === undefined, arrow() === undefined];
      export const kept = [ns.self() === ns, box.self() === box, (box.self)() === box, new receiver() instanceof receiver];`,
    'receiver.js': `
      export function receiver() { return this === undefined } export default receiver;
      export function self() { return this } export const box = { self };`,
  }, probe: `[B.calls, B.kept]` },

  { name: 'writes to imports fail when evaluated', files: {
    'entry.js': `
      import { count, bump } from './state.js'; import * as ns from './state.js';
      import { attempt } from './attempt.js';
      const failures = [() => count++, () => count = 2, () => ns = 1, () => ({ count } = { count: 3 })].map(attempt);
      export const result = [failures, count, ns.count, bump(), count];`,
    'state.js': state,
    'attempt.js': attempt,
  }, probe: 'B.result' },

  { name: 'wrapper names and escaped identifiers', files: {
    'entry.js': String.raw`
      import { counter as c\u006funt, add } from './state.js';
      const $$ = 8, $$$n = 2, \u0024\u0024\u0024\u0024d = 3;
      export default [typeof N, typeof I, typeof G, $$, $$$n, $$$$d, count, (add)(), count]`,
    'state.js': `export let counter = 0; export function add() { if (this === undefined) counter++; return counter }`,
  }, probe: 'B.default' },

  { name: 'exported patterns and writes', files: {
    'entry.js': `
      import { x, z, rest, index, item, unset, run, numbers } from './patterns.js';
      const before = [x, z, rest, index, item, unset]; run();
      export const result = [before, [x, z, rest, index, item, unset], [...numbers(3)]]; export * from './patterns.js';`,
    'patterns.js': `
      export let { x, y: [, z = 'fallback'], ...rest } = { x: 1, y: [2], more: 3 };
      export let index = 0, item, unset;
      export function run() {
        for (index = 5; index < 8; index++); for (item of ['p', 'q']); x **= 2; --x;
        ({ x: z, ...rest } = { x: 'assigned', other: 4 }); unset ??= [index++, ++index];
      }
      export function* numbers(count) { while (count) yield count-- }`,
  }, probe: `[B.result, B.x, B.z, B.rest, B.index, B.item, B.unset]` },

  { name: 'hoisted declarations keep names and live identities across scopes', files: {
    'entry.js': `
      import { read as first, label as left, make as create } from './left.js';
      import { read as second, label as right, make } from './right.js';
      const capture = ($a, $b, read) => [first(), second(), $a, $b, read];
      export const result = [capture(1, 2, 3), first.name, second.name, first !== second,
        left.name, right.name, create.name, make.name, create(), make()];`,
    'left.js': `const value = 1; export function read() { return value }
      export const label = () => read(), make = function () { return label() }`,
    'right.js': `const value = 2; export function read() { return value }
      export const label = () => read(), make = function () { return label() }`,
  }, probe: 'B.result' },

  { name: 'original function spellings cannot capture free globals or nested locals', files: {
    'entry.js': `
      import { noSuchGlobal as a, nested as b, hidden as c, Object as obj, Symbol as sym } from './helpers.js';
      function call() {
        function nested() { return 'local' }
        const hidden = () => 'shadow';
        return [a.name, b.name, c.name, b(), c(), nested(), hidden(), typeof noSuchGlobal]
      }
      export const value = [call(), obj.name, sym.name, typeof Object.keys, typeof Symbol.iterator];`,
    'helpers.js': `
      export function noSuchGlobal() {}
      export function nested() { return 1 }
      export function hidden() { return 2 }
      export function Object() {}
      export function Symbol() {}`,
  }, probe: 'B.value' },

  { name: 'escaped free reads and short local names remain distinct', files: {
    'entry.js': String.raw`
      import { escaped as imported, t as other } from './lib.js';
      export function run(original) { return [typeof esc\u0061ped, imported.name, other(), other.name, original] }`,
    'lib.js': `export function escaped() {} export function t() { return 42 }`,
  }, probe: 'B.run(9)' },

  { name: 'inferred names belong to a binding, not every spelling in a module', files: {
    'entry.js': `
      export const handler = () => 'outer'
      const localAlias = function explicit() { return explicit.name }
      const classAlias = class Named {}
      function render(handler) { return handler + handler }
      function assign() {
        let callback
        function set() { callback ||= async function* () {} }
        set()
        return [callback.name, ((callback) => callback + 1)(3)]
      }
      function defaults({ action = function*() {} } = {}) { return action.name }
      function redeclare(task) { var task = function () {}; return task.name }
      export const result = [handler.name, render(4), localAlias(), classAlias.name,
        assign(), defaults(), redeclare(), (class extends class {} {}).name]`,
  }, probe: 'B.result', absent: ['localAlias', 'classAlias', 'function render(handler)'] },

  { name: 'preserved name survives hoisting, reexports and reassignment', files: {
    'entry.js': `import { relay } from './relay.js'; export { relay };
      import * as api from './child.js'; export const first = [relay.name, api.next === relay, relay(), api.next.name]`,
    'relay.js': `export { next as relay } from './child.js'`,
    'child.js': `function updated() { return 42 } export function next() { next = updated; return 1 }`,
  }, probe: '[B.first, B.relay(), B.relay.name]' },

  { name: 'dead class chain follows named, default and star reexports in evaluation order', files: {
    'entry.js': `
      import { Panel as Root } from './barrel.js';
      class DiscardedLeaf extends Root { label = log.push('instance'); method() { return 'dead-leaf' } }
      export const value = 42;`,
    'barrel.js': `export * from './panel.js';`,
    'panel.js': `
      import Parent from './base.js';
      log.push('panel');
      export class Panel extends Parent { method() { return 'dead-panel' } }`,
    'base.js': `log.push('base'); export default class BaseView { render() { return 'dead-base' } }`,
  }, probe: 'B.value', absent: ['DiscardedLeaf', 'BaseView', 'Panel', 'dead-leaf', 'dead-panel', 'dead-base'] },

  { name: 'an opaque base keeps prototype reads but not dead methods or their imports', files: {
    'entry.js': `
      import { Component } from './host.js'; import { helper } from './helper.js';
      log.push('before');
      class Wrapper extends Component {
        initialized = log.push('instance');
        render() { return helper('dead-render') }
      }
      class DeadChild extends Wrapper { #value = 'dead-child' }
      log.push('after'); export const result = 1;`,
    'host.js': `
      export const Component = new Proxy(class {}, {
        get(target, key) { log.push('read:' + String(key)); return target[key] }
      });`,
    'helper.js': `log.push('helper'); export function helper(value) { return ['dead-dependency', value] }`,
  }, probe: 'B.result', absent: ['DeadChild', 'dead-child', 'dead-dependency', 'dead-render', 'instance'] },

  { name: 'a used derived class retains its ancestry and fields', files: {
    'entry.js': `
      import { Middle } from './middle.js';
      class Leaf extends Middle { suffix = 'leaf'; text() { return super.text() + this.suffix } }
      export const value = new Leaf().text();`,
    'middle.js': `import { Base } from './base.js'; export class Middle extends Base {
      text() { return super.text() + 'middle:' }
    }`,
    'base.js': `export class Base { prefix = 'base:'; text() { return this.prefix } }`,
  }, probe: 'B.value' },

  { name: 'an unused class must still fail across a cycle', throws: 'ReferenceError', files: {
    'entry.js': `import './early.js'; export class Later {}`,
    'early.js': `import { Later } from './entry.js'; log.push('early'); class Early extends Later { run() { return 'dead-early' } }`,
  }, absent: ['dead-early'] },

  { name: 'a later class in the same module is not initialized', throws: 'ReferenceError', files: {
    'entry.js': `class Unused extends Later { method() {} } class Later {}`,
  } },

  { name: 'a superclass reassigned by an exported function is not stable', throws: 'TypeError', files: {
    'entry.js': `import { Base as Parent, invalidate } from './base.js'; invalidate(); class Dead extends Parent { field = 'dead-field' }`,
    'base.js': `export class Base {} export function invalidate() { Base = () => 1; log.push('changed') }`,
  }, absent: ['dead-field'] },

  { name: 'writes through a destructuring alias disqualify an earlier class', throws: 'TypeError', files: {
    'entry.js': `import { View } from './base.js'; class Dead extends View {}`,
    'base.js': `export class View {} ({ next: View } = { next: 3 })`,
  } },

  { name: 'loop assignment invalidates an imported class proof', throws: 'TypeError', files: {
    'entry.js': `import { View } from './base.js'; class Dead extends View { render() { return 'dead-loop' } }`,
    'base.js': `export class View {} for (View of [1]) log.push('assigned');`,
  }, absent: ['dead-loop'] },

  { name: 'an unused subclass of a namespace must still throw', throws: 'TypeError', files: {
    'entry.js': `import * as ns from './base.js'; class Dead extends ns { constructor() { super('dead-ns') } }`,
    'base.js': `export class View {}`,
  }, absent: ['dead-ns'] },

  { name: 'an entry namespace keeps a reexported class live', files: {
    'entry.js': `export * as ui from './view.js'`,
    'view.js': `import { Component } from './host.js'; export class Button extends Component {
      render() { return 'button:' + this.value }
    }`,
    'host.js': `export const Component = class { value = 9 }`,
  }, probe: 'new B.ui.Button().render()' },

  { name: 'a function prototype can be a primitive', throws: 'TypeError', files: {
    'entry.js': `import { Base } from './base.js'; class Dead extends Base { method() { return 'dead-method' } }`,
    'base.js': `export function Base() {} Base.prototype = 42;`,
  }, absent: ['dead-method'] },

  { name: 'an opaque superclass can throw while reading prototype', throws: 'RangeError', files: {
    'entry.js': `import { Base } from './base.js'; class Dead extends Base { method() { return 'dead-proxy' } }`,
    'base.js': `export const Base = new Proxy(class {}, { get() { log.push('prototype'); throw new RangeError() } });`,
  }, absent: ['dead-proxy'] },

  { name: 'computed keys, static initialization and complex heritage are observable', files: {
    'entry.js': `
      import { Base } from './base.js';
      class Key extends Base { [log.push('computed')]() {} }
      class Field extends Base { static value = log.push('field') }
      class Block extends Base { static { log.push('block') } }
      let inspect;
      class Escapes extends (inspect = () => Escapes, Base) { method() { return 'kept' } }
      export const value = new (inspect())().method();`,
    'base.js': `export class Base {}`,
  }, probe: 'B.value' },

  { name: 'a hoisted class keeps its inner name after reassignment', files: {
    'entry.js': `
      import { early, Model, rename } from './model.js';
      export function build() { return Model }
      export function inspect() { try { return Model.name } catch (e) { return e.name } }
      const initial = new Model(); const before = [initial instanceof build(), Model.title];
      rename(); export const result = [early, before, initial.self() !== Model, build() === Model, Model.name];`,
    'model.js': `
      import { inspect } from './entry.js'; export const early = inspect();
      export class Model { static title = this.name; self() { return Model } }
      export function rename() { Model = class Other {} }`,
  }, probe: 'B.result' },

  { name: 'cycle between isolated and shared declarations', files: {
    'entry.js': `
      import { early, f, change } from './peer.js';
      export function check() { return f.name }
      export const before = [early, f(), check()]; change(); export const after = [f(), check()];`,
    'peer.js': `
      import { check } from './entry.js';
      export function f() { return 1 }
      export const early = check();
      export function change() { f = () => 2 }`,
  }, probe: '[B.before, B.after]' },

  { name: 'a var initialized inside catch remains a module binding', files: {
    'entry.js': `import { value } from './a.js'; export const result = [value, typeof value]`,
    'a.js': `try { throw 1 } catch (value) { var value = 4; log.push(value) } export { value }`,
  }, probe: 'B.result' },

  { name: 'module disposal precedes importer', files: {
    'entry.js': `import { value } from './resource.js'; log.push('entry'); export { value };`,
    'resource.js': `using r = { [Symbol.dispose]() { log.push('dispose') } }; export const value = 7; log.push('body');`,
  }, probe: 'B.value' },

  { name: 'destructuring import writes and reads', files: {
    'entry.js': `
      import { key, value } from './source.js';
      const caught = fn => { try { fn() } catch (e) { return e.name } };
      let result; ({ [key()]: result = key() } = {});
      export const values = [result, caught(() => { for (value of [2]) {} }), caught(() => { [value] = [4] }), value];`,
    'source.js': `export function key() { return this === undefined ? 'ok' : 'bound' } export let value = 1`,
  }, probe: 'B.values' },

  { name: 'module joins without semicolons', files: {
    'entry.js': `import './one.js'\nimport './two.js'\nimport './three.js'\nimport './four.js'\nexport const done = true // end`,
    'one.js': `const value = () => log.push('one')\nvalue() // trailing comment`,
    'two.js': `(function () { log.push(['two', this === undefined]) })()\nconst last = log`,
    'three.js': `[1, 2].forEach(n => log.push(n))\nlet text = 'x' /* open */`,
    'four.js': `'use strict';\n/x/.test('x') && log.push('four')`,
  }, probe: `B.done` },

  { name: 'Unicode', files: {
    'entry.js': String.raw`
      import { café, 𝐀 as bold, 'имя ☃' as named, text } from './größe.js';
      export { café, bold as '😀' }; export const all = { café, bold, named, text, '𝐀': '\u{1f600}' };`,
    'größe.js': String.raw`
      const caf\u00e9 = 'coffee ☕'; const 𝐀 = '𝐀'; const имя = 'снег'; export { café, 𝐀, имя as 'имя ☃' };
      export const text = ['\u2028', '😀'.length, ${'`é ${имя}`'}, /^.$/u.test('😀')];`,
  }, probe: `[B.café, B['😀'], B.all]` },

  { name: 'caught reads before initialization', files: {
    'entry.js': `
      import { early, retry } from './peer.js';
      export const later = 'ready'; export class Later {} export let slow = 1; export default 40 + 2;
      log.push('entry'); export { early, retry };`,
    'peer.js': `
      import { attempt } from './attempt.js'; import value, { later, Later, slow } from './entry.js'; import * as ns from './entry.js';
      const reads = [() => later, () => typeof later, () => new Later() instanceof Later, () => slow, () => value, () => ns.later];
      export const early = reads.map(attempt); export const retry = () => reads.map(attempt); log.push('peer');`,
    'attempt.js': attempt,
  }, probe: `[B.early, B.retry()]` },

  { name: 'uncaught read before initialization', throws: 'ReferenceError', files: {
    'entry.js': `import './first.js'; import './peer.js'; export const later = 1; log.push('unreachable');`,
    'first.js': `log.push('first');`,
    'peer.js': `import { later } from './entry.js'; log.push('peer'); export const now = later + 1; log.push('unreachable');`,
  } },

  { name: 'bare identifiers and JSX', files: {
    'app/entry.jsx': `
      import { label } from '../label.js'; import scoped from '@scope/kit/index.js'; import { answer } from 'answer';
      const jsx = 'local jsx'; export const view = <section id="a"><b>{label}</b>{scoped}</section>; export { jsx, answer };`,
    'label.js': `export const label = 'label';`,
    '@scope/kit/index.js': `export { default } from './part.js';`,
    '@scope/kit/part.js': `export default 'scoped';`,
    answer: `export const answer = 42;`,
    'react/jsx-runtime': `
      export const Fragment = 'fragment'; export const jsx = (type, props, key) => ({ type, props, key });
      export const jsxs = (type, props, key) => ({ type, props, key, several: true });`,
  }, reference: { 'app/entry.jsx': `
      import { jsx as one, jsxs as several } from 'react/jsx-runtime';
      import { label } from '../label.js'; import scoped from '@scope/kit/index.js'; import { answer } from 'answer';
      const jsx = 'local jsx'; export { jsx, answer };
      export const view = several('section', { id: 'a', children: [one('b', { children: label }), scoped] });`,
  }, probe: `[B.view, B.jsx, B.answer]` },

  { name: 'grouped JSX before retained and discarded declarators', files: {
    'entry.jsx': `
      export const a = (<div/>), b = 1;
      const c = (<span/>), discarded = 'unused-tail'
      log.push(c);
      const d = (<p/>)
      log.push(d);`,
    'react/jsx-runtime': `export function jsx(type) { return type }`,
  }, reference: { 'entry.jsx': `
    export const a = 'div', b = 1;
    log.push('span', 'p');`,
  }, probe: '[B.a, B.b]', absent: ['unused-tail'] },

  { name: 'pure direct calls with unused results', files: {
    'entry.js': `
      import { memo, forwardRef, createContext } from './react.js';
      const a = /*@__PURE__*/ memo(function Dead() { return 'dead-memo' });
      const b = /* #__PURE__ */ forwardRef(() => 'dead-ref');
      const c = /* @__PURE__ */ createContext({ tag: 'dead-context' });
      const d = /*#__PURE__*/ new Map([['dead-map', 1]]);
      export const live = /*@__PURE__*/ memo(() => 'live-memo');`,
    'react.js': `
      log.push('loaded');
      export function memo(f) { return f }
      export function forwardRef(f) { return f }
      export function createContext(value) { return { value } }`,
  }, probe: 'B.live()', absent: ['dead-memo', 'dead-ref', 'dead-context', 'dead-map'] },

  { name: 'pure annotation does not cover arguments, iterators, accessors or the next call', files: {
    'entry.js': `
      function identity(x) { return x }
      const obj = { get value() { log.push('getter') }, get f() { log.push('lookup'); return identity } };
      const a = /* @__PURE__ */ identity(log.push('first'), log.push('second'));
      const b = /* @__PURE__ */ identity(obj.value);
      const c = /* @__PURE__ */ identity(...{ *[Symbol.iterator]() { log.push('spread'); yield 1 } });
      const d = /* @__PURE__ */ obj.f(1);
      const e = /* @__PURE__ */ identity(() => log.push('second call'))();
      function impure() { log.push('impure') }
      const f = /* not @__PURE__ */ impure();
      const g = // /* @__PURE__ */
        impure();
      const h = /* @__PURE__ */ new Map(log.push('throws'));`,
  }, throws: 'TypeError' },

  { name: 'unused function locals, recursion, shadowing, writes and closures', files: {
    'entry.js': `
      export function make(value) {
        const head = 'unused-head', kept = 8, middle = 'unused-middle', last = 3, tail = 'unused-end'
        let state = 0
        const outer = 'unused-shadow'
        function unusedA() { return ['unused-cycle', unusedB()] }
        function unusedB() { return unusedA() }
        async function* unusedAsync() { yield 'unused-generator' }
        const helper = () => 'unused-closure';
        const unused = () => helper();
        function step() { state += value; return state }
        { const outer = 'shadow'; log.push(outer) }
        const effect = log.push('init');
        const dead = /* @__PURE__ */ Boolean('unused-call')
        return () => [step(), kept, last]
      }
      const read = make(2); export const result = [read(), read()];`,
  }, probe: 'B.result', absent: ['unused-head', 'unused-middle', 'unused-end', 'unused-cycle',
    'unused-generator', 'unused-closure', 'unused-call', 'unused-shadow'] },

  { name: 'local pruning cannot expose a strict directive to non-simple parameters', files: {
    'entry.js': `
      export function f(x = 1) { function unused() { return 'dead-function' } 'use strict'; return x }
      export function g({ x }) {
        "existing directive";
        const gone = 'dead-asi'
        "use strict"
        return x
      }
      export const h = (...args) => {
        const gone = 'dead-first', alsoGone = 'dead-last'
        'use strict'; return args
      }`,
  }, probe: '[B.f(), B.g({x:2}), B.h(3,4)]', absent: ['dead-function', 'dead-asi', 'dead-first', 'dead-last'] },

  { name: 'a local initializer may read this before super', throws: 'ReferenceError', files: {
    'entry.js': `class Derived extends Object { constructor() { const unused = this; super() } } new Derived()`,
  } },

  { name: 'unused local can still see the temporal dead zone', throws: 'ReferenceError', files: {
    'entry.js': `function run() { const a = () => later; const value = a(); const later = 1 } run()`,
  } },

  { name: 'local ranges move with JSX keys', files: {
    'entry.jsx': `export const view = <p key={(() => { const unused = 'unused-key'; return 8 })()}
      onClick={() => { const unused = 'unused-event'; return 12 }}>Label</p>`,
    'react/jsx-runtime': `export const jsx = (type, props, key) => ({ type, props, key })`,
  }, reference: { 'entry.jsx': `export const view = { type: 'p', key: 8, props: { onClick: () => 12 } }` },
    probe: '[B.view.key, B.view.props.onClick()]', absent: ['unused-key', 'unused-event'] },

  { name: 'single-use constants preserve the value and the original use context', files: {
    'entry.js': `
      function price(count) {
        const week = 7 * 24, rate = 1250
        const amount = count * rate
        const flag = false
        const base = true
        const digits = 35
        const name = 4
        const twice = 12
        let changed = 3
        changed++
        return [week, amount, !flag, base ** 2, digits.toString(36), {name}, twice + twice, changed]
      }
      function write() { const value = 1; value++ }
      function before() { return later; const later = 42 }
      function closure() { return read(); const later = 3; function read() { return later } }
      function jump() { switch(1) { case 0: const missed = 4; case 1: return missed } }
      function error(fn) { try { return fn() } catch(e) { return e.name } }
      export const result = [price(3), error(write), error(before), error(closure), error(jump)]`,
  }, probe: 'B.result', absent: ['=168', '=1250'] },

  { name: 'known guards discard only unreachable code and keep var bindings and scopes', files: {
    'entry.js': `
      function choose() {
        const trace = false
        if (trace) { log.push('unused-trace') }
        if (true) { log.push('first') } else { var missing = log.push('unused-init') }
        if (1 === 2) { var other = log.push('unused-other') } else { log.push('second') }
        if (0) { log.push('unused-zero') } else { const hidden = 42; log.push(hidden) }
        if (false) { function nested() { var local = 1 } }
        if (false || log.push('condition')) { log.push('effect') }
        if ('0' == 0) { log.push('coerced') }
        if (false) { var late = 1 }
        return [missing, other, typeof hidden, typeof local, late]
      }
      function block(x = 1) { if (false) { log.push('unused-block') } 'use strict'; return x }
      export const result = [choose(), block()]`,
  }, probe: 'B.result', absent: ['unused-trace', 'unused-init', 'unused-other', 'unused-zero', 'unused-block'] },

  { name: 'integer folding, short circuits and inferred names', files: {
    'entry.js': `
      const __proto__ = () => 2;
      const arrow = () => 3;
      const exact = 7 * 6 + 2 * 50;
      const seconds = 24 * 60 * 60
      const never = false && log.push('unused-debug')
      const always = true || log.push('unused-branch');
      export const result = [exact, seconds, never, always, __proto__.name, arrow.name, __proto__(),
        4 - 9, 3 / 2, 9 % 4, 2 ** 4, 1 / 0, 0 / 0, 1 / -0, 4294967295 + 1,
        2 * 3 + 'x', '2' + 4, String(2n * 3n), 4 + log.push('live')];`,
  }, probe: 'B.result', absent: ['unused-debug', 'unused-branch', '7*6', '24*60', '2*50'] },

  { name: 'shaking follows aliases and drops an unreachable recursive group', files: {
    'entry.js': `
      import { read, tick } from './barrel.js';
      export const result = [read(), tick(), read()];`,
    'barrel.js': `export * from './counter.js'; export * from './other.js';`,
    'counter.js': `
      import { deadB } from './other.js';
      let value = 3, discarded = ['unused-pair', 2], step = 2;
      export const read = () => value;
      export function tick() { return value += step }
      export function deadA() { return deadB('unused-a') }`,
    'other.js': `
      import { deadA } from './counter.js';
      import * as unused from './namespace.js';
      log.push('other');
      export function deadB() { return [deadA(), unused, 'unused-b'] }
      export default async function () { return 'unused-async' }
      export class Dormant { method() { return 'unused-class' } }`,
    'namespace.js': `log.push('namespace'); export const dead = { tag: 'unused-ns' }`,
  }, probe: 'B.result', absent: ['unused-pair', 'unused-a', 'unused-b', 'unused-async', 'unused-class', 'unused-ns'] },

  { name: 'unused values with effects stay in order', files: {
    'entry.js': `import './effects.js'; export const value = log.slice()`,
    'effects.js': `
      const unused = 'unused-first', middle = log.push('middle'), last = 'unused-last';
      const getter = { get a() { log.push('get'); return 1 } };
      const read = getter.a;
      const obj = { [log.push('key')]: 4 };
      const list = [log.push('array')];
      const spread = { ...getter };
      const { a } = getter;
      class Setup { static { log.push('static') } }
      class Computed { [log.push('class key')]() {} }
      class Derived extends (log.push('extends'), Setup) {}
      class Field { static value = log.push('field') }
      const invoke = (() => log.push('invoke'))();
      export default log.push('default')`,
  }, probe: 'B.value', absent: ['unused-first', 'unused-last'] },

  { name: 'unused initializer still throws across a cycle', throws: 'ReferenceError', files: {
    'entry.js': `import './peer.js'; export const later = 1;`,
    'peer.js': `import { later } from './entry.js'; log.push('early'); const unused = later;`,
  } },

  { name: 'unused default and namespace do not retain dependencies', files: {
    'entry.js': `import './lib.js'; export const visible = 1`,
    'lib.js': `import * as ns from './extra.js'; export default () => [ns, 'unused-default']`,
    'extra.js': `export default 'unused-snapshot'; export const tag = 'unused-export'`,
  }, probe: 'B.visible', absent: ['unused-default', 'unused-snapshot', 'unused-export'] },

  { name: 'no exports', files: { 'entry.js': `log.push('ran')` }, probe: `null` },
]

// V8 must refuse to link each of these too.
const broken = [
  ['missing relative module', { 'entry.js': `import './absent.js'` }],
  ['missing bare module', { 'entry.js': `import value from 'absent'; export { value }` }],
  ['missing nested module', { 'entry.js': `import './a.js'`, 'a.js': `export * from './absent.js'` }],
  ['missing export', { 'entry.js': `import { none } from './a.js'; log.push(none)`, 'a.js': `export const some = 1` }],
  ['missing unused export', { 'entry.js': `import { none } from './a.js'`, 'a.js': `export const some = 1` }],
  ['missing re-export', { 'entry.js': `export { none } from './a.js'`, 'a.js': `export const some = 1` }],
  ['default through a star', { 'entry.js': `import value from './a.js'; log.push(value)`,
    'a.js': `export * from './b.js'`, 'b.js': `export default 1` }],
  ['ambiguous named import', { 'entry.js': `import { same } from './relay.js'; log.push(same)`,
    'relay.js': `export * from './a.js'; export * from './b.js'`, 'a.js': `export const same = 1`, 'b.js': `export const same = 1` }],
  ['ambiguous named re-export', { 'entry.js': `export { same as other } from './relay.js'`,
    'relay.js': `export * from './a.js'; export * from './b.js'`, 'a.js': `export let same`, 'b.js': `export let same` }],
  ['circular re-export', { 'entry.js': `export { x } from './a.js'`, 'a.js': `export { x } from './entry.js'` }],
]

// Valid modules, but outside one synchronous closed script.
const unsupported = [
  ['top-level await', { 'entry.js': `export const value = await 1` }],
  ['top-level await in a dependency', { 'entry.js': `import './a.js'`, 'a.js': `for await (const x of []) log.push(x)` }],
  ['dynamic import', { 'entry.js': `import './a.js'; export const load = () => import('./a.js')`, 'a.js': `log.push('a')` }],
  ['import.meta', { 'entry.js': `export const url = () => import.meta.url` }],
  ['module arguments', { 'entry.js': `export const f = () => typeof arguments` }],
  ['direct eval', { 'entry.js': `export const f = () => eval('1')` }],
]

// Differences here are reported, not asserted: the contract does not promise exotic objects or names.
const boundaryFiles = {
  'entry.js': `import * as inner from './other.js'; export { inner }; export { read as second } from './other.js';
    export let value = 1; export function read() {} export default function () {}`,
  'other.js': `export let value = 2; export function read() {}`,
}
const boundaries = [
  ['entry namespace tag', `Object.prototype.toString.call(B)`],
  ['inner namespace tag', `Object.prototype.toString.call(B.inner)`],
  ['entry has null prototype', `Object.getPrototypeOf(B) === null`],
  ['inner has null prototype', `Object.getPrototypeOf(B.inner) === null`],
  ['entry is extensible', `Object.isExtensible(B)`],
  ['inner is extensible', `Object.isExtensible(B.inner)`],
  ['entry descriptor', `Object.keys(Object.getOwnPropertyDescriptor(B, 'value')).sort().join()`],
  ['anonymous default name', `B.default.name`],
  ['colliding function names', `[B.read.name, B.second.name].join()`],
]

const list = files => Object.entries(files).map(([path, source]) => ({ path, source }))

function sandbox() {
  const context = createContext({})
  runInContext('globalThis.log = []', context)
  return context
}

async function link(files) {
  const context = sandbox()
  const modules = new Map(files.map(({ path, source }) => [path, new SourceTextModule(source, { context, identifier: path })]))
  const entry = modules.get(files[0].path)
  await entry.link((name, parent) => {
    const path = /^\.\.?\//.test(name) ? posix.join(posix.dirname(parent.identifier), name) : name
    if (!modules.has(path)) throw new Error(`No module ${path}`)
    return modules.get(path)
  })
  return { context, entry }
}

async function native(files) {
  const { context, entry } = await link(files)
  try {
    await entry.evaluate({ timeout })
  } catch (error) {
    return { context, throws: error.name }
  }
  context.FlyrailBundle = entry.namespace
  return { context }
}

function execute(code) {
  const context = sandbox()
  try {
    runInContext(code, context, { filename: 'bundle.js', timeout })
  } catch (error) {
    return { context, throws: error.name }
  }
  return { context }
}

// Both sides run the same probe inside their own realm. Text avoids comparing realms' prototypes.
function observe({ context, throws }, probe) {
  if (throws) return { throws, log: JSON.parse(runInContext('JSON.stringify(log)', context)) }
  return JSON.parse(runInContext(`(() => {
    'use strict'
    const B = FlyrailBundle
    const show = (key, value) => value === undefined ? '~undefined' : typeof value === 'function' ? '~function' : value
    const seen = { keys: Object.keys(B), value: ${probe}, log }
    return JSON.stringify({ ...seen, globals: Object.keys(globalThis).sort() }, show)
  })()`, context, { timeout }))
}

function bundle(files) {
  const input = JSON.stringify(files)
  const result = run('flyrail', input, 0, 'bundle', 1)
  assert.deepEqual(run('flyrail', input, 0, 'bundle', 4), result, 'Worker count changed the bundle')
  assert.equal(typeof result.code, 'string')
  assert.equal(result.modules, files.length)
  assert.equal(result.map.version, 3)
  assert.ok(!result.code.includes('sourceMappingURL'))
  const paths = new Set(files.map(file => file.path))
  for (const source of result.map.sources) assert.ok(paths.has(source), `Unexpected map source ${source}`)
  return result
}

async function checkCases() {
  for (const { name, files, reference = {}, throws, probe, absent = [], inspect, pass } of cases) {
    const expected = observe(await native(list({ ...files, ...reference })), probe)
    assert.equal(expected.throws, throws, `${name}: unexpected native outcome`)
    const { code } = bundle(list(files))
    assert.deepEqual(observe(execute(code), probe), expected, name)
    inspect?.(code)
    if (pass) {
      const isolated = only => JSON.parse(execFileSync(cli, ['flyrail', '0', 'bundle', '1'], {
        input: JSON.stringify(list(files)), env: { ...process.env, FLYRAIL_ONLY: only },
      })).code
      const baseline = isolated('none')
      const compact = isolated(pass)
      assert.deepEqual(observe(execute(baseline), probe), expected, `${name}: baseline`)
      assert.deepEqual(observe(execute(compact), probe), expected, `${name}: ${pass} alone`)
      assert.ok(Buffer.byteLength(compact) < Buffer.byteLength(baseline), `${name}: no reduction`)
    }
    for (const literal of absent) assert.ok(!code.includes(literal), `${name}: retained ${literal}`)
  }
}

function assertRejected(name, files) {
  let failure
  try {
    execFileSync(cli, ['flyrail', '0', 'bundle', '4'], { input: JSON.stringify(files), stdio: 'pipe' })
  } catch (error) {
    failure = error
  }
  assert.ok(failure, `${name}: accepted`)
  // Rust exits with 101 after a panic, which is a crash and not a diagnosis.
  assert.ok(failure.status > 0 && failure.status !== 101, `${name}: ${failure.message}`)
  assert.equal(failure.stdout.length, 0, `${name}: wrote a result`)
  assert.ok(failure.stderr.length, `${name}: no diagnostic`)
}

async function checkRejections() {
  for (const [group, links] of [[broken, false], [unsupported, true]]) {
    for (const [name, graph] of group) {
      const files = list(graph)
      const linked = await link(files).then(() => true, () => false)
      assert.equal(linked, links, `${name}: unexpected native outcome`)
      assertRejected(name, files)
    }
  }
}

// Zero-based position of an offset, with columns in UTF-16 units as in source maps and stacks.
function position(text, offset) {
  const before = text.slice(0, offset).split('\n')
  return { line: before.length - 1, column: before.at(-1).length }
}

function frame(stack) {
  const [, path, line, column] = stack.match(/(?:\(|at )([^()\n]+):(\d+):(\d+)\)?$/m)
  return { path, line: line - 1, column: column - 1 }
}

function original(map, { line, column }) {
  const entry = map.findEntry(line, column)
  return { path: entry.originalSource, line: entry.originalLine, column: entry.originalColumn }
}

// Check literals by position, then let V8 report where errors were made in each version.
async function checkMap() {
  const files = list({
    'entry.js': `import { inner, literal } from './lib/inner.js'; export { literal };
      const unused = 'removed before mapped text 😀';
      const lines = \`☃
        😀 \${inner.name}\`; export const text = ['é😀', 'marker-entry-literal', lines];
      export const outer = () => {
        const debug = false && log.push('removed before mapped local');
        const snow = '☃😀'; const label = 'outer'; if (!snow) return null; return [snow, new Error(label)][3 - 2]
      }; export { inner };`,
    'lib/inner.js': `/* 😀 é */ export const mark = '𝐀☃'; export const literal = [mark, '😀', 'marker-inner-literal'];
      function removed() { return 'removed before mapped stack' }
      class RemovedBase {}
      class RemovedLeaf extends RemovedBase { body() { return 'removed before mapped derived' } }
      class Opaque extends Object { body() { return 'removed before mapped guard' } }

      export function inner(label = 'é😀') {
        const unused = /* @__PURE__ */ Boolean('removed before mapped call');
        return label && new Error(label)
      }`,
  })
  const { code, map } = bundle(files)
  assert.ok(!code.includes('removed before mapped'))
  const decoded = new SourceMap(map)
  let checks = 0
  for (const [marker, { path, source }] of [['marker-entry-literal', files[0]], ['marker-inner-literal', files[1]]]) {
    assert.equal(code.split(marker).length, 2, `${marker} must appear once`)
    // Start at the opening quote, where the literal's own token begins.
    const generated = position(code, code.indexOf(marker) - 1)
    assert.deepEqual(original(decoded, generated), { path, ...position(source, source.indexOf(marker) - 1) }, marker)
    checks++
  }
  const reference = await native(files)
  const linked = execute(code)
  assert.equal(linked.throws, undefined)
  for (const name of ['outer', 'inner']) {
    const [expected, actual] = [reference, linked]
      .map(({ context }) => frame(runInContext(`FlyrailBundle.${name}().stack`, context)))
    assert.equal(actual.path, 'bundle.js')
    assert.deepEqual(original(decoded, actual), expected, `${name} stack`)
    checks++
  }
  return checks
}

async function observeBoundaries() {
  const files = list(boundaryFiles)
  const reference = await native(files)
  const linked = execute(bundle(files).code)
  return boundaries.map(([name, probe]) => ({ name,
    native: observe(reference, probe).value, flyrail: observe(linked, probe).value }))
}

// 128 modules: a tree of parts with cross links and shared state, re-exported by eight groups.
function workload() {
  const groups = 8
  const parts = 128 - groups - 3
  const pathOf = i => `features/area-${i % 7}/part-${i}.js`
  const files = {}
  const add = (path, create) => {
    files[path] = create(to => {
      const relative = posix.relative(posix.dirname(path), to)
      return `'${relative.startsWith('.') ? relative : `./${relative}`}'`
    })
  }
  const numbers = Array.from({ length: groups }, (_, i) => i)
  add('entry.js', from => `${numbers.map(i => `import * as group${i} from ${from(`groups/group-${i}.js`)};`).join('\n')}
import { entries, total } from ${from('shared/state.js')};

const groups = [${numbers.map(i => `group${i}`).join(', ')}];
export const result = groups.map(group => Object.keys(group).sort().map(key => {
  const value = group[key];
  return typeof value === 'function' ? value(4) : [value.calls, new value.Item().describe('entry')];
}));
export { entries, total };
`)
  add('shared/state.js', () => `export let total = 0;
export const entries = [];
export function register(label, value) {
  total += 1;
  return entries.push([label, value]);
}
`)
  add('shared/math.js', () => `export const table = { step: 2 };
export default (value, low, high) => Math.min(high, Math.max(low, value));
`)
  for (const group of numbers) {
    add(`groups/group-${group}.js`, from => {
      let source = ''
      for (let i = group; i < parts; i += groups) {
        source += `export { score as score${i}, default as run${i} } from ${from(pathOf(i))};
export * as part${i} from ${from(pathOf(i))};
`
      }
      return source
    })
  }
  for (let i = 0; i < parts; i++) {
    const children = [2 * i + 1, 2 * i + 2].filter(n => n < parts)
    const peer = i + 9 < parts
    const weights = Array.from({ length: 6 }, (_, n) => (i * 7 + n * 5) % 23)
    add(pathOf(i), from => `import { register, total as seen } from ${from('shared/state.js')};
import clamp, { table } from ${from('shared/math.js')};
${children.map((child, n) => `import { score as score${n}, Item as Base${n}, calls as calls${n} } from ${from(pathOf(child))};\n`).join('')}${
  peer ? `import * as peer from ${from(pathOf(i + 9))};\n` : ''}
const label = 'part ${i}';
const weights = [${weights.join(', ')}];
let hidden = 0;
export let calls = 0;

// Each class extends the one in its first child module.
export class Item${children.length ? ' extends Base0' : ''} {
  #value = ${i};
  get value() {
    return this.#value${children.length ? ' + super.value' : ''};
  }
  describe(label = 'item', { suffix = '!' } = {}) {
    return \`\${label} \${this.value}\${suffix}\`;
  }
}

export function score(input, options = {}) {
  const { base = ${i % 5 + 1}, ...rest } = options;
  calls += 1;
  let sum = clamp(base * input, 0, 1000);
  for (const [index, weight] of weights.entries()) {
    if (weight % 2 === 0) continue;
    sum += weight * (index + table.step);
  }
${children.map((_, n) => `  sum += score${n}(input % 7 + ${n}, rest) % 97;\n`).join('')}  return sum;
}

export const select = (items, { limit = 3, order = 'up' } = {}) => {
  const sorted = [...items].sort((a, b) => (order === 'up' ? a - b : b - a));
  return sorted.slice(0, limit).map(value => ({ value, label }));
};

function summary() {
  try {
    hidden += score(label.length);
    return { label, hidden, calls, seen, nested: [${children.map((_, n) => `calls${n}`).join(', ')}] };
  } finally {
    hidden = 0;
  }
}

register(label, summary());
export default value => select([value, ...weights]).length + ${peer ? 'peer.calls' : 'calls'};
`)
  }
  return list(files)
}

function median(values) {
  const sorted = values.toSorted((a, b) => a - b)
  return (sorted[Math.floor(sorted.length / 2)] + sorted[Math.floor((sorted.length - 1) / 2)]) / 2
}

async function measure(samples) {
  const files = workload()
  assert.equal(files.length, 128)
  const probe = '[B.result, B.entries, B.total]'
  const expected = observe(await native(files), probe)
  assert.equal(expected.throws, undefined, 'The workload must run natively')
  const input = JSON.stringify(files)
  const linked = bundle(files)
  assert.deepEqual(observe(execute(linked.code), probe), expected, 'flyrail workload')
  const codeBytes = Buffer.byteLength(linked.code)
  const mapBytes = Buffer.byteLength(JSON.stringify(linked.map))
  const rows = [...new Set([1, Math.min(cores, files.length)])].map(workers => ({ engine: 'flyrail', workers,
    codeBytes, mapBytes, iterations: 16, firstMs: [], warmMs: [] }))

  const directory = await mkdtemp(join(tmpdir(), 'flyrail-link-'))
  try {
    for (const { path, source } of files) {
      await mkdir(join(directory, posix.dirname(path)), { recursive: true })
      await writeFile(join(directory, path), source)
    }
    execFileSync(cli, ['bundle', files[0].path, 'flyrail.js'], { cwd: directory })
    const diskCode = await readFile(join(directory, 'flyrail.js'), 'utf8')
    const diskMap = JSON.parse(await readFile(join(directory, 'flyrail.js.map'), 'utf8'))
    assert.equal(diskCode, linked.code, 'File and in-memory linking diverged')
    assert.deepEqual(diskMap, linked.map, 'File and in-memory maps diverged')
    const options = {
      absWorkingDir: directory, entryPoints: [files[0].path], outfile: 'bundle.js', write: false, logLevel: 'silent',
      bundle: true, minify: true, sourcemap: 'external', sourcesContent: Array.isArray(linked.map.sourcesContent),
      format: 'iife', globalName: 'FlyrailBundle', treeShaking: true, target: 'esnext',
    }
    // This untimed build also starts the service.
    const { outputFiles } = await esbuild.build(options)
    const code = outputFiles.find(file => file.path.endsWith('.js'))
    const map = outputFiles.find(file => file.path.endsWith('.map'))
    assert.deepEqual(observe(execute(code.text), probe), expected, 'esbuild workload')
    rows.push({ engine: 'esbuild', workers: 'Go default', codeBytes: code.contents.length, mapBytes: map.contents.length,
      iterations: 4, firstMs: null, warmMs: [] })

    for (let i = 0; i < samples; i++) {
      for (let j = 0; j < rows.length; j++) {
        const row = rows[(i + j) % rows.length]
        if (row.engine === 'esbuild') {
          const start = process.hrtime.bigint()
          for (let n = 0; n < row.iterations; n++) await esbuild.build(options)
          row.warmMs.push(Number(process.hrtime.bigint() - start) / row.iterations / 1e6)
          continue
        }
        const result = run('flyrail', input, row.iterations, 'bundle', row.workers)
        assert.equal(result.workers, row.workers)
        assert.equal(result.count, (codeBytes + mapBytes) * row.iterations, 'Timed output size')
        row.firstMs.push(result.firstNs / 1e6)
        row.warmMs.push(result.ns / row.iterations / 1e6)
      }
    }
  } finally {
    await esbuild.stop()
    await rm(directory, { recursive: true, force: true })
  }
  return {
    modules: files.length, bytes: files.reduce((n, file) => n + Buffer.byteLength(file.source), 0), esbuild: esbuild.version,
    wrappers: linked.wrappers, namespaces: linked.namespaces,
    boundaries: {
      flyrail: 'Wall time inside the native process: graph, transform, print and map. Excludes process start, JSON input and disk.',
      esbuild: 'Wall time around the npm API with a running service. Includes reading the files from a warm disk cache, IPC and copying output to JS.',
    },
    rows,
  }
}

async function compareLink(samples, json) {
  const environment = { ...await build(), node: process.version, cores, samples }
  await checkCases()
  await checkRejections()
  const mapped = await checkMap()
  const observations = await observeBoundaries()
  const checks = { graphs: cases.length, rejections: broken.length + unsupported.length, mapped }
  console.log(environment, `\n${checks.graphs} graphs matched V8, ${checks.rejections} were rejected and ${mapped} source positions matched.`)
  console.log('Observed but not required:')
  console.table(observations)
  const timing = await measure(samples)
  console.log(`${timing.modules} generated modules, ${timing.bytes} bytes, ${timing.wrappers} wrappers and ${timing.namespaces} namespaces.`)
  console.log(`npm esbuild ${timing.esbuild}. The timers differ:`)
  console.log(timing.boundaries)
  console.table(timing.rows.map(({ engine, workers, codeBytes, mapBytes, firstMs, warmMs }) => ({
    engine, workers, 'code bytes': codeBytes, 'map bytes': mapBytes,
    'first ms': firstMs ? +median(firstMs).toFixed(3) : 'n/a', 'warm ms': +median(warmMs).toFixed(3),
    'p95 ms': samples >= 20 ? +warmMs.toSorted((a, b) => a - b)[Math.ceil(samples * .95) - 1].toFixed(3) : 'n/a',
  })))
  if (json) await writeFile(json, JSON.stringify({ environment, checks, observations, timing }, null, 2) + '\n', { flag: 'wx' })
}

await compareLink(Number(process.argv[2]), process.argv[3])
