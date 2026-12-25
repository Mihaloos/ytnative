//! A trial: does this TV let the app hear the remote's microphone itself? `voiceconductor/recordVoice`
//! is a public method, but the service keeps its own list of the apps it records for (a C1 answered
//! error 300, "precondition not satisfied", to an app not on it). Asked over SDL's connection, which
//! holds the app id. The answer names an AF_UNIX stream of 16 kHz mono signed 16-bit samples.
//! Started only by the dev remote's "mictest"; the sound is measured and dropped, never kept.

use crate::ls2::Luna;
use serde_json::Value;
use std::io::Read;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

const VC: &str = "luna://com.webos.service.voiceconductor";
const LISTEN: Duration = Duration::from_secs(6);

pub fn trial() {
    plx_base::task::spawn("mic", || match run() {
        Ok(what) => crate::log(&format!("mic: {what}")),
        Err(why) => crate::log(&format!("mic: no recording: {why}")),
    });
}

fn run() -> Result<String, String> {
    let app = Luna::sdl_app()?;
    let (tx, rx) = std::sync::mpsc::channel();
    let asked = app.subscribe(&format!("{VC}/recordVoice"), r#"{"subscribe":true,"socketType":"socket"}"#, move |m| {
        // An answer nobody waits for any more must not leave the microphone open.
        if let Err(late) = tx.send(m.to_string()) {
            let ticket = serde_json::from_str::<Value>(&late.0).ok().and_then(|v| v["voiceTicket"].as_str().map(String::from));
            if let Some(t) = ticket.filter(|_| late.0.contains("\"websocket\"")) {
                std::thread::spawn(move || stop(app, &t));
            }
        }
    });
    if !asked {
        return Err("the call was refused".into());
    }
    let until = Instant::now() + Duration::from_secs(8);
    let mut ticket = String::new();
    let path = loop {
        let left = until.saturating_duration_since(Instant::now());
        let Ok(msg) = rx.recv_timeout(left) else {
            stop(app, &ticket);
            return Err("no answer".into());
        };
        let v: Value = serde_json::from_str(&msg).map_err(|e| e.to_string())?;
        crate::log(&format!("mic: event {} returnValue {} error {} {}", v["event"], v["returnValue"], v["errorCode"], v["errorText"]));
        if let Some(t) = v["voiceTicket"].as_str() {
            ticket = t.to_string();
        }
        if v["returnValue"] == Value::Bool(false) || v["event"] == "error" {
            stop(app, &ticket);
            return Err(format!("error {}", v["errorCode"]));
        }
        if let Some(p) = v["websocket"].as_str() {
            break p.to_string();
        }
    };
    let heard = listen(&path);
    stop(app, &ticket);
    heard
}

/// How much sound came and how loud it was.
fn listen(path: &str) -> Result<String, String> {
    let until = Instant::now() + LISTEN;
    // The service makes the socket about when it answers.
    let mut stream = loop {
        match UnixStream::connect(path) {
            Ok(s) => break s,
            Err(e) if Instant::now() + Duration::from_secs(3) > until => return Err(format!("its socket: {e}")),
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    stream.set_read_timeout(Some(Duration::from_millis(500))).map_err(|e| e.to_string())?;
    let (mut bytes, mut peak, mut buf) = (0usize, 0u16, [0u8; 4096]);
    while Instant::now() < until {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                bytes += n;
                peak = buf[..n].chunks_exact(2).map(|s| i16::from_le_bytes([s[0], s[1]]).unsigned_abs()).fold(peak, u16::max);
            }
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut | std::io::ErrorKind::Interrupted) => {}
            Err(e) => return Err(format!("reading: {e}")),
        }
    }
    Ok(format!("heard {:.1} s of sound, peak {peak} of 32768", bytes as f32 / 32_000.0))
}

fn stop(app: &Luna, ticket: &str) {
    if !ticket.is_empty() {
        let p = serde_json::json!({ "voiceTicket": ticket });
        app.call(&format!("{VC}/stopRecordingVoice"), &p.to_string());
        crate::log("mic: stopped");
    }
}
