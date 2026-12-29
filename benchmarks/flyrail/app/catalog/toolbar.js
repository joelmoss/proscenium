import { formatCount } from './format.js'

export function createToolbar({ categories, onChange }) {
  const form = document.createElement('form')
  form.className = 'toolbar'
  form.setAttribute('role', 'search')
  form.innerHTML = `
    <label>Search <input class="control" type="search" name="text"></label>
    <label>Category
      <select class="control" name="category"><option value="">All categories</option></select>
    </label>
    <label>Sort by
      <select class="control" name="sort">
        <option value="featured">Featured</option>
        <option value="price-asc">Price: low to high</option>
        <option value="price-desc">Price: high to low</option>
        <option value="rating">Highest rated</option>
        <option value="name">Name</option>
      </select>
    </label>
    <label class="toggle"><input type="checkbox" name="inStock"> In stock only</label>
    <p class="count" role="status"></p>
  `

  const { text, category, sort, inStock } = form.elements
  const count = form.querySelector('.count')
  category.append(...categories.map((name) => new Option(name)))

  const query = () => ({
    text: text.value.trim(),
    category: category.value,
    sort: sort.value,
    inStock: inStock.checked,
  })

  form.addEventListener('input', () => onChange(query()))
  form.addEventListener('submit', (event) => event.preventDefault())

  return {
    element: form,
    query,
    showCount: (total) => {
      count.textContent = formatCount(total, 'product')
    },
  }
}
