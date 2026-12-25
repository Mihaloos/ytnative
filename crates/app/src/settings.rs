//! User settings (SmartTube's options that make sense on webOS), persisted as JSON in the app's
//! data directory. Unknown/missing fields fall back to defaults so old files keep loading.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Codec {
    Avc,
    Vp9,
    Av1,
}

/// What happens when a video ends (SmartTube's playback modes).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlaybackMode {
    /// YouTube's up next (the playlist's next item first).
    PlayNext,
    /// Repeat the current video.
    RepeatOne,
    /// The list (playlist / opened list) to its end, then stop.
    ListOnce,
    /// The list, starting over after its last item.
    ListRepeat,
    /// A random item of the list.
    Shuffle,
    /// The list backwards; stop at its first item.
    Reverse,
    /// Pause at the end and show the controls.
    PauseEach,
    /// Leave the player.
    CloseEach,
}

impl PlaybackMode {
    pub const ALL: &'static [PlaybackMode] = &[
        PlaybackMode::PlayNext,
        PlaybackMode::RepeatOne,
        PlaybackMode::ListOnce,
        PlaybackMode::ListRepeat,
        PlaybackMode::Shuffle,
        PlaybackMode::Reverse,
        PlaybackMode::PauseEach,
        PlaybackMode::CloseEach,
    ];

    pub fn label(self) -> &'static str {
        match self {
            PlaybackMode::PlayNext => "Play next",
            PlaybackMode::RepeatOne => "Repeat this video",
            PlaybackMode::ListOnce => "Play the list then stop",
            PlaybackMode::ListRepeat => "Repeat the list",
            PlaybackMode::Shuffle => "Shuffle the list",
            PlaybackMode::Reverse => "Play the list in reverse",
            PlaybackMode::PauseEach => "Pause after each video",
            PlaybackMode::CloseEach => "Close the player after each video",
        }
    }
}

/// Which speed a video starts at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RememberSpeed {
    /// Always the default speed.
    Off,
    /// The last chosen speed becomes the default.
    All,
    PerVideo,
    PerChannel,
}

impl RememberSpeed {
    pub const ALL: &'static [RememberSpeed] = &[RememberSpeed::Off, RememberSpeed::All, RememberSpeed::PerVideo, RememberSpeed::PerChannel];

    pub fn label(self) -> &'static str {
        match self {
            RememberSpeed::Off => "Off",
            RememberSpeed::All => "Same for all videos",
            RememberSpeed::PerVideo => "Per video",
            RememberSpeed::PerChannel => "Per channel",
        }
    }
}

/// How the player's controls look.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlayerStyle {
    /// Two rows of round buttons around the seek bar, with every option at hand.
    SmartTube,
    /// The official YouTube TV app's player: the title at the top, one row of controls.
    YouTube,
}

impl PlayerStyle {
    pub const ALL: &'static [PlayerStyle] = &[PlayerStyle::SmartTube, PlayerStyle::YouTube];

    pub fn label(self) -> &'static str {
        match self {
            PlayerStyle::SmartTube => "SmartTube",
            PlayerStyle::YouTube => "YouTube",
        }
    }
}

/// What OK does while a video plays with the controls hidden.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OkAction {
    Controls,
    ControlsAndPause,
    Pause,
    ToggleSpeed,
}

impl OkAction {
    pub const ALL: &'static [OkAction] = &[OkAction::Controls, OkAction::ControlsAndPause, OkAction::Pause, OkAction::ToggleSpeed];

    pub fn label(self) -> &'static str {
        match self {
            OkAction::Controls => "Show controls only",
            OkAction::ControlsAndPause => "Show controls and pause",
            OkAction::Pause => "Pause only",
            OkAction::ToggleSpeed => "Toggle speed",
        }
    }
}

/// What a pair of remote keys does in the player (CH+ / CH-, fast-forward / rewind), as
/// SmartTube lets them be set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeyPair {
    /// Next / previous video.
    Video,
    /// Seek by the seek step.
    Seek,
    /// Faster / slower.
    Speed,
    /// Next / previous chapter.
    Chapter,
}

impl KeyPair {
    pub const ALL: &'static [KeyPair] = &[KeyPair::Video, KeyPair::Seek, KeyPair::Speed, KeyPair::Chapter];

    pub fn label(self) -> &'static str {
        match self {
            KeyPair::Video => "Previous / next video",
            KeyPair::Seek => "Seek",
            KeyPair::Speed => "Speed",
            KeyPair::Chapter => "Previous / next chapter",
        }
    }
}

/// Puts section `key` back in the sidebar: after the nearest section before it in the default
/// order that is there, so an order the viewer set (the section menu's Move up / down) stays.
pub fn show_section(sections: &mut Vec<String>, key: &str) {
    if sections.iter().any(|k| k == key) {
        return;
    }
    let all: Vec<&str> = crate::store::Section::ALL.iter().map(|s| s.key()).collect();
    let me = all.iter().position(|k| *k == key).unwrap_or(all.len());
    let after = all[..me].iter().rev().find_map(|prev| sections.iter().position(|k| k == prev));
    sections.insert(after.map_or(0, |i| i + 1), key.to_string());
}

/// "Audio delay" in ms, for the playback engine's feeding thread (set from the settings each frame).
pub static AUDIO_DELAY_MS: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// The time shown at the right of the seek bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ControlsTime {
    Remaining,
    /// The wall-clock time the video ends.
    Ending,
    Off,
}

impl ControlsTime {
    pub const ALL: &'static [ControlsTime] = &[ControlsTime::Remaining, ControlsTime::Ending, ControlsTime::Off];

    pub fn label(self) -> &'static str {
        match self {
            ControlsTime::Remaining => "Remaining time",
            ControlsTime::Ending => "Ending time",
            ControlsTime::Off => "Off",
        }
    }
}

/// Playback speeds offered: SmartTube's list up to [`MAX_SPEED`].
pub const SPEEDS: &[f32] = &[0.25, 0.5, 0.75, 0.8, 0.85, 0.9, 0.95, 1.0, 1.05, 1.1, 1.15, 1.2, 1.25, 1.3, 1.4, 1.5, 1.6, 1.7, 1.75, 1.8, 1.9, 2.0];

/// The fastest speed the TV plays (#53). Above 2x the C3's players answer setPlayRate with success
/// and then show a frame every few seconds with no sound (a 60 fps video), or fail within seconds
/// with "server error:40416" (a 30 fps one); LG's own YouTube app stops at 2x as well.
pub const MAX_SPEED: f32 = 2.0;

/// Thumbnail frame choices ("default" = YouTube's / the uploader's picture).
pub const THUMBNAIL_FRAMES: &[&str] = &["default", "start", "middle", "end"];

pub fn thumbnail_frame_label(k: &str) -> &'static str {
    match k {
        "start" => "From the start",
        "middle" => "From the middle",
        "end" => "From the end",
        _ => "YouTube's default",
    }
}

/// A thumbnail-frame setting as DeArrow's frame choice.
pub fn thumbnail_frame(k: &str) -> yt_core::ext::dearrow::FallbackFrame {
    use yt_core::ext::dearrow::FallbackFrame as F;
    match k {
        "start" => F::Start,
        "middle" => F::Middle,
        "end" => F::End,
        _ => F::Default,
    }
}

/// Content countries offered (region code, the country's own name); "" = automatic.
pub const COUNTRIES: &[(&str, &str)] = &[
    ("", "Automatic"),
    ("US", "United States"),
    ("GB", "United Kingdom"),
    ("CA", "Canada"),
    ("AU", "Australia"),
    ("NZ", "New Zealand"),
    ("IE", "Ireland"),
    ("HU", "Magyarország"),
    ("DE", "Deutschland"),
    ("AT", "Österreich"),
    ("CH", "Schweiz"),
    ("FR", "France"),
    ("BE", "Belgique"),
    ("NL", "Nederland"),
    ("LU", "Luxembourg"),
    ("ES", "España"),
    ("PT", "Portugal"),
    ("IT", "Italia"),
    ("PL", "Polska"),
    ("CZ", "Česko"),
    ("SK", "Slovensko"),
    ("SI", "Slovenija"),
    ("HR", "Hrvatska"),
    ("RS", "Србија"),
    ("BA", "Bosna i Hercegovina"),
    ("RO", "România"),
    ("BG", "България"),
    ("GR", "Ελλάδα"),
    ("TR", "Türkiye"),
    ("UA", "Україна"),
    ("RU", "Россия"),
    ("SE", "Sverige"),
    ("NO", "Norge"),
    ("DK", "Danmark"),
    ("FI", "Suomi"),
    ("IS", "Ísland"),
    ("EE", "Eesti"),
    ("LV", "Latvija"),
    ("LT", "Lietuva"),
    ("IL", "ישראל"),
    ("AE", "الإمارات"),
    ("SA", "السعودية"),
    ("EG", "مصر"),
    ("IN", "भारत"),
    ("PK", "پاکستان"),
    ("ID", "Indonesia"),
    ("TH", "ประเทศไทย"),
    ("VN", "Việt Nam"),
    ("PH", "Pilipinas"),
    ("MY", "Malaysia"),
    ("SG", "Singapore"),
    ("JP", "日本"),
    ("KR", "대한민국"),
    ("TW", "臺灣"),
    ("HK", "香港"),
    ("MX", "México"),
    ("BR", "Brasil"),
    ("AR", "Argentina"),
    ("CL", "Chile"),
    ("CO", "Colombia"),
    ("PE", "Perú"),
    ("ZA", "South Africa"),
    ("NG", "Nigeria"),
    ("KE", "Kenya"),
];

/// A content country's name ("" = "Automatic", translated).
pub fn country_name(code: &str) -> String {
    match COUNTRIES.iter().find(|(c, _)| c.eq_ignore_ascii_case(code)) {
        Some(("", n)) => crate::i18n::tr(n).to_string(),
        Some((_, n)) => n.to_string(),
        None => code.to_string(),
    }
}

/// Index of the listed speed closest to `r`.
pub fn speed_index(r: f32) -> usize {
    let r = if r > 0.0 { r } else { 1.0 };
    (0..SPEEDS.len()).min_by(|a, b| (SPEEDS[*a] - r).abs().total_cmp(&(SPEEDS[*b] - r).abs())).unwrap_or(7)
}

/// Screen dimming amounts (percent) and timeouts (seconds; 0 = at once), as SmartTube offers them.
pub const DIM_PERCENTS: &[u32] = &[10, 20, 30, 40, 50, 60, 70, 80, 90, 100];
pub const DIM_TIMEOUTS: &[u32] = &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 1800, 3600, 5400, 7200, 9000, 10800];

/// A screen dimming timeout in words.
pub fn dim_timeout_label(secs: u32) -> String {
    match secs {
        0 => crate::i18n::tr("When pressed").to_string(),
        s if s < 60 => format!("{s} {}", crate::i18n::tr("seconds")),
        s => format!("{} {}", s / 60, crate::i18n::tr("minutes")),
    }
}

/// Sleep timer choices in minutes: off, then half an hour to ten hours in half-hour steps. The
/// timer is set in the player's options and lasts until it pauses playback (it is not saved).
pub const SLEEP_MINS: &[u32] = &[0, 30, 60, 90, 120, 150, 180, 210, 240, 270, 300, 330, 360, 390, 420, 450, 480, 510, 540, 570, 600];

/// "Off" / "1.5 hours" (translated).
pub fn sleep_label(mins: u32) -> String {
    use crate::i18n::tr;
    if mins == 0 {
        return tr("Off").to_string();
    }
    let h = mins as f32 / 60.0;
    format!("{h} {}", tr(if mins == 60 { "hour" } else { "hours" }))
}

/// "Off" / "0.5 seconds" for a duration in milliseconds (translated).
pub fn ms_label(ms: u32) -> String {
    if ms == 0 {
        return crate::i18n::tr("Off").to_string();
    }
    let v = ms as f32 / 1000.0;
    format!("{v} {}", crate::i18n::tr(if ms == 1000 { "second" } else { "seconds" }))
}

/// "5 seconds" (translated).
pub fn secs_label(n: u32) -> String {
    format!("{n} {}", crate::i18n::tr(if n == 1 { "second" } else { "seconds" }))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SbAction {
    Off,
    Skip,
    SkipWithToast,
    Ask,
}

/// A channel reported as AI (`Settings::ai_reported`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReportedChannel {
    pub name: String,
    /// Its address (".../@handle"), and its id when known: cards name one or the other.
    pub url: String,
    pub id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    // Playback
    pub max_height: u32,
    pub min_height: u32,
    pub codec: Codec,
    /// Play HDR (PQ/HLG) formats when a video has them (engine B).
    pub hdr: bool,
    pub speed: f32,
    pub remember_speed: RememberSpeed,
    /// Speeds remembered per channel (by channel name).
    pub speed_by_channel: std::collections::HashMap<String, f32>,
    /// The speed OK switches to ("Toggle speed"): the last speed other than 1.0 chosen.
    pub toggle_speed: f32,
    pub seek_step_secs: u32,
    pub playback_mode: PlaybackMode,
    pub resume_playback: bool,
    /// Resume videos shorter than 5 minutes too (off: they start over).
    pub resume_short_videos: bool,
    /// Resume live streams where they were left.
    pub resume_live: bool,
    /// A live stream watched near its live edge that falls behind (a rebuffer, a pause) jumps
    /// back to the edge when it plays again.
    pub keep_live: bool,
    /// Hide the controls after this many seconds (0 = never).
    pub hud_timeout_secs: u32,
    pub show_clock: bool,
    /// A clock at the top right of the video lists.
    pub clock_on_pages: bool,
    /// Left on the leftmost tile opens the sidebar (off: only BACK does).
    pub left_opens_sidebar: bool,
    /// Signed out, the sign-in screen opens at start (off: the app is used without an account,
    /// signing in stays in Settings) (#45).
    pub ask_sign_in: bool,
    /// "Who's watching?" at start when there is more than one account; off by default (a new
    /// name, so the "on" saved by the first builds is not kept).
    pub ask_who_at_start: bool,
    /// "What's new" (the release notes) at the first start after an update (`whats_new.rs`).
    pub show_whats_new: bool,
    /// Videos start on the faster clients, and move on to the TV client's URLs (prepared in the
    /// background) when YouTube cuts those off; off: the TV client first (slower start).
    /// On by default (`yt_core::streams::set_fast_start`); saved under a new name, so the "off"
    /// of the builds that tried it out is not kept.
    #[serde(rename = "fast_video_start")]
    pub fast_start: bool,
    /// The version the app last started as: a newer one at the start shows what's new.
    pub last_seen_version: String,
    pub controls_time: ControlsTime,
    pub ok_action: OkAction,
    /// CH+ / CH- in the player.
    pub channel_keys: KeyPair,
    /// Fast-forward / rewind in the player.
    pub ff_keys: KeyPair,
    /// Audio later (plus) or earlier (minus) than the picture, ms: lip-sync with a soundbar or
    /// Bluetooth audio. Engine B only (it plays every video it can while this is set).
    pub audio_delay_ms: i32,
    /// Seeking moves a target on the seek bar; OK jumps there, BACK cancels (off: at once).
    pub seek_confirm: bool,
    /// A button for the video's quality among the player's controls (#83).
    pub quality_button: bool,
    /// A button for the video zoom among the player's controls (#83).
    pub zoom_button: bool,
    /// The player's subtitles button switches them on and off; held, it opens the languages
    /// (off: a press opens them when there are several) (#83).
    pub subtitle_hold: bool,
    /// The new chapter's title, briefly, when playback enters it.
    pub chapter_notification: bool,
    /// The look of the player's controls.
    pub player_style: PlayerStyle,
    /// Screen dimming in the player (SmartTube's "Screen off"): how dark, in percent (100 = black).
    pub screen_off_dimming: u32,
    /// Seconds without a key press before the armed dimming starts; 0 = the button dims at once.
    pub screen_off_timeout_secs: u32,
    /// The dimming button is on (armed timeout, or a partial dim that carries over to the next video).
    pub screen_off_armed: bool,
    /// In a Shorts list, a Short repeats at its end instead of moving on.
    pub loop_shorts: bool,
    /// Number keys 0..9 seek to 0..90 % of the video.
    pub seek_number_keys: bool,
    /// With the controls hidden, BACK has to be pressed twice to leave the player.
    pub double_back_exit: bool,
    /// Show the controls when the next video starts by itself (or with next / previous).
    pub hud_on_next_video: bool,
    /// "Play next" is kept when the app closes and comes back at the next start.
    pub keep_play_next: bool,
    /// Preferred audio language code ("" = the video's original track).
    pub audio_language: String,
    // Subtitles
    pub subtitles: bool,
    pub subtitle_language: String,
    pub subtitle_auto_translate: bool,
    pub subtitle_size: u32,
    pub subtitle_bottom_offset: u32,
    /// "white" | "yellow" | "cyan".
    pub subtitle_color: String,
    /// "outline", "shadow" or "box".
    pub subtitle_style: String,
    /// Subtitle font: "default", "sans", "serif", "mono", "roboto".
    pub subtitle_font: String,
    /// Bold subtitles (off: the font's regular weight).
    pub subtitle_bold: bool,
    /// Background opacity 0..=100.
    pub subtitle_background: u32,
    /// Subtitles switched on / off or a language chosen while watching a channel are remembered
    /// for that channel.
    pub subtitles_per_channel: bool,
    // SponsorBlock / DeArrow / RYD
    pub sponsorblock: bool,
    pub sb_sponsor: SbAction,
    pub sb_intro: SbAction,
    pub sb_outro: SbAction,
    pub sb_interaction: SbAction,
    pub sb_selfpromo: SbAction,
    pub sb_music_offtopic: SbAction,
    pub sb_preview: SbAction,
    pub sb_filler: SbAction,
    /// The highlight point: skip = jump to it when the video starts, ask = offer the jump.
    pub sb_highlight: SbAction,
    pub sb_skip_once: bool,
    /// Segment markers on the seek bar (all categories)...
    pub sb_markers: bool,
    /// YouTube's "most replayed" graph above the seek bar while it has the focus.
    pub most_replayed: bool,
    /// A warning over everything while the TV's chip runs hot or its processor is busy (#67),
    /// from Glasshouse's figures where it runs on the TV, else read by the app ([`crate::tvhealth`]).
    pub tv_warnings: bool,
    /// The temperature (°C) at or above which it warns.
    pub tv_warn_temp: u32,
    /// The processor load (%) at or above which it warns.
    pub tv_warn_cpu: u32,
    /// ...except these categories (API names: "sponsor", "intro", ...).
    pub sb_marker_hidden: Vec<String>,
    /// Segments shorter than this are not skipped (0 = all are).
    pub sb_min_segment_ms: u32,
    /// Channels (by name) SponsorBlock leaves alone.
    pub sb_excluded_channels: Vec<String>,
    /// Ask SponsorBlock's alternative server first.
    pub sb_alt_server: bool,
    /// A notice when YouTube marks the video as containing paid promotion.
    pub sb_paid_notice: bool,
    pub dearrow_titles: bool,
    pub dearrow_thumbnails: bool,
    /// Videos DeArrow has no thumbnail for: "default" (keep it), "start", "middle", "end"
    /// (YouTube's frames).
    pub dearrow_fallback: String,
    pub return_dislikes: bool,
    // Content filters
    pub hide_shorts_home: bool,
    pub hide_shorts_subscriptions: bool,
    pub hide_shorts_search: bool,
    pub hide_shorts_history: bool,
    pub hide_shorts_channels: bool,
    pub hide_watched_notifications: bool,
    pub hide_watched_watch_later: bool,
    /// Shorts hidden in every list (channel pages and history too).
    pub hide_shorts_everywhere: bool,
    pub hide_watched_home: bool,
    /// Home starts with a "Continue watching" row: the videos left part way (on this TV, and on
    /// other devices when signed in).
    pub continue_watching_home: bool,
    pub hide_watched_subscriptions: bool,
    pub hide_upcoming_home: bool,
    pub hide_upcoming_subscriptions: bool,
    pub hide_upcoming_channels: bool,
    /// Live and past live streams hidden in Subscriptions.
    pub hide_streams_subscriptions: bool,
    pub hide_mixes: bool,
    /// Members-only videos hidden in every list (YouTube's "Members only" badge).
    pub hide_members_only: bool,
    /// Channels on AiSList stay out of what YouTube recommends (`crate::ai_channels`).
    pub hide_ai_channels: bool,
    /// Channels reported to AiSList from here: hidden like the listed ones until the list has them.
    pub ai_reported: Vec<ReportedChannel>,
    pub blocked_channels: Vec<String>,
    /// "auto" (YouTube's account setting decides), "on" or "off" (no history pings, no resume
    /// positions saved).
    pub watch_history: String,
    /// Searches are recorded (off: the history is cleared and nothing is recorded).
    pub search_history: bool,
    /// Search types on the TV's own keyboard (where the TV has one); off: ytnative's keys. Switched
    /// off by itself when the TV's keyboard crashed the app (#49, `textin::check_crash_mark`).
    pub tv_keyboard: bool,
    // Interface
    pub sections: Vec<String>,
    /// Video titles as their uploader wrote them (oEmbed), not YouTube's translation of them.
    pub original_titles: bool,
    /// The viewer's own names for sidebar sections: (section key, name).
    pub section_names: Vec<(String, String)>,
    /// Channels / playlists pinned to the sidebar: (title, browse id, params).
    pub pinned: Vec<(String, String, Option<String>)>,
    /// The account each pinned playlist belongs to: (browse id, account id; "" signed out). A
    /// playlist can be the account's own (private), so the sidebar shows it for that account only
    /// (#71). Channels and the lists every account has (Watch later, Liked) are not listed.
    pub pinned_accounts: Vec<(String, String)>,
    pub boot_section: String,
    /// Subscriptions opens on the video selected there last, loading the newer ones above it, as
    /// SmartTube's "Remember position in Subscriptions" (#38).
    pub remember_subs_position: bool,
    /// OLED protection: blank the screen after this many seconds without input while no video
    /// plays (0 = never; the TV's own screensaver still runs). Saved in minutes before (#32).
    pub idle_blank_secs: u32,
    pub time_24h: bool,
    /// "red" | "blue" | "green" | "purple" | "orange".
    pub accent: String,
    pub ui_language: String,
    /// Region of YouTube's content (InnerTube `gl`), "" = automatic.
    pub content_country: String,
    /// Card thumbnails: "default" (the uploader's), "start", "middle" or "end" (YouTube's frames).
    pub thumbnail_frame: String,
    /// Channels page sorted alphabetically (off: YouTube's order, last viewed first).
    pub channels_alphabetical: bool,
    // Remote
    pub lounge_enabled: bool,
    /// A message when a phone connects / disconnects.
    pub lounge_connect_notice: bool,
    /// Leave the player when the phone disconnects.
    pub lounge_close_on_disconnect: bool,
    /// Videos started from the phone stay out of the watch history.
    pub lounge_no_history: bool,
    /// True black background (OLED).
    pub black_background: bool,
    /// The background's colour (`ui::BACKGROUNDS`) while it is not black.
    pub background: String,
    /// Title and channel under every thumbnail (SmartTube style).
    pub titles_under: bool,
    /// Screen size in percent (90..=100): shrinks the UI for TVs that overscan.
    pub ui_scale: u8,
    /// Card menu: item kinds in display order (see `screens::menu::CARD_ITEMS`) and the hidden ones.
    pub card_menu: Vec<String>,
    pub card_menu_hidden: Vec<String>,
    /// Cards per grid row / shelf: 3 (large), 4 (default) or 5 (small).
    pub card_columns: u8,
    /// Playback engine: "system" (engine A, the TV's DASH player) or "auto" (engine B for 4K / VP9 / AV1).
    pub engine: String,
    /// Actions of the red, green, yellow and blue remote buttons ("none", "search", "settings",
    /// "accounts", "subtitles", "speed", "comments", "video info", "chapters", "switch child", "screen off",
    /// "mini player").
    pub color_keys: [String; 4],
    /// Proxy for app traffic (http://, socks5://, socks5h://); empty = direct. Applies on restart.
    pub proxy_url: String,
    /// DNS-over-HTTPS: "off", "cloudflare", "google" ("quad9", no longer offered, means off). Applies on restart.
    pub doh: String,
    /// Answer DIAL discovery so the TV is in the phone's cast menu.
    pub dial_enabled: bool,
    pub device_name: String,
    // Parental
    pub child_mode: bool,
    pub settings_pin: String,
    /// The TV's capabilities were read once (first start) and the playback settings set from them.
    pub device_checked: bool,
    /// The starting choices of this build ([`Settings::apply_own_defaults`]) already made.
    pub own_defaults: u32,
    /// The little one's Home is the one in use (without an account; the red button switches).
    pub little_home: bool,
    /// YouTube's restricted mode for lists, search and suggestions.
    pub restricted: bool,
    /// Every video starts as sound alone over a black screen (the player's options switch it per
    /// run; see `audio_only.rs`).
    pub audio_only: bool,
    /// The "Video details" panel over the playing video (off by default).
    pub video_details: bool,
    /// A live stream's player offers its live chat (beside the video). The chat is polled every
    /// few seconds, but only while its panel is open.
    pub live_chat: bool,
    /// The Notifications sidebar section was added to this viewer's sections once (settings
    /// saved before it existed get it on their first start; turned off, it stays off).
    pub notifications_offered: bool,
    /// "Same volume for every video": loud videos are turned down to YouTube's reference level
    /// (`loudness.rs`), as YouTube's own players do.
    pub same_volume: bool,
    /// A soft glow in the colours of the picture in the bars around a video that does not fill
    /// the screen (YouTube's ambient mode).
    pub ambient_mode: bool,
    /// Play a muted preview inside the focused video card's thumbnail (`preview.rs`).
    pub video_previews: bool,
    /// Publish videos as cards in the TV's home "Recommended" row (`recommended.rs`), which LG
    /// Home and the third-party homes (Glasshouse) read from the application manager.
    pub home_recommendations: bool,
    /// What those cards show: "subscriptions" (the newest videos of the Subscriptions feed, as
    /// before), "recommended" (YouTube's what-to-watch page), or "channel|{browse id}|{params}|{title}".
    pub home_row_source: String,
    /// BACK in the player keeps the video playing in a small window over the page under it
    /// (`mini.rs`), instead of stopping it. Off until chosen: an experiment.
    pub mini_player: bool,
    /// The corner the mini player's window sits in: 0 top left, 1 top right, 2 bottom left,
    /// 3 bottom right.
    pub mini_corner: u8,
    /// The mini player's size: 0 small, 1 medium, 2 large (`mini::SIZES`).
    pub mini_size: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            max_height: 1080,
            min_height: 720,
            codec: Codec::Avc,
            hdr: false,
            speed: 1.0,
            remember_speed: RememberSpeed::Off,
            speed_by_channel: Default::default(),
            toggle_speed: 1.5,
            seek_step_secs: 10,
            playback_mode: PlaybackMode::PlayNext,
            resume_playback: true,
            resume_short_videos: false,
            resume_live: true,
            keep_live: false,
            hud_timeout_secs: 3,
            show_clock: true,
            clock_on_pages: false,
            left_opens_sidebar: true,
            ask_sign_in: true,
            ask_who_at_start: false,
            show_whats_new: true,
            fast_start: true,
            last_seen_version: String::new(),
            controls_time: ControlsTime::Remaining,
            ok_action: OkAction::Controls,
            channel_keys: KeyPair::Video,
            ff_keys: KeyPair::Seek,
            seek_confirm: false,
            quality_button: false,
            zoom_button: false,
            subtitle_hold: false,
            audio_delay_ms: 0,
            chapter_notification: false,
            player_style: PlayerStyle::SmartTube,
            screen_off_dimming: 100,
            screen_off_timeout_secs: 0,
            screen_off_armed: false,
            loop_shorts: true,
            seek_number_keys: true,
            double_back_exit: false,
            hud_on_next_video: false,
            keep_play_next: false,
            audio_language: String::new(),
            subtitles: false,
            subtitle_language: "en".into(),
            subtitle_auto_translate: false,
            subtitle_size: 44,
            subtitle_style: "outline".into(),
            subtitle_font: "default".into(),
            subtitle_bold: false,
            subtitle_bottom_offset: 90,
            subtitle_color: "white".into(),
            subtitle_background: 72,
            subtitles_per_channel: true,
            sponsorblock: true,
            sb_sponsor: SbAction::SkipWithToast,
            sb_intro: SbAction::Off,
            sb_outro: SbAction::Off,
            sb_interaction: SbAction::Off,
            sb_selfpromo: SbAction::SkipWithToast,
            sb_music_offtopic: SbAction::Off,
            sb_preview: SbAction::Off,
            sb_filler: SbAction::Off,
            sb_highlight: SbAction::Ask,
            sb_skip_once: true,
            sb_markers: true,
            most_replayed: true,
            tv_warnings: false,
            tv_warn_temp: 85,
            tv_warn_cpu: 95,
            sb_marker_hidden: Vec::new(),
            sb_min_segment_ms: 5000,
            sb_excluded_channels: Vec::new(),
            sb_alt_server: false,
            sb_paid_notice: false,
            dearrow_titles: false,
            dearrow_thumbnails: false,
            dearrow_fallback: "default".into(),
            return_dislikes: true,
            hide_shorts_home: false,
            hide_shorts_subscriptions: false,
            hide_shorts_search: false,
            hide_shorts_history: false,
            hide_shorts_channels: false,
            hide_watched_notifications: false,
            hide_watched_watch_later: false,
            hide_shorts_everywhere: false,
            hide_watched_home: false,
            continue_watching_home: false,
            hide_watched_subscriptions: false,
            hide_upcoming_home: false,
            hide_upcoming_subscriptions: false,
            hide_upcoming_channels: false,
            hide_streams_subscriptions: false,
            hide_mixes: false,
            hide_members_only: false,
            hide_ai_channels: true,
            ai_reported: Vec::new(),
            blocked_channels: Vec::new(),
            watch_history: "auto".into(),
            search_history: true,
            tv_keyboard: true,
            pinned: Vec::new(),
            pinned_accounts: Vec::new(),
            section_names: Vec::new(),
            original_titles: false,
            // Shorts, My videos and Kids are offered in the sidebar settings, off at first.
            sections: crate::store::Section::ALL
                .iter()
                .filter(|s| !matches!(s, crate::store::Section::Shorts | crate::store::Section::MyVideos | crate::store::Section::Kids))
                .map(|s| s.key().to_string())
                .collect(),
            boot_section: "home".into(),
            remember_subs_position: false,
            idle_blank_secs: 0,
            time_24h: true,
            accent: "red".into(),
            ui_language: "system".into(),
            content_country: "".into(),
            thumbnail_frame: "default".into(),
            channels_alphabetical: false,
            lounge_enabled: true,
            lounge_connect_notice: false,
            lounge_close_on_disconnect: false,
            lounge_no_history: false,
            black_background: false,
            background: "dark gray".into(),
            titles_under: true,
            ui_scale: 100,
            card_menu: crate::screens::menu::CARD_ITEMS.iter().map(|(k, _)| k.to_string()).collect(),
            card_menu_hidden: Vec::new(),
            card_columns: 4,
            engine: "system".into(),
            color_keys: ["none".into(), "subtitles".into(), "speed".into(), "search".into()],
            proxy_url: String::new(),
            doh: "off".into(),
            dial_enabled: true,
            device_name: "ytnative".into(),
            child_mode: false,
            settings_pin: String::new(),
            device_checked: false,
            own_defaults: 0,
            little_home: false,
            restricted: false,
            audio_only: false,
            video_details: false,
            live_chat: true,
            notifications_offered: true,
            same_volume: true,
            ambient_mode: true,
            video_previews: false,
            home_recommendations: false,
            home_row_source: "subscriptions".into(),
            mini_player: false,
            mini_corner: 3,
            mini_size: 1,
        }
    }
}

/// What the card row ytnative publishes to the TV's home shows.
impl Settings {
    /// The background as its option names it (`ui::BACKGROUNDS`): black is a setting of its own,
    /// as it was the only choice once.
    pub fn background_name(&self) -> &str {
        if self.black_background { "black" } else { &self.background }
    }

    pub fn set_background_name(&mut self, name: &str) {
        self.black_background = name == "black";
        if !self.black_background {
            self.background = name.to_string();
        }
    }

    /// A source that names a channel: (browse id, params, title).
    pub fn channel_source(source: &str) -> Option<(String, Option<String>, String)> {
        let rest = source.strip_prefix("channel|")?;
        let mut parts = rest.splitn(3, '|');
        let id = parts.next().filter(|s| !s.is_empty())?.to_string();
        let params = parts.next().filter(|s| !s.is_empty()).map(str::to_string);
        let title = parts.next().unwrap_or("").to_string();
        Some((id, params, title))
    }

    /// The setting value that puts a channel's videos in the TV's home row.
    pub fn home_row_from_channel(id: &str, params: Option<&str>, title: &str) -> String {
        format!("channel|{id}|{}|{title}", params.unwrap_or(""))
    }

    pub fn home_row_channel(&self) -> Option<(String, Option<String>, String)> {
        Self::channel_source(&self.home_row_source)
    }

    pub fn home_row_is_recommended(&self) -> bool {
        self.home_row_source == "recommended"
    }

    pub fn home_row_label(&self) -> String {
        match self.home_row_channel() {
            Some((_, _, title)) if !title.trim().is_empty() => title,
            Some(_) => crate::i18n::tr("A channel").to_string(),
            None if self.home_row_is_recommended() => crate::i18n::tr("Recommended").to_string(),
            None => crate::i18n::tr("Subscriptions").to_string(),
        }
    }

    /// "The TV Home row shows" values: (label, value): the Subscriptions feed first (the default),
    /// then YouTube's recommended page, then the channels pinned to the sidebar. The channel the
    /// row shows stays in the list even when it is no longer pinned.
    pub fn home_row_options(&self) -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> = vec![
            (crate::i18n::tr("Subscriptions").to_string(), "subscriptions".to_string()),
            (crate::i18n::tr("Recommended").to_string(), "recommended".to_string()),
        ];
        for (title, id, params) in self.pinned.iter().filter(|(_, id, _)| id.starts_with("UC")) {
            let value = Self::home_row_from_channel(id, params.as_deref(), title);
            if !v.iter().any(|(_, x)| *x == value) {
                v.push((title.clone(), value));
            }
        }
        if !v.iter().any(|(_, x)| *x == self.home_row_source) {
            v.push((self.home_row_label(), self.home_row_source.clone()));
        }
        v
    }

    /// Steps "The TV Home row shows" `dir` values (LEFT / RIGHT or a pick from its list).
    pub fn step_home_row_source(&mut self, dir: i32) {
        let opts = self.home_row_options();
        let i = opts.iter().position(|(_, v)| *v == self.home_row_source).unwrap_or(0) as i32;
        self.home_row_source = opts[((i + dir).rem_euclid(opts.len() as i32)) as usize].1.clone();
    }
}

/// A pinned page that belongs to the account it was pinned under: a YouTube playlist other than
/// the ones every account has.
pub fn pin_is_per_account(browse_id: &str) -> bool {
    browse_id.starts_with("VL") && !matches!(browse_id, "VLWL" | "VLLL" | "VLLM")
}

/// Pinned pages per account (#71).
/// Raised when [`Settings::apply_own_defaults`] gets a new choice to make.
const OWN_DEFAULTS: u32 = 4;

impl Settings {
    /// The starting choices of this build, made once, over settings saved by the original app
    /// too: Czech, videos that are not cut off partway, "Continue watching" on Home, and nothing
    /// to click away at the start; since the second round, 1080p (quicker to start than 4K),
    /// restricted mode and the red button between the children's Homes; since the third, twelve
    /// videos on the screen at once; since the fourth, the TV's keyboard again (its microphone),
    /// which a crash since repaired had turned off. A later change in Settings stays. True: something to save.
    pub fn apply_own_defaults(&mut self) -> bool {
        if self.own_defaults >= OWN_DEFAULTS {
            return false;
        }
        let made = std::mem::replace(&mut self.own_defaults, OWN_DEFAULTS);
        self.tv_keyboard = true;
        if made >= 3 {
            return true;
        }
        self.card_columns = 6;
        if made >= 2 {
            return true;
        }
        self.max_height = self.max_height.min(1080);
        self.min_height = self.min_height.min(self.max_height);
        self.restricted = true;
        if self.color_keys[0] == "none" {
            self.color_keys[0] = "switch child".into();
        }
        if made >= 1 {
            return true;
        }
        self.fast_start = false;
        self.continue_watching_home = true;
        self.show_whats_new = false;
        self.ask_sign_in = false;
        self.ask_who_at_start = false;
        if self.ui_language == "system" {
            self.ui_language = "cs".into();
        }
        if self.content_country.is_empty() {
            self.content_country = "CZ".into();
        }
        true
    }

    /// Pins a page to the sidebar for the account `account` ("" signed out).
    pub fn pin(&mut self, title: String, browse_id: String, params: Option<String>, account: &str) {
        if pin_is_per_account(&browse_id) {
            self.pinned_accounts.retain(|(id, _)| *id != browse_id);
            self.pinned_accounts.push((browse_id.clone(), account.to_string()));
        }
        // Pinned under another account before: it moves to this one.
        if !self.pinned.iter().any(|p| p.1 == browse_id) {
            self.pinned.push((title, browse_id, params));
        }
    }

    pub fn unpin(&mut self, browse_id: &str) {
        self.pinned.retain(|p| p.1 != browse_id);
        self.pinned_accounts.retain(|(id, _)| id != browse_id);
    }

    /// Whether the pinned page `browse_id` shows for the account `account`. A playlist pinned
    /// before pins were kept per account shows for every account until the next switch
    /// ([`Settings::bind_pins`]).
    pub fn pin_shown_for(&self, browse_id: &str, account: &str) -> bool {
        !pin_is_per_account(browse_id) || self.pinned_accounts.iter().find(|(id, _)| id == browse_id).is_none_or(|(_, a)| a == account)
    }

    /// Before switching away from `account`: the playlists pinned without an account (before
    /// this was kept) are taken as its own.
    pub fn bind_pins(&mut self, account: &str) {
        let unbound: Vec<String> =
            self.pinned.iter().map(|p| p.1.clone()).filter(|id| pin_is_per_account(id) && !self.pinned_accounts.iter().any(|(b, _)| b == id)).collect();
        self.pinned_accounts.extend(unbound.into_iter().map(|id| (id, account.to_string())));
    }
}

impl Settings {
    fn path() -> std::path::PathBuf {
        yt_core::paths::data_file("settings.json")
    }

    pub fn load() -> Settings {
        let raw: Option<serde_json::Value> = std::fs::read_to_string(Self::path()).ok().and_then(|s| serde_json::from_str(&s).ok());
        Self::from_json(raw)
    }

    fn from_json(raw: Option<serde_json::Value>) -> Settings {
        let Some(v) = raw else { return Settings::default() };
        let mut s: Settings = serde_json::from_value(v.clone()).unwrap_or_else(|_| Self::lenient(&v));
        s.migrate(&v);
        s
    }

    /// A file with a value this build cannot read (an option of a newer version, a hand edit):
    /// keep every other saved choice instead of starting over (which the next save would make
    /// permanent). Each field is taken over only if it still reads.
    fn lenient(v: &serde_json::Value) -> Settings {
        let Some(obj) = v.as_object() else { return Settings::default() };
        let Ok(serde_json::Value::Object(mut merged)) = serde_json::to_value(Settings::default()) else { return Settings::default() };
        for (k, val) in obj {
            let before = merged.insert(k.clone(), val.clone());
            if serde_json::from_value::<Settings>(serde_json::Value::Object(merged.clone())).is_err() {
                crate::log(&format!("settings: unreadable value for {k:?} ignored"));
                match before {
                    Some(b) => merged.insert(k.clone(), b),
                    None => merged.remove(k),
                };
            }
        }
        serde_json::from_value(serde_json::Value::Object(merged)).unwrap_or_default()
    }

    /// Carries older single options over to the ones that replaced them.
    fn migrate(&mut self, v: &serde_json::Value) {
        let has = |k: &str| v.get(k).is_some();
        // Speeds above the TV's fastest were offered before 0.2.87.
        self.speed = self.speed.min(MAX_SPEED);
        self.toggle_speed = self.toggle_speed.min(MAX_SPEED);
        for r in self.speed_by_channel.values_mut() {
            *r = r.min(MAX_SPEED);
        }
        // The idle blank was set in minutes before 30 seconds could be chosen.
        if !has("idle_blank_secs") {
            if let Some(m) = v.get("idle_blank_mins").and_then(|m| m.as_u64()) {
                self.idle_blank_secs = (m as u32).saturating_mul(60);
            }
        }
        // Sections YouTube took away (Trending: its browse id answers HTTP 400 to every client since
        // 2025) leave the sidebar and the start choice.
        self.sections.retain(|k| crate::store::Section::from_key(k).is_some());
        if crate::store::Section::from_key(&self.boot_section).is_none() {
            self.boot_section = "home".into();
        }
        // Settings saved before the TV's capabilities were read: the playback choices in them may
        // be the viewer's own (1080p, H.264, the system player look the same as the old defaults),
        // so only a first start (no settings yet) is set from the TV.
        if !has("device_checked") {
            self.device_checked = true;
        }
        // The Notifications section came after these settings were saved: show it once, in its
        // place in the sidebar's order (signed out, the sidebar leaves it out anyway).
        if !has("notifications_offered") {
            let key = crate::store::Section::Notifications.key().to_string();
            if !self.sections.contains(&key) {
                self.sections.push(key);
                let order: Vec<&str> = crate::store::Section::ALL.iter().map(|x| x.key()).collect();
                self.sections.sort_by_key(|x| order.iter().position(|o| o == x).unwrap_or(99));
            }
            self.notifications_offered = true;
        }
        if !has("playback_mode") {
            self.playback_mode = match v["repeat"].as_str() {
                Some("Off") => PlaybackMode::PauseEach,
                Some("One") => PlaybackMode::RepeatOne,
                Some("List") => PlaybackMode::ListRepeat,
                _ => PlaybackMode::PlayNext,
            };
        }
        if !has("remember_speed") && v["remember_speed_per_channel"].as_bool() == Some(true) {
            self.remember_speed = RememberSpeed::PerChannel;
        }
        if !has("controls_time") && v["show_ending_time"].as_bool() == Some(false) {
            self.controls_time = ControlsTime::Off;
        }
        if !has("hide_watched_home") && v["hide_watched"].as_bool() == Some(true) {
            self.hide_watched_home = true;
            self.hide_watched_subscriptions = true;
        }
        // Card-menu kinds added later go where the default order has them, not at the end.
        let defaults: Vec<&str> = crate::screens::menu::CARD_ITEMS.iter().map(|(k, _)| *k).collect();
        for (i, k) in defaults.iter().enumerate() {
            if !self.card_menu.iter().any(|x| x == k) {
                let after = defaults[..i].iter().rev().find_map(|p| self.card_menu.iter().position(|x| x == p));
                self.card_menu.insert(after.map_or(0, |a| a + 1), k.to_string());
            }
        }
        if !has("hide_upcoming_home") && v["hide_upcoming"].as_bool() == Some(true) {
            self.hide_upcoming_home = true;
            self.hide_upcoming_subscriptions = true;
            self.hide_upcoming_channels = true;
        }
    }

    pub fn save(&self) {
        // write_atomic writes over the file in place where the folder takes no new files (issue #13).
        if let Err(e) = yt_core::fsutil::save_json(&Self::path(), self) {
            crate::log(&format!("settings: {e:#}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_fields_take_defaults() {
        let s: Settings = serde_json::from_str(r#"{"max_height": 2160}"#).unwrap();
        assert_eq!(s.max_height, 2160);
        assert_eq!(s.seek_step_secs, 10);
        assert!(s.sponsorblock);
    }

    #[test]
    fn old_options_migrate() {
        let v = serde_json::json!({"repeat": "One", "remember_speed_per_channel": true, "show_ending_time": false, "hide_watched": true});
        let s = Settings::from_json(Some(v));
        assert!(s.hide_watched_home && s.hide_watched_subscriptions && !s.hide_upcoming_home);
        assert_eq!(s.playback_mode, PlaybackMode::RepeatOne);
        assert_eq!(s.remember_speed, RememberSpeed::PerChannel);
        let fast = Settings::from_json(Some(serde_json::json!({"speed": 3.0, "toggle_speed": 2.5, "speed_by_channel": {"Chan": 4.0}})));
        assert_eq!((fast.speed, fast.toggle_speed, fast.speed_by_channel["Chan"]), (2.0, 2.0, 2.0), "speeds above 2x were offered before");
        assert_eq!(s.controls_time, ControlsTime::Off);
        let s = Settings::from_json(Some(serde_json::json!({"playback_mode": "Shuffle", "repeat": "One"})));
        assert_eq!(s.playback_mode, PlaybackMode::Shuffle);
    }

    #[test]
    fn the_home_row_starts_on_subscriptions() {
        let s = Settings::from_json(Some(serde_json::json!({"max_height": 720})));
        assert_eq!(s.home_row_source, "subscriptions");
    }

    #[test]
    fn the_home_row_shows_the_source_it_names() {
        // Any source this build does not know falls back to the Subscriptions feed.
        let mut s = Settings::from_json(Some(serde_json::json!({"home_row_source": "whatever"})));
        assert_eq!((s.home_row_channel(), s.home_row_is_recommended()), (None, false));
        assert_eq!(s.home_row_label(), "Subscriptions");
        // YouTube's recommended page.
        s.home_row_source = "recommended".into();
        assert!(s.home_row_is_recommended());
        // A channel: its title may hold the separator.
        let mut s = Settings::from_json(Some(serde_json::json!({"home_row_source": "channel|UCabc|p1|NASA | Live"})));
        assert_eq!(s.home_row_channel(), Some(("UCabc".into(), Some("p1".into()), "NASA | Live".into())));
        assert_eq!(s.home_row_label(), "NASA | Live");
        // Left/right steps through the sources; a channel that is not pinned leaves the list when
        // another source is picked (its page or the settings' pinned channels bring it back).
        s.step_home_row_source(-1);
        assert_eq!(s.home_row_source, "recommended");
        s.step_home_row_source(-1);
        assert_eq!(s.home_row_source, "subscriptions");
        // Pinned channels join the list, after Recommended.
        let mut s = Settings::default();
        s.pinned.push(("Chan".into(), "UCchan".into(), None));
        let opts: Vec<String> = s.home_row_options().into_iter().map(|(l, _)| l).collect();
        assert_eq!(opts, ["Subscriptions", "Recommended", "Chan"]);
        s.step_home_row_source(-1);
        assert_eq!(s.home_row_channel().map(|(id, p, t)| (id, p, t)), Some(("UCchan".into(), None, "Chan".into())));
    }

    #[test]
    fn saved_settings_keep_their_playback_choices() {
        // Saved before the TV's capabilities were read: not a first start.
        assert!(Settings::from_json(Some(serde_json::json!({"codec": "Avc"}))).device_checked);
        assert!(!Settings::from_json(Some(serde_json::json!({"device_checked": false}))).device_checked);
        assert!(!Settings::from_json(None).device_checked);
    }

    #[test]
    fn own_defaults_are_made_once() {
        let mut s = Settings::from_json(Some(serde_json::json!({"fast_video_start": true, "ui_language": "system"})));
        assert!(s.apply_own_defaults());
        assert!(!s.fast_start && s.continue_watching_home && !s.show_whats_new && !s.ask_sign_in);
        assert_eq!((s.ui_language.as_str(), s.content_country.as_str()), ("cs", "CZ"));
        s.fast_start = true;
        s.ui_language = "system".into();
        assert!(!s.apply_own_defaults(), "the viewer's later choices stay");
        assert!(s.fast_start && s.ui_language == "system");
        // A language chosen before stays.
        let mut s = Settings::from_json(Some(serde_json::json!({"ui_language": "sk"})));
        s.apply_own_defaults();
        assert_eq!(s.ui_language, "sk");
        // The second round's choices, over a TV that made the first one's: those stay as changed since.
        let mut s = Settings::from_json(Some(serde_json::json!({"own_defaults": 1, "fast_video_start": true, "max_height": 2160, "ui_language": "sk"})));
        assert!(s.apply_own_defaults());
        assert_eq!((s.max_height, s.restricted, s.card_columns, s.color_keys[0].as_str()), (1080, true, 6, "switch child"));
        assert!(s.fast_start && s.ui_language == "sk");
        s.max_height = 2160;
        assert!(!s.apply_own_defaults() && s.max_height == 2160);
        // The third's alone: smaller cards, nothing else touched.
        (s.own_defaults, s.card_columns, s.restricted) = (2, 3, false);
        assert!(s.apply_own_defaults());
        assert_eq!((s.card_columns, s.max_height, s.restricted), (6, 2160, false));
        // The fourth's alone: the TV's keyboard.
        (s.own_defaults, s.card_columns, s.tv_keyboard) = (3, 4, false);
        assert!(s.apply_own_defaults());
        assert!(s.tv_keyboard && s.card_columns == 4);
    }

    #[test]
    fn notifications_join_the_sidebar_once() {
        let n = || crate::store::Section::Notifications.key().to_string();
        // Saved before the section existed: it is added, in the sidebar's order.
        let old = Settings::from_json(Some(serde_json::json!({"sections": ["home", "subscriptions"]})));
        assert!(old.sections.contains(&n()), "{:?}", old.sections);
        assert_eq!(old.sections.first().map(String::as_str), Some("home"));
        // Turned off afterwards: it stays off.
        let off = Settings::from_json(Some(serde_json::json!({"sections": ["home"], "notifications_offered": true})));
        assert!(!off.sections.contains(&n()));
        // A first start has it.
        assert!(Settings::default().sections.contains(&n()));
    }

    #[test]
    fn new_card_menu_kinds_go_where_the_default_order_has_them() {
        let s = Settings::from_json(Some(serde_json::json!({"card_menu": ["comments", "play", "play_next", "open", "playlist"]})));
        let pos = |k: &str| s.card_menu.iter().position(|x| x == k).unwrap();
        assert_eq!(pos("comments"), 0);
        assert_eq!(pos("play_all"), pos("play_next") + 1);
        assert_eq!(pos("tv_order"), pos("play_all") + 1);
        assert_eq!(pos("tv_manage"), pos("open") + 1);
        assert_eq!(pos("watched"), pos("playlist") + 1);
        let mut secs: Vec<String> = ["library", "home", "subscriptions"].iter().map(|s| s.to_string()).collect();
        show_section(&mut secs, "shorts");
        assert_eq!(secs, ["library", "home", "subscriptions", "shorts"], "the viewer's order stays");
        show_section(&mut secs, "my_videos");
        assert_eq!(secs[1], "my_videos", "after Library, its default neighbour");
        assert_eq!(pos("copy_list"), pos("watched") + 1);
        assert_eq!(s.card_menu.len(), crate::screens::menu::CARD_ITEMS.len());
        assert!(!s.keep_play_next);
    }

    #[test]
    fn one_unreadable_value_keeps_the_others() {
        let s = Settings::from_json(Some(serde_json::json!({
            "max_height": 2160, "player_style": "SomeFutureStyle", "color_keys": ["none"], "device_checked": true
        })));
        assert_eq!(s.max_height, 2160);
        assert!(s.device_checked);
        assert_eq!(s.player_style, PlayerStyle::SmartTube);
        assert_eq!(s.color_keys[1], "subtitles");
    }

    #[test]
    fn audio_only_is_off_in_old_settings_files() {
        assert!(!Settings::from_json(Some(serde_json::json!({"max_height": 720}))).audio_only);
        assert!(Settings::from_json(Some(serde_json::json!({"audio_only": true}))).audio_only);
    }

    #[test]
    fn the_mini_player_is_off_bottom_right_and_medium_until_chosen() {
        let fresh = |s: &Settings| (s.mini_player, s.mini_corner, s.mini_size) == (false, 3, 1);
        assert!(fresh(&Settings::from_json(None)));
        assert!(fresh(&Settings::from_json(Some(serde_json::json!({})))));
        // A settings file saved before the mini player existed.
        assert!(fresh(&Settings::from_json(Some(serde_json::json!({"max_height": 720})))));
        let mut s = Settings::from_json(Some(serde_json::json!({"mini_player": true, "mini_corner": 0, "mini_size": 2})));
        assert_eq!((s.mini_player, s.mini_corner, s.mini_size), (true, 0, 2));
        // The choices come back from what is saved.
        s.mini_corner = 1;
        let back = Settings::from_json(Some(serde_json::to_value(&s).unwrap()));
        assert_eq!((back.mini_player, back.mini_corner, back.mini_size), (true, 1, 2));
        // A value that does not read (a hand edit) leaves the default, and the others stand.
        let odd = Settings::from_json(Some(serde_json::json!({"mini_corner": 900, "mini_size": 0})));
        assert_eq!((odd.mini_corner, odd.mini_size), (3, 0));
    }

    #[test]
    fn the_idle_blank_moves_from_minutes_to_seconds() {
        assert_eq!(Settings::from_json(Some(serde_json::json!({"idle_blank_mins": 5}))).idle_blank_secs, 300);
        assert_eq!(Settings::from_json(Some(serde_json::json!({"idle_blank_mins": 5, "idle_blank_secs": 30}))).idle_blank_secs, 30);
        assert_eq!(Settings::from_json(None).idle_blank_secs, 0);
    }

    #[test]
    fn pinned_playlists_belong_to_their_account() {
        let mut s = Settings::default();
        s.pinned.push(("Old".into(), "VLPLold".into(), None)); // pinned before accounts were kept
        s.pin("Mine".into(), "VLPLmine".into(), None, "A");
        s.pin("Later".into(), "VLWL".into(), None, "A");
        s.pin("Chan".into(), "UCchan".into(), None, "A");
        let shown = |s: &Settings, acc: &str| s.pinned.iter().filter(|p| s.pin_shown_for(&p.1, acc)).map(|p| p.1.clone()).collect::<Vec<_>>();
        assert_eq!(shown(&s, "A"), ["VLPLold", "VLPLmine", "VLWL", "UCchan"]);
        assert_eq!(shown(&s, "B"), ["VLPLold", "VLWL", "UCchan"]);
        // Switching away from A: the old pin becomes A's.
        s.bind_pins("A");
        assert_eq!(shown(&s, "B"), ["VLWL", "UCchan"]);
        assert_eq!(shown(&s, "A"), ["VLPLold", "VLPLmine", "VLWL", "UCchan"]);
        // Pinned again under B: it moves there, once.
        s.pin("Mine".into(), "VLPLmine".into(), None, "B");
        assert_eq!(shown(&s, "B"), ["VLPLmine", "VLWL", "UCchan"]);
        assert_eq!(s.pinned.len(), 4);
        s.unpin("VLPLmine");
        assert!(s.pinned_accounts.iter().all(|(id, _)| id != "VLPLmine"));
    }
}

#[cfg(test)]
mod background_tests {
    use super::Settings;

    #[test]
    fn a_black_background_from_before_stays_black() {
        let mut s = Settings { black_background: true, ..Default::default() };
        assert_eq!(s.background_name(), "black");
        s.set_background_name("green");
        assert_eq!((s.background_name(), s.black_background), ("green", false));
        s.set_background_name("black");
        assert!(s.black_background);
        assert_eq!(Settings::default().background_name(), crate::ui::BACKGROUNDS[0].0);
        // Every name on offer has a colour to show, none too bright to draw or to read white on.
        for (name, c) in crate::ui::BACKGROUNDS {
            assert!(crate::ui::background_named(name).unwrap().iter().all(|v| *v <= 1.0));
            assert!(0.2126 * c.0 + 0.7152 * c.1 + 0.0722 * c.2 < 0.12, "{name}");
        }
    }
}
