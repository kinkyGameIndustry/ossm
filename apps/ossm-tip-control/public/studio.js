import { token } from './client.js';

const source = document.getElementById('obs-source');
source.innerHTML = `
  <label for="obs-url">URL voor OBS · Browserbron</label>
  <p>Voeg in OBS een bron van het type <strong>Browser</strong> toe. Plak de volledige URL en stel de grootte in op <strong>1920 × 1080</strong>.</p>
  <div class="small-buttons">
    <textarea id="obs-url" readonly rows="2" spellcheck="false" aria-describedby="obs-note"></textarea>
    <button class="primary" id="obs-copy">OBS-URL kopiëren</button>
  </div>
  <p id="obs-note">Privé · Deze URL bevat je toegangscode. Deel hem nooit met kijkers.</p>
  <span role="status" id="obs-feedback"></span>`;
const field = document.getElementById('obs-url');
const copy = document.getElementById('obs-copy');
const feedback = document.getElementById('obs-feedback');
const url = new URL('/overlay.html', location.origin);
url.hash = new URLSearchParams({ token });
field.value = token ? url.href : 'Open het paneel via de link uit de terminal.';
field.onclick = () => field.select();
copy.disabled = !token;
copy.onclick = async () => {
  try {
    await navigator.clipboard.writeText(field.value);
    feedback.textContent = 'Gekopieerd. Plak de URL in OBS.';
  } catch {
    field.focus();
    field.select();
    feedback.textContent = 'De URL is geselecteerd. Kopieer met ⌘C of Ctrl+C.';
  }
};

const descriptions = {
  'btn-pause': 'Pauzeert de machine en de timers. Nieuwe tips blijven binnenkomen. Sneltoets buiten invoervelden: spatie.',
  'btn-stop': 'Zet de motor uit. Bij de volgende start kalibreert de machine opnieuw. Sneltoets buiten invoervelden: Esc.',
  'btn-resume': 'Opent de bevestiging om te starten of te hervatten. Bij kalibratie beweegt de OSSM.',
  'btn-skip': 'Slaat de huidige actie over. Een kijkersbeurt verhuist met de resterende tijd naar het einde van de wachtrij.',
  'btn-clear': 'Verwijdert wachtende acties na bevestiging.',
  'btn-reset-goals': 'Zet na bevestiging de voortgang van de tipdoelen terug op nul.',
  'obs-copy': 'Kopieert de volledige privélink voor het URL-veld van je OBS-browserbron.',
  'settings-link': 'Stel comfortgrenzen, tipacties, kijkerslinks en de OBS-overlay in.',
  back: 'Ga terug naar de bediening. Sla je wijzigingen eerst op.',
  save: 'Slaat alle categorieën samen op. De wijzigingen zijn meteen actief.',
  reset: 'Verwerpt na bevestiging alle wijzigingen sinds de laatste keer opslaan.',
  'add-item': 'Voeg een nieuw tokenbereik toe voor een patroon of kijkersbeurt.',
  'add-goal': 'Voeg een volgend tipdoel toe, eventueel met een beloning.',
  'depth-select-min': 'Selecteert de minimale diepte. Bij een actieve dieptetest beweegt de OSSM naar dit punt.',
  'depth-select-max': 'Selecteert de maximale diepte. Bij een actieve dieptetest beweegt de OSSM naar dit punt.',
  'control-approve': 'Maakt een privélink aan en zet de kijker in de wachtrij.',
  'control-refuse': 'Wijst de aanvraag af. De kijker krijgt geen link.',
  'control-revoke': 'Beëindigt de kijkersbeurt en maakt de privélink ongeldig.',
  'page-comfort': 'Begrens snelheid, diepte en slag. Hier vind je ook de live dieptetest.',
  'page-behavior': 'Kies hoe de OSSM reageert op pauzes en een lege wachtrij.',
  'page-tips': 'Koppel tokenbedragen aan patronen, duur en kijkersbediening.',
  'page-goals': 'Stel een doelbedrag en een eventuele beloning in.',
  'page-links': 'Kies wie mag bedienen, welke patronen beschikbaar zijn en hoe lang links gelden.',
  'page-sites': 'Bepaal per platform hoeveel punten een token waard is.',
  'page-overlay': 'Kopieer de OBS-URL en kies welke informatie in beeld komt.',
};

function describe(button) {
  if (button.id === 'share-toggle') return button.classList.contains('primary')
    ? 'Maak de kijkersserver tijdelijk bereikbaar via Cloudflare. Je paneel blijft lokaal.'
    : 'Sluit de tijdelijke verbinding en trek alle goedgekeurde kijkerslinks in.';
  if (button.hasAttribute('data-tokens') || button.closest('#tip-form')) return 'Simuleert een tip zonder betaling. Dit kan de echte machine bewegen.';
  if (button.closest('#code-form')) return 'Vraagt bediening aan met de zescijferige code van de huidige machinestart.';
  if (button.hasAttribute('data-copy')) return 'Kopieert een persoonlijke link. Stuur deze alleen naar de juiste kijker.';
  if (button.matches('.remove')) return 'Verwijdert dit onderdeel. Sla op om de wijziging toe te passen.';
  if (button.value === 'cancel') return 'Sluit dit venster zonder te starten.';
  if (button.value === 'confirm') return 'Bevestigt de start. De machine kan direct bewegen.';
  return descriptions[button.id || button.dataset.c || button.getAttribute('aria-controls')];
}

const tip = document.createElement('div');
tip.id = 'button-help';
tip.setAttribute('role', 'tooltip');
tip.popover = 'manual';
document.body.append(tip);
let current, timer;
function hide() {
  clearTimeout(timer);
  if (!current) return;
  if (current.getAttribute('aria-describedby') === tip.id) current.removeAttribute('aria-describedby');
  current = null;
  tip.hidePopover();
}
function schedule(button) {
  if (current === button) return;
  hide();
  const help = describe(button);
  if (!help) return;
  current = button;
  timer = setTimeout(() => {
    if (!button.getClientRects().length) return hide();
    (button.closest('dialog') || document.body).append(tip);
    tip.textContent = help;
    button.setAttribute('aria-describedby', tip.id);
    tip.showPopover();
    const rect = button.getBoundingClientRect();
    const x = rect.left + (rect.width - tip.offsetWidth) / 2;
    tip.style.left = Math.max(10, Math.min(x, innerWidth - tip.offsetWidth - 10)) + 'px';
    tip.style.top = (rect.top > tip.offsetHeight + 14 ? rect.top - tip.offsetHeight - 8 : rect.bottom + 8) + 'px';
  }, 2000);
}
for (const event of ['pointerover', 'focusin']) {
  document.addEventListener(event, e => {
    const button = e.target.closest('button, #back, #settings-link');
    if (button && (event === 'focusin' ? button.matches(':focus-visible') : e.pointerType === 'mouse')) schedule(button);
  });
}
for (const event of ['pointerout', 'focusout']) {
  document.addEventListener(event, e => {
    if (current?.contains(e.target) && !current.contains(e.relatedTarget)) hide();
  });
}
for (const event of ['click', 'keydown', 'resize', 'blur']) window.addEventListener(event, hide);
window.addEventListener('scroll', () => {
  if (tip.matches(':popover-open') || !current?.matches(':hover')) hide();
});
