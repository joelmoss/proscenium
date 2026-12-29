import { createCard } from './card.js'

export function createGrid(products) {
  const element = document.createElement('ul')
  element.className = 'grid'

  // Cards are built once, then filtered and reordered.
  const cards = new Map(products.map((product) => [product.id, createCard(product)]))

  return {
    element,
    show: (results) => element.replaceChildren(...results.map(({ id }) => cards.get(id))),
  }
}
