// Throwaway comparison. Minify each immutable chunk separately, not a synthetic joined string.
import assert from 'node:assert/strict'
import { readFile, writeFile } from 'node:fs/promises'
import { brotliCompressSync, constants, gzipSync } from 'node:zlib'
import { corpus } from './corpus.mjs'
import { css, javascript, isolated } from './engines.mjs'
import { verify } from './browser.mjs'

const compress = body => ({
  body,
  br: brotliCompressSync(body, { params: { [constants.BROTLI_PARAM_QUALITY]: 9 } }),
  gzip: gzipSync(body, { level: 9 }).length,
})

function pack(sources) {
  return Object.fromEntries(Object.entries(sources).map(([name, body]) => [name, compress(body)]))
}

function sizes(files) {
  const total = { raw: 0, gzip: 0, br: 0 }
  for (const { body, br, gzip } of Object.values(files)) {
    total.raw += Buffer.byteLength(body)
    total.br += br.length
    total.gzip += gzip
  }
  return total
}

async function transform(sources, run) {
  const output = {}
  for (const [name, source] of Object.entries(sources)) {
    output[name] = await run(source, name)
  }
  return output
}

async function prepare(inputs, type) {
  const js = type === 'js'
  const sources = js ? inputs.scripts : inputs.css
  const edited = js ? inputs.editedJS : inputs.editedCSS
  const rows = [{ label: 'input', files: pack(sources), browser: [], time: [] }]
  if (js) rows.push({ label: 'unshaken', files: pack(inputs.unshaken), browser: [], time: [] })
  for (const variant of js ? [...javascript, ...isolated] : css) {
    const { engine, profile, run } = variant
    const files = pack(await transform(sources, run))
    const row = { label: `${engine}/${profile}`, engine, profile, files, browser: [], time: [] }
    if (profile === 'full') {
      row.edited = {}
      for (const [name, source] of Object.entries(edited)) {
        if (source === sources[name]) row.edited[name] = files[name]
        else row.edited[name] = compress(await run(source, name))
      }
    }
    row.measure = () => transform(sources, run)
    rows.push(row)
  }
  return rows
}

// Each sample covers the whole graph, serially. Exclude compression, validation and serving.
async function measure(rows, samples) {
  for (let i = 0; i < samples; i++) {
    const order = i % 2 ? rows.toReversed() : rows
    for (const row of order) {
      const start = performance.now()
      const output = await row.measure()
      row.time.push(performance.now() - start)
      assert.equal(Object.keys(output).length, Object.keys(row.files).length)
      for (const [path, file] of Object.entries(row.files)) {
        assert.ok(output[path] === file.body, `${row.label}: nondeterministic ${path}`)
      }
    }
  }
}

function median(values) {
  const sorted = values.toSorted((a, b) => a - b)
  const mid = Math.floor(sorted.length / 2)
  const value = sorted.length % 2 ? sorted[mid] : (sorted[mid] + sorted[mid - 1]) / 2
  return +value.toFixed(3)
}

function report(rows, type) {
  const table = []
  const results = {}
  for (const { label, files, time, browser } of rows) {
    const summary = { label, ...sizes(files) }
    if (time.length) summary.ms = median(time)
    for (const metric of Object.keys(browser[0] ?? {})) {
      summary[metric] = median(browser.map(sample => sample[metric]))
    }
    table.push(summary)
    const chunks = Object.fromEntries(Object.entries(files).map(([name, file]) => [name, sizes({ file })]))
    results[label] = { summary, chunks, time, browser }
  }
  console.log(type, '(bytes, median ms)')
  console.table(table)
  return results
}

export async function minify(browser, navigate, samples, json, environment) {
  const packages = JSON.parse(await readFile(new URL('../../package.json', import.meta.url)))
  environment.minifiers = packages.devDependencies
  const inputs = await corpus()
  const scripts = await prepare(inputs, 'js')
  const styles = await prepare(inputs, 'css')
  const { checks, cache } = await verify(browser, navigate, inputs, scripts, styles, samples)
  console.log(`${checks} fixture checks passed. Actual Brotli bytes requested after each edit:`)
  console.table(Object.entries(cache).map(([label, visits]) => ({ label,
    ...Object.fromEntries(Object.entries(visits).map(([stage, result]) => [stage, result.br])),
  })))

  // Bundler tree shaking belongs to the shared input build, not to a minifier's per-file cost.
  const builds = [true, false].map((enabled, i) => ({
    label: scripts[i].label, files: scripts[i].files, measure: () => inputs.rebuild(enabled), time: [],
  }))
  await measure([...builds, ...scripts.slice(2), ...styles.slice(1)], samples)
  const bundle = Object.fromEntries(builds.map(row => [row.label, row.time]))
  console.log('esbuild bundle ms with / without tree shaking:', median(bundle.input), median(bundle.unshaken))
  const js = report(scripts, 'JavaScript')
  const sheets = report(styles, 'CSS')
  if (json) await writeFile(json, JSON.stringify({ environment, checks, cache, bundle, js, css: sheets }, null, 2) + '\n', { flag: 'wx' })
}
