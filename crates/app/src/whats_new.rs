//! "What's new" after an update: at the first start of a new version, the release notes of every
//! version since the one last seen, on a list screen (never over a video), unless switched off
//! (Settings → Account & about → Show what's new after an update).
//!
//! The notes come from the GitHub releases (they cover versions that were skipped); without
//! network, from the notes built into this version (`docs/release-notes.md` at its release
//! commit). A first install shows nothing: there is nothing it changed for the viewer.

use std::sync::Mutex;

/// The notes of this build: the file at the commit it was built from (for a release, that
/// release's notes; the release workflow empties the file only after tagging).
const BUILT_IN: &str = include_str!("../../../docs/release-notes.md");
const RELEASES: &str = "https://api.github.com/repos/danzig666/ytnative/releases?per_page=40";
/// How long the window waits for the releases from GitHub before showing the built-in notes
/// (it takes the downloaded ones over if they come while it is open).
const WAIT_MS: u32 = 5000;

/// One version's notes: (version, markdown).
pub type Notes = Vec<(String, String)>;

struct Pending {
    /// The version seen before this one ("" when not known: from a build without this window).
    from: String,
    /// App time (ms) the wait for GitHub started; set at the first `due` check.
    since: Option<u32>,
}

static PENDING: Mutex<Option<Pending>> = Mutex::new(None);
/// The releases downloaded from GitHub (`None` while not there, or if they could not be had).
static FETCHED: Mutex<Option<Notes>> = Mutex::new(None);
static FETCH_DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Bumped when the notes shown change (the window lays its text out again).
static GENERATION: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// At the start, with the settings just loaded (`existed`: a settings file was there, so this is
/// not a first install). Returns whether the settings changed (the caller saves them).
pub fn on_start(settings: &mut crate::settings::Settings, existed: bool) -> bool {
    let current = crate::update::current_version();
    if settings.last_seen_version == current {
        return false;
    }
    let from = std::mem::replace(&mut settings.last_seen_version, current.to_string());
    // An older version than this one (not a downgrade), or one from before this window.
    let upgraded = if from.is_empty() { existed } else { crate::update::newer(current, &from) };
    if upgraded && settings.show_whats_new {
        crate::log(&format!("whats new: {from:?} -> {current}"));
        *PENDING.lock().unwrap() = Some(Pending { from: from.clone(), since: None });
        fetch(from);
    }
    true
}

/// The window is due now (`now`: app time, ms): the notes from GitHub came (or could not be had),
/// or the wait is over. Taken once.
pub fn take_due(now: u32) -> bool {
    let mut p = PENDING.lock().unwrap();
    let Some(pend) = p.as_mut() else { return false };
    let since = *pend.since.get_or_insert(now);
    if FETCH_DONE.load(std::sync::atomic::Ordering::Relaxed) || now.wrapping_sub(since) >= WAIT_MS {
        *p = None;
        return true;
    }
    false
}

/// What the window shows: the downloaded notes since the last version seen, else this build's.
pub fn notes() -> Notes {
    if let Some(n) = FETCHED.lock().unwrap().as_ref().filter(|n| !n.is_empty()) {
        return n.clone();
    }
    vec![(crate::update::current_version().to_string(), BUILT_IN.to_string())]
}

pub fn generation() -> u32 {
    GENERATION.load(std::sync::atomic::Ordering::Relaxed)
}

fn fetch(from: String) {
    let _ = plx_base::task::spawn("whats-new", move || {
        let got = (|| -> anyhow::Result<Notes> {
            let http = yt_core::net::builder().timeout(std::time::Duration::from_secs(10)).build()?;
            // GitHub refuses requests without a User-Agent.
            let body = http.get(RELEASES).header("User-Agent", "ytnative").header("Accept", "application/vnd.github+json").send()?.error_for_status()?.text()?;
            Ok(since(&serde_json::from_str(&body)?, &from, crate::update::current_version()))
        })();
        match got {
            Ok(n) => {
                crate::log(&format!("whats new: {} release(s) from GitHub", n.len()));
                *FETCHED.lock().unwrap() = Some(n);
                GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            Err(e) => crate::log(&format!("whats new: no releases from GitHub ({e:#}); built-in notes")),
        }
        FETCH_DONE.store(true, std::sync::atomic::Ordering::Relaxed);
        plx_machine::present::wake_from_worker();
    });
}

/// The releases after `from` up to and including `current`, newest first ("" `from`: only
/// `current`). Drafts, pre-releases and empty notes are left out.
fn since(releases: &serde_json::Value, from: &str, current: &str) -> Notes {
    let mut out: Notes = releases
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| !r["draft"].as_bool().unwrap_or(false) && !r["prerelease"].as_bool().unwrap_or(false))
        .filter_map(|r| {
            let v = r["tag_name"].as_str()?.trim_start_matches('v').to_string();
            let body = r["body"].as_str().unwrap_or("").replace("\r\n", "\n");
            let wanted = if from.is_empty() { v == current } else { crate::update::newer(&v, from) && !crate::update::newer(&v, current) };
            (wanted && !body.trim().is_empty()).then_some((v, body))
        })
        .collect();
    out.sort_by(|a, b| if crate::update::newer(&a.0, &b.0) { std::cmp::Ordering::Less } else if crate::update::newer(&b.0, &a.0) { std::cmp::Ordering::Greater } else { std::cmp::Ordering::Equal });
    out
}

/// One paragraph of the notes: a bullet, a heading or plain text, as runs of (text, bold).
#[derive(Debug, PartialEq)]
pub struct Para {
    pub bullet: bool,
    pub heading: bool,
    pub runs: Vec<(String, bool)>,
}

/// The notes' Markdown as paragraphs: `- ` / `* ` bullets (a line that follows one without a
/// marker continues it), `#` headings, `**bold**`; links keep their text, `code` loses its ticks.
pub fn parse(md: &str) -> Vec<Para> {
    let mut out: Vec<Para> = Vec::new();
    let mut open = false; // the last paragraph can take a continuation line
    for raw in md.lines() {
        let line = raw.trim();
        if line.is_empty() {
            open = false;
            continue;
        }
        let (bullet, heading, text) = if let Some(t) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            (true, false, t)
        } else if line.starts_with('#') {
            (false, true, line.trim_start_matches('#').trim())
        } else {
            (false, false, line)
        };
        let runs = runs(&plain(text));
        if !bullet && !heading && open {
            let last = out.last_mut().unwrap();
            last.runs.push((" ".into(), false));
            last.runs.extend(runs);
            continue;
        }
        out.push(Para { bullet, heading, runs });
        open = !heading;
    }
    out.retain(|p| p.runs.iter().any(|(t, _)| !t.trim().is_empty()));
    out
}

/// `[text](url)` → `text`, `` `code` `` → `code`.
fn plain(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('[') {
        let tail = &rest[i..];
        match (tail.find("]("), tail.find(')')) {
            (Some(close), Some(end)) if close < end => {
                out.push_str(&rest[..i]);
                out.push_str(&tail[1..close]);
                rest = &tail[end + 1..];
            }
            _ => {
                out.push_str(&rest[..=i]);
                rest = &rest[i + 1..];
            }
        }
    }
    out.push_str(rest);
    out.replace('`', "")
}

/// `**` toggles bold; an unclosed `**` is kept as text.
fn runs(s: &str) -> Vec<(String, bool)> {
    let parts: Vec<&str> = s.split("**").collect();
    if parts.len() % 2 == 0 {
        return vec![(s.to_string(), false)];
    }
    parts.iter().enumerate().filter(|(_, t)| !t.is_empty()).map(|(i, t)| (t.to_string(), i % 2 == 1)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown() {
        let p = parse("- **Fixed (playback): it stopped.** Now it plays\n- Fixed: a [link](https://x.y) and `code`\n  carried on\n\n## Head\nplain");
        assert_eq!(p.len(), 4);
        assert!(p[0].bullet);
        assert_eq!(p[0].runs, vec![("Fixed (playback): it stopped.".to_string(), true), (" Now it plays".to_string(), false)]);
        assert_eq!(p[1].runs.iter().map(|r| r.0.as_str()).collect::<String>(), "Fixed: a link and code carried on");
        assert!(p[2].heading && !p[2].bullet);
        assert!(!p[3].bullet && !p[3].heading);
        // An unclosed ** stays as text.
        assert_eq!(runs("a ** b"), vec![("a ** b".to_string(), false)]);
    }

    #[test]
    fn releases_since() {
        let j = serde_json::json!([
            {"tag_name": "v0.2.97", "body": "- c", "draft": false, "prerelease": false},
            {"tag_name": "v0.2.95", "body": "- a\r\n- b", "draft": false, "prerelease": false},
            {"tag_name": "v0.2.96", "body": "- d", "draft": false, "prerelease": false},
            {"tag_name": "v0.2.94", "body": "- old", "draft": false, "prerelease": false},
            {"tag_name": "v0.2.98", "body": "- draft", "draft": true, "prerelease": false},
            {"tag_name": "v0.2.93", "body": "", "draft": false, "prerelease": false},
        ]);
        let n = since(&j, "0.2.94", "0.2.97");
        assert_eq!(n.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["0.2.97", "0.2.96", "0.2.95"]);
        assert_eq!(n[2].1, "- a\n- b");
        // Unknown last version: only this one.
        assert_eq!(since(&j, "", "0.2.95").len(), 1);
    }

    #[test]
    fn first_start_of_a_version() {
        let cur = crate::update::current_version();
        let mut s = crate::settings::Settings::default();
        // A first install: remembered, nothing shown.
        assert!(on_start(&mut s, false));
        assert_eq!(s.last_seen_version, cur);
        assert!(PENDING.lock().unwrap().is_none());
        // The same version again: nothing to do.
        assert!(!on_start(&mut s, true));
        // A downgrade: remembered, nothing shown.
        s.last_seen_version = "99.0.0".into();
        assert!(on_start(&mut s, true));
        assert!(PENDING.lock().unwrap().is_none());
        // Switched off: nothing shown.
        s.last_seen_version = "0.0.1".into();
        s.show_whats_new = false;
        assert!(on_start(&mut s, true));
        assert!(PENDING.lock().unwrap().is_none());
    }
}
