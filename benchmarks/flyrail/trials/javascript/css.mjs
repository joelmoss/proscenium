// node benchmarks/flyrail/trials/javascript/css.mjs [odd samples] [rules]
// Native transform calls, warm process, no Rails, bundling, file lookup, caches or IPC in the timers.
// Both compact whitespace and keep modern syntax. Flyrail also generates the JS module facade.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { copyFileSync, mkdirSync } from 'node:fs'
import { join, resolve } from 'node:path'

const [samples = 5, rules = 100] = process.argv.slice(2).map(Number)
assert.ok([samples, rules].every(n => Number.isSafeInteger(n) && n > 0) && samples % 2 === 1)
const cwd = resolve(import.meta.dirname, '../../../..')
const target = join(cwd, 'tmp/flyrail-js')
const exe = process.platform === 'win32' ? '.exe' : ''
const flyrail = join(target, `release/examples/css${exe}`)
const profile = join(target, `css-profile${exe}`)
const esbuild = join(target, `css-esbuild${exe}`)
mkdirSync(target, { recursive: true })
const build = features => execFileSync('cargo', ['build', '--locked', '--release', '--manifest-path', 'flyrail/Cargo.toml',
  '--features', features, '--example', 'css', '--target-dir', target], { cwd, stdio: 'inherit' })
build('css-bench,profile')
copyFileSync(flyrail, profile)
build('css-bench')
execFileSync('go', ['build', '-o', esbuild, './benchmarks/flyrail/trials/javascript/css'], {
  cwd, stdio: 'inherit', env: { ...process.env, GOWORK: 'off' }
})
const median = values => values.sort((a, b) => a - b)[Math.floor(values.length / 2)]
const us = (ns, count) => +(median(ns) / count / 1000).toFixed(2)
const row = i => `.card${i} { display: grid; gap: ${i % 9}px; padding-inline: var(--space, 1rem);
  color: oklch(45% 0.15 250); &:hover { opacity: 0.8 } }`
const theme = Array.from({ length: rules }, (_, i) => row(i)).join('\n')
const cases = [['button.module.css', row(0)], ['theme.css', theme], ['theme.module.css', theme],
  ['compact.css', theme.replace(/\s+/g, ' ')]]
const rows = []
for (const [path, input] of cases) for (const mode of ['off', 'maps']) {
  const count = Math.max(1, Math.min(200, Math.ceil(60000 / input.length)))
  function run(binary, n) {
    const data = JSON.parse(execFileSync(binary, [path, mode, String(n)], { input, encoding: 'utf8', maxBuffer: 64 << 20 }))
    assert.equal(data.css.match(/display:grid/g)?.length, input.match(/display: grid/g).length)
    assert.equal(data.css.match(/:hover/g)?.length, input.match(/:hover/g).length)
    assert.equal(data.css.match(/var\(--space,\s*1rem\)/g)?.length, input.match(/var\(/g).length)
    if (mode === 'maps') {
      const map = JSON.parse(data.map)
      assert.deepEqual(map.sourcesContent, [input])
      assert.ok(map.mappings.length)
    } else assert.equal(data.map, '')
    return data
  }
  const measured = run(profile, 0)
  const [allocs, requested, parsed] = measured.profile
  const times = { esbuild: [], flyrail: [], token: [] }
  const bytes = {}
  for (let i = 0; i < samples; i++) {
    const order = Object.entries({ esbuild, flyrail })
    for (const [name, binary] of i % 2 ? order.reverse() : order) {
      const data = run(binary, count)
      times[name].push(data.ns)
      bytes[name] = Buffer.byteLength(data.css)
      if (name === 'flyrail') {
        assert.equal(data.profile, null)
        for (const key of ['css', 'js', 'map']) assert.equal(data[key], measured[key])
        times.token.push(data.token_ns)
      }
    }
  }
  rows.push({ path, mode, input: input.length, count, esbuild_us: us(times.esbuild, count), flyrail_us: us(times.flyrail, count),
    tokenize_us: us(times.token, count), allocs, requested, parsed, esbuild_css: bytes.esbuild, flyrail_css: bytes.flyrail })
}
console.log(`Medians of ${samples} samples; tokenize is one independent pass. Requested bytes include reallocations.`)
console.table(rows)
