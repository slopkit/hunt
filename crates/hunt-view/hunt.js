// Hunt's viewer behaviour, shared by the hosted pages and the local Tape
// pages. Everything here enhances server-rendered markup that already reads
// without it.
(() => {
  'use strict';

  // A cell in the verdict strip (or any #link to a closed row) opens it.
  const openTarget = () => {
    const id = decodeURIComponent(location.hash.slice(1));
    if (!id || id.startsWith('t=')) return;
    const el = document.getElementById(id);
    if (el && el.tagName === 'DETAILS') el.open = true;
  };
  window.addEventListener('hashchange', openTarget);
  openTarget();

  // Rows that link elsewhere.
  document.addEventListener('click', (e) => {
    const row = e.target.closest('tr[data-href]');
    if (row && !e.target.closest('a,button,summary')) location.href = row.dataset.href;
  });

  // Snapshot diffs: side by side, swipe, onion skin, pixels.
  const loadImage = (src) => new Promise((resolve, reject) => {
    const img = new Image();
    img.onload = () => resolve(img);
    img.onerror = reject;
    img.src = src;
  });

  const pixels = async (snap) => {
    const canvas = snap.querySelector('canvas');
    const stat = snap.querySelector('.h-diffstat');
    if (!canvas || canvas.dataset.done) return;
    canvas.dataset.done = '1';
    try {
      const [a, b] = await Promise.all([loadImage(snap.dataset.before), loadImage(snap.dataset.after)]);
      const w = Math.max(a.naturalWidth, b.naturalWidth), h = Math.max(a.naturalHeight, b.naturalHeight);
      const read = (img) => {
        const c = document.createElement('canvas');
        c.width = w; c.height = h;
        const x = c.getContext('2d', { willReadFrequently: true });
        x.drawImage(img, 0, 0);
        return x.getImageData(0, 0, w, h).data;
      };
      const pa = read(a), pb = read(b);
      canvas.width = w; canvas.height = h;
      const ctx = canvas.getContext('2d');
      const out = ctx.createImageData(w, h);
      let changed = 0;
      for (let i = 0; i < pa.length; i += 4) {
        const d = Math.abs(pa[i] - pb[i]) + Math.abs(pa[i + 1] - pb[i + 1]) + Math.abs(pa[i + 2] - pb[i + 2]) + Math.abs(pa[i + 3] - pb[i + 3]);
        if (d > 24) {
          changed++;
          out.data[i] = 230; out.data[i + 1] = 30; out.data[i + 2] = 60; out.data[i + 3] = 255;
        } else {
          // The unchanged image, faded, so the changes read in place.
          const g = (pb[i] * 0.3 + pb[i + 1] * 0.59 + pb[i + 2] * 0.11);
          out.data[i] = out.data[i + 1] = out.data[i + 2] = 255 - (255 - g) * 0.25; out.data[i + 3] = 255;
        }
      }
      ctx.putImageData(out, 0, 0);
      const pct = (changed / (w * h) * 100);
      const size = a.naturalWidth !== b.naturalWidth || a.naturalHeight !== b.naturalHeight
        ? ` · size ${a.naturalWidth}×${a.naturalHeight} → ${b.naturalWidth}×${b.naturalHeight}` : '';
      stat.innerHTML = changed
        ? `<b>${changed.toLocaleString()} pixels differ</b> (${pct < 0.01 ? '<0.01' : pct.toFixed(2)}%)${size}`
        : `No pixel differs${size}`;
    } catch {
      stat.textContent = 'The images could not be compared here.';
    }
  };

  const setMode = (snap, mode) => {
    snap.querySelectorAll('[data-mode-panel]').forEach((p) => { p.hidden = p.dataset.modePanel !== mode; });
    if (mode === 'pixels') pixels(snap);
  };

  document.querySelectorAll('.h-snap[data-before]').forEach((snap) => {
    const seg = snap.querySelector('vk-segmented');
    if (seg) seg.addEventListener('vk-change', (e) => setMode(snap, e.detail.value));
    const swipe = snap.querySelector('[data-mode-panel=swipe]');
    if (swipe) {
      const range = swipe.querySelector('input'), top = swipe.querySelector('img + img'), handle = swipe.querySelector('.handle');
      const set = () => {
        const v = Number(range.value);
        top.style.clipPath = `inset(0 0 0 ${v}%)`;
        handle.style.left = `${v}%`;
      };
      range.addEventListener('input', set);
      set();
    }
    const onion = snap.querySelector('[data-mode-panel=onion]');
    if (onion) {
      const range = onion.querySelector('input'), top = onion.querySelector('img + img');
      const set = () => { top.style.opacity = String(Number(range.value) / 100); };
      range.addEventListener('input', set);
      set();
    }
    setMode(snap, (seg && seg.getAttribute('value')) || 'side');
  });

  // Recordings: a player per .h-tape, made when its row first opens.
  const made = new Map();
  const make = (tape) => {
    if (made.has(tape)) return made.get(tape);
    const el = tape.querySelector('.h-player');
    if (!el || !window.AsciinemaPlayer) return null;
    const inline = tape.querySelector('script.cast');
    const src = el.dataset.castUrl || { data: JSON.parse(inline ? inline.textContent : '""') };
    const opts = {
      fit: 'width', preload: true, theme: 'hunt', terminalFontSize: '14px', terminalLineHeight: 1.3,
      terminalFontFamily: "'JetBrains Mono', ui-monospace, Menlo, monospace",
    };
    if (el.dataset.poster) opts.poster = 'npt:' + el.dataset.poster;
    const p = window.AsciinemaPlayer.create(src, el, opts);
    made.set(tape, p);
    return p;
  };
  document.querySelectorAll('.h-tape').forEach((tape) => {
    const d = tape.closest('details');
    if (!d || d.open) make(tape);
    else d.addEventListener('toggle', () => d.open && make(tape));
  });
  const jump = async (tape, t) => {
    const p = make(tape);
    if (!p) return;
    await p.seek(Math.max(0, t - 0.5));
    tape.querySelector('.h-player').scrollIntoView({ behavior: 'smooth', block: 'center' });
  };
  document.addEventListener('click', (e) => {
    const r = e.target.closest('[data-t]');
    if (!r || e.target.closest('details.out > summary, a')) return;
    const tape = r.closest('.h-tape');
    if (tape) jump(tape, Number(r.dataset.t));
  });
  document.addEventListener('keydown', (e) => {
    const r = e.target.closest && e.target.closest('tr[data-t]');
    if (r && (e.key === 'Enter' || e.key === ' ')) { e.preventDefault(); r.click(); }
  });
  const m = location.hash.match(/^#t=([\d.]+)/);
  const first = document.querySelector('.h-tape');
  if (m && first) setTimeout(() => jump(first, parseFloat(m[1]) + 0.5), 200);
})();
