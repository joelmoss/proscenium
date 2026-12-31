// The ordinary tools have already run in alternating order. Never include the phase
// clocks, JSON report or output comparisons in the file-to-file speed comparison.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { readFile } from 'node:fs/promises'
import { join } from 'node:path'

const sum = values => values.reduce((a, b) => a + b, 0)
const work = ({ modules, wall, ...phases }) => phases

function breakdown(samples, totals) {
  const phases = Object.keys(samples[0]).map(phase => {
    const ns = sum(samples.map(sample => sample[phase]))
    return { phase, meanMs: +(ns / totals.count / 1e6).toFixed(3), percent: +(100 * ns / totals.ns).toFixed(2) }
  })
  console.table(phases)
  return phases
}

export async function profileBuild(binary, entry, cwd, [esbuild, flyrail]) {
  const count = flyrail.ms.length
  const twice = flyrail.ms.filter((ms, i) => ms * 2 <= esbuild.ms[i]).length
  console.log(`Ordinary builds at least twice as fast as esbuild: ${twice}/${count} pairs`)
  const code = await readFile(join(cwd, 'flyrail.js'))
  const map = await readFile(join(cwd, 'flyrail.js.map'))
  const runs = []
  for (let i = 0; i < count; i++) {
    const report = JSON.parse(execFileSync(binary, ['bundle', entry, 'profile.js'], {
      cwd, env: { ...process.env, FLYRAIL_ONLY: '' },
    }))
    assert.ok(code.equals(await readFile(join(cwd, 'profile.js'))), 'Profiling changed the JavaScript')
    assert.ok(map.equals(await readFile(join(cwd, 'profile.js.map'))), 'Profiling changed the source map')
    const { totalNs, wallNs, frontiersNs } = report
    assert.equal(sum(frontiersNs.map(batch => batch.modules)), flyrail.modules)
    assert.equal(sum(frontiersNs.map(batch => batch.wall)), wallNs.parallel)
    wallNs.other = totalNs - sum(Object.values(wallNs))
    assert.ok(wallNs.other >= 0, 'Overlapping wall phases')
    runs.push(report)
  }

  const wallNs = sum(runs.map(run => run.totalNs))
  console.log('Native wall time, including each parallel batch once')
  const wall = breakdown(runs.map(run => run.wallNs), { count, ns: wallNs })
  const batches = runs.flatMap(run => run.frontiersNs)
  const workerNs = sum(batches.map(batch => sum(Object.values(work(batch)))))
  const overlap = +(workerNs / sum(batches.map(batch => batch.wall))).toFixed(2)
  console.log(`Elapsed time summed across workers, not CPU time or additive with wall time (${overlap} overlapping workers on average)`)
  const workers = breakdown(batches.map(work), { count, ns: workerNs })
  return { twice, wall, workers, overlap, runs }
}
