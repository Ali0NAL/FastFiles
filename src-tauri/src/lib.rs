mod applock;
mod chat;
mod clipboard;
mod config;
mod discovery;
mod games;
mod node;
mod pipeline;
mod protocol;
mod resume;
mod shell;
mod store;
mod tls;
pub mod update;

use chat::{ChatMessage, ConversationSummary};
use config::Settings;
use tauri_plugin_notification::NotificationExt;
use node::{Decision, Emitter, Node, Peer, Transfer};
use protocol::{DeviceInfo, DEFAULT_PORT};
use serde::Serialize;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter as _, Manager, RunEvent, State, WindowEvent};

type NodeState<'a> = State<'a, Arc<Node>>;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    device: DeviceInfo,
    ips: Vec<String>,
    settings: Settings,
    peers: Vec<Peer>,
    transfers: Vec<Transfer>,
    conversations: Vec<ConversationSummary>,
    update: UpdateState,
    avatars: std::collections::HashMap<String, String>,
    shares: Vec<ShareSummary>,
    polls: Vec<PollView>,
    games: Vec<GameView>,
    game_catalog: Vec<games::GameDef>,
}

// async: ana iş parçacığında (pencere) çalışmasın; liste hesaplanırken arayüz donmasın.
#[tauri::command]
async fn get_snapshot(node: NodeState<'_>) -> Result<Snapshot, String> {
    Ok(snapshot_of(&node))
}

fn snapshot_of(node: &Node) -> Snapshot {
    Snapshot {
        device: node.device_info(),
        ips: discovery::local_ips(),
        settings: node.settings(),
        peers: node.peers(),
        transfers: node.transfers(),
        conversations: node.chat_summaries(),
        update: update_state_of(&node),
        avatars: node.avatars(),
        shares: node.share_list(),
        polls: node.poll_list(),
        games: node.game_list(),
        game_catalog: games::CATALOG.to_vec(),
    }
}

#[tauri::command]
fn update_settings(
    app: AppHandle,
    node: NodeState,
    device_name: Option<String>,
    download_dir: Option<String>,
    close_to_tray: Option<bool>,
    onboarded: Option<bool>,
    compress: Option<bool>,
    speed_limit_mb: Option<u32>,
    shell_menu: Option<bool>,
    theme: Option<String>,
    appearance: Option<String>,
    lock_minutes: Option<u32>,
    seat: Option<u8>,
    work_avatar: Option<u8>,
    hotkeys: Option<bool>,
    autostart: Option<bool>,
) -> Result<Settings, String> {
    if let Some(name) = &device_name {
        if name.trim().is_empty() {
            return Err("Cihaz adı boş olamaz".into());
        }
    }
    if let Some(dir) = &download_dir {
        std::fs::create_dir_all(dir).map_err(|e| format!("Klasör kullanılamıyor: {e}"))?;
    }
    Ok(node.update_settings(|s| {
        if let Some(v) = device_name {
            s.device_name = v.trim().chars().take(40).collect();
        }
        if let Some(v) = download_dir {
            s.download_dir = v;
        }
        if let Some(v) = close_to_tray {
            s.close_to_tray = v;
        }
        if let Some(v) = onboarded {
            s.onboarded = v;
        }
        if let Some(v) = compress {
            s.compress = v;
        }
        if let Some(v) = speed_limit_mb {
            s.speed_limit_mb = v.min(10_000);
        }
        if let Some(v) = theme.filter(|t| THEMES.contains(&t.as_str())) {
            s.theme = v;
        }
        if let Some(v) = appearance.filter(|a| ["system", "light", "dark"].contains(&a.as_str())) {
            s.appearance = v;
        }
        if let Some(v) = lock_minutes {
            s.lock_minutes = v.min(24 * 60);
        }
        if let Some(v) = seat {
            s.seat = if v > protocol::MAX_SEAT { 0 } else { v };
        }
        if let Some(v) = work_avatar {
            s.work_avatar = if v > protocol::WORK_AVATARS { 0 } else { v };
        }
        if let Some(v) = hotkeys {
            s.hotkeys = v;
            apply_hotkeys(&app, v);
        }
        if let Some(v) = autostart {
            s.autostart = v;
            std::thread::spawn(move || shell::apply_autostart(v));
        }
        if let Some(v) = shell_menu {
            s.shell_menu = v;
            std::thread::spawn(move || shell::apply(v));
        }
    }))
}

const THEMES: [&str; 6] = ["mor", "okyanus", "orman", "gunbatimi", "gul", "grafit"];

// ───────────────────────────── Uygulama kilidi ─────────────────────────────

type LockState<'a> = State<'a, Arc<applock::AppLock>>;

#[tauri::command]
fn lock_state(lock: LockState) -> applock::LockState {
    lock.state()
}

#[tauri::command]
fn unlock_app(lock: LockState, pin: String) -> Result<(), String> {
    lock.unlock(&pin)
}

#[tauri::command]
fn lock_app(lock: LockState) -> Result<(), String> {
    lock.lock()
}

/// PIN belirler, değiştirir ya da (`pin` boşsa) kaldırır.
#[tauri::command]
fn set_app_pin(lock: LockState, pin: Option<String>, current: Option<String>) -> Result<applock::LockState, String> {
    lock.set_pin(pin.as_deref(), current.as_deref())?;
    Ok(lock.state())
}

/// "PIN'imi unuttum": mesajlar ve aktarım geçmişi silinir, PIN kaldırılır.
#[tauri::command]
fn forget_pin(lock: LockState, node: NodeState) -> applock::LockState {
    node.wipe_private_data();
    lock.forget();
    lock.state()
}

/// async: senkron Tauri komutları tokio çalışma ortamının dışında (ana iş parçacığında) çalışır;
/// `send_typing` arka planda görev başlattığı için orada panikler ve uygulama kapanırdı.
#[tauri::command]
async fn send_typing(node: NodeState<'_>, key: String) -> Result<(), String> {
    node.inner().send_typing(&key);
    Ok(())
}

// ───────────────────────────── Durum ve sohbet olayları ─────────────────────────────
// Arka planda görev başlatanlar `async`: Tokio çalışma ortamında çalışmaları gerekir.

#[tauri::command]
fn set_status(node: NodeState, status: String) -> Result<Settings, String> {
    node.set_status(&status)
}

#[tauri::command]
async fn chat_react(node: NodeState<'_>, key: String, id: String, emoji: String) -> Result<ChatMessage, String> {
    node.inner().chat_react(&key, &id, &emoji)
}

/// Mesajı sohbette sabitle / sabitlemeyi kaldır (sohbetteki herkese gider).
#[tauri::command]
async fn chat_pin(node: NodeState<'_>, key: String, id: String, on: bool) -> Result<ChatMessage, String> {
    node.inner().chat_pin(&key, &id, on)
}

/// Tüm sohbetlerde arama.
#[tauri::command]
async fn chat_search(node: NodeState<'_>, query: String) -> Result<Vec<chat::SearchHit>, String> {
    Ok(node.inner().chat_search(&query))
}

#[tauri::command]
async fn chat_edit(node: NodeState<'_>, key: String, id: String, text: String) -> Result<ChatMessage, String> {
    node.inner().chat_edit(&key, &id, &text)
}

#[tauri::command]
async fn chat_delete(node: NodeState<'_>, key: String, id: String) -> Result<ChatMessage, String> {
    node.inner().chat_delete(&key, &id)
}

#[tauri::command]
async fn chat_nudge(node: NodeState<'_>, fingerprint: String) -> Result<(), String> {
    node.inner().chat_nudge(&fingerprint)
}

/// Sanal ofis: bir kişiye "koltuğunu bana bırak" isteği gönderir.
#[tauri::command]
async fn seat_request(node: NodeState<'_>, fingerprint: String, seat: u8) -> Result<(), String> {
    node.inner().seat_request(&fingerprint, seat)
}

/// Koltuk isteğine yanıt (kabul/ret).
#[tauri::command]
async fn seat_reply(node: NodeState<'_>, fingerprint: String, seat: u8, ok: bool) -> Result<(), String> {
    node.inner().seat_reply(&fingerprint, seat, ok)
}

/// Eğlence modu (oyunlar, ekran animasyonları, dürtme, birlikte izle, 3B ofis) açık mı?
/// Uygulama her açılışta iş modunda başlar; iş modunda bu özelliklerin Windows bildirimleri
/// gösterilmez, pencere öne getirilmez ve titretilmez.
static FUN_MODE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn fun_mode() -> bool {
    FUN_MODE.load(std::sync::atomic::Ordering::Relaxed)
}

#[tauri::command]
fn set_fun_mode(on: bool) {
    FUN_MODE.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Sohbete ekran animasyonu gönderir: "gift" | "heart" | "bullet".
#[tauri::command]
async fn chat_effect(node: NodeState<'_>, key: String, effect: String) -> Result<(), String> {
    node.inner().chat_effect(&key, &effect)
}

/// Çevrimdışı kişiye dosya bırakır (çevrimiçi olunca gider).
#[tauri::command]
async fn chat_queue_files(node: NodeState<'_>, fingerprint: String, name: String, paths: Vec<String>) -> Result<(), String> {
    node.inner().chat_queue_files(&fingerprint, &name, paths).await
}

// ───────────────────────────── Ekran görüntüsü ─────────────────────────────

/// Ekran alıntısı aracını açar; seçilen alanı PNG olarak döndürür ve pencereyi öne getirir.
#[tauri::command]
async fn screen_clip(app: AppHandle, node: NodeState<'_>) -> Result<tauri::ipc::Response, String> {
    let png = node.inner().screen_clip().await;
    show_main(&app);
    Ok(tauri::ipc::Response::new(png?))
}

#[tauri::command]
fn screen_clip_cancel(node: NodeState) {
    node.screen_clip_cancel();
}

/// Üzerine çizilmiş resmi gönderir. Gövde ham PNG; hedef başlıklarda:
/// `x-key` (sohbet anahtarı) ya da `x-peers` (virgülle ayrılmış cihaz kimlikleri), `x-stamp`.
#[tauri::command]
async fn send_png(node: NodeState<'_>, request: tauri::ipc::Request<'_>) -> Result<(), String> {
    let tauri::ipc::InvokeBody::Raw(data) = request.body() else {
        return Err("Resim verisi yok".into());
    };
    let header = |k: &str| request.headers().get(k).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let key = header("x-key");
    let peers: Vec<String> = header("x-peers").split(',').filter(|s| !s.is_empty()).map(str::to_string).collect();
    let stamp = header("x-stamp");
    node.inner().send_png(data, (!key.is_empty()).then_some(key.as_str()), &peers, &stamp).await
}

// ───────────────────────────── Ekran paylaşımı ─────────────────────────────

#[tauri::command]
async fn screen_share_start(node: NodeState<'_>, key: String) -> Result<String, String> {
    node.inner().screen_share_start(&key)
}

/// Ekranı seçilen kişilerle paylaşır (üst çubuktaki "Ekranı paylaş").
#[tauri::command]
async fn screen_share_with(node: NodeState<'_>, fingerprints: Vec<String>) -> Result<String, String> {
    node.inner().screen_share_with(&fingerprints)
}

#[tauri::command]
async fn screen_share_stop(node: NodeState<'_>) -> Result<(), String> {
    node.inner().screen_share_stop();
    Ok(())
}

/// Paylaşımı izler: kareler (JPEG) kanaldan ham bayt olarak gelir; ilk mesaj boyutlardır.
/// Paylaşım bitince ya da izleme durdurulunca döner.
#[tauri::command]
async fn screen_watch(
    node: NodeState<'_>,
    session: String,
    on_frame: tauri::ipc::Channel<tauri::ipc::InvokeResponseBody>,
) -> Result<(), String> {
    let start_channel = on_frame.clone();
    node.inner()
        .screen_watch(
            &session,
            move |w, h, ink| {
                let _ = start_channel.send(tauri::ipc::InvokeResponseBody::Json(format!("{{\"width\":{w},\"height\":{h},\"ink\":{ink}}}")));
            },
            move |jpeg| on_frame.send(tauri::ipc::InvokeResponseBody::Raw(jpeg)).is_ok(),
        )
        .await
}

#[tauri::command]
fn screen_watch_stop(node: NodeState, session: String) {
    node.screen_watch_stop(&session);
}

/// İzlenen ekrana çizim (noktalar 0–10000 ekran oranı).
#[tauri::command]
fn screen_ink(node: NodeState, session: String, stroke: u32, color: u8, points: Vec<[u16; 2]>, end: bool, clear: bool) -> Result<(), String> {
    node.screen_ink(&session, stroke, color, points, end, clear)
}

/// Paylaşan tarafta izleyicilerin çizimlerini gösteren şeffaf, tıklamaları geçiren katman
/// (paylaşılan ana ekranın tamamını kaplar). Paylaşım bitince kapanır.
fn ensure_ink_overlay(app: &AppHandle) {
    if app.get_webview_window("ink").is_some() {
        return;
    }
    let Some(mon) = app.primary_monitor().ok().flatten() else { return };
    let built = tauri::WebviewWindowBuilder::new(app, "ink", tauri::WebviewUrl::App("ink.html".into()))
        .title("FastFiles çizim katmanı")
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .focused(false)
        .shadow(false)
        .visible(false)
        .build();
    if let Ok(w) = built {
        let _ = w.set_position(*mon.position());
        let _ = w.set_size(*mon.size());
        let _ = w.set_ignore_cursor_events(true);
        let _ = w.show();
    }
}

fn close_ink_overlay(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("ink") {
        let _ = w.close();
    }
}

#[tauri::command]
fn screen_dismiss(node: NodeState, session: String) {
    node.screen_dismiss(&session);
}

// ───────────────────────────── Birlikte izle ─────────────────────────────

/// Sohbetteki kişilerle YouTube videosu izleme odası açar (ya da açık odada videoyu değiştirir).
#[tauri::command]
async fn watch_start(node: NodeState<'_>, key: String, video: String, title: String, position: f64) -> Result<node::watch::WatchView, String> {
    node.inner().watch_start(&key, &video, &title, position)
}

#[tauri::command]
async fn watch_act(node: NodeState<'_>, id: String, action: node::watch::WatchAction) -> Result<(), String> {
    node.inner().watch_act(&id, action)
}

#[tauri::command]
async fn watch_close(node: NodeState<'_>, id: String) -> Result<(), String> {
    node.inner().watch_close(&id);
    Ok(())
}

#[tauri::command]
fn watch_list(node: NodeState) -> Vec<node::watch::WatchView> {
    node.watch_list()
}

// ───────────────────────────── Telefon ─────────────────────────────

#[tauri::command]
async fn phone_start(node: NodeState<'_>) -> Result<serde_json::Value, String> {
    node.inner().phone_start().await
}

#[tauri::command]
fn phone_stop(node: NodeState) {
    node.phone_stop();
}

#[tauri::command]
fn phone_offer(node: NodeState, paths: Vec<String>) -> Result<serde_json::Value, String> {
    node.phone_offer(paths)
}

#[tauri::command]
fn phone_unoffer(node: NodeState, index: usize) -> serde_json::Value {
    node.phone_unoffer(index)
}

/// Pencereyi öne getirir (kısayolla açılan hızlı gönderim için).
#[tauri::command]
fn show_window(app: AppHandle) {
    show_main(&app);
}

// ───────────────────────────── Ekran kenarı bırakma alanı ─────────────────────────────
// Ana ekranın kenarında ince, her zaman üstte duran bir şerit ("dock" penceresi). Üstüne dosya
// sürüklenince genişleyip kişileri gösterir; bir kişinin üstüne bırakılan dosyalar ona gider.

/// Şeridin hangi kenarda olduğu ("left" / "right").
static DOCK_SIDE: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
const DOCK_THIN: f64 = 14.0;
const DOCK_THIN_H: f64 = 150.0;
const DOCK_WIDE: f64 = 330.0;
const DOCK_WIDE_H: f64 = 480.0;

/// Şeridi yerleştirir: kapalıyken ince tutamak, açıkken kişi paneli (mantıksal piksel).
fn place_dock(app: &AppHandle, open: bool) {
    let Some(w) = app.get_webview_window("dock") else { return };
    let Some(mon) = app.primary_monitor().ok().flatten() else { return };
    let scale = mon.scale_factor();
    let (mx, my) = (mon.position().x as f64, mon.position().y as f64);
    let (mw, mh) = (mon.size().width as f64, mon.size().height as f64);
    let (lw, lh) = if open { (DOCK_WIDE, DOCK_WIDE_H.min(mh / scale - 40.0)) } else { (DOCK_THIN, DOCK_THIN_H) };
    let (pw, ph) = (lw * scale, lh * scale);
    let right = DOCK_SIDE.lock().unwrap().as_str() == "right";
    let x = if right { mx + mw - pw } else { mx };
    // Tutamak ekranın yaklaşık %40 yüksekliğinde; panel aynı merkezde açılır.
    let cy = my + mh * 0.4;
    let y = (cy - ph / 2.0).clamp(my, my + mh - ph);
    let _ = w.set_size(tauri::PhysicalSize::new(pw.round() as u32, ph.round() as u32));
    let _ = w.set_position(tauri::PhysicalPosition::new(x.round() as i32, y.round() as i32));
}

/// Bırakma alanını açar/kapatır ya da kenarını değiştirir (ayar arayüzde tutulur).
#[tauri::command]
fn dock_set(app: AppHandle, enabled: bool, side: String) {
    *DOCK_SIDE.lock().unwrap() = if side == "right" { "right".into() } else { "left".into() };
    if !enabled || cfg!(target_os = "linux") {
        if let Some(w) = app.get_webview_window("dock") {
            let _ = w.close();
        }
        return;
    }
    if app.get_webview_window("dock").is_none() {
        let built = tauri::WebviewWindowBuilder::new(&app, "dock", tauri::WebviewUrl::App("dock.html".into()))
            .title("FastFiles bırakma alanı")
            .decorations(false)
            .transparent(true)
            .always_on_top(true)
            .skip_taskbar(true)
            .resizable(false)
            .focused(false)
            .shadow(false)
            .visible(false)
            .build();
        if built.is_err() {
            return;
        }
    }
    place_dock(&app, false);
    if let Some(w) = app.get_webview_window("dock") {
        let _ = w.show();
    }
}

/// Sürükleme şeridin üstüne gelince panel açılır, çıkınca / bırakınca kapanır.
#[tauri::command]
fn dock_expand(app: AppHandle, open: bool) {
    place_dock(&app, open);
}

/// Panelde kişi seçmeden bırakılan dosyalar: ana pencerede "kime gönderilsin?" sorulur.
#[tauri::command]
fn dock_to_main(app: AppHandle, paths: Vec<String>) {
    show_main(&app);
    queue_send(&app, paths);
}

/// Pencereyi kısa süre sağa sola sallar (dürtme).
fn shake_window(app: &AppHandle) {
    let Some(w) = app.get_webview_window("main") else { return };
    if w.is_maximized().unwrap_or(false) || w.is_fullscreen().unwrap_or(false) {
        return;
    }
    let Ok(pos) = w.outer_position() else { return };
    std::thread::spawn(move || {
        for (i, dx) in [14, -14, 11, -11, 8, -8, 4, -4, 0].iter().enumerate() {
            let dy = if i % 2 == 0 { 3 } else { -3 };
            let _ = w.set_position(tauri::PhysicalPosition::new(pos.x + dx, pos.y + if *dx == 0 { 0 } else { dy }));
            std::thread::sleep(Duration::from_millis(38));
        }
        let _ = w.set_position(pos);
    });
}

/// Windows: Ctrl+Shift+Boşluk. macOS: ⌘⇧Boşluk.
fn quick_send_shortcut() -> tauri_plugin_global_shortcut::Shortcut {
    use tauri_plugin_global_shortcut::{Code, Modifiers, Shortcut};
    #[cfg(target_os = "macos")]
    let m = Modifiers::SUPER | Modifiers::SHIFT;
    #[cfg(not(target_os = "macos"))]
    let m = Modifiers::CONTROL | Modifiers::SHIFT;
    Shortcut::new(Some(m), Code::Space)
}

/// Windows: Ctrl+Shift+PrtSc. macOS: ⌘⇧2 (Mac klavyesinde PrtSc yok; sistemin ⌘⇧3/4/5'inin yanında).
fn quick_shot_shortcut() -> tauri_plugin_global_shortcut::Shortcut {
    use tauri_plugin_global_shortcut::{Code, Modifiers, Shortcut};
    #[cfg(target_os = "macos")]
    return Shortcut::new(Some(Modifiers::SUPER | Modifiers::SHIFT), Code::Digit2);
    #[cfg(not(target_os = "macos"))]
    Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::PrintScreen)
}

/// Genel kısayolları kaydeder ya da kaldırır. Başka bir program aynı kısayolu tutuyorsa
/// (ör. aynı bilgisayarda ikinci FastFiles) sessizce atlanır.
fn apply_hotkeys(app: &AppHandle, on: bool) {
    use tauri_plugin_global_shortcut::GlobalShortcutExt;
    let gs = app.global_shortcut();
    for sc in [quick_send_shortcut(), quick_shot_shortcut()] {
        let result = if on {
            if gs.is_registered(sc) {
                Ok(())
            } else {
                gs.register(sc)
            }
        } else if gs.is_registered(sc) {
            gs.unregister(sc)
        } else {
            Ok(())
        };
        if let Err(e) = result {
            eprintln!("[fastfiles] kısayol {sc:?}: {e}");
        }
    }
}

/// "Odakta" durumunda mı? (Bildirimler susar.)
/// Pencereyi gösterir, simge durumundan çıkarır ve öne getirmeye çalışır.
fn bring_to_front(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
        let _ = w.request_user_attention(Some(tauri::UserAttentionType::Critical));
    }
}

fn do_not_disturb(app: &AppHandle) -> bool {
    app.try_state::<Arc<Node>>().is_some_and(|n| n.do_not_disturb())
}

// ───────────────────────────── Gezgin'den gönderme ─────────────────────────────

/// Gezgin'den ("FastFiles ile gönder") gelen yollar. Çoklu seçimde Windows komutu her öğe
/// için ayrı çalıştırır; kısa süre içinde gelenler tek gönderimde toplanır.
#[derive(Default)]
struct SendInbox {
    paths: Mutex<Vec<String>>,
    generation: std::sync::atomic::AtomicU64,
}

const SEND_BATCH_WINDOW: Duration = Duration::from_millis(700);

fn queue_send(app: &AppHandle, paths: Vec<String>) {
    if paths.is_empty() {
        return;
    }
    let Some(inbox) = app.try_state::<SendInbox>() else { return };
    {
        let mut list = inbox.paths.lock().unwrap();
        for p in paths {
            if !list.contains(&p) {
                list.push(p);
            }
        }
    }
    let gen = inbox.generation.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(SEND_BATCH_WINDOW).await;
        let Some(inbox) = app.try_state::<SendInbox>() else { return };
        if inbox.generation.load(std::sync::atomic::Ordering::SeqCst) == gen {
            show_main(&app);
            let _ = app.emit("send-request", ());
        }
    });
}

/// Arayüz, Gezgin'den gelen yolları alır (ve kuyruğu boşaltır).
#[tauri::command]
fn take_pending_send(inbox: State<SendInbox>) -> Vec<String> {
    std::mem::take(&mut *inbox.paths.lock().unwrap())
}

/// Grup sohbetine dosya/klasör gönderir.
#[tauri::command]
async fn group_send_files(node: NodeState<'_>, key: String, paths: Vec<String>) -> Result<ChatMessage, String> {
    node.inner().group_send_files(&key, paths).await
}

#[tauri::command]
async fn send_paths(node: NodeState<'_>, peer_ids: Vec<String>, paths: Vec<String>) -> Result<Vec<String>, String> {
    node.inner().send_paths(&peer_ids, paths).await
}

#[tauri::command]
fn chat_conversations(node: NodeState) -> Vec<ConversationSummary> {
    node.chat_summaries()
}

#[tauri::command]
fn chat_history(node: NodeState, fingerprint: String) -> Vec<ChatMessage> {
    node.chat_history(&fingerprint)
}

#[tauri::command]
async fn chat_send(node: NodeState<'_>, peer_id: String, text: String, reply_to: Option<String>) -> Result<ChatMessage, String> {
    node.inner().chat_send(&peer_id, &text, reply_to.as_deref())
}

/// Kişiye (parmak iziyle) mesaj: çevrimdışıysa saklanır, çevrimiçi olunca iletilir.
#[tauri::command]
async fn chat_send_to(node: NodeState<'_>, fingerprint: String, name: String, text: String, reply_to: Option<String>) -> Result<ChatMessage, String> {
    node.inner().chat_send_to(&fingerprint, &name, &text, reply_to.as_deref())
}

#[tauri::command]
async fn chat_retry(node: NodeState<'_>, fingerprint: String, id: String) -> Result<(), String> {
    node.inner().chat_retry(&fingerprint, &id)
}

#[tauri::command]
fn chat_mark_read(node: NodeState, fingerprint: String) {
    node.chat_mark_read(&fingerprint);
}

#[tauri::command]
fn chat_clear(node: NodeState, fingerprint: String) {
    node.chat_clear(&fingerprint);
}

// ───────────── Ortak klasörler ─────────────

use node::share::{ShareFileView, ShareSummary};

#[tauri::command]
fn share_list(node: NodeState) -> Vec<ShareSummary> {
    node.share_list()
}

#[tauri::command]
fn share_files(node: NodeState, id: String) -> Result<Vec<ShareFileView>, String> {
    node.share_files(&id)
}

#[tauri::command]
async fn share_create(node: NodeState<'_>, name: String, members: Vec<String>, password: Option<String>) -> Result<ShareSummary, String> {
    node.inner().share_create(&name, &members, password)
}

#[tauri::command]
async fn share_edit(node: NodeState<'_>, id: String, name: Option<String>, add: Vec<String>, remove: Vec<String>) -> Result<ShareSummary, String> {
    node.share_edit(&id, name, &add, &remove)
}

#[tauri::command]
async fn share_set_password(node: NodeState<'_>, id: String, password: Option<String>) -> Result<ShareSummary, String> {
    node.share_set_password(&id, password)
}

#[tauri::command]
async fn share_unlock(node: NodeState<'_>, id: String, password: String) -> Result<(), String> {
    node.inner().share_unlock(&id, &password).await
}

#[tauri::command]
async fn share_leave(node: NodeState<'_>, id: String) -> Result<(), String> {
    node.share_leave(&id)
}

#[tauri::command]
async fn share_delete(node: NodeState<'_>, id: String, delete_files: bool) -> Result<(), String> {
    node.share_delete(&id, delete_files)
}

// ───────────── Oylamalar ─────────────

use node::poll::PollView;

#[tauri::command]
fn poll_list(node: NodeState) -> Vec<PollView> {
    node.poll_list()
}

#[tauri::command]
async fn poll_create(
    node: NodeState<'_>,
    question: String,
    options: Vec<String>,
    voters: Vec<String>,
    include_me: bool,
    anonymous: bool,
) -> Result<PollView, String> {
    node.poll_create(&question, &options, &voters, include_me, anonymous)
}

#[tauri::command]
async fn poll_vote(node: NodeState<'_>, id: String, option: u32) -> Result<(), String> {
    node.poll_vote(&id, option)
}

#[tauri::command]
async fn poll_close(node: NodeState<'_>, id: String) -> Result<(), String> {
    node.poll_close(&id)
}

#[tauri::command]
async fn poll_remove(node: NodeState<'_>, id: String) -> Result<(), String> {
    node.poll_remove(&id)
}

#[tauri::command]
fn poll_mark_seen(node: NodeState, id: String) {
    node.poll_mark_seen(&id);
}

// ───────────── Geliştirme kutusu ─────────────

use node::feedback::FeedbackView;

#[tauri::command]
async fn feedback_list(node: NodeState<'_>) -> Result<Vec<FeedbackView>, String> {
    Ok(node.feedback_list())
}

/// Fikir ("idea") ya da hata ("bug") bildirimi: ağdaki herkese gider. Hata bildiriminde
/// `include_system` ise işletim sistemi ve mimari de eklenir.
#[tauri::command]
async fn feedback_create(node: NodeState<'_>, kind: String, text: String, include_system: Option<bool>) -> Result<FeedbackView, String> {
    node.feedback_create(&kind, &text, include_system.unwrap_or(true))
}

#[tauri::command]
async fn feedback_delete(node: NodeState<'_>, id: String) -> Result<(), String> {
    node.feedback_delete(&id)
}

/// "+1 / ben de istiyorum" oyu (on=false geri alır).
#[tauri::command]
async fn feedback_vote(node: NodeState<'_>, id: String, on: bool) -> Result<(), String> {
    node.feedback_vote(&id, on)
}

/// (Yalnızca yayıncı) durum: "" | planned | doing | done | declined; done için sürüm.
#[tauri::command]
async fn feedback_set_status(node: NodeState<'_>, id: String, status: String, version: Option<String>) -> Result<(), String> {
    node.feedback_set_status(&id, &status, version.as_deref().unwrap_or(""))
}

/// Arayüz için: bu bilgisayar yayıncı mı (durum koyabilir mi), hata bildirimine eklenecek sistem bilgisi.
#[tauri::command]
async fn feedback_meta(node: NodeState<'_>) -> Result<serde_json::Value, String> {
    Ok(serde_json::json!({ "publisher": node.feedback_is_publisher(), "system": node.feedback_system_label() }))
}

/// Kullanım özeti (haftalık / yıllık). `tz`: yerel saatin UTC'den farkı (dakika).
#[tauri::command]
async fn recap(node: NodeState<'_>, from: u64, to: u64, tz: i32) -> Result<node::stats::Recap, String> {
    Ok(node.recap(from, to, tz))
}

// ───────────── Oyunlar ─────────────

use node::game::{GameAction, GameView};

#[tauri::command]
async fn game_list(node: NodeState<'_>) -> Result<Vec<GameView>, String> {
    Ok(node.game_list())
}

#[tauri::command]
async fn game_invite(
    node: NodeState<'_>,
    game: String,
    players: Vec<String>,
    seat: Option<usize>,
    variant: Option<String>,
) -> Result<GameView, String> {
    node.game_invite_variant(&game, &players, seat, variant.as_deref())
}

// ───────────── Arena (gerçek zamanlı FPS) ─────────────

#[tauri::command]
fn arena_info(node: NodeState) -> serde_json::Value {
    node.arena_info()
}

#[tauri::command]
async fn arena_connect(node: NodeState<'_>, id: String) -> Result<serde_json::Value, String> {
    node.arena_connect(&id).await
}

/// Saniyede ~30 kez çağrılır: yalnızca kuyruğa koyar (ya da sahipte doğrudan uygular), beklemez.
#[tauri::command]
fn arena_send(node: NodeState, packet: node::arena::Up) {
    node.arena_send(packet);
}

#[tauri::command]
fn arena_leave(node: NodeState) {
    node.arena_leave();
}

#[tauri::command]
async fn game_act(node: NodeState<'_>, id: String, action: GameAction) -> Result<(), String> {
    node.game_act(&id, action)
}

#[tauri::command]
async fn game_remove(node: NodeState<'_>, id: String) -> Result<(), String> {
    node.game_remove(&id)
}

#[tauri::command]
async fn share_add_files(node: NodeState<'_>, id: String, paths: Vec<String>, target: Option<String>) -> Result<usize, String> {
    node.inner().share_add_files_to(&id, paths, target.as_deref().unwrap_or("")).await
}

/// Ortak klasörde yeni (alt) klasör: `parent` "" ise kökte. Göreli yolu döner.
#[tauri::command]
async fn share_mkdir(node: NodeState<'_>, id: String, parent: String, name: String) -> Result<String, String> {
    node.inner().share_mkdir(&id, &parent, &name).await
}

/// Ortak klasördeki dosya ya da klasörü yeniden adlandırır; yeni göreli yolu döner.
#[tauri::command]
async fn share_rename(node: NodeState<'_>, id: String, path: String, name: String) -> Result<String, String> {
    node.inner().share_rename(&id, &path, &name).await
}

/// Ortak klasördeki dosya ya da klasörü siler (yerelde çöpe taşınır, silme herkese yayılır).
#[tauri::command]
async fn share_remove_path(node: NodeState<'_>, id: String, path: String) -> Result<(), String> {
    node.inner().share_remove_path(&id, &path).await
}

#[tauri::command]
fn set_avatar(node: NodeState, data_url: String) -> Result<(), String> {
    node.set_avatar(&data_url)
}

#[tauri::command]
fn remove_avatar(node: NodeState) {
    node.remove_avatar();
}

// Grup komutları async: giden kutusu tokio görevleri başlatır.
#[tauri::command]
async fn group_create(node: NodeState<'_>, name: String, members: Vec<String>) -> Result<ConversationSummary, String> {
    node.inner().group_create(&name, &members)
}

#[tauri::command]
async fn group_edit(
    node: NodeState<'_>,
    key: String,
    name: Option<String>,
    add: Vec<String>,
    remove: Vec<String>,
) -> Result<ConversationSummary, String> {
    node.inner().group_edit(&key, name, &add, &remove)
}

#[tauri::command]
async fn group_leave(node: NodeState<'_>, key: String) -> Result<(), String> {
    node.inner().group_leave(&key)
}

#[tauri::command]
async fn group_send(node: NodeState<'_>, key: String, text: String, reply_to: Option<String>) -> Result<ChatMessage, String> {
    node.inner().group_send(&key, &text, reply_to.as_deref())
}

#[tauri::command]
fn set_blocked(node: NodeState, fingerprint: String, name: String, blocked: bool) -> Settings {
    node.set_blocked(&fingerprint, &name, blocked)
}

#[tauri::command]
fn respond_incoming(node: NodeState, request_id: String, accept: bool, trust: bool) -> bool {
    node.respond(&request_id, Decision { accept, trust })
}

/// async: duraklatılmış gönderimin iptali alıcıya arka planda bildirim gönderir.
#[tauri::command]
async fn cancel_transfer(node: NodeState<'_>, id: String) -> Result<(), String> {
    node.inner().cancel_transfer(&id);
    Ok(())
}

#[tauri::command]
fn clear_finished(node: NodeState) -> Vec<Transfer> {
    node.clear_finished()
}

/// Gönderimi duraklatır; `retry_transfer` ile kaldığı yerden devam eder.
#[tauri::command]
fn pause_transfer(node: NodeState, id: String) -> Result<(), String> {
    node.pause_transfer(&id)
}

#[tauri::command]
fn remove_transfer(node: NodeState, id: String) -> Vec<Transfer> {
    node.remove_transfer(&id)
}

/// Geçmişteki gönderimi tekrarlar (yarıda kaldıysa kaldığı yerden devam eder).
#[tauri::command]
async fn retry_transfer(node: NodeState<'_>, id: String) -> Result<String, String> {
    node.inner().retry_transfer(&id).await
}

/// `stamp`: dosya adında kullanılacak yerel tarih-saat.
#[tauri::command]
async fn send_clipboard(node: NodeState<'_>, peer_ids: Vec<String>, stamp: String) -> Result<serde_json::Value, String> {
    node.inner().send_clipboard(&peer_ids, &stamp).await
}

#[tauri::command]
async fn add_manual_peer(node: NodeState<'_>, address: String) -> Result<Peer, String> {
    node.inner().add_manual_peer(&address).await
}

#[tauri::command]
fn forget_manual_peer(node: NodeState, address: String) {
    node.forget_manual_peer(&address);
}

#[tauri::command]
fn set_trusted(node: NodeState, fingerprint: String, name: String, trusted: bool) -> Settings {
    node.set_trusted(&fingerprint, &name, trusted)
}

/// Sohbetteki resim balonunun içeriği (ham bayt; arayüz Blob olarak gösterir).
#[tauri::command]
async fn chat_image(node: NodeState<'_>, fingerprint: String, id: String) -> Result<tauri::ipc::Response, String> {
    let bytes = node.inner().chat_image(&fingerprint, &id).await?;
    Ok(tauri::ipc::Response::new(bytes))
}

/// Resim göstericiden: resmi varsayılan uygulamayla aç ya da klasörde göster.
#[tauri::command]
fn chat_image_open(node: NodeState, fingerprint: String, id: String, reveal: bool) -> Result<(), String> {
    let path = node.chat_image_path(&fingerprint, &id)?;
    if !path.is_file() {
        return Err("Dosya artık yok".into());
    }
    let path = path.to_string_lossy().into_owned();
    if reveal {
        reveal_path(path)
    } else {
        open_path(node, path)
    }
}

/// Dosyayı Gezgin'de seçili olarak gösterir.
#[tauri::command]
fn reveal_path(path: String) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("explorer")
            .raw_arg(format!("/select,\"{}\"", path))
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open").args(["-R", &path]).spawn().map_err(|e| e.to_string())?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let p = std::path::Path::new(&path);
        let dir = if p.is_dir() { p } else { p.parent().unwrap_or(p) };
        std::process::Command::new("xdg-open").arg(dir).spawn().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
fn open_path(node: NodeState, path: String) -> Result<(), String> {
    // Yalnızca indirme klasörü yoksa oluşturulur; başka bir yol (ör. eşitlemede silinmiş bir
    // dosya) yoksa onun yerine boş klasör oluşturulmaz.
    if !std::path::Path::new(&path).exists() {
        if path == node.settings().download_dir {
            std::fs::create_dir_all(&path).map_err(|e| e.to_string())?;
        } else {
            return Err("Dosya ya da klasör artık yok".into());
        }
    }
    #[cfg(target_os = "windows")]
    let cmd = "explorer";
    #[cfg(target_os = "macos")]
    let cmd = "open";
    #[cfg(all(unix, not(target_os = "macos")))]
    let cmd = "xdg-open";
    std::process::Command::new(cmd).arg(&path).spawn().map_err(|e| e.to_string())?;
    Ok(())
}

/// Sohbetteki bağlantıyı varsayılan tarayıcıda açar. Yalnızca http(s) adresleri; `www.` ile
/// başlayanlara `https://` eklenir. Boşluk, tırnak ve kontrol karakteri içeren adres reddedilir
/// (komut satırına başka bir şey karışmasın).
#[tauri::command]
fn open_url(url: String) -> Result<(), String> {
    let url = safe_url(&url).ok_or("Bu bağlantı açılamıyor")?;
    #[cfg(target_os = "windows")]
    std::process::Command::new("rundll32.exe").args(["url.dll,FileProtocolHandler", &url]).spawn().map_err(|e| e.to_string())?;
    #[cfg(target_os = "macos")]
    std::process::Command::new("open").arg(&url).spawn().map_err(|e| e.to_string())?;
    #[cfg(all(unix, not(target_os = "macos")))]
    std::process::Command::new("xdg-open").arg(&url).spawn().map_err(|e| e.to_string())?;
    Ok(())
}

fn safe_url(raw: &str) -> Option<String> {
    let url = raw.trim();
    let lower = url.to_ascii_lowercase();
    let url = if lower.starts_with("http://") || lower.starts_with("https://") {
        url.to_string()
    } else if lower.starts_with("www.") {
        format!("https://{url}")
    } else {
        return None;
    };
    let host = url.split_once("://")?.1.split(['/', '?', '#']).next().unwrap_or("");
    let ok = url.len() <= 2048
        && !host.is_empty()
        && !url.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '"' | '<' | '>' | '`' | '^' | '|' | '\\'));
    ok.then_some(url)
}

fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

/// Pencere görünür ve odakta mı? (Öndeyse uygulama içi bildirim yeterli.)
fn in_front(app: &AppHandle) -> bool {
    app.get_webview_window("main")
        .map(|w| w.is_visible().unwrap_or(false) && w.is_focused().unwrap_or(false) && !w.is_minimized().unwrap_or(false))
        .unwrap_or(false)
}

/// Pencere arkadaysa Windows bildirimi gösterir ve görev çubuğunu yakıp söndürür.
/// `target`: bildirime tıklanınca arayüzün açacağı yer, ör. {"view":"chat","key":...}.
fn notify_background(app: &AppHandle, title: &str, body: &str, target: serde_json::Value) {
    // Uygulama kilitliyken bildirim gelir ama içeriği (kimden, ne) gösterilmez.
    let locked = app.try_state::<Arc<applock::AppLock>>().is_some_and(|l| l.is_locked());
    if in_front(app) && !locked {
        return;
    }
    let (title, body) = if locked { ("FastFiles", "Yeni bir bildiriminiz var") } else { (title, body) };
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.request_user_attention(Some(tauri::UserAttentionType::Informational));
    }
    show_notification(app, title, body, target);
}

/// Windows: bildirime tıklanınca pencereyi öne getirir ve ilgili ekranı açar.
/// (Bildirim İşlem Merkezi'ne düştükten sonra tıklanırsa Windows uygulamayı yeniden başlatır;
/// tek örnek koruması bu durumda açık pencereyi öne getirir.)
#[cfg(target_os = "windows")]
fn show_notification(app: &AppHandle, title: &str, body: &str, target: serde_json::Value) {
    use tauri_winrt_notification::Toast;
    // Geliştirme derlemesinde uygulama kayıtlı değildir; eklentinin yaptığı gibi PowerShell kimliği kullanılır.
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_string_lossy().to_lowercase()))
        .unwrap_or_default();
    let dev = exe_dir.ends_with("\\target\\debug") || exe_dir.ends_with("\\target\\release");
    let app_id = if dev { Toast::POWERSHELL_APP_ID.to_string() } else { app.config().identifier.clone() };
    let handle = app.clone();
    let (title, body) = (title.to_string(), body.to_string());
    // WinRT çağrısı arayüz iş parçacığını bekletmesin.
    std::thread::spawn(move || {
        let click_handle = handle.clone();
        let result = Toast::new(&app_id)
            .title(&title)
            .text1(&body)
            .on_activated(move |_action| {
                show_main(&click_handle);
                let _ = click_handle.emit("notification-click", target.clone());
                Ok(())
            })
            .show();
        if result.is_err() {
            // Yedek: eklentinin bildirimi (tıklama desteği yok ama en azından görünür).
            let _ = handle.notification().builder().title(&title).body(&body).show();
        }
    });
}

#[cfg(not(target_os = "windows"))]
fn show_notification(app: &AppHandle, title: &str, body: &str, _target: serde_json::Value) {
    let _ = app.notification().builder().title(title).body(body).show();
}

// ───────────────────────────── Güncelleme ─────────────────────────────

/// Hazır güncelleme ilk görüldükten bu kadar sonra (aktarım yoksa) kendiliğinden kurulur.
const AUTO_INSTALL_DELAY: Duration = Duration::from_secs(60);
const POSTPONE: Duration = Duration::from_secs(2 * 60 * 60);

#[derive(Default)]
struct UpdateGate {
    postponed_until: Mutex<Option<Instant>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UpdateState {
    current: String,
    /// Kurulmayı bekleyen sürüm
    ready: Option<String>,
    /// Bu cihazın ağda dağıttığı paket sürümü
    serving: Option<String>,
}

fn update_state_of(node: &Node) -> UpdateState {
    UpdateState {
        current: update::CURRENT_VERSION.to_string(),
        ready: node.pending_update(),
        serving: node.cached_package_version(),
    }
}

#[tauri::command]
fn update_state(node: NodeState) -> UpdateState {
    update_state_of(&node)
}

/// async + ayrı iş parçacığı: paket doğrulama/kopyalama pencereyi dondurmasın.
#[tauri::command]
async fn import_update(node: NodeState<'_>, path: String) -> Result<UpdateState, String> {
    let n = node.inner().clone();
    tokio::task::spawn_blocking(move || n.import_update(std::path::Path::new(&path)))
        .await
        .map_err(|e| e.to_string())??;
    Ok(update_state_of(&node))
}

// async: paket doğrulama ve kurulum dosyasının çıkarılması (yüzlerce MB olabilir) pencereyi
// dondurmasın.
#[tauri::command]
async fn install_update(app: AppHandle, node: NodeState<'_>) -> Result<(), String> {
    start_install(&app, node.inner().clone()).await
}

#[tauri::command]
fn postpone_update(gate: State<UpdateGate>) {
    *gate.postponed_until.lock().unwrap() = Some(Instant::now() + POSTPONE);
}

async fn start_install(app: &AppHandle, node: Arc<Node>) -> Result<(), String> {
    // Diske yoğun iş: tokio işçi iş parçacıklarını meşgul etmesin.
    let n2 = node.clone();
    let (setup, version) = tauri::async_runtime::spawn_blocking(move || n2.prepare_install()).await.map_err(|e| e.to_string())??;
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    node.update_settings(|s| {
        s.install_attempt = version.clone();
        s.install_attempt_at = at;
    });
    let hidden = app.get_webview_window("main").map_or(true, |w| !w.is_visible().unwrap_or(false));
    launch_installer(&setup, hidden)?;
    eprintln!("[fastfiles] {version} kuruluyor, uygulama yeniden başlatılacak");
    app.exit(0);
    Ok(())
}

/// Uygulama kapandıktan sonra kurulumu sessizce çalıştırır ve uygulamayı yeniden açar.
#[cfg(target_os = "windows")]
fn launch_installer(setup: &std::path::Path, hidden: bool) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let flag = if hidden { " --hidden" } else { "" };
    let script = format!(
        "ping -n 3 127.0.0.1 >nul & start \"\" /wait \"{}\" /S & start \"\" \"{}\"{}",
        setup.display(),
        exe.display(),
        flag
    );
    std::process::Command::new("cmd")
        .raw_arg(format!("/S /C \"{script}\""))
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("Kurulum başlatılamadı: {e}"))?;
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn launch_installer(_setup: &std::path::Path, _hidden: bool) -> Result<(), String> {
    Err("Otomatik kurulum şimdilik yalnızca Windows'ta destekleniyor".into())
}

/// Hazır güncellemeyi, kullanıcı ertelemediyse ve aktarım yoksa kendiliğinden kurar.
fn spawn_auto_updater(app: AppHandle, node: Arc<Node>) {
    tauri::async_runtime::spawn(async move {
        let mut ready_since: Option<(String, Instant)> = None;
        loop {
            tokio::time::sleep(Duration::from_secs(10)).await;
            let Some(version) = node.pending_update() else {
                ready_since = None;
                continue;
            };
            let since = match &ready_since {
                Some((v, t)) if *v == version => *t,
                _ => {
                    ready_since = Some((version, Instant::now()));
                    continue;
                }
            };
            let postponed = app
                .state::<UpdateGate>()
                .postponed_until
                .lock()
                .unwrap()
                .map_or(false, |t| Instant::now() < t);
            // Bu sürüm yakın zamanda zaten kurulmaya çalışıldıysa (ve hâlâ eski sürümdeysek)
            // kurulum başarısız olmuş demektir: 6 saat kendiliğinden tekrar deneme.
            let s = node.settings();
            let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
            let recently_failed = s.install_attempt == version && now_ms.saturating_sub(s.install_attempt_at) < 6 * 60 * 60 * 1000;
            if since.elapsed() < AUTO_INSTALL_DELAY || postponed || node.is_busy() || recently_failed {
                continue;
            }
            if let Err(e) = start_install(&app, node.clone()).await {
                eprintln!("[fastfiles] otomatik güncelleme: {e}");
                // Meşgul olduğu için değil de kurulum hazırlanamadığı için (ör. antivirüs kurulum
                // dosyasını kilitledi, disk dolu) başarısız olduysa bu sürüm 6 saat tekrar
                // denenmez; eskiden her ~70 sn'de paket yeniden doğrulanıp çıkarılıyordu.
                if !node.is_busy() {
                    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
                    node.update_settings(|s| {
                        s.install_attempt = version.clone();
                        s.install_attempt_at = at;
                    });
                }
                ready_since = Some((version, Instant::now()));
            }
        }
    });
}

pub fn run() {
    let mut builder = tauri::Builder::default();
    // Aynı kullanıcıda ikinci kez açılırsa yeni süreç başlatma; mevcut pencereyi öne getir.
    // (Aynı kimlikle iki örnek çalışırsa diğer cihazlarda port sürekli değişir.)
    // FASTFILES_PROFILE ile test amaçlı ayrı "cihaz" başlatmaya izin verilir.
    if std::env::var("FASTFILES_PROFILE").is_err() {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, cwd| {
            show_main(app);
            // "FastFiles ile gönder": yollar açık olan pencereye iletilir.
            queue_send(app, shell::parse_send_args(&args, std::path::Path::new(&cwd)));
        }));
    }
    let app = builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    use tauri_plugin_global_shortcut::ShortcutState;
                    if event.state() != ShortcutState::Pressed {
                        return;
                    }
                    if *shortcut == quick_send_shortcut() {
                        show_main(app);
                        let _ = app.emit("quick-send", ());
                    } else if *shortcut == quick_shot_shortcut() {
                        // Pencere öne gelmez: ekran görüntüsünde görünmesin. Arayüz alıntıyı başlatır.
                        let _ = app.emit("quick-shot", ());
                    }
                })
                .build(),
        )
        .setup(|app| {
            let handle = app.handle().clone();

            // FASTFILES_PROFILE=ikinci ile aynı bilgisayarda ikinci bir "cihaz" çalıştırılabilir (test için).
            let mut config_dir = app.path().app_config_dir()?;
            if let Ok(profile) = std::env::var("FASTFILES_PROFILE") {
                config_dir = config_dir.join(format!("profile-{profile}"));
            }
            let download_dir = app
                .path()
                .download_dir()
                .unwrap_or_else(|_| config_dir.join("downloads"));

            let emit_handle = handle.clone();
            let emitter: Emitter = Arc::new(move |event, mut payload| {
                #[cfg(debug_assertions)]
                if event != "transfer" {
                    eprintln!("[event] {event}: {payload}");
                }
                match event {
                    // Onay bekleyen gönderim: bildirim + pencereyi öne getir.
                    "incoming" => {
                        let name = payload["device"]["name"].as_str().unwrap_or("Bir cihaz");
                        let count = payload["fileCount"].as_u64().unwrap_or(0);
                        let total = payload["total"].as_u64().unwrap_or(0);
                        notify_background(
                            &emit_handle,
                            &format!("{name} dosya göndermek istiyor"),
                            &format!("{count} dosya · {} — onaylamak için tıklayın", node::fmt_bytes(total)),
                            serde_json::json!({ "view": "transfers" }),
                        );
                        if let Some(w) = emit_handle.get_webview_window("main") {
                            let _ = w.show();
                            let _ = w.unminimize();
                            let _ = w.request_user_attention(Some(tauri::UserAttentionType::Critical));
                        }
                    }
                    // Gelen mesaj ("Odakta" iken yalnızca adımın geçtiği grup mesajları bildirilir)
                    "chat" if payload["incoming"] == true && (payload["mention"] == true || !do_not_disturb(&emit_handle)) => {
                        let name = payload["name"].as_str().unwrap_or("FastFiles");
                        let text: String = payload["message"]["text"].as_str().unwrap_or("").chars().take(140).collect();
                        // Grup mesajında gönderenin adı da görünsün.
                        let body = match payload["message"]["senderName"].as_str() {
                            Some(sender) => format!("{sender}: {text}"),
                            None => text,
                        };
                        let key = payload["fingerprint"].clone();
                        notify_background(&emit_handle, name, &body, serde_json::json!({ "view": "chat", "key": key }));
                    }
                    // Dürtme: pencere titrer (odaktayken yalnızca sohbete not düşer)
                    "nudge" if fun_mode() && !do_not_disturb(&emit_handle) => {
                        let name = payload["name"].as_str().unwrap_or("Biri");
                        if let Some(w) = emit_handle.get_webview_window("main") {
                            let _ = w.show();
                            let _ = w.unminimize();
                            let _ = w.request_user_attention(Some(tauri::UserAttentionType::Critical));
                        }
                        shake_window(&emit_handle);
                        notify_background(
                            &emit_handle,
                            &format!("👋 {name} sizi dürttü"),
                            "Yanıtlamak için tıklayın",
                            serde_json::json!({ "view": "chat", "key": payload["fingerprint"] }),
                        );
                    }
                    // Ekran animasyonu (hediye, kalp, kurşun): pencere öne gelir, animasyon tüm ekranda oynar.
                    "effect" if fun_mode() && !do_not_disturb(&emit_handle) => {
                        let name = payload["name"].as_str().unwrap_or("Biri");
                        let (title, body) = match payload["effect"].as_str() {
                            Some("gift") => (format!("🎁 {name} size hediye gönderdi"), "Açmak için tıklayın"),
                            Some("heart") => (format!("❤️ {name} size kalp gönderdi"), "Açmak için tıklayın"),
                            _ => (format!("🔫 {name} size kurşun sıktı"), "Karşılık vermek için tıklayın"),
                        };
                        bring_to_front(&emit_handle);
                        notify_background(&emit_handle, &title, body, serde_json::json!({ "view": "chat", "key": payload["key"] }));
                    }
                    // Yeni oylama: pencere öne gelir; arkadaysa arayüz oylamayı doğrudan açar.
                    "poll-new" => {
                        payload["wasFront"] = serde_json::Value::Bool(in_front(&emit_handle));
                        payload["dnd"] = serde_json::Value::Bool(do_not_disturb(&emit_handle));
                        if payload["dnd"] == false {
                            bring_to_front(&emit_handle);
                        }
                    }
                    // Ekran paylaşımı daveti
                    "screen-offer" if !do_not_disturb(&emit_handle) => {
                        let name = payload["name"].as_str().unwrap_or("Biri");
                        notify_background(
                            &emit_handle,
                            &format!("{name} ekranını paylaşıyor"),
                            "İzlemek için tıklayın",
                            serde_json::json!({ "view": "screen", "session": payload["session"] }),
                        );
                    }
                    // Birlikte izle daveti
                    "watch-invite" if fun_mode() && !do_not_disturb(&emit_handle) => {
                        let name = payload["hostName"].as_str().unwrap_or("Biri");
                        let title = payload["title"].as_str().filter(|t| !t.is_empty()).unwrap_or("YouTube videosu");
                        notify_background(
                            &emit_handle,
                            &format!("🎬 {name} birlikte izlemeye çağırıyor"),
                            &format!("{title} — katılmak için tıklayın"),
                            serde_json::json!({ "view": "watch", "id": payload["id"] }),
                        );
                    }
                    // Dosya alımı başladı (güvenilir cihaz) / bitti / başarısız ("Odakta" iken sessiz)
                    // Oyun bildirimleri (davet, sıra sizde…) yalnızca eğlence modunda.
                    "notify" if payload["target"]["view"] == "games" && !fun_mode() => {}
                    "notify" if !do_not_disturb(&emit_handle) => {
                        notify_background(
                            &emit_handle,
                            payload["title"].as_str().unwrap_or("FastFiles"),
                            payload["body"].as_str().unwrap_or(""),
                            if payload["target"].is_object() {
                                payload["target"].clone()
                            } else {
                                serde_json::json!({ "view": "transfers", "transferId": payload["transferId"] })
                            },
                        );
                    }
                    // İzleyici ekrana çiziyor: şeffaf çizim katmanı açılır (olay oraya da gider).
                    "screen-ink" if payload["clear"] != true => ensure_ink_overlay(&emit_handle),
                    "screen-sharing" if payload["active"] == false => close_ink_overlay(&emit_handle),
                    _ => {}
                }
                let _ = emit_handle.emit(event, payload);
            });

            app.manage(Arc::new(applock::AppLock::load(&config_dir.join("applock.json"))));
            let node = Node::new(&config_dir, &download_dir, emitter)?;
            tauri::async_runtime::block_on(node.start_server(DEFAULT_PORT))?;
            tauri::async_runtime::spawn(discovery::run(node.clone()));
            tauri::async_runtime::spawn(node.clone().run_manual_pinger());
            tauri::async_runtime::spawn(node.clone().run_share_loop());
            app.manage(UpdateGate::default());
            spawn_auto_updater(handle.clone(), node.clone());

            // Güncellemeden sonraki ilk açılışta "güncellendi" bildirimi.
            let previous = node.settings().last_version;
            if previous != update::CURRENT_VERSION {
                node.update_settings(|s| s.last_version = update::CURRENT_VERSION.to_string());
                if !previous.is_empty() {
                    let h = handle.clone();
                    tauri::async_runtime::spawn(async move {
                        tokio::time::sleep(Duration::from_secs(3)).await;
                        let body = format!("Sürüm {previous} → {}. Yenilikleri görmek için tıklayın.", update::CURRENT_VERSION);
                        show_notification(&h, "FastFiles güncellendi", &body, serde_json::json!({ "view": "main" }));
                        let _ = h.emit("updated", serde_json::json!({ "from": previous, "to": update::CURRENT_VERSION }));
                    });
                }
            }
            if node.settings().hotkeys {
                apply_hotkeys(&handle, true);
            }
            // Gezgin menüsü ayara göre eklenir/kaldırılır (kayıt defteri; arayüzü bekletmesin).
            let shell_menu = node.settings().shell_menu;
            std::thread::spawn(move || shell::apply(shell_menu));
            let autostart = node.settings().autostart;
            std::thread::spawn(move || shell::apply_autostart(autostart));
            app.manage(node);
            app.manage(SendInbox::default());
            // Uygulama Gezgin'den "FastFiles ile gönder" ile açıldıysa.
            let args: Vec<String> = std::env::args().collect();
            let cwd = std::env::current_dir().unwrap_or_default();
            queue_send(&handle, shell::parse_send_args(&args, &cwd));

            // Güncelleme sonrası tepsiden açıldıysa (--hidden) pencereyi gösterme.
            if !std::env::args().any(|a| a == "--hidden") {
                show_main(&handle);
            }

            // Sistem tepsisi
            let show = MenuItem::with_id(app, "show", "FastFiles'ı aç", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Çıkış", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show, &quit])?;
            let mut tray = TrayIconBuilder::with_id("main")
                .tooltip("FastFiles")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, e| match e.id.as_ref() {
                    "show" => show_main(app),
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, e| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = e
                    {
                        show_main(tray.app_handle());
                    }
                });
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.build(app)?;

            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let node = window.state::<Arc<Node>>();
                if node.settings().close_to_tray {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_snapshot,
            update_settings,
            send_paths,
            respond_incoming,
            cancel_transfer,
            clear_finished,
            remove_transfer,
            retry_transfer,
            pause_transfer,
            send_clipboard,
            add_manual_peer,
            forget_manual_peer,
            set_trusted,
            set_blocked,
            chat_conversations,
            chat_history,
            chat_image,
            chat_image_open,
            chat_send,
            chat_send_to,
            chat_retry,
            chat_mark_read,
            chat_clear,
            group_create,
            group_edit,
            group_leave,
            group_send,
            group_send_files,
            take_pending_send,
            lock_state,
            unlock_app,
            lock_app,
            set_app_pin,
            forget_pin,
            send_typing,
            set_avatar,
            share_list,
            share_files,
            share_create,
            share_edit,
            share_set_password,
            share_unlock,
            share_leave,
            share_delete,
            poll_list,
            poll_create,
            poll_vote,
            poll_close,
            poll_remove,
            poll_mark_seen,
            feedback_list,
            feedback_create,
            feedback_delete,
            feedback_vote,
            feedback_set_status,
            feedback_meta,
            recap,
            game_list,
            game_invite,
            game_act,
            game_remove,
            arena_info,
            arena_connect,
            arena_send,
            arena_leave,
            share_add_files,
            share_mkdir,
            share_rename,
            share_remove_path,
            remove_avatar,
            update_state,
            import_update,
            install_update,
            postpone_update,
            reveal_path,
            open_path,
            open_url,
            set_status,
            chat_react,
            chat_pin,
            chat_search,
            chat_edit,
            chat_delete,
            chat_nudge,
            seat_request,
            seat_reply,
            chat_effect,
            set_fun_mode,
            chat_queue_files,
            screen_clip,
            screen_clip_cancel,
            send_png,
            screen_share_start,
            screen_share_with,
            screen_share_stop,
            screen_watch,
            screen_watch_stop,
            screen_ink,
            dock_set,
            dock_expand,
            dock_to_main,
            screen_dismiss,
            watch_start,
            watch_act,
            watch_close,
            watch_list,
            phone_start,
            phone_stop,
            phone_offer,
            phone_unoffer,
            show_window,
        ])
        .build(tauri::generate_context!())
        .expect("FastFiles başlatılamadı");

    app.run(|app, event| match event {
        RunEvent::Exit => {
            let node = app.state::<Arc<Node>>();
            node.shutdown.cancel();
            discovery::send_bye(&node);
        }
        // macOS: pencere tepsiye gizliyken Dock simgesine tıklanınca yeniden aç.
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => show_main(app),
        _ => {}
    });
}

#[cfg(test)]
mod url_tests {
    use super::safe_url;

    #[test]
    fn only_plain_web_links_open() {
        assert_eq!(safe_url("https://twinup.io/a?b=1&c=2#x").as_deref(), Some("https://twinup.io/a?b=1&c=2#x"));
        assert_eq!(safe_url("www.example.com/yol").as_deref(), Some("https://www.example.com/yol"));
        assert_eq!(safe_url("HTTP://Example.com").as_deref(), Some("HTTP://Example.com"));
        for bad in ["file:///C:/Windows/system32/calc.exe", "javascript:alert(1)", "ms-settings:", "https://", "https://a.com/\" & calc", "https://a.com/x y", r"\\server\share", "https://a.com\\..\\x", "https://a.com/|calc"] {
            assert_eq!(safe_url(bad), None, "{bad}");
        }
    }
}
