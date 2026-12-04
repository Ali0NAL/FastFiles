//! Mesaj geçmişi. Sohbetler karşı cihazın sertifika parmak izine göre tutulur:
//! isim veya cihaz ID'si taklit edilse bile başkasının sohbetine mesaj eklenemez.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const MAX_PER_CONVERSATION: usize = 500;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum MsgStatus {
    Sending,
    Sent,
    Failed,
    Received,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessage {
    pub id: String,
    pub outgoing: bool,
    pub text: String,
    /// Unix ms. Gelen mesajlarda alındığı an (gönderenin saatine güvenilmez).
    pub at: u64,
    pub status: MsgStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Grup mesajı: gönderenin parmak izi ve adı (gelen mesajlarda).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_name: Option<String>,
    /// Grup mesajı (giden): henüz iletilemeyen üyeler. Çevrimiçi olunca otomatik gönderilir.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending: Vec<String>,
    /// Grup mesajı (giden): toplam alıcı sayısı.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub recipients: u32,
    /// "Ahmet gruba eklendi" gibi bilgi satırı.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub system: bool,
    /// Dosya balonu: bu mesaj bir (veya grupta birden fazla) dosya aktarımını temsil eder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<FileRef>,
    /// Alıntılanarak yanıtlanan mesaj.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<ReplyRef>,
    /// Tepkiler: kişi başına en fazla bir emoji.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reactions: Vec<Reaction>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub edited: bool,
    /// Gönderen herkesten sildi (metin boşaltılır).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deleted: bool,
    /// Grupta bu cihazdan (adıyla ya da @herkes ile) bahsedildi.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mention: bool,
    /// Sohbette sabitlendi (sohbetteki herkes sabitleyip kaldırabilir; olay herkese gider).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    /// Sabitleyen kişinin adı.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_by: Option<String>,
}

/// Bir sohbette en fazla bu kadar sabitlenmiş mesaj olur.
pub const MAX_PINNED: usize = 10;

/// Tüm sohbetlerde arama sonucu.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    /// Sohbet anahtarı (parmak izi ya da "g:<id>").
    pub key: String,
    pub name: String,
    pub group: bool,
    pub id: String,
    /// Eşleşmenin çevresinden kısa bir parça.
    pub snippet: String,
    pub at: u64,
    pub outgoing: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sender_name: Option<String>,
    pub file: bool,
}

/// `text` içinde `needle_lower` geçen yerin çevresinden en fazla ~`max` karakterlik parça.
fn snippet_around(text: &str, needle_lower: &str, max: usize) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    let lower: Vec<char> = text.chars().map(|c| c.to_lowercase().next().unwrap_or(c)).collect();
    let needle: Vec<char> = needle_lower.chars().collect();
    if needle.is_empty() || needle.len() > lower.len() {
        return None;
    }
    let pos = (0..=lower.len() - needle.len()).find(|&i| lower[i..i + needle.len()] == needle[..])?;
    let start = pos.saturating_sub(max / 3);
    let end = (start + max).min(chars.len());
    let mut s: String = chars[start..end].iter().collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
    if start > 0 {
        s.insert(0, '…');
    }
    if end < chars.len() {
        s.push('…');
    }
    Some(s)
}

/// Yanıtlanan mesajın kısa özeti (alıntı satırında gösterilir).
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ReplyRef {
    pub id: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub name: String,
}

pub const REPLY_SNIPPET_CHARS: usize = 120;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Reaction {
    pub fp: String,
    pub emoji: String,
}

/// Kabul edilen tepki emojileri (uydurma/uzun metin tepki olarak kabul edilmez).
pub const REACTIONS: [&str; 8] = ["👍", "❤️", "😂", "😮", "😢", "🙏", "🎉", "🔥"];

/// Sohbet olayı (ağ üzerinden). Yalnızca mesajın sahibi düzenleyip silebilir.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ChatEventKind {
    /// `emoji` boşsa tepki kaldırılır.
    React { id: String, emoji: String },
    Edit { id: String, text: String },
    Delete { id: String },
    /// Dürtme: karşının penceresi titrer.
    Nudge,
    /// Animasyonlu gönderi (hediye, kalp, kurşun): karşının tüm ekranında oynar.
    Effect { effect: String },
    /// Sanal ofiste "koltuğunu bana bırakır mısın?" isteği (hedefin oturduğu koltuk numarası).
    SeatRequest { seat: u8 },
    /// Koltuk isteğine yanıt: kabul (ok) ise istek sahibi o koltuğa oturur.
    SeatReply { seat: u8, ok: bool },
    /// Mesajı sohbette sabitle (on) ya da sabitlemeyi kaldır. Sohbetteki herkes yapabilir.
    Pin { id: String, on: bool },
}

/// Kabul edilen ekran animasyonları.
pub const EFFECTS: [&str; 3] = ["gift", "heart", "bullet"];

/// Metinde `@ad` ya da `@herkes` geçiyor mu? (Büyük/küçük harf duyarsız, ad bir kelime sınırında bitmeli.)
pub fn mentions(text: &str, my_name: &str) -> bool {
    let lower = text.to_lowercase();
    if lower.contains("@herkes") || lower.contains("@everyone") {
        return true;
    }
    let name = my_name.trim().to_lowercase();
    if name.is_empty() {
        return false;
    }
    let needle = format!("@{name}");
    let mut from = 0;
    while let Some(pos) = lower[from..].find(&needle) {
        let end = from + pos + needle.len();
        if lower[end..].chars().next().map_or(true, |c| !c.is_alphanumeric()) {
            return true;
        }
        from = end;
    }
    false
}

/// Sohbetteki dosya balonu. Durum ve ilerleme bağlı aktarım kayıtlarından okunur.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FileRef {
    pub title: String,
    pub count: u32,
    pub total: u64,
    /// Bu balona bağlı yerel aktarımlar (grupta üye başına bir tane).
    #[serde(default)]
    pub transfers: Vec<FileTransferRef>,
    /// (Gönderen, grup) çevrimdışı üyelere sonra göndermek için kaynak yollar.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FileTransferRef {
    /// Karşı cihazın parmak izi.
    pub to: String,
    /// Yerel aktarım kimliği.
    pub id: String,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl Default for MsgStatus {
    fn default() -> Self {
        MsgStatus::Received
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GroupMember {
    pub fingerprint: String,
    pub name: String,
}

/// Grup bilgisi. Yalnızca `admin` (oluşturan cihazın parmak izi) değiştirebilir;
/// her değişiklikte `rev` artar, eski sürümler yok sayılır.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GroupInfo {
    pub id: String,
    pub name: String,
    pub admin: String,
    pub members: Vec<GroupMember>,
    pub rev: u64,
    #[serde(default)]
    pub deleted: bool,
}

impl GroupInfo {
    pub fn has(&self, fp: &str) -> bool {
        self.members.iter().any(|m| m.fingerprint == fp)
    }
    pub fn member_name(&self, fp: &str) -> Option<&str> {
        self.members.iter().find(|m| m.fingerprint == fp).map(|m| m.name.as_str())
    }
}

/// Grup sohbetlerinin anahtarı. Birebir sohbetlerde anahtar karşı cihazın parmak izidir.
pub fn group_key(id: &str) -> String {
    format!("g:{id}")
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Conversation {
    /// Sohbet anahtarı: karşı cihazın parmak izi ya da grup için "g:<id>".
    pub fingerprint: String,
    pub name: String,
    pub unread: u32,
    pub messages: Vec<ChatMessage>,
    #[serde(default)]
    pub group: Option<GroupInfo>,
    /// Gruptan ayrıldım / çıkarıldım / grup silindi.
    #[serde(default)]
    pub left: bool,
    /// (Yönetici) son grup bilgisini henüz almamış üyeler.
    #[serde(default)]
    pub sync_pending: Vec<String>,
    /// (Üye) ayrıldığımı yöneticiye henüz bildiremedim.
    #[serde(default)]
    pub leave_pending: bool,
    /// Kullanıcı sildi ama bekleyen bildirimler (ayrılık/silme) var: listede gösterilmez,
    /// bildirimler gidince tamamen kaldırılır.
    #[serde(default)]
    pub hidden: bool,
}

/// Giden kutusu mesajı bekleyen alıcısı kalmadıysa "gönderiliyor" durumunda takılı kalmasın.
pub fn settle(m: &mut ChatMessage) {
    if m.outgoing && m.pending.is_empty() && m.status == MsgStatus::Sending {
        m.status = MsgStatus::Sent;
    }
}

/// En eski mesajları atarak sohbeti sınırda tutar; henüz iletilmemiş giden mesajlar atılmaz.
fn trim(messages: &mut Vec<ChatMessage>) {
    let mut extra = messages.len().saturating_sub(MAX_PER_CONVERSATION);
    if extra == 0 {
        return;
    }
    messages.retain(|m| {
        if extra > 0 && !(m.outgoing && !m.pending.is_empty()) {
            extra -= 1;
            false
        } else {
            true
        }
    });
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationSummary {
    pub fingerprint: String,
    pub name: String,
    pub unread: u32,
    pub last: Option<ChatMessage>,
    pub group: Option<GroupInfo>,
    pub left: bool,
}

/// Çevrimiçi olunca yapılacak teslimatlar.
#[derive(Debug, Clone)]
pub enum OutboxItem {
    /// Yönetici → üye: güncel grup bilgisi
    GroupSync { key: String, to: String, group: GroupInfo },
    /// Grup mesajı → henüz almamış üye
    Message { key: String, to: String, group_id: String, msg: ChatMessage },
    /// Grup dosyası → henüz gönderilmemiş üye (aktarım başlatılır)
    File { key: String, to: String, group_id: String, msg: ChatMessage },
    /// Üye → yönetici: ayrılıyorum
    Leave { key: String, to: String, group_id: String },
    /// Birebir sohbette çevrimdışı kişiye bırakılan dosya: kişi çevrimiçi olunca gönderilir.
    DirectFile { key: String, to: String, msg: ChatMessage },
    /// Birebir sohbette çevrimdışı kişiye yazılan mesaj: kişi çevrimiçi olunca iletilir.
    DirectMessage { key: String, to: String, msg: ChatMessage },
}

/// Bekleyen grup mesajlarından bu kadar eskiyse vazgeçilir.
const OUTBOX_MAX_AGE_MS: u64 = 3 * 24 * 60 * 60 * 1000;

pub struct ChatStore {
    path: PathBuf,
    convs: HashMap<String, Conversation>,
}

impl ChatStore {
    pub fn load(path: &Path) -> Self {
        let list: Vec<Conversation> = crate::store::read_json(path).unwrap_or_default();
        let mut convs = HashMap::new();
        for mut c in list {
            // Uygulama kapanırken yolda kalan birebir mesajlar gönderilememiş sayılır.
            // (Grup mesajları giden kutusundan teslim edilmeye devam eder.)
            for m in c.messages.iter_mut().filter(|m| m.status == MsgStatus::Sending && m.pending.is_empty()) {
                m.status = MsgStatus::Failed;
                m.error = Some("Uygulama kapandı".into());
            }
            convs.insert(c.fingerprint.clone(), c);
        }
        Self { path: path.to_path_buf(), convs }
    }

    fn save(&self) {
        let list: Vec<&Conversation> = self.convs.values().collect();
        if let Ok(json) = serde_json::to_vec(&list) {
            let _ = crate::store::write_atomic(&self.path, &json);
        }
    }

    /// Mesajı ekler; (okunmamış sayısı) döndürür.
    pub fn push(&mut self, fingerprint: &str, name: &str, msg: ChatMessage) -> u32 {
        self.push_inner(fingerprint, name, msg, true)
    }

    /// Okunmamış sayısını artırmadan ekler (dosya balonları: aktarım zaten bildirim gösterir).
    pub fn push_quiet(&mut self, fingerprint: &str, name: &str, msg: ChatMessage) -> u32 {
        self.push_inner(fingerprint, name, msg, false)
    }

    /// Bir mesajı değiştirir ve kaydeder.
    pub fn update_message(&mut self, key: &str, id: &str, f: impl FnOnce(&mut ChatMessage)) -> Option<ChatMessage> {
        let m = self.convs.get_mut(key)?.messages.iter_mut().find(|m| m.id == id)?;
        f(m);
        let out = m.clone();
        self.save();
        Some(out)
    }

    fn push_inner(&mut self, fingerprint: &str, name: &str, msg: ChatMessage, count_unread: bool) -> u32 {
        let conv = self.convs.entry(fingerprint.to_string()).or_insert_with(|| Conversation {
            fingerprint: fingerprint.to_string(),
            ..Default::default()
        });
        conv.name = name.to_string();
        if !msg.outgoing && count_unread {
            conv.unread += 1;
        }
        conv.hidden = false;
        conv.messages.push(msg);
        trim(&mut conv.messages);
        let unread = conv.unread;
        self.save();
        unread
    }

    /// Birebir sohbette hâlâ iletilmeyi bekleyen (giden kutusundaki) yazılı mesaj var mı?
    pub fn has_queued_text(&self, fingerprint: &str) -> bool {
        self.convs
            .get(fingerprint)
            .map_or(false, |c| c.group.is_none() && c.messages.iter().any(|m| m.outgoing && m.file.is_none() && !m.pending.is_empty()))
    }

    pub fn contains(&self, fingerprint: &str, id: &str) -> bool {
        self.convs.get(fingerprint).map_or(false, |c| c.messages.iter().any(|m| m.id == id))
    }

    pub fn get(&self, fingerprint: &str, id: &str) -> Option<ChatMessage> {
        self.convs.get(fingerprint)?.messages.iter().find(|m| m.id == id).cloned()
    }

    pub fn conversation_meta(&self, fingerprint: &str) -> Option<(String, u32)> {
        self.convs.get(fingerprint).map(|c| (c.name.clone(), c.unread))
    }

    pub fn update_status(
        &mut self,
        fingerprint: &str,
        id: &str,
        status: MsgStatus,
        error: Option<String>,
    ) -> Option<ChatMessage> {
        let m = self.convs.get_mut(fingerprint)?.messages.iter_mut().find(|m| m.id == id)?;
        m.status = status;
        m.error = error;
        let out = m.clone();
        self.save();
        Some(out)
    }

    pub fn mark_read(&mut self, fingerprint: &str) {
        if let Some(c) = self.convs.get_mut(fingerprint) {
            if c.unread != 0 {
                c.unread = 0;
                self.save();
            }
        }
    }

    pub fn history(&self, fingerprint: &str) -> Vec<ChatMessage> {
        self.convs.get(fingerprint).map(|c| c.messages.clone()).unwrap_or_default()
    }

    pub fn clear(&mut self, fingerprint: &str) {
        if self.convs.remove(fingerprint).is_some() {
            self.save();
        }
    }

    fn summarize(c: &Conversation) -> ConversationSummary {
        ConversationSummary {
            fingerprint: c.fingerprint.clone(),
            name: c.name.clone(),
            unread: c.unread,
            last: c.messages.last().cloned(),
            group: c.group.clone(),
            left: c.left,
        }
    }

    pub fn summary(&self, key: &str) -> Option<ConversationSummary> {
        self.convs.get(key).map(Self::summarize)
    }

    pub fn conv(&self, key: &str) -> Option<&Conversation> {
        self.convs.get(key)
    }

    /// Sohbeti değiştirir ve kaydeder.
    pub fn with<R>(&mut self, key: &str, f: impl FnOnce(&mut Conversation) -> R) -> Option<R> {
        let r = f(self.convs.get_mut(key)?);
        self.save();
        Some(r)
    }

    pub fn insert(&mut self, conv: Conversation) {
        self.convs.insert(conv.fingerprint.clone(), conv);
        self.save();
    }

    /// Bilgi satırı ekler ("Ahmet gruba eklendi").
    pub fn push_system(&mut self, key: &str, text: String, at: u64) -> Option<ChatMessage> {
        let msg = ChatMessage {
            id: uuid::Uuid::new_v4().to_string(),
            text,
            at,
            system: true,
            ..Default::default()
        };
        let conv = self.convs.get_mut(key)?;
        conv.messages.push(msg.clone());
        trim(&mut conv.messages);
        self.save();
        Some(msg)
    }

    /// Yapılması gereken teslimatlar. Çok eski bekleyen mesajlardan vazgeçilir.
    pub fn outbox(&mut self, now: u64, my_fp: &str) -> Vec<OutboxItem> {
        let mut items = Vec::new();
        // Silinmiş ve bekleyen bildirimi kalmamış sohbetler tamamen kaldırılır.
        let before = self.convs.len();
        self.convs.retain(|_, c| !(c.hidden && !c.leave_pending && c.sync_pending.is_empty()));
        let mut changed = self.convs.len() != before;
        for conv in self.convs.values_mut() {
            let Some(group) = conv.group.clone() else {
                // Birebir sohbet: "çevrimiçi olunca gönder" mesajları ve dosyaları.
                for m in conv.messages.iter_mut().filter(|m| m.outgoing && !m.pending.is_empty()) {
                    if now.saturating_sub(m.at) > OUTBOX_MAX_AGE_MS {
                        m.status = MsgStatus::Failed;
                        m.error = Some("3 gün içinde gönderilemedi".into());
                        m.pending.clear();
                        changed = true;
                        continue;
                    }
                    let (key, to, msg) = (conv.fingerprint.clone(), conv.fingerprint.clone(), m.clone());
                    items.push(if m.file.is_some() { OutboxItem::DirectFile { key, to, msg } } else { OutboxItem::DirectMessage { key, to, msg } });
                }
                continue;
            };
            if group.admin == my_fp {
                for to in &conv.sync_pending {
                    items.push(OutboxItem::GroupSync { key: conv.fingerprint.clone(), to: to.clone(), group: group.clone() });
                }
            }
            if conv.leave_pending && !group.admin.is_empty() && group.admin != my_fp {
                items.push(OutboxItem::Leave { key: conv.fingerprint.clone(), to: group.admin.clone(), group_id: group.id.clone() });
            }
            for m in conv.messages.iter_mut().filter(|m| m.outgoing && !m.pending.is_empty()) {
                if now.saturating_sub(m.at) > OUTBOX_MAX_AGE_MS || conv.left {
                    if !conv.left {
                        m.status = MsgStatus::Failed;
                        m.error = Some(format!("{} kişiye 3 gün içinde ulaştırılamadı", m.pending.len()));
                    } else {
                        settle(m);
                    }
                    m.pending.clear();
                    changed = true;
                    continue;
                }
                for to in &m.pending {
                    if m.file.is_some() {
                        items.push(OutboxItem::File { key: conv.fingerprint.clone(), to: to.clone(), group_id: group.id.clone(), msg: m.clone() });
                        continue;
                    }
                    items.push(OutboxItem::Message {
                        key: conv.fingerprint.clone(),
                        to: to.clone(),
                        group_id: group.id.clone(),
                        msg: m.clone(),
                    });
                }
            }
        }
        if changed {
            self.save();
        }
        items
    }

    /// Tüm mesajları siler (PIN unutulunca). Grup üyelikleri korunur, yalnızca mesajlar gider.
    pub fn wipe_messages(&mut self) {
        self.convs.retain(|_, c| c.group.is_some());
        for c in self.convs.values_mut() {
            c.messages.clear();
            c.unread = 0;
        }
        self.save();
    }

    /// Tüm sohbetlerde (gizlenmiş olanlar hariç) metin ve dosya adlarında arar; en yeniler önce.
    pub fn search(&self, query: &str, limit: usize) -> Vec<SearchHit> {
        let q: String = query.trim().chars().map(|c| c.to_lowercase().next().unwrap_or(c)).collect();
        if q.chars().count() < 2 {
            return Vec::new();
        }
        let mut hits = Vec::new();
        for c in self.convs.values().filter(|c| !c.hidden) {
            for m in c.messages.iter().filter(|m| !m.system && !m.deleted) {
                let (hay, file) = match &m.file {
                    Some(f) => (f.title.as_str(), true),
                    None => (m.text.as_str(), false),
                };
                let Some(snippet) = snippet_around(hay, &q, 110) else { continue };
                hits.push(SearchHit {
                    key: c.fingerprint.clone(),
                    name: c.name.clone(),
                    group: c.group.is_some(),
                    id: m.id.clone(),
                    snippet,
                    at: m.at,
                    outgoing: m.outgoing,
                    sender_name: m.sender_name.clone(),
                    file,
                });
            }
        }
        hits.sort_by(|a, b| b.at.cmp(&a.at));
        hits.truncate(limit);
        hits
    }

    /// Gizlenmemiş sohbetlerdeki her gerçek metin mesajı (sistem, silinmiş ve dosya mesajları hariç).
    pub fn for_each_message<'a>(&'a self, mut f: impl FnMut(&'a Conversation, &'a ChatMessage)) {
        for c in self.convs.values().filter(|c| !c.hidden) {
            for m in c.messages.iter().filter(|m| !m.system && !m.deleted && m.file.is_none()) {
                f(c, m);
            }
        }
    }

    /// Sohbetteki sabitlenmiş mesaj sayısı.
    pub fn pinned_count(&self, key: &str) -> usize {
        self.convs.get(key).map_or(0, |c| c.messages.iter().filter(|m| m.pinned).count())
    }

    pub fn summaries(&self) -> Vec<ConversationSummary> {
        let mut list: Vec<ConversationSummary> = self.convs.values().filter(|c| !c.hidden).map(Self::summarize).collect();
        list.sort_by(|a, b| {
            let at = |s: &ConversationSummary| s.last.as_ref().map_or(0, |m| m.at);
            at(b).cmp(&at(a))
        });
        list
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snippet_finds_case_insensitive_and_trims() {
        assert_eq!(snippet_around("Toplantı linki burada", "linki", 50).as_deref(), Some("Toplantı linki burada"));
        assert_eq!(snippet_around("ZOOM linki", "zoom", 50).as_deref(), Some("ZOOM linki"));
        assert!(snippet_around("merhaba", "yok", 50).is_none());
        assert!(snippet_around("ab", "abc", 50).is_none());
        let long = format!("{} hedef {}", "a ".repeat(100), "b ".repeat(100));
        let s = snippet_around(&long, "hedef", 30).unwrap();
        assert!(s.starts_with('…') && s.ends_with('…') && s.contains("hedef"));
    }

    #[test]
    fn search_skips_deleted_system_and_hidden() {
        let dir = std::env::temp_dir().join(format!("ff-search-{}", std::process::id()));
        let mut store = ChatStore::load(&dir.join("chats.json"));
        let msg = |id: &str, text: &str| ChatMessage { id: id.into(), text: text.into(), at: 1, ..Default::default() };
        store.push("a", "Ali", msg("1", "Toplantı linki: zoom"));
        store.push("a", "Ali", ChatMessage { deleted: true, ..msg("2", "zoom silindi") });
        store.push("a", "Ali", ChatMessage { system: true, ..msg("3", "zoom sistem") });
        let hits = store.search("ZOOM", 10);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "1");
        assert!(store.search("z", 10).is_empty(), "tek harfle arama yapılmaz");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
