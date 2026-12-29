import assert from 'node:assert/strict'
import { readFile, writeFile } from 'node:fs/promises'
import { join } from 'node:path'

async function request(url, etag) {
  const response = await fetch(url, { headers: etag ? { 'If-None-Match': etag } : {} })
  const body = await response.text()
  assert.equal(response.status, etag ? 304 : 200, `${url}: ${response.status}`)
  if (etag) assert.equal(body, '')
  else assert.ok(body.length > 0, url)
  return { body, etag: response.headers.get('etag') }
}

async function measure(label, urls, record, etag) {
  const start = performance.now()
  const results = await Promise.all(urls.map(url => request(url, etag)))
  const ms = performance.now() - start
  const bytes = results.reduce((sum, result) => sum + Buffer.byteLength(result.body), 0)
  record(label, { ms, requests: urls.length, bytes })
  return results
}

async function edit(file, before, after) {
  const source = await readFile(file, 'utf8')
  assert.ok(source.includes(before), `Edit target missing: ${file}`)
  await writeFile(file, source.replace(before, after))
}

export async function assetMeasurements(origin, root, record) {
  // This worker has already served two roster pages. All edits are in its private copy.
  const roster = `${origin}/app/roster`
  const [html] = await measure('Rails HTML', [`${origin}/roster`], record)
  const sheets = Array.from(html.body.matchAll(/href="(\/app\/roster\/[^"/]+\.module\.css)"/g),
    match => origin + match[1]).filter(url => !url.endsWith('/session.module.css'))
  assert.equal(sheets.length, 12)
  assert.equal(new Set(sheets).size, 12)
  const sheet = `${roster}/printing.module.css`
  const [original] = await measure('CSS 200', [sheet], record)
  assert.ok(original.etag)
  assert.match(original.body, /min-inline-size:\s*5rem/)
  await measure('CSS 304', [sheet], record, original.etag)

  const board = `${origin}/app/board/index.jsx`
  for (const [name, path] of Object.entries({ disclosure: 'disclosure/index.js', catalog: 'catalog/index.js',
    styles: 'catalog/index.css', counter: 'counter/index.jsx', board: 'board/index.jsx' })) {
    await request(`${origin}/app/${path}`)
    const [asset] = await measure(`HTTP ${name}`, [`${origin}/app/${path}`], record)
    assert.ok(asset.etag)
  }
  const [map] = await measure('board source map', [`${board}.map`], record)
  assert.ok(JSON.parse(map.body).sources.some(path => path.endsWith('index.jsx')))
  await measure('same entry x4', Array(4).fill(board), record)
  await measure('different sheets x12', sheets, record)

  await edit(join(root, 'app/catalog/format.js'), 'GBP', 'EUR')
  const [catalog] = await measure('shared JS edit', [`${origin}/app/catalog/index.js`], record)
  assert.match(catalog.body, /currency:\s*["']EUR["']/)

  await edit(join(root, 'app/roster/printing.module.css'), '5rem', '6rem')
  const [changed] = await measure('single CSS edit', [sheet], record)
  assert.match(changed.body, /min-inline-size:\s*6rem/)
  assert.notEqual(changed.etag, original.etag)

  await edit(join(root, 'app/shared.css'), '7px', '11px')
  const updated = await measure('shared mixin edit x12', sheets, record)
  for (const result of updated) assert.match(result.body, /border-radius:\s*11px/)
  const [react] = await measure('board after mixin edit', [board], record)
  assert.match(react.body, /border-radius:\s*11px/)
}
