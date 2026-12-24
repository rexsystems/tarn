//! What the artists you follow or play a lot have put out lately: a shelf on
//! Home while there is something, and a notification when it comes. Each
//! artist's page is read about once a day and compared with the last time.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use chrono::Datelike;
use gpui::{prelude::*, AnyElement, Context};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tarn_lib::models::{ArtistCard, Shelf, ShelfItem};

use crate::app::Tarn;
use crate::bridge::Bridge;
use crate::i18n::{tr, trf};
use crate::pages::stats::Listen;
use crate::store;

const KEY: &str = "tarn.fresh.v1";
const DAY: i64 = 86400;
/// Artists looked after, and how many of them in one go.
const ARTISTS: usize = 80;
const AT_ONCE: usize = 16;
/// How long something stays on the shelf.
const STAYS: i64 = 21 * DAY;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Book {
    /// What each artist had out the last time, by channel id.
    artists: HashMap<String, Seen>,
    /// When YouTube's page of new releases was last read (unix).
    page: i64,
    /// Newest first.
    news: Vec<News>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Seen {
    at: i64,
    ids: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct News {
    at: i64,
    item: ShelfItem,
}

/// The artists that count, as (channel id, name): those played most in the last
/// months first, then the followed ones.
fn mine(followed: &[ArtistCard], listens: &[Listen]) -> Vec<(String, String)> {
    let mut plays: HashMap<&str, (usize, &str)> = HashMap::new();
    for l in listens.iter().filter(|l| !l.track.is_episode) {
        if let (Some(id), Some(name)) = (l.track.artist_ids.first(), l.track.artists.first()) {
            plays.entry(id).or_insert((0, name)).0 += 1;
        }
    }
    let mut most: Vec<(&str, (usize, &str))> = plays.into_iter().filter(|(_, (n, _))| *n >= 8).collect();
    most.sort_by(|a, b| b.1 .0.cmp(&a.1 .0).then(a.0.cmp(b.0)));
    let mut seen = HashSet::new();
    most.iter()
        .take(ARTISTS / 2)
        .map(|(id, (_, name))| (id.to_string(), name.to_string()))
        .chain(followed.iter().map(|a| (a.id.clone(), a.name.clone())))
        .filter(|(id, _)| id.starts_with("UC") && seen.insert(id.clone()))
        .take(ARTISTS)
        .collect()
}

impl Book {
    /// Whose page to read now: never read ones first, then the longest ago.
    fn due(&self, mine: &[(String, String)], now: i64) -> Vec<String> {
        let at = |id: &str| self.artists.get(id).map_or(0, |s| s.at);
        let mut v: Vec<&str> = mine.iter().map(|(id, _)| id.as_str()).filter(|id| now - at(id) > 20 * 3600).collect();
        v.sort_by_key(|id| at(id));
        v.into_iter().take(AT_ONCE).map(Into::into).collect()
    }

    fn add(&mut self, mut item: ShelfItem, now: i64, out: &mut Vec<ShelfItem>) {
        let same = |i: &ShelfItem| i.id == item.id || (i.title.eq_ignore_ascii_case(&item.title) && i.artists.first() == item.artists.first());
        if self.news.iter().any(|n| same(&n.item)) {
            return;
        }
        if !item.artists.is_empty() {
            item.subtitle = Some(item.artists.join(", "));
        }
        self.news.insert(0, News { at: now, item: item.clone() });
        out.push(item);
    }

    /// An artist's page was read. The first time only says what is old.
    fn look(&mut self, id: &str, name: &str, albums: Vec<ShelfItem>, now: i64, year: i32, out: &mut Vec<ShelfItem>) {
        if albums.is_empty() {
            return;
        }
        let old = self.artists.insert(id.into(), Seen { at: now, ids: albums.iter().map(|a| a.id.clone()).collect() });
        let Some(old) = old else { return };
        // Each kind is newest first, so something old that turns up further
        // down, as when another was taken off, isn't news.
        let mut place: HashMap<bool, usize> = HashMap::new();
        for mut a in albums {
            let n = place.entry(a.album_type.as_deref().is_some_and(|t| t.eq_ignore_ascii_case("album"))).or_default();
            *n += 1;
            if *n <= 3 && !old.ids.contains(&a.id) && a.year.is_none_or(|y| y as i32 >= year) {
                if a.artists.is_empty() {
                    a.artists = vec![name.into()];
                }
                self.add(a, now, out);
            }
        }
    }

    /// The page with everyone's new releases was read.
    fn page(&mut self, items: Vec<ShelfItem>, mine: &[(String, String)], now: i64, out: &mut Vec<ShelfItem>) {
        self.page = now;
        for i in items {
            let by = mine.iter().any(|(id, name)| {
                if i.artist_ids.is_empty() {
                    i.artists.iter().any(|a| a.eq_ignore_ascii_case(name))
                } else {
                    i.artist_ids.contains(id)
                }
            });
            if by {
                self.add(i, now, out);
            }
        }
    }

    fn tidy(&mut self, mine: &[(String, String)], now: i64) {
        self.news.retain(|n| now - n.at < STAYS);
        self.news.truncate(20);
        let keep: HashSet<&str> = mine.iter().map(|(id, _)| id.as_str()).collect();
        self.artists.retain(|id, _| keep.contains(id.as_str()));
    }
}

/// Title and text of the notification.
fn say(news: &[ShelfItem]) -> (String, String) {
    let by = |i: &ShelfItem| i.artists.join(", ");
    match news {
        [one] => (trf("New from {artist}", &[("artist", &by(one))]), one.title.clone()),
        _ => {
            let mut text: Vec<String> = news.iter().take(3).map(|i| format!("{} – {}", by(i), i.title)).collect();
            if news.len() > 3 {
                text.push("…".into());
            }
            (tr("New from your artists"), text.join("\n"))
        }
    }
}

pub struct FreshUi {
    book: Book,
    busy: bool,
}

impl FreshUi {
    pub fn load() -> Self {
        Self { book: store::get(KEY).unwrap_or_default(), busy: false }
    }
}

impl Tarn {
    pub fn start_fresh(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(40)).await;
            while this.update(cx, |this, cx| this.fresh_tick(cx)).is_ok() {
                cx.background_executor().timer(Duration::from_secs(20 * 60)).await;
            }
        })
        .detach();
    }

    fn fresh_on(&self) -> bool {
        self.settings.new_from_artists && !self.on_spotify()
    }

    fn fresh_tick(&mut self, cx: &mut Context<Self>) {
        if !self.fresh_on() || self.off.offline || self.fresh.busy {
            return;
        }
        let now = chrono::Local::now();
        let (at, today) = (now.timestamp(), now.date_naive());
        self.call::<Vec<Listen>>("get_listens", json!({ "since": at - 90 * DAY }), cx, move |this, r, cx| {
            let followed = this.library.as_ref().map(|l| l.artists.as_slice()).unwrap_or_default();
            let mine = mine(followed, &r.unwrap_or_default());
            let ask = this.fresh.book.due(&mine, at);
            let page = !mine.is_empty() && at - this.fresh.book.page > 8 * 3600;
            let bridge = cx.global::<Bridge>();
            let Some(be) = bridge.be.clone().filter(|_| page || !ask.is_empty()) else { return };
            this.fresh.busy = true;
            let got = bridge.run(async move { be.latest_of(ask, page).await });
            cx.spawn(async move |this, cx| {
                let (all, each) = got.await.unwrap_or_default();
                let _ = this.update(cx, |this, cx| {
                    this.fresh.busy = false;
                    let book = &mut this.fresh.book;
                    // What was already out when Tarn started looking is shown, but not announced.
                    let quiet = book.page == 0;
                    let mut news = vec![];
                    if let Some(items) = all {
                        book.page(items, &mine, at, &mut news);
                    }
                    if quiet {
                        news.clear();
                    }
                    // In January, December's are still new.
                    let year = (today - chrono::Duration::days(45)).year();
                    for (id, albums) in each {
                        let name = mine.iter().find(|(m, _)| *m == id).map(|(_, n)| n.clone()).unwrap_or_default();
                        book.look(&id, &name, albums, at, year, &mut news);
                    }
                    book.tidy(&mine, at);
                    store::set(KEY, book);
                    if !news.is_empty() && this.fresh_on() {
                        let (title, text) = say(&news);
                        if let Some(be) = &cx.global::<Bridge>().be {
                            be.notify(title, text);
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        });
    }

    pub fn render_fresh(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.fresh_on() || self.chip.is_some() {
            return None;
        }
        let now = chrono::Local::now().timestamp();
        let items: Vec<ShelfItem> = self.fresh.book.news.iter().filter(|n| now - n.at < STAYS).map(|n| n.item.clone()).collect();
        if items.is_empty() {
            return None;
        }
        let shelf = Shelf { title: tr("New from your artists"), kind: "albums".into(), items, ..Default::default() };
        Some(self.render_shelf("fresh", &shelf, cx).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tarn_lib::models::Track;

    fn album(id: &str, kind: &str, year: u16) -> ShelfItem {
        ShelfItem { kind: "album".into(), id: id.into(), title: format!("T {id}"), artists: vec!["Ana".into()], artist_ids: vec!["UCa".into()], year: Some(year), album_type: Some(kind.into()), ..Default::default() }
    }

    #[test]
    fn only_what_is_really_new() {
        let mut b = Book::default();
        let mut out = vec![];
        let first = vec![album("a1", "Album", 2024), album("s1", "Single", 2026), album("s2", "Single", 2025), album("s3", "Single", 2025)];
        b.look("UCa", "Ana", first.clone(), 100, 2026, &mut out);
        assert!(out.is_empty() && b.news.is_empty());
        // An old one that turns up again, one from another year, and a real one.
        let mut now = first.clone();
        now.insert(1, album("s0", "Single", 2026));
        now.insert(0, album("a0", "Album", 2019));
        now.push(album("s9", "Single", 2026));
        b.look("UCa", "Ana", now, 200, 2026, &mut out);
        assert_eq!(out.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["s0"]);
        assert_eq!(out[0].subtitle.as_deref(), Some("Ana"));
        // The same one from the other page isn't told twice, others' neither.
        let mut other = album("x", "Album", 2026);
        (other.artists, other.artist_ids) = (vec!["Bob".into()], vec!["UCb".into()]);
        let mine = vec![("UCa".to_string(), "Ana".to_string())];
        out.clear();
        b.page(vec![album("s0", "Single", 2026), other, album("a5", "Album", 2026)], &mine, 300, &mut out);
        assert_eq!(out.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["a5"]);
        assert_eq!(b.news.len(), 2);
        b.tidy(&[], 300 + STAYS - 50);
        assert!(b.news.len() == 1 && b.artists.is_empty());
    }

    #[test]
    fn whose_page_to_read() {
        let listen = |a: &str| Listen { at: 0, secs: 100., track: Track { id: "x".into(), artists: vec![a.into()], artist_ids: vec![format!("UC{a}")], ..Default::default() } };
        let mut l: Vec<Listen> = (0..9).map(|_| listen("much")).collect();
        l.push(listen("once"));
        let followed = ["f1", "much", "f2"].map(|n| ArtistCard { id: format!("UC{n}"), name: n.into(), ..Default::default() });
        let m = mine(&followed, &l);
        assert_eq!(m.iter().map(|(_, n)| n.as_str()).collect::<Vec<_>>(), ["much", "f1", "f2"]);
        let mut b = Book::default();
        let now = 100 * DAY;
        b.artists.insert("UCmuch".into(), Seen { at: now - 3600, ids: vec![] });
        b.artists.insert("UCf1".into(), Seen { at: now - 2 * DAY, ids: vec![] });
        assert_eq!(b.due(&m, now), ["UCf2", "UCf1"]);
    }
}
