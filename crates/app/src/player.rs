//! Playback engine A: a DASH manifest handed to the TV's media service (uMediaServer) with an SDL
//! exported window as the video plane. Proven on the C3 by the step-2 prototype (`tvplay`).
//!
//! webOS 4 has no exported window: its plane is bound through ACB (`vplane.rs`), which only
//! engine B does here, so on those sets every video goes to engine B.
//!
//! Threading: the exported window is created/destroyed on the main thread (SDL); stream
//! resolution and every luna call run on a worker; media events update `Status`, which the
//! player screen reads every frame.
//!
//! The Windows simulator has no media pipeline: its `Player` (`sim/player.rs`) resolves the video
//! for real (title, duration, captions, extras) and then runs a fake clock.

#[cfg(windows)]
pub use crate::sim::player::Player;
#[cfg(not(windows))]
use crate::ls2::Luna;
#[cfg(not(windows))]
use std::ffi::{c_char, c_int, CStr, CString};
use std::sync::{Arc, Mutex};

#[cfg(not(windows))]
#[repr(C)]
struct SdlRect {
    x: c_int,
    y: c_int,
    w: c_int,
    h: c_int,
}

#[cfg(not(windows))]
type CreateFn = unsafe extern "C" fn(c_int) -> *const c_char;
#[cfg(not(windows))]
type SetFn = unsafe extern "C" fn(*const c_char, *mut SdlRect, *mut SdlRect) -> c_int;
/// (window, whole picture, part shown, where on the screen)
#[cfg(not(windows))]
type CropFn = unsafe extern "C" fn(*const c_char, *mut SdlRect, *mut SdlRect, *mut SdlRect) -> c_int;
#[cfg(not(windows))]
type DestroyFn = unsafe extern "C" fn(*const c_char);

#[cfg(not(windows))]
fn sdl_sym<T>(name: &str) -> Option<T> {
    let c = CString::new(name).ok()?;
    let p = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c.as_ptr()) };
    (!p.is_null()).then(|| unsafe { std::mem::transmute_copy(&p) })
}

/// How the picture fills the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Zoom {
    /// Whole picture, letterboxed as needed.
    #[default]
    Fit,
    /// Crop to fill the screen (no bars).
    Fill,
    /// 125 % centre crop.
    Zoom,
}

impl Zoom {
    pub const ALL: [Zoom; 3] = [Zoom::Fit, Zoom::Fill, Zoom::Zoom];

    pub fn label(self) -> &'static str {
        match self {
            Zoom::Fit => "Fit to screen",
            Zoom::Fill => "Fill the screen",
            Zoom::Zoom => "Zoom in",
        }
    }

    /// The fit `by` steps on, round the three.
    pub fn step(self, by: i32) -> Zoom {
        let i = Self::ALL.iter().position(|z| *z == self).unwrap_or(0) as i32;
        Self::ALL[(i + by).rem_euclid(3) as usize]
    }
}

/// The part `[x, y, w, h]` of a `w`x`h` picture that `zoom` shows, in even pixels.
#[cfg_attr(windows, allow(dead_code))]
fn zoom_crop(zoom: Zoom, w: i32, h: i32) -> [i32; 4] {
    let even = |v: i32| v & !1;
    let (cw, ch) = match zoom {
        Zoom::Fit => return [0, 0, w, h],
        // Cropped to the screen's 16:9 (which a 16:9 picture is already).
        Zoom::Fill if w * 9 > h * 16 => (even(h * 16 / 9), h),
        Zoom::Fill if w * 9 < h * 16 => (w, even(w * 9 / 16)),
        Zoom::Fill => return [0, 0, w, h],
        Zoom::Zoom => (even(w * 4 / 5), even(h * 4 / 5)),
    };
    [even((w - cw) / 2), even((h - ch) / 2), cw, ch]
}

#[cfg(test)]
mod zoom_tests {
    use super::{zoom_crop, Zoom};

    #[test]
    fn a_zoom_shows_the_middle_of_the_picture() {
        assert_eq!(zoom_crop(Zoom::Fit, 1920, 800), [0, 0, 1920, 800]);
        assert_eq!(zoom_crop(Zoom::Fill, 1920, 800), [248, 0, 1422, 800], "a wide film loses its sides");
        assert_eq!(zoom_crop(Zoom::Fill, 1440, 1080), [0, 134, 1440, 810], "4:3 loses top and bottom");
        assert_eq!(zoom_crop(Zoom::Fill, 3840, 2160), [0, 0, 3840, 2160], "16:9 fills the screen already");
        assert_eq!(zoom_crop(Zoom::Zoom, 1920, 1080), [192, 108, 1536, 864]);
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Phase {
    #[default]
    Idle,
    Resolving,
    Loading,
    Playing,
    Paused,
    Ended,
    Failed(String),
}

impl Phase {
    /// Whether the remote's Play, Pause and Play/Pause keys act now: all three play what is
    /// stopped and pause what plays. A video still loading is about to play and is left to it.
    pub fn takes_play_key(&self) -> bool {
        !matches!(self, Phase::Resolving | Phase::Loading)
    }
}

/// What the player shows around the video, fetched after playback starts.
#[derive(Debug, Default, Clone)]
pub struct Extras {
    pub watch: Option<yt_core::watch::WatchInfo>,
    pub segments: Vec<yt_core::ext::sponsorblock::Segment>,
    pub votes: Option<yt_core::ext::ryd::Votes>,
    pub cues: Vec<yt_core::captions::Cue>,
    pub caption_label: Option<String>,
    pub levels: Vec<yt_core::storyboard::Level>,
    /// The video is in one of the account's YouTube playlists (signed in; None until known).
    pub in_playlist: Option<bool>,
}

/// Settings the extras fetch depends on (a snapshot, taken on the main thread).
#[derive(Clone, Debug)]
pub struct ExtrasPrefs {
    pub subtitles: bool,
    pub language: String,
    pub auto_translate: bool,
    pub sponsorblock: bool,
    pub categories: Vec<yt_core::ext::sponsorblock::Category>,
    pub dislikes: bool,
    /// Leave the channels on AiSList out of the suggestions and the autoplay pick.
    pub hide_ai: bool,
    /// Use the subtitle state remembered for the video's channel, if any.
    pub channel_subtitles: bool,
    /// Report the playback to YouTube's watch history.
    #[cfg_attr(windows, allow(dead_code))]
    pub history: bool,
    /// The playlist the video plays in: the watch page then has its playlist panel and an up-next
    /// pick inside the playlist (without it, the pick is a recommendation).
    pub playlist: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub phase: Phase,
    pub extras: Arc<Extras>,
    pub video_id: String,
    pub channel_id: String,
    pub storyboard: Option<String>,
    pub captions: Vec<yt_core::streams::CaptionTrack>,
    /// (id, name, default) of the audio languages offered.
    pub audio_tracks: Vec<(String, String, bool)>,
    pub audio_track: Option<String>,
    pub zoom: Zoom,
    pub rate: f32,
    /// Engine B: the TV refused a speed change (SetPlayRate), so this video needs the system
    /// player for it.
    pub rate_refused: bool,
    /// Engine B: the download keeps falling behind (rebuffered twice within a minute); the host
    /// restarts the video a quality step lower.
    pub too_slow: bool,
    /// Engine B: the TV took the video decoder back (another app or the screensaver wanted it);
    /// the host starts the video again from here once the viewer is back.
    pub decoder_revoked: bool,
    /// The video was paused when the decoder was taken back: it comes back paused.
    pub revoked_paused: bool,
    /// Engine A: the resume seek this start still has to make (its target, and until when it
    /// counts): the positions reported meanwhile are the start's 0:00, not where the viewer is,
    /// so a BACK then must not store them over the resume point.
    pub start_seek: Option<(u64, std::time::Instant)>,
    /// A live stream (engine B): `position_ms` is stream time, `live_edge_ms` the newest media.
    pub live: bool,
    pub live_edge_ms: u64,
    pub title: String,
    pub author: String,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub width: u32,
    pub height: u32,
    /// Best height the stream offers within the quality setting, shown until the decoder reports.
    pub quality_hint: u32,
    /// The qualities the video offers: (height, highest frame rate), highest first.
    pub qualities: Vec<(u32, u32)>,
    /// The quality chosen for this video in the player's menu (its height; 0: the setting's
    /// maximum). Filled in by the host.
    pub quality_pick: u32,
    /// Engine B: the pipeline's HDR type ("" / "none" when SDR).
    pub hdr: String,
    pub fps: u32,
    /// YouTube marks the video as containing paid promotion.
    pub paid_promotion: bool,
    /// Age-restricted (`Resolved::age_restricted`): `None` until the video is resolved.
    pub age_restricted: Option<bool>,
    /// Engine B: paused while the download catches up (since this app time, ms), the picture
    /// kept on screen.
    pub buffering_since: Option<u32>,
    /// Engine B: YouTube refused the stream partway and the video is being resolved again
    /// through another client (shown instead of "Slow connection").
    pub switching_source: bool,
    /// The video plays as sound alone (`audio_only.rs`): the screen stays black. Filled in by the
    /// host, like `quality_pick`.
    pub audio_only: bool,
    /// The video plays in the mini player's window, at this rectangle of the canvas, and no
    /// player page owns it. Filled in by the host, like `quality_pick`.
    pub mini: Option<[f32; 4]>,
    /// What the "Video details" panel shows: the formats played, the buffer, the connection speed.
    pub details: crate::video_details::Details,
    /// How much louder than YouTube's reference level the played audio is, in decibels (`None`:
    /// not reported); the "Same volume for every video" option turns the pipeline down by it.
    #[cfg_attr(windows, allow(dead_code))] // the simulator has no pipeline to turn down
    pub loudness_db: Option<f32>,
    /// A seek on its way: its target and when it was asked for (see [`Status::report_position`]).
    pub seek_hold: Option<(u64, std::time::Instant)>,
    /// The system player: the viewer paused (a pause the player reports without one is its own,
    /// see [`Status::report_paused`]).
    pub pause_asked: bool,
}

/// How long a seek's target is shown at most while the player gets there.
const SEEK_HOLD: std::time::Duration = std::time::Duration::from_secs(4);
/// A report this far past a seek's target still counts as the seek landing (on a later keyframe).
const SEEK_LANDING_MS: u64 = 2000;

/// The system player pausing on its own this close to the end (at 1x; more at higher speeds) has
/// reached the end.
const END_PAUSE_MS: u64 = 2000;

impl Status {
    /// The system player plays.
    pub fn report_playing(&mut self) {
        self.phase = Phase::Playing;
        self.pause_asked = false;
    }

    /// The system player paused. At speeds other than 1x it can pause at the end of the video
    /// instead of reporting the end, or report the pause after the end (#41): a pause the viewer
    /// did not ask for at the end is the end, and the end stays the end.
    pub fn report_paused(&mut self) {
        if self.phase == Phase::Ended {
            return;
        }
        let margin = (END_PAUSE_MS as f32 * self.rate.max(1.0)) as u64;
        let at_end = !self.live && self.duration_ms > 0 && self.position_ms + margin >= self.duration_ms;
        self.phase = if at_end && !self.pause_asked { Phase::Ended } else { Phase::Paused };
    }

    /// A seek to `to_ms` starts: the position (the knob on the seek bar) shows the target at once
    /// and holds it while the player gets there.
    pub fn begin_seek(&mut self, to_ms: u64) {
        self.position_ms = to_ms;
        self.seek_hold = Some((to_ms, std::time::Instant::now()));
    }

    /// A position the player reports. While a seek is on its way, reports from before it and
    /// from the pipeline still getting there are passed over, so the knob does not jump back and
    /// forth when the seek ends: the target stays until the playback reaches it (a seek landing
    /// on an earlier keyframe catches up to it) or lands a little past it (a later keyframe); after
    /// [`SEEK_HOLD`] any report counts.
    pub fn report_position(&mut self, t: u64) {
        if let Some((to, since)) = self.seek_hold {
            let landed = t >= to && t < to + SEEK_LANDING_MS;
            if !landed && since.elapsed() < SEEK_HOLD {
                return;
            }
            self.seek_hold = None;
        }
        self.position_ms = t;
        if self.start_seek.is_some_and(|(to, until)| t + 5_000 >= to || std::time::Instant::now() >= until) {
            self.start_seek = None;
        }
    }

    /// Where the viewer is, unless a resume seek is still on its way (see `start_seek`).
    pub fn start_seek_pending(&self) -> bool {
        self.start_seek.is_some_and(|(_, until)| std::time::Instant::now() < until)
    }
}

#[cfg(not(windows))]
pub struct Player {
    pub status: Arc<Mutex<Status>>,
    window: Option<CString>,
    /// webOS 4: this session has no exported window; engine B binds the ACB plane.
    acb: bool,
    media_id: Arc<Mutex<Option<String>>>,
    luna: Option<&'static Luna>,
    /// Engine B settings; `Some` lets a video go to the Feed engine when it needs it (4K, VP9, AV1)
    /// and live streams (always).
    pub feed_prefs: Option<crate::feed::Prefs>,
    /// The "Playback engine" setting: VOD goes to engine B only when this is on.
    pub prefer_feed: bool,
    /// A speed engine B refused, played again on the system player: "Audio delay" (which only
    /// engine B applies) does not keep the video on engine B then, or the restart would land on
    /// engine B again and loop (#62).
    pub speed_on_system: bool,
    feed: crate::feed::FeedPlayer,
    /// A resolved video the worker hands to engine B (started on the main thread in `tick`).
    handoff: Arc<Mutex<Option<Handoff>>>,
    /// Bumped by every start / stop: a resolve worker whose number is no longer current belongs to
    /// a video that was left and must not touch the status, load a pipeline or hand off.
    gen: Arc<std::sync::atomic::AtomicU64>,
    /// The playback stopped last had failed on a refused stream (HTTP 403 / 410).
    refused: bool,
    /// The "Same volume for every video" setting (applied in `tick`).
    pub same_volume: bool,
    leveller: crate::loudness::Leveller,
}

/// A worker's result goes into `slot` only while its start is still the current one (`live`),
/// checked with the slot held: `stop` bumps the number before it empties the slot, so a worker
/// left behind either finds the number moved on, or what it put there is taken out by that
/// stop. Checked before taking the slot, it could pass, wait for the slot while a stop and the
/// next start's worker went by, and then write over the newer result.
#[cfg_attr(windows, allow(dead_code))]
fn publish<T>(slot: &Mutex<Option<T>>, live: &dyn Fn() -> bool, v: T) -> bool {
    let mut s = slot.lock().unwrap();
    if !live() {
        return false;
    }
    *s = Some(v);
    true
}

/// Engine A's manifests of earlier starts (`play-N.mpd`, `live-N.m3u8`; each start writes its
/// own, so a worker left behind cannot write over the one a newer start is loading, and the
/// one-name files of earlier versions). Main thread, once the pipeline before is told to go.
#[cfg(not(windows))]
fn remove_manifests() {
    for e in std::fs::read_dir("/tmp/ytnative").into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let ours = |stem: &str, ext: &str| name.strip_prefix(stem).and_then(|r| r.strip_suffix(ext)).is_some_and(|n| n.is_empty() || n.strip_prefix('-').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())));
        if ours("play", ".mpd") || ours("live", ".m3u8") {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

#[cfg(not(windows))]
struct Handoff {
    gen: u64,
    session: Arc<Mutex<Option<yt_core::session::Session>>>,
    video_id: String,
    resolved: yt_core::streams::Resolved,
    start_ms: Option<u64>,
}

/// Engine B takes live streams (LG's HLS player stalls on YouTube's split-audio live playlists)
/// and, when preferred, videos whose best format is above 1080p or not H.264. On webOS 4 (`acb`)
/// it takes everything it can play: engine A has no video plane there. On webOS TV Lite (LG's
/// budget sets, other brands') too: the system player there stops loading the video after a few seconds while
/// it still reports playing (#56).
#[cfg(not(windows))]
fn wants_feed(resolved: &yt_core::streams::Resolved, prefs: &crate::feed::Prefs, prefer: bool, for_speed: bool, acb: bool) -> bool {
    let Some(why) = feed_reason(resolved, prefs, prefer, for_speed, acb) else { return false };
    crate::log(&format!("player: engine B because of: {why}"));
    true
}

/// Why engine B takes this video (None: engine A plays it).
#[cfg(not(windows))]
fn feed_reason(resolved: &yt_core::streams::Resolved, prefs: &crate::feed::Prefs, prefer: bool, for_speed: bool, acb: bool) -> Option<&'static str> {
    if !crate::feed::FeedPlayer::available() {
        return None;
    }
    let delay = !for_speed && crate::settings::AUDIO_DELAY_MS.load(std::sync::atomic::Ordering::Relaxed) != 0;
    // Why engine B takes it, for the log: a problem report then shows which rule did (#62).
    let why = match crate::feed::FeedPlayer::choose(resolved, prefs) {
        Some(_) if acb => "webOS 4",
        Some(_) if resolved.is_live => "live",
        Some(_) if tv_lite() => "webOS TV Lite",
        // "Audio delay" is applied by engine B only: it takes every video it can play then,
        // whatever the engine setting (the system player has no way to shift the sound), except
        // for a speed engine B refused: the speed wins.
        Some(_) if delay => "audio delay",
        // Fast video start: the ring's URLs are cut off about half a minute in, and only engine B
        // moves on to the TV client's without a pause (engine A would have to start again).
        Some(_) if prefer && !for_speed && yt_core::streams::fast_start() && !yt_core::streams::from_tv_client(resolved) => "fast video start",
        Some(c) if prefer && (c.video_codec != crate::feed::VideoCodec::H264 || c.video["height"].as_u64().unwrap_or(0) > 1080) => "engine setting",
        _ => return None,
    };
    Some(why)
}

/// webOS TV Lite, on LG's budget sets (#62) and other brands' (JVC and others): `webos_name` in nyx's
/// os_info is "webOS TV Lite" there and "webOS TV" on LG's own sets.
#[cfg(not(windows))]
pub(crate) fn tv_lite() -> bool {
    lite_name(&plx_platform::tv::device::info().name)
}

#[cfg_attr(windows, allow(dead_code))]
fn lite_name(name: &str) -> bool {
    name.to_ascii_lowercase().contains("lite")
}

#[cfg(not(windows))]
impl Player {
    pub fn new() -> Self {
        Player {
            status: Default::default(),
            window: None,
            acb: false,
            media_id: Default::default(),
            luna: None,
            feed_prefs: None,
            prefer_feed: false,
            speed_on_system: false,
            feed: crate::feed::FeedPlayer::new(),
            handoff: Default::default(),
            gen: Default::default(),
            refused: false,
            same_volume: true,
            leveller: Default::default(),
        }
    }

    /// A playback session (and its video window, or on webOS 4 its ACB plane) exists.
    pub fn active(&self) -> bool {
        self.window.is_some() || self.acb
    }

    fn bus(&mut self) -> Option<&'static Luna> {
        if self.luna.is_none() {
            match Luna::shared(plx_base::paths::app_id()) {
                Ok(l) => self.luna = Some(l),
                Err(e) => crate::log(&format!("player: LS2 unavailable: {e}")),
            }
        }
        self.luna
    }

    /// Main thread. Starts playback of `video_id`; `session` resolves streams on the worker.
    pub fn start(
        &mut self,
        video_id: String,
        session: Arc<Mutex<Option<yt_core::session::Session>>>,
        prefs: yt_core::streams::Prefs,
        extras: ExtrasPrefs,
        start_ms: Option<u64>,
    ) {
        self.stop();
        // Noted by `stop`: a restart has usually stopped the failed playback before it gets here.
        let refused = std::mem::take(&mut self.refused);
        #[cfg(not(windows))]
        remove_manifests();
        if refused {
            // Reset on the worker: the session lock can be held across a network call.
            crate::log("player: the last video's stream was refused; starting from a fresh session, TV client first");
            yt_core::streams::prefer_tv_client_once();
        }
        let my_gen = self.gen.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        let gen = self.gen.clone();
        // The video is known from the start (the phone's queue updates, history, a restart of the
        // same video compare against it), not only once it is resolved.
        // The same video again (a restart after the TV took the decoder, another quality): what
        // the page shows of it (title, channel, length, its info) stays while it resolves, not
        // blank until it loads again.
        let mut st = self.status.lock().unwrap();
        let fresh = Status { phase: Phase::Resolving, rate: 1.0, video_id: video_id.clone(), ..Default::default() };
        *st = if st.video_id == video_id {
            let kept = std::mem::take(&mut *st);
            Status { extras: kept.extras, channel_id: kept.channel_id, title: kept.title, author: kept.author, duration_ms: kept.duration_ms, ..fresh }
        } else {
            fresh
        };
        drop(st);
        // 2019 Realtek TVs whose jail lacks /dev/rtkmem: the video path would abort the app.
        #[cfg(not(windows))]
        if let Some(why) = crate::jail::blocks_video() {
            self.fail(&why);
            return;
        }
        let window_id = match sdl_sym::<CreateFn>("SDL_webOSCreateExportedWindow") {
            Some(create) => {
                let wid = unsafe { create(0) };
                if wid.is_null() {
                    self.fail("could not create the video window");
                    return;
                }
                let wid = unsafe { CStr::from_ptr(wid) }.to_owned();
                if let Some(set) = sdl_sym::<SetFn>("SDL_webOSSetExportedWindow") {
                    let mut src = SdlRect { x: 0, y: 0, w: 1920, h: 1080 };
                    let mut dst = SdlRect { x: 0, y: 0, w: 1920, h: 1080 };
                    unsafe { set(wid.as_ptr(), &mut src, &mut dst) };
                }
                let window_id = wid.to_string_lossy().into_owned();
                self.window = Some(wid);
                crate::textin::video_window(true);
                Some(window_id)
            }
            None => {
                crate::vplane::boot(); // normally done after the first frame; a launch link can be quicker
                if !crate::vplane::feed() {
                    self.fail(if crate::vplane::acb() { "webOS 4: the video plane (ACB) did not initialize" } else { "no SDL exported-window support on this TV" });
                    return;
                }
                // webOS 4: engine A's ACB bind is not ported, so its picture would be black.
                if !self.prefer_feed {
                    crate::log("player: webOS 4: the system player has no video plane here; 'Playback engine = system' plays on engine B");
                }
                crate::log("player: webOS 4 video plane: ACB (no SDL exported window); engine B");
                self.acb = true;
                None
            }
        };
        let Some(luna) = self.bus() else {
            self.fail("media bus unavailable");
            return;
        };
        let (status, media_id) = (self.status.clone(), self.media_id.clone());
        let feed = self.feed_prefs.clone().map(|p| (p, self.prefer_feed, self.speed_on_system, self.handoff.clone()));
        let spawned = plx_base::task::spawn("play", move || {
            let live = || gen.load(std::sync::atomic::Ordering::SeqCst) == my_gen;
            if refused {
                *session.lock().unwrap() = None;
            }
            match run(luna, &video_id, window_id.as_deref(), &session, &status, &media_id, prefs, start_ms, feed, &live, my_gen) {
                Ok(true) => {
                    if extras.history {
                        let (v, s2, st2, g2) = (video_id.clone(), session.clone(), status.clone(), gen.clone());
                        let _ = plx_base::task::spawn("track", move || track_history(&v, &s2, &st2, &g2, my_gen));
                    }
                    load_extras(&video_id, &session, &status, &extras)
                }
                Ok(false) => crate::log(&format!("player: {video_id} was left while starting; dropped")),
                Err(e) => {
                    crate::log(&format!("player: {e:#}"));
                    crate::log(&format!("player: clients: {}", yt_core::streams::last_failure()));
                    let mut s = status.lock().unwrap();
                    if live() {
                        s.phase = Phase::Failed(format!("{e:#}"));
                    }
                }
            }
            plx_machine::present::wake_from_worker();
        });
        if spawned.is_none() {
            self.fail("could not start the player thread");
        }
    }

    /// Main thread, every frame: starts a handed-off engine B session, drives engine B (and keeps
    /// the webOS 4 plane owner pumped while a binding or its release is outstanding).
    pub fn tick(&mut self) {
        let h = self.handoff.lock().unwrap().take();
        let h = h.filter(|h| h.gen == self.gen.load(std::sync::atomic::Ordering::SeqCst));
        if let Some(h) = h {
            let prefs = self.feed_prefs.clone().unwrap_or_else(|| crate::feed::Prefs::new(2160, crate::feed::VideoCodec::Vp9));
            self.feed.status = self.status.clone();
            let wid = self.window.as_ref().map(|w| w.to_string_lossy().into_owned());
            // The ring's URLs may be refused partway (YouTube cuts many videos off after about a
            // minute, 2026-12): the TV client's, which play to the end, are prepared in the
            // background a little after the start, so the move to them is only a URL swap.
            let reserve: Arc<Mutex<Reserve>> = Arc::new(Mutex::new(Reserve::None));
            // Not `hls`: the ring (visionos) gives an HLS manifest for ordinary videos too.
            let live = h.resolved.is_live || h.resolved.dash_live.is_some();
            let started = std::time::Instant::now();
            let from_tv = yt_core::streams::from_tv_client(&h.resolved);
            crate::log(&format!("player: {}: from the {:?} client{}", h.video_id, h.resolved.client, if live { " (live)".to_string() } else if from_tv { match yt_core::streams::ring_passed_over() { w if w.is_empty() => "; no reserve needed".to_string(), w => format!("; no reserve needed; the others: {w}") } } else { String::new() }));
            if !live && !from_tv {
                // A resume past the ring's cutoff is refused at once: no head start for it then.
                let delay = if h.start_ms.unwrap_or(0) > 0 { 0 } else { 1500 };
                prepare_tv_reserve(h.video_id.clone(), h.gen, self.gen.clone(), reserve.clone(), started, delay);
            }
            let (sess, vid, status) = (h.session.clone(), h.video_id.clone(), self.status.clone());
            // Still this playback: a refresh may take long, and another video start meanwhile.
            let (gen, my_gen) = (self.gen.clone(), h.gen);
            let mine = move || gen.load(std::sync::atomic::Ordering::SeqCst) == my_gen;
            let refresh = crate::feed::source::refresher(move || {
                let at = started.elapsed().as_millis();
                // Still being prepared: waited for (a second resolve beside it would be slower).
                let wait = std::time::Instant::now();
                while matches!(*reserve.lock().unwrap(), Reserve::Pending) && wait.elapsed() < std::time::Duration::from_secs(20) {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                if let Reserve::Ready(r) = std::mem::replace(&mut *reserve.lock().unwrap(), Reserve::None) {
                    crate::log(&format!("player: {vid}: stream URL refused at {at} ms; moving on to the TV client's prepared URLs (waited {} ms)", wait.elapsed().as_millis()));
                    return Some(*r);
                }
                crate::log(&format!("player: {vid}: stream URL refused at {at} ms; resolving again through the TV client"));
                {
                    let mut s = status.lock().unwrap();
                    if !mine() {
                        return None;
                    }
                    s.switching_source = true;
                }
                plx_machine::present::wake_from_worker();
                let fresh = yt_core::session::Session::new().and_then(|mut s| {
                    let r = s.resolve_tv(&vid).or_else(|e| {
                        crate::log(&format!("player: TV client: {e:#}; trying the others"));
                        s.resolve(&vid)
                    });
                    r.map(|r| (s, r))
                });
                {
                    let mut s = status.lock().unwrap();
                    if !mine() {
                        return None;
                    }
                    s.switching_source = false;
                }
                match fresh {
                    Ok((s, r)) => {
                        *sess.lock().unwrap() = Some(s);
                        Some(r)
                    }
                    Err(e) => {
                        crate::log(&format!("player: re-resolve failed: {e:#}"));
                        None
                    }
                }
            });
            if let Err(e) = self.feed.start(h.video_id, h.resolved, prefs, wid, h.start_ms, Some(refresh)) {
                self.fail(&format!("engine B: {e:#}"));
            }
        }
        if self.feed.active() {
            self.feed.tick();
        }
        self.level_volume();
        crate::vplane::tick();
    }

    /// Sets the playing pipeline's volume from the video's loudness (once per pipeline, and again
    /// when the option changes).
    fn level_volume(&mut self) {
        let gen = self.gen.load(std::sync::atomic::Ordering::SeqCst);
        let mid = self.media_id.lock().unwrap().clone();
        let pipeline = if self.feed.active() { Some((gen, 'B')) } else { mid.as_ref().map(|_| (gen, 'A')) };
        let loudness = self.status.lock().unwrap().loudness_db;
        let Some(volume) = self.leveller.step(pipeline, self.same_volume, loudness) else { return };
        crate::log(&format!("player: loudness {:.1} dB -> volume {volume}", loudness.unwrap_or(0.0)));
        if self.feed.active() {
            self.feed.set_volume(volume);
        } else if let (Some(luna), Some(mid)) = (self.luna, mid) {
            let payload = format!(r#"{{"mediaId":{},"volume":{volume}}}"#, json_str(&mid));
            let _ = plx_base::task::spawn("media", move || {
                let r = luna.call("luna://com.webos.media/setVolume", &payload);
                crate::log(&format!("player: setVolume -> {r}"));
            });
        }
    }

    fn fail(&mut self, why: &str) {
        crate::log(&format!("player: {why}"));
        self.status.lock().unwrap().phase = Phase::Failed(why.to_string());
    }

    /// Pauses whatever plays (nothing when it is already paused): the app went to the background.
    /// Engine B's pipeline keeps running behind another app otherwise, unseen, and a video that
    /// reached its end there started the next one (and a SponsorBlock skip ran it to the end).
    pub fn pause(&mut self) {
        if self.feed.active() {
            return self.feed.pause();
        }
        let Some(luna) = self.luna else { return };
        let Some(mid) = self.media_id.lock().unwrap().clone() else { return };
        self.status.lock().unwrap().pause_asked = true;
        let payload = format!(r#"{{"mediaId":{}}}"#, json_str(&mid));
        let _ = plx_base::task::spawn("media", move || {
            luna.call("luna://com.webos.media/pause", &payload);
        });
    }

    /// Plays a paused video on (nothing when it is not paused): the app is back in front with
    /// the video it paused for the background in the mini player.
    pub fn resume(&mut self) {
        if self.status.lock().unwrap().phase != Phase::Paused {
            return;
        }
        if self.feed.active() {
            return self.feed.resume();
        }
        self.toggle_pause();
    }

    pub fn toggle_pause(&mut self) {
        if self.feed.active() {
            return self.feed.toggle_pause();
        }
        let Some(luna) = self.luna else { return };
        let Some(mid) = self.media_id.lock().unwrap().clone() else { return };
        let paused = {
            let mut s = self.status.lock().unwrap();
            let paused = s.phase == Phase::Paused;
            s.pause_asked = !paused;
            paused
        };
        let method = if paused { "play" } else { "pause" };
        let payload = format!(r#"{{"mediaId":{}}}"#, json_str(&mid));
        let _ = plx_base::task::spawn("media", move || {
            luna.call(&format!("luna://com.webos.media/{method}"), &payload);
        });
    }

    pub fn seek_to(&mut self, to_ms: u64) {
        if self.feed.active() {
            return self.feed.seek_to(to_ms);
        }
        let pos = self.status.lock().unwrap().position_ms as i64;
        self.seek_by(to_ms as i64 - pos);
    }

    /// Places the video into `r` = `[x, y, w, h]` on the 1920x1080 screen (`None`: full screen).
    /// Same call and source rectangle as the full-screen placement at start, only the destination
    /// changes (both engines render into this window). Back on the full screen the picture
    /// has the fit chosen for it again (Fill and Zoom crop the source, which a smaller
    /// rectangle shows whole).
    pub fn set_video_rect(&mut self, r: Option<[i32; 4]>) {
        if r.is_none() && !self.acb {
            // (The crop is cut from the picture's size: not before that is known.)
            let (zoom, sized) = {
                let s = self.status.lock().unwrap();
                (s.zoom, s.width > 0 && s.height > 0)
            };
            if zoom != Zoom::Fit && sized {
                return self.set_zoom(zoom);
            }
        }
        let Some(win) = &self.window else { return };
        let Some(set) = sdl_sym::<SetFn>("SDL_webOSSetExportedWindow") else { return };
        let [x, y, w, h] = r.unwrap_or([0, 0, 1920, 1080]);
        let mut src = SdlRect { x: 0, y: 0, w: 1920, h: 1080 };
        let mut dst = SdlRect { x, y, w, h };
        let ok = unsafe { set(win.as_ptr(), &mut src, &mut dst) };
        // Called on every frame of the mini player's shrinking, growing and dragging: only a
        // refusal is worth a line.
        if ok == 0 {
            crate::log(&format!("player: video rect {x},{y} {w}x{h} refused"));
        }
    }

    /// Whether the picture can be cropped (not on webOS 4's ACB plane).
    pub fn can_zoom(&self) -> bool {
        !self.acb
    }

    /// Picture fit: re-places the exported window with a cropped source rectangle.
    pub fn set_zoom(&mut self, zoom: Zoom) {
        if self.acb {
            // webOS 4: the ACB plane stays full screen (setCustomDisplayWindow is not mapped), so
            // the setting would show a fit the picture does not have.
            crate::log(&format!("player: zoom {zoom:?} not available on webOS 4"));
            return;
        }
        let (w, h) = {
            let mut s = self.status.lock().unwrap();
            s.zoom = zoom;
            (s.width.max(1) as c_int, s.height.max(1) as c_int)
        };
        let Some(win) = &self.window else { return };
        let Some(set) = sdl_sym::<SetFn>("SDL_webOSSetExportedWindow") else { return };
        let [x, y, cw, ch] = zoom_crop(zoom, w, h);
        let mut org = SdlRect { x: 0, y: 0, w, h };
        let mut src = SdlRect { x, y, w: cw, h: ch };
        let mut dst = SdlRect { x: 0, y: 0, w: 1920, h: 1080 };
        // `SDL_webOSSetExportedWindow` places the whole picture and ends a crop (webOS ignores a
        // partial source there); a crop has its own call (#83).
        let r = match sdl_sym::<CropFn>("SDL_webOSExportedSetCropRegion").filter(|_| (cw, ch) != (w, h)) {
            Some(crop) => unsafe { crop(win.as_ptr(), &mut org, &mut src, &mut dst) },
            None => unsafe { set(win.as_ptr(), &mut org, &mut dst) },
        };
        crate::log(&format!("player: zoom {zoom:?} {cw}x{ch} of {w}x{h} -> {r}"));
    }

    /// Playback speed (0.25..`MAX_SPEED`, the speeds offered) through uMediaServer's setPlayRate.
    pub fn set_rate(&mut self, rate: f32) {
        let rate = rate.clamp(0.25, crate::settings::MAX_SPEED);
        if self.feed.active() {
            self.feed.set_rate(rate);
            return;
        }
        let Some(luna) = self.luna else { return };
        let Some(mid) = self.media_id.lock().unwrap().clone() else { return };
        self.status.lock().unwrap().rate = rate;
        let payload = format!(r#"{{"mediaId":{},"playRate":{rate},"audioOutput":true}}"#, json_str(&mid));
        let _ = plx_base::task::spawn("media", move || {
            let r = luna.call("luna://com.webos.media/setPlayRate", &payload);
            crate::log(&format!("player: setPlayRate -> {r}"));
        });
    }

    pub fn seek_by(&mut self, delta_ms: i64) {
        if self.feed.active() {
            return self.feed.seek_by(delta_ms);
        }
        let Some(luna) = self.luna else { return };
        let Some(mid) = self.media_id.lock().unwrap().clone() else { return };
        // No duration (a live stream on engine A): no upper clamp, or every seek would go to 0.
        let clamp = |to: i64, dur: i64| if dur > 0 { to.clamp(0, (dur - 1000).max(0)) } else { to.max(0) };
        let (pos, dur) = {
            let mut s = self.status.lock().unwrap();
            let to = clamp(s.position_ms as i64 + delta_ms, s.duration_ms as i64);
            let before = s.position_ms as i64;
            s.begin_seek(to as u64); // shown at once; the player's reports take over once it is there
            (before, s.duration_ms as i64)
        };
        let to = clamp(pos + delta_ms, dur);
        let payload = format!(r#"{{"mediaId":{},"position":{to}}}"#, json_str(&mid));
        let _ = plx_base::task::spawn("media", move || {
            luna.call("luna://com.webos.media/seek", &payload);
        });
    }

    /// Main thread. Unloads the pipeline (if any) and destroys the video window.
    pub fn stop(&mut self) {
        self.refused |= matches!(&self.status.lock().unwrap().phase, Phase::Failed(e) if e.contains("HTTP 403") || e.contains("HTTP 410"));
        self.gen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.handoff.lock().unwrap().take();
        if self.feed.active() {
            // Engine B unloads first: the window it renders into is ours.
            self.feed.stop();
        }
        let mid = self.media_id.lock().unwrap().take();
        if let (Some(luna), Some(mid)) = (self.luna, mid) {
            // Synchronous on purpose: the window must outlive the pipeline that renders into it.
            let r = luna.call("luna://com.webos.media/unload", &format!(r#"{{"mediaId":{}}}"#, json_str(&mid)));
            let s = self.status.lock().unwrap();
            crate::log(&format!("player: unload at {} of {} ms -> {r}", s.position_ms, s.duration_ms));
        }
        if let Some(w) = self.window.take() {
            if let Some(destroy) = sdl_sym::<DestroyFn>("SDL_webOSDestroyExportedWindow") {
                unsafe { destroy(w.as_ptr()) };
            }
            crate::textin::video_window(false);
        }
        self.acb = false;
        self.status.lock().unwrap().phase = Phase::Idle;
    }
}

#[cfg(not(windows))]
fn json_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

/// Worker: resolve, write the manifest, load, subscribe, foreground, play.
#[cfg(not(windows))]
fn run(
    luna: &'static Luna,
    video_id: &str,
    window_id: Option<&str>,
    session: &Arc<Mutex<Option<yt_core::session::Session>>>,
    status: &Arc<Mutex<Status>>,
    media_id: &Arc<Mutex<Option<String>>>,
    prefs: yt_core::streams::Prefs,
    start_ms: Option<u64>,
    feed: Option<(crate::feed::Prefs, bool, bool, Arc<Mutex<Option<Handoff>>>)>,
    live: &dyn Fn() -> bool,
    gen: u64,
) -> anyhow::Result<bool> {
    let asked = std::time::Instant::now();
    let resolved = {
        let mut g = session.lock().unwrap();
        crate::host::take_reset(&mut g);
        if g.is_none() {
            *g = Some(yt_core::session::Session::new()?);
        }
        // Fast video start: the ring's URLs are refused past about the first half minute, so a
        // resume beyond it would only wait for the TV client's after them.
        // The same for a video engine A will play: it cannot move on to other URLs, so the ring's
        // would only cost it a second request (below) or a restart.
        let system_player = prefs.audio_only
            || feed.as_ref().map_or(true, |(_, prefer, for_speed, _)| {
                let delay = crate::settings::AUDIO_DELAY_MS.load(std::sync::atomic::Ordering::Relaxed) != 0;
                *for_speed || !crate::feed::FeedPlayer::available() || !(*prefer || window_id.is_none() || delay || tv_lite())
            });
        if start_ms.unwrap_or(0) > RING_RESUME_LIMIT_MS || system_player {
            yt_core::streams::prefer_tv_client_once();
        }
        match g.as_mut().unwrap().resolve(video_id) {
            // Signed out, the visitor kept between starts (#69) can be answered with a bot check
            // on every video after a while (#70): once, a new visitor is tried.
            Err(e) if format!("{e:#}").contains("not a bot") && !g.as_ref().unwrap().signed_in() => {
                crate::log(&format!("player: {video_id}: bot check for this visitor; trying again as a new one"));
                yt_core::bootstrap::forget_visitor();
                *g = Some(yt_core::session::Session::new()?);
                g.as_mut().unwrap().resolve(video_id)?
            }
            r => r?,
        }
    };
    crate::log(&format!("player: {video_id}: streams after {} ms", asked.elapsed().as_millis()));
    // Fast video start on engine A: it cannot move on to other URLs when the ring's are refused
    // (about half a minute in), only start the video again. So a video it will play is asked
    // from the TV client before it starts; the ring's answer stays if the TV client has none.
    // A live stream too, on either engine: YouTube refuses the ring's live URLs as well, a few
    // segments in (2026-12-17), and a live stream has no TV-client wait to save.
    let for_feed = !(prefs.audio_only && !resolved.is_live && resolved.audio_mpd(&prefs).is_some())
        && feed.as_ref().is_some_and(|(fp, prefer, for_speed, _)| feed_reason(&resolved, fp, *prefer, *for_speed, window_id.is_none()).is_some());
    let resolved = if (resolved.is_live || !for_feed)
        && yt_core::streams::fast_start()
        && !yt_core::streams::from_tv_client(&resolved)
        && start_ms.unwrap_or(0) <= RING_RESUME_LIMIT_MS
    {
        if !live() {
            return Ok(false);
        }
        let again = session.lock().unwrap().as_mut().map(|s| s.resolve_tv(video_id));
        match again {
            Some(Ok(r)) => {
                let what = if resolved.is_live { "the live stream" } else { "the system player" };
                crate::log(&format!("player: {video_id}: for {what}, from the TV client (its URLs are not cut off)"));
                r
            }
            _ => {
                let what = if resolved.is_live { "the live stream" } else { "the system player" };
                crate::log(&format!("player: {video_id}: for {what}, the TV client gave nothing; playing the {:?} client's", resolved.client));
                resolved
            }
        }
    } else {
        resolved
    };
    {
        // Checked under the status lock: a start or stop bumps the number before it resets the
        // status, so a worker left behind never writes into the next video's.
        let mut s = status.lock().unwrap();
        if !live() {
            return Ok(false);
        }
        s.title = resolved.title.clone();
        s.author = resolved.author.clone();
        s.duration_ms = resolved.length_secs * 1000;
        s.paid_promotion = resolved.raw.get("paidContentOverlay").is_some();
        s.age_restricted = resolved.age_restricted;
        // The track engine A's manifest plays (a dubbed track has a loudness of its own); a live
        // stream plays YouTube's HLS renditions, which the player response's figure describes.
        let audio = if resolved.is_live { None } else { resolved.manifest_audio(&prefs) };
        s.loudness_db = yt_core::loudness::loudness_db(&resolved.raw, audio);
        // Where it will start, so a BACK before the first position event saves this, not 0.
        s.position_ms = start_ms.unwrap_or(0);
    }
    {
        let mut s = status.lock().unwrap();
        if !live() {
            return Ok(false);
        }
        // Loading only together with the caption tracks etc. below: the frame loop loads captions
        // as soon as it sees a video past Resolving.
        s.phase = Phase::Loading;
        s.video_id = video_id.to_string();
        s.channel_id = resolved.channel_id.clone();
        s.storyboard = resolved.storyboard_spec.clone();
        s.captions = resolved.captions.clone();
        s.audio_tracks = resolved.audio_tracks();
        s.audio_track = prefs.audio_track.clone().or_else(|| prefs.audio_language.as_deref().and_then(|l| resolved.audio_track_for(l)));
        s.qualities = resolved.video_qualities();
        s.quality_hint = resolved
            .adaptive
            .iter()
            .filter(|f| f["mimeType"].as_str().is_some_and(|m| m.starts_with("video/")))
            .map(yt_core::mpd::rung) // a vertical video's 1080x1920 is 1080p
            .filter(|h| *h > 0 && *h <= prefs.max_height)
            .max()
            .unwrap_or(0) as u32;
    }
    // Audio only: engine A plays a manifest without video (any TV, any video codec); only a stream
    // it cannot play that way (live, no AAC) goes on as usual.
    let audio_mpd = if prefs.audio_only && !resolved.is_live { resolved.audio_mpd(&prefs) } else { None };
    if let Some((fp, prefer, for_speed, slot)) = feed.filter(|_| audio_mpd.is_none()) {
        if wants_feed(&resolved, &fp, prefer, for_speed, window_id.is_none()) {
            crate::log("player: handing the video to engine B (Feed)");
            if !publish(&slot, live, Handoff { gen, session: session.clone(), video_id: video_id.to_string(), resolved, start_ms }) {
                return Ok(false);
            }
            plx_machine::present::wake_from_worker();
            // Let the main thread start it before the extras land in the shared status.
            for _ in 0..60 {
                if slot.lock().unwrap().is_none() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            return Ok(true);
        }
    }
    // webOS 4 (no exported window): engine A would play sound over a black screen, which is all
    // audio only asks of it.
    let window_id = match window_id {
        Some(w) => Some(w),
        None if audio_mpd.is_some() => None,
        None => anyhow::bail!(if crate::feed::FeedPlayer::available() {
            "webOS 4: this video has no stream engine B can play"
        } else {
            "webOS 4: engine B (Starfish) is not available, and the system player has no video plane here"
        }),
    };
    std::fs::create_dir_all("/tmp/ytnative")?;
    // Live: the HLS master reduced to H.264 renditions (DASH-from-formats only works for VOD).
    // Needs TV validation: LG's hlsdemux2 stalled on YouTube's VOD TS playlists in early tests.
    // What the panel shows of engine A's choice, written only while this start is still the
    // current one (a worker left behind must not write into the next video's status).
    let set_formats = |f: crate::video_details::Formats| -> bool {
        let mut s = status.lock().unwrap();
        if !live() {
            return false;
        }
        s.details.formats = Arc::new(f);
        true
    };
    let path = if let Some(mpd) = audio_mpd {
        if !set_formats(crate::video_details::Formats::from_mpd(crate::video_details::Engine::System, &mpd)) {
            return Ok(false);
        }
        let path = format!("/tmp/ytnative/play-{gen}.mpd");
        std::fs::write(&path, mpd)?;
        crate::log("player: audio only (a manifest without video)");
        path
    } else if resolved.is_live || resolved.adaptive.iter().all(|f| f["initRange"].is_null()) {
        let http = yt_core::net::builder().timeout(std::time::Duration::from_secs(15)).build()?;
        let mut master = resolved.hls_master(&http, prefs.max_height)?;
        // Audio only: YouTube's HLS renditions carry video, so the shortest one.
        if prefs.audio_only {
            if let Some(h) = yt_core::streams::hls_lowest_height(&master) {
                master = yt_core::streams::filter_hls(&master, h);
            }
        }
        // Checked before the write: the fetch above can take seconds, and a worker left behind
        // must not overwrite the playlist a newer start has loaded.
        if !set_formats(crate::video_details::Formats { engine: crate::video_details::Engine::System, ..Default::default() }) {
            return Ok(false);
        }
        let path = format!("/tmp/ytnative/live-{gen}.m3u8");
        std::fs::write(&path, master)?;
        crate::log("player: live stream via HLS");
        path
    } else {
        let mpd = resolved.mpd(prefs).ok_or_else(|| anyhow::anyhow!("no H.264 streams for this video"))?;
        if !set_formats(crate::video_details::Formats::from_mpd(crate::video_details::Engine::System, &mpd)) {
            return Ok(false);
        }
        let path = format!("/tmp/ytnative/play-{gen}.mpd");
        std::fs::write(&path, mpd)?;
        path
    };

    if !live() {
        return Ok(false);
    }
    let app_id = plx_base::paths::app_id();
    let window = window_id.map_or(String::new(), |w| format!(r#","windowId":{}"#, json_str(w)));
    let load = format!(r#"{{"uri":"file://{path}","type":"media","payload":{{"option":{{"appId":{}{window}}}}}}}"#, json_str(app_id));
    let r = luna.call("luna://com.webos.media/load", &load);
    crate::log(&format!("player: load -> {r}"));
    let v: serde_json::Value = serde_json::from_str(&r).unwrap_or_default();
    let mid = v["mediaId"].as_str().ok_or_else(|| anyhow::anyhow!("media service refused the load: {r}"))?.to_string();
    {
        // Under the lock `stop` takes the media id with (after bumping the number): either it
        // finds this id and unloads it, or this sees the new number and unloads it here.
        let mut g = media_id.lock().unwrap();
        if !live() {
            // Left while loading: this pipeline is nobody's; unload it here.
            drop(g);
            luna.call("luna://com.webos.media/unload", &format!(r#"{{"mediaId":{}}}"#, json_str(&mid)));
            return Ok(false);
        }
        *g = Some(mid.clone());
    }

    let (st, current, me) = (status.clone(), media_id.clone(), mid.clone());
    luna.subscribe("luna://com.webos.media/subscribe", &format!(r#"{{"mediaId":{},"subscribe":true}}"#, json_str(&mid)), move |msg| {
        // Late events of an unloaded pipeline must not touch the next video's status.
        if current.lock().unwrap().as_deref() == Some(me.as_str()) {
            on_event(&st, msg);
        }
    });
    luna.call("luna://com.webos.media/notifyForeground", &format!(r#"{{"connectionId":{}}}"#, json_str(&mid)));
    let r = luna.call("luna://com.webos.media/play", &format!(r#"{{"mediaId":{}}}"#, json_str(&mid)));
    crate::log(&format!("player: play -> {r}"));
    if let Some(ms) = start_ms.filter(|ms| *ms > 2000) {
        // A seek sent right after play is answered "No Error" and ignored (the C3 started a
        // resumed video from 0:00): wait until the pipeline plays, then seek, and once more if
        // the position did not move there.
        {
            let mut s = status.lock().unwrap();
            if !live() {
                return Ok(false); // the status is the next video's by now
            }
            s.start_seek = Some((ms, std::time::Instant::now() + std::time::Duration::from_secs(25)));
        }
        let seek = |why: &str| {
            let r = luna.call("luna://com.webos.media/seek", &format!(r#"{{"mediaId":{},"position":{ms}}}"#, json_str(&mid)));
            crate::log(&format!("player: start at {ms} ms ({why}) -> {r}"));
        };
        // The status already holds `ms` (set above for a BACK before the first position event),
        // so only a position the pipeline reported, one away from it, tells that it plays: a
        // test for any position sent the seek at once, and the C3 started from 0:00 (#43).
        let playing = || {
            let s = status.lock().unwrap();
            s.phase == Phase::Playing || s.position_ms != ms
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while live() && !playing() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        if !live() {
            return Ok(false);
        }
        seek("playing");
        std::thread::sleep(std::time::Duration::from_secs(2));
        // Still exactly `ms`: no position reported yet; wait a little longer for one.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while live() && status.lock().unwrap().position_ms == ms && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let at = status.lock().unwrap().position_ms;
        if live() && at + 5_000 < ms {
            seek("again");
        }
    }
    Ok(true)
}

/// Logs each kind of media event the first time it arrives in this run, so a problem report
/// shows what a TV's pipeline reports (webOS TV Lite sets froze after seconds with no error, #56).
#[cfg(not(windows))]
fn log_event_kind(v: &serde_json::Value) {
    static SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let Some(obj) = v.as_object() else { return };
    let mut seen = SEEN.lock().unwrap();
    for k in obj.keys().filter(|k| !matches!(k.as_str(), "returnValue" | "mediaId" | "subscribed")) {
        if seen.len() < 40 && !seen.contains(k) {
            seen.push(k.clone());
            crate::log(&format!("player: event {k}"));
        }
    }
}

#[cfg(not(windows))]
fn on_event(status: &Mutex<Status>, msg: &str) {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(msg) else { return };
    log_event_kind(&v);
    let mut s = status.lock().unwrap();
    for (key, what) in [("bufferingStart", "buffering"), ("bufferingEnd", "buffered")] {
        if v.get(key).is_some() {
            crate::log(&format!("player: {what} at {} ms", s.position_ms));
        }
    }
    if let Some(t) = v["currentTime"]["currentTime"].as_u64() {
        s.report_position(t);
    } else if v.get("playing").is_some() {
        s.report_playing();
    } else if v.get("paused").is_some() {
        s.report_paused();
    } else if v.get("endOfStream").is_some() {
        s.phase = Phase::Ended;
    } else if let Some(vi) = v.get("videoInfo") {
        s.width = vi["width"].as_u64().unwrap_or(0) as u32;
        s.height = vi["height"].as_u64().unwrap_or(0) as u32;
        s.fps = vi["frameRate"].as_f64().unwrap_or(0.0) as u32;
        crate::log(&format!("player: video {}x{}@{}", s.width, s.height, s.fps));
    } else if let Some(d) = v["sourceInfo"]["programInfo"][0]["duration"].as_u64() {
        s.duration_ms = d;
    } else if let Some(end) = v["bufferRange"]["endTime"].as_u64() {
        // For "Video details". Taken as milliseconds like currentTime; a reach behind the
        // playhead (another unit, or nothing buffered) reads unknown.
        s.details.buffered_ms = end.checked_sub(s.position_ms).filter(|_| end > 0);
        return; // nothing on screen changes until the panel's next refresh
    } else if let Some(e) = v.get("error") {
        crate::log(&format!("player: media error {e}"));
        s.phase = Phase::Failed(e["errorText"].as_str().unwrap_or("playback error").to_string());
    } else {
        return;
    }
    drop(s);
    plx_machine::present::wake_from_worker();
}

/// Worker: reports playback to YouTube (watch history, resume position) on YouTube's own
/// schedule until this playback stops (`gen` moves on with every start / stop, so the same video
/// started again gets a tracker of its own instead of a second one).
#[cfg(not(windows))]
fn track_history(video_id: &str, session: &Mutex<Option<yt_core::session::Session>>, status: &Arc<Mutex<Status>>, gen: &std::sync::atomic::AtomicU64, my_gen: u64) {
    // Signed out the reports come from the signed-out TV client, whose call needs the player
    // script prepared: done here, outside the session lock, as it is slow the first time (#69).
    let unsigned = crate::host::with_session(session, |s| Ok((!s.signed_in()).then(|| (s.http.clone(), s.cfg.player_url.clone()))));
    if let Ok(Some((http, Some(url)))) = unsigned {
        let _ = yt_core::jsc::Player::load(&http, &url);
    }
    let mut t = match crate::host::with_session(session, |s| s.tracking_for(video_id)) {
        Ok(t) => t,
        Err(e) => {
            crate::log(&format!("history: no tracking for {video_id}: {e:#}"));
            return;
        }
    };
    let pos = |s: &Status| s.position_ms as f64 / 1000.0;
    // The reports are for the account the video was started with: another one signed in since
    // gets none of them.
    let account = || yt_core::accounts::current().ok().flatten().map(|a| a.id);
    let mine = account();
    // Nothing is reported for a video that never plays (left while loading, or failing on
    // engine B after the handoff): the history entry is made once it does.
    loop {
        let s = status.lock().unwrap();
        let current = gen.load(std::sync::atomic::Ordering::SeqCst) == my_gen && s.video_id == video_id;
        if !current || matches!(s.phase, Phase::Idle | Phase::Failed(_)) {
            return;
        }
        if matches!(s.phase, Phase::Playing | Phase::Ended) && !s.start_seek_pending() {
            break;
        }
        drop(s);
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    let start = pos(&status.lock().unwrap());
    if let Err(e) = crate::host::with_session(session, |s| s.report_start(&mut t, start)) {
        crate::log(&format!("history: start ping failed: {e:#}"));
    }
    let mut last = start;
    // Its end was reported; a seek back or a replay in place goes on from there.
    let mut ended = false;
    loop {
        let wait = t.next_flush_secs().max(5);
        for _ in 0..wait {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let s = status.lock().unwrap();
            let current = gen.load(std::sync::atomic::Ordering::SeqCst) == my_gen && s.video_id == video_id;
            let over = !current || matches!(s.phase, Phase::Idle | Phase::Failed(_));
            if over || s.phase == Phase::Ended {
                // (An idle or failed player's position is no longer the video's.)
                let end = if s.phase == Phase::Ended && current { pos(&s) } else { last };
                drop(s);
                if !ended && account() == mine {
                    let _ = crate::host::with_session(session, |se| se.report_end(&mut t, end));
                }
                if over {
                    return;
                }
                ended = true;
                last = end;
                continue;
            }
            let now = pos(&s);
            if ended {
                drop(s);
                ended = false;
                last = now;
                t.seeked(now);
                continue;
            }
            let rate = s.rate.max(1.0) as f64;
            drop(s);
            // A seek or a skip (a jump the second's playback cannot explain): what was watched up
            // to it is reported, and the watch time goes on from where it landed, so the skipped
            // part is not counted as watched.
            if (now > last + 2.0 * rate + 2.0 || now + 2.0 < last) && account() == mine {
                let _ = crate::host::with_session(session, |se| {
                    let r = se.report_progress(&mut t, last, true);
                    se.report_seek(&mut t, now);
                    r
                });
            }
            last = now;
        }
        if ended {
            continue;
        }
        if account() != mine {
            return;
        }
        let playing = status.lock().unwrap().phase == Phase::Playing;
        if let Err(e) = crate::host::with_session(session, |s| s.report_progress(&mut t, last, playing)) {
            crate::log(&format!("history: ping failed: {e:#}"));
        }
    }
}

static EXT: std::sync::OnceLock<yt_core::ext::Ext> = std::sync::OnceLock::new();

pub fn ext() -> &'static yt_core::ext::Ext {
    EXT.get_or_init(|| {
        let http = yt_core::net::builder().timeout(std::time::Duration::from_secs(10)).build().unwrap_or_default();
        yt_core::ext::Ext::new(http)
    })
}

/// Worker, after playback started: watch-page info, SponsorBlock, dislikes, captions,
/// storyboard. Each piece is published as soon as it arrives.
pub(crate) fn load_extras(video_id: &str, session: &Mutex<Option<yt_core::session::Session>>, status: &Arc<Mutex<Status>>, prefs: &ExtrasPrefs) {
    let mut ex = Extras::default();
    let publish = |ex: &Extras| {
        let mut s = status.lock().unwrap();
        if s.video_id == video_id {
            let mut ex = ex.clone();
            if ex.cues.is_empty() {
                ex.cues = s.extras.cues.clone();
                ex.caption_label = s.extras.caption_label.clone();
            }
            // What the video's info already had stays until its new answer is here (the same
            // video started again: another quality, the decoder taken back).
            let old = &s.extras;
            ex.watch = ex.watch.or_else(|| old.watch.clone());
            ex.votes = ex.votes.or_else(|| old.votes.clone());
            ex.in_playlist = ex.in_playlist.or(old.in_playlist);
            if ex.levels.is_empty() {
                ex.levels = old.levels.clone();
            }
            if ex.segments.is_empty() && prefs.sponsorblock {
                ex.segments = old.segments.clone();
            }
            s.extras = Arc::new(ex);
        }
        drop(s);
        plx_machine::present::wake_from_worker();
    };
    let (spec, tracks) = {
        let s = status.lock().unwrap();
        (s.storyboard.clone(), s.captions.clone())
    };
    if let Some(spec) = spec {
        ex.levels = yt_core::storyboard::parse(&spec);
    }
    if prefs.sponsorblock && !prefs.categories.is_empty() {
        match ext().segments(video_id, &prefs.categories) {
            Ok(seg) => ex.segments = seg,
            Err(e) => crate::log(&format!("sponsorblock: {e:#}")),
        }
    }
    publish(&ex);
    // Asked again when it fails: without it there are no suggestions and no next video at the end.
    let ask = || crate::host::with_session(session, |s| Ok((s.watch(video_id, prefs.playlist.as_deref())?, s.signed_in())));
    let mut watch = ask();
    for secs in [2, 5, 15] {
        let Err(e) = &watch else { break };
        crate::log(&format!("watch info: {e:#}; again in {secs} s"));
        std::thread::sleep(std::time::Duration::from_secs(secs));
        if status.lock().unwrap().video_id != video_id {
            return;
        }
        watch = ask();
    }
    match watch {
        Ok((mut w, signed_in)) => {
            // The channel's bell as YouTube has it decides whether the Notifications section
            // shows its new videos ("All": yes; other choices, or not subscribed: no).
            if signed_in {
                if let Err(e) = yt_core::bell_channels::sync(&w.channel_id, &w.channel_name, w.subscribed, &w.notifications) {
                    crate::log(&format!("bell channels: {e:#}"));
                }
            }
            if prefs.hide_ai && crate::ai_channels::clean_watch(&mut w) {
                // The page shows meanwhile; the pick is needed only when the video ends.
                ex.watch = Some(w.clone());
                publish(&ex);
                if w.autoplay_next.as_ref().is_some_and(|p| crate::ai_channels::look_up(&p.id)) {
                    crate::ai_channels::replace_pick(&mut w);
                }
            }
            ex.watch = Some(w);
        }
        Err(e) => crate::log(&format!("watch info: {e:#}")),
    }
    if prefs.dislikes {
        ex.votes = ext().votes(video_id).ok().flatten();
    }
    publish(&ex);
    // Whether a playlist of the account holds the video: the player's Save to playlist button is
    // filled then, as the like button is for a liked video.
    if ex.watch.is_some() && crate::host::with_session(session, |s| Ok(s.signed_in())).unwrap_or(false) {
        match crate::host::with_session(session, |s| s.playlists_for(video_id)) {
            Ok(opts) => {
                ex.in_playlist = Some(opts.iter().any(|o| o.contains));
                publish(&ex);
            }
            Err(e) => crate::log(&format!("playlists of the video: {e:#}")),
        }
    }
    let _ = tracks;
    // The channel's remembered subtitles ("" = off) win over the global setting.
    let (mut subtitles, mut language) = (prefs.subtitles, prefs.language.clone());
    if prefs.channel_subtitles {
        let channel = status.lock().unwrap().channel_id.clone();
        if let Some(l) = yt_core::memory::PlayerMemory::load().channel_subtitle.peek(&channel).filter(|_| !channel.is_empty()) {
            subtitles = !l.is_empty();
            if subtitles {
                language = l.clone();
            }
        }
    }
    if subtitles {
        load_captions(video_id, session, status, &language, prefs.auto_translate);
    }
}

/// Fetches the captions for `video_id` into the status's extras (worker). Used at start when
/// subtitles are on, and when they are switched on mid-video. A translation that fails (YouTube
/// answers 429 without a PO token) falls back to the video's own track.
pub(crate) fn load_captions(video_id: &str, session: &Mutex<Option<yt_core::session::Session>>, status: &Arc<Mutex<Status>>, lang: &str, translate: bool) {
    let tracks = status.lock().unwrap().captions.clone();
    if tracks.is_empty() {
        crate::log("captions: this video has none");
        return;
    }
    let mut picks = Vec::new();
    if let Some(p) = pick_track(&tracks, lang, translate) {
        picks.push(p);
    }
    // The video's own track (manual first, a dub's transcript last) when the wanted language is
    // missing or fails.
    if let Some(t) = tracks.iter().find(|t| !t.auto).or_else(|| tracks.iter().find(|t| !t.dub)).or_else(|| tracks.first()) {
        if !picks.iter().any(|(p, tr)| p.language == t.language && tr.is_none()) {
            picks.push((t.clone(), None));
        }
    }
    for (track, tr) in picks {
        match crate::host::with_session(session, |s| s.captions(&track, tr.as_deref())) {
            Ok(cues) if !cues.is_empty() => {
                let label = match &tr {
                    Some(l) => format!("{} \u{2192} {l}", track.name),
                    None => track.name.clone(),
                };
                crate::log(&format!("captions: {label} ({} cues)", cues.len()));
                let mut s = status.lock().unwrap();
                if s.video_id == video_id {
                    let mut ex = (*s.extras).clone();
                    ex.caption_label = Some(label);
                    ex.cues = cues;
                    s.extras = Arc::new(ex);
                }
                drop(s);
                plx_machine::present::wake_from_worker();
                return;
            }
            Ok(_) => crate::log(&format!("captions: {} is empty", track.name)),
            Err(e) => crate::log(&format!("captions: {} {tr:?}: {e:#}", track.name)),
        }
    }
}

/// The languages a video has subtitles in, for the player's subtitle list: (the value the
/// subtitle language setting takes, the name of the track that [`pick_track`] loads for it), in
/// YouTube's order, each language once. The setting's value is the track's language when the
/// language list has it ("zh-Hant"), else its base ("de-DE" -> "de").
pub fn subtitle_languages(tracks: &[yt_core::streams::CaptionTrack]) -> Vec<(String, String)> {
    let code = crate::i18n::known_language;
    let mut out: Vec<(String, String)> = Vec::new();
    for t in tracks {
        let c = code(&t.language);
        if out.iter().any(|(k, _)| *k == c) {
            continue;
        }
        let mut same = tracks.iter().filter(|x| code(&x.language) == c);
        let all: Vec<_> = same.by_ref().collect();
        let best = all.iter().find(|x| !x.auto).or_else(|| all.iter().find(|x| !x.dub)).unwrap_or(&all[0]);
        out.push((c, best.name.clone()));
    }
    out
}

/// Manual track in the wanted language, else auto-generated in it, else (if allowed) a
/// translation of the best available track. A translation is never made from an auto-dub's
/// transcript (it would translate the dub, not what was said).
fn pick_track(tracks: &[yt_core::streams::CaptionTrack], lang: &str, translate: bool) -> Option<(yt_core::streams::CaptionTrack, Option<String>)> {
    // The language itself first (traditional Chinese is not simplified), then its base's.
    let known = crate::i18n::known_language;
    let base = |l: &str| known(l).split('-').next().unwrap_or(l).to_string();
    for code in [&known as &dyn Fn(&str) -> String, &base] {
        let want = code(lang);
        let is = |t: &&yt_core::streams::CaptionTrack| code(&t.language) == want;
        let found = tracks.iter().filter(is).find(|t| !t.auto).or_else(|| tracks.iter().filter(is).find(|t| !t.dub)).or_else(|| tracks.iter().find(is));
        if let Some(t) = found {
            return Some((t.clone(), None));
        }
    }
    if translate {
        let source = tracks
            .iter()
            .find(|t| t.translatable && !t.auto)
            .or_else(|| tracks.iter().find(|t| t.translatable && !t.dub))
            .or_else(|| tracks.iter().find(|t| t.translatable));
        if let Some(t) = source {
            return Some((t.clone(), Some(lang.to_string())));
        }
    }
    None
}

#[cfg(test)]
mod pick_track_tests {
    use super::pick_track;
    use yt_core::streams::CaptionTrack;

    fn track(language: &str, auto: bool, dub: bool) -> CaptionTrack {
        CaptionTrack { base_url: String::new(), name: language.into(), language: language.into(), auto, translatable: true, dub }
    }

    #[test]
    fn translation_comes_from_the_original_transcript_not_a_dub() {
        // Auto-dubbed video: the German dub's transcript is listed before the original English one.
        let tracks = [track("de-DE", true, true), track("en", true, false)];
        let (t, tr) = pick_track(&tracks, "hu", true).unwrap();
        assert_eq!((t.language.as_str(), tr.as_deref()), ("en", Some("hu")));
    }

    #[test]
    fn a_language_is_found_under_its_other_code() {
        let tracks = [track("zh-Hans", false, false), track("zh-TW", false, false), track("iw", false, false)];
        for (want, got) in [("zh-Hant", "zh-TW"), ("zh-Hans", "zh-Hans"), ("he", "iw")] {
            assert_eq!(pick_track(&tracks, want, false).unwrap().0.language, got);
        }
        // Only the other script: better than none.
        assert_eq!(pick_track(&tracks[..1], "zh-Hant", false).unwrap().0.language, "zh-Hans");
    }

    #[test]
    fn a_dub_transcript_in_the_wanted_language_is_still_used() {
        let tracks = [track("de-DE", true, true), track("en", true, false)];
        let (t, tr) = pick_track(&tracks, "de", true).unwrap();
        assert_eq!((t.language.as_str(), tr), ("de-DE", None));
    }

    #[test]
    fn the_subtitle_list_has_each_language_once_by_the_track_that_loads() {
        let named = |language: &str, name: &str, auto: bool| CaptionTrack { name: name.into(), ..track(language, auto, false) };
        let tracks = [named("en", "English (auto-generated)", true), named("en", "English", false), named("de-DE", "German", false), named("pt-BR", "Portuguese (Brazil)", false), named("xx-YY", "Other", true)];
        let list = super::subtitle_languages(&tracks);
        let got: Vec<(&str, &str)> = list.iter().map(|(c, n)| (c.as_str(), n.as_str())).collect();
        assert_eq!(got, [("en", "English"), ("de", "German"), ("pt", "Portuguese (Brazil)"), ("xx", "Other")]);
        // Each value loads the track it is named after.
        for (code, name) in &list {
            assert_eq!(&pick_track(&tracks, code, false).unwrap().0.name, name);
        }
    }
}

#[cfg(test)]
mod seek_hold_tests {
    use super::Status;

    #[test]
    fn only_webos_tv_lite_counts_as_lite() {
        assert!(super::lite_name("webOS TV Lite"));
        assert!(!super::lite_name("webOS TV"));
        assert!(!super::lite_name(""));
    }

    #[test]
    fn a_seek_target_stays_until_the_playback_gets_there() {
        let mut s = Status { position_ms: 30_000, ..Default::default() };
        s.begin_seek(40_000);
        // A report from before the seek, and the pipeline landing on an earlier keyframe: the
        // knob stays on the target.
        s.report_position(30_400);
        assert_eq!(s.position_ms, 40_000);
        s.report_position(38_500);
        assert_eq!(s.position_ms, 40_000);
        // The playback reaches the target: from there the reports count again.
        s.report_position(40_100);
        assert_eq!(s.position_ms, 40_100);
        s.report_position(41_000);
        assert_eq!(s.position_ms, 41_000);
    }

    #[test]
    fn a_seek_back_passes_over_reports_from_before_it() {
        let mut s = Status { position_ms: 60_000, ..Default::default() };
        s.begin_seek(50_000);
        s.report_position(60_300); // before the seek
        assert_eq!(s.position_ms, 50_000);
        s.report_position(51_200); // landed on a later keyframe
        assert_eq!(s.position_ms, 51_200);
        assert!(s.seek_hold.is_none());
    }

    #[test]
    fn the_system_player_pausing_at_the_end_is_the_end() {
        use super::Phase;
        let at = |pos: u64, rate: f32, asked: bool| {
            let mut s = Status { phase: Phase::Playing, position_ms: pos, duration_ms: 600_000, rate, pause_asked: asked, ..Default::default() };
            s.report_paused();
            s.phase
        };
        // At 1.5x the player pauses at the end instead of ending (#41).
        assert_eq!(at(598_500, 1.5, false), Phase::Ended);
        assert_eq!(at(597_500, 1.5, false), Phase::Ended);
        assert_eq!(at(597_500, 1.0, false), Phase::Paused);
        // The viewer pausing there, or anywhere before it, is a pause.
        assert_eq!(at(599_000, 1.5, true), Phase::Paused);
        assert_eq!(at(300_000, 1.5, false), Phase::Paused);
        // The end reported, then a pause: still the end; playing again clears the viewer's pause.
        let mut s = Status { phase: Phase::Ended, position_ms: 100_000, duration_ms: 600_000, pause_asked: true, ..Default::default() };
        s.report_paused();
        assert_eq!(s.phase, Phase::Ended);
        s.report_playing();
        assert!(s.phase == Phase::Playing && !s.pause_asked);
        // A live stream has no end to reach.
        let mut s = Status { phase: Phase::Playing, live: true, position_ms: 599_900, duration_ms: 600_000, ..Default::default() };
        s.report_paused();
        assert_eq!(s.phase, Phase::Paused);
    }
}

#[cfg(test)]
mod publish_tests {
    use super::publish;
    use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
    use std::sync::{Arc, Barrier, Mutex};

    #[test]
    fn a_worker_left_behind_does_not_write_over_the_next_starts_result() {
        let gen = Arc::new(AtomicU64::new(1));
        let slot: Arc<Mutex<Option<u64>>> = Default::default();
        // The first start's worker is about to publish when the slot is busy; meanwhile the
        // player stops (the number moves on, the slot is emptied) and the next start publishes.
        let held = slot.lock().unwrap();
        let ready = Arc::new(Barrier::new(2));
        let old = {
            let (gen, slot, ready) = (gen.clone(), slot.clone(), ready.clone());
            std::thread::spawn(move || {
                ready.wait();
                publish(&slot, &|| gen.load(SeqCst) == 1, 1)
            })
        };
        ready.wait();
        gen.store(2, SeqCst);
        drop(held);
        assert!(!old.join().unwrap(), "its start is no longer the current one");
        assert!(publish(&slot, &|| gen.load(SeqCst) == 2, 2));
        assert_eq!(*slot.lock().unwrap(), Some(2));
        // And one that publishes just before a stop is taken out by that stop.
        assert!(publish(&slot, &|| true, 3));
        assert_eq!(slot.lock().unwrap().take(), Some(3));
    }
}

/// A resume past this asks the TV client first: YouTube refuses the ring's URLs from about here
/// (2026-12-16: about 30 s into the audio).
const RING_RESUME_LIMIT_MS: u64 = 20_000;

/// The TV client's URLs prepared beside the ring's ([`prepare_tv_reserve`]).
enum Reserve {
    None,
    Pending,
    Ready(Box<yt_core::streams::Resolved>),
}

/// Resolves `video_id` through the TV client on a worker, a moment after the start (not to
/// compete with its first requests), into `reserve`; given up when another video starts (`gen`
/// moves on). YouTube's cutoff is by the bytes fetched, and engine B reads well ahead, so the
/// refusal can come within seconds.
fn prepare_tv_reserve(video_id: String, my_gen: u64, gen: Arc<std::sync::atomic::AtomicU64>, reserve: Arc<Mutex<Reserve>>, started: std::time::Instant, delay_ms: u64) {
    let current = move || gen.load(std::sync::atomic::Ordering::SeqCst) == my_gen;
    *reserve.lock().unwrap() = Reserve::Pending;
    let slot = reserve.clone();
    let spawned = plx_base::task::spawn("tv-reserve", move || {
        std::thread::sleep(std::time::Duration::from_millis(delay_ms));
        if !current() {
            *reserve.lock().unwrap() = Reserve::None;
            return;
        }
        crate::log(&format!("player: {video_id}: preparing the TV client's URLs (at {} ms)", started.elapsed().as_millis()));
        let t = std::time::Instant::now();
        let got = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| yt_core::session::Session::new().and_then(|mut s| s.resolve_tv(&video_id))));
        let mut slot = reserve.lock().unwrap();
        *slot = Reserve::None;
        match got {
            Ok(Ok(r)) if current() => {
                crate::log(&format!("player: {video_id}: TV client's URLs ready in reserve ({} ms)", t.elapsed().as_millis()));
                *slot = Reserve::Ready(Box::new(r));
            }
            Ok(Ok(_)) => crate::log(&format!("player: {video_id}: TV client's URLs ready, but another video started")),
            Ok(Err(e)) => crate::log(&format!("player: {video_id}: no TV client reserve: {e:#}")),
            Err(_) => crate::log(&format!("player: {video_id}: no TV client reserve: the worker panicked")),
        }
    });
    if spawned.is_none() {
        *slot.lock().unwrap() = Reserve::None;
    }
}
