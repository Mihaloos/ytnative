//! Stream resolution: try player clients in order until one yields playable, directly fetchable
//! formats, and collect everything the player screen needs (captions, storyboard, live state).
//!
//! The ring is data so a YouTube change can be answered by reordering, not by a rewrite.
//! Today (2026-11) VISIONOS returns direct URLs with no cipher, no `n` challenge and no PO token;
//! videos made for kids come from the YouTube Kids client, and with a sign-in the TV client plays
//! private, members-only and age-restricted videos (its URLs' challenges solved by `crate::jsc`).

use crate::innertube::{text, Api, Client};
use crate::mpd;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

// The clients tried, their order and whether they get the bearer token come from
// `clients::active()` (built-in `config/clients.json`, optionally refreshed from the repo).

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CaptionTrack {
    pub base_url: String,
    pub name: String,
    pub language: String,
    /// Auto-generated (ASR) track.
    pub auto: bool,
    pub translatable: bool,
    /// The automatic transcript of an auto-dubbed audio track, not of the original speech: never
    /// a source for a translation (SmartTube MSC 4929ff24).
    #[serde(default)]
    pub dub: bool,
}

#[derive(Debug, Clone)]
pub struct Resolved {
    pub client: Client,
    pub video_id: String,
    pub title: String,
    pub author: String,
    pub channel_id: String,
    pub length_secs: u64,
    pub is_live: bool,
    pub is_upcoming: bool,
    pub adaptive: Vec<Value>,
    pub hls: Option<String>,
    pub dash_live: Option<String>,
    pub sabr: Option<String>,
    pub expires_secs: u64,
    pub captions: Vec<CaptionTrack>,
    /// (language code, name) pairs captions can be auto-translated into.
    pub translations: Vec<(String, String)>,
    pub storyboard_spec: Option<String>,
    pub raw: Value,
    /// YouTube refused the video to an anonymous viewer for being age-restricted (it then played
    /// with the signed-in account). Lists carry no such mark, so this is only known once resolved.
    pub age_restricted: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct Prefs {
    pub min_height: u64,
    pub max_height: u64,
    /// Video codec family for the DASH manifest: "avc1" today (engine A), "vp09"/"av01" with the
    /// Feed engine later.
    pub codec: &'static str,
    /// Audio track id for multi-language videos (None = the default track).
    pub audio_track: Option<String>,
    /// Preferred audio language ("de", "pt-BR"): the track in it when `audio_track` is not set
    /// (None = the default track).
    pub audio_language: Option<String>,
    /// Audio only: the manifest carries the audio track alone (see [`Resolved::audio_mpd`]).
    pub audio_only: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs { min_height: 720, max_height: 1080, codec: "avc1", audio_track: None, audio_language: None, audio_only: false }
    }
}

/// Why the last [`resolve`] that failed failed, client by client (the signed-in try included):
/// for the app's log, which the error itself (YouTube's reason, shown to the viewer) leaves out.
static LAST_FAILURE: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// The details of the last failed [`resolve`] (empty when none failed yet).
pub fn last_failure() -> String {
    LAST_FAILURE.lock().unwrap().clone()
}

/// Why the faster clients were passed over by the last [`resolve`] that ended on the TV client
/// after them (empty when they were not asked or one of them played).
static RING_PASSED_OVER: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// The details of [`RING_PASSED_OVER`], for the app's log.
pub fn ring_passed_over() -> String {
    RING_PASSED_OVER.lock().unwrap().clone()
}

/// YouTube refuses the ring's streams partway (2026-12-16: visionos and android_vr URLs answer 403
/// after about the first minute of many videos, while the TV client's play to the end). Videos
/// start on the ring (fast); the player prepares the TV client's URLs in the background
/// ([`resolve_tv`]) and moves on to them when the ring's are refused. A player that cannot swap
/// URLs (engine A) restarts the video instead, with the TV client asked first once
/// ([`prefer_tv_client_once`]).
static TV_FIRST_ONCE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// "Fast video start" (the app's setting, off by default): videos start on the ring, whose URLs
/// YouTube may cut off partway (the player then moves on to the TV client's). Off, the TV client
/// is asked first: a few seconds slower to start, never cut off (while its player script is still
/// being prepared, videos start on the ring all the same).
static FAST_START: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_fast_start(on: bool) {
    FAST_START.store(on, std::sync::atomic::Ordering::Relaxed);
}

pub fn fast_start() -> bool {
    FAST_START.load(std::sync::atomic::Ordering::Relaxed)
}

/// The next [`resolve`] asks the TV client first (once).
pub fn prefer_tv_client_once() {
    TV_FIRST_ONCE.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// The stream came from the TV client (its URLs are not cut off partway).
pub fn from_tv_client(r: &Resolved) -> bool {
    matches!(r.client, Client::Tv | Client::TvKids) || matches!(r.client, Client::Profile(p) if p.key == "tv_signed_in")
}

/// The TV client's streams for `video_id` (signed in with `bearer`, else signed out); its refusal
/// is an error.
pub fn resolve_tv(api: &Api, video_id: &str, bearer: Option<&str>, page_id: Option<&str>) -> Result<Resolved> {
    match tv_as(api, video_id, bearer, page_id)? {
        Ok(r) => Ok(r),
        Err(reason) => bail!("{reason}"),
    }
}

pub fn resolve(api: &Api, video_id: &str, bearer: Option<&str>) -> Result<Resolved> {
    resolve_as(api, video_id, bearer, None)
}

/// [`resolve`] for a brand account: its page id goes along with every signed-in request.
pub fn resolve_as(api: &Api, video_id: &str, bearer: Option<&str>, page_id: Option<&str>) -> Result<Resolved> {
    let mut errors = Vec::new();
    // YouTube's own reasons for refusing (members only, private, removed...): when every client
    // gives the same one, that is the whole story and what the viewer is told.
    let mut refusals: Vec<String> = Vec::new();
    // Direct URLs, but nothing the TV's DASH player takes (no H.264 + AAC with ranges): kept in
    // case no later client does better (engine B still plays VP9/AV1).
    let mut partial: Option<Resolved> = None;
    RING_PASSED_OVER.lock().unwrap().clear();
    // The TV client needs the player script prepared, which takes minutes on a TV after each
    // YouTube player release: until it is, a video starts on the ring instead of waiting.
    let ready = || api.cfg.player_url.as_deref().is_some_and(crate::jsc::Player::is_ready);
    if TV_FIRST_ONCE.swap(false, std::sync::atomic::Ordering::Relaxed) || (!fast_start() && ready()) {
        match tv_as(api, video_id, bearer, page_id) {
            Ok(Ok(mut r)) => {
                r.age_restricted = None; // nobody was asked who would have refused for it
                return Ok(r);
            }
            Ok(Err(reason)) => eprintln!("[streams] {video_id}: TV client first: refused: {reason}"),
            Err(e) => eprintln!("[streams] {video_id}: TV client first: {e:#}"),
        }
    }
    for profile in crate::clients::active(api.http).ring_profiles() {
        if let Some(r) = attempt(api, profile, video_id, bearer, page_id, &mut errors, &mut refusals, &mut partial) {
            return Ok(r);
        }
    }
    // Made for kids: the ring answers "This video is not available" and YouTube wants them watched
    // in YouTube Kids, whose Android client gets plain URLs (no challenges, no ad wait; 2026-11-22:
    // 1080p H.264 + AAC). Not for an age refusal, which Kids won't pass. Its refusals are kept out
    // of the report, so a private video still says "This video is private".
    if !refusals.iter().any(|reason| is_age_refusal(reason)) {
        let profiles = crate::clients::active(api.http);
        if let Some(kids) = profiles.get("android_kids").or_else(|| crate::clients::builtin().get("android_kids")) {
            let (mut kids_errors, mut kids_refusals) = (Vec::new(), Vec::new());
            if let Some(r) = attempt(api, kids, video_id, None, None, &mut kids_errors, &mut kids_refusals, &mut partial) {
                return Ok(r);
            }
            eprintln!("[streams] {video_id}: YouTube Kids client: {}", kids_errors.join("; "));
        }
    }
    if let Some(r) = partial {
        return Ok(r);
    }
    *RING_PASSED_OVER.lock().unwrap() = errors.join("; ");
    // Signed in: the TV client takes the token, so it plays what the anonymous ring may not
    // (private videos, members only), once the URLs' challenges are solved.
    let mut signed = "not tried (signed out)".to_string();
    if let Some(bearer) = bearer {
        match signed_in_as(api, video_id, bearer, page_id) {
            Ok(Ok(mut r)) => {
                r.age_restricted = Some(refusals.iter().any(|reason| is_age_refusal(reason)));
                return Ok(r);
            }
            Ok(Err(reason)) => {
                signed = format!("refused: {reason}");
                errors.push(format!("tv_signed_in: {reason}"));
                refusals.push(reason);
            }
            Err(e) => {
                // Not a refusal of this video: the viewer is told what the ring said.
                signed = format!("failed: {e:#}");
                eprintln!("[streams] signed-in TV client for {video_id}: {e:#}");
            }
        }
    } else {
        // Signed out, the ring may answer "This video is not available" for a video the TV
        // client plays without an account once its challenges are solved (#64; SmartTube asks
        // the TV client first, signed in or not).
        match tv_as(api, video_id, None, None) {
            Ok(Ok(r)) => return Ok(r),
            Ok(Err(reason)) => signed = format!("not tried (signed out); signed-out TV client refused: {reason}"),
            Err(e) => signed = format!("not tried (signed out); signed-out TV client failed: {e:#}"),
        }
    }
    *LAST_FAILURE.lock().unwrap() = format!("{video_id}: {}; signed-in TV client {signed}", errors.join("; "));
    if let Some(reason) = same_reason(&refusals, errors.len()) {
        bail!("{reason}");
    }
    bail!("no client could play {video_id}: {}", errors.join("; "))
}

/// One client's answer: the stream when it plays here; otherwise its error (and YouTube's reason
/// for refusing, if it gave one) is recorded, and direct URLs the TV's DASH player can't take (no
/// H.264 + AAC with ranges) are kept in `partial` in case no later client does better.
#[allow(clippy::too_many_arguments)]
fn attempt(
    api: &Api,
    profile: &'static crate::clients::ClientProfile,
    video_id: &str,
    bearer: Option<&str>,
    page_id: Option<&str>,
    errors: &mut Vec<String>,
    refusals: &mut Vec<String>,
    partial: &mut Option<Resolved>,
) -> Option<Resolved> {
    let client = Client::Profile(profile);
    match api.player_as(client, video_id, if profile.send_auth { bearer } else { None }, None, page_id) {
        Ok(pr) => {
            let status = pr["playabilityStatus"]["status"].as_str().unwrap_or("?").to_string();
            if status != "OK" {
                let reason = pr["playabilityStatus"]["reason"].as_str().unwrap_or("").to_string();
                errors.push(format!("{client:?}: {status} {reason}"));
                refusals.push(reason);
                return None;
            }
            let r = build(client, video_id, pr);
            let direct = r.adaptive.iter().any(|f| f["url"].is_string());
            if r.hls.is_some() || r.dash_live.is_some() || (direct && r.mpd(Default::default()).is_some()) {
                return Some(r);
            }
            if direct {
                errors.push(format!("{client:?}: no H.264 + AAC"));
                partial.get_or_insert(r);
            } else {
                errors.push(format!("{client:?}: no direct formats"));
            }
        }
        Err(e) => errors.push(format!("{client:?}: {e}")),
    }
    None
}

/// The signed-in TV client (profile `tv_signed_in`): its stream URLs carry the player script's
/// challenges, solved by `crate::jsc`. `Ok(Err(reason))` when YouTube refuses the video to this
/// account too; `Err` when the route itself failed (no player script, solver error...).
pub fn signed_in(api: &Api, video_id: &str, bearer: &str) -> Result<std::result::Result<Resolved, String>> {
    signed_in_as(api, video_id, bearer, None)
}

/// [`signed_in`] for a brand account (`page_id`, sent as `X-Goog-PageId`).
pub fn signed_in_as(api: &Api, video_id: &str, bearer: &str, page_id: Option<&str>) -> Result<std::result::Result<Resolved, String>> {
    match tv_as(api, video_id, Some(bearer), page_id)? {
        // A brand account cannot confirm its age: YouTube asks for "your primary account" (#74),
        // whose age the browser plays such a video with. Asked again as the primary account.
        Err(reason) if page_id.is_some() && wants_primary_account(&reason) => {
            eprintln!("[streams] {video_id}: refused to the brand account for its age; asking as the primary account");
            tv_as(api, video_id, Some(bearer), None)
        }
        r => Ok(r),
    }
}

/// YouTube's refusal of a brand account for a video's age ("Sign in to your primary account to
/// confirm your age"); the clients ask in English (`hl` "en").
fn wants_primary_account(reason: &str) -> bool {
    let r = reason.to_ascii_lowercase();
    r.contains("primary account") && is_age_refusal(&r)
}

/// The TV client with solved challenges, signed in or (`bearer` None) not.
fn tv_as(api: &Api, video_id: &str, bearer: Option<&str>, page_id: Option<&str>) -> Result<std::result::Result<Resolved, String>> {
    let profile = crate::clients::active(api.http)
        .get("tv_signed_in")
        .or_else(|| crate::clients::builtin().get("tv_signed_in"))
        .context("no tv_signed_in client profile")?;
    let url = api.cfg.player_url.as_deref().context("no player script URL on youtube.com/tv")?;
    let player = crate::jsc::Player::load(api.http, url)?;
    let client = Client::Profile(profile);
    let mut pr = api.player_as(client, video_id, bearer, player.signature_timestamp, page_id)?;
    let status = pr["playabilityStatus"]["status"].as_str().unwrap_or("?").to_string();
    if status != "OK" {
        let reason = pr["playabilityStatus"]["reason"].as_str().unwrap_or("").to_string();
        return Ok(Err(if reason.is_empty() { status } else { reason }));
    }
    let t0 = std::time::Instant::now();
    let mut fixed = 0;
    for key in ["adaptiveFormats", "formats"] {
        if let Some(formats) = pr["streamingData"][key].as_array_mut() {
            fixed += crate::jsc::decipher_formats(&player, formats)?;
        }
    }
    let who = if bearer.is_some() { "signed-in" } else { "signed-out" };
    eprintln!("[streams] {video_id}: {who} TV client, {fixed} stream URLs solved in {} ms", t0.elapsed().as_millis());
    let mut r = build(client, video_id, pr);
    if r.hls.is_none() && r.dash_live.is_none() && !r.adaptive.iter().any(|f| f["url"].is_string()) {
        bail!("no playable formats after solving the challenges");
    }
    // Its translation languages are a short list (17 where the others give 156, #72): the full
    // list, the same for every video, is asked of the ring once while the URLs are waited for.
    let wanted = r.translations.len() < FULL_TRANSLATIONS && r.captions.iter().any(|c| c.translatable);
    let (served, full) = std::thread::scope(|sc| {
        let full = wanted.then(|| sc.spawn(|| full_translations(api, video_id)));
        (wait_until_served(api.http, &r), full.and_then(|h| h.join().ok()).flatten())
    });
    served?;
    if let Some(full) = full.filter(|f| f.len() > r.translations.len()) {
        r.translations = full;
    }
    // This client's videoDetails has no title or author: the watch page has them.
    if r.title.is_empty() {
        let headers: Vec<(&str, &str)> = page_id.map(|p| ("X-Goog-PageId", p)).into_iter().collect();
        match api.call_with(Client::Tv, "next", serde_json::json!({ "videoId": video_id }), bearer, &headers) {
            Ok(next) => {
                let w = crate::watch::parse_watch(&next);
                r.title = w.title;
                r.author = w.channel_name;
                if r.channel_id.is_empty() {
                    r.channel_id = w.channel_id;
                }
            }
            Err(e) => eprintln!("[streams] {video_id}: no title from the watch page: {e:#}"),
        }
    }
    Ok(Ok(r))
}

/// Fewer translation languages than this: a client's short list (SmartTube's threshold).
const FULL_TRANSLATIONS: usize = 100;

/// The full list of translation languages, kept for the run once a client gave it.
static TRANSLATIONS: std::sync::Mutex<(Vec<(String, String)>, u8)> = std::sync::Mutex::new((Vec::new(), 0));

/// The full translation list ([`TRANSLATIONS`]): asked of the first ring client the first time
/// (twice at most a run, as SmartTube), then kept. None when no client gave it.
fn full_translations(api: &Api, video_id: &str) -> Option<Vec<(String, String)>> {
    {
        let mut kept = TRANSLATIONS.lock().unwrap();
        if !kept.0.is_empty() {
            return Some(kept.0.clone());
        }
        if kept.1 >= 2 {
            return None;
        }
        kept.1 += 1;
    }
    let profile = crate::clients::active(api.http).ring_profiles().next()?;
    let pr = api.player_as(Client::Profile(profile), video_id, None, None, None).ok()?;
    let list = translation_languages(&pr);
    if list.len() < FULL_TRANSLATIONS {
        return None;
    }
    TRANSLATIONS.lock().unwrap().0 = list.clone();
    Some(list)
}

/// A player response's translation languages (code, name).
fn translation_languages(pr: &Value) -> Vec<(String, String)> {
    pr["captions"]["playerCaptionsTracklistRenderer"]["translationLanguages"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|l| Some((l["languageCode"].as_str()?.to_string(), text(&l["languageName"]).unwrap_or_default())))
                .collect()
        })
        .unwrap_or_default()
}

/// A refusal for the video's age ("Sign in to confirm your age", "This video may be inappropriate
/// for some users"): the clients ask in English (`hl` "en").
pub fn is_age_refusal(reason: &str) -> bool {
    let r = reason.to_ascii_lowercase();
    ["confirm your age", "age-restricted", "age restricted", "inappropriate for some users"].iter().any(|k| r.contains(k))
}

/// The signed-in TV client's stream URLs are refused (403) for about two seconds after the player
/// response (seen 2026-11: 403 until t+2.1 s, then 206 for good). The TV's media pipeline would
/// fetch inside that window and fail, so one URL is probed until the media server serves it; a
/// URL still refused after that means the challenges were not solved right.
fn wait_until_served(http: &reqwest::blocking::Client, r: &Resolved) -> Result<()> {
    let Some(url) = probe_url(r) else {
        return Ok(()); // HLS / live: nothing to probe
    };
    let t0 = std::time::Instant::now();
    loop {
        let status = http
            .get(url)
            .header("User-Agent", r.client.user_agent())
            .header("Range", "bytes=0-0")
            .timeout(std::time::Duration::from_secs(5))
            .send()
            .map(|resp| resp.status().as_u16());
        match status {
            Ok(200 | 206) => {
                eprintln!("[streams] {}: stream URLs served after {} ms", r.video_id, t0.elapsed().as_millis());
                return Ok(());
            }
            Ok(s) if t0.elapsed() > std::time::Duration::from_secs(8) => bail!("stream URL still refused (HTTP {s})"),
            Err(e) if t0.elapsed() > std::time::Duration::from_secs(8) => bail!("stream URL probe: {e}"),
            _ => std::thread::sleep(std::time::Duration::from_millis(400)),
        }
    }
}

/// The URL [`wait_until_served`] probes: an audio stream's, else any stream's. Only formats that
/// have one: a format whose challenge was not solved stays in the list without its URL.
fn probe_url(r: &Resolved) -> Option<&str> {
    let audio = |f: &&Value| f["mimeType"].as_str().is_some_and(|m| m.starts_with("audio/"));
    let with_url = || r.adaptive.iter().filter(|f| f["url"].is_string());
    with_url().find(audio).or_else(|| with_url().next()).and_then(|f| f["url"].as_str())
}

/// The one reason every client refused with (`tried` clients in all), if they all agree. Only the
/// first sentence counts: clients word the "join this channel" tail differently.
fn same_reason(refusals: &[String], tried: usize) -> Option<String> {
    let first = |r: &str| r.split(". ").next().unwrap_or(r).trim().trim_end_matches('.').to_string();
    let one = refusals.first().filter(|r| !r.trim().is_empty())?;
    let key = first(one);
    (refusals.len() == tried && refusals.iter().all(|r| first(r) == key)).then(|| one.trim().to_string())
}

/// An automatic track made from a dub: its URL says "variant=timing-optimized", or it is in the
/// language of an auto-dubbed audio track.
fn is_dub_transcript(t: &Value, dubbed: &[String]) -> bool {
    if t["kind"].as_str() != Some("asr") {
        return false;
    }
    let lang = t["languageCode"].as_str().unwrap_or("");
    t["baseUrl"].as_str().is_some_and(|u| u.contains("variant=timing-optimized")) || dubbed.iter().any(|d| d.eq_ignore_ascii_case(lang))
}

fn build(client: Client, video_id: &str, pr: Value) -> Resolved {
    let d = &pr["videoDetails"];
    let sd = &pr["streamingData"];
    let caps = &pr["captions"]["playerCaptionsTracklistRenderer"];
    // Languages of the auto-dubbed audio tracks ("de-DE.10" -> "de-DE"): each has its own
    // automatic transcript in that language.
    let dubbed: Vec<String> = sd["adaptiveFormats"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| f["audioTrack"]["isAutoDubbed"].as_bool() == Some(true))
        .filter_map(|f| f["audioTrack"]["id"].as_str().map(|id| id.split('.').next().unwrap_or(id).to_string()))
        .collect();
    let captions = caps["captionTracks"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|t| {
                    Some(CaptionTrack {
                        base_url: t["baseUrl"].as_str()?.to_string(),
                        name: text(&t["name"]).unwrap_or_default(),
                        language: t["languageCode"].as_str().unwrap_or("").to_string(),
                        auto: t["kind"].as_str() == Some("asr"),
                        translatable: t["isTranslatable"].as_bool().unwrap_or(false),
                        dub: is_dub_transcript(t, &dubbed),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let translations = translation_languages(&pr);
    Resolved {
        client,
        video_id: video_id.to_string(),
        title: d["title"].as_str().unwrap_or("").to_string(),
        author: d["author"].as_str().unwrap_or("").to_string(),
        channel_id: d["channelId"].as_str().unwrap_or("").to_string(),
        length_secs: d["lengthSeconds"].as_str().and_then(|s| s.parse().ok()).unwrap_or(0),
        is_live: d["isLive"].as_bool().unwrap_or(false),
        is_upcoming: d["isUpcoming"].as_bool().unwrap_or(false),
        adaptive: sd["adaptiveFormats"].as_array().cloned().unwrap_or_default(),
        hls: sd["hlsManifestUrl"].as_str().map(str::to_string),
        dash_live: sd["dashManifestUrl"].as_str().map(str::to_string),
        sabr: sd["serverAbrStreamingUrl"].as_str().map(str::to_string),
        expires_secs: sd["expiresInSeconds"].as_str().and_then(|s| s.parse().ok()).unwrap_or(0),
        captions,
        translations,
        storyboard_spec: pr["storyboards"]["playerStoryboardSpecRenderer"]["spec"].as_str().map(str::to_string),
        raw: pr,
        age_restricted: Some(false),
    }
}

impl Resolved {
    /// DASH manifest for engine A (URI + firmware dashdemux2).
    pub fn mpd(&self, prefs: Prefs) -> Option<String> {
        let dur = self
            .adaptive
            .iter()
            .find_map(|f| f["approxDurationMs"].as_str()?.parse::<u64>().ok())
            .unwrap_or(self.length_secs * 1000);
        let track = self.chosen_track(&prefs);
        mpd::build_with_audio(&self.adaptive, dur, prefs.codec, prefs.min_height, prefs.max_height, track.as_deref()).map(|m| m.0)
    }

    /// Audio only: a DASH manifest for engine A with the audio adaptation set alone (the same
    /// track choice as [`mpd`](Self::mpd)), so no video is downloaded or decoded.
    pub fn audio_mpd(&self, prefs: &Prefs) -> Option<String> {
        let dur = self
            .adaptive
            .iter()
            .find_map(|f| f["approxDurationMs"].as_str()?.parse::<u64>().ok())
            .unwrap_or(self.length_secs * 1000);
        let track = self.chosen_track(prefs);
        mpd::build_audio_only(&self.adaptive, dur, track.as_deref()).map(|m| m.0)
    }

    /// The audio track the manifests play: the one picked in the menu, else the preferred
    /// language's, else (`None`) the default track.
    fn chosen_track(&self, prefs: &Prefs) -> Option<String> {
        prefs.audio_track.clone().or_else(|| prefs.audio_language.as_deref().and_then(|l| self.audio_track_for(l)))
    }

    /// An audio format of the track [`mpd`](Self::mpd) and [`audio_mpd`](Self::audio_mpd) play
    /// (they offer that track's AAC formats; all share its loudness).
    pub fn manifest_audio(&self, prefs: &Prefs) -> Option<&Value> {
        mpd::audio_formats(&self.adaptive, self.chosen_track(prefs).as_deref()).into_iter().next()
    }

    /// The audio track id in language `lang` ("de" matches "de" and "de-DE"; ids look like
    /// "de-DE.3"), if the video offers one.
    pub fn audio_track_for(&self, lang: &str) -> Option<String> {
        // A few languages go by two codes (YouTube's older ones).
        let base = |l: &str| match l.split(['-', '_']).next().unwrap_or(l).to_ascii_lowercase().as_str() {
            "iw" => "he".to_string(),
            "tl" => "fil".to_string(),
            "nb" => "no".to_string(),
            b => b.to_string(),
        };
        let want = base(lang);
        let tracks = self.audio_tracks();
        let lang_of = |id: &str| id.split('.').next().unwrap_or(id).to_string();
        tracks
            .iter()
            .find(|t| lang_of(&t.0).eq_ignore_ascii_case(lang))
            .or_else(|| tracks.iter().find(|t| base(&lang_of(&t.0)) == want))
            .map(|t| t.0.clone())
    }

    /// The video qualities offered: (height, highest frame rate at it), highest first.
    pub fn video_qualities(&self) -> Vec<(u32, u32)> {
        let mut out: Vec<(u32, u32)> = Vec::new();
        for f in &self.adaptive {
            if !f["mimeType"].as_str().is_some_and(|m| m.starts_with("video/")) {
                continue;
            }
            // The rung (the shorter side), as the stream pickers count it: a vertical 1080p video
            // (1080x1920) is 1080p, not 1920p.
            let h = crate::mpd::rung(f) as u32;
            if h == 0 {
                continue;
            }
            let fps = f["fps"].as_u64().unwrap_or(30) as u32;
            match out.iter_mut().find(|q| q.0 == h) {
                Some(q) => q.1 = q.1.max(fps),
                None => out.push((h, fps)),
            }
        }
        out.sort_by(|a, b| b.0.cmp(&a.0));
        out
    }

    /// Audio languages offered: (track id, display name, is default), deduplicated.
    pub fn audio_tracks(&self) -> Vec<(String, String, bool)> {
        let mut out: Vec<(String, String, bool)> = Vec::new();
        for f in &self.adaptive {
            let t = &f["audioTrack"];
            if let Some(id) = t["id"].as_str() {
                if !out.iter().any(|o| o.0 == id) {
                    out.push((id.to_string(), t["displayName"].as_str().unwrap_or(id).to_string(), t["audioIsDefault"].as_bool().unwrap_or(false)));
                }
            }
        }
        out
    }

    /// Live / HLS: the master playlist reduced to H.264 renditions up to `max_height`, keeping the
    /// audio groups they use. Returned as text to be written to a local file for the player.
    pub fn hls_master(&self, http: &reqwest::blocking::Client, max_height: u64) -> anyhow::Result<String> {
        let url = self.hls.as_deref().ok_or_else(|| anyhow::anyhow!("no HLS manifest"))?;
        let text = http.get(url).send()?.error_for_status()?.text()?;
        Ok(filter_hls(&text, max_height))
    }

    /// Caption download URL in the given format ("vtt" or "ttml"), optionally auto-translated.
    pub fn caption_url(&self, track: &CaptionTrack, fmt: &str, translate_to: Option<&str>) -> String {
        let mut u = format!("{}&fmt={fmt}", track.base_url);
        if let Some(l) = translate_to {
            u.push_str(&format!("&tlang={l}"));
        }
        u
    }
}

/// Keeps `#EXT-X-STREAM-INF` variants whose CODECS start with avc1 and whose height is within
/// `max_height`, plus the `#EXT-X-MEDIA` groups they reference and all global tags.
pub fn filter_hls(master: &str, max_height: u64) -> String {
    let lines: Vec<&str> = master.lines().collect();
    let mut keep_groups = std::collections::HashSet::new();
    let mut variants = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let l = lines[i];
        if l.starts_with("#EXT-X-STREAM-INF") {
            let uri = lines.get(i + 1).copied().unwrap_or("");
            let height = hls_rung(l).unwrap_or(0);
            if l.contains("avc1") && height <= max_height {
                if let Some(g) = l.split("AUDIO=\"").nth(1).and_then(|r| r.split('"').next()) {
                    keep_groups.insert(g.to_string());
                }
                variants.push((l, uri));
            }
            i += 2;
            continue;
        }
        i += 1;
    }
    let mut out = Vec::new();
    for l in &lines {
        if l.starts_with("#EXT-X-STREAM-INF") || (!l.starts_with('#') && !l.trim().is_empty()) {
            continue;
        }
        if l.starts_with("#EXT-X-MEDIA") {
            let g = l.split("GROUP-ID=\"").nth(1).and_then(|r| r.split('"').next()).unwrap_or("");
            if !keep_groups.contains(g) {
                continue;
            }
        }
        out.push(l.to_string());
    }
    if variants.is_empty() {
        // Nothing matched (no CODECS attribute, or only taller rungs): the unfiltered master
        // plays somehow; an empty one never does.
        return master.to_string();
    }
    for (inf, uri) in variants {
        out.push(inf.to_string());
        out.push(uri.to_string());
    }
    out.join("\n") + "\n"
}

/// The rung of an `#EXT-X-STREAM-INF` line ("1080p"): the short side of its RESOLUTION, so a
/// vertical stream counts as the quality it is.
fn hls_rung(line: &str) -> Option<u64> {
    let (w, h) = line.split("RESOLUTION=").nth(1)?.split(',').next()?.trim().split_once('x')?;
    Some(w.parse::<u64>().ok()?.min(h.parse().ok()?))
}

/// The shortest H.264 rendition in an HLS master (its height), for audio only on a stream that
/// has no audio-only rendition: the least video to download and decode.
pub fn hls_lowest_height(master: &str) -> Option<u64> {
    master
        .lines()
        .filter(|l| l.starts_with("#EXT-X-STREAM-INF") && l.contains("avc1"))
        .filter_map(hls_rung)
        .min()
}

#[cfg(test)]
mod hls_tests {
    #[test]
    fn keeps_h264_within_height() {
        let m = "#EXTM3U
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a1\",URI=\"x\"
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a2\",URI=\"y\"
#EXT-X-STREAM-INF:BANDWIDTH=1,CODECS=\"avc1.4d401f,mp4a\",RESOLUTION=1280x720,AUDIO=\"a1\"
v720
#EXT-X-STREAM-INF:BANDWIDTH=2,CODECS=\"avc1.64002a,mp4a\",RESOLUTION=1920x1080,AUDIO=\"a1\"
v1080
#EXT-X-STREAM-INF:BANDWIDTH=3,CODECS=\"vp09.00.50.08,mp4a\",RESOLUTION=2560x1440,AUDIO=\"a2\"
vp9
";
        let f = super::filter_hls(m, 1080);
        assert!(f.contains("v720") && f.contains("v1080") && !f.contains("vp9"));
        assert!(f.contains("GROUP-ID=\"a1\"") && !f.contains("GROUP-ID=\"a2\""));
        let f = super::filter_hls(m, 720);
        assert!(f.contains("v720") && !f.contains("v1080"));
        // Audio only on HLS: the shortest H.264 rendition (the VP9 one does not count).
        assert_eq!(super::hls_lowest_height(m), Some(720));
        assert_eq!(super::hls_lowest_height("#EXTM3U
"), None);
    }
}

#[cfg(test)]
mod resolved_tests {
    use super::{build, probe_url};
    use crate::innertube::Client;
    use serde_json::json;

    #[test]
    fn translation_languages_are_read_with_their_names() {
        let pr = json!({"captions": {"playerCaptionsTracklistRenderer": {"translationLanguages": [
            {"languageCode": "uk", "languageName": {"simpleText": "Ukrainian"}},
            {"languageCode": "hu", "languageName": {"runs": [{"text": "Hungarian"}]}},
            {"languageName": {"simpleText": "no code"}}
        ]}}});
        let got = super::translation_languages(&pr);
        assert_eq!(got, vec![("uk".to_string(), "Ukrainian".to_string()), ("hu".to_string(), "Hungarian".to_string())]);
        assert!(super::translation_languages(&json!({})).is_empty());
    }

    #[test]
    fn vertical_video_qualities_are_rungs() {
        let f = |w: u64, h: u64, fps: u64| json!({ "mimeType": "video/mp4; codecs=\"avc1\"", "width": w, "height": h, "fps": fps });
        let pr = json!({ "streamingData": { "adaptiveFormats": [f(1080, 1920, 30), f(720, 1280, 60), f(1920, 1080, 30), f(480, 854, 30)] } });
        let r = build(Client::Tv, "x", pr);
        assert_eq!(r.video_qualities(), [(1080, 30), (720, 60), (480, 30)]);
    }

    #[test]
    fn probe_skips_formats_without_url() {
        let pr = json!({ "streamingData": { "adaptiveFormats": [
            { "mimeType": "audio/mp4", "itag": 140 },
            { "mimeType": "video/mp4", "url": "https://v" },
            { "mimeType": "audio/webm", "url": "https://a" },
        ] } });
        assert_eq!(probe_url(&build(Client::Tv, "x", pr)), Some("https://a"));
        let pr = json!({ "streamingData": { "adaptiveFormats": [{ "mimeType": "audio/mp4" }, { "mimeType": "video/mp4", "url": "https://v" }] } });
        assert_eq!(probe_url(&build(Client::Tv, "x", pr)), Some("https://v"));
        let pr = json!({ "streamingData": { "adaptiveFormats": [{ "mimeType": "audio/mp4" }] } });
        assert_eq!(probe_url(&build(Client::Tv, "x", pr)), None);
    }
}

#[cfg(test)]
mod reason_tests {
    use super::same_reason;

    #[test]
    fn members_only_refusal_is_told_once() {
        let r = |s: &str| s.to_string();
        let refusals = [
            r("This video is available to this channel's members on level: Seriously (or any higher level). Join this YouTube channel from your computer or mobile app."),
            r("This video is available to this channel's members on level: Seriously (or any higher level). Join this YouTube channel from your computer or mobile app."),
            r("This video is available to this channel's members on level: Seriously (or any higher level). Join this channel to get access to members-only content and other exclusive perks."),
        ];
        let got = same_reason(&refusals, 3).unwrap();
        assert!(got.starts_with("This video is available to this channel's members"));
    }

    #[test]
    fn different_reasons_or_other_failures_keep_the_full_report() {
        let r = |s: &str| s.to_string();
        assert_eq!(same_reason(&[r("Video unavailable"), r("Sign in to confirm your age")], 2), None);
        // A client that failed some other way (network, no formats) is not a refusal.
        assert_eq!(same_reason(&[r("Video unavailable")], 2), None);
        assert_eq!(same_reason(&[r(""), r("")], 2), None);
    }

    #[test]
    fn age_refusals_are_told_from_others() {
        use super::is_age_refusal;
        assert!(is_age_refusal("Sign in to confirm your age"));
        assert!(is_age_refusal("This video may be inappropriate for some users."));
        assert!(!is_age_refusal("This video is private"));
        assert!(!is_age_refusal("Video unavailable"));
        assert!(!is_age_refusal(""));
    }

    #[test]
    fn a_brand_accounts_age_refusal_is_known() {
        use super::wants_primary_account;
        // #74, the signed-in TV client's words for a brand account.
        assert!(wants_primary_account("Sorry, something is wrong. This video may be inappropriate for some users. Sign in to your primary account to confirm your age."));
        assert!(!wants_primary_account("Sign in to confirm your age"));
        assert!(!wants_primary_account("This video is private"));
    }
}

