// Paylaşan tarafta izleyicilerin çizimleri: her çizgi son eklemesinden 3 sn sonra solar.
// Pencere tıklamaları geçirir (lib.rs: set_ignore_cursor_events); yalnızca "screen-ink" olayını dinler.
const COLORS = ['#ff3b5c', '#ffcc00', '#22c55e', '#3b82f6', '#ffffff', '#a855f7'];
const HOLD = 3000;
const FADE = 800;
const canvas = document.getElementById('c');
const ctx = canvas.getContext('2d');
const strokes = new Map();   // "izleyici:numara" → { viewer, name, color, pts, at, done }
const tags = new Map();      // izleyici → etiket öğesi
let raf = 0;

function resize() {
  const d = window.devicePixelRatio || 1;
  canvas.width = innerWidth * d;
  canvas.height = innerHeight * d;
  ctx.setTransform(d, 0, 0, d, 0, 0);
  kick();
}
addEventListener('resize', resize);
resize();

function tagFor(viewer, name, color) {
  let el = tags.get(viewer);
  if (!el) {
    el = document.createElement('div');
    el.className = 'tag';
    document.body.appendChild(el);
    tags.set(viewer, el);
  }
  el.textContent = `✏️ ${name}`;
  el.style.background = color;
  el.style.color = color === '#ffffff' || color === '#ffcc00' ? '#111' : '#fff';
  return el;
}

function draw() {
  raf = 0;
  const now = performance.now();
  ctx.clearRect(0, 0, innerWidth, innerHeight);
  const lastByViewer = new Map();
  for (const [key, s] of strokes) {
    const age = now - s.at;
    if (age > HOLD + FADE) { strokes.delete(key); continue; }
    const a = age < HOLD ? 1 : 1 - (age - HOLD) / FADE;
    ctx.globalAlpha = a;
    ctx.strokeStyle = s.color;
    ctx.lineWidth = 5;
    ctx.lineCap = 'round';
    ctx.lineJoin = 'round';
    ctx.shadowColor = 'rgba(0,0,0,.45)';
    ctx.shadowBlur = 6;
    ctx.beginPath();
    s.pts.forEach(([x, y], i) => {
      const px = (x / 10000) * innerWidth;
      const py = (y / 10000) * innerHeight;
      if (i === 0) ctx.moveTo(px, py); else ctx.lineTo(px, py);
    });
    if (s.pts.length === 1) ctx.lineTo((s.pts[0][0] / 10000) * innerWidth + 0.1, (s.pts[0][1] / 10000) * innerHeight);
    ctx.stroke();
    const prev = lastByViewer.get(s.viewer);
    if (!prev || prev.at < s.at) lastByViewer.set(s.viewer, s);
  }
  ctx.globalAlpha = 1;
  ctx.shadowBlur = 0;
  for (const [viewer, el] of tags) {
    const s = lastByViewer.get(viewer);
    if (!s || !s.pts.length) { el.style.opacity = '0'; continue; }
    const [x, y] = s.pts[s.pts.length - 1];
    el.style.left = `${(x / 10000) * innerWidth}px`;
    el.style.top = `${(y / 10000) * innerHeight}px`;
    el.style.opacity = now - s.at < HOLD ? '1' : '0';
  }
  if (strokes.size) kick();
}
function kick() { if (!raf) raf = requestAnimationFrame(draw); }

window.__TAURI__?.event.listen('screen-ink', ({ payload: p }) => {
  if (p.clear) {
    for (const [k, s] of strokes) if (s.viewer === p.viewer) strokes.delete(k);
    kick();
    return;
  }
  const key = `${p.viewer}:${p.stroke}`;
  let s = strokes.get(key);
  const color = COLORS[p.color] || COLORS[0];
  if (!s) { s = { viewer: p.viewer, name: p.name, color, pts: [], at: 0 }; strokes.set(key, s); }
  s.pts.push(...p.points);
  s.at = performance.now();
  tagFor(p.viewer, p.name, color);
  kick();
});
