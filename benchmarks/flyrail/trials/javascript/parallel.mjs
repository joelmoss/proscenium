// Time the same native compiler with and without a worker pool. No source text,
// checkout paths or diagnostics from local applications go into the report.
import assert from 'node:assert/strict'
import { writeFile } from 'node:fs/promises'
import { availableParallelism } from 'node:os'
import { isDeepStrictEqual } from 'node:util'
import { application, build, run } from './run.mjs'
import { checkouts, generated } from './inputs.mjs'

const cores = availableParallelism()
const widths = [...new Set([1, 2, 4, 8, cores].filter(n => n <= cores))]

function median(values) {
  const sorted = values.toSorted((a, b) => a - b)
  return (sorted[Math.floor(sorted.length / 2)] + sorted[Math.floor((sorted.length - 1) / 2)]) / 2
}

function compareOutputs(input, mode) {
  const serial = run('flyrail', input, 0, mode, 1)
  const parallel = run('flyrail', input, 0, mode, cores)
  assert.ok(isDeepStrictEqual(serial, parallel), `${mode}: serial and parallel output differ`)
  return serial
}

function measure(files, samples, iterations) {
  const input = JSON.stringify(files)
  const codes = compareOutputs(input, 'compact')
  const bytes = codes.reduce((n, code) => n + Buffer.byteLength(code), 0)
  const rows = widths.filter(n => n <= files.length).map(workers => ({ workers, firstMs: [], warmMs: [] }))
  for (let i = 0; i < samples; i++) {
    for (let j = 0; j < rows.length; j++) {
      const row = rows[(i + j) % rows.length]
      const result = run('flyrail', input, iterations, 'compact', row.workers)
      assert.equal(result.workers, row.workers)
      assert.equal(result.count, bytes * iterations)
      row.firstMs.push(result.firstNs / 1e6)
      row.warmMs.push(result.ns / iterations / 1e6)
    }
  }
  return { files: files.length, iterations, bytes, rows }
}

export async function compareParallel(samples, json) {
  const environment = { ...await build(), cores, samples }
  const app = await application()
  const fixtures = [...app.javascript, ...app.jsx]
  const input = JSON.stringify(fixtures)
  for (const mode of ['discovery', 'readable', 'both']) compareOutputs(input, mode)
  const timings = { fixtures: measure(fixtures, samples, 32) }
  const groups = generated()
  const local = { js: [], jsx: [] }
  for (const [, files] of checkouts()) {
    for (const file of files) local[file.family].push(file)
  }
  for (const [name, files] of Object.entries({ ...groups, railsJS: local.js, railsJSX: local.jsx })) {
    if (!files.length) continue
    const results = compareOutputs(JSON.stringify(files), 'differential')
    const accepted = files.filter((file, i) => {
      const ok = !Object.hasOwn(results[i], 'error')
      if (file.valid !== undefined) assert.equal(ok, file.valid, file.path)
      return ok
    })
    assert.ok(accepted.length, `No accepted modules in ${name}`)
    timings[name] = { ...measure(accepted, samples, 2), rejected: files.length - accepted.length }
  }
  console.log(environment)
  for (const [name, { files, rows, rejected = 0 }] of Object.entries(timings)) {
    console.log(name, files, 'modules,', rejected, 'rejected')
    console.table(rows.map(({ workers, firstMs, warmMs }) => ({
      workers, 'first ms': +median(firstMs).toFixed(3), 'warm ms': +median(warmMs).toFixed(3),
      speedup: +(median(rows[0].warmMs) / median(warmMs)).toFixed(2),
    })))
  }
  if (json) await writeFile(json, JSON.stringify({ environment, timings }, null, 2) + '\n', { flag: 'wx' })
}
