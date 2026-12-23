//! AiSList (<https://github.com/Override92/AiSList>, CC BY-NC 4.0): the community's list of YouTube
//! channels that mainly publish AI-generated content. The app downloads the list; it is not part
//! of the app.
//!
//! The list comes by channel id and by @handle. Both are kept, as sorted 64-bit hashes (about
//! 1.5 MB for 180,000 entries): most cards carry their channel's id, and Home's, which carry none,
//! are looked up with oEmbed, which names the channel by its handle.

use anyhow::{bail, Result};
use reqwest::blocking::Client;
use std::time::Duration;

const IDS_URL: &str = "https://raw.githubusercontent.com/Override92/AiSList/main/AiSList/aislist_blocklist_channelids.txt";
const HANDLES_URL: &str = "https://raw.githubusercontent.com/Override92/AiSList/main/AiSList/aislist_blocklist.txt";
/// The packed file's first bytes; another layout or hash gets another name.
const MAGIC: &[u8; 8] = b"YTNAIS01";
/// Fewer channels than this is not the list (an error page, a file cut short).
const MIN_CHANNELS: usize = 10_000;
/// The files are a few MB on a TV's Wi-Fi.
const TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AiList {
    /// Hashes of channel ids and of lower-case handles, sorted.
    keys: Vec<u64>,
    /// How many channel ids are in it.
    channels: u32,
}

/// FNV-1a: the same on every build, as the packed file outlives the app's version.
pub fn hash(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3))
}

/// "%C3%89cho" -> "Écho" (handles come both ways, in the list and in links).
fn percent_decoded(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| b.get(i + 1..i + 3)).flatten().and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex {
            Some(v) => {
                out.push(v);
                i += 3;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

fn is_channel_id(s: &str) -> bool {
    s.len() == 24 && s.starts_with("UC") && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// What an entry (a channel id, or a handle with its @) is kept as.
fn key(entry: &str) -> Option<u64> {
    let e = entry.trim();
    if is_channel_id(e) {
        return Some(hash(e));
    }
    let handle = e.strip_prefix('@').filter(|h| !h.is_empty())?;
    Some(hash(&format!("@{}", percent_decoded(handle).to_lowercase())))
}

/// What the list keeps a channel as (named like in [`AiList::contains`]).
pub fn channel_key(channel: &str) -> Option<u64> {
    key(channel.trim().trim_end_matches('/').rsplit('/').next().unwrap_or_default())
}

/// AiSList's form for a new channel on GitHub, with `channel` (an @handle's or a channel id's
/// address) and the video that shows it filled in. Their robot reads the @handle and the video's
/// address out of it (`submit-channel.yml`); why, and how sure, is the reporter's to say. The
/// template puts the form's label on, which a link cannot do for a stranger. Kept short: a phone
/// reads it off a TV as a QR code.
pub fn report_url(channel: &str, video_id: &str) -> String {
    let last = percent_decoded(channel.trim().trim_end_matches('/').rsplit('/').next().unwrap_or_default());
    let page = if is_channel_id(&last) { format!("https://youtube.com/channel/{last}") } else { format!("https://youtube.com/{last}") };
    let title = format!("Add {last} to Blocklist");
    let body = format!("Channel: {page}\nEvidence: https://youtu.be/{video_id}\nConfidence (high/medium): \nReason: ");
    let enc = crate::lounge::enc;
    format!("https://github.com/Override92/AiSList/issues/new?template=report-ai-channel.md&title={}&body={}", enc(&title), enc(&body))
}

impl AiList {
    /// From the texts of the lists: an entry a line, "!" starting a comment.
    pub fn parse(texts: &[&str]) -> AiList {
        let entries = || texts.iter().flat_map(|t| t.lines()).map(str::trim).filter(|l| !l.starts_with('!'));
        let mut keys: Vec<u64> = entries().filter_map(key).collect();
        keys.sort_unstable();
        keys.dedup();
        AiList { keys, channels: entries().filter(|l| is_channel_id(l)).count() as u32 }
    }

    /// How many channels the list has.
    pub fn channels(&self) -> usize {
        self.channels as usize
    }

    /// `channel`: a channel id ("UC..."), an @handle, or a channel's address
    /// ("https://www.youtube.com/@handle", ".../channel/UC...").
    pub fn contains(&self, channel: &str) -> bool {
        channel_key(channel).is_some_and(|k| self.has(k))
    }

    /// The same by [`channel_key`].
    pub fn has(&self, key: u64) -> bool {
        self.keys.binary_search(&key).is_ok()
    }

    pub fn pack(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(12 + self.keys.len() * 8);
        out.extend(MAGIC);
        out.extend(self.channels.to_le_bytes());
        self.keys.iter().for_each(|k| out.extend(k.to_le_bytes()));
        out
    }

    /// `None` for a file of another layout, or one cut short.
    pub fn unpack(b: &[u8]) -> Option<AiList> {
        let rest = b.strip_prefix(MAGIC)?;
        let (count, keys) = rest.split_first_chunk::<4>()?;
        let (keys, cut) = keys.as_chunks::<8>();
        let keys: Vec<u64> = keys.iter().map(|k| u64::from_le_bytes(*k)).collect();
        let channels = u32::from_le_bytes(*count);
        (cut.is_empty() && keys.len() >= channels as usize && keys.is_sorted()).then_some(AiList { keys, channels })
    }
}

/// Downloads the list. An answer with far fewer channels than `had` is refused: the last good
/// list is better than a broken one.
pub fn fetch(http: &Client, had: usize) -> Result<AiList> {
    let get = |url: &str| -> Result<String> { Ok(http.get(url).header("User-Agent", super::USER_AGENT).timeout(TIMEOUT).send()?.error_for_status()?.text()?) };
    let list = AiList::parse(&[&get(IDS_URL)?, &get(HANDLES_URL)?]);
    if list.channels() < MIN_CHANNELS.max(had / 2) {
        bail!("only {} channels in the answer", list.channels());
    }
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDS: &str = "! Title: x\r\n!\r\nUCLA_DiR1FfKNvjuUpBHmylQ\r\nUC4QobU6STFB0P71PMvOGN5A\r\n\r\n";
    const HANDLES: &str = "! - @channelhandle (YouTube handle format)\n@SuperCatLeague\n@%C3%89cho-1\n@Ünnep\n";

    #[test]
    fn a_report_names_the_channel_and_the_video() {
        let decoded = |u: &str| percent_decoded(u.split_once("&title=").unwrap().1);
        let u = report_url("https://www.youtube.com/@%C3%89cho_1", "dQw4w9WgXcQ");
        assert!(u.starts_with("https://github.com/Override92/AiSList/issues/new?template=report-ai-channel.md&title=Add%20%40%C3%89cho_1%20to%20Blocklist&body=Channel"), "{u}");
        let text = decoded(&u);
        assert!(text.contains("Channel: https://youtube.com/@Écho_1\n"), "{text}");
        assert!(text.contains("Evidence: https://youtu.be/dQw4w9WgXcQ\n"), "{text}");
        let text = decoded(&report_url("UCabcdefghijklmnopqrstuv", "dQw4w9WgXcQ"));
        assert!(text.contains("Channel: https://youtube.com/channel/UCabcdefghijklmnopqrstuv\n"), "{text}");
    }

    #[test]
    fn channels_are_found_by_id_handle_and_address() {
        let l = AiList::parse(&[IDS, HANDLES]);
        assert_eq!(l.channels(), 2);
        for c in [
            "UCLA_DiR1FfKNvjuUpBHmylQ",
            "@supercatleague",
            "https://www.youtube.com/@SuperCatLeague",
            "https://www.youtube.com/channel/UC4QobU6STFB0P71PMvOGN5A",
            "@Écho-1",
            "http://www.youtube.com/@%C3%A9cho-1",
            "https://www.youtube.com/@%C3%BCnnep/",
        ] {
            assert!(l.contains(c), "{c}");
        }
        // Ids are case-sensitive; a name is not a handle; comments are no entries.
        for c in ["ucla_dir1ffknvjuupbhmylq", "UCLA_DiR1FfKNvjuUpBHmylq", "SuperCatLeague", "@channelhandle", "", "@", "https://www.youtube.com/"] {
            assert!(!l.contains(c), "{c}");
        }
    }

    #[test]
    fn a_packed_list_reads_back_and_a_broken_one_does_not() {
        let l = AiList::parse(&[IDS, HANDLES]);
        let b = l.pack();
        assert_eq!(AiList::unpack(&b), Some(l));
        assert_eq!(AiList::unpack(&b[..b.len() - 3]), None);
        assert_eq!(AiList::unpack(&b[..20]), None, "fewer entries than channels");
        assert_eq!(AiList::unpack(b"<html>"), None);
        assert_eq!(AiList::unpack(b""), None);
    }

    #[test]
    #[ignore = "hits raw.githubusercontent.com"]
    fn live_fetch() {
        let t = std::time::Instant::now();
        let l = fetch(&Client::new(), 0).unwrap();
        println!("{} channels, {} keys, {} bytes, {:?}", l.channels(), l.keys.len(), l.pack().len(), t.elapsed());
        assert!(l.contains("@supercatleague"));
        assert!(!l.contains("@TED"));
    }
}
