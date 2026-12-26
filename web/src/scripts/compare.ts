/* Before/after theme divider: drag, touch, keyboard.
   One implementation serves inline figures and the lightbox copy.
   Split is a CSS custom property; no animation loop, no layout work. */

const clamp = (v: number) => Math.min(100, Math.max(0, v));

function setSplit(root: HTMLElement, pct: number) {
  const value = clamp(pct);
  root.style.setProperty('--split', `${value}%`);
  const handle = root.querySelector<HTMLElement>('[role="slider"]');
  handle?.setAttribute('aria-valuenow', String(Math.round(value)));
  handle?.setAttribute('aria-valuetext', `${Math.round(value)} percent light theme`);
}

export function bindCompare(root: HTMLElement) {
  if (root.dataset.compareBound) return;
  root.dataset.compareBound = '1';
  setSplit(root, Number(root.dataset.split ?? 50));

  const images = [...root.querySelectorAll('img')];
  let loaded = 0;
  const done = () => { loaded += 1; if (loaded >= images.length) root.classList.add('is-loaded'); };
  images.forEach((img) => {
    if (img.complete && img.naturalWidth) done();
    else { img.addEventListener('load', done, { once: true }); img.addEventListener('error', done, { once: true }); }
  });
  if (!images.length) root.classList.add('is-loaded');

  let dragging = false;
  const fromEvent = (event: PointerEvent) => {
    const rect = root.getBoundingClientRect();
    return ((event.clientX - rect.left) / rect.width) * 100;
  };
  root.addEventListener('pointerdown', (event) => {
    if ((event.target as HTMLElement).closest('.expand-btn')) return;
    dragging = true;
    root.setPointerCapture(event.pointerId);
    setSplit(root, fromEvent(event));
  });
  root.addEventListener('pointermove', (event) => {
    if (dragging) setSplit(root, fromEvent(event));
  });
  const stop = () => { dragging = false; };
  root.addEventListener('pointerup', stop);
  root.addEventListener('pointercancel', stop);

  const handle = root.querySelector<HTMLElement>('[role="slider"]');
  handle?.addEventListener('keydown', (event) => {
    const current = parseFloat(root.style.getPropertyValue('--split')) || 50;
    const step = event.shiftKey ? 10 : 2;
    const keys: Record<string, number> = {
      ArrowLeft: current - step,
      ArrowDown: current - step,
      ArrowRight: current + step,
      ArrowUp: current + step,
      Home: 0,
      End: 100,
    };
    if (event.key in keys) {
      event.preventDefault();
      setSplit(root, keys[event.key]);
    }
  });
}

/* Lightbox: one dialog per page, populated from the clicked figure.
   Prev/next walks every compare figure on the page in DOM order. */
export function bindLightbox() {
  const dialog = document.getElementById('compare-lightbox') as HTMLDialogElement | null;
  if (!dialog || dialog.dataset.bound) return;
  dialog.dataset.bound = '1';
  const stage = dialog.querySelector<HTMLElement>('.lb-stage');
  const caption = dialog.querySelector<HTMLElement>('.lb-caption');
  const count = dialog.querySelector<HTMLElement>('.lb-count');
  const prev = dialog.querySelector<HTMLButtonElement>('[data-lb-prev]');
  const next = dialog.querySelector<HTMLButtonElement>('[data-lb-next]');
  const close = dialog.querySelector<HTMLButtonElement>('[data-lb-close]');
  if (!stage || !caption || !count || !prev || !next || !close) return;

  const figures = () => [...document.querySelectorAll<HTMLElement>('[data-compare]')];
  let index = 0;
  let opener: HTMLElement | null = null;

  const show = (i: number) => {
    const list = figures();
    if (!list.length) return;
    index = (i + list.length) % list.length;
    const source = list[index];
    const clone = source.cloneNode(true) as HTMLElement;
    clone.removeAttribute('data-compare-bound');
    clone.querySelector('.expand-btn')?.remove();
    clone.classList.remove('is-loaded');
    stage.replaceChildren(clone);
    bindCompare(clone);
    caption.textContent = source.dataset.caption ?? '';
    count.textContent = `${index + 1} of ${list.length}`;
    prev.disabled = next.disabled = list.length < 2;
  };

  document.addEventListener('click', (event) => {
    const button = (event.target as HTMLElement).closest<HTMLElement>('.expand-btn');
    if (!button) return;
    const figure = button.closest<HTMLElement>('[data-compare]');
    if (!figure) return;
    opener = button;
    show(figures().indexOf(figure));
    dialog.showModal();
    close.focus();
  });
  prev.addEventListener('click', () => show(index - 1));
  next.addEventListener('click', () => show(index + 1));
  close.addEventListener('click', () => dialog.close());
  dialog.addEventListener('click', (event) => {
    if (event.target === dialog) dialog.close();
  });
  dialog.addEventListener('keydown', (event) => {
    if (event.key === 'ArrowLeft' && !(event.target as HTMLElement).closest('[role="slider"]')) show(index - 1);
    if (event.key === 'ArrowRight' && !(event.target as HTMLElement).closest('[role="slider"]')) show(index + 1);
  });
  dialog.addEventListener('close', () => opener?.focus());
}

export function bindCompares() {
  document.querySelectorAll<HTMLElement>('[data-compare]').forEach(bindCompare);
  bindLightbox();
}
