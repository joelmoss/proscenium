// Real HTTPS requests so that Chromium, not a route interceptor, owns its HTTP cache.
import { execFileSync } from 'node:child_process'
import { once } from 'node:events'
import { readFileSync } from 'node:fs'
import { createSecureServer } from 'node:http2'
import { join } from 'node:path'
import { chromium } from 'playwright'

export async function serve(base, run) {
  execFileSync('openssl', ['req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-subj', '/CN=localhost', '-days', '1', '-keyout', 'key', '-out', 'cert'], { cwd: base, stdio: 'pipe' })
  const server = createSecureServer({
    key: readFileSync(join(base, 'key')), cert: readFileSync(join(base, 'cert')),
    settings: { maxConcurrentStreams: 64 }
  })
  let current
  let stats
  const select = variant => {
    current = variant
    stats = { requests: 0, bytes: 0 }
    return stats
  }
  server.on('request', (req, res) => {
    const document = req.url.startsWith('/?')
    const data = document ? current.html : current.assets.get(req.url)
    if (!data) return res.writeHead(404).end()
    if (!document) stats.requests++
    stats.bytes += data.length
    res.writeHead(200, { 'content-type': document ? 'text/html' : 'text/javascript', 'content-encoding': 'gzip',
      'cache-control': document ? 'no-store' : 'public,max-age=31536000,immutable' })
    res.end(data)
  })
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  const origin = `https://127.0.0.1:${server.address().port}`
  let browser
  try {
    browser = await chromium.launch()
    await run({ browser, origin, select })
  } finally {
    await browser?.close()
    server.close()
  }
}

export async function coldPage(browser, latency) {
  const page = await browser.newPage({ ignoreHTTPSErrors: true })
  const cdp = await page.context().newCDPSession(page)
  await cdp.send('Network.enable')
  await cdp.send('Network.emulateNetworkConditions', { offline: false, latency, downloadThroughput: 2500000, uploadThroughput: 1250000 })
  return page
}
