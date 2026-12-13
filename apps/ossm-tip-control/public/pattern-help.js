// Shared by settings and the self-contained viewer page. Previewing never sends input.
(() => {
  let active;
  function close() {
    active?.querySelector('.pattern-info').setAttribute('aria-expanded', 'false');
    active?.querySelector('.pattern-tip').hidePopover();
    active = null;
  }

  function show(option) {
    if (active === option) return;
    close();
    active = option;
    const button = option.querySelector('.pattern-info');
    const tip = option.querySelector('.pattern-tip');
    button.setAttribute('aria-expanded', 'true');
    tip.popover = 'manual';
    if (!tip.dataset.ready) {
      tip.dataset.ready = 'true';
      const title = document.createElement('strong');
      title.textContent = button.getAttribute('aria-label').replace(/^Voorbeeld van /, '');
      tip.prepend(title);
      const svg = tip.querySelector('svg');
      if (svg) {
        const points = svg.querySelector('polyline').getAttribute('points').trim().split(/\s+/).map(point => point.split(',').map(Number));
        const ns = svg.namespaceURI;
        const machine = document.createElementNS(ns, 'svg');
        machine.setAttribute('viewBox', '0 0 220 54');
        machine.setAttribute('role', 'img');
        machine.setAttribute('aria-label', 'Voorbeeld van de beweging van de machine');
        const rail = document.createElementNS(ns, 'rect');
        for (const [key, value] of Object.entries({ x: 8, y: 22, width: 204, height: 10, rx: 5, fill: 'currentColor', opacity: '.15' })) rail.setAttribute(key, value);
        const housing = document.createElementNS(ns, 'rect');
        for (const [key, value] of Object.entries({ x: 8, y: 13, width: 28, height: 28, rx: 7, fill: 'currentColor' })) housing.setAttribute(key, value);
        const rod = document.createElementNS(ns, 'rect');
        for (const [key, value] of Object.entries({ x: 30, y: 23, width: 136, height: 8, rx: 4, fill: 'currentColor', opacity: '.8' })) rod.setAttribute(key, value);
        const carriage = document.createElementNS(ns, 'circle');
        for (const [key, value] of Object.entries({ cx: 0, cy: 27, r: 9, fill: 'currentColor' })) carriage.setAttribute(key, value);
        const positions = points.map(([, y]) => Math.max(0, Math.min(1, (36 - y) / 36)) * 144 + 38);
        carriage.setAttribute('cx', positions[0]);
        rod.setAttribute('width', positions[0] - 30);
        if (!matchMedia('(prefers-reduced-motion: reduce)').matches) {
          const animation = document.createElementNS(ns, 'animate');
          animation.setAttribute('attributeName', 'cx');
          animation.setAttribute('values', [...positions, positions.at(-1)].join(';'));
          animation.setAttribute('keyTimes', [...points.map(([x]) => x / 120), 1].join(';'));
          animation.setAttribute('dur', '5s');
          animation.setAttribute('repeatCount', 'indefinite');
          carriage.append(animation);
          const rodAnimation = animation.cloneNode();
          rodAnimation.setAttribute('attributeName', 'width');
          rodAnimation.setAttribute('values', [...positions, positions.at(-1)].map(position => position - 30).join(';'));
          rod.append(rodAnimation);
        }
        machine.append(rail, housing, rod, carriage);
        svg.before(machine);
        const caption = document.createElement('small');
        caption.textContent = 'Voorbeeld van 5 seconden · naar rechts is dieper';
        machine.after(caption);
        const axis = document.createElement('small');
        axis.textContent = '0 – 5 s · Hoger betekent dieper';
        svg.after(axis);
        if (!matchMedia('(prefers-reduced-motion: reduce)').matches) {
          const circle = document.createElementNS(svg.namespaceURI, 'circle');
          circle.setAttribute('r', '2.5');
          circle.setAttribute('fill', 'currentColor');
          const animation = document.createElementNS(svg.namespaceURI, 'animateMotion');
          animation.setAttribute('dur', '5s');
          animation.setAttribute('repeatCount', 'indefinite');
          animation.setAttribute('calcMode', 'linear');
          animation.setAttribute('path', 'M' + svg.querySelector('polyline').getAttribute('points').replaceAll(' ', ' L'));
          circle.append(animation);
          svg.append(circle);
        }
      }
    }
    tip.showPopover();
    const rect = button.getBoundingClientRect();
    tip.style.left = Math.max(10, Math.min(innerWidth - tip.offsetWidth - 10, rect.left + rect.width / 2 - tip.offsetWidth / 2)) + 'px';
    tip.style.top = (rect.top > tip.offsetHeight + 12 ? rect.top - tip.offsetHeight - 8 : rect.bottom + 8) + 'px';
    tip.querySelectorAll('svg').forEach(svg => svg.setCurrentTime(0));
  }

  let timer;
  let pinned = false;
  function dismiss() { clearTimeout(timer); pinned = false; close(); }
  document.addEventListener('pointerover', e => {
    const option = e.target.closest('.pattern-option');
    if (option && !pinned && e.pointerType === 'mouse' && !option.contains(e.relatedTarget)) {
      clearTimeout(timer);
      timer = setTimeout(() => { if (option.matches(':hover') && !pinned) show(option); }, 2000);
    }
  });
  document.addEventListener('pointerout', e => {
    const option = e.target.closest('.pattern-option');
    if (option && !option.contains(e.relatedTarget)) clearTimeout(timer);
    if (!pinned && active && !active.contains(e.relatedTarget)) close();
  });
  document.addEventListener('focusin', e => {
    const option = e.target.closest('.pattern-option');
    if (option && e.target.matches(':focus-visible')) { pinned = false; show(option); }
    else if (!option) dismiss();
  });
  document.addEventListener('click', e => {
    const option = e.target.closest('.pattern-info')?.closest('.pattern-option');
    if (!option || (pinned && active === option)) return dismiss();
    show(option);
    pinned = true;
  });
  document.addEventListener('keydown', e => { if (e.key === 'Escape') dismiss(); });
  addEventListener('resize', dismiss);
  addEventListener('scroll', dismiss);
})();
