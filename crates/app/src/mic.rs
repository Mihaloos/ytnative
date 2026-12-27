//! Home's microphone without the TV's keyboard. webOS 4.10 recognises speech for web apps only
//! (`webkitSpeechRecognition`, LG's own recogniser behind it); a native app is refused. So a small
//! web app of ours (`voice-app/`, installed beside this one) listens and hands the words back over
//! 127.0.0.1, then this app comes to the front with their search. Not installed: the search page
//! with the TV's keyboard, as before.

/// The listening app's id (`voice-app/appinfo.json`).
#[cfg_attr(windows, allow(dead_code))]
const HELPER: &str = "cz.meteo.ythlas";

/// What the listening app says.
#[derive(Debug, PartialEq)]
#[cfg_attr(windows, allow(dead_code))]
enum Said {
    /// Its progress, for the log (never what was said).
    Step(String),
    Words(String),
    /// Left without words.
    Nothing,
}

/// One of its requests, `GET /?t=TOKEN&k=KIND&v=VALUE`. None: not from the app that was asked.
#[cfg_attr(windows, allow(dead_code))]
fn said(request: &str, token: &str) -> Option<Said> {
    let query = request.lines().next()?.strip_prefix("GET /?")?.split(' ').next()?;
    let get = |k: &str| query.split('&').find_map(|kv| kv.split_once('=').filter(|(n, _)| *n == k)).map(|(_, v)| crate::unescape(v));
    if get("t")? != token {
        return None;
    }
    let v = get("v").unwrap_or_default().trim().to_string();
    Some(match get("k")?.as_str() {
        "words" if !v.is_empty() => Said::Words(v.chars().take(100).collect()),
        "words" | "left" => Said::Nothing,
        _ => Said::Step(v.chars().filter(|c| !c.is_control()).take(60).collect()),
    })
}

#[cfg(windows)]
pub fn ask() -> bool {
    false
}

#[cfg(not(windows))]
pub use tv::{ask, take_refused};

#[cfg(not(windows))]
mod tv {
    use super::{said, Said, HELPER};
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    /// How long the words are waited for.
    const WAIT: Duration = Duration::from_secs(90);

    /// The latest press: an earlier one's listening ends.
    static PRESS: AtomicUsize = AtomicUsize::new(0);
    static REFUSED: AtomicBool = AtomicBool::new(false);

    /// Opens the listening app. False: it cannot be asked at all.
    pub fn ask() -> bool {
        let press = PRESS.fetch_add(1, Ordering::SeqCst) + 1;
        plx_base::task::spawn("mic", move || {
            if let Err(why) = listen(press) {
                crate::log(&format!("mic: {why}; the TV's keyboard instead"));
                REFUSED.store(true, Ordering::SeqCst);
                plx_machine::present::wake_from_worker();
            }
        })
        .is_some()
    }

    /// The listening app did not open: the search page is due.
    pub fn take_refused() -> bool {
        REFUSED.swap(false, Ordering::SeqCst)
    }

    fn listen(press: usize) -> Result<(), String> {
        let text = |e: std::io::Error| e.to_string();
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(text)?;
        listener.set_nonblocking(true).map_err(text)?;
        let port = listener.local_addr().map_err(text)?.port();
        let mut b = [0u8; 8];
        std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).map_err(text)?;
        let token: String = b.iter().map(|x| format!("{x:02x}")).collect();
        let p = serde_json::json!({ "id": HELPER, "params": { "port": port, "token": token } });
        let r = crate::ls2::Luna::sdl_app()?.call("luna://com.webos.applicationManager/launch", &p.to_string());
        let ok = serde_json::from_str::<serde_json::Value>(&r).is_ok_and(|v| v["returnValue"] == true);
        if !ok {
            return Err(format!("the listening app did not open: {}", r.chars().take(160).collect::<String>()));
        }
        let until = Instant::now() + WAIT;
        while Instant::now() < until && PRESS.load(Ordering::SeqCst) == press {
            let Ok((stream, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(40));
                continue;
            };
            match read(stream).and_then(|q| said(&q, &token)) {
                Some(Said::Step(s)) => crate::log(&format!("mic: {s}")),
                Some(Said::Words(q)) => {
                    crate::log(&format!("mic: {} characters", q.chars().count()));
                    // Searched already while the app comes to the front.
                    plx_platform::tv::launch::offer(&serde_json::json!({ "query": q }).to_string());
                    plx_machine::present::wake_from_worker();
                    crate::bring_to_front("what was said");
                    return Ok(());
                }
                Some(Said::Nothing) => {
                    crate::log("mic: left without words");
                    crate::bring_to_front("the end of listening");
                    return Ok(());
                }
                None => {}
            }
        }
        Ok(())
    }

    fn read(mut s: TcpStream) -> Option<String> {
        s.set_nonblocking(false).ok()?;
        s.set_read_timeout(Some(Duration::from_millis(500))).ok()?;
        let (mut got, mut buf) = (Vec::new(), [0u8; 1024]);
        while got.len() < 8192 && !got.windows(4).any(|w| w == b"\r\n\r\n") {
            match s.read(&mut buf) {
                Ok(n) if n > 0 => got.extend_from_slice(&buf[..n]),
                _ => break,
            }
        }
        let _ = s.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n");
        Some(String::from_utf8_lossy(&got).into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::{said, Said};

    #[test]
    fn only_the_app_that_was_asked_is_heard() {
        let q = "GET /?t=ab12&k=words&v=ka%C4%8Der%20donald HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n";
        assert_eq!(said(q, "ab12"), Some(Said::Words("kačer donald".into())));
        assert_eq!(said(q, "other"), None);
        assert_eq!(said("GET /favicon.ico HTTP/1.1\r\n\r\n", "ab12"), None);
        assert_eq!(said("", "ab12"), None);
    }

    #[test]
    fn no_words_and_steps() {
        assert_eq!(said("GET /?t=a&k=words&v=%20 HTTP/1.1", "a"), Some(Said::Nothing));
        assert_eq!(said("GET /?t=a&k=left HTTP/1.1", "a"), Some(Said::Nothing));
        assert_eq!(said("GET /?t=a&k=step&v=listening%0A213 HTTP/1.1", "a"), Some(Said::Step("listening213".into())));
    }
}
