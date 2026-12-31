import styles from './flyrail/button.module.css'

const button = document.querySelector('button')
const status = document.querySelector('[role=status]')
button.classList.add(styles.action)
button.disabled = false
button.addEventListener('click', async () => {
  button.disabled = true
  status.textContent = 'Loading details…'
  try {
    const { default: details } = await import('./flyrail/details.json')
    status.textContent = details.message
  } catch {
    status.textContent = 'Could not load details. Reload the page to try again.'
  }
})
