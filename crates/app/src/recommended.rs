//! The TV's "Recommended" row: this app's cards in the application manager's content list.
//!
//! LG Home — and the third-party homes built on the same call — read
//! `com.webos.service.applicationManager/getAllContents`, which every app fills for its own launch
//! point with `setContents`. A click comes back as `launch {id, params:{contentTarget}}`, which
//! `deeplink` in `main.rs` already opens (`https://www.youtube.com/tv?v=<id>`). Nothing here goes
//! through LG's servers or the viewer's account.
//!
//! Off by default (Settings › Interface › "Recommendations on the TV's Home"). While it is on,
//! the feed picked in "The TV Home row shows" — the Subscriptions feed (the default; Home's first
//! row when signed out), YouTube's recommended page, or a channel — is published a minute after a
//! start and then every 30 minutes; switched off, the cards are removed again.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use yt_core::model::{Item, ItemKind, Page};

/// Cards published at most: the stock home shows 16 an app.
const MAX_CARDS: usize = 16;
/// The first publish waits this long after the app starts (the first screen comes first).
const FIRST_DELAY_MS: u32 = 60_000;
const EVERY_MS: u32 = 30 * 60_000;
const SET_CONTENTS: &str = "luna://com.webos.service.applicationManager/setContents";
const REMOVE_ALL: &str = "luna://com.webos.service.applicationManager/removeAllContents";

static ENABLED: AtomicBool = AtomicBool::new(false);
/// A publish is running: the next one waits for it.
static BUSY: AtomicBool = AtomicBool::new(false);
/// The TV refused the call once: no retry until the setting is switched again (see `publish`).
static GAVE_UP: AtomicBool = AtomicBool::new(false);
/// Frame clock (ms) of the next publish; 0 = none armed.
static NEXT_AT: AtomicU32 = AtomicU32::new(0);
/// Another account came: the next publish removes the last account's cards first (in the same
/// worker, so the removal can never land after this account's cards).
static CLEAR_FIRST: AtomicBool = AtomicBool::new(false);

/// The app's own launch point: what its cards hang from (`listLaunchPoints` names it so).
fn launch_point() -> String {
    format!("{}_default", plx_base::paths::app_id())
}

/// The cards are wanted: the setting is on and child mode is off (the cards would show the
/// account's own subscriptions to whoever is at the TV, outside the app's child mode).
pub fn wanted(s: &crate::settings::Settings) -> bool {
    s.home_recommendations && !s.child_mode
}

/// At start: arms the first publish when the cards are [`wanted`].
pub fn start(enabled: bool, now_ms: u32) {
    ENABLED.store(enabled, Ordering::SeqCst);
    if enabled {
        NEXT_AT.store(now_ms.wrapping_add(FIRST_DELAY_MS), Ordering::SeqCst);
    }
}

/// Every frame: publishes when the half hour has passed (and never on the simulator).
pub fn tick(now_ms: u32) {
    if cfg!(windows) || !ENABLED.load(Ordering::Relaxed) || BUSY.load(Ordering::Relaxed) || GAVE_UP.load(Ordering::Relaxed) {
        return;
    }
    let due = NEXT_AT.load(Ordering::Relaxed);
    if due == 0 || now_ms.wrapping_sub(due) >= 0x8000_0000 {
        return;
    }
    BUSY.store(true, Ordering::SeqCst);
    NEXT_AT.store(now_ms.wrapping_add(EVERY_MS), Ordering::SeqCst);
    let started = plx_base::task::spawn("home recommendations", || {
        if CLEAR_FIRST.swap(false, Ordering::SeqCst) {
            clear_now();
        }
        match cards() {
            Ok(items) if !items.is_empty() => {
                match publish(&items) {
                    // A TV that refuses the call refuses it every time: say so once and stop.
                    Err(e) if refused(&e) => {
                        GAVE_UP.store(true, Ordering::SeqCst);
                        crate::log(&format!("recommendations: the TV refused the card list, not retrying: {e}"));
                    }
                    // Anything else (no bus yet, a timeout) is tried again at the next half hour.
                    Err(e) => crate::log(&format!("recommendations: the card list was not published this time: {e}")),
                    // Switched off while this ran: `set_enabled`'s removal may have come first.
                    Ok(()) if !ENABLED.load(Ordering::SeqCst) => clear(),
                    Ok(()) => crate::log(&format!("recommendations: {} cards published", items.len())),
                }
            }
            // Cards still up (another account's) would no longer be this feed's.
            Ok(_) => {
                crate::log("recommendations: nothing to publish (no videos in the feed)");
                clear();
            }
            Err(e) => crate::log(&format!("recommendations: no card list this time: {e}")),
        }
        BUSY.store(false, Ordering::SeqCst);
    });
    if started.is_none() {
        BUSY.store(false, Ordering::SeqCst);
    }
}

/// [`wanted`] changed: on publishes at once, off removes the cards.
pub fn set_enabled(enabled: bool, now_ms: u32) {
    let was = ENABLED.swap(enabled, Ordering::SeqCst);
    if enabled {
        GAVE_UP.store(false, Ordering::SeqCst);
        if !was {
            NEXT_AT.store(now_ms, Ordering::SeqCst);
        }
    } else if was {
        NEXT_AT.store(0, Ordering::SeqCst);
        clear();
    }
}

/// Another account signed in or out: the last account's cards go, and this one's are published
/// at once (after a publish still running for the last one), not up to half an hour later.
pub fn account_changed(now_ms: u32) {
    refresh(now_ms);
}

/// "The TV Home row shows" changed: the last feed's cards would no longer match, so they go and
/// the new feed's are published at once.
pub fn feed_changed(now_ms: u32) {
    refresh(now_ms);
}

fn refresh(now_ms: u32) {
    if ENABLED.load(Ordering::SeqCst) {
        CLEAR_FIRST.store(true, Ordering::SeqCst);
        NEXT_AT.store(now_ms, Ordering::SeqCst);
    }
}

/// Removes this app's cards, leaving every other app's list alone.
fn clear() {
    if cfg!(windows) {
        return;
    }
    plx_base::task::spawn("home recommendations: clear", clear_now);
}

/// [`clear`] on this thread.
fn clear_now() {
    let payload = serde_json::json!({ "launchPoints": [launch_point()] }).to_string();
    match call(REMOVE_ALL, &payload) {
        Ok(()) => crate::log("recommendations: cards removed"),
        Err(e) => crate::log(&format!("recommendations: the cards were not removed: {e}")),
    }
}

/// The videos the row shows, from the feed "The TV Home row shows" names: the Subscriptions feed
/// (the default; Home's first row when signed out), YouTube's recommended page, or a channel.
fn cards() -> anyhow::Result<Vec<Item>> {
    let source = crate::settings::Settings::load();
    let mut session = yt_core::session::Session::new()?;
    let signed_in = session.signed_in();
    // The channels on AiSList stay out of what YouTube recommends, not of what the viewer chose.
    let ai = |mut items: Vec<Item>| {
        if source.hide_ai_channels {
            crate::ai_channels::retain_unlisted(&mut items);
        }
        items
    };
    let mut items = if let Some((id, params, _)) = source.home_row_channel() {
        pick(&session.browse(&id, params.as_deref())?, true)
    } else if source.home_row_is_recommended() {
        ai(pick(&session.home()?, true))
    } else if signed_in {
        pick(&session.subscriptions()?, true)
    } else {
        // Signed out there is no Subscriptions feed: Home's first row, as before.
        ai(pick(&session.home()?, false))
    };
    // "Hide members-only videos" reaches the row too.
    if source.hide_members_only {
        items.retain(|i| !i.members_only);
    }
    // And so do blocked channels.
    items.retain(|i| !i.channel.as_ref().is_some_and(|c| source.blocked_channels.contains(c)));
    Ok(items)
}

/// The videos of `page`, in its order: every shelf (`all_shelves`), or the first row alone, videos
/// (live streams too) only, each once, at most [`MAX_CARDS`].
fn pick(page: &Page, all_shelves: bool) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let shelves = if all_shelves { page.shelves.as_slice() } else { page.shelves.get(..1).unwrap_or(&[]) };
    for item in shelves.iter().flat_map(|s| s.items.iter()) {
        if out.len() >= MAX_CARDS {
            break;
        }
        if !matches!(item.kind, ItemKind::Video | ItemKind::Live) || item.id.is_empty() || item.title.trim().is_empty() {
            continue;
        }
        if seen.insert(item.id.clone()) {
            out.push(item.clone());
        }
    }
    out
}

/// The cards as the TV's list takes them: `contentId` on the click is the deep link
/// `deeplink` opens, and the TV gives each card a UUID of its own.
fn payload(items: &[Item]) -> String {
    let app = plx_base::paths::app_id();
    let mut contents = vec![serde_json::json!({ "type": "title", "titleText": "" })];
    contents.extend(items.iter().map(|item| {
        let image = item.thumbnail.clone().unwrap_or_else(|| format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", item.id));
        serde_json::json!({
            "type": "content",
            "contentId": item.id,
            "titleText": item.title,
            "category": item.channel.clone().unwrap_or_else(|| crate::i18n::tr("Subscriptions").to_string()),
            "image": { "url": image, "width": 480, "height": 270 },
            "onClick": {
                "targetAppId": app,
                "contentId": format!("https://www.youtube.com/tv?v={}", item.id),
                "launchParam": "",
            },
        })
    }));
    serde_json::json!({ "launchPointId": launch_point(), "contents": contents }).to_string()
}

/// Sends the cards over the app's own bus connection (`Luna::shared`), as the stock apps do.
fn publish(items: &[Item]) -> Result<(), String> {
    call(SET_CONTENTS, &payload(items))
}

/// One luna call on the app's own connection; a TV that refuses it there (some do) gets the same
/// call on the wider connection the app already uses for Homebrew Channel and voice search.
fn call(uri: &str, payload: &str) -> Result<(), String> {
    let luna = crate::ls2::Luna::shared(plx_base::paths::app_id()).map_err(|e| format!("no bus: {e}"))?;
    match reply_ok(&luna.call(uri, payload)) {
        Err(e) if refused(&e) => {
            // Said once: on a TV that refuses the narrow role it refuses it every time.
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Ordering::Relaxed) {
                crate::log(&format!("recommendations: the app's own role was refused ({e}), using the wide connection"));
            }
            let wide = crate::ls2::Luna::wide(plx_base::paths::app_id()).map_err(|e| format!("no wide bus: {e}"))?;
            reply_ok(&wide.call(uri, payload))
        }
        r => r,
    }
}

/// The bus said no to this client (as opposed to the service being unavailable or the call failing).
fn refused(reply: &str) -> bool {
    let r = reply.to_lowercase();
    r.contains("not permitted") || r.contains("denied")
}

/// A luna reply: `returnValue: false` and a failed call are errors, with the TV's own words.
fn reply_ok(reply: &str) -> Result<(), String> {
    if reply.trim_start().starts_with('<') {
        return Err(reply.trim().to_string());
    }
    let v: serde_json::Value = serde_json::from_str(reply).map_err(|_| format!("unreadable reply: {reply}"))?;
    if v.get("returnValue").and_then(serde_json::Value::as_bool) == Some(false) {
        return Err(v.get("errorText").and_then(|t| t.as_str()).unwrap_or("refused").to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use yt_core::model::{ItemKind, Page, Shelf};

    fn item(kind: ItemKind, id: &str) -> Item {
        Item { kind, id: id.into(), title: format!("Video {id}"), channel: Some("A channel".into()), ..Item::default() }
    }

    fn page(items: Vec<Item>) -> Page {
        Page { shelves: vec![Shelf { title: "Latest".into(), items, ..Shelf::default() }], ..Page::default() }
    }

    #[test]
    fn picks_videos_only_once_and_capped() {
        let mut items = vec![item(ItemKind::Short, "short"), item(ItemKind::Upcoming, "later"), item(ItemKind::Channel, "chan")];
        items.extend((0..20).map(|i| item(ItemKind::Video, &format!("v{i}"))));
        items.push(item(ItemKind::Video, "v0"));
        let got = pick(&page(items), true);
        assert_eq!(got.len(), MAX_CARDS);
        assert!(got.iter().all(|i| i.kind == ItemKind::Video));
        let mut ids: Vec<&str> = got.iter().map(|i| i.id.as_str()).collect();
        let n = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), n);
    }

    #[test]
    fn signed_out_takes_the_first_row_only() {
        let p = Page {
            shelves: vec![
                Shelf { items: vec![item(ItemKind::Video, "first")], ..Shelf::default() },
                Shelf { items: vec![item(ItemKind::Video, "second")], ..Shelf::default() },
            ],
            ..Page::default()
        };
        assert_eq!(pick(&p, false).iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), vec!["first"]);
        assert_eq!(pick(&p, true).len(), 2);
    }

    #[test]
    fn payload_carries_a_deep_link_and_no_account_details() {
        let v: serde_json::Value = serde_json::from_str(&payload(&[item(ItemKind::Video, "abcdefghijk")])).unwrap();
        assert_eq!(v["launchPointId"], format!("{}_default", plx_base::paths::app_id()));
        let card = &v["contents"][1];
        assert_eq!(card["type"], "content");
        assert_eq!(card["onClick"]["contentId"], "https://www.youtube.com/tv?v=abcdefghijk");
        assert_eq!(card["onClick"]["targetAppId"], plx_base::paths::app_id());
        assert_eq!(card["image"]["width"], 480);
        assert!(card.to_string().to_lowercase().find("token").is_none());
    }

    #[test]
    fn no_cards_in_child_mode() {
        let mut s = crate::settings::Settings { home_recommendations: true, ..Default::default() };
        assert!(wanted(&s));
        s.child_mode = true;
        assert!(!wanted(&s));
        s = crate::settings::Settings::default();
        assert!(!wanted(&s));
    }

    #[test]
    fn only_a_refusal_stops_the_publishing() {
        assert!(refused("Not permitted to send to com.webos.service.applicationManager"));
        assert!(!refused("no bus: timed out"));
    }

    #[test]
    fn replies() {
        assert!(reply_ok(r#"{"returnValue":true}"#).is_ok());
        assert_eq!(reply_ok(r#"{"returnValue":false,"errorText":"not permitted"}"#), Err("not permitted".into()));
        assert!(reply_ok("<LSCallOneReply failed: not permitted>").is_err());
    }

    #[test]
    fn another_account_publishes_at_once_only_when_on() {
        ENABLED.store(false, Ordering::SeqCst);
        NEXT_AT.store(0, Ordering::SeqCst);
        account_changed(500);
        assert_eq!(NEXT_AT.load(Ordering::SeqCst), 0);
        ENABLED.store(true, Ordering::SeqCst);
        NEXT_AT.store(9_000_000, Ordering::SeqCst);
        account_changed(500);
        assert_eq!(NEXT_AT.load(Ordering::SeqCst), 500);
        assert!(CLEAR_FIRST.swap(false, Ordering::SeqCst));
        ENABLED.store(false, Ordering::SeqCst);
        NEXT_AT.store(0, Ordering::SeqCst);
    }
}
