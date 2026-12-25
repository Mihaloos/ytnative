//! A video's streams made ready before it is asked for: while the focus rests on its card, or
//! while the end of another video counts down to it. The TV client's answer takes seconds (its
//! challenges solved on the TV's CPU, then YouTube's wait before the URLs are served), which the
//! viewer would otherwise spend looking at a spinner. Signed out only, one video at a time.

use crate::bootstrap::TvConfig;
use crate::innertube::Api;
use crate::streams::Resolved;
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Streams older than this are asked for again (YouTube's URLs live for hours).
const FRESH: Duration = Duration::from_secs(20 * 60);
/// The longest a video waits for its own preparation under way.
const WAIT: Duration = Duration::from_secs(25);

enum Slot<T> {
    Empty,
    Working(String),
    Ready(String, Instant, T),
}

struct Ahead<T> {
    slot: Mutex<Slot<T>>,
    done: Condvar,
}

static AHEAD: Ahead<Resolved> = Ahead::new();

impl<T> Ahead<T> {
    const fn new() -> Self {
        Ahead { slot: Mutex::new(Slot::Empty), done: Condvar::new() }
    }

    fn lock(&self) -> MutexGuard<'_, Slot<T>> {
        self.slot.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `id` is about to be prepared. False: it is ready already, or another one is on its way.
    fn begin(&self, id: &str) -> bool {
        let mut s = self.lock();
        match &*s {
            Slot::Working(_) => return false,
            Slot::Ready(v, at, _) if v == id && at.elapsed() < FRESH => return false,
            _ => {}
        }
        *s = Slot::Working(id.to_string());
        true
    }

    fn finish(&self, id: &str, r: Option<T>) {
        let mut s = self.lock();
        if matches!(&*s, Slot::Working(v) if v == id) {
            *s = r.map_or(Slot::Empty, |r| Slot::Ready(id.to_string(), Instant::now(), r));
        }
        self.done.notify_all();
    }

    /// What was prepared for `id`, once; waits (`wait` at most) while it is being prepared.
    fn take(&self, id: &str, wait: Duration) -> Option<T> {
        let end = Instant::now() + wait;
        let mut s = self.lock();
        while matches!(&*s, Slot::Working(v) if v == id) {
            let left = end.checked_duration_since(Instant::now()).filter(|d| !d.is_zero())?;
            s = self.done.wait_timeout(s, left).unwrap_or_else(|e| e.into_inner()).0;
        }
        if !matches!(&*s, Slot::Ready(v, ..) if v == id) {
            return None;
        }
        match std::mem::replace(&mut *s, Slot::Empty) {
            Slot::Ready(_, at, r) if at.elapsed() < FRESH => Some(r),
            _ => None,
        }
    }
}

/// Ends a preparation however it ends: whoever waits for it is let go even after a panic.
struct Run<'a>(&'a str, Option<Resolved>);

impl Drop for Run<'_> {
    fn drop(&mut self) {
        AHEAD.finish(self.0, self.1.take());
    }
}

/// Prepares `video_id` from the TV client. `None`: nothing to do now (it is ready, another one is
/// under way, or the player script itself is not prepared yet); else whether it worked.
pub fn prepare(http: &reqwest::blocking::Client, cfg: &TvConfig, video_id: &str) -> Option<bool> {
    if !cfg.player_url.as_deref().is_some_and(crate::jsc::Player::is_ready) || !AHEAD.begin(video_id) {
        return None;
    }
    let mut run = Run(video_id, None);
    run.1 = crate::streams::resolve_tv(&Api { http, cfg }, video_id, None, None)
        .ok()
        .filter(|r| !r.is_live && !r.is_upcoming)
        .map(|r| Resolved { age_restricted: None, ..r });
    Some(run.1.is_some())
}

/// The streams prepared for `video_id`, if any (each only once: a retry asks YouTube again).
pub fn take(video_id: &str) -> Option<Resolved> {
    AHEAD.take(video_id, WAIT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepared_once_and_only_for_its_video() {
        let a: Ahead<u32> = Ahead::new();
        assert!(a.take("x", WAIT).is_none(), "nothing prepared: no wait");
        assert!(a.begin("x"));
        assert!(!a.begin("y"), "one at a time");
        assert!(a.take("y", WAIT).is_none(), "another video does not wait");
        a.finish("x", Some(7));
        assert!(!a.begin("x"), "ready already");
        assert!(a.take("y", WAIT).is_none());
        assert_eq!(a.take("x", WAIT), Some(7));
        assert_eq!(a.take("x", WAIT), None, "a retry asks again");
        // One that failed leaves the place free; a newer one takes a ready one's place.
        assert!(a.begin("x"));
        a.finish("x", None);
        assert!(a.begin("y"));
        a.finish("y", Some(1));
        assert!(a.begin("z"));
        assert_eq!(a.take("z", Duration::from_millis(20)), None, "the wait has an end");
    }

    #[test]
    fn a_video_waits_for_its_own_preparation() {
        let a: Ahead<u32> = Ahead::new();
        assert!(a.begin("x"));
        std::thread::scope(|sc| {
            let t = sc.spawn(|| a.take("x", WAIT));
            std::thread::sleep(Duration::from_millis(30));
            a.finish("x", Some(3));
            assert_eq!(t.join().unwrap(), Some(3));
        });
    }
}
