//! Accounts: switch between signed-in accounts, add one, or remove one.

use crate::host::{UserAction, YtArg, YtFx, YtHost, YtMsg};
use crate::ui::{self, Row, VList};
use plx_machine::machine::{Canon, Cx, Effects, EntryId, FocusKey, Fx, GroupId, Handled, LogicalState, Machine, NavOp, ScreenEvent};
use plx_ui::frame::Budget;
use plx_ui::screen::{At, Dir, DrawFrame, Focusable, GroupSpec, Placed, RenderStrategy, Screen, Step};
use plx_ui::Rect;
use std::borrow::Cow;

const G: GroupId = GroupId(1);
const BASE: u32 = 0x6000_0000;

#[derive(Clone)]
enum RowAct {
    Switch(String),
    /// Watch as a guest (#79): no account, all of them kept.
    Guest,
    Add,
    Remove(String, String),
}

fn rows_of(cx: &Cx<'_, YtHost>, manage: bool) -> Vec<(Row, RowAct)> {
    let mut v: Vec<(Row, RowAct)> = cx
        .views
        .store
        .accounts
        .iter()
        .map(|a| {
            let state = crate::i18n::tr(if a.current { "current" } else { "switch" });
            // A YouTube Kids profile says so after its name.
            let name = if a.kids { format!("{}  \u{00B7}  {}", a.name, crate::i18n::tr("Kids")) } else { a.name.clone() };
            let row = Row::new(name).value(state).active(a.current).raw().icon(crate::ui::icon::Kind::User).picture(a.avatar.clone());
            (row, RowAct::Switch(a.id.clone()))
        })
        .collect();
    // With accounts to come back to, a guest's row after them.
    if !v.is_empty() {
        let guest = cx.views.store.guest;
        let row = Row::new("Guest").value(crate::i18n::tr(if guest { "current" } else { "switch" })).active(guest).icon(crate::ui::icon::Kind::User);
        v.push((row, RowAct::Guest));
    }
    if manage {
        v.push((Row::new("+  Add an account"), RowAct::Add));
        for a in &cx.views.store.accounts {
            v.push((Row::new(crate::i18n::tr("Remove {}").replace("{}", &a.name)).raw(), RowAct::Remove(a.id.clone(), a.name.clone())));
        }
    } else if v.is_empty() {
        // The quick picker with nobody signed in: the way to one is still there.
        v.push((Row::new("+  Add an account"), RowAct::Add));
    }
    v
}

struct State;
impl LogicalState for State {
    fn write(&self, c: &mut Canon) {
        c.u32(9);
    }
    fn probe(&self, out: &mut String) {
        out.push_str("accounts");
    }
}

/// The second OK on "Remove" counts this long after the first.
const CONFIRM_MS: u32 = 5000;

pub struct AccountsScreen {
    list: VList,
    /// "Remove" pressed once: the account, and when (app time, ms).
    confirm_remove: Option<(String, u32)>,
    /// The full page (switch, add, remove) or the quick picker a click on the sidebar's account
    /// row opens (the accounts only; switching at once).
    manage: bool,
}

impl AccountsScreen {
    pub fn new(entry: EntryId) -> Self {
        Self::with(entry, true)
    }

    /// The quick picker of a click on the sidebar's account row.
    pub fn switcher(entry: EntryId) -> Self {
        Self::with(entry, false)
    }

    fn with(entry: EntryId, manage: bool) -> Self {
        AccountsScreen {
            list: VList { entry, group: G, base: BASE, rect: Rect::new(360.0, 200.0, 1200.0, 800.0), row_h: 60.0, text_size: 28, top: Default::default() },
            confirm_remove: None,
            manage,
        }
    }
}

impl Machine<YtHost> for AccountsScreen {
    type Ev = ScreenEvent<YtHost>;
    fn step(&mut self, ev: &Self::Ev, cx: &Cx<'_, YtHost>, fx: &mut Effects<'_, YtHost>) -> Handled {
        if let Some(a) = super::common::press_commit_as_activate(ev, cx, |_| true) {
            return self.step(&a, cx, fx);
        }
        let rows = rows_of(cx, self.manage);
        match ev {
            ScreenEvent::Activate(e) => {
                if let Some(i) = self.list.index(*e, rows.len()) {
                    match rows[i].1.clone() {
                        RowAct::Switch(id) => {
                            // The quick picker (a pushed page) goes away at once: the page under
                            // it comes back with the other account's feeds.
                            if !self.manage {
                                fx.push(Fx::Nav(NavOp::Pop));
                            }
                            match yt_core::accounts::list().ok().and_then(|l| l.into_iter().find(|a| a.id == id)).and_then(|a| a.password) {
                                Some(hash) if !hash.is_empty() => {
                                    fx.push(Fx::Nav(NavOp::Push(YtArg::Pin(crate::host::PinPurpose::SwitchAccount(id, hash)))))
                                }
                                _ => fx.push(Fx::App(YtFx::Act(UserAction::SwitchAccount(id)))),
                            }
                        }
                        RowAct::Guest => {
                            if !self.manage {
                                fx.push(Fx::Nav(NavOp::Pop));
                            }
                            if !cx.views.store.guest {
                                fx.push(Fx::App(YtFx::Act(UserAction::UseAsGuest)));
                            }
                        }
                        RowAct::Add => {
                            if !self.manage {
                                fx.push(Fx::Nav(NavOp::Pop));
                            }
                            fx.push(Fx::Nav(NavOp::Push(YtArg::SignIn)));
                        }
                        RowAct::Remove(id, name) => {
                            // Press twice to confirm.
                            if self.confirm_remove.take().is_some_and(|(a, at)| a == id && cx.views.now_ms.wrapping_sub(at) < CONFIRM_MS) {
                                fx.push(Fx::App(YtFx::Act(UserAction::RemoveAccount(id))));
                            } else {
                                self.confirm_remove = Some((id, cx.views.now_ms));
                                fx.push(Fx::App(YtFx::Toast(crate::i18n::tr("Press OK again to remove {}").replace("{}", &name))));
                            }
                        }
                    }
                }
                Handled::Yes
            }
            // Gone to another row: the removal is asked for anew.
            ScreenEvent::FocusMoved { .. } => {
                self.confirm_remove = None;
                Handled::Yes
            }
            ScreenEvent::Async(_, YtMsg::Acted) | ScreenEvent::Uncover => {
                fx.invalidate(plx_machine::present::Provenance::Lifecycle);
                Handled::Yes
            }
            ScreenEvent::Input(_) => Handled::No,
            _ => Handled::Yes,
        }
    }
}

impl Focusable<YtHost> for AccountsScreen {
    fn groups(&self, cx: &Cx<'_, YtHost>, out: &mut Vec<GroupSpec>) {
        out.push(self.list.spec(rows_of(cx, self.manage).len()));
    }
    fn group_of(&self, _key: &u32, _cx: &Cx<'_, YtHost>) -> Option<GroupId> {
        Some(G)
    }
    fn neighbour(&self, key: FocusKey<u32>, dir: Dir, cx: &Cx<'_, YtHost>) -> Step<u32> {
        self.list.neighbour(key, dir, rows_of(cx, self.manage).len())
    }
    fn place(&self, key: &u32, cx: &Cx<'_, YtHost>, _at: At) -> Option<Placed> {
        let n = rows_of(cx, self.manage).len();
        self.list.place(*key, n, self.list.focused(cx, n))
    }
    fn reconcile(&self, want: FocusKey<u32>, cx: &Cx<'_, YtHost>) -> FocusKey<u32> {
        if self.list.index(want.elem, rows_of(cx, self.manage).len()).is_some() { want } else { self.list.key(0) }
    }
    fn seat(&self, _g: GroupId, _from: Placed, _cx: &Cx<'_, YtHost>) -> FocusKey<u32> {
        self.list.key(0)
    }
}

impl Screen<YtHost> for AccountsScreen {
    fn name(&self) -> &'static str {
        "accounts"
    }
    fn state(&self) -> &dyn LogicalState {
        &State
    }
    fn crumb(&self, _cx: &Cx<'_, YtHost>) -> Option<Cow<'_, str>> {
        None
    }
    fn prepare(&mut self, _b: &mut Budget, _cx: &Cx<'_, YtHost>) {}
    fn draw(&mut self, f: &mut DrawFrame<'_, '_, YtHost>) {
        let p = f.painter;
        let cx = f.cx;
        let title = if self.manage { "Accounts" } else { "Switch account" };
        ui::text(p, title, 360.0, 80.0, 48, ui::WHITE, ui::ALIGN_LEFT, true);
        let rows: Vec<Row> = rows_of(cx, self.manage).into_iter().map(|r| r.0).collect();
        self.list.draw(p, f.measure, &rows, self.list.focused(cx, rows.len()));
        self.list.stops(f, rows.len());
        super::common::toast(p, cx);
    }
    fn render(&self) -> RenderStrategy {
        RenderStrategy::Page
    }
}

// ---------- "Who's watching?" at start ----------

/// Asked once a run: the picker shows when the app starts, not each time Home comes back (again
/// only after an hour or more in the background).
static WHO_ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The app was started for a video or a search (a phone's cast, a voice search): no picker.
pub fn skip_who() {
    WHO_ASKED.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Back in front after [`WHO_AWAY`] or more in the background: ask again, once.
pub fn ask_who_again() {
    WHO_ASKED.store(false, std::sync::atomic::Ordering::Relaxed);
}

/// How long the app has to be in the background before "Who's watching?" is asked again.
pub const WHO_AWAY: std::time::Duration = std::time::Duration::from_secs(60 * 60);

/// True the first time it is asked in a run (or after [`ask_who_again`]), when the picker should
/// show: on, signed in, and more than one account to pick from.
pub fn ask_who_now(cx: &Cx<'_, YtHost>) -> bool {
    ask_who(&cx.views.store)
}

pub fn ask_who(st: &crate::store::Store) -> bool {
    // Somebody to pick besides the one in use (a guest's accounts, or a second account).
    st.settings.ask_who_at_start
        && st.accounts.len() >= if st.signed_in { 2 } else { 1 }
        && !WHO_ASKED.swap(true, std::sync::atomic::Ordering::Relaxed)
}

const WHO_G: GroupId = GroupId(2);
const WHO_BASE: u32 = 0x6100_0000;

/// "Who's watching?": the accounts as big round pictures side by side, as YouTube's TV app asks
/// at start, and "Guest" after them. OK picks one (its password first, if it has one); BACK keeps
/// the current one.
pub struct WhoScreen {
    entry: EntryId,
}

impl WhoScreen {
    pub fn new(entry: EntryId) -> Self {
        WhoScreen { entry }
    }
    fn key(&self, i: usize) -> FocusKey<u32> {
        FocusKey { entry: self.entry, elem: WHO_BASE + i as u32 }
    }
    fn index(&self, e: u32, len: usize) -> Option<usize> {
        e.checked_sub(WHO_BASE).map(|i| i as usize).filter(|&i| i < len)
    }
    /// The tiles' pitch and the first one's left edge: centred, narrower when there are many.
    fn layout(len: usize) -> (f32, f32) {
        let pitch = (1728.0 / len.max(1) as f32).min(300.0);
        (pitch, 960.0 - pitch * len as f32 / 2.0)
    }
    /// The tile of account `i`: its picture and its name below.
    fn tile(i: usize, len: usize) -> Rect {
        let (pitch, x0) = Self::layout(len);
        Rect::new(x0 + pitch * i as f32 + 10.0, 380.0, pitch - 20.0, 330.0)
    }
}

impl Machine<YtHost> for WhoScreen {
    type Ev = ScreenEvent<YtHost>;
    fn step(&mut self, ev: &Self::Ev, cx: &Cx<'_, YtHost>, fx: &mut Effects<'_, YtHost>) -> Handled {
        if let Some(a) = super::common::press_commit_as_activate(ev, cx, |_| true) {
            return self.step(&a, cx, fx);
        }
        let accounts = &cx.views.store.accounts;
        match ev {
            ScreenEvent::Activate(e) if self.index(*e, accounts.len() + 1) == Some(accounts.len()) => {
                fx.push(Fx::Nav(NavOp::Pop));
                if !cx.views.store.guest {
                    fx.push(Fx::App(YtFx::Act(UserAction::UseAsGuest)));
                }
                Handled::Yes
            }
            ScreenEvent::Activate(e) => {
                if let Some(a) = self.index(*e, accounts.len()).map(|i| &accounts[i]) {
                    fx.push(Fx::Nav(NavOp::Pop));
                    if !a.current {
                        match yt_core::accounts::list().ok().and_then(|l| l.into_iter().find(|x| x.id == a.id)).and_then(|x| x.password) {
                            Some(hash) if !hash.is_empty() => {
                                fx.push(Fx::Nav(NavOp::Push(YtArg::Pin(crate::host::PinPurpose::SwitchAccount(a.id.clone(), hash)))))
                            }
                            _ => fx.push(Fx::App(YtFx::Act(UserAction::SwitchAccount(a.id.clone())))),
                        }
                    }
                }
                Handled::Yes
            }
            ScreenEvent::Async(_, YtMsg::Acted) | ScreenEvent::Uncover => {
                fx.invalidate(plx_machine::present::Provenance::Lifecycle);
                Handled::Yes
            }
            ScreenEvent::Input(_) => Handled::No,
            _ => Handled::Yes,
        }
    }
}

impl Focusable<YtHost> for WhoScreen {
    fn groups(&self, cx: &Cx<'_, YtHost>, out: &mut Vec<GroupSpec>) {
        use plx_ui::screen::{AxisMask, EdgeRule, ElemKind, GroupKind, Seat};
        out.push(GroupSpec {
            id: WHO_G,
            kind: GroupKind::Row { wrap: false },
            seat: Seat::Remembered,
            reachable: AxisMask::BOTH,
            edge: [EdgeRule::Geometric; 4],
            extent: Rect::new(96.0, 380.0, 1728.0, 330.0),
            len: tiles(cx),
            elem: ElemKind::Control,
        });
    }
    fn group_of(&self, _key: &u32, _cx: &Cx<'_, YtHost>) -> Option<GroupId> {
        Some(WHO_G)
    }
    fn neighbour(&self, key: FocusKey<u32>, dir: Dir, cx: &Cx<'_, YtHost>) -> Step<u32> {
        let len = tiles(cx);
        let Some(i) = self.index(key.elem, len) else { return Step::Edge };
        match dir {
            Dir::Left if i > 0 => Step::Move(self.key(i - 1)),
            Dir::Right if i + 1 < len => Step::Move(self.key(i + 1)),
            _ => Step::Edge,
        }
    }
    fn place(&self, key: &u32, cx: &Cx<'_, YtHost>, _at: At) -> Option<Placed> {
        let len = tiles(cx);
        let i = self.index(*key, len)?;
        let r = Self::tile(i, len);
        Some(Placed { rect: r, rest_rect: r, clip: Rect::new(0.0, 0.0, 1920.0, 1080.0), index: Some(i as u32) })
    }
    fn reconcile(&self, want: FocusKey<u32>, cx: &Cx<'_, YtHost>) -> FocusKey<u32> {
        if self.index(want.elem, tiles(cx)).is_some() {
            want
        } else {
            self.key(in_use(cx))
        }
    }
    fn seat(&self, _g: GroupId, _from: Placed, cx: &Cx<'_, YtHost>) -> FocusKey<u32> {
        self.key(in_use(cx))
    }
}

/// The tiles of "Who's watching?": the accounts, then "Guest".
fn tiles(cx: &Cx<'_, YtHost>) -> usize {
    cx.views.store.accounts.len() + 1
}

/// The tile of whoever watches now: the current account, or "Guest".
fn in_use(cx: &Cx<'_, YtHost>) -> usize {
    let accounts = &cx.views.store.accounts;
    accounts.iter().position(|a| a.current).unwrap_or(if cx.views.store.guest { accounts.len() } else { 0 })
}

impl Screen<YtHost> for WhoScreen {
    fn name(&self) -> &'static str {
        "who"
    }
    fn state(&self) -> &dyn LogicalState {
        &State
    }
    fn crumb(&self, _cx: &Cx<'_, YtHost>) -> Option<Cow<'_, str>> {
        None
    }
    fn prepare(&mut self, _b: &mut Budget, _cx: &Cx<'_, YtHost>) {}
    fn draw(&mut self, f: &mut DrawFrame<'_, '_, YtHost>) {
        let p = f.painter;
        let cx = f.cx;
        let m = f.measure;
        ui::text(p, "Who's watching?", 960.0, 200.0, 56, ui::WHITE, ui::ALIGN_CENTER, true);
        let accounts = &cx.views.store.accounts;
        let len = tiles(cx);
        let focus = cx.focus.current.filter(|k| k.entry == self.entry).and_then(|k| self.index(k.elem, len));
        {
            // "Guest" after the accounts: a person on a grey disc.
            let i = accounts.len();
            let r = Self::tile(i, len);
            let hot = focus == Some(i);
            let d = (r.w - 40.0).min(180.0);
            let c = Rect::new(r.x + (r.w - d) / 2.0, r.y + 20.0, d, d);
            if hot {
                ui::fill(p, Rect::new(c.x - 10.0, c.y - 10.0, d + 20.0, d + 20.0), d / 2.0 + 10.0, ui::WHITE);
                let (r0, g0, b0) = ui::bg_rgb();
                ui::fill(p, Rect::new(c.x - 4.0, c.y - 4.0, d + 8.0, d + 8.0), d / 2.0 + 4.0, [r0, g0, b0, 1.0]);
            }
            ui::fill(p, c, d / 2.0, if hot { [0.45, 0.45, 0.45, 1.0] } else { [0.3, 0.3, 0.3, 1.0] });
            let s = d * 0.5;
            ui::icon::draw(p, ui::icon::Kind::User, Rect::new(c.x + (d - s) / 2.0, c.y + (d - s) / 2.0, s, s), ui::WHITE, false);
            ui::text(p, "Guest", r.x + r.w / 2.0, c.y + d + 28.0, 30, if hot { ui::WHITE } else { ui::DIM }, ui::ALIGN_CENTER, hot);
            ui::stop(f, self.key(i), r, Rect::new(0.0, 0.0, 1920.0, 1080.0));
        }
        for (i, a) in accounts.iter().enumerate() {
            let r = Self::tile(i, len);
            let hot = focus == Some(i);
            let d = (r.w - 40.0).min(180.0);
            let c = Rect::new(r.x + (r.w - d) / 2.0, r.y + 20.0, d, d);
            if hot {
                // A white ring round the focused one.
                ui::fill(p, Rect::new(c.x - 10.0, c.y - 10.0, d + 20.0, d + 20.0), d / 2.0 + 10.0, ui::WHITE);
                let (r0, g0, b0) = ui::bg_rgb();
                ui::fill(p, Rect::new(c.x - 4.0, c.y - 4.0, d + 8.0, d + 8.0), d / 2.0 + 4.0, [r0, g0, b0, 1.0]);
            }
            let tex = a.avatar.as_deref().map_or(0, |url| plx_ui::tex::resolve_wh_on(0, url, 0, 0, false).0);
            if tex != 0 {
                p.tex_uv(tex, [0.0, 0.0, 1.0, 1.0], c, d / 2.0, ui::dimmed(if hot { ui::WHITE } else { [0.75, 0.75, 0.75, 1.0] }));
            } else {
                // No picture (yet): the name's first letter on a coloured disc, as YouTube does.
                ui::fill(p, c, d / 2.0, ui::accent());
                let initial: String = a.name.chars().next().map(|ch| ch.to_uppercase().collect()).unwrap_or_default();
                ui::text_raw(p, &initial, c.x + d / 2.0, c.y + d / 2.0 - 40.0, 64, ui::WHITE, ui::ALIGN_CENTER, true);
            }
            let ink = if hot { ui::WHITE } else { ui::DIM };
            let ny = c.y + d + 28.0;
            let tw = ui::text_width(m, &a.name, 30, hot);
            if tw <= r.w {
                ui::text_raw(p, &a.name, r.x + r.w / 2.0, ny, 30, ink, ui::ALIGN_CENTER, hot);
            } else if hot {
                ui::glide(p, m, &a.name, r.x, ny, r.w, 30, ink, true, ui::GLIDE_LIST_LABEL);
            } else {
                ui::text_cut(p, m, &a.name, r.x, ny, r.w, 30, ink, ui::ALIGN_LEFT, false);
            }
            if a.kids {
                ui::text(p, "Kids", r.x + r.w / 2.0, ny + 44.0, 24, ui::DIM, ui::ALIGN_CENTER, false);
            }
            ui::stop(f, self.key(i), r, Rect::new(0.0, 0.0, 1920.0, 1080.0));
        }
        ui::text(p, "BACK keeps the current account", 960.0, 900.0, 26, ui::FAINT, ui::ALIGN_CENTER, false);
        super::common::toast(p, cx);
    }
    fn render(&self) -> RenderStrategy {
        RenderStrategy::Page
    }
}
