// Untimed analysis for the React trial's two IIFE printers, not a general bundle analyzer.
import assert from 'node:assert/strict'
import { SourceMap } from 'node:module'
import { gzipSync } from 'node:zlib'
import { parseSync } from '@swc/core'

const groups = ['scaffolding', 'names', 'identifiers', 'retained', 'syntax']
const [scaffolding, names, identifiers, retained, syntax] = groups.map((_, i) => i)

function walk(node, visit, parent) {
  if (!node || typeof node !== 'object') return
  if (Array.isArray(node)) {
    for (const child of node) walk(child, visit, parent)
  } else {
    visit(node, parent)
    for (const [key, value] of Object.entries(node)) if (key !== 'span') walk(value, visit, node)
  }
}

// SWC spans are one-based byte positions. The source map uses UTF-16 columns.
function lookup(bytes, map) {
  const starts = [0]
  for (const match of bytes.toString().matchAll(/\r\n?|[\n\u2028\u2029]/g)) {
    starts.push(Buffer.byteLength(match.input.slice(0, match.index + match[0].length)))
  }
  const locations = new SourceMap(map)
  return node => {
    const offset = node.span.start - 1
    const line = starts.findLastIndex(start => start <= offset)
    const column = bytes.toString('utf8', starts[line], offset).length
    const { originalSource, originalLine, originalColumn } = locations.findEntry(line, column)
    if (!originalSource || originalSource === 'entry.js') return
    return `${originalSource}:${originalLine + 1}:${originalColumn + 1}`
  }
}

function classify({ code, map }) {
  const bytes = Buffer.from(code)
  const labels = new Uint8Array(bytes.length)
  const paint = (node, group) => labels.fill(group, node.span.start - 1, node.span.end - 1)
  const origin = lookup(bytes, map)
  const ast = parseSync(code, { syntax: 'ecmascript' })
  const body = ast.body[0].declarations[0].init.callee.expression.body.stmts
  const first = body.findIndex(stmt => origin(stmt.declarations?.[0]?.id ?? stmt.identifier ?? stmt))
  assert.ok(first > 0 && body.at(-1).type === 'ReturnStatement', 'Unknown IIFE boundary')
  labels.fill(syntax, body[first].span.start - 1, body.at(-1).span.start - 1)

  // The wrapper, live namespace getters and return are scaffolding. Separate Flyrail's
  // name helper and its calls by AST identity, regardless of the helper's short spelling.
  let rename
  for (const stmt of body.slice(0, first)) {
    const decl = stmt.declarations?.[0]
    const call = decl?.init?.body
    if (call?.type === 'CallExpression' && call.callee.property?.value === 'defineProperty' &&
        call.arguments[1].expression.value === 'name') {
      rename = decl.id.value
      paint(stmt, names)
    } else if (rename && stmt.expression?.callee?.value === rename) {
      paint(stmt, names)
    }
  }

  const declarations = new Map()
  const wrappers = []
  walk(body.slice(first, -1), (node, parent) => {
    // Exclude globals, property names and strings: neither compiler can rename those here.
    if (node.type === 'Identifier' && node.ctxt > 1) paint(node, identifiers)
    if (['VariableDeclarator', 'FunctionDeclaration', 'ClassDeclaration'].includes(node.type)) {
      const site = origin(node.id ?? node.identifier)
      assert.ok(site && !declarations.has(site), `Missing or duplicate declaration site: ${site}`)
      declarations.set(site, parent?.declarations?.length === 1 ? parent : node)
    }
    if (node.type === 'MemberExpression') {
      const obj = node.object.type === 'ParenthesisExpression' ? node.object.expression : node.object
      const prop = obj.properties?.[0]
      if (obj.type === 'ObjectExpression' && obj.properties.length === 1 &&
          (prop.key?.value ?? prop.key?.expression?.value) === node.property.value &&
          ['ArrowFunctionExpression', 'FunctionExpression', 'ClassExpression'].includes(prop.value?.type)) {
        wrappers.push([node, prop.value])
      }
    }
  })
  for (const [wrapper, value] of wrappers) {
    labels.fill(names, wrapper.span.start - 1, value.span.start - 1)
    labels.fill(names, value.span.end - 1, wrapper.span.end - 1)
  }
  return { bytes, labels, declarations, paint }
}

// Gzip has a shared dictionary. Average the marginal cost of adding a category in every
// possible order (Shapley value). Cache all 32 subsets instead of running 120 permutations.
function account({ bytes, labels, declarations, paint }, other) {
  const unmatched = []
  for (const [site, node] of declarations) {
    if (!other.declarations.has(site)) {
      paint(node, retained)
      unmatched.push(site)
    }
  }
  const raw = groups.map(() => 0)
  for (const label of labels) raw[label]++
  const compressed = Array.from({ length: 1 << groups.length }, (_, mask) => {
    const slice = bytes.filter((_, i) => mask & (1 << labels[i]))
    return gzipSync(slice, { level: 9 }).length
  })
  const factorial = [1, 1, 2, 6, 24, 120]
  const gzip = groups.map((_, i) => {
    let sum = 0
    for (const [mask, size] of compressed.entries()) {
      if (mask & (1 << i)) continue
      const count = mask.toString(2).replaceAll('0', '').length
      sum += (compressed[mask | (1 << i)] - size) * factorial[count] * factorial[groups.length - count - 1]
    }
    return sum / factorial[groups.length]
  })
  assert.equal(raw.reduce((a, b) => a + b), bytes.length)
  assert.ok(Math.abs(gzip.reduce((a, b) => a + b) + compressed[0] - compressed.at(-1)) < 1e-8)
  return { raw, gzip, unmatched, declarations: declarations.size }
}

export function difference(bundle, reference) {
  const a = classify(bundle)
  const b = classify(reference)
  const flyrail = account(a, b)
  const esbuild = account(b, a)
  const delta = groups.map((category, i) => ({ category, bytes: flyrail.raw[i] - esbuild.raw[i],
    gzip: flyrail.gzip[i] - esbuild.gzip[i] }))
  const size = bytes => gzipSync(bytes, { level: 9 }).length
  assert.ok(Math.abs(delta.reduce((sum, row) => sum + row.gzip, 0) - (size(a.bytes) - size(b.bytes))) < 1e-8)
  return { delta, flyrail, esbuild }
}
