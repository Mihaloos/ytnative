//! Small persisted maps the player consults (`player_memory.json`):
//! - per-channel playback speed and subtitle language ("remember for this channel"),
//! - per-video resume position for videos that are not in the account's watch history
//!   (signed out, history paused, or not yet synced),
//! - daily watch-time totals,
//! - the cards of the videos with a stored position ("Continue watching" on Home).
//!
//! The positions and the cards are each account's own (and the guest's, #88); the rest is shared.
//!
//! Each map is size-limited and evicts the least recently used entries.

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const FILE_NAME: &str = "player_memory.json";
pub const MAX_CHANNEL_SPEEDS: usize = 300;
pub const MAX_CHANNEL_SUBTITLES: usize = 300;
pub const MAX_VIDEO_SPEEDS: usize = 500;
pub const MAX_POSITIONS: usize = 500;
pub const MAX_WATCH_DAYS: usize = 90;
/// Cards kept for "Continue watching" (title, channel, thumbnail of a partly watched video).
pub const MAX_VIDEOS: usize = 300;
/// Cards kept for an account while another is in use (a guest's all stay: they are its History).
const MAX_AWAY_VIDEOS: usize = 60;
/// Videos taken out of "Continue watching" kept out.
const MAX_CONTINUE_HIDDEN: usize = 300;
/// Positions this close to the start are not worth resuming.
pub const MIN_RESUME_SECS: u64 = 10;
/// Positions this close to the end count as finished (stored as 0: start over).
pub const END_MARGIN_SECS: u64 = 30;

/// A string-keyed map with a capacity, ordered least- to most-recently used (serialized as a
/// plain list, so the file stays readable).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct LruMap<V> {
    entries: Vec<(String, V)>,
}

impl<V> Default for LruMap<V> {
    fn default() -> Self {
        LruMap { entries: Vec::new() }
    }
}

impl<V> LruMap<V> {
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Looks up without touching the recency order.
    pub fn peek(&self, key: &str) -> Option<&V> {
        self.entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// Looks up and marks the entry as most recently used.
    pub fn get(&mut self, key: &str) -> Option<&V> {
        let i = self.entries.iter().position(|(k, _)| k == key)?;
        let e = self.entries.remove(i);
        self.entries.push(e);
        self.entries.last().map(|(_, v)| v)
    }

    /// Inserts/replaces as most recently used, evicting the oldest beyond `cap`.
    pub fn insert(&mut self, key: &str, v: V, cap: usize) {
        self.entries.retain(|(k, _)| k != key);
        self.entries.push((key.to_string(), v));
        if self.entries.len() > cap {
            let extra = self.entries.len() - cap;
            self.entries.drain(..extra);
        }
    }

    pub fn remove(&mut self, key: &str) -> Option<V> {
        let i = self.entries.iter().position(|(k, _)| k == key)?;
        Some(self.entries.remove(i).1)
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Keys, most recently used first.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().rev().map(|(k, _)| k.as_str())
    }

    fn trim(&mut self, cap: usize) {
        if self.entries.len() > cap {
            let extra = self.entries.len() - cap;
            self.entries.drain(..extra);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Position {
    pub secs: u64,
    /// 0 when unknown.
    pub duration: u64,
    /// Unix seconds of the last update.
    pub at: u64,
    /// Watched to the end (`secs` is then 0: start over). Absent in older files, where a 0 can
    /// also mean "barely started".
    #[serde(default)]
    pub done: bool,
}

impl Position {
    /// How much of the video was watched here, 1..=100 (100: to the end); `None` when unknown
    /// (no length, or a position too near the start to count).
    pub fn percent(&self) -> Option<u8> {
        if self.done {
            return Some(100);
        }
        if self.duration == 0 || self.secs == 0 {
            return None;
        }
        Some((self.secs * 100 / self.duration).clamp(1, 99) as u8)
    }

    /// Partly watched: worth continuing.
    pub fn unfinished(&self) -> bool {
        !self.done && self.secs > 0 && self.duration > 0
    }
}

/// What one viewer watched, while another one is in use.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Away {
    #[serde(default)]
    positions: LruMap<Position>,
    #[serde(default, deserialize_with = "lenient_cards")]
    videos: LruMap<crate::model::Item>,
    #[serde(default)]
    continue_hidden: LruMap<u64>,
}

/// Who watches ([`set_viewer`]), and whether nobody else does on this TV.
static VIEWER: Mutex<Option<(String, bool)>> = Mutex::new(None);

/// The viewer id of the second Home, for the little one (this TV has no accounts; the first
/// Home's viewer is the empty id).
pub const LITTLE: &str = "little-one";

/// The little one's Home is in use.
pub fn little() -> bool {
    VIEWER.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|(id, _)| id == LITTLE)
}

/// The account in use from now on (`id` empty: none, or a guest): [`PlayerMemory::load`] gives its
/// positions and cards. `alone`: no other account is on this TV. Saves when the file was another
/// viewer's.
pub fn set_viewer(id: &str, alone: bool) {
    *VIEWER.lock().unwrap_or_else(|e| e.into_inner()) = Some((id.to_string(), alone));
    let mut m = PlayerMemory::load_from(&crate::paths::data_file(FILE_NAME));
    if m.switch(id, alone) {
        let _ = m.save();
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PlayerMemory {
    #[serde(default)]
    pub channel_speed: LruMap<f32>,
    #[serde(default)]
    pub channel_subtitle: LruMap<String>,
    /// Per-video playback speed ("remember speed per video").
    #[serde(default)]
    pub video_speed: LruMap<f32>,
    #[serde(default)]
    pub positions: LruMap<Position>,
    /// "YYYY-MM-DD" -> seconds watched that day (UTC).
    #[serde(default)]
    pub watch_time: LruMap<u64>,
    /// Cards of videos played here (video id -> its card, without the card menu), so a
    /// "Continue watching" row can show them without asking YouTube.
    /// A card that no longer reads (the card format changed) is dropped alone, not the whole file.
    #[serde(default, deserialize_with = "lenient_cards")]
    pub videos: LruMap<crate::model::Item>,
    /// Videos taken out of "Continue watching" (video id -> when), until played again.
    #[serde(default)]
    pub continue_hidden: LruMap<u64>,
    /// Whose `positions`, `videos` and `continue_hidden` are (an account's id, empty: none or a
    /// guest). `None`: a file from before each account had its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    viewer: Option<String>,
    /// The other viewers' ones.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    away: BTreeMap<String, Away>,
    #[serde(skip)]
    path: Option<PathBuf>,
}

/// The kept cards, leaving out any that no longer read (see [`PlayerMemory::videos`]).
fn lenient_cards<'de, D: serde::Deserializer<'de>>(d: D) -> Result<LruMap<crate::model::Item>, D::Error> {
    let raw: Vec<(String, serde_json::Value)> = match serde::Deserialize::deserialize(d) {
        Ok(v) => v,
        Err(_) => return Ok(LruMap::default()),
    };
    let entries = raw.into_iter().filter_map(|(id, v)| serde_json::from_value(v).ok().map(|it| (id, it))).collect();
    Ok(LruMap { entries })
}

impl PlayerMemory {
    /// The file, with the positions and cards of the account in use ([`set_viewer`]).
    pub fn load() -> Self {
        let mut m = Self::load_from(&crate::paths::data_file(FILE_NAME));
        let viewer = VIEWER.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some((id, alone)) = viewer {
            m.switch(&id, alone);
        }
        m
    }

    /// Puts the current viewer's record away and brings `id`'s out. False: it was `id`'s already.
    fn switch(&mut self, id: &str, alone: bool) -> bool {
        if self.viewer.as_deref() == Some(id) {
            return false;
        }
        match self.viewer.replace(id.to_string()) {
            // An older file: everybody's in one. With several accounts nobody knows whose a card
            // is, so none is kept (YouTube's history still fills each account's "Continue
            // watching"); the positions stay with the account in use, to resume from.
            None => {
                if !alone {
                    self.videos.clear();
                }
            }
            Some(old) => {
                let mut was = Away {
                    positions: std::mem::take(&mut self.positions),
                    videos: std::mem::take(&mut self.videos),
                    continue_hidden: std::mem::take(&mut self.continue_hidden),
                };
                if !old.is_empty() {
                    was.videos.trim(MAX_AWAY_VIDEOS);
                }
                self.away.insert(old, was);
                let now = self.away.remove(id).unwrap_or_default();
                (self.positions, self.videos, self.continue_hidden) = (now.positions, now.videos, now.continue_hidden);
            }
        }
        true
    }

    pub fn load_from(path: &Path) -> Self {
        let mut m: PlayerMemory = crate::fsutil::load_json_or_default(path);
        m.channel_speed.trim(MAX_CHANNEL_SPEEDS);
        m.channel_subtitle.trim(MAX_CHANNEL_SUBTITLES);
        m.video_speed.trim(MAX_VIDEO_SPEEDS);
        m.positions.trim(MAX_POSITIONS);
        m.watch_time.trim(MAX_WATCH_DAYS);
        m.videos.trim(MAX_VIDEOS);
        m.continue_hidden.trim(MAX_CONTINUE_HIDDEN);
        m.path = Some(path.to_path_buf());
        m
    }

    pub fn save(&self) -> Result<()> {
        let path = self.path.clone().unwrap_or_else(|| crate::paths::data_file(FILE_NAME));
        crate::fsutil::save_json(&path, self)
    }

    /// Remembered speed for a channel.
    pub fn channel_speed(&mut self, channel_id: &str) -> Option<f32> {
        self.channel_speed.get(channel_id).copied()
    }

    /// Remembers `speed` for a channel; `None` (or a non-positive/NaN speed) forgets it.
    pub fn set_channel_speed(&mut self, channel_id: &str, speed: Option<f32>) {
        match speed.filter(|s| s.is_finite() && *s > 0.0) {
            Some(s) => self.channel_speed.insert(channel_id, s, MAX_CHANNEL_SPEEDS),
            None => {
                self.channel_speed.remove(channel_id);
            }
        }
    }

    /// Remembered speed for a video.
    pub fn video_speed(&mut self, video_id: &str) -> Option<f32> {
        self.video_speed.get(video_id).copied()
    }

    /// Remembers `speed` for a video; `None` (or a non-positive/NaN speed) forgets it.
    pub fn set_video_speed(&mut self, video_id: &str, speed: Option<f32>) {
        match speed.filter(|s| s.is_finite() && *s > 0.0) {
            Some(s) => self.video_speed.insert(video_id, s, MAX_VIDEO_SPEEDS),
            None => {
                self.video_speed.remove(video_id);
            }
        }
    }

    /// Remembered subtitle language code ("en", "de", "" = subtitles off).
    pub fn channel_subtitle(&mut self, channel_id: &str) -> Option<String> {
        self.channel_subtitle.get(channel_id).cloned()
    }

    pub fn set_channel_subtitle(&mut self, channel_id: &str, lang: Option<&str>) {
        match lang {
            Some(l) => self.channel_subtitle.insert(channel_id, l.to_string(), MAX_CHANNEL_SUBTITLES),
            None => {
                self.channel_subtitle.remove(channel_id);
            }
        }
    }

    /// Where to resume `video_id`, if a useful position is stored.
    pub fn position(&mut self, video_id: &str) -> Option<u64> {
        self.positions.get(video_id).map(|p| p.secs)
    }

    /// Stores the playback position. A position near the start or the end (finished) is stored
    /// as 0, so the video starts over next time; keeping the entry (rather than removing it) means
    /// this app's own record still wins over YouTube's coarse watched-percentage.
    pub fn set_position(&mut self, video_id: &str, secs: u64, duration: u64) {
        let finished = duration > 0 && secs + END_MARGIN_SECS.min(duration / 10).max(1) >= duration;
        let secs = if secs < MIN_RESUME_SECS || finished { 0 } else { secs };
        let at = crate::fsutil::now_secs();
        self.positions.insert(video_id, Position { secs, duration, at, done: finished }, MAX_POSITIONS);
        // Played again: back in "Continue watching" when left part way.
        self.continue_hidden.remove(video_id);
    }

    /// Takes the video out of "Continue watching" (its position stays for resuming).
    pub fn hide_from_continue(&mut self, video_id: &str) {
        self.continue_hidden.insert(video_id, crate::fsutil::now_secs(), MAX_CONTINUE_HIDDEN);
    }

    pub fn continue_hidden(&self, video_id: &str) -> bool {
        self.continue_hidden.peek(video_id).is_some()
    }

    pub fn forget_position(&mut self, video_id: &str) {
        self.positions.remove(video_id);
        self.videos.remove(video_id);
    }

    /// Keeps `item` (a video's card) for "Continue watching"; its menu and progress are dropped.
    pub fn remember_video(&mut self, item: &crate::model::Item) {
        if item.id.is_empty() {
            return;
        }
        let it = crate::model::Item { menu: Vec::new(), progress: None, resume_secs: None, ..item.clone() };
        self.videos.insert(&item.id, it, MAX_VIDEOS);
    }

    /// The partly watched videos with a kept card, most recently watched first (at most
    /// `limit`), each with its progress bar from the stored position.
    pub fn continue_watching(&self, limit: usize) -> Vec<crate::model::Item> {
        self.positions
            .keys()
            .filter_map(|id| {
                let p = self.positions.peek(id)?;
                let it = self.videos.peek(id)?;
                (p.unfinished() && !self.continue_hidden(id)).then(|| crate::model::Item { progress: p.percent(), ..it.clone() })
            })
            .take(limit)
            .collect()
    }

    /// The videos played here with a kept card, most recently played first, each with how far
    /// it was watched: the History page of a viewer without an account (#69).
    pub fn history(&self) -> Vec<crate::model::Item> {
        self.positions
            .keys()
            .filter_map(|id| {
                let p = self.positions.peek(id)?;
                let it = self.videos.peek(id)?;
                Some(crate::model::Item { progress: p.percent(), ..it.clone() })
            })
            .collect()
    }

    /// Adds `secs` of playback to today's (UTC) total.
    pub fn add_watch_time(&mut self, secs: u64) {
        self.add_watch_time_at(secs, crate::fsutil::now_secs());
    }

    pub fn add_watch_time_at(&mut self, secs: u64, now: u64) {
        let day = day_key(now);
        let total = self.watch_time.peek(&day).copied().unwrap_or(0) + secs;
        self.watch_time.insert(&day, total, MAX_WATCH_DAYS);
    }

    /// Seconds watched on the UTC day containing `now`.
    pub fn watch_time_on(&self, now: u64) -> u64 {
        self.watch_time.peek(&day_key(now)).copied().unwrap_or(0)
    }

    /// Seconds watched over the last `days` days (today included).
    pub fn watch_time_last_days(&self, days: u64, now: u64) -> u64 {
        (0..days).map(|d| self.watch_time_on(now.saturating_sub(d * 86_400))).sum()
    }
}

fn day_key(t: u64) -> String {
    let (y, m, d) = crate::fsutil::civil_from_days((t / 86_400) as i64);
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lru_eviction() {
        let mut m = LruMap::default();
        m.insert("a", 1, 2);
        m.insert("b", 2, 2);
        assert_eq!(m.get("a"), Some(&1)); // a becomes newest
        m.insert("c", 3, 2); // evicts b
        assert_eq!(m.peek("b"), None);
        assert_eq!(m.keys().collect::<Vec<_>>(), ["c", "a"]);
        m.insert("a", 9, 2);
        assert_eq!(m.len(), 2);
        assert_eq!(m.remove("a"), Some(9));
    }

    #[test]
    fn speeds_subs_positions() {
        let mut m = PlayerMemory::default();
        m.set_channel_speed("UC1", Some(1.5));
        assert_eq!(m.channel_speed("UC1"), Some(1.5));
        m.set_channel_speed("UC1", Some(f32::NAN));
        assert_eq!(m.channel_speed("UC1"), None);
        m.set_channel_subtitle("UC1", Some("de"));
        assert_eq!(m.channel_subtitle("UC1").as_deref(), Some("de"));
        m.set_channel_subtitle("UC1", None);
        assert_eq!(m.channel_subtitle("UC1"), None);

        m.set_position("v1", 120, 600);
        assert_eq!(m.position("v1"), Some(120));
        m.set_position("v1", 5, 600); // too early -> start over
        assert_eq!(m.position("v1"), Some(0));
        m.set_position("v1", 300, 600);
        m.set_position("v1", 590, 600); // finished -> start over
        assert_eq!(m.position("v1"), Some(0));
        m.set_position("live", 4000, 0); // unknown duration is kept
        assert_eq!(m.position("live"), Some(4000));
        for i in 0..(MAX_POSITIONS + 10) {
            m.set_position(&format!("x{i}"), 100, 1000);
        }
        assert_eq!(m.positions.len(), MAX_POSITIONS);
        assert_eq!(m.position("live"), None);
    }

    #[test]
    fn a_card_that_no_longer_reads_is_dropped_alone() {
        let j = r#"{"positions":[["v",{"secs":100,"duration":600,"at":1}]],"videos":[["v",{"kind":"Video","id":"v","title":"T","lines":[],"channel":null,"thumbnail":null,"badge":null,"progress":null,"endpoint":null}],["w",{"kind":"NoSuchKind","id":"w"}]]}"#;
        let m: PlayerMemory = serde_json::from_str(j).unwrap();
        assert_eq!(m.positions.peek("v").unwrap().secs, 100);
        assert!(m.videos.peek("v").is_some() && m.videos.peek("w").is_none());
        let m: PlayerMemory = serde_json::from_str(r#"{"videos":"garbage"}"#).unwrap();
        assert!(m.videos.peek("v").is_none());
    }

    #[test]
    fn percent_and_done() {
        let mut m = PlayerMemory::default();
        m.set_position("a", 300, 600);
        assert_eq!(m.positions.peek("a").unwrap().percent(), Some(50));
        m.set_position("a", 590, 600);
        let p = *m.positions.peek("a").unwrap();
        assert!(p.done && p.secs == 0 && !p.unfinished());
        assert_eq!(p.percent(), Some(100));
        m.set_position("b", 5, 600); // barely started: no bar
        assert_eq!(m.positions.peek("b").unwrap().percent(), None);
        // An older file without `done`.
        let old: Position = serde_json::from_str(r#"{"secs":0,"duration":600,"at":1}"#).unwrap();
        assert_eq!(old.percent(), None);
    }

    #[test]
    fn continue_watching_order_and_filter() {
        use crate::model::Item;
        let mut m = PlayerMemory::default();
        let card = |id: &str| Item { id: id.into(), title: format!("T {id}"), progress: Some(7), ..Default::default() };
        for id in ["a", "b", "c", "d"] {
            m.remember_video(&card(id));
        }
        m.set_position("a", 100, 1000);
        m.set_position("b", 990, 1000); // finished
        m.set_position("c", 500, 1000);
        m.set_position("nocard", 500, 1000);
        m.set_position("d", 2, 1000); // barely started
        let cw = m.continue_watching(10);
        let ids: Vec<&str> = cw.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["c", "a"], "most recent first, unfinished with a card only");
        assert_eq!(cw[0].progress, Some(50));
        assert_eq!(m.continue_watching(1).len(), 1);
        // Taken out of the row (its position kept) until played again.
        m.hide_from_continue("c");
        assert_eq!(m.continue_watching(10).iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["a"]);
        assert_eq!(m.position("c"), Some(500));
        m.set_position("c", 600, 1000);
        assert_eq!(m.continue_watching(10)[0].id, "c");
        m.forget_position("c");
        assert!(m.videos.peek("c").is_none());
        assert_eq!(m.continue_watching(10).len(), 1);
    }

    #[test]
    fn each_account_has_its_own_continue_watching() {
        let card = |id: &str| crate::model::Item { id: id.into(), title: id.into(), ..Default::default() };
        let play = |m: &mut PlayerMemory, id: &str| {
            m.set_position(id, 100, 1000);
            m.remember_video(&card(id));
        };
        let row = |m: &PlayerMemory| m.continue_watching(10).iter().map(|i| i.id.clone()).collect::<Vec<_>>();
        let again = |m: &PlayerMemory| serde_json::from_str::<PlayerMemory>(&serde_json::to_string(m).unwrap()).unwrap();
        let mut m = PlayerMemory::default();
        m.set_channel_speed("UC1", Some(1.5));
        play(&mut m, "old");
        // An older file on a TV with one account: it is that account's.
        let mut one = m.clone();
        assert!(one.switch("anna", true));
        assert_eq!(row(&one), ["old"]);
        // With several, nobody knows whose: not in anyone's row, still resumed.
        assert!(m.switch("anna", false));
        assert!(row(&m).is_empty());
        assert_eq!(m.position("old"), Some(100));
        play(&mut m, "a");
        let mut m = again(&m);
        assert!(!m.switch("anna", false));
        assert!(m.switch("ben", false));
        assert!(row(&m).is_empty() && m.position("a").is_none());
        play(&mut m, "b");
        let mut m = again(&m);
        assert!(m.switch("", false), "a guest");
        assert!(row(&m).is_empty() && m.history().is_empty());
        assert!(m.switch("anna", false));
        assert_eq!(row(&m), ["a"]);
        assert!(m.switch("ben", false));
        assert_eq!(row(&m), ["b"]);
        assert_eq!(m.channel_speed("UC1"), Some(1.5), "the rest is shared");
    }

    #[test]
    fn watch_time() {
        let mut m = PlayerMemory::default();
        let day = 1_700_000_000;
        m.add_watch_time_at(60, day);
        m.add_watch_time_at(30, day + 10);
        m.add_watch_time_at(100, day - 86_400);
        assert_eq!(m.watch_time_on(day), 90);
        assert_eq!(m.watch_time_last_days(2, day), 190);
        assert_eq!(m.watch_time_last_days(1, day), 90);
    }

    #[test]
    fn persist() {
        let d = crate::fsutil::temp_dir("memory");
        let p = d.join(FILE_NAME);
        let mut m = PlayerMemory::load_from(&p);
        m.set_channel_speed("UC1", Some(2.0));
        m.set_position("v", 50, 100);
        m.save().unwrap();
        let mut m2 = PlayerMemory::load_from(&p);
        assert_eq!(m2.channel_speed("UC1"), Some(2.0));
        assert_eq!(m2.position("v"), Some(50));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn history_lists_played_videos_newest_first() {
        let mut m = PlayerMemory::default();
        let card = |id: &str| crate::model::Item { id: id.into(), title: id.into(), ..Default::default() };
        m.set_position("a", 100, 600);
        m.remember_video(&card("a"));
        m.set_position("b", 590, 600);
        m.remember_video(&card("b"));
        m.set_position("c", 50, 600); // no card: left out
        m.hide_from_continue("a"); // still in the history
        let h = m.history();
        assert_eq!(h.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["b", "a"]);
        assert_eq!(h[0].progress, Some(100));
        assert_eq!(h[1].progress, Some(16));
    }
}
