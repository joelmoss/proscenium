// Trial only. Never evaluate a file from the TC39 archive or a local checkout.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { mkdtempSync, readFileSync, readdirSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { delimiter, join } from 'node:path'
import { cases as javascript } from './js-cases.mjs'
import { cases as jsx } from './jsx-cases.mjs'

export const revision = '0e808c74fbec780646434cad17bb22dc52461003'
const archive = `https://codeload.github.com/tc39/test262-parser-tests/tar.gz/${revision}`
const checksum = '363d1f684888d3cbf0ee5e6cdd248cd33453972b01856bcd7380f3a3ee3a1b52'

// Flyrail targets ES modules. Keep the original category for diagnosis but never count a
// sloppy script as a valid module just because it is in pass/. Skip parenthesised duplicates.
export function grammar() {
  const cached = process.env.FLYRAIL_GRAMMAR
  const data = cached ? readFileSync(cached) : execFileSync('curl', ['-fsSL', archive])
  assert.equal(createHash('sha256').update(data).digest('hex'), checksum, 'Unexpected TC39 archive')
  const dir = mkdtempSync(join(tmpdir(), 'flyrail-grammar-'))
  try {
    execFileSync('tar', ['-xzf', '-', '-C', dir, '--strip-components', '1'], { input: data })
    return ['pass', 'early', 'fail'].flatMap(family => readdirSync(join(dir, family)).sort().map(name => {
      const path = `${family}/${name}`
      return { path, family, source: readFileSync(join(dir, path), 'utf8') }
    }))
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
}

export function generated() {
  const groups = {}
  for (const [extension, cases] of Object.entries({ js: javascript, jsx })) {
    const sources = new Set()
    groups[extension] = Array.from(cases(), ({ family, valid, source }, index) => {
      const path = `${family}/${index}.${extension}`
      assert.equal(typeof valid, 'boolean', path)
      assert.ok(source && !sources.has(source), `Duplicate or empty input: ${path}`)
      sources.add(source)
      return { family, path, valid, source }
    })
  }
  return groups
}

// Opt in by listing checkout roots in the host's path format. No filenames, absolute paths,
// source text or compiler diagnostics from these checkouts belong in a shareable report.
export function* checkouts() {
  if (!process.env.FLYRAIL_APPS) return
  for (const [i, dir] of process.env.FLYRAIL_APPS.split(delimiter).entries()) {
    const paths = execFileSync('git', ['ls-files', '-z', '--', 'app', 'lib'], { cwd: dir, encoding: 'utf8' })
    const files = paths.split('\0').filter(p => /\.(?:m?js|jsx)$/.test(p) && !/(^|\/)(node_modules|vendor)\//.test(p))
    if (!files.length) throw Error(`No JavaScript in checkout ${i + 1}`)
    yield [`checkout-${i + 1}`, files.map((file, index) => {
      const family = file.endsWith('.jsx') ? 'jsx' : 'js'
      return { path: `${index}.${family}`, family, source: readFileSync(join(dir, file), 'utf8') }
    })]
  }
}
