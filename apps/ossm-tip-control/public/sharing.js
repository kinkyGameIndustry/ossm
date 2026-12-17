import { post, token } from './client.js';

const button = document.getElementById('share-toggle');
const state = document.getElementById('share-state');
let running = false;
let busy = false;

async function refresh() {
  const { running: active, url, message, local } = await post('tunnel');
  running = active;
  button.textContent = active ? 'Tunnel stoppen' : 'Testtunnel starten';
  button.classList.toggle('primary', !active);
  document.getElementById('sharing').dataset.active = Boolean(url);
  state.textContent = message || (url ? 'Tijdelijk delen via ' + new URL(url).hostname
    : active ? 'Cloudflare maakt een adres aan…' : local ? 'Alleen op deze computer' : 'Eigen adres uit Instellingen');
  button.disabled = false;
}
async function update(toggle = false) {
  if (busy || !token) return;
  busy = true;
  try {
    if (toggle) {
      button.disabled = true;
      await post(running ? 'tunnel-stop' : 'tunnel-start');
    }
    await refresh();
  } catch (error) {
    state.textContent = error.message;
    button.disabled = !toggle;
  } finally {
    busy = false;
  }
}
button.onclick = () => {
  if (running ? confirm('Tunnel stoppen en alle goedgekeurde kijkerslinks intrekken?')
    : confirm('De kijkersserver tijdelijk openbaar maken via Cloudflare? Iedereen met een geldige privélink kan die als eerste openen.')) update(true);
};
update();
setInterval(() => { if (!document.hidden) update(); }, 3000);
window.addEventListener('focus', () => update());
