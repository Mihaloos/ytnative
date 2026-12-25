//! The TV's own on-screen keyboard (LG's, through SDL text input): every language the TV has,
//! with its input methods (Chinese, Japanese, Korean, Hindi, Thai...), for the search field.
//! A screen asks for it ([`show`] / [`hide`]); the main loop, which owns SDL, starts and stops
//! SDL text input and turns what the keyboard types into `InputKind::Text` for the screen in
//! front: committed text, Backspace, and `"\n"` for its Enter key.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, Ordering};

const NONE: u8 = 0;
const SHOW: u8 = 1;
const HIDE: u8 = 2;

static WANT: AtomicU8 = AtomicU8::new(NONE);
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// The TV's keyboard came up at least once in this run.
static SEEN: AtomicBool = AtomicBool::new(false);
/// It was asked for and never came up: this TV has none (Search keeps ytnative's own keys).
static MISSING: AtomicBool = AtomicBool::new(false);
/// The compositor lacks the keyboard's interface (`wl::has_text_model`): no TV keyboard at all.
static NO_INTERFACE: AtomicBool = AtomicBool::new(false);
/// The "Search keyboard" setting: the TV's (true) or ytnative's.
static WANTED: AtomicBool = AtomicBool::new(true);
/// SDL exported windows (the video plane of the player or a preview) open now.
static VIDEO_WINDOWS: AtomicI32 = AtomicI32::new(0);
/// The TV's keyboard crashed the app while a video window was open (the crash mark): it is not
/// opened over a video, and stays the choice everywhere else (#49, webOS 6.5).
static CRASHED_OVER_VIDEO: AtomicBool = AtomicBool::new(false);

/// A video plays in the mini player's window (the host says so): a video window is open under
/// every page then, Search included, so Search keeps ytnative's keys (#49).
static MINI: AtomicBool = AtomicBool::new(false);

/// Search uses the TV's keyboard alone (on the TV, unless it never came up). The simulator keeps
/// ytnative's keys, and so do the tests on every host (as on Windows, where CI runs them).
pub fn exclusive() -> bool {
    cfg!(not(windows)) && !cfg!(test) && may_open() && !MISSING.load(Ordering::SeqCst)
}

/// The TV's keyboard may be opened now: the setting, not over a video where it crashed, and
/// never beside the mini player.
pub fn may_open() -> bool {
    let crashed = CRASHED_OVER_VIDEO.load(Ordering::SeqCst) || never_over_video();
    opens(wanted(), MINI.load(Ordering::SeqCst), crashed, video_open())
}

/// webOS 6: LG's SDL crashed opening the keyboard over a video on two 6.5 sets (#49, 2026-12-20:
/// again after the crash mark was cleared), so there it is not tried over a video at all; this
/// does not go away with the mark.
fn never_over_video() -> bool {
    !cfg!(windows) && plx_platform::tv::device::info().major == 6
}

/// [`may_open`]'s rule: `wanted` by the setting, `mini`: the mini player is up, `crashed`: the
/// keyboard crashed the app over a video once, `video`: a video window is open now.
fn opens(wanted: bool, mini: bool, crashed: bool, video: bool) -> bool {
    wanted && !mini && !(crashed && video)
}

/// The mini player is up (`true`) or gone (host).
pub fn set_mini(on: bool) {
    MINI.store(on, Ordering::SeqCst);
}

/// An SDL exported window was created (`true`) or destroyed.
pub fn video_window(open: bool) {
    VIDEO_WINDOWS.fetch_add(if open { 1 } else { -1 }, Ordering::SeqCst);
}

fn video_open() -> bool {
    VIDEO_WINDOWS.load(Ordering::SeqCst) > 0
}

/// The "Search keyboard" setting (host: at start and when it changes).
pub fn set_wanted(tv: bool) {
    WANTED.store(tv, Ordering::SeqCst);
}

/// The TV's keyboard may be asked for (the setting).
pub fn wanted() -> bool {
    WANTED.load(Ordering::SeqCst)
}

/// The TV has a keyboard to choose (Settings shows "Search keyboard" only then).
pub fn possible() -> bool {
    !NO_INTERFACE.load(Ordering::SeqCst)
}

/// Main loop: the keyboard is on screen.
pub fn note_shown() {
    SEEN.store(true, Ordering::SeqCst);
}

/// Main loop: asked for, not on screen after a while.
pub fn note_missing() {
    if !SEEN.load(Ordering::SeqCst) {
        MISSING.store(true, Ordering::SeqCst);
    }
}

/// Main loop: the TV cannot open its keyboard safely (`wl::has_text_model`): Search keeps
/// ytnative's own keys for the rest of the run.
pub fn note_unavailable() {
    NO_INTERFACE.store(true, Ordering::SeqCst);
    MISSING.store(true, Ordering::SeqCst);
}

// A crash guard (#49): LG's SDL crashed inside `SDL_StartTextInput` on a webOS 26 G6 whose
// compositor does offer the keyboard's interface, so no check made beforehand can tell. The
// call is bracketed by a mark on disk ("open" before, "ok" after); a run that finds "open" was
// ended by that call, and records "crashed". While the mark says so, the "Search keyboard"
// setting is turned to ytnative's keys at every start (a settings file that could not be saved
// does not bring the crash back); choosing the TV's keyboard again in Settings clears it.
// A webOS 6.5 TV crashed there only with a video window open (Search from the player), and its
// keyboard works elsewhere: "open-video" before the call, "crashed-video" after such a crash, and
// then the TV's keyboard is kept everywhere but over a video. A plain crash outranks it.
// The mark goes in the data folder, or in /tmp where that folder takes no new files (webOS 26,
// #13): /tmp keeps it until the TV restarts.

// (The number: marks made before the race in LG's SDL was closed on webOS 4 say nothing now.)
const MARK: &str = "tv-keyboard-2";

fn marks() -> [std::path::PathBuf; 2] {
    [yt_core::paths::data_file(MARK), std::env::temp_dir().join(format!("ytnative-{MARK}"))]
}

fn write_mark(v: &str) {
    for p in marks() {
        if yt_core::fsutil::write_atomic(&p, v.as_bytes()).is_ok() {
            return;
        }
    }
}

/// Start-up (after the data folder is set): the TV's keyboard crashed the app on this TV, and the
/// setting must be ytnative's keys.
pub fn check_crash_mark() -> bool {
    if cfg!(windows) {
        return false;
    }
    let states: Vec<String> = marks().iter().map(|p| std::fs::read_to_string(p).unwrap_or_default()).collect();
    let (next, forced, over_video) = crash_verdict(&states);
    if let Some(v) = next {
        crate::log(if v == "crashed" {
            "textin: the TV keyboard ended the last run; Search uses ytnative's keys"
        } else {
            "textin: the TV keyboard ended the last run over a video; Search uses ytnative's keys there"
        });
        write_mark(v);
    }
    CRASHED_OVER_VIDEO.store(over_video, Ordering::SeqCst);
    forced
}

/// What the marks found at start-up mean: the state to record (a run they show ended), whether the
/// setting is forced to ytnative's keys, and whether the TV's keyboard stays closed over a video.
fn crash_verdict(states: &[String]) -> (Option<&'static str>, bool, bool) {
    let has = |v: &str| states.iter().any(|s| s == v);
    let next = if has("open") {
        Some("crashed")
    } else if has("open-video") && !has("crashed") {
        Some("crashed-video")
    } else {
        None
    };
    let forced = has("open") || has("crashed");
    let over_video = !forced && (has("open-video") || has("crashed-video"));
    (next, forced, over_video)
}

/// Settings: the TV's keyboard chosen again; the crash is forgotten.
pub fn clear_crash_mark() {
    for p in marks().iter().filter(|p| !cfg!(windows) && p.is_file()) {
        let _ = yt_core::fsutil::write_atomic(p, b"ok");
    }
    CRASHED_OVER_VIDEO.store(false, Ordering::SeqCst);
    if !NO_INTERFACE.load(Ordering::SeqCst) {
        MISSING.store(false, Ordering::SeqCst);
    }
}

/// Main loop: around `SDL_StartTextInput` (`true` before, `false` once it returned).
pub fn mark_opening(on: bool) {
    if !cfg!(windows) {
        write_mark(opening_mark(on, video_open(), CRASHED_OVER_VIDEO.load(Ordering::SeqCst)));
    }
}

/// The mark around the call: what is opening, and after it what is still known.
fn opening_mark(on: bool, video: bool, crashed_over_video: bool) -> &'static str {
    match (on, video) {
        (true, true) => "open-video",
        (true, false) => "open",
        (false, _) if crashed_over_video => "crashed-video",
        (false, _) => "ok",
    }
}

/// Ask for the TV's keyboard (from a screen; started on the next frame).
pub fn show() {
    WANT.store(SHOW, Ordering::SeqCst);
}

/// Put it away (the screen left, a search was made).
pub fn hide() {
    WANT.store(HIDE, Ordering::SeqCst);
}

/// The TV's keyboard is up: text and its Backspace / Enter go to the search field.
pub fn active() -> bool {
    ACTIVE.load(Ordering::SeqCst)
}

/// Main loop: what was asked since the last frame (`Some(true)` start, `Some(false)` stop).
pub fn take_request() -> Option<bool> {
    match WANT.swap(NONE, Ordering::SeqCst) {
        SHOW => Some(true),
        HIDE => Some(false),
        _ => None,
    }
}

/// The keyboard of the text input that is on, as the main loop sees it each frame.
///
/// Off screen is not closed: its microphone puts LG's voice panel in the keyboard's place, and what
/// was said is typed into this same text input (webOS 4.10: ending the input there closed the
/// panel before a word was said). So once the keyboard has been up, only the viewer being back in
/// the app ([`Panel::away`]) ends it, or a long silence.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Panel {
    opened: u32,
    seen: bool,
    gone: Option<u32>,
    /// When it came back after being away.
    back: Option<u32>,
}

/// How soon after the keyboard is back its text is what was said.
const SPOKEN_MS: u32 = 2000;
/// How long an asked-for keyboard may take to come up.
const COMES_UP_MS: u32 = 1500;
/// Longer than LG's voice panel waits for an answer (30 s, and listening before it).
const VOICE_MS: u32 = 60_000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PanelIs {
    Up,
    Waiting,
    /// It never came up: this TV has none.
    Missing,
    /// It has been away too long.
    Closed,
}

impl Panel {
    pub fn opened(now: u32) -> Panel {
        Panel { opened: now, ..Panel::default() }
    }
    pub fn frame(&mut self, shown: bool, now: u32) -> PanelIs {
        if shown {
            if !self.seen || self.gone.is_some() {
                crate::log("textin: the TV keyboard is up");
            }
            if self.gone.is_some() {
                self.back = Some(now);
            }
            (self.seen, self.gone) = (true, None);
            return PanelIs::Up;
        }
        if !self.seen {
            return if now.wrapping_sub(self.opened) > COMES_UP_MS { PanelIs::Missing } else { PanelIs::Waiting };
        }
        let since = *self.gone.get_or_insert_with(|| {
            crate::log("textin: the TV keyboard is off screen (closed, or its voice panel)");
            now
        });
        if now.wrapping_sub(since) > VOICE_MS { PanelIs::Closed } else { PanelIs::Waiting }
    }
    /// The keyboard was up and is off screen: a key or a click that reaches the app then (no voice
    /// panel took it) means the viewer closed it.
    pub fn away(&self) -> bool {
        self.gone.is_some()
    }
    /// Text of `chars` characters that comes now was spoken: from the voice panel itself, or as
    /// the keyboard returns from it (as webOS 4.10 does), sooner than anybody types a word.
    pub fn spoken(&self, chars: usize, now: u32) -> bool {
        self.away() || (chars > 1 && self.back.is_some_and(|b| now.wrapping_sub(b) < SPOKEN_MS))
    }
}

/// Keys that say nothing about the viewer being back in the app: the pointer timing out (484) and
/// the microphone that opens the voice panel (436).
pub fn no_return(wcode: u32) -> bool {
    matches!(wcode, 436 | 484)
}

/// Main loop: text input started or stopped.
pub fn set_active(on: bool) {
    ACTIVE.store(on, Ordering::SeqCst);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(states: &[&str]) -> (Option<&'static str>, bool, bool) {
        crash_verdict(&states.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn a_crash_over_a_video_keeps_the_tv_keyboard_elsewhere() {
        assert_eq!(v(&["open-video", ""]), (Some("crashed-video"), false, true));
        assert_eq!(v(&["crashed-video", ""]), (None, false, true));
        // A later open elsewhere that returned keeps what is known.
        assert_eq!(opening_mark(false, false, true), "crashed-video");
        assert_eq!(opening_mark(true, true, false), "open-video");
    }

    #[test]
    fn the_tv_keyboard_is_never_opened_beside_the_mini_player() {
        assert!(opens(true, false, false, false));
        assert!(opens(true, false, false, true), "over a video, where it never crashed");
        assert!(!opens(true, true, false, false), "the mini player's window is a video under every page");
        assert!(!opens(true, true, false, true));
        assert!(!opens(true, false, true, true), "over a video, where it crashed");
        assert!(opens(true, false, true, false));
        assert!(!opens(false, false, false, false), "the setting");
    }

    #[test]
    fn the_voice_panel_in_the_keyboards_place_keeps_the_text_input() {
        let mut p = Panel::opened(1000);
        assert_eq!(p.frame(false, 1100), PanelIs::Waiting);
        assert!(!p.away(), "not up yet: a key says nothing");
        assert_eq!(p.frame(true, 1400), PanelIs::Up);
        // The microphone: the keyboard goes, the viewer speaks, the keyboard comes back.
        assert_eq!(p.frame(false, 9000), PanelIs::Waiting);
        assert_eq!(p.frame(false, 30_000), PanelIs::Waiting);
        assert!(p.spoken(9, 30_100), "from the panel itself");
        assert_eq!(p.frame(true, 31_000), PanelIs::Up);
        assert!(!p.away());
        assert!(p.spoken(9, 31_050), "as the keyboard returns");
        assert!(!p.spoken(1, 31_050), "a letter typed");
        assert!(!p.spoken(9, 34_000), "a word picked on the keyboard");
        assert!(!Panel::opened(0).spoken(9, 10));
        // Closed: the next key is the app's, and so is a keyboard long gone.
        assert_eq!(p.frame(false, 40_000), PanelIs::Waiting);
        assert!(p.away());
        assert_eq!(p.frame(false, 100_001), PanelIs::Closed);
    }

    #[test]
    fn a_keyboard_that_never_comes_up_is_missing() {
        let mut p = Panel::opened(1000);
        assert_eq!(p.frame(false, 2500), PanelIs::Waiting);
        assert_eq!(p.frame(false, 2501), PanelIs::Missing);
    }

    #[test]
    fn a_plain_crash_turns_the_setting_off() {
        assert_eq!(v(&["open", ""]), (Some("crashed"), true, false));
        assert_eq!(v(&["crashed", ""]), (None, true, false));
        assert_eq!(v(&["crashed", "open-video"]), (None, true, false));
        assert_eq!(v(&["ok", ""]), (None, false, false));
        assert_eq!(v(&["", ""]), (None, false, false));
        assert_eq!(opening_mark(false, false, false), "ok");
        assert_eq!(opening_mark(true, false, false), "open");
    }
}
