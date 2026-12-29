//! Small UI building blocks shared by the screens: text drawing, the card source over the store,
//! and a vertical list (sidebar, menus, settings) that plugs into plx's focus engine.

use crate::host::YtHost;
use crate::store::Card;
use plx_machine::machine::{Cx, EntryId, FocusKey, GroupId};
use plx_ui::card_row::TileLabel;
use plx_ui::cards::CardSource;
use plx_ui::screen::{AxisMask, Dir, EdgeRule, ElemKind, GroupKind, GroupSpec, Placed, Seat, Step};
use plx_ui::widgets::Art;
use plx_ui::{Painter, Rect};
use std::ffi::CString;

pub const ALIGN_LEFT: i32 = 0;
pub const ALIGN_CENTER: i32 = 1;
pub const ALIGN_RIGHT: i32 = 2;

pub const WHITE: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
pub const DIM: [f32; 4] = [1.0, 1.0, 1.0, 0.62];
pub const FAINT: [f32; 4] = [1.0, 1.0, 1.0, 0.35];
/// The accent colour (default: the app icon's red), chosen in settings.
static ACCENT_IDX: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
const ACCENTS: [[f32; 4]; 5] = [
    [1.0, 0.031, 0.278, 1.0],
    [0.16, 0.47, 1.0, 1.0],
    [0.12, 0.72, 0.38, 1.0],
    [0.56, 0.32, 0.96, 1.0],
    [1.0, 0.55, 0.1, 1.0],
];

pub fn accent() -> [f32; 4] {
    ACCENTS[ACCENT_IDX.load(std::sync::atomic::Ordering::Relaxed) as usize % ACCENTS.len()]
}

static CARD_COLS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(4);

/// Cards per row (3..=6), from the "Card size" setting.
pub fn card_cols() -> usize {
    CARD_COLS.load(std::sync::atomic::Ordering::Relaxed).clamp(3, 6) as usize
}

pub fn set_card_cols(n: u8) {
    CARD_COLS.store(n.clamp(3, 6), std::sync::atomic::Ordering::Relaxed);
}

// Off until the first frame applies the setting (which also sets the row room).
static TITLES_UNDER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Room every row keeps under its cards for the info panel (title on two lines, channel line).
const UNDER_EXTRA: f32 = 128.0;
/// The info panel under a card: gap above it, height, inner padding, corner radius.
const PANEL_GAP: f32 = 6.0;
const PANEL_H: f32 = 114.0;
const PANEL_PAD: f32 = 16.0;
const PANEL_RAD: f32 = 14.0;
/// Panel colours: unfocused (a lifted dark) and focused (light, dark text: SmartTube's focus).
fn panel_idle() -> [f32; 4] {
    crate::child::now().map_or([1.0, 1.0, 1.0, 0.07], |c| c.panel())
}
const PANEL_FOCUS: [f32; 4] = [0.94, 0.94, 0.96, 1.0];
const PANEL_FOCUS_INK: [f32; 4] = [0.09, 0.09, 0.11, 1.0];
const PANEL_FOCUS_DIM: [f32; 4] = [0.09, 0.09, 0.11, 0.66];

/// SmartTube-style titles under every thumbnail (on) or plx's caption under the focused card only.
pub fn titles_under() -> bool {
    TITLES_UNDER.load(std::sync::atomic::Ordering::Relaxed)
}

thread_local! {
    /// The browse ids pinned to the sidebar for the current account: their cards carry a pin (#78).
    static PINNED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Sets the pinned browse ids the cards mark (the host, each tick).
pub fn set_pinned<'a>(ids: impl Iterator<Item = &'a str> + Clone) {
    PINNED.with(|p| {
        let same = { let p = p.borrow(); p.len() == ids.clone().count() && p.iter().map(String::as_str).eq(ids.clone()) };
        if !same {
            *p.borrow_mut() = ids.map(str::to_string).collect();
        }
    });
}

/// Whether a card's link is pinned to the sidebar.
pub fn is_pinned(c: &Card) -> bool {
    let Some(yt_core::model::Endpoint::Browse { browse_id, .. }) = &c.item.endpoint else { return false };
    PINNED.with(|p| p.borrow().iter().any(|id| id == browse_id))
}

pub fn set_titles_under(on: bool) {
    TITLES_UNDER.store(on, std::sync::atomic::Ordering::Relaxed);
    plx_ui::card_row::set_label_band_extra(if on { UNDER_EXTRA } else { 0.0 });
}

thread_local! {
    /// The focused card's caption, deferred to the end of the page draw: (card rect on screen,
    /// title, detail).
    static FOCUSED_CAPTION: std::cell::RefCell<Option<(Rect, f32, String, String)>> = const { std::cell::RefCell::new(None) };
    /// Marquee clocks, one per line (card title, card detail, player title, player chapter):
    /// (text it runs for, its clock).
    static MARQUEE: std::cell::RefCell<[(String, Option<GlideClock>); 6]> = const {
        std::cell::RefCell::new([
            (String::new(), None),
            (String::new(), None),
            (String::new(), None),
            (String::new(), None),
            (String::new(), None),
            (String::new(), None),
        ])
    };
}

thread_local! {
    /// Drawn cards per row this frame: (row centre y, height, leftmost x, rightmost edge).
    static ROWS_DRAWN: std::cell::RefCell<Vec<(f32, f32, f32, f32)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// `r` (in `p`'s space) with its edges on whole screen pixels. Text is drawn on whole pixels
/// (`gfx::snap`); a caption panel or a badge that follows a card's focus pop by fractions of a
/// pixel left its text behind and the text caught up a pixel at a time, the last step a small
/// jump just as the card settled. On whole pixels the panel, the badge and their text move as one.
fn whole(p: Painter, r: Rect) -> Rect {
    // The translate only: `to_screen().0` also carries a painter's pop scale.
    let s = p.to_screen(r).1;
    let (dx, dy) = (s.x - r.x, s.y - r.y);
    let snap = plx_gfx::gfx::snap;
    let (x0, y0) = (snap(s.x), snap(s.y));
    Rect::new(x0 - dx, y0 - dy, snap(s.x + s.w) - x0, snap(s.y + s.h) - y0)
}

fn note_card(r: Rect) {
    ROWS_DRAWN.with(|v| {
        let mut v = v.borrow_mut();
        let cy = r.y + r.h / 2.0;
        match v.iter_mut().find(|e| (e.0 - cy).abs() < r.h / 2.0) {
            Some(e) => {
                e.2 = e.2.min(r.x);
                e.3 = e.3.max(r.x + r.w);
            }
            None => v.push((cy, r.h, r.x, r.x + r.w)),
        }
    });
}

/// Faint arrows at the ends of each card row that runs on past the screen edge (more videos
/// to the left / right). Rows are what the cards drawn this frame span.
pub fn draw_row_arrows(p: Painter, left: f32, right: f32) {
    let rows = ROWS_DRAWN.with(|v| std::mem::take(&mut *v.borrow_mut()));
    for (cy, _h, min_x, max_r) in rows {
        if min_x < left - 160.0 {
            fill(p, Rect::new(0.0, cy - 60.0, 64.0, 120.0), 0.0, [0.0, 0.0, 0.0, 0.35]);
            text(p, "\u{2039}", 32.0, cy - 50.0, 72, [1.0, 1.0, 1.0, 0.55], ALIGN_CENTER, false);
        }
        if max_r > right + 6.0 {
            fill(p, Rect::new(1856.0, cy - 60.0, 64.0, 120.0), 0.0, [0.0, 0.0, 0.0, 0.35]);
            text(p, "\u{203A}", 1888.0, cy - 50.0, 72, [1.0, 1.0, 1.0, 0.55], ALIGN_CENTER, false);
        }
    }
}

/// Forgets a deferred caption (call before a page draws its cards).
pub fn reset_focused_caption() {
    ROWS_DRAWN.with(|v| v.borrow_mut().clear());
    FOCUSED_CAPTION.with(|f| *f.borrow_mut() = None);
}

/// The selected card's caption, drawn after every card on a light panel that follows the card's
/// pop. The text keeps exactly the line breaks the card had before it was focused (they are made
/// at the card's resting width), so focusing never re-wraps a title; only a title too long for its
/// two lines glides its second line, and a single word too long for the card glides its first.
pub fn draw_focused_caption(p: Painter, m: &dyn plx_machine::machine::Measure, _min_x: f32) {
    let Some((r, w0, title, detail)) = FOCUSED_CAPTION.with(|f| f.borrow_mut().take()) else { return };
    if !titles_under() {
        return;
    }
    let r = whole(p, r);
    const SIZE: i32 = 24;
    let panel = Rect::new(r.x, r.y + r.h + PANEL_GAP, r.w, PANEL_H);
    fill(p, panel, PANEL_RAD, PANEL_FOCUS);
    let (ix, iy, w) = (panel.x + PANEL_PAD, panel.y + 12.0, panel.w - 2.0 * PANEL_PAD);
    let (l1, l2, d) = caption_lines(m, &title, &detail, w0);
    // A line that does not fit glides (`marquee` draws one that fits as it is).
    match &l2 {
        Some(l2) => {
            text_raw(p, &l1, ix, iy, SIZE, PANEL_FOCUS_INK, ALIGN_LEFT, true);
            marquee(p, m, l2, ix, iy + 31.0, w, TITLE_LINE);
        }
        None => marquee(p, m, &l1, ix, iy, w, TITLE_LINE),
    }
    if !d.is_empty() {
        // The channel, views and age: gliding too when the whole line does not fit.
        marquee(p, m, &d, ix, iy + 67.0, w, DETAIL_LINE);
    }
}

/// The gliding lines' clocks outside the cards: the playing video's title and chapter.
pub const GLIDE_CARD_TITLE: usize = 0;
pub const GLIDE_CARD_DETAIL: usize = 1;
pub const GLIDE_PLAYER_TITLE: usize = 2;
pub const GLIDE_PLAYER_CHAPTER: usize = 3;
/// The focused settings row's value (a long update error, an address).
pub const GLIDE_SETTINGS_VALUE: usize = 4;
/// The focused list row's label (a long account name in the sidebar).
pub const GLIDE_LIST_LABEL: usize = 5;

/// `s` on one line of `w` px at (`x`, `y`): as it is when it fits, otherwise gliding back and
/// forth with soft edges, as the selected video's caption does. `clock` is its own
/// ([`GLIDE_PLAYER_TITLE`], ...): a new text starts it again from the beginning.
/// The player's lines have free room after them: a line only a little too long (under
/// [`GLIDE_SLACK`] of its size) is drawn whole and still, running into that room, instead of
/// gliding a few pixels back and forth, which read as a wobble.
#[allow(clippy::too_many_arguments)]
pub fn glide(p: Painter, m: &dyn plx_machine::machine::Measure, s: &str, x: f32, y: f32, w: f32, size: i32, ink: [f32; 4], bold: bool, clock: usize) {
    marquee(p, m, s, x, y, w, Line { size, bold, ink, clock, slack: size as f32 * GLIDE_SLACK });
}

/// How much longer than its room a player line may be and still be drawn still, as a share of
/// its text size.
const GLIDE_SLACK: f32 = 0.75;

/// How a gliding line looks: its size, weight, ink and its own clock.
struct Line {
    size: i32,
    bold: bool,
    ink: [f32; 4],
    clock: usize,
    /// How far past its room the line may run and still be drawn whole and still.
    slack: f32,
}
const TITLE_LINE: Line = Line { size: 24, bold: true, ink: PANEL_FOCUS_INK, clock: 0, slack: 0.0 };
const DETAIL_LINE: Line = Line { size: 20, bold: false, ink: PANEL_FOCUS_DIM, clock: 1, slack: 0.0 };

/// A line that does not fit, gliding back and forth (hold, glide to the end, hold, glide back).
/// It shows as much as the focused panel holds, with no "…": the cut edge fades softly into the
/// panel instead, on whichever side has more text.
fn marquee(p: Painter, m: &dyn plx_machine::machine::Measure, title: &str, ix: f32, iy: f32, w: f32, line: Line) {
    let Line { size, bold, ink, clock, slack } = line;
    let tw = CString::new(title).map_or(0.0, |c| m.width(&c, size, bold));
    // The lines were broken at the card's resting width; the focused panel is wider, so the rest
    // may fit there whole. Then it is drawn as it is: gliding it meant a negative distance, and
    // `clamp(0.0, dist)` panicked, which left the rest of the page undrawn.
    if tw <= w + slack {
        // A still line lets go of its clock: a long title focused again glides from the start.
        MARQUEE.with(|mq| mq.borrow_mut()[clock].1 = None);
        text_raw(p, title, ix, iy, size, ink, ALIGN_LEFT, bold);
        return;
    }
    {
        // Calm enough to read along: a long hold, a slow glide, and never a quick flick for a
        // line that is only a little too long.
        const HOLD: f32 = 2.5;
        const SPEED: f32 = 45.0;
        let dist = tw - w + 2.0;
        let now = std::time::Instant::now();
        let (t, dist0) = MARQUEE.with(|mq| {
            let mq = &mut mq.borrow_mut()[clock];
            let fresh = mq.0 == title && mq.1.is_some_and(|c| now.duration_since(c.seen).as_secs_f32() < GLIDE_GONE_SECS);
            if !fresh {
                *mq = (title.to_string(), Some(GlideClock { start: now, seen: now, dist }));
            }
            let c = mq.1.as_mut().unwrap();
            c.seen = now;
            (now.duration_since(c.start).as_secs_f32(), c.dist)
        });
        // Timed for the distance it started with, so a change of room only stretches the glide a
        // little instead of jumping to another point of it.
        let off = (glide_offset(t, dist0, HOLD, SPEED) / dist0 * dist).clamp(0.0, dist);
        // The fades come and go with the text: full while there is more than a fade's width
        // hidden on that side, gone once the line's end (or start) is in view.
        let band = |hidden: f32| (hidden / CUT_FADE).min(1.0) * CUT_FADE;
        let (lead, trail) = (band(off), band(dist - off));
        {
            let _scope = plx_ui::screen::ClipScope::open_in(p, Rect::new(ix, iy - size as f32 * 0.2, w, size as f32 * 1.7));
            text_fade_raw(
                p,
                title,
                ix - off,
                iy,
                size,
                ink,
                bold,
                (lead > 0.5).then_some((off, off + lead)),
                (trail > 0.5).then_some((off + w - trail, off + w)),
            );
        }
        animating();
    }
}

/// A gliding line's clock: when it started, when it was last drawn, and the distance it was
/// timed for (the room can change under it: a pressed card shrinks a moment).
#[derive(Clone, Copy)]
struct GlideClock {
    start: std::time::Instant,
    seen: std::time::Instant,
    dist: f32,
}

/// A line not drawn for this long starts again from its beginning when it shows again (focus
/// came back to its card), instead of carrying on mid-glide.
const GLIDE_GONE_SECS: f32 = 1.0;

/// The shortest glide, one way.
const MIN_GLIDE_SECS: f32 = 2.5;

/// How far a gliding line is moved `t` seconds after it started: hold at the start, glide out
/// (eased), hold at the end, glide back, and again.
fn glide_offset(t: f32, dist: f32, hold: f32, speed: f32) -> f32 {
    let dist = dist.max(0.0);
    // A short distance still takes a while, so it reads as a glide and not a jump.
    let run = if dist > 0.0 { (dist / speed).max(MIN_GLIDE_SECS) } else { 0.0 };
    let cycle = 2.0 * (hold + run);
    if run <= 0.0 {
        return 0.0;
    }
    let ease = |x: f32| x * x * (3.0 - 2.0 * x);
    let t = t % cycle;
    let share = if t < hold {
        0.0
    } else if t < hold + run {
        ease((t - hold) / run)
    } else if t < 2.0 * hold + run {
        1.0
    } else {
        1.0 - ease((t - 2.0 * hold - run) / run)
    };
    share * dist
}

#[cfg(test)]
mod glide_tests {
    use super::glide_offset;

    #[test]
    fn glides_out_holds_and_glides_back() {
        let (d, h, s) = (175.0, 1.5, 70.0); // 2.5 s each way
        assert_eq!(glide_offset(0.0, d, h, s), 0.0);
        assert_eq!(glide_offset(1.4, d, h, s), 0.0, "holds at the start");
        assert!((glide_offset(2.75, d, h, s) - 87.5).abs() < 0.01, "halfway out");
        assert_eq!(glide_offset(4.5, d, h, s), d, "holds at the end");
        assert!((glide_offset(6.75, d, h, s) - 87.5).abs() < 0.01, "halfway back");
        assert_eq!(glide_offset(8.0, d, h, s), 0.0, "back at the start, and again");
        assert_eq!(glide_offset(3.0, 0.0, h, s), 0.0, "nothing to glide");
        // 35 px at 70 px/s would be half a second: it takes the shortest glide instead.
        assert!(glide_offset(1.5 + 0.5, 35.0, h, s) < 5.0, "a short glide is not a jump");
        assert!((glide_offset(1.5 + 1.25, 35.0, h, s) - 17.5).abs() < 0.01, "halfway at half the shortest glide");
    }
}

type CaptionLines = (String, Option<String>, String);

/// [`wrap2`] of the title and the fitted detail line, cached by (title, detail, width).
fn caption_lines(m: &dyn plx_machine::machine::Measure, title: &str, detail: &str, w: f32) -> CaptionLines {
    thread_local! {
        static CACHE: std::cell::RefCell<std::collections::HashMap<(String, String, u32), CaptionLines>> = Default::default();
    }
    let key = (title.to_string(), detail.to_string(), w.round() as u32);
    if let Some(v) = CACHE.with(|c| c.borrow().get(&key).cloned()) {
        return v;
    }
    let (l1, l2) = wrap2(m, title, w, 24, true);
    let d = detail.to_string();
    let v = (l1, l2, d);
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() > 4000 {
            c.clear();
        }
        c.insert(key, v.clone());
    });
    v
}

/// `s` split into at most two lines of `w` px (word wrap). The second line is the whole rest, and
/// a single word too long for the first is the whole title: whoever draws them cuts them
/// ([`text_cut`]) or glides them.
fn wrap2(m: &dyn plx_machine::machine::Measure, s: &str, w: f32, size: i32, bold: bool) -> (String, Option<String>) {
    let width = |t: &str| CString::new(t).map_or(0.0, |c| m.width(&c, size, bold));
    if width(s) <= w {
        return (s.to_string(), None);
    }
    let mut first = String::new();
    let mut rest = s;
    for (i, word) in s.split_inclusive(' ').enumerate() {
        let trial = format!("{first}{word}");
        if i > 0 && width(trial.trim_end()) > w {
            break;
        }
        first = trial;
        rest = &s[first.len()..];
    }
    if first.is_empty() || rest.is_empty() {
        // One long word: one line, cut where it is drawn.
        return (s.to_string(), None);
    }
    (first.trim_end().to_string(), Some(rest.trim_start().to_string()))
}

/// The gap between cards, `wide` for the larger ones: six across keep the room for their pictures.
pub fn card_gap(cols: usize, wide: f32) -> f32 {
    if cols > 5 { 28.0 } else { wide }
}

/// A 16:9 card style that fits `cols` cards (with `gap`) into `width`.
pub fn card_style(cols: usize, width: f32, gap: f32) -> plx_ui::card_row::RowStyle {
    let w = ((width - (cols as f32 - 1.0) * gap) / cols as f32).floor();
    plx_ui::card_row::RowStyle { w, h: (w * 9.0 / 16.0).floor(), gap, ..plx_ui::card_row::RowStyle::HOME }
}

/// How much taller than wide a Short's card is (YouTube's own pictures of them: 405x608).
const SHORT_ASPECT: f32 = 1.5;

/// The upright cards of a row of Shorts, for a page that shows `cols` videos across: a few more
/// fit, and they stay lower than the screen's half.
pub fn short_cols(cols: usize) -> usize {
    cols + 3
}

/// [`card_style`] for Shorts.
pub fn short_style(cols: usize, width: f32, gap: f32) -> plx_ui::card_row::RowStyle {
    let s = card_style(short_cols(cols), width, gap);
    plx_ui::card_row::RowStyle { h: (s.w * SHORT_ASPECT).floor(), ..s }
}

/// Comments panels open over the player (the player hides its controls, shrinks its captions).
pub static COMMENTS_OPEN: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

pub fn comments_open() -> bool {
    COMMENTS_OPEN.load(std::sync::atomic::Ordering::Relaxed) > 0
}

/// Where a `vw` x `vh` video goes beside a comments or chat panel, `[x, y, w, h]`: the left
/// 1216 px, centred vertically. A picture narrower than 16:9 (4:3, square, vertical) gets a
/// window of its own shape, as large as fits: in a 16:9 one it would be small between two black
/// bars. Everything else, and a size not known yet, has the 16:9 window.
pub fn beside_panel(vw: u32, vh: u32) -> [f32; 4] {
    const W: f32 = 1216.0;
    let shape = if vw == 0 || vh == 0 { 16.0 / 9.0 } else { vw as f32 / vh as f32 };
    // (854x480 and the like are 16:9 too.)
    let shape = if shape > 1.75 { 16.0 / 9.0 } else { shape };
    let w = W.min(1080.0 * shape).round();
    let h = (w / shape).round().min(1080.0);
    [10.0 + ((W - w) / 2.0).round(), ((1080.0 - h) / 2.0).round(), w, h]
}

/// The player's screen dimming, for a panel presented over it (the live chat) to dim with the
/// picture: how much black it draws (percent; 0: none), and bit 8 set when a key lifts it.
static PLAYER_DIM: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// The last key or wheel a panel over the player took (frame clock ms; 0: none since the player
/// last looked), so the player's quiet time before dimming counts it.
static PANEL_KEY_MS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Whether a key press lifts the player's screen dimming: a full dim or a timed one does; a
/// partial dim switched on at once stays until its button is pressed again.
pub fn key_lifts_dim(dimming: u32, timeout_secs: u32) -> bool {
    dimming >= 100 || timeout_secs > 0
}

/// The player publishes its dimming (`percent` 0 when not dimmed).
pub fn set_player_dim(percent: u32, key_lifts: bool) {
    PLAYER_DIM.store(percent.min(100) | if key_lifts { 0x100 } else { 0 }, std::sync::atomic::Ordering::Relaxed);
}

/// The player's dimming now: the black's opacity (0..=1) and whether a key lifts it.
pub fn player_dim() -> (f32, bool) {
    let v = PLAYER_DIM.load(std::sync::atomic::Ordering::Relaxed);
    ((v & 0xFF) as f32 / 100.0, v & 0x100 != 0)
}

/// A panel over the player took a key (or the wheel) at `now_ms`.
pub fn panel_key(now_ms: u32) {
    PANEL_KEY_MS.store(now_ms.max(1), std::sync::atomic::Ordering::Relaxed);
}

/// The player looks for a key a panel took since it last looked.
pub fn take_panel_key() -> Option<u32> {
    match PANEL_KEY_MS.swap(0, std::sync::atomic::Ordering::Relaxed) {
        0 => None,
        t => Some(t),
    }
}

static ANIMATING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A time-driven animation (marquee, sliding sidebar, comments panel) needs another frame.
pub fn animating() {
    ANIMATING.store(true, std::sync::atomic::Ordering::Relaxed);
    plx_machine::idle::note_motion();
}

/// Taken by the main loop once per frame: present the next frame too.
pub fn take_animating() -> bool {
    ANIMATING.swap(false, std::sync::atomic::Ordering::Relaxed)
}

/// Set by the browse screen while it shows shelf rows: its page scrolls on `InputKind::Wheel`
/// (plx's Stack) instead of by focus.
pub static PAGE_SCROLLS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// How a wheel notch / a pointer resting on the top or bottom edge reaches `screen`: as a page
/// scroll (`Wheel`), or as Up/Down focus moves (lists, grids).
/// Option menus open (over the player or a page): the wheel / pointer edges step their rows.
pub static MENUS_OPEN: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

static SIDEBAR_SHOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The browse screen's sidebar is (partly) slid in this frame.
pub fn set_sidebar_shown(on: bool) {
    SIDEBAR_SHOWN.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// A ring of dots chasing round (loading), centred on `x, y`; keeps frames coming.
pub fn spinner(p: Painter, now_ms: u32, x: f32, y: f32) {
    let n = 10;
    let head = (now_ms / 80) as usize % n;
    for i in 0..n {
        let a = i as f32 / n as f32 * std::f32::consts::TAU;
        let (dx, dy) = (x + 40.0 * a.sin(), y - 40.0 * a.cos());
        let age = (head + n - i) % n;
        let alpha = 0.15 + 0.8 * (1.0 - age as f32 / n as f32);
        fill(p, Rect::new(dx - 6.0, dy - 6.0, 12.0, 12.0), 6.0, [1.0, 1.0, 1.0, alpha]);
    }
    animating();
}

pub fn sidebar_shown() -> bool {
    SIDEBAR_SHOWN.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn menu_open() -> bool {
    MENUS_OPEN.load(std::sync::atomic::Ordering::Relaxed) > 0
}

/// The pointer rests over the video info's description: the wheel and the top / bottom edges
/// scroll it (elsewhere on that screen they step the chapter list).
pub static INFO_DESC_HOVER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn wheel_scrolls_page(screen: Option<&str>) -> bool {
    if menu_open() {
        return false;
    }
    match screen {
        Some("player") | Some("comments") => true,
        Some("info") => INFO_DESC_HOVER.load(std::sync::atomic::Ordering::Relaxed),
        Some("browse") => PAGE_SCROLLS.load(std::sync::atomic::Ordering::Relaxed),
        _ => false,
    }
}

/// The page backgrounds by the names settings keep; the first is the default, a dark slate
/// (SmartTube draws its lists on black; a hair of lift keeps cards and panels readable on LCDs
/// too). All dark: the text is white.
pub const BACKGROUNDS: [(&str, (f32, f32, f32)); 8] = [
    ("dark gray", (0.063, 0.066, 0.078)),
    ("black", (0.0, 0.0, 0.0)),
    ("blue", (0.035, 0.070, 0.165)),
    ("teal", (0.020, 0.110, 0.125)),
    ("green", (0.030, 0.110, 0.060)),
    ("purple", (0.105, 0.050, 0.165)),
    ("red", (0.150, 0.035, 0.050)),
    ("brown", (0.125, 0.080, 0.045)),
];

static BACKGROUND: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

pub fn set_background(name: &str) {
    let i = BACKGROUNDS.iter().position(|b| b.0 == name).unwrap_or(0);
    BACKGROUND.store(i as u8, std::sync::atomic::Ordering::Relaxed);
    let c = bg_rgb();
    plx_gfx::gfx::tokens::set_clear_black(c == (0.0, 0.0, 0.0));
    plx_gfx::gfx::tokens::set_clear_app(c);
}

/// The sample of a background: its colour, lifted, as a small dot of the real one reads as black.
pub fn background_named(name: &str) -> Option<[f32; 4]> {
    BACKGROUNDS.iter().find(|b| b.0 == name).map(|(_, c)| [c.0 * 2.6, c.1 * 2.6, c.2 * 2.6, 1.0])
}

/// The ground pages fade through, for this frame: black whatever the setting when `dark`.
pub fn ground_black(dark: bool) {
    plx_gfx::gfx::tokens::set_clear_black(dark || bg_rgb() == (0.0, 0.0, 0.0));
}

/// The page background: the child's own colour, else the chosen one ("Background colour").
pub fn bg_rgb() -> (f32, f32, f32) {
    if let Some(c) = crate::child::now() {
        return c.ground();
    }
    BACKGROUNDS[BACKGROUND.load(std::sync::atomic::Ordering::Relaxed) as usize % BACKGROUNDS.len()].1
}

/// The accent colours by the names settings keep (`red` is the default).
const ACCENT_NAMES: [&str; 5] = ["red", "blue", "green", "purple", "orange"];

pub fn set_accent(name: &str) {
    let i = ACCENT_NAMES.iter().position(|n| *n == name).unwrap_or(0) as u8;
    ACCENT_IDX.store(i, std::sync::atomic::Ordering::Relaxed);
}

/// The colour an accent name stands for (None: not an accent name).
pub fn accent_named(name: &str) -> Option<[f32; 4]> {
    ACCENT_NAMES.iter().position(|n| *n == name).map(|i| ACCENTS[i])
}

/// The subtitles' colour by the names settings keep.
pub fn subtitle_colour_named(name: &str) -> Option<[f32; 4]> {
    Some(match name {
        "white" => WHITE,
        "light gray" => [0.85, 0.85, 0.85, 1.0],
        "gray" => [0.70, 0.70, 0.70, 1.0],
        "dark gray" => [0.52, 0.52, 0.52, 1.0],
        "yellow" => [1.0, 0.92, 0.25, 1.0],
        "light yellow" => [1.0, 0.97, 0.70, 1.0],
        "cyan" => [0.45, 0.95, 1.0, 1.0],
        "green" => [0.55, 1.0, 0.55, 1.0],
        "orange" => [1.0, 0.72, 0.35, 1.0],
        "pink" => [1.0, 0.65, 0.85, 1.0],
        _ => return None,
    })
}

/// A colour sample: a filled dot with a faint ring, so a dark colour still shows on the panel.
pub fn swatch(p: Painter, x: f32, cy: f32, d: f32, c: [f32; 4]) {
    fill(p, Rect::new(x - 2.0, cy - d / 2.0 - 2.0, d + 4.0, d + 4.0), d / 2.0 + 2.0, [1.0, 1.0, 1.0, 0.5]);
    fill(p, Rect::new(x, cy - d / 2.0, d, d), d / 2.0, c);
}
pub const PANEL: [f32; 4] = [0.06, 0.06, 0.08, 0.92];
pub const ROW_FOCUS: [f32; 4] = [1.0, 1.0, 1.0, 0.16];
pub const SCRIM: [f32; 4] = [0.0, 0.0, 0.0, 0.62];

thread_local! {
    /// Brightness of UI ink while it is drawn over HDR video (1 = normal).
    static UI_DIM: std::cell::Cell<f32> = const { std::cell::Cell::new(1.0) };
}

/// While alive, [`text`], [`fill`] and [`icon::draw`] draw darker: the panel runs at HDR
/// brightness, so the OSD and the comments over HDR video would glare otherwise.
pub struct HdrDim(f32);

impl HdrDim {
    /// Dims when `hdr` (the pipeline reports an HDR type) is on.
    pub fn begin(hdr: bool) -> HdrDim {
        let prev = UI_DIM.with(|d| d.replace(if hdr { 0.55 } else { 1.0 }));
        HdrDim(prev)
    }
}

impl Drop for HdrDim {
    fn drop(&mut self) {
        UI_DIM.with(|d| d.set(self.0));
    }
}

/// The playing video is HDR (as the pipeline reported it).
pub fn hdr_playing(st: &crate::player::Status) -> bool {
    !st.hdr.is_empty() && !st.hdr.eq_ignore_ascii_case("none")
}

/// `col` as drawn under the current [`HdrDim`]: bright ink is scaled down; dark scrims stay as
/// they are (made more opaque, the controls' see-through shade turned solid black over HDR).
/// How far the interface is dimmed now (1.0: not at all), for a cached picture's key.
pub(crate) fn dim_level() -> f32 {
    UI_DIM.with(|d| d.get())
}

pub(crate) fn dimmed(col: [f32; 4]) -> [f32; 4] {
    let k = UI_DIM.with(|d| d.get());
    if k >= 1.0 || col[0].max(col[1]).max(col[2]) < 0.12 {
        return col;
    }
    [col[0] * k, col[1] * k, col[2] * k, col[3]]
}

/// The colour of a time in a comment or a description (a link, as YouTube draws it).
pub const TIME_LINK: [f32; 4] = [0.45, 0.72, 1.0, 1.0];

/// One line of a comment or a description at (x, y), its times ("4:05") in [`TIME_LINK`]: the
/// ones OK jumps to. Cut with a fade at `w` as [`text_cut`] does.
#[allow(clippy::too_many_arguments)]
pub fn text_times(p: Painter, m: &dyn plx_machine::machine::Measure, s: &str, x: f32, y: f32, w: f32, size: i32, col: [f32; 4]) {
    let toks = yt_core::watch::time_tokens(s);
    if toks.is_empty() {
        text_cut(p, m, s, x, y, w, size, col, ALIGN_LEFT, false);
        return;
    }
    let mut at = 0;
    let mut cx = x;
    let mut piece = |t: &str, ink: [f32; 4], cx: &mut f32| {
        if t.is_empty() || *cx >= x + w {
            return;
        }
        *cx += text_cut(p, m, t, *cx, y, x + w - *cx, size, ink, ALIGN_LEFT, false);
    };
    for (r, _) in &toks {
        piece(&s[at..r.start], col, &mut cx);
        piece(&s[r.clone()], TIME_LINK, &mut cx);
        at = r.end;
    }
    piece(&s[at..], col, &mut cx);
}

/// Draws `s` with its top-left (or anchor edge per `align`) at x,y. Returns the text width.
pub fn text(p: Painter, s: &str, x: f32, y: f32, size: i32, col: [f32; 4], align: i32, bold: bool) -> f32 {
    let col = dimmed(col);
    let s = crate::i18n::tr(s);
    let Ok(c) = CString::new(s.replace('\0', "")) else { return 0.0 };
    p.text(c.as_ptr(), x, y, size, col, align, bold as i32)
}

/// [`text`] without the translation lookup: for server and user content (titles, channel names,
/// comments, captions, queries), which must be shown as it came even when it happens to equal one
/// of the interface's strings.
pub fn text_raw(p: Painter, s: &str, x: f32, y: f32, size: i32, col: [f32; 4], align: i32, bold: bool) -> f32 {
    let col = dimmed(col);
    let Ok(c) = CString::new(s.replace('\0', "")) else { return 0.0 };
    p.text(c.as_ptr(), x, y, size, col, align, bold as i32)
}

/// How wide the soft end of a cut line is: text that does not fit dissolves over this width
/// instead of ending in "…".
pub const CUT_FADE: f32 = 44.0;

/// [`text_raw`] (left-aligned) dissolving at its ends: `lead` and `trail` are (from, to) in px
/// from the string's left edge, the glyphs fading in over `lead` and out over `trail`.
#[allow(clippy::too_many_arguments)]
pub fn text_fade_raw(p: Painter, s: &str, x: f32, y: f32, size: i32, col: [f32; 4], bold: bool, lead: Option<(f32, f32)>, trail: Option<(f32, f32)>) -> f32 {
    let col = dimmed(col);
    let Ok(c) = CString::new(s.replace('\0', "")) else { return 0.0 };
    p.text_fade_edges(c.as_ptr(), x, y, size, col, bold as i32, lead, trail)
}

/// The width of `s` as drawn.
pub fn text_width(m: &dyn plx_machine::machine::Measure, s: &str, size: i32, bold: bool) -> f32 {
    CString::new(s.replace('\0', "")).map_or(0.0, |c| m.width(&c, size, bold))
}

/// `s` on one line of at most `w` px: drawn as it is when it fits; otherwise cut at `w` with its
/// end dissolving ([`CUT_FADE`]), never ending in "…". Centred or right-aligned text that does
/// not fit fills its room from the left. Returns the width drawn.
#[allow(clippy::too_many_arguments)]
pub fn text_cut(p: Painter, m: &dyn plx_machine::machine::Measure, s: &str, x: f32, y: f32, w: f32, size: i32, col: [f32; 4], align: i32, bold: bool) -> f32 {
    let tw = text_width(m, s, size, bold);
    if tw <= w {
        return text_raw(p, s, x, y, size, col, align, bold);
    }
    let left = match align {
        ALIGN_CENTER => x - w / 2.0,
        ALIGN_RIGHT => x - w,
        _ => x,
    };
    let fade = CUT_FADE.min(w / 3.0);
    text_fade_raw(p, s, left, y, size, col, bold, None, Some((w - fade, w)));
    w
}

/// A line holding a running time ("0:52 / 3:49", "1:28 van hátra") with every digit in a slot as
/// wide as the widest digit, so a line redrawn every second keeps its width. The font's own
/// digits are proportional (a narrow "1"), which reads better everywhere else but would make the
/// player's times wobble. The parts are drawn left to right, so a line in a right-to-left script
/// (Arabic, Hebrew) is drawn as it is instead. Returns the width drawn.
#[allow(clippy::too_many_arguments)]
pub fn text_tabular(p: Painter, m: &dyn plx_machine::machine::Measure, s: &str, x: f32, y: f32, size: i32, col: [f32; 4], align: i32, bold: bool) -> f32 {
    if s.chars().any(|c| matches!(c as u32, 0x0590..=0x08FF | 0xFB1D..=0xFEFF)) {
        return text_raw(p, s, x, y, size, col, align, bold);
    }
    let cell = ('0'..='9').map(|d| text_width(m, d.encode_utf8(&mut [0; 4]), size, bold)).fold(0.0, f32::max);
    // Runs of non-digits stay whole (one measure and one draw each); digits go one by one.
    let mut parts: Vec<(&str, bool)> = Vec::new();
    let mut start = 0;
    for (i, c) in s.char_indices() {
        if c.is_ascii_digit() {
            if start < i {
                parts.push((&s[start..i], false));
            }
            parts.push((&s[i..i + 1], true));
            start = i + 1;
        }
    }
    if start < s.len() {
        parts.push((&s[start..], false));
    }
    let widths: Vec<f32> = parts.iter().map(|&(t, d)| if d { cell } else { text_width(m, t, size, bold) }).collect();
    let total: f32 = widths.iter().sum();
    let mut cx = match align {
        ALIGN_CENTER => x - total / 2.0,
        ALIGN_RIGHT => x - total,
        _ => x,
    };
    for (&(t, digit), w) in parts.iter().zip(&widths) {
        if digit {
            text_raw(p, t, cx + w / 2.0, y, size, col, ALIGN_CENTER, bold);
        } else {
            text_raw(p, t, cx, y, size, col, ALIGN_LEFT, bold);
        }
        cx += w;
    }
    total
}

/// A small label on a rounded light plate, its text's top at `y` (the "Made with AI" tag before
/// the player's line under the title). Returns the room it takes, a gap after it included.
pub fn tag(p: Painter, m: &dyn plx_machine::machine::Measure, s: &str, x: f32, y: f32, size: i32) -> f32 {
    let pad = (size as f32 * 0.45).round();
    let w = tag_width(m, s, size) - pad;
    let h = (size as f32 * 1.3).round();
    fill(p, Rect::new(x, y - (h - size as f32 * 1.2) / 2.0, w, h), h / 2.0, [1.0, 1.0, 1.0, 0.18]);
    text_raw(p, s, x + pad, y, size, WHITE, ALIGN_LEFT, false);
    w + pad
}

/// The room [`tag`] takes, its gap after it included.
pub fn tag_width(m: &dyn plx_machine::machine::Measure, s: &str, size: i32) -> f32 {
    let pad = (size as f32 * 0.45).round();
    text_width(m, s, size, false) + 3.0 * pad
}

/// [`text_cut`] showing the END of `s` instead (a line being typed): cut at its left edge, the
/// start dissolving in. `x` is the left of the room.
#[allow(clippy::too_many_arguments)]
pub fn text_cut_start(p: Painter, m: &dyn plx_machine::machine::Measure, s: &str, x: f32, y: f32, w: f32, size: i32, col: [f32; 4], bold: bool) -> f32 {
    let tw = text_width(m, s, size, bold);
    if tw <= w {
        return text_raw(p, s, x, y, size, col, ALIGN_LEFT, bold);
    }
    let off = tw - w;
    let fade = CUT_FADE.min(w / 3.0);
    text_fade_raw(p, s, x - off, y, size, col, bold, Some((off, off + fade)), None);
    w
}

/// The longest start of `s` (a byte length at a character boundary) no wider than `w` px.
pub fn fit_prefix(m: &dyn plx_machine::machine::Measure, s: &str, w: f32, size: i32, bold: bool) -> usize {
    let ends: Vec<usize> = s.char_indices().map(|(i, c)| i + c.len_utf8()).collect();
    let (mut lo, mut hi) = (0usize, ends.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if text_width(m, &s[..ends[mid - 1]], size, bold) <= w {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    if lo == 0 { 0 } else { ends[lo - 1] }
}

/// `s` word-wrapped into at most `max` lines of `w` px. The last line is the whole rest (draw it
/// with [`text_cut`], which fades it out where it is cut); a word wider than a line is broken.
pub fn wrap_lines(m: &dyn plx_machine::machine::Measure, s: &str, w: f32, size: i32, bold: bool, max: usize) -> Vec<String> {
    let width = |t: &str| CString::new(t).map_or(0.0, |c| m.width(&c, size, bold));
    let mut lines: Vec<String> = Vec::new();
    let mut rest = s.trim();
    while !rest.is_empty() && lines.len() < max {
        if lines.len() + 1 == max || width(rest) <= w {
            lines.push(rest.to_string());
            break;
        }
        let mut line = String::new();
        let mut used = 0;
        for word in rest.split_inclusive(' ') {
            let trial = format!("{line}{word}");
            if !line.is_empty() && width(trial.trim_end()) > w {
                break;
            }
            line = trial;
            used += word.len();
        }
        if line.trim().is_empty() || width(line.trim_end()) > w {
            // One word wider than the line: as much of it as fits, then the rest on the next.
            let n = fit_prefix(m, rest, w, size, bold);
            if n == 0 {
                lines.push(rest.to_string());
                break;
            }
            lines.push(rest[..n].to_string());
            rest = rest[n..].trim_start();
            continue;
        }
        lines.push(line.trim_end().to_string());
        rest = rest[used..].trim_start();
    }
    lines
}

/// A whole number written out in the interface language's digit grouping ("1,234,567" in
/// English, "1 234 567" in Hungarian): counts are never shortened to "1.2K".
pub fn full_count(n: u64) -> String {
    // CLDR's grouping separators (a space as a narrow no-break space).
    let sep = match crate::i18n::current() {
        "de" | "es" | "it" | "pt" | "nl" | "tr" | "da" | "ro" | "el" | "sr" | "hr" | "sl" | "ca" | "gl" | "az" | "id" | "vi" => ".",
        "hu" | "fr" | "ru" | "uk" | "pl" | "cs" | "sk" | "bg" | "lt" | "lv" | "et" | "fi" | "sv" | "nb" | "sq" | "hy" | "ka" => "\u{202F}",
        _ => ",",
    };
    let digits = n.to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push_str(sep);
        }
        out.push(ch);
    }
    out
}

/// [`text`] in an extra face (1..=8, the subtitle fonts: 1-4 bold, 5-8 regular).
pub fn text_face(p: Painter, s: &str, x: f32, y: f32, size: i32, col: [f32; 4], align: i32, face: i32) -> f32 {
    let col = dimmed(col);
    let Ok(c) = CString::new(s.replace('\0', "")) else { return 0.0 };
    p.text(c.as_ptr(), x, y, size, col, align, (face.clamp(0, 8) << 4) | (face <= 4) as i32)
}

pub fn fill(p: Painter, r: Rect, rad: f32, col: [f32; 4]) {
    let col = dimmed(col);
    p.rect(r, rad, col, col, 0.0);
}

pub fn fmt_time(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// Cards of a feed for plx's Grid/Shelf.
pub struct CardsSrc<'a> {
    pub cards: &'a [Card],
    pub more: bool,
}

impl CardSource<YtHost> for CardsSrc<'_> {
    fn len(&self) -> usize {
        self.cards.len()
    }
    fn elem(&self, i: usize) -> u32 {
        self.cards[i].elem
    }
    fn index_of(&self, e: &u32) -> Option<usize> {
        self.cards.iter().position(|c| c.elem == *e)
    }
    fn art(&self, i: usize) -> Art<'_> {
        let res = if self.cards[i].item.kind == yt_core::model::ItemKind::Short { (405, 608) } else { (480, 270) };
        Art::Thumb { sid: 0, key: &self.cards[i].thumb, res }
    }
    fn label(&self, i: usize) -> TileLabel {
        if titles_under() {
            // Every card carries its own caption (`overlay`); plx's focused block would repeat it.
            return TileLabel::from_lines([None, None]);
        }
        TileLabel::from_lines([Some(self.cards[i].title.clone()), Some(self.cards[i].detail.clone())])
    }
    fn progress(&self, i: usize) -> Option<f32> {
        self.cards[i].item.progress.map(|p| p as f32 / 100.0)
    }
    fn more(&self) -> bool {
        self.more
    }
    fn more_after(&self) -> bool {
        false
    }
    fn overlay(&self, p: Painter, i: usize, tile: &plx_ui::cards::Tile, m: &dyn plx_machine::machine::Measure) {
        if tile.scale <= 1.01 {
            note_card(p.to_screen(tile.rect).0);
        }
        if tile.focused {
            let (screen, _, clip) = p.to_screen(tile.rect);
            crate::preview::note_focused(&self.cards[i], screen, clip);
        }
        if self.cards[i].thumb.is_empty() {
            let r = tile.rect;
            fill(p, r, 18.0, [0.16, 0.17, 0.21, 1.0]);
            let s = (r.h * 0.42).min(110.0);
            icon::draw(p, link_icon(&self.cards[i]), Rect::new(r.x + (r.w - s) / 2.0, r.y + (r.h - s) / 2.0, s, s), [1.0, 1.0, 1.0, 0.85], false);
        }
        if titles_under() {
            // Title (two lines) and channel / views / age under every thumbnail, as SmartTube does.
            let (r, c) = (tile.rect, &self.cards[i]);
            // The text is laid out at the card's RESTING width: the pop (and a press) must not
            // re-wrap it. The style's own width, not `r.w / scale`: `r` is snapped to whole pixels,
            // and a title at the edge of fitting moved its line break as that wobbled.
            let w0 = tile.rest_w - 2.0 * PANEL_PAD;
            if tile.focused {
                // Drawn last, over the neighbours' captions (`draw_focused_caption`).
                let screen = p.to_screen(r).0;
                FOCUSED_CAPTION.with(|f| *f.borrow_mut() = Some((screen, w0, c.title.clone(), c.detail.clone())));
                return self.badge(p, i, tile);
            }
            let s = whole(p, r);
            let panel = Rect::new(s.x, s.y + s.h + PANEL_GAP, s.w, PANEL_H);
            fill(p, panel, PANEL_RAD, panel_idle());
            let (x, y) = (panel.x + PANEL_PAD, panel.y + 12.0);
            // Wrapping measures a title word by word; done once per (card, width), not per frame
            // (the page is drawn several times a frame, and a scroll draws every frame).
            let (l1, l2, d) = caption_lines(m, &c.title, &c.detail, w0);
            let ink = [1.0, 1.0, 1.0, 0.92];
            text_cut(p, m, &l1, x, y, w0, 24, ink, ALIGN_LEFT, true);
            if let Some(l2) = &l2 {
                text_cut(p, m, l2, x, y + 31.0, w0, 24, ink, ALIGN_LEFT, true);
            }
            if !d.is_empty() {
                text_cut(p, m, &d, x, y + 67.0, w0, 20, DIM, ALIGN_LEFT, false);
            }
        }
        self.badge(p, i, tile);
    }
}

/// The icon of a card that has no picture: what its link opens.
fn link_icon(c: &Card) -> icon::Kind {
    use icon::Kind as K;
    let id = match &c.item.endpoint {
        Some(yt_core::model::Endpoint::Browse { browse_id, .. }) => browse_id.as_str(),
        _ => "",
    };
    // By title first where YouTube points several links at the same page (the titles are in the
    // language YouTube is asked in: the interface's).
    let t = c.title.to_lowercase();
    const LATER: [&str; 7] = ["watch later", "später ansehen", "megnézendő", "ver más tarde", "à regarder plus tard", "смотреть позже", "guarda più tardi"];
    const LIKED: [&str; 8] = ["liked", "mag ich", "positiv bewertet", "kedvelt", "que me gustan", "vidéos j'aime", "понравившиеся", "piaciuti"];
    let langs = yt_core::lang_data::all();
    if LATER.iter().any(|w| t.starts_with(w)) || langs.iter().any(|l| t.starts_with(l.later)) {
        return K::Clock;
    }
    if LIKED.iter().any(|w| t.starts_with(w) || t.contains(w)) || langs.iter().any(|l| t.starts_with(l.liked)) {
        return K::ThumbUp;
    }
    match id {
        "FEhistory" => K::History,
        "VLWL" | "WL" => K::Clock,
        "VLLL" | "LL" => K::ThumbUp,
        "FEplaylist_aggregation" | "FEmy_youtube" | "FElibrary" => K::Library,
        "FEsubscriptions" => K::Subs,
        "FEchannels" => K::Users,
        id if id.starts_with("FEmusic") || c.title.eq_ignore_ascii_case("music") => K::Music,
        id if id.starts_with("VL") => K::List,
        id if id.starts_with("UC") => K::User,
        _ => K::Folder,
    }
}

impl CardsSrc<'_> {
    /// Duration / LIVE badge in the bottom-right corner of the thumbnail.
    fn badge(&self, p: Painter, i: usize, tile: &plx_ui::cards::Tile) {
        if let Some(b) = &self.cards[i].item.badge {
            let r = whole(p, tile.rect);
            let w = 14.0 * b.chars().count() as f32 + 20.0;
            let badge = Rect::new(r.x + r.w - w - 10.0, r.y + r.h - 44.0, w, 34.0);
            let live = matches!(self.cards[i].item.kind, yt_core::model::ItemKind::Live);
            fill(p, badge, 6.0, if live { accent() } else { [0.0, 0.0, 0.0, 0.78] });
            text(p, b, badge.x + w / 2.0, badge.y + 4.0, 22, WHITE, ALIGN_CENTER, true);
        }
        // Pinned to the sidebar (#78): a pin in the top-right corner.
        if is_pinned(&self.cards[i]) {
            let r = whole(p, tile.rect);
            let mark = Rect::new(r.x + r.w - 50.0, r.y + 10.0, 40.0, 40.0);
            fill(p, mark, 20.0, [0.0, 0.0, 0.0, 0.78]);
            icon::draw(p, icon::Kind::Pin, Rect::new(mark.x + 8.0, mark.y + 8.0, 24.0, 24.0), WHITE, false);
        }
        // Members only: a star and the words in the bottom-left corner.
        if self.cards[i].item.members_only {
            let r = whole(p, tile.rect);
            let label = crate::i18n::tr("Members only");
            let w = 13.5 * label.chars().count() as f32 + 62.0;
            // A small card (or a long translation) leaves room for the star alone, clear of the
            // duration badge in the other corner.
            let words = w <= r.w * 0.6;
            let pill = Rect::new(r.x + 10.0, r.y + r.h - 44.0, if words { w } else { 40.0 }, 34.0);
            fill(p, pill, 6.0, [0.0, 0.0, 0.0, 0.78]);
            icon::draw(p, icon::Kind::Star, Rect::new(pill.x + 8.0, pill.y + 5.0, 24.0, 24.0), [1.0, 0.82, 0.25, 1.0], true);
            if words {
                text(p, &label, pill.x + 38.0, pill.y + 4.0, 22, WHITE, ALIGN_LEFT, true);
            }
        }
    }
}

/// One pointer stop: hovering focuses it, a click presses it (OK).
pub fn stop(f: &mut plx_ui::screen::DrawFrame<'_, '_, YtHost>, key: FocusKey<u32>, rect: Rect, clip: Rect) {
    use plx_ui::screen::{Activate, Hover, Stop};
    let p = f.painter;
    f.stop(p, Stop { key, rect, rest_rect: rect, clip, hover: Hover::Focus, activate: Activate::Press });
}

/// A page header's ground: the page background over `r`, fading out over its last 28 px, so
/// content scrolled up under the title is hidden instead of drawn over it.
pub fn header_band(p: Painter, r: Rect) {
    let c = bg_rgb();
    let bg = [c.0, c.1, c.2, 1.0];
    let fade = 28.0;
    p.rect(Rect::new(r.x, r.y, r.w, r.h - fade), 0.0, bg, bg, 0.0);
    p.rect(Rect::new(r.x, r.y + r.h - fade, r.w, fade), 0.0, bg, [c.0, c.1, c.2, 0.0], 0.0);
}

/// One row of a vertical list.
#[derive(Clone, Debug, Default)]
pub struct Row {
    pub label: String,
    pub value: Option<String>,
    /// Marks the active choice (current section, selected option).
    pub active: bool,
    /// An icon before the label (the sidebar).
    pub icon: Option<icon::Kind>,
    /// A round picture in the icon's place (an account's), the icon until it has loaded.
    pub picture: Option<String>,
    /// A child's picture in the icon's place (the switch to that child's Home).
    pub child: Option<crate::child::Child>,
    /// A colour sample before the label (the accent colour's values).
    pub swatch: Option<[f32; 4]>,
    /// Label and value are drawn as given (server / user content, or already translated).
    pub raw: bool,
}

impl Row {
    pub fn new(label: impl Into<String>) -> Row {
        Row { label: label.into(), ..Default::default() }
    }
    pub fn value(mut self, v: impl Into<String>) -> Row {
        self.value = Some(v.into());
        self
    }
    pub fn active(mut self, on: bool) -> Row {
        self.active = on;
        self
    }
    pub fn icon(mut self, k: icon::Kind) -> Row {
        self.icon = Some(k);
        self
    }
    pub fn picture(mut self, url: Option<String>) -> Row {
        self.picture = url.filter(|u| !u.is_empty());
        self
    }
    pub fn child(mut self, c: Option<crate::child::Child>) -> Row {
        self.child = c;
        self
    }
    pub fn swatch(mut self, c: Option<[f32; 4]>) -> Row {
        self.swatch = c;
        self
    }
    /// Not looked up in the translations (see [`Row::raw`]).
    pub fn raw(mut self) -> Row {
        self.raw = true;
        self
    }
}

/// A focusable vertical list. Elements are `base + index`.
#[derive(Clone, Debug)]
pub struct VList {
    pub entry: EntryId,
    pub group: GroupId,
    pub base: u32,
    pub rect: Rect,
    pub row_h: f32,
    pub text_size: i32,
    /// The first row shown last time ([`VList::top_for`]).
    pub top: std::cell::Cell<usize>,
}

impl VList {
    pub fn rows_visible(&self) -> usize {
        (self.rect.h / self.row_h).floor().max(1.0) as usize
    }
    pub fn elem(&self, i: usize) -> u32 {
        self.base + i as u32
    }
    pub fn index(&self, e: u32, len: usize) -> Option<usize> {
        e.checked_sub(self.base).map(|i| i as usize).filter(|&i| i < len)
    }
    pub fn key(&self, i: usize) -> FocusKey<u32> {
        FocusKey { entry: self.entry, elem: self.elem(i) }
    }
    /// First visible row: it stays where it is and only moves to keep `focus` on screen, so the
    /// rows do not slide away under a pointer going up a scrolled list.
    pub fn top_for(&self, focus: Option<usize>, len: usize) -> usize {
        let vis = self.rows_visible();
        let mut t = self.top.get();
        if let Some(f) = focus {
            t = t.min(f).max((f + 1).saturating_sub(vis));
        }
        t = t.min(len.saturating_sub(vis));
        self.top.set(t);
        t
    }
    pub fn row_rect(&self, i: usize, top: usize) -> Rect {
        Rect::new(self.rect.x, self.rect.y + (i as f32 - top as f32) * self.row_h, self.rect.w, self.row_h - 6.0)
    }
    pub fn spec(&self, len: usize) -> GroupSpec {
        GroupSpec {
            id: self.group,
            kind: GroupKind::Column,
            seat: Seat::Remembered,
            reachable: AxisMask::BOTH,
            edge: [EdgeRule::Geometric; 4],
            extent: self.rect,
            len,
            elem: ElemKind::Control,
        }
    }
    /// [`spec`](Self::spec) for a list Left leaves the way BACK does (a drop-down, the comments,
    /// a settings sub-page), as YouTube's own TV app does.
    pub fn spec_left_back(&self, len: usize) -> GroupSpec {
        let mut g = self.spec(len);
        g.edge[2] = EdgeRule::Nav(plx_machine::machine::NavOpKind::Back);
        g
    }
    pub fn place(&self, e: u32, len: usize, focus: Option<usize>) -> Option<Placed> {
        let i = self.index(e, len)?;
        let r = self.row_rect(i, self.top_for(focus, len));
        Some(Placed { rect: r, rest_rect: r, clip: self.rect, index: Some(i as u32) })
    }
    /// [`place`](Self::place) with the list scrolled to `top` (a list scrolled by the wheel).
    pub fn place_top(&self, e: u32, len: usize, top: usize) -> Option<Placed> {
        let i = self.index(e, len)?;
        let r = self.row_rect(i, top);
        Some(Placed { rect: r, rest_rect: r, clip: self.rect, index: Some(i as u32) })
    }
    pub fn neighbour(&self, key: FocusKey<u32>, dir: Dir, len: usize) -> Step<u32> {
        let Some(i) = self.index(key.elem, len) else { return Step::Edge };
        match dir {
            Dir::Up if i > 0 => Step::Move(self.key(i - 1)),
            Dir::Down if i + 1 < len => Step::Move(self.key(i + 1)),
            _ => Step::Edge,
        }
    }
    pub fn focused(&self, cx: &Cx<'_, YtHost>, len: usize) -> Option<usize> {
        cx.focus.current.filter(|k| k.entry == self.entry).and_then(|k| self.index(k.elem, len))
    }
    /// Registers the visible rows with the pointer hit map (Magic Remote hover / click).
    pub fn stops(&self, f: &mut plx_ui::screen::DrawFrame<'_, '_, YtHost>, len: usize) {
        let focus = self.focused(f.cx, len);
        let top = self.top_for(focus, len);
        for i in (top..len).take(self.rows_visible()) {
            stop(f, FocusKey { entry: self.entry, elem: self.elem(i) }, self.row_rect(i, top), self.rect);
        }
    }

    /// Draws the visible rows; a label (and value) too long for its row fades out where it is cut.
    pub fn draw(&self, p: Painter, m: &dyn plx_machine::machine::Measure, rows: &[Row], focus: Option<usize>) {
        let top = self.top_for(focus, rows.len());
        let vis = self.rows_visible();
        for (i, row) in rows.iter().enumerate().skip(top).take(vis) {
            let r = self.row_rect(i, top);
            let focused = focus == Some(i);
            if focused {
                fill(p, r, 12.0, ROW_FOCUS);
            }
            if row.active {
                fill(p, Rect::new(r.x, r.y + 12.0, 6.0, r.h - 24.0), 3.0, accent());
            }
            let ty = r.y + (r.h - self.text_size as f32 * 1.3) / 2.0;
            let col = if focused || row.active { WHITE } else { DIM };
            let mut lx = r.x + 28.0;
            if let Some(k) = row.icon {
                let s = self.text_size as f32 * 1.15;
                let tex = row.picture.as_deref().map_or(0, |url| plx_ui::tex::resolve_wh_on(0, url, 0, 0, false).0);
                if let Some(c) = row.child {
                    crate::child::face(p, c, Rect::new(lx + (s - 54.0) / 2.0, r.y + (r.h - 54.0) / 2.0, 54.0, 54.0), true);
                } else if tex != 0 {
                    // A little larger than the icon: a face needs the room.
                    let d = s * 1.3;
                    let pr = Rect::new(lx - (d - s) / 2.0, r.y + (r.h - d) / 2.0, d, d);
                    p.tex_uv(tex, [0.0, 0.0, 1.0, 1.0], pr, d / 2.0, dimmed(if focused || row.active { WHITE } else { [0.8, 0.8, 0.8, 1.0] }));
                } else {
                    icon::draw(p, k, Rect::new(lx, r.y + (r.h - s) / 2.0, s, s), col, false);
                }
                lx += s + 20.0;
            }
            if let Some(c) = row.swatch {
                let d = self.text_size as f32;
                swatch(p, lx, r.y + r.h / 2.0, d, c);
                lx += d + 20.0;
            }
            let bold = focused || row.active;
            let tr = |s: &str| if row.raw { s.to_string() } else { crate::i18n::tr(s).to_string() };
            let right = r.x + r.w - 24.0;
            // The value keeps its natural width up to half the row; the label takes what is left.
            let mut vw = 0.0;
            if let Some(v) = &row.value {
                let v = tr(v);
                vw = text_width(m, &v, self.text_size, false).min((r.w - 56.0) / 2.0);
                text_cut(p, m, &v, right, ty, vw, self.text_size, if focused { WHITE } else { DIM }, ALIGN_RIGHT, false);
            }
            let room = (right - lx - if vw > 0.0 { vw + 24.0 } else { 0.0 }).max(40.0);
            if focused {
                // The focused row's label glides when it does not fit, as a long title does.
                marquee(p, m, &tr(&row.label), lx, ty, room, Line { size: self.text_size, bold, ink: col, clock: GLIDE_LIST_LABEL, slack: 0.0 });
            } else {
                text_cut(p, m, &tr(&row.label), lx, ty, room, self.text_size, col, ALIGN_LEFT, bold);
            }
        }
        if top > 0 {
            text(p, "\u{25B2}", self.rect.x + self.rect.w / 2.0, self.rect.y - 34.0, 22, FAINT, ALIGN_CENTER, false);
        }
        if top + vis < rows.len() {
            text(p, "\u{25BC}", self.rect.x + self.rect.w / 2.0, self.rect.y + self.rect.h, 22, FAINT, ALIGN_CENTER, false);
        }
    }
}

/// A drop-down list of an option's values (a combo box): opens beside the option's row, the
/// current value ticked; OK picks one, BACK closes. The screen routes focus to it while open.
pub struct ChoiceBox {
    /// The option row it belongs to.
    pub row: usize,
    /// Values as the option reports them (translated when drawn).
    pub options: Vec<String>,
    pub current: usize,
    pub list: VList,
    /// The values are content (audio track names): shown as given, not translated.
    pub raw: bool,
    /// The colour a value stands for, shown before it.
    pub swatch: fn(&str) -> Option<[f32; 4]>,
}

pub const CHOICE_BASE: u32 = 0x7f00_0000;
pub const CHOICE_GROUP: GroupId = GroupId(77);

impl ChoiceBox {
    /// `anchor`: the option row's rect; the box opens to its right edge, below it when it fits
    /// there, else on the side with more room, made shorter (it scrolls) rather than covering the
    /// row.
    pub fn new(entry: EntryId, row: usize, options: Vec<String>, current: usize, anchor: Rect) -> ChoiceBox {
        const ROW_H: f32 = 52.0;
        const GAP: f32 = 8.0;
        let w = 440.0;
        let x = (anchor.x + anchor.w - w).clamp(20.0, 1900.0 - w);
        let below = 1060.0 - (anchor.y + anchor.h + GAP);
        let above = anchor.y - GAP - 20.0;
        let want = options.len().min(12);
        let fits = |room: f32| (((room - 16.0) / ROW_H).floor().max(0.0) as usize).min(want);
        let down = fits(below) == want || below >= above;
        let n = fits(if down { below } else { above }).max(want.min(3));
        let h = n as f32 * ROW_H + 16.0;
        let y = if down { (anchor.y + anchor.h + GAP).min(1060.0 - h) } else { (anchor.y - GAP - h).max(20.0) };
        ChoiceBox {
            row,
            options,
            current,
            list: VList { entry, group: CHOICE_GROUP, base: CHOICE_BASE, rect: Rect::new(x + 8.0, y + 8.0, w - 16.0, h - 16.0), row_h: ROW_H, text_size: 26, top: Default::default() },
            raw: false,
            swatch: |_| None,
        }
    }
    /// The values are names of colours.
    pub fn swatches(mut self, f: fn(&str) -> Option<[f32; 4]>) -> ChoiceBox {
        self.swatch = f;
        self
    }
    /// Values shown as given (see [`ChoiceBox::raw`]).
    pub fn raw(mut self, on: bool) -> ChoiceBox {
        self.raw = on;
        self
    }
    pub fn owns(&self, e: u32) -> bool {
        self.list.index(e, self.options.len()).is_some()
    }
    pub fn draw(&self, f: &mut plx_ui::screen::DrawFrame<'_, '_, YtHost>) {
        let p = f.painter;
        let r = self.list.rect;
        fill(p, Rect::new(r.x - 8.0, r.y - 8.0, r.w + 16.0, r.h + 16.0), 14.0, [0.13, 0.13, 0.16, 1.0]);
        let rows: Vec<Row> = self
            .options
            .iter()
            .enumerate()
            .map(|(i, o)| {
                let label = if self.raw { o.clone() } else { crate::i18n::tr(o).to_string() };
                Row::new(label).value(if i == self.current { "\u{2713}" } else { "" }).active(i == self.current).swatch(if self.raw { None } else { (self.swatch)(o) }).raw()
            })
            .collect();
        self.list.draw(p, f.measure, &rows, self.list.focused(f.cx, rows.len()));
        self.list.stops(f, rows.len());
    }
}

/// Line icons (shapes after Lucide, ISC licence), drawn through plx's SVG mask renderer and tinted.
pub mod icon {
    use plx_ui::{Painter, Rect};
    const HEAD: &str = r##"<svg viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round">"##;
    const THUMB_UP: &str = r##"<path d="M7 10v12"/><path d="M15 5.88 14 10h5.83a2 2 0 0 1 1.92 2.56l-2.33 8A2 2 0 0 1 17.5 22H4a2 2 0 0 1-2-2v-8a2 2 0 0 1 2-2h2.76a2 2 0 0 0 1.79-1.11L12 2a3.13 3.13 0 0 1 3 3.88Z"/>"##;
    const THUMB_DOWN: &str = r##"<path d="M17 14V2"/><path d="M9 18.12 10 14H4.17a2 2 0 0 1-1.92-2.56l2.33-8A2 2 0 0 1 6.5 2H20a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2h-2.76a2 2 0 0 0-1.79 1.11L12 22a3.13 3.13 0 0 1-3-3.88Z"/>"##;
    const CHAT: &str = r##"<path d="M7.9 20A9 9 0 1 0 4 16.1L2 22Z"/>"##;
    const GEAR: &str = r##"<path d="M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2z"/><circle cx="12" cy="12" r="3"/>"##;

    const PLAY: &str = r##"<path d="M6 3l14 9-14 9z"/>"##;
    const PAUSE: &str = r##"<path d="M6 4h4v16H6z"/><path d="M14 4h4v16h-4z"/>"##;
    const PREV: &str = r##"<path d="M19 20 9 12l10-8z"/><path d="M5 19V5"/>"##;
    const NEXT: &str = r##"<path d="M5 4l10 8-10 8z"/><path d="M19 5v14"/>"##;
    const REPEAT: &str = r##"<path d="m17 2 4 4-4 4"/><path d="M3 11v-1a4 4 0 0 1 4-4h14"/><path d="m7 22-4-4 4-4"/><path d="M21 13v1a4 4 0 0 1-4 4H3"/>"##;
    const REPEAT1: &str = r##"<path d="m17 2 4 4-4 4"/><path d="M3 11v-1a4 4 0 0 1 4-4h14"/><path d="m7 22-4-4 4-4"/><path d="M21 13v1a4 4 0 0 1-4 4H3"/><path d="M11 10h1v4"/>"##;
    const AUTOPLAY: &str = r##"<path d="M5 5l9 7-9 7z"/><path d="M14 5l9 7-9 7"/>"##;
    const LIST_END: &str = r##"<path d="M16 12H3"/><path d="M16 6H3"/><path d="M10 18H3"/><path d="M21 6v10a2 2 0 0 1-2 2h-5"/><path d="m16 16-2 2 2 2"/>"##;
    const SHUFFLE: &str = r##"<path d="m18 14 4 4-4 4"/><path d="m18 2 4 4-4 4"/><path d="M2 18h1.4c1.3 0 2.5-.6 3.3-1.7l6.1-8.6c.7-1.1 2-1.7 3.3-1.7H22"/><path d="M2 6h1.9c1.5 0 2.9.9 3.6 2.2"/><path d="M22 18h-5.9c-1.3 0-2.6-.7-3.3-1.8l-.5-.8"/>"##;
    const LIST_REVERSE: &str = r##"<path d="M3 6h10"/><path d="M3 12h10"/><path d="M3 18h10"/><path d="M19 20V4"/><path d="m15 8 4-4 4 4"/>"##;
    const LEAVE: &str = r##"<path d="M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4"/><path d="m16 17 5-5-5-5"/><path d="M21 12H9"/>"##;
    const PAUSE_END: &str = r##"<circle cx="12" cy="12" r="10"/><path d="M10 15V9"/><path d="M14 15V9"/>"##;
    const GAUGE: &str = r##"<path d="m12 14 4-4"/><path d="M3.34 19a10 10 0 1 1 17.32 0"/>"##;
    const LIST_PLUS: &str = r##"<path d="M11 12H3"/><path d="M16 6H3"/><path d="M16 18H3"/><path d="M18 9v6"/><path d="M21 12h-6"/>"##;
    const BELL: &str = r##"<path d="M6 8a6 6 0 0 1 12 0c0 7 3 9 3 9H3s3-2 3-9"/><path d="M10.3 21a1.94 1.94 0 0 0 3.4 0"/>"##;
    const INFO: &str = r##"<circle cx="12" cy="12" r="10"/><path d="M12 16v-4"/><path d="M12 8h.01"/>"##;
    const SHIELD: &str = r##"<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/><path d="M10 9l5 3-5 3z"/>"##;
    const SCREEN_OFF: &str = r##"<path d="M17 17H4a2 2 0 0 1-2-2V5c0-1.5 1-2 1-2"/><path d="M22 15V5a2 2 0 0 0-2-2H9"/><path d="M8 21h8"/><path d="M12 17v4"/><path d="m2 2 20 20"/>"##;
    const CLOCK: &str = r##"<circle cx="12" cy="12" r="10"/><path d="M12 6v6l4 2"/>"##;
    const LIST: &str = r##"<path d="M3 6h.01"/><path d="M3 12h.01"/><path d="M3 18h.01"/><path d="M8 6h13"/><path d="M8 12h13"/><path d="M8 18h13"/>"##;

    const HOME: &str = r##"<path d="M15 21v-8a1 1 0 0 0-1-1h-4a1 1 0 0 0-1 1v8"/><path d="M3 10a2 2 0 0 1 .709-1.528l7-5.999a2 2 0 0 1 2.582 0l7 5.999A2 2 0 0 1 21 10v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>"##;
    const FLAME: &str = r##"<path d="M8.5 14.5A2.5 2.5 0 0 0 11 12c0-1.38-.5-2-1-3-1.072-2.143-.224-4.054 2-6 .5 2.5 2 4.9 4 6.5 2 1.6 3 3.5 3 5.5a7 7 0 1 1-14 0c0-1.153.433-2.294 1-3a2.5 2.5 0 0 0 2.5 2.5z"/>"##;
    const SUBS: &str = r##"<path d="M4 7h16a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V9a2 2 0 0 1 2-2z"/><path d="M6 3h12"/><path d="M10 11l5 3-5 3z"/>"##;
    const USERS: &str = r##"<path d="M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2"/><circle cx="9" cy="7" r="4"/><path d="M22 21v-2a4 4 0 0 0-3-3.87"/><path d="M16 3.13a4 4 0 0 1 0 7.75"/>"##;
    const HISTORY: &str = r##"<path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5"/><path d="M12 7v5l4 2"/>"##;
    const LIBRARY: &str = r##"<path d="m16 6 4 14"/><path d="M12 6v14"/><path d="M8 8v12"/><path d="M4 4v16"/>"##;
    const MUSIC: &str = r##"<path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/>"##;
    const GAMEPAD: &str = r##"<path d="M6 12h4"/><path d="M8 10v4"/><path d="M15 13h.01"/><path d="M18 11h.01"/><path d="M4 6h16a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2z"/>"##;
    const NEWS: &str = r##"<path d="M4 22h16a2 2 0 0 0 2-2V4a2 2 0 0 0-2-2H8a2 2 0 0 0-2 2v16a2 2 0 0 1-2 2Zm0 0a2 2 0 0 1-2-2v-9c0-1.1.9-2 2-2h2"/><path d="M18 14h-8"/><path d="M15 18h-5"/><path d="M10 6h8v4h-8V6Z"/>"##;
    const MIC: &str = r##"<path d="M12 2a3 3 0 0 0-3 3v7a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3Z"/><path d="M19 10v2a7 7 0 0 1-14 0v-2"/><path d="M12 19v3"/>"##;
    const LIVE: &str = r##"<path d="M4.9 19.1C1 15.2 1 8.8 4.9 4.9"/><path d="M7.8 16.2c-2.3-2.3-2.3-6.1 0-8.5"/><circle cx="12" cy="12" r="2"/><path d="M16.2 7.8c2.3 2.3 2.3 6.1 0 8.5"/><path d="M19.1 4.9C23 8.8 23 15.1 19.1 19"/>"##;
    const FILM: &str = r##"<path d="M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2z"/><path d="M7 3v18"/><path d="M3 7.5h4"/><path d="M3 12h18"/><path d="M3 16.5h4"/><path d="M17 3v18"/><path d="M17 7.5h4"/><path d="M17 16.5h4"/>"##;
    const TROPHY: &str = r##"<path d="M6 9H4.5a2.5 2.5 0 0 1 0-5H6"/><path d="M18 9h1.5a2.5 2.5 0 0 0 0-5H18"/><path d="M4 22h16"/><path d="M10 14.66V17c0 .55-.47.98-.97 1.21C7.85 18.75 7 20.24 7 22"/><path d="M14 14.66V17c0 .55.47.98.97 1.21C16.15 18.75 17 20.24 17 22"/><path d="M18 2H6v7a6 6 0 0 0 12 0V2Z"/>"##;
    const TRENDING: &str = r##"<path d="M22 7 13.5 15.5 8.5 10.5 2 17"/><path d="M16 7h6v6"/>"##;
    const SEARCH: &str = r##"<circle cx="11" cy="11" r="8"/><path d="m21 21-4.3-4.3"/>"##;
    const USER: &str = r##"<path d="M19 21v-2a4 4 0 0 0-4-4H9a4 4 0 0 0-4 4v2"/><circle cx="12" cy="7" r="4"/>"##;
    const PIN: &str = r##"<path d="M12 17v5"/><path d="M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"/>"##;
    const HD: &str = r##"<path d="M4 4h16a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2z"/><path d="M6.5 9v6"/><path d="M11 9v6"/><path d="M6.5 12H11"/><path d="M14 9v6h1.3a2.2 2.2 0 0 0 2.2-2.2v-1.6A2.2 2.2 0 0 0 15.3 9z"/>"##;
    const STAR: &str = r##"<path d="M12 2l3.09 6.26L22 9.27l-5 4.87 1.18 6.88L12 17.77l-6.18 3.25L7 14.14 2 9.27l6.91-1.01L12 2z"/>"##;
    const FOLDER: &str = r##"<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>"##;
    const CIRCLE_PLAY: &str = r##"<circle cx="12" cy="12" r="10"/><path d="M10 8l6 4-6 4z"/>"##;
    const CAPTIONS: &str = r##"<path d="M5 5h14a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2z"/><path d="M7 15h4"/><path d="M15 15h2"/><path d="M7 11h2"/><path d="M13 11h4"/>"##;
    const FILTER: &str = r##"<path d="M10 20a1 1 0 0 0 .55.9l2 1A1 1 0 0 0 14 21v-7a2 2 0 0 1 .52-1.34L21.74 4.67A1 1 0 0 0 21 3H3a1 1 0 0 0-.74 1.67l7.22 7.99A2 2 0 0 1 10 14z"/>"##;
    const MONITOR: &str = r##"<path d="M4 3h16a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2z"/><path d="M8 21h8"/><path d="M12 17v4"/>"##;
    const CAST: &str = r##"<path d="M2 8V6a2 2 0 0 1 2-2h16a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2h-6"/><path d="M2 12a9 9 0 0 1 8 8"/><path d="M2 16a5 5 0 0 1 4 4"/><path d="M2 20h.01"/>"##;
    const CHEVRON: &str = r##"<path d="m9 18 6-6-6-6"/>"##;
    const CLOSE: &str = r##"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"##;
    const EXPAND: &str = r##"<path d="M8 3H5a2 2 0 0 0-2 2v3"/><path d="M21 8V5a2 2 0 0 0-2-2h-3"/><path d="M3 16v3a2 2 0 0 0 2 2h3"/><path d="M16 21h3a2 2 0 0 0 2-2v-3"/>"##;

    #[derive(Clone, Copy, PartialEq, Debug)]
    pub enum Kind {
        ThumbUp,
        ThumbDown,
        Chat,
        Gear,
        Cc,
        Play,
        Pause,
        Prev,
        Next,
        List,
        Home,
        Flame,
        Subs,
        Users,
        History,
        Library,
        Music,
        Gamepad,
        News,
        Mic,
        Live,
        Film,
        Trophy,
        Trending,
        Search,
        User,
        Star,
        Folder,
        Repeat,
        Repeat1,
        Autoplay,
        PauseEnd,
        Gauge,
        ListPlus,
        Bell,
        Info,
        Shield,
        ScreenOff,
        Clock,
        /// Playback mode "the list once": a list ending in a return arrow.
        ListEnd,
        /// Playback mode "shuffle": crossing arrows.
        Shuffle,
        /// Playback mode "reverse": a list with an upward arrow beside it.
        ListReverse,
        /// Playback mode "leave the player": an arrow out of a door.
        Leave,
        /// Settings categories: playback, subtitles, content filters, interface, remote control.
        CirclePlay,
        Captions,
        Filter,
        Monitor,
        Cast,
        /// A row that opens a page.
        Chevron,
        /// The mini player's buttons: close (a cross) and full screen (four corners).
        Close,
        Expand,
        /// Pinned to the sidebar.
        Pin,
        /// The player's quality button.
        Hd,
    }

    fn svg(k: Kind, filled: bool) -> &'static str {
        use std::sync::OnceLock;
        static S: OnceLock<Vec<String>> = OnceLock::new();
        let all = S.get_or_init(|| {
            let mut v = Vec::new();
            for body in [
                THUMB_UP, THUMB_DOWN, CHAT, GEAR, PLAY, PAUSE, PREV, NEXT, LIST, HOME, FLAME, SUBS, USERS, HISTORY, LIBRARY, MUSIC, GAMEPAD,
                NEWS, MIC, LIVE, FILM, TROPHY, TRENDING, SEARCH, USER, STAR, FOLDER, REPEAT, REPEAT1, AUTOPLAY, PAUSE_END, GAUGE,
                LIST_PLUS, BELL, INFO, SHIELD, SCREEN_OFF, CLOCK, LIST_END, SHUFFLE, LIST_REVERSE, LEAVE, CIRCLE_PLAY, CAPTIONS, FILTER,
                MONITOR, CAST, CHEVRON, CLOSE, EXPAND, PIN, HD,
            ] {
                v.push(format!("{HEAD}{body}</svg>"));
                v.push(format!("{}{body}</svg>", HEAD.replace(r##"fill="none""##, r##"fill="#ffffff""##)));
            }
            v
        });
        let i = match k {
            Kind::ThumbUp => 0,
            Kind::ThumbDown => 2,
            Kind::Chat => 4,
            Kind::Gear | Kind::Cc => 6,
            Kind::Play => 8,
            Kind::Pause => 10,
            Kind::Prev => 12,
            Kind::Next => 14,
            Kind::List => 16,
            Kind::Home => 18,
            Kind::Flame => 20,
            Kind::Subs => 22,
            Kind::Users => 24,
            Kind::History => 26,
            Kind::Library => 28,
            Kind::Music => 30,
            Kind::Gamepad => 32,
            Kind::News => 34,
            Kind::Mic => 36,
            Kind::Live => 38,
            Kind::Film => 40,
            Kind::Trophy => 42,
            Kind::Trending => 44,
            Kind::Search => 46,
            Kind::User => 48,
            Kind::Star => 50,
            Kind::Folder => 52,
            Kind::Repeat => 54,
            Kind::Repeat1 => 56,
            Kind::Autoplay => 58,
            Kind::PauseEnd => 60,
            Kind::Gauge => 62,
            Kind::ListPlus => 64,
            Kind::Bell => 66,
            Kind::Info => 68,
            Kind::Shield => 70,
            Kind::ScreenOff => 72,
            Kind::Clock => 74,
            Kind::ListEnd => 76,
            Kind::Shuffle => 78,
            Kind::ListReverse => 80,
            Kind::Leave => 82,
            Kind::CirclePlay => 84,
            Kind::Captions => 86,
            Kind::Filter => 88,
            Kind::Monitor => 90,
            Kind::Cast => 92,
            Kind::Chevron => 94,
            Kind::Close => 96,
            Kind::Expand => 98,
            Kind::Pin => 100,
            Kind::Hd => 102,
        };
        &all[i + filled as usize]
    }

    /// Draws icon `k` in the square `r`, `filled` for an active state.
    pub fn draw(p: Painter, k: Kind, r: Rect, tint: [f32; 4], filled: bool) {
        let tint = super::dimmed(tint);
        if k == Kind::Cc {
            plx_ui::icons::draw(p, plx_ui::icons::Icon::Cc, r, tint);
            return;
        }
        plx_ui::icons::draw_svg(p, plx_ui::icons::Svg::new(svg(k, filled)), r, tint);
    }
}

#[cfg(test)]
mod beside_tests {
    #[test]
    fn a_video_beside_a_panel_has_a_window_of_its_own_shape() {
        use super::beside_panel;
        let wide = [10.0, 198.0, 1216.0, 684.0];
        for (w, h) in [(1920, 1080), (854, 480), (0, 0), (1920, 800)] {
            assert_eq!(beside_panel(w, h), wide, "{w}x{h}");
        }
        assert_eq!(beside_panel(1440, 1080), [10.0, 84.0, 1216.0, 912.0], "4:3 is as wide as 16:9");
        assert_eq!(beside_panel(1080, 1080), [78.0, 0.0, 1080.0, 1080.0], "a square one is as tall as the screen");
        assert_eq!(beside_panel(1080, 1920), [314.0, 0.0, 608.0, 1080.0], "so is a vertical one");
    }
}

#[cfg(test)]
mod dim_tests {
    use super::*;

    #[test]
    fn player_dim_and_panel_keys_reach_the_other_side() {
        assert!(key_lifts_dim(100, 0) && key_lifts_dim(40, 30) && !key_lifts_dim(40, 0));
        set_player_dim(60, false);
        assert_eq!(player_dim(), (0.6, false));
        set_player_dim(250, true);
        assert_eq!(player_dim(), (1.0, true));
        set_player_dim(0, true);
        assert_eq!(player_dim().0, 0.0);
        // A key a panel took is seen once; the clock's zero still counts as a key.
        assert_eq!(take_panel_key(), None);
        panel_key(0);
        assert_eq!(take_panel_key(), Some(1));
        panel_key(5000);
        assert_eq!(take_panel_key(), Some(5000));
        assert_eq!(take_panel_key(), None);
    }
}

#[cfg(test)]
mod bundled_script_font_tests {
    /// The Indic faces that stand in where the television has none (issue #27) are in the package,
    /// each covering its own script's letters, vowel signs and virama, and none of them Hebrew or
    /// Arabic (those must reach the shaped right-to-left links only).
    #[test]
    fn each_bundled_indic_face_covers_its_own_script() {
        let scripts = [
            ("devanagari", 0x0915, 0x093F, 0x094D),
            ("bengali", 0x0995, 0x09BF, 0x09CD),
            ("gujarati", 0x0A95, 0x0ABF, 0x0ACD),
            ("gurmukhi", 0x0A15, 0x0A3F, 0x0A4D),
            ("kannada", 0x0C95, 0x0CBF, 0x0CCD),
            ("malayalam", 0x0D15, 0x0D3F, 0x0D4D),
            ("oriya", 0x0B15, 0x0B3F, 0x0B4D),
            ("tamil", 0x0B95, 0x0BBF, 0x0BCD),
            ("telugu", 0x0C15, 0x0C3F, 0x0C4D),
        ];
        let pkg = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/pkg"));
        for (i, (script, ka, i_sign, virama)) in scripts.into_iter().enumerate() {
            let name = plx_gfx::text::BUNDLED_SCRIPT_FONTS[i].unwrap();
            assert_eq!(name, format!("appfont-{script}.ttf"));
            let c = plx_base::fontcov::of_file(&pkg.join(name)).unwrap();
            for cp in [ka, i_sign, virama] {
                assert!(c.contains(cp), "{script}: U+{cp:04X}");
            }
            assert!(!(0x0590..0x0700).any(|cp| c.contains(cp)), "{script} carries Hebrew or Arabic");
        }
    }

    /// Older firmware has no Armenian face and Inter has no Armenian letters, so the bundled Noto
    /// Sans Armenian stands in (PR #54): capitals, small letters and the ligature և.
    #[test]
    fn bundled_armenian_face_covers_armenian() {
        let name = plx_gfx::text::BUNDLED_SCRIPT_FONTS.last().copied().flatten().unwrap();
        assert_eq!(name, "appfont-armenian.ttf");
        let pkg = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/pkg"));
        let c = plx_base::fontcov::of_file(&pkg.join(name)).unwrap();
        for cp in [0x0531, 0x0561, 0x0552, 0x0587] {
            assert!(c.contains(cp), "armenian: U+{cp:04X}");
        }
        assert!(!(0x0590..0x0700).any(|cp| c.contains(cp)), "armenian carries Hebrew or Arabic");
    }
}

#[cfg(test)]
mod vlist_tests {
    use super::*;

    #[test]
    fn a_list_moves_only_to_keep_the_focus_in_view() {
        let l = VList { entry: EntryId(1), group: GroupId(1), base: 0, rect: Rect::new(0.0, 0.0, 100.0, 50.0), row_h: 10.0, text_size: 8, top: Default::default() };
        assert_eq!(l.top_for(Some(2), 20), 0);
        assert_eq!(l.top_for(Some(9), 20), 5, "down past the last row shown");
        assert_eq!(l.top_for(Some(6), 20), 5, "up inside the view: it stays");
        assert_eq!(l.top_for(None, 20), 5, "the focus elsewhere: it stays");
        assert_eq!(l.top_for(Some(3), 20), 3, "up past the first row shown");
        assert_eq!(l.top_for(Some(1), 3), 0, "a list that became short");
    }
}
