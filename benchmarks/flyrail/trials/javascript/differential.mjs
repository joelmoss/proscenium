// Experimental measurement, not a conformance claim. Keep rejected cases in the denominator.
import assert from 'node:assert/strict'
import { writeFile } from 'node:fs/promises'
import { inspect, isDeepStrictEqual } from 'node:util'
import { SourceTextModule, SyntheticModule } from 'node:vm'
import react from 'react'
import runtime from 'react/jsx-runtime'
import { application, build, run } from './run.mjs'
import { checkouts, generated, grammar, revision } from './inputs.mjs'

const samples = Number(process.argv[2])
const destination = process.argv[3]
const modes = ['readable', 'compact']
const { v8, unicode } = process.versions
const environment = { ...await build({ comparison: true }), node: process.version, v8, unicode, revision }
const results = {}

// Independent readings of the checksum-pinned corpus, documented in docs/plans/asset-compiler.md.
// Keep V8's raw verdicts even when the module grammar allows the input.
const reviewedModules = new Map([
  ['pass/40215319424a8227.js', 'module operators'],
  ['pass/47094fe8a994b7de.js', 'module operators'],
  ['pass/8c56cf12f007a392.js', 'module operators'],
  ['fail/c060a3014ad24dfd.js', 'Unicode 18 identifier'],
  ['fail/a8beb1480f385441.js', 'invalid assignment target'],
])
const compatibility = []

// Use the module grammar even for historical script tests. Parsing neither resolves imports
// nor runs the code. For JSX, require Oxc and the pinned esbuild fork to agree on acceptance.
function parses(source) {
  try {
    new SourceTextModule(source)
    return true
  } catch (error) {
    if (error instanceof SyntaxError) return false
    throw error
  }
}

// Only our own bounded programs reach this function. The React transforms can import either
// jsx-runtime or createElement. Both use the same installed production runtime.
const libraries = new Map([['react', react], ['react/jsx-runtime', runtime]].map(([name, exports]) => {
  const keys = Object.keys(exports)
  return [name, new SyntheticModule(keys, function () {
    for (const key of keys) this.setExport(key, exports[key])
  })]
}))
async function observe(source) {
  const module = new SourceTextModule(source)
  await module.link(name => {
    assert.ok(libraries.has(name), `Unexpected generated dependency: ${name}`)
    return libraries.get(name)
  })
  try {
    await module.evaluate({ timeout: 500 })
  } catch (error) {
    if (error?.code === 'ERR_SCRIPT_EXECUTION_TIMEOUT') throw error
    if (error instanceof Error) return { throws: error.name }
    return { thrownValue: String(error) }
  }
  assert.ok(Object.hasOwn(module.namespace, 'default'), 'Probe has no observed export')
  return { value: module.namespace.default }
}

function compile(files) {
  const input = JSON.stringify(files.map(({ path, source }) => ({ path, source })))
  const output = {}
  for (const engine of ['flyrail', 'oxc', 'esbuild']) {
    output[engine] = run(engine, input, 0, 'differential')
    assert.equal(output[engine].length, files.length, engine)
  }
  return output
}

// Distinguish incorrect output in both modes from a new difference introduced by printing.
async function execute(file, pair, oxc, esbuild, record, syntax) {
  const jsx = file.path.endsWith('.jsx')
  const expected = await observe(jsx ? oxc.readable : file.source)
  assert.equal('value' in expected, file.family !== 'throws/module', `Unexpected reference outcome: ${file.path}`)
  if (jsx && !isDeepStrictEqual(expected, await observe(esbuild.readable))) {
    record('runtimeDispute')
    return
  }
  const outputs = []
  for (const mode of modes) {
    const result = syntax[mode] ? await observe(pair[mode]) : { invalidSyntax: true }
    outputs.push(result)
    if (syntax[mode] && !isDeepStrictEqual(result, expected)) {
      const options = { depth: null }
      record(`${mode}Mismatch`, { emitted: pair[mode], expected: inspect(expected, options), actual: inspect(result, options) })
    }
  }
  if (!isDeepStrictEqual(...outputs)) record('modesDiffer')
  if (syntax.readable && syntax.compact) record('executed')
}

function empty() {
  return { total: 0, valid: 0, rejected: 0, invalid: 0, acceptedInvalid: 0, disputed: 0,
    badReadable: 0, badCompact: 0, runtimeDispute: 0, executed: 0, readableMismatch: 0,
    compactMismatch: 0, modesDiffer: 0, oxcVsV8: 0, esbuildVsV8: 0 }
}

// Only publish fixed categories for private sources. A class token somewhere in a file is
// not proof that the class caused a rejection, so classify the parser's first diagnostic.
function rejection(message, source) {
  if (message.startsWith('unsupported non-ASCII')) return 'non-ASCII token'
  if (message.startsWith('unsupported JSX surrogate')) return 'JSX surrogate'
  const match = message.match(/^expected (.+?) at byte (\d+)/)
  if (!match) return 'other'
  const [, expected, offset] = match
  const before = Buffer.from(source).subarray(0, Number(offset)).toString()
  const keyword = before.match(/\b(class|get|set|async)\s*$/)?.[1]
  if (keyword) return `after ${keyword}`
  const labels = ['end of statement', 'expression', 'identifier', 'JSX identifier', 'name', 'object key', '}', ')', ']', ':', '(', '{', '=>']
  if (labels.includes(expected)) return `expected ${expected}`
  return 'other'
}

async function compare(group, files, executable = false) {
  const counts = empty()
  const families = Object.create(null)
  const issues = []
  const common = []
  const local = group.startsWith('checkout-')
  // Limit native process pipes even when a checkout has many large files.
  for (let i = 0; i < files.length; i += 128) {
    const batch = files.slice(i, i + 128)
    const output = compile(batch)
    for (const [j, file] of batch.entries()) {
      const pair = output.flyrail[j]
      const oxc = output.oxc[j]
      const esbuild = output.esbuild[j]
      const family = families[file.family] ??= empty()
      const record = (kind, detail) => {
        counts[kind]++
        family[kind]++
        if (['total', 'valid', 'invalid', 'executed'].includes(kind)) return
        const issue = { path: file.path, kind }
        if (kind === 'rejected') issue.reason = rejection(detail.error, file.source)
        if (!local) {
          if (detail) Object.assign(issue, detail)
          if (executable) issue.source = file.source
        }
        issues.push(issue)
      }
      record('total')
      const jsx = file.path.endsWith('.jsx')
      const refs = { oxc: !Object.hasOwn(oxc, 'error'), esbuild: !Object.hasOwn(esbuild, 'error') }
      if (jsx && refs.oxc !== refs.esbuild) {
        record('disputed', refs)
        continue
      }
      const valid = jsx ? refs.oxc : parses(file.source)
      if (!jsx) {
        for (const [engine, accepted] of Object.entries(refs)) {
          if (accepted !== valid) record(`${engine}VsV8`)
        }
      }
      if (executable) assert.equal(valid, file.valid, `Incorrect generator label: ${file.path}\n${file.source}`)
      const accepted = !Object.hasOwn(pair, 'error')
      record(valid ? 'valid' : 'invalid')
      if (!valid && accepted) record('acceptedInvalid')
      if (valid && !accepted) record('rejected', { error: pair.error })

      const basis = group === 'tc39' && reviewedModules.get(file.path)
      if (!basis && (!valid || !accepted)) continue
      const readable = accepted ? parses(pair.readable) : null
      const compact = accepted ? parses(pair.compact) : null
      if (basis) {
        const standardValid = basis !== 'invalid assignment target'
        compatibility.push({ path: file.path, basis, standardValid, flyrailAccepted: accepted,
          v8Input: valid, v8Readable: readable, v8Compact: compact })
        // A runtime with older tables cannot read the original identifier in either output.
        if (!accepted || (!valid && basis === 'Unicode 18 identifier')) continue
      }
      if (!readable) record('badReadable', { emitted: pair.readable })
      if (!compact) record('badCompact', { emitted: pair.compact })
      if (!executable) continue
      const previous = issues.length
      await execute(file, pair, oxc, esbuild, record, { readable, compact })
      if (readable && compact && issues.length === previous && refs.oxc && refs.esbuild) common.push(file)
    }
  }
  assert.equal(counts.total, files.length)
  assert.equal(counts.valid + counts.invalid + counts.disputed, files.length)
  const reasons = Object.groupBy(issues.filter(issue => issue.kind === 'rejected'), issue => issue.reason)
  const rejections = Object.fromEntries(Object.entries(reasons).map(([reason, matches]) => [reason, matches.length]))
  results[group] = { counts, families, rejections, issues }
  return common
}

// Never compare time spent rejecting a file with time spent emitting it. Rotate order and
// measure only programs for which we got matching results in both modes.
function measure(files) {
  assert.ok(files.length, 'No comparable programs')
  const input = JSON.stringify(files.map(({ path, source }) => ({ path, source })))
  const rows = ['flyrail', 'oxc'].flatMap(engine => modes.map(mode => ({ engine, mode, ms: [] })))
  for (let n = 0; n < samples; n++) {
    for (let i = 0; i < rows.length; i++) {
      const row = rows[(n + i) % rows.length]
      const { ns, count } = run(row.engine, input, 1, row.mode)
      assert.ok(count > 0)
      row.bytes ??= count
      assert.equal(count, row.bytes)
      row.ms.push(ns / 1e6)
    }
  }
  for (const row of rows) {
    const sorted = row.ms.toSorted((a, b) => a - b)
    row.median = (sorted[Math.floor(samples / 2)] + sorted[Math.floor((samples - 1) / 2)]) / 2
    console.log(`${files.length} modules: ${row.engine}/${row.mode} ${row.median.toFixed(3)} ms`)
  }
  return { files: files.length, bytes: files.reduce((n, file) => n + Buffer.byteLength(file.source), 0), rows }
}

// Keep linked examples separate from the timing corpus. Observe changes through both a
// local alias and a re-export. A snapshot of the initial namespace would miss a stale copy.
async function checkModuleGraph() {
  const files = [
    { path: 'state.js', source: String.raw`
      export { count as 'current value', count as '\ud835\udc00' };
      export let count = 1;
      var repeated;
      export var repeated = 5;
      export const { publicValue } = { publicValue: 7 };
      export default function advance() { count += 2 }
      export { advance };
    ` },
    { path: 'relay.js', source: `
      export * from 'state.js';
      export * as state from 'state.js';
      export { 'current value' as default, default as change } from 'state.js';
    ` },
    { path: 'entry.js', source: `
      import current, { 'current value' as alias, change, state, count, '𝐀' as unicode } from 'relay.js';
      export { current, change };
      export { localValue as value };
      const localValue = state.publicValue + state.repeated;
      export const read = () => [current, alias, state.count, count, unicode];
    ` },
  ]
  const transformed = run('flyrail', JSON.stringify(files), 0, 'differential')
  for (const mode of ['source', ...modes]) {
    const modules = new Map(files.map(({ path, source }, i) => {
      const code = mode === 'source' ? source : transformed[i][mode]
      return [path, new SourceTextModule(code, { identifier: path })]
    }))
    const entry = modules.get('entry.js')
    await entry.link(name => modules.get(name))
    await entry.evaluate()
    const ns = entry.namespace
    assert.equal(ns.value, 12, mode)
    assert.deepEqual(ns.read(), [1, 1, 1, 1, 1], mode)
    ns.change()
    assert.equal(ns.current, 3, mode)
    assert.deepEqual(ns.read(), [3, 3, 3, 3, 3], mode)
  }
}

// Include cases outside the timing corpus. V8 parses each module without executing
// its pattern. Discovery and both printers must agree on where the literal ends.
function checkRegExpLiterals(cases) {
  const literals = [
    '/=+/dgimsy', '/=/v', '/a|^.$/u', '/[a/b]/', String.raw`/a\/b/`, '/x/ / 2',
    String.raw`/\p{Script=Greek}+/u`, String.raw`/[\p{Letter}&&\p{ASCII}]/v`,
    String.raw`/\k<later>(?<later>.)/u`, '/(?i-s:abc)/', '/a{2,1}/', '/a/vu',
    '/=/gg', '/=/X', '/a/g0', '/a/_', '/a/$', '/a/π', '/a/\u200c', String.raw`/a/\u0067`,
    '/a\u2028b/', '/a\u2029b/', '/a\\\u2028b/', '/[a\u2029b]/', '/a\\\nb/', '/[a/',
    String.raw`/\-/`, String.raw`/\-/u`, String.raw`/\1/`, String.raw`/\1/u`,
  ]
  const files = literals.map((literal, i) => ({
    path: `regexp-${i}.js`, source: `const π = ${literal}; export default π;`,
  }))
  const input = JSON.stringify(files)
  const transformed = run('flyrail', input, 0, 'differential')
  for (const [i, { source }] of files.entries()) {
    assert.equal(!Object.hasOwn(transformed[i], 'error'), parses(source), source)
    if (!transformed[i].error) {
      for (const mode of modes) assert.ok(parses(transformed[i][mode]), source)
    }
  }
  checkDiscovery(files.concat(cases.filter(({ family }) =>
    family === 'invalid/token-regexp' || family.startsWith('slash/'))))
}

// Test the same spelling in strict strings, template segments and tagged segments.
// A tag observes both the original text and which cooked entries are undefined.
async function checkEscapes(cases) {
  const spellings = [
    '\\0', '\\00', '\\08', '\\1', '\\8', '\\9', '\\x1', '\\x+1', '\\x61', '\\u+123',
    '\\u{}', '\\u{1', '\\u{g}', '\\u{110000}', '\\u{000010ffff}', '\\uD800', '\\u{DFFF}',
    '\\uD83D\\uDE00', '\\é', '\\\r\n', '\\\u2028', '\\\u2029', '\\\\x', '\\${0}', '\\`',
  ]
  const tag = 'const tag = (parts, ...values) => [[...parts], [...parts.raw], values]; '
  const files = spellings.flatMap(escape => [
    `'${escape}'`, `"${escape}"`, '`' + escape + '`',
    '`${1}' + escape + '${2}`', '`${1}' + escape + '`',
    'tag`' + escape + '${1}valid${2}' + escape + '`',
    'tag`ok${1}' + escape + '${2}tail`', 'tag`ok${`' + escape + '`}`',
    '`outer${tag`' + escape + '`[1][0]}`',
  ]).map((expr, i) => ({ path: `escape-${i}.js`, source: `${tag}export default ${expr};` }))
  await checkValues(files)
  checkDiscovery(files.concat(cases.filter(({ family }) =>
    family.startsWith('literal/') || family === 'invalid/token-string' || family === 'invalid/token-template')))
}

// Keep the same digit runs on both sides of a radix, decimal point or exponent
// boundary. V8 supplies both the syntax verdict and the value, including BigInts.
async function checkNumbers(cases) {
  const numbers = [
    '0', '0n', '00', '08', '01n', '0_1', '0_0n', '0.0_1', '0.e2', '0e0_1',
    '1_000', '1__0', '1_', '1_.2', '1._2', '1.2_', '1.2__3', '.1_2', '.1_', '1_2.3_4e+0_2',
    '1_e2', '1e_2', '1e2_', '1e2__3', '1e+_2', '1e-2_3', '.5E+2', '1.e-3', '1e400', '-0',
    '12_3n', '1_n', '1.0n', '1.n', '.5n', '1e2n', '1nn', '1n2', '1nπ', '1n$',
    '1nin {}', '1n in {}', '1in []', '1 in []', '1/*gap*/in []', '1\\u0061', '1π',
    '1.toString()', '1..toString()', '1 .toString()', '1n.toString()', '1e2.toString()',
    '0xFF.toString()', '0b1n.toString()', '.5.toString()', 'true?.5:.25', '1?.valueOf()',
    '({1_0: 1, 0xFn: 2, .5: 3})', '({0b_1: 0})',
  ]
  for (const [prefix, digit, invalid] of [['0b', '1', '2'], ['0o', '7', '8'], ['0x', 'F', 'G']]) {
    for (const start of [prefix, prefix.toUpperCase()]) {
      for (const end of ['', digit, invalid, `_${digit}`, `${digit}_`, `${digit}__0`, `${digit}_0`,
        `${digit}_${invalid}`, `${digit}${invalid}`, `${digit}n`, `${digit}_0n`, `${digit}_n`, `${digit}n0`]) {
        numbers.push(start + end)
      }
    }
  }
  const files = numbers.map((expr, i) => ({ path: `number-${i}.js`, source: `export default ${expr};` }))
  await checkValues(files)
  checkDiscovery(files.concat(cases.filter(({ family }) => family === 'invalid/token-number')))
}

// Compare side effects as well as values. Constructor examples stay inside an
// uncalled function: syntax is the question, and no module should be loaded.
async function checkExpressions(cases) {
  const expressions = [
    'a() ?? b() ?? c()', 'a() || b() && c()', 'b() && c() || a()',
    'a() ?? b() | c()', 'a() ?? b() ? b() && c() : c() || a()', '(a() ?? b(), c() && a())',
    'x ??= b() || c()', 'x ||= a() ?? b()', 'x &&= b() ?? c()',
    '++x ** 2', 'x-- ** 2', '--x ** x++', 'x ** -b()', 'x ** -(c() ** 2)',
    'x ** -b() ** 2', 'x ** ++x ** 2', 'x ** await c()', '(-x ** 2)', 'x **= -b()',
    'true ** 3', 'false.toString()', 'false?.valueOf()', 'true["toString"]()',
    '({ true: false, false: true })', 'false in { false: 1 }', 'true ? false : true',
  ]
  for (const [first, second] of [['??', '||'], ['??', '&&'], ['||', '??'], ['&&', '??']]) {
    expressions.push(
      `a() ${first} b() ${second} c()`, `a() ${first} (b()) ${second} c()`,
      `a() ${first} b() + 1 /* gap */ ${second} c()`, `a() ${first} b() ${first} b() ${second} c()`,
      `(a() ${first} b()) ${second} c()`, `a() ${first} (b() ${second} c())`,
    )
  }
  for (const unary of ['+c()', '-c()', '!c()', '~c()', 'typeof c()', 'void c()', 'delete obj.x', 'await c()']) {
    expressions.push(`${unary} ** 2`, `(${unary}) ** 2`, `2 ** ${unary}`)
  }
  const files = expressions.map((expr, i) => ({ path: `operator-${i}.js`, source: `
    const log = [], obj = { x: 1 };
    const a = () => (log.push('a'), null), b = () => (log.push('b'), 0), c = () => (log.push('c'), 3);
    let x = 2;
    const result = ${expr};
    export default [result, x, log, 'x' in obj];` }))
  for (const expr of [
    'new import("x")', 'new import /* gap */ ("x")', 'new new import("x")', 'new (import("x").C)()',
    'new await import("x")', 'new (import("x"))()', 'new (await import("x")).C()',
    'new import.meta.C()', 'new obj.import("x")', 'new C(import("x"))', 'new C[import("x")]()',
    'new false()', 'class extends true {}', 'true()', 'false`tag`',
  ]) {
    files.push({ path: `constructor-${files.length}.js`,
      source: `async function read() { return ${expr}; } export default typeof read;` })
  }
  await checkValues(files)
  checkDiscovery(files.concat(cases.filter(({ family }) =>
    family === 'invalid/expression' || family.startsWith('print/'))))

  // V8 14.6 accepts property access after the import call here. Under ECMA-262
  // §13.3 that is still a CallExpression, not a MemberExpression for `new`.
  const invalid = ['new import /* gap */ ("x").C()', 'new import("x")[C]'].map((source, i) =>
    ({ path: `import-member-${i}.js`, source }))
  const input = JSON.stringify(invalid)
  const discovery = run('flyrail', input)
  const output = run('flyrail', input, 0, 'differential')
  for (const [i, { source }] of invalid.entries()) {
    assert.equal(discovery[i].ok, false, source)
    assert.ok(output[i].error, source)
  }
}

async function checkStatements(cases) {
  const files = []
  const add = source => files.push({ path: `statement-${files.length}.js`, source })
  for (const body of [
    '', '/* empty */', ';', '{} case 0:', 'label: break label;', 'let x = 1; default:',
    'case 0:', 'default:', 'case 0: case 0: default: case 1:',
    'default: default:', 'default: case 0: break; default:', 'case 0: default: case 1: default:',
    'case 0: log.push(0); default: log.push(1); case 2: log.push(2); break;',
    'case mark(0): case mark(1): log.push(x); break; default: log.push(3); case mark(2): log.push(4);',
    'default: switch (x) { default: log.push(x); break; } log.push(4);',
    'case 0: switch (x) { default: break; default: break; } default: break;',
    'case 0: { const y = 3; log.push(y) } case 1: { const y = 4; log.push(y) }',
    'case 0: log.push(x)\ncase 1: break\ndefault: log.push(2)',
  ]) {
    add(`const log = [], mark = n => (log.push(n), n);
      for (const x of [0, 1, 2, 3]) { switch (x) { ${body} } }
      export default log;`)
  }
  for (const source of ['throw', 'throw;', 'throw /* missing */', '{ throw }', 'switch (0) { case 0: throw }']) {
    add(source)
  }
  for (const gap of [' ', '/**/', '\n', '\r', '\r\n', '\u2028', '\u2029', '// comment\n', '/*\n*/', '/*\u2028*/']) {
    add(`let caught; try { throw${gap}1, 2 } catch (e) { caught = e } export default caught;`)
  }
  add(`let caught; try { throw (\n42\n) } catch (e) { caught = e } export default caught;`)
  add(`function f(){return\n(function(){});} export default f()`)
  add(`function f(){return /*\n*/ (class {});} export default f()`)
  add(`function read() { return(1 + 2) * 3; } export default read();`)
  add(`function read() { return(4, 5); } export default read();`)
  add(`function read() { return(/* gap */value) => value + 1; } export default read()(2);`)
  add(`const increment = async(value) => value + 1; export default await increment(3);`)
  add(`function read(value) { return (value?.next).id; }
       let result; try { read(null) } catch (e) { result = e.name } export default result;`)
  add(`let i = 0; function spin() { while (i++ < 2); } spin(); export default i;`)
  add(`function run() { for (let i = 0; i < 2; i++); } export default run() === undefined;`)
  add(`class Model { enabled = true; } export default new Model().enabled;`)
  await checkValues(files)
  checkDiscovery(files.concat(cases.filter(({ family }) =>
    family === 'invalid/statement' || family.startsWith('control/') || family === 'throws/module')))
}

async function checkStrictMode(cases) {
  const sources = [
    'return', 'return 1;', 'if (false) { return; }', 'switch (1) { default: return; }',
    'try {} finally { return 2 }', 'const f = () => { return 1 }; return f();',
    'class C { static { return; } }', 'function f() { class C { static { return 1; } } }',
    'function f() { if (true) { return 3 } } export default f();',
    'function f() { return\n42 } export default f();',
    'const f = () => { return (1, 2) }; export default f();',
    'class C { static { this.x = (() => { return 4 })() } m() { return C.x } } export default new C().m();',
    'async function f() { return await 5 } export default await f();',
    'function* f() { return 6 } export default f().next();',
    'let x = 1; ((x)) = 2; ++(x); export default x;',
    'const f = ((x)) => x;', 'let x; ((x)) => 1;',
  ]
  for (const operand of [
    'x', 'missing', 'π', 'eval', 'arguments', 'require', 'async', 'undefined',
    'this', 'true', 'false', 'null', '0', 'x.key', '(x).key', 'x["key"]', 'x?.key',
    'null?.key', 'x[count++ ? "a" : "key"]', '0, x', 'x = 7', 'x && x.key', 'read()',
  ]) {
    for (const target of [operand, `(${operand})`, `((/* gap */ ${operand}))`]) {
      sources.push(`let x = { key: 1 }, count = 0;
        const read = () => (count++, x);
        const result = (delete ${target});
        export default [result, x, count];`)
    }
  }
  const files = sources.map((source, i) => ({ path: `strict-${i}.js`, source }))
  await checkValues(files)
  checkDiscovery(files.concat(cases.filter(({ family }) =>
    family === 'invalid/strict' || family === 'asi/restricted' || family === 'chain/optional')))
}

// The same keys can form a pattern or an object literal. Observe the object's
// prototype and own properties separately, including after renaming a shorthand.
async function checkPrototypeSetters(cases) {
  const sources = []
  const input = `const source = { ['__proto__']: 7 }; let a, b;`
  for (const key of [
    '__proto__', '"__proto__"', "'__proto__'", String.raw`"__pr\x6fto__"`,
    String.raw`'__prot\u{6f}__'`, '"__pro\\\r\nto__"', String.raw`__pr\u006fto__`, String.raw`\u{5f}_proto__`,
  ]) {
    const pair = `{ __proto__: a, ${key}: b }`
    sources.push(
      `${input} export default ${pair};`,
      `${input} export default [ { nested: ${pair} } ];`,
      `${input} export default { ${key}: source, ...source, '__proto__': null };`,
      `${input} (${pair} = source); export default [a, b];`,
      `${input} for (${pair} of [source]) {} export default [a, b];`,
      `${input} const f = (${pair}) => [a, b]; export default f(source);`,
      `${input} const f = async ([${pair}]) => [a, b]; export default await f([source]);`,
      `const ${pair} = { ['__proto__']: 7 }; export default [a, b];`,
      `const o = { ${key}: { inherited: 3 } }; export default [o.inherited, Object.keys(o)];`,
    )
  }
  for (const property of [
    `['__proto__']: 4`, `['__proto__']: 3, ['__proto__']: 4`, `__proto__`, `__proto__() { return 4 }`,
    `get __proto__() { return 4 }`, `set __proto__(x) {}`, `...{ ['__proto__']: 4 }`,
    `child: { __proto__: null }`, `__proto___: 4`, String.raw`'__proto__\ud800': 4`,
    String.raw`__pr\u006fto__() { return 4 }`, String.raw`get\u0078: 4`,
  ]) {
    sources.push(`function build(__proto__) {
      const o = { __proto__: null, ${property} };
      const v = o.__proto__;
      return [Object.getPrototypeOf(o) === null, Object.keys(o), typeof v === 'function' ? v() : v];
    } export default build(4);`)
  }
  sources.push(
    `function build(__proto__) { return { __proto__ } }
     const o = build({ x: 2 }); export default [Object.hasOwn(o, '__proto__'), o.x, o.__proto__.x];`,
    `function read({ __proto__ }) { return __proto__ } export default read({ ['__proto__']: 4 });`,
    `${input} ({x: {__proto__: a, __proto__: b}} = {x: source}); export default [a, b];`,
    `${input} export default {x: {__proto__: a, __proto__: b} = source};`,
    `const f = ({x = {__proto__: null, __proto__: null}}) => x;`,
    `const f = async ({__proto__: a, __proto__: b}) => [a, b]; export default await f({['__proto__']: 4});`,
    `const x = async({__proto__: null, __proto__: null});`,
    String.raw`const x = { \u0031: 1 };`, String.raw`const x = { a\u0020: 1 };`,
    String.raw`class A { constructor() {} c\u006fnstructor() {} }`,
    String.raw`class A { static prot\u006ftype() {} }`,
    String.raw`class C { __pr\u006fto__() { return 4 } } export default new C().__proto__();`,
    String.raw`export default ({get \u005f_proto__(){return 4}}).__proto__;`,
    String.raw`let v; const o = {set \u0078(n){v = n}}; o.x = 5; export default v;`,
    String.raw`export default await ({async \u0078(){return 6}}).x();`,
    String.raw`class C {static \u0078(){return 7}} export default C.x();`,
  )
  const files = sources.map((source, i) => ({ path: `prototype-${i}.js`, source }))
  await checkValues(files)
  checkDiscovery(files.concat(cases.filter(({ family }) =>
    family === 'invalid/object-literal' || family.startsWith('object/') || family.startsWith('destructuring/'))))
}

function suspensionFamily(name) {
  return name.startsWith('suspend/')
}

async function checkSuspension(cases) {
  const sources = [
    'yield: ;', 'next: yield: ;', 'await: ;', 'function* g() { yield: break yield; }',
    'eval: { break eval; } arguments: { break arguments; } export default 1;',
    'const f = (x = async () => await 3) => x(); export default await f();',
    'const f = async (x = function* () { yield 4 }) => [...x()]; export default await f();',
    'const f = (x = { async m() { return await 5 } }) => x.m(); export default await f();',
    'const f = (x = class { *m() { yield 6 } }) => [...new x().m()]; export default f();',
    'const f = (x = class { [await 1]() {} }) => x;',
    'const f = (x = { [await 1]() {} }) => x;',
    'const async = x => x; export default async(await 7);',
    'await 1; const f = (x = 2) => x; export default f();',
    'function* g() { yield 1; const f = (x = 2) => x; yield f(); } export default [...g()];',
    'function* g() { const async = x => x; return async(yield 1); } const i = g(); export default [i.next(), i.next(2)];',
  ]
  for (const expr of ['yield', 'yield 1', 'yield* [1]', 'await 1']) {
    for (const param of [`x = ${expr}`, `{x = ${expr}}`, `[x = ${expr}]`, `{[${expr}]: x}`, `x = f((${expr}))`]) {
      for (const prefix of ['', 'async ']) {
        sources.push(`async function* g() { const f = ${prefix}(${param}) => x; }`)
      }
    }
  }
  for (const op of ['+', '*', '**', '&&', '||', '??', '===', '<', '|', '<<']) {
    for (const rhs of ['yield 2', '(yield 2)']) {
      sources.push(`function* g() { return 1 ${op} ${rhs} }
        const it = g(); export default [it.next(), it.next(3)];`)
    }
  }
  for (const gap of ['', ' ', '/**/', '\r', '\n', '\r\n', '\u2028', '\u2029', '/*\n*/', '// stop\n']) {
    sources.push(`function* g() { yield${gap}* [1, 2] } export default [...g()];`)
  }
  for (const body of [
    'yield*\n[1, 2]', 'yield\n+1; yield 2', 'yield\n(1); yield 2', 'yield\n, yield 3',
    'yield\n/abc/.test("abc"); yield 4', 'yield yield 1', 'yield* (yield [1, 2])',
    'return true ? yield 1 : yield 2', 'let x; x = yield 2; return x', 'return !(yield 2)',
    'return !yield 2', 'return typeof yield 2', 'return (yield 1) * 2',
  ]) {
    sources.push(`function* g() { ${body} }
      const it = g(); export default [it.next(), it.next([3]), it.next(4), it.next()];`)
  }
  const files = sources.map((source, i) => ({ path: `suspension-${i}.js`, source }))
  await checkValues(files)
  checkDiscovery(files.concat(cases.filter(({ family }) => suspensionFamily(family))))
}

// Test both declaration orders. A switch has one lexical scope, but two
// explicitly braced cases can shadow each other. A var crosses nested blocks.
async function checkDeclarations(cases) {
  const sources = []
  const add = body => sources.push(`const log = []; ${body}\nexport default log;`)
  for (const fn of ['function item() {}', 'function* item() {}', 'async function item() {}']) {
    for (const other of ['function item() {}', 'var item;', '{ var item; }', 'let item;', 'class item {}']) {
      for (const [first, second] of [[fn, other], [other, fn]]) {
        add(`{ ${first} ${second} }`)
        add(`switch (0) { case 0: ${first} break; default: ${second} }`)
      }
    }
  }
  for (const parameter of ['item', '{ item }', '{ key: item }', '[item]', '{ key: [item] }']) {
    for (const body of [
      'let item;', 'const item = 1;', 'class item {}', 'function item() {}',
      'var item = 3;', '{ var item; }', 'for (var item of []) {}', 'for (var item in {}) {}',
      '{ let item = 1; log.push(item) }', 'function inner() { var item = 2; return item } log.push(inner());',
    ]) add(`try { throw Object.assign([1], { key: [2], item: 3 }) } catch (${parameter}) { ${body} log.push(item) }`)
  }
  for (const head of ['if (true)', 'if (false) {} else', 'while (false)', 'for (;false;)', 'label:']) {
    add(`${head} async function run() {}`)
    add(`${head} async /* gap */ function* run() {}`)
    add(`${head} { async function run() { return 3 } log.push(await run()) }`)
    add(`${head} (async () => log.push(4))();`)
  }
  add('const async = x => log.push(x); if (true) async(3);')
  add('const async = 1; if (true) async\nfunction run() { return 2 } log.push(run())')
  add('switch (1) { case 0: { function item() {} } case 1: { function item() { return 1 } log.push(item()) } }')
  add('{ log.push(item()); function item() { return 1 } } { function item() { return 2 } log.push(item()) }')
  add('{ function item() {} { let item = 3; log.push(item) } }')
  add('{ function item() {} function f() { var item = 4; return item } log.push(f()) }')
  add('function f() { function item() { return 1 } function item() { return 2 } var item; return item() } log.push(f())')
  add('function f() { var item = 1; try { throw 2 } catch (item) { var item = 3; log.push(item) } return item } log.push(f())')
  add('let item = 4; try { throw {} } catch ({ x = item }) { let item = 5; log.push(x, item) }')
  add('try { throw {} } catch ({ item }) { try {} catch (item) { var item; } }')
  add('{ let item; try {} catch (item) { var item; } }')
  add('try {} catch (item) { { function item() {} } }')
  add('try { throw 1 } catch { let value = 5; log.push(value) }')
  add('{ function item() {} class C { static { var item = 6; log.push(item) } } }')
  // Resolve captures and forward reads across small and wide scopes, including
  // a body var that shares a parameter and an escaped duplicate at the far end.
  for (const width of [7, 8, 9, 260]) {
    const items = Array.from({ length: width }, (_, i) => `item${i}`)
    const declarations = items.map((name, i) => `let ${name} = ${i};`).join(' ')
    add(`function read(value) {
      const before = () => [item0, item${width - 1}, value];
      { var value = 3; }
      ${declarations}
      { let item0 = 42; log.push(item0, before()); }
    } read(1)`)
    add(`{ ${declarations} log.push(${items.join(',')}); }`)
    add(`{ ${declarations} let \\u0069tem0; }`)
  }
  const files = sources.map((source, i) => ({ path: `declaration-${i}.js`, source }))
  await checkValues(files)
  checkDiscovery(files.concat(cases.filter(({ family }) => family.startsWith('scope/'))))

  // Flyrail reads modules even without explicit import or export syntax.
  const source = `switch (x) { case 1: require('hidden'); break; default: function require() {} }
    require('visible')`
  const [result] = run('flyrail', JSON.stringify([{ path: 'switch.js', source }]))
  assert.deepEqual(result.edges, [{ kind: 'require', path: 'visible' }])
}

// V8 rejects the adjacent operators in the input. Use a spaced reference and observe
// the mutation as well as the comparison, including inside a JSX expression.
async function checkOperatorSpacing() {
  const files = []
  const gaps = ['', ' ', '/**/', '\n']
  for (const left of gaps) {
    for (const right of gaps) {
      const value = `[0<${left}!${right}--π, π]`
      files.push(
        { path: 'operators.js', source: `let π = 1; export default ${value}` },
        { path: 'operators.jsx', source: `let π = 1; export default (<i data={${value}}/>).props.data` },
      )
    }
  }
  const expected = await observe('let x = 1; export default [0 < !(--x), x]')
  const input = JSON.stringify(files)
  const discovery = run('flyrail', input)
  const output = run('flyrail', input, 0, 'both')
  for (const [i, { source }] of files.entries()) {
    assert.ok(discovery[i].ok, source)
    const original = Buffer.from(source).indexOf('--')
    for (const mode of modes) {
      const code = output[i][mode]
      assert.ok(parses(code), `${mode}: ${code}`)
      assert.deepEqual(await observe(code), expected, `${mode}: ${source}`)
      const generated = Buffer.from(code).indexOf('--')
      assert.ok(output[i][`${mode}Map`].some(([at, from]) => at === generated && from === original), code)
    }
  }
  await checkValues([
    { path: 'literal.js', source: 'export default ["<!--", /<!--/.source, `<!--`, `<!--${42}<!--`]' },
    { path: 'operators.js', source: 'let b = 1; export default [0 < !- -b, b-- > 0, b]' },
  ])
}

async function checkNamesAndResources(cases) {
  const raw = String.raw
  const sources = [
    raw`function read(\u0061bc) { return [abc, { \u{61}bc }.abc] } export default read(3)`,
    raw`function read(abc) { const \u0064 = \u0061bc; return d } export default read(4)`,
    raw`const \u{10400} = 2; export default 𐐀`,
    `const a\\u200d = 5; export default a\u200d`,
    raw`class C { #x = 2; read() { return this.#\u0078 } } export default new C().read()`,
    raw`const o = { \u0069f: 2, g\u0065t: 3 }; export default [o.if, o.get]`,
    raw`const a = 1, \u0061 = 2`,
    raw`const \u0069f = 1`,
    raw`const x = \u0074rue`,
    raw`const \u0030x = 0`,
    raw`let x\u002d`,
    raw`let \u{110000}`,
    raw`let \uD800`,
    raw`let \u{}`,
    `let fallback; fallback ??= () => 1; export default fallback.name`,
    `let action = true; action &&= function () {}; export default action.name`,
    `let model = false; model ||= class {}; export default model.name`,
    'const using = x => x; export default using(3)',
    'let using = 0; using++; export default using',
    'using x = null; export default x',
    'await using x = null; export default x',
    'for (using x = null; false;) {} export default 1',
    'const a = []; for (await using x of [null, undefined]) a.push(x); export default a',
    'using x;',
    'using {x} = {}',
    'for (using x in {}) {}',
    'function f() { await using x = null }',
    'if (true) using x = null',
    '{ using x = null; let x }',
    raw`using \u0061 = null; export default a`,
    'let using; for (using of [1]) {} export default using',
    'for await (await using x of [null]) {} export default 2',
    'let using = [0]; using[0] = 1; export default await using[0]',
    'let using, x; using\nx = 2; export default x',
    'switch (1) { case 1: { using x = null; } } export default 1',
    'switch (1) { case 1: using x = null; }',
    'for (using x = null of []) {}',
    'for (using x, y of []) {}',
    'l: using x = null;',
    'await\nusing x = null;',
    'class A { static { await using x = null; } }',
    'for (using x of []) { var x; }',
    'export using x = null;',
  ]
  const files = sources.map((source, i) => ({ source, path: `bindings-${i}.js` }))
  await checkValues(files)
  checkDiscovery(files.concat(cases.filter(({ family }) => family === 'names/identifiers')))

  const source = raw`{ using require = null; require('resource') }
    function f(r\u0065quire) { require('parameter') }
    requ\u0069re('visible')`
  const [result] = run('flyrail', JSON.stringify([{ path: 'dependencies.js', source }]))
  assert.deepEqual(result.edges, [{ kind: 'require', path: 'visible' }])
}

async function checkValues(files) {
  const output = run('flyrail', JSON.stringify(files), 0, 'differential')
  for (const [i, { source }] of files.entries()) {
    const valid = parses(source)
    assert.equal(!Object.hasOwn(output[i], 'error'), valid, source)
    if (!valid) continue
    const expected = await observe(source)
    for (const mode of modes) assert.deepEqual(await observe(output[i][mode]), expected, source)
  }
}

function checkDiscovery(files) {
  const results = run('flyrail', JSON.stringify(files))
  for (const [i, { source }] of files.entries()) {
    assert.equal(results[i].ok, parses(source), source)
  }
}

console.log(environment)
await checkModuleGraph()
await checkOperatorSpacing()
await compare('tc39', grammar())
const applicationFiles = Object.entries(await application()).flatMap(([family, files]) => files.map(file => ({ ...file, family })))
await compare('fixtures', applicationFiles)
for (const [name, files] of checkouts()) await compare(name, files)
const comparable = {}
const programs = generated()
checkRegExpLiterals(programs.js)
await checkEscapes(programs.js)
await checkNumbers(programs.js)
await checkExpressions(programs.js)
await checkStatements(programs.js)
await checkStrictMode(programs.js)
await checkPrototypeSetters(programs.js)
await checkSuspension(programs.js)
await checkDeclarations(programs.js)
await checkNamesAndResources(programs.js)
for (const [name, files] of Object.entries(programs)) comparable[name] = await compare(name, files, true)
const rows = Object.entries(results).map(([group, { counts }]) => ({ group, ...counts }))
console.log('Reference verdicts (V8 modules for JS, Oxc and esbuild for JSX)')
console.table(rows, ['group', 'total', 'valid', 'rejected', 'invalid', 'acceptedInvalid', 'disputed', 'badReadable', 'badCompact'])
console.log('Reviewed module grammar and V8 compatibility (included in reference counts)')
console.table(compatibility)
console.table(rows.filter(row => Object.hasOwn(comparable, row.group)),
  ['group', 'executed', 'runtimeDispute', 'readableMismatch', 'compactMismatch', 'modesDiffer'])
for (const name of Object.keys(comparable)) {
  const seen = new Set()
  for (const { path, kind, source } of results[name].issues) {
    if (seen.has(kind)) continue
    seen.add(kind)
    console.log(`${name} ${kind}: ${path}\n${source}`)
  }
}
const timings = {}
for (const [name, files] of Object.entries(comparable)) timings[name] = measure(files)
if (destination) await writeFile(destination, JSON.stringify({ environment, results, compatibility, timings }, null, 2) + '\n', { flag: 'wx' })

assert.equal(compatibility.length, reviewedModules.size)
for (const row of compatibility) assert.equal(row.flyrailAccepted, row.standardValid, row.path)

// Require every valid generated module to run, and every invalid one to fail.
for (const group of ['js', 'jsx']) {
  for (const [name, family] of Object.entries(results[group].families)) {
    assert.equal(family.acceptedInvalid, 0, name)
    assert.equal(family.executed, family.valid, name)
  }
}
for (const { kind, path } of results.tc39.issues) {
  if (kind === 'rejected' || kind === 'acceptedInvalid') assert.ok(reviewedModules.has(path), path)
}

// A successful transform must produce executable code with the same observations.
for (const row of rows) {
  for (const key of ['badReadable', 'badCompact', 'readableMismatch', 'compactMismatch', 'modesDiffer']) {
    assert.equal(row[key], 0, `${row.group}: ${row[key]} ${key}`)
  }
}
