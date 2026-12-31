// The trial replaces default CSS imports, not the JS component or its React state.
export function classes(suffix) {
  return new Proxy({}, {
    get(target, key, receiver) {
      if (key in target || typeof key === 'symbol') return Reflect.get(target, key, receiver)
      return key + suffix
    },
  })
}

// The eager links precede the module script. For the board, Badge is already covered and
// Details belongs after it. Reserve the missing link before waiting, even on concurrent opens.
const sheets = new Map()
for (const link of document.querySelectorAll('link[data-flyrail]')) {
  for (const path of link.dataset.flyrail.split(' ')) {
    if (!link.sheet) throw new Error(`Missing ${path}`)
    sheets.set(path, Promise.resolve())
  }
}

function register(path) {
  if (sheets.has(path)) return sheets.get(path)
  const link = document.createElement('link')
  link.rel = 'stylesheet'
  link.href = path
  link.dataset.flyrail = path
  const ready = new Promise((resolve, reject) => {
    link.onload = () => resolve()
    link.onerror = () => {
      sheets.delete(path)
      link.remove()
      reject(new Error(`Failed to load ${path}`))
    }
  })
  sheets.set(path, ready)
  document.head.append(link)
  return ready
}

export async function load(paths, evaluate) {
  await Promise.all(paths.map(register))
  return evaluate()
}
