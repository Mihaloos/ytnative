# ytnative: SmartTube for LG webOS

> **Modified copy** of [danzig666/ytnative](https://github.com/danzig666/ytnative) 0.2.103 (GPL-3.0),
> branch `doma`, changed since 2026-12-24 for one TV (LG webOS 4), not supported for others. Changes:
> videos start on streams that are not cut off partway, the player script is prepared at the start,
> Home from the last run shows at once with videos similar to the ones watched on the TV, similar
> videos and a countdown at the end of a video, Czech by default, no windows at the start.

**ytnative is basically [SmartTube](https://github.com/yuliskov/smarttube) ported to LG webOS TVs.**
It is the same idea (an ad-free YouTube client made for the TV, with SponsorBlock, DeArrow,
Return YouTube Dislike and a big settings menu) rebuilt as a native Rust app. There is no browser
and no Android runtime: the app draws its own UI with OpenGL ES and hands the video straight to the
TV's hardware decoder. (A small built-in JavaScript engine is used only to solve YouTube's stream
challenges for signed-in playback.)

The UI core is vendored from [plx-native](https://github.com/GLinnik21/plx-native) (a native
webOS app framework); SmartTube is the feature reference throughout.

> Not affiliated with Google, YouTube, LG or the SmartTube project. Use at your own risk.

## Screenshots

![The player in 4K with the SmartTube-style controls](docs/screenshots/player-smarttube.jpg)

![Home: shelves of videos, the focused one raised](docs/screenshots/home.jpg)

| | |
|---|---|
| ![Settings in two panes: the categories on the left, Playback's options on the right (2160p, AV1, HDR)](docs/screenshots/settings.jpg) | ![SponsorBlock & DeArrow settings: a choice per segment category, on / off switches](docs/screenshots/settings-sponsorblock.jpg) |
| ![The sidebar slid in over Home](docs/screenshots/sidebar.jpg) | ![Search results for "nasa"](docs/screenshots/search.jpg) |
| ![The on-screen keyboard with search suggestions](docs/screenshots/keyboard.jpg) | ![The player with the YouTube-style controls (Settings > Playback > Player style)](docs/screenshots/player-youtube.jpg) |
| ![The sign-in screen: a code or a QR code](docs/screenshots/signin.jpg) | |

The player screenshots are from an LG C3; the others are from the app's Windows simulator, which
runs the same UI code as the TV build.

## Install

### Homebrew Channel (recommended)

1. Install the [webOS Homebrew Channel](https://github.com/webosbrew/webos-homebrew-channel)
   (needs Developer Mode or a rooted TV).
2. In the Homebrew Channel open **Settings > Add repository** and enter

   ```
   https://danzig666.github.io/ytnative/api/apps.json
   ```

3. **ytnative** shows up in the list. Install it.

ytnative looks for new releases itself and offers to install them (**Settings > Account & about >
Check for updates**); each release's `.ipk` is also on the
[releases page](https://github.com/danzig666/ytnative/releases).

### Developer Mode / manual

Download the `.ipk` from the [latest release](https://github.com/danzig666/ytnative/releases/latest)
and install it with LG's CLI:

```bash
ares-install --device <tv> io.github.danzig666.ytnative_<version>_arm.ipk
```

Root is not required.

### Requirements

- An LG TV with webOS 4 or newer. Tested on an LG C3 (OLED65C3, webOS 23 / 10.2.2), where it is developed,
  an LG BX (OLED55BX, webOS 5.5) and an LG C9 (OLED65C9, webOS 4.10.2; thanks to
  [2esq](https://github.com/2esq)). On webOS 4 video plays through the 4K engine only: no HDR yet, the
  picture stays full screen beside the comments, and speeds other than normal are not available.
  webOS 3 is not officially supported, but videos play on an LG HU80KS projector with webOS 3.7
  (from version 0.2.79; thanks to [chrisbrummel](https://github.com/chrisbrummel)), and a TV with
  webOS 3.9 (firmware 06.10.75) is reported to work too. Other webOS 3 devices are untested.
- **Some 2019 LG LCD TVs need a one-time fix before videos play.** On TVs with a Realtek chip of
  the k5lp or k3lp family, such as the **UM7100**, **UM7400** and **UM7600** (not the OLED models),
  the sandbox webOS runs apps in can lack a device the video player needs (`/dev/rtkmem`), and a
  video would close the app. ytnative checks for this and fixes it the first time a video is
  opened (from version 0.2.72):
  - On a rooted TV with Homebrew Channel, the fix works at once: open the video again.
  - Without root, ytnative installs LG's own sandbox settings for Developer Mode apps (downloaded
    from LG's developer site), which add the device. Then turn the TV off, unplug it for 15
    seconds and turn it on again. This is the fix Kodi's "webOS jailer fix" add-on uses; it has
    not been tried with ytnative yet, so please report how it went in
    [issue #8](https://github.com/danzig666/ytnative/issues/8).
- Any GPU: the app links only the generic `libGLESv2`, loads EGL at runtime and falls back where
  an extension or shader precision is missing (developed on Mali; other GPUs are untested).
- A Google account is optional: sign in with a code from **Settings > Account & about** to get
  your Home, Subscriptions, History, playlists and notifications. Without one, "Use without an
  account" stops the sign-in screen at start, channel groups (RSS) give a subscription feed, and
  Channels lists the groups' channels one by one.

## Features

Everything SmartTube users expect, rebuilt for webOS:

**Browsing**
- Home, Subscriptions, Shorts, Channels, History, Library/playlists, My videos, Notifications,
  Music, Gaming, News, Podcasts, Live, Movies, Sports, Kids (YouTube Kids), pinned
  playlists/channels, channel groups and search (suggestions, filters, search history; typed on
  the TV's own keyboard or on ytnative's, Settings > Interface > Search keyboard). Each sidebar section can be shown, hidden, moved and renamed (hold OK on it), and a
  channel group renamed or deleted the same way.
- Mark as watched (a video, or a channel's loaded videos), Share as a QR code, original
  (untranslated) titles.
- Hidden sidebar that slides in from the leftmost tile or with BACK; a section opens with OK or a
  click, double BACK exits.
- Notifications: the newest videos of the channels whose bell is set to All videos.
- Titles under thumbnails, configurable card size, OLED black background, accent colours,
  optional clock on the video lists.
- Optional video previews: a muted preview plays in the card the focus rests on (Settings >
  Interface, off by default).
- Content filters: hide Shorts, watched videos, upcoming streams, mixes, per section; block
  channels.
- Multiple accounts and brand accounts, settings PIN, child mode.

**Player**
- No ads. Up to 4K60, VP9 and AV1, **HDR10** (AV1), live streams.
- Two playback engines: the TV's own DASH player, and a direct hardware-decoder feed (the one
  used for 4K/VP9/AV1/HDR and live).
- SmartTube's two rows of on-screen controls (playback mode, speed, chapters, comments, search,
  channel, like / dislike, subtitles, save to playlist, subscribe, video info, SponsorBlock) and a
  suggestions row, all reachable with the arrow keys or the Magic Remote pointer. A YouTube-style
  control layout is the alternative.
- The subscribe button of a subscribed channel sets its notification bell (All videos,
  Personalized, None) or unsubscribes, as on YouTube.
- Chapter selector (a list of the video's chapters, OK jumps there), chapters on the seek bar,
  storyboard previews while seeking, resume where you left off, keep up with live streams,
  autoplay / repeat, playback speed (per channel if you like).
- **Audio only**: sound alone over a black screen, no video downloaded.
- **Same volume for every video**: loud videos are turned down, as YouTube's own players do.
- **Ambient mode**: a soft glow in the video's colours in the black bars of 4:3 videos, Shorts
  and films.
- **Video details**: engine, codecs, resolution, bitrates, buffer and connection speed over the
  video.
- Subtitles with size, colour, font, bold, outline / shadow / box styles and auto-translate.
- Comments in a side panel (the video shrinks beside it) with replies, and **live chat** beside
  live streams, each message with the time it was sent. The Comments button shows the comment
  count, and is greyed out when a video has none.
- **Play next queue**: "Play next" in a video's menu lines videos up to play one after another.
  While some are queued, **Play next** in the sidebar lists them (Play all, Clear; hold OK to
  move or remove one), and the player shows them in a row of their own above the playlist and
  the suggestions. "Pause / close after each video" waits until the queue is done.
- Sleep timer: a countdown set in the player's options that runs across the next videos, warns a
  minute before and pauses playback.
- CH+ / CH- and fast-forward / rewind can be set to video, seek, speed or chapter; optional seek
  confirmation with OK; the chapter's name when a new one starts; audio delay for lip-sync.
- OSD, comments and subtitles are dimmed automatically over HDR video.

**Settings**
- Two panes: the categories (Playback, Subtitles, SponsorBlock & DeArrow, Content filters,
  Interface, Remote control, Account & about) on the left, their options on the right, on / off
  options as switches. **Search settings** finds any option by name.
- Playback modes (play next, repeat, list once / repeat / shuffle / reverse, pause or close after
  each video), remembered speed (per video, per channel, for all), OK button behaviour, auto-hide,
  seek step, number-key seeking, ending time, resume rules, preferred audio language.
- Subtitles per channel, thumbnail picture, content country, channels sorting.
- Content filters per section (Shorts, watched, upcoming, streams), blocked channels, watch and
  search history switches.
- **AI channels hidden** (on by default): channels on the community's
  [AiSList](https://github.com/Override92/AiSList) stay out of Home, the topics, search results,
  suggestions and autoplay; your subscriptions, playlists and history show everything. "Report as
  AI channel" in a video's menu shows a QR code that opens AiSList's form filled in, and hides the
  channel on this TV at once. The settings show how many videos were hidden so far.
- Accent and background colours (true black for OLED among them).

**Extras**
- **SponsorBlock** (per-category skip / ask / off, segment markers on the seek bar),
  **DeArrow** titles and thumbnails, **Return YouTube Dislike**.
- Cast from your phone: link with a TV code (Settings > Remote control), or, while the app is
  open, pick the TV from the YouTube app's cast menu (DIAL).
- Remote colour buttons can be mapped to actions; Magic Remote pointer, wheel and edge scrolling
  everywhere.
- **Recommendations on the TV's Home** (off by default): the newest videos of the Subscriptions
  feed as cards in LG Home's Recommended row, which opens them in the app — the row the stock
  streaming apps fill, also read by third-party homes.
- Interface in 46 languages (all of SmartTube's), following the TV's language; YouTube is asked in
  the same language, so titles and dates come as youtube.com shows them there.
- Settings backup and restore (USB or app storage).
- **Filtered networks:** DNS over HTTPS and a proxy for the app's own traffic (Settings > Remote
  control): `http://`, `socks5://` or `socks5h://host:port`, where `socks5h` lets the proxy look
  up the names too, which also gets around DNS filtering. When a network blocks the addresses of YouTube's image servers,
  thumbnails are fetched through another Google server instead. Video is fetched by the TV's
  player directly, without the proxy.
- **Problem report** (Settings > Account & about): the app's logs on screen, and a QR code to
  download them on a phone on the same Wi-Fi, with sign-in tokens and stream addresses removed.
  Attach the report when you open an issue.

## How it works

- **YouTube API:** a pure-Rust InnerTube client (`crates/yt-core`). It signs in with the TV device
  flow and uses the TV client for your personal feeds. Stream URLs come from a JS-less client
  profile; the signed-in TV client's (what private videos need) are solved with yt-dlp's ejs on
  QuickJS (`crates/yt-core/src/jsc.rs`).
  The client profiles live in [`config/clients.json`](config/clients.json), which the app refreshes at runtime,
  so a YouTube change can usually be fixed without a new release.
- **UI:** plx-native's GLES2 renderer, focus engine and widgets, driven by SDL2 on the TV.
- **Video:** either a generated DASH manifest played by LG's media service, or demuxed MP4/WebM
  access units fed to LG's `StarfishMediaAPIs` (hardware decode of H.264/VP9/AV1, HDR metadata
  from the bitstream).
- **Build:** cross-compiled from Windows for 32-bit ARM with `zig` as the linker. CI links against
  stub libraries generated from symbol lists, so no LG binary is ever needed or committed.

## Building

Requirements: Rust (see `rust-toolchain.toml`), `python -m pip install ziglang==0.13.0`.

```bash
rustup target add armv7-unknown-linux-gnueabi
cargo test -p yt-core          # library tests
cargo xtask build              # cross-build for the TV (+ DT_NEEDED check)
cargo xtask ipk                # package target/ipk/io.github.danzig666.ytnative_<ver>_arm.ipk
cargo xtask install            # install on your TV over SSH (rooted TV; see docs/debugging.md)
```

A Windows simulator runs the same app in a 1920x1080 window (no video, everything else works):

```powershell
powershell -ExecutionPolicy Bypass -File tools/fetch-sim-deps.ps1   # once
cargo xtask sim
```

Every push is built by the [`ci`](.github/workflows/ci.yml) workflow. Once a day the
[`daily-release`](.github/workflows/daily-release.yml) workflow makes a release when the code
changed since the last one (the notes come from `docs/release-notes.md`): it bumps the version, tags
`vX.Y.Z` and runs the [`release`](.github/workflows/release.yml) workflow, which publishes the
GitHub release and the Homebrew Channel repository. See [docs/release.md](docs/release.md).

## Documentation

- [docs/release.md](docs/release.md): how releases and the Homebrew repository are built.
- [docs/debugging.md](docs/debugging.md): logs, crash symbolizing, TV tooling.
- [docs/feed-engine.md](docs/feed-engine.md): the hardware-decoder playback engine.
- [PLAN.md](PLAN.md): the original plan and the SmartTube feature matrix.

## Credits and license

- [SmartTube](https://github.com/yuliskov/smarttube) by Yurii Liskov: the app this ports.
- [plx-native](https://github.com/GLinnik21/plx-native) by Gleb Linnik and contributors: the
  vendored UI core and much of the webOS integration (GPL-3.0).
- [SponsorBlock](https://sponsor.ajay.app), [DeArrow](https://dearrow.ajay.app) and
  [Return YouTube Dislike](https://returnyoutubedislike.com) for their public APIs.
- [AiSList](https://github.com/Override92/AiSList) by Override92 and contributors (CC BY-NC 4.0):
  the list of AI channels, downloaded by the app and not part of it.
- [QuickJS-ng](https://github.com/quickjs-ng/quickjs) (MIT, `vendor/quickjs`) running
  [yt-dlp's ejs](https://github.com/yt-dlp/ejs) challenge solver (Unlicense, with meriyah (ISC)
  and astring (MIT) bundled; `vendor/ejs`): the stream URLs of signed-in playback.
- Fonts: Inter (OFL) and other bundled fonts with their licences in `crates/app/pkg`; DejaVu and Roboto (Apache-2.0) for subtitles.

ytnative is licensed under the GNU GPL v3.0 (see [LICENSE](LICENSE)).
