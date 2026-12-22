//! A channel's videos in a chosen order.
//!
//! The TV client's channel page comes as shelves in YouTube's own mixed order (a "Live now" row,
//! a featured row, the popular uploads, ...), and it has no sorting. The web client's "Videos" tab
//! does: its chip bar offers newest / popular / oldest, and the chips are continuation tokens over
//! the same list, so they page on like any other list. This module asks the web client for that
//! list and hands back the parsed page; nothing here is used for playback.

use crate::innertube::{Api, Client};
use crate::model::Page;
use anyhow::{anyhow, Result};
use serde_json::{json, Value};

/// The "Videos" tab's `params` (protobuf: `{2:"videos", 110:{1:{7:{}}}}`).
const VIDEOS_TAB: &str = "EgZ2aWRlb3PyBgQKAjoA";

/// The order of a channel's videos, as its Videos tab's chips offer it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    Latest,
    Popular,
    Oldest,
}

impl Sort {
    pub const ALL: [Sort; 3] = [Sort::Latest, Sort::Popular, Sort::Oldest];

    /// The setting value of this order ("latest", "popular", "oldest").
    pub fn key(self) -> &'static str {
        match self {
            Sort::Latest => "latest",
            Sort::Popular => "popular",
            Sort::Oldest => "oldest",
        }
    }

    pub fn from_key(k: &str) -> Option<Sort> {
        Sort::ALL.into_iter().find(|s| s.key() == k)
    }

    /// The sort's position in the Videos tab's chip bar (newest, popular, oldest).
    fn chip(self) -> usize {
        match self {
            Sort::Latest => 0,
            Sort::Popular => 1,
            Sort::Oldest => 2,
        }
    }
}

/// One page of a channel's videos in `sort` order; `continuation` is the previous page's token.
pub fn page(api: &Api<'_>, channel_id: &str, sort: Sort, continuation: Option<&str>) -> Result<Page> {
    if let Some(c) = continuation {
        return Ok(crate::parse::page(&browse(api, json!({ "continuation": c }))?));
    }
    let first_raw = browse(api, json!({ "browseId": channel_id, "params": VIDEOS_TAB }))?;
    let first = crate::parse::page(&first_raw);
    if sort == Sort::Latest {
        return Ok(first);
    }
    // The sort's own page arrives as a continuation, without a header: the name comes from the
    // list's first page.
    // A channel with a few videos has no sorts: its videos as they are.
    let Some(token) = chip_token(&first_raw, sort.chip()) else { return Ok(first) };
    let mut out = crate::parse::page(&browse(api, json!({ "continuation": token }))?);
    if out.title.is_none() {
        out.title = first.title;
    }
    Ok(out)
}

/// The channel id a YouTube feed tab's `params` names, when it names one: the Channels section's
/// cards browse `FEsubscriptions` with the channel's own tab, and the tab's protobuf carries the
/// channel id (the app otherwise never sees it).
pub fn channel_in_params(params: &str) -> Option<String> {
    let bytes = crate::comment_threads::decode_b64(params)?;
    let id = bytes.windows(24).find(|w| {
        w.starts_with(b"UC") && w[2..].iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_' || *c == b'-')
    })?;
    String::from_utf8(id.to_vec()).ok()
}

/// The web client's browse call; the lists are public, so no account goes with it.
fn browse(api: &Api<'_>, body: Value) -> Result<Value> {
    api.call(Client::Web, "browse", body, None)
}

/// The continuation token of the `index`th chip of the Videos tab's chip bar.
fn chip_token(resp: &Value, index: usize) -> Option<String> {
    let mut chips = Vec::new();
    collect_chips(resp, &mut chips);
    let chip = chips.get(index)?;
    chip["tapCommand"]["innertubeCommand"]["continuationCommand"]["token"].as_str().map(str::to_string)
}

fn collect_chips<'a>(v: &'a Value, out: &mut Vec<&'a Value>) {
    if out.len() > 4 {
        return;
    }
    match v {
        Value::Object(m) => {
            if let Some(c) = m.get("chipViewModel") {
                out.push(c);
                return;
            }
            for (k, x) in m {
                if k != "frameworkUpdates" && k != "responseContext" {
                    collect_chips(x, out);
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|x| collect_chips(x, out)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sort_names_are_the_feed_keys() {
        for s in Sort::ALL {
            assert_eq!(Sort::from_key(s.key()), Some(s));
        }
        assert_eq!(Sort::from_key("nope"), None);
    }

    #[test]
    fn a_channels_feed_tab_params_name_the_channel() {
        // The Channels section's card for "shiey", as the TV client returned it.
        assert_eq!(
            channel_in_params("igMaChhVQ1pCSTZQZzI2NVJ5UVoxTDhweGJuUUE%3D").as_deref(),
            Some("UCZBI6Pg265RyQZ1L8pxbnQA")
        );
        assert_eq!(channel_in_params("EgZ2aWRlb3PyBgQKAjoA"), None);
    }

    #[test]
    fn the_chip_tokens_are_taken_in_order() {
        let resp = json!({
            "content": { "chipBarViewModel": { "chips": [
                { "chipViewModel": { "text": "Latest", "tapCommand": { "innertubeCommand": { "continuationCommand": { "token": "NEWEST" } } } } },
                { "chipViewModel": { "text": "Popular", "tapCommand": { "innertubeCommand": { "continuationCommand": { "token": "POPULAR" } } } } },
                { "chipViewModel": { "text": "Oldest", "tapCommand": { "innertubeCommand": { "continuationCommand": { "token": "OLDEST" } } } } },
            ] } }
        });
        assert_eq!(chip_token(&resp, 0).as_deref(), Some("NEWEST"));
        assert_eq!(chip_token(&resp, 1).as_deref(), Some("POPULAR"));
        assert_eq!(chip_token(&resp, 2).as_deref(), Some("OLDEST"));
        assert_eq!(chip_token(&resp, 3), None);
    }

    /// Live: NASA's channel in the three orders, and one more page (the web client's tokens).
    #[test]
    #[ignore]
    fn live_a_channels_videos_in_three_orders() {
        let http = crate::net::builder().timeout(std::time::Duration::from_secs(30)).build().unwrap();
        let cfg = crate::bootstrap::fetch(&http).unwrap();
        let api = Api { http: &http, cfg: &cfg };
        let first = |sort| {
            let p = page(&api, "UCLA_DiR1FfKNvjuUpBHmylQ", sort, None).unwrap();
            let id = p.shelves.first().and_then(|s| s.items.first()).map(|i| i.id.clone()).unwrap_or_default();
            (id, p.continuation, p.title)
        };
        let (latest, next, title) = first(Sort::Latest);
        let (popular, _, _) = first(Sort::Popular);
        let (oldest, _, _) = first(Sort::Oldest);
        assert_eq!(title.as_deref(), Some("NASA"), "the channel's name comes with the list's first page");
        assert!(!latest.is_empty() && !popular.is_empty() && !oldest.is_empty());
        assert_ne!(latest, popular);
        assert_ne!(popular, oldest);
        let more = page(&api, "UCLA_DiR1FfKNvjuUpBHmylQ", Sort::Latest, next.as_deref()).expect("a second page");
        assert!(!more.shelves.is_empty());
    }
}
