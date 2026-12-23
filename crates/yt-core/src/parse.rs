//! InnerTube response → `model`. Written against TVHTML5 responses (tileRenderer family) and the
//! newer view-model family (lockupViewModel) that search and some shelves use.
//!
//! The parser is deliberately structural rather than path-exact: YouTube moves wrappers around
//! often, so we look for the renderers we understand wherever they occur.

use crate::innertube::text;
use crate::model::{Endpoint, Item, ItemKind, Page, Shelf, Tab};
use serde_json::Value;

/// Parses a browse / search / continuation response into a page.
pub fn page(resp: &Value) -> Page {
    let mut page = Page::default();
    let mut loose = Shelf::default();
    collect(resp, &mut page, &mut loose, 0);
    if !loose.items.is_empty() {
        page.shelves.insert(0, loose);
    }
    if page.continuation.is_none() {
        page.continuation = page_continuation(resp).or_else(|| web_continuation(resp));
    }
    page.shelves.retain(|s| !s.items.is_empty());
    page.shelves = merge_grid_rows(std::mem::take(&mut page.shelves));
    if page.title.is_none() {
        page.title = header_title(resp);
    }
    page
}

/// A channel page's name, from its header (`tvSurfaceContentRenderer.header.channelHeaderRenderer`),
/// or the web client's channel metadata (a channel's videos list, `channel_videos`).
fn header_title(resp: &Value) -> Option<String> {
    let surface = &resp["contents"]["tvBrowseRenderer"]["content"]["tvSurfaceContentRenderer"];
    text(&surface["header"]["channelHeaderRenderer"]["title"])
        .or_else(|| text(&resp["metadata"]["channelMetadataRenderer"]["title"]))
        .or_else(|| text(&resp["header"]["pageHeaderRenderer"]["pageTitle"]))
        .filter(|t| !t.trim().is_empty())
}

/// TV grids arrive as a run of untitled shelves, one per row. Join each run into one shelf.
fn merge_grid_rows(shelves: Vec<Shelf>) -> Vec<Shelf> {
    let mut out: Vec<Shelf> = Vec::new();
    for s in shelves {
        match out.last_mut() {
            Some(prev) if s.title.is_empty() && prev.title.is_empty() => {
                prev.items.extend(s.items);
                if s.continuation.is_some() {
                    prev.continuation = s.continuation;
                }
            }
            _ => out.push(s),
        }
    }
    out
}

fn collect(v: &Value, page: &mut Page, loose: &mut Shelf, depth: usize) {
    if depth > 64 {
        return;
    }
    match v {
        Value::Object(m) => {
            if let Some(s) = m.get("shelfRenderer").or_else(|| m.get("gridRenderer").filter(|_| false)) {
                page.shelves.push(shelf(s));
                return;
            }
            if let Some(t) = m.get("tabRenderer") {
                page.tabs.push(tab(t));
                // A selected tab carries the content being shown.
                if t["selected"].as_bool() == Some(true) {
                    if let Some(c) = t.get("content") {
                        collect(c, page, loose, depth + 1);
                        // Its section list goes on (2026-11: Subscriptions, whose channels are
                        // the tabs, keeps its next page here).
                        if page.continuation.is_none() {
                            let inner = &c["tvSurfaceContentRenderer"]["content"];
                            page.continuation = continuation_token(&inner["sectionListRenderer"]["continuations"]).or_else(|| continuation_token(&inner["gridRenderer"]["continuations"]));
                        }
                    }
                }
                return;
            }
            if let Some(it) = item(v) {
                loose.items.push(it);
                return;
            }
            // Skip menus / overlays (their tiles are actions, not content) and every ad slot.
            for (k, x) in m {
                if matches!(
                    k.as_str(),
                    "menu" | "onLongPressCommand" | "overlay" | "frameworkUpdates" | "responseContext" | "adSlotRenderer" | "promotedSparklesWebRenderer" | "adSlotAndLayoutMetadata"
                ) {
                    continue;
                }
                collect(x, page, loose, depth + 1);
            }
        }
        Value::Array(a) => a.iter().for_each(|x| collect(x, page, loose, depth + 1)),
        _ => {}
    }
}

fn shelf(s: &Value) -> Shelf {
    let mut out = Shelf {
        title: shelf_title(s).unwrap_or_default(),
        endpoint: s.get("endpoint").and_then(endpoint),
        ..Default::default()
    };
    let content = &s["content"];
    let mut sink_page = Page::default();
    let mut sink = Shelf::default();
    collect(content, &mut sink_page, &mut sink, 0);
    out.items = sink.items;
    // Nested shelves (rare) are flattened into this one.
    for nested in sink_page.shelves {
        out.items.extend(nested.items);
    }
    out.continuation = first_continuation(content);
    out
}

fn shelf_title(s: &Value) -> Option<String> {
    let h = &s["headerRenderer"]["shelfHeaderRenderer"];
    text(&h["avatarLockup"]["avatarLockupRenderer"]["title"])
        .or_else(|| text(&h["title"]))
        .or_else(|| text(&s["title"]))
        .or_else(|| text(&s["headerRenderer"]["shelfHeaderRenderer"]["avatarLockup"]["avatarLockupRenderer"]["title"]))
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
}

fn tab(t: &Value) -> Tab {
    Tab {
        title: text(&t["title"]).unwrap_or_default(),
        thumbnail: best_thumb(&t["thumbnail"]["thumbnails"]),
        selected: t["selected"].as_bool().unwrap_or(false),
        endpoint: t.get("endpoint").and_then(endpoint),
    }
}

/// One content card, from either renderer family.
pub fn item(v: &Value) -> Option<Item> {
    if let Some(t) = v.get("tileRenderer") {
        return tile(t);
    }
    if let Some(l) = v.get("lockupViewModel") {
        return lockup(l);
    }
    None
}

fn tile(t: &Value) -> Option<Item> {
    let id = t["contentId"].as_str()?.to_string();
    let meta = &t["metadata"]["tileMetadataRenderer"];
    let lines: Vec<String> = meta["lines"]
        .as_array()
        .map(|ls| {
            ls.iter()
                .filter_map(|l| {
                    let parts: Vec<String> = l["lineRenderer"]["items"]
                        .as_array()?
                        .iter()
                        .filter_map(|i| text(&i["lineItemRenderer"]["text"]))
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty() && s != "•")
                        .collect();
                    (!parts.is_empty()).then(|| parts.join(" • "))
                })
                .collect()
        })
        .unwrap_or_default();
    let header = &t["header"]["tileHeaderRenderer"];
    let mut badge = None;
    let mut progress = None;
    let mut kind = match t["contentType"].as_str().unwrap_or("") {
        "TILE_CONTENT_TYPE_CHANNEL" => ItemKind::Channel,
        "TILE_CONTENT_TYPE_PLAYLIST" => ItemKind::Playlist,
        "TILE_CONTENT_TYPE_SHORTS" => ItemKind::Short,
        "TILE_CONTENT_TYPE_VIDEO" => ItemKind::Video,
        _ => ItemKind::Unknown,
    };
    for o in header["thumbnailOverlays"].as_array().into_iter().flatten() {
        if let Some(ts) = o.get("thumbnailOverlayTimeStatusRenderer") {
            badge = text(&ts["text"]);
            match ts["style"].as_str() {
                Some("LIVE") => kind = ItemKind::Live,
                Some("UPCOMING") => kind = ItemKind::Upcoming,
                Some("SHORTS") => kind = ItemKind::Short,
                _ => {}
            }
            // A mix tile (Home, Subscriptions) is marked only by its "MIX" icon (SmartTube MSC db543d4d).
            if ts["icon"]["iconType"].as_str() == Some("MIX") {
                kind = ItemKind::Mix;
            }
        }
        if let Some(rp) = o.get("thumbnailOverlayResumePlaybackRenderer") {
            progress = rp["percentDurationWatched"].as_u64().map(|p| p.min(100) as u8);
        }
    }
    let endpoint = t.get("onSelectCommand").and_then(endpoint);
    if matches!(endpoint, Some(Endpoint::Watch { .. })) && kind == ItemKind::Unknown {
        kind = ItemKind::Video;
    }
    if t["onSelectCommand"].get("reelWatchEndpoint").is_some() {
        kind = ItemKind::Short;
    }
    // The first part of the first line: a search result puts the channel, views and age on one
    // line ("Channel • 3.9K • 1d ago", #46).
    let channel = meta["lines"][0]["lineRenderer"]["items"]
        .as_array()
        .and_then(|is| is.iter().filter_map(|i| text(&i["lineItemRenderer"]["text"])).map(|s| s.trim().to_string()).find(|s| !s.is_empty() && s != "•"))
        .filter(|_| matches!(kind, ItemKind::Video | ItemKind::Live | ItemKind::Upcoming));
    let menu = crate::actions::menu_actions(t);
    Some(Item {
        kind,
        id,
        title: text(&meta["title"])
            .or_else(|| header["thumbnailOverlays"].as_array()?.iter().find_map(|o| text(&o["tileMetadataRenderer"]["title"])))
            .unwrap_or_default(),
        channel,
        lines,
        thumbnail: best_thumb(&header["thumbnail"]["thumbnails"]),
        badge,
        progress,
        resume_secs: start_secs(&t["onSelectCommand"]),
        members_only: members_only(t),
        endpoint,
        channel_id: channel_id(t, &menu),
        menu,
    })
}

fn lockup(l: &Value) -> Option<Item> {
    let id = l["contentId"].as_str()?.to_string();
    let meta = &l["metadata"]["lockupMetadataViewModel"];
    let rows = &meta["metadata"]["contentMetadataViewModel"]["metadataRows"];
    let lines: Vec<String> = rows
        .as_array()
        .map(|rs| {
            rs.iter()
                .filter_map(|r| {
                    let parts: Vec<String> = r["metadataParts"].as_array()?.iter().filter_map(|p| text(&p["text"])).collect();
                    (!parts.is_empty()).then(|| parts.join(" • "))
                })
                .collect()
        })
        .unwrap_or_default();
    let img = &l["contentImage"]["thumbnailViewModel"];
    let img = if img.is_null() { &l["contentImage"]["collectionThumbnailViewModel"]["primaryThumbnail"]["thumbnailViewModel"] } else { img };
    let mut badge = None;
    let mut progress = None;
    // Live and mix badges are told by their style and icon: their text is in the request's
    // language ("LIVE", "ÉLŐ"; "Mix", "Egyveleg").
    let (mut live, mut mix) = (false, false);
    let mut seen = |b: &Value| {
        let icon = |name: &str| b["icon"]["sources"].as_array().into_iter().flatten().any(|s| s["clientResource"]["imageName"].as_str() == Some(name));
        live |= b["badgeStyle"].as_str() == Some("THUMBNAIL_OVERLAY_BADGE_STYLE_LIVE") || icon("LIVE");
        mix |= icon("MIX");
    };
    for o in img["overlays"].as_array().into_iter().flatten() {
        for b in o["thumbnailBottomOverlayViewModel"]["badges"].as_array().into_iter().flatten() {
            seen(&b["thumbnailBadgeViewModel"]);
            if let Some(t) = b["thumbnailBadgeViewModel"]["text"].as_str() {
                badge = Some(t.to_string());
            }
        }
        seen(&o["thumbnailOverlayBadgeViewModel"]["thumbnailBadges"][0]["thumbnailBadgeViewModel"]);
        if let Some(t) = o["thumbnailOverlayBadgeViewModel"]["thumbnailBadges"][0]["thumbnailBadgeViewModel"]["text"].as_str() {
            badge = Some(t.to_string());
        }
        if let Some(p) = o["thumbnailBottomOverlayViewModel"]["progressBar"]["thumbnailOverlayProgressBarViewModel"]["startPercent"].as_u64() {
            progress = Some(p.min(100) as u8);
        }
    }
    let mut kind = match l["contentType"].as_str().unwrap_or("") {
        "LOCKUP_CONTENT_TYPE_VIDEO" => ItemKind::Video,
        "LOCKUP_CONTENT_TYPE_SHORT" => ItemKind::Short,
        "LOCKUP_CONTENT_TYPE_PLAYLIST" => ItemKind::Playlist,
        "LOCKUP_CONTENT_TYPE_ALBUM" => ItemKind::Playlist,
        "LOCKUP_CONTENT_TYPE_PODCAST" => ItemKind::Playlist,
        "LOCKUP_CONTENT_TYPE_CHANNEL" => ItemKind::Channel,
        _ => ItemKind::Unknown,
    };
    if live || badge.as_deref().is_some_and(|b| b.eq_ignore_ascii_case("live")) {
        kind = ItemKind::Live;
    }
    if mix || badge.as_deref().is_some_and(|b| b.to_ascii_lowercase().contains("mix")) {
        kind = ItemKind::Mix;
    }
    let cmd = &l["rendererContext"]["commandContext"]["onTap"]["innertubeCommand"];
    let endpoint = endpoint(cmd).or_else(|| match kind {
        ItemKind::Video | ItemKind::Live => Some(Endpoint::Watch { video_id: id.clone(), playlist_id: None, params: None }),
        _ => None,
    });
    // The first part of the first row: a search result puts the channel, views and age on one
    // row ("Channel • 3.9K • 1d ago", #46).
    let channel = text(&rows[0]["metadataParts"][0]["text"]).map(|s| s.trim().to_string()).filter(|s| !s.is_empty() && matches!(kind, ItemKind::Video | ItemKind::Live));
    let menu = crate::actions::menu_actions(l);
    Some(Item {
        kind,
        id,
        title: text(&meta["title"]).unwrap_or_default(),
        channel,
        lines,
        thumbnail: img["image"]["sources"].as_array().and_then(|s| pick_largest(s)),
        badge,
        progress,
        resume_secs: start_secs(cmd),
        members_only: members_only(l),
        endpoint,
        channel_id: channel_id(l, &menu),
        menu,
    })
}

/// The channel a card's video is by: its menu's "Go to channel", or the link on the channel's name
/// in its lines (the player's suggestions).
fn channel_id(card: &Value, menu: &[crate::actions::MenuAction]) -> Option<String> {
    let in_menu = menu.iter().find_map(|a| match &a.command {
        crate::actions::MenuCommand::Browse { browse_id, .. } if browse_id.starts_with("UC") => Some(browse_id.clone()),
        _ => None,
    });
    in_menu.or_else(|| {
        let lines = card["metadata"]["tileMetadataRenderer"]["lines"].as_array()?;
        let items = lines.iter().filter_map(|l| l["lineRenderer"]["items"].as_array()).flatten();
        let runs = items.filter_map(|i| i["lineItemRenderer"]["text"]["runs"].as_array()).flatten();
        runs.filter_map(|r| r["navigationEndpoint"]["browseEndpoint"]["browseId"].as_str()).find(|id| id.starts_with("UC")).map(str::to_string)
    })
}

/// The item carries YouTube's members-only badge anywhere in it: a TV tile puts it in a metadata
/// line (`metadataBadgeRenderer.style` `BADGE_STYLE_TYPE_MEMBERS_ONLY`), a lockup in its own
/// badge view model (`BADGE_MEMBERS_ONLY`).
fn members_only(v: &Value) -> bool {
    match v {
        Value::String(s) => s.ends_with("MEMBERS_ONLY"),
        Value::Array(a) => a.iter().any(members_only),
        Value::Object(o) => o.iter().any(|(k, v)| k != "menu" && members_only(v)),
        _ => false,
    }
}

/// A watch command's start, to the second (YouTube's resume point on a partly watched card).
fn start_secs(c: &Value) -> Option<u64> {
    c["watchEndpoint"]["startTimeSeconds"].as_u64().filter(|s| *s > 0)
}

/// Endpoint from any command object (`onSelectCommand`, `navigationEndpoint`, `innertubeCommand`).
pub fn endpoint(c: &Value) -> Option<Endpoint> {
    if let Some(w) = c.get("watchEndpoint") {
        return Some(Endpoint::Watch {
            video_id: w["videoId"].as_str()?.to_string(),
            playlist_id: w["playlistId"].as_str().map(str::to_string),
            params: w["params"].as_str().map(str::to_string),
        });
    }
    if let Some(w) = c.get("reelWatchEndpoint") {
        return Some(Endpoint::Watch { video_id: w["videoId"].as_str()?.to_string(), playlist_id: None, params: None });
    }
    if let Some(w) = c.get("watchPlaylistEndpoint") {
        return Some(Endpoint::Watch {
            video_id: String::new(),
            playlist_id: w["playlistId"].as_str().map(str::to_string),
            params: w["params"].as_str().map(str::to_string),
        });
    }
    if let Some(b) = c.get("browseEndpoint") {
        return Some(Endpoint::Browse {
            browse_id: b["browseId"].as_str()?.to_string(),
            params: b["params"].as_str().map(str::to_string),
        });
    }
    if let Some(s) = c.get("searchEndpoint") {
        return Some(Endpoint::Search { query: s["query"].as_str()?.to_string(), params: s["params"].as_str().map(str::to_string) });
    }
    None
}

fn pick_largest(list: &[Value]) -> Option<String> {
    let best = list.iter().max_by_key(|t| t["width"].as_u64().unwrap_or(0))?;
    let url = best["url"].as_str()?;
    Some(if url.starts_with("//") { format!("https:{url}") } else { url.to_string() })
}

fn best_thumb(list: &Value) -> Option<String> {
    list.as_array().and_then(|l| pick_largest(l))
}

/// The next items of ONE shelf (a horizontal continuation answer) and its next token, in
/// MediaServiceCore's order: horizontalListContinuation, gridContinuation,
/// playlistVideoListContinuation, tvSurfaceContentContinuation's grid, else every shelf of a
/// sectionListContinuation flattened (token: the last shelf's).
pub fn shelf_continuation(resp: &Value) -> (Vec<Item>, Option<String>) {
    let cc = &resp["continuationContents"];
    let lists = [
        (&cc["horizontalListContinuation"]["items"], &cc["horizontalListContinuation"]["continuations"]),
        (&cc["gridContinuation"]["items"], &cc["gridContinuation"]["continuations"]),
        (&cc["playlistVideoListContinuation"]["contents"], &cc["playlistVideoListContinuation"]["continuations"]),
        (
            &cc["tvSurfaceContentContinuation"]["content"]["gridRenderer"]["items"],
            &cc["tvSurfaceContentContinuation"]["content"]["gridRenderer"]["continuations"],
        ),
    ];
    for (items, conts) in lists {
        if let Some(a) = items.as_array() {
            return (a.iter().filter_map(item).collect(), continuation_token(conts));
        }
    }
    // A section list: all its shelves' items in one row, the last shelf's token (else the list's).
    let p = page(resp);
    let token = p.shelves.last().and_then(|s| s.continuation.clone()).or(p.continuation);
    (p.shelves.into_iter().flat_map(|s| s.items).collect(), token)
}

/// The vertical continuation of a page: the first `nextContinuationData` / continuation command
/// that belongs to the section list rather than to a shelf.
fn page_continuation(resp: &Value) -> Option<String> {
    let candidates = [
        &resp["contents"]["tvBrowseRenderer"]["content"]["tvSurfaceContentRenderer"]["content"]["sectionListRenderer"]["continuations"],
        // A page that is one grid (History): its grid's token loads the next rows.
        &resp["contents"]["tvBrowseRenderer"]["content"]["tvSurfaceContentRenderer"]["content"]["gridRenderer"]["continuations"],
        &resp["contents"]["sectionListRenderer"]["continuations"],
        &resp["continuationContents"]["sectionListContinuation"]["continuations"],
        &resp["continuationContents"]["gridContinuation"]["continuations"],
        &resp["continuationContents"]["horizontalListContinuation"]["continuations"],
    ];
    candidates.iter().find_map(|c| continuation_token(c))
}

/// A continuation of the newer web surfaces (a channel's videos list, `channel_videos`): the last
/// item of the grid is a `continuationItemRenderer` carrying the next page's token.
fn web_continuation(resp: &Value) -> Option<String> {
    fn find(v: &Value, depth: usize) -> Option<String> {
        if depth > 64 {
            return None;
        }
        match v {
            Value::Object(m) => {
                if let Some(t) = m
                    .get("continuationItemRenderer")
                    .and_then(|c| c["continuationEndpoint"]["continuationCommand"]["token"].as_str())
                {
                    return Some(t.to_string());
                }
                for (k, x) in m {
                    if k != "frameworkUpdates" && k != "responseContext" {
                        if let Some(t) = find(x, depth + 1) {
                            return Some(t);
                        }
                    }
                }
                None
            }
            Value::Array(a) => a.iter().find_map(|x| find(x, depth + 1)),
            _ => None,
        }
    }
    find(resp, 0)
}

fn first_continuation(v: &Value) -> Option<String> {
    match v {
        Value::Object(m) => {
            if let Some(c) = m.get("continuations") {
                if let Some(t) = continuation_token(c) {
                    return Some(t);
                }
            }
            m.values().find_map(first_continuation)
        }
        Value::Array(a) => a.iter().find_map(first_continuation),
        _ => None,
    }
}

fn continuation_token(c: &Value) -> Option<String> {
    c.as_array()?.iter().find_map(|x| {
        x["nextContinuationData"]["continuation"]
            .as_str()
            .or_else(|| x["reloadContinuationData"]["continuation"].as_str())
            .map(str::to_string)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn a_cards_channel_comes_from_its_menu_or_its_lines() {
        let go = serde_json::json!({ "showMenuCommand": { "menu": { "menuRenderer": { "items": [
            { "menuNavigationItemRenderer": { "text": { "simpleText": "Go to channel" }, "navigationEndpoint": { "browseEndpoint": { "browseId": "UCmenu" } } } }
        ] } } } });
        let line = serde_json::json!([{ "lineRenderer": { "items": [
            { "lineItemRenderer": { "text": { "runs": [{ "text": "Name", "navigationEndpoint": { "browseEndpoint": { "browseId": "UCline" } } }] } } }
        ] } }]);
        let tile = |press: serde_json::Value, lines: serde_json::Value| {
            let t = serde_json::json!({ "tileRenderer": {
                "contentId": "v", "contentType": "TILE_CONTENT_TYPE_VIDEO", "onLongPressCommand": press,
                "metadata": { "tileMetadataRenderer": { "lines": lines } }
            } });
            item(&t).unwrap().channel_id
        };
        assert_eq!(tile(go, serde_json::json!([])).as_deref(), Some("UCmenu"));
        assert_eq!(tile(serde_json::json!({}), line).as_deref(), Some("UCline"));
        assert_eq!(tile(serde_json::json!({}), serde_json::json!([])), None, "Home's cards name none");
    }

    #[test]
    fn a_web_grid_continues_with_its_continuation_item() {
        let resp = serde_json::json!({ "contents": { "richGridRenderer": { "contents": [
            { "richItemRenderer": { "content": { "videoRenderer": { "videoId": "A" } } } },
            { "continuationItemRenderer": { "continuationEndpoint": { "continuationCommand": { "token": "NEXT" } } } }
        ] } } });
        assert_eq!(super::page(&resp).continuation.as_deref(), Some("NEXT"));
    }

    #[test]
    fn a_page_that_is_one_grid_continues_with_the_grids_token() {
        // History: the surface holds a single gridRenderer, and its token is the next rows'.
        let resp = serde_json::json!({ "contents": { "tvBrowseRenderer": { "content": { "tvSurfaceContentRenderer": { "content": {
            "gridRenderer": { "items": [], "continuations": [{ "nextContinuationData": { "continuation": "NEXT" } }] }
        }}}}}});
        assert_eq!(page(&resp).continuation.as_deref(), Some("NEXT"));
    }

    #[test]
    fn a_tabbed_page_goes_on_from_its_shown_tab() {
        // Subscriptions (2026-11): the channels are tabs, "All" is shown and its list goes on.
        let list = |token: &str| serde_json::json!({ "tvSurfaceContentRenderer": { "content": { "sectionListRenderer": {
            "contents": [],
            "continuations": [{ "nextContinuationData": { "continuation": token } }]
        } } } });
        let resp = serde_json::json!({ "contents": { "tvBrowseRenderer": { "content": { "tvSecondaryNavRenderer": { "sections": [{
            "tvSecondaryNavSectionRenderer": { "tabs": [
                { "tabRenderer": { "title": "All", "selected": true, "content": list("ALL") } },
                { "tabRenderer": { "title": "A channel", "content": list("CHANNEL") } }
            ] }
        }] } } } } });
        let p = page(&resp);
        assert_eq!(p.tabs.len(), 2);
        assert_eq!(p.continuation.as_deref(), Some("ALL"));
    }

    fn fixture(name: &str) -> Option<Value> {
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/private").join(name);
        let raw = std::fs::read_to_string(p).ok()?;
        serde_json::from_str(&raw).ok()
    }

    #[test]
    fn private_fixtures_parse() {
        for name in ["home.json", "subs.json", "history.json", "library.json", "search.json", "next.json", "channel.json"] {
            let Some(v) = fixture(name) else {
                eprintln!("skip {name} (no private fixture)");
                continue;
            };
            let p = page(&v);
            eprintln!(
                "{name}: {} shelves, {} items, {} tabs, continuation={}",
                p.shelves.len(),
                p.item_count(),
                p.tabs.len(),
                p.continuation.is_some()
            );
            for s in p.shelves.iter().take(4) {
                eprintln!("   [{}] {} items; first: {:?} {:?} {:?}", s.title, s.items.len(), s.items[0].kind, s.items[0].title, s.items[0].badge);
            }
            assert!(p.item_count() > 0, "{name} produced no items");
            for s in &p.shelves {
                for it in &s.items {
                    assert!(!it.id.is_empty());
                    assert!(!it.title.is_empty() || it.kind == ItemKind::Unknown, "{name}: untitled {:?}", it.id);
                }
            }
        }
    }
}

#[cfg(test)]
mod members_only_tests {
    use super::members_only;
    use serde_json::json;

    #[test]
    fn tile_metadata_badge_marks_members_only() {
        let tile = json!({"metadata": {"tileMetadataRenderer": {"lines": [{"lineRenderer": {"items": [
            {"lineItemRenderer": {"badge": {"metadataBadgeRenderer": {"label": "Members only", "style": "BADGE_STYLE_TYPE_MEMBERS_ONLY"}}}}
        ]}}]}}});
        assert!(members_only(&tile));
    }

    #[test]
    fn mix_icon_marks_a_tile_as_mix() {
        let tile = |icon: &str| json!({"contentType": "TILE_CONTENT_TYPE_PLAYLIST", "contentId": "RDabc",
            "header": {"tileHeaderRenderer": {"thumbnailOverlays": [{"thumbnailOverlayTimeStatusRenderer":
                {"text": {"simpleText": "Mix"}, "icon": {"iconType": icon}}}]}},
            "metadata": {"tileMetadataRenderer": {"title": {"simpleText": "My Mix"}}}});
        assert_eq!(super::tile(&tile("MIX")).unwrap().kind, crate::model::ItemKind::Mix);
        assert_eq!(super::tile(&tile("PLAYLISTS")).unwrap().kind, crate::model::ItemKind::Playlist);
    }

    /// A partly watched tile resumes at YouTube's second, not only its whole percentage.
    #[test]
    fn resume_second_of_a_partly_watched_tile() {
        let tile = |cmd: serde_json::Value| json!({"contentType": "TILE_CONTENT_TYPE_VIDEO", "contentId": "vid",
            "header": {"tileHeaderRenderer": {"thumbnailOverlays": [{"thumbnailOverlayResumePlaybackRenderer": {"percentDurationWatched": 41}}]}},
            "metadata": {"tileMetadataRenderer": {"title": {"simpleText": "V"}}}, "onSelectCommand": cmd});
        let it = super::tile(&tile(json!({"watchEndpoint": {"videoId": "vid", "startTimeSeconds": 1234}}))).unwrap();
        assert_eq!((it.progress, it.resume_secs), (Some(41), Some(1234)));
        assert_eq!(super::tile(&tile(json!({"watchEndpoint": {"videoId": "vid"}}))).unwrap().resume_secs, None);
    }

    #[test]
    fn other_badges_and_menus_do_not() {
        let tile = json!({"metadata": {"badge": {"metadataBadgeRenderer": {"style": "BADGE_STYLE_TYPE_PROMOTED"}}},
            "menu": {"text": "BADGE_STYLE_TYPE_MEMBERS_ONLY"}});
        assert!(!members_only(&tile));
    }
}

#[cfg(test)]
mod language_tests {
    use crate::model::ItemKind;
    use serde_json::json;

    /// A search result's badge as the TV client sends it in Hungarian (2026-11): live and mix by
    /// style and icon, whatever the text.
    fn lockup(content_type: &str, id: &str, text: &str, style: &str, icon: &str) -> serde_json::Value {
        json!({"contentId": id, "contentType": content_type,
            "contentImage": {"thumbnailViewModel": {"overlays": [{"thumbnailOverlayBadgeViewModel": {"thumbnailBadges": [{"thumbnailBadgeViewModel":
                {"text": text, "badgeStyle": style, "icon": {"sources": [{"clientResource": {"imageName": icon}}]}}}]}}]}},
            "metadata": {"lockupMetadataViewModel": {"title": {"content": "x"}}}})
    }

    #[test]
    fn live_and_mix_badges_in_any_language() {
        let live = lockup("LOCKUP_CONTENT_TYPE_VIDEO", "v1", "ÉLŐ", "THUMBNAIL_OVERLAY_BADGE_STYLE_LIVE", "LIVE");
        assert_eq!(super::lockup(&live).unwrap().kind, ItemKind::Live);
        let mix = lockup("LOCKUP_CONTENT_TYPE_PLAYLIST", "RDx", "Egyveleg", "THUMBNAIL_OVERLAY_BADGE_STYLE_DEFAULT", "MIX");
        assert_eq!(super::lockup(&mix).unwrap().kind, ItemKind::Mix);
        let list = lockup("LOCKUP_CONTENT_TYPE_PLAYLIST", "PLx", "63 videó", "THUMBNAIL_OVERLAY_BADGE_STYLE_DEFAULT", "PLAYLISTS");
        assert_eq!(super::lockup(&list).unwrap().kind, ItemKind::Playlist);
    }
}

#[cfg(test)]
mod channel_name_tests {
    use serde_json::json;

    /// A search result's one metadata row, as the TV client sends it (2026-12): the channel is
    /// its first part, not the whole row with views and age (#46).
    #[test]
    fn channel_is_the_first_part_of_a_one_row_result() {
        let l = json!({"contentId": "v1", "contentType": "LOCKUP_CONTENT_TYPE_VIDEO",
            "metadata": {"lockupMetadataViewModel": {"title": {"content": "x"}, "metadata": {"contentMetadataViewModel": {"metadataRows": [
                {"metadataParts": [{"text": {"content": "4-8Productions"}}, {"text": {"content": "3.9K"}}, {"text": {"content": "1d ago"}}]}
            ]}}}}});
        let it = super::lockup(&l).unwrap();
        assert_eq!(it.channel.as_deref(), Some("4-8Productions"));
        assert_eq!(it.lines, ["4-8Productions • 3.9K • 1d ago"]);
        // Its long-press menu names the channel's page ("Go to channel").
        let mut l = l;
        l["rendererContext"] = json!({"commandContext": {"onLongPress": {"innertubeCommand": {"showMenuCommand": {"menu": {"menuRenderer": {"items": [
            {"menuNavigationItemRenderer": {"text": {"runs": [{"text": "Go to channel"}]}, "navigationEndpoint": {"browseEndpoint": {"browseId": "UCC7T-wcuwsd-JMENbGikplw"}}}}
        ]}}}}}}});
        let menu = super::lockup(&l).unwrap().menu;
        assert!(menu.iter().any(|m| m.kind == crate::actions::MenuKind::GoToChannel
            && m.command == crate::actions::MenuCommand::Browse { browse_id: "UCC7T-wcuwsd-JMENbGikplw".into(), params: None }));
        let t = json!({"contentId": "v2", "contentType": "TILE_CONTENT_TYPE_VIDEO",
            "metadata": {"tileMetadataRenderer": {"title": {"simpleText": "x"}, "lines": [{"lineRenderer": {"items": [
                {"lineItemRenderer": {"text": {"simpleText": "A channel"}}}, {"lineItemRenderer": {"text": {"simpleText": "•"}}},
                {"lineItemRenderer": {"text": {"simpleText": "12K views"}}}
            ]}}]}}});
        assert_eq!(super::tile(&t).unwrap().channel.as_deref(), Some("A channel"));
    }
}
