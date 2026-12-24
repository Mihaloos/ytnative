//! The splash screen's Santa hat over Christmas. The TV shows the launch picture (`splash.png`)
//! before the app runs, the same one every day; while Home loads, the app then draws that picture
//! with the hat on, in the same place. So the date and the language decide, and the hat goes by
//! itself, without an update. It never holds anything up: it leaves as soon as there is something
//! to show, or at a key.

use crate::store::{FeedKey, Store};
use plx_ui::{Painter, Rect};

/// The logo with its hat and the name under it, cut out of the full 1920x1080 picture.
const PNG: &[u8] = include_bytes!("../../../assets/splash-christmas.png");
/// Where the cut-out is on the screen.
const AT: (f32, f32) = (749.0, 282.0);
const FADE_MS: u32 = 250;
/// Home still not there (a slow connection): the page and its spinner take over.
const MAX_MS: u32 = 3000;

/// Whether the hat shows on this day (month 1..=12) in this interface language: from 20 to 26
/// December, up to the Orthodox (7 January) or Armenian (6 January) Christmas where that is the
/// one kept, and not in the languages of places where Christmas is not commonly celebrated.
fn wanted(lang: &str, month: u32, day: u32) -> bool {
    let last = match lang {
        "tr" | "az" | "ar" | "he" | "fa" | "hi" | "te" | "th" | "vi" | "id" | "ms" | "zh" | "zh-TW" => return false,
        "ru" | "sr" | "ka" => 7,
        "hy" => 6,
        _ => 0,
    };
    match month {
        12 => day >= 20 && (day <= 26 || last > 0),
        1 => day <= last,
        _ => false,
    }
}

/// How visible it is: whole until `ended` (ms after the start), then fading; 0 once gone.
fn alpha(age: u32, ended: Option<u32>) -> f32 {
    let end = ended.unwrap_or(MAX_MS).min(MAX_MS);
    1.0 - (age.saturating_sub(end) as f32 / FADE_MS as f32).min(1.0)
}

#[derive(Default)]
pub struct Splash {
    /// `None` until the first frame decided whether it shows.
    on: Option<bool>,
    since: u32,
    ended: Option<u32>,
    tex: std::ffi::c_uint,
    size: (f32, f32),
}

impl Splash {
    /// Over the page just drawn. `busy`: a key was pressed, or another page than the first is up
    /// ("What's new" waits under the hat).
    pub fn draw(&mut self, store: &Store, busy: bool, now: u32) {
        if self.on == Some(false) {
            return;
        }
        if self.on.is_none() {
            let t = std::time::Instant::now();
            let (_, month, day) = crate::screens::common::today();
            self.on = Some(!busy && wanted(crate::i18n::current(), month, day) && self.load());
            self.since = now;
            if self.on == Some(false) {
                return;
            }
            crate::log(&format!("splash: Christmas, ready in {} us", t.elapsed().as_micros()));
        }
        let age = now.wrapping_sub(self.since);
        let loaded = || store.feeds.iter().any(|(k, f)| !matches!(k, FeedKey::Local(_)) && (!f.cards.is_empty() || f.error.is_some()));
        if self.ended.is_none() && (busy || loaded()) {
            self.ended = Some(age);
        }
        let a = alpha(age, self.ended);
        if a <= 0.0 {
            self.on = Some(false);
            plx_gfx::gfx::delete_tex(self.tex);
            crate::log(&format!("splash: gone after {age} ms"));
            return;
        }
        let p = Painter::root();
        crate::ui::fill(p, Rect::new(0.0, 0.0, 1920.0, 1080.0), 0.0, [0.0, 0.0, 0.0, a]);
        p.tex_uv(self.tex, [0.0, 0.0, 1.0, 1.0], Rect::new(AT.0, AT.1, self.size.0, self.size.1), 0.0, [1.0, 1.0, 1.0, a]);
        crate::ui::animating();
    }

    /// The hat hides the page under it (not while it fades).
    pub fn covers(&self) -> bool {
        self.on == Some(true) && self.ended.is_none()
    }

    fn load(&mut self) -> bool {
        let Some((w, h, px)) = plx_gfx::img::img_decode_owned(PNG) else { return false };
        self.size = (w as f32, h as f32);
        self.tex = plx_gfx::gfx::upload_rgba(0, w as _, h as _, px.as_ptr());
        self.tex != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hat_comes_and_goes_by_itself() {
        for (m, d, on) in [(12, 19, false), (12, 20, true), (12, 24, true), (12, 26, true), (12, 27, false), (1, 1, false), (7, 24, false)] {
            assert_eq!(wanted("en", m, d), on, "{m}-{d}");
            assert!(!wanted("tr", m, d) && !wanted("ar", m, d) && !wanted("zh-TW", m, d));
        }
        assert!(wanted("ru", 12, 27) && wanted("sr", 1, 7) && !wanted("ka", 1, 8) && !wanted("hy", 1, 7));
    }

    #[test]
    fn it_fades_once_there_is_something_to_show() {
        assert_eq!(alpha(500, None), 1.0);
        assert_eq!(alpha(500, Some(500)), 1.0);
        assert_eq!(alpha(625, Some(500)), 0.5);
        assert_eq!(alpha(750, Some(500)), 0.0);
        assert_eq!(alpha(MAX_MS + FADE_MS, None), 0.0, "a slow connection");
    }

    #[test]
    fn its_picture_reads() {
        let (w, h, _) = plx_gfx::img::img_decode_owned(PNG).unwrap();
        assert!(AT.0 + w as f32 <= 1920.0 && AT.1 + h as f32 <= 1080.0);
    }
}
