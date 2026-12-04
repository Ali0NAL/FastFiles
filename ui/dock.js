// Ekran kenarı bırakma alanı ("dock" penceresi). Kapalıyken ince bir tutamak; üstüne dosya
// sürüklenince genişler ve kişileri gösterir. Bir kişinin üstüne bırakılan dosyalar ona gider,
// "Başka birine…" alanına bırakılanlar ana pencerede kime gönderileceği sorularak açılır.
import { workAvatarSvg, WORK_AVATARS } from './workavatars.js';

const T = window.__TAURI__;
const invoke = (cmd, args) => T.core.invoke(cmd, args);
const $ = (s) => document.querySelector(s);
const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

let people = [];
let open = false;
let busy = false;
let hot = null;
let closeTimer = 0;

const side = localStorage.getItem('ff-dock-side') === 'right' ? 'right' : 'left';
document.body.className = side;

function hue(id) {
  let h = 2166136261;
  for (const c of String(id)) h = Math.imul(h ^ c.charCodeAt(0), 16777619);
  return (h >>> 0) % 360;
}
const grad = (id) => { const h = hue(id); return `linear-gradient(135deg, hsl(${h} 72% 62%), hsl(${(h + 35) % 360} 70% 50%))`; };
function workAvatarOf(p) {
  let cache = {};
  try { cache = JSON.parse(localStorage.getItem('ff.workAvatars')) || {}; } catch { /* yok */ }
  const n = p.workAvatar || cache[p.fingerprint];
  if (n) return n;
  let h = 2166136261;
  for (const c of String(p.fingerprint || '')) h = Math.imul(h ^ c.charCodeAt(0), 16777619);
  return ((h >>> 0) % WORK_AVATARS) + 1;
}

async function loadPeople() {
  try {
    const snap = await invoke('get_snapshot');
    let favs = [];
    try { favs = JSON.parse(localStorage.getItem('ff-favorites')) || []; } catch { /* yok */ }
    people = (snap.peers || [])
      .filter((p) => !p.blocked && p.fingerprint)
      .map((p) => ({ ...p, fav: favs.includes(p.fingerprint) }))
      .sort((a, b) => (b.fav - a.fav) || a.name.localeCompare(b.name, 'tr'))
      .slice(0, 9);
  } catch {
    people = [];
  }
  render();
}

function render() {
  $('#grid').innerHTML = people.length
    ? people.map((p, i) => `
      <div class="p" data-id="${esc(p.id)}" style="--d:${i * 40}ms">
        <span class="av" style="background:${grad(p.fingerprint)}">${workAvatarSvg(workAvatarOf(p))}</span>
        <span class="n">${p.fav ? '⭐ ' : ''}${esc(p.name)}</span>
      </div>`).join('')
    : '<div class="empty">Şu an çevrimiçi kimse yok.<br>Bırakırsanız FastFiles açılır, kişi seçersiniz.</div>';
}

function setOpen(v) {
  if (open === v) return;
  open = v;
  document.body.classList.toggle('open', v);
  invoke('dock_expand', { open: v }).catch(() => {});
  if (v) loadPeople();
}

/** Pencere içindeki konumdaki hedef (kişi ya da "başka birine"). */
function targetAt(pos) {
  const d = window.devicePixelRatio || 1;
  const el = document.elementFromPoint(pos.x / d, pos.y / d);
  return el?.closest('.p, .other') || null;
}
function setHot(el) {
  if (hot === el) return;
  hot?.classList.remove('hot');
  hot = el;
  hot?.classList.add('hot');
}

function flyTo(el, from) {
  const r = el.getBoundingClientRect();
  const d = window.devicePixelRatio || 1;
  const plane = document.createElement('div');
  plane.className = 'plane';
  plane.textContent = '📄';
  plane.style.left = `${from.x / d - 13}px`;
  plane.style.top = `${from.y / d - 13}px`;
  document.body.appendChild(plane);
  requestAnimationFrame(() => {
    plane.style.transform = `translate(${r.left + r.width / 2 - from.x / d}px, ${r.top + r.height / 3 - from.y / d}px) scale(.4) rotate(20deg)`;
    plane.style.opacity = '0';
  });
  setTimeout(() => plane.remove(), 600);
}

function done(text) {
  const t = document.createElement('div');
  t.className = 'toast';
  t.textContent = text;
  $('#panel').appendChild(t);
  setTimeout(() => { t.remove(); busy = false; setOpen(false); }, 1500);
}

async function drop(paths, pos) {
  const el = targetAt(pos);
  setHot(null);
  if (!paths?.length || !el) { setOpen(false); return; }
  busy = true;
  if (el.classList.contains('other')) {
    await invoke('dock_to_main', { paths }).catch(() => {});
    busy = false;
    setOpen(false);
    return;
  }
  const p = people.find((x) => x.id === el.dataset.id);
  flyTo(el, pos);
  try {
    await invoke('send_paths', { peerIds: [p.id], paths });
    el.classList.add('sent');
    done(`🚀 ${paths.length > 1 ? `${paths.length} öğe` : 'Gönderiliyor'} → ${p.name}`);
  } catch (e) {
    busy = false;
    done(`⚠️ ${String(e).slice(0, 60)}`);
  }
}

if (T) {
  T.webviewWindow.getCurrentWebviewWindow().onDragDropEvent(({ payload: e }) => {
    clearTimeout(closeTimer);
    if (e.type === 'enter') { setOpen(true); setHot(targetAt(e.position)); }
    else if (e.type === 'over') { if (!open) setOpen(true); setHot(targetAt(e.position)); }
    else if (e.type === 'drop') drop(e.paths, e.position);
    else if (e.type === 'leave' && !busy) closeTimer = setTimeout(() => { setHot(null); setOpen(false); }, 350);
  });
} else {
  // Tarayıcı önizlemesi (dock.html#acik): örnek kişilerle açık panel.
  people = [
    { id: '1', name: 'Elif (Tasarım)', fingerprint: 'aa11', fav: true },
    { id: '2', name: 'Ahmet', fingerprint: 'bb22', fav: true },
    { id: '3', name: 'Mehmet', fingerprint: 'cc33' },
    { id: '4', name: 'Render-Sunucu', fingerprint: 'dd44' },
    { id: '5', name: 'Hakan', fingerprint: 'ee55' },
  ];
  if (location.hash.includes('acik')) { document.body.classList.add('open'); open = true; render(); }
}

// Tutamağa tıklayınca FastFiles açılır.
$('#handle').addEventListener('click', () => invoke('show_window').catch(() => {}));
// Panel açıkken fare dışarı çıkarsa (sürükleme iptal edildiyse) kapan.
document.addEventListener('mouseleave', () => { if (open && !busy) closeTimer = setTimeout(() => setOpen(false), 600); });
document.addEventListener('mouseenter', () => clearTimeout(closeTimer));
// Ayarlardan kenar değişince (ana pencere localStorage'a yazar) tutamak yer değiştirir.
window.addEventListener('storage', (e) => {
  if (e.key === 'ff-dock-side') document.body.className = `${e.newValue === 'right' ? 'right' : 'left'}${open ? ' open' : ''}`;
});
