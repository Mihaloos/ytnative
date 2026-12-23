//! "Hide AI channels": the channels on AiSList (`yt_core::ext::aislist`) are kept out of what
//! YouTube recommends: Home and the topic sections, search results, the player's suggestions and
//! its autoplay pick. Subscriptions, History, playlists and a channel's own page show everything:
//! what the viewer chose is theirs to see.
//!
//! The list is downloaded in the background once a day and kept in the data folder. A card that
//! names no channel id (Home's) is looked up by its video (`AppRig::ai_lookup`).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use yt_core::ext::aislist::AiList;
use yt_core::model::{Item, ItemKind};

use crate::settings::ReportedChannel;

const FILE: &str = "aislist.bin";
/// When the list was last downloaded (seconds since 1970).
const STAMP: &str = "aislist-checked";
/// The videos hidden so far ([`Hidden`]).
const HIDDEN_FILE: &str = "aislist-hidden.bin";
/// They are written this long after the last write at the soonest.
const SAVE_EVERY_MS: u32 = 5_000;
const EVERY_SECS: u64 = 24 * 3600;
/// The stamp is looked at this often while the app runs.
const LOOK_EVERY_MS: u32 = 60 * 60_000;
/// After the first look at a start: the first screen loads before a newer list does.
const FIRST_DOWNLOAD_MS: u32 = 20_000;
/// After a download that failed; twice as long after each further one, up to 32 times this (over
/// five hours), so that a GitHub that limits us is left alone.
const RETRY_MS: u32 = 10 * 60_000;

fn retry_ms(failures: u32) -> u32 {
    RETRY_MS << failures.saturating_sub(1).min(5)
}

/// Whose the looked-up videos are ([`Owners`]).
const OWNERS_FILE: &str = "aislist-videos.bin";
/// Videos remembered at most (16 bytes each in the file); then the older half goes.
const OWNERS_MAX: usize = 20_000;

/// YouTube refusing look-ups (too many): none is made for this long.
const REFUSED_PAUSE: std::time::Duration = std::time::Duration::from_secs(30 * 60);
/// When YouTube last did that.
static REFUSED: Mutex<Option<std::time::Instant>> = Mutex::new(None);

fn paused(refused: Option<std::time::Instant>, now: std::time::Instant) -> bool {
    refused.is_some_and(|t| now.duration_since(t) < REFUSED_PAUSE)
}

/// "Too many requests" (a video's own refusal, or a lost connection, is no reason to stop).
fn too_many(error: &str) -> bool {
    error.contains("HTTP 429")
}

static LIST: RwLock<Option<Arc<AiList>>> = RwLock::new(None);
/// The channels reported from here and not on the list yet (none while the setting is off).
static OWN: RwLock<Option<Arc<AiList>>> = RwLock::new(None);
/// Reports made since [`take_reports`] was last asked.
static REPORTS: Mutex<Vec<ReportedChannel>> = Mutex::new(Vec::new());
/// Videos whose cards name no channel id: whose they are.
static OWNERS: std::sync::LazyLock<Mutex<Owners>> =
    std::sync::LazyLock::new(|| Mutex::new(Owners::from_bytes(&std::fs::read(yt_core::paths::data_file(OWNERS_FILE)).unwrap_or_default())));
/// Moves when the list changed: the cards on screen are checked again.
static REV: AtomicU32 = AtomicU32::new(0);
static BUSY: AtomicBool = AtomicBool::new(false);
static LOADED: AtomicBool = AtomicBool::new(false);
static FAILED: AtomicBool = AtomicBool::new(false);
/// Downloads failed in a row.
static FAILURES: AtomicU32 = AtomicU32::new(0);
/// Frame clock (ms) of the last write of the hidden videos.
static SAVED_AT: AtomicU32 = AtomicU32::new(0);
/// Frame clock (ms) of the next look at the stamp.
static NEXT_AT: AtomicU32 = AtomicU32::new(0);

fn list() -> Option<Arc<AiList>> {
    LIST.read().unwrap().clone()
}

pub fn rev() -> u32 {
    REV.load(Ordering::Acquire)
}

/// How many channels the list in use has (None: not there yet).
pub fn channels() -> Option<usize> {
    list().map(|l| l.channels())
}

/// The list, and this TV's own reports.
struct Lists(Option<Arc<AiList>>, Option<Arc<AiList>>);

impl Lists {
    fn contains(&self, channel: &str) -> bool {
        self.0.iter().chain(&self.1).any(|l| l.contains(channel))
    }

    fn has(&self, key: u64) -> bool {
        self.0.iter().chain(&self.1).any(|l| l.has(key))
    }
}

/// None: nothing to hide by.
fn lists() -> Option<Lists> {
    let l = Lists(list(), OWN.read().unwrap().clone());
    (l.0.is_some() || l.1.is_some()).then_some(l)
}

fn keys(c: &ReportedChannel) -> impl Iterator<Item = &str> {
    [c.id.as_str(), c.url.rsplit('/').next().unwrap_or_default()].into_iter().filter(|k| !k.is_empty())
}

/// The channels reported from here, as the settings have them.
pub fn set_reported(channels: &[ReportedChannel]) {
    let text: String = channels.iter().flat_map(keys).flat_map(|k| [k, "\n"]).collect();
    *OWN.write().unwrap() = (!text.is_empty()).then(|| Arc::new(AiList::parse(&[&text])));
    changed();
}

/// Channels reported on the report screen, to be put into the settings.
pub fn take_reports() -> Vec<ReportedChannel> {
    std::mem::take(&mut *REPORTS.lock().unwrap())
}

/// The downloaded list has the channel (a report of it is done).
pub fn official(c: &ReportedChannel) -> bool {
    list().is_some_and(|l| keys(c).any(|k| l.contains(k)))
}

/// The card's channel was reported from here.
pub fn reported(it: &Item) -> bool {
    let Some(own) = OWN.read().unwrap().clone() else { return false };
    it.channel_id.as_deref().is_some_and(|c| own.contains(c))
}

/// YouTube's autoplay pick is a video of a channel reported since the page loaded.
pub fn pick_reported(w: &yt_core::watch::WatchInfo) -> bool {
    let Some(pick) = w.autoplay_next.as_ref().filter(|p| !in_playlist(p)) else { return false };
    reported(pick) || w.suggestions.iter().flat_map(|s| s.items.iter()).any(|it| it.id == pick.id && reported(it))
}

fn in_playlist(it: &Item) -> bool {
    matches!(&it.endpoint, Some(yt_core::model::Endpoint::Watch { playlist_id: Some(p), .. }) if !p.is_empty())
}

fn set_list(l: AiList) {
    *LIST.write().unwrap() = Some(Arc::new(l));
    changed();
}

fn changed() {
    REV.fetch_add(1, Ordering::AcqRel);
    plx_machine::present::wake_from_worker();
}

/// What is known of a card's channel: on the list or not; None when only a look-up can tell.
fn known(it: &Item) -> Option<bool> {
    if !matches!(it.kind, ItemKind::Video | ItemKind::Short | ItemKind::Live | ItemKind::Upcoming) {
        return Some(false);
    }
    let Some(list) = lists() else { return Some(false) };
    match &it.channel_id {
        Some(c) => Some(list.contains(c)),
        None => OWNERS.lock().unwrap().get(&it.id).map(|c| list.has(c)),
    }
}

/// The channel of each looked-up video, both as hashes. The channel, not whether it is listed: it
/// stays right when the list changes. In the file: video and channel, eight bytes each, the
/// oldest first.
#[derive(Default)]
struct Owners {
    by_video: HashMap<u64, u64>,
    /// The videos, the oldest first.
    order: Vec<u64>,
    /// How many at the end of `order` are not in the file yet.
    fresh: usize,
    /// The file is to be written anew (older ones went, or it was cut short).
    rewrite: bool,
}

impl Owners {
    /// The channel of a video that names none (private, not embeddable): for this run only.
    const NOBODY: u64 = 0;

    fn from_bytes(b: &[u8]) -> Owners {
        let (pairs, rest) = b.as_chunks::<16>();
        let mut o = Owners::default();
        for p in pairs {
            let n = u128::from_le_bytes(*p);
            o.add(n as u64, (n >> 64) as u64);
        }
        (o.fresh, o.rewrite) = (0, !rest.is_empty());
        o
    }

    fn get(&self, video_id: &str) -> Option<u64> {
        self.by_video.get(&yt_core::ext::aislist::hash(video_id)).copied()
    }

    fn add(&mut self, video: u64, channel: u64) {
        if self.by_video.insert(video, channel).is_some() {
            return;
        }
        self.order.push(video);
        self.fresh += 1;
        if self.order.len() > OWNERS_MAX {
            for old in self.order.drain(..OWNERS_MAX / 2) {
                self.by_video.remove(&old);
            }
            self.rewrite = true;
        }
    }

    fn unsaved(&self) -> bool {
        self.fresh > 0 || self.rewrite
    }

    /// What goes into the file, and whether it takes the place of what is there.
    fn take_unsaved(&mut self) -> (Vec<u8>, bool) {
        let from = if self.rewrite { 0 } else { self.order.len().saturating_sub(self.fresh) };
        let bytes = self.order[from..]
            .iter()
            .filter_map(|v| self.by_video.get(v).filter(|c| **c != Self::NOBODY).map(|c| (u128::from(*c) << 64 | u128::from(*v)).to_le_bytes()))
            .flatten()
            .collect();
        self.fresh = 0;
        (bytes, std::mem::take(&mut self.rewrite))
    }
}

/// The videos hidden so far, each counted once however often YouTube offers it: hashes of their
/// ids, eight bytes each in the file.
struct Hidden {
    seen: std::collections::HashSet<u64>,
    /// Not in the file yet.
    fresh: Vec<u64>,
}

impl Hidden {
    fn from_bytes(b: &[u8]) -> Hidden {
        Hidden { seen: b.as_chunks::<8>().0.iter().map(|k| u64::from_le_bytes(*k)).collect(), fresh: Vec::new() }
    }

    fn add(&mut self, video_id: &str) {
        let k = yt_core::ext::aislist::hash(video_id);
        if self.seen.insert(k) {
            self.fresh.push(k);
        }
    }

    fn take_fresh(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.fresh).into_iter().flat_map(u64::to_le_bytes).collect()
    }
}

static HIDDEN: std::sync::LazyLock<Mutex<Hidden>> =
    std::sync::LazyLock::new(|| Mutex::new(Hidden::from_bytes(&std::fs::read(yt_core::paths::data_file(HIDDEN_FILE)).unwrap_or_default())));

/// How many videos were hidden since the app counts them.
pub fn hidden_count() -> u64 {
    HIDDEN.lock().unwrap().seen.len() as u64
}

/// [`listed`], for a video that is left out for it: it counts.
pub fn hide(it: &Item) -> bool {
    let on = listed(it);
    if on {
        HIDDEN.lock().unwrap().add(&it.id);
    }
    on
}

/// Worker: the videos hidden and looked up since the last time go into their files.
fn save() {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap();
    let fresh = HIDDEN.lock().unwrap().take_fresh();
    let (owners, anew) = OWNERS.lock().unwrap().take_unsaved();
    for r in [add_to_file(HIDDEN_FILE, &fresh, false), add_to_file(OWNERS_FILE, &owners, anew)] {
        if let Err(e) = r {
            crate::log(&format!("aislist: videos not kept: {e}"));
        }
    }
}

fn add_to_file(name: &str, bytes: &[u8], anew: bool) -> std::io::Result<()> {
    use std::io::Write;
    let path = yt_core::paths::data_file(name);
    if anew {
        return std::fs::write(path, bytes);
    }
    if bytes.is_empty() {
        return Ok(());
    }
    std::fs::OpenOptions::new().create(true).append(true).open(path)?.write_all(bytes)
}

/// The card's channel is known to be on the list.
pub fn listed(it: &Item) -> bool {
    known(it) == Some(true)
}

pub fn needs_lookup(it: &Item) -> bool {
    !it.id.is_empty() && known(it).is_none()
}

/// Worker: asks YouTube whose video this is; true when that channel is on the list. A failed
/// look-up keeps the video (and is asked again with the next page that has it).
pub fn look_up(video_id: &str) -> bool {
    let Some(list) = lists() else { return false };
    if paused(*REFUSED.lock().unwrap(), std::time::Instant::now()) {
        return false;
    }
    let answer = crate::player::ext().channel_url(video_id);
    if answer.as_ref().is_err_and(|e| too_many(&format!("{e:#}"))) {
        *REFUSED.lock().unwrap() = Some(std::time::Instant::now());
        crate::log("aislist: YouTube refuses the look-ups, paused");
    }
    let Ok(url) = answer else { return false };
    let channel = url.and_then(|u| yt_core::ext::aislist::channel_key(&u)).unwrap_or(Owners::NOBODY);
    OWNERS.lock().unwrap().add(yt_core::ext::aislist::hash(video_id), channel);
    list.has(channel)
}

/// Worker: the address of AiSList's form for this video's channel (`own`: the channel id its card
/// named), or what to tell instead. The channel is hidden here from then on ([`take_reports`]): the TV
/// cannot know when the form is sent.
pub fn report(video_id: &str, own: Option<&str>) -> Result<(String, ReportedChannel), &'static str> {
    // The @handle where there is one: AiSList takes a channel by it.
    let ext = crate::player::ext();
    let (name, url) = ext.channel(video_id).ok().flatten().map_or((String::new(), None), |(n, u)| (n, Some(u)));
    let Some(channel) = url.as_deref().or(own.filter(|c| !c.is_empty())) else { return Err("The video's channel could not be found.") };
    if list().is_some_and(|l| l.contains(channel) || own.is_some_and(|c| l.contains(c))) {
        return Err("This channel is already on AiSList.");
    }
    let form = yt_core::ext::aislist::report_url(channel, video_id);
    // Both names of the channel: search results and Shorts carry its id, Home's look-ups its handle.
    let id = own.filter(|c| !c.is_empty()).map(str::to_string).or_else(|| ext.channel_id(channel).ok().flatten()).unwrap_or_default();
    let name = if name.is_empty() { channel.rsplit('/').next().unwrap_or_default().to_string() } else { name };
    let c = ReportedChannel { name, url: url.unwrap_or_default(), id };
    REPORTS.lock().unwrap().push(c.clone());
    Ok((form, c))
}

/// Worker: takes the listed channels' videos out of `items`, looking up those without a channel.
pub fn retain_unlisted(items: &mut Vec<Item>) {
    items.retain(|it| !(hide(it) || needs_lookup(it) && look_up(&it.id) && hide(it)));
}

/// Worker: the player's suggestions and autoplay pick without the listed channels. The playing
/// video's own channel stays: the viewer opened it. Returns whether the pick still has to be
/// looked up ([`replace_pick`]).
pub fn clean_watch(w: &mut yt_core::watch::WatchInfo) -> bool {
    let own = w.channel_id.clone();
    let hidden = |it: &Item| (it.channel_id.as_deref() != Some(own.as_str()) || reported(it)) && hide(it);
    let Some(pick) = w.autoplay_next.clone() else {
        w.suggestions.iter_mut().for_each(|s| s.items.retain(|it| !hidden(it)));
        return false;
    };
    // YouTube's pick names no channel; it is usually among the suggestions, which do.
    let twin = w.suggestions.iter().flat_map(|s| s.items.iter()).find(|it| it.id == pick.id && it.channel_id.is_some()).cloned();
    w.suggestions.iter_mut().for_each(|s| s.items.retain(|it| !hidden(it)));
    // The next video of a playlist or a mix is not a recommendation.
    if in_playlist(&pick) {
        return false;
    }
    match twin {
        Some(t) if hidden(&t) => replace_pick(w),
        Some(_) => {}
        None => return needs_lookup(&pick),
    }
    false
}

/// The first suggested video takes the place of an autoplay pick from a listed channel.
pub fn replace_pick(w: &mut yt_core::watch::WatchInfo) {
    let old = w.autoplay_next.take().map(|p| p.id).unwrap_or_default();
    let plain = |it: &&Item| {
        it.kind == ItemKind::Video
            && it.id != old
            && it.id != w.video_id
            && !reported(it)
            && matches!(&it.endpoint, Some(yt_core::model::Endpoint::Watch { playlist_id, .. }) if playlist_id.as_deref().unwrap_or_default().is_empty())
    };
    let next = w.suggestions.iter().flat_map(|s| s.items.iter()).find(plain).cloned();
    w.autoplay_next = next;
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The list is a day old, or the clock went back since (a TV's clock starts wrong).
fn due(now: u64, stamp: u64) -> bool {
    now.abs_diff(stamp) >= EVERY_SECS
}

/// Every frame while the setting is on: reads the kept list at the first one, and downloads the
/// newest once a day.
pub fn tick(now_ms: u32) {
    if now_ms.wrapping_sub(SAVED_AT.load(Ordering::Relaxed)) >= SAVE_EVERY_MS && (!HIDDEN.lock().unwrap().fresh.is_empty() || OWNERS.lock().unwrap().unsaved()) {
        SAVED_AT.store(now_ms, Ordering::Relaxed);
        let _ = plx_base::task::spawn("ai videos", save);
    }
    if BUSY.load(Ordering::Relaxed) {
        return;
    }
    if FAILED.swap(false, Ordering::Relaxed) {
        NEXT_AT.store(now_ms.wrapping_add(retry_ms(FAILURES.load(Ordering::Relaxed))), Ordering::Relaxed);
    }
    let first = !LOADED.load(Ordering::Relaxed);
    if !first && now_ms.wrapping_sub(NEXT_AT.load(Ordering::Relaxed)) >= 0x8000_0000 {
        return;
    }
    BUSY.store(true, Ordering::SeqCst);
    NEXT_AT.store(now_ms.wrapping_add(if first { FIRST_DOWNLOAD_MS } else { LOOK_EVERY_MS }), Ordering::Relaxed);
    let started = plx_base::task::spawn("aislist", move || {
        if first {
            let known = OWNERS.lock().unwrap().order.len();
            crate::log(&format!("aislist: the channels of {known} videos known"));
            if let Some(l) = std::fs::read(yt_core::paths::data_file(FILE)).ok().and_then(|b| AiList::unpack(&b)) {
                crate::log(&format!("aislist: {} channels", l.channels()));
                set_list(l);
            }
            LOADED.store(true, Ordering::SeqCst);
        }
        // The very first list is fetched at once; a newer one waits for the first screen.
        if !first || list().is_none() {
            refresh();
        }
        BUSY.store(false, Ordering::SeqCst);
    });
    if started.is_none() {
        BUSY.store(false, Ordering::SeqCst);
    }
}

fn refresh() {
    let stamp = std::fs::read_to_string(yt_core::paths::data_file(STAMP)).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
    let had = list();
    if had.is_some() && !due(now_secs(), stamp) {
        return;
    }
    match yt_core::ext::aislist::fetch(&crate::player::ext().http, had.as_ref().map_or(0, |l| l.channels())) {
        Ok(l) => {
            FAILURES.store(0, Ordering::SeqCst);
            crate::log(&format!("aislist: downloaded, {} channels", l.channels()));
            if had.as_deref() != Some(&l) {
                if let Err(e) = std::fs::write(yt_core::paths::data_file(FILE), l.pack()) {
                    crate::log(&format!("aislist: not kept: {e}"));
                }
                set_list(l);
            }
            let _ = std::fs::write(yt_core::paths::data_file(STAMP), now_secs().to_string());
        }
        Err(e) => {
            crate::log(&format!("aislist: not downloaded: {e:#}"));
            FAILURES.fetch_add(1, Ordering::SeqCst);
            FAILED.store(true, Ordering::SeqCst);
        }
    }
}

/// Tests share one list: its channels are made up, so that no other test's card is on it.
#[cfg(test)]
pub(crate) const TEST_LISTED: &str = "UCaislist-test-listed-00";
#[cfg(test)]
pub(crate) fn test_list() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| *LIST.write().unwrap() = Some(Arc::new(AiList::parse(&[TEST_LISTED]))));
}

#[cfg(test)]
mod tests {
    use super::*;
    use yt_core::model::{Endpoint, Shelf};
    use yt_core::watch::WatchInfo;

    fn video(id: &str, channel: Option<&str>) -> Item {
        Item {
            kind: ItemKind::Video,
            id: id.into(),
            channel_id: channel.map(str::to_string),
            endpoint: Some(Endpoint::Watch { video_id: id.into(), playlist_id: None, params: None }),
            ..Default::default()
        }
    }

    fn watch(pick: Item, suggestions: Vec<Item>) -> WatchInfo {
        WatchInfo {
            video_id: "now".into(),
            channel_id: "UCaislist-test-playing-0".into(),
            autoplay_next: Some(pick),
            suggestions: vec![Shelf { items: suggestions, ..Default::default() }],
            ..Default::default()
        }
    }

    fn left(w: &WatchInfo) -> Vec<&str> {
        w.suggestions[0].items.iter().map(|i| i.id.as_str()).collect()
    }

    #[test]
    fn a_listed_pick_gives_way_to_the_first_other_suggestion() {
        test_list();
        let ok = Some("UCaislist-test-human-000");
        let mix = Item { kind: ItemKind::Mix, ..video("mix", ok) };
        let mut w = watch(video("slop", None), vec![video("slop", Some(TEST_LISTED)), mix, video("now", ok), video("good", ok)]);
        assert!(!clean_watch(&mut w));
        assert_eq!(left(&w), ["mix", "now", "good"]);
        assert_eq!(w.autoplay_next.unwrap().id, "good");
        // Nothing else to play: no pick rather than the listed one.
        let mut w = watch(video("slop", None), vec![video("slop", Some(TEST_LISTED))]);
        clean_watch(&mut w);
        assert!(w.autoplay_next.is_none());
    }

    #[test]
    fn a_pick_that_is_fine_or_part_of_a_playlist_stays() {
        test_list();
        let ok = Some("UCaislist-test-human-000");
        let mut w = watch(video("good", None), vec![video("good", ok), video("other", ok)]);
        assert!(!clean_watch(&mut w));
        assert_eq!(w.autoplay_next.as_ref().unwrap().id, "good");
        // Not among the suggestions: it has to be looked up.
        let mut w = watch(video("elsewhere", None), vec![video("good", ok)]);
        assert!(clean_watch(&mut w));
        let in_list = Item { endpoint: Some(Endpoint::Watch { video_id: "slop".into(), playlist_id: Some("PL1".into()), params: None }), ..video("slop", None) };
        let mut w = watch(in_list, vec![video("slop", Some(TEST_LISTED)), video("good", ok)]);
        assert!(!clean_watch(&mut w));
        assert_eq!(w.autoplay_next.as_ref().unwrap().id, "slop");
    }

    #[test]
    fn the_playing_channels_other_videos_stay() {
        test_list();
        let mut w = watch(video("next", None), vec![video("next", Some(TEST_LISTED)), video("b", Some(TEST_LISTED))]);
        w.channel_id = TEST_LISTED.into();
        assert!(!clean_watch(&mut w));
        assert_eq!(left(&w), ["next", "b"]);
        assert_eq!(w.autoplay_next.unwrap().id, "next");
    }

    #[test]
    fn a_reported_channel_is_hidden_at_once_by_its_id_and_its_handle() {
        test_list();
        let id = "UCaislist-test-reported0";
        let c = ReportedChannel { name: "R".into(), url: "https://www.youtube.com/@Aislist-Reported".into(), id: id.into() };
        let ok = Some("UCaislist-test-human-000");
        let page = || watch(video("next", None), vec![video("next", Some(id)), video("good", ok)]);
        assert!(!reported(&video("x", Some(id))) && !pick_reported(&page()));
        set_reported(std::slice::from_ref(&c));
        assert!(listed(&video("x", Some(id))) && reported(&video("x", Some(id))));
        assert!(lists().unwrap().contains("https://www.youtube.com/@aislist-reported"), "Home's look-ups give the handle");
        assert!(listed(&video("x", Some(TEST_LISTED))) && !reported(&video("x", Some(TEST_LISTED))));
        // Reported while one of its videos plays: neither the next one nor a suggestion is its.
        assert!(pick_reported(&page()));
        let mut w = page();
        replace_pick(&mut w);
        assert_eq!(w.autoplay_next.as_ref().unwrap().id, "good");
        let mut w = page();
        w.channel_id = id.into();
        clean_watch(&mut w);
        assert_eq!((left(&w), w.autoplay_next.as_ref().unwrap().id.as_str()), (vec!["good"], "good"));
        // The list has it by now: the report is done.
        assert!(!official(&c));
        assert!(official(&ReportedChannel { id: TEST_LISTED.into(), ..c }));
        set_reported(&[]);
        assert!(!listed(&video("x", Some(id))));
    }

    #[test]
    fn a_hidden_video_counts_once_across_runs() {
        let mut h = Hidden::from_bytes(&[]);
        for id in ["a", "b", "a"] {
            h.add(id);
        }
        let file = h.take_fresh();
        assert_eq!((h.seen.len(), file.len()), (2, 16));
        let mut again = Hidden::from_bytes(&file);
        again.add("b");
        assert!(again.take_fresh().is_empty());
        again.add("c");
        assert_eq!((again.seen.len(), again.take_fresh().len()), (3, 8));
    }

    #[test]
    fn a_videos_channel_is_known_after_a_restart() {
        let mut o = Owners::default();
        for (v, c) in [(1, 10), (2, Owners::NOBODY), (3, 30), (1, 10)] {
            o.add(v, c);
        }
        let (mut file, anew) = o.take_unsaved();
        assert_eq!((file.len(), anew, o.unsaved()), (32, false, false), "one without a channel is asked again next time");
        o.add(4, 40);
        file.extend(o.take_unsaved().0);
        let again = Owners::from_bytes(&file);
        assert_eq!((again.order.as_slice(), again.by_video[&3], again.by_video[&4], again.unsaved()), (&[1, 3, 4][..], 30, 40, false));
        // A file cut short (the TV lost power) is written anew.
        let mut cut = Owners::from_bytes(&file[..40]);
        assert_eq!(cut.order, [1, 3]);
        assert_eq!(cut.take_unsaved(), (file[..32].to_vec(), true));
    }

    #[test]
    fn a_full_memory_of_channels_forgets_the_older_half() {
        let mut o = Owners::default();
        let max = OWNERS_MAX as u64;
        (1..=max).for_each(|v| o.add(v, v + 1));
        assert!(!o.take_unsaved().1 && o.by_video.len() == OWNERS_MAX);
        o.add(max + 1, 5);
        assert!(!o.by_video.contains_key(&1) && o.by_video.contains_key(&max) && o.by_video.contains_key(&(max + 1)));
        assert_eq!((o.by_video.len(), o.order.len()), (OWNERS_MAX / 2 + 1, OWNERS_MAX / 2 + 1));
        let (file, anew) = o.take_unsaved();
        assert!(anew);
        assert_eq!(Owners::from_bytes(&file).order, o.order);
    }

    #[test]
    fn a_looked_up_video_is_judged_by_the_list_of_the_moment() {
        test_list();
        let handle = "https://www.youtube.com/@Aislist-Later";
        OWNERS.lock().unwrap().add(yt_core::ext::aislist::hash("later-video"), yt_core::ext::aislist::channel_key(handle).unwrap());
        let it = video("later-video", None);
        assert!(!needs_lookup(&it) && !listed(&it));
        let own = |url: &str| AiList::parse(&[url.rsplit('/').next().unwrap()]);
        let l = Lists(list(), Some(Arc::new(own(handle))));
        assert!(l.has(OWNERS.lock().unwrap().get("later-video").unwrap()), "reported since: no new look-up");
    }

    #[test]
    fn only_videos_without_a_channel_are_looked_up() {
        test_list();
        assert!(needs_lookup(&video("x", None)));
        assert!(!needs_lookup(&video("x", Some("UCaislist-test-human-000"))));
        assert!(!needs_lookup(&Item { kind: ItemKind::Playlist, ..video("x", None) }));
        assert!(listed(&video("x", Some(TEST_LISTED))));
        assert!(!listed(&Item { kind: ItemKind::Channel, ..video("x", Some(TEST_LISTED)) }), "a channel found by name can be opened");
    }

    #[test]
    fn look_ups_pause_when_youtube_refuses_them() {
        let now = std::time::Instant::now();
        assert!(!paused(None, now));
        assert!(paused(Some(now), now + REFUSED_PAUSE / 2));
        assert!(!paused(Some(now), now + REFUSED_PAUSE));
        assert!(too_many("https://www.youtube.com/oembed: HTTP 429 Too Many Requests"));
        assert!(!too_many("https://www.youtube.com/oembed: HTTP 500 Internal Server Error") && !too_many("operation timed out"));
    }

    #[test]
    fn a_failing_download_is_tried_ever_less_often() {
        let min = |n| retry_ms(n) / 60_000;
        assert_eq!([min(1), min(2), min(3), min(6), min(7), min(1000)], [10, 20, 40, 320, 320, 320]);
    }

    #[test]
    fn the_list_is_fetched_once_a_day_whatever_the_clock_did() {
        assert!(due(1_800_000_000, 0));
        assert!(!due(1_800_000_000, 1_800_000_000 - 3600));
        assert!(due(1_800_000_000, 1_800_000_000 - EVERY_SECS));
        assert!(due(1_000, 1_800_000_000), "the clock went back");
    }
}
