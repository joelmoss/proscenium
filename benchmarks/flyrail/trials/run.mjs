import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { mkdtemp, readFile, rm, stat, writeFile } from 'node:fs/promises'
import { homedir, platform, tmpdir } from 'node:os'
import { join } from 'node:path'

const root = import.meta.dirname
const extension = platform() === 'darwin' ? 'dylib' : 'so'
const blood = process.env.BLOOD ?? join(homedir(), '.blood/bin/blood')
const run = (cmd, args, options) => execFileSync(cmd, args, { encoding: 'utf8', ...options }).trim()

export function buildRust(dir) {
  const rust = join(dir, `rust.${extension}`)
  run('rustc', ['--edition', '2024', '--crate-type', 'cdylib', '-O', '-C', 'strip=symbols',
    join(root, 'rust/lib.rs'), '-o', rust])
  return rust
}

async function build(dir) {
  const driver = join(dir, `repeat.${extension}`)
  const go = join(dir, `go.${extension}`)
  const rust = buildRust(dir)
  const lib = join(dir, `blood.${extension}`)
  run('cc', ['-O3', '-shared', '-fPIC', join(root, 'repeat.c'), '-o', driver])
  run('go', ['build', '-buildmode=c-shared', '-trimpath', '-ldflags=-s -w', '-o', go, './go'],
    { cwd: root, env: { ...process.env, GOWORK: 'off' } })
  run(blood, ['--db', join(dir, 'db'), 'build', 'flyrail_blood', '--emit', 'cdylib', '--release', '-o', lib],
    { cwd: join(root, 'blood') })
  return { driver, libraries: { go, rust, blood: lib } }
}

async function edits(origin, root, record) {
  const html = await (await fetch(`${origin}/roster`)).text()
  const urls = [...html.matchAll(/href="(\/app\/roster\/[^"/]+\.module\.css)"/g)].map(m => origin + m[1])
  assert.equal(new Set(urls).size, 13)
  const printing = urls.find(url => url.endsWith('/printing.module.css'))
  const shared = urls.filter(url => !url.endsWith('/session.module.css'))
  async function round(name, changed) {
    const start = performance.now()
    const results = await Promise.all(urls.map(async url => {
      const response = await fetch(url)
      assert.equal(response.status, 200)
      assert.equal(response.headers.get('x-flyrail-cache'), changed.includes(url) ? 'miss' : 'hit', url)
      return response.text()
    }))
    const ms = performance.now() - start
    record(name, { ms, requests: urls.length, bytes: results.reduce((sum, css) => sum + Buffer.byteLength(css), 0),
      compiled: changed.length })
    return new Map(urls.map((url, i) => [url, results[i]]))
  }
  const warm = await round('unchanged', [])
  const slot = join(root, 'app/roster/printing.module.css')
  const mixin = join(root, 'app/shared.css')
  await writeFile(slot, (await readFile(slot, 'utf8')).replace('5rem', '6rem'))
  const edited = await round('one edit', [printing])
  assert.match(warm.get(printing), /min-inline-size: 5rem/)
  assert.match(edited.get(printing), /min-inline-size: 6rem/)
  await writeFile(mixin, (await readFile(mixin, 'utf8')).replace('7px', '11px'))
  const expanded = await round('shared edit', shared)
  for (const url of shared) {
    assert.match(edited.get(url), /border-radius: 7px/)
    assert.match(expanded.get(url), /border-radius: 11px/)
  }
  assert.match(expanded.get(printing), /min-inline-size: 6rem/)
}

export async function trials(browser, samples, withWorker, navigate, record) {
  assert.ok(['darwin', 'linux'].includes(platform()), 'The trial driver requires macOS or Linux')
  const dir = await mkdtemp(join(tmpdir(), 'flyrail-'))
  try {
    const { driver, libraries } = await build(dir)
    const versions = { go: run('go', ['version']), rust: run('rustc', ['--version']),
      blood: run(blood, ['--version']).split('\n')[0] }
    const sizes = {}
    const names = Object.keys(libraries)
    for (const name of names) sizes[name] = (await stat(libraries[name])).size
    let digest
    for (let i = 0; i < samples; i++) {
      console.log(`CSS trial ${i + 1}/${samples}`)
      const order = [...names.slice(i % names.length), ...names.slice(0, i % names.length)]
      // All three must pass independent examples and agree on the corpus before reporting a sample.
      for (const name of order) {
        const result = JSON.parse(run(process.env.RUBY, [join(root, 'measure.rb'), libraries[name], driver]))
        digest ??= result.digest
        assert.equal(result.digest, digest, `${name}: different CSS`)
        for (const [sheet, metrics] of Object.entries(result.times)) {
          for (const mode of ['native', 'ffi', 'copied']) {
            const measurement = metrics[mode]
            record(`${name} ${sheet} ${mode}`, { ...measurement, ms: measurement.ns / 1e6,
              bytes: metrics.bytes, written: metrics.written })
          }
        }
        const { before, loaded, after, first } = result
        record(`${name} process`, { before, loaded, after, first })
      }
      for (const name of [...order, 'proscenium']) {
        const baseline = name === 'proscenium'
        await withWorker(baseline ? 'development' : 'trial', async ({ origin, root }) => {
          record(`${name} cold roster`, await navigate(browser, origin, 'roster'))
          record(`${name} warm roster`, await navigate(browser, origin, 'roster'))
          if (!baseline) await edits(origin, root, (label, data) => record(`${name} ${label}`, data))
        }, ...(baseline ? [] : [libraries[name]]))
      }
    }
    return { versions, sizes, digest }
  } finally {
    await rm(dir, { recursive: true, force: true })
  }
}
