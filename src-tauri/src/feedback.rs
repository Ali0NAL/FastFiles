//! Geliştirme kutusu: fikir ve hata bildirimleri (`node` modülünün alt modülü).
//!
//! Herkes bir sonraki sürüm için fikir ya da hata yazabilir; yazılanlar ağdaki **herkese**
//! görünür (arayüz bunu gönderirken açıkça söyler). Sunucu yoktur: her yazar kendi kayıtlarını
//! çevrimiçi gördüğü her cihaza kendisi gönderir ve kimin hangisini aldığını tutar. Böylece
//! sonradan açılan ya da ağa yeni katılan cihazlar da eksiklerini, yazar çevrimiçi olunca alır.
//!
//! Üç tür kayıt dolaşır:
//! - **Kayıt** (fikir/hata): yalnızca yazarından kabul edilir.
//! - **+1 oyu** ("ben de istiyorum"): yalnızca oyu verenden kabul edilir; kişi başına bir oy.
//! - **Durum** (planlandı / yapılıyor / yapıldı / yapılmayacak): yalnızca yayıncı koyabilir.
//!   Güncelleme paketlerini imzalayan Ed25519 anahtarıyla imzalanır ve uygulamaya gömülü açık
//!   anahtarla doğrulanır. İmzalı olduğu için herkes başkalarına aktarabilir (kimse taklit edemez);
//!   böylece yayıncı kapalıyken de ağa yayılır.
//!
//! Güvenlik
//! - Kayıt ve oy, TLS sertifika parmak iziyle doğrulanan göndericiye aittir: başkası adına kayıt ya
//!   da oy uydurulamaz, başkasının kaydı değiştirilemez ya da silinemez.
//! - Değişiklikler `rev` ile sıralanır; silme, metni boşaltılmış bir "silindi" kaydıdır.
//! - Metin temizlenir ve kısaltılır; yazar başına ve toplamda kayıt sayısı sınırlıdır.

use super::*;
use ring::signature::{Ed25519KeyPair, UnparsedPublicKey, ED25519};
use serde::Deserialize;

pub const MAX_FEEDBACK_CHARS: usize = 1000;
const MIN_FEEDBACK_CHARS: usize = 5;
/// Bir mesajda en fazla bu kadar kayıt / oy / durum gider (fazlası sonraki turda).
const SYNC_BATCH: usize = 50;
/// Ağdan gelen bir mesajda kabul edilen en fazla kayıt / oy / durum (her biri için ayrı).
const MAX_SYNC_ITEMS: usize = 200;
/// Bir yazardan saklanan en fazla kayıt (silinenler dahil).
const MAX_PER_AUTHOR: usize = 300;
/// Toplam saklanan en fazla kayıt (durumlar için de aynı sınır).
const MAX_TOTAL: usize = 5000;
/// Toplam saklanan en fazla oy.
const MAX_VOTES: usize = 50_000;
/// Kendi yazdıklarımız için sel koruması: 10 dakikada en fazla 5, günde en fazla 30.
const BURST_WINDOW_MS: u64 = 10 * 60 * 1000;
const BURST_MAX: usize = 5;
const DAY_MS: u64 = 24 * 60 * 60 * 1000;
const DAY_MAX: usize = 30;
/// Gönderim başarısız olursa (eski sürüm mesajı tanımaz, cihaz meşgul…) bu kadar beklenir.
const RETRY_AFTER: Duration = Duration::from_secs(10 * 60);

pub const FEEDBACK_KINDS: [&str; 2] = ["idea", "bug"];
/// "" = durum yok (kaldırıldı).
pub const FEEDBACK_STATUSES: [&str; 5] = ["", "planned", "doing", "done", "declined"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Feedback {
    pub id: String,
    /// Yazarın sertifika parmak izi.
    pub author: String,
    pub author_name: String,
    /// "idea" (fikir / istek) | "bug" (hata).
    pub kind: String,
    pub text: String,
    pub created_at: u64,
    /// Yazarın yazdığı andaki FastFiles sürümü (hata bildirimlerinde işe yarar).
    #[serde(default)]
    pub app_version: String,
    /// (Hata bildirimi, isteğe bağlı) işletim sistemi ve mimari, ör. "Windows · x86_64".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub system: String,
    #[serde(default)]
    pub deleted: bool,
    pub rev: u64,
}

/// +1 oyu. Göndericisi (TLS parmak izi) oyu verendir.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackVote {
    pub entry: String,
    pub on: bool,
    pub rev: u64,
}

/// Yayıncının imzaladığı durum.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackStatus {
    pub entry: String,
    pub status: String,
    /// "Yapıldı" ise geldiği sürüm (ör. "1.15.0"); diğerlerinde boş olabilir.
    #[serde(default)]
    pub version: String,
    pub rev: u64,
    /// Ed25519 imzası (hex).
    pub sig: String,
}

fn status_message(s: &FeedbackStatus) -> Vec<u8> {
    format!("fastfiles-feedback-status-v1\n{}\n{}\n{}\n{}", s.entry, s.status, s.version, s.rev).into_bytes()
}

fn sign_status(s: &FeedbackStatus, pkcs8: &[u8]) -> Result<String, String> {
    let kp = Ed25519KeyPair::from_pkcs8(pkcs8).map_err(|_| "İmza anahtarı okunamadı".to_string())?;
    Ok(hex::encode(kp.sign(&status_message(s)).as_ref()))
}

fn verify_status(s: &FeedbackStatus, public_key: &[u8]) -> bool {
    let Ok(sig) = hex::decode(&s.sig) else { return false };
    public_key.len() == 32 && UnparsedPublicKey::new(&ED25519, public_key).verify(&status_message(s), &sig).is_ok()
}

/// Ağdan gelen durumu doğrular (biçim + imza).
fn valid_status(s: &FeedbackStatus, public_key: &[u8]) -> bool {
    valid_message_id(&s.entry)
        && FEEDBACK_STATUSES.contains(&s.status.as_str())
        && (s.version.is_empty() || crate::update::parse_version(&s.version).is_some())
        && verify_status(s, public_key)
}

/// Yayıncının imza anahtarı bu bilgisayarda mı? (`release.ps1` ile aynı yer.) Açık anahtarı
/// uygulamadakiyle eşleşmeyen anahtar yok sayılır.
fn publisher_key() -> Option<Vec<u8>> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    let path = PathBuf::from(home).join(".fastfiles-release").join("update-key.pk8");
    let key = std::fs::read(path).ok()?;
    (crate::update::public_key_of(&key).ok()? == crate::update::public_key()).then_some(key)
}

/// Bu bilgisayarın kısa sistem tanımı (hata bildirimine eklenir).
fn system_label() -> String {
    let os = match std::env::consts::OS {
        "windows" => "Windows",
        "macos" => "macOS",
        "linux" => "Linux",
        other => other,
    };
    format!("{os} · {}", std::env::consts::ARCH)
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(super) struct FeedbackState {
    entry: Feedback,
    /// (Yalnızca kendi kayıtlarımız) güncel `rev`'i almış cihazlar.
    #[serde(default)]
    delivered: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(super) struct VoteState {
    on: bool,
    rev: u64,
    /// (Yalnızca kendi oylarımız) güncel `rev`'i almış cihazlar.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    delivered: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(super) struct StatusState {
    status: FeedbackStatus,
    /// Bu durumu (bu `rev` ile) bizden almış ya da bize göndermiş cihazlar.
    #[serde(default)]
    delivered: Vec<String>,
}

/// Geliştirme kutusunun tüm yerel kaydı (`feedback.json`).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(super) struct FeedbackDb {
    #[serde(default)]
    entries: HashMap<String, FeedbackState>,
    /// kayıt kimliği → oy veren parmak izi → oy
    #[serde(default)]
    votes: HashMap<String, HashMap<String, VoteState>>,
    /// kayıt kimliği → yayıncının durumu
    #[serde(default)]
    statuses: HashMap<String, StatusState>,
}

impl FeedbackDb {
    fn vote_count(&self) -> usize {
        self.votes.values().map(|m| m.len()).sum()
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackView {
    #[serde(flatten)]
    pub entry: Feedback,
    pub mine: bool,
    /// (Kendi kaydımız) kaç cihaza ulaştı.
    pub delivered: usize,
    /// +1 verenler (yazar hariç).
    pub voters: Vec<String>,
    pub my_vote: bool,
    /// Yayıncının durumu ("" = yok) ve "yapıldı" ise sürüm.
    pub status: String,
    pub status_version: String,
}

/// Ağdan gelen kaydı doğrular ve temizler.
fn clean_feedback(mut f: Feedback) -> Option<Feedback> {
    if !valid_message_id(&f.id) || !valid_fingerprint(&f.author) || !FEEDBACK_KINDS.contains(&f.kind.as_str()) {
        return None;
    }
    f.author_name = sanitize_name(&f.author_name);
    f.app_version = f.app_version.chars().filter(|c| c.is_ascii_digit() || *c == '.').take(16).collect();
    f.system = sanitize_text(&f.system, 40).split_whitespace().collect::<Vec<_>>().join(" ");
    if f.deleted {
        f.text.clear();
        f.system.clear();
    } else {
        f.text = sanitize_text(&f.text, MAX_FEEDBACK_CHARS);
        if f.text.is_empty() {
            return None;
        }
    }
    Some(f)
}

impl Node {
    pub(super) fn load_feedback(&self) {
        let db = crate::store::read_json::<FeedbackDb>(&self.feedback_path).unwrap_or_default();
        *self.feedback.lock().unwrap() = db;
    }

    fn save_feedback(&self, db: &FeedbackDb) {
        if let Ok(json) = serde_json::to_vec(db) {
            let _ = crate::store::write_atomic(&self.feedback_path, &json);
        }
    }

    fn view_of_feedback(&self, db: &FeedbackDb, st: &FeedbackState) -> FeedbackView {
        let me = &self.identity.fingerprint;
        let e = &st.entry;
        let mut voters: Vec<String> = db
            .votes
            .get(&e.id)
            .map(|m| m.iter().filter(|(fp, v)| v.on && **fp != e.author && !self.is_blocked(fp)).map(|(fp, _)| fp.clone()).collect())
            .unwrap_or_default();
        voters.sort();
        let my_vote = voters.iter().any(|f| f == me);
        let (status, status_version) =
            db.statuses.get(&e.id).map(|s| (s.status.status.clone(), s.status.version.clone())).unwrap_or_default();
        FeedbackView { entry: e.clone(), mine: e.author == *me, delivered: st.delivered.len(), voters, my_vote, status, status_version }
    }

    /// Silinmemiş kayıtlar, en yeni en üstte.
    pub fn feedback_list(&self) -> Vec<FeedbackView> {
        let db = self.feedback.lock().unwrap();
        let mut list: Vec<FeedbackView> = db
            .entries
            .values()
            .filter(|s| !s.entry.deleted && !self.is_blocked(&s.entry.author))
            .map(|s| self.view_of_feedback(&db, s))
            .collect();
        list.sort_by(|a, b| b.entry.created_at.cmp(&a.entry.created_at));
        list
    }

    fn emit_feedback(&self) {
        self.emit("feedback", json!(self.feedback_list()));
    }

    /// Bu bilgisayarda yayıncı anahtarı var mı? (Durum etiketlerini yalnızca yayıncı koyar.)
    pub fn feedback_is_publisher(&self) -> bool {
        publisher_key().is_some()
    }

    /// Hata bildirimine eklenecek sistem bilgisi (arayüz önizlemede gösterir).
    pub fn feedback_system_label(&self) -> String {
        system_label()
    }

    // ───────────── Kullanıcı işlemleri ─────────────

    pub fn feedback_create(&self, kind: &str, text: &str, include_system: bool) -> Result<FeedbackView, String> {
        if !FEEDBACK_KINDS.contains(&kind) {
            return Err("Geçersiz tür".into());
        }
        let text = sanitize_text(text, MAX_FEEDBACK_CHARS + 1);
        if text.chars().count() < MIN_FEEDBACK_CHARS {
            return Err("Biraz daha ayrıntı yazın".into());
        }
        if text.chars().count() > MAX_FEEDBACK_CHARS {
            return Err(format!("En fazla {MAX_FEEDBACK_CHARS} karakter yazılabilir"));
        }
        let me = self.identity.fingerprint.clone();
        let now = now_ms();
        let view = {
            let mut db = self.feedback.lock().unwrap();
            let mine: Vec<u64> = db.entries.values().filter(|s| s.entry.author == me).map(|s| s.entry.created_at).collect();
            if mine.iter().filter(|t| now.saturating_sub(**t) < BURST_WINDOW_MS).count() >= BURST_MAX {
                return Err("Kısa sürede çok fazla gönderdiniz, biraz sonra tekrar deneyin".into());
            }
            if mine.iter().filter(|t| now.saturating_sub(**t) < DAY_MS).count() >= DAY_MAX {
                return Err("Bugünlük gönderim sınırına ulaştınız".into());
            }
            if mine.len() >= MAX_PER_AUTHOR {
                return Err("Çok fazla kaydınız var; eskilerden bazılarını silin".into());
            }
            let entry = Feedback {
                id: uuid::Uuid::new_v4().to_string(),
                author: me.clone(),
                author_name: self.device_info().name,
                kind: kind.to_string(),
                text,
                created_at: now,
                app_version: CURRENT_VERSION.to_string(),
                system: if kind == "bug" && include_system { system_label() } else { String::new() },
                deleted: false,
                rev: 1,
            };
            let st = FeedbackState { entry, delivered: Vec::new() };
            let view = self.view_of_feedback(&db, &st);
            db.entries.insert(st.entry.id.clone(), st);
            self.save_feedback(&db);
            view
        };
        self.emit_feedback();
        Ok(view)
    }

    /// Kendi kaydını herkesten siler (diğer cihazlara "silindi" olarak gider).
    pub fn feedback_delete(&self, id: &str) -> Result<(), String> {
        let me = self.identity.fingerprint.clone();
        {
            let mut db = self.feedback.lock().unwrap();
            let st = db.entries.get_mut(id).ok_or("Kayıt bulunamadı")?;
            if st.entry.author != me {
                return Err("Yalnızca kendi yazdıklarınızı silebilirsiniz".into());
            }
            if st.entry.deleted {
                return Ok(());
            }
            st.entry.deleted = true;
            st.entry.text.clear();
            st.entry.system.clear();
            st.entry.rev += 1;
            st.delivered.clear();
            self.save_feedback(&db);
        }
        self.emit_feedback();
        Ok(())
    }

    /// "+1 / ben de istiyorum" oyunu verir ya da geri alır.
    pub fn feedback_vote(&self, id: &str, on: bool) -> Result<(), String> {
        let me = self.identity.fingerprint.clone();
        {
            let mut db = self.feedback.lock().unwrap();
            let st = db.entries.get(id).ok_or("Kayıt bulunamadı")?;
            if st.entry.deleted {
                return Err("Kayıt silinmiş".into());
            }
            if st.entry.author == me {
                return Err("Kendi yazdığınıza oy veremezsiniz".into());
            }
            let votes = db.votes.entry(id.to_string()).or_default();
            let prev = votes.get(&me).map_or(0, |v| v.rev);
            if votes.get(&me).is_some_and(|v| v.on == on) {
                return Ok(());
            }
            votes.insert(me, VoteState { on, rev: (prev + 1).max(now_ms()), delivered: Vec::new() });
            self.save_feedback(&db);
        }
        self.emit_feedback();
        Ok(())
    }

    /// (Yalnızca yayıncı) kayda durum koyar; imzalanıp herkese yayılır.
    pub fn feedback_set_status(&self, id: &str, status: &str, version: &str) -> Result<(), String> {
        if !FEEDBACK_STATUSES.contains(&status) {
            return Err("Geçersiz durum".into());
        }
        let version = version.trim();
        if !version.is_empty() && crate::update::parse_version(version).is_none() {
            return Err("Sürüm X.Y.Z biçiminde olmalı (ör. 1.15.0)".into());
        }
        let key = publisher_key().ok_or("Durumu yalnızca yayıncı değiştirebilir")?;
        {
            let mut db = self.feedback.lock().unwrap();
            if !db.entries.contains_key(id) {
                return Err("Kayıt bulunamadı".into());
            }
            let prev = db.statuses.get(id).map_or(0, |s| s.status.rev);
            let mut s = FeedbackStatus {
                entry: id.to_string(),
                status: status.to_string(),
                version: if status == "done" { version.to_string() } else { String::new() },
                rev: (prev + 1).max(now_ms()),
                sig: String::new(),
            };
            s.sig = sign_status(&s, &key)?;
            db.statuses.insert(id.to_string(), StatusState { status: s, delivered: Vec::new() });
            self.save_feedback(&db);
        }
        self.emit_feedback();
        Ok(())
    }

    // ───────────── Teslimat ─────────────

    /// Çevrimiçi cihazlara henüz almadıklarını gönderir (keşif döngüsünden): kendi kayıtlarımız,
    /// kendi oylarımız ve elimizdeki tüm imzalı durumlar.
    pub fn flush_feedback(self: &Arc<Self>) {
        let me = self.identity.fingerprint.clone();
        let online: Vec<Peer> = self.peers().into_iter().filter(|p| !p.blocked).collect();
        if online.is_empty() {
            return;
        }
        let mut jobs: Vec<(Peer, Vec<Feedback>, Vec<FeedbackVote>, Vec<FeedbackStatus>)> = Vec::new();
        {
            let db = self.feedback.lock().unwrap();
            for p in online {
                let fp = &p.fingerprint;
                let mut entries: Vec<Feedback> = db
                    .entries
                    .values()
                    .filter(|s| s.entry.author == me && !s.delivered.contains(fp))
                    .map(|s| s.entry.clone())
                    .collect();
                entries.sort_by_key(|f| f.created_at);
                entries.truncate(SYNC_BATCH);
                let votes: Vec<FeedbackVote> = db
                    .votes
                    .iter()
                    .filter_map(|(entry, m)| m.get(&me).map(|v| (entry, v)))
                    .filter(|(_, v)| !v.delivered.contains(fp))
                    .take(SYNC_BATCH)
                    .map(|(entry, v)| FeedbackVote { entry: entry.clone(), on: v.on, rev: v.rev })
                    .collect();
                let statuses: Vec<FeedbackStatus> = db
                    .statuses
                    .values()
                    .filter(|s| !s.delivered.contains(fp))
                    .take(SYNC_BATCH)
                    .map(|s| s.status.clone())
                    .collect();
                if entries.is_empty() && votes.is_empty() && statuses.is_empty() {
                    continue;
                }
                jobs.push((p, entries, votes, statuses));
            }
        }
        for (peer, entries, votes, statuses) in jobs {
            let flight = format!("feedback:{}", peer.fingerprint);
            if self.outbox_backoff.lock().unwrap().get(&flight).is_some_and(|until| Instant::now() < *until) {
                continue;
            }
            if !self.outbox_in_flight.lock().unwrap().insert(flight.clone()) {
                continue;
            }
            let node = self.clone();
            tokio::spawn(async move {
                let msg = Message::FeedbackSync {
                    device: node.device_info(),
                    entries: entries.clone(),
                    votes: votes.clone(),
                    statuses: statuses.clone(),
                };
                let reply = node.feedback_request(&peer, &msg).await;
                // Ret de "ulaştı" sayılır (engellenmiş vb.): aynı şeyi tekrar tekrar göndermeyelim.
                if matches!(reply, Ok(Message::FeedbackAck) | Ok(Message::ChatReject { .. })) {
                    let me = node.identity.fingerprint.clone();
                    let fp = peer.fingerprint.clone();
                    {
                        let mut db = node.feedback.lock().unwrap();
                        for f in &entries {
                            if let Some(st) = db.entries.get_mut(&f.id) {
                                if st.entry.rev == f.rev && !st.delivered.contains(&fp) {
                                    st.delivered.push(fp.clone());
                                }
                            }
                        }
                        for v in &votes {
                            if let Some(mine) = db.votes.get_mut(&v.entry).and_then(|m| m.get_mut(&me)) {
                                if mine.rev == v.rev && !mine.delivered.contains(&fp) {
                                    mine.delivered.push(fp.clone());
                                }
                            }
                        }
                        for s in &statuses {
                            if let Some(st) = db.statuses.get_mut(&s.entry) {
                                if st.status.rev == s.rev && !st.delivered.contains(&fp) {
                                    st.delivered.push(fp.clone());
                                }
                            }
                        }
                        node.save_feedback(&db);
                    }
                    if !entries.is_empty() {
                        node.emit_feedback();
                    }
                    node.outbox_backoff.lock().unwrap().remove(&flight);
                } else {
                    node.outbox_backoff.lock().unwrap().insert(flight.clone(), Instant::now() + RETRY_AFTER);
                }
                node.outbox_in_flight.lock().unwrap().remove(&flight);
            });
        }
    }

    async fn feedback_request(&self, peer: &Peer, msg: &Message) -> Result<Message, String> {
        let mut stream = self.connect(&self.candidates(peer), Some(peer.fingerprint.clone())).await?;
        write_msg(&mut stream, msg).await.map_err(|e| e.to_string())?;
        let reply = timeout(Duration::from_secs(8), read_msg_max(&mut stream, 64 * 1024))
            .await
            .map_err(|_| "yanıt yok".to_string())?
            .map_err(|e| e.to_string())?;
        let _ = stream.shutdown().await;
        Ok(reply)
    }

    // ───────────── Ağdan gelenler ─────────────

    pub(super) fn accept_feedback_sync(
        &self,
        sender: &str,
        entries: Vec<Feedback>,
        votes: Vec<FeedbackVote>,
        statuses: Vec<FeedbackStatus>,
    ) -> Message {
        let reject = |r: &str| Message::ChatReject { reason: r.to_string() };
        if self.is_blocked(sender) {
            return reject("blocked");
        }
        if entries.len() > MAX_SYNC_ITEMS || votes.len() > MAX_SYNC_ITEMS || statuses.len() > MAX_SYNC_ITEMS {
            return reject("too_many");
        }
        let me = self.identity.fingerprint.clone();
        let public_key = crate::update::public_key();
        let mut changed = false;
        // Kendi kaydımıza "yapıldı" geldi: haber verilecek.
        let mut done_for_me: Vec<(String, String, String)> = Vec::new();
        {
            let mut db = self.feedback.lock().unwrap();

            // Kayıtlar: yalnızca yazarın kendi kayıtları.
            let mut from_author = db.entries.values().filter(|s| s.entry.author == sender).count();
            for f in entries {
                let Some(f) = clean_feedback(f) else { continue };
                if f.author != sender {
                    continue;
                }
                let total = db.entries.len();
                match db.entries.get_mut(&f.id) {
                    Some(st) => {
                        if st.entry.author != sender || f.rev <= st.entry.rev {
                            continue;
                        }
                        // Oluşturulma zamanı ve tür sonradan değişmez.
                        let created_at = st.entry.created_at;
                        let kind = std::mem::take(&mut st.entry.kind);
                        st.entry = Feedback { created_at, kind, ..f };
                        changed = true;
                    }
                    None => {
                        if from_author >= MAX_PER_AUTHOR || total >= MAX_TOTAL {
                            continue;
                        }
                        // Gelecek tarihli kayıt listenin hep tepesinde kalmasın.
                        let created_at = f.created_at.min(now_ms());
                        db.entries.insert(f.id.clone(), FeedbackState { entry: Feedback { created_at, ..f }, delivered: Vec::new() });
                        from_author += 1;
                        changed = true;
                    }
                }
            }

            // Oylar: göndericinin kendi oyu.
            for v in votes {
                if !valid_message_id(&v.entry) {
                    continue;
                }
                let full = db.vote_count() >= MAX_VOTES;
                let m = db.votes.entry(v.entry.clone()).or_default();
                match m.get(sender) {
                    Some(old) if old.rev >= v.rev => continue,
                    None if full || m.len() >= MAX_TOTAL => continue,
                    _ => {}
                }
                m.insert(sender.to_string(), VoteState { on: v.on, rev: v.rev, delivered: Vec::new() });
                changed = true;
            }

            // Durumlar: kim gönderirse göndersin, yalnızca yayıncının imzasıyla.
            for s in statuses {
                if !valid_status(&s, &public_key) {
                    continue;
                }
                let full = db.statuses.len() >= MAX_TOTAL;
                match db.statuses.get_mut(&s.entry) {
                    // Aynısı zaten bizde: gönderen de buna sahip, ona geri göndermeyelim.
                    Some(st) if st.status.rev == s.rev => {
                        if !st.delivered.iter().any(|f| f == sender) {
                            st.delivered.push(sender.to_string());
                            changed = true;
                        }
                        continue;
                    }
                    Some(st) if st.status.rev > s.rev => continue,
                    None if full => continue,
                    _ => {}
                }
                let was_done = db.statuses.get(&s.entry).is_some_and(|st| st.status.status == "done");
                if s.status == "done" && !was_done {
                    if let Some(e) = db.entries.get(&s.entry).filter(|e| e.entry.author == me && !e.entry.deleted) {
                        done_for_me.push((s.entry.clone(), e.entry.text.chars().take(120).collect(), s.version.clone()));
                    }
                }
                db.statuses.insert(s.entry.clone(), StatusState { status: s, delivered: vec![sender.to_string()] });
                changed = true;
            }

            if changed {
                self.save_feedback(&db);
            }
        }
        if changed {
            self.emit_feedback();
        }
        for (id, text, version) in done_for_me {
            let title = if version.is_empty() { "İsteğiniz yapıldı 🎉".to_string() } else { format!("İsteğiniz v{version} sürümünde 🎉") };
            self.notify_to(&title, &text, json!({ "view": "feedback", "id": id }));
            self.emit("feedback-done", json!({ "id": id, "text": text, "version": version }));
        }
        Message::FeedbackAck
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(author: &str) -> Feedback {
        Feedback {
            id: "abc-123".into(),
            author: author.into(),
            author_name: "Ali\u{202E}".into(),
            kind: "idea".into(),
            text: "  karanlık tema daha koyu olsun\u{0007} ".into(),
            created_at: 1,
            app_version: "1.14.0<script>".into(),
            system: "Windows\n· x86_64".into(),
            deleted: false,
            rev: 1,
        }
    }

    #[test]
    fn clean_rejects_bad_and_sanitizes() {
        let fp = "a".repeat(64);
        let f = clean_feedback(sample(&fp)).unwrap();
        assert_eq!(f.author_name, "Ali");
        assert_eq!(f.text, "karanlık tema daha koyu olsun");
        assert_eq!(f.app_version, "1.14.0");
        assert_eq!(f.system, "Windows · x86_64");

        assert!(clean_feedback(Feedback { kind: "spam".into(), ..sample(&fp) }).is_none());
        assert!(clean_feedback(Feedback { id: "../x".into(), ..sample(&fp) }).is_none());
        assert!(clean_feedback(Feedback { text: " \u{200B} ".into(), ..sample(&fp) }).is_none());
        assert!(clean_feedback(sample("kısa")).is_none());
        // Silinmiş kayıt metin taşımaz.
        let d = clean_feedback(Feedback { deleted: true, ..sample(&fp) }).unwrap();
        assert!(d.text.is_empty() && d.system.is_empty());
    }

    #[test]
    fn status_signature_cannot_be_forged() {
        let (sk, pk) = crate::update::generate_keypair().unwrap();
        let mut s = FeedbackStatus { entry: "abc-123".into(), status: "done".into(), version: "1.15.0".into(), rev: 7, sig: String::new() };
        s.sig = sign_status(&s, &sk).unwrap();
        assert!(valid_status(&s, &pk));
        // İmzadan sonra değiştirilen alanlar reddedilir.
        assert!(!valid_status(&FeedbackStatus { status: "declined".into(), ..s.clone() }, &pk));
        assert!(!valid_status(&FeedbackStatus { entry: "baska".into(), ..s.clone() }, &pk));
        assert!(!valid_status(&FeedbackStatus { rev: 8, ..s.clone() }, &pk));
        // Başka bir anahtarla imzalanan durum reddedilir.
        let (other_sk, _) = crate::update::generate_keypair().unwrap();
        let mut forged = s.clone();
        forged.sig = sign_status(&forged, &other_sk).unwrap();
        assert!(!valid_status(&forged, &pk));
        // Bilinmeyen durum değeri, imzası doğru olsa bile reddedilir.
        let mut odd = FeedbackStatus { status: "hacked".into(), ..s.clone() };
        odd.sig = sign_status(&odd, &sk).unwrap();
        assert!(!valid_status(&odd, &pk));
    }
}
