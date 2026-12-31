const root = document.getElementById('root')

root.innerHTML = `
  <h1>Delivery information</h1>
  <button class="toggle" type="button" aria-expanded="false" aria-controls="delivery">
    Delivery options
  </button>
  <div class="panel" id="delivery" hidden>
    <p>Standard delivery takes three to five working days.</p>
    <p>Express delivery arrives the next working day.</p>
  </div>
`

const toggle = root.querySelector('.toggle')
const panel = root.querySelector('.panel')

toggle.addEventListener('click', () => {
  panel.hidden = !panel.hidden
  toggle.setAttribute('aria-expanded', String(!panel.hidden))
})

performance.mark('ready')
