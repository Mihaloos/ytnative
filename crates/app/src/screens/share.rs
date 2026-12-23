//! "Share" (SmartTube's QR link): a video's, channel's or playlist's YouTube address as a QR code,
//! so a phone opens it in YouTube. "Report as AI channel" is the same screen with AiSList's form on
//! GitHub, once the video's channel was looked up. BACK closes it.

use crate::host::{YtFx, YtHost};
use crate::settings::ReportedChannel;
use crate::ui;
use plx_machine::machine::{Canon, Cx, Edge, Effects, Fx, EntryId, FocusKey, GroupId, Handled, InputEvent, InputKind, Key, LogicalState, Machine, ScreenEvent};
use plx_ui::frame::Budget;
use plx_ui::qr::QrCode;
use plx_ui::screen::{At, Dir, DrawFrame, Focusable, GroupSpec, Placed, RenderStrategy, Screen, Step};
use plx_ui::Rect;
use std::borrow::Cow;
use std::sync::{Arc, Mutex};

const QR_FRAME: Rect = Rect::new(735.0, 250.0, 450.0, 450.0);

/// The YouTube address of a card's video, channel or playlist.
pub fn link_of(item: &yt_core::model::Item, video_id: Option<&str>) -> Option<String> {
    use yt_core::model::Endpoint;
    if let Some(v) = video_id {
        return Some(format!("https://youtu.be/{v}"));
    }
    match &item.endpoint {
        Some(Endpoint::Browse { browse_id, .. }) if browse_id.starts_with("UC") => Some(format!("https://www.youtube.com/channel/{browse_id}")),
        Some(Endpoint::Browse { browse_id, .. }) if browse_id.starts_with("VL") && !yt_core::local_playlists::is_local_id(browse_id) => {
            Some(format!("https://www.youtube.com/playlist?list={}", &browse_id[2..]))
        }
        _ => None,
    }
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

/// The form's address, or what to tell instead.
type Found = Arc<Mutex<Option<Result<(String, ReportedChannel), &'static str>>>>;

pub struct ShareScreen {
    entry: EntryId,
    url: String,
    title: String,
    qr: Option<QrCode>,
    state: State,
    /// "Report as AI channel": the look-up's answer, taken when the screen draws next.
    report: Option<Found>,
    problem: Option<&'static str>,
    /// The channel reported: hidden on this TV, which OK takes back.
    channel: Option<ReportedChannel>,
}

fn qr_of(url: &str) -> Option<QrCode> {
    QrCode::new(url).ok().map(|mut q| {
        q.prepare(QR_FRAME);
        q
    })
}

impl ShareScreen {
    pub fn new(entry: EntryId, url: String, title: String) -> Self {
        ShareScreen { entry, state: State(url.clone()), qr: qr_of(&url), url, title, report: None, problem: None, channel: None }
    }

    pub fn report_ai(entry: EntryId, video_id: String, title: String, channel: Option<String>) -> Self {
        let found: Found = Arc::default();
        let (out, id) = (found.clone(), video_id.clone());
        let look_up = move || crate::ai_channels::report(&id, channel.as_deref());
        if plx_base::task::spawn("report ai", move || {
            let r = look_up();
            *out.lock().unwrap() = Some(r);
            plx_machine::present::wake_from_worker();
        })
        .is_none()
        {
            *found.lock().unwrap() = Some(Err("The video's channel could not be found."));
        }
        ShareScreen { entry, state: State(format!("ai {video_id}")), qr: None, url: String::new(), title, report: Some(found), problem: None, channel: None }
    }

    fn draw_address(&self, p: plx_ui::Painter) {
        ui::text_raw(p, &self.url, 960.0, QR_FRAME.y + QR_FRAME.h + 60.0, 30, ui::WHITE, ui::ALIGN_CENTER, true);
        ui::text(p, "Scan the code with your phone to open it in YouTube.", 960.0, QR_FRAME.y + QR_FRAME.h + 115.0, 26, ui::DIM, ui::ALIGN_CENTER, false);
    }

    fn draw_report(&self, p: plx_ui::Painter, m: &dyn plx_machine::machine::Measure, s: &crate::settings::Settings) {
        let y = QR_FRAME.y + QR_FRAME.h;
        if self.qr.is_none() {
            ui::text(p, self.problem.unwrap_or("Loading\u{2026}"), 960.0, 480.0, 34, ui::WHITE, ui::ALIGN_CENTER, false);
            return;
        }
        let lines = ["Scan the code with your phone: AiSList's form opens with the channel and this video filled in.", "Say what looks AI-made and send it. A GitHub account is needed."];
        for (i, l) in lines.into_iter().enumerate() {
            ui::text_cut(p, m, crate::i18n::tr(l), 960.0, y + 60.0 + 48.0 * i as f32, 1760.0, 30, ui::WHITE, ui::ALIGN_CENTER, false);
        }
        ui::text_raw(p, "github.com/Override92/AiSList", 960.0, y + 170.0, 26, ui::DIM, ui::ALIGN_CENTER, false);
        if let Some(c) = self.channel.as_ref().filter(|_| s.hide_ai_channels) {
            let hidden = s.ai_reported.contains(c);
            let l = if hidden { "{} is hidden on this TV until AiSList has it. OK shows it again." } else { "{} is not hidden on this TV. OK hides it." };
            ui::text_cut(p, m, &crate::i18n::tr(l).replace("{}", &c.name), 960.0, y + 232.0, 1760.0, 28, ui::accent(), ui::ALIGN_CENTER, true);
        }
    }
}

impl Machine<YtHost> for ShareScreen {
    type Ev = ScreenEvent<YtHost>;
    fn step(&mut self, ev: &Self::Ev, cx: &Cx<'_, YtHost>, fx: &mut Effects<'_, YtHost>) -> Handled {
        match ev {
            ScreenEvent::Input(InputEvent { kind: InputKind::Key { key: Key::Ok, edge: Edge::Down, .. }, .. }) if cx.views.store.settings.hide_ai_channels && self.channel.is_some() => {
                if let Some(c) = self.channel.clone() {
                    fx.push(Fx::App(YtFx::EditSettings(Box::new(move |s| match s.ai_reported.iter().position(|x| *x == c) {
                        Some(i) => drop(s.ai_reported.remove(i)),
                        None => s.ai_reported.push(c),
                    }))));
                }
                fx.invalidate(plx_machine::present::Provenance::Input);
                Handled::Yes
            }
            ScreenEvent::Input(_) => Handled::No,
            _ => Handled::Yes,
        }
    }
}

impl Focusable<YtHost> for ShareScreen {
    fn groups(&self, _cx: &Cx<'_, YtHost>, _out: &mut Vec<GroupSpec>) {}
    fn group_of(&self, _key: &u32, _cx: &Cx<'_, YtHost>) -> Option<GroupId> {
        None
    }
    fn neighbour(&self, _key: FocusKey<u32>, _dir: Dir, _cx: &Cx<'_, YtHost>) -> Step<u32> {
        Step::Edge
    }
    fn place(&self, _key: &u32, _cx: &Cx<'_, YtHost>, _at: At) -> Option<Placed> {
        None
    }
    fn reconcile(&self, want: FocusKey<u32>, _cx: &Cx<'_, YtHost>) -> FocusKey<u32> {
        want
    }
    fn seat(&self, _g: GroupId, _from: Placed, _cx: &Cx<'_, YtHost>) -> FocusKey<u32> {
        FocusKey { entry: self.entry, elem: 0 }
    }
}

impl Screen<YtHost> for ShareScreen {
    fn name(&self) -> &'static str {
        "share"
    }
    fn state(&self) -> &dyn LogicalState {
        &self.state
    }
    fn crumb(&self, _cx: &Cx<'_, YtHost>) -> Option<Cow<'_, str>> {
        None
    }
    fn prepare(&mut self, _b: &mut Budget, _cx: &Cx<'_, YtHost>) {
        match self.report.as_ref().and_then(|r| r.lock().unwrap().take()) {
            Some(Ok((url, channel))) => {
                self.channel = Some(channel);
                self.qr = qr_of(&url);
                self.url = url;
            }
            Some(Err(why)) => self.problem = Some(why),
            None => {}
        }
    }
    fn draw(&mut self, f: &mut DrawFrame<'_, '_, YtHost>) {
        let p = f.painter;
        let m = f.measure;
        ui::fill(p, Rect::new(0.0, 0.0, 1920.0, 1080.0), 0.0, [0.0, 0.0, 0.0, 0.92]);
        ui::text(p, if self.report.is_some() { "Report as AI channel" } else { "Share" }, 960.0, 70.0, 48, ui::WHITE, ui::ALIGN_CENTER, true);
        ui::text_cut(p, m, &self.title, 960.0, 150.0, 1500.0, 30, ui::DIM, ui::ALIGN_CENTER, false);
        if let Some(qr) = &self.qr {
            ui::fill(p, Rect::new(QR_FRAME.x - 24.0, QR_FRAME.y - 24.0, QR_FRAME.w + 48.0, QR_FRAME.h + 48.0), 20.0, ui::WHITE);
            qr.draw(p, QR_FRAME);
        }
        if self.report.is_some() {
            self.draw_report(p, m, &f.cx.views.store.settings);
        } else {
            self.draw_address(p);
        }
        ui::text(p, "BACK closes this screen.", 960.0, 1010.0, 24, ui::FAINT, ui::ALIGN_CENTER, false);
    }
    fn render(&self) -> RenderStrategy {
        RenderStrategy::Page
    }
}

#[cfg(test)]
mod tests {
    use yt_core::model::{Endpoint, Item};

    #[test]
    fn links() {
        let it = |id: &str| Item { endpoint: Some(Endpoint::Browse { browse_id: id.into(), params: None }), ..Default::default() };
        assert_eq!(super::link_of(&Item::default(), Some("abc")).as_deref(), Some("https://youtu.be/abc"));
        assert_eq!(super::link_of(&it("UCx"), None).as_deref(), Some("https://www.youtube.com/channel/UCx"));
        assert_eq!(super::link_of(&it("VLPLx"), None).as_deref(), Some("https://www.youtube.com/playlist?list=PLx"));
        assert_eq!(super::link_of(&it("FEwhat_to_watch"), None), None);
    }
}
