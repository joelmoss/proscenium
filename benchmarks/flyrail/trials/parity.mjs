import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { readdir, stat } from 'node:fs/promises'
import { join } from 'node:path'

const digest = bytes => createHash('sha256').update(bytes).digest('hex')
const pathname = url => new URL(url).pathname

export async function download(url, published) {
  const response = await fetch(url)
  assert.equal(response.status, 200, url)
  const bytes = Buffer.from(await response.arrayBuffer())
  if (published) {
    assert.match(response.headers.get('cache-control'), /immutable/)
    assert.ok(pathname(url).endsWith(`-${digest(bytes)}.${pathname(url).split('.').at(-1)}`), url)
  }
  return bytes
}

// Derive expected production URLs independently from what the development server delivered.
// Do not read the publisher's manifest, even to find the images or fonts.
export async function reference(sides, result, css) {
  let expected = css.toString()
  const assets = {}
  for (const side of sides) {
    for (const kind of ['image', 'font']) {
      const url = new URL(side[kind])
      const hash = digest(await download(url, false))
      const filename = url.pathname.split('/').at(-1).replace('.', `-${hash}.`)
      const path = `/assets/${filename}`
      expected = expected.replaceAll(url.pathname, path)
      assets[`${side.name}.${kind}`] = path + url.search + url.hash
    }
  }
  return { assets, css: expected, classes: result.sides.map(({ react }) => react.className) }
}

export function publishedSides(origin, sides, { assets }) {
  return sides.map(side => ({ ...side,
    image: origin + assets[`${side.name}.image`], font: origin + assets[`${side.name}.font`],
  }))
}

export async function verifyRelease(result, css, control, previous, step, mode) {
  assert.equal(css.toString(), control.css, 'CSS changed beyond the fingerprinted URLs')
  assert.deepEqual(result.sides.map(({ react }) => react.className), control.classes)
  const urls = [...result.links, result.script, ...result.assets.map(({ url }) => url)]
  assert.deepEqual(new Set(result.resources), new Set(urls), 'Unexpected production requests')
  await Promise.all([...new Set(urls.slice(result.links.length))].map(url => download(url, true)))
  const files = { ...control.assets, script: pathname(result.script) }
  result.links.forEach((url, i) => { files[`sheet${i}`] = pathname(url) })
  if (step === 6 || step === 7) {
    const changes = Object.keys(files).filter(key => files[key] !== previous[key])
    const asset = step === 6 ? 'right.image' : 'left.font'
    const sheet = mode === 'separate' && step === 6 ? 'sheet1' : 'sheet0'
    assert.deepEqual(changes, [asset, sheet], 'Unexpected invalidation')
    const transferred = result.transferred.map(pathname).sort()
    assert.deepEqual(transferred, [files[asset].split(/[?#]/)[0], files[sheet]].sort())
  }
  return files
}

export async function serveRelease(withWorker, dir, library, font, ids, visit) {
  const source = await withWorker('publish', null, library, font, dir, JSON.stringify(ids))
  // withWorker waits for process exit and Ruby's temporary directory cleanup before returning.
  await assert.rejects(stat(source), { code: 'ENOENT' })
  await withWorker('published', async ({ origin, root }) => {
    assert.deepEqual(await readdir(join(root, 'app')), ['views'])
    for (const name of ['node_modules', 'engines']) {
      await assert.rejects(stat(join(root, name)), { code: 'ENOENT' })
    }
    const files = await readdir(join(root, 'public/assets'))
    for (const file of files) assert.match(file, /^(?:style|index|mark|glyph)-[a-f0-9]{64}\.(?:css|js|svg|ttf)$/)
    await visit(origin, root)
  }, dir)
}
