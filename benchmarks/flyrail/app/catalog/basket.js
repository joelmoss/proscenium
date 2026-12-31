import { formatCount, formatPrice } from './format.js'

export function createBasket(products) {
  const prices = new Map(products.map(({ id, price }) => [id, price]))
  const element = document.createElement('output')
  element.className = 'basket'
  let count = 0
  let total = 0

  const render = () => {
    element.textContent = `Basket: ${formatCount(count, 'item')}, ${formatPrice(total)}`
  }
  render()

  return {
    element,
    add: (id) => {
      count += 1
      total += prices.get(id)
      render()
    },
  }
}
