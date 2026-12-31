const comparators = {
  'price-asc': (a, b) => a.price - b.price,
  'price-desc': (a, b) => b.price - a.price,
  rating: (a, b) => b.rating - a.rating,
  name: (a, b) => a.name.localeCompare(b.name, 'en'),
}

export function createSearch(products) {
  const entries = products.map((product) => ({
    product,
    text: `${product.name} ${product.category} ${product.description}`.toLowerCase(),
  }))

  return ({ text, category, inStock, sort }) => {
    const terms = text.toLowerCase().split(/\s+/)
    const results = []

    for (const entry of entries) {
      const { product } = entry
      if (category && product.category !== category) continue
      if (inStock && product.stock === 0) continue
      if (terms.every((term) => entry.text.includes(term))) results.push(product)
    }

    // The "featured" order has no comparator: it is the order of the data.
    const comparator = comparators[sort]
    return comparator ? results.sort(comparator) : results
  }
}
