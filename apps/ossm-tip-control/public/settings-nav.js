const groups = [
  ['Machine', [
    ['comfort', 'Comfortgrenzen', 'M12 3 4 6v5q0 6 8 10 8-4 8-10V6Z M9 12l2 2 4-5'],
    ['behavior', 'Gedrag & wachtrij', 'M4 6h5m4 0h7M4 12h10m4 0h2M4 18h2m4 0h10 M9 4v4h4V4zM14 10v4h4v-4zM6 16v4h4v-4z'],
  ]],
  ['Interactie', [
    ['tips', 'Tipmenu', 'M8 6h13M8 12h13M8 18h13M3 6h1M3 12h1M3 18h1'],
    ['goals', 'Tipdoelen', 'M21 12a9 9 0 1 1-9-9M17 12a5 5 0 1 1-5-5M12 12 21 3m-4 0v4h4'],
    ['links', 'Kijkerslinks', 'M10 14l4-4M9 8l3-3a5 5 0 0 1 7 7l-3 3M15 16l-3 3a5 5 0 0 1-7-7l3-3'],
  ]],
  ['Stream', [
    ['sites', 'Sites', 'M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0M3 12h18M12 3q-8 9 0 18 8-9 0-18'],
    ['overlay', 'OBS-overlay', 'M3 4h18v13H3zM12 17v3m-4 0h8'],
  ]],
];

export function setupNavigation(stopPreview) {
  const nav = document.getElementById('categories');
  const picker = document.getElementById('category');
  const pages = new Map();
  let active;
  function select(key) {
    if (!pages.has(key) || active === key) return;
    if (active === 'comfort') stopPreview();
    active = key;
    picker.value = key;
    for (const [id, { section, button }] of pages) {
      section.hidden = id !== key;
      if (id === key) button.setAttribute('aria-current', 'page');
      else button.removeAttribute('aria-current');
    }
    const url = new URL(location.href);
    url.searchParams.set('section', key);
    history.replaceState(null, '', url);
    window.scrollTo(0, 0);
  }
  for (const [title, items] of groups) {
    const label = document.createElement('strong');
    label.textContent = title;
    nav.append(label);
    const group = document.createElement('optgroup');
    group.label = title;
    picker.append(group);
    for (const [key, name, icon] of items) {
      const section = document.getElementById('page-' + key);
      const button = document.createElement('button');
      button.innerHTML = `<svg viewBox="0 0 24 24" aria-hidden="true"><path d="${icon}"/></svg>${name}`;
      button.setAttribute('aria-controls', section.id);
      button.onclick = () => select(key);
      nav.append(button);
      group.append(new Option(name, key));
      pages.set(key, { section, button });
    }
  }
  picker.onchange = () => select(picker.value);
  const initial = new URLSearchParams(location.search).get('section');
  select(pages.has(initial) ? initial : 'comfort');

  return function showError(message) {
    if (message.startsWith('Tipmenu')) {
      select('tips');
      const index = Number(message.match(/regel (\d+)/)?.[1]) - 1;
      const item = document.getElementById('menu').children[index];
      if (item) { item.open = true; item.scrollIntoView({ block: 'center' }); }
    } else if (message.startsWith('Goal')) select('goals');
    else if (message.startsWith('Rustpatroon')) select('behavior');
    else if (message.startsWith('Comfort')) select('comfort');
  };
}
