import styles from './session.module.css'

const filter = document.querySelector('#available')
const sessions = document.getElementsByClassName(styles.session)
const slots = Array.from(sessions).flatMap(session => Array.from(session.querySelectorAll('button')))

function update() {
  for (const slot of slots) slot.hidden = filter.checked && slot.disabled
  document.querySelector('#total').value = `${slots.filter(slot => !slot.hidden).length} slots`
}

filter.addEventListener('change', update)
update()
performance.mark('ready')
