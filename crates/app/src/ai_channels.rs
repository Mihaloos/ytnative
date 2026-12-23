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

const FILE: &str = "aislist.bin";
/// When the list was last downloaded (seconds since 1970).
const STAMP: &str = "aislist-checked";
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

/// Videos remembered at most.
const VIDEOS_MAX: usize = 4000;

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
/// Videos whose cards name no channel id: whether their channel is on the list.
static VIDEOS: Mutex<Option<HashMap<String, bool>>> = Mutex::new(None);
/// Moves when the list changed: the cards on screen are checked again.
static REV: AtomicU32 = AtomicU32::new(0);
static BUSY: AtomicBool = AtomicBool::new(false);
static LOADED: AtomicBool = AtomicBool::new(false);
static FAILED: AtomicBool = AtomicBool::new(false);
/// Downloads failed in a row.
static FAILURES: AtomicU32 = AtomicU32::new(0);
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

fn set_list(l: AiList) {
    *LIST.write().unwrap() = Some(Arc::new(l));
    *VIDEOS.lock().unwrap() = None;
    REV.fetch_add(1, Ordering::AcqRel);
    plx_machine::present::wake_from_worker();
}

/// What is known of a card's channel: on the list or not; None when only a look-up can tell.
fn known(it: &Item) -> Option<bool> {
    if !matches!(it.kind, ItemKind::Video | ItemKind::Short | ItemKind::Live | ItemKind::Upcoming) {
        return Some(false);
    }
    let Some(list) = list() else { return Some(false) };
    match &it.channel_id {
        Some(c) => Some(list.contains(c)),
        None => VIDEOS.lock().unwrap().as_ref().and_then(|v| v.get(&it.id).copied()),
    }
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
    let (Some(list), rev) = (list(), rev()) else { return false };
    if paused(*REFUSED.lock().unwrap(), std::time::Instant::now()) {
        return false;
    }
    let answer = crate::player::ext().channel_url(video_id);
    if answer.as_ref().is_err_and(|e| too_many(&format!("{e:#}"))) {
        *REFUSED.lock().unwrap() = Some(std::time::Instant::now());
        crate::log("aislist: YouTube refuses the look-ups, paused");
    }
    let on = match answer {
        Ok(url) => url.is_some_and(|u| list.contains(&u)),
        Err(_) => return false,
    };
    let mut videos = VIDEOS.lock().unwrap();
    if self::rev() == rev {
        let v = videos.get_or_insert_with(HashMap::new);
        if v.len() >= VIDEOS_MAX {
            v.clear();
        }
        v.insert(video_id.to_string(), on);
    }
    on
}

/// Worker: the address of AiSList's form for this video's channel (`own`: the channel id its card
/// named), or what to tell instead.
pub fn report_link(video_id: &str, own: Option<&str>) -> Result<String, &'static str> {
    // The @handle where there is one: AiSList takes a channel by it.
    let url = crate::player::ext().channel_url(video_id).ok().flatten();
    let Some(channel) = url.as_deref().or(own.filter(|c| !c.is_empty())) else { return Err("The video's channel could not be found.") };
    if list().is_some_and(|l| l.contains(channel) || own.is_some_and(|c| l.contains(c))) {
        return Err("This channel is already on AiSList.");
    }
    Ok(yt_core::ext::aislist::report_url(channel, video_id))
}

/// Worker: takes the listed channels' videos out of `items`, looking up those without a channel.
pub fn retain_unlisted(items: &mut Vec<Item>) {
    items.retain(|it| !(listed(it) || needs_lookup(it) && look_up(&it.id)));
}

/// Worker: the player's suggestions and autoplay pick without the listed channels. The playing
/// video's own channel stays: the viewer opened it. Returns whether the pick still has to be
/// looked up ([`replace_pick`]).
pub fn clean_watch(w: &mut yt_core::watch::WatchInfo) -> bool {
    let own = w.channel_id.clone();
    let hidden = |it: &Item| it.channel_id.as_deref() != Some(own.as_str()) && listed(it);
    let Some(pick) = w.autoplay_next.clone() else {
        w.suggestions.iter_mut().for_each(|s| s.items.retain(|it| !hidden(it)));
        return false;
    };
    // YouTube's pick names no channel; it is usually among the suggestions, which do.
    let twin = w.suggestions.iter().flat_map(|s| s.items.iter()).find(|it| it.id == pick.id && it.channel_id.is_some()).cloned();
    w.suggestions.iter_mut().for_each(|s| s.items.retain(|it| !hidden(it)));
    // The next video of a playlist or a mix is not a recommendation.
    if matches!(&pick.endpoint, Some(yt_core::model::Endpoint::Watch { playlist_id: Some(p), .. }) if !p.is_empty()) {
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
