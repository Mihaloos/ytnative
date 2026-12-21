//! The TV's screen saver. A paused video keeps the TV's video decoder, and a screen saver that
//! plays video (a Homebrew one such as Glasshouse's) then shows on black: while a saver is up, a
//! paused video lets the decoder go (`AppRig::screen_saver`).
//!
//! The saver covers the app without sending it to the background (no lifecycle event, the app
//! stays in front), so it is watched on the bus: tvpower's state is "Screen Saver", or the saver
//! app runs. A saver launched directly (Glasshouse starts its own again when the TV ends it)
//! leaves tvpower "Active"; only the app list tells that one.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

/// The TV's screen saver app (every saver, LG's or a Homebrew one, runs as it).
#[cfg_attr(windows, allow(dead_code))]
const SAVER_APP: &str = "com.webos.app.screensaver";

static POWER: AtomicBool = AtomicBool::new(false);
static RUNNING: AtomicBool = AtomicBool::new(false);
/// Goes up each time a saver starts (either sign turning on): the app acts on a start, not on
/// a saver app that may stay listed, hidden, after it went away.
static STARTS: AtomicU32 = AtomicU32::new(0);

/// How long no saver may show before a video it took the decoder from comes back: the TV ends a
/// video saver as its Dolby Vision clip starts and Glasshouse starts it again about 0.2 s later
/// (webOS 10.3); the video coming back between the two would take the decoder again.
const GONE_MS: u32 = 1500;
/// A saver still listed this long after a key (and not started again) is taken as gone: the key
/// closes it, but the TV may keep its app listed, hidden, and the video would never come back.
const KEY_MS: u32 = 3000;

/// Whether a video stopped for a saver comes back: `gone_ago` is how long no saver has shown
/// (`None`: one still seems to), `key_ago` how long ago a key was pressed over it.
pub fn video_back(gone_ago: Option<u32>, key_ago: Option<u32>) -> bool {
    match gone_ago {
        Some(ms) => ms >= GONE_MS,
        None => key_ago.is_some_and(|ms| ms >= KEY_MS),
    }
}

/// A screen saver shows (or is starting) over the app.
pub fn showing() -> bool {
    POWER.load(Relaxed) || RUNNING.load(Relaxed)
}

/// How many times a saver has started: a new number is a new saver.
pub fn starts() -> u32 {
    STARTS.load(Relaxed)
}

#[cfg_attr(windows, allow(dead_code))]
fn set(flag: &AtomicBool, now: bool) {
    if flag.swap(now, Relaxed) != now {
        if now {
            STARTS.fetch_add(1, Relaxed);
        }
        crate::log(&format!("screen saver: {}", if showing() { "showing" } else { "gone" }));
        plx_machine::present::wake_from_worker();
    }
}

/// tvpower's `getPowerState` answer says the saver shows: `None` when it has no state.
#[cfg_attr(windows, allow(dead_code))]
fn power_saver(msg: &str) -> Option<bool> {
    let v: serde_json::Value = serde_json::from_str(msg).ok()?;
    Some(v["state"].as_str()? == "Screen Saver")
}

/// applicationManager's `running` answer lists the saver app: `None` when it has no list.
#[cfg_attr(windows, allow(dead_code))]
fn saver_running(msg: &str) -> Option<bool> {
    let v: serde_json::Value = serde_json::from_str(msg).ok()?;
    Some(v["running"].as_array()?.iter().any(|a| a["id"].as_str() == Some(SAVER_APP)))
}

/// Watches the screen saver (once, in the background).
#[cfg(not(windows))]
pub fn start() {
    plx_base::task::spawn("saver", || {
        let luna = match crate::ls2::Luna::wide(plx_base::paths::app_id()) {
            Ok(l) => l,
            Err(e) => return crate::log(&format!("screen saver: no bus: {e}")),
        };
        let power = luna.subscribe("luna://com.webos.service.tvpower/power/getPowerState", r#"{"subscribe":true}"#, |m| {
            if let Some(now) = power_saver(m) {
                set(&POWER, now);
            }
        });
        let apps = luna.subscribe("luna://com.webos.applicationManager/running", r#"{"subscribe":true}"#, |m| {
            if let Some(now) = saver_running(m) {
                set(&RUNNING, now);
            }
        });
        if !power || !apps {
            crate::log(&format!("screen saver: watch refused (power {power}, apps {apps})"));
        }
    });
}

#[cfg(windows)]
pub fn start() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_comes_back() {
        // Showing, no key: the saver keeps the decoder however long it takes.
        assert!(!video_back(None, None));
        // Gone, but maybe only between two starts; then really gone.
        assert!(!video_back(Some(200), None));
        assert!(video_back(Some(GONE_MS), None));
        // Closed by a key: the usual wait once it is gone.
        assert!(!video_back(Some(0), Some(500)));
        // Still listed well after a key: gone all the same.
        assert!(!video_back(None, Some(500)));
        assert!(video_back(None, Some(KEY_MS)));
    }

    #[test]
    fn answers_read() {
        assert_eq!(power_saver(r#"{"state":"Screen Saver","returnValue":true}"#), Some(true));
        assert_eq!(power_saver(r#"{"state":"Active","processing":"Screen Saver Ready","returnValue":true}"#), Some(false));
        assert_eq!(power_saver(r#"{"returnValue":true,"subscribed":true}"#), None);
        let running = |ids: &[&str]| format!(r#"{{"running":[{}],"returnValue":true}}"#, ids.iter().map(|i| format!(r#"{{"id":"{i}","processid":"1"}}"#)).collect::<Vec<_>>().join(","));
        assert_eq!(saver_running(&running(&["io.github.danzig666.ytnative", SAVER_APP])), Some(true));
        assert_eq!(saver_running(&running(&["io.github.danzig666.ytnative"])), Some(false));
        assert_eq!(saver_running(r#"{"returnValue":false}"#), None);
    }
}
