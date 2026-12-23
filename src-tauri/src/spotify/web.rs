//! Spotify's Web API read as Tarn's own models: search, the library,
//! playlists, albums, artists and likes. Calls count against the quota of the
//! user's own Spotify app, so pages are kept for a few minutes and nothing is
//! asked for ahead of time.
//!
//! What the API doesn't give an app like the user's (since February 2026):
//! the songs of playlists that aren't the user's own, an artist's top songs,
//! related artists, recommendations. Artist pages and radio are made from
//! search and the listener's own top songs instead.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use rand::seq::SliceRandom;
use serde_json::{json, Value};

use super::auth;
use crate::models::{
    AccountInfo, ArtistCard, ArtistPage, Collection, Home, Library, LikeState, PlaylistCard, Related, SearchResults, Shelf, ShelfItem, Track,
};

/// The most liked songs read into the library.
const MAX_LIKED: usize = 5000;
/// The most songs read from one playlist or album.
const MAX_ITEMS: usize = 5000;
/// Search gives ten results a page.
const FOUND: usize = 10;
const KEEP: Duration = Duration::from_secs(300);

fn base() -> String {
    #[cfg(debug_assertions)]
    if let Ok(u) = std::env::var("TARN_SPOTIFY_API") {
        return u;
    }
    "https://api.spotify.com/v1".into()
}

fn http() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| reqwest::Client::builder().timeout(Duration::from_secs(20)).build().unwrap_or_default())
}

/// Pages read lately, by path.
fn pages() -> &'static Mutex<HashMap<String, (Instant, Value)>> {
    static P: OnceLock<Mutex<HashMap<String, (Instant, Value)>>> = OnceLock::new();
    P.get_or_init(Default::default)
}

/// Songs seen in any answer, so one can be named from its id alone.
fn songs() -> &'static Mutex<HashMap<String, Track>> {
    static S: OnceLock<Mutex<HashMap<String, Track>>> = OnceLock::new();
    S.get_or_init(Default::default)
}

/// Until when Spotify has asked to be left alone.
fn pause() -> &'static Mutex<Option<Instant>> {
    static P: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();
    P.get_or_init(Default::default)
}

pub(super) fn forget() {
    pages().lock().unwrap().clear();
    *pause().lock().unwrap() = None;
}

fn busy(left: Duration) -> anyhow::Error {
    let m = left.as_secs().div_ceil(60).max(1);
    anyhow::anyhow!("Spotify is limiting requests, try again in {m} min")
}

async fn request(method: reqwest::Method, path: &str, body: Option<Value>) -> Result<Value> {
    let url = format!("{}{path}", base());
    let mut refused: Option<String> = None;
    for turn in 0..4 {
        let until = *pause().lock().unwrap();
        if let Some(left) = until.and_then(|u| u.checked_duration_since(Instant::now())) {
            if left > Duration::from_secs(6) {
                return Err(busy(left));
            }
            tokio::time::sleep(left).await;
        }
        let token = auth::access(refused.as_deref()).await?;
        let mut r = http().request(method.clone(), &url).bearer_auth(&token);
        r = match &body {
            Some(b) => r.json(b),
            // Spotify refuses a PUT without a length.
            None if method != reqwest::Method::GET => r.header("content-length", "0"),
            None => r,
        };
        let r = match r.send().await {
            Ok(r) => r,
            Err(_) if turn < 1 && method == reqwest::Method::GET => continue,
            Err(_) => bail!("Spotify can't be reached right now"),
        };
        let status = r.status();
        if status.as_u16() == 401 && refused.is_none() {
            refused = Some(token);
            continue;
        }
        if status.as_u16() == 429 {
            let secs = r.headers().get("retry-after").and_then(|h| h.to_str().ok()?.parse::<u64>().ok());
            let text = r.text().await.unwrap_or_default();
            // A used-up quota doesn't always say for how long.
            let secs = secs.unwrap_or(if text.contains("QUOTA_EXCEEDED") { 600 } else { 2 });
            crate::diag::log(format!("spotify: 429 on {}, wait {secs}s", plain(path)));
            *pause().lock().unwrap() = Some(Instant::now() + Duration::from_secs(secs.min(86_400)));
            continue;
        }
        let text = r.text().await.unwrap_or_default();
        if status.is_server_error() && turn < 2 && method == reqwest::Method::GET {
            tokio::time::sleep(Duration::from_millis(600)).await;
            continue;
        }
        if !status.is_success() {
            let said = serde_json::from_str::<Value>(&text).ok().and_then(|v| s(&v, "/error/message").or_else(|| s(&v, "/error_description")));
            crate::diag::log(format!("spotify: {status} on {}: {}", plain(path), said.as_deref().unwrap_or_default()));
            bail!(refusal(status.as_u16(), said));
        }
        return Ok(serde_json::from_str(&text).unwrap_or(Value::Null));
    }
    bail!("Spotify is busy, try again in a moment")
}

/// A path without what was searched for, for the log.
fn plain(path: &str) -> &str {
    path.split('?').next().unwrap_or(path)
}

fn refusal(status: u16, said: Option<String>) -> String {
    let low = said.as_deref().unwrap_or_default().to_lowercase();
    if status == 403 && low.contains("premium") {
        return "Spotify asks for Premium on the account that made the Client ID".into();
    }
    if status == 403 && (low.contains("registered") || low.contains("user may not")) {
        return "Spotify: this account isn't on your app's list. Add it under User Management on developer.spotify.com".into();
    }
    match said {
        Some(m) => format!("Spotify: {m}"),
        None => format!("Spotify answered {status}"),
    }
}

async fn get(path: &str) -> Result<Value> {
    request(reqwest::Method::GET, path, None).await
}

/// A page that may be a few minutes old.
async fn get_kept(path: &str) -> Result<Value> {
    if let Some((at, v)) = pages().lock().unwrap().get(path) {
        if at.elapsed() < KEEP {
            return Ok(v.clone());
        }
    }
    let v = get(path).await?;
    let mut p = pages().lock().unwrap();
    if p.len() > 300 {
        p.retain(|_, (at, _)| at.elapsed() < KEEP);
    }
    p.insert(path.to_string(), (Instant::now(), v.clone()));
    Ok(v)
}

/// Songs heard of from Soloist.
pub(super) fn remember(tracks: &[Track]) {
    let mut known = songs().lock().unwrap();
    for t in tracks {
        known.entry(t.id.clone()).or_insert_with(|| t.clone());
    }
}

fn drop_pages(part: &str) {
    pages().lock().unwrap().retain(|k, _| !k.contains(part));
}

// ---- reading -------------------------------------------------------------

fn bare(id: &str) -> &str {
    id.rsplit(':').next().unwrap_or(id)
}

fn s(v: &Value, ptr: &str) -> Option<String> {
    v.pointer(ptr).and_then(Value::as_str).filter(|x| !x.is_empty()).map(str::to_string)
}

fn arr<'a>(v: &'a Value, ptr: &str) -> &'a [Value] {
    v.pointer(ptr).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

/// The image closest to `want` pixels wide without going under it.
fn image(v: &Value, want: i64) -> Option<String> {
    let all = v["images"].as_array()?;
    let w = |i: &Value| i["width"].as_i64().unwrap_or(0);
    all.iter()
        .filter(|i| w(i) >= want)
        .min_by_key(|i| w(i))
        .or_else(|| all.iter().max_by_key(|i| w(i)))
        .and_then(|i| i["url"].as_str())
        .map(str::to_string)
}

fn artists_of(v: &Value) -> (Vec<String>, Vec<String>) {
    // Together, so a name keeps its own id.
    arr(v, "/artists").iter().filter_map(|a| Some((s(a, "/name")?, s(a, "/uri").unwrap_or_default()))).unzip()
}

/// A song. `album` stands in on an album's page, whose songs don't repeat it.
fn track(v: &Value, album: Option<&Value>) -> Option<Track> {
    let id = v["uri"].as_str().filter(|u| u.starts_with("spotify:track:"))?;
    let (artists, artist_ids) = artists_of(v);
    let al = if v["album"].is_object() { &v["album"] } else { album.unwrap_or(&Value::Null) };
    let t = Track {
        id: id.to_string(),
        title: s(v, "/name")?,
        artists,
        artist_ids,
        album: s(al, "/name"),
        album_id: s(al, "/uri"),
        duration: v["duration_ms"].as_u64().map(|ms| ((ms + 500) / 1000) as u32),
        cover: image(al, 300),
        is_video: false,
        is_episode: false,
    };
    let mut known = songs().lock().unwrap();
    if known.len() > 20_000 {
        known.clear();
    }
    known.insert(t.id.clone(), t.clone());
    Some(t)
}

/// A song in a playlist, in Liked Songs or in the listening history.
fn track_in(v: &Value) -> Option<Track> {
    let t = if v["item"].is_object() { &v["item"] } else { &v["track"] };
    track(t, None)
}

fn year(v: &Value) -> Option<u16> {
    s(v, "/release_date")?.get(..4)?.parse().ok()
}

fn album_type(v: &Value) -> Option<String> {
    Some(match v["album_type"].as_str()? {
        "single" => "Single",
        "compilation" => "Compilation",
        _ => "Album",
    })
    .map(str::to_string)
}

fn album_card(v: &Value) -> Option<PlaylistCard> {
    let (artists, _) = artists_of(v);
    Some(PlaylistCard {
        id: s(v, "/uri")?,
        name: s(v, "/name")?,
        cover: image(v, 300),
        track_count: v["total_tracks"].as_u64(),
        subtitle: (!artists.is_empty()).then(|| artists.join(", ")),
        year: year(v),
        album_type: album_type(v),
        author: artists.first().cloned(),
        ..Default::default()
    })
}

fn playlist_card(v: &Value) -> Option<PlaylistCard> {
    let owner = s(v, "/owner/display_name");
    Some(PlaylistCard {
        id: s(v, "/uri")?,
        name: s(v, "/name")?,
        cover: image(v, 300),
        track_count: v.pointer("/items/total").or(v.pointer("/tracks/total")).and_then(Value::as_u64),
        subtitle: owner.clone(),
        author: owner,
        ..Default::default()
    })
}

fn artist_card(v: &Value) -> Option<ArtistCard> {
    Some(ArtistCard { id: s(v, "/uri")?, name: s(v, "/name")?, cover: image(v, 300), subscribers: v.pointer("/followers/total").and_then(Value::as_u64) })
}

fn track_item(t: &Track) -> ShelfItem {
    ShelfItem {
        kind: "track".into(),
        id: t.id.clone(),
        title: t.title.clone(),
        subtitle: Some(t.artists.join(", ")),
        cover: t.cover.clone(),
        artists: t.artists.clone(),
        artist_ids: t.artist_ids.clone(),
        album: t.album.clone(),
        album_id: t.album_id.clone(),
        duration: t.duration,
        ..Default::default()
    }
}

fn card_item(kind: &str, c: &PlaylistCard) -> ShelfItem {
    ShelfItem {
        kind: kind.into(),
        id: c.id.clone(),
        title: c.name.clone(),
        subtitle: c.subtitle.clone(),
        cover: c.cover.clone(),
        year: c.year,
        album_type: c.album_type.clone(),
        track_count: c.track_count,
        ..Default::default()
    }
}

fn artist_item(a: &ArtistCard) -> ShelfItem {
    ShelfItem { kind: "artist".into(), id: a.id.clone(), title: a.name.clone(), cover: a.cover.clone(), ..Default::default() }
}

fn dedup(tracks: Vec<Track>) -> Vec<Track> {
    let mut seen = std::collections::HashSet::new();
    tracks.into_iter().filter(|t| seen.insert(t.id.clone())).collect()
}

/// Every page of a list, `size` at a time.
async fn every<T>(path: &str, size: usize, max: usize, read: impl Fn(&Value) -> Option<T>) -> Result<Vec<T>> {
    let mut out = Vec::new();
    let mut offset = 0;
    loop {
        let sep = if path.contains('?') { '&' } else { '?' };
        let v = get(&format!("{path}{sep}limit={size}&offset={offset}")).await?;
        let page = arr(&v, "/items");
        out.extend(page.iter().filter_map(&read));
        offset += size;
        let total = v["total"].as_u64().unwrap_or(0) as usize;
        if page.is_empty() || offset >= total || offset >= max {
            return Ok(out);
        }
    }
}

// ---- account and library --------------------------------------------------

/// The account, and Spotify's name for it (what playlists say as owner).
pub(super) async fn me() -> Result<(AccountInfo, String)> {
    let v = get("/me").await?;
    let user = s(&v, "/id").unwrap_or_default();
    Ok((
        AccountInfo { name: s(&v, "/display_name").unwrap_or_else(|| user.clone()), photo: image(&v, 64), handle: None, page_id: None },
        user,
    ))
}

async fn liked() -> Result<Vec<Track>> {
    every("/me/tracks", 50, MAX_LIKED, track_in).await
}

async fn my_playlists() -> Result<Vec<PlaylistCard>> {
    every("/me/playlists", 50, 1000, playlist_card).await
}

async fn my_albums() -> Result<Vec<PlaylistCard>> {
    every("/me/albums", 50, 1000, |i| album_card(&i["album"])).await
}

/// Followed artists come page by page with a cursor.
async fn my_artists() -> Result<Vec<ArtistCard>> {
    let mut out = Vec::new();
    let mut after = String::new();
    for _ in 0..20 {
        let v = get(&format!("/me/following?type=artist&limit=50{after}")).await?;
        out.extend(arr(&v, "/artists/items").iter().filter_map(artist_card));
        match s(&v, "/artists/cursors/after") {
            Some(a) => after = format!("&after={}", enc(&a)),
            None => break,
        }
    }
    Ok(out)
}

fn liked_card(tracks: Option<&[Track]>, total: Option<u64>) -> PlaylistCard {
    PlaylistCard {
        id: "LM".into(),
        name: "Liked Songs".into(),
        cover: tracks.and_then(|t| t.first()).and_then(|t| t.cover.clone()),
        track_count: total,
        ..Default::default()
    }
}

/// `lite`: the sidebar only, without the liked songs.
pub async fn library(lite: bool) -> Result<Library> {
    // Playlists are the one part the library can't do without.
    let mut playlists = my_playlists().await?;
    let (albums, artists) = tokio::join!(my_albums(), my_artists());
    let (liked, recents) = if lite { (Vec::new(), Vec::new()) } else { (liked().await?, history().await.unwrap_or_default()) };
    playlists.insert(0, liked_card(Some(&liked), (!lite).then_some(liked.len() as u64)));
    Ok(Library {
        signed_in: true,
        mock: false,
        account: super::account_info(),
        playlists,
        liked,
        albums: albums.unwrap_or_default(),
        artists: artists.unwrap_or_default(),
        recents,
    })
}

pub async fn history() -> Result<Vec<Track>> {
    let v = get("/me/player/recently-played?limit=50").await?;
    Ok(dedup(arr(&v, "/items").iter().filter_map(track_in).collect()))
}

async fn top_songs(range: &str) -> Result<Vec<Track>> {
    let v = get_kept(&format!("/me/top/tracks?time_range={range}&limit=50")).await?;
    Ok(arr(&v, "/items").iter().filter_map(|t| track(t, None)).collect())
}

/// Spotify gives no Home to apps: this one is made of the account's own
/// listening.
pub async fn home() -> Result<Home> {
    let top_artists = async {
        let v = get_kept("/me/top/artists?time_range=medium_term&limit=20").await?;
        anyhow::Ok(arr(&v, "/items").iter().filter_map(artist_card).collect::<Vec<_>>())
    };
    let (recent, month, ever, artists, lists, albums) =
        tokio::join!(history(), top_songs("short_term"), top_songs("long_term"), top_artists, my_playlists(), my_albums());
    let shelf = |id: &str, title: &str, kind: &str, items: Vec<ShelfItem>| Shelf {
        id: Some(format!("spotify-{id}")),
        title: title.into(),
        kind: kind.into(),
        items,
        ..Default::default()
    };
    // All refused for the same reason: say it instead of an empty page.
    let failed = match (&recent, &month, &lists) {
        (Err(e), Err(_), Err(_)) => Some(e.to_string()),
        _ => None,
    };
    if let Some(e) = failed {
        bail!(e);
    }
    let tracks = |t: Result<Vec<Track>>| t.unwrap_or_default().iter().map(track_item).collect::<Vec<_>>();
    let mut shelves = vec![
        shelf("recent", "Recently played", "tracks", tracks(recent)),
        shelf("lists", "Your playlists", "playlists", lists.unwrap_or_default().iter().take(30).map(|c| card_item("playlist", c)).collect()),
        shelf("month", "Your top songs this month", "tracks", tracks(month)),
        shelf("artists", "Your top artists", "artists", artists.unwrap_or_default().iter().map(artist_item).collect()),
        shelf("albums", "Your albums", "albums", albums.unwrap_or_default().iter().take(30).map(|c| card_item("album", c)).collect()),
        shelf("ever", "Your all-time favourites", "tracks", tracks(ever)),
    ];
    shelves.retain(|s| !s.items.is_empty());
    Ok(Home { shelves, signed_in: true, ..Default::default() })
}

/// Said in place of the songs of a playlist that isn't the user's.
pub const HIDDEN: &str = "Spotify doesn't show apps the songs of playlists made by others. Press Play and they appear in the queue";

// ---- pages ----------------------------------------------------------------

/// Everything but letters, digits and a few marks, for a query.
fn enc(q: &str) -> String {
    url::form_urlencoded::byte_serialize(q.as_bytes()).collect()
}

async fn find(kinds: &str, q: &str, offset: usize) -> Result<Value> {
    get_kept(&format!("/search?type={kinds}&limit={FOUND}&offset={offset}&q={}", enc(q))).await
}

fn found_songs(v: &Value) -> Vec<Track> {
    arr(v, "/tracks/items").iter().filter_map(|t| track(t, None)).collect()
}

pub async fn search_tracks(term: &str) -> Result<Vec<Track>> {
    let (a, b) = tokio::join!(find("track", term, 0), find("track", term, FOUND));
    let mut out = found_songs(&a?);
    out.extend(b.map(|b| found_songs(&b)).unwrap_or_default());
    Ok(dedup(out))
}

pub async fn search_all(term: &str) -> Result<SearchResults> {
    let (first, more) = tokio::join!(find("track,artist,album,playlist", term, 0), find("track", term, FOUND));
    let v = first?;
    let mut songs = found_songs(&v);
    songs.extend(more.map(|b| found_songs(&b)).unwrap_or_default());
    let songs = dedup(songs);
    let artists: Vec<ArtistCard> = arr(&v, "/artists/items").iter().filter_map(artist_card).collect();
    let wanted = term.trim().to_lowercase();
    let top = artists.iter().find(|a| a.name.to_lowercase() == wanted).map(artist_item).or_else(|| songs.first().map(track_item));
    Ok(SearchResults {
        query: term.to_string(),
        top,
        songs,
        albums: arr(&v, "/albums/items").iter().filter_map(album_card).collect(),
        artists,
        // Some results are null.
        playlists: arr(&v, "/playlists/items").iter().filter_map(playlist_card).collect(),
        ..Default::default()
    })
}

pub async fn track_info(id: &str) -> Result<Track> {
    if let Some(t) = songs().lock().unwrap().get(id).cloned() {
        return Ok(t);
    }
    let v = get(&format!("/tracks/{}", bare(id))).await?;
    track(&v, None).ok_or_else(|| anyhow::anyhow!("This song isn't on Spotify"))
}

pub async fn album(id: &str) -> Result<Collection> {
    let v = get_kept(&format!("/albums/{}", bare(id))).await?;
    let mut tracks: Vec<Track> = arr(&v, "/tracks/items").iter().filter_map(|t| track(t, Some(&v))).collect();
    let (have, total) = (arr(&v, "/tracks/items").len(), v.pointer("/tracks/total").and_then(Value::as_u64).unwrap_or(0) as usize);
    let mut offset = have;
    while have > 0 && offset < total && offset < MAX_ITEMS {
        let more = get_kept(&format!("/albums/{}/tracks?limit=50&offset={offset}", bare(id))).await?;
        let page = arr(&more, "/items");
        if page.is_empty() {
            break;
        }
        offset += page.len();
        tracks.extend(page.iter().filter_map(|t| track(t, Some(&v))));
    }
    let (artists, artist_ids) = artists_of(&v);
    let saved = contains(id).await;
    Ok(Collection {
        kind: "album".into(),
        id: id.to_string(),
        name: s(&v, "/name").unwrap_or_default(),
        cover: image(&v, 600),
        artists,
        artist_ids,
        year: year(&v),
        track_count: Some(tracks.len() as u64),
        album_type: album_type(&v),
        tracks,
        saved,
        ..Default::default()
    })
}

async fn contains(id: &str) -> bool {
    get(&format!("/me/library/contains?uris={}", enc(id))).await.ok().and_then(|v| v.get(0)?.as_bool()).unwrap_or(false)
}

/// A playlist, or the account's Liked Songs ("LM"). `whole` false stops at
/// the first page, to have something on screen at once.
pub async fn playlist_page(id: &str, whole: bool) -> Result<Collection> {
    if matches!(id, "LM" | "VLLM") {
        let tracks = if whole {
            liked().await?
        } else {
            arr(&get("/me/tracks?limit=50").await?, "/items").iter().filter_map(track_in).collect()
        };
        return Ok(Collection {
            kind: "playlist".into(),
            id: "LM".into(),
            playlist_id: Some("LM".into()),
            name: "Liked Songs".into(),
            cover: tracks.first().and_then(|t| t.cover.clone()),
            track_count: whole.then_some(tracks.len() as u64),
            tracks,
            saved: true,
            ..Default::default()
        });
    }
    let v = get(&format!("/playlists/{}", bare(id))).await?;
    let owner = s(&v, "/owner/id").unwrap_or_default();
    let owned = !owner.is_empty() && owner == auth::user();
    let list = if v["items"].is_object() { &v["items"] } else { &v["tracks"] };
    let mut tracks: Vec<Track> = arr(list, "/items").iter().filter_map(track_in).collect();
    let total = list["total"].as_u64().unwrap_or(0) as usize;
    let have = arr(list, "/items").len();
    if have == 0 && !owned && v["collaborative"].as_bool() != Some(true) && (total > 0 || !list.is_object()) {
        // Not the user's: Spotify tells apps its name and nothing else.
        // Soloist can play it all the same (see soloist::play_context).
        return Ok(Collection {
            kind: "playlist".into(),
            id: id.to_string(),
            playlist_id: Some(id.to_string()),
            name: s(&v, "/name").unwrap_or_default(),
            cover: image(&v, 600),
            author: s(&v, "/owner/display_name"),
            description: Some(HIDDEN.into()),
            saved: true,
            ..Default::default()
        });
    }
    if whole && have > 0 && have < total {
        let mut offset = have;
        while offset < total && offset < MAX_ITEMS {
            let more = get(&format!("/playlists/{}/items?limit=100&offset={offset}", bare(id))).await?;
            let n = arr(&more, "/items").len();
            if n == 0 {
                break;
            }
            offset += n;
            tracks.extend(arr(&more, "/items").iter().filter_map(track_in));
        }
    }
    Ok(Collection {
        kind: "playlist".into(),
        id: id.to_string(),
        playlist_id: Some(id.to_string()),
        name: s(&v, "/name").unwrap_or_default(),
        cover: image(&v, 600),
        author: s(&v, "/owner/display_name"),
        description: s(&v, "/description").map(|d| d.replace("&amp;", "&").replace("&#x27;", "'").replace("&quot;", "\"")),
        track_count: Some(if whole { tracks.len() } else { total } as u64),
        tracks,
        owned,
        saved: true,
        ..Default::default()
    })
}

/// Songs by an artist, best known first, from search.
async fn songs_by(name: &str, id: &str, pages: usize) -> Vec<Track> {
    let q = format!("artist:\"{}\"", name.replace('"', ""));
    let mut out = Vec::new();
    for p in 0..pages {
        let Ok(v) = find("track", &q, p * FOUND).await else { break };
        let page = found_songs(&v);
        let n = page.len();
        out.extend(page.into_iter().filter(|t| id.is_empty() || t.artist_ids.iter().any(|a| a == id)));
        if n < FOUND {
            break;
        }
    }
    dedup(out)
}

pub async fn artist(id: &str) -> Result<ArtistPage> {
    let v = get_kept(&format!("/artists/{}", bare(id))).await?;
    let name = s(&v, "/name").unwrap_or_default();
    let discs = |groups: &'static str, pages: usize| async move {
        let mut out: Vec<PlaylistCard> = Vec::new();
        for p in 0..pages {
            let path = format!("/artists/{}/albums?include_groups={groups}&limit=10&offset={}", bare(id), p * 10);
            let Ok(v) = get_kept(&path).await else { break };
            let n = arr(&v, "/items").len();
            out.extend(arr(&v, "/items").iter().filter_map(album_card));
            if n < 10 {
                break;
            }
        }
        // The same record often comes in several editions.
        let mut seen = std::collections::HashSet::new();
        out.retain(|c| seen.insert((c.name.to_lowercase(), c.year)));
        out
    };
    let (tracks, albums, singles, subscribed) = tokio::join!(songs_by(&name, id, 2), discs("album", 3), discs("single", 2), contains(id));
    Ok(ArtistPage {
        id: id.to_string(),
        name,
        header: image(&v, 640),
        cover: image(&v, 300),
        subscribers: v.pointer("/followers/total").and_then(Value::as_u64),
        tracks,
        albums,
        singles,
        subscribed,
        ..Default::default()
    })
}

pub async fn related(id: &str) -> Result<Related> {
    let t = track_info(id).await?;
    let mut tracks = Vec::new();
    for (n, name) in t.artists.iter().take(2).enumerate() {
        tracks.extend(songs_by(name, t.artist_ids.get(n).map(String::as_str).unwrap_or_default(), 1).await);
    }
    tracks.retain(|x| x.id != id);
    Ok(Related { tracks: dedup(tracks), ..Default::default() })
}

/// Songs to go on with after `id`. Spotify keeps its recommendations from
/// apps: these are the song's artists, and the listener's own favourites.
pub async fn radio(id: &str) -> Result<Vec<Track>> {
    let t = track_info(id).await?;
    let mut near = Vec::new();
    for (n, name) in t.artists.iter().take(3).enumerate() {
        near.extend(songs_by(name, t.artist_ids.get(n).map(String::as_str).unwrap_or_default(), 2).await);
    }
    let mut own = top_songs("medium_term").await.unwrap_or_default();
    {
        let mut r = rand::thread_rng();
        near.shuffle(&mut r);
        own.shuffle(&mut r);
    }
    // Two by the artists, one of the listener's, and so on.
    let mut own = own.into_iter();
    let mut out = vec![t];
    for (n, song) in near.into_iter().enumerate() {
        out.push(song);
        if n % 2 == 1 {
            out.extend(own.next());
        }
    }
    out.extend(own.take(20));
    Ok(dedup(out))
}

// ---- changes ----------------------------------------------------------------

/// Save or remove songs, albums, artists or playlists.
pub async fn library_save(id: &str, save: bool) -> Result<()> {
    let m = if save { reqwest::Method::PUT } else { reqwest::Method::DELETE };
    request(m, &format!("/me/library?uris={}", enc(id)), None).await?;
    Ok(())
}

pub async fn like(id: &str, action: &str) -> Result<LikeState> {
    match action {
        "like" => library_save(id, true).await?,
        "dislike" => bail!("Spotify has no dislike"),
        _ => library_save(id, false).await?,
    }
    Ok(LikeState { liked: action == "like", disliked: false })
}

fn public(privacy: &str) -> bool {
    privacy.eq_ignore_ascii_case("public")
}

pub async fn playlist_create(title: &str, description: Option<&str>, privacy: Option<&str>) -> Result<String> {
    let mut body = json!({ "name": title, "public": privacy.is_some_and(public) });
    if let Some(d) = description.filter(|d| !d.trim().is_empty()) {
        body["description"] = json!(d);
    }
    let v = request(reqwest::Method::POST, "/me/playlists", Some(body)).await?;
    s(&v, "/uri").ok_or_else(|| anyhow::anyhow!("Spotify didn't make the playlist"))
}

pub async fn playlist_add(playlist: &str, tracks: &[String]) -> Result<()> {
    let mine: Vec<&String> = tracks.iter().filter(|t| t.starts_with("spotify:track:")).collect();
    if mine.is_empty() {
        bail!("Spotify playlists hold Spotify songs only");
    }
    for part in mine.chunks(100) {
        request(reqwest::Method::POST, &format!("/playlists/{}/items", bare(playlist)), Some(json!({ "uris": part }))).await?;
    }
    Ok(())
}

pub async fn playlist_remove(playlist: &str, tracks: &[String]) -> Result<usize> {
    for part in tracks.chunks(100) {
        let items: Vec<Value> = part.iter().map(|u| json!({ "uri": u })).collect();
        request(reqwest::Method::DELETE, &format!("/playlists/{}/items", bare(playlist)), Some(json!({ "items": items }))).await?;
    }
    Ok(tracks.len())
}

pub async fn playlist_edit(playlist: &str, name: Option<&str>, description: Option<&str>, privacy: Option<&str>) -> Result<()> {
    let mut body = json!({});
    if let Some(n) = name {
        body["name"] = json!(n);
    }
    if let Some(d) = description {
        body["description"] = json!(d);
    }
    if let Some(p) = privacy {
        body["public"] = json!(public(p));
    }
    request(reqwest::Method::PUT, &format!("/playlists/{}", bare(playlist)), Some(body)).await?;
    drop_pages(bare(playlist));
    Ok(())
}

pub async fn playlist_privacy(playlist: &str) -> Result<Option<String>> {
    let v = get(&format!("/playlists/{}?fields=public", bare(playlist))).await?;
    Ok(v["public"].as_bool().map(|p| if p { "PUBLIC" } else { "PRIVATE" }.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song() -> Value {
        json!({
            "uri": "spotify:track:t1", "name": "A Song", "duration_ms": 200_600,
            "artists": [{ "name": "One", "uri": "spotify:artist:a1" }, { "name": "Two", "uri": "spotify:artist:a2" }],
            "album": { "name": "Record", "uri": "spotify:album:r1", "images": [
                { "url": "big", "width": 640 }, { "url": "mid", "width": 300 }, { "url": "small", "width": 64 } ] }
        })
    }

    #[test]
    fn songs_read_in_both_shapes() {
        for key in ["item", "track"] {
            let t = track_in(&json!({ key: song() })).unwrap();
            assert_eq!((t.id.as_str(), t.duration, t.cover.as_deref()), ("spotify:track:t1", Some(201), Some("mid")));
            assert_eq!(t.artists, ["One", "Two"]);
            assert_eq!(t.artist_ids, ["spotify:artist:a1", "spotify:artist:a2"]);
        }
        // A file from the user's computer, an episode, a song taken down.
        assert!(track_in(&json!({ "item": { "uri": "spotify:local:x", "name": "x" } })).is_none());
        assert!(track_in(&json!({ "item": { "uri": "spotify:episode:x", "name": "x" } })).is_none());
        assert!(track_in(&json!({ "item": null })).is_none());
    }

    #[test]
    fn an_albums_songs_take_its_name_and_cover() {
        let mut t = song();
        let al = t.as_object_mut().unwrap().remove("album").unwrap();
        let t = track(&t, Some(&al)).unwrap();
        assert_eq!((t.album.as_deref(), t.cover.as_deref()), (Some("Record"), Some("mid")));
    }

    #[test]
    fn playlist_cards_read_the_new_and_the_old_count() {
        for key in ["items", "tracks"] {
            let c = playlist_card(&json!({ "uri": "spotify:playlist:p", "name": "Mine", "owner": { "display_name": "Me" }, key: { "total": 7 } })).unwrap();
            assert_eq!((c.track_count, c.author.as_deref()), (Some(7), Some("Me")));
        }
        assert!(playlist_card(&Value::Null).is_none());
    }

    #[test]
    fn refusals_say_what_to_do() {
        assert!(refusal(403, Some("Active premium subscription required for the owner of the app.".into())).contains("Premium"));
        assert!(refusal(403, Some("User not registered in the Developer Dashboard".into())).contains("User Management"));
        assert_eq!(refusal(500, None), "Spotify answered 500");
    }
}
