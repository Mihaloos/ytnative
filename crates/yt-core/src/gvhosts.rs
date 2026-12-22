//! The other host a googlevideo media URL can be asked on, and the media networks that failed
//! lately (SmartTube's `GoogleVideoHosts`, 2026-12-20).
//!
//! A media URL names its server's network (`rr1---sn-4gxb5u-qo3l.googlevideo.com`) and, in
//! `mn=` and `fvip=`, a second one: `r{fvip}---{mn[1]}.googlevideo.com` with `fallback_count=1`,
//! the host the YouTube app moves to when the first doesn't answer. A network that failed to
//! answer is skipped for a while: the next requests (the other track's, the next video's, a
//! restart's) would otherwise hang on it again, e.g. on an ISP-hosted cache node that hangs on
//! cache misses.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const SUFFIX: &str = ".googlevideo.com";

/// How long a network that failed to answer stays skipped.
const FAILED_TTL: Duration = Duration::from_secs(30 * 60);

static FAILED: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);

fn host_of(url: &str) -> Option<&str> {
    let rest = url.split_once("://")?.1;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    if authority.contains('@') {
        return None;
    }
    Some(authority.split(':').next().unwrap_or(authority))
}

/// The media network of a host: `sn-4gxb5u-qo3l` of `rr1---sn-4gxb5u-qo3l.googlevideo.com`.
pub fn network(host: &str) -> Option<String> {
    let host = host.to_ascii_lowercase();
    let name = host.strip_suffix(SUFFIX)?;
    let (_, net) = name.split_once("---")?;
    (!net.is_empty()).then(|| net.to_string())
}

fn is_label(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn query_param(url: &str, key: &str) -> Option<String> {
    let q = url.split_once('?')?.1;
    let q = q.split('#').next().unwrap_or(q);
    q.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        (crate::actions::percent_decode(k) == key).then(|| crate::actions::percent_decode(v))
    })
}

/// The URL on the second host the URL names, `None` when it names none or is on it already.
pub fn fallback_url(url: &str) -> Option<String> {
    let host = host_of(url)?;
    if !host.to_ascii_lowercase().ends_with(SUFFIX) {
        return None;
    }
    let fvip = query_param(url, "fvip")?;
    let mn = query_param(url, "mn")?;
    let second = mn.split(',').nth(1)?;
    if !is_label(&fvip) || !is_label(second) {
        return None;
    }
    let to = format!("r{fvip}---{second}{SUFFIX}");
    if to.eq_ignore_ascii_case(host) {
        return None;
    }
    let at = url.find(host)?;
    let moved = format!("{}{to}{}", &url[..at], &url[at + host.len()..]);
    let (base, frag) = moved.split_once('#').map_or((moved.as_str(), ""), |(b, f)| (b, f));
    let sep = if !base.contains('?') { "?" } else if base.ends_with('?') || base.ends_with('&') { "" } else { "&" };
    let frag = if frag.is_empty() { String::new() } else { format!("#{frag}") };
    Some(format!("{base}{sep}fallback_count=1{frag}"))
}

/// Skips the network of the URL's host for a while.
pub fn mark_failed(url: &str) {
    let Some(net) = host_of(url).and_then(network) else { return };
    if let Ok(mut g) = FAILED.lock() {
        g.get_or_insert_with(HashMap::new).insert(net, Instant::now() + FAILED_TTL);
    }
}

/// Whether the network of the URL's host failed lately.
pub fn is_failed(url: &str) -> bool {
    let Some(net) = host_of(url).and_then(network) else { return false };
    let Ok(mut g) = FAILED.lock() else { return false };
    let Some(map) = g.as_mut() else { return false };
    match map.get(&net) {
        Some(t) if *t > Instant::now() => true,
        Some(_) => {
            map.remove(&net);
            false
        }
        None => false,
    }
}

/// The URL to ask: on its second host when its own network failed lately (and the second one
/// didn't), else as it is.
pub fn avoiding_failed(url: &str) -> String {
    if is_failed(url) {
        if let Some(f) = fallback_url(url).filter(|f| !is_failed(f)) {
            return f;
        }
    }
    url.to_string()
}

/// Whether an error is a server that didn't answer: no connection, or not even its headers in
/// time. Not an HTTP refusal, which says nothing against the host, and not a download that was
/// slow halfway (its body).
pub fn is_unanswered(e: &anyhow::Error) -> bool {
    e.chain().any(|c| c.downcast_ref::<reqwest::Error>().is_some_and(|r| r.is_connect() || (r.is_timeout() && !r.is_body() && !r.is_decode())))
}

/// A server that took the connection and then sent nothing until the timeout: asking it again only
/// waits as long once more.
pub fn is_silent(e: &anyhow::Error) -> bool {
    e.chain().any(|c| c.downcast_ref::<reqwest::Error>().is_some_and(|r| r.is_timeout() && !r.is_connect() && !r.is_body() && !r.is_decode()))
}

#[cfg(test)]
pub(crate) fn clear_failed() {
    if let Ok(mut g) = FAILED.lock() {
        *g = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://rr1---sn-4gxb5u-qo3l.googlevideo.com/videoplayback?expire=1762756396&itag=18&mn=sn-4gxb5u-qo3l%2Csn-3c27sn7y&fvip=8&sig=AOq0QJ8";

    #[test]
    fn the_second_host_is_the_one_the_url_names() {
        assert_eq!(fallback_url(URL).unwrap(), URL.replace("rr1---sn-4gxb5u-qo3l", "r8---sn-3c27sn7y") + "&fallback_count=1");
        let u = "https://rr1---sn-a.googlevideo.com:8443/videoplayback?mn=sn-a,sn-b&fvip=3#frag";
        assert_eq!(fallback_url(u).unwrap(), "https://r3---sn-b.googlevideo.com:8443/videoplayback?mn=sn-a,sn-b&fvip=3&fallback_count=1#frag");
        for none in [
            "https://rr1---sn-a.googlevideo.com/videoplayback?mn=sn-a%2Csn-b",
            "https://rr1---sn-a.googlevideo.com/videoplayback?mn=sn-a&fvip=3",
            "https://rr1---sn-a.googlevideo.com/videoplayback?mn=sn-a%2C&fvip=3",
            "https://rr1---sn-a.googlevideo.com/videoplayback?fvip=3",
            "https://rr1---sn-a.googlevideo.com/videoplayback?mn=sn-a%2Csn-b&fvip=",
            "https://example.com/videoplayback?mn=sn-a%2Csn-b&fvip=3",
            "https://rr1---sn-a.googlevideo.com/videoplayback?mn=sn-a%2Csn-b.evil.com%2F&fvip=3",
            "https://rr1---sn-a.googlevideo.com/videoplayback?mn=sn-a%2Csn-b&fvip=3.x",
            "https://R3---sn-b.googlevideo.com/videoplayback?mn=sn-a%2Csn-b&fvip=3",
        ] {
            assert_eq!(fallback_url(none), None, "{none}");
        }
    }

    #[test]
    fn a_failed_network_is_skipped() {
        clear_failed();
        assert_eq!(network("rr1---sn-4gxb5u-qo3l.googlevideo.com").as_deref(), Some("sn-4gxb5u-qo3l"));
        assert_eq!(network("www.youtube.com"), None);
        assert_eq!(avoiding_failed(URL), URL);
        mark_failed(URL);
        assert!(is_failed(URL));
        assert!(!is_failed("https://r8---sn-3c27sn7y.googlevideo.com/videoplayback?itag=18"));
        assert_eq!(avoiding_failed(URL), fallback_url(URL).unwrap());
        // Both failed: the URL as it is.
        mark_failed(&fallback_url(URL).unwrap());
        assert_eq!(avoiding_failed(URL), URL);
        clear_failed();
    }
}
