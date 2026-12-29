import products from './products.json'
import { createBasket } from './basket.js'
import { createGrid } from './grid.js'
import { createSearch } from './search.js'
import { createToolbar } from './toolbar.js'

const search = createSearch(products)
const grid = createGrid(products)
const basket = createBasket(products)

const toolbar = createToolbar({
  categories: [...new Set(products.map((product) => product.category))],
  onChange: update,
})

function update(query) {
  const results = search(query)
  grid.show(results)
  toolbar.showCount(results.length)
}

grid.element.addEventListener('click', ({ target }) => {
  const button = target.closest('button[data-product]')
  if (button) basket.add(Number(button.dataset.product))
})

const header = document.createElement('header')
header.className = 'masthead'
header.innerHTML = '<h1>Home and garden</h1>'
header.append(basket.element)

update(toolbar.query())
document.getElementById('root').append(header, toolbar.element, grid.element)

performance.mark('ready')
