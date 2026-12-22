//! Daily mixes (`src/lib/mixes.ts`): a few playlists made on this computer from
//! the listen log, early skips and likes. Nothing is sent anywhere. The same
//! day always gives the same mixes; tomorrow's differ.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Datelike, Local, TimeZone, Timelike};
use serde::{Deserialize, Serialize};
use tarn_lib::models::Track;

use crate::pages::stats::Listen;

/// Playlist id of a mix inside the app ("mix:morning").
pub const PREFIX: &str = "mix:";
/// How far back the log is read.
pub const DAYS: i64 = 365;
const DAY: i64 = 86400;
const SIZE: usize = 30;
/// Fewer songs than this isn't a mix.
const MIN: usize = 10;
const PER_ARTIST: usize = 3;

pub fn is_mix(id: &str) -> bool {
    id.starts_with(PREFIX)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mix {
    /// "daily" | "morning" | "night" | "rediscover"
    pub id: String,
    pub tracks: Vec<Track>,
}

impl Mix {
    pub fn pid(&self) -> String {
        format!("{PREFIX}{}", self.id)
    }
    /// (name, hint, tint), English keys.
    pub fn about(&self) -> (&'static str, &'static str, u32) {
        match self.id.as_str() {
            "morning" => ("Morning", "What you usually play in the morning", 0xe8b04a),
            "night" => ("Late night", "What you usually play late at night", 0x5b6ee1),
            "rediscover" => ("Rediscover", "Favourites you haven't heard in a while", 0x3f9d8a),
            _ => ("Daily mix", "What you love lately, a new pick every day", 0xd3913d),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct Skip {
    pub at: i64,
    pub id: String,
}

pub struct Input<'a> {
    pub listens: &'a [Listen],
    pub skips: &'a [Skip],
    pub liked: &'a [Track],
    pub disliked: &'a [String],
}

pub fn in_morning(h: u32) -> bool {
    (5..12).contains(&h)
}

pub fn in_night(h: u32) -> bool {
    !(4..21).contains(&h)
}

/// FNV-1a into mulberry32.
fn rng(seed: &str) -> impl FnMut() -> f64 {
    let mut a = seed.bytes().fold(2166136261u32, |a, b| (a ^ b as u32).wrapping_mul(16777619));
    move || {
        a = a.wrapping_add(0x6d2b79f5);
        let mut t = (a ^ (a >> 15)).wrapping_mul(1 | a);
        t = t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t)) ^ t;
        (t ^ (t >> 14)) as f64 / 4294967296.
    }
}

pub fn artist_of(t: &Track) -> String {
    let first = |v: &[String]| v.first().filter(|s| !s.is_empty()).cloned();
    first(&t.artist_ids).or_else(|| first(&t.artists)).unwrap_or_else(|| t.id.clone()).to_lowercase()
}

/// The same song from two uploads: no "(Official Video)", no punctuation.
pub fn song_of(t: &Track) -> String {
    let mut depth = 0;
    let mut title = String::new();
    for c in t.title.to_lowercase().chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = (depth - 1).max(0),
            c if depth == 0 && c.is_alphanumeric() => title.push(c),
            _ => {}
        }
    }
    format!("{}|{title}", t.artists.first().map(|a| a.to_lowercase()).unwrap_or_default())
}

type Songs<'a> = HashMap<&'a str, Song<'a>>;

struct Song<'a> {
    track: &'a Track,
    /// Plays that count: recent ones more, half-heard ones less.
    score: f64,
    plays: u32,
    last: i64,
}

/// A weighted draw of up to SIZE songs, at most PER_ARTIST each, ordered so an
/// artist doesn't come twice in a row when that can be avoided.
fn draw(mut pool: Vec<(&Track, f64)>, mut rand: impl FnMut() -> f64) -> Vec<Track> {
    // The draw must not depend on how a map happened to be ordered.
    pool.sort_by(|a, b| a.0.id.cmp(&b.0.id));
    let mut keyed: Vec<(&Track, f64)> =
        pool.into_iter().filter(|(_, s)| *s > 0.).map(|(t, s)| (t, rand().max(1e-9).powf(1. / s))).collect();
    keyed.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut per_artist: HashMap<String, usize> = HashMap::new();
    let mut songs = HashSet::new();
    let mut picked: Vec<&Track> = vec![];
    for (t, _) in keyed {
        if picked.len() >= SIZE {
            break;
        }
        let n = per_artist.entry(artist_of(t)).or_default();
        if *n >= PER_ARTIST || !songs.insert(song_of(t)) {
            continue;
        }
        *n += 1;
        picked.push(t);
    }
    let mut out: Vec<Track> = vec![];
    while !picked.is_empty() {
        let prev = out.last().map(artist_of);
        let i = picked.iter().position(|t| Some(artist_of(t)) != prev).unwrap_or(0);
        out.push(picked.remove(i).clone());
    }
    out
}

/// Today's mixes, the one for this time of day first.
pub fn daily(input: &Input, now: DateTime<Local>) -> Vec<Mix> {
    let t0 = now.timestamp();
    let day = format!("{}-{}-{}", now.year(), now.month(), now.day());
    let banned: HashSet<&str> = input.disliked.iter().map(String::as_str).collect();
    // Skips fade: one from two months ago weighs half of today's.
    let mut skipped: HashMap<&str, f64> = HashMap::new();
    for s in input.skips {
        *skipped.entry(&s.id).or_default() += 0.5f64.powf((t0 - s.at) as f64 / (60 * DAY) as f64);
    }
    // Local files may be moved or deleted by now, and can't be saved to YouTube.
    let usable = |t: &Track| {
        !t.id.is_empty() && !t.title.is_empty() && !t.is_episode && !banned.contains(t.id.as_str()) && !tarn_lib::local_files::is_local(&t.id)
    };
    // 1 = never skipped, down to 0 for songs you keep skipping.
    let keep = |id: &str, plays: u32| {
        let n = skipped.get(id).copied().unwrap_or(0.);
        if n >= 2. && n > plays as f64 {
            0.
        } else {
            1. / (1. + n)
        }
    };
    let collect = |when: &dyn Fn(u32) -> bool, half_life: f64| {
        let mut m = Songs::new();
        for l in input.listens {
            let t = &l.track;
            let hour = Local.timestamp_opt(l.at, 0).earliest().map(|d| d.hour());
            if !usable(t) || !hour.is_some_and(when) {
                continue;
            }
            let part = t.duration.filter(|d| *d > 0).map(|d| (l.secs / d as f64).min(1.)).unwrap_or(1.);
            let w = (0.3 + 0.7 * part) * 0.5f64.powf((t0 - l.at).max(0) as f64 / (half_life * DAY as f64));
            let s = m.entry(&t.id).or_insert(Song { track: t, score: 0., plays: 0, last: l.at });
            s.score += w;
            s.plays += 1;
            s.last = s.last.max(l.at);
            s.track = t;
        }
        for s in m.values_mut() {
            s.score *= keep(&s.track.id, s.plays);
        }
        m
    };
    let by_artist = |m: &Songs| {
        let mut a: HashMap<String, f64> = HashMap::new();
        for s in m.values() {
            *a.entry(artist_of(s.track)).or_default() += s.score;
        }
        a
    };

    // Likes by the artists in `m`, for variety beyond what was played then.
    fn typed<'a, F: Fn(&Songs<'a>, f64) -> Vec<(&'a Track, f64)>>(f: F) -> F {
        f
    }
    let with_likes = typed(|m, weight| {
        let here = by_artist(m);
        let mut pool: Vec<(&Track, f64)> = m.values().map(|s| (s.track, s.score)).collect();
        for t in input.liked {
            if !usable(t) || m.contains_key(t.id.as_str()) {
                continue;
            }
            if let Some(a) = here.get(&artist_of(t)).filter(|a| **a > 0.) {
                pool.push((t, weight * a.min(1.) * keep(&t.id, 0)));
            }
        }
        pool
    });

    let mut mixes: Vec<Mix> = vec![];
    let mut add = |id: &str, pool: Vec<(&Track, f64)>| {
        let tracks = draw(pool, rng(&format!("{id}|{day}")));
        if tracks.len() >= MIN {
            mixes.push(Mix { id: id.into(), tracks });
        }
    };

    let all = collect(&|_| true, 30.);
    add("daily", with_likes(&all, 0.5));
    // A handful of plays at that hour says nothing about it yet.
    let morning = collect(&in_morning, 45.);
    if morning.len() >= 6 {
        add("morning", with_likes(&morning, 0.25));
    }
    let night = collect(&in_night, 45.);
    if night.len() >= 6 {
        add("night", with_likes(&night, 0.25));
    }

    // Songs you had on repeat (or liked) and haven't heard for a month or more.
    let ever = collect(&|_| true, 100000.);
    let artists = by_artist(&all);
    let mut back: Vec<(&Track, f64)> =
        ever.values().filter(|s| s.plays >= 2 && t0 - s.last > 30 * DAY).map(|s| (s.track, s.score.min(6.))).collect();
    // Never-played likes only mean "forgotten" once the log covers a month.
    if input.listens.first().is_some_and(|l| t0 - l.at > 30 * DAY) {
        for t in input.liked {
            if usable(t) && !ever.contains_key(t.id.as_str()) {
                let known = if artists.contains_key(&artist_of(t)) { 1.5 } else { 1. };
                back.push((t, 0.6 * keep(&t.id, 0) * known));
            }
        }
    }
    add("rediscover", back);
    order(&mut mixes, now.hour());
    mixes
}

/// The mix for this time of day goes first; the rest keep their order.
pub fn order(mixes: &mut [Mix], hour: u32) {
    let rank = |m: &Mix| match m.id.as_str() {
        "morning" if in_morning(hour) => 0,
        "night" if in_night(hour) => 0,
        "daily" => 1,
        "morning" => 2,
        "night" => 3,
        _ => 4,
    };
    mixes.sort_by_key(rank);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: String, artist: String) -> Track {
        Track { title: format!("Song {id}"), id, artists: vec![artist], duration: Some(200), ..Default::default() }
    }

    #[test]
    fn right_songs_at_the_right_hour() {
        let now = Local.with_ymd_and_hms(2026, 12, 22, 9, 0, 0).unwrap();
        let at = |d: i64, h: u32| (now - chrono::Duration::days(d)).with_hour(h).unwrap().timestamp();
        let mut listens = vec![];
        for d in (0..=100i64).rev() {
            for k in 0..4 {
                let i = (d * 4 + k) % 24;
                listens.push(Listen { at: at(d, 8), secs: 190., track: track(format!("m{i}"), format!("A{}", i % 9)) });
                let i = (d * 3 + k) % 20;
                listens.push(Listen { at: at(d, 23) - DAY, secs: 190., track: track(format!("n{i}"), format!("B{}", i % 8)) });
            }
            if d > 40 {
                listens.push(Listen { at: at(d, 15), secs: 190., track: track(format!("o{}", d % 20), format!("C{}", d % 7)) });
            }
        }
        listens.sort_by_key(|l| l.at);
        let liked: Vec<Track> = (0..30).map(|i| track(format!("l{i}"), format!("A{}", i % 9))).collect();
        let disliked = vec!["m2".to_string()];
        // Skipped far more often than it was played: gone.
        let skips: Vec<Skip> = (0..400).map(|_| Skip { at: at(0, 8), id: "m3".into() }).collect();
        let input = Input { listens: &listens, skips: &skips, liked: &liked, disliked: &disliked };
        let mixes = daily(&input, now);
        let ids: Vec<&str> = mixes.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["morning", "daily", "night", "rediscover"]);
        for m in &mixes {
            let set: HashSet<&str> = m.tracks.iter().map(|t| t.id.as_str()).collect();
            assert_eq!(set.len(), m.tracks.len());
            assert!(!set.contains("m2") && !set.contains("m3"));
            let mut n: HashMap<&str, usize> = HashMap::new();
            m.tracks.iter().for_each(|t| *n.entry(&t.artists[0]).or_default() += 1);
            assert!(n.values().all(|c| *c <= PER_ARTIST));
        }
        let only = |i: usize, a: &str| mixes[i].tracks.iter().all(|t| t.id.starts_with(|c| a.contains(c)));
        assert!(only(0, "ml") && only(2, "nl") && only(3, "ol"));
        assert_eq!(daily(&input, now), mixes);
        assert_ne!(daily(&input, now + chrono::Duration::days(1))[0], mixes[0]);
        assert!(daily(&Input { listens: &[], ..input }, now).is_empty());
    }
}
