//! Dev remote: a FIFO at `/tmp/ytnative/remote` drained once per frame. Writing key tokens to it
//! over SSH (`cargo xtask key down down ok`) drives the UI exactly like the physical remote.
//! In-app because webOS's compositor does not deliver injected system input to app surfaces
//! (same finding and design as plx-native's `src/remote.rs`).

use plx_machine::machine::{InputEvent, Tick};
use std::ffi::CString;

const DIR: &str = "/tmp/ytnative";
const PATH: &str = "/tmp/ytnative/remote";
const SHOT: &str = "/tmp/ytnative/shot.rgba";

pub struct Remote {
    fd: i32,
    _writer: i32,
    buf: String,
    /// Tokens not yet pressed: one per gap, like a person (an OK needs time to commit).
    queue: std::collections::VecDeque<String>,
    next_ms: u32,
    /// "shot": the next frame drawn is saved ([`Remote::take_shot`]).
    shot: bool,
}

impl Remote {
    pub fn open() -> Option<Remote> {
        let _ = std::fs::create_dir_all(DIR);
        let p = CString::new(PATH).unwrap();
        unsafe {
            libc::unlink(p.as_ptr());
            if libc::mkfifo(p.as_ptr(), 0o666) != 0 {
                return None;
            }
            libc::chmod(p.as_ptr(), 0o666);
            let fd = libc::open(p.as_ptr(), libc::O_RDONLY | libc::O_NONBLOCK);
            if fd < 0 {
                return None;
            }
            // Hold a writer ourselves so the FIFO never reports EOF between external writes.
            let writer = libc::open(p.as_ptr(), libc::O_WRONLY | libc::O_NONBLOCK);
            Some(Remote { fd, _writer: writer, buf: String::new(), queue: Default::default(), next_ms: 0, shot: false })
        }
    }

    /// Key events for every complete token received since the last call (press + release each).
    pub fn poll(&mut self, now: Tick, quit: &mut bool) -> Vec<InputEvent<u32>> {
        let mut chunk = [0u8; 256];
        loop {
            let n = unsafe { libc::read(self.fd, chunk.as_mut_ptr().cast(), chunk.len()) };
            if n <= 0 {
                break;
            }
            self.buf.push_str(&String::from_utf8_lossy(&chunk[..n as usize]));
        }
        let mut out = Vec::new();
        // The end of the last whitespace character, which may be wider than one byte.
        if let Some((i, c)) = self.buf.char_indices().rfind(|(_, c)| c.is_whitespace()) {
            let complete: String = self.buf.drain(..i + c.len_utf8()).collect();
            self.queue.extend(complete.split_whitespace().map(String::from));
        }
        while now.ms >= self.next_ms {
            let Some(tok) = self.queue.pop_front() else { break };
            // "move:X,Y" hovers, "click:X,Y" moves there and clicks (logical 1920x1080 coordinates).
            // "press:X,Y", "drag:X,Y" and "release" are a click in steps, the button held between.
            let xy = |s: &str| s.split_once(',').and_then(|(x, y)| Some((x.parse::<f32>().ok()?, y.parse::<f32>().ok()?)));
            if let Some((x, y)) = tok.strip_prefix("move:").and_then(xy) {
                out.push(crate::input::pointer(x, y, now));
                self.next_ms = now.ms + 150;
                continue;
            }
            if let Some((x, y)) = tok.strip_prefix("click:").and_then(xy) {
                out.push(crate::input::pointer(x, y, now));
                out.push(crate::input::click(x, y, now));
                self.queue.push_front("release".into());
                self.next_ms = now.ms + 120;
                continue;
            }
            if let Some((x, y)) = tok.strip_prefix("press:").and_then(xy) {
                out.push(crate::input::pointer(x, y, now));
                out.push(crate::input::click(x, y, now));
                self.next_ms = now.ms + 120;
                continue;
            }
            if let Some((x, y)) = tok.strip_prefix("drag:").and_then(xy) {
                out.push(crate::input::drag(x, y, now));
                self.next_ms = now.ms + 120;
                continue;
            }
            if tok == "release" {
                out.push(crate::input::release(now));
                self.next_ms = now.ms + 400;
                continue;
            }
            if let Some(ms) = tok.strip_prefix("wait:").and_then(|m| m.parse::<u32>().ok()) {
                self.next_ms = now.ms + ms;
                continue;
            }
            if tok == "shot" {
                self.shot = true;
                plx_machine::idle::invalidate();
                self.next_ms = now.ms + 300;
                continue;
            }
            self.next_ms = now.ms + if tok == "ok" || tok == "enter" { 400 } else { 120 };
            let tok = tok.as_str();
            const ARROW: u32 = 1 << 30;
            let (sym, wcode) = match tok {
                "up" => (82 | ARROW, 0),
                "down" => (81 | ARROW, 0),
                "left" => (80 | ARROW, 0),
                "right" => (79 | ARROW, 0),
                "ok" | "enter" => (13, 0),
                "back" => (0, 482),
                "red" => (0, 403),
                "green" => (0, 404),
                "yellow" => (0, 405),
                "blue" => (0, 406),
                "play" => (0, 450),
                "ff" => (0, 451),
                "rw" => (0, 452),
                "exit" => {
                    *quit = true;
                    continue;
                }
                other => {
                    plx_base::eventlog::log(&format!("remote: unknown token {other:?}"));
                    continue;
                }
            };
            out.push(crate::input::key_input(sym, wcode, 1, now));
            out.push(crate::input::key_input(sym, wcode, 0, now));
        }
        out
    }

    /// After a frame is drawn, before the swap: saves it when "shot" asked for one, as raw RGBA
    /// rows from the bottom up (webOS gives a developer's app no screenshots). The video plane is
    /// not in it.
    pub fn take_shot(&mut self, w: i32, h: i32) {
        extern "C" {
            fn glBindFramebuffer(target: u32, fb: u32);
            fn glReadPixels(x: i32, y: i32, w: i32, h: i32, format: u32, ty: u32, data: *mut libc::c_void);
        }
        if !std::mem::take(&mut self.shot) || w <= 0 || h <= 0 {
            return;
        }
        let mut px = vec![0u8; (w * h * 4) as usize];
        unsafe {
            glBindFramebuffer(0x8D40, plx_base::surface::frame_fb());
            glReadPixels(0, 0, w, h, 0x1908, 0x1401, px.as_mut_ptr().cast());
        }
        let saved = std::fs::write(SHOT, &px);
        plx_base::eventlog::log(&format!("remote: shot {w}x{h} {saved:?}"));
    }
}
