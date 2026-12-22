//! "Link with TV code": runs YouTube's Lounge session on a worker so a phone can cast to and
//! control the app. Commands arrive here and are turned into navigation / player actions by the
//! main loop; playback state is reported back to the phone.

use crate::player::Phase;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use yt_core::lounge::{Command, DpadKey, Event, LoungeScreen, NowPlaying, PlayerState, Status};

pub struct Lounge {
    commands: Receiver<Command>,
    events: Sender<Event>,
    /// Pairing code for the settings page ("xxx xxx xxx xxx").
    pub code: Arc<Mutex<Option<String>>>,
    /// DIAL server (phone cast menu); `None` when off or the ports are taken.
    _dial: Arc<Mutex<Option<yt_core::lounge::dial::DialServer>>>,
    last_report_ms: u32,
    last_phase: Phase,
    last_video: String,
}

/// What a command asks the main loop to do.
pub enum Action {
    /// (`videos`: the phone's own queue, when it is not a playlist of YouTube's.)
    Play { video_id: String, start_ms: Option<u64>, playlist: Option<String>, videos: Vec<String> },
    /// The phone's queue changed around the video that plays.
    Queue(Vec<String>),
    Next,
    Previous,
    TogglePause(bool),
    Seek(u64),
    Stop,
    Key(DpadKey),
    /// A phone connected / disconnected (its name).
    Connected(String),
    Disconnected(String),
    None,
}

impl Lounge {
    pub fn start(device_name: &str, dial: bool) -> anyhow::Result<Lounge> {
        let (cmd_tx, commands) = channel();
        let (events, ev_rx) = channel();
        let code = Arc::new(Mutex::new(None));
        let server = Arc::new(Mutex::new(None));
        let (code_slot, dial_slot, name) = (code.clone(), server.clone(), device_name.to_string());
        // The first start asks YouTube for the screen's identity: on a worker, and again until the
        // network is there (the TV may start the app before it is).
        let spawned = plx_base::task::spawn("lounge", move || {
            let mut wait = 5;
            let screen = loop {
                let made = yt_core::net::builder()
                    .timeout(std::time::Duration::from_secs(90))
                    .build()
                    .map_err(anyhow::Error::from)
                    .and_then(|http| LoungeScreen::new(http, &name));
                match made {
                    Ok(s) => break s,
                    Err(e) => crate::log(&format!("lounge: not started, trying again in {wait} s: {e:#}")),
                }
                std::thread::sleep(std::time::Duration::from_secs(wait));
                wait = (wait * 2).min(300);
            };
            if dial {
                *dial_slot.lock().unwrap() = start_dial(&screen, &name, cmd_tx.clone());
            }
            let coder = screen.clone();
            // Keep a fresh pairing code available while the app runs (codes expire after ~5 min).
            plx_base::task::spawn("lounge-code", move || loop {
                match coder.pairing_code() {
                    Ok(c) => *code_slot.lock().unwrap() = Some(c),
                    Err(e) => crate::log(&format!("lounge: pairing code: {e:#}")),
                }
                std::thread::sleep(std::time::Duration::from_secs(60));
            });
            // What was played meanwhile is old news.
            while ev_rx.try_recv().is_ok() {}
            screen.run(cmd_tx, ev_rx);
        });
        anyhow::ensure!(spawned.is_some(), "could not start the worker thread");
        Ok(Lounge { commands, events, code, _dial: server, last_report_ms: 0, last_phase: Phase::Idle, last_video: String::new() })
    }

    /// Main thread, every frame: next command, if any, as an action.
    pub fn poll(&mut self, status: &crate::player::Status) -> Action {
        let Ok(cmd) = self.commands.try_recv() else { return Action::None };
        crate::log(&log_text(&cmd));
        match cmd {
            // A queue change for the video already playing: keep playing it.
            Command::UpdatePlaylist(p) if p.video_id == status.video_id => match own_queue(&p) {
                v if v.is_empty() => Action::None,
                v => Action::Queue(v),
            },
            Command::SetPlaylist(p) | Command::UpdatePlaylist(p) if !p.video_id.is_empty() => {
                let videos = own_queue(&p);
                Action::Play {
                    start_ms: p.current_time.map(|t| (t * 1000.0) as u64),
                    playlist: p.list_id.filter(|l| !is_queue_id(l)),
                    videos,
                    video_id: p.video_id,
                }
            }
            Command::SetVideo { video_id, current_time } => Action::Play { video_id, start_ms: current_time.map(|t| (t * 1000.0) as u64), playlist: None, videos: Vec::new() },
            Command::Next => Action::Next,
            Command::Previous => Action::Previous,
            Command::Play => Action::TogglePause(true),
            Command::Pause => Action::TogglePause(false),
            Command::SeekTo(t) => Action::Seek((t * 1000.0) as u64),
            Command::StopVideo => Action::Stop,
            Command::Dpad(k) => Action::Key(k),
            Command::GetNowPlaying => {
                self.report(status, true);
                Action::None
            }
            Command::RemoteConnected(d) => {
                self.report(status, true);
                Action::Connected(device_name(&d))
            }
            Command::RemoteDisconnected(d) => Action::Disconnected(device_name(&d)),
            _ => Action::None,
        }
    }

    /// Main thread, every frame: tell the phones what is playing (on change, else every 3 s).
    pub fn tick(&mut self, status: &crate::player::Status, now_ms: u32) {
        let changed = status.phase != self.last_phase || status.video_id != self.last_video;
        if changed || (status.phase == Phase::Playing && now_ms.wrapping_sub(self.last_report_ms) > 3000) {
            self.report(status, changed);
            self.last_report_ms = now_ms;
            self.last_phase = status.phase.clone();
            self.last_video = status.video_id.clone();
        }
    }

    fn report(&self, s: &crate::player::Status, now_playing: bool) {
        let state = match s.phase {
            Phase::Playing => PlayerState::Playing,
            Phase::Paused => PlayerState::Paused,
            Phase::Ended => PlayerState::Ended,
            Phase::Resolving | Phase::Loading => PlayerState::Buffering,
            _ => PlayerState::Unstarted,
        };
        let st = Status {
            state,
            current_time: s.position_ms as f64 / 1000.0,
            duration: s.duration_ms as f64 / 1000.0,
            loaded_time: s.position_ms as f64 / 1000.0,
            cpn: None,
        };
        if now_playing {
            let np = (!s.video_id.is_empty()).then(|| NowPlaying { video_id: s.video_id.clone(), status: st.clone(), list_id: None, current_index: None });
            let _ = self.events.send(Event::NowPlaying(np));
        }
        let _ = self.events.send(Event::StateChange(st));
    }
}

/// The list id a phone gives the queue it made itself ("RQ..."): no playlist YouTube would open.
fn is_queue_id(list_id: &str) -> bool {
    list_id.is_empty() || list_id.starts_with("RQ")
}

/// The videos of the phone's own queue, when it has more than the one that plays.
fn own_queue(p: &yt_core::lounge::Playlist) -> Vec<String> {
    let own = p.list_id.as_deref().is_none_or(is_queue_id);
    if own && p.video_ids.len() > 1 && p.video_ids.contains(&p.video_id) {
        p.video_ids.clone()
    } else {
        Vec::new()
    }
}

/// A command as the log shows it. Devices are logged by type and pairing only: their names, ids
/// and `user` (the phone's Google account name) are personal. Unknown commands keep only their
/// name, since their payload is unchecked.
fn log_text(cmd: &Command) -> String {
    let device = |d: &yt_core::lounge::Device| format!("{} via {}", or_unknown(&d.device_type), or_unknown(&d.pairing_type));
    match cmd {
        Command::RemoteConnected(d) => format!("lounge: remote connected ({})", device(d)),
        Command::RemoteDisconnected(d) => format!("lounge: remote disconnected ({})", device(d)),
        Command::LoungeStatus { devices, .. } => {
            format!("lounge: status, {} device(s): {}", devices.len(), devices.iter().map(device).collect::<Vec<_>>().join(", "))
        }
        Command::Unknown { name, .. } => format!("lounge: unknown command {name}"),
        c => format!("lounge: {c:?}"),
    }
}

fn or_unknown(s: &str) -> &str {
    if s.is_empty() {
        "?"
    } else {
        s
    }
}

/// A phone's name for messages.
fn device_name(d: &yt_core::lounge::Device) -> String {
    [&d.name, &d.client_name].into_iter().find(|n| !n.trim().is_empty()).cloned().unwrap_or_else(|| crate::i18n::tr("A phone").to_string())
}

/// Starts the DIAL server so the TV shows up in the phone's cast menu. A launch carries a pairing
/// code (registered with the lounge so the phone joins our session) and maybe a video to start.
/// Failures (port 1900 owned by the system DIAL server, sandbox) only disable DIAL.
fn start_dial(screen: &LoungeScreen, device_name: &str, tx: Sender<Command>) -> Option<yt_core::lounge::dial::DialServer> {
    use yt_core::lounge::dial;
    let mut cfg = dial::DialConfig::new(device_name, &screen.device_id());
    cfg.screen_id = Some(screen.screen_id());
    // The problem report is served on this port while its screen is open.
    cfg.pages = Some(crate::problem_report::pages());
    let screen = screen.clone();
    let tx = Mutex::new(tx);
    let r = dial::start(cfg.clone(), move |req| {
        if let Some(code) = &req.pairing_code {
            if let Err(e) = screen.register_pairing_code(code) {
                crate::log(&format!("dial: register pairing code: {e:#}"));
            }
        }
        if let Some(v) = req.video_id.filter(|v| !v.is_empty()) {
            let _ = tx.lock().unwrap().send(Command::SetVideo { video_id: v, current_time: req.start_time });
        }
    });
    match r {
        Ok(s) => {
            crate::log(&format!("dial: listening on :{}", s.http_port()));
            crate::problem_report::dial_listening(s.http_port());
            Some(s)
        }
        Err(e) => {
            crate::log(&format!("dial: not started: {e:#}"));
            // Without SSDP the phone cannot discover us; HTTP alone is pointless.
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yt_core::lounge::Device;

    fn phone() -> Device {
        Device {
            id: "abc-123".into(),
            name: "Pixel 7".into(),
            device_type: "REMOTE_CONTROL".into(),
            pairing_type: "manual".into(),
            client_name: "android".into(),
            user: "Jane Example".into(),
            ..Default::default()
        }
    }

    #[test]
    fn a_phones_own_queue_plays_as_a_queue() {
        let ids = vec!["a".to_string(), "b".to_string()];
        let mut p = yt_core::lounge::Playlist { video_id: "a".into(), video_ids: ids.clone(), list_id: Some("RQabc".into()), ..Default::default() };
        assert_eq!(own_queue(&p), ids);
        p.list_id = None;
        assert_eq!(own_queue(&p), ids);
        p.list_id = Some("PLabc".into());
        assert!(own_queue(&p).is_empty(), "a playlist of YouTube's is opened as one");
        p.list_id = None;
        p.video_ids.truncate(1);
        assert!(own_queue(&p).is_empty(), "one video is no queue");
    }

    #[test]
    fn device_commands_log_no_names() {
        for cmd in [
            Command::RemoteConnected(phone()),
            Command::RemoteDisconnected(phone()),
            Command::LoungeStatus { devices: vec![phone()], queue_id: Some("q".into()) },
        ] {
            let line = log_text(&cmd);
            assert!(!line.contains("Jane") && !line.contains("Pixel") && !line.contains("abc-123"), "{line}");
            assert!(line.contains("REMOTE_CONTROL via manual"), "{line}");
        }
    }

    #[test]
    fn other_commands_log_in_full_except_unknown_payloads() {
        assert_eq!(log_text(&Command::SeekTo(12.0)), "lounge: SeekTo(12.0)");
        let line = log_text(&Command::Unknown { name: "somethingNew".into(), payload: serde_json::json!({"user": "Jane"}) });
        assert_eq!(line, "lounge: unknown command somethingNew");
    }
}
