//! Kullanım özeti: haftalık ve yıllık "FastFiles özetin" (`node` modülünün alt modülü).
//!
//! Biten her başarılı aktarım küçük bir kayıt olarak `stats.json`'a eklenir (en fazla ~400 gün).
//! Aktarım geçmişi (`transfers.json`) yalnızca son 300 kaydı tuttuğundan uzun dönem özeti bu
//! kayıtlardan çıkar. Kayıt tutulmaya başlamadan önceki dönem için (ilk sürümde) geçmişteki
//! aktarımlar kullanılır; mesaj istatistikleri doğrudan sohbet geçmişinden hesaplanır.
//! Hiçbir şey ağa gönderilmez: özet yalnızca bu bilgisayarda hesaplanır.

use super::*;
use serde::Deserialize;

/// En fazla bu kadar aktarım kaydı tutulur (fazlası en eskiden silinir).
const MAX_EVENTS: usize = 50_000;
/// Bundan eski kayıtlar silinir.
const KEEP_MS: u64 = 400 * 86_400_000;
/// "En hızlı aktarım" için en küçük boyut (küçük dosyalarda hız ölçümü anlamsız).
const FAST_MIN_BYTES: u64 = 5 * 1024 * 1024;
const DAY_MS: i64 = 86_400_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferStat {
    pub at: u64,
    /// Gönderim mi (true) alım mı?
    pub out: bool,
    pub bytes: u64,
    pub files: u64,
    /// Karşı tarafın parmak izi (bilinmiyorsa cihaz kimliği).
    pub peer: String,
    pub name: String,
    /// Ortalama hız (bayt/sn); bilinmiyorsa 0.
    #[serde(default)]
    pub speed: f64,
    #[serde(default)]
    pub title: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub(super) struct StatsDb {
    /// Kayıt tutulmaya başlanan an.
    #[serde(default)]
    pub since: u64,
    #[serde(default)]
    pub transfers: Vec<TransferStat>,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RecapPerson {
    pub fp: String,
    pub name: String,
    pub bytes: u64,
    pub transfers: u32,
    pub messages: u32,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RecapGroup {
    pub key: String,
    pub name: String,
    pub messages: u32,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Recap {
    pub from: u64,
    pub to: u64,
    pub sent_bytes: u64,
    pub recv_bytes: u64,
    pub sent_files: u64,
    pub recv_files: u64,
    pub transfers: u32,
    pub biggest: Option<TransferStat>,
    pub fastest: Option<TransferStat>,
    /// En çok etkileşilen kişiler (en fazla 5).
    pub people: Vec<RecapPerson>,
    /// Dosya ya da mesajlaşılan farklı kişi sayısı.
    pub people_count: u32,
    pub top_group: Option<RecapGroup>,
    /// Yerel saate göre etkinlik (aktarım + gönderilen mesaj) dağılımı.
    pub hours: [u32; 24],
    /// Pazartesi = 0.
    pub weekdays: [u32; 7],
    pub active_days: u32,
    /// Art arda etkin gün sayısının en uzunu.
    pub streak: u32,
    pub messages_sent: u32,
    pub messages_recv: u32,
    /// En çok kullanılan emojiler (gönderdiğim mesajlarda).
    pub emojis: Vec<(String, u32)>,
    /// Aynı uzunluktaki bir önceki dönem (karşılaştırma için).
    pub prev_bytes: u64,
    pub prev_messages: u32,
    pub prev_transfers: u32,
}

/// Emoji sayılır mı? (Ten rengi, birleştirici ve varyasyon seçicileri sayılmaz.)
fn is_emoji(c: char) -> bool {
    let u = c as u32;
    if (0x1F3FB..=0x1F3FF).contains(&u) {
        return false;
    }
    (0x1F300..=0x1FAFF).contains(&u) || (0x2600..=0x27BF).contains(&u) || (0x1F000..=0x1F2FF).contains(&u)
}

/// Yerel gün numarası (1970-01-01'den beri) ve saat.
fn local(at: u64, tz_min: i32) -> (i64, usize) {
    let t = at as i64 + tz_min as i64 * 60_000;
    let day = t.div_euclid(DAY_MS);
    let hour = (t.rem_euclid(DAY_MS) / 3_600_000) as usize;
    (day, hour)
}

/// 1970-01-01 perşembedir: pazartesi = 0.
fn weekday(day: i64) -> usize {
    (day + 3).rem_euclid(7) as usize
}

fn longest_streak(days: &HashSet<i64>) -> u32 {
    let mut best = 0;
    for &d in days {
        if days.contains(&(d - 1)) {
            continue;
        }
        let mut n = 1;
        while days.contains(&(d + n)) {
            n += 1;
        }
        best = best.max(n as u32);
    }
    best
}

/// Bir mesajın sayılacak bilgisi (sohbet geçmişinden).
pub(super) struct MsgStat<'a> {
    pub key: &'a str,
    pub name: &'a str,
    pub group: bool,
    pub at: u64,
    pub out: bool,
    pub text: &'a str,
}

/// Aktarım ve mesajlardan özet çıkarır (saf hesap; test edilebilir).
pub(super) fn compute<'a>(
    from: u64,
    to: u64,
    tz_min: i32,
    transfers: &[TransferStat],
    messages: impl Iterator<Item = MsgStat<'a>>,
) -> Recap {
    let mut r = Recap { from, to, ..Default::default() };
    let mut people: HashMap<String, RecapPerson> = HashMap::new();
    let mut groups: HashMap<String, RecapGroup> = HashMap::new();
    let mut days: HashSet<i64> = HashSet::new();
    let mut emojis: HashMap<String, u32> = HashMap::new();
    let mut tick = |r: &mut Recap, at: u64| {
        let (day, hour) = local(at, tz_min);
        r.hours[hour] += 1;
        r.weekdays[weekday(day)] += 1;
        days.insert(day);
    };
    for t in transfers.iter().filter(|t| t.at >= from && t.at < to) {
        r.transfers += 1;
        if t.out {
            r.sent_bytes += t.bytes;
            r.sent_files += t.files;
        } else {
            r.recv_bytes += t.bytes;
            r.recv_files += t.files;
        }
        if r.biggest.as_ref().map_or(true, |b| t.bytes > b.bytes) {
            r.biggest = Some(t.clone());
        }
        if t.bytes >= FAST_MIN_BYTES && t.speed > 0.0 && r.fastest.as_ref().map_or(true, |b| t.speed > b.speed) {
            r.fastest = Some(t.clone());
        }
        let p = people.entry(t.peer.clone()).or_insert_with(|| RecapPerson { fp: t.peer.clone(), ..Default::default() });
        p.name = t.name.clone();
        p.bytes += t.bytes;
        p.transfers += 1;
        tick(&mut r, t.at);
    }
    for m in messages.filter(|m| m.at >= from && m.at < to) {
        if m.out {
            r.messages_sent += 1;
            for c in m.text.chars().filter(|c| is_emoji(*c)) {
                *emojis.entry(c.to_string()).or_default() += 1;
            }
            tick(&mut r, m.at);
        } else {
            r.messages_recv += 1;
        }
        if m.group {
            let g = groups.entry(m.key.to_string()).or_insert_with(|| RecapGroup { key: m.key.to_string(), name: m.name.to_string(), messages: 0 });
            g.messages += 1;
        } else {
            let p = people.entry(m.key.to_string()).or_insert_with(|| RecapPerson { fp: m.key.to_string(), name: m.name.to_string(), ..Default::default() });
            if p.name.is_empty() {
                p.name = m.name.to_string();
            }
            p.messages += 1;
        }
    }
    r.people_count = people.len() as u32;
    let mut list: Vec<RecapPerson> = people.into_values().collect();
    // Dosya alışverişi mesajdan ağır sayılır.
    list.sort_by(|a, b| (b.transfers * 3 + b.messages).cmp(&(a.transfers * 3 + a.messages)).then(b.bytes.cmp(&a.bytes)));
    list.truncate(5);
    r.people = list;
    r.top_group = groups.into_values().max_by_key(|g| g.messages);
    r.active_days = days.len() as u32;
    r.streak = longest_streak(&days);
    let mut em: Vec<(String, u32)> = emojis.into_iter().collect();
    em.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    em.truncate(5);
    r.emojis = em;
    r
}

impl Node {
    pub(super) fn load_stats(&self) {
        let mut db = crate::store::read_json::<StatsDb>(&self.stats_path).unwrap_or_default();
        if db.since == 0 {
            db.since = now_ms();
            if let Ok(json) = serde_json::to_vec(&db) {
                let _ = crate::store::write_atomic(&self.stats_path, &json);
            }
        }
        *self.stats.lock().unwrap() = db;
    }

    /// Karşı cihazın parmak izi (aktarımlarda cihaz kimliği tutulur).
    fn stat_peer(&self, peer_id: &str) -> String {
        self.peers().into_iter().find(|p| p.id == peer_id).map(|p| p.fingerprint).unwrap_or_else(|| peer_id.to_string())
    }

    /// Başarıyla biten aktarımı özete ekler.
    pub(super) fn record_transfer_stat(&self, t: &Transfer, speed: f64) {
        let stat = TransferStat {
            at: t.finished_at.unwrap_or_else(now_ms),
            out: t.direction == Direction::Send,
            bytes: t.total,
            files: t.file_count as u64,
            peer: self.stat_peer(&t.peer_id),
            name: t.peer_name.clone(),
            speed,
            title: t.title.chars().take(80).collect(),
        };
        let json = {
            let mut db = self.stats.lock().unwrap();
            db.transfers.push(stat);
            let cutoff = now_ms().saturating_sub(KEEP_MS);
            db.transfers.retain(|s| s.at >= cutoff);
            if db.transfers.len() > MAX_EVENTS {
                let extra = db.transfers.len() - MAX_EVENTS;
                db.transfers.drain(..extra);
            }
            serde_json::to_vec(&*db)
        };
        if let Ok(json) = json {
            let _ = crate::store::write_atomic(&self.stats_path, &json);
        }
    }

    /// `from`–`to` arasının özeti. `tz_min`: yerel saatin UTC'den farkı (dakika).
    pub fn recap(&self, from: u64, to: u64, tz_min: i32) -> Recap {
        let to = to.max(from);
        let tz_min = tz_min.clamp(-14 * 60, 14 * 60);
        let span = to - from;
        let prev_from = from.saturating_sub(span);
        // Kayıtlar + kayıt tutulmadan önceki dönem için aktarım geçmişi.
        let mut transfers: Vec<TransferStat> = {
            let db = self.stats.lock().unwrap();
            let since = db.since;
            let mut list: Vec<TransferStat> = db.transfers.iter().filter(|s| s.at >= prev_from && s.at < to).cloned().collect();
            let old: Vec<Transfer> = self
                .transfers
                .lock()
                .unwrap()
                .values()
                .filter(|t| t.status == Status::Done && t.finished_at.is_some_and(|f| f < since && f >= prev_from && f < to))
                .cloned()
                .collect();
            drop(db);
            for t in old {
                list.push(TransferStat {
                    at: t.finished_at.unwrap_or(t.created_at),
                    out: t.direction == Direction::Send,
                    bytes: t.total,
                    files: t.file_count as u64,
                    peer: self.stat_peer(&t.peer_id),
                    name: t.peer_name.clone(),
                    speed: 0.0,
                    title: t.title.chars().take(80).collect(),
                });
            }
            list
        };
        transfers.sort_by_key(|t| t.at);
        let chats = self.chats.lock().unwrap();
        let msgs = || {
            let mut v = Vec::new();
            chats.for_each_message(|c, m| {
                v.push(MsgStat { key: &c.fingerprint, name: &c.name, group: c.group.is_some(), at: m.at, out: m.outgoing, text: &m.text });
            });
            v
        };
        let mut r = compute(from, to, tz_min, &transfers, msgs().into_iter());
        let prev = compute(prev_from, from, tz_min, &transfers, msgs().into_iter());
        r.prev_bytes = prev.sent_bytes + prev.recv_bytes;
        r.prev_messages = prev.messages_sent;
        r.prev_transfers = prev.transfers;
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tr(at: u64, out: bool, bytes: u64, peer: &str, speed: f64) -> TransferStat {
        TransferStat { at, out, bytes, files: 1, peer: peer.into(), name: peer.to_uppercase(), speed, title: format!("{peer}-{at}") }
    }

    #[test]
    fn recap_counts_people_hours_and_emojis() {
        // 2026-12-07 pazartesi 00:00 UTC
        let mon = 20_794 * DAY_MS as u64;
        let h = 3_600_000;
        let list = vec![
            tr(mon + 9 * h, true, 10 * 1024 * 1024, "a", 50e6),
            tr(mon + 10 * h, false, 3 * 1024 * 1024 * 1024, "b", 80e6),
            tr(mon + DAY_MS as u64 + 15 * h, true, 1000, "a", 900e6),
            tr(mon - DAY_MS as u64, true, 999, "a", 0.0), // dönem dışı
        ];
        let msgs = vec![
            MsgStat { key: "a", name: "A", group: false, at: mon + 15 * h, out: true, text: "selam 😂😂 👍🏻" },
            MsgStat { key: "g:1", name: "Ekip", group: true, at: mon + 16 * h, out: true, text: "tamam 👍" },
            MsgStat { key: "b", name: "B", group: false, at: mon + 17 * h, out: false, text: "😂" },
        ];
        let r = compute(mon, mon + 7 * DAY_MS as u64, 180, &list, msgs.into_iter());
        assert_eq!(r.transfers, 3);
        assert_eq!(r.sent_bytes, 10 * 1024 * 1024 + 1000);
        assert_eq!(r.biggest.as_ref().unwrap().peer, "b");
        // 1000 baytlık "hızlı" aktarım küçük olduğu için sayılmaz.
        assert_eq!(r.fastest.as_ref().unwrap().peer, "b");
        assert_eq!(r.people[0].fp, "a");
        assert_eq!(r.people[0].messages, 1);
        assert_eq!(r.people_count, 2);
        assert_eq!(r.top_group.as_ref().unwrap().name, "Ekip");
        assert_eq!(r.messages_sent, 2);
        assert_eq!(r.messages_recv, 1);
        assert_eq!(r.emojis[0], ("👍".to_string(), 2));
        assert_eq!(r.emojis[1], ("😂".to_string(), 2));
        // UTC+3: 09:00 UTC → 12:00 yerel.
        assert_eq!(r.hours[12], 1);
        assert_eq!(r.weekdays[0], 4); // pazartesi: 2 aktarım + 2 mesaj
        assert_eq!(r.weekdays[1], 1);
        assert_eq!(r.active_days, 2);
        assert_eq!(r.streak, 2);
    }

    #[test]
    fn weekday_and_streak() {
        assert_eq!(weekday(0), 3); // 1970-01-01 perşembe
        assert_eq!(weekday(20_794), 0); // 2026-12-07 pazartesi
        let days: HashSet<i64> = [1, 2, 3, 7, 8].into_iter().collect();
        assert_eq!(longest_streak(&days), 3);
        assert!(is_emoji('😂') && is_emoji('❤') && !is_emoji('a') && !is_emoji('\u{1F3FB}'));
    }
}
