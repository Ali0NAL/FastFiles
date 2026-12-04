//! Tek tıkla ekran paylaşımı (`node` modülünün alt modülü).
//!
//! Akış:
//! 1. Paylaşan "Ekranımı paylaş" der: bir oturum açılır ve seçilen kişilere `ScreenOffer` gider.
//! 2. İzleyici kabul ederse paylaşana bağlanır (`ScreenWatch`). Paylaşan, izleyicinin bu oturuma
//!    davetli olduğunu TLS parmak iziyle doğrular; değilse reddeder.
//! 3. Ana ekran saniyede ~8 kez yakalanır, JPEG'e sıkıştırılır ve `u32 uzunluk + JPEG` olarak
//!    akıtılır (uzunluk 0 = bitti). Bağlantı diğer her şey gibi karşılıklı TLS ile şifrelidir.
//! 4. Ekran yalnızca en az bir izleyici bağlıyken yakalanır; tek yakalama tüm izleyicilere gider.

use super::*;
use tokio::sync::watch;

/// Hedef kare hızı.
const FPS: u64 = 8;
/// Bundan geniş ekranlar yarıya küçültülür (ağ ve işlemci yükü).
const MAX_WIDTH: u32 = 2200;
const JPEG_QUALITY: u8 = 62;
/// Bir JPEG karesinin kabul edilen en büyük boyutu (izleyici tarafında).
const MAX_FRAME_BYTES: usize = 12 * 1024 * 1024;
/// Kabul edilmeyen davet bu süre sonra unutulur.
const OFFER_TTL: Duration = Duration::from_secs(10 * 60);

pub struct Frame {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

struct Sharing {
    session: String,
    allowed: Vec<String>,
    viewers: Vec<String>,
    stop: CancellationToken,
    frames: watch::Sender<Option<Arc<Frame>>>,
}

#[derive(Default)]
pub struct State {
    sharing: Mutex<Option<Sharing>>,
    /// Bana gelen davetler: oturum → (paylaşanın parmak izi, zaman).
    offers: Mutex<HashMap<String, (String, Instant)>>,
    /// İzlediğim oturumlar: oturum → durdurma jetonu.
    watching: Mutex<HashMap<String, (u64, CancellationToken)>>,
    /// Her izlemeye verilen benzersiz numara (eski izleme yenisinin kaydını silmesin diye).
    watch_seq: std::sync::atomic::AtomicU64,
    /// İzlediğim ve çizim destekleyen oturumlar: oturum → (izleme numarası, çizim kuyruğu).
    ink_tx: Mutex<HashMap<String, (u64, tokio::sync::mpsc::UnboundedSender<Message>)>>,
}

/// Bir çizim mesajında en fazla bu kadar nokta.
const INK_MAX_POINTS: usize = 512;
/// İzleyici başına saniyede en fazla bu kadar çizim mesajı işlenir (fazlası atılır).
const INK_MAX_RATE: u32 = 60;
/// Çizim renkleri (arayüzle aynı sıra).
const INK_COLORS: u8 = 6;

impl State {
    /// Ekran paylaşıyor ya da izliyor muyum? (Otomatik güncelleme bu sırada uygulamayı kapatmaz.)
    pub fn busy(&self) -> bool {
        self.sharing.lock().unwrap().is_some() || !self.watching.lock().unwrap().is_empty()
    }
}

/// Ekranı yakalar ve JPEG'e çevirir (bloklayan iş; ayrı iş parçacığında çalışır).
/// Yalnızca Windows/macOS: Linux'ta ekran yakalama (xcap) kullanılmaz.
#[cfg(not(target_os = "linux"))]
fn capture(monitor: &xcap::Monitor) -> Result<Frame, String> {
    let img = monitor.capture_image().map_err(|e| e.to_string())?;
    let (mut w, mut h) = (img.width(), img.height());
    let mut rgba = img.into_raw();
    if w > MAX_WIDTH {
        // 2x2 piksel ortalamasıyla yarıya küçült.
        let (nw, nh) = (w / 2, h / 2);
        let mut out = vec![0u8; (nw * nh * 4) as usize];
        let stride = (w * 4) as usize;
        for y in 0..nh as usize {
            for x in 0..nw as usize {
                let i0 = (2 * y) * stride + (2 * x) * 4;
                let i1 = i0 + stride;
                let o = (y * nw as usize + x) * 4;
                for c in 0..3 {
                    let sum = rgba[i0 + c] as u32 + rgba[i0 + 4 + c] as u32 + rgba[i1 + c] as u32 + rgba[i1 + 4 + c] as u32;
                    out[o + c] = (sum / 4) as u8;
                }
                out[o + 3] = 255;
            }
        }
        rgba = out;
        w = nw;
        h = nh;
    }
    if w > u16::MAX as u32 || h > u16::MAX as u32 {
        return Err("Ekran çok büyük".into());
    }
    let mut jpeg = Vec::with_capacity((w * h / 6) as usize);
    jpeg_encoder::Encoder::new(&mut jpeg, JPEG_QUALITY)
        .encode(&rgba, w as u16, h as u16, jpeg_encoder::ColorType::Rgba)
        .map_err(|e| e.to_string())?;
    Ok(Frame { jpeg, width: w, height: h })
}

#[cfg(not(target_os = "linux"))]
fn primary_monitor() -> Result<xcap::Monitor, String> {
    let all = xcap::Monitor::all().map_err(|e| format!("Ekran bulunamadı: {e}"))?;
    let primary = all.iter().position(|m| m.is_primary().unwrap_or(false)).unwrap_or(0);
    all.into_iter().nth(primary).ok_or_else(|| "Ekran bulunamadı".to_string())
}

impl Node {
    fn emit_sharing(&self) {
        let info = self.extras.screen.sharing.lock().unwrap().as_ref().map(|s| (s.session.clone(), s.viewers.clone(), s.allowed.len()));
        let payload = match info {
            Some((session, viewers, invited)) => {
                let names: Vec<String> = viewers.iter().map(|fp| self.display_name(fp)).collect();
                json!({ "active": true, "session": session, "viewers": names, "invited": invited })
            }
            None => json!({ "active": false }),
        };
        self.emit("screen-sharing", payload);
    }

    fn display_name(&self, fp: &str) -> String {
        self.peers()
            .into_iter()
            .find(|p| p.fingerprint == fp)
            .map(|p| p.name)
            .or_else(|| self.chats.lock().unwrap().conversation_meta(fp).map(|m| m.0))
            .unwrap_or_else(|| "Biri".into())
    }

    /// Ekran paylaşımını başlatır: `key` birebir sohbetse o kişi, grupsa tüm üyeler davet edilir.
    /// Zaten paylaşılıyorsa yeni kişiler aynı oturuma eklenir.
    pub fn screen_share_start(self: &Arc<Self>, key: &str) -> Result<String, String> {
        let me = self.identity.fingerprint.clone();
        let targets: Vec<String> = match self.group_of(key) {
            Some((g, left)) => {
                if left || g.deleted {
                    return Err("Bu grubun üyesi değilsiniz".into());
                }
                g.members.iter().map(|m| m.fingerprint.clone()).filter(|f| *f != me).collect()
            }
            None if valid_fingerprint(key) => vec![key.to_string()],
            None => return Err("Geçersiz kişi".into()),
        };
        self.screen_share_with(&targets)
    }

    /// Ekranı seçilen kişilerle paylaşır. Zaten paylaşılıyorsa yeni kişiler aynı oturuma eklenir;
    /// tek yakalama tüm izleyicilere gider (birden fazla kişi aynı anda izleyebilir).
    pub fn screen_share_with(self: &Arc<Self>, fingerprints: &[String]) -> Result<String, String> {
        let me = self.identity.fingerprint.clone();
        let mut targets: Vec<String> = Vec::new();
        for f in fingerprints.iter().take(64) {
            if valid_fingerprint(f) && *f != me && !targets.contains(f) {
                targets.push(f.clone());
            }
        }
        if targets.is_empty() {
            return Err("Paylaşılacak kişi seçilmedi".into());
        }
        let online: Vec<Peer> = self.peers().into_iter().filter(|p| !p.blocked && targets.contains(&p.fingerprint)).collect();
        if online.is_empty() {
            return Err("Paylaşılacak kişi çevrimiçi değil".into());
        }
        // Linux'ta ekran yakalama derlenmediğinden paylaşım desteklenmez (izleme çalışır).
        #[cfg(target_os = "linux")]
        {
            return Err("Ekran paylaşımı bu sistemde (Linux) desteklenmiyor".into());
        }
        // Ekran yakalanabiliyor mu? (Hata varsa davet göndermeden söyle.)
        #[cfg(not(target_os = "linux"))]
        primary_monitor()?;
        let (session, fresh) = {
            let mut guard = self.extras.screen.sharing.lock().unwrap();
            match guard.as_mut() {
                Some(s) => {
                    for t in &targets {
                        if !s.allowed.contains(t) {
                            s.allowed.push(t.clone());
                        }
                    }
                    (s.session.clone(), false)
                }
                None => {
                    let (tx, _) = watch::channel(None);
                    let s = Sharing {
                        session: uuid::Uuid::new_v4().to_string(),
                        allowed: targets.clone(),
                        viewers: Vec::new(),
                        stop: self.shutdown.child_token(),
                        frames: tx,
                    };
                    let id = s.session.clone();
                    *guard = Some(s);
                    (id, true)
                }
            }
        };
        if fresh {
            self.spawn_capture();
        }
        for peer in online {
            let node = self.clone();
            let session = session.clone();
            tokio::spawn(async move {
                let msg = Message::ScreenOffer { device: node.device_info(), session };
                if let Ok(mut s) = node.connect(&node.candidates(&peer), Some(peer.fingerprint.clone())).await {
                    if write_msg(&mut s, &msg).await.is_ok() {
                        let _ = timeout(Duration::from_secs(5), read_msg_max(&mut s, 4096)).await;
                    }
                    let _ = s.shutdown().await;
                }
            });
        }
        self.emit_sharing();
        Ok(session)
    }

    /// Linux'ta ekran yakalama yok: paylaşım başlatma zaten reddedilir, bu çağrılmaz.
    #[cfg(target_os = "linux")]
    fn spawn_capture(self: &Arc<Self>) {}

    /// Yakalama döngüsü: izleyici varken saniyede ~8 kare üretir.
    #[cfg(not(target_os = "linux"))]
    fn spawn_capture(self: &Arc<Self>) {
        let Some((stop, tx)) = self.extras.screen.sharing.lock().unwrap().as_ref().map(|s| (s.stop.clone(), s.frames.clone())) else {
            return;
        };
        std::thread::spawn(move || {
            let monitor = match primary_monitor() {
                Ok(m) => m,
                Err(e) => {
                    eprintln!("[fastfiles] ekran paylaşımı: {e}");
                    return;
                }
            };
            let interval = Duration::from_millis(1000 / FPS);
            while !stop.is_cancelled() {
                if tx.receiver_count() == 0 {
                    std::thread::sleep(Duration::from_millis(150));
                    continue;
                }
                let t0 = Instant::now();
                match capture(&monitor) {
                    Ok(f) => {
                        tx.send_replace(Some(Arc::new(f)));
                    }
                    Err(e) => {
                        eprintln!("[fastfiles] ekran yakalanamadı: {e}");
                        std::thread::sleep(Duration::from_millis(500));
                    }
                }
                if let Some(rest) = interval.checked_sub(t0.elapsed()) {
                    std::thread::sleep(rest);
                }
            }
        });
    }

    pub fn screen_share_stop(self: &Arc<Self>) {
        let Some(s) = self.extras.screen.sharing.lock().unwrap().take() else { return };
        s.stop.cancel();
        let targets = s.allowed.clone();
        for peer in self.peers().into_iter().filter(|p| targets.contains(&p.fingerprint)) {
            let node = self.clone();
            let session = s.session.clone();
            tokio::spawn(async move {
                let msg = Message::ScreenEnd { device: node.device_info(), session };
                if let Ok(mut st) = node.connect(&node.candidates(&peer), Some(peer.fingerprint.clone())).await {
                    if write_msg(&mut st, &msg).await.is_ok() {
                        let _ = timeout(Duration::from_secs(5), read_msg_max(&mut st, 4096)).await;
                    }
                    let _ = st.shutdown().await;
                }
            });
        }
        self.emit_sharing();
    }

    /// İzleyiciye kareleri akıtır (paylaşan tarafta).
    pub(super) async fn serve_screen(&self, viewer: String, session: String, mut rd: SrvRead, mut wr: SrvWrite) -> Result<(), String> {
        let found = {
            let mut guard = self.extras.screen.sharing.lock().unwrap();
            match guard.as_mut() {
                Some(s) if s.session == session && s.allowed.contains(&viewer) && !self.is_blocked(&viewer) => {
                    s.viewers.push(viewer.clone());
                    Some((s.frames.subscribe(), s.stop.clone()))
                }
                _ => None,
            }
        };
        let Some((mut rx, stop)) = found else {
            let _ = write_msg(&mut wr, &Message::ChatReject { reason: "denied".into() }).await;
            return Ok(());
        };
        self.emit_sharing();
        // İzleyicinin çizimleri aynı bağlantıdan gelir; ekranın üstündeki şeffaf katmanda gösterilir
        // (bkz. lib.rs "screen-ink"). Bağlantı kapanınca bu döngü yalnızca bekler.
        let viewer_name = self.display_name(&viewer);
        let ink = async {
            let mut window = (Instant::now(), 0u32);
            loop {
                match read_msg_max(&mut rd, 64 * 1024).await {
                    Ok(Message::ScreenInk { stroke, color, points, end, clear }) => {
                        if window.0.elapsed() >= Duration::from_secs(1) {
                            window = (Instant::now(), 0);
                        }
                        window.1 += 1;
                        if window.1 > INK_MAX_RATE {
                            continue;
                        }
                        let points: Vec<[u16; 2]> = points.into_iter().take(INK_MAX_POINTS).map(|[x, y]| [x.min(10_000), y.min(10_000)]).collect();
                        self.emit(
                            "screen-ink",
                            json!({ "viewer": viewer, "name": viewer_name, "stroke": stroke, "color": color % INK_COLORS, "points": points, "end": end, "clear": clear }),
                        );
                    }
                    Ok(_) => {}
                    Err(_) => std::future::pending::<()>().await,
                }
            }
        };
        let result = async {
            // İlk kareyi bekle (yakalama döngüsü izleyici gelince başlar).
            let first = loop {
                if let Some(f) = rx.borrow_and_update().clone() {
                    break f;
                }
                tokio::select! {
                    r = rx.changed() => if r.is_err() { return Ok(()) },
                    _ = stop.cancelled() => return Ok(()),
                    _ = sleep(Duration::from_secs(10)) => return Err("Ekran yakalanamadı".to_string()),
                }
            };
            write_msg(&mut wr, &Message::ScreenStart { width: first.width, height: first.height, ink: true }).await.map_err(|e| e.to_string())?;
            let mut frame = first;
            loop {
                // İzleyici donarsa (okumayı bırakırsa) yazma sonsuza kadar beklemesin: görev, bağlantı
                // ve kimse izlemezken süren ekran yakalama sızıyordu.
                let send = async {
                    wr.write_all(&(frame.jpeg.len() as u32).to_be_bytes()).await?;
                    wr.write_all(&frame.jpeg).await?;
                    wr.flush().await
                };
                tokio::select! {
                    r = timeout(Duration::from_secs(15), send) => r.map_err(|_| "İzleyici yanıt vermiyor".to_string())?.map_err(|e| e.to_string())?,
                    _ = stop.cancelled() => break,
                }
                tokio::select! {
                    r = rx.changed() => if r.is_err() { break },
                    _ = stop.cancelled() => break,
                }
                match rx.borrow_and_update().clone() {
                    Some(f) => frame = f,
                    None => break,
                }
            }
            let _ = wr.write_all(&0u32.to_be_bytes()).await;
            let _ = wr.flush().await;
            Ok(())
        };
        let result = tokio::select! {
            r = result => r,
            _ = ink => Ok(()),
        };
        // Bu izleyicinin ekranda kalan çizimleri silinsin.
        self.emit("screen-ink", json!({ "viewer": viewer, "name": viewer_name, "stroke": 0, "color": 0, "points": [], "end": true, "clear": true }));
        if let Some(s) = self.extras.screen.sharing.lock().unwrap().as_mut() {
            if let Some(i) = s.viewers.iter().position(|v| *v == viewer) {
                s.viewers.remove(i);
            }
        }
        self.emit_sharing();
        result
    }

    // ───────────── İzleyici tarafı ─────────────

    pub(super) fn accept_screen_offer(&self, device: &DeviceInfo, session: &str) {
        let fp = device.fingerprint.clone();
        if self.is_blocked(&fp) || !valid_message_id(session) {
            return;
        }
        {
            let mut offers = self.extras.screen.offers.lock().unwrap();
            offers.retain(|_, (_, t)| t.elapsed() < OFFER_TTL);
            // Aynı kişiden aynı anda tek davet.
            offers.retain(|_, (from, _)| *from != fp);
            offers.insert(session.to_string(), (fp.clone(), Instant::now()));
        }
        self.emit("screen-offer", json!({ "session": session, "fingerprint": fp, "name": sanitize_name(&device.name) }));
    }

    pub(super) fn accept_screen_end(&self, fp: &str, session: &str) {
        let removed = {
            let mut offers = self.extras.screen.offers.lock().unwrap();
            match offers.get(session) {
                Some((from, _)) if from == fp => offers.remove(session).is_some(),
                _ => false,
            }
        };
        if removed {
            if let Some((_, t)) = self.extras.screen.watching.lock().unwrap().remove(session) {
                t.cancel();
            }
            self.emit("screen-end", json!({ "session": session }));
        }
    }

    /// Paylaşıma bağlanır ve her kareyi `on_frame`'e verir; paylaşım bitince döner.
    /// `on_frame` false döndürürse (pencere kapandı) izleme biter.
    pub async fn screen_watch(
        self: &Arc<Self>,
        session: &str,
        mut on_start: impl FnMut(u32, u32, bool) + Send,
        mut on_frame: impl FnMut(Vec<u8>) -> bool + Send,
    ) -> Result<(), String> {
        let sharer = self.extras.screen.offers.lock().unwrap().get(session).map(|o| o.0.clone()).ok_or("Bu paylaşım artık yok")?;
        let peer = self.peers().into_iter().find(|p| p.fingerprint == sharer).ok_or("Paylaşan kişi çevrimdışı")?;
        let stop = self.shutdown.child_token();
        let my_id = self.extras.screen.watch_seq.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if let Some((_, old)) = self.extras.screen.watching.lock().unwrap().insert(session.to_string(), (my_id, stop.clone())) {
            old.cancel();
        }
        let result = async {
            let mut s = self.connect(&self.candidates(&peer), Some(peer.fingerprint.clone())).await?;
            write_msg(&mut s, &Message::ScreenWatch { device: self.device_info(), session: session.to_string() })
                .await
                .map_err(|e| e.to_string())?;
            let start = tokio::select! {
                r = timeout(Duration::from_secs(15), read_msg_max(&mut s, 4096)) => r.map_err(|_| "Paylaşan yanıt vermedi".to_string())?.map_err(|e| e.to_string())?,
                _ = stop.cancelled() => return Ok(()),
            };
            let ink = match start {
                Message::ScreenStart { width, height, ink } => {
                    on_start(width, height, ink);
                    ink
                }
                Message::ChatReject { .. } => return Err("Paylaşan izin vermedi".into()),
                _ => return Err("Beklenmeyen yanıt".into()),
            };
            // Okuma (kareler) ve yazma (çizimler) ayrılır: çizim, kare okumasını yarıda kesmesin.
            let (mut s, mut wr) = tokio::io::split(s);
            let (tx, mut ink_rx) = tokio::sync::mpsc::unbounded_channel::<Message>();
            if ink {
                self.extras.screen.ink_tx.lock().unwrap().insert(session.to_string(), (my_id, tx.clone()));
            }
            let _keep = tx;
            tokio::spawn(async move {
                while let Some(m) = ink_rx.recv().await {
                    if write_msg(&mut wr, &m).await.is_err() {
                        break;
                    }
                }
                let _ = wr.shutdown().await;
            });
            loop {
                let mut len = [0u8; 4];
                tokio::select! {
                    r = s.read_exact(&mut len) => { r.map_err(|_| "Bağlantı koptu".to_string())?; }
                    _ = stop.cancelled() => break,
                }
                let len = u32::from_be_bytes(len) as usize;
                if len == 0 {
                    break;
                }
                if len > MAX_FRAME_BYTES {
                    return Err("Geçersiz kare".into());
                }
                let mut buf = vec![0u8; len];
                tokio::select! {
                    r = s.read_exact(&mut buf) => { r.map_err(|_| "Bağlantı koptu".to_string())?; }
                    _ = stop.cancelled() => break,
                }
                if !on_frame(buf) {
                    break;
                }
            }
            // Çizim kuyruğu kapanınca yazan görev bağlantıyı kapatır.
            Ok(())
        }
        .await;
        // Yalnızca kendi kaydımı sil: aynı oturum ikinci kez izlenmeye başlandıysa yenisinin
        // durdurma jetonu silinmesin (silinirse yeni izleme durdurulamıyordu).
        {
            let mut watching = self.extras.screen.watching.lock().unwrap();
            if watching.get(session).is_some_and(|(id, _)| *id == my_id) {
                watching.remove(session);
            }
        }
        {
            let mut ink = self.extras.screen.ink_tx.lock().unwrap();
            if ink.get(session).is_some_and(|(id, _)| *id == my_id) {
                ink.remove(session);
            }
        }
        result
    }

    /// İzlediğim paylaşımın ekranına çizim gönderir (paylaşan çizimi desteklemiyorsa hata).
    pub fn screen_ink(&self, session: &str, stroke: u32, color: u8, points: Vec<[u16; 2]>, end: bool, clear: bool) -> Result<(), String> {
        let tx = self.extras.screen.ink_tx.lock().unwrap().get(session).map(|(_, tx)| tx.clone()).ok_or("Bu paylaşımda çizim yapılamıyor")?;
        let points = points.into_iter().take(INK_MAX_POINTS).map(|[x, y]| [x.min(10_000), y.min(10_000)]).collect();
        tx.send(Message::ScreenInk { stroke, color: color % INK_COLORS, points, end, clear }).map_err(|_| "İzleme bitti".to_string())
    }

    pub fn screen_watch_stop(&self, session: &str) {
        if let Some((_, t)) = self.extras.screen.watching.lock().unwrap().remove(session) {
            t.cancel();
        }
    }

    /// Daveti reddet / kapat.
    pub fn screen_dismiss(&self, session: &str) {
        self.extras.screen.offers.lock().unwrap().remove(session);
        self.screen_watch_stop(session);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gerçek ekranı yakalar (yalnızca masaüstü oturumunda anlamlı): `cargo test -- --ignored capture`
    #[test]
    #[ignore]
    #[cfg(not(target_os = "linux"))]
    fn capture_primary_screen() {
        let m = primary_monitor().unwrap();
        let t = Instant::now();
        let mut last = None;
        for _ in 0..5 {
            last = Some(capture(&m).unwrap());
        }
        let f = last.unwrap();
        let per = t.elapsed() / 5;
        eprintln!("kare: {}x{} {} KB, {:?}/kare", f.width, f.height, f.jpeg.len() / 1024, per);
        assert!(f.jpeg.starts_with(&[0xFF, 0xD8]));
        assert!(f.width <= MAX_WIDTH);
    }
}
