// Feed the two actual middleware responses over stdin. Never publish application sources.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { gzipSync } from 'node:zlib'
import { transformSync } from 'esbuild'
import { chromium } from 'playwright'

const { proscenium, warm } = JSON.parse(readFileSync(0, 'utf8'))
const size = text => ({ bytes: Buffer.byteLength(text), gzip: gzipSync(text, { level: 9 }).length })
function measure(code) {
  const compact = options => size(transformSync(code, {
    format: 'esm', legalComments: 'none', ...options
  }).code)
  return { served: size(code), whitespace: compact({ minifyWhitespace: true }),
    identifiers: compact({ minifyWhitespace: true, minifyIdentifiers: true }),
    minified: compact({ minify: true }), shaken: compact({ minify: true, treeShaking: true }) }
}

async function exercise(browser, code) {
  const page = await browser.newPage({ serviceWorkers: 'block' })
  const errors = []
  page.on('pageerror', error => errors.push(error.stack?.slice(0, 350) ?? error.name))
  const origin = 'https://flyrail.invalid'
  await page.route('**/*', route => {
    switch (route.request().url()) {
      case `${origin}/`: return route.fulfill({ contentType: 'text/html', body: `<!doctype html>
        <link rel="icon" href="data:,"><script type="module" src="/entry.js"></script>
        <button data-tippy-content="First">A</button><button data-tippy-content="Second">B</button>
        <button>Plain</button>` })
      case `${origin}/entry.js`: return route.fulfill({ contentType: 'text/javascript', body: code })
      default: return route.abort()
    }
  })
  page.setDefaultTimeout(3000)
  try {
    await page.goto(origin)
    assert.deepEqual(errors, [])
    const buttons = page.locator('button')
    const tip = page.getByRole('tooltip')
    const observed = []
    for (const [index, action, label] of [[0, 'hover', 'First'], [1, 'focus', 'Second']]) {
      const button = buttons.nth(index)
      await button[action]()
      await tip.waitFor({ state: 'visible' }).catch(async error => {
        console.error(code === warm ? 'Flyrail' : 'Proscenium', action, errors,
          await page.evaluate(() => [...document.querySelectorAll('button')].map(b => !!b._tippy)))
        throw error
      })
      assert.equal(await tip.textContent(), label)
      await page.waitForFunction(i => document.querySelectorAll('button')[i].hasAttribute('aria-describedby'), index)
      assert.equal(await button.getAttribute('aria-describedby'), await tip.locator('..').getAttribute('id'))
      observed.push([action, label, await tip.getAttribute('data-placement')])
      if (action === 'hover') await page.mouse.move(400, 400)
      else await button.blur()
      await tip.waitFor({ state: 'detached' })
    }
    await buttons.nth(2).focus()
    assert.equal(await tip.count(), 0)
    assert.deepEqual(errors, [])
    return observed
  } finally { await page.close() }
}

const browser = await chromium.launch()
try {
  const reference = await exercise(browser, proscenium)
  const candidate = await exercise(browser, warm)
  assert.deepEqual(candidate, reference)
  // Diagnostic only: never execute the variant that discards observable function names.
  const boundary = warm.indexOf('\n')
  const preamble = warm.slice(0, boundary)
  assert.match(preamble, /Object\.defineProperty\(.*'name'/)
  const withoutPreamble = measure(warm.slice(boundary)).minified
  console.log(JSON.stringify({ chromium: browser.version(), observed: candidate,
    proscenium: measure(proscenium), flyrail: measure(warm),
    preamble: size(preamble), withoutPreamble }))
} finally { await browser.close() }
