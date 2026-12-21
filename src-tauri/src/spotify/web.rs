//! Spotify's catalog and the account's library, read as Tarn's own models:
//! search, Home, the library, albums, artists, playlists, likes and song
//! radio. Almost everything goes through Spotify's own GraphQL API
//! ([`pathfinder`]) and the session's spclient, as the Spotify apps do, so
//! it works with the ordinary sign-in and no developer app. Only making and
//! renaming playlists still use the public Web API.

use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use reqwest::{Method, StatusCode};
use serde_json::{json, Value};

use super::pathfinder::query;
use super::{account, LIKED};
use crate::models::{
    AccountInfo, ArtistCard, ArtistPage, Collection, Home, LikeState, Library, LyricLine, Lyrics, PlaylistCard, Related, SearchResults, Shelf, ShelfItem,
    Track,
};

const API: &str = "https://api.spotify.com/v1";

/// The most liked songs read into the library.
const MAX_LIKED: usize = 10000;
/// The most songs read from one playlist or album.
const MAX_ITEMS: usize = 10000;
/// Items asked for per page.
const PAGE: usize = 300;

fn http() -> &'static reqwest::Client {
    static C: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    C.get_or_init(|| reqwest::Client::builder().timeout(Duration::from_secs(30)).build().unwrap_or_default())
}

/// One public Web API request with the session's token.
async fn call(method: Method, url: &str, body: Option<Value>) -> Result<Value> {
    let url = if url.starts_with("http") { url.to_string() } else { format!("{API}{url}") };
    let mut fresh = false;
    for _ in 0..3 {
        let token = account::token().await?;
        let mut req = http().request(method.clone(), &url).bearer_auth(&token);
        if let Some(b) = &body {
            req = req.json(b);
        } else if method != Method::GET {
            req = req.header("content-length", "0");
        }
        let resp = req.send().await.map_err(|e| anyhow!("Spotify didn't answer: {e}"))?;
        let status = resp.status();
        if status == StatusCode::TOO_MANY_REQUESTS {
            let wait = resp.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok()).unwrap_or(2);
            if wait > 5 {
                bail!("Spotify is busy, try again in {wait} seconds");
            }
            tokio::time::sleep(Duration::from_secs(wait.max(1))).await;
            continue;
        }
        if status == StatusCode::UNAUTHORIZED && !fresh {
            fresh = true;
            account::reset().await;
            continue;
        }
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            let msg = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| v.pointer("/error/message").and_then(Value::as_str).map(str::to_string))
                .unwrap_or_else(|| status.to_string());
            bail!("Spotify: {msg}");
        }
        return Ok(if text.trim().is_empty() { Value::Null } else { serde_json::from_str(&text).unwrap_or(Value::Null) });
    }
    bail!("Spotify is busy, try again in a moment")
}

fn bare(id: &str) -> &str {
    id.rsplit(':').next().unwrap_or(id)
}

fn sid(kind: &str, id: &str) -> String {
    format!("spotify:{kind}:{id}")
}

fn s(v: &Value, ptr: &str) -> Option<String> {
    v.pointer(ptr).and_then(Value::as_str).filter(|x| !x.is_empty()).map(str::to_string)
}

fn arr<'a>(v: &'a Value, ptr: &str) -> &'a [Value] {
    v.pointer(ptr).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

/// The image closest to `want` pixels wide without going under it, from a
/// `{sources: [{url, width}]}` object. Sources without sizes come small to
/// large in Spotify's own order, so the last is the largest.
fn image(v: &Value, want: i64) -> Option<String> {
    let srcs = v["sources"].as_array()?;
    let w = |i: &Value| i["width"].as_i64().or(i["maxWidth"].as_i64()).unwrap_or(0);
    if srcs.iter().all(|i| w(i) == 0) {
        // i.scdn.co ids: ...1e02 is 300px, ...b273 is 640px.
        return srcs
            .iter()
            .filter_map(|i| i["url"].as_str())
            .find(|u| if want > 300 { u.contains("b273") } else { u.contains("1e02") })
            .or_else(|| srcs.first().and_then(|i| i["url"].as_str()))
            .map(str::to_string);
    }
    srcs.iter()
        .filter(|i| w(i) >= want)
        .min_by_key(|i| w(i))
        .or_else(|| srcs.iter().max_by_key(|i| w(i)))
        .and_then(|i| i["url"].as_str())
        .map(str::to_string)
}

fn uri(v: &Value) -> Option<&str> {
    v["uri"].as_str().or(v["_uri"].as_str())
}

fn kind(v: &Value) -> &str {
    v["__typename"].as_str().unwrap_or_default()
}

/// The entity in a `{__typename: "...ResponseWrapper", data: {...}}`.
fn unwrap(v: &Value) -> &Value {
    if v["data"].is_object() {
        &v["data"]
    } else {
        v
    }
}

fn artists_of(v: &Value) -> (Vec<String>, Vec<String>) {
    let list = arr(v, "/artists/items");
    let names = list.iter().filter_map(|a| s(a, "/profile/name")).collect();
    let ids = list.iter().filter_map(|a| uri(a).map(str::to_string)).collect();
    (names, ids)
}

/// A song from a pathfinder `Track`. `album` stands in for the track's own
/// album when it has none (the tracks of an album page).
fn track(v: &Value, album: Option<(&str, &str, Option<String>)>) -> Option<Track> {
    let outer = v;
    let v = unwrap(v);
    let k = kind(v);
    if !k.is_empty() && k != "Track" {
        return None;
    }
    // Liked songs keep the uri on the wrapper (`_uri`), not in `data`.
    let id = uri(v).or_else(|| uri(outer))?;
    if !id.starts_with("spotify:track:") {
        return None;
    }
    let (artists, artist_ids) = artists_of(v);
    let al = &v["albumOfTrack"];
    let (album_name, album_id, cover) = if al.is_object() {
        (s(al, "/name"), uri(al).map(str::to_string), image(&al["coverArt"], 300))
    } else if let Some((name, id, cover)) = album {
        (Some(name.to_string()), Some(id.to_string()), cover)
    } else {
        (None, None, None)
    };
    let ms = v.pointer("/duration/totalMilliseconds").or(v.pointer("/trackDuration/totalMilliseconds")).and_then(Value::as_u64);
    Some(Track {
        id: id.to_string(),
        title: s(v, "/name")?,
        artists,
        artist_ids,
        album: album_name,
        album_id,
        duration: ms.map(|ms| (ms / 1000) as u32),
        cover,
        is_video: false,
        is_episode: false,
    })
}

fn album_type(t: Option<&str>) -> Option<String> {
    Some(
        match t? {
            "SINGLE" => "Single",
            "EP" => "EP",
            "COMPILATION" => "Compilation",
            _ => "Album",
        }
        .to_string(),
    )
}

fn album_card(v: &Value) -> Option<PlaylistCard> {
    let v = unwrap(v);
    if !matches!(kind(v), "" | "Album") {
        return None;
    }
    let id = uri(v)?;
    let (artists, _) = artists_of(v);
    Some(PlaylistCard {
        id: id.to_string(),
        name: s(v, "/name")?,
        cover: image(&v["coverArt"], 300),
        track_count: v.pointer("/tracks/totalCount").and_then(Value::as_u64),
        subtitle: (!artists.is_empty()).then(|| artists.join(", ")),
        year: v.pointer("/date/year").and_then(Value::as_u64).map(|y| y as u16).or_else(|| s(v, "/date/isoString").and_then(|d| d.get(..4)?.parse().ok())),
        album_type: album_type(v["type"].as_str()),
        author: artists.first().cloned(),
        ..Default::default()
    })
}

fn playlist_card(v: &Value) -> Option<PlaylistCard> {
    let v = unwrap(v);
    if !matches!(kind(v), "" | "Playlist") {
        return None;
    }
    let id = uri(v)?;
    let owner = s(v, "/ownerV2/data/name");
    let cover = arr(v, "/images/items").first().and_then(|i| image(i, 300));
    Some(PlaylistCard {
        id: id.to_string(),
        name: s(v, "/name")?,
        cover,
        track_count: v.pointer("/content/totalCount").and_then(Value::as_u64),
        subtitle: owner.clone().or_else(|| s(v, "/description").map(|d| html_text(&d))),
        author: owner,
        ..Default::default()
    })
}

fn artist_card(v: &Value) -> Option<ArtistCard> {
    let v = unwrap(v);
    if !matches!(kind(v), "" | "Artist") {
        return None;
    }
    Some(ArtistCard {
        id: uri(v)?.to_string(),
        name: s(v, "/profile/name")?,
        cover: image(&v["visuals"]["avatarImage"], 300),
        subscribers: v.pointer("/stats/followers").and_then(Value::as_u64),
    })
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
    ShelfItem {
        kind: "artist".into(),
        id: a.id.clone(),
        title: a.name.clone(),
        cover: a.cover.clone(),
        ..Default::default()
    }
}

/// Any entity (song, album, playlist, artist) as a shelf item.
fn any_item(v: &Value) -> Option<ShelfItem> {
    let d = unwrap(v);
    match kind(d) {
        "Track" => track(d, None).map(|t| track_item(&t)),
        "Album" => album_card(d).map(|c| card_item("album", &c)),
        "Playlist" => playlist_card(d).map(|c| card_item("playlist", &c)),
        "Artist" => artist_card(d).map(|a| artist_item(&a)),
        _ => None,
    }
}

fn dedup(tracks: Vec<Track>) -> Vec<Track> {
    let mut seen = std::collections::HashSet::new();
    tracks.into_iter().filter(|t| seen.insert(t.id.clone())).collect()
}

/// The account's name, picture and username.
pub(super) async fn me() -> Result<AccountInfo> {
    let v = query("profileAttributes", json!({})).await?;
    let p = &v["me"]["profile"];
    Ok(AccountInfo {
        name: s(p, "/name").or_else(|| s(p, "/username")).unwrap_or_else(|| "Spotify".into()),
        photo: image(&p["avatar"], 64),
        handle: s(p, "/username"),
        page_id: None,
    })
}

async fn search(term: &str, limit: usize) -> Result<Value> {
    let v = query(
        "searchDesktop",
        json!({
            "searchTerm": term, "offset": 0, "limit": limit, "numberOfTopResults": 5,
            "includeAudiobooks": false, "includeArtistHasConcertsField": false, "includePreReleases": false,
            "includeLocalConcertsField": false, "includeAuthors": false, "includeEpisodeContentRatingsV2": false,
        }),
    )
    .await?;
    Ok(v["searchV2"].clone())
}

pub async fn search_tracks(term: &str) -> Result<Vec<Track>> {
    let v = search(term, 30).await?;
    Ok(arr(&v, "/tracksV2/items").iter().filter_map(|i| track(&i["item"], None)).collect())
}

pub async fn search_all(term: &str) -> Result<SearchResults> {
    let v = search(term, 20).await?;
    let songs: Vec<Track> = arr(&v, "/tracksV2/items").iter().filter_map(|i| track(&i["item"], None)).collect();
    let albums = arr(&v, "/albumsV2/items").iter().filter_map(album_card).collect();
    let artists: Vec<ArtistCard> = arr(&v, "/artists/items").iter().filter_map(artist_card).collect();
    let playlists = arr(&v, "/playlists/items").iter().filter_map(playlist_card).collect();
    // An artist named like the query (as the Spotify app shows it), else
    // Spotify's own top result, else the first song.
    let wanted = term.trim().to_lowercase();
    let top = artists
        .iter()
        .find(|a| a.name.to_lowercase() == wanted)
        .map(artist_item)
        .or_else(|| arr(&v, "/topResultsV2/itemsV2").iter().find_map(|i| any_item(&i["item"])))
        .or_else(|| songs.first().map(track_item));
    Ok(SearchResults {
        query: term.to_string(),
        top,
        songs,
        albums,
        artists,
        playlists,
        ..Default::default()
    })
}

pub async fn album(id: &str) -> Result<Collection> {
    let mut offset = 0;
    let mut tracks = Vec::new();
    let mut head = Value::Null;
    loop {
        let v = query("getAlbum", json!({"uri": id, "locale": "", "offset": offset, "limit": PAGE})).await?;
        let a = v["albumUnion"].clone();
        if kind(&a) != "Album" {
            bail!("{}", s(&a, "/message").unwrap_or_else(|| "This album isn't on Spotify".into()));
        }
        let name = s(&a, "/name").unwrap_or_default();
        let cover = image(&a["coverArt"], 300);
        let page = arr(&a, "/tracksV2/items");
        let n = page.len();
        tracks.extend(page.iter().filter_map(|i| track(&i["track"], Some((&name, id, cover.clone())))));
        offset += n;
        let total = a.pointer("/tracksV2/totalCount").and_then(Value::as_u64).unwrap_or(0) as usize;
        if head.is_null() {
            head = a;
        }
        if n == 0 || offset >= total || offset >= MAX_ITEMS {
            break;
        }
    }
    let a = head;
    let (artists, artist_ids) = artists_of(&a);
    let label = arr(&a, "/copyright/items").iter().find_map(|c| s(c, "/text"));
    let related = arr(&a, "/moreAlbumsByArtist/items")
        .iter()
        .flat_map(|x| arr(x, "/discography/popularReleasesAlbums/items"))
        .filter_map(album_card)
        .filter(|c| c.id != id)
        .collect();
    Ok(Collection {
        kind: "album".into(),
        id: id.to_string(),
        playlist_id: None,
        name: s(&a, "/name").unwrap_or_default(),
        cover: image(&a["coverArt"], 640),
        artists,
        artist_ids,
        author: None,
        year: s(&a, "/date/isoString").and_then(|d| d.get(..4)?.parse().ok()),
        description: label,
        track_count: Some(tracks.len() as u64),
        album_type: album_type(a["type"].as_str()),
        tracks,
        related,
        owned: false,
        saved: a["saved"].as_bool().unwrap_or(false),
    })
}

async fn liked() -> Result<Vec<Track>> {
    let mut out = Vec::new();
    let mut offset = 0;
    loop {
        let v = query("fetchLibraryTracks", json!({"offset": offset, "limit": PAGE})).await?;
        let page = arr(&v, "/me/library/tracks/items");
        let n = page.len();
        out.extend(page.iter().filter_map(|i| track(&i["track"], None)));
        offset += n;
        let total = v.pointer("/me/library/tracks/totalCount").and_then(Value::as_u64).unwrap_or(0) as usize;
        if n == 0 || offset >= total || offset >= MAX_LIKED {
            break;
        }
    }
    Ok(out)
}

/// A playlist's header and every item (with its `uid`, which removing needs).
async fn playlist_raw(id: &str) -> Result<(Value, Vec<Value>)> {
    let mut items = Vec::new();
    let mut head = Value::Null;
    let mut offset = 0;
    loop {
        let v = query(
            "fetchPlaylist",
            json!({"uri": id, "offset": offset, "limit": PAGE, "enableWatchFeedEntrypoint": false, "includeEpisodeContentRatingsV2": false}),
        )
        .await?;
        let p = v["playlistV2"].clone();
        if kind(&p) != "Playlist" {
            bail!("{}", s(&p, "/message").unwrap_or_else(|| "This playlist isn't on Spotify".into()));
        }
        let page = arr(&p, "/content/items").to_vec();
        let n = page.len();
        items.extend(page);
        offset += n;
        let total = p.pointer("/content/totalCount").and_then(Value::as_u64).unwrap_or(0) as usize;
        if head.is_null() {
            head = p;
        }
        if n == 0 || offset >= total || offset >= MAX_ITEMS {
            break;
        }
    }
    Ok((head, items))
}

pub async fn playlist(id: &str) -> Result<Collection> {
    if id == LIKED || matches!(id, "LM" | "VLLM") {
        let tracks = liked().await?;
        return Ok(Collection {
            kind: "playlist".into(),
            // Tarn's id for the liked list, whatever the source.
            id: "LM".into(),
            playlist_id: Some("LM".into()),
            name: "Liked Songs".into(),
            cover: tracks.first().and_then(|t| t.cover.clone()),
            track_count: Some(tracks.len() as u64),
            tracks,
            owned: true,
            saved: true,
            ..Default::default()
        });
    }
    let (p, items) = playlist_raw(id).await?;
    let tracks: Vec<Track> = items.iter().filter_map(|i| track(&i["itemV2"], None)).collect();
    let me = account::account_info().and_then(|a| a.handle);
    let owner = s(&p, "/ownerV2/data/username");
    let owned = me.is_some() && me == owner;
    Ok(Collection {
        kind: "playlist".into(),
        id: id.to_string(),
        playlist_id: Some(id.to_string()),
        name: s(&p, "/name").unwrap_or_default(),
        cover: arr(&p, "/images/items").first().and_then(|i| image(i, 640)),
        artists: Vec::new(),
        artist_ids: Vec::new(),
        author: s(&p, "/ownerV2/data/name"),
        year: None,
        description: s(&p, "/description").map(|d| html_text(&d)),
        track_count: Some(tracks.len() as u64),
        album_type: None,
        tracks,
        related: Vec::new(),
        owned,
        saved: owned || p["following"].as_bool().unwrap_or(false),
    })
}

/// Playlist descriptions come with HTML links and entities.
fn html_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&").replace("&quot;", "\"").replace("&#x27;", "'").replace("&#39;", "'").replace("&lt;", "<").replace("&gt;", ">")
}

pub async fn artist(id: &str) -> Result<ArtistPage> {
    let v = query("queryArtistOverview", json!({"uri": id, "locale": "", "preReleaseV2": false, "includeMusicVideoPreviews": false})).await?;
    let a = &v["artistUnion"];
    if kind(a) != "Artist" {
        bail!("{}", s(a, "/message").unwrap_or_else(|| "This artist isn't on Spotify".into()));
    }
    let releases = |k: &str| -> Vec<PlaylistCard> {
        arr(a, &format!("/discography/{k}/items")).iter().filter_map(|r| arr(r, "/releases/items").first()).filter_map(album_card).collect()
    };
    let mut albums = releases("albums");
    albums.extend(releases("compilations"));
    let header = a.pointer("/headerImage/data/sources").and_then(Value::as_array).and_then(|l| l.first()).and_then(|i| i["url"].as_str()).map(str::to_string);
    let bio = s(a, "/profile/biography/text").map(|b| html_text(&b));
    let mut tracks: Vec<Track> = arr(a, "/discography/topTracks/items").iter().filter_map(|t| track(&t["track"], None)).collect();
    if tracks.is_empty() {
        tracks = super::meta::top_tracks(id).await.unwrap_or_default();
    }
    Ok(ArtistPage {
        id: id.to_string(),
        name: s(a, "/profile/name").unwrap_or_default(),
        header: header.or_else(|| image(&a["visuals"]["avatarImage"], 640)),
        cover: image(&a["visuals"]["avatarImage"], 300),
        description: bio,
        subscribers: a.pointer("/stats/followers").and_then(Value::as_u64),
        tracks,
        albums,
        singles: releases("singles"),
        playlists: arr(a, "/relatedContent/featuringV2/items").iter().filter_map(playlist_card).collect(),
        similar: arr(a, "/relatedContent/relatedArtists/items").iter().filter_map(artist_card).collect(),
        subscribed: a["saved"].as_bool().unwrap_or(false),
        ..Default::default()
    })
}

/// Everything in Your Library (playlists, albums, artists), folders opened.
async fn library_items() -> Result<Vec<Value>> {
    let mut out = Vec::new();
    let mut offset = 0;
    loop {
        let v = query(
            "libraryV3",
            json!({
                "filters": [], "order": null, "textFilter": null, "features": ["LIKED_SONGS", "YOUR_EPISODES_V2"],
                "limit": PAGE, "offset": offset, "flatten": true, "expandedFolders": [], "folderUri": null,
                "includeFoldersWhenFlattening": false,
            }),
        )
        .await?;
        let page = arr(&v, "/me/libraryV3/items");
        let n = page.len();
        out.extend(page.iter().map(|i| i["item"].clone()));
        offset += n;
        let total = v.pointer("/me/libraryV3/totalCount").and_then(Value::as_u64).unwrap_or(0) as usize;
        if n == 0 || offset >= total || offset >= 5000 {
            break;
        }
    }
    Ok(out)
}

pub async fn library(lite: bool) -> Result<Library> {
    let account = account::account_info();
    let items = library_items().await?;
    let mut playlists: Vec<PlaylistCard> = items.iter().filter_map(playlist_card).collect();
    // Liked Songs first, as Tarn's own "LM" entry (like YouTube's Liked Music).
    let liked_count = items.iter().map(unwrap).find(|d| kind(d) == "PseudoPlaylist" && uri(d).is_some_and(|u| u.ends_with(":collection:tracks"))).and_then(|d| d["count"].as_u64());
    playlists.insert(
        0,
        PlaylistCard {
            id: "LM".into(),
            name: "Liked Songs".into(),
            track_count: liked_count,
            ..Default::default()
        },
    );
    if lite {
        return Ok(Library {
            signed_in: true,
            account,
            playlists,
            ..Default::default()
        });
    }
    let albums = items.iter().filter_map(album_card).collect();
    let artists = items.iter().filter_map(artist_card).collect();
    let (liked, recents) = tokio::join!(liked(), history());
    Ok(Library {
        signed_in: true,
        mock: false,
        account,
        playlists,
        liked: liked?,
        albums,
        artists,
        recents: recents.unwrap_or_default(),
    })
}

/// Songs played lately on Spotify, newest first (the last song of each
/// recently played album or playlist, as Spotify keeps them).
pub async fn history() -> Result<Vec<Track>> {
    let session = account::session().await?;
    let u = session.username();
    let bytes = session
        .spclient()
        .request_as_json(&Method::GET, &format!("/recently-played/v3/user/{u}/recently-played?format=json&offset=0&limit=50&filter=default"), None, None)
        .await
        .map_err(|e| anyhow!("{e}"))?;
    let v: Value = serde_json::from_slice(&bytes)?;
    let mut ids: Vec<String> = arr(&v, "/playContexts").iter().filter_map(|c| s(c, "/lastPlayedTrackUri")).filter(|u| u.starts_with("spotify:track:")).collect();
    let mut seen = std::collections::HashSet::new();
    ids.retain(|i| seen.insert(i.clone()));
    tracks_by_id(&ids).await
}

/// Home as Spotify shows it: its own shelves (made for you, recently played,
/// mixes, recommendations), without podcasts and audiobooks.
pub async fn home() -> Result<Home> {
    let tz = iana_time_zone().unwrap_or_else(|| "UTC".into());
    let v = query(
        "home",
        json!({
            "homeEndUserIntegration": "INTEGRATION_WEB_PLAYER", "timeZone": tz, "sp_t": "", "facet": "",
            "sectionItemsLimit": 20, "includeHomeChapterVideoCards": false, "includeEpisodeContentRatingsV2": false,
        }),
    )
    .await?;
    let mut shelves = Vec::new();
    let mut more = Vec::new();
    for sec in arr(&v, "/home/sectionContainer/sections/items") {
        let d = &sec["data"];
        let items: Vec<ShelfItem> = arr(sec, "/sectionItems/items").iter().filter_map(|i| any_item(&i["content"])).collect();
        if items.is_empty() {
            continue;
        }
        let title = s(d, "/title/transformedLabel").or_else(|| s(d, "/title/text"));
        match (kind(d), title) {
            // One-card "For fans of …" sections: gathered into one shelf.
            ("HomeFeedBaselineSectionData", _) => more.extend(items),
            ("HomeShortsSectionData", _) => shelves.push(shelf("Jump back in", items)),
            (_, Some(t)) => shelves.push(shelf(&t, items)),
            _ => {}
        }
    }
    if !more.is_empty() {
        let mut seen = std::collections::HashSet::new();
        more.retain(|i| seen.insert(i.id.clone()));
        shelves.push(shelf("More for you", more));
    }
    Ok(Home {
        chips: Vec::new(),
        shelves,
        continuation: None,
        signed_in: true,
    })
}

fn shelf(title: &str, items: Vec<ShelfItem>) -> Shelf {
    let kinds: std::collections::HashSet<&str> = items.iter().map(|i| i.kind.as_str()).collect();
    let kind = if kinds.len() == 1 {
        match *kinds.iter().next().unwrap() {
            "track" => "tracks",
            "album" => "albums",
            "artist" => "artists",
            _ => "playlists",
        }
    } else {
        "mixed"
    };
    Shelf {
        id: None,
        title: title.into(),
        subtitle: None,
        kind: kind.into(),
        items,
        continuation: None,
    }
}

/// This computer's time zone name, for Home's greeting and mixes.
fn iana_time_zone() -> Option<String> {
    if let Ok(tz) = std::env::var("TZ") {
        if tz.contains('/') {
            return Some(tz.trim_start_matches(':').to_string());
        }
    }
    let link = std::fs::read_link("/etc/localtime").ok()?;
    let p = link.to_string_lossy();
    p.split_once("zoneinfo/").map(|(_, z)| z.to_string())
}

/// Add to or remove from Your Library: liked songs, albums, playlists, artists.
async fn save(uris: &[String], on: bool) -> Result<()> {
    let op = if on { "addToLibrary" } else { "removeFromLibrary" };
    query(op, json!({"libraryItemUris": uris, "interactionId": null})).await.map(|_| ())
}

/// Like or unlike a song ("like" / "removelike"; Spotify has no dislike).
pub async fn like(id: &str, action: &str) -> Result<LikeState> {
    save(&[id.to_string()], action == "like").await?;
    Ok(LikeState { liked: action == "like", disliked: false })
}

/// Save or remove an album, follow or unfollow a playlist or an artist.
pub async fn library_save(id: &str, on: bool) -> Result<()> {
    if !matches!(id.split(':').nth(1), Some("album" | "playlist" | "artist")) {
        bail!("Can't save this to your Spotify library");
    }
    save(&[id.to_string()], on).await
}

/// Add songs to the end of a playlist.
pub async fn playlist_add(playlist: &str, tracks: &[String]) -> Result<()> {
    let uris: Vec<&String> = tracks.iter().filter(|t| t.starts_with("spotify:track:")).collect();
    if uris.is_empty() {
        bail!("Only Spotify songs can go in a Spotify playlist");
    }
    for chunk in uris.chunks(100) {
        query(
            "addToPlaylist",
            json!({"playlistUri": playlist, "playlistItemUris": chunk, "newPosition": {"moveType": "BOTTOM_OF_PLAYLIST", "fromUid": null}, "interactionId": null}),
        )
        .await?;
    }
    Ok(())
}

/// Take songs out of a playlist (every copy of each).
pub async fn playlist_remove(playlist: &str, tracks: &[String]) -> Result<usize> {
    let (_, items) = playlist_raw(playlist).await?;
    let uids: Vec<String> = items
        .iter()
        .filter(|i| i.pointer("/itemV2/data/uri").and_then(Value::as_str).is_some_and(|u| tracks.iter().any(|t| t == u)))
        .filter_map(|i| s(i, "/uid"))
        .collect();
    for chunk in uids.chunks(100) {
        query("removeFromPlaylist", json!({"playlistUri": playlist, "uids": chunk})).await?;
    }
    Ok(uids.len())
}

/// Whether a playlist is public: "PUBLIC" or "PRIVATE" (unknown when the Web
/// API is busy).
pub async fn playlist_privacy(playlist: &str) -> Result<Option<String>> {
    Ok(get(&format!("/playlists/{}?fields=public", bare(playlist)))
        .await
        .ok()
        .and_then(|v| v["public"].as_bool())
        .map(|p| if p { "PUBLIC" } else { "PRIVATE" }.to_string()))
}

async fn get(url: &str) -> Result<Value> {
    call(Method::GET, url, None).await
}

fn q(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// Songs by id, in the order given (through the session: the Web API no
/// longer gives songs in bulk to apps in development mode).
async fn tracks_by_id(ids: &[String]) -> Result<Vec<Track>> {
    super::meta::tracks(ids).await
}

/// Every `spotify:track:` URI in a JSON answer, in order.
fn track_uris(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) if s.starts_with("spotify:track:") => out.push(s.clone()),
        Value::Array(a) => a.iter().for_each(|x| track_uris(x, out)),
        Value::Object(o) => o.values().for_each(|x| track_uris(x, out)),
        _ => {}
    }
}

/// A song's radio: Spotify's own station for it (as its autoplay uses), else
/// its "inspired by" mix, with the seed first.
pub async fn radio(id: &str) -> Result<Vec<Track>> {
    let session = account::session().await?;
    let uri = librespot_core::SpotifyUri::from_uri(id).map_err(|_| anyhow!("Not a Spotify song: {id}"))?;
    let mut uris = Vec::new();
    if let Ok(bytes) = session.spclient().get_apollo_station("stations", id, Some(50), Vec::new(), true).await {
        if let Ok(v) = serde_json::from_slice::<Value>(&bytes) {
            track_uris(&v, &mut uris);
        }
    }
    if uris.len() < 5 {
        if let Ok(bytes) = session.spclient().get_radio_for_track(&uri).await {
            if let Some(pl) = serde_json::from_slice::<Value>(&bytes)
                .ok()
                .and_then(|v| v.pointer("/mediaItems/0/uri").and_then(Value::as_str).map(str::to_string))
            {
                if let Ok(c) = playlist(&pl).await {
                    return Ok(seed_first(id, c.tracks));
                }
            }
        }
    }
    if uris.is_empty() {
        bail!("No radio for this song");
    }
    let mut seen = std::collections::HashSet::new();
    uris.retain(|u| seen.insert(u.clone()));
    uris.truncate(100);
    Ok(seed_first(id, tracks_by_id(&uris).await?))
}

fn seed_first(id: &str, mut tracks: Vec<Track>) -> Vec<Track> {
    if let Some(i) = tracks.iter().position(|t| t.id == id) {
        let t = tracks.remove(i);
        tracks.insert(0, t);
    }
    dedup(tracks)
}

/// "Up next"-style related songs (the radio without the seed).
pub async fn related(id: &str) -> Result<Related> {
    let mut tracks = radio(id).await?;
    tracks.retain(|t| t.id != id);
    Ok(Related { tracks, ..Default::default() })
}

/// The song's lyrics as Spotify shows them, timed by line when it has that.
pub async fn lyrics(id: &str) -> Result<Lyrics> {
    let session = account::session().await?;
    let track = librespot_core::SpotifyId::from_base62(bare(id)).map_err(|_| anyhow!("Not a Spotify song: {id}"))?;
    let bytes = session.spclient().get_lyrics(&track).await.map_err(|e| anyhow!("{e}"))?;
    let v: Value = serde_json::from_slice(&bytes)?;
    let l = &v["lyrics"];
    let synced = l["syncType"].as_str() == Some("LINE_SYNCED");
    let lines: Vec<LyricLine> = l["lines"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|x| LyricLine {
            text: x["words"].as_str().unwrap_or_default().replace('♪', "").trim().to_string(),
            start_ms: if synced { x["startTimeMs"].as_str().and_then(|s| s.parse().ok()) } else { None },
        })
        .collect();
    if lines.iter().all(|x| x.text.is_empty()) {
        bail!("No lyrics");
    }
    let provider = l["providerDisplayName"].as_str().or(l["provider"].as_str()).unwrap_or("Spotify");
    Ok(Lyrics {
        source: Some(format!("Spotify · {provider}")),
        lines,
        synced,
        generated: None,
    })
}

/// Make a playlist on the account; returns its id.
pub async fn playlist_create(title: &str, description: Option<&str>, privacy: Option<&str>) -> Result<String> {
    let mut body = serde_json::json!({ "name": title, "public": privacy == Some("PUBLIC") });
    if let Some(d) = description.filter(|d| !d.is_empty()) {
        body["description"] = d.into();
    }
    let v = match call(Method::POST, "/me/playlists", Some(body.clone())).await {
        Ok(v) => v,
        Err(e) => match account::account_info().and_then(|a| a.handle) {
            Some(me) => call(Method::POST, &format!("/users/{}/playlists", q(&me)), Some(body)).await?,
            None => return Err(e),
        },
    };
    let id = v["id"].as_str().ok_or_else(|| anyhow!("Spotify didn't make the playlist"))?;
    Ok(sid("playlist", id))
}

/// Change a playlist's name, description or who can see it ("PUBLIC" or
/// anything else for private).
pub async fn playlist_edit(playlist: &str, name: Option<&str>, description: Option<&str>, privacy: Option<&str>) -> Result<()> {
    let mut body = serde_json::Map::new();
    if let Some(n) = name {
        body.insert("name".into(), n.into());
    }
    if let Some(d) = description {
        body.insert("description".into(), d.into());
    }
    if let Some(p) = privacy {
        body.insert("public".into(), (p == "PUBLIC").into());
    }
    call(Method::PUT, &format!("/playlists/{}", bare(playlist)), Some(Value::Object(body))).await.map(|_| ())
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_track() {
        let v = json!({"__typename": "TrackResponseWrapper", "data": {
            "__typename": "Track", "uri": "spotify:track:abc", "name": "Song", "duration": {"totalMilliseconds": 201500},
            "artists": {"items": [{"uri": "spotify:artist:a1", "profile": {"name": "One"}}, {"uri": "spotify:artist:a2", "profile": {"name": "Two"}}]},
            "albumOfTrack": {"uri": "spotify:album:al", "name": "Record", "coverArt": {"sources": [
                {"url": "big", "width": 640}, {"url": "mid", "width": 300}, {"url": "small", "width": 64}
            ]}}
        }});
        let t = track(&v, None).unwrap();
        assert_eq!(t.id, "spotify:track:abc");
        assert_eq!(t.artists, ["One", "Two"]);
        assert_eq!(t.artist_ids, ["spotify:artist:a1", "spotify:artist:a2"]);
        assert_eq!(t.album_id.as_deref(), Some("spotify:album:al"));
        assert_eq!(t.duration, Some(201));
        assert_eq!(t.cover.as_deref(), Some("mid"));
        // Episodes are not songs.
        assert!(track(&json!({"__typename": "Episode", "uri": "spotify:episode:e", "name": "x"}), None).is_none());
    }

    #[test]
    fn album_tracks_take_the_album() {
        let v = json!({"uri": "spotify:track:t", "name": "Song", "duration": {"totalMilliseconds": 1000}, "artists": {"items": []}});
        let t = track(&v, Some(("Record", "spotify:album:al", Some("c".into())))).unwrap();
        assert_eq!(t.album.as_deref(), Some("Record"));
        assert_eq!(t.cover.as_deref(), Some("c"));
    }

    #[test]
    fn picks_covers_without_sizes() {
        let v = json!({"sources": [{"url": "https://i.scdn.co/image/ab67616d00001e02x"}, {"url": "https://i.scdn.co/image/ab67616d00004851x"}, {"url": "https://i.scdn.co/image/ab67616d0000b273x"}]});
        assert!(image(&v, 300).unwrap().contains("1e02"));
        assert!(image(&v, 640).unwrap().contains("b273"));
    }

    #[test]
    fn finds_track_uris_anywhere() {
        let v = json!({"tracks": [{"uri": "spotify:track:1"}, {"uri": "spotify:artist:x"}], "x": {"y": ["spotify:track:2"]}});
        let mut out = Vec::new();
        track_uris(&v, &mut out);
        assert_eq!(out, ["spotify:track:1", "spotify:track:2"]);
    }

    #[test]
    fn cleans_descriptions() {
        assert_eq!(html_text(r#"Best of <a href="x">Pop</a> &amp; more"#), "Best of Pop & more");
    }
}
