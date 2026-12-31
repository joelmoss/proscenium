import assert from 'node:assert/strict'

const style = (locator, property) =>
  locator.evaluate((element, name) => getComputedStyle(element)[name], property)

const columnCount = async (locator) =>
  (await style(locator, 'gridTemplateColumns')).split(' ').length

export default async function check(page) {
  const cards = page.locator('.card')
  const names = page.locator('.card h2')
  const count = page.getByRole('status').filter({ hasText: /product/ })
  const search = page.getByRole('searchbox', { name: 'Search' })

  assert.equal(await page.getByRole('heading', { level: 1 }).textContent(), 'Home and garden')
  assert.equal(await cards.count(), 48)
  assert.equal(await count.textContent(), '48 products')
  assert.equal(await names.first().textContent(), 'Arc desk lamp')
  assert.equal(await cards.first().locator('.current').textContent(), '£49.00')

  await checkStyles(page, cards, search)
  await checkResponsiveCards(page, cards)

  await search.fill('lamp')
  await page.getByLabel('Sort by').selectOption('price-asc')
  assert.deepEqual(await names.allTextContents(), [
    'Clip lamp',
    'Arc desk lamp',
    'Reading floor lamp',
  ])
  assert.equal(await count.textContent(), '3 products')

  await page.getByRole('button', { name: 'Add to basket: Clip lamp' }).click()
  assert.equal(await page.locator('.basket').textContent(), 'Basket: 1 item, £24.00')

  await search.fill('')
  await page.getByLabel('Category').selectOption('Lighting')
  await page.getByLabel('In stock only').check()
  assert.equal(await count.textContent(), '7 products')
  assert.equal(await names.first().textContent(), 'Motion night light')
  assert.equal(await style(page.locator('.toggle'), 'color'), 'rgb(11, 105, 163)')

  assert.equal(await page.evaluate(() => performance.getEntriesByName('ready').length), 1)
}

async function checkStyles(page, cards, search) {
  // From the shared mixin.
  assert.equal(await style(search, 'borderRadius'), '7px')
  assert.equal(await style(search, 'paddingLeft'), '8px')

  // From layered imports, custom properties and :has().
  assert.equal(await style(page.locator('body'), 'backgroundColor'), 'rgb(245, 247, 250)')
  assert.equal(await style(cards.first(), 'borderTopColor'), 'rgb(154, 165, 177)')
  assert.equal(await style(cards.nth(1), 'borderTopColor'), 'rgb(171, 9, 30)')
  const swatch = cards.first().locator('.media')
  assert.equal(await style(swatch, 'backgroundColor'), 'rgb(233, 185, 73)')
}

async function checkResponsiveCards(page, cards) {
  const viewport = page.viewportSize()

  try {
    await page.setViewportSize({ width: 1280, height: 720 })
    assert.equal(await columnCount(page.locator('.grid')), 4)
    assert.equal(await columnCount(cards.first()), 1)

    // One column of wide cards, so each card's container query applies.
    await page.setViewportSize({ width: 480, height: 720 })
    assert.equal(await columnCount(page.locator('.grid')), 1)
    assert.equal(await columnCount(cards.first()), 2)
  } finally {
    if (viewport) await page.setViewportSize(viewport)
  }
}
