// FastFiles özetin: haftalık ve yıllık "hikâye" ekranları.
// Veri Rust'taki `recap` komutundan gelir (stats.rs); bu dosya yalnızca gösterir.
// Kullanım: openRecap(data, { kind: 'year' | 'week', title, range, helpers })
//   helpers: { esc, grad, face, fmtBytes, myName, onClose }

const DAY_NAMES = ['Pazartesi', 'Salı', 'Çarşamba', 'Perşembe', 'Cuma', 'Cumartesi', 'Pazar'];
const DAY_SHORT = ['Pzt', 'Sal', 'Çar', 'Per', 'Cum', 'Cmt', 'Paz'];
const SLIDE_MS = 6500;
const nf0 = new Intl.NumberFormat('tr-TR', { maximumFractionDigits: 0 });
const nf1 = new Intl.NumberFormat('tr-TR', { maximumFractionDigits: 1 });

// Karşılaştırmalar için kabaca değerler.
const FLOPPY = 1.44e6;          // 3,5" disket
const FLOPPY_MM = 3.3;          // bir disketin kalınlığı
const EIFFEL_M = 330;
const CLOUD_UP = 2.5e6;         // ~20 Mbit/sn yükleme
const NET_DOWN = 12.5e6;        // ~100 Mbit/sn internet

let current = null;

/** "342,7 GB" → ["342,7", "GB"] */
function bytesParts(n) {
  const u = ['B', 'KB', 'MB', 'GB', 'TB'];
  let i = 0;
  while (n >= 1024 && i < u.length - 1) { n /= 1024; i++; }
  return [n, u[i], i];
}
function fmtBytes(n) {
  const [v, u, i] = bytesParts(n);
  return `${(v < 10 && i > 0 ? nf1 : nf0).format(v)} ${u}`;
}
function fmtDuration(sec) {
  if (sec < 90) return `${Math.max(1, Math.round(sec))} saniye`;
  if (sec < 5400) return `${Math.round(sec / 60)} dakika`;
  if (sec < 172800) return `${nf0.format(Math.round(sec / 3600))} saat`;
  return `${nf0.format(Math.round(sec / 86400))} gün`;
}
const pct = (a, b) => (b > 0 ? Math.round(((a - b) / b) * 100) : null);

function floppyLine(bytes) {
  const n = Math.ceil(bytes / FLOPPY);
  const m = (n * FLOPPY_MM) / 1000;
  let height;
  if (m >= EIFFEL_M) height = `üst üste <b>${nf1.format(m / EIFFEL_M)} Eyfel Kulesi</b> boyu`;
  else if (m >= 6) height = `üst üste <b>${nf0.format(Math.round(m / 3))} katlı</b> bir bina boyu`;
  else if (m >= 1) height = `üst üste <b>${nf1.format(m)} metre</b>`;
  else height = `üst üste <b>${nf0.format(Math.max(1, Math.round(m * 100)))} cm</b>`;
  return `Disketle taşısaydın <b>${nf0.format(n)}</b> disket gerekirdi: ${height}. 💾`;
}

function extIcon(title = '') {
  const e = (title.split('.').pop() || '').toLowerCase();
  if (!title.includes('.')) return '📁';
  if (['png', 'jpg', 'jpeg', 'gif', 'webp', 'psd', 'ai', 'svg', 'heic'].includes(e)) return '🖼️';
  if (['mp4', 'mov', 'mkv', 'avi', 'webm'].includes(e)) return '🎬';
  if (['mp3', 'wav', 'flac', 'm4a'].includes(e)) return '🎵';
  if (['zip', 'rar', '7z', 'tar', 'gz'].includes(e)) return '🗜️';
  if (['pdf', 'doc', 'docx', 'txt', 'md'].includes(e)) return '📄';
  if (['xls', 'xlsx', 'csv'].includes(e)) return '📊';
  if (['ppt', 'pptx', 'key'].includes(e)) return '📽️';
  if (['exe', 'msi', 'dmg', 'apk'].includes(e)) return '📦';
  return '📎';
}

/** Kişilik kartı: en belirgin alışkanlığa göre. */
function persona(d) {
  const total = d.hours.reduce((a, b) => a + b, 0) || 1;
  const night = [19, 20, 21, 22, 23, 0, 1, 2, 3, 4, 5].reduce((a, h) => a + d.hours[h], 0) / total;
  const early = [6, 7, 8, 9].reduce((a, h) => a + d.hours[h], 0) / total;
  const sent = d.sentBytes;
  const recv = d.recvBytes;
  const fastest = d.fastest?.speed || 0;
  if (sent > 0 && sent >= recv * 2 && d.transfers >= 3) return { emoji: '📤', title: 'Dağıtıcı', text: 'Ekibe en çok dosya yetiştiren sensin. Herkesin işi senin gönderinle başlıyor.', c: ['#ff7a59', '#ffb36b', '#7c3aed'] };
  if (recv > 0 && recv >= sent * 2 && d.transfers >= 3) return { emoji: '📥', title: 'Toplayıcı', text: 'Herkes dosyasını sana emanet ediyor. Ofisin arşivi sende toplanıyor.', c: ['#14b8a6', '#60a5fa', '#312e81'] };
  if (night >= 0.3 && total > 10) return { emoji: '🦉', title: 'Gece Kuşu', text: 'Ofis ışıkları sönünce sen açılıyorsun. En verimli saatlerin akşamları.', c: ['#1e1b4b', '#6366f1', '#f472b6'] };
  if (early >= 0.3 && total > 10) return { emoji: '🌅', title: 'Erkenci', text: 'Herkes kahvesini alırken senin dosyaların çoktan yolda.', c: ['#f59e0b', '#f472b6', '#7c3aed'] };
  if (fastest >= 60e6) return { emoji: '⚡', title: 'Hız Tutkunu', text: 'Ağın sınırlarını zorluyorsun. Kablolar senin adını fısıldıyor.', c: ['#22d3ee', '#a3e635', '#1e3a8a'] };
  if (d.peopleCount >= 8) return { emoji: '🌉', title: 'Köprü', text: 'Ofisin bağlantı noktasısın. Herkesle bir alışverişin var.', c: ['#a78bfa', '#38bdf8', '#0f172a'] };
  if (d.messagesSent > Math.max(20, d.transfers * 5)) return { emoji: '💬', title: 'Sohbet Ustası', text: 'Dosyadan önce sözün geliyor. Ekip seninle konuşarak çalışıyor.', c: ['#ec4899', '#8b5cf6', '#0ea5e9'] };
  return { emoji: '⚖️', title: 'Dengeli Oyuncu', text: 'Biraz gönder, biraz al, biraz yaz. Tam kıvamında bir iş birliği.', c: ['#8b5cf6', '#22d3ee', '#f472b6'] };
}

function buildSlides(d, kind, h) {
  const { esc, grad, face } = h;
  const year = kind === 'year';
  const bytes = d.sentBytes + d.recvBytes;
  const activity = d.hours.reduce((a, b) => a + b, 0);
  const slides = [];
  const P = persona(d);

  // 1. Giriş
  slides.push({
    c: ['#7c3aed', '#ec4899', '#22d3ee'], fx: 'drift',
    html: year
      ? `<div class="wr-intro">
          <div class="wr-kicker wr-up" style="--d:.1s">FastFiles</div>
          <div class="wr-year">${String(new Date(d.from).getFullYear()).split('').map((ch, i) => `<span style="--d:${0.25 + i * 0.12}s">${ch}</span>`).join('')}</div>
          <div class="wr-big-line wr-up" style="--d:1s">Yıllık özetin hazır.</div>
          <p class="wr-up" style="--d:1.3s">Dosyalar uçtu, mesajlar yağdı.<br>Bakalım bu yıl neler yaptın?</p>
        </div>`
      : `<div class="wr-intro">
          <div class="wr-kicker wr-up" style="--d:.1s">FastFiles · Haftalık özet</div>
          <div class="wr-week wr-pop" style="--d:.3s">${esc(h.range)}</div>
          <div class="wr-big-line wr-up" style="--d:.8s">Geçen haftan nasıl geçti?</div>
          <p class="wr-up" style="--d:1.1s">Kısa bir bakış. İstersen sağ üstten atlayabilirsin.</p>
        </div>`,
  });

  if (!bytes && !d.messagesSent && !d.transfers) {
    slides.push({
      c: ['#334155', '#6366f1', '#0ea5e9'], fx: 'drift',
      html: `<div class="wr-center">
        <div class="wr-emoji-xl wr-pop" style="--d:.2s">🌙</div>
        <h2 class="wr-up" style="--d:.5s">${year ? 'Bu yıl' : 'Bu dönem'} ortalık sakindi.</h2>
        <p class="wr-up" style="--d:.8s">Henüz dosya ya da mesaj yok. Bir sonraki özet için bir dosya fırlat! 🚀</p>
      </div>`,
    });
    return slides;
  }

  // 2. Toplam veri
  if (bytes > 0) {
    const [v, u] = bytesParts(bytes);
    const change = pct(bytes, d.prevBytes);
    const cloud = bytes / CLOUD_UP;
    slides.push({
      c: ['#2563eb', '#7c3aed', '#06b6d4'], fx: 'rain',
      html: `<div class="wr-center">
        <div class="wr-kicker wr-up" style="--d:.1s">${year ? 'Bu yıl FastFiles ile' : 'Geçen hafta'}</div>
        <div class="wr-mega"><span data-count="${v}" data-dec="${v < 100 ? 1 : 0}">0</span><small>${u}</small></div>
        <div class="wr-big-line wr-up" style="--d:.5s">veri taşıdın.</div>
        ${!year && change != null ? `<div class="wr-chip ${change >= 0 ? 'up' : 'down'} wr-pop" style="--d:1.6s">${change >= 0 ? '▲' : '▼'} geçen haftaya göre %${Math.abs(change)} ${change >= 0 ? 'fazla' : 'az'}</div>` : ''}
        <p class="wr-up" style="--d:2s">${floppyLine(bytes)}</p>
        ${cloud > 60 ? `<p class="wr-up wr-dim" style="--d:2.6s">Buluta yükleyip paylaşsaydın yalnızca yüklemesi ~<b>${fmtDuration(cloud)}</b> sürerdi. Sen internete hiç çıkmadın. ✨</p>` : ''}
      </div>`,
    });
  }

  // 3. Verdiğin / aldığın
  if (year && d.sentBytes + d.recvBytes > 0) {
    const max = Math.max(d.sentBytes, d.recvBytes) || 1;
    const sentH = Math.max(6, (d.sentBytes / max) * 100);
    const recvH = Math.max(6, (d.recvBytes / max) * 100);
    const lead = d.sentBytes >= d.recvBytes ? 'Verdiğin, aldığından fazla. Cömertsin. 🎁' : 'Aldığın, verdiğinden fazla. Herkes sana yolluyor. 📬';
    slides.push({
      c: ['#f97316', '#ec4899', '#8b5cf6'], fx: 'drift',
      html: `<div class="wr-center">
        <div class="wr-kicker wr-up" style="--d:.1s">Gönderilen ↔ alınan</div>
        <div class="wr-duel">
          <div class="wr-col"><div class="wr-colbar" style="--h:${sentH}%;--d:.4s"><span>📤</span></div><b>${fmtBytes(d.sentBytes)}</b><small>${nf0.format(d.sentFiles)} dosya gönderdin</small></div>
          <div class="wr-vs wr-pop" style="--d:1.2s">VS</div>
          <div class="wr-col"><div class="wr-colbar alt" style="--h:${recvH}%;--d:.6s"><span>📥</span></div><b>${fmtBytes(d.recvBytes)}</b><small>${nf0.format(d.recvFiles)} dosya aldın</small></div>
        </div>
        <div class="wr-big-line wr-up" style="--d:1.8s">${lead}</div>
      </div>`,
    });
  }

  // 4. En büyük dosya
  if (year && d.biggest && d.biggest.bytes >= 1024 * 1024) {
    const b = d.biggest;
    slides.push({
      c: ['#0f766e', '#22c55e', '#facc15'], fx: 'drift',
      html: `<div class="wr-center">
        <div class="wr-kicker wr-up" style="--d:.1s">Yılın en ağır gönderisi</div>
        <div class="wr-file wr-zoom" style="--d:.4s">
          <div class="wr-file-ic">${extIcon(b.title)}</div>
          <div class="wr-file-name">${esc(b.title)}</div>
          <div class="wr-file-who">${b.out ? 'Sen → ' : ''}${esc(b.name)}${b.out ? '' : ' → Sen'}</div>
          <div class="wr-stamp" style="--d:1.4s">${fmtBytes(b.bytes)}</div>
        </div>
        <p class="wr-up" style="--d:2s">${b.bytes > 1e9 ? 'Bunu e-postayla atmaya kalksan 25 MB sınırına ' + nf0.format(Math.ceil(b.bytes / 25e6)) + ' kez takılırdın. 😅' : 'Tek seferde, tek tıkla.'}</p>
      </div>`,
    });
  }

  // 5. En hızlı aktarım
  if (d.fastest && d.fastest.speed > 0) {
    const s = d.fastest.speed;
    const ratio = s / NET_DOWN;
    const angle = Math.min(1, Math.log10(Math.max(1, s / 1e5)) / Math.log10(1500)); // 100 KB/sn … 150 MB/sn
    slides.push({
      c: ['#0891b2', '#a3e635', '#1e3a8a'], fx: 'streak',
      html: `<div class="wr-center">
        <div class="wr-kicker wr-up" style="--d:.1s">${year ? 'Rekorun' : 'Haftanın rekoru'}</div>
        <div class="wr-gauge" style="--a:${angle}">
          <svg viewBox="0 0 200 120"><path class="wr-g-bg" d="M20 110 A80 80 0 0 1 180 110"/><path class="wr-g-fill" d="M20 110 A80 80 0 0 1 180 110" pathLength="1"/></svg>
          <div class="wr-needle"></div>
          <div class="wr-g-val"><span data-count="${s / 1048576}" data-dec="0">0</span><small>MB/sn</small></div>
        </div>
        <div class="wr-big-line wr-up" style="--d:1.6s">${esc(d.fastest.title)} ${d.fastest.out ? '→' : '←'} ${esc(d.fastest.name)}</div>
        ${ratio > 1.2 ? `<p class="wr-up" style="--d:2s">100 Mbit internetten <b>~${nf0.format(ratio)} kat</b> hızlı. ⚡</p>` : ''}
      </div>`,
    });
  }

  // 6. En çok çalıştığın kişi
  const top = d.people[0];
  if (top) {
    slides.push({
      c: ['#db2777', '#f59e0b', '#7c3aed'], fx: 'confetti',
      html: `<div class="wr-center">
        <div class="wr-kicker wr-up" style="--d:.1s">${year ? 'Bu yıl en çok onunla çalıştın' : 'Geçen haftanın yıldızı'}</div>
        <div class="wr-hero-av wr-pop" style="--d:.5s">
          <i class="r1"></i><i class="r2"></i><i class="r3"></i>
          <span class="avatar" style="background:${grad(top.fp)}">${face(top.fp, top.name)}</span>
        </div>
        <h2 class="wr-name wr-up" style="--d:1s">${esc(top.name)}</h2>
        <div class="wr-pills wr-up" style="--d:1.4s">
          ${top.transfers ? `<span>📎 ${nf0.format(top.transfers)} aktarım</span>` : ''}
          ${top.bytes ? `<span>💾 ${fmtBytes(top.bytes)}</span>` : ''}
          ${top.messages ? `<span>💬 ${nf0.format(top.messages)} mesaj</span>` : ''}
        </div>
        <p class="wr-up" style="--d:1.9s">Bir teşekkürü hak ediyor. 🙌</p>
      </div>`,
    });
  }

  // 7. İlk 5
  if (year && d.people.length >= 2) {
    const score = (p) => p.transfers * 3 + p.messages;
    const max = Math.max(...d.people.map(score)) || 1;
    slides.push({
      c: ['#4f46e5', '#06b6d4', '#ec4899'], fx: 'drift',
      html: `<div class="wr-center wide">
        <div class="wr-kicker wr-up" style="--d:.1s">Ekibin</div>
        <h2 class="wr-up" style="--d:.25s">En çok iş birliği yaptıkların</h2>
        <ol class="wr-rank">${d.people.map((p, i) => `
          <li style="--d:${0.5 + i * 0.22}s">
            <span class="wr-rank-n">${i + 1}</span>
            <span class="avatar sm" style="background:${grad(p.fp)}">${face(p.fp, p.name)}</span>
            <span class="wr-rank-name">${esc(p.name)}</span>
            <span class="wr-rank-bar"><i style="--w:${(score(p) / max) * 100}%"></i></span>
          </li>`).join('')}
        </ol>
        <p class="wr-up" style="--d:2s">Toplam <b>${nf0.format(d.peopleCount)}</b> kişiyle dosya ya da mesaj alışverişi yaptın.</p>
      </div>`,
    });
  }

  // 8. Saat / gün
  if (activity > 0) {
    const peakH = d.hours.indexOf(Math.max(...d.hours));
    const peakD = d.weekdays.indexOf(Math.max(...d.weekdays));
    const maxH = Math.max(...d.hours) || 1;
    const maxD = Math.max(...d.weekdays) || 1;
    const clock = d.hours.map((v, i) => {
      const a = (i / 24) * Math.PI * 2 - Math.PI / 2;
      const r0 = 46;
      const r1 = r0 + 6 + (v / maxH) * 48;
      return `<line class="${i === peakH ? 'pk' : ''}" style="--d:${0.3 + i * 0.04}s" x1="${100 + Math.cos(a) * r0}" y1="${100 + Math.sin(a) * r0}" x2="${100 + Math.cos(a) * r1}" y2="${100 + Math.sin(a) * r1}"/>`;
    }).join('');
    slides.push({
      c: ['#9333ea', '#f43f5e', '#f59e0b'], fx: 'drift',
      html: year
        ? `<div class="wr-center">
            <div class="wr-kicker wr-up" style="--d:.1s">Ritmin</div>
            <div class="wr-clock">
              <svg viewBox="0 0 200 200">${clock}<text x="100" y="96">${String(peakH).padStart(2, '0')}:00</text><text class="s" x="100" y="116">en yoğun saat</text></svg>
            </div>
            <div class="wr-big-line wr-up" style="--d:1.6s">En çok <b>${DAY_NAMES[peakD]}</b> günleri, saat <b>${String(peakH).padStart(2, '0')}:00</b> civarı aktiftin.</div>
            <p class="wr-up" style="--d:2s">${peakH >= 19 || peakH < 6 ? 'Gece mesaisi seni seviyor. 🌙' : peakH < 11 ? 'Güne hızlı başlayanlardansın. ☕' : peakH < 14 ? 'Öğle arasından önce işleri bitirme ustası. 🥪' : 'Öğleden sonra motorun ısınıyor. 🔥'}</p>
          </div>`
        : `<div class="wr-center">
            <div class="wr-kicker wr-up" style="--d:.1s">Haftanın ritmi</div>
            <div class="wr-days">${d.weekdays.map((v, i) => `<div class="${i === peakD ? 'pk' : ''}"><i style="--h:${Math.max(4, (v / maxD) * 100)}%;--d:${0.3 + i * 0.12}s"></i><span>${DAY_SHORT[i]}</span></div>`).join('')}</div>
            <div class="wr-big-line wr-up" style="--d:1.5s">En yoğun günün <b>${DAY_NAMES[peakD]}</b>, saat <b>${String(peakH).padStart(2, '0')}:00</b> civarı.</div>
          </div>`,
    });
  }

  // 9. Mesajlar ve emojiler
  if (d.messagesSent > 0) {
    const change = pct(d.messagesSent, d.prevMessages);
    slides.push({
      c: ['#0ea5e9', '#8b5cf6', '#f472b6'], fx: 'bubbles',
      html: `<div class="wr-center">
        <div class="wr-kicker wr-up" style="--d:.1s">${year ? 'Bu yıl' : 'Geçen hafta'}</div>
        <div class="wr-mega"><span data-count="${d.messagesSent}" data-dec="0">0</span></div>
        <div class="wr-big-line wr-up" style="--d:.5s">mesaj yazdın${d.messagesRecv ? `, <b>${nf0.format(d.messagesRecv)}</b> mesaj aldın` : ''}.</div>
        ${!year && change != null ? `<div class="wr-chip ${change >= 0 ? 'up' : 'down'} wr-pop" style="--d:1.2s">${change >= 0 ? '▲' : '▼'} %${Math.abs(change)}</div>` : ''}
        ${d.emojis.length ? `
          <div class="wr-emojis">${d.emojis.slice(0, 3).map(([e, n], i) => `<div class="wr-emo" style="--d:${1.4 + i * 0.25}s"><span>${e}</span><small>${nf0.format(n)}×</small></div>`).join('')}</div>
          <p class="wr-up" style="--d:2.4s">Favori emojin ${d.emojis[0][0]}. Her şeyi o anlatıyor.</p>` : ''}
        ${d.topGroup ? `<p class="wr-up wr-dim" style="--d:2.8s">En hareketli grubun: <b>${esc(d.topGroup.name)}</b> (${nf0.format(d.topGroup.messages)} mesaj)</p>` : ''}
      </div>`,
    });
  }

  // 10. Seri
  if (year && d.activeDays > 1) {
    slides.push({
      c: ['#ea580c', '#facc15', '#be123c'], fx: 'embers',
      html: `<div class="wr-center">
        <div class="wr-flame wr-pop" style="--d:.2s">🔥</div>
        <div class="wr-mega"><span data-count="${d.activeDays}" data-dec="0">0</span><small>gün</small></div>
        <div class="wr-big-line wr-up" style="--d:.6s">FastFiles'la iş gördün.</div>
        ${d.streak > 1 ? `<p class="wr-up" style="--d:1.4s">En uzun serin: art arda <b>${d.streak} gün</b>. Durmak yok!</p>` : ''}
      </div>`,
    });
  }

  // 11. Kişilik
  slides.push({
    c: P.c, fx: 'confetti',
    html: `<div class="wr-center">
      <div class="wr-kicker wr-up" style="--d:.1s">${year ? 'Bu yılki FastFiles kişiliğin' : 'Bu haftaki tarzın'}</div>
      <div class="wr-card3d" style="--d:.5s">
        <div class="wr-card-in">
          <div class="wr-card-back">?</div>
          <div class="wr-card-front"><span class="wr-card-emo">${P.emoji}</span><b>${esc(P.title)}</b><small>${esc(P.text)}</small></div>
        </div>
      </div>
    </div>`,
  });

  // 12. Özet kartı
  const rows = [
    bytes ? ['💾', fmtBytes(bytes), 'taşındı'] : null,
    d.transfers ? ['📎', nf0.format(d.transfers), 'aktarım'] : null,
    d.messagesSent ? ['💬', nf0.format(d.messagesSent), 'mesaj'] : null,
    d.fastest?.speed ? ['⚡', `${nf0.format(d.fastest.speed / 1048576)} MB/sn`, 'rekor'] : null,
    top ? ['🤝', top.name, 'en çok birlikte'] : null,
    d.emojis[0] ? [d.emojis[0][0], `${nf0.format(d.emojis[0][1])}×`, 'favori emoji'] : null,
  ].filter(Boolean);
  slides.push({
    c: ['#7c3aed', '#ec4899', '#22d3ee'], fx: 'confetti', final: true, rows, persona: P,
    html: `<div class="wr-center">
      <div class="wr-sum wr-zoom" style="--d:.15s">
        <div class="wr-sum-top"><span>FastFiles</span><b>${year ? `${new Date(d.from).getFullYear()} Özetim` : 'Haftalık özetim'}</b></div>
        <div class="wr-sum-who">${esc(h.myName || '')}${h.range && !year ? ` · ${esc(h.range)}` : ''}</div>
        <div class="wr-sum-grid">${rows.map((r, i) => `<div style="--d:${0.5 + i * 0.12}s"><span>${r[0]}</span><b>${esc(r[1])}</b><small>${esc(r[2])}</small></div>`).join('')}</div>
        <div class="wr-sum-persona" style="--d:1.3s">${P.emoji} ${esc(P.title)}</div>
      </div>
      <div class="wr-actions wr-up" style="--d:1.6s">
        <button class="wr-btn" data-wr="copy">📋 Görseli kopyala</button>
        <button class="wr-btn ghost" data-wr="replay">↺ Baştan izle</button>
        <button class="wr-btn ghost" data-wr="close">Kapat</button>
      </div>
    </div>`,
  });
  return slides;
}

// ───────────── Arka plan parçacıkları ─────────────

function createFx(canvas) {
  const ctx = canvas.getContext('2d');
  let parts = [];
  let mode = 'drift';
  let raf = 0;
  let last = performance.now();
  let w = 0;
  let hgt = 0;
  const dpr = Math.min(2, window.devicePixelRatio || 1);
  const resize = () => {
    w = canvas.clientWidth;
    hgt = canvas.clientHeight;
    canvas.width = w * dpr;
    canvas.height = hgt * dpr;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  };
  resize();
  const rnd = (a, b) => a + Math.random() * (b - a);
  const COLORS = ['#ffffff', '#fde68a', '#f9a8d4', '#a5f3fc', '#c4b5fd', '#86efac'];
  const GLYPHS = ['📄', '🖼️', '🎬', '📁', '🎵', '📊', '🗜️'];
  function spawn(kind, burst = false) {
    if (kind === 'drift') return { k: 'dot', x: rnd(0, w), y: rnd(0, hgt), vx: rnd(-8, 8), vy: rnd(-14, -4), r: rnd(1, 3.2), a: rnd(0.15, 0.6), life: Infinity };
    if (kind === 'rain') return { k: 'glyph', g: GLYPHS[(Math.random() * GLYPHS.length) | 0], x: rnd(0, w), y: rnd(-80, -20), vx: rnd(-10, 10), vy: rnd(90, 190), r: rnd(16, 30), rot: rnd(-1, 1), vr: rnd(-1.5, 1.5), a: rnd(0.35, 0.8), life: 9 };
    if (kind === 'streak') return { k: 'streak', x: rnd(-200, w), y: rnd(0, hgt), vx: rnd(600, 1300), vy: 0, r: rnd(40, 160), a: rnd(0.15, 0.5), life: 3 };
    if (kind === 'bubbles') return { k: 'bubble', x: rnd(0, w), y: hgt + 30, vx: rnd(-12, 12), vy: rnd(-70, -35), r: rnd(6, 22), a: rnd(0.12, 0.35), life: 20 };
    if (kind === 'embers') return { k: 'dot', x: rnd(w * 0.2, w * 0.8), y: hgt + 10, vx: rnd(-25, 25), vy: rnd(-160, -60), r: rnd(1.5, 4), a: rnd(0.5, 1), c: Math.random() < 0.5 ? '#fbbf24' : '#fb7185', life: rnd(2, 5) };
    // konfeti
    const ang = burst ? rnd(-Math.PI, 0) : Math.PI / 2;
    const sp = burst ? rnd(250, 700) : rnd(40, 120);
    return { k: 'conf', x: burst ? w / 2 : rnd(0, w), y: burst ? hgt * 0.45 : -20, vx: Math.cos(ang) * sp, vy: Math.sin(ang) * sp, r: rnd(5, 10), rot: rnd(0, 6), vr: rnd(-8, 8), a: 1, c: COLORS[(Math.random() * COLORS.length) | 0], life: rnd(3, 6), g: true };
  }
  function setMode(m) {
    mode = m;
    parts = parts.filter((p) => p.k === 'conf');
    if (m === 'drift' || m === 'confetti') for (let i = 0; i < 60; i++) parts.push(spawn('drift'));
    if (m === 'confetti') for (let i = 0; i < 160; i++) parts.push(spawn('conf', true));
  }
  function frame(now) {
    const dt = Math.min(0.05, (now - last) / 1000);
    last = now;
    ctx.clearRect(0, 0, w, hgt);
    const rate = { rain: 9, streak: 14, bubbles: 6, embers: 30, confetti: 2 }[mode] || 0;
    if (rate && Math.random() < rate * dt * 4) parts.push(spawn(mode === 'confetti' ? 'conf' : mode));
    parts = parts.filter((p) => {
      p.life -= dt;
      if (p.g) p.vy += 420 * dt;
      if (p.k === 'conf') { p.vx *= 1 - dt * 1.2; }
      p.x += p.vx * dt;
      p.y += p.vy * dt;
      if (p.rot != null) p.rot += (p.vr || 0) * dt;
      if (p.k === 'dot' && p.life === Infinity) {
        if (p.y < -10) { p.y = hgt + 10; p.x = rnd(0, w); }
        if (p.x < -10) p.x = w + 10;
        if (p.x > w + 10) p.x = -10;
      }
      const alpha = p.life === Infinity ? p.a : p.a * Math.min(1, p.life);
      ctx.globalAlpha = Math.max(0, alpha);
      if (p.k === 'dot') { ctx.fillStyle = p.c || '#fff'; ctx.beginPath(); ctx.arc(p.x, p.y, p.r, 0, 7); ctx.fill(); }
      else if (p.k === 'bubble') { ctx.strokeStyle = '#fff'; ctx.lineWidth = 1.5; ctx.beginPath(); ctx.arc(p.x, p.y, p.r, 0, 7); ctx.stroke(); }
      else if (p.k === 'streak') { const g = ctx.createLinearGradient(p.x - p.r, p.y, p.x, p.y); g.addColorStop(0, 'rgba(255,255,255,0)'); g.addColorStop(1, '#fff'); ctx.strokeStyle = g; ctx.lineWidth = 2; ctx.beginPath(); ctx.moveTo(p.x - p.r, p.y); ctx.lineTo(p.x, p.y); ctx.stroke(); }
      else if (p.k === 'glyph') { ctx.save(); ctx.translate(p.x, p.y); ctx.rotate(p.rot); ctx.font = `${p.r}px "Segoe UI Emoji", "Apple Color Emoji", sans-serif`; ctx.textAlign = 'center'; ctx.fillText(p.g, 0, 0); ctx.restore(); }
      else if (p.k === 'conf') { ctx.save(); ctx.translate(p.x, p.y); ctx.rotate(p.rot); ctx.fillStyle = p.c; ctx.fillRect(-p.r / 2, -p.r / 4, p.r, p.r / 2); ctx.restore(); }
      return p.life > 0 && p.y < hgt + 60 && p.x < w + 300;
    });
    ctx.globalAlpha = 1;
    raf = requestAnimationFrame(frame);
  }
  raf = requestAnimationFrame(frame);
  window.addEventListener('resize', resize);
  return {
    setMode,
    burst() { for (let i = 0; i < 140; i++) parts.push(spawn('conf', true)); },
    stop() { cancelAnimationFrame(raf); window.removeEventListener('resize', resize); },
  };
}

// ───────────── Sayılar ─────────────

function countUp(root) {
  root.querySelectorAll('[data-count]').forEach((el) => {
    const target = Number(el.dataset.count) || 0;
    const dec = Number(el.dataset.dec) || 0;
    const fmt = new Intl.NumberFormat('tr-TR', { minimumFractionDigits: dec, maximumFractionDigits: dec });
    const dur = 1600;
    const t0 = performance.now() + 250;
    const step = (now) => {
      if (!el.isConnected) return;
      const k = Math.min(1, Math.max(0, (now - t0) / dur));
      const e = k === 1 ? 1 : 1 - Math.pow(2, -10 * k);
      el.textContent = fmt.format(target * e);
      if (k < 1) requestAnimationFrame(step);
    };
    requestAnimationFrame(step);
  });
}

// ───────────── Paylaşılabilir görsel ─────────────

async function summaryImage(slide, title, who) {
  const W = 1080;
  const H = 1350;
  const c = document.createElement('canvas');
  c.width = W;
  c.height = H;
  const x = c.getContext('2d');
  const g = x.createLinearGradient(0, 0, W, H);
  g.addColorStop(0, '#2e1065');
  g.addColorStop(0.55, '#7c3aed');
  g.addColorStop(1, '#db2777');
  x.fillStyle = g;
  x.fillRect(0, 0, W, H);
  const blob = (cx, cy, r, col) => { const rg = x.createRadialGradient(cx, cy, 0, cx, cy, r); rg.addColorStop(0, col); rg.addColorStop(1, 'rgba(0,0,0,0)'); x.fillStyle = rg; x.fillRect(0, 0, W, H); };
  blob(160, 200, 520, 'rgba(34,211,238,.45)');
  blob(980, 1180, 600, 'rgba(250,204,21,.35)');
  x.fillStyle = '#fff';
  x.font = '600 38px "Segoe UI", system-ui, sans-serif';
  x.globalAlpha = 0.8;
  x.fillText('FastFiles', 80, 120);
  x.globalAlpha = 1;
  x.font = '800 92px "Segoe UI", system-ui, sans-serif';
  x.fillText(title, 80, 230);
  x.font = '500 40px "Segoe UI", system-ui, sans-serif';
  x.globalAlpha = 0.85;
  x.fillText(who, 80, 295);
  x.globalAlpha = 1;
  const rows = slide.rows.slice(0, 6);
  rows.forEach((r, i) => {
    const col = i % 2;
    const row = Math.floor(i / 2);
    const bx = 80 + col * 470;
    const by = 360 + row * 240;
    x.fillStyle = 'rgba(255,255,255,.12)';
    x.beginPath();
    x.roundRect(bx, by, 440, 210, 36);
    x.fill();
    x.fillStyle = '#fff';
    x.font = '64px "Segoe UI Emoji", "Apple Color Emoji", sans-serif';
    x.fillText(r[0], bx + 34, by + 84);
    x.font = '800 54px "Segoe UI", system-ui, sans-serif';
    let val = r[1];
    while (x.measureText(val).width > 380 && val.length > 3) val = `${val.slice(0, -2)}…`;
    x.fillText(val, bx + 34, by + 152);
    x.font = '500 30px "Segoe UI", system-ui, sans-serif';
    x.globalAlpha = 0.8;
    x.fillText(r[2], bx + 34, by + 190);
    x.globalAlpha = 1;
  });
  x.fillStyle = 'rgba(0,0,0,.25)';
  x.beginPath();
  x.roundRect(80, 1110, W - 160, 150, 40);
  x.fill();
  x.fillStyle = '#fff';
  x.font = '76px "Segoe UI Emoji", "Apple Color Emoji", sans-serif';
  x.fillText(slide.persona.emoji, 120, 1212);
  x.font = '800 56px "Segoe UI", system-ui, sans-serif';
  x.fillText(slide.persona.title, 230, 1205);
  return new Promise((res) => c.toBlob(res, 'image/png'));
}

// ───────────── Hikâye oynatıcı ─────────────

export function closeRecap() {
  current?.close();
}

export function openRecap(data, opts) {
  closeRecap();
  const kind = opts.kind || 'year';
  const h = { esc: opts.esc, grad: opts.grad, face: opts.face, myName: opts.myName, range: opts.range || '' };
  const slides = buildSlides(data, kind, h);
  const title = kind === 'year' ? `${new Date(data.from).getFullYear()} Özetin` : 'Haftalık özet';

  const root = document.createElement('div');
  root.className = 'wr';
  root.setAttribute('role', 'dialog');
  root.setAttribute('aria-label', title);
  root.innerHTML = `
    <div class="wr-bg"><i class="b1"></i><i class="b2"></i><i class="b3"></i><canvas class="wr-fx"></canvas><div class="wr-grain"></div></div>
    <div class="wr-top">
      <div class="wr-bars">${slides.map(() => '<span><i></i></span>').join('')}</div>
      <div class="wr-head">
        <span class="wr-brand"><b>FastFiles</b> · ${opts.esc(title)}</span>
        <span class="wr-sp"></span>
        <button class="wr-ic" data-wr="pause" title="Duraklat (Boşluk)">❚❚</button>
        <button class="wr-skip" data-wr="skip" title="Özeti atla">Atla</button>
        <button class="wr-ic" data-wr="close" title="Kapat (Esc)">✕</button>
      </div>
    </div>
    <div class="wr-stage"></div>
    <div class="wr-hint">Dokun: ileri · Sol kenar: geri · Basılı tut: duraklat</div>`;
  document.body.appendChild(root);
  requestAnimationFrame(() => root.classList.add('on'));
  const stage = root.querySelector('.wr-stage');
  const bars = [...root.querySelectorAll('.wr-bars > span')];
  const fx = createFx(root.querySelector('.wr-fx'));
  let i = -1;
  let paused = false;
  let holdTimer = 0;
  let held = false;
  let closed = false;

  function setPaused(p) {
    paused = p;
    root.classList.toggle('paused', p);
    root.querySelector('[data-wr="pause"]').textContent = p ? '▶' : '❚❚';
  }

  function show(n) {
    if (n < 0) n = 0;
    if (n >= slides.length) return close();
    const dir = n >= i ? 1 : -1;
    i = n;
    // Duraklatılmışken ileri/geri gidilirse yeni slayt oynasın (yoksa içeriği görünmez kalır).
    if (paused) setPaused(false);
    const s = slides[i];
    bars.forEach((b, k) => {
      b.className = k < i ? 'done' : k === i ? 'now' : '';
      const fill = b.firstElementChild;
      fill.style.animation = 'none';
      void fill.offsetWidth;
      fill.style.animation = '';
    });
    bars[i].style.setProperty('--dur', `${s.final ? 1500 : SLIDE_MS}ms`);
    root.style.setProperty('--c1', s.c[0]);
    root.style.setProperty('--c2', s.c[1]);
    root.style.setProperty('--c3', s.c[2]);
    const old = stage.querySelector('.wr-slide:not(.out)');
    if (old) { old.classList.add('out'); old.style.setProperty('--dir', dir); setTimeout(() => old.remove(), 600); }
    const el = document.createElement('section');
    el.className = 'wr-slide';
    el.style.setProperty('--dir', dir);
    el.innerHTML = s.html;
    stage.appendChild(el);
    fx.setMode(s.fx || 'drift');
    countUp(el);
    root.classList.toggle('final', !!s.final);
    if (s.final) setTimeout(() => !closed && fx.burst(), 500);
  }

  bars.forEach((b, k) => b.firstElementChild.addEventListener('animationend', () => {
    if (k === i && !slides[i].final) show(i + 1);
  }));

  async function copyImage(btn) {
    const s = slides[slides.length - 1];
    try {
      const blob = await summaryImage(s, title.replace('Özetin', 'Özetim'), h.myName || '');
      await navigator.clipboard.write([new ClipboardItem({ 'image/png': blob })]);
      btn.textContent = '✓ Kopyalandı · sohbete yapıştır';
    } catch {
      btn.textContent = 'Kopyalanamadı';
    }
    setTimeout(() => { if (btn.isConnected) btn.textContent = '📋 Görseli kopyala'; }, 2600);
  }

  root.addEventListener('click', (e) => {
    const b = e.target.closest('[data-wr]');
    if (b) {
      e.stopPropagation();
      const a = b.dataset.wr;
      if (a === 'close' || a === 'skip') close();
      else if (a === 'pause') setPaused(!paused);
      else if (a === 'replay') show(0);
      else if (a === 'copy') copyImage(b);
    }
  });
  stage.addEventListener('pointerdown', (e) => {
    if (e.target.closest('button')) return;
    held = false;
    holdTimer = setTimeout(() => { held = true; setPaused(true); }, 220);
  });
  stage.addEventListener('pointerup', (e) => {
    clearTimeout(holdTimer);
    if (e.target.closest('button')) return;
    if (held) { setPaused(false); return; }
    if (slides[i]?.final) return;
    const r = root.getBoundingClientRect();
    show(e.clientX - r.left < r.width * 0.28 ? i - 1 : i + 1);
  });
  stage.addEventListener('pointerleave', () => { clearTimeout(holdTimer); if (held) { held = false; setPaused(false); } });

  const onKey = (e) => {
    if (e.key === 'Escape') { e.preventDefault(); close(); }
    else if (e.key === 'ArrowRight') { e.preventDefault(); show(i + 1); }
    else if (e.key === 'ArrowLeft') { e.preventDefault(); show(i - 1); }
    else if (e.key === ' ') { e.preventDefault(); setPaused(!paused); }
    else return;
    e.stopPropagation();
  };
  document.addEventListener('keydown', onKey, true);
  const onVis = () => { if (document.hidden) setPaused(true); };
  document.addEventListener('visibilitychange', onVis);

  function close() {
    if (closed) return;
    closed = true;
    document.removeEventListener('keydown', onKey, true);
    document.removeEventListener('visibilitychange', onVis);
    root.classList.remove('on');
    root.classList.add('bye');
    setTimeout(() => { fx.stop(); root.remove(); }, 450);
    if (current?.root === root) current = null;
    opts.onClose?.();
  }

  current = { root, close };
  show(0);
  return current;
}
