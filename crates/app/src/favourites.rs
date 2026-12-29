//! A child's favourites: searches kept at the top of the child's Home, each as a round picture,
//! for a child who cannot read. Added on a search's results; the pictures are drawn ones
//! (`child::favourite`) or, where none fits, the thumbnail of the search's first video.

use crate::child::Child;
use plx_ui::{Painter, Rect};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// The drawn pictures, in their order in `assets/children.png`, with the words of a search each
/// one is for.
static DRAWN: [(&str, &[&str]); 6] = [
    ("minecraft", &["minecraft"]),
    ("bear", &["lumíc", "méďa", "grizzy", "lemming"]),
    ("hedgehog", &["bodl", "tajtaj"]),
    ("fairy", &["štístko", "poupěnk"]),
    ("marbles", &["kuličk", "marble"]),
    ("dragon", &["drak"]),
];

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Favourite {
    pub name: String,
    pub query: String,
    /// The name of a drawn picture, or the id of the video whose thumbnail it is.
    pub picture: String,
}

impl Favourite {
    /// The search `query`, whose first video is `video`.
    pub fn new(query: &str, video: &str) -> Self {
        let q = query.trim();
        let mut name = q.chars();
        let name = name.next().map_or(String::new(), |c| c.to_uppercase().chain(name).collect());
        let words = q.to_lowercase();
        let drawn = DRAWN.iter().find(|(_, of)| of.iter().any(|w| words.contains(w)));
        Favourite { name, query: q.to_string(), picture: drawn.map_or(video, |d| d.0).to_string() }
    }

    /// Another picture: the drawn ones in turn, then the thumbnail of `video`.
    pub fn next_picture(&mut self, video: &str) {
        let next = DRAWN.iter().position(|d| d.0 == self.picture).map_or(0, |i| i + 1);
        self.picture = match DRAWN.get(next) {
            Some(d) => d.0,
            None if video.is_empty() => DRAWN[0].0,
            None => video,
        }
        .to_string();
    }

    /// The round picture filling `r`.
    pub fn draw(&self, p: Painter, r: Rect) {
        if let Some(n) = DRAWN.iter().position(|d| d.0 == self.picture) {
            crate::child::favourite(p, n, r);
            return;
        }
        let url = format!("https://i.ytimg.com/vi/{}/mqdefault.jpg", self.picture);
        let (tex, w, h) = plx_ui::tex::resolve_wh_on(0, &url, 0, 0, false);
        if tex != 0 && w > 0.0 {
            // The middle of the wide picture.
            let part = (h / w).min(1.0);
            p.tex_uv(tex, [(1.0 - part) / 2.0, 0.0, part, 1.0], r, r.w / 2.0, crate::ui::dimmed(crate::ui::WHITE));
        } else {
            crate::ui::fill(p, r, r.w / 2.0, [1.0, 1.0, 1.0, 0.25]);
        }
    }
}

/// What a child starts with.
fn first(c: Child) -> Vec<Favourite> {
    let of = |list: &[(&str, &str)]| -> Vec<Favourite> { list.iter().map(|(name, query)| Favourite { name: name.to_string(), ..Favourite::new(query, "") }).collect() };
    match c {
        Child::Older => of(&[("Minecraft", "Minecraft česky"), ("Méďa a lumíci", "Méďa a lumíci"), ("Bodla a Tajtaj", "Dobrodružství Bodly a Tajtaje")]),
        Child::Little => of(&[("Štístko a Poupěnka", "Štístko a Poupěnka"), ("Kuličková dráha", "Kuličková dráha")]),
    }
}

fn file(c: Child) -> PathBuf {
    yt_core::paths::data_file(match c {
        Child::Older => "favourites.json",
        Child::Little => "favourites_little.json",
    })
}

pub fn load(c: Child) -> Vec<Favourite> {
    let path = file(c);
    if path.exists() { yt_core::fsutil::load_json_or_default(&path) } else { first(c) }
}

pub fn save(c: Child, list: &[Favourite]) {
    if let Err(e) = yt_core::fsutil::save_json(&file(c), &list) {
        crate::log(&format!("favourites: not saved: {e}"));
    }
}

/// Where the search `query` is in `list`.
pub fn position(list: &[Favourite], query: &str) -> Option<usize> {
    let q = query.trim().to_lowercase();
    list.iter().position(|f| f.query.to_lowercase() == q)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_search_gets_the_drawing_made_for_it() {
        let picture = |q| Favourite::new(q, "abc").picture;
        assert_eq!((picture("Lumíci"), picture("jak vycvičit draka")), ("bear".into(), "dragon".into()));
        assert_eq!(picture("křeček"), "abc", "none: the first video's thumbnail");
        assert_eq!(Favourite::new(" křeček ", "abc").name, "Křeček");
    }

    #[test]
    fn every_first_favourite_is_drawn_and_found() {
        for c in [Child::Older, Child::Little] {
            let list = first(c);
            for (i, f) in list.iter().enumerate() {
                assert!(DRAWN.iter().any(|d| d.0 == f.picture), "{f:?}");
                assert_eq!(position(&list, &f.query.to_uppercase()), Some(i));
            }
        }
    }

    #[test]
    fn another_picture_comes_round() {
        let mut f = Favourite::new("Minecraft", "abc");
        for _ in 0..DRAWN.len() {
            f.next_picture("abc");
        }
        assert_eq!(f.picture, "abc");
        f.next_picture("abc");
        assert_eq!(f.picture, "minecraft");
    }
}
