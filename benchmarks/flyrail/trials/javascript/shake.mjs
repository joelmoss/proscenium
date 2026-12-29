// Measure the same boundary for every compiler: start a process, read the graph,
// bundle one entry and write both JavaScript and a map with embedded sources.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { mkdir, mkdtemp, readFile, rm, stat, writeFile } from 'node:fs/promises'
import { createRequire } from 'node:module'
import { availableParallelism, tmpdir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import { gzipSync } from 'node:zlib'
import * as esbuild from 'esbuild'
import { build, run } from './run.mjs'
import { workloads as react, marker } from './react-shake.mjs'
import { workloads as three } from './three-shake.mjs'

const samples = Number(process.argv[2])
const environment = { ...await build(), samples, node: process.version, cli: esbuild.version }
const exe = process.platform === 'win32' ? '.exe' : ''
const flyrail = resolve(import.meta.dirname, `../../../../tmp/flyrail-js/release/flyrail-js${exe}`)
const native = createRequire(import.meta.resolve('esbuild')).resolve(
  `@esbuild/${process.platform}-${process.arch}/${exe ? 'esbuild.exe' : 'bin/esbuild'}`)
const before = process.env.FLYRAIL_BEFORE

function median(values) {
  const sorted = values.toSorted((a, b) => a - b)
  return (sorted[Math.floor(sorted.length / 2)] + sorted[Math.floor((sorted.length - 1) / 2)]) / 2
}

async function measure({ name, files, check }) {
  const cwd = await mkdtemp(join(tmpdir(), 'flyrail-shake-'))
  try {
    const dirs = new Set(files.map(file => dirname(join(cwd, file.path))))
    await Promise.all([...dirs].map(dir => mkdir(dir, { recursive: true })))
    for (let i = 0; i < files.length; i += 64) {
      await Promise.all(files.slice(i, i + 64).map(file => writeFile(join(cwd, file.path), file.source)))
    }
    const entry = files[0].path
    const jsx = files.some(file => file.path.endsWith('.jsx'))
    const tools = [
      { engine: 'esbuild', bin: native, args: [entry, '--bundle', '--target=esnext', '--minify', '--tree-shaking=true',
        '--format=iife', '--global-name=FlyrailBundle', '--sourcemap=external', '--outfile=esbuild.js', '--log-level=error',
        ...jsx ? ['--jsx=automatic', '--alias:react.js=./react.js', '--alias:react/jsx-runtime=./react/jsx-runtime', '--loader:=js'] : []] },
      { engine: 'flyrail', bin: flyrail, args: ['bundle', entry, 'flyrail.js'] },
    ]
    if (before) tools.push({ engine: 'before', bin: resolve(before), args: ['bundle', entry, 'before.js'] })
    if (jsx) {
      for (const engine of ['none', 'annotations', 'locals', 'fold']) {
        tools.push({ engine, bin: flyrail, args: ['bundle', entry, `${engine}.js`], only: engine })
      }
    }
    for (const tool of tools) {
      tool.options = { cwd, stdio: 'inherit', env: { ...process.env, FLYRAIL_ONLY: tool.only ?? '' } }
    }
    const compile = tool => execFileSync(tool.bin, tool.args, tool.options)
    const rows = []
    for (const tool of tools) {
      compile(tool)
      const path = join(cwd, `${tool.engine}.js`)
      const code = await readFile(path, 'utf8')
      await check(code)
      if (jsx && tool.engine !== 'before') assert.ok(!code.includes(marker), `${name}: unused component`)
      const mapBytes = (await stat(`${path}.map`)).size
      const row = { engine: tool.engine, bytes: Buffer.byteLength(code), gzip: gzipSync(code, { level: 9 }).length, mapBytes, ms: [] }
      if (tool.engine === 'flyrail') {
        const bundle = run('flyrail', JSON.stringify(files), 0, 'bundle', availableParallelism())
        assert.ok(bundle.code === code, `${name}: file and memory builds disagree`)
        assert.ok(JSON.stringify(bundle.map) === await readFile(`${path}.map`, 'utf8'), `${name}: maps disagree`)
        row.removed = bundle.removed
        row.modules = bundle.modules
        if (jsx) assert.ok(row.removed > 0)
      }
      rows.push(row)
    }
    // Rotate execution order and reverse each cycle to balance adjacent pairs.
    for (let i = 0; i < samples; i++) {
      const direction = Math.floor(i / tools.length) % 2 ? -1 : 1
      for (let j = 0; j < tools.length; j++) {
        const index = (i + direction * j + tools.length) % tools.length
        const start = process.hrtime.bigint()
        compile(tools[index])
        rows[index].ms.push(Number(process.hrtime.bigint() - start) / 1e6)
      }
    }
    console.log(name)
    console.table(rows.map(({ ms, ...row }) => ({ ...row, medianMs: +median(ms).toFixed(3) })))
    return { name, rows }
  } finally {
    await rm(cwd, { recursive: true, force: true })
  }
}

const results = []
try {
  const workloads = await react()
  if (process.env.FLYRAIL_THREE) workloads.push(...await three())
  else console.log('Set FLYRAIL_THREE to the Three.js r108 src directory for the two large library runs.')
  await esbuild.stop()
  for (const workload of workloads) results.push(await measure(workload))
} finally {
  await esbuild.stop()
}
if (process.argv[3]) await writeFile(process.argv[3], JSON.stringify({ environment, results }, null, 2) + '\n', { flag: 'wx' })
