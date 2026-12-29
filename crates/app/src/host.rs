//! The app's `machine::Host`: screen arguments, effects, messages and views, plus the `Rig` the
//! dispatcher drives (mounting screens, running effects on workers, per-frame preparation).

use crate::player::{Phase, Player, Status};
use crate::screens;
use crate::settings::Settings;
use crate::store::{FeedKey, Section, Store};
use plx_machine::machine::{
    Addr, Canon, Chrome, Cx, Effects, EntryId, Handled, Host, InputOwner, InstanceId, LogicalState, MachineId, RequestId,
    ScreenId, TimerId,
};
use plx_machine::present::Present;
use plx_ui::dispatch::{CxParts, Rig, Split};
use plx_ui::frame::Budget;
use plx_ui::screen::{Mounter, ReturnState, Screen, ScreenArg};
use std::sync::{Arc, Mutex};

pub struct YtHost;

/// Settings pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsPage {
    Root,
    Playback,
    Subtitles,
    SponsorBlock,
    Content,
    Interface,
    Remote,
    About,
    /// The blocked channels (OK unblocks one).
    Blocked,
    /// SponsorBlock's seek-bar markers, per category.
    Markers,
    /// The card menu's items: shown or hidden, and their order.
    CardMenu,
}

/// What a navigation entry shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum YtArg {
    Browse,
    Feed(FeedKey),
    /// A pinned channel / playlist or a channel group opened from the sidebar: Left from its
    /// leftmost card goes back to the sidebar, as it does from a section.
    SidebarFeed(FeedKey),
    Search,
    /// Search opened to be spoken to: it says to press the microphone.
    SearchVoice,
    Player { video_id: String, playlist: Option<String> },
    Settings(SettingsPage),
    SignIn,
    /// The sign-in screen opened at start while signed out: it also offers to stop asking.
    SignInPrompt,
    /// Context menu for a card (by elem).
    Menu(u32),
    /// The same menu for one of the playing video's suggestions (by video id).
    SuggestionMenu(String),
    /// A sidebar section's menu (hold OK on it): refresh, rename, move, hide (by section key).
    SectionMenu(String),
    /// A local channel group's menu in the sidebar (hold OK on it): rename, delete (group id).
    GroupMenu(String),
    /// A pinned channel's or playlist's menu in the sidebar (hold OK on it): unpin (browse id, #78).
    PinnedMenu(String),
    /// "Share": a YouTube address as a QR code (url, title).
    Share(String, String),
    /// "Report as AI channel": AiSList's form for the video's channel as a QR code (video id,
    /// title, the channel id when known).
    ReportAi(String, String, Option<String>),
    /// Player options panel.
    PlayerMenu,
    /// The list of playback speeds (the player's speed button, as in SmartTube).
    SpeedMenu,
    /// The player's subtitles button: off, or one of the video's subtitle languages.
    SubtitleMenu,
    /// The player's quality button: the qualities the video has.
    QualityMenu,
    /// The subscribe button of a subscribed channel: its notification bell (all, personalized,
    /// none) and Unsubscribe, as YouTube's button offers them.
    BellMenu,
    Accounts,
    /// Pick another user (a click on the sidebar's account row): only the accounts, switching
    /// at once. Adding and removing them is the Accounts page (a held OK on that row).
    AccountsSwitch,
    /// "Who's watching?" at start: the accounts as big pictures, as YouTube's TV app asks.
    WhoIsWatching,
    /// OK on a comment with times in it: jump to one of them, or open its replies
    /// (replies continuation, author). Last, the comments' video.
    CommentTimes(Vec<u64>, Option<(String, String)>, String),
    Comments(String),
    /// Replies to one comment: (replies continuation, parent author, the comments' video).
    Replies(String, String, String),
    /// Video info: description + chapters.
    Info,
    /// The same page for a video that isn't playing (a card's menu, #39), by video id: its page
    /// is loaded, and a chapter starts the video there.
    VideoInfo(String),
    /// Chapter selector over the player.
    Chapters,
    /// "Save to playlist" picker for a video.
    PlaylistPicker(yt_core::local_playlists::Video),
    /// A name typed with the on-screen keyboard (a playlist on this TV).
    NameEntry(NamePurpose),
    Pin(PinPurpose),
    SearchFilters(String),
    /// The automatic check found a newer version.
    UpdatePrompt,
    /// The release notes after an update (`whats_new.rs`).
    WhatsNew,
    /// The logs on screen and as a download for a phone.
    ProblemReport,
    /// The live chat of the live stream playing, beside it.
    LiveChat,
}

impl ScreenArg for YtArg {
    fn chrome(&self) -> Chrome {
        Chrome::None
    }
    fn id(&self) -> ScreenId {
        ScreenId(match self {
            YtArg::Browse => 1,
            YtArg::Feed(_) => 2,
            YtArg::SidebarFeed(_) => 35,
            YtArg::Search => 3,
            YtArg::SearchVoice => 49,
            YtArg::Player { .. } => 4,
            YtArg::Settings(_) => 5,
            YtArg::SignIn => 6,
            YtArg::SignInPrompt => 40,
            YtArg::Menu(_) => 7,
            YtArg::PlayerMenu => 8,
            YtArg::Accounts => 9,
            YtArg::AccountsSwitch => 42,
            YtArg::WhoIsWatching => 43,
            YtArg::CommentTimes(..) => 44,
            YtArg::Comments(_) => 10,
            YtArg::SearchFilters(_) => 11,
            YtArg::Replies(..) => 12,
            YtArg::Info => 13,
            YtArg::VideoInfo(_) => 39,
            YtArg::PlaylistPicker(..) => 14,
            YtArg::Pin(_) => 15,
            YtArg::Chapters => 16,
            YtArg::SpeedMenu => 17,
            YtArg::SubtitleMenu => 38,
            YtArg::QualityMenu => 47,
            YtArg::BellMenu => 34,
            YtArg::NameEntry(_) => 18,
            YtArg::SuggestionMenu(_) => 19,
            YtArg::SectionMenu(_) => 36,
            YtArg::GroupMenu(_) => 41,
            YtArg::PinnedMenu(_) => 46,
            YtArg::Share(..) => 37,
            YtArg::ReportAi(..) => 48,
            YtArg::UpdatePrompt => 20,
            YtArg::WhatsNew => 45,
            YtArg::ProblemReport => 33,
            YtArg::LiveChat => 21,
        })
    }
    fn title(&self) -> Option<&str> {
        None
    }
    fn same_instance(&self, other: &Self) -> bool {
        self == other
    }
}

impl LogicalState for YtArg {
    fn write(&self, c: &mut Canon) {
        c.u32(self.id().0);
        c.str(&format!("{self:?}"));
    }
    fn probe(&self, out: &mut String) {
        out.push_str(&format!("{self:?}"));
    }
}

/// What a PIN entry is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PinPurpose {
    /// Choose a new settings PIN (entered twice).
    Set,
    /// Settings are locked (PIN set): unlock to open them.
    OpenSettings,
    /// Switch to an account protected by a password: (account id, stored hash).
    SwitchAccount(String, String),
}

/// What a name typed on the keyboard is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NamePurpose {
    /// A new playlist on this TV holding these videos (none, the video of "Save to playlist",
    /// or the "Play next" queue).
    NewLocal(Vec<yt_core::local_playlists::Video>),
    /// Rename a playlist on this TV: (list id, current title).
    RenameLocal(String, String),
    /// Words to look for among the settings (the search typed before, to change it).
    SettingsSearch(String),
    /// A new name for a sidebar section: (section key, current name).
    RenameSection(String, String),
    /// A new name for a local channel group: (group id, current name).
    RenameGroup(String, String),
    /// The proxy for the app's own traffic (the current one, to change it); empty = none.
    Proxy(String),
}

/// Changes to the playlists on this TV (made at once on the main thread, saved in the
/// background).
#[derive(Clone, Debug)]
pub enum LocalOp {
    Create { title: String, videos: Vec<yt_core::local_playlists::Video> },
    /// Add a video to a list (true) or take it out.
    Toggle { list_id: String, video: yt_core::local_playlists::Video, add: bool },
    Remove { list_id: String, video_id: String },
    Move { list_id: String, video_id: String, to: yt_core::local_playlists::Move },
    Rename { list_id: String, title: String },
    Delete(String),
}

/// Sign-in progress, shown by the sign-in screen.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum SignIn {
    #[default]
    Idle,
    Starting,
    Code { user_code: String, url: String },
    Done(String),
    Failed(String),
}

/// Things the user does to their account / content.
#[derive(Clone, Debug)]
pub enum UserAction {
    Rate(String, yt_core::actions::Rating),
    Subscribe { channel_id: String, subscribe: bool },
    /// "Notify me of new videos from this channel" on or off: the channel joins or leaves the
    /// local bell list (the Notifications section), and its bell on YouTube is set to match.
    /// `options`: the bell choices the watch page gave, used when the channel page has none.
    Bell { channel_id: String, name: String, on: bool, options: Vec<yt_core::actions::NotificationOption> },
    /// One of the bell's choices (`SUBSCRIPTION_NOTIFICATION_STATE_*`, as `options` name them)
    /// for a subscribed channel; "all" also keeps it on the Notifications list here.
    BellChoice { channel_id: String, name: String, state: String, label: String, options: Vec<yt_core::actions::NotificationOption> },
    WatchLater(String),
    /// Add (true) or remove a video from a playlist.
    Playlist { playlist_id: String, video_id: String, add: bool },
    NewPlaylist { title: String, video_id: String },
    /// Add a channel to a local group (None = a new group named after the channel).
    AddToGroup { group_id: Option<String>, channel_id: String, title: String, icon: Option<String> },
    RemoveGroup(String),
    /// A local channel group's new name: (group id, name).
    RenameGroup(String, String),
    /// Import channel groups from NewPipe / Grayjay / PocketTube files on USB storage.
    ImportGroups,
    Backup,
    Restore,
    ClearSearchHistory,
    /// One of a card's own YouTube menu items (Not interested, Remove from history, ...).
    Menu(yt_core::actions::MenuAction),
    SwitchAccount(String),
    /// Watch as a guest: no account, every account kept (#79).
    UseAsGuest,
    RemoveAccount(String),
    /// Make a playlist on this TV from a YouTube playlist (browse id "VL..."), all its videos.
    CopyToTv { browse_id: String, title: String },
    /// Make a private YouTube playlist from a playlist on this TV.
    CopyToYouTube { title: String, video_ids: Vec<String> },
}

pub enum YtFx {
    Act(UserAction),
    /// The other child's Home (on a TV without accounts).
    SwitchChild,
    /// This video plays next: its streams are made ready.
    Prepare(String),
    LoadChannelInfo(String),
    LoadPlaylists(String),
    /// The list a video is being started from becomes the play queue (`play_queue`).
    SetQueue(crate::play_queue::PlayQueue),
    /// Shuffle the playing playlist (the playing video stays; every other plays once), or back to
    /// its own order from the playing video.
    ShuffleQueue(bool),
    /// "More from" on a card whose YouTube menu loads later (Home): the menu is fetched for its
    /// "Go to channel", whose page then opens; without one, a search for `channel` (#46).
    MoreFrom { panel_id: String, params: String, channel: String },
    /// Empty "Play next".
    PlayNextClear,
    /// Move a video within "Play next".
    PlayNextMove { video_id: String, to: yt_core::local_playlists::Move },
    /// A YouTube playlist page's Shuffle: draw its first video from the whole playlist, not only
    /// the videos loaded so far; the app then opens the player on it (`AppRig::shuffle_start`).
    ShufflePlaylist { playlist_id: String, title: String, rand: u64 },
    /// The playlist page that asked for a Shuffle was left: its answer opens nothing.
    ShuffleCancel,
    /// The play queue's order as `next_up` worked it out (a shuffle started or went round again).
    SetQueueOrder(Vec<usize>),
    /// A "Play next" video takes over from this playlist video: the playlist goes on from it.
    QueueResume(String),
    Local(LocalOp),
    EditFilters(Box<dyn FnOnce(&mut yt_core::search_filters::Filters) + Send>),
    /// `key` names the list in the store: a video id (top-level comments) or a replies token.
    LoadComments { key: String, continuation: Option<String>, append: bool },
    /// The watch page of a video that isn't playing, for its info page (`Store::video_info`).
    LoadVideoInfo(String),
    /// The next Play of `video_id` starts at `ms` (a chapter picked on its info page).
    StartAt { video_id: String, ms: u64 },
    Load(FeedKey),
    /// A feed's page opens / is gone (search results only: `Store::search_opened`).
    FeedOpened(FeedKey),
    FeedClosed(FeedKey),
    More(FeedKey),
    /// More videos of one row of a feed (rows continue to the right).
    MoreShelf { key: FeedKey, row: usize },
    Play { video_id: String, playlist: Option<String> },
    /// The next Play of `video_id` from the start and / or without watch history (card menu).
    PlayOptions { video_id: String, from_start: bool, no_history: bool },
    /// Play `video_id` again from the start (Repeat one).
    Replay { video_id: String, playlist: Option<String> },
    Stop,
    /// The player page leaves with BACK: its video goes on in the mini player's window, or stops
    /// where that cannot be (the setting, webOS 4, nothing on screen yet).
    Minimize,
    /// The sleep timer: this many minutes from now (0: off). See `store::SleepTimer`.
    SetSleep(u32),
    TogglePause,
    /// OK in the player: skip an offered SponsorBlock segment, else toggle pause.
    OkInPlayer,
    SeekBy(i64),
    SeekTo(u64),
    /// A jump the viewer picked (a time in a comment or the description, a chapter): a
    /// SponsorBlock segment it lands in plays instead of being skipped at once.
    JumpTo(u64),
    SetSpeed(f32),
    /// OK's "Toggle speed": 1.0 <-> the last other speed chosen.
    ToggleSpeed,
    SetAudioTrack(String),
    /// The playing video again from here at this quality (its height; 0: the setting's maximum).
    SetQuality(u32),
    SetZoom(crate::player::Zoom),
    /// Shrink the video into the space beside a comments or chat panel, or back to full screen.
    VideoBeside(bool),
    Suggest(String),
    EditSettings(Box<dyn FnOnce(&mut Settings) + Send>),
    /// The video now selected in Subscriptions, remembered for its next load (#38).
    SubsPosition(String),
    /// Mark (`true`) or unmark videos as watched on this TV.
    MarkWatched(Vec<String>, bool),
    /// Take a video out of "Continue watching" (until it is played again).
    HideContinue(String),
    SignInStart,
    SignInCancel,
    SignOut,
    Toast(String),
    /// Add the video to "Play next" (or take it out).
    PlayNext { video: yt_core::local_playlists::Video, add: bool },
    /// Audio only on or off (the player's options): the playing video again from here.
    SetAudioOnly(bool),
    /// The live chat panel opened on (video id, the chat's first continuation if known), or
    /// closed (None).
    LiveChat(Option<(String, Option<String>)>),
}

/// How many pages that failed for the network are kept to load again.
const NET_RETRY_PAGES: usize = 6;
/// Home kept longer than this loads again when the app is back in front (SmartTube: 3 hours).
const HOME_STALE_MS: u32 = 3 * 60 * 60 * 1000;
/// The video last selected in Subscriptions (#38), in the data folder.
const SUBS_POSITION_FILE: &str = "subscriptions_position.txt";
/// Pages of Subscriptions loaded at most to reach the remembered video (about 20 videos each).
const SUBS_RESTORE_PAGES: u32 = 15;

pub enum YtMsg {
    Loaded(FeedKey),
    Failed(FeedKey, String),
    Suggestions,
    SignIn,
    Acted,
    Comments,
    VideoInfo,
    LiveChat,
    /// A playlist page's Shuffle: the first video, drawn from the whole playlist (None: it could
    /// not be had, the shuffle starts from the videos on the page). Delivered to the app itself
    /// (`Rig::deliver`), not to a screen.
    ShuffleStart(String, Option<yt_core::playlist::RandomStart>),
    /// "More from": the channel's name and its page (None: not found, the name is searched for).
    /// Delivered to the app itself.
    MoreFrom(String, Option<String>),
}

/// Snapshot of playback state for the screens, refreshed once per frame.
pub type PlayerView = Status;

#[derive(Clone, Copy)]
pub struct Views<'a> {
    pub store: &'a Store,
    pub player: &'a PlayerView,
    pub signin: &'a SignIn,
    pub now_ms: u32,
}

#[derive(Default)]
pub struct Init;
impl LogicalState for Init {
    fn write(&self, _: &mut Canon) {}
    fn probe(&self, _: &mut String) {}
}

impl Host for YtHost {
    type Arg = YtArg;
    type Fx = YtFx;
    type Msg = YtMsg;
    type Elem = u32;
    type Views<'a> = Views<'a>;
    type Init = Init;
    type Memory = ();
}

struct Mount;

impl Mounter<YtHost> for Mount {
    fn mount(
        &mut self,
        _id: InstanceId,
        arg: &YtArg,
        _ret: &ReturnState<u32, ()>,
        cx: &Cx<'_, YtHost>,
        _fx: &mut Effects<'_, YtHost>,
    ) -> Box<dyn Screen<YtHost>> {
        let entry = match cx.owner {
            InputOwner::Entry(e) => e,
            _ => EntryId(0),
        };
        match arg {
            YtArg::Browse => Box::new(screens::browse::BrowseScreen::new(entry, cx)),
            YtArg::Feed(k) => Box::new(screens::feed::FeedScreen::new(entry, k.clone())),
            YtArg::SidebarFeed(k) => Box::new(screens::feed::FeedScreen::new(entry, k.clone()).from_sidebar()),
            YtArg::Search => Box::new(screens::search::SearchScreen::new(entry)),
            YtArg::SearchVoice => Box::new(screens::search::SearchScreen::voice(entry)),
            YtArg::Player { video_id, playlist } => {
                Box::new(screens::player::PlayerScreen::new(entry, video_id.clone(), playlist.clone()))
            }
            YtArg::Settings(page) => Box::new(screens::settings::SettingsScreen::new(entry, *page)),
            YtArg::SignIn => Box::new(screens::signin::SignInScreen::new(entry)),
            YtArg::SignInPrompt => Box::new(screens::signin::SignInScreen::at_start(entry)),
            YtArg::Menu(elem) => Box::new(screens::menu::MenuScreen::card(entry, *elem, cx)),
            YtArg::SuggestionMenu(video_id) => Box::new(screens::menu::MenuScreen::suggestion(entry, video_id, cx)),
            YtArg::SectionMenu(key) => Box::new(screens::menu::MenuScreen::section(entry, key, cx)),
            YtArg::GroupMenu(id) => Box::new(screens::menu::MenuScreen::group(entry, id, cx)),
            YtArg::PinnedMenu(id) => Box::new(screens::menu::MenuScreen::pinned(entry, id, cx)),
            YtArg::PlayerMenu => Box::new(screens::menu::MenuScreen::player(entry, cx)),
            YtArg::SpeedMenu => Box::new(screens::menu::MenuScreen::speeds(entry, cx)),
            YtArg::SubtitleMenu => Box::new(screens::menu::MenuScreen::subtitles(entry, cx)),
            YtArg::QualityMenu => Box::new(screens::menu::MenuScreen::qualities(entry, cx)),
            YtArg::BellMenu => Box::new(screens::menu::MenuScreen::bell(entry, cx)),
            YtArg::UpdatePrompt => Box::new(screens::menu::MenuScreen::update(entry)),
            YtArg::WhatsNew => Box::new(screens::whats_new::WhatsNewScreen::new(entry)),
            YtArg::Accounts => Box::new(screens::accounts::AccountsScreen::new(entry)),
            YtArg::AccountsSwitch => Box::new(screens::accounts::AccountsScreen::switcher(entry)),
            YtArg::WhoIsWatching => Box::new(screens::accounts::WhoScreen::new(entry)),
            YtArg::CommentTimes(times, replies, video) => Box::new(screens::menu::MenuScreen::comment_times(entry, times, replies.clone(), video)),
            YtArg::Comments(v) => Box::new(screens::comments::CommentsScreen::new(entry, v.clone(), None, v.clone())),
            YtArg::Replies(token, author, video) => Box::new(screens::comments::CommentsScreen::new(entry, token.clone(), Some(author.clone()), video.clone())),
            YtArg::Info => Box::new(screens::info::InfoScreen::new(entry, None)),
            YtArg::VideoInfo(v) => Box::new(screens::info::InfoScreen::new(entry, Some(v.clone()))),
            YtArg::Chapters => Box::new(screens::chapters::ChaptersScreen::new(entry)),
            YtArg::Pin(p) => Box::new(screens::pin::PinScreen::new(entry, p.clone())),
            YtArg::PlaylistPicker(v) => Box::new(screens::menu::MenuScreen::playlists(entry, v.clone(), cx)),
            YtArg::NameEntry(p) => Box::new(screens::search::SearchScreen::name(entry, p.clone())),
            YtArg::SearchFilters(q) => Box::new(screens::menu::MenuScreen::filters(entry, q.clone())),
            YtArg::ProblemReport => Box::new(screens::report::ReportScreen::new(entry)),
            YtArg::Share(url, title) => Box::new(screens::share::ShareScreen::new(entry, url.clone(), title.clone())),
            YtArg::ReportAi(v, title, channel) => Box::new(screens::share::ShareScreen::report_ai(entry, v.clone(), title.clone(), channel.clone())),
            YtArg::LiveChat => Box::new(screens::live_chat::LiveChatScreen::new(entry)),
        }
    }
}

type Done = (Addr, Work);
/// A request for a worker thread (`AppRig::spawn`).
type Job = Box<dyn FnOnce(&Mutex<Option<yt_core::session::Session>>) -> Work + Send>;

/// Results workers post back to the main thread.
enum Work {
    /// `restored`: the action wrote the app's files from a backup (or tried to).
    /// `undo`: a refused action's mark on screen to take back, with `account_epoch` when asked.
    Toast { msg: String, accounts_changed: bool, restored: bool, undo: Option<(u64, Undo)> },
    /// These three lead with `AppRig::account_epoch` when asked: another account's are dropped.
    ChannelInfo(u64, String, Option<bool>),
    Playlists(u64, String, Vec<yt_core::actions::PlaylistOption>),
    /// DeArrow replacements: (video id, title, thumbnail url).
    Branding(Vec<(String, Option<String>, Option<String>)>),
    /// Some of this page's videos turned out to be a listed AI channel's (`AppRig::ai_shown`).
    AiChecked(FeedKey),
    Comments { video_id: String, page: Result<yt_core::comments::CommentsPage, String>, append: bool },
    VideoInfo(u64, String, Result<yt_core::watch::WatchInfo, String>),
    /// `epoch`: `AppRig::feeds_epoch` when asked; a page of an older epoch (asked before the feeds
    /// were cleared: another account or region) is dropped.
    Page { epoch: u64, key: FeedKey, page: yt_core::model::Page, append: bool, failed: Option<String> },
    Shelf { epoch: u64, key: FeedKey, row: usize, token: String, result: Result<(Vec<yt_core::model::Item>, Option<String>), String> },
    /// Home as it was last loaded, shown until this run's comes (of `feeds_epoch`).
    KeptHome { epoch: u64, page: yt_core::model::Page },
    /// The account's YouTube history, read for Home's "Continue watching" (of `feeds_epoch`).
    ContinueHistory { epoch: u64, result: Result<Vec<yt_core::model::Item>, String> },
    /// Leads with `AppRig::suggest_seq` when asked: an older query's are dropped.
    Suggestions(u64, Vec<String>),
    /// A sign-in worker's progress: (its run number, state). Only the latest run's count.
    SignIn(u32, SignIn),
    /// A YouTube playlist's videos, read for "Copy to this TV": (title, videos or the error).
    CopiedToTv(String, Result<Vec<yt_core::local_playlists::Video>, String>),
    /// A window of the play queue's YouTube playlist (`asked`: the token it was asked with, None
    /// for its first), or the error, for the queue `gen` (`AppRig::queue_gen`) it was asked for.
    Queue { gen: u64, playlist_id: String, asked: Option<String>, result: Result<QueueWindow, String> },
    /// "More from": its request's number, the channel's name and its page from the card's menu
    /// (None: none).
    MoreFrom(u32, String, Option<String>),
    /// A playlist page's Shuffle: its first video from the whole playlist, or the error.
    ShuffleStart { playlist_id: String, result: Result<yt_core::playlist::RandomStart, String> },
    /// A block of the play queue's playlist loaded by position (a long playlist shuffled by
    /// blocks), for the queue `gen` it was asked for.
    QueueBlock { gen: u64, playlist_id: String, block: usize, result: Result<Vec<yt_core::model::Item>, String> },
    /// The sign-ins' identities (brand accounts, kids profiles) were looked up (true: the
    /// account list changed).
    IdentitiesSynced(bool),
    /// A live chat request's answer, for the polling generation that asked.
    /// `Ok(None)`: the video has no live chat.
    LiveChat { gen: u64, page: Result<Option<yt_core::live_chat::LiveChatPage>, String> },
}

/// A window of a YouTube playlist for the play queue: its title (the first window only), videos,
/// the token of the next window, and whether the list is endless (the first window only).
struct QueueWindow {
    title: String,
    items: Vec<yt_core::model::Item>,
    next: Option<String>,
    infinite: Option<bool>,
}

/// Card title / thumbnail lookups (`AppRig::dearrow`) running at once, and how many of one
/// worker's cards change together.
const BRANDING_WORKERS: usize = 4;
const BRANDING_GROUP: usize = 3;

/// No rectangle the picture is ever placed at: as `video_applied`, the next frame places it anew.
const REPLACE: [i32; 4] = [i32::MIN; 4];
/// How long after a return to the front the mini player's picture is placed a second time.
const REPLACE_AFTER_MS: u32 = 700;
/// How often a restarted video that should come back paused is asked again while it plays.
const RESTART_PAUSE_AGAIN_MS: u32 = 300;
/// How long after a network failure the Library's YouTube part is asked for again.
const LIBRARY_RETRY_MS: u32 = 30_000;

pub struct AppRig {
    /// Video window: where it is going, where it is (animated), what was last applied.
    video_target: [f32; 4],
    video_now: [f32; 4],
    video_applied: [i32; 4],
    /// The mini player: a video playing in a small window over the lists, owned by no page.
    pub mini: crate::mini::Mini,
    /// The player page is being closed by something that ends the video (a phone's stop, or
    /// its disconnecting): the page's leaving stops it, also when a BACK pressed a moment
    /// earlier had asked for the mini player.
    pub leave_stops: bool,
    video_ms: u32,
    /// `settings.subtitles` as last seen, to load captions when they are switched on mid-video.
    subtitles_were: bool,
    /// The subtitle language as last seen (a change reloads the captions).
    subtitle_language_was: String,
    /// "Subtitles per channel": the video whose channel's subtitles were applied, the state seen
    /// since (a change is the user's, remembered for the channel), and the global state to put
    /// back for channels without one.
    subs_applied_for: String,
    /// The video whose channel speed was looked up ("remember speed per channel").
    channel_speed_for: String,
    subs_seen: (bool, String),
    subs_global: Option<(bool, String)>,
    /// `ui_language` the translations were last switched to.
    applied_language: String,
    /// The language YouTube's lists were last asked in (None: not yet).
    applied_hl: Option<&'static str>,
    /// `content_country` YouTube's requests were last switched to (None: not yet).
    applied_country: Option<String>,
    mounter: Mount,
    pub store: Store,
    pub player_view: PlayerView,
    pub signin: SignIn,
    pub now_ms: u32,
    measure: plx_gfx::text::TtfMeasure,
    pub session: Arc<Mutex<Option<yt_core::session::Session>>>,
    done: Arc<Mutex<Vec<Done>>>,
    /// The running sign-in's cancel flag (a new one per run) and its run number.
    signin_cancel: Arc<std::sync::atomic::AtomicBool>,
    signin_run: u32,
    /// Bumped whenever the feeds are cleared (see `Work::Page`).
    feeds_epoch: u64,
    /// Bumped whenever the account changes (`account_changed`).
    account_epoch: u64,
    /// Whose record of watched videos `store.resume` is (`refresh_accounts`).
    viewer: Option<String>,
    /// Pages that failed for the network and the screen that asked for each: loaded again when
    /// due (`Feed::retry_due`: the connection came back, or a while went by). The newest few.
    net_failed: Vec<(FeedKey, MachineId)>,
    /// Home's last load (app time, ms) and the screen that asked for it: back in front after
    /// [`HOME_STALE_MS`], Home loads again (SmartTube's `BrowsePresenter.refreshIfNeeded`).
    home_loaded: Option<(u32, MachineId)>,
    /// The screen that asked for Home last ([`AppRig::switch_child`] loads it again for it).
    home_asked: Option<MachineId>,
    /// The large picture of the child whose Home came up.
    pub child_shown: crate::child::Shown,
    /// Subscriptions loading on down to the remembered video: (its id, pages loaded for it).
    subs_restore: Option<(String, u32)>,
    next_req: u32,
    /// Requests whose worker thread the OS refused: asked for again next frame (`drain`), so
    /// what waits for their answer (a page's `loading`) is not left waiting for good.
    refused: Vec<(Addr, &'static str, Job)>,
    /// When `refused` was last tried again (ms).
    refused_at: u32,
    pub player: Player,
    sb: yt_core::ext::sponsorblock::SkipTracker,
    /// The same for the segments a jump is offered for ("Ask"): one lying over a sponsor that is
    /// skipped must not hide it.
    sb_ask: yt_core::ext::sponsorblock::SkipTracker,
    /// A jump the user may take with OK ("Ask" action): (target ms, label, offered until ms).
    pub sb_offer: Option<(u64, String, u64)>,
    /// Where the playback was when the offer came (a seek back before it withdraws it).
    sb_offer_at: u64,
    /// When the offer's toast went up (app time): the offer goes with it.
    sb_offer_shown: u32,
    /// The video whose highlight was handled.
    highlight_for: String,
    /// The video the paid-promotion notice was shown for.
    paid_noticed: String,
    /// The player's extras as fetched (the view's copy shows only the wanted markers), and the
    /// view's copy with what it was made from.
    raw_extras: Arc<crate::player::Extras>,
    /// The playing video's chapter last seen (for "Show the chapter's name").
    last_chapter: Option<(String, usize)>,
    shown_extras: Option<(Arc<crate::player::Extras>, (Vec<String>, bool, bool, u64), Arc<crate::player::Extras>)>,
    /// Start position for the next Play of this video (phone cast, resume).
    pub pending_start: Option<(String, u64)>,
    /// Default speed to apply once the new video is playing.
    pending_rate: Option<f32>,
    /// Chosen audio track for the current video: (video id, track id).
    audio_choice: Option<(String, String)>,
    /// Last key press (ms, frame clock): the sleep timer pauses after a while without one.
    pub last_key_ms: u32,
    /// When the player last stopped with no next video started yet (the sleep timer ends when
    /// the viewer left the player).
    stopped_ms: Option<u32>,
    /// The last video a phone started ("no watch history for videos started from the phone").
    phone_video: Option<String>,
    /// A phone asked for the next Play of this video.
    pub pending_phone: Option<String>,
    /// Another account came while the full-screen player was open: its page is to close.
    pub close_player: bool,
    /// The page on top (set by the frame loop each frame), and the "More from" lookup on its way
    /// with the page it was asked on: its answer opens nothing once the viewer went elsewhere.
    pub page_top: Option<plx_machine::machine::EntryId>,
    more_from: Option<(u32, Option<plx_machine::machine::EntryId>)>,
    /// The viewer picked a speed for this playback: the channel's remembered one stays out of it.
    speed_picked: bool,
    /// The Library's YouTube part failed for the network while the lists on this TV show (when,
    /// app time): it is asked for again.
    library_failed: Option<u32>,
    /// The search words suggestions were last asked for, and the number of that request: an
    /// older one's answer is dropped.
    suggest_for: String,
    /// Loaded pages the listed AI channels are left out of, and who asked for them.
    ai_pages: std::collections::HashMap<FeedKey, Addr>,
    /// `ai_channels::rev` those pages were checked against (None: the setting is off).
    ai_rev: Option<u32>,
    /// The reported channels `ai_channels` was given last.
    ai_reported: Vec<crate::settings::ReportedChannel>,
    suggest_seq: Arc<std::sync::atomic::AtomicU64>,
    /// Engine B refused a speed change this run: videos wanting a speed other than 1x go to the
    /// system player.
    feed_no_rate: bool,
    /// The video to start again where it was after the TV took the decoder back, for the frame
    /// loop: started once the app is in front again or a key is pressed.
    pub decoder_restart: Option<(String, Option<String>)>,
    /// A video restarted after the TV took the decoder back while it was paused: paused again
    /// as soon as it plays, so the viewer finds it as they left it.
    restart_paused: Option<String>,
    /// When that video was last asked to pause (asked again while it plays on).
    restart_pause_at: Option<u32>,
    /// The screen saver starts seen (`crate::saver::starts`), and whether this app let the
    /// decoder go for the saver showing now (`AppRig::screen_saver`).
    saver_starts: u32,
    saver_released: bool,
    /// That saver is gone: the video comes back as soon as the player is on top.
    saver_back: bool,
    /// Since when no saver shows after one took the decoder (`crate::saver::GONE_MS`).
    saver_gone_at: Option<u32>,
    /// The first key pressed over the saver while a video waits to come back ([`AppRig::saver_key`]).
    saver_key_at: Option<u32>,
    /// The playing video was paused because the app went behind another one, not by the viewer
    /// (`pause_for_background` sets it; a return to the front, the viewer's own pause or the
    /// window closing clear it).
    away_paused: bool,
    /// When the mini player's picture is placed once more after a return to the front: the
    /// placement made in the very frame of the return may come before the compositor has the
    /// app's surfaces up again.
    replace_at: Option<u32>,
    /// A video was started and has not played yet: under the mini player its picture is placed
    /// once more when it does.
    place_on_play: bool,
    /// When the viewer last asked for a pause that the player has not reported yet: the pause
    /// for the background that follows it is not the app's own.
    viewer_pause_ms: Option<u32>,
    /// The app came back in front before its pause for the background was reported: this video
    /// plays on once it is (since when the wait runs).
    resume_late: Option<(String, u32)>,
    /// The video that has played since it started (a playback error after that is retried), and
    /// the video already retried once after an error, so a lasting fault ends in the error.
    played: Option<String>,
    error_retried: Option<String>,
    /// Continuation tokens asked for because the row's last part added nothing, with how many
    /// such parts in a row came before ([`AppRig::more_shelf`]).
    empty_shelf_tries: std::collections::HashMap<String, u8>,
    /// Lists whose last next pages added nothing, with how many in a row ([`AppRig::more_page`]).
    empty_page_tries: std::collections::HashMap<FeedKey, u8>,
    /// The account last in use, for the pins made before pins were kept per account (#71).
    pins_account: String,
    /// The video to start again on the system player (refused speed), for the frame loop.
    pub system_restart: Option<(String, Option<String>)>,
    /// The speed that restart keeps, for that video only.
    restart_rate: Option<(String, f32)>,
    /// The picture fit (Fill, Zoom) such a restart keeps, for that video only.
    restart_zoom: Option<(String, crate::player::Zoom)>,
    /// The picture size the zoom was cut from: another one (a quality change) needs a new cut.
    zoom_size: (u32, u32),
    /// The last video restarted for a refused speed: refused again (engine B is the only engine
    /// for it), it goes back to 1x instead of restarting over and over (#62).
    speed_restarted: Option<String>,
    /// A video the connection could not carry: (video id, the highest quality it may use).
    quality_cap: Option<(String, u32)>,
    /// The quality chosen for a video in the player's menu: (video id, height), for that video only.
    quality_pick: Option<(String, u32)>,
    /// The account's missing name was looked up again once this run (see Work::Page).
    name_refreshed: bool,
    /// The sign-ins' identities were looked up this run, or since the last sign-in.
    identities_synced: bool,
    /// The playlist the current video was started with.
    current_playlist: Option<String>,
    /// "Play without history": asked for the next Play of this video / the one playing so.
    pending_private: Option<String>,
    private_video: Option<String>,
    /// The Library's YouTube part as last loaded: the "On this TV" row is put in front of it
    /// again whenever the playlists on this TV change.
    library_page: Option<yt_core::model::Page>,
    /// Audio only as switched in the player's options; it stands in for the setting until the app
    /// closes or the setting changes (a listener's next videos stay audio only).
    audio_only_pick: Option<bool>,
    /// The video that was started audio only (the player screen draws it black).
    audio_only_video: Option<String>,
    /// The app is in front and its screen is not blanked (set by the frame loop each frame).
    pub screen_shown: bool,
    /// A colour button set to "screen off" was pressed: the frame loop blanks the screen until
    /// the next key, a video playing on with its sound (#32).
    pub screen_off: bool,
    /// The live chat panel that started the polling (its answers go to it).
    live_chat_from: Option<MachineId>,
    /// The screen that last set the play queue or started a video (the queue's loads answer it).
    queue_from: Option<MachineId>,
    /// The video whose watch page was last looked at for the play queue (once per video).
    queue_panel_for: String,
    /// Bumped for every new play queue: windows loaded for an earlier one (the same playlist
    /// opened again) are dropped, so one walk loads it.
    queue_gen: u64,
    /// The first videos of the playlist being walked (`yt_core::playlist::head`): a window that
    /// brings them back went round the end of the list.
    queue_first: Vec<String>,
    /// Windows loaded in this walk (a stop for a list that never ends its tokens).
    queue_windows: u32,
    /// A playlist page's Shuffle waiting for its first video (`YtFx::ShufflePlaylist`): the page
    /// that asked, and the playlist and its title. Cleared when the page is left.
    shuffle_pending: Option<(MachineId, String, String)>,
}

impl AppRig {
    pub fn new() -> Self {
        let existed = yt_core::paths::data_file("settings.json").exists();
        let mut settings = Settings::load();
        crate::device::apply_once(&mut settings);
        if settings.apply_own_defaults() {
            settings.save();
        }
        if crate::whats_new::on_start(&mut settings, existed) {
            settings.save();
        }
        // The TV's keyboard crashed the app on this TV (#49): ytnative's keys, shown in Settings.
        if crate::textin::check_crash_mark() && settings.tv_keyboard {
            settings.tv_keyboard = false;
            settings.save();
        }
        crate::textin::set_wanted(settings.tv_keyboard);
        yt_core::streams::set_fast_start(settings.fast_start);
        yt_core::innertube::set_restricted(settings.restricted);
        let store = Store::new(settings);
        let mut rig = AppRig {
            video_target: [0.0, 0.0, 1920.0, 1080.0],
            video_now: [0.0, 0.0, 1920.0, 1080.0],
            video_applied: [0, 0, 1920, 1080],
            mini: Default::default(),
            leave_stops: false,
            video_ms: 0,
            subtitles_were: false,
            subtitle_language_was: String::new(),
            subs_applied_for: String::new(),
            channel_speed_for: String::new(),
            subs_seen: (false, String::new()),
            subs_global: None,
            applied_language: String::new(),
            applied_hl: None,
            applied_country: None,
            mounter: Mount,
            store,
            player_view: PlayerView::default(),
            signin: SignIn::Idle,
            now_ms: 0,
            measure: plx_gfx::text::TtfMeasure,
            session: Default::default(),
            done: Default::default(),
            signin_cancel: Default::default(),
            signin_run: 0,
            feeds_epoch: 0,
            account_epoch: 0,
            viewer: None,
            net_failed: Vec::new(),
            home_loaded: None,
            home_asked: None,
            child_shown: Default::default(),
            subs_restore: None,
            next_req: 0,
            refused: Vec::new(),
            refused_at: 0,
            player: Player::new(),
            sb: Default::default(),
            sb_ask: Default::default(),
            sb_offer: None,
            sb_offer_at: 0,
            sb_offer_shown: 0,
            highlight_for: String::new(),
            paid_noticed: String::new(),
            raw_extras: Default::default(),
            last_chapter: None,
            shown_extras: None,
            pending_start: None,
            pending_rate: None,
            feed_no_rate: false,
            system_restart: None,
            decoder_restart: None,
            restart_paused: None,
            restart_pause_at: None,
            saver_starts: 0,
            saver_released: false,
            saver_back: false,
            saver_gone_at: None,
            saver_key_at: None,
            away_paused: false,
            replace_at: None,
            place_on_play: false,
            viewer_pause_ms: None,
            resume_late: None,
            played: None,
            error_retried: None,
            empty_shelf_tries: Default::default(),
            empty_page_tries: Default::default(),
            pins_account: String::new(),
            restart_rate: None,
            restart_zoom: None,
            zoom_size: (0, 0),
            speed_restarted: None,
            quality_cap: None,
            quality_pick: None,
            name_refreshed: false,
            identities_synced: false,
            current_playlist: None,
            audio_choice: None,
            last_key_ms: 0,
            stopped_ms: None,
            phone_video: None,
            pending_phone: None,
            close_player: false,
            page_top: None,
            more_from: None,
            speed_picked: false,
            library_failed: None,
            suggest_for: String::new(),
            ai_pages: Default::default(),
            ai_rev: None,
            ai_reported: Vec::new(),
            suggest_seq: Default::default(),
            pending_private: None,
            private_video: None,
            library_page: None,
            audio_only_pick: None,
            audio_only_video: None,
            screen_shown: true,
            screen_off: false,
            live_chat_from: None,
            queue_from: None,
            queue_panel_for: String::new(),
            queue_gen: 0,
            queue_first: Vec::new(),
            queue_windows: 0,
            shuffle_pending: None,
        };
        rig.store.local = yt_core::local_playlists::Store::load();
        rig.store.watched = yt_core::watched::Watched::load();
        rig.store.subs_position = std::fs::read_to_string(yt_core::paths::data_file(SUBS_POSITION_FILE))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        rig.local_feeds();
        if rig.store.settings.keep_play_next {
            rig.store.play_next = yt_core::local_playlists::load_queue();
        }
        rig.show_queue();
        rig.refresh_accounts();
        rig.refresh_groups();
        // Fetch the client profiles (remote override, cached) off the main thread.
        let _ = plx_base::task::spawn("clients", || {
            let http = yt_core::net::builder().timeout(std::time::Duration::from_secs(8)).build().unwrap_or_default();
            let (p, src) = yt_core::clients::load(&http);
            yt_core::clients::set_active(p, src);
        });
        rig
    }

    /// Re-reads the local channel groups (one small JSON file).
    pub fn refresh_groups(&mut self) {
        let st = yt_core::channel_groups::Store::load();
        self.store.groups = st.groups.iter().map(|g| (g.id.clone(), g.title.clone())).collect();
        self.store.groups_rev = self.store.groups_rev.wrapping_add(1);
    }

    /// Re-reads the account list (cheap: one small JSON file).
    pub fn refresh_accounts(&mut self) {
        let (list, current) = yt_core::accounts::list_and_current().unwrap_or_default();
        let id = current.as_ref().map_or("", |c| c.id.as_str());
        yt_core::bell_channels::set_account(id);
        // Without accounts, the two children's Homes keep apart what each watched.
        self.store.little = list.is_empty() && self.store.settings.little_home;
        let id = if self.store.little { yt_core::memory::LITTLE } else { id };
        // What was watched on this TV is each account's own too (#88).
        if self.viewer.as_deref() != Some(id) {
            self.viewer = Some(id.to_string());
            yt_core::memory::set_viewer(id, list.len() <= usize::from(current.is_some()));
            self.store.resume = yt_core::memory::PlayerMemory::load();
        }
        self.store.accounts = list
            .iter()
            .map(|a| crate::store::AccountRow { id: a.id.clone(), name: a.name.clone(), current: current.as_ref().is_some_and(|c| c.id == a.id), kids: a.is_kids(), avatar: a.avatar.clone() })
            .collect();
        self.store.signed_in = current.is_some();
        self.store.guest = current.is_none() && !list.is_empty();
        self.store.kids = current.as_ref().is_some_and(|c| c.is_kids());
        self.store.account_avatar = current.as_ref().and_then(|c| c.avatar.clone());
        self.store.account = current.map(|c| c.name);
    }

    /// Drops every loaded list (another account or region); answers still on their way for the
    /// old lists are ignored when they arrive.
    fn clear_feeds(&mut self) {
        self.store.feeds.clear();
        // Another account's history: read again with Home.
        self.store.set_continue_history(None);
        self.library_page = None;
        self.library_failed = None;
        self.feeds_epoch += 1;
        self.local_feeds();
    }

    /// Another account (a sign-in, a sign-out, a switch): its lists, and what was kept about the
    /// last account's channels, ratings, playlists and video pages, go; answers still on their
    /// way for it are dropped, and the TV's Home cards are made again for this one.
    fn account_changed(&mut self) {
        // The last account's video does not play on in the mini player for the next one (a kids
        // profile above all).
        self.mini_close();
        // Nor full screen: its page closes too (the frame loop does it).
        if self.player.active() {
            self.stop_video();
            self.close_player = true;
        }
        self.new_queue(None);
        self.decoder_restart = None;
        self.system_restart = None;
        self.more_from = None;
        self.clear_feeds();
        reset_session();
        self.account_epoch += 1;
        self.forget_account();
        self.refresh_accounts();
        // A kids profile does not inherit the "Play next" queue picked before it.
        if self.store.kids && !self.store.play_next.is_empty() {
            self.store.play_next.clear();
            self.play_next_changed();
        }
        crate::recommended::account_changed(self.now_ms);
    }

    /// The other child's Home: its own videos to go on with, searches and suggestions. False: this
    /// TV has accounts, which keep these apart.
    pub fn switch_child(&mut self) -> bool {
        if self.store.child().is_none() {
            return false;
        }
        self.store.settings.little_home = !self.store.settings.little_home;
        self.save_settings();
        self.account_changed();
        crate::log(&format!("home: the {} one's", if self.store.little { "little" } else { "older" }));
        if let Some(from) = self.home_asked {
            self.load_feed(from, FeedKey::Section(Section::Home));
        }
        self.child_shown.show(self.now_ms);
        true
    }

    /// Loads `key`'s first page for the screen `from` (nothing while it is loading).
    fn load_feed(&mut self, from: MachineId, key: FeedKey) {
        if self.store.feed(&key).is_some_and(|f| f.loading) {
            return;
        }
        self.store.mark_loading(&key);
        let epoch = self.feeds_epoch;
        if key == FeedKey::Section(Section::Home) {
            self.home_asked = Some(from);
            self.fetch_continue_history(from);
            if !self.store.signed_in && self.store.cards(&key).is_empty() {
                let little = self.store.little;
                self.spawn(from, "kept home", move |_| Work::KeptHome { epoch, page: kept_home(little).unwrap_or_default() });
            }
        }
        self.spawn(from, "feed", move |s| load_page(s, epoch, &key, None));
    }

    /// A backup was restored over the app's files: what the app holds of them in memory is read
    /// again, so the next save (a setting changed, a video's position) writes the restored
    /// content back, not what was there before it. The restart the message asks for does the
    /// rest (the language, the keyboard choice and whatever else is set up once at the start).
    fn reload_restored(&mut self) {
        self.store.settings = Settings::load();
        yt_core::streams::set_fast_start(self.store.settings.fast_start);
        yt_core::innertube::set_restricted(self.store.settings.restricted);
        // A channel's own subtitle choice in force goes with the settings it was laid over.
        self.subs_global = None;
        self.store.local = yt_core::local_playlists::Store::load();
        self.store.resume = yt_core::memory::PlayerMemory::load();
        self.store.watched = yt_core::watched::Watched::load();
        self.local_feeds();
        self.refresh_groups();
    }

    fn forget_account(&mut self) {
        let s = &mut self.store;
        s.subscribed.clear();
        s.rated.clear();
        s.youtube_progress.clear();
        s.bell.clear();
        s.playlist_options.clear();
        s.video_info = None;
        self.subs_restore = None;
        self.name_refreshed = false;
    }

    /// Every playlist on this TV as a ready grid, so a list's page has its cards when it opens
    /// (focus lands on the first one at once); lists deleted since lose theirs.
    fn local_feeds(&mut self) {
        let ids: Vec<String> = self.store.local.lists.iter().map(|l| l.id.clone()).collect();
        self.store.feeds.retain(|k, _| !matches!(k, FeedKey::Local(id) if !ids.contains(id) && id != crate::store::QUEUE_ID));
        for id in ids {
            self.show_local(&FeedKey::Local(id));
        }
        self.show_queue();
    }

    /// The "Play next" queue as the grid of its page (`FeedKey::queue`).
    fn show_queue(&mut self) {
        let page = yt_core::model::Page {
            title: Some(crate::i18n::tr("Play next").to_string()),
            shelves: vec![yt_core::model::Shelf {
                items: self.store.play_next.iter().map(yt_core::local_playlists::Video::to_item).collect(),
                ..Default::default()
            }],
            ..Default::default()
        };
        self.store.apply(&FeedKey::queue(), page, false);
    }

    /// The playlists on this TV changed: save them and rebuild the lists that show them.
    fn local_changed(&mut self) {
        save_local(self.store.local.clone());
        self.local_feeds();
        if self.store.feeds.contains_key(&FeedKey::Section(Section::Library)) {
            self.show_library();
        }
    }

    /// A playlist on this TV as a grid of its videos (no network needed).
    fn show_local(&mut self, key: &FeedKey) {
        let FeedKey::Local(id) = key else { return };
        if key.is_queue() {
            self.show_queue();
            return;
        }
        match self.store.local.get(id).map(|l| l.to_page()) {
            Some(page) => self.store.apply(key, page, false),
            None => self.store.fail(key, crate::i18n::tr("This playlist no longer exists").to_string(), self.now_ms),
        }
    }

    /// The Library: the "On this TV" row first (when there are playlists on this TV), then the
    /// YouTube part as last loaded.
    fn show_library(&mut self) {
        let mut page = self.library_page.clone().unwrap_or_default();
        if !self.store.local.lists.is_empty() {
            page.shelves.insert(0, self.store.local.shelf(crate::i18n::tr("On this TV"), &video_count));
        }
        self.store.apply(&FeedKey::Section(Section::Library), page, false);
    }

    /// "Play next" changed: its page is rebuilt, and it is kept for the next run when "Keep Play
    /// next after closing" is on.
    fn play_next_changed(&mut self) {
        if self.store.settings.keep_play_next {
            save_queue(self.store.play_next.clone());
        }
        self.show_queue();
    }

    /// Applies a change to the playlists on this TV; returns the message to show.
    fn local_op(&mut self, op: LocalOp) -> Option<String> {
        use crate::i18n::tr;
        use yt_core::local_playlists::Added;
        let title_of = |st: &yt_core::local_playlists::Store, id: &str| st.get(id).map(|l| l.title.clone()).unwrap_or_default();
        let st = &mut self.store.local;
        let msg = match op {
            LocalOp::Create { title, videos } => {
                let id = st.create_with(&title, videos);
                Some(tr("Created playlist \u{201C}{}\u{201D}").replace("{}", &title_of(st, &id)))
            }
            LocalOp::Toggle { list_id, video, add: true } => match st.add(&list_id, video) {
                Some(Added::Added) => Some(tr("Added to \u{201C}{}\u{201D}").replace("{}", &title_of(st, &list_id))),
                Some(Added::AlreadyThere) => Some(tr("This video is already in the playlist").to_string()),
                Some(Added::Full) => Some(tr("This playlist is full").to_string()),
                None => Some(tr("This playlist no longer exists").to_string()),
            },
            LocalOp::Toggle { list_id, video, add: false } => {
                st.remove_item(&list_id, &video.video_id);
                Some(tr("Removed from \u{201C}{}\u{201D}").replace("{}", &title_of(st, &list_id)))
            }
            LocalOp::Remove { list_id, video_id } => {
                st.remove_item(&list_id, &video_id);
                Some(tr("Removed from this playlist").to_string())
            }
            LocalOp::Move { list_id, video_id, to } => {
                st.move_item(&list_id, &video_id, to);
                None
            }
            LocalOp::Rename { list_id, title } => {
                if !st.rename(&list_id, &title) {
                    return None;
                }
                let t = title_of(st, &list_id);
                // A pinned list keeps its new name in the sidebar.
                for p in self.store.settings.pinned.iter_mut().filter(|p| p.1 == list_id) {
                    p.0 = t.clone();
                }
                self.save_settings();
                Some(tr("Renamed to \u{201C}{}\u{201D}").replace("{}", &t))
            }
            LocalOp::Delete(list_id) => {
                let t = title_of(st, &list_id);
                st.remove(&list_id);
                self.store.settings.unpin(&list_id);
                self.save_settings();
                Some(tr("Playlist \u{201C}{}\u{201D} deleted").replace("{}", &t))
            }
        };
        self.local_changed();
        msg
    }

    /// Saves the settings, with the global subtitle state in place of a channel's remembered one
    /// ("Subtitles per channel" applies that only while the channel's video plays).
    pub fn save_settings(&self) {
        if restoring() {
            return;
        }
        match &self.subs_global {
            Some((on, lang)) => {
                let mut s = self.store.settings.clone();
                s.subtitles = *on;
                s.subtitle_language = lang.clone();
                s.save();
            }
            None => self.store.settings.save(),
        }
    }

    /// Loads a window of the play queue's YouTube playlist in the background: its first (`token`
    /// None; the playlist's own page has only its first 15 videos) or the one `token` names.
    fn load_queue(&mut self, playlist_id: String, token: Option<String>) {
        let Some(from) = self.queue_from else { return };
        if let Some(q) = &mut self.store.play_queue {
            q.loading = true;
        }
        let gen = self.queue_gen;
        self.spawn(from, "play queue", move |s| {
            let result = with_session(s, |s| match &token {
                None => s.playlist_start(&playlist_id).map(|p| QueueWindow { title: p.title, items: p.items, next: p.continuation, infinite: Some(p.infinite) }),
                Some(t) => s.playlist_more(t).map(|(items, next)| QueueWindow { title: String::new(), items, next, infinite: None }),
            });
            Work::Queue { gen, playlist_id, asked: token, result: result.map_err(|e| format!("{e:#}")) }
        });
    }

    /// `q` becomes the play queue, asked for by screen `from` (its loads answer it); a YouTube
    /// playlist loads in full in the background (a mix as it plays).
    fn set_queue(&mut self, from: MachineId, q: crate::play_queue::PlayQueue) {
        self.queue_from = Some(from);
        let load = q.playlist_id.clone().filter(|_| !q.infinite);
        let by_blocks = !q.blocks.is_empty();
        self.new_queue(Some(q));
        // A video is about to start from this list: an earlier stop (the viewer left the
        // player a while ago) must not end the queue while the player is still on its way
        // under the page dip.
        self.stopped_ms = None;
        if by_blocks {
            self.load_block();
        } else if let Some(id) = load {
            self.load_queue(id, None);
        }
    }

    /// Loads a random block of the play queue's playlist not loaded yet (a long playlist shuffled
    /// by blocks).
    fn load_block(&mut self) {
        let Some(from) = self.queue_from else { return };
        let seed = crate::play_queue::seed(self.now_ms);
        let Some(q) = &mut self.store.play_queue else { return };
        let (Some(playlist_id), Some(block)) = (q.playlist_id.clone(), q.take_block(seed)) else { return };
        q.loading = true;
        let (gen, total) = (self.queue_gen, q.block_total);
        self.spawn(from, "play queue block", move |s| {
            let result = with_session(s, |s| s.playlist_block(&playlist_id, block, total)).map_err(|e| format!("{e:#}"));
            Work::QueueBlock { gen, playlist_id, block, result }
        });
    }

    /// A block of the play queue's playlist arrived: its videos join this round at random places
    /// after the playing one, and the next block loads while fewer than
    /// `play_queue::SHUFFLE_START_VIDEOS` are known (later ones as the round runs low:
    /// [`AppRig::follow_queue`]).
    fn queue_block(&mut self, gen: u64, playlist_id: String, block: usize, result: Result<Vec<yt_core::model::Item>, String>) {
        if gen != self.queue_gen {
            return;
        }
        let current = self.player_view.video_id.clone();
        let seed = crate::play_queue::seed(self.now_ms);
        let Some(q) = self.store.play_queue.as_mut().filter(|q| q.playlist_id.as_deref() == Some(playlist_id.as_str())) else { return };
        q.loading = false;
        match result {
            Ok(items) => {
                let added = q.add_items(items, Some(&current), seed);
                crate::log(&format!("play queue {playlist_id} block {block}: +{added} ({} known, {} blocks left)", q.len(), q.blocks.len()));
            }
            Err(e) => {
                // The rest is not loaded: the list is not taken as ended (YouTube's next of the
                // playlist follows, see `next_up`), and no block is asked for again.
                crate::log(&format!("play queue {playlist_id} block {block}: {e}"));
                q.blocks.clear();
                q.truncated = true;
                return;
            }
        }
        if q.len() < crate::play_queue::SHUFFLE_START_VIDEOS && !q.blocks.is_empty() {
            self.load_block();
        }
    }

    /// A playlist page's Shuffle got its first video (`start`, drawn from the whole playlist;
    /// None: it could not be had, any of the page's videos starts): the page's videos and that one
    /// become the play queue, shuffled with it first, and the player opens on it. A playlist
    /// longer than `play_queue::SHUFFLE_START_VIDEOS` then loads by random blocks rather than
    /// from its start. Nothing when the page was left meanwhile.
    fn shuffle_start(&mut self, playlist_id: &str, start: Option<yt_core::playlist::RandomStart>, fx: &mut Effects<'_, YtHost>) {
        let Some((from, title)) = self.shuffle_pending.take_if(|(_, p, _)| p == playlist_id).map(|(f, _, t)| (f, t)) else { return };
        let key = FeedKey::Browse { id: format!("VL{playlist_id}"), params: None };
        let cards = self.store.cards(&key);
        let mut q = crate::screens::common::playlist_queue(cards, Some(playlist_id), &title);
        q.play_all = true;
        // The page's cards are the start of the list, in order: the blocks they fill are known.
        let known = q.len();
        let first = start.as_ref().map(|s| s.video_id.clone());
        if let Some(v) = &first {
            // Further down than the page has loaded: it joins the list (the rest follows as the
            // play queue loads the playlist).
            q.extend(vec![v.clone()], None, 0);
        }
        if let Some(s) = start.as_ref().filter(|s| s.total > crate::play_queue::SHUFFLE_START_VIDEOS) {
            q.by_blocks(s.total, known);
        }
        q.shuffle(first.as_deref(), crate::play_queue::seed(self.now_ms));
        let Some(video_id) = q.at(0).cloned() else { return };
        self.set_queue(from, q);
        use plx_machine::machine::{Fx, NavOp};
        fx.push(Fx::Nav(NavOp::Push(YtArg::Player { video_id, playlist: Some(playlist_id.to_string()) })));
    }

    /// A new play queue: answers still on their way for the one before are dropped, and its walk
    /// starts afresh.
    fn new_queue(&mut self, q: Option<crate::play_queue::PlayQueue>) {
        self.store.play_queue = q;
        self.queue_gen += 1;
        self.queue_first.clear();
        self.queue_windows = 0;
    }

    /// A window of the play queue's playlist arrived: its videos join the queue, and the next
    /// window is asked for at once (an endless mix: once playback nears the end, see
    /// [`AppRig::follow_queue`]).
    fn queue_window(&mut self, gen: u64, playlist_id: String, asked: Option<String>, result: Result<QueueWindow, String>) {
        if gen != self.queue_gen {
            return;
        }
        let current = self.player_view.video_id.clone();
        let seed = crate::play_queue::seed(self.now_ms);
        let Some(q) = self.store.play_queue.as_mut().filter(|q| q.playlist_id.as_deref() == Some(playlist_id.as_str())) else { return };
        q.loading = false;
        let w = match result {
            Ok(w) => w,
            Err(e) => {
                // The videos known are not all of the list: it is not taken as ended there (the
                // watch page's playlist goes on past them, see `next_up`).
                crate::log(&format!("play queue {playlist_id}: {e}"));
                q.more = None;
                q.truncated = true;
                return;
            }
        };
        if !w.title.is_empty() {
            q.title = w.title;
        }
        if let Some(endless) = w.infinite {
            q.infinite = endless;
            if endless {
                q.unshuffle();
            }
        }
        let start = asked.is_none();
        if start {
            self.queue_first = yt_core::playlist::head(&w.items);
        }
        // Past its end a finite list starts over with its first video, with new tokens each time
        // (a short album list repeats in every window): the walk ends there, at an empty window,
        // or at a token that names itself. Windows of videos known already (a page scrolled far
        // seeded them) do not end it.
        let round = !start && !q.infinite && yt_core::playlist::starts_over(&self.queue_first, &w.items);
        let empty = w.items.is_empty();
        q.add_items(w.items, Some(&current), seed);
        self.queue_windows += 1;
        // 5000 videos (YouTube's largest playlist) are 250 windows.
        let more = !round && !empty && self.queue_windows < 400;
        q.more = w.next.filter(|n| more && Some(n) != asked.as_ref());
        match q.more.clone() {
            Some(t) if !q.infinite => self.load_queue(playlist_id, Some(t)),
            _ => {}
        }
    }

    /// Once per frame: the play queue follows the player. It ends once the viewer left the player
    /// for the lists (stopped, and no next video started within a moment), takes the playlist of
    /// a video started with one from elsewhere (YouTube's pick, a phone), takes a mix's videos
    /// from its watch page, and loads more of a mix as playback nears the end of what is known.
    fn follow_queue(&mut self) {
        let current = self.player_view.video_id.clone();
        // A stopped player still names its last video: a queue that ended with it stays ended.
        if current.is_empty() || self.player_view.phase == Phase::Idle {
            return;
        }
        if self.queue_panel_for != current {
            let panel = self.player_view.extras.watch.as_ref().and_then(|w| w.playlist.clone());
            if let Some(panel) = panel {
                self.queue_panel_for = current.clone();
                if self.current_playlist.as_deref() == Some(panel.id.as_str()) {
                    self.queue_from_panel(panel, &current);
                }
            }
        }
        let more = self.store.play_queue.as_ref().and_then(|q| {
            let near_end = q.index(&current).is_some_and(|k| k + 3 >= q.len());
            q.more.clone().filter(|_| q.infinite && !q.loading && near_end).zip(q.playlist_id.clone())
        });
        if let Some((token, id)) = more {
            self.load_queue(id, Some(token));
        }
        // A long playlist shuffled by blocks: another block as the round runs low.
        if self.store.play_queue.as_ref().is_some_and(|q| q.wants_block(&current)) {
            self.load_block();
        }
    }

    /// The watch page's playlist panel of a video started with that playlist.
    fn queue_from_panel(&mut self, panel: yt_core::watch::PlaylistPanel, current: &str) {
        let seed = crate::play_queue::seed(self.now_ms);
        match &mut self.store.play_queue {
            Some(q) if q.playlist_id.as_deref() == Some(panel.id.as_str()) => {
                if !panel.title.is_empty() {
                    q.title = panel.title;
                }
                if panel.infinite {
                    // A mix: its window of videos joins the queue, and its token loads more later.
                    q.infinite = true;
                    q.unshuffle();
                    q.add_items(panel.items, Some(current), seed);
                    if q.more.is_none() && !q.loading {
                        q.more = panel.continuation;
                    }
                } else {
                    for i in panel.items {
                        q.info.entry(i.id.clone()).or_insert(i);
                    }
                }
            }
            _ => {
                // Started with this playlist from elsewhere: it becomes the queue. A finite list
                // loads from its first video (the panel is only a window around this one).
                let mut q = crate::play_queue::PlayQueue::playlist(Some(panel.id.clone()), panel.title, Vec::new());
                q.infinite = panel.infinite;
                if panel.infinite {
                    q.add_items(panel.items, None, 0);
                    q.more = panel.continuation;
                } else {
                    for i in panel.items {
                        q.info.entry(i.id.clone()).or_insert(i);
                    }
                }
                self.new_queue(Some(q));
                if !panel.infinite {
                    self.load_queue(panel.id, None);
                }
            }
        }
    }

    /// Loads again the pages that failed for the network once they are due; a page that loaded
    /// since, or failed for another reason, is let go.
    fn retry_net_failed(&mut self, now_ms: u32) {
        if self.net_failed.is_empty() {
            return;
        }
        let failed = std::mem::take(&mut self.net_failed);
        for (key, to) in failed {
            // The Library keeps showing the lists on this TV: its page has no error to go by.
            if let Some(at) = self.library_failed.filter(|_| key == FeedKey::Section(Section::Library)) {
                if now_ms.wrapping_sub(at) >= LIBRARY_RETRY_MS && self.store.feed(&key).is_some_and(|f| !f.loading) {
                    crate::log("library: loading YouTube's part again after a network failure");
                    self.library_failed = None;
                    self.store.mark_loading(&key);
                    let epoch = self.feeds_epoch;
                    self.spawn(to, "feed", move |s| load_page(s, epoch, &key, None));
                } else {
                    self.net_failed.push((key, to));
                }
                continue;
            }
            let Some(due) = self.store.feed(&key).map(|f| f.retry_due(now_ms)) else { continue };
            if due {
                crate::log(&format!("feed {}: loading again after a network failure", key.log_name()));
                self.store.mark_loading(&key);
                if key == FeedKey::Section(Section::Home) {
                    self.fetch_continue_history(to);
                }
                let epoch = self.feeds_epoch;
                let k = key.clone();
                self.spawn(to, "feed", move |s| load_page(s, epoch, &k, None));
            }
            // Kept while it is loading again or still failed for the network.
            if self.store.feed(&key).is_some_and(|f| f.loading || f.error.as_deref().and_then(crate::net::classify).is_some()) {
                self.net_failed.push((key, to));
            }
        }
    }

    /// "Remember position in Subscriptions" (#38): a fresh load of Subscriptions goes on loading
    /// pages down to the remembered video (at most `SUBS_RESTORE_PAGES`), then asks the browse
    /// screen to select it.
    fn restore_subs(&mut self, from: MachineId, append: bool) {
        if !self.store.settings.remember_subs_position {
            self.subs_restore = None;
            return;
        }
        if !append {
            self.subs_restore = self.store.subs_position.clone().map(|id| (id, 0));
        }
        let Some((id, pages)) = self.subs_restore.clone() else { return };
        let key = FeedKey::Section(Section::Subscriptions);
        if self.store.cards(&key).iter().any(|c| c.item.id == id) {
            self.subs_restore = None;
            self.store.subs_seek = (self.store.subs_seek.0.wrapping_add(1), id);
            return;
        }
        // A next page is on its way already: its answer goes on from here.
        if self.store.feed(&key).is_some_and(|f| f.loading) {
            return;
        }
        let next = self.store.feed(&key).and_then(|f| f.continuation.clone());
        match next {
            Some(c) if pages < SUBS_RESTORE_PAGES => {
                self.subs_restore = Some((id, pages + 1));
                self.store.mark_loading(&key);
                let epoch = self.feeds_epoch;
                self.spawn(from, "more", move |s| load_page(s, epoch, &key, Some(c)));
            }
            // Gone from the feed (or too far down): Subscriptions stays at its top.
            _ => self.subs_restore = None,
        }
    }

    fn next_addr(&mut self, to: MachineId) -> Addr {
        self.next_req += 1;
        Addr { to, req: RequestId(self.next_req) }
    }

    /// The next page of a list (its continuation), on a worker.
    fn more_page(&mut self, from: MachineId, key: FeedKey) {
        let Some(f) = self.store.feed(&key) else { return };
        if f.loading {
            return;
        }
        let Some(c) = f.continuation.clone() else { return };
        self.store.mark_loading(&key);
        let epoch = self.feeds_epoch;
        self.spawn(from, "more", move |s| load_page(s, epoch, &key, Some(c)));
    }

    /// The next part of a row (its continuation), on a worker.
    fn more_shelf(&mut self, from: MachineId, key: FeedKey, row: usize) {
        let Some(token) = self.store.begin_shelf(&key, row) else { return };
        let endpoint = if matches!(key, FeedKey::Related(_)) { "next" } else { "browse" };
        let epoch = self.feeds_epoch;
        self.spawn(from, "shelf", move |s| {
            let result = crate::host::with_session(s, |se| se.shelf_more(endpoint, &token)).map_err(|e| format!("{e:#}"));
            Work::Shelf { epoch, key, row, token, result }
        });
    }

    fn spawn(&mut self, from: MachineId, name: &'static str, job: impl FnOnce(&Mutex<Option<yt_core::session::Session>>) -> Work + Send + 'static) {
        let addr = self.next_addr(from);
        self.spawn_at(addr, name, Box::new(job));
    }

    fn spawn_at(&mut self, addr: Addr, name: &'static str, job: Job) {
        if let Some(job) = self.start(addr, name, job) {
            crate::log(&format!("{name}: could not start worker thread; trying again"));
            self.refused.push((addr, name, job));
        }
    }

    /// Runs `job` on a worker thread, its answer going to `addr`; gives it back when the OS
    /// refuses the thread (asked for again next frame: `refused`).
    fn start(&self, addr: Addr, name: &'static str, job: Job) -> Option<Job> {
        let (session, done) = (self.session.clone(), self.done.clone());
        // A refused thread drops its closure: the job is taken back out of this cell.
        let cell = Arc::new(Mutex::new(Some(job)));
        let worker = cell.clone();
        let spawned = plx_base::task::spawn(name, move || {
            let Some(job) = worker.lock().unwrap().take() else { return };
            let r = job(&session);
            done.lock().unwrap().push((addr, r));
            plx_machine::present::wake_from_worker();
        });
        if spawned.is_some() {
            return None;
        }
        let job = cell.lock().unwrap().take();
        job
    }

    /// The app is in front again (`away`: it was in the background). Home kept for more than
    /// [`HOME_STALE_MS`] loads again, as in SmartTube; otherwise, with "Continue watching" on, the
    /// account's history is read again, so the row and the cards' progress (and where a video
    /// resumes) catch up with what was watched on other devices meanwhile.
    pub fn back_in_front(&mut self, away: bool) {
        let Some((at, from)) = self.home_loaded.filter(|_| away) else { return };
        let home = FeedKey::Section(Section::Home);
        if self.store.feed(&home).is_none_or(|f| f.loading) {
            return;
        }
        if self.now_ms.wrapping_sub(at) >= HOME_STALE_MS {
            crate::log("home: loading again, back in front after a long time");
            self.store.mark_loading(&home);
            self.fetch_continue_history(from);
            let epoch = self.feeds_epoch;
            self.spawn(from, "feed", move |s| load_page(s, epoch, &home, None));
        } else {
            self.fetch_continue_history(from);
        }
    }

    /// Reads the account's YouTube history for "Continue watching" (what was watched on other
    /// devices too), when that row is on and someone is signed in.
    fn fetch_continue_history(&mut self, from: MachineId) {
        if !self.store.settings.continue_watching_home {
            return;
        }
        if !self.store.signed_in {
            self.store.set_continue_history(None);
            return;
        }
        let epoch = self.feeds_epoch;
        self.spawn(from, "history", move |s| {
            let result = with_session(s, |s| s.history()).map(|p| p.shelves.into_iter().flat_map(|sh| sh.items).collect()).map_err(|e| format!("{e:#}"));
            Work::ContinueHistory { epoch, result }
        });
    }

    /// Home has come: YouTube's player script is made ready now, before a video needs it (minutes
    /// of work on a TV after each YouTube player release), and its functions loaded (ten seconds,
    /// once per run of the app).
    fn prepare_player(&mut self) {
        let session = self.session.clone();
        let _ = plx_base::task::spawn("player-script", move || {
            let Ok((http, Some(url))) = with_session(&session, |s| Ok((s.http.clone(), s.cfg.player_url.clone()))) else { return };
            match yt_core::jsc::Player::load(&http, &url).and_then(|p| p.warm()) {
                Ok(Some((ms, held))) => crate::log(&format!("player script: loaded in {ms} ms, holds {} MB", held >> 20)),
                Ok(None) => {}
                Err(e) => crate::log(&format!("player script: {e:#}")),
            }
        });
    }

    /// One live chat request (it waits its turn on the worker; see `crate::live_chat`).
    fn spawn_live_chat(&mut self, from: MachineId, poll: crate::live_chat::Poll) {
        let gen = poll.gen;
        self.spawn(from, "live chat", move |s| Work::LiveChat { gen, page: crate::live_chat::run(s, poll) });
    }

    /// Main thread, once per frame: snapshot the player, move finished worker results into the
    /// store, and return the notifications for the screens that asked.
    pub fn drain(&mut self, now_ms: u32) -> Vec<(Addr, YtMsg)> {
        // Refused jobs: tried again at most once a second, in order, stopping at the first the OS
        // still refuses (no log line per frame while it keeps refusing).
        if !self.refused.is_empty() && now_ms.wrapping_sub(self.refused_at) >= 1000 {
            self.refused_at = now_ms;
            let mut waiting = std::mem::take(&mut self.refused).into_iter();
            while let Some((addr, name, job)) = waiting.next() {
                if let Some(job) = self.start(addr, name, job) {
                    self.refused.push((addr, name, job));
                    self.refused.extend(waiting);
                    break;
                }
            }
        }
        self.retry_net_failed(now_ms);
        self.now_ms = now_ms;
        crate::ui::set_accent(&self.store.settings.accent);
        crate::ui::set_card_cols(self.store.settings.card_columns);
        crate::child::set(self.store.child());
        crate::ui::set_background(self.store.settings.background_name());
        {
            let account = self.store.account_id();
            // Another account in use, however it came (a switch, a sign-in, the current one
            // removed): playlists pinned before pins were kept per account belong to the one
            // before (#71: a sign-in left them on every account).
            if !account.is_empty() && account != self.pins_account {
                if !self.pins_account.is_empty() {
                    let before = std::mem::take(&mut self.pins_account);
                    self.store.settings.bind_pins(&before);
                    self.save_settings();
                }
                self.pins_account = account.clone();
            }
            let s = &self.store.settings;
            crate::ui::set_pinned(s.pinned.iter().filter(|p| s.pin_shown_for(&p.1, &account)).map(|p| p.1.as_str()));
        }
        if crate::ui::titles_under() != self.store.settings.titles_under {
            crate::ui::set_titles_under(self.store.settings.titles_under);
        }
        plx_base::surface::set_ui_scale(self.store.settings.ui_scale.clamp(80, 100) as f32 / 100.0);
        if self.store.settings.ui_language != self.applied_language {
            self.applied_language = self.store.settings.ui_language.clone();
            crate::i18n::set_language(&self.applied_language, plx_platform::i18n::current().system_language());
        }
        // YouTube is asked in the interface language: titles come back as the website shows them
        // to that viewer (the original, or the channel's own translation into that language),
        // not the English translation a channel may have added (#19).
        let hl = crate::i18n::current();
        if self.applied_hl != Some(hl) {
            yt_core::innertube::set_content_language(crate::i18n::youtube_hl(hl));
            // Another language: the lists reload in it.
            if self.applied_hl.is_some() {
                self.clear_feeds();
            }
            self.applied_hl = Some(hl);
        }
        if self.applied_country.as_deref() != Some(self.store.settings.content_country.as_str()) {
            yt_core::innertube::set_content_country(&self.store.settings.content_country);
            // Another region: the lists reload with its content.
            if self.applied_country.is_some() {
                self.clear_feeds();
            }
            self.applied_country = Some(self.store.settings.content_country.clone());
        }
        self.player.tick();
        self.chapter_note();
        crate::tvhealth::configure(self.store.settings.tv_warnings, self.store.settings.tv_warn_temp, self.store.settings.tv_warn_cpu);
        crate::settings::AUDIO_DELAY_MS.store(self.store.settings.audio_delay_ms.clamp(-2000, 2000), std::sync::atomic::Ordering::Relaxed);
        // Ease the video window toward its target (comments: zoom out to the left), one placement
        // per frame while it moves.
        let dt = now_ms.wrapping_sub(self.video_ms).min(100) as f32;
        self.video_ms = now_ms;
        // The mini player's window eases toward its corner on the canvas, and the picture is
        // placed where it is: through the "Screen size" viewport, as the hole drawn for it is.
        if self.mini.on {
            let to = crate::mini::rect(self.store.settings.mini_corner, self.store.settings.mini_size);
            // Not while the pointer carries the window: it is where the pointer has it.
            if self.mini.now != to && !self.mini.carried() {
                let a = 1.0 - (-dt / 45.0).exp();
                for i in 0..4 {
                    self.mini.now[i] += (to[i] - self.mini.now[i]) * a;
                    if (self.mini.now[i] - to[i]).abs() < 1.0 {
                        self.mini.now[i] = to[i];
                    }
                }
                crate::ui::animating();
            }
            self.video_now = crate::preview::plane_rect(self.mini.now, plx_base::surface::viewport()).map(|v| v as f32);
            self.video_target = self.video_now;
        }
        // Beside a panel the window has the picture's shape: known only once the video has begun,
        // and another one's when the next video starts with the panel open.
        if !self.mini.on && self.video_target != crate::mini::FULL {
            self.video_target = self.beside_panel();
        }
        if self.video_now != self.video_target {
            let a = 1.0 - (-dt / 45.0).exp();
            for i in 0..4 {
                self.video_now[i] += (self.video_target[i] - self.video_now[i]) * a;
                if (self.video_now[i] - self.video_target[i]).abs() < 1.0 {
                    self.video_now[i] = self.video_target[i];
                }
            }
            crate::ui::animating();
        }
        if self.replace_at.is_some_and(|t| now_ms.wrapping_sub(t) as i32 >= 0) {
            self.replace_at = None;
            if self.mini.on {
                self.video_applied = REPLACE;
            }
        }
        self.place_video();
        self.player_view = self.player.status.lock().unwrap().clone();
        self.player_view.quality_pick = self.quality_pick.as_ref().filter(|(v, _)| *v == self.player_view.video_id).map_or(0, |(_, h)| *h);
        self.player_view.audio_only = self.audio_only_video.as_deref().is_some_and(|v| v == self.player_view.video_id);
        self.player_view.mini = self.mini.on.then_some(self.mini.now);
        let (playing, paused) = (self.player_view.phase == Phase::Playing, self.player_view.phase == Phase::Paused);
        // A video started in the mini player plays: its picture is placed again, now and once
        // more a moment later, as after a return to the front.
        if self.place_on_play && playing {
            self.place_on_play = false;
            if crate::mini::places_again(self.mini.on, true, playing) {
                self.video_applied = REPLACE;
                self.place_video();
                self.replace_at = Some(now_ms.wrapping_add(REPLACE_AFTER_MS));
                crate::ui::animating();
            }
        }
        // The viewer's pause is reported (or was never coming: nothing plays).
        if !playing {
            self.viewer_pause_ms = None;
        }
        // Back in front before the app's pause for the background landed: it has now.
        if let Some((v, since)) = self.resume_late.take() {
            match crate::mini::late_resume(self.mini.on, self.player_view.video_id == v, playing, paused, now_ms.wrapping_sub(since)) {
                crate::mini::Late::Wait => {
                    self.resume_late = Some((v, since));
                    crate::ui::animating();
                }
                crate::mini::Late::Resume => {
                    crate::log("mini: paused for the background after all: playing on");
                    self.player.resume();
                }
                crate::mini::Late::Drop => {}
            }
        }
        // Engine B refused the speed: play this video again on the system player, from here.
        // webOS 4 has no other engine with a video plane (`vplane.rs`): back to normal speed.
        #[cfg(not(windows))]
        let acb = crate::vplane::feed();
        #[cfg(windows)]
        let acb = false;
        // webOS TV Lite: engine B plays every video there (#56), so a restart "on the system
        // player" would only load engine B again and fail the same way (#62).
        #[cfg(not(windows))]
        let acb = acb || crate::player::tv_lite();
        if self.player_view.rate_refused && self.system_restart.is_none() {
            self.player.status.lock().unwrap().rate_refused = false;
            let v = self.player_view.video_id.clone();
            let again = !v.is_empty() && self.speed_restarted.as_deref() == Some(v.as_str());
            if acb || again {
                crate::log(&format!("speed {}x refused by engine B; no other engine for this video: back to 1x", self.player_view.rate));
                self.player.set_rate(1.0);
                self.store.toast("This speed is not available on this TV", now_ms);
            } else if !v.is_empty() {
                crate::log(&format!("speed {}x refused by engine B; restarting {v} on the system player", self.player_view.rate));
                self.feed_no_rate = true;
                self.speed_restarted = Some(v.clone());
                self.restart_here(&v);
                self.system_restart = Some((v, self.current_playlist.clone()));
                self.store.toast("This speed needs the system player: switching", now_ms);
            }
        }
        // The download keeps falling behind: the same video a quality step lower, from here.
        if self.player_view.too_slow && self.system_restart.is_none() {
            self.player.status.lock().unwrap().too_slow = false;
            let v = self.player_view.video_id.clone();
            // A quality the viewer chose for this video stays, slow or not.
            let chosen = self.quality_pick.as_ref().filter(|(pv, _)| *pv == v).map(|(_, h)| *h);
            match (chosen, crate::feed_rules::lower_quality(self.player_view.width, self.player_view.height)) {
                (Some(c), _) => crate::log(&format!("slow connection: keeping the chosen {c}p")),
                (None, Some(h)) if !v.is_empty() => {
                    crate::log(&format!("slow connection: restarting {v} at {h}p"));
                    self.quality_cap = Some((v.clone(), h));
                    self.restart_here(&v);
                    self.system_restart = Some((v, self.current_playlist.clone()));
                    self.store.toast(crate::i18n::tr("Slow connection: playing in {}p").replace("{}", &h.to_string()), now_ms);
                }
                _ => crate::log("slow connection: no lower quality to switch to"),
            }
        }
        // The TV took the decoder back (another app, the screensaver): the same video again from
        // here, once the viewer is back (the frame loop decides when).
        if self.player_view.decoder_revoked && self.decoder_restart.is_none() {
            let paused = {
                let mut st = self.player.status.lock().unwrap();
                st.decoder_revoked = false;
                std::mem::take(&mut st.revoked_paused)
            };
            let v = self.player_view.video_id.clone();
            if !v.is_empty() {
                crate::log(&format!("decoder taken back: {v} restarts at {} ms when the viewer is back{}", self.player_view.position_ms, if paused { ", paused" } else { "" }));
                self.restart_here(&v);
                // Not also the error retry below: the revoke ends the pipeline with an error, and
                // once the frame loop has taken the restart, that retry started the video a
                // second time (from its saved resume point, not from here).
                self.played = None;
                // (Under the mini player a pause that was only the app's own does not count.)
                self.restart_paused = crate::mini::restarts_paused(paused, self.mini.on, self.away_paused).then(|| v.clone());
                self.restart_pause_at = None;
                self.decoder_restart = Some((v, self.current_playlist.clone()));
            }
        }
        // The restart of a video that was paused: paused again as it loads. Paused only once it
        // played, it was heard for a moment (2026-12-21, after a screen saver). Engine B then
        // never starts it; the system player may not take a pause before it plays, so the pause
        // is asked again while it does.
        if let Some(v) = self.restart_paused.clone() {
            if self.player_view.video_id != v && !self.player_view.video_id.is_empty() {
                (self.restart_paused, self.restart_pause_at) = (None, None); // another video meanwhile
            } else if self.decoder_restart.is_none() {
                match self.player_view.phase {
                    Phase::Paused if self.restart_pause_at.is_some() => {
                        (self.restart_paused, self.restart_pause_at) = (None, None);
                        crate::log(&format!("decoder taken back: {v} back, paused as it was"));
                    }
                    Phase::Loading | Phase::Playing if self.restart_pause_at.is_none_or(|t| self.now_ms.wrapping_sub(t) >= RESTART_PAUSE_AGAIN_MS) => {
                        if self.restart_pause_at.is_none() {
                            self.viewer_asked(true);
                        }
                        self.restart_pause_at = Some(self.now_ms);
                        self.player.pause();
                    }
                    Phase::Ended | Phase::Failed(_) => (self.restart_paused, self.restart_pause_at) = (None, None),
                    _ => {}
                }
            }
        }
        // A playback error part way into a video (the TV's player gave up: "Playing error"):
        // the same video again from where it stopped, once, as SmartTube restarts its player
        // after an error (#25). One that never played shows its error at once.
        match &self.player_view.phase {
            Phase::Playing => {
                let v = &self.player_view.video_id;
                if self.error_retried.as_ref().is_some_and(|r| r != v) {
                    self.error_retried = None;
                }
                self.played = Some(v.clone());
            }
            Phase::Idle | Phase::Resolving => self.played = None,
            Phase::Failed(e) => {
                let v = self.player_view.video_id.clone();
                let retry = !v.is_empty() && self.played.as_deref() == Some(v.as_str()) && self.error_retried.as_deref() != Some(v.as_str());
                if retry && self.system_restart.is_none() && self.decoder_restart.is_none() {
                    crate::log(&format!("playback error at {} ms ({e}): restarting {v} once", self.player_view.position_ms));
                    self.error_retried = Some(v.clone());
                    self.restart_here(&v); // saves the position: `played` still says it counts
                    self.played = None;
                    self.system_restart = Some((v, self.current_playlist.clone()));
                }
            }
            _ => {}
        }
        self.raw_extras = self.player_view.extras.clone();
        self.player_view.extras = self.shown_extras();
        yt_core::ext::sponsorblock::set_alt_server(self.store.settings.sb_alt_server);
        crate::images::set_dearrow_fallback(crate::settings::thumbnail_frame(&self.store.settings.dearrow_fallback));
        let v = &self.player_view;
        if self.store.settings.sb_paid_notice && v.paid_promotion && v.phase == Phase::Playing && self.paid_noticed != v.video_id {
            self.paid_noticed = v.video_id.clone();
            self.store.toast(crate::i18n::tr("This video contains paid promotion"), now_ms);
        }
        self.channel_subtitles();
        let subs = self.store.settings.subtitles;
        let language_changed = self.store.settings.subtitle_language != self.subtitle_language_was;
        // Another language loads also when it comes with switching on (the subtitle list).
        let wanted = (!self.subtitles_were && self.player_view.extras.cues.is_empty()) || language_changed;
        // The caption tracks are known once the video is resolved (Loading on).
        let can_load = !self.player_view.video_id.is_empty() && !matches!(self.player_view.phase, Phase::Idle | Phase::Resolving | Phase::Failed(_));
        if subs && wanted && can_load {
            let (v, session, status) = (self.player_view.video_id.clone(), self.session.clone(), self.player.status.clone());
            let (lang, tr) = (self.store.settings.subtitle_language.clone(), self.store.settings.subtitle_auto_translate);
            plx_base::task::spawn("captions", move || crate::player::load_captions(&v, &session, &status, &lang, tr));
        }
        // Switched on (or another language) while a video is still starting: keep the change
        // pending until the video is known, so its captions load then.
        let starting = subs && wanted && !can_load && !matches!(self.player_view.phase, Phase::Idle | Phase::Failed(_));
        if !starting {
            self.subtitles_were = subs;
            // The language of what is loaded: one changed while they are off loads once they are on.
            if subs {
                self.subtitle_language_was = self.store.settings.subtitle_language.clone();
            }
        }
        if let Some((_, until)) = &self.store.toast {
            if now_ms > *until {
                self.store.toast = None;
            }
        }
        // The viewer left the player for the lists (stopped, and no next video started within a
        // moment): the play queue and the sleep timer end, once.
        if crate::store::left_player(&mut self.stopped_ms, now_ms) {
            self.new_queue(None);
            self.queue_panel_for.clear();
            self.store.sleep = None;
        }
        self.follow_queue();
        self.mini_ended();
        // Sleep timer (`store::SleepTimer`): ended above when the viewer left the player, else
        // warns, restarts or pauses.
        if let Some(t) = self.store.sleep {
            match crate::store::sleep_step(&t, now_ms, self.last_key_ms) {
                crate::store::SleepStep::Wait => {}
                crate::store::SleepStep::Warn => {
                    self.store.sleep = Some(crate::store::SleepTimer { warned_ms: Some(now_ms), ..t });
                    self.store.toast("Playback pauses in 1 minute. Press any key to keep watching.", now_ms);
                    // Longer than a toast: it asks for a key.
                    if let Some((_, until)) = &mut self.store.toast {
                        *until = now_ms + 10_000;
                    }
                }
                crate::store::SleepStep::Restart => {
                    self.store.sleep = Some(crate::store::SleepTimer::start(t.mins, now_ms));
                    self.store.toast(crate::i18n::tr("Sleep timer: {}").replace("{}", &crate::settings::sleep_label(t.mins)), now_ms);
                }
                // Between two videos (or loading after a seek): it pauses once the video plays.
                crate::store::SleepStep::Lapse if matches!(self.player_view.phase, Phase::Resolving | Phase::Loading) => {}
                crate::store::SleepStep::Lapse => {
                    self.store.sleep = None;
                    if self.player_view.phase == Phase::Playing {
                        self.player.toggle_pause();
                        self.store.toast("Sleep timer: playback paused", now_ms);
                    }
                }
            }
        }
        let v = &self.player_view;
        if !self.speed_picked && !v.video_id.is_empty() && !v.author.is_empty() && self.channel_speed_for != v.video_id && matches!(v.phase, Phase::Loading | Phase::Playing | Phase::Paused) {
            self.channel_speed_for = v.video_id.clone();
            let target = self.pending_rate.unwrap_or(if v.rate > 0.0 { v.rate } else { 1.0 });
            let s = &self.store.settings;
            if let Some(r) = crate::playback_rules::late_channel_speed(s.remember_speed, &v.author, &s.speed_by_channel, target) {
                crate::log(&format!("speed: {}x remembered for {}", r, v.author));
                self.pending_rate = Some(r);
            }
        }
        if self.player_view.phase == Phase::Playing {
            if let Some(r) = self.pending_rate.take() {
                self.player.set_rate(r);
            }
            // (The crop needs the picture's size, and the whole screen.)
            if self.player_view.width > 0 && !self.mini.on && self.video_target == crate::mini::FULL {
                if let Some((_, z)) = self.restart_zoom.take().filter(|(v, _)| *v == self.player_view.video_id) {
                    self.player.set_zoom(z);
                }
                let size = (self.player_view.width, self.player_view.height);
                if size != self.zoom_size {
                    self.zoom_size = size;
                    if self.player_view.zoom != Default::default() {
                        self.player.set_zoom(self.player_view.zoom);
                    }
                }
            }
        }
        self.sponsorblock(now_ms);
        self.store.sb_offered = self.sb_offer.is_some();
        let done = std::mem::take(&mut *self.done.lock().unwrap());
        let mut out = Vec::new();
        let reports = crate::ai_channels::take_reports();
        if !reports.is_empty() {
            let kept = &mut self.store.settings.ai_reported;
            kept.retain(|c| !reports.contains(c));
            kept.extend(reports);
            self.save_settings();
        }
        let reported: &[_] = if self.store.settings.hide_ai_channels { &self.store.settings.ai_reported } else { &[] };
        if self.ai_reported != reported {
            self.ai_reported = reported.to_vec();
            crate::ai_channels::set_reported(reported);
        }
        if self.store.settings.hide_ai_channels {
            crate::ai_channels::tick(now_ms);
            let rev = Some(crate::ai_channels::rev());
            if self.ai_rev != rev {
                self.ai_rev = rev;
                // Reported ones the list has by now: it hides them.
                let before = self.store.settings.ai_reported.len();
                self.store.settings.ai_reported.retain(|c| !crate::ai_channels::official(c));
                if self.store.settings.ai_reported.len() != before {
                    self.save_settings();
                }
                self.ai_list_changed(&mut out);
            }
        } else {
            self.ai_rev = None;
        }
        for (addr, work) in done {
            match work {
                Work::Page { epoch, .. } | Work::Shelf { epoch, .. } | Work::ContinueHistory { epoch, .. } | Work::KeptHome { epoch, .. } if epoch != self.feeds_epoch => {
                    crate::log("feed: an answer for lists cleared since was dropped");
                }
                Work::KeptHome { page, .. } => {
                    let home = FeedKey::Section(Section::Home);
                    // Only while Home is still on its way with nothing on screen.
                    if page.item_count() > 0 && self.store.feed(&home).is_some_and(|f| f.loading && f.cards.is_empty()) {
                        self.store.apply(&home, page, false);
                        self.store.mark_loading(&home);
                        crate::log(&format!("feed home: {} cards kept from the last run", self.store.cards(&home).len()));
                        out.push((addr, YtMsg::Loaded(home)));
                    }
                }
                Work::ContinueHistory { result, .. } => match result {
                    // Home's row changes in place (its `gen`), as after playing a video.
                    Ok(items) => {
                        self.store.set_continue_history(Some(items));
                        // Its videos from other devices are new cards: their titles too.
                        let home = FeedKey::Section(Section::Home);
                        if let Some(row) = self.store.feed(&home).filter(|f| f.continue_row).map(|f| f.shelves[0].range.clone()) {
                            self.dearrow(addr, &home, row);
                        }
                    }
                    // This TV's record still fills the row.
                    Err(e) => crate::log(&format!("continue watching: history failed: {e}")),
                },
                Work::Page { key, page, append, failed, .. } if key == FeedKey::Section(Section::Library) => {
                    // The Library's YouTube part; the "On this TV" row goes in front of it. With
                    // playlists on this TV a failed YouTube part leaves those (no error page).
                    match failed {
                        Some(e) if self.store.local.lists.is_empty() || append => {
                            crate::log(&format!("feed {} failed: {e}", key.log_name()));
                            self.note_net_failure(&e, append, &key, addr.to);
                            self.store.fail(&key, e.clone(), now_ms);
                            out.push((addr, YtMsg::Failed(key, e)));
                            continue;
                        }
                        Some(e) => {
                            // (With YouTube's part as last loaded, when it was.)
                            crate::log(&format!("library: YouTube's part failed ({e}); showing the playlists on this TV"));
                            if self.note_net_failure(&e, append, &key, addr.to) {
                                self.library_failed = Some(now_ms);
                            }
                            if let Some(p) = crate::net::classify(&e) {
                                self.store.toast(crate::i18n::tr(p.title()), now_ms);
                            }
                        }
                        None if append => {
                            let lib = self.library_page.get_or_insert_with(Default::default);
                            lib.shelves.extend(page.shelves);
                            lib.continuation = page.continuation;
                        }
                        None => {
                            self.library_page = Some(page);
                            self.library_failed = None;
                        }
                    }
                    self.show_library();
                    out.push((addr, YtMsg::Loaded(key)));
                }
                Work::Page { key, page, append, failed, .. } => {
                    if let Some(e) = failed {
                        crate::log(&format!("feed {} failed: {e}", key.log_name()));
                        self.note_net_failure(&e, append, &key, addr.to);
                        // A page that stays on screen (a refresh or the next page that failed):
                        // the network trouble said in a line, not hidden.
                        if let Some(p) = crate::net::classify(&e).filter(|_| !self.store.cards(&key).is_empty()) {
                            self.store.toast(crate::i18n::tr(p.title()), now_ms);
                        }
                        self.store.fail(&key, e.clone(), now_ms);
                        out.push((addr, YtMsg::Failed(key, e)));
                    } else {
                        // The session may just have filled in the account's name (a placeholder
                        // account): pick it up for the sidebar and the Accounts page.
                        if !self.name_refreshed && self.store.signed_in && self.store.account.as_deref().is_none_or(|n| n.trim().is_empty()) {
                            self.name_refreshed = true;
                            self.refresh_accounts();
                        }
                        // Once Home has come, the sign-ins' brand accounts and YouTube Kids
                        // profiles are looked up (each becomes an account of its own, as in
                        // YouTube's own picker).
                        if !self.identities_synced && self.store.signed_in && key == FeedKey::Section(Section::Home) {
                            self.identities_synced = true;
                            self.spawn(addr.to, "account identities", |s| {
                                Work::IdentitiesSynced(with_session(s, |s| yt_core::accounts::sync_identities(&s.http, &s.cfg)).unwrap_or_else(|e| {
                                    crate::log(&format!("account identities: {e:#}"));
                                    false
                                }))
                            });
                        }
                        let before = if append { self.store.cards(&key).len() } else { 0 };
                        if key == FeedKey::Section(Section::Home) && !append {
                            self.home_loaded = Some((self.now_ms, addr.to));
                            self.prepare_player();
                        }
                        self.store.apply(&key, page, append);
                        crate::log(&format!("feed {}: {} cards", key.log_name(), self.store.cards(&key).len()));
                        let n = self.store.cards(&key).len();
                        // A next page that added nothing (all of it hidden by the filters, as a
                        // channel's Shorts when Shorts are hidden) is followed by the next one at
                        // once, a few times: nothing else would ask (SmartTube 2026-12-20).
                        if append && n == before {
                            let tries = self.empty_page_tries.get(&key).copied().unwrap_or(0);
                            if tries < 3 && self.store.feed(&key).is_some_and(|f| f.continuation.is_some()) {
                                self.empty_page_tries.insert(key.clone(), tries + 1);
                                self.more_page(addr.to, key.clone());
                            }
                        } else {
                            self.empty_page_tries.remove(&key);
                        }
                        self.dearrow(addr, &key, before..n);
                        self.ai_shown(addr, &key, before..n);
                        if key == FeedKey::Section(Section::Subscriptions) {
                            self.restore_subs(addr.to, append);
                        }
                        out.push((addr, YtMsg::Loaded(key)));
                    }
                }
                Work::Shelf { key, row, token, result, .. } => match result {
                    Ok((items, next)) => {
                        let got = items.len();
                        let added = self.store.apply_shelf(&key, row, &token, items, next.clone());
                        crate::log(&format!("feed {} row {row}: +{} cards (of {got})", key.log_name(), added.len()));
                        // A part that added nothing (all of it hidden by the filters, or already
                        // in the row) is followed by the next one at once, a few times: nothing
                        // else would ask, and the row would stay as short as it was (2026-12-19:
                        // Home's first row stuck at two videos).
                        let tries = self.empty_shelf_tries.remove(&token).unwrap_or(0);
                        if added.is_empty() && tries < 3 {
                            if let Some(n) = next.filter(|n| *n != token) {
                                if let Some(r) = self.store.shelf_row_with(&key, &n) {
                                    self.empty_shelf_tries.insert(n, tries + 1);
                                    self.more_shelf(addr.to, key.clone(), r);
                                }
                            }
                        }
                        self.dearrow(addr, &key, added.clone());
                        self.ai_shown(addr, &key, added);
                        out.push((addr, YtMsg::Loaded(key)));
                    }
                    Err(e) => {
                        crate::log(&format!("feed {} row {row} more failed: {e}", key.log_name()));
                        self.store.fail_shelf(&key, row, &token);
                    }
                },
                Work::Toast { msg, accounts_changed, restored, undo } => {
                    self.store.toast(msg, now_ms);
                    if restored {
                        self.reload_restored();
                        RESTORING.store(false, std::sync::atomic::Ordering::SeqCst);
                    }
                    if let Some((epoch, undo)) = undo.filter(|(epoch, _)| *epoch == self.account_epoch) {
                        crate::log(&format!("action failed: what the screen showed of it is taken back ({epoch})"));
                        self.undo(undo);
                    }
                    self.refresh_groups();
                    // (It reads the accounts again itself, once the video playing has left its
                    // position with the account it was watched on.)
                    if accounts_changed {
                        self.account_changed();
                    } else {
                        self.refresh_accounts();
                    }
                    out.push((addr, YtMsg::Acted));
                }
                Work::Comments { video_id, page, append } => {
                    let c = self.store.comments.entry(video_id).or_default();
                    match page {
                        Ok(p) => {
                            if append {
                                c.items.extend(p.comments);
                            } else {
                                c.items = p.comments;
                                c.gen = c.gen.wrapping_add(1);
                            }
                            c.next = p.next;
                            c.error = None;
                        }
                        Err(e) => c.error = Some(e),
                    }
                    c.loading = false;
                    out.push((addr, YtMsg::Comments));
                }
                Work::VideoInfo(epoch, video_id, result) => {
                    // Only the page still asked for (another video's info may have been opened
                    // since, or another account signed in).
                    if epoch == self.account_epoch && self.store.video_info.as_ref().is_some_and(|(v, _)| *v == video_id) {
                        self.store.video_info = Some((video_id, Some(result)));
                    }
                    out.push((addr, YtMsg::VideoInfo));
                }
                Work::LiveChat { gen, page } => {
                    if let Some(poll) = self.store.live_chat.apply(gen, page) {
                        self.spawn_live_chat(addr.to, poll);
                    }
                    out.push((addr, YtMsg::LiveChat));
                }
                Work::ChannelInfo(epoch, id, sub) => {
                    if let Some(s) = sub.filter(|_| epoch == self.account_epoch) {
                        self.store.subscribed.insert(id, s);
                    }
                    out.push((addr, YtMsg::Acted));
                }
                Work::Playlists(epoch, v, mut opts) => {
                    // The playlists that hold the video first (in YouTube's order otherwise), as
                    // SmartTube lists them: removing the video is then the first thing in reach.
                    if epoch == self.account_epoch {
                        opts.sort_by_key(|o| !o.contains);
                        self.store.playlist_options.insert(v, opts);
                    }
                    out.push((addr, YtMsg::Acted));
                }
                Work::AiChecked(key) => {
                    if self.store.settings.hide_ai_channels && self.store.drop_ai_cards(&key) {
                        out.push((addr, YtMsg::Acted));
                    }
                }
                Work::Branding(list) => {
                    for (vid, title, thumb) in list {
                        if let Some(t) = &title {
                            // Kept for the run; a long one starts the list again.
                            if self.store.card_titles.len() >= 4000 {
                                self.store.card_titles.clear();
                            }
                            self.store.card_titles.insert(vid.clone(), t.clone());
                        }
                        for f in self.store.feeds.values_mut() {
                            for c in f.cards.iter_mut().filter(|c| c.video_id() == Some(vid.as_str())) {
                                if let Some(t) = &title {
                                    c.title = t.clone();
                                }
                                if let Some(u) = &thumb {
                                    c.thumb = u.clone();
                                }
                            }
                            f.gen += 1;
                        }
                    }
                    out.push((addr, YtMsg::Acted));
                }
                Work::Queue { gen, playlist_id, asked, result } => self.queue_window(gen, playlist_id, asked, result),
                Work::QueueBlock { gen, playlist_id, block, result } => self.queue_block(gen, playlist_id, block, result),
                Work::MoreFrom(seq, channel, id) => {
                    if self.more_from.take_if(|(s, _)| *s == seq).is_some_and(|(_, top)| top == self.page_top) {
                        if id.is_some() {
                            self.pause_under_page();
                        }
                        out.push((addr, YtMsg::MoreFrom(channel, id)));
                    }
                }
                Work::ShuffleStart { playlist_id, result } => {
                    if let Err(e) = &result {
                        crate::log(&format!("shuffle {playlist_id}: {e}"));
                    }
                    out.push((addr, YtMsg::ShuffleStart(playlist_id, result.ok())));
                }
                Work::Suggestions(seq, s) => {
                    if seq == self.suggest_seq.load(std::sync::atomic::Ordering::SeqCst) {
                        self.store.suggestions = s;
                        out.push((addr, YtMsg::Suggestions));
                    }
                }
                Work::CopiedToTv(title, r) => {
                    let msg = match r {
                        Ok(v) if v.is_empty() => crate::i18n::tr("This playlist has no videos to copy").to_string(),
                        Ok(v) => {
                            self.store.local.create_with(&title, v);
                            self.local_changed();
                            crate::i18n::tr("Copied to this TV: \u{201C}{}\u{201D}").replace("{}", &title)
                        }
                        Err(e) => {
                            crate::log(&format!("copy to this TV: {e}"));
                            crate::i18n::tr("Couldn't copy the playlist").to_string()
                        }
                    };
                    self.store.toast(msg, now_ms);
                    out.push((addr, YtMsg::Acted));
                }
                Work::IdentitiesSynced(changed) => {
                    crate::log(&format!("account identities: looked up (list changed: {changed})"));
                    if changed {
                        let before = self.store.accounts.iter().find(|a| a.current).map(|a| a.id.clone());
                        // The profile in use is gone (YouTube no longer lists it).
                        if yt_core::accounts::current().ok().flatten().map(|a| a.id) != before {
                            self.account_changed();
                        } else {
                            self.refresh_accounts();
                        }
                    }
                }
                Work::SignIn(run, s) => {
                    if let SignIn::Done(_) = &s {
                        self.identities_synced = false;
                        self.account_changed();
                    }
                    // A cancelled run's late news must not overwrite the current run's screen.
                    if run == self.signin_run {
                        self.signin = s;
                        out.push((addr, YtMsg::SignIn));
                    }
                }
            }
        }
        // The live chat is polled only while its panel can be seen over its video playing.
        let shown = crate::live_chat::may_poll(self.screen_shown, &self.store.live_chat.video_id, &self.player_view.video_id, &self.player_view.phase);
        if let Some(poll) = self.store.live_chat.set_active(shown) {
            if let Some(to) = self.live_chat_from {
                self.spawn_live_chat(to, poll);
            }
        }
        out
    }

    /// SponsorBlock: act on the segment playback just entered, per the category's setting.
    fn sponsorblock(&mut self, now_ms: u32) {
        use crate::settings::SbAction;
        use yt_core::ext::sponsorblock::Category;
        if !self.store.settings.sponsorblock || self.sb_excluded() {
            self.sb_offer = None;
            return;
        }
        // An offer goes with its toast: OK pauses again then, as the viewer expects (2026-12-19).
        if now_ms.wrapping_sub(self.sb_offer_shown) as i32 >= crate::store::TOAST_MS as i32 {
            self.sb_offer = None;
        }
        if self.player_view.phase != Phase::Playing {
            return;
        }
        let ex = self.raw_extras.clone();
        let pos = self.player_view.position_ms;
        // Gone past it, or back before where it was offered (a seek back): OK would otherwise
        // still jump to the segment's end from anywhere.
        if self.sb_offer.as_ref().is_some_and(|(_, _, until)| pos >= *until) || pos + 2_000 < self.sb_offer_at {
            self.sb_offer = None;
        }
        // The highlight, once per video when it starts: jump there, or offer the jump.
        if self.highlight_for != self.player_view.video_id {
            if let Some(h) = ex.segments.iter().find(|s| s.category == Category::PoiHighlight).cloned() {
                self.highlight_for = self.player_view.video_id.clone();
                let effects = crate::playback_rules::sb_highlight(sb_action(&self.store.settings, &h.category), pos, h.start_ms);
                self.sb_apply(effects, now_ms);
            }
        }
        // Only the categories acted on: a longer overlapping segment of a category that is off
        // must not hide one inside it.
        // Those that are skipped come first, each kind with its own record: a longer one that is
        // only offered must not hide a sponsor inside it either.
        let settings = &self.store.settings;
        let min = settings.sb_min_segment_ms as u64;
        let skips = |s: &yt_core::ext::sponsorblock::Segment| matches!(sb_action(settings, &s.category), SbAction::Skip | SbAction::SkipWithToast);
        let mut found = self.sb.check_where(&ex.segments, pos, skips).cloned();
        let in_skip = ex.segments.iter().any(|s| s.is_ranged() && s.duration_ms() >= min && s.start_ms <= pos && pos < s.end_ms && skips(s));
        if found.is_none() && !in_skip {
            found = self.sb_ask.check_where(&ex.segments, pos, |s| sb_action(settings, &s.category) == SbAction::Ask).cloned();
        }
        let Some(seg) = found else { return };
        let effects = crate::playback_rules::sb_segment(sb_action(&self.store.settings, &seg.category), &seg);
        self.sb_apply(effects, now_ms);
        self.sb.mark_done(&seg);
        self.sb_ask.mark_done(&seg);
    }

    /// The playing video's SponsorBlock segments, asked for part way into it.
    fn load_segments(&mut self) {
        let v = self.player_view.video_id.clone();
        if v.is_empty() || self.player_view.phase == Phase::Idle || !self.raw_extras.segments.is_empty() {
            return;
        }
        let status = self.player.status.clone();
        let _ = plx_base::task::spawn("sponsorblock", move || {
            match crate::player::ext().segments(&v, &yt_core::ext::sponsorblock::Category::ALL) {
                Ok(segments) => {
                    let mut s = status.lock().unwrap();
                    if s.video_id == v {
                        s.extras = Arc::new(crate::player::Extras { segments, ..(*s.extras).clone() });
                    }
                }
                Err(e) => crate::log(&format!("sponsorblock: {e:#}")),
            }
            plx_machine::present::wake_from_worker();
        });
    }

    fn sb_apply(&mut self, effects: Vec<crate::playback_rules::SbEffect>, now_ms: u32) {
        use crate::playback_rules::SbEffect;
        for e in effects {
            match e {
                SbEffect::Seek(to) => self.player.seek_to(to),
                SbEffect::Toast(m) => self.store.toast(m, now_ms),
                SbEffect::Offer { to, label, until } => {
                    self.sb_offer_at = self.player_view.position_ms;
                    self.sb_offer_shown = now_ms;
                    self.sb_offer = Some((to, label, until));
                }
            }
        }
    }

    /// "Show the chapter's name": a toast with the chapter playback has just entered (not the one
    /// a video starts in).
    fn chapter_note(&mut self) {
        let st = &self.player_view;
        if !self.store.settings.chapter_notification || st.phase != Phase::Playing {
            return;
        }
        let Some(w) = st.extras.watch.as_ref().filter(|w| w.chapters.len() > 1) else { return };
        let Some(at) = yt_core::watch::chapter_at(&w.chapters, st.position_ms) else { return };
        let now = (st.video_id.clone(), at);
        let before = self.last_chapter.replace(now.clone());
        if before.is_some_and(|(v, i)| v == now.0 && i != at) {
            let title = w.chapters[at].title.clone();
            self.store.toast(title, self.now_ms);
        }
    }

    /// DeArrow / "Original video titles": replace the titles / thumbnails of newly loaded cards
    /// (when enabled), [`BRANDING_WORKERS`] lookups at a time.
    fn dearrow(&mut self, addr: Addr, key: &FeedKey, range: std::ops::Range<usize>) {
        use yt_core::ext::dearrow::FallbackFrame;
        let s = &self.store.settings;
        let (titles, thumbs) = (s.dearrow_titles, s.dearrow_thumbnails);
        // "Original video titles": what the uploader typed (oEmbed), not YouTube's translation.
        let original = s.original_titles;
        let fallback = crate::settings::thumbnail_frame(&s.dearrow_fallback);
        if !titles && !thumbs && !original {
            return;
        }
        let cards = self.store.cards(key);
        let ids: Vec<String> = cards[range.start.min(cards.len())..range.end.min(cards.len())]
            .iter()
            .filter_map(|c| c.video_id().map(str::to_string))
            .collect();
        if ids.is_empty() {
            return;
        }
        let done = self.done.clone();
        let _ = plx_base::task::spawn("dearrow", move || {
            let look_up = |id: &String| {
                let b = if titles || thumbs { crate::player::ext().branding(id).ok().flatten() } else { None };
                let title = if titles { b.as_ref().and_then(|b| b.title()) } else { None };
                let title = title.or_else(|| if original { crate::player::ext().original_title(id).ok().flatten() } else { None });
                // No crowd thumbnail: YouTube's frame, if one is chosen.
                let thumb = if thumbs { b.as_ref().and_then(|b| b.thumbnail_url(id)).or_else(|| (fallback != FallbackFrame::Default).then(|| fallback.url(id))) } else { None };
                (title.is_some() || thumb.is_some()).then(|| (id.clone(), title, thumb))
            };
            // A few lookups at a time, each card's title shown as its group is done: one after
            // the other, a Home of 40 cards changed its titles all at once several seconds late.
            let send = |out: Vec<(String, Option<String>, Option<String>)>| {
                if !out.is_empty() {
                    done.lock().unwrap().push((addr, Work::Branding(out)));
                    plx_machine::present::wake_from_worker();
                }
            };
            let per = ids.len().div_ceil(BRANDING_WORKERS);
            let (look_up, send) = (&look_up, &send);
            let run = move |part: &[String]| {
                for group in part.chunks(BRANDING_GROUP) {
                    send(group.iter().filter_map(look_up).collect());
                }
            };
            std::thread::scope(|sc| {
                for part in ids.chunks(per) {
                    // No thread from the OS: this part on this one.
                    if let Err(e) = std::thread::Builder::new().name("dearrow-part".into()).spawn_scoped(sc, move || run(part)) {
                        crate::log(&format!("dearrow: no thread ({e}); looking up in turn"));
                        run(part);
                    }
                }
            });
        });
    }

    /// Cards a page just got, where the listed AI channels are left out: those that name no
    /// channel are looked up by their video, and the listed ones go as each group is done.
    fn ai_shown(&mut self, addr: Addr, key: &FeedKey, range: std::ops::Range<usize>) {
        if !key.recommends() {
            return;
        }
        self.ai_pages.retain(|k, _| self.store.feeds.contains_key(k));
        self.ai_pages.insert(key.clone(), addr);
        if !self.store.settings.hide_ai_channels {
            return;
        }
        let cards = self.store.cards(key);
        let own = self.store.feed(key).filter(|f| f.continue_row).map_or(0, |f| f.shelves[0].range.end);
        let end = range.end.min(cards.len());
        let ids: Vec<String> = cards[range.start.max(own).min(end)..end].iter().filter(|c| crate::ai_channels::needs_lookup(&c.item)).map(|c| c.item.id.clone()).collect();
        if ids.is_empty() {
            return;
        }
        let (done, key) = (self.done.clone(), key.clone());
        let _ = plx_base::task::spawn("ai channels", move || {
            let run = |part: &[String]| {
                for group in part.chunks(BRANDING_GROUP) {
                    if group.iter().filter(|id| crate::ai_channels::look_up(id)).count() > 0 {
                        done.lock().unwrap().push((addr, Work::AiChecked(key.clone())));
                        plx_machine::present::wake_from_worker();
                    }
                }
            };
            let run = &run;
            std::thread::scope(|sc| {
                for part in ids.chunks(ids.len().div_ceil(BRANDING_WORKERS)) {
                    if std::thread::Builder::new().name("ai-part".into()).spawn_scoped(sc, move || run(part)).is_err() {
                        run(part);
                    }
                }
            });
        });
    }

    /// The list came or changed, or "Hide AI channels" was switched on: the pages already loaded
    /// are checked against it.
    fn ai_list_changed(&mut self, out: &mut Vec<(Addr, YtMsg)>) {
        let pages: Vec<(FeedKey, Addr)> = self.ai_pages.iter().map(|(k, a)| (k.clone(), *a)).collect();
        for (key, addr) in pages {
            if self.store.feed(&key).is_none() {
                self.ai_pages.remove(&key);
                continue;
            }
            if self.store.drop_ai_cards(&key) {
                out.push((addr, YtMsg::Acted));
            }
            self.ai_shown(addr, &key, 0..usize::MAX);
        }
    }

    /// SponsorBlock is off for the playing video's channel.
    fn sb_excluded(&self) -> bool {
        let a = &self.player_view.author;
        !a.is_empty() && self.store.settings.sb_excluded_channels.iter().any(|c| c == a)
    }

    /// The extras the screens see: SponsorBlock segments only of the categories whose markers
    /// are shown (none for an excluded channel), the highlight point as a short mark.
    fn shown_extras(&mut self) -> Arc<crate::player::Extras> {
        let s = &self.store.settings;
        let dur = self.player_view.duration_ms;
        let key = (s.sb_marker_hidden.clone(), self.sb_excluded(), s.sponsorblock, dur / 1000);
        if let Some((src, k, out)) = &self.shown_extras {
            if Arc::ptr_eq(src, &self.raw_extras) && *k == key {
                return out.clone();
            }
        }
        let mut ex = (*self.raw_extras).clone();
        if key.1 || !key.2 {
            ex.segments.clear();
        } else {
            use yt_core::ext::sponsorblock::{ActionType, Category};
            ex.segments.retain(|seg| !key.0.iter().any(|c| c == seg.category.as_str()));
            for seg in ex.segments.iter_mut().filter(|seg| seg.category == Category::PoiHighlight && !seg.is_ranged()) {
                seg.action_type = ActionType::Skip;
                seg.end_ms = seg.start_ms + (dur / 300).max(1000);
            }
        }
        let out = Arc::new(ex);
        self.shown_extras = Some((self.raw_extras.clone(), key, out.clone()));
        out
    }

    /// Whether the playback of `video_id` goes to the watch history (and saves its position).
    fn history_for(&self, video_id: &str) -> bool {
        let s = &self.store.settings;
        let from_phone = self.phone_video.as_deref() == Some(video_id);
        let private = self.private_video.as_deref() == Some(video_id);
        s.watch_history != "off" && !(s.lounge_no_history && from_phone) && !private
    }

    /// "Subtitles per channel": applies the channel's remembered subtitles when its video starts,
    /// and remembers a change made while watching it.
    fn channel_subtitles(&mut self) {
        let (v, ch) = (&self.player_view.video_id, &self.player_view.channel_id);
        let watching = matches!(self.player_view.phase, Phase::Loading | Phase::Playing | Phase::Paused | Phase::Ended);
        if !self.store.settings.subtitles_per_channel || !watching || v.is_empty() || ch.is_empty() {
            return;
        }
        let s = &mut self.store.settings;
        let now = (s.subtitles, s.subtitle_language.clone());
        if self.subs_applied_for != *v {
            self.subs_applied_for = v.clone();
            match yt_core::memory::PlayerMemory::load().channel_subtitle.peek(ch).cloned() {
                Some(l) => {
                    self.subs_global.get_or_insert(now);
                    s.subtitles = !l.is_empty();
                    if !l.is_empty() {
                        s.subtitle_language = l;
                    }
                }
                None => {
                    if let Some((on, lang)) = self.subs_global.take() {
                        s.subtitles = on;
                        s.subtitle_language = lang;
                    }
                }
            }
            self.subs_seen = (s.subtitles, s.subtitle_language.clone());
        } else if now != self.subs_seen {
            // Changed while watching: this channel's from now on; the global one stays.
            self.subs_global.get_or_insert(self.subs_seen.clone());
            let mut m = yt_core::memory::PlayerMemory::load();
            m.set_channel_subtitle(ch, Some(if now.0 { now.1.as_str() } else { "" }));
            let _ = m.save();
            self.subs_seen = now;
        }
    }

    /// Leaving the player: the global subtitle state comes back.
    fn restore_global_subtitles(&mut self) {
        self.subs_applied_for.clear();
        if let Some((on, lang)) = self.subs_global.take() {
            self.store.settings.subtitles = on;
            self.store.settings.subtitle_language = lang;
            self.save_settings();
        }
    }

    /// A speed chosen by the user: the speed OK toggles to, and remembered per the setting.
    pub(crate) fn remember_speed(&mut self, r: f32) {
        let s = &mut self.store.settings;
        if !crate::playback_rules::is_normal(r) {
            s.toggle_speed = r;
        }
        use crate::playback_rules::SpeedMemory;
        match crate::playback_rules::remember_speed(s.remember_speed, &self.player_view.video_id, &self.player_view.author, r) {
            SpeedMemory::Nothing => {}
            SpeedMemory::Default(r) => s.speed = r,
            SpeedMemory::Video(v, r) => {
                let mut m = yt_core::memory::PlayerMemory::load();
                m.set_video_speed(&v, Some(r));
                let _ = m.save();
            }
            SpeedMemory::Channel(c, r) => {
                s.speed_by_channel.insert(c, r);
            }
        }
        self.save_settings();
    }

    /// OK during an "Ask" segment skips it. Returns true when it did.
    pub fn take_sb_offer(&mut self) -> bool {
        match self.sb_offer.take() {
            Some((to, _, _)) => {
                self.player.seek_to(to);
                true
            }
            None => false,
        }
    }

    /// None: the idle blank is off.
    pub fn idle_blank_ms(&self) -> Option<u32> {
        let secs = self.store.settings.idle_blank_secs;
        (secs > 0).then(|| secs.saturating_mul(1000))
    }

    pub fn playing(&self) -> bool {
        self.player_view.phase == Phase::Playing
    }

    /// The mini player comes up or goes, with what follows it everywhere: the view the screens
    /// read (this frame's already, for a page uncovered by the same BACK) and Search's keyboard.
    /// A press it took stays its own (`swallow_up`, `grab`): the release comes after it went.
    fn set_mini(&mut self, on: bool) {
        // The window goes with one of its edges held: the size it was dragged to is kept, as
        // when the edge is let go.
        if let Some(g) = self.mini.grab.filter(|_| !on) {
            if (g.corner, g.size) != (self.store.settings.mini_corner, self.store.settings.mini_size) {
                self.save_settings();
            }
        }
        self.mini.on = on;
        self.mini.focused = false;
        self.mini.first = false;
        self.mini.hover = false;
        self.mini.expanding = None;
        self.mini.ended_handled = false;
        if !on {
            self.away_paused = false;
            self.resume_late = None;
        }
        self.player_view.mini = on.then_some(self.mini.now);
        crate::textin::set_mini(on);
    }

    /// The player page left with BACK: its video goes on in the mini player, shrinking from the
    /// full screen into its corner. Where it cannot, it stops as it always did.
    fn minimize(&mut self) {
        let v = &self.player_view;
        let watching = matches!(v.phase, Phase::Playing | Phase::Paused) || (v.phase == Phase::Loading && self.played.as_deref() == Some(v.video_id.as_str()));
        let told_to_stop = std::mem::take(&mut self.leave_stops);
        if told_to_stop || !crate::mini::minimizes(self.store.settings.mini_player, crate::mini::available(), self.player.active(), watching) {
            self.stop_video();
            return;
        }
        crate::log("mini: on");
        // As when BACK stopped the video: where it is now is where it resumes, and what its
        // card shows, should the app be left before the window is closed.
        self.save_position();
        self.mini.now = crate::mini::FULL;
        self.mini.grab = None;
        self.mini.touched_ms = self.now_ms;
        self.mini.scrim = 0.0;
        self.mini.chrome = 0.0;
        self.mini.row = 0.0;
        self.mini.remind = 0.0;
        self.set_mini(true);
        // The viewer's BACK brought it up (the player's page asks for it on no other leaving):
        // the window has the keys for a few seconds, its buttons showing, and a second BACK
        // closes it. (The first one's release and repeats are no press, and close nothing.)
        let by_back = true;
        if crate::mini::starts_focused(by_back) {
            self.mini.focus_first(self.now_ms);
        }
        // That BACK is a key to the page's dimming, a phone's included.
        self.last_key_ms = crate::mini::key_clock_at_start(by_back, self.now_ms, self.last_key_ms);
        // No page is left to answer the queue's loads; they need no answer.
        self.queue_from = Some(MachineId::Nav);
    }

    /// A screen asks for `video_id` while the mini player is up. Its own video, still playing:
    /// the screen takes that playback over, growing back to the full screen (true: nothing is
    /// started). Anything else: the window's playback ends, its position saved, and the caller
    /// starts the video asked for, full screen at once.
    fn mini_adopts(&mut self, from: MachineId, video_id: &str) -> bool {
        let v = &self.player_view;
        let asked = self.pending_start.as_ref().is_some_and(|(p, _)| p == video_id) || self.pending_private.as_deref() == Some(video_id);
        let live = !matches!(v.phase, Phase::Idle | Phase::Ended | Phase::Failed(_));
        match crate::mini::on_play(self.mini.on, v.video_id == video_id, live, asked) {
            crate::mini::OnPlay::Fresh => false,
            crate::mini::OnPlay::Adopt => {
                crate::log("mini: adopt");
                self.set_mini(false);
                self.video_target = crate::mini::FULL;
                self.queue_from = Some(from);
                self.stopped_ms = None;
                true
            }
            crate::mini::OnPlay::Replace => {
                self.save_position();
                self.restore_global_subtitles();
                self.set_mini(false);
                self.video_target = crate::mini::FULL;
                self.video_now = crate::mini::FULL;
                false
            }
        }
    }

    /// The window of the video now in the player beside a comments or chat panel.
    fn beside_panel(&self) -> [f32; 4] {
        let s = self.player.status.lock().unwrap();
        crate::ui::beside_panel(s.width, s.height)
    }

    /// The picture is put where `video_now` says, if it is not there yet.
    fn place_video(&mut self) {
        let r = self.video_now.map(|v| v.round() as i32);
        if r != self.video_applied {
            self.video_applied = r;
            self.player.set_video_rect(if r == [0, 0, 1920, 1080] { None } else { Some(r) });
        }
    }

    /// The mini player's window was moved after this frame's `drain` (the pointer carries it):
    /// the picture and the view the screens read follow it now, not a frame behind the hole.
    pub fn mini_place(&mut self) {
        if !self.mini.on {
            return;
        }
        self.video_now = crate::preview::plane_rect(self.mini.now, plx_base::surface::viewport()).map(|v| v as f32);
        self.video_target = self.video_now;
        self.place_video();
        self.player_view.mini = Some(self.mini.now);
    }

    /// The app goes behind another one (or to the TV's home) with the mini player up: it may
    /// never come back, so where the video is now is remembered.
    pub fn mini_save(&mut self) {
        // A key held as the app left is let go where the app does not see it: its release is
        // not waited for any longer.
        self.mini.swallow_up = None;
        // Left again before the pause of the last time away was reported: it is still the app's
        // own, and still to be undone at the next return.
        if self.resume_late.take().is_some() {
            self.away_paused = true;
        }
        // (The full-screen player's too: the TV may end the app while it is behind another.)
        self.save_position();
        if self.mini.on {
            // Its clocks stand still behind another app: the keys go back to the page now.
            self.mini.goes_behind();
        }
    }

    /// Behind another app the playing video is paused (the frame loop says when). The pause is
    /// the app's own, undone when the mini player is back in front, unless it only repeats one
    /// of the viewer's that the player has not reported yet.
    pub fn pause_for_background(&mut self, now: u32) {
        self.player.pause();
        let ago = self.viewer_pause_ms.map(|t| now.wrapping_sub(t));
        if crate::mini::background_pause_is_own(ago, self.restart_paused.is_some()) {
            self.away_paused = true;
        }
    }

    /// `video_id` was stopped for a screen saver and waits for it to go ([`Self::screen_saver`]):
    /// its idle player is not a video the viewer left.
    pub fn saver_holds(&self, video_id: &str) -> bool {
        self.saver_released && self.player_view.video_id == video_id
    }

    /// The TV's screen saver (`crate::saver`), each frame. A saver that starts over a paused
    /// video gets the decoder: a paused pipeline keeps it, and a saver playing video (Glasshouse's)
    /// showed its clock on black. The video is unloaded where it is and comes back as after the
    /// TV took the decoder (`decoder_restart`, paused again) once the saver is gone (a key over the
    /// saver only closes it).
    /// True when the saver is gone (`crate::saver::video_back`): the frame loop starts the
    /// video again now.
    pub fn screen_saver(&mut self, starts: u32, showing: bool) -> bool {
        if starts != self.saver_starts && showing {
            self.saver_starts = starts;
            (self.saver_key_at, self.saver_back) = (None, false);
            let v = self.player_view.video_id.clone();
            if self.player_view.phase == Phase::Paused && !v.is_empty() && self.decoder_restart.is_none() {
                crate::log(&format!("screen saver: {v} lets the decoder go at {} ms, paused", self.player_view.position_ms));
                self.save_position();
                self.restart_here(&v);
                self.played = None;
                (self.restart_paused, self.restart_pause_at) = (Some(v.clone()), None);
                self.decoder_restart = Some((v, self.current_playlist.clone()));
                self.player.stop();
                self.saver_released = true;
            }
        }
        // Nothing waits, or it was started again meanwhile: nothing left to do.
        if self.decoder_restart.is_none() {
            (self.saver_released, self.saver_back, self.saver_gone_at, self.saver_key_at) = (false, false, None, None);
            return false;
        }
        // Gone already: held until the player is on top (its info page may cover it).
        if self.saver_back {
            return true;
        }
        // A decoder taken by something else waits for the viewer: a key over a saver counts.
        if !self.saver_released && self.saver_key_at.is_none() {
            return false;
        }
        let now = self.now_ms;
        let gone_ago = if showing {
            self.saver_gone_at = None;
            None
        } else {
            Some(now.wrapping_sub(*self.saver_gone_at.get_or_insert(now)))
        };
        if !crate::saver::video_back(gone_ago, self.saver_key_at.map(|t| now.wrapping_sub(t))) {
            return false;
        }
        (self.saver_back, self.saver_gone_at, self.saver_key_at) = (true, None, None);
        crate::log(if showing { "screen saver: still listed after a key; the video comes back" } else { "screen saver: gone; the video comes back" });
        true
    }

    /// A key while a screen saver shows: it closes the saver. Kept, as the TV may go on listing a
    /// saver that is gone (`crate::saver::video_back`).
    pub fn saver_key(&mut self) {
        if self.decoder_restart.is_some() {
            self.saver_key_at.get_or_insert(self.now_ms);
        }
    }

    /// `video_id` is about to start again where it is: a video played without history stays so,
    /// also when its player is idle meanwhile (stopped for a screen saver).
    /// One a phone started stays the phone's too.
    pub fn keep_origin(&mut self, video_id: &str) {
        if self.private_video.as_deref() == Some(video_id) {
            self.pending_private = Some(video_id.to_string());
        }
        if self.phone_video.as_deref() == Some(video_id) {
            self.pending_phone = Some(video_id.to_string());
        }
    }

    /// The phone's own queue (no playlist of YouTube's) becomes the play queue.
    pub fn phone_queue(&mut self, videos: Vec<String>) {
        self.set_queue(self.queue_from.unwrap_or(MachineId::Nav), crate::play_queue::PlayQueue::playlist(None, String::new(), videos));
    }

    /// The phone's Next (`next`) or Previous: the video to play, as the player's own buttons pick
    /// it; None, with a word about it, when there is none (or nothing plays).
    pub fn phone_step(&mut self, next: bool) -> Option<(String, Option<String>)> {
        use crate::next_up::EndAction;
        let current = self.player_view.video_id.clone();
        if !self.player.active() || current.is_empty() {
            return None;
        }
        if !next {
            let v = crate::screens::player::previous_video(&self.store, &self.player_view, &current);
            if v.is_none() {
                self.store.toast("This is the first video", self.now_ms);
            }
            return v;
        }
        match crate::screens::player::next_action(&self.store, &self.player_view, &current, self.now_ms) {
            EndAction::Queued(v) => {
                self.queue_resume(current);
                return Some((v, None));
            }
            EndAction::Go(v, pl) => return Some((v, pl)),
            EndAction::Shuffled(order, v, pl) => {
                self.set_queue_order(order);
                return Some((v, pl));
            }
            EndAction::Replay | EndAction::Stay | EndAction::Close => {}
        }
        // Not a playlist: the list the video was opened from.
        let v = self.store.play_queue.as_ref().filter(|q| !q.playlist && q.contains(&current)).and_then(|q| q.step(&current, 1, false).map(|v| (v.clone(), q.playlist_id.clone())));
        if v.is_none() {
            self.store.toast("This is the last video", self.now_ms);
        }
        v
    }

    /// Another video in the mini player's window.
    pub fn mini_play(&mut self, video_id: String, playlist: Option<String>) {
        self.stop_video();
        self.mini.ended_handled = false;
        crate::screens::player::note_played(&video_id);
        self.start_video(MachineId::Nav, video_id, playlist);
    }

    /// A page is about to cover the playing full-screen video: paused, not left playing unseen.
    pub fn pause_under_page(&mut self) {
        if !self.mini.on && self.player_view.phase == Phase::Playing {
            self.viewer_toggle_pause();
        }
    }

    /// The speed in force, or the one picked for a video still loading.
    pub fn speed_now(&self) -> f32 {
        self.pending_rate.unwrap_or(if self.player_view.rate > 0.0 { self.player_view.rate } else { 1.0 })
    }

    /// The viewer picked a speed: at once, or as soon as the video plays.
    pub fn set_speed(&mut self, rate: f32) {
        self.speed_picked = true;
        if matches!(self.player_view.phase, Phase::Playing | Phase::Paused) {
            self.pending_rate = None;
            self.player.set_rate(rate);
        } else {
            self.pending_rate = Some(rate);
        }
    }

    /// A first page that failed for the network is asked for again later; whether it will be.
    fn note_net_failure(&mut self, e: &str, append: bool, key: &FeedKey, to: MachineId) -> bool {
        if append || !crate::net::classify(e).is_some_and(crate::net::Problem::retries) {
            return false;
        }
        self.net_failed.retain(|(k, _)| k != key);
        self.net_failed.push((key.clone(), to));
        if self.net_failed.len() > NET_RETRY_PAGES {
            self.net_failed.remove(0);
        }
        true
    }

    /// An action YouTube did not take: the state shown for it goes back to what it was, unless it
    /// was changed again since.
    fn undo(&mut self, u: Undo) {
        fn back<V: PartialEq>(m: &mut std::collections::HashMap<String, V>, k: String, set: V, was: Option<V>) {
            if m.get(&k) == Some(&set) {
                match was {
                    Some(v) => m.insert(k, v),
                    None => m.remove(&k),
                };
            }
        }
        match u {
            Undo::Subscribed { id, set, was } => back(&mut self.store.subscribed, id, set, was),
            Undo::Rated { id, set, was } => back(&mut self.store.rated, id, set, was),
            Undo::Playlist { playlist_id, video_id, set } => {
                if let Some(o) = self.store.playlist_options.get_mut(&video_id).and_then(|l| l.iter_mut().find(|o| o.playlist_id == playlist_id)) {
                    if o.contains == set {
                        o.contains = !set;
                    }
                }
            }
            Undo::Bell { id, name, set, was, listed } => {
                if self.store.bell.get(&id) == Some(&set) {
                    if let Err(e) = yt_core::bell_channels::set(&id, &name, listed) {
                        crate::log(&format!("bell channels: {e:#}"));
                    }
                }
                back(&mut self.store.bell, id, set, was);
            }
        }
    }

    /// The viewer asked for a pause (`pause`) or for the video to play, by a key, a click or a
    /// phone: a pause is theirs from here on, not the app's for the background, and whatever
    /// the app still meant to play on by itself is left to them.
    fn viewer_asked(&mut self, pause: bool) {
        self.resume_late = None;
        if pause {
            self.away_paused = false;
            self.viewer_pause_ms = Some(self.now_ms);
        } else {
            self.viewer_pause_ms = None;
        }
    }

    /// Play / pause asked for by the viewer where no player page takes the key.
    pub fn viewer_toggle_pause(&mut self) {
        self.viewer_asked(self.player_view.phase != Phase::Paused);
        self.player.toggle_pause();
    }

    /// A phone's Pause or Play (`want_play`). A video waiting to start again after its decoder
    /// was taken back has no pipeline to tell: the restart is told how to come back.
    pub fn phone_pause(&mut self, want_play: bool) {
        let view = &self.player_view;
        // (Stopped for a screen saver its player is idle, not failed.)
        let over = matches!(view.phase, Phase::Failed(_)) || self.saver_released;
        let waiting = self.decoder_restart.as_ref().map(|(v, _)| v.clone()).filter(|v| crate::mini::phone_tells_restart(true, *v == view.video_id, over));
        if let Some(v) = waiting {
            // (A Play over the saver is the viewer wanting it to play once the saver is gone.)
            let paused = !(want_play && self.saver_released) && crate::mini::restart_paused_after(want_play, self.mini.on, self.restart_paused.is_some());
            (self.restart_paused, self.restart_pause_at) = (paused.then_some(v), None);
            self.viewer_asked(!want_play);
            self.viewer_pause_ms = None; // nothing plays that a pause could be on its way to
            return;
        }
        let paused = self.player_view.phase == Phase::Paused;
        if paused == want_play {
            self.viewer_asked(!want_play);
            self.player.toggle_pause();
        } else if !want_play {
            // A pause asked for from the phone is the viewer's own, also behind another app
            // that had it paused already: it is not undone when the app comes back.
            self.away_paused = false;
            self.resume_late = None;
        }
    }

    /// The app is in front again (`away`: it was behind another one, not just told so twice).
    /// With the mini player up, whatever the time away did to its window is undone: the picture
    /// is placed again (the compositor may have dropped the placement), a video the app itself
    /// paused for the background plays on (a window shows no paused state unless it is in use,
    /// and a paused picture may have gone black), and the window's frame shows for a moment, so
    /// a video the viewer had paused is seen to be paused. A decoder taken back meanwhile is
    /// the frame loop's to restart (`decoder_restart`).
    pub fn mini_return(&mut self, away: bool) {
        let away_paused = std::mem::take(&mut self.away_paused);
        if !self.mini.on || !away {
            return;
        }
        let paused = self.player_view.phase == Phase::Paused;
        let resume = crate::mini::resumes_on_return(true, away_paused, paused);
        // The restart of a video whose decoder was taken while the app had it paused plays too.
        if away_paused {
            (self.restart_paused, self.restart_pause_at) = (None, None);
        }
        // Its pause for the background not reported yet: it plays on once it is.
        let late = crate::mini::resumes_late(true, away_paused, self.player_view.phase == Phase::Playing);
        if late {
            self.resume_late = Some((self.player_view.video_id.clone(), self.now_ms));
        }
        let phase = match &self.player_view.phase {
            Phase::Playing if late => "playing, its pause on the way",
            Phase::Playing => "playing",
            Phase::Paused if resume => "paused for the background: playing on",
            Phase::Paused => "paused by the viewer",
            Phase::Ended => "ended",
            Phase::Failed(_) if self.decoder_restart.is_some() => "decoder taken: restarting",
            Phase::Failed(_) => "failed",
            _ => "loading",
        };
        crate::log(&format!("mini: back in front ({phase})"));
        self.video_applied = REPLACE;
        self.replace_at = Some(self.now_ms.wrapping_add(REPLACE_AFTER_MS));
        if resume {
            self.player.resume();
        }
        self.mini.touched_ms = self.now_ms;
        crate::ui::animating();
    }

    /// The mini player closes: its video stops, its position saved.
    pub fn mini_close(&mut self) {
        if !self.mini.on {
            return;
        }
        crate::log("mini: close");
        (self.restart_paused, self.restart_pause_at) = (None, None);
        self.stop_video();
        self.set_mini(false);
        // Not eased: the window is gone, and the next video's starts full screen.
        self.video_target = crate::mini::FULL;
        self.video_now = crate::mini::FULL;
    }

    /// The video of the player page starts again in that page (after the TV took its decoder):
    /// its title, info and controls stay up. A new player page in its place blanked them and
    /// loaded them all again before the picture was back.
    pub fn restart_in_page(&mut self, video_id: String, playlist: Option<String>) {
        let from = self.queue_from.unwrap_or(MachineId::Nav);
        self.keep_origin(&video_id);
        self.start_video(from, video_id, playlist);
    }

    /// The video in the mini player starts again (another engine, after an error or the decoder
    /// taken back; `pending_start` says where) and stays in the window.
    pub fn mini_restart(&mut self, video_id: String, playlist: Option<String>) {
        self.keep_origin(&video_id);
        self.stop_video();
        self.mini.ended_handled = false;
        self.start_video(MachineId::Nav, video_id, playlist);
    }

    /// Play / pause on the mini player; on a video that has ended, it plays again.
    pub fn mini_toggle_pause(&mut self) {
        self.mini.touched_ms = self.now_ms;
        self.viewer_play_pause();
    }

    /// Play / pause where no player page takes the key; a video that has ended plays again.
    pub fn viewer_play_pause(&mut self) {
        if self.player_view.phase == Phase::Ended && !self.player_view.video_id.is_empty() {
            let (video_id, playlist) = (self.player_view.video_id.clone(), self.current_playlist.clone());
            let from = if self.mini.on { MachineId::Nav } else { self.queue_from.unwrap_or(MachineId::Nav) };
            self.pending_start = Some((video_id.clone(), 0));
            self.start_video(from, video_id, playlist);
        } else {
            self.viewer_toggle_pause();
        }
    }

    /// The player page that takes the mini player's video back to the full screen (its Play is
    /// answered by adopting the playback). None while the next video is still being looked up
    /// and the player does not know what it plays.
    pub fn mini_expand_arg(&self) -> Option<YtArg> {
        let video_id = self.player_view.video_id.clone();
        (self.mini.on && !video_id.is_empty()).then(|| YtArg::Player { video_id, playlist: self.current_playlist.clone() })
    }

    /// The mini player's clocks, once per pass of the main loop: its window gives the keys back,
    /// the page under it dims (an idle page under a playing video would burn into an OLED
    /// panel) and its frame fades. A paused video does not keep a black page: it closes.
    pub fn mini_tick(&mut self, now: u32, dt_ms: f32) {
        if !self.mini.on {
            return;
        }
        let idle = now.wrapping_sub(self.last_key_ms);
        let black_after = self.idle_blank_ms().unwrap_or(300_000);
        let moving = crate::mini::tick(&mut self.mini, now, idle, black_after, dt_ms);
        if crate::mini::closes_paused(self.mini.scrim, idle, black_after, self.player_view.phase == Phase::Paused) {
            self.mini_close();
            crate::ui::animating();
            return;
        }
        // The play / pause button and the pause bars show what the player reports, which comes
        // some frames after the key that asked for it.
        let halted = matches!(self.player_view.phase, Phase::Paused | Phase::Ended);
        let turned = std::mem::replace(&mut self.mini.halted, halted) != halted;
        if moving || turned {
            crate::ui::animating();
        }
        // While the progress line shows it moves with the video: a frame a second for it.
        let line = crate::mini::line_alpha(self.mini.remind, self.mini.chrome, self.mini.black());
        if crate::mini::line_frame_due(line, self.playing(), now.wrapping_sub(self.mini.line_at)) {
            self.mini.line_at = now;
            crate::ui::animating();
        }
    }

    /// The end of the video in the mini player, which no player page is there to act on: the
    /// next one plays in the window, and where the player page would stay on the last picture
    /// or close, the window closes (no still frame is left in a corner).
    fn mini_ended(&mut self) {
        if !self.mini.on {
            return;
        }
        match &self.player_view.phase {
            Phase::Ended if !self.mini.ended_handled => {}
            // An error is retried once from where it stopped (`system_restart`); only one that
            // stays closes the window.
            Phase::Failed(_) if self.system_restart.is_none() && self.decoder_restart.is_none() => {
                self.mini_close();
                self.store.toast("Can't play this video", self.now_ms);
                return;
            }
            Phase::Ended | Phase::Failed(_) => return,
            _ => {
                self.mini.ended_handled = false; // seeking back from the end ends it again later
                return;
            }
        }
        self.mini.ended_handled = true;
        use crate::next_up::EndAction;
        let ended = self.player_view.video_id.clone();
        let (next, playlist) = match crate::screens::player::end_of_video(&self.store, &self.player_view, &ended, self.now_ms) {
            EndAction::Replay => {
                self.pending_start = Some((ended.clone(), 0));
                let playlist = self.current_playlist.clone();
                self.start_video(MachineId::Nav, ended, playlist);
                return;
            }
            EndAction::Queued(v) => {
                self.queue_resume(ended);
                (v, None)
            }
            EndAction::Go(v, pl) => (v, pl),
            EndAction::Shuffled(order, v, pl) => {
                self.set_queue_order(order);
                (v, pl)
            }
            EndAction::Stay | EndAction::Close => {
                self.mini_close();
                return;
            }
        };
        crate::log(&format!("mini: next {next}"));
        self.mini_play(next, playlist);
    }

    /// Starts `video_id` in the player (`from`: the machine its queue loads answer to).
    fn start_video(&mut self, from: MachineId, video_id: String, playlist: Option<String>) {
        crate::log(&format!("play {video_id} (playlist {playlist:?})"));
        self.leave_stops = false;
        self.queue_from = Some(from);
        self.stopped_ms = None;
        // The playlist panel of this playback is looked at afresh (the same video may come
        // back with its playlist after the queue ended).
        self.queue_panel_for.clear();
        // A playlist video plays again: a "Play next" video that cut in is over.
        if let Some(q) = self.store.play_queue.as_mut().filter(|q| q.contains(&video_id)) {
            q.resume_after = None;
        }
        // One pipeline at a time: a card's preview is unloaded before the player loads.
        crate::preview::stop();
        // A queued video leaves "Play next" once it plays, however it was started.
        let queued = self.store.play_next.len();
        self.store.play_next.retain(|v| v.video_id != video_id);
        if self.store.play_next.len() != queued {
            self.play_next_changed();
        }
        // Without history: asked for this video, or the same playback starting again
        // (repeat, another audio track).
        let again = self.player_view.video_id == video_id && self.player_view.phase != Phase::Idle;
        if self.pending_private.take().as_deref() == Some(video_id.as_str()) {
            self.private_video = Some(video_id.clone());
        } else if !again {
            self.private_video = None;
        }
        // Started by a phone: only what the phone asked for, not the same video opened later here.
        if self.pending_phone.take().as_deref() == Some(video_id.as_str()) {
            self.phone_video = Some(video_id.clone());
        } else if !again {
            self.phone_video = None;
        }
        self.speed_picked = false;
        let audio_only = self.audio_only_pick.unwrap_or(self.store.settings.audio_only);
        self.audio_only_video = audio_only.then(|| video_id.clone());
        let s = &self.store.settings;
        let audio_track = self.audio_choice.as_ref().filter(|(v, _)| *v == video_id).map(|(_, t)| t.clone());
        let audio_language = (!s.audio_language.is_empty()).then(|| s.audio_language.clone());
        // A quality the connection could not carry for this video stays off (until another
        // video plays).
        let cap = self.quality_cap.as_ref().filter(|(v, _)| *v == video_id).map_or(u32::MAX, |(_, h)| *h);
        if cap == u32::MAX {
            self.quality_cap = None;
        }
        // A quality chosen for this video in the player's menu stands in for the setting.
        let pick = self.quality_pick.as_ref().filter(|(v, _)| *v == video_id).map(|(_, h)| *h);
        if pick.is_none() {
            self.quality_pick = None;
        }
        let max_height = pick.unwrap_or(s.max_height as u32).min(cap);
        let prefs = yt_core::streams::Prefs { min_height: (s.min_height as u64).min(max_height as u64), max_height: max_height as u64, codec: "avc1", audio_track, audio_language, audio_only };
        let extras = crate::player::ExtrasPrefs {
            subtitles: s.subtitles,
            language: s.subtitle_language.clone(),
            auto_translate: s.subtitle_auto_translate,
            sponsorblock: s.sponsorblock,
            // Categories acted on, and those whose markers are shown.
            categories: yt_core::ext::sponsorblock::Category::ALL
                .iter()
                .filter(|c| sb_action(s, c) != crate::settings::SbAction::Off || (s.sb_markers && !s.sb_marker_hidden.iter().any(|h| h == c.as_str())))
                .cloned()
                .collect(),
            dislikes: s.return_dislikes,
            hide_ai: s.hide_ai_channels,
            channel_subtitles: s.subtitles_per_channel,
            history: self.history_for(&video_id),
            playlist: playlist.clone(),
        };
        self.sb = yt_core::ext::sponsorblock::SkipTracker::new(!s.sb_skip_once);
        self.sb.min_duration_ms = s.sb_min_segment_ms as u64;
        self.sb_ask = yt_core::ext::sponsorblock::SkipTracker::new(!s.sb_skip_once);
        self.sb_ask.min_duration_ms = s.sb_min_segment_ms as u64;
        self.sb_offer = None;
        self.highlight_for.clear();
        let memory = yt_core::memory::PlayerMemory::load();
        let channel = self.store.card_channel(&video_id);
        // Without a card (the autoplay pick, a phone's video) the channel's speed is
        // applied once the video's channel is known (`late_channel_speed`).
        self.channel_speed_for = if channel.is_some() { video_id.clone() } else { String::new() };
        let reload = self.restart_rate.take().filter(|(v, _)| *v == video_id).map(|(_, r)| r);
        if reload.is_some() {
            self.channel_speed_for = video_id.clone(); // it keeps its speed
        }
        let speed = crate::playback_rules::start_speed(s.remember_speed, s.speed, channel.as_deref(), &s.speed_by_channel, memory.video_speed.peek(&video_id).copied(), reload);
        self.pending_rate = (!crate::playback_rules::is_normal(speed)).then_some(speed);
        self.current_playlist = playlist.clone();
        // Resume: not for short videos (under 5 minutes) or live streams unless allowed.
        let stored = memory.positions.peek(&video_id).map(|p| (p.secs, p.duration, p.done));
        let rules = crate::playback_rules::Resume { enabled: s.resume_playback, short_videos: s.resume_short_videos, live: s.resume_live };
        let asked = self.pending_start.take().filter(|(v, _)| *v == video_id).map(|(_, ms)| ms);
        let card_secs = self.store.card_duration_ms(&video_id).map(|ms| ms / 1000);
        let start = crate::playback_rules::resume_start(rules, asked, stored, card_secs, self.store.card_is_live(&video_id), self.store.resume_point(&video_id));
        #[cfg(not(windows))]
        {
            let codec = match s.codec {
                crate::settings::Codec::Avc => crate::feed::VideoCodec::H264,
                crate::settings::Codec::Vp9 => crate::feed::VideoCodec::Vp9,
                crate::settings::Codec::Av1 => crate::feed::VideoCodec::Av1,
            };
            let mut fp = crate::feed::Prefs::new(max_height, codec);
            fp.allow_hdr = s.hdr;
            fp.keep_live = s.keep_live;
            fp.audio_only = audio_only;
            fp.audio_track = prefs.audio_track.clone();
            fp.audio_language = prefs.audio_language.clone();
            self.player.feed_prefs = Some(fp);
            // A speed other than 1x on a TV whose engine B refused one: the system player.
            let speed_on_system = self.feed_no_rate && (speed - 1.0).abs() > 0.01;
            self.player.prefer_feed = s.engine == "auto" && !speed_on_system;
            self.player.speed_on_system = speed_on_system;
            self.player.same_volume = s.same_volume;
        }
        self.player.start(video_id, self.session.clone(), prefs, extras, start);
        // The new session's window is full screen: a rect in force (comments beside the video) is
        // placed again on the next frame.
        self.video_applied = [0, 0, 1920, 1080];
        self.place_on_play = true;
        self.viewer_pause_ms = None;
        self.resume_late = None;
    }

    /// The video starts again in place (another quality or audio track, a retry): from where it
    /// is, at the speed it plays at, whatever the speed settings remember.
    fn restart_here(&mut self, video_id: &str) {
        // (The app may be closed before it plays again.)
        self.save_position();
        let v = &self.player_view;
        self.pending_start = Some((video_id.to_string(), v.position_ms));
        let rate = self.pending_rate.unwrap_or(v.rate);
        self.restart_rate = (rate > 0.0).then(|| (video_id.to_string(), rate));
        self.restart_zoom = (v.zoom != Default::default()).then(|| (video_id.to_string(), v.zoom));
    }

    /// Remembers where the playing video is, for resuming it and for its card's progress.
    fn save_position(&mut self) {
        if restoring() {
            return;
        }
        let v = &self.player_view;
        // Only a video that really played reports where it is (a BACK while resolving would
        // otherwise store 0 over the resume point).
        // An engine B seek (Loading meanwhile) still counts as played; a resume seek still
        // on its way on engine A does not (its position is the start's 0:00).
        let played = (matches!(v.phase, crate::player::Phase::Playing | crate::player::Phase::Paused | crate::player::Phase::Ended)
            || self.played.as_deref() == Some(v.video_id.as_str()))
            && !self.player.status.lock().unwrap().start_seek_pending();
        if crate::playback_rules::keeps_position(&v.video_id, v.duration_ms, played, v.live, self.store.settings.resume_live, self.history_for(&v.video_id)) {
            let mut m = yt_core::memory::PlayerMemory::load();
            if v.live && v.live_edge_ms > 0 {
                // A live stream (its time, no length): only a place clearly behind live is one to
                // come back to. Left at live, an older place is forgotten.
                match crate::playback_rules::live_place(v.position_ms, v.live_edge_ms) {
                    Some(secs) => m.set_position(&v.video_id, secs, 0),
                    None if m.position(&v.video_id).is_some_and(|s| s > 0) => m.set_position(&v.video_id, 0, 0),
                    None => return,
                }
                let _ = m.save();
                self.store.resume = m;
                return;
            }
            m.set_position(&v.video_id, v.position_ms / 1000, v.duration_ms / 1000);
            // Its card, for "Continue watching": the one it was started from, or one
            // made from what the player knows (an autoplay pick, a phone's video).
            let card = self.store.feeds.values().flat_map(|f| f.cards.iter()).find(|c| c.video_id() == Some(v.video_id.as_str())).map(|c| c.item.clone());
            m.remember_video(&card.unwrap_or_else(|| player_card(v)));
            let _ = m.save();
            // Cards show how far it was watched, and Home's row has it first.
            self.store.resume = m;
            self.store.refresh_local_progress(Some(&v.video_id));
        }
    }

    /// Ends the playback, its position saved.
    pub fn stop_video(&mut self) {
        // Left while it was stopped for a screen saver: it does not come back.
        if self.saver_released && self.decoder_restart.is_some() {
            self.saver_released = false;
            (self.decoder_restart, self.restart_paused, self.restart_pause_at) = (None, None, None);
        }
        self.save_position();
        self.player.stop();
        self.restore_global_subtitles();
        // The next video starts within a moment; if none does, the viewer left the player.
        self.stopped_ms = Some(self.now_ms);
    }

    /// The playlist goes on from `video` once the "Play next" videos are done.
    fn queue_resume(&mut self, video: String) {
        if let Some(q) = self.store.play_queue.as_mut().filter(|q| q.contains(&video)) {
            q.resume_after = Some(video);
        }
    }

    /// The queue's play order becomes `order` (a shuffle started or went round again).
    fn set_queue_order(&mut self, order: Vec<usize>) {
        let (v, seed) = (self.player_view.video_id.clone(), crate::play_queue::seed(self.now_ms));
        if let Some(q) = &mut self.store.play_queue {
            q.set_order(order, &v, seed);
        }
    }
}

/// The configured action for a SponsorBlock category.
pub fn sb_action(s: &Settings, c: &yt_core::ext::sponsorblock::Category) -> crate::settings::SbAction {
    use crate::settings::SbAction;
    use yt_core::ext::sponsorblock::Category as C;
    match c {
        C::Sponsor => s.sb_sponsor,
        C::Intro => s.sb_intro,
        C::Outro => s.sb_outro,
        C::Interaction => s.sb_interaction,
        C::SelfPromo => s.sb_selfpromo,
        C::MusicOfftopic => s.sb_music_offtopic,
        C::Preview => s.sb_preview,
        C::Filler => s.sb_filler,
        C::PoiHighlight => s.sb_highlight,
        _ => SbAction::Off,
    }
}

/// Worker: performs a user action; returns the message to show and whether the account in use
/// changed. `failed`: YouTube did not take it.
fn run_action(session: &Mutex<Option<yt_core::session::Session>>, a: &UserAction, failed: &mut bool) -> (String, bool) {
    use yt_core::actions::Rating;
    let r = match a {
        UserAction::Rate(v, rating) => with_session(session, |s| s.rate(v, *rating)).map(|_| {
            match rating {
                Rating::Like => "Liked",
                Rating::Dislike => "Disliked",
                Rating::None => "Rating removed",
            }
            .to_string()
        }),
        UserAction::Subscribe { channel_id, subscribe } => with_session(session, |s| {
            let info = s.subscribe_info(channel_id).ok().flatten();
            if *subscribe {
                s.subscribe(channel_id, info.as_ref().and_then(|i| i.subscribe_params.as_deref()))?;
                Ok("Subscribed".to_string())
            } else {
                s.unsubscribe(channel_id, info.as_ref().and_then(|i| i.unsubscribe_params.as_deref()))?;
                Ok("Unsubscribed".to_string())
            }
        }),
        UserAction::Bell { channel_id, name, on, options } => {
            // The local list changed already (at once, in `apply`); YouTube's bell follows when
            // it can. If it cannot, the list still works, so the result is the same message.
            let r = with_session(session, |s| {
                if !s.signed_in() {
                    return Ok(());
                }
                let fresh = s.subscribe_info(channel_id).ok().flatten().map(|i| i.notifications).filter(|n| !n.is_empty());
                match yt_core::bell_channels::option_for(fresh.as_deref().unwrap_or(options), *on) {
                    Some(o) => s.set_notifications(&o.params),
                    None => Ok(()),
                }
            });
            if let Err(e) = r {
                crate::log(&format!("notification bell on YouTube: {e:#}"));
            }
            let msg = if *on { "You will see new videos from {} in Notifications" } else { "New videos from {} will no longer be in Notifications" };
            Ok(crate::i18n::tr(msg).replace("{}", name))
        }
        UserAction::BellChoice { channel_id, state, label, options, .. } => with_session(session, |s| {
            // The channel page's options are the freshest; the video page's are the fallback.
            let fresh = s.subscribe_info(channel_id).ok().flatten().map(|i| i.notifications).filter(|n| !n.is_empty());
            let options = fresh.as_deref().unwrap_or(options);
            let o = options.iter().find(|o| o.state == *state).ok_or_else(|| anyhow::anyhow!("no such notification choice"))?;
            s.set_notifications(&o.params)?;
            Ok(crate::i18n::tr("Notifications: {}").replace("{}", crate::i18n::tr(label)))
        }),
        UserAction::WatchLater(v) => with_session(session, |s| s.watch_later_add(v)).map(|_| "Saved to Watch later".to_string()),
        UserAction::Playlist { playlist_id, video_id, add } => with_session(session, |s| {
            if *add {
                s.add_to_playlist(playlist_id, video_id).map(|_| "Added to playlist".to_string())
            } else {
                s.remove_from_playlist(playlist_id, video_id).map(|_| "Removed from playlist".to_string())
            }
        }),
        UserAction::NewPlaylist { title, video_id } => with_session(session, |s| {
            s.create_playlist(title, yt_core::actions::Privacy::Private, &[video_id.as_str()])
                .map(|_| crate::i18n::tr("Created playlist \u{201C}{}\u{201D}").replace("{}", title))
        }),
        UserAction::CopyToYouTube { title, video_ids } => {
            // The playlist is made with the first videos, the others are added in batches.
            const BATCH: usize = 50;
            let r = with_session(session, |s| {
                let ids: Vec<&str> = video_ids.iter().map(String::as_str).collect();
                let first = &ids[..ids.len().min(BATCH)];
                let pl = s.create_playlist(title, yt_core::actions::Privacy::Private, first)?;
                for chunk in ids[first.len()..].chunks(BATCH) {
                    s.add_many_to_playlist(&pl, chunk)?;
                }
                Ok(())
            });
            return match r {
                Ok(()) => (crate::i18n::tr("Copied to YouTube: \u{201C}{}\u{201D}").replace("{}", title), false),
                Err(e) => {
                    crate::log(&format!("copy to YouTube: {e:#}"));
                    (crate::i18n::tr("Couldn't copy the playlist to YouTube").to_string(), false)
                }
            };
        }
        // Read by its own worker (see `YtFx::Act` in `app_fx`).
        UserAction::CopyToTv { .. } => Ok(String::new()),
        UserAction::Menu(m) => with_session(session, |s| s.run_menu_action(m)).map(|ok| if ok { "Done".to_string() } else { "Not available".to_string() }),
        UserAction::AddToGroup { group_id, channel_id, title, icon } => (|| {
            use yt_core::channel_groups::{ChannelRef, Store};
            let _one = GROUPS.lock().unwrap_or_else(|e| e.into_inner());
            let mut st = Store::load();
            let gid = match group_id {
                Some(g) => g.clone(),
                None => st.create(title),
            };
            let mut c = ChannelRef::new(channel_id.clone());
            c.title = Some(title.clone()).filter(|t| !t.is_empty()).map(Into::into).unwrap_or_default();
            c.icon = icon.clone();
            st.add_channel(&gid, c);
            st.save()?;
            Ok::<_, anyhow::Error>("Added to group".to_string())
        })(),
        UserAction::RemoveGroup(id) => (|| {
            let _one = GROUPS.lock().unwrap_or_else(|e| e.into_inner());
            let mut st = yt_core::channel_groups::Store::load();
            st.remove(id);
            st.save()?;
            Ok::<_, anyhow::Error>("Group removed".to_string())
        })(),
        UserAction::RenameGroup(id, title) => (|| {
            let _one = GROUPS.lock().unwrap_or_else(|e| e.into_inner());
            let mut st = yt_core::channel_groups::Store::load();
            st.rename(id, title);
            st.save()?;
            Ok::<_, anyhow::Error>(crate::i18n::tr("Renamed to \u{201C}{}\u{201D}").replace("{}", title))
        })(),
        UserAction::ImportGroups => (|| {
            // The files first: a USB drive may be slow, and the groups are held only to add to.
            let mut found = Vec::new();
            for dir in yt_core::backup::usb_dirs() {
                for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                    let p = e.path();
                    if p.extension().is_some_and(|x| x == "json" || x == "txt") {
                        if let Ok((_, gs)) = yt_core::channel_groups::import_file(&p) {
                            found.push(gs);
                        }
                    }
                }
            }
            let files = found.len();
            let (mut groups, mut chans) = (0, 0);
            if files > 0 {
                let _one = GROUPS.lock().unwrap_or_else(|e| e.into_inner());
                let mut st = yt_core::channel_groups::Store::load();
                for gs in found {
                    let (g, c) = st.merge(gs);
                    groups += g;
                    chans += c;
                }
                st.save()?;
            }
            Ok::<_, anyhow::Error>(if files == 0 {
                "No NewPipe / Grayjay / PocketTube export found on USB".to_string()
            } else {
                format!("Imported {groups} groups, {chans} channels")
            })
        })(),
        UserAction::Backup => (|| {
            let dir = yt_core::backup::usb_dirs().into_iter().next().unwrap_or_else(|| yt_core::paths::data_file("backups"));
            std::fs::create_dir_all(&dir)?;
            let path = yt_core::backup::auto_backup(&dir, 5, Default::default())?;
            Ok::<_, anyhow::Error>(crate::i18n::tr("Backed up to {}").replace("{}", &path.display().to_string()))
        })(),
        UserAction::Restore => (|| {
            let mut dirs = yt_core::backup::usb_dirs();
            dirs.push(yt_core::paths::data_file("backups"));
            // The newest that reads back, whichever drive it is on.
            let (latest, bundle) = yt_core::backup::latest_backup(&dirs).ok_or_else(|| anyhow::anyhow!("no backup found"))?;
            let r = yt_core::backup::restore(&bundle, Default::default())?;
            Ok::<_, anyhow::Error>(crate::i18n::tr("Restored {} files from {} (restart the app)").replacen("{}", &r.restored.len().to_string(), 1).replacen("{}", &latest.name, 1))
        })(),
        UserAction::ClearSearchHistory => yt_core::search_history::clear().map(|_| "Search history cleared".to_string()),
        UserAction::SwitchAccount(id) => {
            return match yt_core::accounts::switch(id) {
                Ok(()) => ("Switched account".into(), true),
                Err(e) => {
                    crate::log(&format!("accounts: switch: {e:#}"));
                    ("That didn't work, try again".into(), false)
                }
            }
        }
        UserAction::UseAsGuest => {
            return match yt_core::accounts::use_as_guest() {
                Ok(()) => ("Watching as a guest".into(), true),
                Err(e) => {
                    crate::log(&format!("accounts: switch: {e:#}"));
                    ("That didn't work, try again".into(), false)
                }
            }
        }
        UserAction::RemoveAccount(id) => {
            // Another one than the account in use: nothing on screen is its.
            let in_use = yt_core::accounts::current().ok().flatten().is_none_or(|c| c.id == *id);
            return match yt_core::accounts::remove(id) {
                Ok(_) => ("Account removed".into(), in_use),
                Err(e) => (crate::i18n::tr("Couldn't remove: {}").replace("{}", &e.to_string()), false),
            }
        }
    };
    match r {
        Ok(m) => (m, false),
        Err(e) => {
            *failed = true;
            // The action's kind only: its fields can be long (bell choices, playlists).
            let dbg = format!("{a:?}");
            let kind = dbg.split(|c: char| !c.is_alphanumeric()).next().unwrap_or_default();
            crate::log(&format!("action {kind}: {e:#}"));
            let msg = crate::net::classify(&format!("{e:#}")).map_or("That didn't work, try again", crate::net::Problem::title);
            (msg.into(), false)
        }
    }
}

/// "{} videos" in the interface language ("1 video" for one).
pub fn video_count(n: usize) -> String {
    if n == 1 {
        crate::i18n::tr("1 video").to_string()
    } else {
        crate::i18n::tr("{} videos").replace("{}", &n.to_string())
    }
}

/// One change of the channel groups' file at a time: two at once each read it before the other
/// wrote, and one of them was lost.
static GROUPS: Mutex<()> = Mutex::new(());

/// A backup is being written over the app's files: nothing the app still holds in memory is
/// saved over it until it is read again (`AppRig::reload_restored`).
static RESTORING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn restoring() -> bool {
    RESTORING.load(std::sync::atomic::Ordering::SeqCst)
}

/// What an action that failed has to put back ([`AppRig::undo`]): what it had set, and what was
/// there before.
enum Undo {
    Subscribed { id: String, set: bool, was: Option<bool> },
    Rated { id: String, set: yt_core::watch::LikeStatus, was: Option<yt_core::watch::LikeStatus> },
    Playlist { playlist_id: String, video_id: String, set: bool },
    /// `listed`: the channel was in the Notifications section's list.
    Bell { id: String, name: String, set: String, was: Option<String>, listed: bool },
}

/// Saves the playlists on this TV off the main thread. Saves may finish out of order: an older
/// copy never overwrites a newer one.
fn save_local(st: yt_core::local_playlists::Store) {
    if restoring() {
        return;
    }
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    static WRITTEN: Mutex<u64> = Mutex::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    let job = move || {
        let mut w = WRITTEN.lock().unwrap();
        if *w < n {
            if let Err(e) = st.save() {
                crate::log(&format!("playlists on this TV: saving failed: {e:#}"));
            }
            *w = n;
        }
    };
    if plx_base::task::spawn("local-save", job).is_none() {
        crate::log("playlists on this TV: could not start the saving thread");
    }
}

/// Keeps the "Play next" queue for the next run (an empty queue forgets it), off the main thread
/// and newest copy last, like [`save_local`].
fn save_queue(q: Vec<yt_core::local_playlists::Video>) {
    if restoring() {
        return;
    }
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    static WRITTEN: Mutex<u64> = Mutex::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    let _ = plx_base::task::spawn("queue-save", move || {
        let mut w = WRITTEN.lock().unwrap();
        if *w < n {
            if let Err(e) = yt_core::local_playlists::save_queue(&q) {
                crate::log(&format!("play next: saving failed: {e:#}"));
            }
            *w = n;
        }
    });
}

/// Worker: every video of a YouTube playlist (browse id "VL..."), up to the size of a playlist on
/// this TV.
fn playlist_videos(s: &mut yt_core::session::Session, browse_id: &str) -> anyhow::Result<Vec<yt_core::local_playlists::Video>> {
    use yt_core::local_playlists::{Video, MAX_ITEMS};
    use yt_core::model::ItemKind;
    let mut out: Vec<Video> = Vec::new();
    // (A playlist's own page stops at 15 videos: the rest comes through the playlist panel.)
    let mut page = match browse_id.strip_prefix("VL") {
        Some(id) => s.playlist_page(id)?,
        None => s.browse(browse_id, None)?,
    };
    // A bound on the pages read, should YouTube keep answering with more.
    for _ in 0..200 {
        let mut shelf_token = None;
        for sh in &page.shelves {
            for it in sh.items.iter().filter(|it| matches!(it.kind, ItemKind::Video | ItemKind::Short | ItemKind::Live) && !it.id.is_empty()) {
                if out.len() < MAX_ITEMS && !out.iter().any(|v| v.video_id == it.id) {
                    out.push(Video {
                        video_id: it.id.clone(),
                        title: it.title.clone(),
                        channel: it.channel.clone().or_else(|| it.lines.first().cloned()).unwrap_or_default(),
                        duration_secs: it.badge.as_deref().and_then(crate::store::parse_duration).map_or(0, |ms| ms / 1000),
                        thumbnail: it.thumbnail.clone(),
                    });
                }
            }
            shelf_token = sh.continuation.clone().or(shelf_token);
        }
        if out.len() >= MAX_ITEMS {
            break;
        }
        page = match (page.continuation.clone(), shelf_token) {
            (Some(c), _) if yt_core::playlist::is_panel_token(&c) => s.playlist_page_more(&c)?,
            (Some(c), _) => s.more("browse", &c)?,
            (None, Some(t)) => {
                let (items, next) = s.shelf_more("browse", &t)?;
                yt_core::model::Page {
                    shelves: vec![yt_core::model::Shelf { items, continuation: next.filter(|n| *n != t), ..Default::default() }],
                    ..Default::default()
                }
            }
            (None, None) => break,
        };
    }
    Ok(out)
}

/// Worker: the shared signed-in session, created on first use.
pub fn with_session<T>(
    session: &Mutex<Option<yt_core::session::Session>>,
    f: impl FnOnce(&mut yt_core::session::Session) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let mut g = session.lock().unwrap();
    take_reset(&mut g);
    if g.is_none() {
        *g = Some(yt_core::session::Session::new()?);
    }
    f(g.as_mut().unwrap())
}

/// Another account / signed out: the shared session is dropped by its next user. The main thread
/// never takes the session lock itself, since workers hold it across network calls.
static SESSION_RESET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn reset_session() {
    SESSION_RESET.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// With the session lock held: applies a pending [`reset_session`].
pub fn take_reset(g: &mut Option<yt_core::session::Session>) {
    if SESSION_RESET.swap(false, std::sync::atomic::Ordering::SeqCst) {
        *g = None;
    }
}

/// The channels subscribed to on this TV (#68), then those of the local channel groups, each
/// once, as the Channels section lists a signed-in viewer's subscriptions: for browsing them one
/// by one without an account (#45).
fn group_channels_page() -> yt_core::model::Page {
    use yt_core::model::{Endpoint, Page, Tab};
    let st = yt_core::channel_groups::Store::load();
    let subs = yt_core::local_subs::channels();
    let mut seen = std::collections::HashSet::new();
    let tabs = subs
        .iter()
        .chain(st.groups.iter().flat_map(|g| g.channels.iter()))
        .filter(|c| seen.insert(c.id.clone()))
        .map(|c| Tab {
            title: if c.title.trim().is_empty() { c.id.clone() } else { c.title.clone() },
            thumbnail: c.icon.clone(),
            selected: false,
            endpoint: Some(Endpoint::Browse { browse_id: c.id.clone(), params: None }),
        })
        .collect();
    Page { tabs, ..Default::default() }
}

/// Signed out, History: the videos played on this TV, most recent first (#69).
fn local_history() -> yt_core::model::Page {
    let items = yt_core::memory::PlayerMemory::load().history();
    if items.is_empty() {
        return Default::default();
    }
    yt_core::model::Page { shelves: vec![yt_core::model::Shelf { items, ..Default::default() }], ..Default::default() }
}

/// Where the last Home of a viewer without an account is kept, the `little` one's apart.
fn kept_home_path(little: bool) -> std::path::PathBuf {
    yt_core::paths::data_file(if little { "home_page_little.json" } else { "home_page.json" })
}

fn kept_home(little: bool) -> Option<yt_core::model::Page> {
    serde_json::from_slice(&std::fs::read(kept_home_path(little)).ok()?).ok()
}

/// Keeps Home for the next start: its cards only (tokens and card menus go stale).
/// Not when the other child took over while it loaded: it may be of both.
fn keep_home(page: &yt_core::model::Page, little: bool) {
    if page.item_count() == 0 || yt_core::memory::little() != little {
        return;
    }
    let mut kept = yt_core::model::Page { shelves: page.shelves.clone(), ..Default::default() };
    for s in kept.shelves.iter_mut() {
        s.continuation = None;
        for it in s.items.iter_mut() {
            it.menu.clear();
        }
    }
    let saved = serde_json::to_vec(&kept).map_err(anyhow::Error::from).and_then(|b| yt_core::fsutil::write_atomic(&kept_home_path(little), &b));
    if let Err(e) = saved {
        crate::log(&format!("home: not kept for the next start: {e:#}"));
    }
}

/// How many of the videos watched last Home's "Similar" row is made from, and its length.
const SIMILAR_FROM: usize = 3;
const SIMILAR_MAX: usize = 24;

/// One row out of several lists of suggestions: the first of each, then the second of each...;
/// every video once, without those in `skip`.
fn mixed(lists: &[Vec<yt_core::model::Item>], skip: &std::collections::HashSet<String>) -> Vec<yt_core::model::Item> {
    let mut out: Vec<yt_core::model::Item> = Vec::new();
    for i in 0..lists.iter().map(Vec::len).max().unwrap_or(0) {
        for it in lists.iter().filter_map(|l| l.get(i)) {
            if out.len() < SIMILAR_MAX && it.kind == yt_core::model::ItemKind::Video && !skip.contains(&it.id) && !out.iter().any(|o| o.id == it.id) {
                out.push(it.clone());
            }
        }
    }
    out
}

/// How many of the last searches get a row on Home, and its length.
const SEARCHED_ROWS: usize = 3;
const SEARCHED_MAX: usize = 20;

/// A row for each of the last searches with what it finds now: a favourite topic, searched once,
/// stays on Home.
fn searched_rows(session: &Mutex<Option<yt_core::session::Session>>) -> Vec<yt_core::model::Shelf> {
    use yt_core::model::{ItemKind, Shelf};
    let mut rows = Vec::new();
    for q in yt_core::search_history::SearchHistory::load().list().iter().take(SEARCHED_ROWS) {
        match with_session(session, |s| s.search(q, None)) {
            Ok(p) => {
                let videos = p.shelves.into_iter().flat_map(|s| s.items).filter(|it| it.kind == ItemKind::Video);
                rows.push(Shelf { title: q.clone(), items: videos.take(SEARCHED_MAX).collect(), ..Default::default() });
            }
            // (Not the words: what was searched does not belong in the log.)
            Err(e) => crate::log(&format!("home: a search row: {e:#}")),
        }
    }
    rows.retain(|r| !r.items.is_empty());
    rows
}

/// The channels subscribed to on this TV, then those of the videos watched last.
fn channels_row(watched: Vec<yt_core::channel_groups::ChannelRef>) -> yt_core::model::Shelf {
    use yt_core::model::{Endpoint, Item, ItemKind, Shelf};
    let mut seen = std::collections::HashSet::new();
    let items = yt_core::local_subs::channels()
        .into_iter()
        .chain(watched)
        .filter(|c| c.id.starts_with("UC") && !c.title.trim().is_empty() && seen.insert(c.id.clone()))
        .map(|c| Item {
            kind: ItemKind::Channel,
            title: c.title,
            thumbnail: c.icon,
            endpoint: Some(Endpoint::Browse { browse_id: c.id.clone(), params: None }),
            id: c.id,
            ..Default::default()
        })
        .collect();
    Shelf { title: crate::store::CHANNELS_WATCHED.into(), items, ..Default::default() }
}

/// The little one's Home: the topics searched on it, then YouTube Kids' page for preschoolers.
fn little_home(session: &Mutex<Option<yt_core::session::Session>>, http: &reqwest::blocking::Client) -> anyhow::Result<yt_core::model::Page> {
    let mut page = yt_core::kids::home(http, true)?;
    page.shelves.splice(0..0, searched_rows(session));
    keep_home(&page, true);
    Ok(page)
}

/// Signed out, Home: first the videos YouTube suggests next to the ones watched here last, then
/// a row for each of the last searches, the channels, and YouTube's own page. With neither, what was watched here: once something was played, Home is
/// never empty. The session's lock is let go between the requests (a video about to start waits
/// for it).
fn signed_out_home(session: &Mutex<Option<yt_core::session::Session>>, mut page: yt_core::model::Page) -> yt_core::model::Page {
    use yt_core::model::Shelf;
    let watched = yt_core::memory::PlayerMemory::load().history();
    let (mut lists, mut channels) = (Vec::new(), Vec::new());
    for v in watched.iter().take(SIMILAR_FROM) {
        match with_session(session, |s| s.watch(&v.id, None)) {
            Ok(w) => {
                channels.push(yt_core::channel_groups::ChannelRef { id: w.channel_id, title: w.channel_name, icon: w.channel_avatar });
                lists.push(w.suggestions.into_iter().flat_map(|s| s.items).collect())
            }
            Err(e) => crate::log(&format!("home: no suggestions for {}: {e:#}", v.id)),
        }
    }
    let skip = watched.iter().take(SIMILAR_FROM).chain(watched.iter().filter(|v| v.progress == Some(100))).map(|v| v.id.clone()).collect();
    let similar = mixed(&lists, &skip);
    crate::log(&format!("home: {} cards from YouTube, {} similar to what was watched here", page.item_count(), similar.len()));
    let mut own = vec![Shelf { title: crate::store::SIMILAR_TO_WATCHED.into(), items: similar, ..Default::default() }];
    own.extend(searched_rows(session));
    own.push(channels_row(channels));
    own.retain(|r| !r.items.is_empty());
    if !own.is_empty() {
        page.shelves.splice(0..0, own);
    } else if page.item_count() == 0 && !watched.is_empty() {
        page.shelves = vec![Shelf { title: "History".into(), items: watched, ..Default::default() }];
    }
    keep_home(&page, false);
    page
}

/// Signed out, Subscriptions: the newest videos of the channels subscribed to on this TV, from
/// their RSS feeds, as a channel group's page (#68).
fn local_subscriptions(http: &reqwest::blocking::Client) -> anyhow::Result<yt_core::model::Page> {
    let channels = yt_core::local_subs::channels();
    if channels.is_empty() {
        return Ok(Default::default());
    }
    let group = yt_core::channel_groups::Group { channels, ..yt_core::channel_groups::Group::new(crate::i18n::tr("Subscriptions")) };
    yt_core::channel_groups::group_feed(http, &group, yt_core::channel_groups::FeedCache::global())
}

/// The pages that need no account (RSS feeds, YouTube Kids' home): fetched without holding the
/// session, whose lock a video about to start waits for. None: not one of them.
fn load_public_page(session: &Mutex<Option<yt_core::session::Session>>, key: &FeedKey, first: bool) -> Option<anyhow::Result<yt_core::model::Page>> {
    let kids = *key == FeedKey::Section(Section::Kids);
    let little = first && *key == FeedKey::Section(Section::Home) && yt_core::memory::little();
    if !kids && !little && !(first && matches!(key, FeedKey::Group(_) | FeedKey::Section(Section::Subscriptions | Section::Notifications))) {
        return None;
    }
    let (http, signed_in) = match with_session(session, |s| Ok((s.http.clone(), s.signed_in()))) {
        Ok(v) => v,
        Err(e) => return Some(Err(e)),
    };
    match key {
        FeedKey::Section(Section::Kids) => Some(yt_core::kids::home(&http, false)),
        FeedKey::Section(Section::Home) if little => Some(little_home(session, &http)),
        FeedKey::Group(id) => Some((|| {
            let store = yt_core::channel_groups::Store::load();
            let g = store.get(id).ok_or_else(|| anyhow::anyhow!("this group no longer exists"))?;
            yt_core::channel_groups::group_feed(&http, g, yt_core::channel_groups::FeedCache::global())
        })()),
        // Signed out: the newest videos of the channels subscribed to on this TV (#68).
        FeedKey::Section(Section::Subscriptions) if !signed_in => Some(local_subscriptions(&http)),
        FeedKey::Section(Section::Notifications) if signed_in => Some(match with_session(session, |s| Ok(s.notifications_inbox())) {
            Ok(Some(page)) => Ok(page),
            Ok(None) => yt_core::notifications::rss_page(&http, &yt_core::bell_channels::ids()),
            Err(e) => Err(e),
        }),
        _ => None,
    }
}

fn load_page(session: &Mutex<Option<yt_core::session::Session>>, epoch: u64, key: &FeedKey, continuation: Option<String>) -> Work {
    let little = yt_core::memory::little();
    let r = load_public_page(session, key, continuation.is_none()).unwrap_or_else(|| with_session(session, |s| match (&continuation, key) {
        // A YouTube Kids profile: the channel's page as YouTube Kids shows it (the sorted lists
        // come from the web client, unfiltered).
        (None, k) if k.channel_sort().is_some() && s.is_kids() => s.browse(k.channel_id().unwrap_or_default(), None),
        (c, k) if k.channel_sort().is_some() && !s.is_kids() => s.channel_videos(
            k.channel_id().unwrap_or_default(),
            k.channel_sort().unwrap_or(yt_core::channel_videos::Sort::Latest),
            c.as_deref(),
        ),
        // A channel's own "Home" page: the TV client's mixed shelves.
        (None, k) if k.is_channel_home() => s.browse(k.channel_id().unwrap_or_default(), None),
        (c, FeedKey::Section(Section::Notifications)) => s.notifications(c.as_deref()),
        // One page each, no continuation.
        (_, FeedKey::Section(Section::Shorts)) => s.shorts(),
        // A playlist's page goes on past YouTube's first 15 through the playlist panel.
        (Some(c), _) if yt_core::playlist::is_panel_token(c) => s.playlist_page_more(c),
        (Some(c), k) => s.more(k.endpoint(), c),
        // Signed out: the channels of the local channel groups (#45).
        (None, FeedKey::Section(Section::Channels)) if !s.signed_in() => Ok(group_channels_page()),
        // Signed out, History: the videos played on this TV (#69).
        (None, FeedKey::Section(Section::History)) if !s.signed_in() => Ok(local_history()),
        (None, FeedKey::Section(sec)) => s.browse(sec.browse_id(), None),
        (None, FeedKey::Browse { id, params: None }) if id.starts_with("VL") => s.playlist_page(&id[2..]),
        (None, FeedKey::Browse { id, params }) => s.browse(id, params.as_deref()),
        (None, FeedKey::Search { query, params }) => s.search(query, params.as_deref()),
        (None, FeedKey::Related(_)) => Ok(Default::default()),
        // Playlists on this TV are built on the main thread (`AppRig::show_local`).
        (None, FeedKey::Local(_)) => Ok(Default::default()),
        // Taken by `load_public_page`.
        (None, FeedKey::Group(_)) => Ok(Default::default()),
    }));
    let home = continuation.is_none() && *key == FeedKey::Section(Section::Home);
    let r = r.map(|page| match home && !little && with_session(session, |s| Ok(!s.signed_in())).unwrap_or(false) {
        true => signed_out_home(session, page),
        false => page,
    });
    // YouTube no longer orders search results by upload date: newest first is done here.
    let r = r.map(|mut page| {
        if let FeedKey::Search { params: Some(p), .. } = key {
            if yt_core::search_filters::newest_first(p) {
                yt_core::search_filters::sort_newest_first(&mut page);
            }
        }
        page
    });
    // A further page that failed says so (`append`): the pages already shown stay.
    let append = continuation.is_some();
    match r {
        Ok(page) => Work::Page { epoch, key: key.clone(), page, append, failed: None },
        Err(e) => Work::Page { epoch, key: key.clone(), page: Default::default(), append, failed: Some(format!("{e:#}")) },
    }
}

impl Rig<YtHost> for AppRig {
    fn split(&mut self) -> Split<'_, YtHost> {
        Split {
            mounter: &mut self.mounter,
            views: Views { store: &self.store, player: &self.player_view, signin: &self.signin, now_ms: self.now_ms },
            measure: &self.measure,
        }
    }
    fn deliver(&mut self, _to: MachineId, msg: &YtMsg, _p: &CxParts<u32>, fx: &mut Effects<'_, YtHost>) -> Handled {
        match msg {
            YtMsg::ShuffleStart(playlist_id, first) => {
                self.shuffle_start(playlist_id, first.clone(), fx);
                Handled::Yes
            }
            YtMsg::MoreFrom(channel, id) => {
                use plx_machine::machine::{Fx, NavOp};
                let to = match id {
                    Some(id) => YtArg::Feed(FeedKey::browse(id, None)),
                    None => YtArg::Feed(FeedKey::Search { query: channel.clone(), params: None }),
                };
                fx.push(Fx::Nav(NavOp::Push(to)));
                Handled::Yes
            }
            _ => Handled::No,
        }
    }
    fn timer(&mut self, _o: MachineId, _id: TimerId, _p: &CxParts<u32>, _fx: &mut Effects<'_, YtHost>) {}
    fn app_fx(&mut self, from: MachineId, fx: YtFx, _p: &CxParts<u32>, _out: &mut Effects<'_, YtHost>) {
        match fx {
            YtFx::SwitchChild => {
                self.switch_child();
                _out.invalidate(plx_machine::present::Provenance::Lifecycle);
            }
            YtFx::Prepare(v) => {
                if !self.store.signed_in && !self.store.settings.fast_start {
                    crate::ahead::prepare(&self.session, &v);
                }
            }
            YtFx::FeedOpened(key) => self.store.search_opened(&key),
            YtFx::FeedClosed(key) => self.store.search_closed(&key),
            YtFx::Load(key @ FeedKey::Local(_)) => {
                self.show_local(&key);
                _out.invalidate(plx_machine::present::Provenance::Lifecycle);
            }
            // Signed out: the Library shows the playlists on this TV only.
            YtFx::Load(FeedKey::Section(Section::Library)) if !self.store.signed_in => {
                self.library_page = None;
                self.show_library();
                _out.invalidate(plx_machine::present::Provenance::Lifecycle);
            }
            YtFx::Load(key) => {
                self.load_feed(from, key);
            }
            YtFx::MoreShelf { key, row } => self.more_shelf(from, key, row),
            YtFx::More(key) => {
                self.empty_page_tries.remove(&key);
                self.more_page(from, key);
            }
            YtFx::PlayOptions { video_id, from_start, no_history } => {
                if from_start {
                    self.pending_start = Some((video_id.clone(), 0));
                }
                if no_history {
                    self.pending_private = Some(video_id);
                }
            }
            YtFx::Play { video_id, playlist } => {
                if !self.mini_adopts(from, &video_id) {
                    self.start_video(from, video_id, playlist);
                }
            }
            YtFx::Replay { video_id, playlist } => {
                self.pending_start = Some((video_id.clone(), 0));
                self.start_video(from, video_id, playlist);
            }
            // While the mini player is up no page owns the playback: the Stop of a player page
            // left behind under other pages (or popped as stale) is not its to send.
            YtFx::Stop if self.mini.on => self.leave_stops = false,
            YtFx::Stop => {
                self.leave_stops = false;
                (self.restart_paused, self.restart_pause_at) = (None, None);
                self.stop_video();
            }
            YtFx::Minimize => self.minimize(),
            YtFx::SetSleep(mins) => {
                self.store.sleep = (mins > 0).then(|| crate::store::SleepTimer::start(mins, self.now_ms));
            }
            // Play on a video that has ended ("When a video ends: Stop" leaves it on screen):
            // it plays again from the start, instead of a pause sent to a pipeline at its end.
            YtFx::TogglePause | YtFx::OkInPlayer if self.player_view.phase == Phase::Ended && !self.player_view.video_id.is_empty() => {
                let video_id = self.player_view.video_id.clone();
                let playlist = self.current_playlist.clone();
                self.pending_start = Some((video_id.clone(), 0));
                self.start_video(from, video_id, playlist);
            }
            YtFx::TogglePause => self.player.toggle_pause(),
            YtFx::OkInPlayer => {
                if !self.take_sb_offer() {
                    self.player.toggle_pause();
                }
            }
            YtFx::SeekBy(ms) => self.player.seek_by(ms),
            YtFx::SeekTo(ms) => self.player.seek_to(ms),
            YtFx::JumpTo(ms) => {
                let settings = &self.store.settings;
                let ask = |s: &yt_core::ext::sponsorblock::Segment| sb_action(settings, &s.category) == crate::settings::SbAction::Ask;
                self.sb.chosen_where(&self.raw_extras.segments, ms, |s| !ask(s) && sb_action(settings, &s.category) != crate::settings::SbAction::Off);
                self.sb_ask.chosen_where(&self.raw_extras.segments, ms, ask);
                // An offered skip of the segment left behind goes with it.
                self.sb_offer = None;
                self.player.seek_to(ms);
            }
            YtFx::SetSpeed(r) => {
                self.set_speed(r);
                self.remember_speed(r);
            }
            YtFx::ToggleSpeed => {
                let r = crate::playback_rules::toggle_speed(self.speed_now(), self.store.settings.toggle_speed);
                self.set_speed(r);
                self.store.toast(format!("{}: {r}x", crate::i18n::tr("Playback speed")), self.now_ms);
            }
            YtFx::SetQuality(h) => {
                let v = self.player_view.video_id.clone();
                if !v.is_empty() {
                    crate::log(&format!("quality: {v} at {}", if h == 0 { "the setting's maximum".to_string() } else { format!("{h}p") }));
                    self.quality_pick = (h > 0).then(|| (v.clone(), h));
                    self.quality_cap = None;
                    self.restart_here(&v);
                    // Restart this video at the chosen quality at the same position.
                    let playlist = self.current_playlist.clone();
                    self.start_video(from, v, playlist);
                }
            }
            YtFx::SetAudioTrack(t) => {
                let v = self.player_view.video_id.clone();
                // The chosen language becomes the preferred one (the original track: no preference).
                let original = self.player_view.audio_tracks.iter().any(|x| x.0 == t && x.2);
                self.store.settings.audio_language = if original { String::new() } else { crate::i18n::known_language(t.split('.').next().unwrap_or("")) };
                self.save_settings();
                if !v.is_empty() {
                    self.audio_choice = Some((v.clone(), t));
                    self.restart_here(&v);
                    // Restart this video with the new audio track at the same position.
                    let playlist = self.current_playlist.clone();
                    self.start_video(from, v, playlist);
                }
            }
            YtFx::SetAudioOnly(on) => {
                self.audio_only_pick = Some(on);
                let v = self.player_view.video_id.clone();
                let label = format!("{}: {}", crate::i18n::tr("Audio only"), crate::i18n::tr(if on { "On" } else { "Off" }));
                self.store.toast(label, self.now_ms);
                if !v.is_empty() && self.player_view.audio_only != on {
                    crate::log(&format!("audio only {}: restarting {v} at {} ms", if on { "on" } else { "off" }, self.player_view.position_ms));
                    self.restart_here(&v);
                    // Restart this video with or without its picture at the same position.
                    let playlist = self.current_playlist.clone();
                    self.start_video(from, v, playlist);
                }
            }
            YtFx::SetZoom(z) => {
                if self.player.can_zoom() {
                    self.player.set_zoom(z);
                } else {
                    self.store.toast("Not available".to_string(), self.now_ms);
                }
            }
            // The mini player's window is placed by the host alone.
            YtFx::VideoBeside(_) if self.mini.on => {}
            YtFx::VideoBeside(on) => self.video_target = if on { self.beside_panel() } else { crate::mini::FULL },
            YtFx::Suggest(prefix) => {
                use std::sync::atomic::Ordering::SeqCst;
                let n = self.suggest_seq.fetch_add(1, SeqCst) + 1;
                // What is listed stays while the words grow or shrink, not for other words.
                let before = std::mem::replace(&mut self.suggest_for, prefix.clone());
                if prefix.is_empty() || !(prefix.starts_with(&before) || before.starts_with(&prefix)) || before.is_empty() {
                    self.store.suggestions.clear();
                }
                if prefix.is_empty() {
                    return;
                }
                let latest = self.suggest_seq.clone();
                self.spawn(from, "suggest", move |_| {
                    // (More was typed before this one got its turn: nothing to ask.)
                    let list = if latest.load(SeqCst) == n { yt_core::session::suggestions(&crate::player::ext().http, &prefix).unwrap_or_default() } else { Vec::new() };
                    Work::Suggestions(n, list)
                });
            }
            YtFx::SubsPosition(id) => {
                if self.store.subs_position.as_deref() != Some(id.as_str()) {
                    if let Err(e) = yt_core::fsutil::write_atomic(&yt_core::paths::data_file(SUBS_POSITION_FILE), id.as_bytes()) {
                        crate::log(&format!("subscriptions position: save failed: {e}"));
                    }
                    self.store.subs_position = Some(id);
                }
            }
            YtFx::HideContinue(id) => {
                let mut m = yt_core::memory::PlayerMemory::load();
                m.hide_from_continue(&id);
                if let Err(e) = m.save() {
                    crate::log(&format!("player memory: save failed: {e:#}"));
                }
                self.store.resume = m;
                self.store.refresh_continue_row();
                _out.invalidate(plx_machine::present::Provenance::Input);
            }
            YtFx::MarkWatched(ids, watched) => {
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
                self.store.watched.set(&ids, watched, now);
                if let Err(e) = self.store.watched.save() {
                    crate::log(&format!("watched: save failed: {e}"));
                }
                // The cards on screen show it at once (a hidden one leaves at the next load);
                // unmarked, they get YouTube's own progress back.
                let store = &mut self.store;
                for f in store.feeds.values_mut() {
                    for c in f.cards.iter_mut().filter(|c| ids.contains(&c.item.id)) {
                        if watched {
                            // YouTube's own progress only: a bar from this TV's record goes with it.
                            let own = crate::store::youtube_part(&store.resume, &c.item);
                            store.youtube_progress.entry(c.item.id.clone()).or_insert(own);
                            c.item.progress = Some(100);
                        } else {
                            c.item.progress = store.youtube_progress.get(&c.item.id).copied().flatten();
                        }
                    }
                    f.gen += 1;
                }
                if !watched {
                    for id in &ids {
                        store.youtube_progress.remove(id);
                    }
                }
                // Either way this TV's own position goes: watched leaves "Continue watching",
                // unwatched starts over without a bar.
                let mut m = yt_core::memory::PlayerMemory::load();
                if ids.iter().any(|id| m.positions.peek(id).is_some()) {
                    for id in &ids {
                        m.forget_position(id);
                    }
                    let _ = m.save();
                }
                self.store.resume = m;
                self.store.refresh_local_progress(None);
                // Watched also goes to the account's YouTube history, as in SmartTube (#29);
                // unwatched stays on this TV, as there.
                if watched && self.store.settings.watch_history != "off" {
                    let session = self.session.clone();
                    let ids = ids.clone();
                    let spawned = plx_base::task::spawn("mark watched", move || {
                        for id in &ids {
                            // Signed out it goes to the TV's visitor, which Home recommends from (#69).
                            if let Err(e) = with_session(&session, |s| s.mark_watched(id)) {
                                crate::log(&format!("history: could not mark {id} watched: {e:#}"));
                            }
                        }
                    });
                    if spawned.is_none() {
                        crate::log("mark watched: could not start worker thread");
                    }
                }
                let msg = if watched { "Marked as watched" } else { "Marked as unwatched" };
                self.store.toast(msg, self.now_ms);
                _out.invalidate(plx_machine::present::Provenance::Input);
            }
            YtFx::EditSettings(f) => {
                let kept = self.store.settings.keep_play_next;
                let searches = self.store.settings.search_history;
                let tv_keyboard = self.store.settings.tv_keyboard;
                let audio_only = self.store.settings.audio_only;
                let mini_player = self.store.settings.mini_player;
                let recommendations = crate::recommended::wanted(&self.store.settings);
                let home_row_source = self.store.settings.home_row_source.clone();
                let continue_row = self.store.settings.continue_watching_home;
                let sponsorblock = self.store.settings.sponsorblock;
                f(&mut self.store.settings);
                self.save_settings();
                yt_core::streams::set_fast_start(self.store.settings.fast_start);
                yt_core::innertube::set_restricted(self.store.settings.restricted);
                // "The TV Home row shows" changed: the cards on the TV's home are the old feed's
                // still; they go and the new feed's come at once (the next frame tick publishes).
                if self.store.settings.home_row_source != home_row_source {
                    crate::recommended::feed_changed(self.now_ms);
                }
                // "Continue watching on Home" shows or takes away its row at once.
                if self.store.settings.continue_watching_home != continue_row {
                    self.store.refresh_continue_row();
                    self.fetch_continue_history(from);
                }
                // SponsorBlock switched on over a video that was started without it: its segments.
                if !sponsorblock && self.store.settings.sponsorblock {
                    self.load_segments();
                }
                // "Search history" switched off forgets the searches made so far. (Done here, not
                // in the option's change: the settings screen runs that on copies.)
                if searches && !self.store.settings.search_history {
                    let _ = yt_core::search_history::clear();
                }
                // "Mini player" switched off with a video in its window: the window goes too.
                if mini_player && !self.store.settings.mini_player {
                    self.mini_close();
                }
                // "Search keyboard": the TV's chosen again forgets that it crashed the app (#49).
                if self.store.settings.tv_keyboard != tv_keyboard {
                    crate::textin::set_wanted(self.store.settings.tv_keyboard);
                    if self.store.settings.tv_keyboard {
                        crate::textin::clear_crash_mark();
                    }
                }
                // "Audio only" changed in the settings: it decides again, over a player switch.
                if self.store.settings.audio_only != audio_only {
                    self.audio_only_pick = None;
                }
                // "Keep Play next after closing": switched on keeps the queue now, off forgets it.
                if self.store.settings.keep_play_next != kept {
                    save_queue(if self.store.settings.keep_play_next { self.store.play_next.clone() } else { Vec::new() });
                }
                // "Same volume for every video" reaches the playing video too (the player sends
                // the new volume on its next frame).
                #[cfg(not(windows))]
                {
                    self.player.same_volume = self.store.settings.same_volume;
                }
                // "Recommendations on the TV's Home" (or child mode) switched: on publishes the
                // cards at once, off takes them away again (`recommended.rs`).
                let wanted = crate::recommended::wanted(&self.store.settings);
                if wanted != recommendations {
                    crate::recommended::set_enabled(wanted, self.now_ms);
                }
            }
            YtFx::SignInStart => {
                self.signin = SignIn::Starting;
                // A run still going (cancelled while in a network call) stops for good: each run
                // has its own flag, and its news is told apart by its number.
                self.signin_cancel.store(true, std::sync::atomic::Ordering::SeqCst);
                self.signin_cancel = Default::default();
                self.signin_run += 1;
                let (cancel, run) = (self.signin_cancel.clone(), self.signin_run);
                let done = self.done.clone();
                let addr = self.next_addr(from);
                let _ = plx_base::task::spawn("signin", move || {
                    let post = |state: SignIn| {
                        done.lock().unwrap().push((addr, Work::SignIn(run, state)));
                        plx_machine::present::wake_from_worker();
                    };
                    if let Err(e) = crate::signin::run(&cancel, &post) {
                        post(SignIn::Failed(format!("{e:#}")));
                    }
                });
            }
            YtFx::SignInCancel => self.signin_cancel.store(true, std::sync::atomic::Ordering::SeqCst),
            YtFx::SignOut => {
                if let Ok(Some(cur)) = yt_core::accounts::current() {
                    let _ = yt_core::accounts::remove(&cur.id);
                }
                let _ = std::fs::remove_file(yt_core::paths::data_file("token.json"));
                self.signin = SignIn::Idle;
                self.account_changed();
            }
            YtFx::LoadChannelInfo(id) => {
                let epoch = self.account_epoch;
                self.spawn(from, "channel", move |s| {
                    let sub = with_session(s, |s| s.subscribe_info(&id)).ok().flatten().map(|i| i.subscribed);
                    Work::ChannelInfo(epoch, id, sub)
                });
            }
            YtFx::LoadPlaylists(v) => {
                let epoch = self.account_epoch;
                self.spawn(from, "playlists", move |s| {
                    let opts = with_session(s, |s| s.playlists_for(&v)).map_err(|e| crate::log(&format!("playlists: {e:#}"))).unwrap_or_default();
                    Work::Playlists(epoch, v, opts)
                });
            }
            YtFx::Act(UserAction::CopyToTv { browse_id, title }) => {
                self.store.toast(crate::i18n::tr("Copying the playlist\u{2026}"), self.now_ms);
                self.spawn(from, "copy", move |s| Work::CopiedToTv(title, with_session(s, |se| playlist_videos(se, &browse_id)).map_err(|e| format!("{e:#}"))));
            }
            YtFx::Act(action) => {
                // Optimistic local state, so the UI reflects the action before YouTube's reads catch
                // up; put back if YouTube does not take it.
                let mut undo = None;
                match &action {
                    UserAction::Restore => RESTORING.store(true, std::sync::atomic::Ordering::SeqCst),
                    // Playlists pinned before pins were kept per account belong to the one left (#71).
                    UserAction::SwitchAccount(_) | UserAction::UseAsGuest => {
                        let account = self.store.account_id();
                        self.store.settings.bind_pins(&account);
                        self.save_settings();
                    }
                    UserAction::Subscribe { channel_id, subscribe } => {
                        let was = self.store.subscribed.insert(channel_id.clone(), *subscribe);
                        undo = Some(Undo::Subscribed { id: channel_id.clone(), set: *subscribe, was });
                    }
                    UserAction::Bell { channel_id, name, on, .. } => {
                        if let Err(e) = yt_core::bell_channels::set(channel_id, name, *on) {
                            crate::log(&format!("bell channels: {e:#}"));
                        }
                        self.store.bell.remove(channel_id);
                    }
                    UserAction::BellChoice { channel_id, name, state, .. } => {
                        let all = state == yt_core::bell_channels::STATE_ALL;
                        let listed = yt_core::bell_channels::contains(channel_id);
                        if let Err(e) = yt_core::bell_channels::set(channel_id, name, all) {
                            crate::log(&format!("bell channels: {e:#}"));
                        }
                        let was = self.store.bell.insert(channel_id.clone(), state.clone());
                        undo = Some(Undo::Bell { id: channel_id.clone(), name: name.clone(), set: state.clone(), was, listed });
                    }
                    // Taken out of a playlist or the history: the card leaves the page at once.
                    UserAction::Menu(m)
                        if matches!(
                            m.kind,
                            yt_core::actions::MenuKind::RemoveFromPlaylist
                                | yt_core::actions::MenuKind::RemoveFromWatchLater
                                | yt_core::actions::MenuKind::RemoveFromHistory
                        ) =>
                    {
                        self.store.remove_cards_with_menu(m);
                    }
                    UserAction::Rate(video_id, rating) => {
                        use yt_core::{actions::Rating, watch::LikeStatus};
                        let s = match rating {
                            Rating::Like => LikeStatus::Like,
                            Rating::Dislike => LikeStatus::Dislike,
                            Rating::None => LikeStatus::None,
                        };
                        let was = self.store.rated.insert(video_id.clone(), s);
                        undo = Some(Undo::Rated { id: video_id.clone(), set: s, was });
                    }
                    UserAction::Playlist { playlist_id, video_id, add } => {
                        if let Some(o) = self.store.playlist_options.get_mut(video_id).and_then(|l| l.iter_mut().find(|o| &o.playlist_id == playlist_id)) {
                            if o.contains != *add {
                                undo = Some(Undo::Playlist { playlist_id: playlist_id.clone(), video_id: video_id.clone(), set: *add });
                            }
                            o.contains = *add;
                        }
                    }
                    _ => {}
                }
                let restored = matches!(action, UserAction::Restore);
                let epoch = self.account_epoch;
                self.spawn(from, "action", move |s| {
                    let mut failed = false;
                    let (r, changed) = run_action(s, &action, &mut failed);
                    Work::Toast { msg: r, accounts_changed: changed, restored, undo: undo.filter(|_| failed).map(|u| (epoch, u)) }
                });
            }
            YtFx::LoadComments { key, continuation, append } => {
                let video_id = key;
                let c = self.store.comments.entry(video_id.clone()).or_default();
                if c.loading {
                    return;
                }
                c.loading = true;
                self.spawn(from, "comments", move |s| {
                    let page = with_session(s, |s| {
                        let token = match &continuation {
                            Some(t) => t.clone(),
                            None => s.watch(&video_id, None)?.comments_continuation.ok_or_else(|| anyhow::anyhow!("comments are off"))?,
                        };
                        s.comments(&token)
                    });
                    if let Err(e) = &page {
                        crate::log(&format!("comments: {e:#}"));
                    }
                    Work::Comments { video_id, page: page.map_err(|e| format!("{e:#}")), append }
                });
            }
            YtFx::LoadVideoInfo(video_id) => {
                // Loaded already (or loading): kept while the same video's page is opened again.
                if self.store.video_info.as_ref().is_some_and(|(v, r)| *v == video_id && !matches!(r, Some(Err(_)))) {
                    return;
                }
                self.store.video_info = Some((video_id.clone(), None));
                let epoch = self.account_epoch;
                self.spawn(from, "video info", move |s| {
                    let r = with_session(s, |s| s.watch(&video_id, None)).map_err(|e| {
                        crate::log(&format!("video info: {e:#}"));
                        format!("{e:#}")
                    });
                    Work::VideoInfo(epoch, video_id, r)
                });
            }
            YtFx::StartAt { video_id, ms } => self.pending_start = Some((video_id, ms)),
            YtFx::Toast(m) => self.store.toast(m, self.now_ms),
            YtFx::LiveChat(Some((video_id, token))) => {
                self.live_chat_from = Some(from);
                let poll = self.store.live_chat.open(&video_id, token.as_deref());
                self.spawn_live_chat(from, poll);
            }
            YtFx::LiveChat(None) => self.store.live_chat.close(),
            YtFx::PlayNext { video, add } => {
                self.store.play_next.retain(|v| v.video_id != video.video_id);
                let msg = if add {
                    self.store.play_next.push(video);
                    let n = self.store.play_next.len();
                    if n == 1 { crate::i18n::tr("Plays next").to_string() } else { crate::i18n::tr("Plays next ({} in the queue)").replace("{}", &n.to_string()) }
                } else {
                    crate::i18n::tr("Removed from Play next").to_string()
                };
                self.store.toast(msg, self.now_ms);
                self.play_next_changed();
            }
            YtFx::PlayNextClear => {
                self.store.play_next.clear();
                self.store.toast(crate::i18n::tr("Play next is empty").to_string(), self.now_ms);
                self.play_next_changed();
            }
            YtFx::PlayNextMove { video_id, to } => {
                use yt_core::local_playlists::Move;
                let q = &mut self.store.play_next;
                if let Some(i) = q.iter().position(|v| v.video_id == video_id) {
                    let j = match to {
                        Move::Top => 0,
                        Move::Up => i.saturating_sub(1),
                        Move::Down => (i + 1).min(q.len() - 1),
                    };
                    let v = q.remove(i);
                    q.insert(j, v);
                    self.play_next_changed();
                }
            }
            YtFx::SetQueue(mut q) => {
                // The little one's row plays on like a playlist, not to whatever YouTube picks.
                if self.store.little && !q.playlist && !q.shorts {
                    q.playlist = true;
                    q.title = crate::i18n::tr("Little one").to_string();
                }
                self.set_queue(from, q)
            }
            YtFx::ShufflePlaylist { playlist_id, title, rand } => {
                // A second press while the first is on its way waits for it.
                if self.shuffle_pending.as_ref().is_some_and(|(_, p, _)| *p == playlist_id) {
                    return;
                }
                self.shuffle_pending = Some((from, playlist_id.clone(), title));
                // The answer goes to the app itself (`Rig::deliver`), which can open the player:
                // a screen is not told of worker answers.
                let addr = Addr { to: MachineId::Cache, req: self.next_addr(from).req };
                let job: Job = Box::new(move |s| {
                    let result = with_session(s, |s| s.playlist_random_video(&playlist_id, rand)).map_err(|e| format!("{e:#}"));
                    Work::ShuffleStart { playlist_id, result }
                });
                self.spawn_at(addr, "shuffle", job);
            }
            YtFx::ShuffleCancel => self.shuffle_pending = None,
            YtFx::MoreFrom { panel_id, params, channel } => {
                let addr = Addr { to: MachineId::Cache, req: self.next_addr(from).req };
                let seq = self.next_req;
                self.more_from = Some((seq, self.page_top));
                let (session, done) = (self.session.clone(), self.done.clone());
                let spawned = plx_base::task::spawn("more-from", move || {
                    let id = with_session(&session, |s| s.menu_panel(&panel_id, &params)).ok().and_then(|menu| {
                        menu.into_iter().find_map(|m| match m.command {
                            yt_core::actions::MenuCommand::Browse { browse_id, .. } if m.kind == yt_core::actions::MenuKind::GoToChannel => Some(browse_id),
                            _ => None,
                        })
                    });
                    done.lock().unwrap().push((addr, Work::MoreFrom(seq, channel, id)));
                    plx_machine::present::wake_from_worker();
                });
                if spawned.is_none() {
                    crate::log("more-from: could not start worker thread");
                }
            }
            YtFx::ShuffleQueue(on) => {
                let (v, seed) = (self.player_view.video_id.clone(), crate::play_queue::seed(self.now_ms));
                if let Some(q) = &mut self.store.play_queue {
                    if on {
                        q.shuffle(Some(&v), seed);
                    } else {
                        q.unshuffle();
                        q.keep_order = true;
                    }
                }
                let label = format!("{}: {}", crate::i18n::tr("Shuffle"), crate::i18n::tr(if on { "On" } else { "Off" }));
                self.store.toast(label, self.now_ms);
            }
            YtFx::QueueResume(video) => self.queue_resume(video),
            YtFx::SetQueueOrder(order) => self.set_queue_order(order),
            YtFx::Local(op) => {
                if let Some(m) = self.local_op(op) {
                    self.store.toast(m, self.now_ms);
                }
                _out.invalidate(plx_machine::present::Provenance::Lifecycle);
            }
            YtFx::EditFilters(f) => f(&mut self.store.search_filters),
        }
    }
    fn log(&mut self, line: &str) {
        plx_base::eventlog::log(line)
    }
    fn prepare(&mut self, b: &mut Budget, present: &mut Present) {
        crate::images::prepare(b, present);
    }
    fn ls2_pump(&mut self) {
        crate::wl::ls2_pump()
    }
    fn opaque_route(&mut self, _video: bool) {}
    fn clear_opaque_region(&mut self) {
        crate::wl::clear_opaque_region()
    }
    fn now_us(&self) -> u64 {
        crate::now_us()
    }
    fn back_at_root(&mut self) {
        plx_platform::tv::home::go_home()
    }
}

/// A card for the video playing, made from what the player knows (for "Continue watching" when
/// it was not started from a card).
fn player_card(v: &PlayerView) -> yt_core::model::Item {
    use yt_core::model::{Endpoint, Item, ItemKind};
    let secs = v.duration_ms / 1000;
    let badge = if secs >= 3600 { format!("{}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60) } else { format!("{}:{:02}", secs / 60, secs % 60) };
    Item {
        kind: ItemKind::Video,
        id: v.video_id.clone(),
        title: v.title.clone(),
        lines: if v.author.is_empty() { Vec::new() } else { vec![v.author.clone()] },
        channel: (!v.author.is_empty()).then(|| v.author.clone()),
        thumbnail: Some(format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", v.video_id)),
        badge: (secs > 0).then_some(badge),
        endpoint: Some(Endpoint::Watch { video_id: v.video_id.clone(), playlist_id: None, params: None }),
        ..Default::default()
    }
}

#[cfg(test)]
mod similar_tests {
    use super::*;
    use yt_core::model::{Item, ItemKind};

    #[test]
    fn suggestions_of_the_last_videos_take_turns() {
        let v = |id: &str| Item { kind: ItemKind::Video, id: id.into(), ..Default::default() };
        let mix = Item { kind: ItemKind::Mix, ..v("m") };
        let lists = [vec![v("a"), mix, v("b")], vec![v("c"), v("a"), v("seen"), v("d")]];
        let skip = ["seen".to_string()].into_iter().collect();
        let ids: Vec<String> = mixed(&lists, &skip).into_iter().map(|i| i.id).collect();
        assert_eq!(ids, ["a", "c", "b", "d"]);
        let many: Vec<Item> = (0..100).map(|i| v(&i.to_string())).collect();
        assert_eq!(mixed(&[many], &Default::default()).len(), SIMILAR_MAX);
        assert!(mixed(&[], &Default::default()).is_empty());
    }
}
