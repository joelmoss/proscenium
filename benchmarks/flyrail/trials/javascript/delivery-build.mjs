import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { cpSync, mkdtempSync, readFileSync, readdirSync, realpathSync } from 'node:fs'
import { dirname, join, relative, resolve, sep } from 'node:path'

const bin = resolve(import.meta.dirname, '../../../../tmp/flyrail-js/release/flyrail-js')
const vendor = '/_flyrail/node_modules/'
export const modes = ['native', 'hybrid', 'group']
export const url = name => `/_flyrail/${name}.mjs`

export function install(base, modules) {
  const tippy = realpathSync(join(modules, 'tippy.js'))
  for (const [name, source] of [['tippy.js', tippy], ['@popperjs/core', join(dirname(tippy), '@popperjs/core')]]) {
    cpSync(realpathSync(source), join(base, 'node_modules', name), { recursive: true })
  }
}

export function compile(base, mode, entries) {
  const out = mkdtempSync(join(base, 'compiled-'))
  const args = mode === 'split' ? [entries[0], out] : [out, ...entries]
  execFileSync(bin, [mode, join(base, 'config.json'), ...args])
  const files = new Map()
  for (const file of readdirSync(out, { recursive: true, withFileTypes: true })) {
    if (!file.isFile()) continue
    const path = join(file.parentPath, file.name)
    files.set('/' + relative(out, path).split(sep).join('/'), readFileSync(path, 'utf8'))
  }
  return files
}

export function builds(base, entries) {
  const native = new Map()
  for (const entry of entries) {
    for (const [path, code] of compile(base, 'split', [entry])) {
      if (native.has(path)) assert.equal(native.get(path), code)
      native.set(path, code)
    }
  }
  const app = [...native].filter(([path]) => !path.startsWith(vendor))
  const roots = [...native.keys()].filter(path => path.startsWith(vendor) && app.some(([, code]) => code.includes(path)))
  assert.equal(roots.length, 1)
  const packages = compile(base, 'group', roots.map(path => path.slice('/_flyrail/'.length, -4)))
  const hybrid = new Map([...app, ...packages])
  const group = compile(base, 'group', entries)
  return { native, hybrid, group }
}
