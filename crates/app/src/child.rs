//! Whose Home this is, shown so that a child who cannot read knows it: the boy's pages are blue
//! and the girl's pink, with a round picture of the child beside the page title, small drawings
//! above every row of videos, and the picture alone, large, for a moment after a switch and when
//! the app comes up. Only on a TV without accounts (`Store::child`); with accounts there is none
//! of it.
//!
//! All drawings are in one picture (`assets/children.png`), decoded once, at its first use.

use plx_ui::{Painter, Rect};
use std::sync::atomic::{AtomicU32, AtomicU8, Ordering::Relaxed};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Child {
    Older,
    Little,
}

const PNG: &[u8] = include_bytes!("../../../assets/children.png");
/// The picture's side; in it, per child (its column or row): the large face, the small face, the
/// same one greyed, and five drawings in square cells; right of those the favourites' pictures
/// (`crate::favourites`), in twos.
const SIDE: f32 = 1024.0;
const LARGE: f32 = 480.0;
const SMALL: f32 = 96.0;
const CELL: f32 = 150.0;
const DRAWINGS: usize = 5;
const FAVOURITE: f32 = 128.0;

/// The large picture's stay after a switch, with its way in and out.
const SHOWN_MS: u32 = 1500;
const IN_MS: f32 = 220.0;
const OUT_MS: f32 = 250.0;

/// Away from the app this long, the large picture is shown again on the way back.
pub const AWAY: std::time::Duration = std::time::Duration::from_secs(120);

/// The child whose pages are on screen (0: none, a TV with accounts).
static NOW: AtomicU8 = AtomicU8::new(0);
static TEX: AtomicU32 = AtomicU32::new(0);

pub fn set(c: Option<Child>) {
    NOW.store(c.map_or(0, |c| c as u8 + 1), Relaxed);
}

pub fn now() -> Option<Child> {
    match NOW.load(Relaxed) {
        1 => Some(Child::Older),
        2 => Some(Child::Little),
        _ => None,
    }
}

impl Child {
    pub fn name(self) -> &'static str {
        match self {
            Child::Older => "Older one",
            Child::Little => "Little one",
        }
    }

    pub fn other(self) -> Child {
        match self {
            Child::Older => Child::Little,
            Child::Little => Child::Older,
        }
    }

    /// The page background.
    pub fn ground(self) -> (f32, f32, f32) {
        match self {
            Child::Older => (0.102, 0.384, 0.722),
            Child::Little => (0.761, 0.200, 0.498),
        }
    }

    /// The captions under the cards and the quick search's buttons: solid, so the text on them
    /// reads as well as on the dark backgrounds.
    pub fn panel(self) -> [f32; 4] {
        match self {
            Child::Older => [0.067, 0.247, 0.471, 1.0],
            Child::Little => [0.478, 0.122, 0.314, 1.0],
        }
    }

    /// The ring around the child's own picture.
    fn ring(self) -> [f32; 4] {
        match self {
            Child::Older => [0.45, 0.78, 1.0, 1.0],
            Child::Little => [1.0, 0.66, 0.82, 1.0],
        }
    }

    fn at(self) -> f32 {
        self as u8 as f32
    }
}

/// Part of the picture as a texture window: where it starts, and its size (as `Rect::cover_uv`).
fn uv(x: f32, y: f32, d: f32) -> [f32; 4] {
    [x / SIDE, y / SIDE, d / SIDE, d / SIDE]
}

fn draw(p: Painter, uv: [f32; 4], r: Rect, alpha: f32) {
    if TEX.load(Relaxed) == 0 {
        let t = std::time::Instant::now();
        let Some((w, h, px)) = plx_gfx::img::img_decode_owned(PNG) else { return };
        TEX.store(plx_gfx::gfx::upload_rgba(0, w as _, h as _, px.as_ptr()), Relaxed);
        crate::log(&format!("children: pictures ready in {} us", t.elapsed().as_micros()));
    }
    p.tex_uv(TEX.load(Relaxed), uv, r, 0.0, [1.0, 1.0, 1.0, alpha]);
}

/// The child's round picture filling `r`, greyed when it is not this one's Home.
pub fn face(p: Painter, c: Child, r: Rect, own: bool) {
    let x = 110.0 * c.at() + if own { 0.0 } else { 220.0 };
    draw(p, uv(x, 500.0, SMALL), r, if own { 1.0 } else { 0.7 });
}

/// The favourites' round picture number `n` filling `r`.
pub fn favourite(p: Painter, n: usize, r: Rect) {
    draw(p, favourite_uv(n), r, 1.0);
}

fn favourite_uv(n: usize) -> [f32; 4] {
    uv(764.0 + (n % 2) as f32 * 130.0, 616.0 + (n / 2) as f32 * 130.0, FAVOURITE)
}

/// Both children's pictures in `r` (the switch beside the page title): the one whose Home this is
/// large, in its ring. `focused`: OK switches.
pub fn switch(p: Painter, now: Child, r: Rect, focused: bool) {
    if focused {
        crate::ui::fill(p, r, r.h / 2.0, [0.94, 0.94, 0.96, 1.0]);
    }
    let cy = r.y + r.h / 2.0;
    let circle = |cx: f32, d: f32| Rect::new(cx - d / 2.0, cy - d / 2.0, d, d);
    for c in [Child::Older, Child::Little] {
        let own = c == now;
        // The large one takes the room from the other: they never touch.
        let cx = r.x + if c == Child::Older { 56.0 } else { r.w - 56.0 } + if own { 0.0 } else if c == Child::Older { -8.0 } else { 8.0 };
        if own {
            crate::ui::fill(p, circle(cx, 96.0), 48.0, c.ring());
            face(p, c, circle(cx, 86.0), true);
        } else {
            face(p, c, circle(cx, 64.0), focused);
        }
    }
}

/// The child's drawings in the strip above a row of videos, right of its heading, which ends at
/// `from`. `row` 0 is close under the page's title and gets small ones.
pub fn drawings(p: Painter, c: Child, row: usize, heading: Rect, from: f32) {
    let (cy, d) = if row == 0 { (heading.y + 28.0, 62.0) } else { (heading.y + 5.0, 102.0) };
    for (i, x) in places(row, from).enumerate() {
        let n = (i + 2 * row) % DRAWINGS;
        let y = cy + if (i + row) % 2 == 0 { -4.0 } else { 4.0 };
        draw(p, uv(n as f32 * CELL, 620.0 + c.at() * CELL, CELL), Rect::new(x - d / 2.0, y - d / 2.0, d, d), 1.0);
    }
}

/// Where the drawings' centres are: evenly over the strip, never on the heading.
fn places(row: usize, from: f32) -> impl Iterator<Item = f32> {
    let shift = if row % 2 == 1 { 80.0 } else { 0.0 };
    (0..11).map(move |i| 80.0 + shift + i as f32 * 190.0).filter(move |x| *x > from + 80.0 && *x < 1880.0)
}

/// How visible the large picture is `age` ms after it was asked for, and its size (1: whole).
fn shown(age: u32) -> Option<(f32, f32)> {
    if age >= SHOWN_MS {
        return None;
    }
    let come = (age as f32 / IN_MS).min(1.0);
    let go = ((SHOWN_MS - age) as f32 / OUT_MS).min(1.0);
    Some((come.min(go), 0.75 + 0.25 * (1.0 - (1.0 - come).powi(3))))
}

/// The child's picture alone, large, over the page: after a switch, and when the app comes up.
#[derive(Default)]
pub struct Shown(Option<u32>);

impl Shown {
    pub fn show(&mut self, now: u32) {
        self.0 = Some(now);
    }

    /// A key: whoever is there has seen it.
    pub fn hide(&mut self) {
        self.0 = None;
    }

    /// Over the page just drawn.
    pub fn draw(&mut self, now_ms: u32) {
        let (Some(at), Some(c)) = (self.0, now()) else { return };
        let Some((a, size)) = shown(now_ms.wrapping_sub(at)) else {
            self.0 = None;
            return;
        };
        let p = Painter::root();
        crate::ui::fill(p, Rect::new(0.0, 0.0, 1920.0, 1080.0), 0.0, [0.0, 0.0, 0.0, 0.82 * a]);
        let d = 500.0 * size;
        draw(p, uv(500.0 * c.at(), 0.0, LARGE), Rect::new(960.0 - d / 2.0, 480.0 - d / 2.0, d, d), a);
        crate::ui::text(p, c.name(), 960.0, 780.0, 64, [1.0, 1.0, 1.0, a], crate::ui::ALIGN_CENTER, true);
        crate::ui::animating();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_picture_holds_every_part() {
        let (w, h, _) = plx_gfx::img::img_decode_owned(PNG).unwrap();
        assert_eq!((w as f32, h as f32), (SIDE, SIDE));
        let last = Child::Little.at();
        assert!(500.0 * last + LARGE <= SIDE && 330.0 + SMALL <= SIDE);
        assert!(620.0 + (last + 1.0) * CELL <= SIDE && DRAWINGS as f32 * CELL <= 764.0);
        let [x, y, w, h] = favourite_uv(5);
        assert!(x + w <= 1.0 && y + h <= 1.0);
    }

    /// A window is an offset and a size, not two corners: every part away from the picture's
    /// corner was cut wrongly.
    #[test]
    fn a_part_keeps_its_own_size() {
        assert_eq!(uv(0.0, 512.0, 256.0), [0.0, 0.5, 0.25, 0.25]);
        assert_eq!(uv(512.0, 0.0, 512.0), [0.5, 0.0, 0.5, 0.5]);
    }

    #[test]
    fn the_large_picture_comes_and_goes_by_itself() {
        assert_eq!(shown(0).unwrap().0, 0.0);
        assert_eq!(shown(700), Some((1.0, 1.0)));
        assert!(shown(SHOWN_MS - 50).unwrap().0 < 0.5);
        assert_eq!(shown(SHOWN_MS), None);
    }

    #[test]
    fn no_drawing_is_on_a_heading() {
        for row in 0..3 {
            for from in [200.0, 620.0, 1500.0] {
                assert!(places(row, from).all(|x| x - 51.0 > from), "{row} {from}");
            }
            assert!(places(row, 620.0).count() >= 5, "{row}");
        }
    }

    /// White text on the pages' colours keeps the usual contrast for large text (3:1), and on the
    /// panels the one for small text (4.5:1).
    #[test]
    fn white_text_reads_on_the_colours() {
        let lin = |c: f32| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
        let contrast = |r: f32, g: f32, b: f32| 1.05 / (0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b) + 0.05);
        for c in [Child::Older, Child::Little] {
            let (g, p) = (c.ground(), c.panel());
            assert!(contrast(g.0, g.1, g.2) > 4.5, "{c:?}");
            assert!(contrast(p[0], p[1], p[2]) > 7.0, "{c:?}");
        }
    }
}
