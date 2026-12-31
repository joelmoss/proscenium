import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { once } from 'node:events'
import { join } from 'node:path'
import { text } from 'node:stream/consumers'

export async function publish(root, backend, run, environment = 'production', flags = []) {
  const child = spawn('bundle', ['exec', 'ruby', join(import.meta.dirname, 'production.rb'), backend, root, ...flags], {
    env: { ...process.env, RAILS_ENV: environment }, stdio: ['pipe', 'ignore', 'inherit', 'pipe']
  })
  const exited = once(child, 'exit')
  try {
    const { port, ...metrics } = JSON.parse(await text(child.stdio[3]))
    return await run(`http://127.0.0.1:${port}`, metrics)
  } finally {
    child.stdin.end()
    assert.equal((await exited)[0], 0)
  }
}
