//! Everything the screens read: feeds (cards + paging state), settings, account and transient UI
//! state. Owned by the Rig on the main thread; workers only ever post results back.

use crate::settings::Settings;
use std::collections::HashMap;
use yt_core::model::{Endpoint, Item, ItemKind, Page};

/// Sidebar sections (the TV guide's own list, as SmartTube shows it).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    Home,
    Subscriptions,
    Channels,
    History,
    Library,
    Music,
    Gaming,
    News,
    Podcasts,
    Live,
    Movies,
    Sports,
    /// The account's notifications inbox (signed in only; `yt_core::notifications`).
    Notifications,
    /// Shorts of the subscriptions and Home (`Session::shorts`).
    Shorts,
    /// The account's own uploads.
    MyVideos,
    /// YouTube Kids' home (`yt_core::kids`).
    Kids,
}

impl Section {
    pub const ALL: &'static [Section] = &[
        Section::Home,
        Section::Subscriptions,
        Section::Shorts,
        Section::Channels,
        Section::History,
        Section::Library,
        Section::MyVideos,
        Section::Music,
        Section::Gaming,
        Section::News,
        Section::Podcasts,
        Section::Live,
        Section::Movies,
        Section::Sports,
        Section::Kids,
        Section::Notifications,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Section::Home => "home",
            Section::Subscriptions => "subscriptions",
            Section::Channels => "channels",
            Section::History => "history",
            Section::Library => "library",
            Section::Music => "music",
            Section::Gaming => "gaming",
            Section::News => "news",
            Section::Podcasts => "podcasts",
            Section::Live => "live",
            Section::Movies => "movies",
            Section::Sports => "sports",
            Section::Notifications => "notifications",
            Section::Shorts => "shorts",
            Section::MyVideos => "my_videos",
            Section::Kids => "kids",
        }
    }

    pub fn from_key(k: &str) -> Option<Section> {
        Section::ALL.iter().copied().find(|s| s.key() == k)
    }

    pub fn title(self) -> &'static str {
        match self {
            Section::Home => "Home",
            Section::Subscriptions => "Subscriptions",
            Section::Channels => "Channels",
            Section::History => "History",
            Section::Library => "Library",
            Section::Music => "Music",
            Section::Gaming => "Gaming",
            Section::News => "News",
            Section::Podcasts => "Podcasts",
            Section::Live => "Live",
            Section::Movies => "Movies",
            Section::Sports => "Sports",
            Section::Notifications => "Notifications",
            Section::Shorts => "Shorts",
            Section::MyVideos => "My videos",
            Section::Kids => "Kids",
        }
    }

    /// The section's name in the sidebar and over its page: the viewer's own name for it
    /// (the sidebar's "Rename"), else its title (translated where it is drawn).
    pub fn name(self, s: &crate::settings::Settings) -> String {
        s.section_names.iter().find(|(k, _)| k == self.key()).map(|(_, n)| n.clone()).unwrap_or_else(|| self.title().to_string())
    }

    /// Shown only to a signed-in viewer (the section has nothing without an account).
    pub fn needs_account(self) -> bool {
        matches!(self, Section::Notifications | Section::MyVideos)
    }

    /// Left out in child mode (the inbox shows other people's comment replies).
    pub fn hidden_in_child_mode(self) -> bool {
        self == Section::Notifications
    }

    /// What a YouTube Kids profile can open: its home, the channels it follows, its history and
    /// YouTube Kids' own home (the others answer "invalid argument" or nothing).
    pub fn for_kids(self) -> bool {
        matches!(self, Section::Home | Section::Subscriptions | Section::Channels | Section::History | Section::Kids)
    }

    /// The section can be in the sidebar for this viewer (signed in or not, child mode or not, a
    /// YouTube Kids profile or not).
    pub fn allowed(self, signed_in: bool, child_mode: bool, kids: bool) -> bool {
        (signed_in || !self.needs_account()) && !(child_mode && self.hidden_in_child_mode()) && (!kids || self.for_kids())
    }

    /// The section to open at start (the "Start in" choice): Home in place of a section the
    /// viewer cannot have now. Notifications also has to be turned on in the sidebar: an inbox
    /// the viewer took out of it is not opened on its own.
    pub fn boot(key: &str, s: &crate::settings::Settings, signed_in: bool, kids: bool) -> Section {
        match Section::from_key(key) {
            Some(sec) if sec.allowed(signed_in, s.child_mode, kids) && (!sec.needs_account() || s.sections.iter().any(|k| k == sec.key())) => sec,
            _ => Section::Home,
        }
    }

    pub fn browse_id(self) -> &'static str {
        match self {
            Section::Home => "FEwhat_to_watch",
            Section::Subscriptions | Section::Channels => "FEsubscriptions",
            Section::History => "FEhistory",
            Section::Library => "FElibrary",
            Section::Music => "FEtopics_music",
            Section::Gaming => "FEtopics_gaming",
            Section::News => "FEtopics_news",
            Section::Podcasts => "FEtopics_podcasts",
            Section::Live => "FEtopics_live",
            Section::Movies => "FEtopics_movies",
            Section::Sports => "FEtopics_sports",
            // Not a browse page: loaded from `notification/get_notification_menu` instead.
            Section::Notifications => "FEnotifications",
            // Not TV browse pages either: `Session::shorts`, `yt_core::kids::home`.
            Section::Shorts => "FEshorts",
            Section::Kids => "FEkids_home",
            Section::MyVideos => "FEmy_videos",
        }
    }
}

/// How many searches whose pages were left keep their cards ([`Store::search_opened`]).
pub const SEARCHES_KEPT: usize = 4;

/// What a grid of cards is showing.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FeedKey {
    Section(Section),
    Browse { id: String, params: Option<String> },
    Search { query: String, params: Option<String> },
    /// Suggestions / up-next for a video.
    Related(String),
    /// A local channel group (RSS-fed): group id.
    Group(String),
    /// A playlist on this TV (`yt_core::local_playlists`): list id.
    Local(String),
}

/// The "Play next" queue's page: a list id of its own, which no playlist on this TV has (theirs
/// end in random hexadecimal digits), so the queue's page is drawn as such a playlist's is.
pub const QUEUE_ID: &str = "tv-playnext";

/// Where a channel page's sort lives in `FeedKey::Browse::params` ("ytnative-sort:popular").
pub const CHANNEL_SORT_PREFIX: &str = "ytnative-sort:";
/// The channel's own page (its mixed shelves) in `FeedKey::Browse::params`.
pub const CHANNEL_HOME: &str = "ytnative-channel-home";

impl FeedKey {
    /// The "Play next" queue's page ([`QUEUE_ID`]).
    pub fn queue() -> FeedKey {
        FeedKey::Local(QUEUE_ID.to_string())
    }

    /// The page's name for the log: without a search's words (the log goes into reports).
    pub fn log_name(&self) -> String {
        match self {
            FeedKey::Search { .. } => "Search".to_string(),
            k => format!("{k:?}"),
        }
    }

    /// YouTube picks the videos of this page (recommendations, search results), rather than the
    /// viewer (subscriptions, history, playlists, a channel's page).
    pub fn recommends(&self) -> bool {
        use Section::*;
        match self {
            FeedKey::Section(s) => !matches!(s, Subscriptions | Channels | History | Library | Notifications | MyVideos),
            FeedKey::Search { .. } | FeedKey::Related(_) => true,
            FeedKey::Browse { .. } | FeedKey::Group(_) | FeedKey::Local(_) => false,
        }
    }

    pub fn is_queue(&self) -> bool {
        matches!(self, FeedKey::Local(id) if id == QUEUE_ID)
    }

    /// The page a browse id opens: a playlist on this TV, or YouTube's page.
    pub fn browse(id: &str, params: Option<String>) -> FeedKey {
        if yt_core::local_playlists::is_local_id(id) {
            return FeedKey::Local(id.to_string());
        }
        // A channel's page is its videos list in the order `params` names (newest otherwise): the
        // TV client's own channel page comes in YouTube's mixed shelf order, with no sorting. The
        // Channels section's cards carry a channel's uploads playlist ("UU...") rather than the
        // channel id: both are the channel's videos. Only the plain uploads list ("UU" + the 22
        // characters of the channel id): "UULF...", "UUSH..." and the like are 26 long and stay
        // playlists.
        if id.starts_with("UC") || (id.starts_with("UU") && id.len() == 24) {
            let channel = if let Some(rest) = id.strip_prefix("UU") { format!("UC{rest}") } else { id.to_string() };
            return FeedKey::Browse { id: channel, params: Some(format!("{CHANNEL_SORT_PREFIX}{}", Self::channel_sort_in(params).key())) };
        }
        // The Channels section's cards browse FEsubscriptions with the channel's own tab, whose
        // params carry the channel id: that is the channel's page.
        if id == "FEsubscriptions" {
            if let Some(ch) = params.as_deref().and_then(yt_core::channel_videos::channel_in_params) {
                return FeedKey::Browse { id: ch, params: Some(format!("{CHANNEL_SORT_PREFIX}{}", Self::channel_sort_in(params).key())) };
            }
        }
        FeedKey::Browse { id: id.to_string(), params }
    }

    /// The sort a key's params name, newest when they name none.
    fn channel_sort_in(params: Option<String>) -> yt_core::channel_videos::Sort {
        params
            .as_deref()
            .and_then(|p| p.strip_prefix(CHANNEL_SORT_PREFIX))
            .and_then(yt_core::channel_videos::Sort::from_key)
            .unwrap_or(yt_core::channel_videos::Sort::Latest)
    }

    /// A channel's own page, the mixed shelves the TV client serves (its "Home").
    pub fn channel_home(id: &str) -> FeedKey {
        FeedKey::Browse { id: id.to_string(), params: Some(CHANNEL_HOME.to_string()) }
    }

    pub fn is_channel_home(&self) -> bool {
        matches!(self, FeedKey::Browse { params: Some(p), .. } if p == CHANNEL_HOME)
    }

    /// The channel a page shows, when it is a channel's page.
    pub fn channel_id(&self) -> Option<&str> {
        match self {
            FeedKey::Browse { id, .. } if id.starts_with("UC") => Some(id),
            _ => None,
        }
    }

    /// The order of a channel page's videos (None for anything else).
    pub fn channel_sort(&self) -> Option<yt_core::channel_videos::Sort> {
        let FeedKey::Browse { id, params: Some(p) } = self else { return None };
        if !id.starts_with("UC") {
            return None;
        }
        yt_core::channel_videos::Sort::from_key(p.strip_prefix(CHANNEL_SORT_PREFIX)?)
    }

    pub fn endpoint(&self) -> &'static str {
        match self {
            FeedKey::Search { .. } => "search",
            _ => "browse",
        }
    }
}

/// One card's data as the screens read it.
#[derive(Clone, Debug, Default)]
pub struct Card {
    pub elem: u32,
    pub item: Item,
    pub title: String,
    pub detail: String,
    pub thumb: String,
}

impl Card {
    pub fn video_id(&self) -> Option<&str> {
        match &self.item.endpoint {
            Some(Endpoint::Watch { video_id, .. }) if !video_id.is_empty() => Some(video_id),
            _ if matches!(self.item.kind, ItemKind::Video | ItemKind::Short | ItemKind::Live) && !self.item.id.is_empty() => {
                Some(&self.item.id)
            }
            _ => None,
        }
    }

    /// The card's video as a record for a playlist on this TV (None for channels, playlists).
    pub fn local_video(&self) -> Option<yt_core::local_playlists::Video> {
        let id = self.video_id()?;
        let it = &self.item;
        Some(yt_core::local_playlists::Video {
            video_id: id.to_string(),
            title: if it.title.is_empty() { self.title.clone() } else { it.title.clone() },
            channel: it.channel.clone().or_else(|| it.lines.first().cloned()).unwrap_or_default(),
            duration_secs: it.badge.as_deref().and_then(parse_duration).map_or(0, |ms| ms / 1000),
            thumbnail: it.thumbnail.clone().filter(|t| !t.is_empty()),
        })
    }

    /// The playlist on this TV this card stands for (a card of the Library's "On this TV" row).
    pub fn local_list(&self) -> Option<&str> {
        match &self.item.endpoint {
            Some(Endpoint::Browse { browse_id, .. }) if yt_core::local_playlists::is_local_id(browse_id) => Some(browse_id),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Feed {
    pub title: String,
    pub cards: Vec<Card>,
    pub continuation: Option<String>,
    pub loading: bool,
    pub error: Option<String>,
    /// Bumped whenever cards change, so screens can notice.
    pub gen: u32,
    /// Rows of `cards`, in order. One untitled row = a plain grid.
    pub shelves: Vec<Row>,
    /// When the last load failed (`now_ms`) and the connection's [`crate::net::online_gen`] then:
    /// a page that failed for the network loads again by them.
    pub failed_at: u32,
    pub failed_gen: u32,
    /// The first row is this TV's "Continue watching" (Home only, [`Store::refresh_continue_row`]).
    pub continue_row: bool,
}

/// One row (shelf) of a feed: its title, its cards' range in `Feed::cards`, and the token for
/// more of THIS row (YouTube's rows continue to the right).
#[derive(Clone, Debug, Default)]
pub struct Row {
    pub title: String,
    pub range: std::ops::Range<usize>,
    pub continuation: Option<String>,
    pub loading: bool,
}

impl Feed {
    /// Card `i` goes, each row's range kept in step.
    fn remove_card(&mut self, i: usize) {
        self.cards.remove(i);
        for s in self.shelves.iter_mut() {
            if s.range.start > i {
                s.range.start -= 1;
            }
            if s.range.end > i {
                s.range.end -= 1;
            }
        }
    }

    /// Several titled rows: show as shelves (Home, topics) rather than one grid.
    pub fn has_rows(&self) -> bool {
        self.shelves.len() > 1 && (self.continue_row || self.shelves.iter().filter(|s| !s.title.is_empty()).count() >= 2)
    }

    /// It failed for the network and is due to load again ([`crate::net::retry_due`]).
    pub fn retry_due(&self, now_ms: u32) -> bool {
        crate::net::retry_due(self.error.as_deref(), self.loading, self.failed_at, self.failed_gen, now_ms)
    }
}

#[derive(Clone, Debug, Default)]
pub struct AccountRow {
    pub id: String,
    pub name: String,
    pub current: bool,
    /// A YouTube Kids profile.
    pub kids: bool,
    /// The account's picture (URL), as YouTube's account list gives it.
    pub avatar: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Comments {
    pub items: Vec<yt_core::comments::Comment>,
    pub next: Option<String>,
    pub loading: bool,
    /// Why the last page failed, as the error says it (drawn in plain words).
    pub error: Option<String>,
    /// Goes up when the list is loaded anew (not when a page is added to it).
    pub gen: u32,
}

#[derive(Default)]
pub struct Store {
    /// Search result pages open now (a count per search), and those left since, oldest first:
    /// [`Store::search_opened`].
    searches_open: HashMap<FeedKey, u32>,
    searches_left: std::collections::VecDeque<FeedKey>,
    pub accounts: Vec<AccountRow>,
    /// Local channel groups: (id, title).
    pub groups: Vec<(String, String)>,
    /// Goes up each time the groups are read again (after any action): a signed-out Channels
    /// section, made of the groups' channels, and Subscriptions then load again.
    pub groups_rev: u32,
    /// Subscribe state per channel id (from YouTube, updated optimistically).
    pub subscribed: HashMap<String, bool>,
    /// The viewer's rating per video id, set when they press like / dislike (YouTube's own reads
    /// lag behind).
    pub rated: HashMap<String, yt_core::watch::LikeStatus>,
    /// The notification bell picked for a channel here (its `SUBSCRIPTION_NOTIFICATION_STATE_*`),
    /// over what the video's page said, until YouTube's pages catch up.
    pub bell: HashMap<String, String>,
    /// A SponsorBlock segment is offered for skipping (OK skips it).
    pub sb_offered: bool,
    /// Playlists for the "Save to playlist" picker: video id -> options.
    pub playlist_options: HashMap<String, Vec<yt_core::actions::PlaylistOption>>,
    /// The list the playing video was started from ([`crate::play_queue::PlayQueue`]): what plays
    /// next, Previous / Next, the player's playlist row. It ends when the viewer leaves the player.
    pub play_queue: Option<crate::play_queue::PlayQueue>,
    /// "Play next": videos the viewer queued, played in order before YouTube's up next. For
    /// this run only, unless "Keep Play next after closing" is on.
    pub play_next: Vec<yt_core::local_playlists::Video>,
    /// The playlists on this TV (saved by the Rig after every change).
    pub local: yt_core::local_playlists::Store,
    /// The video last selected in Subscriptions ("Remember position in Subscriptions", #38).
    pub subs_position: Option<String>,
    /// A request to select that video once Subscriptions has loaded down to it: (number, video
    /// id), a new number per request (see `BrowseScreen`).
    pub subs_seek: (u32, String),
    /// Videos marked as watched on this TV.
    pub watched: yt_core::watched::Watched,
    /// YouTube's own progress of the marked videos' cards, put back by "Mark as unwatched".
    pub youtube_progress: HashMap<String, Option<u8>>,
    /// This TV's own record of the videos played here (positions, their cards): cards show how
    /// far a video was watched here, and Home's "Continue watching" row lists the unfinished ones.
    pub resume: yt_core::memory::PlayerMemory,
    /// The unfinished videos of the account's YouTube history (every device), most recent first,
    /// read when Home loads with "Continue watching" on ([`Store::set_continue_history`]).
    pub continue_history: Vec<Item>,
    /// The videos played here since `continue_history` was read, most recent first: they go
    /// first in "Continue watching", with this TV's progress.
    played_since_history: Vec<String>,
    /// Titles put on cards in place of YouTube's ("Original video titles", DeArrow), per video:
    /// "Continue watching", built again after the history is read and after each video, keeps
    /// them (its fresh cards would otherwise show YouTube's translation again).
    pub card_titles: HashMap<String, String>,
    /// Filters of the last search (the filters panel edits these).
    pub search_filters: yt_core::search_filters::Filters,
    pub comments: HashMap<String, Comments>,
    /// The watch page of the video whose info page was opened from its card (#39): (video id,
    /// None while it loads, else the page or the error).
    pub video_info: Option<(String, Option<Result<yt_core::watch::WatchInfo, String>>)>,
    /// The live chat of the video playing (while its panel is open).
    pub live_chat: crate::live_chat::Chat,
    pub feeds: HashMap<FeedKey, Feed>,
    pub settings: Settings,
    pub account: Option<String>,
    /// The current account's picture (URL).
    pub account_avatar: Option<String>,
    pub signed_in: bool,
    /// Watching as a guest: accounts are kept but none is in use (#79).
    pub guest: bool,
    /// The little one's Home is in use (no account; `Settings::little_home`).
    pub little: bool,
    /// The account in use is a YouTube Kids profile: what it cannot have (Library, the topic
    /// sections, subscribing, playlists, ...) is left out.
    pub kids: bool,
    pub toast: Option<(String, u32)>,
    /// The sleep timer, while it runs ([`SleepTimer`]).
    pub sleep: Option<SleepTimer>,
    pub suggestions: Vec<String>,
    pub lounge_code: Option<String>,
    next_elem: u32,
}

impl Store {
    /// Signed in with a full account (not a YouTube Kids profile): subscribing, rating,
    /// playlists, the bell.
    pub fn full_account(&self) -> bool {
        self.signed_in && !self.kids
    }

    /// The id of the account in use ("" signed out).
    pub fn account_id(&self) -> String {
        if !self.signed_in {
            return String::new();
        }
        self.accounts.iter().find(|a| a.current).map(|a| a.id.clone()).unwrap_or_default()
    }

    /// Whose Home this is, on a TV without accounts: the two children's have one each.
    pub fn child(&self) -> Option<crate::child::Child> {
        (!self.signed_in && self.accounts.is_empty()).then_some(if self.little { crate::child::Child::Little } else { crate::child::Child::Older })
    }

    pub fn new(settings: Settings) -> Store {
        Store { settings, next_elem: 1, ..Default::default() }
    }

    pub fn feed(&self, k: &FeedKey) -> Option<&Feed> {
        self.feeds.get(k)
    }

    /// A search's results page opens. Every search is a feed of its own, and nothing but these
    /// pages shows one: its cards are kept while a page of it is open and for the
    /// [`SEARCHES_KEPT`] searches left last (a video started from one still finds its card), and
    /// dropped after that. Without this every search of a long session stayed in memory, and in
    /// every lookup by card.
    pub fn search_opened(&mut self, k: &FeedKey) {
        if matches!(k, FeedKey::Search { .. }) {
            *self.searches_open.entry(k.clone()).or_default() += 1;
            self.searches_left.retain(|l| l != k);
        }
    }

    /// A search's results page is gone ([`Store::search_opened`]).
    pub fn search_closed(&mut self, k: &FeedKey) {
        let Some(n) = self.searches_open.get_mut(k) else { return };
        *n -= 1;
        if *n == 0 {
            self.searches_open.remove(k);
            self.search_left(k);
        }
    }

    /// `k` is a search no page shows (left just now, or answered after its page was gone, which
    /// makes its feed again): it joins the ones kept, and the oldest beyond those go.
    fn search_left(&mut self, k: &FeedKey) {
        if !matches!(k, FeedKey::Search { .. }) || self.searches_open.contains_key(k) || self.searches_left.contains(k) {
            return;
        }
        self.searches_left.push_back(k.clone());
        while self.searches_left.len() > SEARCHES_KEPT {
            if let Some(old) = self.searches_left.pop_front() {
                self.feeds.remove(&old);
            }
        }
    }

    pub fn cards(&self, k: &FeedKey) -> &[Card] {
        self.feeds.get(k).map(|f| f.cards.as_slice()).unwrap_or(&[])
    }

    pub fn card(&self, elem: u32) -> Option<&Card> {
        self.feeds.values().flat_map(|f| f.cards.iter()).find(|c| c.elem == elem)
    }

    pub fn mark_loading(&mut self, k: &FeedKey) {
        let f = self.feeds.entry(k.clone()).or_default();
        f.loading = true;
        f.error = None;
    }

    /// Replace (first page) or append (continuation) a page of results.
    pub fn apply(&mut self, k: &FeedKey, page: Page, append: bool) {
        let filter = Filter::from(&self.settings, k);
        let mut seen: std::collections::HashSet<String> = if append {
            self.cards(k).iter().map(|c| c.item.id.clone()).collect()
        } else {
            Default::default()
        };
        let mut fresh = Vec::new();
        let channel_items: Vec<Item>;
        // "Continue watching" goes first on Home, when it is on and there is something to continue.
        let continue_items: Vec<Item> = if !append && *k == FeedKey::Section(Section::Home) { self.continue_items() } else { Vec::new() };
        let mut groups: Vec<(String, Vec<&Item>, Option<String>)> = if *k == FeedKey::Section(Section::Channels) {
            let mut items: Vec<Item> = page
                .tabs
                .iter()
                // YouTube's channel tabs carry params (the one without is "All"); the local
                // groups' channels (signed out) are bare channel ids.
                .filter(|t| matches!(&t.endpoint, Some(Endpoint::Browse { params, browse_id }) if params.is_some() || browse_id.starts_with("UC")))
                .map(|t| Item {
                    kind: ItemKind::Channel,
                    id: t.title.clone(),
                    title: t.title.clone(),
                    thumbnail: t.thumbnail.clone(),
                    endpoint: t.endpoint.clone(),
                    ..Default::default()
                })
                .collect();
            if self.settings.channels_alphabetical {
                items.sort_by_cached_key(|i| i.title.to_lowercase());
            }
            channel_items = items;
            vec![(String::new(), channel_items.iter().collect(), None)]
        } else {
            page.shelves.iter().map(|s| (s.title.clone(), s.items.iter().collect(), s.continuation.clone())).collect()
        };
        let with_continue = !continue_items.is_empty();
        if with_continue {
            groups.insert(0, (CONTINUE_WATCHING.to_string(), continue_items.iter().collect(), None));
        }
        let mut continue_row = false;
        let base = if append { self.cards(k).len() } else { 0 };
        // Lists rebuilt after an edit on this TV keep their cards' elements, so focus stays on
        // the same video (or list) when the order changes.
        // Home too: the page kept from the last run gives way to the fresh one under the viewer.
        let reuse: HashMap<String, u32> = if !append && matches!(k, FeedKey::Local(_) | FeedKey::Section(Section::Library | Section::Home)) {
            self.cards(k).iter().map(|c| (c.item.id.clone(), c.elem)).collect()
        } else {
            Default::default()
        };
        let mut rows = Vec::new();
        for (g, (title, items, continuation)) in groups.into_iter().enumerate() {
            let start = fresh.len();
            for it in items {
                let it = &decorate(it, &self.resume, &self.watched, &mut self.youtube_progress);
                if !seen.insert(it.id.clone()) || !filter.keep(it) || (!(with_continue && g == 0) && filter.is_ai(it)) {
                    continue;
                }
                let elem = match reuse.get(&it.id) {
                    Some(e) => *e,
                    None => {
                        self.next_elem += 1;
                        self.next_elem
                    }
                };
                fresh.push(Card {
                    elem,
                    title: it.title.clone(),
                    detail: card_detail(it),
                    thumb: card_thumb(&self.settings, it),
                    item: it.clone(),
                });
            }
            if fresh.len() > start {
                continue_row |= with_continue && g == 0;
                rows.push(Row { title, range: base + start..base + fresh.len(), continuation, loading: false });
            }
        }
        let f = self.feeds.entry(k.clone()).or_default();
        if append {
            f.cards.extend(fresh);
            f.shelves.extend(rows);
        } else {
            f.cards = fresh;
            f.shelves = rows;
            f.continue_row = continue_row;
            if let Some(t) = page.title.clone() {
                f.title = t;
            }
        }
        f.continuation = page.continuation;
        f.loading = false;
        f.error = None;
        f.gen += 1;
        self.search_left(k);
    }

    /// Marks row `row` of feed `k` as loading more; returns its token when there is one to load.
    pub fn begin_shelf(&mut self, k: &FeedKey, row: usize) -> Option<String> {
        let r = self.feeds.get_mut(k)?.shelves.get_mut(row)?;
        if r.loading {
            return None;
        }
        let t = r.continuation.clone()?;
        r.loading = true;
        Some(t)
    }

    /// The row of feed `k` whose next part is asked for with `token`.
    pub fn shelf_row_with(&self, k: &FeedKey, token: &str) -> Option<usize> {
        self.feeds.get(k)?.shelves.iter().position(|r| r.continuation.as_deref() == Some(token))
    }

    /// The row of feed `k` that asked for more with `token`. It was row `row` then, but rows move
    /// while the answer is on its way (Home's "Continue watching" row comes and goes above them,
    /// [`Store::refresh_continue_row`]): the token says which row it is, wherever it stands now.
    fn shelf_asking(&self, k: &FeedKey, row: usize, token: &str) -> Option<usize> {
        let rows = &self.feeds.get(k)?.shelves;
        let asks = |r: &Row| r.continuation.as_deref() == Some(token);
        rows.iter().position(|r| r.loading && asks(r)).or_else(|| rows.get(row).filter(|r| asks(r)).map(|_| row))
    }

    /// The next items of the row that asked with `token` (row `row` then): inserted at the row's
    /// end, later rows shifted. Returns the range of the new cards. A stale answer (the feed
    /// reloaded, the row moved on) is dropped.
    pub fn apply_shelf(&mut self, k: &FeedKey, row: usize, token: &str, items: Vec<Item>, next: Option<String>) -> std::ops::Range<usize> {
        let filter = Filter::from(&self.settings, k);
        let Some(row) = self.shelf_asking(k, row, token) else { return 0..0 };
        let f = &self.feeds[k];
        let r = &f.shelves[row];
        let seen: std::collections::HashSet<String> = f.cards[r.range.clone()].iter().map(|c| c.item.id.clone()).collect();
        let at = r.range.end;
        let mut fresh = Vec::new();
        for it in items {
            let it = decorate(&it, &self.resume, &self.watched, &mut self.youtube_progress);
            if seen.contains(&it.id) || !filter.keep(&it) || filter.is_ai(&it) || fresh.iter().any(|c: &Card| c.item.id == it.id) {
                continue;
            }
            self.next_elem += 1;
            fresh.push(Card {
                elem: self.next_elem,
                title: it.title.clone(),
                detail: card_detail(&it),
                thumb: card_thumb(&self.settings, &it),
                item: it,
            });
        }
        let n = fresh.len();
        let f = self.feeds.get_mut(k).unwrap();
        f.cards.splice(at..at, fresh);
        for (i, s) in f.shelves.iter_mut().enumerate() {
            if i == row {
                s.range.end += n;
                // The same token again with nothing new: the row has ended.
                s.continuation = if n == 0 && next.as_deref() == Some(token) { None } else { next.clone() };
                s.loading = false;
            } else if i > row {
                s.range.start += n;
                s.range.end += n;
            }
        }
        f.gen += 1;
        at..at + n
    }

    /// The card is in Home's "Continue watching" row.
    pub fn in_continue_row(&self, elem: u32) -> bool {
        let Some(f) = self.feeds.get(&FeedKey::Section(Section::Home)).filter(|f| f.continue_row) else { return false };
        f.cards[f.shelves[0].range.clone()].iter().any(|c| c.elem == elem)
    }

    /// Takes the listed AI channels' cards out of a feed already shown (the list came, or the
    /// channels of its cards were looked up). Returns whether any went.
    pub fn drop_ai_cards(&mut self, k: &FeedKey) -> bool {
        let filter = Filter::from(&self.settings, k);
        let Some(f) = self.feeds.get(k) else { return false };
        let own = if f.continue_row { f.shelves[0].range.end } else { 0 };
        let gone: Vec<usize> = (own..f.cards.len()).filter(|i| filter.is_ai(&f.cards[*i].item)).collect();
        if gone.is_empty() {
            return false;
        }
        crate::log(&format!("aislist: {} videos taken out", gone.len()));
        let f = self.feeds.get_mut(k).unwrap();
        for i in gone.into_iter().rev() {
            f.remove_card(i);
        }
        f.shelves.retain(|s| !s.range.is_empty());
        f.gen += 1;
        true
    }

    /// Takes the cards that carry menu action `m` out of every feed (the entry it removed),
    /// keeping each row's range in step.
    pub fn remove_cards_with_menu(&mut self, m: &yt_core::actions::MenuAction) {
        for f in self.feeds.values_mut() {
            while let Some(i) = f.cards.iter().position(|c| c.item.menu.contains(m)) {
                f.remove_card(i);
                f.gen += 1;
            }
        }
    }

    /// Loading more of the row that asked with `token` (row `row` then) failed: it stops asking
    /// (until the feed reloads). No other row is touched, whatever stands at `row` now.
    pub fn fail_shelf(&mut self, k: &FeedKey, row: usize, token: &str) {
        let Some(row) = self.shelf_asking(k, row, token) else { return };
        if let Some(r) = self.feeds.get_mut(k).and_then(|f| f.shelves.get_mut(row)) {
            r.loading = false;
            r.continuation = None;
        }
    }

    pub fn fail(&mut self, k: &FeedKey, e: String, now_ms: u32) {
        let f = self.feeds.entry(k.clone()).or_default();
        f.loading = false;
        f.error = Some(e);
        f.failed_at = now_ms;
        f.failed_gen = crate::net::online_gen();
        f.gen += 1;
        self.search_left(k);
    }

    /// The channel name of a video's card, if any card shows it.
    pub fn card_channel(&self, video_id: &str) -> Option<String> {
        self.feeds.values().flat_map(|f| f.cards.iter()).find(|c| c.video_id() == Some(video_id)).and_then(|c| c.item.channel.clone())
    }

    /// A video's length from its card's duration badge (ms).
    pub fn card_duration_ms(&self, video_id: &str) -> Option<u64> {
        let card = self.feeds.values().flat_map(|f| f.cards.iter()).find(|c| c.video_id() == Some(video_id))?;
        parse_duration(card.item.badge.as_deref()?)
    }

    /// A card shows `video_id` as a live stream.
    pub fn card_is_live(&self, video_id: &str) -> bool {
        self.feeds.values().flat_map(|f| f.cards.iter()).any(|c| c.video_id() == Some(video_id) && c.item.kind == ItemKind::Live)
    }

    /// The position a video's card stands for, ms, as SmartTube's `Video.getPositionMs`: YouTube's
    /// resume second when the card has one, else its watched percentage of its duration badge (a
    /// whole percent: up to a minute behind on a long video), nothing up to 10% (opened and
    /// closed at once) or at 100% (`getPositionFromPercentWatched`).
    pub fn resume_point(&self, video_id: &str) -> Option<u64> {
        let card = self.feeds.values().flat_map(|f| f.cards.iter()).find(|c| c.video_id() == Some(video_id))?;
        let dur = parse_duration(card.item.badge.as_deref()?);
        let exact = card.item.resume_secs.map(|s| s * 1000).filter(|ms| dur.is_none_or(|d| *ms < d));
        if exact.is_some() {
            return exact;
        }
        let pct = card.item.progress? as u64;
        if !(11..100).contains(&pct) {
            return None;
        }
        Some(dur? * pct / 100)
    }

    /// The cards of "Continue watching" (nothing while the setting is off, nor on a YouTube Kids
    /// profile).
    fn continue_items(&self) -> Vec<Item> {
        if !self.settings.continue_watching_home || self.kids {
            return Vec::new();
        }
        let local = self.resume.continue_watching(CONTINUE_WATCHING_MAX);
        let here = |id: &str| local.iter().find(|it| it.id == id);
        let mut out: Vec<Item> = Vec::new();
        // Played here since YouTube's history was read: this TV's record is the newer one (a
        // video finished here is in neither list).
        // YouTube's card menu kept ("Remove from watch history").
        let menu = |id: &str| self.continue_history.iter().find(|h| h.id == id).map(|h| h.menu.clone()).unwrap_or_default();
        out.extend(self.played_since_history.iter().filter_map(|id| here(id).map(|it| Item { menu: menu(id), ..it.clone() })));
        // YouTube's history (every device, in its order), then what only this TV has.
        for it in self.continue_history.iter().chain(&local) {
            if !self.played_since_history.contains(&it.id) && !out.iter().any(|o| o.id == it.id) {
                out.push(it.clone());
            }
        }
        out.retain(|it| !self.watched.contains(&it.id) && !self.resume.continue_hidden(&it.id));
        out.truncate(CONTINUE_WATCHING_MAX);
        out
    }

    /// The account's YouTube history was read: its unfinished videos (every device) go in
    /// "Continue watching". `None`: signed out (this TV's record only).
    pub fn set_continue_history(&mut self, history: Option<Vec<Item>>) {
        if let Some(h) = &history {
            self.sync_youtube_progress(h);
        }
        self.continue_history = history.map(|h| continue_from_history(&h)).unwrap_or_default();
        self.played_since_history.clear();
        self.refresh_continue_row();
    }

    /// YouTube's history was read again: the cards loaded before it (Home kept from hours ago,
    /// the video watched on a phone since) take its newer progress and resume second, so the
    /// bar and where the video resumes are YouTube's latest, as on a freshly loaded card.
    fn sync_youtube_progress(&mut self, history: &[Item]) {
        for f in self.feeds.values_mut() {
            let mut changed = false;
            for c in f.cards.iter_mut() {
                let Some(h) = history.iter().find(|h| h.id == c.item.id && h.progress.is_some()) else { continue };
                if self.watched.contains(&c.item.id) || (c.item.progress, c.item.resume_secs) == (h.progress, h.resume_secs) {
                    continue;
                }
                c.item.progress = h.progress;
                c.item.resume_secs = h.resume_secs;
                changed = true;
            }
            if changed {
                f.gen += 1;
            }
        }
    }

    /// This TV's record changed (`resume`, the watched marks): the cards of `played` (the video
    /// just watched here) show its new progress, over YouTube's (as SmartTube's
    /// `VideoStateController` does), and Home's "Continue watching" row is built again in place.
    pub fn refresh_local_progress(&mut self, played: Option<&str>) {
        if let Some(v) = played {
            self.played_since_history.retain(|id| id != v);
            self.played_since_history.insert(0, v.to_string());
        }
        for f in self.feeds.values_mut() {
            let mut changed = false;
            for c in f.cards.iter_mut().filter(|c| played.is_some_and(|v| c.item.id == v)) {
                // Barely started here: no bar, so YouTube's older progress can't win the resume.
                let p = local_progress(&self.resume, &c.item);
                if !self.watched.contains(&c.item.id) && c.item.progress != p {
                    c.item.progress = p;
                    changed = true;
                }
                // YouTube's resume second is older than this TV's record now.
                c.item.resume_secs = None;
            }
            if changed {
                f.gen += 1;
            }
        }
        self.refresh_continue_row();
    }

    /// Builds Home's "Continue watching" row again (added, replaced or taken away) without
    /// reloading Home. Its cards keep their elements, so focus stays on the same video.
    pub fn refresh_continue_row(&mut self) {
        let home = FeedKey::Section(Section::Home);
        let items = self.continue_items();
        let filter = Filter::from(&self.settings, &home);
        let Some(f) = self.feeds.get(&home) else { return };
        if f.loading || (f.cards.is_empty() && !f.continue_row) {
            return;
        }
        let old = if f.continue_row { f.shelves[0].range.clone() } else { 0..0 };
        let reuse: HashMap<String, (u32, String)> = f.cards[old.clone()].iter().map(|c| (c.item.id.clone(), (c.elem, c.thumb.clone()))).collect();
        let mut fresh: Vec<Card> = Vec::new();
        for it in &items {
            let it = decorate(it, &self.resume, &self.watched, &mut self.youtube_progress);
            if !filter.keep(&it) || fresh.iter().any(|c| c.item.id == it.id) {
                continue;
            }
            let (elem, had) = match reuse.get(&it.id) {
                Some((e, t)) => (*e, Some(t.clone())),
                None => {
                    self.next_elem += 1;
                    (self.next_elem, None)
                }
            };
            // The thumbnail DeArrow gave the card stays (it is only looked up once).
            let thumb = had.filter(|_| self.settings.dearrow_thumbnails).unwrap_or_else(|| card_thumb(&self.settings, &it));
            let replaced = (self.settings.original_titles || self.settings.dearrow_titles).then(|| self.card_titles.get(&it.id).cloned()).flatten();
            fresh.push(Card { elem, title: replaced.unwrap_or_else(|| it.title.clone()), detail: card_detail(&it), thumb, item: it });
        }
        let f = self.feeds.get_mut(&home).unwrap();
        if !f.continue_row && fresh.is_empty() {
            return;
        }
        let n = fresh.len();
        let delta = n as isize - old.len() as isize;
        f.cards.splice(old.clone(), fresh);
        let shift = |r: &mut std::ops::Range<usize>| {
            r.start = (r.start as isize + delta) as usize;
            r.end = (r.end as isize + delta) as usize;
        };
        if f.continue_row {
            for r in f.shelves.iter_mut().skip(1) {
                shift(&mut r.range);
            }
            if n == 0 {
                f.shelves.remove(0);
                f.continue_row = false;
            } else {
                f.shelves[0].range = 0..n;
            }
        } else {
            for r in f.shelves.iter_mut() {
                shift(&mut r.range);
            }
            f.shelves.insert(0, Row { title: CONTINUE_WATCHING.to_string(), range: 0..n, continuation: None, loading: false });
            f.continue_row = true;
        }
        f.gen += 1;
    }

    pub fn toast(&mut self, msg: impl Into<String>, now_ms: u32) {
        self.toast = Some((msg.into(), now_ms + TOAST_MS));
    }
}

/// How long a toast stays up.
pub const TOAST_MS: u32 = 3500;

/// The sleep timer: set once in the player's options, it runs across the next videos and pauses
/// playback when it lapses; leaving the player for the lists, or setting it to Off, ends it.
/// A minute before, a notice says so, and a key then starts it over with the same length.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SleepTimer {
    /// Its length, minutes (one of `settings::SLEEP_MINS`).
    pub mins: u32,
    /// When it lapses (app time, ms).
    pub ends_ms: u32,
    /// When the "one minute left" notice was shown.
    pub warned_ms: Option<u32>,
}

impl SleepTimer {
    pub fn start(mins: u32, now_ms: u32) -> SleepTimer {
        SleepTimer { mins, ends_ms: now_ms.wrapping_add(mins.saturating_mul(60_000)), warned_ms: None }
    }

    /// Milliseconds left at `now_ms` (0 once it lapsed).
    pub fn left_ms(&self, now_ms: u32) -> u32 {
        let left = self.ends_ms.wrapping_sub(now_ms) as i32;
        left.max(0) as u32
    }

    /// "24 minutes left" (rounded up; translated).
    pub fn left_label(&self, now_ms: u32) -> String {
        let m = self.left_ms(now_ms).div_ceil(60_000).max(1);
        if m == 1 {
            crate::i18n::tr("1 minute left").to_string()
        } else {
            crate::i18n::tr("{} minutes left").replace("{}", &m.to_string())
        }
    }
}

/// What the sleep timer does at `now_ms` ([`SleepStep`]); `key_ms`: the last key press.
pub fn sleep_step(t: &SleepTimer, now_ms: u32, key_ms: u32) -> SleepStep {
    if t.left_ms(now_ms) == 0 {
        return SleepStep::Lapse;
    }
    match t.warned_ms {
        // A key after the notice: the viewer is watching.
        Some(w) if (key_ms.wrapping_sub(w) as i32) > 0 => SleepStep::Restart,
        None if t.left_ms(now_ms) <= 60_000 => SleepStep::Warn,
        _ => SleepStep::Wait,
    }
}

#[derive(Debug, PartialEq)]
pub enum SleepStep {
    Wait,
    /// Show the "pauses in a minute" notice.
    Warn,
    /// A key answered the notice: start over with the same length.
    Restart,
    /// Time is up: pause, and the timer ends.
    Lapse,
}

/// The viewer left the player for the lists: the player stopped (`stopped_ms`) over 2 s ago and
/// no next video started since. True once: the stop is then used up, so an old stop cannot end
/// what a later playback sets up (its play queue is set before the player is mounted under the
/// page dip, and a sleep timer may be set from the lists).
pub fn left_player(stopped_ms: &mut Option<u32>, now_ms: u32) -> bool {
    match *stopped_ms {
        Some(s) if now_ms.wrapping_sub(s) > 2_000 => {
            *stopped_ms = None;
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod sleep_tests {
    use super::*;

    #[test]
    fn leaving_the_player_counts_once() {
        let mut stopped = Some(10_000);
        assert!(!left_player(&mut stopped, 11_000), "the next video starts within a moment");
        assert!(left_player(&mut stopped, 12_500));
        // Later frames (a new queue set while the next player is on its way) see no stop.
        assert!(!left_player(&mut stopped, 60_000));
        assert_eq!(stopped, None);
        let mut none = None;
        assert!(!left_player(&mut none, 99_000));
    }

    #[test]
    fn the_sleep_timer_warns_restarts_and_lapses() {
        let t = SleepTimer::start(30, 1_000);
        assert_eq!(sleep_step(&t, 1_000, 0), SleepStep::Wait);
        assert_eq!(t.left_label(1_000), "30 minutes left");
        let warn_at = 1_000 + 29 * 60_000;
        assert_eq!(sleep_step(&t, warn_at, 0), SleepStep::Warn);
        assert_eq!(t.left_label(warn_at + 1), "1 minute left");
        let warned = SleepTimer { warned_ms: Some(warn_at), ..t };
        assert_eq!(sleep_step(&warned, warn_at + 10_000, warn_at - 5), SleepStep::Wait, "a key before the notice does not count");
        assert_eq!(sleep_step(&warned, warn_at + 10_000, warn_at + 9_000), SleepStep::Restart);
        assert_eq!(sleep_step(&warned, 1_000 + 30 * 60_000, 0), SleepStep::Lapse);
    }
}

/// Content filters from settings (SmartTube's "hide Shorts / watched / upcoming / mixes /
/// members-only", blocked channels).
struct Filter<'a> {
    s: &'a Settings,
    hide_shorts: bool,
    hide_watched: bool,
    hide_upcoming: bool,
    hide_streams: bool,
    /// Channels on AiSList are left out: where YouTube picks the videos ([`FeedKey::recommends`]).
    hide_ai: bool,
    /// A playlist on this TV shows every video the viewer put in it.
    everything: bool,
}

impl<'a> Filter<'a> {
    fn from(s: &'a Settings, k: &FeedKey) -> Self {
        let home = *k == FeedKey::Section(Section::Home);
        let subs = *k == FeedKey::Section(Section::Subscriptions);
        let channel = matches!(k, FeedKey::Browse { id, .. } if id.starts_with("UC"));
        let shorts_page = *k == FeedKey::Section(Section::Shorts);
        let hide_shorts = !shorts_page
            && (s.hide_shorts_everywhere
            || match k {
                FeedKey::Section(Section::Home) => s.hide_shorts_home,
                FeedKey::Section(Section::Subscriptions) => s.hide_shorts_subscriptions,
                FeedKey::Section(Section::History) => s.hide_shorts_history,
                FeedKey::Search { .. } => s.hide_shorts_search,
                _ => channel && s.hide_shorts_channels,
            });
        let watch_later = matches!(k, FeedKey::Browse { id, .. } if id == "VLWL" || id == "WL");
        let notifications = *k == FeedKey::Section(Section::Notifications);
        Filter {
            s,
            hide_shorts,
            hide_watched: (home && s.hide_watched_home)
                || (subs && s.hide_watched_subscriptions)
                || (notifications && s.hide_watched_notifications)
                || (watch_later && s.hide_watched_watch_later),
            hide_upcoming: (home && s.hide_upcoming_home) || (subs && s.hide_upcoming_subscriptions) || (channel && s.hide_upcoming_channels),
            hide_streams: subs && s.hide_streams_subscriptions,
            hide_ai: s.hide_ai_channels && k.recommends(),
            everything: matches!(k, FeedKey::Local(_)),
        }
    }

    /// The card is a listed AI channel's. (Apart from [`Filter::keep`]: Home's "Continue watching"
    /// keeps what the viewer started.)
    fn is_ai(&self, it: &Item) -> bool {
        self.hide_ai && crate::ai_channels::hide(it)
    }

    fn keep(&self, it: &Item) -> bool {
        if self.everything {
            return true;
        }
        if self.hide_shorts && it.kind == ItemKind::Short {
            return false;
        }
        if self.hide_upcoming && it.kind == ItemKind::Upcoming {
            return false;
        }
        // Live now, or a past live stream ("Streamed 2 days ago"; requests are made in English).
        if self.hide_streams && (it.kind == ItemKind::Live || it.lines.iter().any(|l| yt_core::search_filters::was_streamed(l))) {
            return false;
        }
        if self.s.hide_mixes && it.kind == ItemKind::Mix {
            return false;
        }
        if self.s.hide_members_only && it.members_only {
            return false;
        }
        if self.hide_watched && it.progress.is_some_and(|p| p >= 90) {
            return false;
        }
        if let Some(ch) = &it.channel {
            if self.s.blocked_channels.iter().any(|b| b == ch) {
                return false;
            }
        }
        true
    }
}

/// The title of Home's row of the channels watched here.
pub const CHANNELS_WATCHED: &str = "Channels you watch";
/// The title of Home's row of videos like the ones watched here last (translated where it is drawn).
pub const SIMILAR_TO_WATCHED: &str = "Similar to what you watched";
/// The title of Home's own row of partly watched videos (translated where it is drawn).
pub const CONTINUE_WATCHING: &str = "Continue watching";
/// Cards in that row at most.
const CONTINUE_WATCHING_MAX: usize = 20;
/// YouTube's progress from which a video of the history counts as finished (its end screen and
/// credits are seldom watched).
const HISTORY_FINISHED_PERCENT: u8 = 95;

/// The videos of YouTube's history (a page of rows by day) worth continuing: partly watched,
/// once each, in its order (most recent first).
fn continue_from_history(items: &[Item]) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    for it in items {
        let partly = it.progress.is_some_and(|p| (1..HISTORY_FINISHED_PERCENT).contains(&p));
        if it.kind == ItemKind::Video && !it.id.is_empty() && partly && !out.iter().any(|o| o.id == it.id) {
            out.push(it.clone());
        }
    }
    out
}

/// How far this TV's record says `it` (a video's card) was watched: 1..=99, or 100 when watched
/// to the end here. `None` for other cards and videos without a useful record.
fn local_progress(resume: &yt_core::memory::PlayerMemory, it: &Item) -> Option<u8> {
    if !matches!(it.kind, ItemKind::Video | ItemKind::Short | ItemKind::Live) || it.id.is_empty() {
        return None;
    }
    resume.positions.peek(&it.id)?.percent()
}

/// The part of a shown card's progress that is YouTube's: none when the bar is this TV's own
/// (YouTube sent none, see [`decorate`]), which "Mark as unwatched" must not bring back once this
/// TV's position is forgotten.
pub fn youtube_part(resume: &yt_core::memory::PlayerMemory, it: &Item) -> Option<u8> {
    let local = local_progress(resume, it);
    it.progress.filter(|p| local != Some(*p))
}

/// `it` as its card shows it: the videos marked as watched here are full; otherwise YouTube's own
/// progress, and this TV's only where YouTube sent none (as SmartTube's `VideoGroup` does: YouTube
/// also knows what was watched on other devices). YouTube's own progress of a marked card is kept
/// for "Mark as unwatched".
fn decorate(it: &Item, resume: &yt_core::memory::PlayerMemory, watched: &yt_core::watched::Watched, youtube: &mut HashMap<String, Option<u8>>) -> Item {
    let mut out = it.clone();
    if watched.contains(&it.id) {
        if it.progress != Some(100) {
            youtube.entry(it.id.clone()).or_insert(it.progress);
        }
        out.progress = Some(100);
    } else if it.progress.is_none() {
        out.progress = local_progress(resume, it);
    }
    out
}

/// A card's picture: the item's thumbnail, or YouTube's frame from the start / middle / end of
/// a video ("Thumbnail picture").
/// A card's line under its title: the item's lines, one "•" apart, with a video's view count
/// written as its number alone ("Desh • 24M • 3 months ago"): the words ("views",
/// "megtekintés", ...) were the longest part of a line that is often cut short. No eye icon
/// before it either: the owner prefers the bare number.
fn card_detail(it: &Item) -> String {
    use yt_core::model::ItemKind as K;
    let counts = !matches!(it.kind, K::Channel | K::Playlist | K::Mix);
    let lang = yt_core::lang_data::current();
    it.lines
        .iter()
        .flat_map(|l| l.split(" \u{2022} "))
        .map(|part| match lang.views_number(part).filter(|_| counts) {
            Some(n) => n.to_string(),
            None => part.to_string(),
        })
        .collect::<Vec<_>>()
        .join(" \u{2022} ")
}

fn card_thumb(s: &Settings, it: &Item) -> String {
    let t = it.thumbnail.clone().unwrap_or_default();
    if it.kind == ItemKind::Video {
        crate::settings::thumbnail_frame(&s.thumbnail_frame).rewrite(&t)
    } else {
        t
    }
}

/// "1:02:03" / "12:34" -> milliseconds.
pub fn parse_duration(s: &str) -> Option<u64> {
    let mut total = 0u64;
    for part in s.trim().split(':') {
        total = total * 60 + part.parse::<u64>().ok()?;
    }
    Some(total * 1000)
}

#[cfg(test)]
mod tests {
    use super::*;
    use yt_core::model::Shelf;

    fn video(id: &str, progress: Option<u8>) -> Item {
        Item { kind: ItemKind::Video, id: id.into(), title: id.to_uppercase(), progress, ..Default::default() }
    }

    fn home_page() -> Page {
        let shelf = |t: &str, ids: &[&str]| Shelf { title: t.into(), items: ids.iter().map(|i| video(i, None)).collect(), ..Default::default() };
        Page { shelves: vec![shelf("Recommended", &["a", "b", "c"]), shelf("Music", &["d", "e"])], ..Default::default() }
    }

    fn ids(st: &Store, row: usize) -> Vec<String> {
        let f = st.feed(&FeedKey::Section(Section::Home)).unwrap();
        f.cards[f.shelves[row].range.clone()].iter().map(|c| c.item.id.clone()).collect()
    }

    #[test]
    fn a_channels_page_is_its_videos_list_in_the_chosen_order() {
        use yt_core::channel_videos::Sort;
        // The Channels section's cards carry the uploads playlist id; the page is the channel's.
        let latest = FeedKey::browse("UULA_DiR1FfKNvjuUpBHmylQ", None);
        assert_eq!(latest.channel_id(), Some("UCLA_DiR1FfKNvjuUpBHmylQ"));
        assert_eq!(latest.channel_sort(), Some(Sort::Latest));
        let popular = FeedKey::browse("UCabc", Some(format!("{}popular", CHANNEL_SORT_PREFIX)));
        assert_eq!(popular.channel_sort(), Some(Sort::Popular));
        // The channel's own home page is a view of its own.
        let home = FeedKey::channel_home("UCabc");
        assert!(home.is_channel_home());
        assert_eq!(home.channel_sort(), None);
        assert_eq!(home.channel_id(), Some("UCabc"));
        // The channel's long-videos / Shorts lists stay playlists.
        for id in ["UULFLA_DiR1FfKNvjuUpBHmylQ", "UUSHLA_DiR1FfKNvjuUpBHmylQ"] {
            assert_eq!(FeedKey::browse(id, None), FeedKey::Browse { id: id.to_string(), params: None });
        }
        // A playlist is not a channel.
        let pl = FeedKey::browse("VLxyz", None);
        assert_eq!(pl.channel_sort(), None);
        assert_eq!(pl.channel_id(), None);
    }

    #[test]
    fn members_only_videos_go_when_the_filter_is_on() {
        let page = || {
            let mut p = home_page();
            p.shelves[0].items[1].members_only = true;
            p
        };
        let mut st = Store::new(Settings::default());
        st.apply(&FeedKey::Section(Section::Home), page(), false);
        assert_eq!(ids(&st, 0), ["a", "b", "c"], "shown by default");
        let mut s = Settings::default();
        s.hide_members_only = true;
        let mut st = Store::new(s);
        st.apply(&FeedKey::Section(Section::Home), page(), false);
        assert_eq!(ids(&st, 0), ["a", "c"]);
    }

    #[test]
    fn youtubes_progress_first_then_this_tvs() {
        let mut st = Store::new(Settings::default());
        st.resume.set_position("a", 300, 600);
        st.resume.set_position("b", 595, 600);
        let mut page = home_page();
        page.shelves[0].items[0].progress = Some(10);
        page.shelves[0].items[2].progress = Some(40);
        st.apply(&FeedKey::Section(Section::Home), page, false);
        let home = FeedKey::Section(Section::Home);
        let p: Vec<Option<u8>> = st.cards(&home)[..3].iter().map(|c| c.item.progress).collect();
        assert_eq!(p, [Some(10), Some(100), Some(40)], "YouTube's wins; this TV's fills in where YouTube sent none");
        assert!(!st.feed(&home).unwrap().continue_row, "off by default");
        // Watched here: that card shows this TV's position at once, over YouTube's; the others don't change.
        st.resume.set_position("c", 150, 600);
        st.resume.set_position("a", 450, 600);
        st.refresh_local_progress(Some("c"));
        assert_eq!(st.cards(&home)[2].item.progress, Some(25));
        assert_eq!(st.cards(&home)[0].item.progress, Some(10));
        // What "Mark as watched" keeps for "Mark as unwatched": YouTube's bar, not this TV's.
        assert_eq!(youtube_part(&st.resume, &st.cards(&home)[0].item), Some(10));
        assert_eq!(youtube_part(&st.resume, &st.cards(&home)[1].item), None);
        assert_eq!(youtube_part(&st.resume, &st.cards(&home)[2].item), None);
    }

    #[test]
    fn history_read_again_updates_older_cards() {
        let mut st = Store::new(Settings::default());
        let home = FeedKey::Section(Section::Home);
        st.apply(&home, home_page(), false);
        st.watched.set(&["c".into()], true, 1);
        let fresh = |id: &str| Item { resume_secs: Some(1500), ..video(id, Some(62)) };
        // Watched on a phone since Home loaded: "a" moved on; "c" is marked watched here.
        st.set_continue_history(Some(vec![fresh("a"), fresh("c"), video("b", None)]));
        let card = |id: &str| st.cards(&home).iter().find(|c| c.item.id == id).unwrap().item.clone();
        assert_eq!((card("a").progress, card("a").resume_secs), (Some(62), Some(1500)));
        assert_eq!(card("b").progress, None, "no progress in the history: left as it was");
        assert_ne!(card("c").resume_secs, Some(1500), "marked as watched here: stays full");
    }

    #[test]
    fn resume_point_to_the_second() {
        let mut st = Store::new(Settings::default());
        let home = FeedKey::Section(Section::Home);
        let card = |id: &str, secs: Option<u64>| Item { badge: Some("40:00".into()), resume_secs: secs, ..video(id, Some(41)) };
        let shelf = Shelf { title: "Recommended".into(), items: vec![card("exact", Some(1000)), card("pct", None), card("past", Some(9999))], ..Default::default() };
        st.apply(&home, Page { shelves: vec![shelf], ..Default::default() }, false);
        assert_eq!(st.resume_point("exact"), Some(1_000_000), "YouTube's second");
        assert_eq!(st.resume_point("pct"), Some(984_000), "41% of 40 minutes");
        assert_eq!(st.resume_point("past"), Some(984_000), "a second past the end is not believed");
        // YouTube's second counts even under 10% (only the percentage is ignored there).
        let early = Item { badge: Some("40:00".into()), resume_secs: Some(90), ..video("early", Some(4)) };
        st.apply(&FeedKey::Section(Section::History), Page { shelves: vec![Shelf { items: vec![early], ..Default::default() }], ..Default::default() }, false);
        assert_eq!(st.resume_point("early"), Some(90_000));
        // Played here since: the card stands for this TV's record, YouTube's second is older.
        st.resume.set_position("exact", 1500, 2400);
        st.refresh_local_progress(Some("exact"));
        assert_eq!(st.resume_point("exact"), Some(1_488_000), "62% of 40 minutes, near this TV's 1500 s");
    }

    #[test]
    fn continue_watching_from_youtube_history() {
        let mut s = Settings::default();
        s.continue_watching_home = true;
        let mut st = Store::new(s);
        let home = FeedKey::Section(Section::Home);
        // Played on this TV only, and earlier on this TV (YouTube knows it too).
        for id in ["tv", "both"] {
            st.resume.remember_video(&video(id, None));
            st.resume.set_position(id, 300, 1000);
        }
        st.apply(&home, home_page(), false);
        assert_eq!(ids(&st, 0), ["both", "tv"]);

        // YouTube's history (every device, most recent first): finished, barely-to-end and
        // repeated ones left out; YouTube's progress kept.
        let mut short = video("short", Some(40));
        short.kind = ItemKind::Short;
        let hist = vec![video("phone", Some(30)), video("done", Some(100)), video("credits", Some(97)), short, video("both", Some(60)), video("phone", Some(30)), video("none", None)];
        st.set_continue_history(Some(hist));
        assert_eq!(ids(&st, 0), ["phone", "both", "tv"], "YouTube's order, then this TV's own");
        assert_eq!(st.cards(&home)[1].item.progress, Some(60));

        // Played here since: first, with this TV's progress.
        st.resume.remember_video(&video("phone", Some(30)));
        st.resume.set_position("phone", 800, 1000);
        st.refresh_local_progress(Some("phone"));
        assert_eq!(ids(&st, 0), ["phone", "both", "tv"]);
        assert_eq!(st.cards(&home)[0].item.progress, Some(80));
        st.resume.set_position("both", 700, 1000);
        st.refresh_local_progress(Some("both"));
        assert_eq!(ids(&st, 0), ["both", "phone", "tv"]);
        assert_eq!(st.cards(&home)[0].item.progress, Some(70));
        // Finished here: gone, though YouTube's history still has it.
        st.resume.set_position("phone", 999, 1000);
        st.refresh_local_progress(Some("phone"));
        assert_eq!(ids(&st, 0), ["both", "tv"]);

        // Signed out / another account: this TV's record only.
        st.set_continue_history(None);
        assert_eq!(ids(&st, 0), ["both", "tv"]);
    }

    #[test]
    fn listed_ai_channels_are_left_out_where_youtube_picks() {
        crate::ai_channels::test_list();
        let by = |id: &str, ch: &str| Item { channel_id: Some(ch.into()), ..video(id, None) };
        let ai = crate::ai_channels::TEST_LISTED;
        let page = || Page {
            shelves: vec![
                Shelf { title: "One".into(), items: vec![by("a", "UChuman"), by("slop", ai), by("b", "UChuman")], ..Default::default() },
                Shelf { title: "Two".into(), items: vec![by("slop2", ai)], ..Default::default() },
                Shelf { title: "Three".into(), items: vec![by("c", "UChuman")], ..Default::default() },
            ],
            ..Default::default()
        };
        let shown = |st: &Store, k: &FeedKey| st.cards(k).iter().map(|c| c.item.id.clone()).collect::<Vec<_>>();
        let home = FeedKey::Section(Section::Home);
        let mut st = Store::new(Settings::default());
        st.apply(&home, page(), false);
        assert_eq!(shown(&st, &home), ["a", "b", "c"]);
        // What the viewer chose keeps them: subscriptions, a playlist, the channel's page.
        for k in [FeedKey::Section(Section::Subscriptions), FeedKey::Section(Section::History), FeedKey::browse("VLPL1", None), FeedKey::browse(ai, None)] {
            st.apply(&k, page(), false);
            assert_eq!(st.cards(&k).len(), 5, "{k:?}");
            assert!(!st.drop_ai_cards(&k));
        }
        // The list came (or a channel was looked up) after the page: its cards go, a row left
        // empty with them, and the rows still hold their own cards.
        st.settings.hide_ai_channels = false;
        st.apply(&home, page(), false);
        assert_eq!(st.cards(&home).len(), 5);
        assert!(!st.drop_ai_cards(&home));
        st.settings.hide_ai_channels = true;
        assert!(st.drop_ai_cards(&home));
        let rows: Vec<_> = st.feed(&home).unwrap().shelves.iter().map(|r| (r.title.clone(), r.range.clone())).collect();
        assert_eq!(rows, [("One".to_string(), 0..2), ("Three".to_string(), 2..3)]);
        assert!(!st.drop_ai_cards(&home));
        // More of a row.
        st.feeds.get_mut(&home).unwrap().shelves[0].continuation = Some("t".into());
        assert_eq!(st.apply_shelf(&home, 0, "t", vec![by("slop3", ai), by("d", "UChuman")], None), 2..3);
        assert_eq!(shown(&st, &home), ["a", "b", "d", "c"]);
    }

    #[test]
    fn continue_watching_keeps_a_listed_channels_video() {
        crate::ai_channels::test_list();
        let mut st = Store::new(Settings { continue_watching_home: true, ..Default::default() });
        let mine = Item { channel_id: Some(crate::ai_channels::TEST_LISTED.into()), ..video("mine", Some(10)) };
        st.set_continue_history(Some(vec![mine]));
        let home = FeedKey::Section(Section::Home);
        st.apply(&home, home_page(), false);
        assert_eq!(ids(&st, 0), ["mine"]);
        assert!(!st.drop_ai_cards(&home));
        st.refresh_continue_row();
        assert_eq!(ids(&st, 0), ["mine"]);
    }

    #[test]
    fn continue_row_keeps_original_titles() {
        let mut s = Settings::default();
        s.continue_watching_home = true;
        s.original_titles = true;
        let mut st = Store::new(s);
        let home = FeedKey::Section(Section::Home);
        st.resume.remember_video(&Item { title: "I'm spending a day with…".into(), ..video("x", None) });
        st.resume.set_position("x", 100, 1000);
        st.apply(&home, home_page(), false);
        // The original title came back for its card (`Work::Branding`).
        st.card_titles.insert("x".into(), "Freiwillig anschaffen?".into());
        st.feeds.get_mut(&home).unwrap().cards[0].title = "Freiwillig anschaffen?".into();
        // The row is built again (history read, a video played): the card keeps it.
        st.set_continue_history(Some(vec![Item { title: "I'm spending a day with…".into(), ..video("x", Some(10)) }]));
        assert_eq!(ids(&st, 0), ["x"]);
        assert_eq!(st.cards(&home)[0].title, "Freiwillig anschaffen?");
        // Setting off: YouTube's title again.
        st.settings.original_titles = false;
        st.refresh_local_progress(None);
        assert_eq!(st.cards(&home)[0].title, "I'm spending a day with…");
    }

    #[test]
    fn continue_watching_row_on_home() {
        let mut s = Settings::default();
        s.continue_watching_home = true;
        let mut st = Store::new(s);
        let home = FeedKey::Section(Section::Home);
        for id in ["x", "b"] {
            st.resume.remember_video(&video(id, None));
        }
        st.resume.set_position("x", 100, 1000);
        st.resume.set_position("b", 500, 1000);
        st.apply(&home, home_page(), false);
        let f = st.feed(&home).unwrap();
        assert!(f.continue_row && f.has_rows());
        assert_eq!(f.shelves[0].title, CONTINUE_WATCHING);
        assert_eq!(ids(&st, 0), ["b", "x"], "most recent first");
        assert_eq!(ids(&st, 1), ["a", "c"], "not twice on Home");
        assert_eq!(st.cards(&home)[0].item.progress, Some(50));

        // A new video watched part way: first in the row, in place; other rows keep their cards.
        let elem_b = st.cards(&home)[0].elem;
        st.resume.remember_video(&video("e", None));
        st.resume.set_position("e", 200, 1000);
        st.refresh_local_progress(None);
        assert_eq!(ids(&st, 0), ["e", "b", "x"]);
        assert_eq!(st.cards(&home)[1].elem, elem_b, "focus stays on the same card");
        assert_eq!(ids(&st, 1), ["a", "c"]);
        assert_eq!(ids(&st, 2), ["d", "e"]);

        // Finished ones leave it; marked as watched too.
        st.resume.set_position("b", 999, 1000);
        st.watched.set(&["x".into()], true, 1);
        st.refresh_local_progress(None);
        assert_eq!(ids(&st, 0), ["e"]);

        // Switched off: the row goes, the other rows stay whole.
        st.settings.continue_watching_home = false;
        st.refresh_continue_row();
        let f = st.feed(&home).unwrap();
        assert!(!f.continue_row);
        assert_eq!(f.shelves.len(), 2);
        assert_eq!(ids(&st, 0), ["a", "c"]);
        assert_eq!(f.cards.len(), 4);

        // On again: back at the top.
        st.settings.continue_watching_home = true;
        st.refresh_continue_row();
        assert_eq!(ids(&st, 0), ["e"]);
        assert_eq!(ids(&st, 2), ["d", "e"]);
    }

    #[test]
    fn more_of_a_row_goes_to_the_row_that_asked_wherever_it_stands_now() {
        let mut s = Settings::default();
        s.continue_watching_home = true;
        let home = FeedKey::Section(Section::Home);
        let rows = || {
            let mut page = home_page();
            page.shelves[0].continuation = Some("t0".into());
            page.shelves[1].continuation = Some("t1".into());
            page
        };
        // "Continue watching" comes in above the rows while the first one loads more.
        let mut st = Store::new(s.clone());
        st.apply(&home, rows(), false);
        assert_eq!(st.begin_shelf(&home, 0).as_deref(), Some("t0"));
        st.resume.remember_video(&video("x", None));
        st.resume.set_position("x", 100, 1000);
        st.refresh_local_progress(None);
        assert_eq!(ids(&st, 0), ["x"]);
        let added = st.apply_shelf(&home, 0, "t0", vec![video("f", None)], None);
        assert_eq!(added.len(), 1);
        assert_eq!(ids(&st, 1), ["a", "b", "c", "f"]);
        assert_eq!(ids(&st, 2), ["d", "e"]);
        let f = st.feed(&home).unwrap();
        assert!(!f.shelves[1].loading && f.shelves[1].continuation.is_none());
        assert_eq!(f.shelves[2].continuation.as_deref(), Some("t1"));

        // The same, and the load fails: the row that asked stops asking, not its neighbour.
        let mut st = Store::new(s);
        st.apply(&home, rows(), false);
        assert_eq!(st.begin_shelf(&home, 1).as_deref(), Some("t1"));
        st.resume.remember_video(&video("x", None));
        st.resume.set_position("x", 100, 1000);
        st.refresh_local_progress(None);
        st.fail_shelf(&home, 1, "t1");
        let f = st.feed(&home).unwrap();
        assert_eq!(f.shelves[1].continuation.as_deref(), Some("t0"), "the first row can still load more");
        assert!(f.shelves[2].continuation.is_none() && !f.shelves[2].loading);
        // An answer for a row that is gone (the feed loaded again) is dropped.
        st.apply(&home, home_page(), false);
        assert_eq!(st.apply_shelf(&home, 1, "t1", vec![video("g", None)], None), 0..0);
    }

    #[test]
    fn searches_left_long_ago_give_their_cards_back() {
        let mut st = Store::new(Settings::default());
        let key = |i: usize| FeedKey::Search { query: format!("q{i}"), params: None };
        let page = |i: usize| Page { shelves: vec![Shelf { items: vec![video(&format!("v{i}"), None)], ..Default::default() }], ..Default::default() };
        // A long session: each search opened, answered and left.
        for i in 0..250 {
            st.search_opened(&key(i));
            st.mark_loading(&key(i));
            st.apply(&key(i), page(i), false);
            st.search_closed(&key(i));
        }
        assert_eq!(st.feeds.len(), SEARCHES_KEPT);
        assert!(st.feed(&key(249)).is_some() && st.feed(&key(245)).is_none());
        // One still open is kept however many come after it, also open twice and left once.
        st.search_opened(&key(0));
        st.search_opened(&key(0));
        st.apply(&key(0), page(0), false);
        st.search_closed(&key(0));
        for i in 300..320 {
            st.search_opened(&key(i));
            st.apply(&key(i), page(i), false);
            st.search_closed(&key(i));
        }
        assert_eq!(st.cards(&key(0)).len(), 1);
        assert_eq!(st.feeds.len(), SEARCHES_KEPT + 1);
        // Opened again: no longer one of those left.
        st.search_opened(&key(319));
        for i in 400..410 {
            st.search_opened(&key(i));
            st.apply(&key(i), page(i), false);
            st.search_closed(&key(i));
        }
        assert!(st.feed(&key(319)).is_some());
        // An answer that comes after its page is gone does not stay for good either.
        for i in 500..520 {
            st.apply(&key(i), page(i), false);
            st.fail(&key(i + 100), "offline".into(), 0);
        }
        assert_eq!(st.feeds.len(), SEARCHES_KEPT + 2);
        // Other feeds are never dropped this way.
        let home = FeedKey::Section(Section::Home);
        st.apply(&home, home_page(), false);
        st.search_closed(&home);
        assert!(st.feed(&home).is_some());
    }

    #[test]
    fn durations() {
        assert_eq!(super::parse_duration("12:34"), Some(754_000));
        assert_eq!(super::parse_duration("1:02:03"), Some(3_723_000));
        assert_eq!(super::parse_duration("LIVE"), None);
    }

    #[test]
    fn notifications_section_availability() {
        use super::Section;
        assert!(Section::Notifications.allowed(true, false, false));
        assert!(!Section::Notifications.allowed(false, false, false), "signed out");
        assert!(!Section::Notifications.allowed(true, true, false), "child mode");
        assert!(Section::Home.allowed(false, true, false));
        // A YouTube Kids profile: what it can open only.
        assert!(!Section::Notifications.allowed(true, false, true));
        assert!(!Section::Library.allowed(true, false, true));
        assert!(!Section::Music.allowed(true, false, true));
        assert!(Section::Home.allowed(true, false, true) && Section::History.allowed(true, false, true));
    }

    #[test]
    fn start_in_falls_back_to_home() {
        use super::Section;
        let mut s = crate::settings::Settings::default();
        s.sections.retain(|k| k != "notifications");
        s.sections.push("notifications".into());
        assert_eq!(Section::boot("notifications", &s, true, false), Section::Notifications);
        assert_eq!(Section::boot("notifications", &s, false, false), Section::Home, "signed out");
        s.child_mode = true;
        assert_eq!(Section::boot("notifications", &s, true, false), Section::Home, "child mode");
        s.child_mode = false;
        s.sections.retain(|k| k != "notifications");
        assert_eq!(Section::boot("notifications", &s, true, false), Section::Home, "turned off");
        // Other sections open as before, in the sidebar or not.
        assert_eq!(Section::boot("music", &s, false, false), Section::Music);
        assert_eq!(Section::boot("nonsense", &s, true, false), Section::Home);
        assert_eq!(Section::boot("music", &s, true, true), Section::Home, "a kids profile");
    }
}
