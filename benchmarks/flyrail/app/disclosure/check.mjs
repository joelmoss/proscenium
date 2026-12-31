import assert from 'node:assert/strict'

export default async function check(page) {
  const toggle = page.getByRole('button', { name: 'Delivery options' })
  const panel = page.locator('#delivery')
  const style = (locator, property) =>
    locator.evaluate((element, name) => getComputedStyle(element)[name], property)

  assert.equal(await page.getByRole('heading', { level: 1 }).textContent(), 'Delivery information')
  assert.equal(await toggle.getAttribute('aria-expanded'), 'false')
  assert.equal(await panel.isVisible(), false)
  assert.equal(await style(toggle, 'borderRadius'), '6px')
  assert.equal(await style(toggle, 'backgroundColor'), 'rgb(245, 247, 250)')

  await toggle.click()
  assert.equal(await toggle.getAttribute('aria-expanded'), 'true')
  assert.equal(await panel.isVisible(), true)
  assert.match(await panel.innerText(), /Express delivery arrives the next working day\./)
  assert.equal(await style(toggle, 'backgroundColor'), 'rgb(220, 238, 251)')
  assert.equal(await style(panel, 'borderLeftWidth'), '4px')

  await toggle.press('Enter')
  assert.equal(await toggle.getAttribute('aria-expanded'), 'false')
  assert.equal(await panel.isVisible(), false)

  assert.equal(await page.evaluate(() => performance.getEntriesByName('ready').length), 1)
}
