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
const environment = { ...await build(), node: process.version, v8: process.versions.v8, revision }
const results = {}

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
      if (!valid) {
        record('invalid')
        if (accepted) record('acceptedInvalid')
        continue
      }
      record('valid')
      if (!accepted) {
        record('rejected', { error: pair.error })
        continue
      }
      const readable = parses(pair.readable)
      const compact = parses(pair.compact)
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
  const output = run('flyrail', JSON.stringify(files), 0, 'differential')
  for (const [i, { source }] of files.entries()) {
    const valid = parses(source)
    assert.equal(!Object.hasOwn(output[i], 'error'), valid, source)
    if (!valid) continue
    const expected = await observe(source)
    for (const mode of modes) assert.deepEqual(await observe(output[i][mode]), expected, source)
  }
  checkDiscovery(files.concat(cases.filter(({ family }) =>
    family.startsWith('literal/') || family === 'invalid/token-string' || family === 'invalid/token-template')))
}

function checkDiscovery(files) {
  const results = run('flyrail', JSON.stringify(files))
  for (const [i, { source }] of files.entries()) {
    assert.equal(results[i].ok, parses(source), source)
  }
}

console.log(environment)
await checkModuleGraph()
await compare('tc39', grammar())
const applicationFiles = Object.entries(await application()).flatMap(([family, files]) => files.map(file => ({ ...file, family })))
await compare('fixtures', applicationFiles)
for (const [name, files] of checkouts()) await compare(name, files)
const comparable = {}
const programs = generated()
checkRegExpLiterals(programs.js)
await checkEscapes(programs.js)
for (const [name, files] of Object.entries(programs)) comparable[name] = await compare(name, files, true)
const rows = Object.entries(results).map(([group, { counts }]) => ({ group, ...counts }))
console.table(rows, ['group', 'total', 'valid', 'rejected', 'invalid', 'acceptedInvalid', 'disputed', 'badReadable', 'badCompact'])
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
if (destination) await writeFile(destination, JSON.stringify({ environment, results, timings }, null, 2) + '\n', { flag: 'wx' })

// Class syntax has a dedicated acceptance contract as well as the execution comparison.
for (const [name, family] of Object.entries(results.js.families)) {
  if (name.startsWith('class/')) assert.equal(family.executed, family.valid, name)
  if (name.startsWith('invalid/class-')) assert.equal(family.acceptedInvalid, 0, name)
}

for (const name of [
  'invalid/assignment-target', 'invalid/pattern', 'invalid/super', 'invalid/module', 'invalid/module-placement',
  'invalid/token-regexp', 'invalid/token-string', 'invalid/token-template',
]) {
  assert.equal(results.js.families[name].acceptedInvalid, 0, name)
}
for (const [name, family] of Object.entries(results.js.families)) {
  if (/^(destructuring|chain|module|slash|literal)\//.test(name)) {
    assert.equal(family.executed, family.valid, name)
  }
}
assert.equal(results.jsx.families['jsx-invalid-targets'].acceptedInvalid, 0, 'JSX targets')

for (const [name, family] of Object.entries(results.jsx.families)) {
  if (family.valid) assert.equal(family.executed, family.valid, name)
}
assert.equal(results.jsx.families['jsx-invalid-elements'].acceptedInvalid, 0, 'invalid JSX elements')

// This is a coverage experiment, not yet a parser acceptance gate. But a successful transform
// must produce executable code with the same observations, or the run fails with the report.
for (const row of rows) {
  for (const key of ['badReadable', 'badCompact', 'readableMismatch', 'compactMismatch', 'modesDiffer']) {
    assert.equal(row[key], 0, `${row.group}: ${row[key]} ${key}`)
  }
}
