import { formatPrice } from './format.js'

const template = document.createElement('template')
template.innerHTML = `
  <li class="slot">
    <article class="card">
      <div class="media"></div>
      <h2></h2>
      <div class="details">
        <p class="description"></p>
        <p class="rating"></p>
        <p class="price"><span class="current"></span></p>
      </div>
      <footer><button class="control" type="button">Add to basket</button></footer>
    </article>
  </li>
`

export function createCard(product) {
  const slot = template.content.firstElementChild.cloneNode(true)
  const find = (selector) => slot.querySelector(selector)

  find('.card').style.setProperty('--swatch', product.colour)
  find('h2').textContent = product.name
  find('.description').textContent = product.description
  find('.rating').textContent = `Rated ${product.rating.toFixed(1)} out of 5`
  find('.current').textContent = formatPrice(product.price)

  if (product.previousPrice) {
    const previous = document.createElement('s')
    previous.textContent = formatPrice(product.previousPrice)
    find('.price').append(' ', previous)
  }

  const button = find('button')
  button.dataset.product = product.id
  if (product.stock === 0) {
    button.disabled = true
    button.textContent = 'Sold out'
  }
  button.setAttribute('aria-label', `${button.textContent}: ${product.name}`)

  return slot
}
