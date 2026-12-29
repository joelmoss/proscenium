// Trial only. Bundle once, then hand every minifier the same ESM files. None is a bundler here.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { mkdtemp, readFile, rm } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { basename, join, relative, resolve, sep } from 'node:path'
import { build } from 'esbuild'
import { buildRust } from '../run.mjs'

const dir = import.meta.dirname
const root = resolve(dir, '../..')
const app = join(root, 'app')
const entries = { disclosure: 'js', catalog: 'js', counter: 'jsx', board: 'jsx', roster: 'js' }

export async function railsInputs() {
  const tmp = await mkdtemp(join(tmpdir(), 'flyrail-minify-'))
  try {
    const input = execFileSync(process.env.RUBY, [join(dir, 'inputs.rb'), buildRust(tmp)], {
      env: { ...process.env, RAILS_ENV: 'development' }, encoding: 'utf8',
    })
    return JSON.parse(input)
  } finally {
    await rm(tmp, { recursive: true, force: true })
  }
}

function edit(text, from, to) {
  assert.equal(text.split(from).length, 2, `Expected one occurrence of ${from}`)
  return text.replace(from, to)
}

// Reuse the actual proxy rather than a table of class names found in the sheet. Ruby and
// JavaScript can request a name absent from CSS, such as the board's priority_low.
function bundle(suffixes, treeShaking, changed) {
  return build({
    absWorkingDir: root, bundle: true, write: false, format: 'esm', target: 'esnext',
    entryPoints: Object.entries(entries).map(([name, ext]) => ({ in: `app/${name}/index.${ext}`, out: name })),
    outdir: 'assets', chunkNames: '[name]-[hash]', splitting: true, treeShaking,
    jsx: 'automatic', charset: 'utf8', legalComments: 'none', define: { 'process.env.NODE_ENV': '"production"' },
    plugins: [{
      name: 'fixture-inputs',
      setup(builder) {
        builder.onLoad({ filter: /\.module\.css$/ }, ({ path }) => {
          const key = relative(app, path).split(sep).join('/')
          assert.ok(suffixes[key], `Missing CSS scope for ${key}`)
          return {
            contents: `import { classes } from './loader.js'; export default classes(${JSON.stringify(suffixes[key])})`,
            loader: 'js', resolveDir: resolve(dir, '..'),
          }
        })
        if (changed) builder.onLoad({ filter: /Details\.jsx$/ }, async ({ path }) => ({
          contents: edit(await readFile(path, 'utf8'), '<dt>Owner</dt>', '<dt>Assigned to</dt>'), loader: 'jsx',
        }))
      },
    }],
  }).then(result => Object.fromEntries(result.outputFiles.map(file => [basename(file.path), file.text])))
}

export async function corpus() {
  const { pages, suffixes } = await railsInputs()
  const css = Object.fromEntries(Object.entries(pages).map(([page, input]) => [`${page}.css`, input.css]))
  const editedCSS = { ...css, 'board.css': edit(css['board.css'], '#fee2e2', '#fca5a5') }
  const scripts = await bundle(suffixes, true, false)
  assert.ok(Object.keys(scripts).some(path => path.startsWith('Details-')), 'Missing lazy chunk')
  return {
    pages, suffixes, css, editedCSS, scripts,
    editedJS: await bundle(suffixes, true, true),
    unshaken: await bundle(suffixes, false, false),
    rebuild: treeShaking => bundle(suffixes, treeShaking, false),
  }
}
