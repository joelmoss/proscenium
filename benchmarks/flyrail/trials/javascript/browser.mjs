// Benchmark only. Run each compiler's emitted modules, untouched and unbundled, in Chromium.
import assert from 'node:assert/strict'
import { once } from 'node:events'
import { readFile, readdir } from 'node:fs/promises'
import { createServer } from 'node:http'
import { createRequire } from 'node:module'
import { basename, join, resolve } from 'node:path'
import { build } from 'esbuild'
import { railsInputs } from '../minify/corpus.mjs'

const dir = import.meta.dirname
const root = resolve(dir, '../..')
const pages = ['counter', 'board']
const card = 'Design the billing export'
const vendors = {
  react: 'react', 'react/jsx-runtime': 'jsx-runtime', 'react-dom/client': 'react-dom', 'match-sorter': 'match-sorter',
}

// One split build, so that every entry shares a single React. esbuild gives a CommonJS entry only
// a default export, so name the others here.
async function bundleVendors() {
  const require = createRequire(import.meta.url)
  const { outputFiles } = await build({
    absWorkingDir: root, bundle: true, write: false, format: 'esm', target: 'esnext', splitting: true,
    entryPoints: Object.entries(vendors).map(([name, out]) => ({ in: `vendor:${name}`, out })),
    outdir: 'vendor', define: { 'process.env.NODE_ENV': '"production"' },
    plugins: [{
      name: 'vendor-entries',
      setup(builder) {
        builder.onResolve({ filter: /^vendor:/ }, ({ path }) => ({ path: path.slice(7), namespace: 'vendor' }))
        builder.onLoad({ filter: /.*/, namespace: 'vendor' }, ({ path }) => {
          const from = JSON.stringify(path)
          let contents = `export * from ${from}`
          if (path !== 'match-sorter') contents = `export { default, ${Object.keys(require(path)).join(', ')} } from ${from}`
          return { contents, resolveDir: root }
        })
      },
    }],
  })
  return Object.fromEntries(outputFiles.map(file => [`/vendor/${basename(file.path)}`, file.text]))
}

function documentFor(name, body) {
  const imports = Object.fromEntries(Object.entries(vendors).map(([path, out]) => [path, `/vendor/${out}.js`]))
  return `<!doctype html><html lang="en"><head><meta charset="utf-8">
    <link rel="stylesheet" href="/assets/${name}.css">
    <script type="importmap">${JSON.stringify({ imports })}</script>
    <script type="module" src="/app/${name}/index.jsx"></script></head><body>${body}</body></html>`
}

async function shared({ pages: inputs, suffixes }) {
  const scripts = { ...await bundleVendors(), '/assets/loader.js': await readFile(join(root, 'trials/loader.js'), 'utf8') }
  // Emitted code keeps its CSS Module imports. Answer them with the proxy, not with a table of the
  // names in the sheet, which would lose the board's priority_low.
  for (const [path, suffix] of Object.entries(suffixes)) {
    scripts[`/app/${path}`] = `import { classes } from '/assets/loader.js'; export default classes(${JSON.stringify(suffix)})`
  }
  const files = new Map(Object.entries(scripts).map(([path, body]) => [path, ['text/javascript', body]]))
  for (const name of pages) {
    files.set(`/${name}`, ['text/html', documentFor(name, inputs[name].body)])
    files.set(`/assets/${name}.css`, ['text/css', inputs[name].css])
  }
  return files
}

async function serve(files, run) {
  let emitted
  const server = createServer((request, response) => {
    const { pathname } = new URL(request.url, 'http://localhost')
    const file = emitted.get(pathname) ?? files.get(pathname)
    if (!file) {
      response.writeHead(pathname === '/favicon.ico' ? 204 : 404).end()
      return
    }
    const [type, body] = file
    response.writeHead(200, { 'content-type': `${type}; charset=utf-8`, 'cache-control': 'no-store' }).end(body)
  })
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  try {
    return await run(`http://127.0.0.1:${server.address().port}`, variant => {
      emitted = new Map(Object.entries(variant).map(([path, body]) => [`/app/${path}`, ['text/javascript', body]]))
    })
  } finally {
    server.close()
    server.closeAllConnections()
  }
}

// Every class React rendered must be a module's name plus that module's suffix.
async function inspectClasses(page, name, suffixes) {
  const scopes = Object.entries(suffixes).filter(([path]) => path.startsWith(`${name}/`)).map(([, suffix]) => suffix)
  const classes = await page.locator('#root').evaluate(node =>
    [...new Set([...node.querySelectorAll('[class]')].flatMap(child => [...child.classList]))])
  assert.ok(classes.length, `${name}: no classes`)
  for (const value of classes) {
    assert.ok(!value.startsWith('undefined') && scopes.some(s => value.endsWith(s) && value !== s), `${name}: unscoped class ${value}`)
  }
  if (name !== 'board') return classes.length

  const suffix = suffixes['board/Badge.module.css']
  for (const priority of ['low', 'medium', 'high']) {
    const badges = await page.locator('li').getByText(priority, { exact: true })
      .evaluateAll(nodes => nodes.map(node => [...node.classList]))
    assert.ok(badges.length, `No ${priority} badges`)
    for (const badge of badges) assert.deepEqual(badge, [`badge${suffix}`, `priority_${priority}${suffix}`])
  }
  return classes.length
}

// The fixture check makes the first click. Compare browser timestamps rather than interrupt it.
async function inspectLazy(page, suffixes) {
  const { clicked, requested } = await page.evaluate(() => ({
    clicked: performance.getEntriesByName('card-click')[0].startTime,
    requested: ['Details.jsx', 'Details.module.css'].map(file => performance.getEntriesByType('resource')
      .filter(entry => entry.name.endsWith(`/app/board/${file}`)).map(entry => entry.startTime)),
  }))
  for (const times of requested) {
    assert.equal(times.length, 1, 'Details must load once')
    assert.ok(times[0] >= clicked, `Details loaded ${clicked - times[0]} ms before the click`)
  }
  // The check closes the panel, so open it again to see its own names.
  await page.getByRole('button', { name: card }).click()
  const details = page.getByRole('complementary', { name: 'Task details' })
  assert.deepEqual(await details.evaluate(node => [...node.classList]), [`details${suffixes['board/Details.module.css']}`])
}

async function visit(browser, origin, name, suffixes, expected) {
  const { default: check } = await import(`../../app/${name}/check.mjs`)
  const page = await browser.newPage()
  page.setDefaultTimeout(8000)
  const errors = []
  const requests = []
  page.on('pageerror', error => errors.push(error.message))
  page.on('console', message => { if (message.type() === 'error') errors.push(message.text()) })
  page.on('requestfailed', request => errors.push(`${request.url()}: ${request.failure().errorText}`))
  page.on('request', request => requests.push(new URL(request.url()).pathname))
  page.on('response', response => {
    if (response.status() >= 400) errors.push(`${response.url()}: ${response.status()}`)
  })
  try {
    if (name === 'board') {
      await page.addInitScript(title => addEventListener('click', ({ target }) => {
        if (target.closest('button')?.textContent.includes(title)) performance.mark('card-click')
      }, true), card)
    }
    await page.goto(`${origin}/${name}`)
    await page.waitForFunction(() => performance.getEntriesByName('ready').length > 0)
    const classes = await inspectClasses(page, name, suffixes)
    await check(page)
    if (name === 'board') await inspectLazy(page, suffixes)
    assert.deepEqual(errors, [])
    // Proves that the page ran every emitted module, each from its own URL.
    const modules = requests.filter(path => /^\/app\/.*\.jsx?$/.test(path)).sort()
    assert.deepEqual(modules, expected.map(path => `/app/${path}`))
    assert.deepEqual(requests.filter(path => path.startsWith('/assets/') && path.endsWith('.css')), [`/assets/${name}.css`])
    if (name === 'counter') {
      const result = await page.evaluate(async () => (await import('/app/expressions.jsx')).default)
      assert.deepEqual(result, ['x', 'y', 'data', 'first & second', '✓', 'outer', 'inner', '$jsx', 'value'])
    }
    return { modules: modules.length, requests: requests.length, classes }
  } catch (cause) {
    throw new Error(`${name}: ${errors.join(', ') || cause.message}`, { cause })
  } finally {
    await page.close()
  }
}

export async function verify(browser, variants) {
  assert.ok(variants.length, 'No variants')
  const expected = {}
  for (const name of pages) {
    const files = await readdir(join(root, 'app', name))
    expected[name] = files.filter(file => /\.jsx?$/.test(file)).map(file => `${name}/${file}`).sort()
    for (const { label, files: emitted } of variants) {
      for (const path of expected[name]) assert.equal(typeof emitted[path], 'string', `${label}: missing ${path}`)
    }
  }
  const inputs = await railsInputs()
  return serve(await shared(inputs), async (origin, select) => {
    const results = []
    for (const { label, files } of variants) {
      select(files)
      const result = { label, bytes: 0, pages: {} }
      for (const name of pages) {
        for (const path of expected[name]) result.bytes += Buffer.byteLength(files[path])
        try {
          result.pages[name] = await visit(browser, origin, name, inputs.suffixes, expected[name])
        } catch (cause) {
          throw new Error(`${label} / ${cause.message}`, { cause })
        }
      }
      results.push(result)
    }
    return { chromium: browser.version(), checks: results.length * pages.length, variants: results }
  })
}
