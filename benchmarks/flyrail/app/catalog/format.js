const currency = new Intl.NumberFormat('en-GB', { style: 'currency', currency: 'GBP' })

export const formatPrice = (pence) => currency.format(pence / 100)

export const formatCount = (count, noun) => `${count} ${noun}${count === 1 ? '' : 's'}`
