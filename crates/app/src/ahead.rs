//! The focused card's video made ready before OK is pressed (`yt_core::ahead`): once the focus has
//! rested on it for a moment, on a list screen with nothing playing. Signed out only.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use yt_core::session::Session;

/// How long the focus rests on a card before its video is prepared: not for cards passed by.
const DWELL_MS: u32 = 700;

/// Which card the focus rests on since when, and the one already asked for.
#[derive(Default)]
struct Gate {
    seen: Option<(String, u32)>,
    asked: bool,
}

impl Gate {
    /// The video to prepare now, on every frame until [`Gate::asked`] is set.
    fn step(&mut self, focused: Option<String>, now: u32) -> Option<String> {
        if self.seen.as_ref().map(|(v, _)| v) != focused.as_ref() {
            self.seen = focused.map(|v| (v, now));
            self.asked = false;
        }
        self.seen.as_ref().filter(|(_, since)| !self.asked && now.wrapping_sub(*since) >= DWELL_MS).map(|(v, _)| v.clone())
    }
}

thread_local! {
    static GATE: RefCell<Gate> = RefCell::default();
}

/// One preparation at a time.
static BUSY: AtomicBool = AtomicBool::new(false);

struct Free;
impl Drop for Free {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::SeqCst);
    }
}

/// Main thread, once per pass: `allowed` while a list is on screen and nothing plays.
pub fn frame(session: &Arc<Mutex<Option<Session>>>, allowed: bool, now: u32) {
    let focused = if allowed { crate::preview::focused() } else { None };
    GATE.with(|g| {
        let mut g = g.borrow_mut();
        if let Some(v) = g.step(focused, now) {
            // Busy with the last card's: this one's turn comes when that is done.
            g.asked = prepare(session, &v);
        }
    });
}

/// Prepares `video_id` in the background. False: another one is under way.
pub fn prepare(session: &Arc<Mutex<Option<Session>>>, video_id: &str) -> bool {
    if BUSY.swap(true, Ordering::SeqCst) {
        return false;
    }
    let (free, session, id) = (Free, session.clone(), video_id.to_string());
    let _ = plx_base::task::spawn("ahead", move || {
        let _free = free;
        // The session is not held meanwhile: a video about to start waits for it.
        let Ok(Some((http, cfg))) = crate::host::with_session(&session, |s| Ok((!s.signed_in()).then(|| (s.http.clone(), s.cfg.clone())))) else { return };
        let t0 = std::time::Instant::now();
        if let Some(ok) = yt_core::ahead::prepare(&http, &cfg, &id) {
            crate::log(&format!("ahead: {id}: {} in {} ms", if ok { "ready" } else { "nothing" }, t0.elapsed().as_millis()));
        }
    });
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_is_prepared_once_the_focus_rests_on_it() {
        let v = |s: &str| Some(s.to_string());
        let mut g = Gate::default();
        assert_eq!(g.step(v("a"), 1000), None);
        assert_eq!(g.step(v("b"), 1500), None, "passed by");
        assert_eq!(g.step(v("b"), 2100), None);
        assert_eq!(g.step(v("b"), 2200), v("b"));
        assert_eq!(g.step(v("b"), 2300), v("b"), "until it was taken on");
        g.asked = true;
        assert_eq!(g.step(v("b"), 9000), None);
        // Back from the player: again.
        assert_eq!(g.step(None, 9100), None);
        assert_eq!(g.step(v("b"), 9200), None);
        assert_eq!(g.step(v("b"), 9900), v("b"));
    }
}
