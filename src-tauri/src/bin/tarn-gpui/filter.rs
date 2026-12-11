//! filter.ts: diacritic-insensitive AND-token filtering.

use tarn_lib::models::Track;
use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

pub fn norm(s: &str) -> String {
    let folded: String = s.nfd().filter(|c| !is_combining_mark(*c)).flat_map(|c| c.to_lowercase()).collect();
    let mut out = String::with_capacity(folded.len());
    let mut space = false;
    for c in folded.chars() {
        if c.is_alphanumeric() {
            if space && !out.is_empty() {
                out.push(' ');
            }
            space = false;
            out.push(c);
        } else {
            space = true;
        }
    }
    out
}

pub fn tokens(q: &str) -> Vec<String> {
    let n = norm(q);
    if n.is_empty() {
        vec![]
    } else {
        n.split(' ').map(String::from).collect()
    }
}

pub fn matches(hay: &str, toks: &[String]) -> bool {
    if toks.is_empty() {
        return true;
    }
    let h = norm(hay);
    toks.iter().all(|t| h.contains(t.as_str()))
}

pub fn track_hay(t: &Track) -> String {
    format!("{} {} {}", t.title, t.artists.join(" "), t.album.as_deref().unwrap_or(""))
}

pub fn filter_tracks(tracks: &[Track], q: &str) -> Vec<Track> {
    let toks = tokens(q);
    if toks.is_empty() {
        return tracks.to_vec();
    }
    tracks.iter().filter(|t| matches(&track_hay(t), &toks)).cloned().collect()
}

pub fn filter_named<T: Clone>(items: &[T], q: &str, name: impl Fn(&T) -> String) -> Vec<T> {
    let toks = tokens(q);
    if toks.is_empty() {
        return items.to_vec();
    }
    items.iter().filter(|x| matches(&name(x), &toks)).cloned().collect()
}
