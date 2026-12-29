import assert from 'node:assert/strict'
import { glob, mkdtemp, rm } from 'node:fs/promises'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { buildRust } from './run.mjs'
import { download, publishedSides, reference, serveRelease, verifyRelease } from './parity.mjs'

const app = '/app/identity'
const gem = '/@rubygems/catalog/app/identity'
const red = 'rgb(255, 0, 0)'
const blue = 'rgb(0, 0, 255)'
const green = 'rgb(0, 128, 0)'

// The index is the ?step= value. The server changes its files as each step is first requested.
const steps = [
  { name: 'initial', order: ['left', 'right'], right: app, color: blue, radius: '7px' },
  { name: 'reversed', order: ['right', 'left'], right: app, color: blue, radius: '7px' },
  { name: 'repeated', order: ['left', 'right', 'left'], right: app, color: blue, radius: '7px' },
  { name: 'moved to engine', order: ['left', 'right'], right: gem, color: blue, radius: '7px' },
  { name: 'edited in engine', order: ['left', 'right'], right: gem, color: green, radius: '11px' },
  { name: 'moved back', order: ['left', 'right'], right: app, color: blue, radius: '7px' },
]

const edits = ['engine image only', 'app font only', 'restored assets']
  .map(name => ({ ...steps[3], name }))
const scenarios = [...steps, ...edits]

function expectations(origin, step) {
  const side = (name, base, color) => ({
    name, color, family: `Flyrail${name === 'left' ? 'Left' : 'Right'}`,
    image: `${origin}${base}/${name}/images/mark.svg?side=${name}#icon`,
    font: `${origin}${base}/${name}/fonts/glyph.ttf?side=${name}`,
  })
  return [side('left', app, red), side('right', step.right, step.color)]
}

// Runs in Chromium. Read the parsed rules as well as computed styles: the last declaration alone
// would hide a duplicate that was dropped or a sheet that was applied twice.
async function inspect(sides) {
  await document.fonts.ready
  const resources = performance.getEntriesByType('resource')
  const assets = resources.filter(entry => /\.(?:svg|ttf)(?:\?|$)/.test(entry.name))
  const [navigation] = performance.getEntriesByType('navigation')
  const metrics = {
    ms: Math.max(navigation.loadEventEnd, ...assets.map(entry => entry.responseEnd)),
    requests: resources.length,
    bytes: resources.reduce((sum, entry) => sum + entry.transferSize, 0),
  }
  const sheets = Array.from(document.styleSheets)
  const rules = sheets.flatMap(sheet => Array.from(sheet.cssRules, rule => ({ rule, base: sheet.href })))
  const element = id => {
    const node = document.getElementById(id)
    const style = getComputedStyle(node)
    return {
      tag: node.localName, className: node.className, color: style.color,
      radius: style.borderRadius, image: style.backgroundImage,
      family: style.fontFamily.split(',')[0].replaceAll('"', ''),
    }
  }
  const result = {
    metrics,
    script: document.querySelector('script[type=module]').src,
    resources: resources.map(entry => entry.name.split('#')[0]),
    transferred: resources.filter(entry => entry.transferSize > 0).map(entry => entry.name),
    assets: assets.map(entry => ({ url: entry.name.split('#')[0], status: entry.responseStatus })),
    links: Array.from(document.querySelectorAll('link[rel="stylesheet"]'), link => link.href),
    sheets: sheets.map(sheet => sheet.href),
    injected: document.querySelectorAll('style, [style]').length + document.adoptedStyleSheets.length,
    imports: rules.filter(({ rule }) => rule instanceof CSSImportRule).length,
    order: rules.filter(({ rule }) => rule.selectorText === ':root')
      .map(({ rule }) => rule.style.getPropertyValue('--winner').trim()).filter(Boolean),
    winner: getComputedStyle(document.documentElement).getPropertyValue('--winner').trim(),
    shared: rules.filter(({ rule }) => rule.selectorText === ':root' && rule.style.getPropertyValue('--radius')).length,
    faces: rules.filter(({ rule }) => rule instanceof CSSFontFaceRule).map(({ rule, base }) => {
      const url = rule.style.getPropertyValue('src').match(/url\("?([^")]+)"?\)/)?.[1]
      return `${rule.style.getPropertyValue('font-family').replaceAll('"', '')} ${url && new URL(url, base)}`
    }),
    failedFonts: Array.from(document.fonts).filter(face => face.status === 'error').length,
    loadedFonts: Array.from(document.fonts).filter(face => face.status === 'loaded')
      .map(face => face.family.replaceAll('"', '')),
    sides: sides.map(({ name }) => ({ react: element(name), rails: element(`rails-${name}`) })),
  }
  result.decoded = await Promise.all(sides.map(async ({ image }) => {
    const img = new Image()
    img.src = image
    await img.decode()
    return img.naturalWidth > 0 && img.naturalHeight > 0
  }))
  return result
}

function check(result, step, sides, mode) {
  assert.equal(result.injected, 0, 'Styles were injected')
  assert.equal(result.imports, 0, 'An @import reached the browser')
  assert.equal(result.links.length, mode === 'combined' ? 1 : 2)
  assert.deepEqual(result.sheets, result.links)
  assert.deepEqual(result.order, step.order, 'Different modules, duplicates or order')
  assert.equal(result.winner, step.order.at(-1), 'Last import must win the cascade')
  assert.equal(result.shared, step.order.length, 'Explicit shared imports must retain their positions')

  const urls = sides.flatMap(({ image, font }) => [image.split('#')[0], font])
  assert.deepEqual([...new Set(result.assets.map(asset => asset.url))].sort(), urls.toSorted())
  for (const { url, status } of result.assets) assert.equal(status, 200, url)
  assert.deepEqual(new Set(result.faces), new Set(sides.map(({ family, font }) => `${family} ${font}`)))
  assert.equal(result.failedFonts, 0)
  assert.deepEqual(new Set(result.loadedFonts), new Set(sides.map(side => side.family)))
  assert.deepEqual(result.decoded, [true, true])

  sides.forEach(({ color, family, image }, i) => {
    const { react, rails } = result.sides[i]
    assert.equal(react.tag, 'button')
    assert.equal(rails.tag, 'span')
    assert.match(react.className, /^\S+$/, 'Expected exactly one class')
    const styles = { className: react.className, color, radius: step.radius, image: `url("${image}")`, family }
    assert.deepEqual(react, { tag: 'button', ...styles })
    assert.deepEqual(rails, { tag: 'span', ...styles }, 'Rails and React disagree')
  })
  return urls
}

async function styles(links, published) {
  const bodies = []
  for (const url of links) {
    if (bodies.length) bodies.push(Buffer.from('\n'))
    bodies.push(await download(url, published))
  }
  return Buffer.concat(bodies)
}

async function sequence(browser, origin, mode, trial, published = false) {
  const { ids, expected, controls, record } = trial
  const releases = {}
  let previous
  // One page for every step keeps Chromium's HTTP cache warm, so a stale URL would be noticed.
  const page = await browser.newPage()
  page.setDefaultTimeout(8000)
  const errors = []
  const fetched = new Set()
  let stylesheets = []
  page.on('pageerror', error => errors.push(error.message))
  page.on('console', message => {
    if (message.type() === 'error') errors.push(message.text())
  })
  page.on('requestfailed', req => errors.push(`${req.url()}: ${req.failure().errorText}`))
  page.on('response', response => {
    if (response.status() >= 400) errors.push(`${response.url()}: ${response.status()}`)
    else fetched.add(response.url().split('#')[0])
    if (response.request().resourceType() === 'stylesheet') stylesheets.push(response.url())
  })
  const classes = []
  try {
    for (const i of ids) {
      const step = scenarios[i]
      try {
        stylesheets = []
        const local = expectations(origin, step)
        const sides = published ? publishedSides(origin, local, controls[i]) : local
        const response = await page.goto(`${origin}/identity?step=${i}&mode=${mode}`)
        assert.equal(response.status(), 200)
        if (published) assert.match(response.headers()['cache-control'], /no-cache/)
        await page.locator('button#right').waitFor()
        const result = await page.evaluate(inspect, sides)
        const urls = check(result, step, sides, mode)
        assert.deepEqual(stylesheets.toSorted(), result.links.toSorted())
        for (const url of urls) assert.ok(fetched.has(url), `No response observed for ${url}`)
        classes.push(result.sides.map(({ react }) => react.className))

        const css = await styles(result.links, published)
        if (published) {
          previous = releases[i] = await verifyRelease(result, css, controls[i], previous, i, mode)
        } else {
          expected[i] ??= css
          assert.ok(css.equals(expected[i]), 'Different CSS bytes between modes or workers')
          if (controls) {
            const control = await reference(sides, result, css)
            controls[i] ??= control
            assert.deepEqual(control, controls[i])
          }
        }
        assert.deepEqual(errors, [])
        const label = published ? 'published' : 'identity'
        record(`${label} ${mode} ${step.name}`, result.metrics)
      } catch (error) {
        const state = await page.evaluate(() => ({
          html: document.body.innerHTML,
          rules: Array.from(document.styleSheets, s => Array.from(s.cssRules, r => r.cssText)),
          resources: performance.getEntriesByType('resource').map(e => e.name),
        }))
        throw new Error(`identity ${mode}, step ${i} (${step.name}): ${errors.join(', ')} ${JSON.stringify(state)}`, { cause: error })
      }
    }
  } finally {
    await page.close()
  }

  const [[left, right]] = classes
  const moved = classes[3][1]
  assert.equal(new Set([left, right, moved]).size, 3, 'Each module and location needs its own class')
  assert.deepEqual(classes, ids.map(id => [left, scenarios[id].right === gem ? moved : right]),
    'A class may only change when its module moves')
  assert.ok(expected[5].equals(expected[0]), 'Moving back must restore the original CSS')
  if (published) {
    for (const id of ids) {
      const base = scenarios[id].right === gem ? 3 : 0
      assert.equal(releases[id].script, releases[base].script, 'CSS and asset edits must not change JS')
    }
    assert.deepEqual(releases[8], releases[3], 'Restored assets must restore all URLs')
    assert.deepEqual(releases[5], releases[0], 'Moving back must restore all URLs')
    return releases
  }
}

export async function withIdentityTools(run) {
  const dir = await mkdtemp(join(tmpdir(), 'flyrail-'))
  try {
    const library = buildRust(dir)
    // The repository's .woff2 fixtures are empty. Use the installed browser harness's actual
    // icon font in the temporary apps, without downloading or checking in a font.
    const require = createRequire(import.meta.resolve('playwright'))
    const core = dirname(require.resolve('playwright-core/package.json'))
    const fonts = glob('lib/vite/**/codicon*.ttf', { cwd: core })
    const { value: font } = await fonts.next()
    assert.ok(font, 'Playwright has no bundled Codicon font')
    return await run(dir, library, join(core, font))
  } finally {
    await rm(dir, { recursive: true, force: true })
  }
}

export async function identity(browser, samples, withWorker, record, parity = false) {
  return withIdentityTools(async (dir, library, font) => {
    const modes = ['separate', 'combined']
    const ids = parity ? [0, 1, 2, 3, 6, 7, 8, 4, 5] : [...steps.keys()]
    const trial = { ids, expected: [], controls: parity ? [] : null, record }
    const releases = {}
    for (let i = 0; i < samples; i++) {
      console.log(`Module identity ${i + 1}/${samples}`)
      const order = i % 2 ? modes.toReversed() : modes
      for (const mode of order) {
        await withWorker('identity', ({ origin }) => sequence(browser, origin, mode, trial),
          library, mode, font)
      }
      if (!parity) continue
      await serveRelease(withWorker, join(dir, `release-${i}`), library, font, ids, async origin => {
        for (const mode of order) {
          const files = await sequence(browser, origin, mode, trial, true)
          releases[mode] ??= files
          assert.deepEqual(files, releases[mode], 'Rebuilding in another checkout changed production URLs')
        }
      })
    }
    return { compiler: 'rust', modes, steps: ids.map(id => scenarios[id].name), ...(parity && { releases }) }
  })
}
