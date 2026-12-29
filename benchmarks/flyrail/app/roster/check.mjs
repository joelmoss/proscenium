import assert from 'node:assert/strict'

export default async function check(page) {
  const sessions = page.locator('article')
  assert.equal(await sessions.count(), 12)
  assert.equal(await page.locator('output').textContent(), '48 slots')
  assert.equal(await page.locator('h2').first().evaluate(el => getComputedStyle(el).color), 'rgb(0, 128, 0)')
  const styles = await sessions.evaluateAll(rows => rows.map(row => {
    const button = row.querySelector('button')
    return [button.className, getComputedStyle(button).borderRadius]
  }))
  assert.equal(new Set(styles.map(([name]) => name)).size, 12)
  assert.ok(styles.every(([, radius]) => radius === '7px'))
  await page.getByLabel('Available seats only').check()
  assert.equal(await page.locator('button:visible').count(), 36)
  assert.equal(await page.locator('output').textContent(), '36 slots')
}
