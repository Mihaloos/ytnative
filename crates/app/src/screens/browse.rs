//! The root screen: a sidebar of sections (SmartTube style) and a grid of the selected section's
//! cards. Moving onto a sidebar section with the keys switches to it once the focus rests there
//! (`NAV_SETTLE_MS`), so Right goes straight into its cards; OK (or a click) switches at once and
//! reloads it. The pointer only moves the selection. OK on a card opens it; holding OK opens the
//! card's menu; the grid pages in more cards as you scroll.

use super::common;
use crate::favourites::{self, Favourite};
use crate::host::{YtArg, YtFx, YtHost, YtMsg};
use crate::store::{FeedKey, Section};
use crate::ui::{self, CardsSrc, Row, VList};
use plx_machine::machine::{Canon, Cx, Effects, EntryId, FocusKey, Fx, GroupId, Handled, LogicalState, Machine, NavOp, ScreenEvent};
use plx_ui::card_row::RowStyle;
use plx_ui::cards::{CardEvent, Grid, GridSpec, Kind, SectionSpec, Stack, StackEvent, StackPage};
use plx_ui::screen::Part;
use plx_ui::frame::Budget;
use plx_ui::screen::{At, Dir, DrawFrame, Focusable, GroupSpec, Placed, RenderStrategy, Screen, Step};
use plx_ui::Rect;
use std::borrow::Cow;

pub const STYLE: RowStyle = RowStyle { w: 336.0, h: 189.0, gap: 40.0, ..RowStyle::HOME };
/// Width the cards of a row share (right of the sidebar).
const ROW_W: f32 = 1768.0;
/// Left edge of the content (the sidebar is hidden and slides in over it).
const LEFT: f32 = 96.0;
/// Sidebar width.
const NAV_W: f32 = 390.0;

/// The grid keeps its scroll while focus is on the sidebar: opening the sidebar over a list scrolled
/// down (Notifications, Channels...) must not send the list to its top and back again when it closes.
fn spec(shorts: bool) -> GridSpec {
    let n = ui::card_cols();
    let (cols, style) = if shorts { (ui::short_cols(n), ui::short_style(n, ROW_W, ui::card_gap(n, 40.0))) } else { (n, ui::card_style(n, ROW_W, ui::card_gap(n, 40.0))) };
    GridSpec { home_when_unfocused: false, ..GridSpec::new(150.0, 96.0).columns(cols, style, LEFT) }
}
const G_NAV: GroupId = GroupId(1);
const G_GRID: GroupId = GroupId(2);
const NAV_BASE: u32 = 0x4000_0000;
const T_BACK: plx_machine::machine::TimerId = plx_machine::machine::TimerId(32);
/// Set by a page opened from the sidebar that Left took back to it (`FeedScreen::from_sidebar`):
/// the sidebar opens again when this screen is uncovered, on the row the page was opened from.
pub static REOPEN_SIDEBAR: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
const T_NAV: plx_machine::machine::TimerId = plx_machine::machine::TimerId(33);
/// How long the focus rests on a sidebar section before it is switched to: moving through the
/// sidebar with the keys loads only the section stopped at.
const NAV_SETTLE_MS: u32 = 250;
/// An Up / Down key last seen this recently is still held (the remote repeats a held key about
/// every 100 ms after the first half second).
const HELD_KEY_MS: u32 = 700;
/// Two BACK presses this close together on the sidebar exit the app.
const BACK_TWICE_MS: u32 = 700;
/// Shelf rows (Home, topics): 16:9 cards starting right of the sidebar.
const SHELF_STYLE: RowStyle = RowStyle { w: 336.0, h: 189.0, gap: 40.0, margin_x: LEFT, ..RowStyle::HOME };
/// Shelf styles for 3 to 6 cards per row (sections hold a `&'static` style).
static SHELF_STYLES: std::sync::LazyLock<[RowStyle; 4]> = std::sync::LazyLock::new(|| {
    [3usize, 4, 5, 6].map(|c| RowStyle { margin_x: LEFT, ..ui::card_style(c, ROW_W, ui::card_gap(c, 40.0)) })
});

/// The same for rows of Shorts: upright cards, as YouTube shows them.
static SHORT_STYLES: std::sync::LazyLock<[RowStyle; 4]> = std::sync::LazyLock::new(|| {
    [3usize, 4, 5, 6].map(|c| RowStyle { margin_x: LEFT, ..ui::short_style(c, ROW_W, ui::card_gap(c, 40.0)) })
});

fn shelf_style(shorts: bool) -> &'static RowStyle {
    let styles = if shorts { &SHORT_STYLES } else { &SHELF_STYLES };
    &styles[ui::card_cols() - 3]
}

/// A row of nothing but Shorts.
fn all_shorts(cards: &[crate::store::Card]) -> bool {
    !cards.is_empty() && cards.iter().all(|c| c.item.kind == yt_core::model::ItemKind::Short)
}
const SPACER: usize = usize::MAX;
/// Room above the first row (the page title).
const ROWS_TOP: f32 = 110.0;

/// The quick search of every section, beside the page title: the search button, the microphone,
/// then the last searches. On a TV without accounts the children's switch comes first, left of the
/// title, and the child's favourites, as round pictures, stand in place of the last searches. It is above the first row, so it takes no room from the videos, and
/// scrolls away with the page.
const BAR_BASE: u32 = 0x3000_0000;
const BAR_X: f32 = 560.0;
const BAR_Y: f32 = 22.0;
const BAR_H: f32 = 68.0;
const BAR_GAP: f32 = 16.0;
/// The widths of the search button, the microphone and a past search.
const BAR_SEARCH_W: f32 = 240.0;
const BAR_MIC_W: f32 = 104.0;
const BAR_PAST_W: f32 = 270.0;
const BAR_PAST_MAX: usize = 3;
/// A favourite's picture, the way to the next one, and how many fit.
const BAR_ROUND: f32 = 88.0;
const BAR_ROUND_STEP: f32 = 112.0;
const BAR_ROUND_MAX: usize = 7;
const G_BAR: GroupId = GroupId(90);
/// The children's switch, and where the page title starts beside it.
const KIDS: Rect = Rect::new(84.0, 8.0, 212.0, 100.0);
const KIDS_TITLE_X: f32 = 320.0;

/// What place `n` of the quick search is (its element is `BAR_BASE + n`; place 0 is there only
/// with the children's switch).
#[derive(Clone, Copy, PartialEq, Debug)]
enum BarItem {
    Children,
    Search,
    Mic,
    Offer(usize),
}

/// What the quick search offers after the microphone.
enum Offer {
    /// A past search.
    Past(String),
    /// A child's favourite.
    Favourite(Favourite),
}

fn bar_item(n: usize) -> BarItem {
    match n {
        0 => BarItem::Children,
        1 => BarItem::Search,
        2 => BarItem::Mic,
        _ => BarItem::Offer(n - 3),
    }
}

/// Place `n` of the quick search, the page's top edge being at `top`; `round`: it offers
/// favourites.
fn bar_rect(n: usize, top: f32, round: bool) -> Rect {
    let mic = BAR_X + BAR_SEARCH_W + BAR_GAP;
    let (x, w) = match bar_item(n) {
        BarItem::Children => return Rect::new(KIDS.x, top + KIDS.y, KIDS.w, KIDS.h),
        BarItem::Search => (BAR_X, BAR_SEARCH_W),
        BarItem::Mic => (mic, BAR_MIC_W),
        BarItem::Offer(i) if round => {
            let x = mic + BAR_MIC_W + 2.0 * BAR_GAP + i as f32 * BAR_ROUND_STEP;
            return Rect::new(x, top + BAR_Y + (BAR_H - BAR_ROUND) / 2.0, BAR_ROUND, BAR_ROUND);
        }
        BarItem::Offer(i) => (mic + BAR_MIC_W + BAR_GAP + i as f32 * (BAR_PAST_W + BAR_GAP), BAR_PAST_W),
    };
    Rect::new(x, top + BAR_Y, w, BAR_H)
}

/// The quick search as a focus group of `len` elements, the page's top edge being at `top`.
fn bar_group(len: usize, top: f32) -> GroupSpec {
    use plx_ui::screen::{AxisMask, EdgeRule, ElemKind, GroupKind, Seat};
    GroupSpec {
        id: G_BAR,
        kind: GroupKind::Free,
        // (`Rows::bar_seat`)
        seat: Seat::Projected,
        // Entered from below only: Right on a page's last card must not land up here.
        reachable: AxisMask::VERTICAL,
        edge: [EdgeRule::Stop, EdgeRule::Geometric, EdgeRule::Stop, EdgeRule::Stop],
        extent: Rect::new(0.0, top, 1920.0, ROWS_TOP),
        len,
        elem: ElemKind::Bare,
    }
}

/// The section's titled rows as a plx `Stack` page.
struct Rows {
    key: FeedKey,
    /// The quick search over them, or over the section's grid: what it offers. None in child mode.
    bar: Option<Vec<Offer>>,
    /// Whose offers they are; with a child, the children's switch is first in it.
    child: Option<crate::child::Child>,
}

impl Rows {
    /// Place `n` of the quick search, the page's top edge being at `top`.
    fn rect(&self, n: usize, top: f32) -> Rect {
        bar_rect(n, top, self.child.is_some())
    }

    /// The places the quick search has.
    fn bar_places(&self) -> std::ops::Range<usize> {
        let first = usize::from(self.child.is_none());
        first..self.bar.as_ref().map_or(first, |past| 3 + past.len())
    }

    fn bar_len(&self) -> usize {
        self.bar_places().len()
    }

    /// Where Up from the page lands: on the children's switch from the leftmost card, which is
    /// under it, else on Search.
    fn bar_seat(&self, from: Placed) -> u32 {
        BAR_BASE + u32::from(!(self.child.is_some() && from.rest_rect.x < KIDS.x + KIDS.w / 2.0))
    }

    /// Which place of the quick search `elem` is.
    fn bar_index(&self, elem: u32) -> Option<usize> {
        elem.checked_sub(BAR_BASE).map(|n| n as usize).filter(|n| self.bar_places().contains(n))
    }

    /// Where a move sideways from place `at` of the quick search ends inside it.
    fn bar_step(&self, at: usize, dir: Dir) -> Option<usize> {
        match dir {
            Dir::Left => at.checked_sub(1).filter(|n| self.bar_places().contains(n)),
            // The end of the bar, not a card further down.
            Dir::Right => Some((at + 1).min(self.bar_places().end - 1)),
            _ => None,
        }
    }
}

impl StackPage<YtHost> for Rows {
    type Key = usize;
    type Cards<'a> = CardsSrc<'a>;
    fn revision(&self, cx: &Cx<'_, YtHost>) -> u64 {
        cx.views.store.feed(&self.key).map_or(0, |f| ((f.shelves.len() as u64) << 32) | f.gen as u64)
    }
    fn sections(&self, cx: &Cx<'_, YtHost>, out: &mut Vec<SectionSpec<usize>>) {
        out.push(SectionSpec::new(SPACER, Kind::Custom { height: ROWS_TOP, focusable: true }, G_BAR));
        if let Some(f) = cx.views.store.feed(&self.key) {
            for (i, row) in f.shelves.iter().enumerate() {
                let style = shelf_style(all_shorts(&f.cards[row.range.clone()]));
                out.push(SectionSpec::new(i, Kind::Shelf { style, heading: 56.0 }, GroupId(100 + i as u32)));
            }
        }
    }
    fn fallback(&self, _cx: &Cx<'_, YtHost>, out: &mut Vec<usize>) {
        out.push(0);
    }
    fn cards<'a>(&'a self, cx: &'a Cx<'_, YtHost>, k: usize) -> Option<CardsSrc<'a>> {
        let f = cx.views.store.feed(&self.key)?;
        let r = f.shelves.get(k)?;
        // A row with a token asks for more as focus nears its end (plx's look-ahead).
        Some(CardsSrc { cards: &f.cards[r.range.clone()], more: r.continuation.is_some() })
    }
    // The quick search: the button and the past searches side by side.
    fn plain_len(&self, k: usize) -> usize {
        if k == SPACER { self.bar_len() } else { 0 }
    }
    fn plain_elem(&self, k: usize, n: usize) -> Option<u32> {
        (n < self.plain_len(k)).then(|| BAR_BASE + (self.bar_places().start + n) as u32)
    }
    fn plain_step(&self, _k: usize, at: usize, dir: Dir) -> Option<usize> {
        let first = self.bar_places().start;
        self.bar_step(first + at, dir).map(|n| n - first)
    }
    fn seat_override(&self, _cx: &Cx<'_, YtHost>, k: usize, from: Placed) -> Option<u32> {
        (k == SPACER && self.bar_len() > 0).then(|| self.bar_seat(from))
    }
    fn element_rect(&self, _cx: &Cx<'_, YtHost>, _k: usize, n: usize, section: Rect) -> Rect {
        self.rect(self.bar_places().start + n, section.y)
    }
    fn plain_group(&self, _cx: &Cx<'_, YtHost>, k: usize, _id: GroupId, extent: Rect) -> GroupSpec {
        bar_group(self.plain_len(k), extent.y)
    }
    /// The first row is revealed with the page at its top: its heading stays below the title
    /// band (plx's usual margin would let a scroll kept from before hide it there).
    fn reveal_margin(&self, k: usize) -> f32 {
        if k == 0 { ROWS_TOP } else { plx_ui::consts::MARGIN_Y }
    }
    /// Room under every shelf for the caption of the shelf below (plx asserts at least this much).
    fn shelf_foot(&self, _cx: &Cx<'_, YtHost>, _k: usize) -> f32 {
        plx_ui::consts::UNDER_LABEL_AIR
    }
    fn draw_heading(&self, k: usize, f: &mut DrawFrame<'_, '_, YtHost>, r: Rect, _lift: f32) {
        if let Some(row) = f.cx.views.store.feed(&self.key).and_then(|fd| fd.shelves.get(k)) {
            // An untitled row in a titled page reads as YouTube's own suggestions (as SmartTube).
            let title = if row.title.is_empty() { crate::i18n::tr("Suggestions") } else { row.title.as_str() };
            ui::text(f.painter, title, SHELF_STYLE.margin_x, r.y + 8.0, 32, ui::WHITE, ui::ALIGN_LEFT, true);
            // (Without the titles under the cards there is no room between the rows.)
            if let Some(c) = crate::child::now().filter(|_| ui::titles_under()) {
                let end = SHELF_STYLE.margin_x + ui::text_width(f.measure, &crate::i18n::tr(title), 32, true);
                crate::child::drawings(f.painter, c, k, r, end);
            }
        }
    }
}

/// The sidebar icon of a section (SmartTube's set, drawn as line icons).
fn section_icon(s: Section) -> ui::icon::Kind {
    use ui::icon::Kind as K;
    match s {
        Section::Home => K::Home,
        Section::Subscriptions => K::Subs,
        Section::Channels => K::Users,
        Section::History => K::History,
        Section::Library => K::Library,
        Section::Music => K::Music,
        Section::Gaming => K::Gamepad,
        Section::News => K::News,
        Section::Podcasts => K::Mic,
        Section::Live => K::Live,
        Section::Movies => K::Film,
        Section::Sports => K::Trophy,
        Section::Notifications => K::Bell,
        Section::Shorts => K::Play,
        Section::MyVideos => K::User,
        Section::Kids => K::Star,
    }
}

#[derive(Clone, Debug, PartialEq)]
enum NavItem {
    Section(Section),
    /// A pinned channel or playlist: (title, browse id, params).
    Pinned(String, String, Option<String>),
    /// A local channel group: (id, title).
    Group(String, String),
    /// "Play next", while videos are queued: how many.
    Queue(usize),
    Search,
    Settings,
    Account,
}

struct State(String);
impl LogicalState for State {
    fn write(&self, c: &mut Canon) {
        c.str(&self.0);
    }
    fn probe(&self, out: &mut String) {
        out.push_str(&self.0);
    }
}

pub struct BrowseScreen {
    entry: EntryId,
    nav: VList,
    grid: Grid,
    stack: Stack<usize>,
    rows: Rows,
    section: Section,
    /// A pinned channel / playlist or a channel group shown in place of the section (the sidebar
    /// focus rested on it, as on a section): its feed and its title. OK on it opens its own page.
    shown: Option<(FeedKey, String)>,
    /// Sidebar slide position (0 hidden, 1 shown) and the clock it was last stepped at.
    nav_t: f32,
    /// Last BACK on the sidebar (a second one soon after exits).
    back_at: u32,
    exit_armed: bool,
    nav_ms: u32,
    /// When an Up or Down key was last seen held (0 when released): a held key walks the
    /// sidebar without switching, and the section is switched to once it is let go (#37).
    nav_key_ms: u32,
    /// The sidebar was asked for (Left from the leftmost tile, or BACK): focus may stay there.
    nav_open: std::cell::Cell<bool>,
    /// A focus move the screen asks for (taken by the next `reconcile`).
    focus_req: std::cell::Cell<Option<u32>>,
    /// The sidebar row focus was last on.
    nav_last: std::cell::Cell<u32>,
    /// The card focus was last on (where a closed sidebar returns it).
    content_last: std::cell::Cell<u32>,
    state: State,
    /// Cards per row the grid / rows were built for.
    cols: usize,
    /// The section's rows when another screen covered this one (`Feed::gen`): rows rebuilt
    /// meanwhile (the Library's "On this TV" row after a change) are scrolled to again.
    covered_gen: u32,
    /// Frames left in which the focused row is revealed again (see `Uncover`).
    reveal_ticks: u8,
    /// The last `Store::subs_seek` request handled ("Remember position in Subscriptions", #38).
    subs_seek_seen: u32,
    /// `Store::groups_rev` this screen last saw.
    groups_rev_seen: u32,
}

fn nav_items(cx: &Cx<'_, YtHost>) -> Vec<NavItem> {
    let s = &cx.views.store.settings;
    let signed_in = cx.views.store.signed_in;
    let mut sections: Vec<NavItem> = s
        .sections
        .iter()
        .filter_map(|k| Section::from_key(k))
        .filter(|sec| sec.allowed(signed_in, s.child_mode, cx.views.store.kids))
        .map(NavItem::Section)
        .collect();
    if sections.is_empty() {
        sections.push(NavItem::Section(Section::Home));
    }
    // The account first, above Search: a click picks another user, a held OK manages them.
    let mut v: Vec<NavItem> = vec![NavItem::Account];
    if !s.child_mode {
        v.push(NavItem::Search);
    }
    // While videos are queued, "Play next" sits under Search.
    let queued = cx.views.store.play_next.len();
    if queued > 0 {
        v.push(NavItem::Queue(queued));
    }
    v.extend(sections);
    // A YouTube Kids profile: no pinned pages or channel groups (they load as signed out, not
    // through YouTube Kids).
    if !cx.views.store.kids {
        let account = cx.views.store.account_id();
        v.extend(s.pinned.iter().filter(|p| s.pin_shown_for(&p.1, &account)).map(|(t, id, p)| NavItem::Pinned(t.clone(), id.clone(), p.clone())));
        v.extend(cx.views.store.groups.iter().map(|(id, t)| NavItem::Group(id.clone(), t.clone())));
    }
    v.push(NavItem::Settings);
    v
}

impl BrowseScreen {
    pub fn new(entry: EntryId, cx: &Cx<'_, YtHost>) -> Self {
        let store = &cx.views.store;
        let section = Section::boot(&store.settings.boot_section, &store.settings, store.signed_in, store.kids);
        BrowseScreen {
            entry,
            nav: VList { entry, group: G_NAV, base: NAV_BASE, rect: Rect::new(24.0, 150.0, 340.0, 860.0), row_h: 68.0, text_size: 30, top: Default::default() },
            grid: Grid::new(entry, spec(section == Section::Shorts)),
            cols: ui::card_cols(),
            stack: Stack::new(entry).clipped(Rect::new(0.0, 0.0, 1920.0, 1080.0)),
            rows: Rows { key: FeedKey::Section(section), bar: None, child: store.child() },
            section,
            shown: None,
            nav_t: 0.0,
            back_at: 0,
            exit_armed: false,
            nav_ms: 0,
            nav_key_ms: 0,
            nav_open: std::cell::Cell::new(false),
            focus_req: std::cell::Cell::new(None),
            nav_last: std::cell::Cell::new(NAV_BASE),
            content_last: std::cell::Cell::new(0),
            state: State(section.key().into()),
            covered_gen: 0,
            reveal_ticks: 0,
            subs_seek_seen: store.subs_seek.0,
            groups_rev_seen: store.groups_rev,
        }
    }

    fn key(&self) -> FeedKey {
        match &self.shown {
            Some((k, _)) => k.clone(),
            None => FeedKey::Section(self.section),
        }
    }

    /// The quick search and what it offers, for what is on screen now.
    fn refresh_bar(&mut self, cx: &Cx<'_, YtHost>) {
        let s = &cx.views.store.settings;
        self.rows.child = cx.views.store.child();
        // The clock, where it is on, stands in the last one's place.
        let clock = usize::from(s.clock_on_pages);
        self.rows.bar = (!s.child_mode).then(|| match self.rows.child {
            Some(c) => {
                let list = favourites::load(c);
                // More than fit: the ones added last.
                let from = list.len().saturating_sub(BAR_ROUND_MAX - clock);
                list.into_iter().skip(from).map(Offer::Favourite).collect()
            }
            None => yt_core::search_history::SearchHistory::load().list().iter().take(BAR_PAST_MAX - clock).cloned().map(Offer::Past).collect(),
        });
    }

    /// The page's top edge on screen: the quick search scrolls away with the page.
    fn page_top(&self, cx: &Cx<'_, YtHost>) -> f32 {
        if self.rows_mode(cx) { -self.stack.scroll() } else { -self.grid.scroll() }
    }

    fn draw_bar(&self, f: &mut DrawFrame<'_, '_, YtHost>, offers: &[Offer]) {
        let top = self.page_top(f.cx);
        if top + BAR_Y + BAR_H <= 0.0 {
            return;
        }
        let p = f.painter;
        let at = f.cx.focus.current.filter(|k| k.entry == self.entry).map(|k| k.elem);
        for n in self.rows.bar_places() {
            let r = self.rows.rect(n, top);
            let on = at == Some(BAR_BASE + n as u32);
            let ink = if on { [0.09, 0.09, 0.11, 1.0] } else { ui::WHITE };
            let idle = crate::child::now().map_or([1.0, 1.0, 1.0, 0.12], |c| c.panel());
            let round = matches!(bar_item(n), BarItem::Offer(_)) && self.rows.child.is_some();
            if round && on {
                // A white ring around the picture.
                ui::fill(p, Rect::new(r.x - 8.0, r.y - 8.0, r.w + 16.0, r.h + 16.0), r.w / 2.0 + 8.0, [0.94, 0.94, 0.96, 1.0]);
            } else if !round && bar_item(n) != BarItem::Children {
                ui::fill(p, r, BAR_H / 2.0, if on { [0.94, 0.94, 0.96, 1.0] } else { idle });
            }
            let (kind, label) = match bar_item(n) {
                // Beside the title, which stays when the page scrolls (`draw`).
                BarItem::Children => continue,
                BarItem::Search => (ui::icon::Kind::Search, crate::i18n::tr("Search")),
                BarItem::Mic => {
                    ui::icon::draw(p, ui::icon::Kind::Mic, Rect::new(r.x + (r.w - 40.0) / 2.0, r.y + 14.0, 40.0, 40.0), ink, false);
                    continue;
                }
                BarItem::Offer(i) => match &offers[i] {
                    Offer::Past(q) => (ui::icon::Kind::History, q.as_str()),
                    Offer::Favourite(v) => {
                        v.draw(p, r);
                        if on {
                            // Its name under it, for whoever reads.
                            let w = ui::text_width(f.measure, &v.name, 26, true) + 40.0;
                            let x = (r.x + r.w / 2.0 - w / 2.0).min(1904.0 - w);
                            ui::fill(p, Rect::new(x, r.y + r.h + 14.0, w, 44.0), 22.0, [0.94, 0.94, 0.96, 1.0]);
                            ui::text_raw(p, &v.name, x + 20.0, r.y + r.h + 21.0, 26, ink, ui::ALIGN_LEFT, true);
                        }
                        continue;
                    }
                },
            };
            ui::icon::draw(p, kind, Rect::new(r.x + 22.0, r.y + 18.0, 32.0, 32.0), ink, false);
            ui::text_cut(p, f.measure, label, r.x + 68.0, r.y + 15.0, r.w - 92.0, 28, ink, ui::ALIGN_LEFT, true);
        }
    }

    /// The Shorts section is on screen: a grid of upright cards.
    fn shorts_page(&self) -> bool {
        self.key() == FeedKey::Section(Section::Shorts)
    }

    /// The sidebar row of what is on screen.
    fn is_shown(&self, item: &NavItem) -> bool {
        match (&self.shown, item) {
            (None, NavItem::Section(s)) => *s == self.section,
            (Some((k, _)), NavItem::Pinned(_, id, params)) => *k == FeedKey::browse(id, params.clone()),
            (Some((k, _)), NavItem::Group(id, _)) => *k == FeedKey::Group(id.clone()),
            (Some((k, _)), NavItem::Queue(_)) => k.is_queue(),
            _ => false,
        }
    }

    /// A pinned item or a channel group as the sidebar shows it in place: its feed and title.
    fn feed_of(item: &NavItem) -> Option<(FeedKey, String)> {
        match item {
            NavItem::Pinned(t, id, params) => Some((FeedKey::browse(id, params.clone()), t.clone())),
            NavItem::Group(id, t) => Some((FeedKey::Group(id.clone()), t.clone())),
            NavItem::Queue(_) => Some((FeedKey::queue(), crate::i18n::tr("Play next").to_string())),
            _ => None,
        }
    }

    /// New grid and rows for what is now on screen.
    fn relayout(&mut self) {
        self.grid = Grid::new(self.entry, spec(self.shorts_page()));
        self.cols = ui::card_cols();
        self.stack = Stack::new(self.entry).clipped(Rect::new(0.0, 0.0, 1920.0, 1080.0));
        self.rows = Rows { key: self.key(), bar: self.rows.bar.take(), child: self.rows.child };
        // The card focus was on belongs to the page left behind.
        self.content_last.set(0);
    }

    /// Shows a pinned item or a channel group in place of the section.
    fn show_feed(&mut self, shown: (FeedKey, String), cx: &Cx<'_, YtHost>, fx: &mut Effects<'_, YtHost>) {
        if self.shown.as_ref().is_some_and(|(k, _)| *k == shown.0) {
            return;
        }
        self.state = State(format!("{:?}", shown.0));
        self.shown = Some(shown);
        self.relayout();
        if cx.views.store.feed(&self.key()).is_none_or(|f| f.error.is_some()) {
            fx.push(Fx::App(YtFx::Load(self.key())));
        }
        fx.invalidate(plx_machine::present::Provenance::Input);
    }

    fn src<'a>(&self, cx: &Cx<'a, YtHost>) -> CardsSrc<'a> {
        let f = cx.views.store.feed(&self.key());
        CardsSrc { cards: f.map(|f| f.cards.as_slice()).unwrap_or(&[]), more: f.is_some_and(|f| f.continuation.is_some()) }
    }

    fn switch(&mut self, section: Section, cx: &Cx<'_, YtHost>, fx: &mut Effects<'_, YtHost>) {
        if section == self.section && self.shown.is_none() {
            return;
        }
        self.section = section;
        self.shown = None;
        self.state = State(section.key().into());
        self.relayout();
        // Not loaded yet, or it failed (the network was down): load it now.
        if cx.views.store.feed(&self.key()).is_none_or(|f| f.error.is_some()) {
            fx.push(Fx::App(YtFx::Load(self.key())));
        }
        fx.invalidate(plx_machine::present::Provenance::Input);
    }

    /// The section on screen left the sidebar (signed out, child mode turned on, the inbox
    /// turned off): Home takes its place, as at start, instead of a grid that stays empty
    /// under a sidebar that cannot select it again.
    fn leave_missing_section(&mut self, cx: &Cx<'_, YtHost>, fx: &mut Effects<'_, YtHost>) {
        if self.shown.is_some() {
            // An unpinned item or a deleted group: back to the section.
            if !nav_items(cx).iter().any(|i| Self::feed_of(i).is_some() && self.is_shown(i)) {
                self.shown = None;
                self.state = State(self.section.key().into());
                self.relayout();
                fx.invalidate(plx_machine::present::Provenance::Lifecycle);
            } else {
                return;
            }
        }
        let store = &cx.views.store;
        let to = Section::boot(self.section.key(), &store.settings, store.signed_in, store.kids);
        if to != self.section {
            self.switch(to, cx, fx);
        }
    }

    fn activate_nav(&mut self, item: &NavItem, cx: &Cx<'_, YtHost>, fx: &mut Effects<'_, YtHost>) {
        match item {
            NavItem::Section(s) => {
                self.switch(*s, cx, fx);
                // Reload on explicit OK so the feed can be refreshed.
                fx.push(Fx::App(YtFx::Load(self.key())));
            }
            NavItem::Search => fx.push(Fx::Nav(NavOp::Push(YtArg::Search))),
            NavItem::Group(id, _) => fx.push(Fx::Nav(NavOp::Push(YtArg::SidebarFeed(FeedKey::Group(id.clone()))))),
            NavItem::Pinned(_, id, params) => fx.push(Fx::Nav(NavOp::Push(YtArg::SidebarFeed(FeedKey::browse(id, params.clone()))))),
            NavItem::Queue(_) => fx.push(Fx::Nav(NavOp::Push(YtArg::SidebarFeed(FeedKey::queue())))),
            NavItem::Settings => {
                let locked = !cx.views.store.settings.settings_pin.is_empty();
                fx.push(Fx::Nav(NavOp::Push(if locked {
                    YtArg::Pin(crate::host::PinPurpose::OpenSettings)
                } else {
                    YtArg::Settings(crate::host::SettingsPage::Root)
                })));
            }
            // Without accounts it is the children's switch (signing in stays in Settings).
            NavItem::Account if cx.views.store.child().is_some() => fx.push(Fx::App(YtFx::SwitchChild)),
            NavItem::Account => {
                let store = &cx.views.store;
                fx.push(Fx::Nav(NavOp::Push(match (store.signed_in, store.accounts.len()) {
                    // More than one user: a click picks one; a held OK manages them.
                    (true, n) if n > 1 => YtArg::AccountsSwitch,
                    (true, _) => YtArg::Accounts,
                    // A guest with accounts kept: back to one of them (#79).
                    (false, n) if n > 0 => YtArg::AccountsSwitch,
                    (false, _) => YtArg::SignIn,
                })))
            }
        }
    }

    /// Subscriptions on screen with "Remember position in Subscriptions" on (#38).
    fn remembers_subs(&self, cx: &Cx<'_, YtHost>) -> bool {
        self.shown.is_none() && self.section == Section::Subscriptions && cx.views.store.settings.remember_subs_position && !self.rows_mode(cx)
    }

    /// The host loaded Subscriptions down to the remembered video: select it, unless the viewer
    /// already moved away from the first video meanwhile.
    fn apply_subs_seek(&mut self, cx: &Cx<'_, YtHost>, fx: &mut Effects<'_, YtHost>) {
        let (n, id) = &cx.views.store.subs_seek;
        if *n == self.subs_seek_seen {
            return;
        }
        self.subs_seek_seen = *n;
        if !self.remembers_subs(cx) || self.nav_open.get() {
            return;
        }
        let src = self.src(cx);
        let last = self.content_last.get();
        if last != 0 && src.cards.first().is_some_and(|c| c.elem != last) {
            return;
        }
        if let Some(c) = src.cards.iter().find(|c| c.item.id == *id) {
            self.focus_req.set(Some(c.elem));
            self.content_last.set(c.elem);
            fx.invalidate(plx_machine::present::Provenance::Lifecycle);
        }
    }

    /// Signed out, Channels lists the channels subscribed to on this TV and the local groups'
    /// channels, and Subscriptions shows the former's videos: after a change (a channel subscribed
    /// to or added from a card's menu, a group deleted), those lists load again.
    fn reload_group_channels(&mut self, cx: &Cx<'_, YtHost>, fx: &mut Effects<'_, YtHost>) {
        let rev = cx.views.store.groups_rev;
        if rev == self.groups_rev_seen {
            return;
        }
        self.groups_rev_seen = rev;
        // A group on screen that was deleted: back to the section.
        self.leave_missing_section(cx, fx);
        // One that was renamed: the title follows.
        if let Some((FeedKey::Group(id), title)) = &mut self.shown {
            if let Some((_, t)) = cx.views.store.groups.iter().find(|(g, _)| g == id) {
                title.clone_from(t);
                fx.invalidate(plx_machine::present::Provenance::Lifecycle);
            }
        }
        for key in [FeedKey::Section(Section::Channels), FeedKey::Section(Section::Subscriptions)] {
            if !cx.views.store.signed_in && cx.views.store.feed(&key).is_some() {
                fx.push(Fx::App(YtFx::Load(key)));
            }
        }
    }

    /// OK (or the Play key) on card `e`: a video plays with its row (or the grid) as what follows,
    /// a "Play next" video from the queue; anything else opens.
    fn open_elem(&self, e: u32, cx: &Cx<'_, YtHost>, fx: &mut Effects<'_, YtHost>) {
        let Some(card) = cx.views.store.card(e) else { return };
        if self.rows_mode(cx) {
            if let Some(f) = cx.views.store.feed(&self.key()) {
                let row = f.shelves.iter().find(|r| f.cards[r.range.clone()].iter().any(|c| c.elem == e));
                let list = row.map(|r| &f.cards[r.range.clone()]).unwrap_or(&f.cards[..]);
                common::open_card_in(card, list, fx);
            }
            return;
        }
        match card.video_id().filter(|_| self.key().is_queue()) {
            Some(v) => common::play_from_queue(v, fx),
            None => common::open_card_in(card, self.src(cx).cards, fx),
        }
    }

    fn rows_mode(&self, cx: &Cx<'_, YtHost>) -> bool {
        cx.views.store.feed(&self.key()).is_some_and(|f| f.has_rows())
    }

    fn nav_index_of_section(&self, items: &[NavItem]) -> usize {
        items.iter().position(|i| self.is_shown(i)).unwrap_or(0)
    }

    /// Left past the leftmost tile: into the sidebar when "Left opens the sidebar" is on.
    fn left_edge(&self, key: FocusKey<u32>, items: &[NavItem], cx: &Cx<'_, YtHost>) -> Step<u32> {
        if cx.views.store.settings.left_opens_sidebar {
            self.nav_open.set(true);
            Step::Move(self.nav.key(self.nav_index_of_section(items)))
        } else {
            Step::Move(key)
        }
    }
}

impl Machine<YtHost> for BrowseScreen {
    type Ev = ScreenEvent<YtHost>;
    fn step(&mut self, ev: &Self::Ev, cx: &Cx<'_, YtHost>, fx: &mut Effects<'_, YtHost>) -> Handled {
        if let Some(a) = common::press_commit_as_activate(ev, cx, |e| e >= NAV_BASE) {
            return self.step(&a, cx, fx);
        }
        // The remote's Play key on a video plays it, as OK does.
        if let Some(e) = common::play_key_card(ev, cx) {
            self.open_elem(e, cx, fx);
            return Handled::Yes;
        }
        // The other child's Home from now on: its searches, and its list of the section on screen
        // (the first one's went; Home itself is loading by now).
        let other_child = self.rows.child != cx.views.store.child();
        if other_child && cx.views.store.feed(&self.key()).is_none() {
            fx.push(Fx::App(YtFx::Load(self.key())));
        }
        // What the quick search offers may also be a search made meanwhile.
        if other_child || self.rows.bar.is_none() || matches!(ev, ScreenEvent::Mount | ScreenEvent::Uncover | ScreenEvent::Async(..)) {
            self.refresh_bar(cx);
        }
        let items = nav_items(cx);
        self.apply_subs_seek(cx, fx);
        self.reload_group_channels(cx, fx);
        // "Play next" on screen in place emptied: it left the sidebar, so back to the section.
        if self.key().is_queue() && cx.views.store.play_next.is_empty() {
            self.leave_missing_section(cx, fx);
        }
        if let ScreenEvent::Input(plx_machine::machine::InputEvent {
            kind: plx_machine::machine::InputKind::Key { key: plx_machine::machine::Key::Up | plx_machine::machine::Key::Down, edge, .. }, ..
        }) = ev {
            self.nav_key_ms = match edge {
                plx_machine::machine::Edge::Up => 0,
                _ => cx.views.now_ms.max(1),
            };
        }
        if let ScreenEvent::FocusMoved { to, by, .. } = ev {
            if to.elem >= NAV_BASE {
                self.nav_last.set(to.elem);
            } else if !self.nav_open.get() {
                self.content_last.set(to.elem);
                // The viewer's own move in Subscriptions: remembered for its next load (#38).
                if matches!(by, plx_machine::machine::By::Dir | plx_machine::machine::By::Pointer) && self.remembers_subs(cx) {
                    if let Some(card) = cx.views.store.card(to.elem) {
                        if cx.views.store.subs_position.as_deref() != Some(card.item.id.as_str()) {
                            fx.push(Fx::App(YtFx::SubsPosition(card.item.id.clone())));
                        }
                    }
                }
            }
            if to.elem >= NAV_BASE {
            } else if self.nav_open.get() && *by == plx_machine::machine::By::Pointer {
                // Hovering a card behind the open sidebar: keep the sidebar and its selection.
                self.focus_req.set(Some(self.nav_last.get()));
                return Handled::Yes;
            } else {
                self.nav_open.set(false);
            }
        }
        // Another key after a first BACK on the sidebar: the viewer goes on there, it stays open.
        if let ScreenEvent::Input(plx_machine::machine::InputEvent { kind: plx_machine::machine::InputKind::Key { key, edge: plx_machine::machine::Edge::Down, .. }, .. }) = ev {
            if self.back_at != 0 && *key != plx_machine::machine::Key::Back {
                self.back_at = 0;
                fx.push(Fx::CancelTimer(T_BACK));
            }
        }
        // BACK on the content brings the sidebar; BACK on the sidebar leaves the app.
        if let ScreenEvent::Input(plx_machine::machine::InputEvent {
            kind: plx_machine::machine::InputKind::Key { key: plx_machine::machine::Key::Back, edge, .. }, ..
        }) = ev {
            // Focus parked on the hidden sidebar (a page with no cards) is not on it: BACK opens it.
            let on_nav = self.nav_open.get() && cx.focus.current.is_some_and(|k| k.entry == self.entry && k.elem >= NAV_BASE);
            if on_nav {
                // BACK twice on the sidebar leaves the app; once only warns.
                if *edge == plx_machine::machine::Edge::Down {
                    let now = cx.views.now_ms;
                    if self.back_at != 0 && now.wrapping_sub(self.back_at) < BACK_TWICE_MS {
                        self.exit_armed = true;
                        return Handled::No;
                    }
                    // A single BACK closes the sidebar once the double-press window has passed.
                    self.back_at = now;
                    fx.push(Fx::CancelTimer(T_BACK));
                    fx.push(Fx::Timer { id: T_BACK, after_ms: BACK_TWICE_MS });
                    return Handled::Yes;
                }
                return if self.exit_armed { Handled::No } else { Handled::Yes };
            }
            if !on_nav {
                if *edge == plx_machine::machine::Edge::Down {
                    self.nav_open.set(true);
                    self.focus_req.set(Some(self.nav.elem(self.nav_index_of_section(&items))));
                    fx.invalidate(plx_machine::present::Provenance::Input);
                }
                return Handled::Yes;
            }
        }
        if let ScreenEvent::Input(plx_machine::machine::InputEvent { kind: plx_machine::machine::InputKind::Click { x, .. }, .. }) = ev {
            if self.nav_open.get() && *x > NAV_W {
                // A click beside the open sidebar closes it, back to the card focus left.
                self.nav_open.set(false);
                self.focus_req.set(Some(self.content_last.get()));
                fx.invalidate(plx_machine::present::Provenance::Input);
                return Handled::Yes;
            }
        }
        match ev {
            ScreenEvent::Mount => {
                // Not over a guest (#79): accounts are there to switch to.
                if !cx.views.store.signed_in && cx.views.store.accounts.is_empty() && cx.views.store.settings.ask_sign_in {
                    fx.push(Fx::Nav(NavOp::Push(YtArg::SignInPrompt)));
                } else if super::accounts::ask_who_now(cx) {
                    fx.push(Fx::Nav(NavOp::Push(YtArg::WhoIsWatching)));
                }
                if cx.views.store.feed(&self.key()).is_none() {
                    fx.push(Fx::App(YtFx::Load(self.key())));
                }
            }
            ScreenEvent::Cover => {
                self.covered_gen = cx.views.store.feed(&self.key()).map_or(0, |f| f.gen);
            }
            ScreenEvent::Uncover => {
                self.leave_missing_section(cx, fx);
                if REOPEN_SIDEBAR.swap(false, std::sync::atomic::Ordering::Relaxed) {
                    self.nav_open.set(true);
                    self.focus_req.set(Some(self.nav_last.get()));
                }
                // The rows changed while covered (a playlist on this TV made, renamed or copied
                // from another screen): the scroll kept for the old rows would put the focused
                // row's heading under the title band, so the focused row is revealed again, over the
                // next few frames: the rows' own landing moves the scroll on the first of them.
                let gen = cx.views.store.feed(&self.key()).map_or(0, |f| f.gen);
                if self.rows_mode(cx) && gen != self.covered_gen {
                    self.reveal_ticks = 6;
                }
                // Back from settings with another card size: rebuild the layouts.
                if self.cols != ui::card_cols() {
                    self.cols = ui::card_cols();
                    self.grid = Grid::new(self.entry, spec(self.shorts_page()));
                    self.stack = Stack::new(self.entry).clipped(Rect::new(0.0, 0.0, 1920.0, 1080.0));
                }
                // Back from sign-in or settings: feeds may have been cleared. Signed out, an empty
                // Home loads again too: once something was watched, YouTube recommends from it
                // (the TV's visitor, #69).
                let feed = cx.views.store.feed(&self.key());
                let empty_home = !cx.views.store.signed_in
                    && self.key() == FeedKey::Section(Section::Home)
                    && feed.is_some_and(|f| f.cards.is_empty() && !f.loading);
                if feed.is_none() || empty_home {
                    fx.push(Fx::App(YtFx::Load(self.key())));
                }
                fx.invalidate(plx_machine::present::Provenance::Nav);
            }
            ScreenEvent::Async(_, YtMsg::Loaded(_) | YtMsg::Failed(..) | YtMsg::SignIn) => {
                self.leave_missing_section(cx, fx);
                fx.invalidate(plx_machine::present::Provenance::Lifecycle);
            }
            // Moving through the sidebar with the keys switches to the section the focus rests on
            // (`T_NAV`); the pointer only moves the selection, and a click switches.
            ScreenEvent::FocusMoved { to, by, .. } if to.elem >= NAV_BASE => {
                fx.push(Fx::CancelTimer(T_NAV));
                if *by == plx_machine::machine::By::Dir {
                    fx.push(Fx::Timer { id: T_NAV, after_ms: NAV_SETTLE_MS });
                }
                fx.invalidate(plx_machine::present::Provenance::Input);
            }
            ScreenEvent::Timer(T_NAV) => {
                // The key that moved here is still held: switch once it is let go. A key-up the
                // TV never sent counts as let go once no repeat came for a while.
                if self.nav_key_ms != 0 && cx.views.now_ms.wrapping_sub(self.nav_key_ms) < HELD_KEY_MS {
                    fx.push(Fx::Timer { id: T_NAV, after_ms: NAV_SETTLE_MS });
                    return Handled::Yes;
                }
                // Only a sidebar on screen switches sections.
                let on = cx.focus.current.filter(|k| k.entry == self.entry && k.elem >= NAV_BASE && self.nav_open.get());
                match on.and_then(|k| self.nav.index(k.elem, items.len())).map(|i| items[i].clone()) {
                    Some(NavItem::Section(s)) => self.switch(s, cx, fx),
                    Some(item) => {
                        if let Some(shown) = Self::feed_of(&item) {
                            self.show_feed(shown, cx, fx);
                        }
                    }
                    None => {}
                }
                // On to the rows below: a section of shelves builds its new rows from the event
                // it gets, and without one the switched-to page stayed empty until the next
                // event came along, seconds later when the app was idle.
            }
            ScreenEvent::Timer(T_BACK) => {
                let on_nav = cx.focus.current.is_some_and(|k| k.entry == self.entry && k.elem >= NAV_BASE);
                if on_nav && self.nav_open.get() {
                    self.nav_open.set(false);
                    self.focus_req.set(Some(self.content_last.get()));
                    fx.invalidate(plx_machine::present::Provenance::Input);
                }
                self.back_at = 0;
                return Handled::Yes;
            }
            // Hold OK on a section: its menu (refresh, rename, move, hide), as in SmartTube.
            ScreenEvent::PressHold(_) if cx.focus.current.is_some_and(|k| k.entry == self.entry && k.elem >= NAV_BASE) => {
                let e = cx.focus.current.unwrap().elem;
                match self.nav.index(e, items.len()).map(|i| items[i].clone()) {
                    Some(NavItem::Section(s)) => fx.push(Fx::Nav(NavOp::Present(YtArg::SectionMenu(s.key().to_string())))),
                    Some(NavItem::Group(id, _)) => fx.push(Fx::Nav(NavOp::Present(YtArg::GroupMenu(id)))),
                    // A pinned channel or playlist: unpin it from here (#78).
                    Some(NavItem::Pinned(_, id, _)) => fx.push(Fx::Nav(NavOp::Present(YtArg::PinnedMenu(id)))),
                    // Held OK on the account: the menu that adds and removes users.
                    Some(NavItem::Account) => {
                        let arg = if cx.views.store.signed_in || cx.views.store.guest { YtArg::Accounts } else { YtArg::SignIn };
                        fx.push(Fx::Nav(NavOp::Push(arg)));
                    }
                    _ => return Handled::No,
                }
                return Handled::Yes;
            }
            ScreenEvent::Activate(e) if (BAR_BASE..NAV_BASE).contains(e) => {
                let to = match bar_item((*e - BAR_BASE) as usize) {
                    BarItem::Children => {
                        fx.push(Fx::App(YtFx::SwitchChild));
                        return Handled::Yes;
                    }
                    BarItem::Search => YtArg::Search,
                    // (Opened over this page; what was said comes back as a search.)
                    BarItem::Mic if crate::mic::ask() => return Handled::Yes,
                    BarItem::Mic => YtArg::SearchVoice,
                    BarItem::Offer(i) => {
                        let q = match self.rows.bar.as_ref().and_then(|b| b.get(i)) {
                            Some(Offer::Past(q)) => {
                                if cx.views.store.settings.search_history {
                                    let _ = yt_core::search_history::record(q);
                                }
                                q.clone()
                            }
                            Some(Offer::Favourite(v)) => v.query.clone(),
                            None => return Handled::Yes,
                        };
                        YtArg::Feed(FeedKey::Search { query: q, params: None })
                    }
                };
                fx.push(Fx::Nav(NavOp::Push(to)));
                return Handled::Yes;
            }
            ScreenEvent::Activate(e) if *e >= NAV_BASE => {
                if let Some(i) = self.nav.index(*e, items.len()) {
                    let item = items[i].clone();
                    self.activate_nav(&item, cx, fx);
                }
                return Handled::Yes;
            }
            _ => {}
        }
        if self.rows_mode(cx) {
            // Near the last rows: ask for the next page of shelves.
            if let ScreenEvent::FocusMoved { to, .. } = ev {
                if let Some(f) = cx.views.store.feed(&self.key()) {
                    let idx = f.cards.iter().position(|c| c.elem == to.elem);
                    let row = idx.and_then(|i| f.shelves.iter().position(|r| r.range.contains(&i)));
                    if row.is_some_and(|r| r + 3 >= f.shelves.len()) && f.continuation.is_some() {
                        fx.push(Fx::App(YtFx::More(self.key())));
                    }
                }
            }
            let ev_out = self.stack.on(&self.rows, ev, cx, fx);
            if self.reveal_ticks > 0 && matches!(ev, ScreenEvent::Tick(..)) {
                self.reveal_ticks -= 1;
                self.stack.reveal(&self.rows, cx);
                fx.invalidate(plx_machine::present::Provenance::Lifecycle);
            }
            match ev_out {
                Some(StackEvent::Card(_, CardEvent::Activate(e))) => {
                    self.open_elem(e, cx, fx);
                    return Handled::Yes;
                }
                Some(StackEvent::Card(_, CardEvent::Hold(e))) => {
                    fx.push(Fx::Nav(NavOp::Present(YtArg::Menu(e))));
                    return Handled::Yes;
                }
                Some(StackEvent::Card(k, CardEvent::Want(_))) if k != SPACER => {
                    fx.push(Fx::App(YtFx::MoreShelf { key: self.key(), row: k }));
                    return Handled::Yes;
                }
                _ => {}
            }
            return match ev {
                ScreenEvent::Input(_) => Handled::No,
                _ => Handled::Yes,
            };
        }
        let src = self.src(cx);
        // The grid no longer scrolls home when unfocused (`spec`): a section whose feed was cleared
        // (back from sign-in or settings) starts its reloaded cards from the top instead.
        if src.cards.is_empty() && self.grid.scroll() != 0.0 {
            self.grid.restore_scroll(0.0);
        }
        match self.grid.on(ev, cx, &src, fx) {
            Some(CardEvent::Activate(e)) => {
                self.open_elem(e, cx, fx);
                return Handled::Yes;
            }
            Some(CardEvent::Hold(e)) => {
                fx.push(Fx::Nav(NavOp::Present(YtArg::Menu(e))));
                return Handled::Yes;
            }
            Some(CardEvent::Want(_)) => fx.push(Fx::App(YtFx::More(self.key()))),
            None => {}
        }
        match ev {
            ScreenEvent::Input(_) => Handled::No,
            _ => Handled::Yes,
        }
    }
}

impl Focusable<YtHost> for BrowseScreen {
    fn groups(&self, cx: &Cx<'_, YtHost>, out: &mut Vec<GroupSpec>) {
        // The sidebar is entered sideways only: its tall extent would otherwise win the geometric
        // search for Up/Down from a shelf over the shelf above or below.
        let mut nav = self.nav.spec(nav_items(cx).len());
        nav.reachable = plx_ui::screen::AxisMask::HORIZONTAL;
        nav.edge = [plx_ui::screen::EdgeRule::Stop; 4];
        // Holdable, as cards are: holding OK on a section opens its menu.
        nav.elem = plx_ui::screen::ElemKind::Card;
        out.push(nav);
        if self.rows_mode(cx) {
            self.stack.view(&self.rows).groups(cx, out);
        } else {
            out.push(self.grid.group_spec(G_GRID, self.src(cx).cards.len()));
            if self.rows.bar_len() > 0 {
                out.push(bar_group(self.rows.bar_len(), self.page_top(cx)));
            }
        }
    }
    fn group_of(&self, key: &u32, cx: &Cx<'_, YtHost>) -> Option<GroupId> {
        if *key >= NAV_BASE {
            return Some(G_NAV);
        }
        if self.rows_mode(cx) {
            return self.stack.view(&self.rows).group_of(key, cx);
        }
        Some(if self.rows.bar_index(*key).is_some() { G_BAR } else { G_GRID })
    }
    fn neighbour(&self, key: FocusKey<u32>, dir: Dir, cx: &Cx<'_, YtHost>) -> Step<u32> {
        let items = nav_items(cx);
        // While the sidebar is open, a move starts from its row even if the pointer just touched a
        // card behind it (the correction lands a frame later).
        if self.nav_open.get() && key.elem < NAV_BASE {
            return self.neighbour(FocusKey { entry: self.entry, elem: self.nav_last.get() }, dir, cx);
        }
        if self.rows_mode(cx) && key.elem < NAV_BASE {
            // Left on the leftmost tile opens the sidebar when that option is on; otherwise it
            // stays there and the sidebar opens only with BACK.
            return match self.stack.view(&self.rows).neighbour(key, dir, cx) {
                Step::Edge if dir == Dir::Left => self.left_edge(key, &items, cx),
                s => s,
            };
        }
        if key.elem >= NAV_BASE && !self.nav_open.get() {
            // Focus parked on the hidden sidebar (start-up, before the section's cards are there):
            // Up/Down must not walk it, which switched sections unseen and started on another one.
            return match dir {
                Dir::Left => self.left_edge(key, &items, cx),
                // An empty page still has the quick search.
                Dir::Up if self.rows.bar_len() > 0 => Step::Move(FocusKey { entry: self.entry, elem: BAR_BASE + 1 }),
                _ => Step::Edge,
            };
        }
        if let Some(at) = self.rows.bar_index(key.elem) {
            return match self.rows.bar_step(at, dir) {
                Some(n) => Step::Move(FocusKey { entry: self.entry, elem: BAR_BASE + n as u32 }),
                None if dir == Dir::Left => self.left_edge(key, &items, cx),
                None => Step::Edge,
            };
        }
        if key.elem >= NAV_BASE {
            // Right closes the sidebar, back to the card focus left (as BACK and a click beside it
            // do); the first card when that one is gone (another section was opened meanwhile).
            let src = self.src(cx);
            if dir == Dir::Right && !src.cards.is_empty() {
                let last = self.content_last.get();
                let elem = if src.cards.iter().any(|c| c.elem == last) { last } else { src.cards[0].elem };
                return Step::Move(FocusKey { entry: self.entry, elem });
            }
            return self.nav.neighbour(key, dir, items.len());
        }
        let src = self.src(cx);
        match self.grid.neighbour(&src, key, dir) {
            Step::Edge if dir == Dir::Left => self.left_edge(key, &items, cx),
            // A grid of videos (no sideways scrolling): Right at a row's end goes on to the next row.
            Step::Edge if dir == Dir::Right => super::common::next_row_start(src.cards, key).map_or(Step::Edge, Step::Move),
            s => s,
        }
    }
    fn place(&self, key: &u32, cx: &Cx<'_, YtHost>, at: At) -> Option<Placed> {
        if *key >= NAV_BASE {
            let n = nav_items(cx).len();
            return self.nav.place(*key, n, self.nav.focused(cx, n));
        }
        if self.rows_mode(cx) {
            return self.stack.view(&self.rows).place(key, cx, at);
        }
        if let Some(n) = self.rows.bar_index(*key) {
            let rect = self.rows.rect(n, self.page_top(cx));
            return Some(Placed { rect, rest_rect: rect, clip: Rect::FULL, index: Some(n as u32) });
        }
        self.grid.place(cx, &self.src(cx), key, at)
    }
    fn reconcile(&self, want: FocusKey<u32>, cx: &Cx<'_, YtHost>) -> FocusKey<u32> {
        let items = nav_items(cx);
        // A focus the screen asked for, when it is still there (the card a closed sidebar returns
        // to may belong to a section switched away from meanwhile: then the usual rules apply).
        let want = match self.focus_req.take() {
            Some(e) => FocusKey { entry: self.entry, elem: e },
            None => want,
        };
        // Focus on the sidebar without it being asked for (start-up, before the content loaded):
        // move to the content once it is there. The sidebar opens only on request.
        if want.elem >= NAV_BASE && !self.nav_open.get() {
            if let Some(c) = self.src(cx).cards.first() {
                return FocusKey { entry: self.entry, elem: c.elem };
            }
        }
        if self.rows_mode(cx) && want.elem < NAV_BASE {
            return self.stack.view(&self.rows).reconcile(want, cx);
        }
        let src = self.src(cx);
        let valid = if want.elem >= NAV_BASE { self.nav.index(want.elem, items.len()).is_some() } else { self.rows.bar_index(want.elem).is_some() || src.cards.iter().any(|c| c.elem == want.elem) };
        if valid {
            return want;
        }
        match src.cards.first() {
            Some(c) => FocusKey { entry: self.entry, elem: c.elem },
            None => self.nav.key(self.nav_index_of_section(&items)),
        }
    }
    fn seat(&self, g: GroupId, from: Placed, cx: &Cx<'_, YtHost>) -> FocusKey<u32> {
        if self.rows_mode(cx) && g != G_NAV {
            return self.stack.view(&self.rows).seat(g, from, cx);
        }
        if g == G_BAR {
            return FocusKey { entry: self.entry, elem: self.rows.bar_seat(from) };
        }
        let src = self.src(cx);
        if g == G_GRID {
            if let Some(k) = self.grid.seat(&src, from) {
                return k;
            }
        }
        match src.cards.first() {
            Some(c) if g == G_GRID => FocusKey { entry: self.entry, elem: c.elem },
            _ => self.nav.key(self.nav_index_of_section(&nav_items(cx))),
        }
    }
}

impl Screen<YtHost> for BrowseScreen {
    fn name(&self) -> &'static str {
        "browse"
    }
    fn state(&self) -> &dyn LogicalState {
        &self.state
    }
    fn crumb(&self, _cx: &Cx<'_, YtHost>) -> Option<Cow<'_, str>> {
        None
    }
    fn prepare(&mut self, _b: &mut Budget, _cx: &Cx<'_, YtHost>) {}
    fn draw(&mut self, f: &mut DrawFrame<'_, '_, YtHost>) {
        let p = f.painter;
        let cx = f.cx;
        // Content
        let feed = cx.views.store.feed(&self.key());
        let src = self.src(cx);
        let on_nav = cx.focus.current.is_some_and(|k| k.entry == self.entry && k.elem >= NAV_BASE);
        ui::PAGE_SCROLLS.store(self.rows_mode(cx) && !(self.nav_open.get() && on_nav), std::sync::atomic::Ordering::Relaxed);
        // While the sidebar is open the cards behind it take no pointer: hovering one would move
        // focus there and straight back to the sidebar, the card popping in and out.
        let stops_before = f.stops().len();
        if self.rows_mode(cx) {
            let mut view = self.stack.view(&self.rows);
            ui::reset_focused_caption();
            Part::draw(&mut view, f, Rect::new(0.0, 0.0, 1920.0, 1080.0));
            ui::draw_focused_caption(p, f.measure, 20.0);
            ui::draw_row_arrows(p, LEFT, 1920.0 - LEFT + 40.0);
            if !self.nav_open.get() {
                view.record_stops(f);
            }
        } else if src.cards.is_empty() {
            let empty = if self.key() == FeedKey::Section(Section::Channels) && !cx.views.store.signed_in {
                ("No channels yet", "Hold OK on a channel and choose Add to a new group to list it here.")
            } else {
                common::empty_text(&self.key())
            };
            common::empty_state(p, f.measure, feed, empty, Rect::new(LEFT, 150.0, 1920.0 - 2.0 * LEFT, 800.0), cx.views.now_ms);
        } else {
            ui::reset_focused_caption();
            self.grid.draw(f, p, &src);
            ui::draw_focused_caption(p, f.measure, 20.0);
            if !self.nav_open.get() {
                self.grid.record_stops(f, p, &src);
            }
        }
        if !self.rows_mode(cx) {
            for n in self.rows.bar_places() {
                ui::stop(f, FocusKey { entry: self.entry, elem: BAR_BASE + n as u32 }, self.rows.rect(n, self.page_top(cx)), Rect::FULL);
            }
        }
        if self.nav_open.get() {
            f.drop_stops_since(stops_before);
        }
        // Sidebar
        // Page title over a header band, after the content: scrolled rows go under it.
        ui::header_band(p, Rect::new(0.0, 0.0, 1920.0, 118.0));
        let title = match &self.shown {
            // A channel's or playlist's own name, as on its page.
            Some((_, title)) => title.clone(),
            None => {
                let name = self.section.name(&cx.views.store.settings);
                crate::i18n::tr(&name).to_string()
            }
        };
        let title_x = match crate::child::now() {
            Some(c) => {
                let on = cx.focus.current.is_some_and(|k| k.entry == self.entry && self.rows.bar_index(k.elem) == Some(0));
                crate::child::switch(p, c, KIDS, on);
                KIDS_TITLE_X
            }
            None => LEFT,
        };
        match &self.rows.bar {
            Some(offers) => {
                // A long name (a pinned channel's) ends before the quick search.
                ui::text_cut(p, f.measure, &title, title_x, 30.0, BAR_X - title_x - 24.0, 44, ui::WHITE, ui::ALIGN_LEFT, true);
                self.draw_bar(f, offers);
            }
            None => {
                ui::text_raw(p, &title, title_x, 30.0, 44, ui::WHITE, ui::ALIGN_LEFT, true);
            }
        }
        if cx.views.store.settings.clock_on_pages {
            common::clock_block(p, cx, 1824.0, 22.0);
        }
        // The sidebar: hidden; slides in over the content while it has focus (Left from the first
        // tile) or the pointer rests on the screen's left edge, and out again after.
        let open = self.nav_open.get() && cx.focus.current.is_some_and(|k| k.entry == self.entry && k.elem >= NAV_BASE);
        let now = cx.views.now_ms;
        let dt = now.wrapping_sub(self.nav_ms).min(100) as f32;
        self.nav_ms = now;
        let target = if open { 1.0 } else { 0.0 };
        self.nav_t += (target - self.nav_t) * (1.0 - (-dt / 60.0).exp());
        if (target - self.nav_t).abs() < 0.004 {
            self.nav_t = target;
        } else {
            ui::animating();
        }
        let t = self.nav_t;
        ui::set_sidebar_shown(t > 0.0);
        if t > 0.0 {
            ui::fill(p, Rect::new(0.0, 0.0, 1920.0, 1080.0), 0.0, [0.0, 0.0, 0.0, 0.45 * t]);
        }
        let p = p.translate(-NAV_W * (1.0 - t), 0.0);
        let bg = ui::bg_rgb();
        let bg = if bg == (0.0, 0.0, 0.0) { (0.07, 0.07, 0.08) } else { bg };
        ui::fill(p, Rect::new(0.0, 0.0, NAV_W, 1080.0), 0.0, [bg.0 * 0.65, bg.1 * 0.65, bg.2 * 0.65, 1.0]);
        common::logo(p, 48.0, 52.0);
        let items = nav_items(cx);
        // Whose Home the first row switches to.
        let other = cx.views.store.child().map(|c| c.other());
        let rows: Vec<Row> = items
            .iter()
            .map(|i| {
                use ui::icon::Kind as K;
                match i {
                    NavItem::Section(s) => Row::new(s.name(&cx.views.store.settings)).active(self.is_shown(i)).icon(section_icon(*s)),
                    NavItem::Search => Row::new("Search").icon(K::Search),
                    NavItem::Pinned(t, ..) => Row::new(t.clone()).active(self.is_shown(i)).icon(K::Pin).raw(),
                    NavItem::Group(_, t) => Row::new(t.clone()).active(self.is_shown(i)).icon(K::Folder).raw(),
                    NavItem::Queue(n) => Row::new(format!("{} ({n})", crate::i18n::tr("Play next"))).active(self.is_shown(i)).icon(K::ListPlus).raw(),
                    NavItem::Settings => Row::new("Settings").icon(K::Gear),
                    NavItem::Account => match (&cx.views.store.account, cx.views.store.signed_in) {
                        (Some(a), true) if !a.trim().is_empty() => Row::new(a.clone()).raw(),
                        (_, true) => Row::new("Account"),
                        _ if cx.views.store.guest => Row::new("Guest"),
                        _ => Row::new(other.map_or("Account", |c| c.name())),
                    }
                    .icon(K::User)
                    .child(other)
                    // The account's picture in the icon's place.
                    .picture(cx.views.store.account_avatar.clone().filter(|_| cx.views.store.signed_in)),
                }
            })
            .collect();
        self.nav.draw(p, f.measure, &rows, self.nav.focused(cx, items.len()));
        if t > 0.9 {
            self.nav.stops(f, items.len());
        }

        common::toast(f.painter, cx);
    }
    fn redraw_focused(&self, f: &mut DrawFrame<'_, '_, YtHost>, focus: Option<FocusKey<u32>>) {
        if self.rows_mode(f.cx) {
            self.stack.view(&self.rows).redraw_focused(f, focus);
            return;
        }
        let p = f.painter;
        let src = self.src(f.cx);
        self.grid.redraw_focused(f, p, &src, focus);
    }
    fn render(&self) -> RenderStrategy {
        RenderStrategy::Page
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The quick search stands beside the title and above the first row, inside the screen.
    #[test]
    fn the_quick_search_fits_above_the_rows() {
        let rows = Rows { key: FeedKey::Section(Section::Home), bar: Some(["a", "b", "c"].map(|q| Offer::Past(q.into())).into()), child: None };
        let n = StackPage::<YtHost>::plain_len(&rows, SPACER);
        assert_eq!(n, 2 + BAR_PAST_MAX);
        assert_eq!((bar_item(1), bar_item(2), bar_item(3)), (BarItem::Search, BarItem::Mic, BarItem::Offer(0)));
        for i in 1..=n {
            let r = rows.rect(i, 0.0);
            assert!(r.x >= BAR_X && r.x + r.w <= 1920.0 - LEFT && r.y + r.h <= ROWS_TOP, "{i}");
            assert!(i == 1 || r.x >= rows.rect(i - 1, 0.0).x + rows.rect(i - 1, 0.0).w + BAR_GAP - 0.1, "{i}");
        }
        let step = |at, dir| StackPage::<YtHost>::plain_step(&rows, SPACER, at, dir);
        assert_eq!((step(0, Dir::Right), step(4, Dir::Right), step(1, Dir::Left)), (Some(1), Some(4), Some(0)));
        assert_eq!((step(0, Dir::Left), step(0, Dir::Down)), (None, None), "the sidebar, the first row");
        // The same elements over a grid, which has no spacer section of its own.
        assert_eq!((rows.bar_index(BAR_BASE + 1), rows.bar_index(BAR_BASE + 5)), (Some(1), Some(5)));
        assert_eq!(rows.bar_index(BAR_BASE), None, "no children's switch");
        assert_eq!((rows.bar_index(BAR_BASE + 6), rows.bar_index(NAV_BASE), rows.bar_index(7)), (None, None, None));
        // Not over the shelves, nor where there is no search.
        assert_eq!(StackPage::<YtHost>::plain_len(&rows, 0), 0);
        assert_eq!(StackPage::<YtHost>::plain_len(&Rows { key: FeedKey::Section(Section::Music), bar: None, child: Some(crate::child::Child::Older) }, SPACER), 0);
    }

    /// The children's switch: left of the title, first in the quick search, and reached with Up
    /// only from the card under it.
    #[test]
    fn the_childrens_switch_is_first_in_the_quick_search() {
        let rows = Rows { key: FeedKey::Section(Section::Home), bar: Some(vec![Offer::Favourite(Favourite::new("a", ""))]), child: Some(crate::child::Child::Little) };
        assert_eq!(StackPage::<YtHost>::plain_len(&rows, SPACER), 4);
        assert_eq!(bar_item(0), BarItem::Children);
        let r = rows.rect(0, 0.0);
        let last = rows.rect(2 + BAR_ROUND_MAX, 0.0);
        assert!(rows.rect(3, 0.0).x > rows.rect(2, 0.0).x + BAR_MIC_W && last.x + last.w <= 1920.0 - LEFT);
        assert!(r.x + r.w < KIDS_TITLE_X && KIDS_TITLE_X < BAR_X && r.y >= 0.0 && r.y + r.h <= ROWS_TOP);
        let elem = |n| StackPage::<YtHost>::plain_elem(&rows, SPACER, n);
        assert_eq!((elem(0), elem(3), elem(4)), (Some(BAR_BASE), Some(BAR_BASE + 3), None));
        let step = |at, dir| StackPage::<YtHost>::plain_step(&rows, SPACER, at, dir);
        assert_eq!((step(1, Dir::Left), step(0, Dir::Left), step(0, Dir::Right), step(3, Dir::Right)), (Some(0), None, Some(1), Some(3)));
        let from = |x: f32| {
            let r = Rect::new(x, 170.0, 321.0, 180.0);
            Placed { rect: r, rest_rect: r, clip: Rect::FULL, index: None }
        };
        assert_eq!((rows.bar_seat(from(96.0)), rows.bar_seat(from(457.0))), (BAR_BASE, BAR_BASE + 1));
        let alone = Rows { child: None, ..rows };
        assert_eq!(alone.bar_seat(from(96.0)), BAR_BASE + 1);
    }

    /// Opening the sidebar moves focus off the grid: the grid must keep its scroll then, so a list
    /// scrolled down (Notifications, Channels...) stays where it is under the sidebar.
    #[test]
    fn the_grid_keeps_its_scroll_while_the_sidebar_has_focus() {
        assert!(!super::spec(false).home_when_unfocused);
        assert!(!super::spec(true).home_when_unfocused);
    }
}