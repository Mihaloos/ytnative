//! ytnative: native YouTube client for LG webOS.
//!
//! Boot and frame loop follow plx-native's `app/boot.rs` + `app/run.rs` (GPL-3.0-or-later):
//! SDL + GLES2 window, transparent UI plane over the video plane, the plx_ui dispatcher.

mod ahead;
mod ai_channels;
mod audio_only;
mod ambient;
mod child;
mod favourites;
mod christmas;
mod crashtrace; // fatal-signal tracer -> /tmp/ytnative/crash.log (see `cargo xtask crash`)
mod device;
mod edge;
#[cfg(not(windows))]
mod feed;
#[cfg_attr(windows, allow(dead_code))] // used by the TV-only feed engine
mod feed_rules;
mod host;
mod images;
mod input;
mod i18n;
#[cfg_attr(windows, allow(dead_code))] // the simulator has no jail; built for the tests
mod jail;
mod live_chat;
#[cfg(not(windows))]
mod relaunch;
mod saver;
#[cfg(not(windows))]
mod voice;
mod lounge;
mod net;
#[cfg_attr(windows, allow(dead_code))] // applied by the TV player only
mod loudness;
mod mic;
mod mini;
mod next_up;
mod play_queue;
mod playback_rules;
mod problem_report;
mod preview;
mod recommended;
// The Windows desktop simulator swaps the TV-only modules (LS2 bus, Wayland surface, FIFO remote)
// for stand-ins under `sim/`; see `sim/mod.rs`.
#[cfg_attr(windows, path = "sim/ls2.rs")]
mod ls2;
mod player;
#[cfg_attr(windows, path = "sim/remote.rs")]
mod remote;
mod screens;
mod sdl;
mod settings;
mod signin;
#[cfg(windows)]
mod sim;
mod store;
mod textin;
mod tvhealth;
mod ui;
mod update;
mod whats_new;
#[cfg_attr(windows, allow(dead_code))] // engine A and B's parts are used by the TV build only
mod video_details;
#[cfg(not(windows))]
mod vplane;
#[cfg_attr(windows, path = "sim/wl.rs")]
mod wl;

use host::{AppRig, YtArg, YtHost};
use plx_machine::machine::{MachineId, NavOp, Tick};
use plx_ui::containers::transition::PageDip;
use plx_ui::dispatch::{Dispatcher, NoTap};
use std::ffi::CString;
use std::time::Instant;

static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

pub fn now_us() -> u64 {
    START.get_or_init(Instant::now).elapsed().as_micros() as u64
}

/// Persistent, writable, survives reinstall in the Developer Mode jail (plx-native's finding);
/// falls back to the app's tmp dir.
#[cfg(not(windows))]
fn data_dir() -> std::path::PathBuf {
    let id = plx_base::paths::app_id();
    // Rooted TVs: next to the apps (kept as it was). Developer Mode only: the app runs as its own
    // jail user, which cannot write there; the package ships a writable `data` folder in the app's
    // own folder instead, which survives restarts and updates. /tmp is the last resort: it is
    // cleared at every restart, which signed the viewer out (Settings warns about it).
    //
    // A folder counts only if a new file can be made in it (saves write a new temp file and rename
    // it). webOS 26 (G5, issue #13) takes the app's write access to `data` back after a restart,
    // while the files the app made there stay its own: a folder like that is still used, with
    // saves written over those files in place (yt_core::fsutil::write_atomic), rather than losing
    // the sign-in to a fresh folder.
    // webOS 4.10 (B9) does the same at every restart. A folder the app itself made inside `data`
    // while it still could stays its own, so that one is used, with the files moved over once.
    let own = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("data")));
    let own = own.map(|d| own_folder(&d).unwrap_or(d));
    let candidates: Vec<std::path::PathBuf> =
        [Some(std::path::PathBuf::from(format!("/media/developer/{id}-data"))), own, Some(std::path::PathBuf::from(format!("/media/internal/.{id}")))]
            .into_iter()
            .flatten()
            .collect();
    let mut kept: Option<&std::path::PathBuf> = None;
    for p in &candidates {
        if std::fs::create_dir_all(p).is_ok() && can_create_in(p) {
            if let Some(old) = kept {
                copy_missing(old, p);
            }
            log(&format!("data: {}", p.display()));
            return p.clone();
        }
        if kept.is_none() && owns_files_in(p) {
            kept = Some(p);
        }
    }
    if let Some(p) = kept {
        log(&format!("data: {} (no new files: saves overwrite the existing ones)", p.display()));
        return p.clone();
    }
    DATA_TEMPORARY.store(true, std::sync::atomic::Ordering::Relaxed);
    let p = std::path::PathBuf::from("/tmp/ytnative/data");
    let p = if std::fs::create_dir_all(&p).is_ok() { p } else { std::path::PathBuf::from("/tmp") };
    log(&format!("data: {} (temporary: sign-in and settings are lost at restart)", p.display()));
    p
}

/// A new file can be made in `dir` (and is removed again).
#[cfg_attr(windows, allow(dead_code))]
fn can_create_in(dir: &std::path::Path) -> bool {
    let probe = dir.join(format!(".probe.{}", std::process::id()));
    let ok = std::fs::OpenOptions::new().write(true).create_new(true).open(&probe).is_ok();
    let _ = std::fs::remove_file(&probe);
    let _ = std::fs::remove_file(dir.join(".probe")); // the old check's file
    ok
}

/// The app's own folder inside the package's `data`: `data` belongs to root, and a restart leaves
/// it writable for its owner only. The files `data` already holds come along when it is made (not
/// later: a sign-in removed since must not come back). None: it cannot be made (any more).
#[cfg_attr(windows, allow(dead_code))] // the TV's; built for the test
fn own_folder(data: &std::path::Path) -> Option<std::path::PathBuf> {
    let own = data.join("own");
    if own.is_dir() {
        return can_create_in(&own).then_some(own);
    }
    // Filled under another name first: a copy cut short (the TV switched off) starts over.
    let half = data.join("own.new");
    let _ = std::fs::remove_dir_all(&half);
    std::fs::create_dir_all(&half).ok()?;
    copy_missing(data, &half);
    std::fs::rename(&half, &own).ok()?;
    Some(own)
}

/// `dir` holds the app's files (settings without an account, too) and it may still write over them.
#[cfg(not(windows))]
fn owns_files_in(dir: &std::path::Path) -> bool {
    ["accounts.json", "token.json", "settings.json"].iter().any(|f| std::fs::OpenOptions::new().append(true).open(dir.join(f)).is_ok())
}

/// Copies the files of `from` that `to` lacks, so moving to another folder keeps the sign-in.
#[cfg_attr(windows, allow(dead_code))]
fn copy_missing(from: &std::path::Path, to: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(from) else { return };
    for e in entries.flatten() {
        let dest = to.join(e.file_name());
        if e.file_type().is_ok_and(|t| t.is_file()) && !dest.exists() {
            let r = std::fs::copy(e.path(), &dest);
            log(&format!("data: copied {} -> {} ({})", e.path().display(), dest.display(), if r.is_ok() { "ok" } else { "failed" }));
        }
    }
}

/// The app's data (sign-in, settings) lives in /tmp, which a restart clears.
pub static DATA_TEMPORARY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Windows simulator: `%LOCALAPPDATA%\ytnative` (token, accounts, settings).
#[cfg(windows)]
fn data_dir() -> std::path::PathBuf {
    let d = sim::base_dir();
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Windows simulator: a 1920x1080 window (`YTNATIVE_SIM_WINDOW=WxH` to change; the UI is scaled
/// to fit) with a desktop GL context. Tries a 4.1 core profile first (what plx-native's macOS
/// simulator uses: the vendored renderer then compiles its GLES2 shaders behind a `#version 410
/// core` preamble and binds a VAO), then an OpenGL ES 2.0 context (shaders as on the TV), then
/// whatever the driver gives by default. Resolves the GL trampolines once a context exists.
#[cfg(windows)]
unsafe fn sim_window() -> *mut std::os::raw::c_void {
    let (w, h) = std::env::var("YTNATIVE_SIM_WINDOW")
        .ok()
        .and_then(|s| s.split_once('x').and_then(|(a, b)| Some((a.trim().parse().ok()?, b.trim().parse().ok()?))))
        .unwrap_or((1920, 1080));
    let mut flags = sdl::SDL_WINDOW_OPENGL;
    if std::env::var_os("YTNATIVE_SIM_HIDDEN").is_some() {
        flags |= sdl::SDL_WINDOW_HIDDEN;
    }
    let title = CString::new("ytnative (simulator)").unwrap();
    let attempts: [(&str, Option<(i32, i32, i32)>); 3] = [
        ("GL 4.1 core", Some((sdl::SDL_GL_CONTEXT_PROFILE_CORE, 4, 1))),
        ("GLES 2.0", Some((sdl::SDL_GL_CONTEXT_PROFILE_ES, 2, 0))),
        ("driver default", None),
    ];
    for (name, profile) in attempts {
        sdl::SDL_GL_ResetAttributes();
        if let Some((mask, major, minor)) = profile {
            sdl::SDL_GL_SetAttribute(sdl::SDL_GL_CONTEXT_PROFILE_MASK, mask);
            sdl::SDL_GL_SetAttribute(sdl::SDL_GL_CONTEXT_MAJOR_VERSION, major);
            sdl::SDL_GL_SetAttribute(sdl::SDL_GL_CONTEXT_MINOR_VERSION, minor);
        }
        for (a, v) in [(sdl::SDL_GL_RED_SIZE, 8), (sdl::SDL_GL_GREEN_SIZE, 8), (sdl::SDL_GL_BLUE_SIZE, 8), (sdl::SDL_GL_ALPHA_SIZE, 8)] {
            sdl::SDL_GL_SetAttribute(a, v);
        }
        let win = sdl::SDL_CreateWindow(title.as_ptr(), sdl::SDL_WINDOWPOS_CENTERED, sdl::SDL_WINDOWPOS_CENTERED, w, h, flags);
        if win.is_null() {
            log(&format!("sim: SDL_CreateWindow failed: {}", sdl::error()));
            std::process::exit(1);
        }
        if !sdl::SDL_GL_CreateContext(win).is_null() {
            log(&format!("sim: {w}x{h} window, {name} context"));
            sim::gl::load();
            return win;
        }
        log(&format!("sim: {name} context refused: {}", sdl::error()));
        sdl::SDL_DestroyWindow(win);
    }
    log("sim: no usable OpenGL context");
    std::process::exit(1);
}

/// Frame-time statistics, logged once a minute while frames are drawn (slowdowns on the TV show up
/// in the event log with what was growing).
#[derive(Default)]
struct Perf {
    since: Option<Instant>,
    steps: u64,
    step_sum: u64,
    step_max: u64,
    draws: u64,
    draw_sum: u64,
    draw_max: u64,
}

impl Perf {
    fn step(&mut self, us: u64) {
        let since = *self.since.get_or_insert_with(Instant::now);
        self.steps += 1;
        self.step_sum += us;
        self.step_max = self.step_max.max(us);
        if since.elapsed().as_secs() >= 60 {
            if self.draws > 0 {
                log(&format!(
                    "perf: {} draws, draw avg {} max {} us; step avg {} max {} us; thumbs known {}",
                    self.draws,
                    self.draw_sum / self.draws,
                    self.draw_max,
                    self.step_sum / self.steps.max(1),
                    self.step_max,
                    images::THUMBS.known()
                ));
            }
            *self = Perf::default();
        }
    }
    fn draw(&mut self, us: u64) {
        self.draws += 1;
        self.draw_sum += us;
        self.draw_max = self.draw_max.max(us);
    }
}

pub fn log(s: &str) {
    plx_base::eventlog::log(s);
    eprintln!("{s}");
}

fn main() {
    crashtrace::install(); // first: every later crash gets a record
    START.get_or_init(Instant::now);
    // Simulator: plx's runtime root (event log, trigger files) under %LOCALAPPDATA%\ytnative\run,
    // before any plx path is resolved (the default is the TV's /tmp).
    #[cfg(windows)]
    if std::env::var_os("PLXNATIVE_RUNTIME_DIR").is_none() {
        let run = sim::base_dir().join("run");
        let _ = std::fs::create_dir_all(&run);
        std::env::set_var("PLXNATIVE_RUNTIME_DIR", run);
    }
    // Before anything SDL: ask webOS to deliver BACK (and EXIT) to the app.
    std::env::set_var("SDL_WEBOS_ACCESS_POLICY_KEYS_BACK", "true");
    std::env::set_var("SDL_WEBOS_ACCESS_POLICY_KEYS_EXIT", "true");
    let _ = plx_platform::tv::install(&wl::PORT);
    if let Some(arg) = std::env::args().nth(1) {
        plx_platform::tv::launch::offer(&arg);
    }
    yt_core::paths::set_data_dir(data_dir());
    // 0.2.95 remembered "TV client first" here; videos now start on the faster clients again.
    let _ = std::fs::remove_file(yt_core::paths::data_file("tv-client-first.txt"));
    log("ytnative: boot");

    unsafe {
        sdl::SDL_SetMainReady();
        let hint = |k: &str, v: &str| {
            let (k, v) = (CString::new(k).unwrap(), CString::new(v).unwrap());
            sdl::SDL_SetHint(k.as_ptr(), v.as_ptr());
        };
        // Let the TV's own screensaver run outside playback (OLED burn-in protection); the
        // media pipeline keeps the panel awake while a video actually plays.
        hint("SDL_VIDEO_ALLOW_SCREENSAVER", "1");
        if sdl::SDL_Init(sdl::SDL_INIT_VIDEO) != 0 {
            log(&format!("SDL_Init failed: {}", sdl::error()));
            std::process::exit(1);
        }
        #[cfg(not(windows))]
        relaunch::install();
        #[cfg(not(windows))]
        voice::start();
        #[cfg(not(windows))]
        net::start();
        #[cfg(not(windows))]
        saver::start();
        #[cfg(not(windows))]
        voice::repair();
        #[cfg(not(windows))]
        plx_platform::webos::probe_info();
        #[cfg(not(windows))]
        jail::probe();
        #[cfg(windows)]
        let win = sim_window();
        #[cfg(not(windows))]
        let win = {
            for (a, v) in [
                (sdl::SDL_GL_CONTEXT_PROFILE_MASK, sdl::SDL_GL_CONTEXT_PROFILE_ES),
                (sdl::SDL_GL_CONTEXT_MAJOR_VERSION, 2),
                (sdl::SDL_GL_CONTEXT_MINOR_VERSION, 0),
                (sdl::SDL_GL_RED_SIZE, 8),
                (sdl::SDL_GL_GREEN_SIZE, 8),
                (sdl::SDL_GL_BLUE_SIZE, 8),
                (sdl::SDL_GL_ALPHA_SIZE, 8),
                (sdl::SDL_GL_BUFFER_SIZE, 32),
                (sdl::SDL_GL_DEPTH_SIZE, 0),
                (sdl::SDL_GL_STENCIL_SIZE, 0),
            ] {
                sdl::SDL_GL_SetAttribute(a, v);
            }
            let title = CString::new("ytnative").unwrap();
            let win = sdl::SDL_CreateWindow(title.as_ptr(), 0, 0, 1920, 1080, sdl::SDL_WINDOW_OPENGL | sdl::SDL_WINDOW_FULLSCREEN);
            if win.is_null() {
                log(&format!("SDL_CreateWindow failed: {}", sdl::error()));
                std::process::exit(1);
            }
            if sdl::SDL_GL_CreateContext(win).is_null() {
                log(&format!("SDL_GL_CreateContext failed: {}", sdl::error()));
                std::process::exit(1);
            }
            win
        };
        plx_base::surface::probe(win);
        sdl::SDL_GL_SetSwapInterval(1);
        plx_platform::tv::window::bind_window(win);
        plx_platform::tv::window::grab(win);

        plx_gfx::gfx::init_gl();
        plx_gfx::text::init_text();
        plx_gfx::gfx::init_image();
        plx_gfx::gfx::init_blur();
        plx_platform::i18n::initialize(plx_platform::i18n::Preference::System, false);
        plx_ui::tex::install(&*images::THUMBS);
        log("ytnative: graphics ready");

        let mut rig = AppRig::new();
        let mut d = Dispatcher::<YtHost>::with_transition(Box::new(PageDip::new()));
        d.request(MachineId::Nav, NavOp::Root(YtArg::Browse));
        let mut links: Vec<String> = Vec::new();
        let (mut mouse_down, mut last_wheel) = (false, 0u32);
        let mut input_echo = 0u8;
        let mut clock_minute = 0u64;
        let mut perf = Perf::default();
        let mut christmas = christmas::Splash::default();
        // A key pressed over the hat is not released yet.
        let mut christmas_key = false;
        // The page comes up with the picture of the child whose Home it is.
        let mut child_due = true;
        let mut pointer_at: Option<(f32, f32)> = None;
        let (mut edge_v, mut edge_h) = (edge::Glide::default(), edge::Glide::default());
        let (mut cursor_motion_at, mut cursor_hidden) = (0u32, true);

        let mut remote = remote::Remote::open();
        {
            let s = &rig.store.settings;
            if let Err(e) = yt_core::net::configure(yt_core::net::NetConfig { proxy: s.proxy_url.clone(), doh: s.doh.clone() }) {
                log(&format!("net: bad proxy/DoH setting ignored: {e:#}"));
            }
        }
        // The simulator would register a second "TV" for phone casting on the signed-in account;
        // opt in with YTNATIVE_SIM_LOUNGE=1.
        update::start_auto_check();
        recommended::start(recommended::wanted(&rig.store.settings), sdl::SDL_GetTicks());
        let lounge_on = rig.store.settings.lounge_enabled && (!cfg!(windows) || std::env::var_os("YTNATIVE_SIM_LOUNGE").is_some());
        let mut lounge = if lounge_on {
            match lounge::Lounge::start(&rig.store.settings.device_name, rig.store.settings.dial_enabled) {
                Ok(l) => Some(l),
                Err(e) => {
                    log(&format!("lounge: not started: {e:#}"));
                    None
                }
            }
        } else {
            None
        };
        let mut ev = [0u8; 128];
        let mut prev = 0u32;
        let mut running = true;
        // OLED protection: blank the screen after the idle time (`AppRig::idle_blank_ms`) without
        // input unless a video is playing. Any key wakes it and is swallowed.
        let mut last_input = sdl::SDL_GetTicks();
        let mut blanked = false;
        // Blanked by a colour button set to "screen off": stays black while a video plays (the
        // sound goes on) until the next key (#32).
        let mut screen_off = false;
        let mut kb = textin::Panel::default();
        let mut foreground = true;
        // A key or a return to the foreground since the TV took the decoder back.
        let mut viewer_back = false;
        // "Who's watching?" again: when the app went to the background (wall clock: the TV may
        // sleep meanwhile), and when to ask after a long time away.
        let mut away_since: Option<std::time::SystemTime> = None;
        let mut who_due: Option<u32> = None;
        // Behind another app nothing plays: the last pause sent for that (ms), and until when a
        // phone's video may start while the app is being brought back to the front for it.
        let mut bg_paused_at: Option<u32> = None;
        let mut raising_until = 0u32;
        // A video from a phone or a link waiting for the page over the player to close
        // (`replace_player`): the player's entry, the page that was over it, and the video.
        let mut play_after_pop: Option<AfterPop> = None;
        #[cfg(not(windows))]
        let mut plane_booted = false;
        while running {
            let now = sdl::SDL_GetTicks();
            // A colour button pressed while the screen is blanked: it only wakes the screen.
            let mut wake = false;
            let dt = if prev == 0 { 0.016 } else { ((now - prev) as f32 / 1000.0).min(0.05) };
            prev = now;
            let tick = Tick { ms: now, dt_us: (dt * 1e6) as u32 };
            recommended::tick(now);

            let mut inputs = Vec::new();
            // The TV's keyboard, as the search screen asked; closed by the viewer (BACK on it), it
            // stops being text input.
            match textin::take_request() {
                // Not on a TV whose compositor lacks the keyboard's interface: LG's SDL crashes
                // there (#49).
                Some(true) if !wl::has_text_model() => textin::note_unavailable(),
                // Not when the "Search keyboard" setting says ytnative's (turned so by itself where
                // the call crashed the app before, a G6 that offers the interface, #49: a mark on
                // disk brackets the call), or over a video where it crashed only there (webOS 6.5).
                Some(true) if !textin::may_open() => {}
                Some(true) => {
                    textin::mark_opening(true);
                    wl::start_text_input();
                    textin::mark_opening(false);
                    textin::set_active(true);
                    kb = textin::Panel::opened(now);
                }
                Some(false) if textin::active() => {
                    sdl::SDL_StopTextInput();
                    textin::set_active(false);
                }
                _ => {}
            }
            // Up: the TV has a keyboard. Never up: this TV has none, and Search gets ytnative's
            // own keys back. Off screen after it was up: closed, or its voice panel is there.
            #[cfg(not(windows))]
            if textin::active() {
                let is = kb.frame(sdl::SDL_IsScreenKeyboardShown(win) != 0, now);
                if is == textin::PanelIs::Up {
                    textin::note_shown();
                    // The pointer moves over the TV's keyboard, not this window, so no motion
                    // reaches the idle hide below: it would hide the pointer at each typed letter
                    // (#49). Counted as moving while the keyboard is up.
                    cursor_motion_at = now;
                } else if is != textin::PanelIs::Waiting {
                    sdl::SDL_StopTextInput();
                    textin::set_active(false);
                    textin::note_missing();
                }
            }
            // Said into the keyboard's voice panel: that is the whole search, no Enter needed.
            let mut spoken = false;
            while sdl::SDL_PollEvent(ev.as_mut_ptr().cast()) != 0 {
                match input::rd_u32(&ev, 0) {
                    sdl::SDL_QUIT => running = false,
                    // Text typed on the TV's keyboard (only while it is up: desktop SDL sends text
                    // for every key).
                    sdl::SDL_TEXTINPUT if textin::active() => {
                        if let Some(t) = input::text_of(&ev) {
                            let n = t.chars().count();
                            if n > 1 {
                                // Its length only: what is typed does not belong in the log.
                                log(&format!("textin: {n} characters, keyboard {}", if kb.away() { "off screen" } else { "up" }));
                            }
                            inputs.push(input::text(plx_machine::machine::TextEdit::Commit(t.into()), tick));
                            spoken |= kb.spoken(n, now);
                        }
                    }
                    sdl::SDL_MOUSEMOTION => {
                        cursor_motion_at = now;
                        cursor_hidden = false;
                        let (x, y) = input::pointer_xy(&ev);
                        pointer_at = Some((x, y));
                        inputs.push(if mouse_down { input::drag(x, y, tick) } else { input::pointer(x, y, tick) });
                    }
                    sdl::SDL_MOUSEBUTTONDOWN if ev[16] == 1 => {
                        if textin::active() && kb.away() {
                            sdl::SDL_StopTextInput();
                            textin::set_active(false);
                        }
                        let (x, y) = input::pointer_xy(&ev);
                        mouse_down = true;
                        // A click is the viewer being back, as a key is (below).
                        if saver::showing() {
                            rig.saver_key();
                        } else {
                            viewer_back = true;
                        }
                        inputs.push(input::click(x, y, tick));
                    }
                    sdl::SDL_MOUSEBUTTONUP if ev[16] == 1 => {
                        mouse_down = false;
                        inputs.push(input::release(tick));
                    }
                    sdl::SDL_MOUSEWHEEL => {
                        // One step per notch burst: the wheel reports several ticks per notch.
                        let dy = input::rd_i32(&ev, 20);
                        if dy != 0 && now.wrapping_sub(last_wheel) > 150 {
                            last_wheel = now;
                            if ui::wheel_scrolls_page(d.top_screen().map(|s| s.name())) {
                                inputs.push(input::wheel_event(dy.signum() as f32, tick));
                            } else {
                                inputs.extend(input::wheel(dy, tick));
                            }
                        }
                    }
                    sdl::SDL_KEYDOWN | sdl::SDL_KEYUP => {
                        let (state, wcode, sym) = input::decode_key(&ev);
                        // The TV's keyboard was closed: this key is the page's again.
                        if textin::active() && state & 0xff != 0 && kb.away() && !textin::no_return(wcode) {
                            log(&format!("textin: key {wcode} with the TV keyboard off screen: it was closed"));
                            sdl::SDL_StopTextInput();
                            textin::set_active(false);
                        }
                        // The TV's keyboard is up: its Backspace and Enter edit the search field.
                        if textin::active() && matches!(sym, 8 | 13 | 0x4000_0058) {
                            if state & 0xff != 0 {
                                let edit = if sym == 8 { plx_machine::machine::TextEdit::Backspace } else { plx_machine::machine::TextEdit::Commit("\n".into()) };
                                inputs.push(input::text(edit, tick));
                            }
                            continue;
                        }
                        // The TV keyboard's arrows move the cursor in the field; its Clear All
                        // (SDLK_CLEAR, seen on the C3) empties it.
                        if textin::active() && matches!(sym, 0x4000_0050 | 0x4000_004F | 0x4000_009C) {
                            if state & 0xff != 0 {
                                use plx_machine::machine::TextEdit;
                                let edit = match sym {
                                    0x4000_0050 => TextEdit::Left,
                                    0x4000_004F => TextEdit::Right,
                                    _ => TextEdit::Clear,
                                };
                                inputs.push(input::text(edit, tick));
                            }
                            continue;
                        }
                        // A letter of the TV's keyboard sent as a key (its keycode is the
                        // character), not as text.
                        if textin::active() && (32..0x4000_0000).contains(&sym) && sym != 127 {
                            if state & 0xff != 0 {
                                if let Some(c) = char::from_u32(sym) {
                                    inputs.push(input::text(plx_machine::machine::TextEdit::Commit(c.to_string().into()), tick));
                                }
                            }
                            continue;
                        }
                        // BACK and EXIT leave the player instead: they start nothing again. Nor
                        // does a key over a screen saver: it closes the saver, whose video would
                        // lose the decoder again (the video comes back once the saver is gone).
                        // (484 is the pointer timing out, no key anybody pressed.)
                        if state & 0xff != 0 && !matches!(wcode, 461 | 482 | 484 | 505) {
                            if saver::showing() {
                                rig.saver_key();
                            } else {
                                viewer_back = true;
                            }
                        }
                        // An arrow key puts the pointer away (D-pad mode).
                        if state & 0xff != 0 && !cursor_hidden && sym & (1 << 30) != 0 && (79..=82).contains(&(sym & 0xff)) {
                            hide_cursor();
                            cursor_hidden = true;
                            pointer_at = None;
                        }
                        if wcode == 505 {
                            running = false; // EXIT key
                        }
                        if let Some(i) = color_index(wcode) {
                            // (Red is the mini player's while its window is up.)
                            let act = mini::colour_action(rig.mini.on, i, &rig.store.settings.color_keys[i]).to_string();
                            if act != "none" {
                                if state & 0xff != 0 && state & 0x100 == 0 {
                                    if blanked {
                                        wake = true; // the waking key does nothing else
                                    } else {
                                        last_input = now;
                                        color_press(&act, &mut rig, &mut d, now);
                                    }
                                }
                                continue;
                            }
                        }
                        // Play / pause media keys while comments, a menu or chapters cover the
                        // player: the overlay has focus, so the player screen would never see them.
                        if media_key_over_overlay(wcode, state & 0xff != 0 && state & 0x100 == 0, &mut rig, &d, blanked, &mut wake) {
                            last_input = now;
                            continue;
                        }
                        let k = input::key_input(sym, wcode, state, tick);
                        if matches!(k.kind, plx_machine::machine::InputKind::PointerHidden | plx_machine::machine::InputKind::Key { .. }) {
                            pointer_at = None; // a key (or the pointer timing out) puts the pointer away
                        }
                        inputs.push(k);
                    }
                    sdl::SDL_APP_WILLENTERBACKGROUND | sdl::SDL_APP_DIDENTERBACKGROUND => {
                        if foreground {
                            log("lifecycle: background");
                            rig.mini_save();
                            away_since = Some(std::time::SystemTime::now());
                        }
                        foreground = false;
                        // A button held on the way out is released over another app.
                        mouse_down = false;
                        wl::release();
                    }
                    sdl::SDL_APP_DIDENTERFOREGROUND => {
                        log("lifecycle: foreground");
                        // The mini player's video plays on and its picture is placed again; the
                        // player's page keeps its video paused, as the viewer finds it.
                        rig.mini_return(!foreground);
                        rig.back_in_front(!foreground);
                        // An hour or more away: maybe someone else is watching now. Asked a moment
                        // later, so a phone's cast or a voice search coming with the return wins.
                        let away = away_since.take().and_then(|t| t.elapsed().ok());
                        // (Not back from a moment elsewhere, such as speaking a search.)
                        child_due |= away.is_some_and(|d| d >= child::AWAY);
                        if away.is_some_and(|d| d >= screens::accounts::WHO_AWAY) {
                            screens::accounts::ask_who_again();
                            who_due = Some(now.wrapping_add(1000));
                        }
                        foreground = true;
                        viewer_back = true;
                        // The time away is not idle time in front of the app: no blank the moment
                        // it is back, and no black "screen off" over the video paused meanwhile.
                        last_input = now;
                        rig.last_key_ms = now;
                        if blanked {
                            blanked = false;
                            plx_machine::idle::invalidate();
                        }
                        screen_off = false;
                        wl::grab(win);
                    }
                    _ => {}
                }
            }
            if spoken {
                inputs.push(input::text(plx_machine::machine::TextEdit::Commit("\n".into()), tick));
            }

            if let Some(r) = remote.as_mut() {
                let mut quit = false;
                for ev in r.poll(tick, &mut quit) {
                    // Colour buttons from the dev remote take the same remapping as the real ones.
                    if let plx_machine::machine::InputKind::Key { wcode, edge, .. } = ev.kind {
                        if let Some(i) = color_index(wcode) {
                            // (Red is the mini player's while its window is up.)
                            let act = mini::colour_action(rig.mini.on, i, &rig.store.settings.color_keys[i]).to_string();
                            if act != "none" {
                                if edge == plx_machine::machine::Edge::Down {
                                    if blanked {
                                        wake = true;
                                    } else {
                                        last_input = now;
                                        color_press(&act, &mut rig, &mut d, now);
                                    }
                                }
                                continue;
                            }
                        }
                        if media_key_over_overlay(wcode, edge == plx_machine::machine::Edge::Down, &mut rig, &d, blanked, &mut wake) {
                            last_input = now;
                            continue;
                        }
                    }
                    inputs.push(ev);
                }
                if quit {
                    running = false;
                }
            }
            // Simulator: the `end` token runs the fake clock to the video's end.
            #[cfg(windows)]
            if remote.as_mut().is_some_and(|r| r.take_end()) {
                let end = rig.player_view.duration_ms;
                rig.player.seek_to(end);
            }

            // (The pointer timing out is nobody's doing: it keeps no screen lit and wakes none.)
            if wake || inputs.iter().any(|i| !matches!(i.kind, plx_machine::machine::InputKind::PointerHidden)) {
                last_input = now;
                rig.last_key_ms = now;
                if std::env::var_os("YTNATIVE_FRAME_DEBUG").is_some() {
                    log(&format!("framedbg input x{} at {now}", inputs.len()));
                }
                if blanked {
                    blanked = false;
                    screen_off = false;
                    inputs.clear(); // the waking key does nothing else
                    plx_machine::idle::invalidate();
                    log("idle: wake");
                }
            }
            let playing = rig.playing();
            if playing {
                last_input = now;
            }
            // Behind another app nothing plays on: the viewer finds the video paused where they
            // left it, not a later one started unseen (a SponsorBlock skip ran
            // it to its end and "Play next" went on). Checked every frame, not only on the way
            // out: a video still starting then plays once it has loaded. Once a second at most.
            if !foreground && playing && now.wrapping_sub(raising_until) as i32 > 0 {
                if bg_paused_at.is_none_or(|t| now.wrapping_sub(t) >= 1000) {
                    log("player: paused for the background");
                    rig.pause_for_background(now);
                    bg_paused_at = Some(now);
                }
            } else {
                bg_paused_at = None;
            }

            // A speed engine B refused: the same video again, on the system player (the player
            // screen is replaced, so its Mount starts the playback).
            // Held while another app is in front: it would only play there unseen.
            // Held too while a page or a menu covers the player; dropped once its video is left.
            let gone = |v: &str, rig: &AppRig| rig.player_view.video_id != v || rig.player_view.phase == player::Phase::Idle;
            if rig.system_restart.as_ref().is_some_and(|(v, _)| gone(v, &rig)) {
                rig.system_restart = None;
            }
            let at_player = d.top_screen().map(|s| s.name()) == Some("player") || rig.mini.on;
            if let Some((video_id, playlist)) = rig.system_restart.take_if(|_| foreground && at_player) {
                if d.top_screen().map(|s| s.name()) == Some("player") {
                    rig.keep_origin(&video_id);
                    screens::player::carry_dim(&video_id, ui::player_dim());
                    d.request(MachineId::Nav, NavOp::Replace(YtArg::Player { video_id, playlist }));
                } else if rig.mini.on {
                    // No player page to replace: the mini player starts it again in its window.
                    rig.mini_restart(video_id, playlist);
                }
            }
            // The TV took the decoder back: the video starts again where it was once the app is in
            // front and the viewer is back (a key, or a return from another app). Started while
            // another app or the screensaver still holds the decoder, it would only be taken again.
            // (A video the screen saver took was stopped for it, not left.)
            if rig.decoder_restart.as_ref().is_some_and(|(v, _)| gone(v, &rig) && !rig.saver_holds(v)) {
                rig.decoder_restart = None;
            }
            // A screen saver over a paused video took its decoder; gone again: the video is back.
            if rig.screen_saver(saver::starts(), saver::showing()) {
                viewer_back = true;
            }
            // (Under the video's info page it waits until the player is back on top.)
            let on_top = d.pages().last().is_some_and(|(_, n)| *n == "player") || rig.mini.on;
            if rig.decoder_restart.is_none() {
                viewer_back = false;
            } else if foreground && viewer_back && on_top {
                viewer_back = false;
                if let Some((video_id, playlist)) = rig.decoder_restart.take() {
                    let on_player = d.pages().last().is_some_and(|(_, n)| *n == "player");
                    if on_player && rig.player_view.video_id == video_id {
                        log(&format!("decoder taken back: restarting {video_id}"));
                        rig.restart_in_page(video_id, playlist);
                    } else if rig.mini.on && rig.player_view.video_id == video_id {
                        log(&format!("decoder taken back: restarting {video_id} in the mini player"));
                        rig.mini_restart(video_id, playlist);
                    }
                }
            }
            if let Some((player, over, _)) = &play_after_pop {
                let top = d.pages().last().map(|(e, _)| *e);
                if top == Some(*player) {
                    if let Some((_, _, arg)) = play_after_pop.take() {
                        d.request(MachineId::Nav, NavOp::Replace(arg));
                    }
                } else if top != Some(*over) {
                    play_after_pop = None; // the viewer went elsewhere meanwhile
                }
            }
            // Another account came while the player was open: its video was stopped, its page goes.
            if std::mem::take(&mut rig.close_player) && d.pages().iter().any(|(_, n)| *n == "player") {
                close_player(&mut d);
            }
            rig.page_top = d.pages().last().map(|(e, _)| *e);
            if let Some(l) = lounge.as_mut() {
                rig.store.lounge_code = l.code.lock().unwrap().clone();
                let top = d.top_screen().map(|s| s.name());
                // Not the mini player's video: a menu or comments over it belong to a list's card.
                let over_player = rig.player.active() && !rig.mini.on && (ui::comments_open() || ui::menu_open() || matches!(top, Some("comments" | "menu" | "info" | "chapters")));
                let in_player = top == Some("player") || over_player;
                match l.poll(&rig.player_view) {
                    lounge::Action::Play { video_id, start_ms, playlist, videos } => {
                        rig.pending_phone = Some(video_id.clone());
                        if !videos.is_empty() {
                            rig.phone_queue(videos);
                        }
                        if let Some(ms) = start_ms {
                            rig.pending_start = Some((video_id.clone(), ms));
                        }
                        let arg = YtArg::Player { video_id, playlist };
                        // Cast while another app is in front: the app comes to the front for it,
                        // as YouTube's own does (else it would play unseen, or be held paused).
                        if !foreground {
                            raising_until = now.wrapping_add(8000);
                            bring_to_front("the phone's video");
                        }
                        if in_player {
                            replace_player(&mut d, arg, &mut play_after_pop);
                        } else {
                            d.request(MachineId::Nav, NavOp::Push(arg));
                        }
                        last_input = now;
                        rig.last_key_ms = now;
                    }
                    lounge::Action::Queue(videos) => rig.phone_queue(videos),
                    a @ (lounge::Action::Next | lounge::Action::Previous) => {
                        if let Some((video_id, playlist)) = rig.phone_step(matches!(a, lounge::Action::Next)) {
                            rig.pending_phone = Some(video_id.clone());
                            if in_player {
                                replace_player(&mut d, YtArg::Player { video_id, playlist }, &mut play_after_pop);
                            } else if rig.mini.on {
                                rig.mini_play(video_id, playlist);
                            }
                        }
                        last_input = now;
                        rig.last_key_ms = now;
                    }
                    lounge::Action::TogglePause(want_play) => {
                        // (A pause asked for from the phone is the viewer's own, also behind
                        // another app: it is not undone when the app comes back.)
                        rig.phone_pause(want_play);
                        // Someone is there: the page under the mini player lights up, and a
                        // pause on a black page does not count as a window left paused.
                        if rig.mini.on {
                            rig.last_key_ms = now;
                        }
                    }
                    lounge::Action::Seek(ms) => {
                        rig.player.seek_to(ms);
                        if rig.mini.on {
                            rig.last_key_ms = now;
                        }
                    }
                    lounge::Action::Stop => {
                        if in_player {
                            // Also when a BACK is just taking the player to the mini player.
                            rig.leave_stops = true;
                            close_player(&mut d);
                        } else if rig.mini.on {
                            rig.mini_close();
                        }
                    }
                    lounge::Action::Connected(name) => {
                        if rig.store.settings.lounge_connect_notice {
                            rig.store.toast(i18n::tr("{} connected").replace("{}", &name), rig.now_ms);
                        }
                    }
                    lounge::Action::Disconnected(name) => {
                        if rig.store.settings.lounge_connect_notice {
                            rig.store.toast(i18n::tr("{} disconnected").replace("{}", &name), rig.now_ms);
                        }
                        if rig.store.settings.lounge_close_on_disconnect {
                            if in_player {
                                rig.leave_stops = true;
                                close_player(&mut d);
                            } else if rig.mini.on {
                                rig.mini_close();
                            }
                        }
                    }
                    lounge::Action::Key(k) => {
                        use yt_core::lounge::DpadKey as K;
                        const ARROW: u32 = 1 << 30;
                        let (sym, wcode) = match k {
                            K::Up => (82 | ARROW, 0),
                            K::Down => (81 | ARROW, 0),
                            K::Left => (80 | ARROW, 0),
                            K::Right => (79 | ARROW, 0),
                            K::Enter => (13, 0),
                            K::Back => (0, 482),
                        };
                        // The phone's keys come after the remote's were counted: they are keys
                        // to the idle clocks all the same, and the one that wakes a blanked
                        // screen does nothing else.
                        last_input = now;
                        if blanked {
                            blanked = false;
                            screen_off = false;
                            plx_machine::idle::invalidate();
                            log("idle: wake");
                        } else {
                            inputs.push(input::key_input(sym, wcode, 1, tick));
                            inputs.push(input::key_input(sym, wcode, 0, tick));
                        }
                        // (The mini player's page must not dim while it is being used, and the
                        // sleep timer counts them too.)
                        rig.last_key_ms = now;
                    }
                    lounge::Action::None => {}
                }
                l.tick(&rig.player_view, now);
            }

            // The automatic update check found a newer version: ask, on a list screen (never over a
            // video; the question waits until the player is closed).
            if !rig.player.active() && matches!(d.top_screen().map(|s| s.name()), Some("browse" | "feed")) && update::take_prompt() {
                d.request(MachineId::Nav, NavOp::Present(YtArg::UpdatePrompt));
            }
            // The first start after an update: what's new, on a list screen (never over a video;
            // after "Who's watching?", which is its own screen).
            if !rig.player.active() && matches!(d.top_screen().map(|s| s.name()), Some("browse" | "feed")) && whats_new::take_due(now) {
                d.request(MachineId::Nav, NavOp::Push(YtArg::WhatsNew));
            }
            // Back after a long time away: "Who's watching?" on a list screen (never over a video).
            if who_due.is_some_and(|due| now.wrapping_sub(due) as i32 >= 0) {
                who_due = None;
                let on_list = !rig.player.active() && matches!(d.top_screen().map(|s| s.name()), Some("browse" | "feed"));
                if !on_list {
                    screens::accounts::skip_who(); // back to a video: whoever watches it, not now
                } else if screens::accounts::ask_who(&rig.store) {
                    d.request(MachineId::Nav, NavOp::Push(YtArg::WhoIsWatching));
                }
            }
            // Home's microphone could not open the listening app: the search page, to be spoken to
            // over the TV's keyboard.
            #[cfg(not(windows))]
            if mic::take_refused() {
                d.request(MachineId::Nav, NavOp::Push(YtArg::SearchVoice));
            }
            // Deep links: a cold launch's or a relaunch's parameters (`v`, `contentTarget`, a search).
            // Held until the root (Browse) is mounted, so BACK from a linked video lands on Home.
            let fresh = plx_platform::tv::launch::take_all();
            // Started (or brought back) to play or search something: no "Who's watching?" first.
            // Not for any payload: webOS starts the app with one even from the home screen.
            if fresh.iter().any(|raw| deeplink(raw).is_some()) {
                screens::accounts::skip_who();
            }
            links.extend(fresh);
            let ready = d.top_screen().is_some();
            for raw in if ready { std::mem::take(&mut links) } else { Vec::new() } {
                let link = deeplink(&raw);
                // A link (cast, voice search) is activity: it wakes a blanked screen, one a
                // colour button turned off too.
                if link.is_some() {
                    last_input = now;
                    rig.last_key_ms = now;
                    screen_off = false;
                }
                match link {
                    Some(Link::Video(v)) => {
                        log(&format!("launch: play {v}"));
                        let arg = YtArg::Player { video_id: v, playlist: None };
                        let top = d.top_screen().map(|s| s.name());
                        let over_player = rig.player.active() && !rig.mini.on && (ui::comments_open() || ui::menu_open() || matches!(top, Some("comments" | "menu" | "info" | "chapters")));
                        if top == Some("player") || over_player {
                            replace_player(&mut d, arg, &mut play_after_pop);
                        } else {
                            d.request(MachineId::Nav, NavOp::Push(arg));
                        }
                    }
                    Some(Link::Search(_)) if rig.store.settings.child_mode => log("launch: search refused (child mode)"),
                    Some(Link::Search(q)) => {
                        log("launch: search");
                        // Said into the remote: kept like a typed one, so Home gets its row.
                        if rig.store.settings.search_history {
                            let _ = yt_core::search_history::record(&q);
                        }
                        d.request(MachineId::Nav, NavOp::Push(YtArg::Feed(store::FeedKey::Search { query: q, params: None })));
                    }
                    None => {}
                }
            }
            // OLED protection: after the idle time without input (Settings: idle_blank_secs, off by default) and
            // with no video playing, the screen goes black; any input, a phone's command or a
            // video starting brings it back (the waking key itself does nothing else, see above).
            let idle_for = now.wrapping_sub(last_input);
            let blank_after = rig.idle_blank_ms();
            if std::mem::take(&mut rig.screen_off) && !blanked {
                screen_off = true;
            }
            if blanked && !screen_off && blank_after.is_none_or(|ms| idle_for < ms) {
                blanked = false;
                plx_machine::idle::invalidate();
                log("idle: wake");
            } else if !blanked && foreground && (screen_off || blank_after.is_some_and(|ms| idle_for >= ms)) {
                blanked = true;
                log(if screen_off { "idle: screen off" } else { "idle: blank" });
                // One opaque black frame over everything, the video plane included (a paused
                // picture must not stay lit either); nothing is presented while blanked.
                let (x, y, w, h) = plx_base::surface::viewport();
                sdl::glViewport(x, y, w, h);
                plx_gfx::gfx::frame_clear(0.0, 0.0, 0.0);
                sdl::SDL_GL_SwapWindow(win);
            }
            plx_machine::idle::frame_begin(dt);
            images::THUMBS.deliver();
            rig.screen_shown = foreground && !blanked;
            let results = rig.drain(now);
            // Before the mini player takes its share, so that what the pointer sent over its
            // window is seen too (whether the remote reports motion with OK held).
            if std::env::var_os("YTNATIVE_PTR_DEBUG").is_some() {
                use plx_machine::machine::InputKind as K;
                for e in &inputs {
                    match e.kind {
                        K::Pointer { x, y, .. } | K::Click { x, y, .. } => {
                            log(&format!("ptrdbg ({x},{y}) stops={} top={:?}", d.input.hit.front().len(), d.input.hit.top_at(x, y).map(|s| s.key.elem)));
                        }
                        K::Drag { x, y, .. } => log(&format!("ptrdbg drag ({x},{y})")),
                        K::Key { key: plx_machine::machine::Key::Ok, sym: 0, wcode: 0, .. } => log("ptrdbg release"),
                        _ => {}
                    }
                }
            }
            // The mini player's keys and pointer, whatever sent them (the remote, a phone, the
            // dev remote), before the page sees them; then its clocks.
            mini_input(&mut inputs, &mut rig, &mut d, now);
            // Not behind another app: the video is paused there and no key comes, which is
            // not the viewer leaving a paused window alone (it would close, and a decoder
            // taken back meanwhile would have nothing to restart).
            if foreground {
                rig.mini_tick(now, dt * 1000.0);
            }
            // Any input may have moved focus; list screens (settings, menus) don't animate, so
            // nothing else would ask for a present until the next unrelated wake.
            // Pointer edge glide: resting at either edge of the shelf area slides the shelf under it
            // (`InputKind::Pan`, handled by plx's Stack). Left edge: right up to the screen's edge
            // (the sidebar is hidden); not while the sidebar is slid in under the pointer.
            for e in &inputs {
                use plx_machine::machine::InputKind as K;
                match e.kind {
                    K::Pointer { x, y, .. } | K::Drag { x, y, .. } => pointer_at = Some((x, y)),
                    K::PointerHidden | K::Key { .. } => pointer_at = None,
                    _ => {}
                }
            }
            // Top / bottom edge: scroll the page (or step a list); left / right edge on Home: slide
            // the shelf under the pointer. Both after a short rest, easing in, and faster the
            // nearer the pointer is to the very edge (plx-native's edge glide).
            {
                const V_BAND: f32 = 48.0;
                const L_BAND: f32 = 110.0;
                const R_BAND: f32 = 80.0;
                let top = d.top_screen().map(|s| s.name());
                // Over the mini player's window (it sits in the bands) the pointer rests on the
                // window, not at the edge; its moves there do not reach `pointer_at` either.
                let on_mini = rig.mini.hover || rig.mini.grab.is_some();
                let v_side = pointer_at.filter(|_| !mouse_down && !on_mini && (top != Some("player") || ui::comments_open() || ui::menu_open())).and_then(|(_, y)| {
                    if y < V_BAND {
                        Some((1i8, y, V_BAND))
                    } else if y >= 1080.0 - V_BAND {
                        Some((-1i8, 1080.0 - y, V_BAND))
                    } else {
                        None
                    }
                });
                if ui::wheel_scrolls_page(top) {
                    if let Some((dir, share, dt)) = edge_v.frame(v_side, now) {
                        let rows_per_s = if ui::comments_open() { 6.0 } else { 3.5 };
                        inputs.push(input::wheel_event(dir as f32 * rows_per_s * share * dt, tick));
                    }
                } else if let Some(dir) = edge_v.step(v_side, now, 6.0) {
                    inputs.extend(input::wheel(dir as i32, tick));
                }
                let h_side = pointer_at.filter(|&(_, y)| !mouse_down && !on_mini && top == Some("browse") && (120.0..1056.0).contains(&y)).and_then(|(x, _)| {
                    if x >= 1920.0 - R_BAND {
                        Some((1i8, 1920.0 - x, R_BAND))
                    } else if x < L_BAND && !ui::sidebar_shown() {
                        Some((-1i8, x, L_BAND))
                    } else {
                        None
                    }
                });
                if let (Some((dir, share, dt)), Some((x, y))) = (edge_h.frame(h_side, now), pointer_at) {
                    let dx = dir as f32 * 1300.0 * share * dt;
                    inputs.push(plx_machine::machine::InputEvent {
                        at: tick,
                        source: plx_machine::machine::Source::Sdl,
                        kind: plx_machine::machine::InputKind::Pan { dx, x, y },
                    });
                }
            }
            // Idle pointer: hide it after a few seconds without motion (sooner while a video plays
            // full screen; under the mini player the lists are in use).
            if !cursor_hidden && !mouse_down {
                let idle = if rig.player.active() && !rig.mini.on { 3000 } else { 5000 };
                if now.wrapping_sub(cursor_motion_at) > idle {
                    hide_cursor();
                    cursor_hidden = true;
                    pointer_at = None;
                    rig.mini.hover = false;
                    // Screens drop their pointer hover (the player's highlighted OSD button).
                    inputs.push(plx_machine::machine::InputEvent {
                        at: tick,
                        source: plx_machine::machine::Source::Sdl,
                        kind: plx_machine::machine::InputKind::PointerHidden,
                    });
                }
            }
            // The page clock: one redraw when the minute changes (pages are otherwise idle).
            if rig.store.settings.clock_on_pages {
                let minute = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() / 60);
                if minute != clock_minute {
                    clock_minute = minute;
                    plx_machine::present::wake_from_worker();
                }
            }
            let had_input = !inputs.is_empty();
            if had_input {
                input_echo = 3;
            } else if input_echo > 0 {
                input_echo -= 1;
            }
            // A key of a remote among this pass's input (the wheel and the pointer resting at an
            // edge scroll with arrows that carry no code).
            let remote_key = inputs.iter().any(|e| matches!(e.kind, plx_machine::machine::InputKind::Key { sym, wcode, .. } if sym != 0 || wcode != 0));
            let pressed = mouse_down || inputs.iter().any(|e| matches!(e.kind, plx_machine::machine::InputKind::Key { edge: plx_machine::machine::Edge::Down, sym, wcode, .. } if sym != 0 || wcode != 0));
            if pressed {
                child_due = false;
                rig.child_shown.hide();
            }
            // "What's new" is still under the hat: the key that ends the hat must not close it unseen.
            let news = |d: &Dispatcher<YtHost>| d.top_screen().map(|s| s.name()) == Some("whats_new") || d.surfaces_up().iter().any(|(_, n)| *n == "whats_new");
            // (Its release too: OK closes that page on the release.)
            if christmas_key || (christmas.covers() && news(&d)) {
                inputs.retain(|e| match e.kind {
                    plx_machine::machine::InputKind::Key { edge, .. } => {
                        christmas_key = edge != plx_machine::machine::Edge::Up;
                        false
                    }
                    plx_machine::machine::InputKind::Click { .. } => false,
                    _ => true,
                });
            }
            let step_t0 = Instant::now();
            let r = d.frame_with(&mut rig, tick, inputs, results, &mut NoTap, false);
            perf.step(step_t0.elapsed().as_micros() as u64);
            d.prune(&r.unmounted);
            // An arrow that ran off the page's end toward the mini player's window: the window
            // takes the keys (the way to it without a colour button). Not scrolling to a list's
            // end with the wheel or the pointer.
            if mini::arrow_focuses(&rig.mini, rig.store.settings.mini_corner, r.stopped_arrow, remote_key, !d.surfaces_up().is_empty()) {
                rig.mini.focus(now);
                ui::animating();
            }
            // Video previews (Settings > Interface): after this pass's navigation, before the draw.
            preview::frame(
                &preview::Scene {
                    enabled: rig.store.settings.video_previews,
                    top: d.top_screen().map(|s| s.name()),
                    covered: ui::sidebar_shown() || ui::menu_open() || ui::comments_open(),
                    player_active: rig.player.active(),
                    visible: foreground && !blanked,
                },
                now,
            );
            // The video of the card the focus rests on is made ready before OK is pressed.
            let on_list = matches!(d.top_screen().map(|s| s.name()), Some("browse" | "feed")) && !ui::sidebar_shown() && !ui::menu_open();
            let still = foreground && !blanked && !rig.player.active();
            ahead::frame(&rig.session, on_list && still && !rig.store.signed_in && !rig.store.settings.fast_start, now);
            plx_ui::tex::note_queued(&mut d.budget);

            let present = foreground && !blanked && (r.presented || had_input || input_echo > 0 || ui::take_animating() || plx_machine::idle::should_present(now) || plx_ui::tex::has_pending());
            // Simulator: a requested screenshot forces a full draw of the current state.
            #[cfg(windows)]
            let present = present || remote.as_ref().is_some_and(|r| r.shot_pending());
            if present {
                let draw_t0 = Instant::now();
                plx_gfx::text::begin_frame();
                // plx's per-frame resets that its own app loop makes (ours must too): the card
                // motion history keeps only the previous and current frame's samples (without this
                // it grew by every card drawn on every frame and each draw scanned all of it, so
                // the lists got slower and slower), and the straighten pass's draw ledger.
                plx_ui::card_motion::begin_frame(now);
                plx_gfx::gfx::straighten::frame_begin();
                let (x, y, w, h) = plx_base::surface::viewport();
                sdl::glViewport(x, y, w, h);
                // Keep the video plane visible under the player's own overlays and menus.
                // Only while the player or one of its overlays is on top: a full page opened from the
                // player (Search, Settings, a channel) must not be see-through.
                let top = d.top_screen().map(|s| s.name());
                // Not for the mini player's video: the page under a card's menu stays opaque, and
                // the window gets its own hole below.
                let video = (rig.player.active() && !rig.mini.on && matches!(top, Some("player" | "menu" | "comments" | "info" | "chapters")))
                    || d.top_screen().map(|s| s.render()) == Some(plx_ui::screen::RenderStrategy::VideoPlane);
                // A switched-off screen: black, also what one player fades through into the next.
                let dark = top == Some("player") && screens::player::dark();
                ui::ground_black(dark);
                if dark {
                    plx_gfx::gfx::frame_clear(0.0, 0.0, 0.0);
                } else if video {
                    // Alpha 0: the compositor shows the hardware video plane through the UI plane.
                    plx_gfx::gfx::frame_clear_through();
                } else {
                    let c = ui::bg_rgb();
                    plx_gfx::gfx::frame_clear(c.0, c.1, c.2);
                }
                preview::begin_draw();
                plx_ui::guard(|| {
                    d.draw(&mut rig, true);
                });
                preview::punch();
                mini_draw(&rig);
                // (On the whole screen, as the TV's launch picture was: not in "Screen size".)
                let (mut fw, mut fh) = (0, 0);
                sdl::SDL_GL_GetDrawableSize(win, &mut fw, &mut fh);
                sdl::glViewport(0, 0, fw, fh);
                if top == Some("browse") && !christmas.covers() {
                    if std::mem::take(&mut child_due) {
                        rig.child_shown.show(now);
                    }
                    rig.child_shown.draw(now);
                }
                christmas.draw(&rig.store, pressed || !matches!(top, None | Some("browse" | "whats_new")) || d.surfaces_up().iter().any(|(_, n)| *n != "whats_new"), now);
                sdl::glViewport(x, y, w, h);
                tvhealth::draw();
                #[cfg(windows)]
                if let Some(r) = remote.as_mut() {
                    let (mut dw, mut dh) = (0, 0);
                    sdl::SDL_GL_GetDrawableSize(win, &mut dw, &mut dh);
                    r.take_shots(dw, dh);
                }
                #[cfg(not(windows))]
                if let Some(r) = remote.as_mut() {
                    let (mut dw, mut dh) = (0, 0);
                    sdl::SDL_GL_GetDrawableSize(win, &mut dw, &mut dh);
                    r.take_shot(dw, dh);
                }
                perf.draw(draw_t0.elapsed().as_micros() as u64);
                if std::env::var_os("YTNATIVE_FRAME_DEBUG").is_some() {
                    log(&format!("framedbg draw {} us at {}", draw_t0.elapsed().as_micros(), now));
                }
                // While a webOS 4 (ACB) plane is slaved to this surface: re-assert the empty opaque
                // region on every frame, committed by the swap (plx-native does the same).
                if plx_machine::idle::video_plane_bound() {
                    wl::clear_opaque_region();
                }
                sdl::SDL_GL_SwapWindow(win);
                plx_gfx::gfx::blur_frame_end();
                plx_gfx::gfx::region_frame_end();
                plx_gfx::gfx::snapshot_frame_end();
                plx_gfx::gfx::field_frame_end();
                plx_gfx::gfx::ground_probes_frame_end();
                plx_machine::idle::note_present(now);
                // The video plane's boot (webOS 4: the ACB handle) once a frame is up: after GL,
                // SDL's app registration and the LS2 bus, as plx-native boots it.
                #[cfg(not(windows))]
                if !plane_booted {
                    plane_booted = true;
                    vplane::boot();
                }
            } else {
                plx_gfx::text::warm_fonts_idle(2000, now_us);
                sdl::SDL_Delay(plx_machine::idle::IDLE_POLL_MS);
            }
        }
        log("ytnative: exit");
        // A video still in the mini player ends here: where it was is remembered.
        if rig.mini.on {
            rig.mini_close();
        } else if rig.player.active() {
            rig.stop_video(); // the full-screen player's likewise
        }
        // On the TV: unload the video, then leave at once. Tearing SDL down crashed every exit
        // (SIGSEGV in libSDL2 on its timer thread while SDL_Quit and the libraries' exit
        // handlers freed what it used); the system releases the window, the bus and the rest
        // with the process anyway.
        #[cfg(not(windows))]
        {
            rig.player.stop();
            libc::_exit(0);
        }
        #[cfg(windows)]
        sdl::SDL_Quit();
    }
}

/// A colour button with an action of its own was pressed. It never reaches the page's input, so
/// under the mini player it is counted as a key here: a dimmed page lights up, and on a black
/// one that is all the press does (its action would run unseen).
fn color_press(act: &str, rig: &mut AppRig, d: &mut Dispatcher<YtHost>, now: u32) {
    let black = rig.mini.on && rig.mini.black();
    rig.last_key_ms = now;
    if black {
        ui::animating();
        return;
    }
    color_key(act, rig, d);
}

/// The mini player's share of this pass's input: its keys and its pointer events are taken out of
/// `inputs` ([`mini::filter`]) and what they ask for is done.
fn mini_input(inputs: &mut Vec<plx_machine::machine::InputEvent<u32>>, rig: &mut AppRig, d: &mut Dispatcher<YtHost>, now: u32) {
    let before = inputs.len();
    let (corner, size) = (rig.store.settings.mini_corner, rig.store.settings.mini_size);
    let surface_up = !d.surfaces_up().is_empty();
    let black = rig.mini.black();
    for act in mini::filter(&mut rig.mini, corner, size, surface_up, black, now, inputs) {
        match act {
            // Dragged to another corner or size; remembered once the drag is over.
            mini::Do::Place { corner, size, save } => {
                rig.store.settings.mini_corner = corner;
                rig.store.settings.mini_size = size;
                if save {
                    log(&format!("mini: corner {corner} size {size}"));
                    rig.save_settings();
                }
            }
            mini::Do::Pause(_) => {
                if rig.player_view.phase.takes_play_key() {
                    rig.mini_toggle_pause();
                }
            }
            mini::Do::Close => rig.mini_close(),
            // The player's page asks for the video the window plays, and is given its playback.
            mini::Do::Expand => match rig.mini_expand_arg() {
                Some(arg) => d.request(MachineId::Nav, NavOp::Push(arg)),
                None => rig.mini.expanding = None, // nothing opens: no key is held back for it
            },
        }
    }
    // The picture goes with a window the pointer is carrying in this same frame (the hole is
    // drawn where the window is now).
    if rig.mini.carried() {
        rig.mini_place();
    }
    // What was taken changed the window, not the page: a frame is due all the same.
    if inputs.len() != before {
        ui::animating();
    }
}

/// The mini player over the drawn page: the page dimmed (`scrim`), the hole the video shows
/// through, the red dot and the progress line while the remote is in use, and the window's
/// frame and buttons while the window is. Nothing at all over a window nobody is using (an
/// OLED panel keeps what stays lit).
fn mini_draw(rig: &AppRig) {
    use plx_ui::Rect;
    let m = &rig.mini;
    if !m.on {
        return;
    }
    let p = plx_ui::Painter::root();
    let [x, y, w, h] = m.now;
    if m.scrim > 0.0 {
        ui::fill(p, Rect::new(0.0, 0.0, 1920.0, 1080.0), 0.0, [0.0, 0.0, 0.0, m.scrim]);
    }
    // Alpha 0 where the picture is: the compositor shows the video plane through it.
    plx_gfx::gfx::clip_set(x, y, w, h);
    plx_gfx::gfx::frame_clear_through();
    plx_gfx::gfx::clip_clear();
    let st = &rig.player_view;
    // Windows simulator: no video plane; mark where the picture would be, and what plays.
    #[cfg(windows)]
    {
        let s = &rig.store.settings;
        let corner = ["TL", "TR", "BL", "BR"][s.mini_corner.min(3) as usize];
        let size = ["S", "M", "L"][s.mini_size.min(2) as usize];
        let phase = match &st.phase {
            player::Phase::Playing => "playing",
            player::Phase::Paused => "paused",
            player::Phase::Ended => "ended",
            player::Phase::Failed(_) => "failed",
            _ => "loading",
        };
        ui::fill(p, Rect::new(x, y, w, h), 0.0, [0.10, 0.14, 0.22, 1.0]);
        // (Beside the red dot.)
        ui::text_raw(p, &format!("mini {corner} {size} {} {phase}", ui::fmt_time(st.position_ms)), x + 40.0, y + 14.0, 22, ui::DIM, ui::ALIGN_LEFT, false);
    }
    const RING: f32 = 3.0;
    let black = m.black();
    // The red button is this window's: a dot of its colour while the remote is in use, until
    // the buttons stand there for it.
    let dot = mini::dot_alpha(m.remind, m.row, black);
    if dot > 0.0 {
        let [dx, dy, side] = mini::dot(m.now);
        ui::fill(p, Rect::new(dx, dy, side, side), side / 2.0, [0.90, 0.11, 0.14, dot]);
    }
    // How far the video is, along the bottom: with the remote in use, or with the frame.
    let line = mini::line_alpha(m.remind, m.chrome, black);
    if line > 0.0 && st.duration_ms > 0 {
        let (bx, by, bw) = (x + RING, y + h - RING - 4.0, w - 2.0 * RING);
        let share = (st.position_ms as f32 / st.duration_ms as f32).clamp(0.0, 1.0);
        let mut done = ui::accent();
        done[3] *= line;
        ui::fill(p, Rect::new(bx, by, bw, 4.0), 0.0, [1.0, 1.0, 1.0, 0.3 * line]);
        ui::fill(p, Rect::new(bx, by, bw * share, 4.0), 0.0, done);
    }
    let a = m.chrome;
    if a <= 0.0 {
        return;
    }
    let white = [1.0, 1.0, 1.0, a];
    let mut accent = ui::accent();
    accent[3] *= a;
    // The frame: four strips along the window's edges.
    for r in [Rect::new(x, y, w, RING), Rect::new(x, y + h - RING, w, RING), Rect::new(x, y + RING, RING, h - 2.0 * RING), Rect::new(x + w - RING, y + RING, RING, h - 2.0 * RING)] {
        ui::fill(p, r, 0.0, accent);
    }
    // The buttons, while the window has the keys or the pointer (`row`; with the frame, never
    // without it).
    let row = a * m.row;
    // Paused, and no button there to say so: two bars in the middle.
    if st.phase == player::Phase::Paused && row < 1.0 {
        let bars = [1.0, 1.0, 1.0, a - row];
        let (cx, cy, bh) = (x + w / 2.0, y + h / 2.0, (h * 0.22).max(8.0));
        let bw = bh * 0.3;
        ui::fill(p, Rect::new(cx - bw * 1.6, cy - bh / 2.0, bw, bh), 0.0, bars);
        ui::fill(p, Rect::new(cx + bw * 0.6, cy - bh / 2.0, bw, bh), 0.0, bars);
    }
    let corner = rig.store.settings.mini_corner.min(3);
    if row > 0.0 {
        use ui::icon::Kind;
        // The picked one as the player's focused button is: white, its icon dark.
        let lit = m.lit(mini::rect(corner, rig.store.settings.mini_size));
        let play = matches!(st.phase, player::Phase::Paused | player::Phase::Ended);
        for (b, [bx, by, side, _]) in mini::BUTTONS.into_iter().zip(mini::buttons(m.now)) {
            let hot = lit == Some(b);
            let (ground, ink) = if hot { ([1.0, 1.0, 1.0, 0.92 * row], [0.05, 0.05, 0.07, row]) } else { ([0.0, 0.0, 0.0, 0.62 * row], [1.0, 1.0, 1.0, row]) };
            ui::fill(p, Rect::new(bx, by, side, side), side / 2.0, ground);
            let (kind, filled) = match b {
                mini::Button::Pause if play => (Kind::Play, true),
                mini::Button::Pause => (Kind::Pause, true),
                mini::Button::Expand => (Kind::Expand, false),
                mini::Button::Close => (Kind::Close, false),
            };
            let sz = (side * 0.5).round();
            ui::icon::draw(p, kind, Rect::new(bx + (side - sz) / 2.0, by + (side - sz) / 2.0, sz, sz), ink, filled);
        }
    }
    // Under the pointer, where a drag resizes: an angle in the corner that faces the middle of
    // the screen.
    if m.hover || m.grab.is_some() {
        const ARM: f32 = 28.0;
        const THICK: f32 = 5.0;
        let (gx, gy) = (if corner & 1 == 1 { x + RING } else { x + w - RING }, if corner & 2 == 2 { y + RING } else { y + h - RING });
        let (sx, sy) = (if corner & 1 == 1 { 1.0 } else { -1.0 }, if corner & 2 == 2 { 1.0 } else { -1.0 });
        ui::fill(p, Rect::new(gx.min(gx + sx * ARM), gy.min(gy + sy * THICK), ARM, THICK), 0.0, white);
        ui::fill(p, Rect::new(gx.min(gx + sx * THICK), gy.min(gy + sy * ARM), THICK, ARM), 0.0, white);
    }
}

/// A remapped colour button (settings → Remote control).
/// Play (450), pause (72) and play/pause (261) while an overlay sits on the playing video.
/// Returns true when the key was taken (`down`: the press, not the release or a repeat). On a
/// blanked screen the press only wakes it (`wake`).
fn media_key_over_overlay(wcode: u32, down: bool, rig: &mut AppRig, d: &Dispatcher<YtHost>, blanked: bool, wake: &mut bool) -> bool {
    if !matches!(wcode, 450 | 72 | 261) || !rig.player.active() {
        return false;
    }
    // Presented overlays (comments, the options menu, chapters) are not the dispatcher's top
    // page, so they are recognised by the flags they keep; "info" is a pushed page.
    let overlay = ui::comments_open() || ui::menu_open() || d.top_screen().map(|s| s.name()) == Some("info");
    if !overlay {
        return false;
    }
    if down && blanked {
        *wake = true;
    } else if down {
        rig.last_key_ms = rig.now_ms;
        // (One that ended plays again, as with the player's own button.)
        if rig.player_view.phase.takes_play_key() {
            rig.viewer_play_pause();
        }
    }
    true
}

/// Which colour button (0 red, 1 green, 2 yellow, 3 blue) a key code is. The TV's remote sends
/// LG's own codes 486 to 489 (measured on a webOS set); the web codes 403 to 406 are what the
/// simulator and other remotes send.
fn color_index(wcode: u32) -> Option<usize> {
    match wcode {
        403..=406 => Some((wcode - 403) as usize),
        486..=489 => Some((wcode - 486) as usize),
        _ => None,
    }
}

/// A colour button pressed again closes what it opened: when the top page is one of `names` (and
/// no panel covers it), the pages from the first of them up go, back to the page under them.
/// `false` when there is nothing of that kind on top (the button then opens it).
fn close_pages(d: &mut Dispatcher<YtHost>, names: &[&str]) -> bool {
    if !d.surfaces_up().is_empty() {
        return false;
    }
    let pages = d.pages();
    if !pages.last().is_some_and(|(_, n)| names.contains(n)) {
        return false;
    }
    // The first of the run of such pages on top, and the page under it.
    let mut i = pages.len() - 1;
    while i > 0 && names.contains(&pages[i - 1].1) {
        i -= 1;
    }
    match i.checked_sub(1) {
        Some(under) => {
            d.request(MachineId::Nav, NavOp::PopTo(pages[under].0));
            true
        }
        None => false, // the root page: nothing to go back to
    }
}

/// The player's page and what lies above it (the video's info). One page op commits per frame
/// (the newest parked one wins), so the player and what is over it go in one `PopTo`.
fn close_player(d: &mut Dispatcher<YtHost>) {
    let pages = d.pages();
    match pages.iter().rposition(|(_, n)| *n == "player") {
        Some(i) if i > 0 => d.request(MachineId::Nav, NavOp::PopTo(pages[i - 1].0)),
        _ => d.request(MachineId::Nav, NavOp::Pop),
    }
}

/// A video waiting to replace the player: (the player's entry, the top page over it, the video).
type AfterPop = (plx_machine::machine::EntryId, plx_machine::machine::EntryId, YtArg);

/// Another video on the player: a page over it (the video's info) is closed first, and the
/// replace waits in `after` until the player is on top again (one page op per frame).
fn replace_player(d: &mut Dispatcher<YtHost>, arg: YtArg, after: &mut Option<AfterPop>) {
    let pages = d.pages();
    match pages.iter().rposition(|(_, n)| *n == "player") {
        Some(i) if i + 1 < pages.len() => {
            d.request(MachineId::Nav, NavOp::PopTo(pages[i].0));
            *after = Some((pages[i].0, pages[pages.len() - 1].0, arg));
        }
        _ => d.request(MachineId::Nav, NavOp::Replace(arg)),
    }
}

fn color_key(act: &str, rig: &mut AppRig, d: &mut Dispatcher<YtHost>) {
    match act {
        "search" if rig.store.settings.child_mode => {}
        "search" if close_pages(d, &["search"]) => {}
        "search" => {
            rig.pause_under_page();
            d.request(MachineId::Nav, NavOp::Push(YtArg::Search));
        }
        "settings" if close_pages(d, &["settings", "pin"]) => {}
        "settings" => {
            let locked = !rig.store.settings.settings_pin.is_empty();
            rig.pause_under_page();
            d.request(
                MachineId::Nav,
                NavOp::Push(if locked { YtArg::Pin(host::PinPurpose::OpenSettings) } else { YtArg::Settings(host::SettingsPage::Root) }),
            );
        }
        "switch child" => {
            if rig.switch_child() {
                rig.close_player = false; // all pages close, down to Home
                for (entry, _) in d.surfaces_up().into_iter().rev() {
                    d.request(MachineId::Nav, NavOp::Dismiss(entry));
                }
                let pages = d.pages();
                if pages.len() > 1 {
                    d.request(MachineId::Nav, NavOp::PopTo(pages[0].0));
                }
            }
        }
        "accounts" if close_pages(d, &["accounts"]) => {}
        "accounts" => {
            rig.pause_under_page();
            d.request(MachineId::Nav, NavOp::Push(YtArg::Accounts));
        }
        "subtitles" => {
            rig.store.settings.subtitles = !rig.store.settings.subtitles;
            rig.save_settings();
            let msg = if rig.store.settings.subtitles { "Subtitles on" } else { "Subtitles off" };
            rig.store.toast = Some((msg.into(), rig.now_ms + 2500));
        }
        "speed" if !rig.player.active() => rig.store.toast = Some(("No video is playing".into(), rig.now_ms + 2500)),
        "speed" => {
            const R: [f32; 7] = [0.75, 1.0, 1.25, 1.5, 1.75, 2.0, 0.5];
            let cur = rig.speed_now();
            let i = R.iter().position(|r| (r - cur).abs() < 0.01).map_or(1, |i| (i + 1) % R.len());
            rig.set_speed(R[i]);
            rig.remember_speed(R[i]);
            rig.store.toast = Some((format!("{}x", R[i]), rig.now_ms + 2500));
        }
        // Pressed again: the comments (replies included) or the chapters close.
        "comments" | "chapters" if d.surfaces_up().iter().any(|(_, n)| *n == act) => {
            for (entry, name) in d.surfaces_up().into_iter().rev() {
                if name == act {
                    d.request(MachineId::Nav, NavOp::Dismiss(entry));
                }
            }
        }
        "video info" if close_pages(d, &["info"]) => {}
        // The playing video's comments, info page or chapters, from the player (the controls or a
        // suggestion may be up; another panel over it is left alone).
        "comments" | "video info" | "chapters" => {
            let video_id = rig.player_view.video_id.clone();
            let top = d.top_screen().map(|s| s.name());
            if !rig.player.active() || video_id.is_empty() {
                rig.store.toast = Some(("No video is playing".into(), rig.now_ms + 2500));
            } else if top != Some("player") || ui::comments_open() || ui::menu_open() {
                // Already open, or another panel is up: nothing to do.
            } else if act == "chapters" {
                if rig.player_view.extras.watch.as_ref().is_some_and(|w| !w.chapters.is_empty()) {
                    d.request(MachineId::Nav, NavOp::Present(YtArg::Chapters));
                } else {
                    rig.store.toast = Some(("No chapters".into(), rig.now_ms + 2500));
                }
            } else if act == "comments" {
                // As the player's own button: none in child mode, nor for a kids profile.
                if rig.store.settings.child_mode || rig.store.kids {
                    return;
                }
                d.request(MachineId::Nav, NavOp::Present(YtArg::Comments(video_id)));
            } else {
                d.request(MachineId::Nav, NavOp::Push(YtArg::Info));
            }
        }
        "screen off" => rig.screen_off = true,
        // The keys go to the mini player's window, or back to the page (not under a menu or a
        // panel, whose keys they are).
        "mini player" if rig.mini.on => {
            if d.surfaces_up().is_empty() {
                if rig.mini.focused {
                    rig.mini.focused = false;
                    rig.mini.touched_ms = rig.now_ms;
                } else {
                    rig.mini.focus(rig.now_ms);
                }
            }
            ui::animating();
        }
        "mini player" if !rig.player.active() => rig.store.toast = Some(("No video is playing".into(), rig.now_ms + 2500)),
        _ => {}
    }
}

/// Hides LG's Magic Remote pointer (`SDL_webOSCursorVisibility(0)`); the compositor shows it again
/// by itself on the next motion. Native SDL apps get no idle hide from the system, so the app does
/// it: after a few seconds without motion, and at once on an arrow key (as plx-native does).
#[cfg(not(windows))]
fn hide_cursor() {
    type F = unsafe extern "C" fn(std::ffi::c_int) -> std::ffi::c_int;
    static FN: std::sync::OnceLock<Option<F>> = std::sync::OnceLock::new();
    let f = FN.get_or_init(|| {
        let name = CString::new("SDL_webOSCursorVisibility").unwrap();
        let p = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
        if p.is_null() {
            log("cursor: no SDL_webOSCursorVisibility");
            None
        } else {
            Some(unsafe { std::mem::transmute::<*mut libc::c_void, F>(p) })
        }
    });
    if let Some(f) = f {
        unsafe { f(0) };
    }
}
#[cfg(windows)]
fn hide_cursor() {}

enum Link {
    Video(String),
    Search(String),
}

/// A URL query value: `+` and `%xx` undone.
fn unescape(s: &str) -> String {
    let s = s.replace('+', " ");
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok());
            if let Some(x) = hex {
                out.push(x);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// What a launch payload asks for: SAM's `{"parameters":{…}}`, or the parameters themselves, with
/// `v` / `videoId`, `query`, or a `contentTarget` such as `https://www.youtube.com/tv?v=ID`,
/// `youtu.be/ID`, `v=ID` or `search_query=…` (what LG's voice search and SmartTube links send).
fn deeplink(raw: &str) -> Option<Link> {
    let j: serde_json::Value = serde_json::from_str(raw).ok()?;
    let p = if j["parameters"].is_object() { &j["parameters"] } else { &j };
    let valid = |s: &str| s.len() == 11 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    for k in ["v", "videoId"] {
        if let Some(v) = p[k].as_str().filter(|v| valid(v)) {
            return Some(Link::Video(v.into()));
        }
    }
    if let Some(q) = p["query"].as_str().filter(|q| !q.trim().is_empty()) {
        return Some(Link::Search(q.trim().into()));
    }
    let target = p["contentTarget"].as_str()?;
    let query = target.split(['?', '#']).skip(1).flat_map(|q| q.split('&'));
    let mut pairs: Vec<(&str, &str)> = query.filter_map(|kv| kv.split_once('=')).collect();
    if !target.contains('?') {
        pairs.extend(target.split('&').filter_map(|kv| kv.split_once('=')));
    }
    if let Some((_, v)) = pairs.iter().find(|(k, v)| *k == "v" && valid(v)) {
        return Some(Link::Video((*v).into()));
    }
    if let Some((_, q)) = pairs.iter().find(|(k, _)| *k == "search_query" || *k == "q") {
        return Some(Link::Search(unescape(q)));
    }
    if let Some(id) = target.split("youtu.be/").nth(1).map(|r| &r[..r.find(['?', '&', '/']).unwrap_or(r.len())]).filter(|v| valid(v)) {
        return Some(Link::Video(id.into()));
    }
    None
}

#[cfg(test)]
mod deeplink_tests {
    use super::*;

    #[test]
    fn the_own_folder_takes_the_files_over_once() {
        let data = std::env::temp_dir().join(format!("ytnative-own-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("settings.json"), "old").unwrap();
        std::fs::write(data.join("token.json"), "t").unwrap();
        let own = super::own_folder(&data).unwrap();
        assert_eq!(std::fs::read_to_string(own.join("settings.json")).unwrap(), "old");
        std::fs::write(own.join("settings.json"), "new").unwrap();
        std::fs::remove_file(own.join("token.json")).unwrap();
        assert_eq!(super::own_folder(&data), Some(own.clone()));
        assert_eq!(std::fs::read_to_string(own.join("settings.json")).unwrap(), "new", "not overwritten");
        assert!(!own.join("token.json").exists(), "a sign-out stays");
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn links() {
        let v = |raw: &str| match deeplink(raw) {
            Some(Link::Video(v)) => v,
            _ => String::new(),
        };
        assert_eq!(v(r#"{"parameters":{"v":"aqz-KE-bpKQ"}}"#), "aqz-KE-bpKQ");
        assert_eq!(v(r#"{"contentTarget":"https://www.youtube.com/tv?v=aqz-KE-bpKQ&t=3"}"#), "aqz-KE-bpKQ");
        assert_eq!(v(r#"{"contentTarget":"v=aqz-KE-bpKQ"}"#), "aqz-KE-bpKQ");
        assert_eq!(v(r#"{"contentTarget":"https://youtu.be/aqz-KE-bpKQ?t=1"}"#), "aqz-KE-bpKQ");
        assert!(matches!(deeplink(r#"{"contentTarget":"search_query=big+buck%20bunny"}"#), Some(Link::Search(q)) if q == "big buck bunny"));
        assert!(deeplink(r#"{"parameters":{}}"#).is_none());
        // What webOS hands a start from the home screen: not a link, so "Who's watching?" stays.
        assert!(deeplink(r#"{"event":"launch","reason":"com.webos.app.home","appId":"io.github.danzig666.ytnative","parameters":{},"interfaceVersion":2}"#).is_none());
    }
}

/// Asks the TV to bring this app to the front (a phone cast to it while another app was there).
pub fn bring_to_front(why: &str) {
    log(&format!("front: bringing the app to the front for {why}"));
    #[cfg(not(windows))]
    std::thread::spawn(|| {
        let payload = format!(r#"{{"id":"{}"}}"#, plx_base::paths::app_id());
        match crate::ls2::Luna::sdl_app() {
            Ok(luna) => {
                let r = luna.call("luna://com.webos.applicationManager/launch", &payload);
                log(&format!("front: launch -> {r}"));
            }
            Err(e) => log(&format!("front: no app connection to come to the front: {e}")),
        }
    });
}
