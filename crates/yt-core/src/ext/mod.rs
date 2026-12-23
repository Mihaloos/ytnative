//! Third-party integrations: SponsorBlock, DeArrow, Return YouTube Dislike and unlocalized (oEmbed)
//! titles, plus a small in-memory TTL cache so screens can ask for the same video repeatedly.
//!
//! Every call is blocking and meant for a worker thread. Pass the `reqwest::blocking::Client` you
//! already have (e.g. `Session::http`).

pub mod aislist;
pub mod cache;
pub mod dearrow;
pub mod oembed;
pub mod ryd;
pub mod sponsorblock;

pub use cache::TtlCache;

use anyhow::{bail, Result};
use reqwest::blocking::Client;
use serde::de::DeserializeOwned;
use std::time::Duration;

/// Per-request timeout for third-party services: these are nice-to-haves, never block the UI long.
pub(crate) const TIMEOUT: Duration = Duration::from_secs(10);
pub(crate) const USER_AGENT: &str = concat!("ytnative/", env!("CARGO_PKG_VERSION"));

/// GET `url` with `query`, decode JSON. `Ok(None)` when the service answers 404 ("no data").
pub(crate) fn get_json<T: DeserializeOwned>(http: &Client, url: &str, query: &[(&str, &str)]) -> Result<Option<T>> {
    let resp = http.get(url).query(query).header("User-Agent", USER_AGENT).timeout(TIMEOUT).send()?;
    let status = resp.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !status.is_success() {
        bail!("{url}: HTTP {status}");
    }
    Ok(Some(resp.json()?))
}

/// Cached front door for the screens: one instance per app, shared across worker threads.
/// "No data" answers are cached too; errors are not (the next call retries).
pub struct Ext {
    pub http: Client,
    sponsor: TtlCache<String, Vec<sponsorblock::Segment>>,
    branding: TtlCache<String, Option<dearrow::Branding>>,
    votes: TtlCache<String, Option<ryd::Votes>>,
    /// Titles and channels as oEmbed tells them.
    videos: TtlCache<String, Option<oembed::OEmbed>>,
}

impl Ext {
    pub fn new(http: Client) -> Ext {
        let hour = Duration::from_secs(3600);
        Ext {
            http,
            sponsor: TtlCache::new(hour, 64),
            branding: TtlCache::new(hour, 1024),
            votes: TtlCache::new(Duration::from_secs(600), 256),
            videos: TtlCache::new(Duration::from_secs(6 * 3600), 1024),
        }
    }

    /// SponsorBlock segments for `categories` (the cache key includes the category set).
    pub fn segments(&self, video_id: &str, categories: &[sponsorblock::Category]) -> Result<Vec<sponsorblock::Segment>> {
        let key = format!("{video_id}|{}", categories.iter().map(|c| c.as_str()).collect::<Vec<_>>().join(","));
        self.sponsor.get_or_try_insert_with(key, || sponsorblock::fetch(&self.http, video_id, categories))
    }

    pub fn branding(&self, video_id: &str) -> Result<Option<dearrow::Branding>> {
        self.branding.get_or_try_insert_with(video_id.to_string(), || dearrow::fetch(&self.http, video_id))
    }

    pub fn votes(&self, video_id: &str) -> Result<Option<ryd::Votes>> {
        self.votes.get_or_try_insert_with(video_id.to_string(), || ryd::fetch(&self.http, video_id))
    }

    pub fn original_title(&self, video_id: &str) -> Result<Option<String>> {
        Ok(self.oembed(video_id)?.map(|o| o.title))
    }

    fn oembed(&self, video_id: &str) -> Result<Option<oembed::OEmbed>> {
        self.videos.get_or_try_insert_with(video_id.to_string(), || oembed::fetch(&self.http, video_id))
    }

    /// The address of a video's channel ("https://www.youtube.com/@handle"), for the cards that
    /// carry no channel id (Home's).
    pub fn channel_url(&self, video_id: &str) -> Result<Option<String>> {
        Ok(self.channel(video_id)?.map(|(_, url)| url))
    }

    /// The name and address of a video's channel.
    pub fn channel(&self, video_id: &str) -> Result<Option<(String, String)>> {
        Ok(self.oembed(video_id)?.map(|o| (o.author_name, o.author_url)).filter(|(_, u)| !u.is_empty()))
    }

    /// The id ("UC...") of the channel at `url` (".../@handle").
    pub fn channel_id(&self, url: &str) -> Result<Option<String>> {
        let body = serde_json::json!({ "url": url, "context": { "client": { "clientName": "WEB", "clientVersion": "2.20251201.01.00" } } });
        let v: serde_json::Value =
            self.http.post("https://www.youtube.com/youtubei/v1/navigation/resolve_url?prettyPrint=false").json(&body).timeout(TIMEOUT).send()?.error_for_status()?.json()?;
        Ok(v["endpoint"]["browseEndpoint"]["browseId"].as_str().filter(|id| id.starts_with("UC")).map(str::to_string))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "asks YouTube"]
    fn live_channel_id() {
        let ext = super::Ext::new(crate::net::builder().build().unwrap());
        assert_eq!(ext.channel_id("https://www.youtube.com/@YouTube").unwrap().as_deref(), Some("UCBR8-60-B28hp2BmDPdntcQ"));
    }
}
