use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use rustypipe::client::{ClientType, RustyPipe};
use rustypipe::model::{
    AlbumItem, AlbumType, ArtistItem, AudioCodec, AudioFormat, MusicItem, MusicPlaylistItem,
    Thumbnail, TrackItem, TrackType,
};
use rustypipe::model::richtext::ToPlaintext;
use serde_json::Value;
use tokio::process::Command;

use crate::auth;
use crate::innertube::{self, InnerTube};
use crate::local_files;
use crate::spotify;
use crate::player_client::{PlayerHub, ResolveCache};
use crate::models::{
    AccountInfo, ArtistCard, ArtistPage, Collection, Explore, GenrePage, Home, Library, LikeState,
    Lyrics, PlaylistCard, Related, SearchResults, Settings, Shelf, ShelfItem, Track,
};

const STREAM_TTL: Duration = Duration::from_secs(5 * 60 * 60);

struct CachedStream {
    stream: Stream,
    at: Instant,
}

pub struct Ytm {
    rp: RustyPipe,
    http: reqwest::Client,
    lang: Mutex<String>,
    country: Mutex<String>,
    quality: Mutex<String>,
    cookie: Mutex<Option<String>>,
    /// Set when rotated cookies were merged but not yet written to the store.
    cookie_dirty: std::sync::atomic::AtomicBool,
    page_id: Mutex<Option<String>>,
    /// account() ran for the current cookie, so page_id is settled.
    account_known: std::sync::atomic::AtomicBool,
    cookies_file: PathBuf,
    streams: Mutex<std::collections::HashMap<String, CachedStream>>,
    bodies: Mutex<std::collections::HashMap<String, std::sync::Arc<crate::decode::GrowingBody>>>,
    pub cache: std::sync::Arc<crate::cache::AudioCache>,
    radio: Mutex<Option<rustypipe::model::paginator::Paginator<TrackItem>>>,
    players: std::sync::Arc<PlayerHub>,
    resolve_disk: ResolveCache,
    /// Titles of auto mixes seen on Home, so opening one keeps its name.
    mix_titles: Mutex<std::collections::HashMap<String, String>>,
    /// Offline mode (user toggle or no network): only cached audio plays.
    offline: std::sync::atomic::AtomicBool,
}

impl Ytm {
    pub fn new() -> Result<Self> {
        let dir = cache_dir();
        std::fs::create_dir_all(&dir).ok();
        let data = dirs::data_dir()
            .or_else(|| dirs::home_dir().map(|h| h.join(".local/share")))
            .unwrap_or_else(|| PathBuf::from("."))
            .join("tarn");
        std::fs::create_dir_all(&data).ok();
        let cookies_file = data.join("yt-cookies.txt");
        let rp = RustyPipe::builder()
            .storage_dir(&dir)
            // Every request goes past the reporter, so its size can be counted.
            .report()
            .reporter(Box::new(CountingReporter(rustypipe::report::FileReporter::new(dir.join("rustypipe_reports")))))
            .build()
            .map_err(|e| anyhow!("rustypipe init: {e}"))?;
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .user_agent(user_agent())
            .build()?;
        Ok(Self {
            rp,
            http,
            lang: Mutex::new("en".into()),
            country: Mutex::new("US".into()),
            quality: Mutex::new("high".into()),
            cookie: Mutex::new(None),
            cookie_dirty: std::sync::atomic::AtomicBool::new(false),
            page_id: Mutex::new(None),
            account_known: std::sync::atomic::AtomicBool::new(false),
            cookies_file,
            streams: Mutex::new(std::collections::HashMap::new()),
            bodies: Mutex::new(std::collections::HashMap::new()),
            cache: std::sync::Arc::new(crate::cache::AudioCache::open()),
            radio: Mutex::new(None),
            players: std::sync::Arc::new(PlayerHub::new()?),
            resolve_disk: ResolveCache::open(),
            mix_titles: Mutex::new(std::collections::HashMap::new()),
            offline: std::sync::atomic::AtomicBool::new(false),
        })
    }

    pub fn set_offline(&self, on: bool) {
        self.offline.store(on, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn is_offline(&self) -> bool {
        self.offline.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn apply_settings(&self, s: &Settings) {
        *self.lang.lock().unwrap() = s.language.clone();
        *self.country.lock().unwrap() = s.region.clone();
        *self.quality.lock().unwrap() = s.quality.clone();
        self.cache.set_max_mb(s.cache_max_mb);
        let was = crate::spotify::chosen();
        crate::spotify::set_source(&s.music_source);
        #[cfg(feature = "spotify")]
        crate::spotify::soloist::configure(&s.soloist_key);
        static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if was != crate::spotify::chosen() || !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            crate::diag::log(format!(
                "music source: {}",
                if crate::spotify::active() { "Spotify" } else if crate::spotify::chosen() { "Spotify (not signed in: YouTube Music until you sign in)" } else { "YouTube Music" }
            ));
        }
    }

    pub fn prewarm_players(&self) {
        let players = self.players.clone();
        tauri::async_runtime::spawn(async move {
            players.prewarm().await;
        });
    }

    pub fn cookies_file(&self) -> &PathBuf {
        &self.cookies_file
    }

    pub fn cookie_header(&self) -> Option<String> {
        self.harvest_cookies();
        self.cookie.lock().unwrap().clone()
    }

    /// Rotated header not yet persisted, if any. Any caller of
    /// `harvest_cookies` may have merged it, so this checks the dirty flag
    /// instead of relying on the merge result.
    pub fn take_rotated_header(&self) -> Option<String> {
        self.harvest_cookies();
        if !self
            .cookie_dirty
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            return None;
        }
        self.cookie.lock().unwrap().clone()
    }

    /// Apply any Set-Cookie values InnerTube captured (SIDCC rotation).
    /// Returns the new header when it changed, so the caller can persist it.
    pub fn harvest_cookies(&self) -> Option<String> {
        let lines = crate::auth::take_set_cookies();
        if lines.is_empty() {
            return None;
        }
        let mut g = self.cookie.lock().unwrap();
        let h = g.as_mut()?;
        let before = h.clone();
        for line in &lines {
            *h = crate::auth::merge_set_cookie(h, line);
        }
        if *h != before {
            let names: Vec<_> = lines
                .iter()
                .filter_map(|l| l.split('=').next())
                .collect();
            crate::diag::log(format!("cookies rotated: {names:?}"));
            let header = h.clone();
            drop(g);
            // Keep yt-dlp's Netscape jar and the player hub in sync with
            // rotated SIDCC / PSIDTS, otherwise age-restricted resolves
            // keep using a stale session.
            let netscape = auth::netscape_from_header(&header);
            if let Err(e) = auth::write_netscape_file(&self.cookies_file, &netscape) {
                eprintln!("cookies netscape refresh: {e}");
            }
            self.players.set_account_cookie(Some(header.clone()));
            self.cookie_dirty
                .store(true, std::sync::atomic::Ordering::SeqCst);
            Some(header)
        } else {
            None
        }
    }

    pub async fn set_cookie_header(&self, header: Option<String>) -> Result<()> {
        match &header {
            Some(h) if !h.is_empty() => {
                let netscape = auth::netscape_from_header(h);
                auth::write_netscape_file(&self.cookies_file, &netscape)?;
                // rustypipe may write cache; never log the header.
                if let Err(e) = self.rp.user_auth_set_cookie(h.clone()).await {
                    eprintln!("rustypipe cookie: {e}");
                }
                // Tighten rustypipe cache files if they appeared.
                tighten_cache(&cache_dir());
                *self.cookie.lock().unwrap() = Some(h.clone());
                self.account_known.store(false, std::sync::atomic::Ordering::SeqCst);
                self.players.set_account_cookie(Some(h.clone()));
            }
            _ => {
                let _ = self.rp.user_auth_remove_cookie().await;
                auth::remove_file_quiet(&self.cookies_file);
                *self.cookie.lock().unwrap() = None;
                *self.page_id.lock().unwrap() = None;
                self.account_known.store(false, std::sync::atomic::Ordering::SeqCst);
                self.players.set_account_cookie(None);
            }
        }
        Ok(())
    }

    /// Song <-> music video pair for the fullscreen video background.
    pub async fn counterpart(
        &self,
        video_id: &str,
    ) -> Result<Option<(String, Vec<crate::bgvideo::VideoSeg>)>> {
        local_files::youtube_only(video_id)?;
        self.it().counterpart(video_id).await
    }

    /// The music video of a song YouTube links none to, found by searching
    /// YouTube Music's videos for its title and artist.
    pub async fn find_music_video(
        &self,
        title: &str,
        artists: &[String],
        duration: Option<u32>,
    ) -> Option<String> {
        let artist = artists.first().map(|a| a.trim()).unwrap_or("");
        let q = format!("{artist} {title}").trim().to_string();
        let res = match self.rp.query().music_search_videos(&q).await {
            Ok(r) => r,
            Err(e) => {
                crate::diag::log(format!("bg video search '{q}': {e}"));
                return None;
            }
        };
        let cands: Vec<(String, String, Vec<String>, Option<u32>)> = res
            .items
            .items
            .iter()
            .take(10)
            .map(|t| {
                (
                    t.id.clone(),
                    t.name.clone(),
                    t.artists.iter().map(|a| a.name.clone()).collect(),
                    t.duration,
                )
            })
            .collect();
        pick_music_video(title, artists, duration, &cands)
    }

    pub fn player_hub(&self) -> &PlayerHub {
        &self.players
    }

    fn it(&self) -> InnerTube {
        let cookie = self.cookie_header();
        let (lang, region) = self.request_locale(cookie.as_deref());
        InnerTube::new(self.http.clone(), cookie, lang, region)
            .with_page_id(self.page_id.lock().unwrap().clone())
    }

    /// Prefer the account's PREF hl/gl when settings are still the en/US default,
    /// so a signed-in Home matches music.youtube.com for that account.
    fn request_locale(&self, cookie: Option<&str>) -> (String, String) {
        let lang = self.lang.lock().unwrap().clone();
        let region = self.country.lock().unwrap().clone();
        let defaulted = lang == "en" && region.eq_ignore_ascii_case("US");
        if defaulted {
            if let Some(c) = cookie {
                if let Some((hl, gl)) = auth::locale_from_pref(c) {
                    crate::diag::log(format!(
                        "innertube locale from PREF: hl={hl} gl={gl} (settings were {lang}/{region})"
                    ));
                    return (hl, gl);
                }
            }
        }
        (lang, region)
    }

    fn quality(&self) -> String {
        self.quality.lock().unwrap().clone()
    }

    pub async fn search_tracks(&self, query: &str) -> Result<Vec<Track>> {
        if spotify::active() && !query.trim().is_empty() {
            return spotify::search_tracks(query.trim()).await;
        }
        self.search_tracks_yt(query).await
    }

    /// Song search on YouTube Music, whatever the source.
    async fn search_tracks_yt(&self, query: &str) -> Result<Vec<Track>> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        match self.rp.query().music_search_tracks(q).await {
            Ok(res) => {
                let tracks: Vec<Track> = res.items.items.iter().map(track_from).collect();
                if tracks.is_empty() {
                    let vids = self.rp.query().music_search_videos(q).await;
                    if let Ok(v) = vids {
                        return Ok(v.items.items.iter().map(track_from).collect());
                    }
                }
                Ok(tracks)
            }
            Err(e) => {
                eprintln!("rustypipe search failed: {e}");
                search_ytdlp(q).await
            }
        }
    }

    pub async fn search_suggestions(&self, query: &str) -> Result<Vec<String>> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        match self.rp.query().music_search_suggestion(q).await {
            Ok(s) => Ok(s.terms.into_iter().take(8).collect()),
            Err(_) => Ok(Vec::new()),
        }
    }

    pub async fn search_all(&self, query: &str) -> Result<SearchResults> {
        if spotify::active() && !query.trim().is_empty() {
            return spotify::search_all(query.trim()).await;
        }
        let q = query.trim().to_string();
        if q.is_empty() {
            return Ok(SearchResults::default());
        }
        let q_main = self.rp.query();
        let q_songs = self.rp.query();
        let q_videos = self.rp.query();
        let q_albums = self.rp.query();
        let q_artists = self.rp.query();
        let q_pl = self.rp.query();
        let q_comm = self.rp.query();
        let it = self.it();
        let (main, songs, videos, albums, artists, playlists, community, pods) = tokio::join!(
            q_main.music_search_main(&q),
            q_songs.music_search_tracks(&q),
            q_videos.music_search_videos(&q),
            q_albums.music_search_albums(&q),
            q_artists.music_search_artists(&q),
            q_pl.music_search_playlists(&q, false),
            q_comm.music_search_playlists(&q, true),
            it.search_podcasts(&q),
        );
        // Podcasts live on their own tab: a search for music never gets an
        // episode or a show as its top result, or among songs and videos.
        let podcasty = |i: &MusicItem| match i {
            MusicItem::Track(t) => matches!(t.track_type, TrackType::Episode),
            MusicItem::Playlist(p) => p.is_podcast,
            _ => false,
        };
        let mut top = None;
        if let Ok(m) = main {
            if let Some(item) = m.items.items.iter().take(3).find(|i| !podcasty(i)) {
                top = Some(music_item_to_shelf(item));
            }
        }
        let (podcasts, episodes) = match pods {
            Ok(p) => p,
            Err(e) => {
                crate::diag::log(format!("podcast search: {e}"));
                (Vec::new(), Vec::new())
            }
        };
        let songs: Vec<Track> = songs
            .map(|r| r.items.items.iter().map(track_from).filter(|t| !t.is_episode).collect())
            .unwrap_or_default();
        let videos: Vec<Track> = videos
            .map(|r| {
                r.items
                    .items
                    .iter()
                    .map(|t| {
                        let mut tr = track_from(t);
                        tr.is_video = true;
                        tr
                    })
                    .filter(|t| !t.is_episode)
                    .collect()
            })
            .unwrap_or_default();
        let albums: Vec<PlaylistCard> = albums
            .map(|r| r.items.items.iter().map(album_from).collect())
            .unwrap_or_default();
        let artists: Vec<ArtistCard> = artists
            .map(|r| r.items.items.iter().map(artist_from).collect())
            .unwrap_or_default();
        let playlists: Vec<PlaylistCard> = playlists
            .map(|r| r.items.items.iter().map(playlist_from).collect())
            .unwrap_or_default();
        let community: Vec<PlaylistCard> = community
            .map(|r| r.items.items.iter().map(playlist_from).collect())
            .unwrap_or_default();
        if top.is_none() {
            top = artists
                .first()
                .filter(|a| a.name.eq_ignore_ascii_case(&q))
                .map(|a| ShelfItem {
                    kind: "artist".into(),
                    id: a.id.clone(),
                    title: a.name.clone(),
                    cover: a.cover.clone(),
                    ..Default::default()
                })
                .or_else(|| {
                    songs.first().map(|t| ShelfItem {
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
                        is_video: t.is_video,
                        ..Default::default()
                    })
                });
        }
        Ok(SearchResults {
            query: q,
            top,
            songs,
            videos,
            albums,
            artists,
            playlists,
            community,
            podcasts,
            episodes,
        })
    }

    /// Auto mixes ship a `/mixart` cover the webview can't load (needs
    /// session cookies), so they render as "?". Use the first track's art.
    ///
    /// Keep this off the Home critical path: each mix hits `next` (~300KB),
    /// and doing a dozen in parallel at boot froze the UI for seconds.
    pub async fn fill_mix_covers(&self, home: &mut Home) {
        {
            let mut g = self.mix_titles.lock().unwrap();
            for sh in &home.shelves {
                for it in &sh.items {
                    if it.kind == "playlist" && it.id.starts_with("RD") && !it.title.is_empty() {
                        g.insert(it.id.clone(), it.title.clone());
                    }
                }
            }
        }
        let mut ids: Vec<String> = Vec::new();
        for sh in &home.shelves {
            for it in &sh.items {
                let bad = it.cover.as_deref().is_none_or(|u| !usable_cover(u));
                if it.kind == "playlist" && bad && it.id.starts_with("RD") && !ids.contains(&it.id) {
                    ids.push(it.id.clone());
                }
            }
        }
        // A few visible mixes is enough; the rest keep their placeholder until
        // the user opens them. Was 12 parallel `next` calls at every Home load.
        ids.truncate(4);
        if ids.is_empty() {
            return;
        }
        crate::diag::log(format!("home: filling {} mix covers in background", ids.len()));
        let mut set = tokio::task::JoinSet::new();
        for id in ids {
            let it = self.it();
            set.spawn(async move {
                let t = it.mix_tracks(&id).await.ok()?;
                let c = t.into_iter().find_map(|t| t.cover.filter(|u| usable_cover(u)))?;
                Some((id, c))
            });
        }
        let mut found: std::collections::HashMap<String, String> = Default::default();
        while let Some(done) = set.join_next().await {
            if let Ok(Some((id, c))) = done {
                found.insert(id, c);
            }
        }
        for sh in &mut home.shelves {
            for it in &mut sh.items {
                if it.kind == "playlist" {
                    if let Some(c) = found.get(&it.id) {
                        it.cover = Some(c.clone());
                    }
                }
            }
        }
    }

    pub async fn home<F>(&self, params: Option<&str>, mut on_partial: F) -> Result<Home>
    where
        F: FnMut(&Home) + Send,
    {
        if spotify::active() {
            let h = spotify::home().await;
            crate::diag::log(format!("home: from Spotify, {}", h.as_ref().map(|h| format!("{} shelves", h.shelves.len())).unwrap_or_else(|e| e.to_string())));
            return h;
        }
        let it = self.it();
        let had_cookie = it.has_cookie();
        let mut home = match it.home_progressive(params, &mut on_partial).await {
            Ok(h) if !h.shelves.is_empty() => h,
            Ok(h) => h,
            Err(e) => {
                crate::diag::log(format!("home browse: {e}"));
                Home::default()
            }
        };
        let signed = self.cookie_header().is_some();
        // Cookies landed mid-flight (session restore race): first browse was the
        // thin logged-out Home (Throwback / Quick picks / 100% Hits). Retry once.
        let retry = signed && (!had_cookie || !crate::home_feed_ok(&home));
        if retry {
            crate::diag::log(format!(
                "home: weak feed ({} shelves, cookie_on_browse={had_cookie}) - retrying",
                home.shelves.len()
            ));
            let again = match self.it().home_progressive(params, &mut on_partial).await {
                Ok(h) if !h.shelves.is_empty() => h,
                Ok(h) => h,
                Err(e) => {
                    crate::diag::log(format!("home browse retry: {e}"));
                    Home::default()
                }
            };
            if crate::home_feed_ok(&again) || again.shelves.len() >= home.shelves.len() {
                home = again;
            }
        }
        home.signed_in = signed;
        self.harvest_cookies();
        // When signed in, the InnerTube feed IS the product - do not pad
        // it with the logged-out charts/trending filler.
        if signed {
            // Mix covers are filled AFTER the UI gets this Home (see get_home).
            // Awaiting them here blocked first paint on a dozen `next` calls.
            crate::diag::log(format!(
                "home feed (signed-in): {} shelves, {} chips",
                home.shelves.len(),
                home.chips.len()
            ));
            return Ok(home);
        }
        // Logged-out: enrich with charts / new releases when those shelves
        // are missing, so a guest session still feels full.
        let has = |h: &Home, needle: &str| {
            h.shelves
                .iter()
                .any(|s| s.title.to_lowercase().contains(needle))
        };
        if !has(&home, "top") && !has(&home, "chart") && !has(&home, "trending") {
            match self.rp.query().music_charts(None).await {
                Ok(c) => {
                    let top: Vec<ShelfItem> = c.top_tracks.iter().map(track_item).collect();
                    let trend: Vec<ShelfItem> = c.trending_tracks.iter().map(track_item).collect();
                    let artists: Vec<ShelfItem> = c.artists.iter().map(artist_item).collect();
                    let lists: Vec<ShelfItem> = c.playlists.iter().map(playlist_item).collect();
                    if !top.is_empty() {
                        home.shelves.push(Shelf {
                            title: "Top songs".into(),
                            kind: "tracks".into(),
                            items: top,
                            ..Default::default()
                        });
                    }
                    if !trend.is_empty() {
                        home.shelves.push(Shelf {
                            title: "Trending".into(),
                            kind: "tracks".into(),
                            items: trend,
                            ..Default::default()
                        });
                    }
                    if !lists.is_empty() {
                        home.shelves.push(Shelf {
                            title: "Top playlists".into(),
                            kind: "playlists".into(),
                            items: lists,
                            ..Default::default()
                        });
                    }
                    if !artists.is_empty() {
                        home.shelves.push(Shelf {
                            title: "Artists".into(),
                            kind: "artists".into(),
                            items: artists,
                            ..Default::default()
                        });
                    }
                }
                Err(e) => eprintln!("charts: {e}"),
            }
        }
        if !has(&home, "new album") && !has(&home, "new release") && !has(&home, "albums & singles")
        {
            if let Ok(albums) = self.rp.query().music_new_albums().await {
                let items: Vec<ShelfItem> = albums.iter().map(album_item).take(24).collect();
                if !items.is_empty() {
                    home.shelves.push(Shelf {
                        title: "New albums & singles".into(),
                        kind: "albums".into(),
                        items,
                        ..Default::default()
                    });
                }
            }
        }
        if !has(&home, "new music video") && !has(&home, "new video") {
            if let Ok(vids) = self.rp.query().music_new_videos().await {
                let items: Vec<ShelfItem> = vids
                    .iter()
                    .map(|t| {
                        let mut i = track_item(t);
                        i.kind = "video".into();
                        i.is_video = true;
                        i
                    })
                    .take(24)
                    .collect();
                if !items.is_empty() {
                    home.shelves.push(Shelf {
                        title: "New music videos".into(),
                        kind: "videos".into(),
                        items,
                        ..Default::default()
                    });
                }
            }
        }
        if home.chips.is_empty() {
            if let Ok(genres) = self.rp.query().music_genres().await {
                home.chips = genres
                    .into_iter()
                    .filter(|g| g.is_mood)
                    .map(|g| crate::models::MoodChip {
                        title: g.name,
                        params: Some(g.id),
                        browse_id: Some("FEmusic_moods_and_genres_category".into()),
                        color: Some(argb_to_hex(g.color)),
                        selected: false,
                    })
                    .collect();
            }
        }
        home.signed_in = self.cookie_header().is_some();
        Ok(home)
    }

    pub async fn explore(&self) -> Result<Explore> {
        let mut ex = match self.it().explore().await {
            Ok(e) if !e.shelves.is_empty() || !e.moods.is_empty() => e,
            Ok(e) => e,
            Err(e) => {
                eprintln!("explore browse: {e}");
                Explore::default()
            }
        };
        let signed = self.cookie_header().is_some();
        if signed {
            crate::diag::log(format!(
                "explore feed (signed-in): {} shelves, {} moods, {} links",
                ex.shelves.len(),
                ex.moods.len(),
                ex.links.len()
            ));
            return Ok(ex);
        }
        if ex.shelves.is_empty() {
            if let Ok(albums) = self.rp.query().music_new_albums().await {
                ex.shelves.push(Shelf {
                    title: "New albums & singles".into(),
                    kind: "albums".into(),
                    items: albums.iter().map(album_item).take(24).collect(),
                    ..Default::default()
                });
            }
            if let Ok(vids) = self.rp.query().music_new_videos().await {
                ex.shelves.push(Shelf {
                    title: "New music videos".into(),
                    kind: "videos".into(),
                    items: vids
                        .iter()
                        .map(|t| {
                            let mut i = track_item(t);
                            i.kind = "video".into();
                            i.is_video = true;
                            i
                        })
                        .take(24)
                        .collect(),
                    ..Default::default()
                });
            }
            if let Ok(c) = self.rp.query().music_charts(None).await {
                let trend: Vec<ShelfItem> = c.trending_tracks.iter().map(track_item).collect();
                if !trend.is_empty() {
                    ex.shelves.push(Shelf {
                        title: "Trending".into(),
                        kind: "tracks".into(),
                        items: trend,
                        ..Default::default()
                    });
                }
            }
        }
        if ex.moods.is_empty() {
            if let Ok(genres) = self.rp.query().music_genres().await {
                ex.moods = genres
                    .into_iter()
                    .map(|g| ShelfItem {
                        kind: "mood".into(),
                        id: g.id.clone(),
                        title: g.name,
                        color: Some(argb_to_hex(g.color)),
                        params: Some(g.id),
                        browse_id: Some("FEmusic_moods_and_genres_category".into()),
                        ..Default::default()
                    })
                    .collect();
            }
        }
        Ok(ex)
    }

    pub async fn genre(&self, id: &str) -> Result<GenrePage> {
        let g = self.rp.query().music_genre(id).await.map_err(|e| anyhow!("{e}"))?;
        let sections = g
            .sections
            .into_iter()
            .map(|s| Shelf {
                id: s.subgenre_id,
                title: s.name,
                kind: "playlists".into(),
                items: s.playlists.iter().map(playlist_item).collect(),
                ..Default::default()
            })
            .filter(|s| !s.items.is_empty())
            .collect();
        Ok(GenrePage {
            id: g.id,
            name: g.name,
            sections,
        })
    }

    pub async fn charts_page(&self) -> Result<Home> {
        match self.it().charts().await {
            Ok(h) if !h.shelves.is_empty() => return Ok(h),
            Err(e) => eprintln!("charts browse: {e}"),
            _ => {}
        }
        let mut home = Home::default();
        if let Ok(c) = self.rp.query().music_charts(None).await {
            let top: Vec<ShelfItem> = c.top_tracks.iter().map(track_item).collect();
            let trend: Vec<ShelfItem> = c.trending_tracks.iter().map(track_item).collect();
            if !top.is_empty() {
                home.shelves.push(Shelf {
                    title: "Top songs".into(),
                    kind: "tracks".into(),
                    items: top,
                    ..Default::default()
                });
            }
            if !trend.is_empty() {
                home.shelves.push(Shelf {
                    title: "Trending".into(),
                    kind: "tracks".into(),
                    items: trend,
                    ..Default::default()
                });
            }
            if !c.playlists.is_empty() {
                home.shelves.push(Shelf {
                    title: "Top playlists".into(),
                    kind: "playlists".into(),
                    items: c.playlists.iter().map(playlist_item).collect(),
                    ..Default::default()
                });
            }
            if !c.artists.is_empty() {
                home.shelves.push(Shelf {
                    title: "Artists".into(),
                    kind: "artists".into(),
                    items: c.artists.iter().map(artist_item).collect(),
                    ..Default::default()
                });
            }
        }
        Ok(home)
    }

    pub async fn new_releases(&self) -> Result<Home> {
        match self.it().new_releases().await {
            Ok(h) if !h.shelves.is_empty() => return Ok(h),
            Err(e) => eprintln!("new releases: {e}"),
            _ => {}
        }
        let mut home = Home::default();
        if let Ok(albums) = self.rp.query().music_new_albums().await {
            home.shelves.push(Shelf {
                title: "New albums & singles".into(),
                kind: "albums".into(),
                items: albums.iter().map(album_item).collect(),
                ..Default::default()
            });
        }
        if let Ok(vids) = self.rp.query().music_new_videos().await {
            home.shelves.push(Shelf {
                title: "New music videos".into(),
                kind: "videos".into(),
                items: vids
                    .iter()
                    .map(|t| {
                        let mut i = track_item(t);
                        i.kind = "video".into();
                        i.is_video = true;
                        i
                    })
                    .collect(),
                ..Default::default()
            });
        }
        Ok(home)
    }

    pub async fn artist(&self, id: &str) -> Result<ArtistPage> {
        if spotify::is_spotify(id) {
            return spotify::artist(id).await;
        }
        let a = self
            .rp
            .query()
            .music_artist(id, true)
            .await
            .map_err(|e| anyhow!("{e}"))?;
        let mut albums = Vec::new();
        let mut singles = Vec::new();
        for al in &a.albums {
            let c = album_from(al);
            match al.album_type {
                AlbumType::Single | AlbumType::Ep => singles.push(c),
                _ => albums.push(c),
            }
        }
        let mut videos = Vec::new();
        if let Some(pid) = &a.videos_playlist_id {
            if let Ok(pl) = self.rp.query().music_playlist(pid).await {
                videos = pl.tracks.items.iter().map(track_from).take(40).collect();
                for v in &mut videos {
                    v.is_video = true;
                }
            }
        }
        let cover = best_thumb(&a.header_image)
            .or_else(|| a.tracks.first().and_then(|t| best_thumb(&t.cover)))
            .or_else(|| a.albums.first().and_then(|t| best_thumb(&t.cover)));
        let mut tracks: Vec<Track> = a.tracks.iter().map(track_from).collect();
        self.enrich_durations(&mut tracks, a.tracks_playlist_id.as_deref(), Some(&a.id))
            .await;
        self.enrich_durations(&mut videos, a.videos_playlist_id.as_deref(), None)
            .await;
        Ok(ArtistPage {
            id: a.id,
            name: a.name,
            header: best_thumb_wide(&a.header_image),
            cover,
            description: a.description,
            subscribers: a.subscriber_count,
            tracks,
            albums,
            singles,
            videos,
            playlists: a.playlists.iter().map(playlist_from).collect(),
            similar: a.similar_artists.iter().map(artist_from).collect(),
            radio_id: a.radio_id,
            tracks_playlist_id: a.tracks_playlist_id,
            videos_playlist_id: a.videos_playlist_id,
            subscribed: false,
        })
    }

    /// Artist portrait only - skips albums-more / videos / duration enrichment.
    /// Used by Stats so top-artist circles aren't album or video thumbs.
    pub async fn artist_cover(&self, id: &str) -> Result<Option<String>> {
        if spotify::is_spotify(id) {
            return Ok(spotify::artist(id).await?.cover);
        }
        let a = self
            .rp
            .query()
            .music_artist(id, false)
            .await
            .map_err(|e| anyhow!("{e}"))?;
        Ok(best_thumb(&a.header_image)
            .or_else(|| a.tracks.first().and_then(|t| best_thumb(&t.cover)))
            .or_else(|| a.albums.first().and_then(|t| best_thumb(&t.cover))))
    }

    /// rustypipe's artist page often omits track length. Fill from the artist's
    /// tracks playlist, an InnerTube browse, then per-track music_details.
    async fn enrich_durations(
        &self,
        tracks: &mut [Track],
        playlist_id: Option<&str>,
        browse_id: Option<&str>,
    ) {
        fn needs(t: &Track) -> bool {
            t.duration.is_none() || t.duration == Some(0)
        }
        if !tracks.iter().any(needs) {
            return;
        }
        if let Some(pid) = playlist_id {
            if let Ok(pl) = self.rp.query().music_playlist(pid).await {
                let map: HashMap<String, Track> = pl
                    .tracks
                    .items
                    .iter()
                    .map(|t| {
                        let tr = track_from(t);
                        (tr.id.clone(), tr)
                    })
                    .collect();
                for t in tracks.iter_mut() {
                    if let Some(f) = map.get(&t.id) {
                        if needs(t) {
                            t.duration = f.duration;
                        }
                        if t.album.is_none() {
                            t.album = f.album.clone();
                            t.album_id = f.album_id.clone();
                        }
                    }
                }
            }
        }
        if !tracks.iter().any(needs) {
            return;
        }
        if let Some(bid) = browse_id {
            if let Ok(body) = self.it().browse(bid, None).await {
                let durs = innertube::durations_by_video(&body);
                for t in tracks.iter_mut() {
                    if needs(t) {
                        if let Some(&d) = durs.get(&t.id) {
                            if d > 0 {
                                t.duration = Some(d);
                            }
                        }
                    }
                }
            }
        }
        if !tracks.iter().any(needs) {
            return;
        }
        let missing: Vec<String> = tracks
            .iter()
            .filter(|t| needs(t))
            .map(|t| t.id.clone())
            .take(12)
            .collect();
        if missing.is_empty() {
            return;
        }
        // Sequential is a last resort (few tracks). music_details is reliable.
        for id in missing {
            if let Ok(d) = self.rp.query().music_details(&id).await {
                if let Some(sec) = d.track.duration.map(normalize_duration) {
                    if sec > 0 {
                        if let Some(t) = tracks.iter_mut().find(|t| t.id == id) {
                            t.duration = Some(sec);
                            if t.album.is_none() {
                                let full = track_from(&d.track);
                                t.album = full.album;
                                t.album_id = full.album_id;
                            }
                        }
                    }
                }
            }
        }
    }

    pub async fn album(&self, id: &str) -> Result<Collection> {
        if spotify::is_spotify(id) {
            return spotify::album(id).await;
        }
        let a = self
            .rp
            .query()
            .music_album(id)
            .await
            .map_err(|e| anyhow!("{e}"))?;
        let mut c = Collection {
            kind: "album".into(),
            id: a.id,
            playlist_id: a.playlist_id,
            name: a.name,
            cover: best_thumb(&a.cover),
            artists: a.artists.iter().map(|x| x.name.clone()).collect(),
            artist_ids: a
                .artists
                .iter()
                .filter_map(|x| x.id.clone())
                .collect(),
            author: a.artists.first().map(|x| x.name.clone()),
            year: a.year,
            description: a.description.as_ref().map(|r| r.to_plaintext_yt_host("www.youtube.com")),
            track_count: Some(a.track_count as u64),
            album_type: Some(album_type_str(a.album_type)),
            tracks: a.tracks.iter().map(track_from).collect(),
            related: a.variants.iter().map(album_from).collect(),
            owned: false,
            saved: false,
        };
        stamp_missing_track_covers(&mut c);
        Ok(c)
    }

    fn mix_title(&self, id: &str) -> Option<String> {
        self.mix_titles.lock().unwrap().get(id).cloned()
    }

    pub async fn playlist(&self, id: &str) -> Result<Collection> {
        if spotify_playlist(id) {
            return spotify::playlist_page(id).await;
        }
        self.playlist_opt(id, true).await
    }

    /// First page only (~100 tracks) so a playlist can paint at once; the
    /// caller loads the rest with `playlist`. Liked Music, Episodes and
    /// auto mixes are already served whole, so they take the full path.
    pub async fn playlist_head(&self, id: &str) -> Result<Collection> {
        if spotify_playlist(id) {
            return spotify::playlist_page(id).await;
        }
        self.playlist_opt(id, false).await
    }

    async fn playlist_opt(&self, id: &str, all: bool) -> Result<Collection> {
        let bare = id.strip_prefix("VL").unwrap_or(id);
        // Liked Music / Episodes: rustypipe's music_playlist("LM") can panic
        // inside visitor-data fetch (302). Use the dedicated liked endpoints.
        if bare == "LM" {
            return self.liked_music_collection().await;
        }
        if bare == "SE" {
            return self.episodes_collection().await;
        }
        // A podcast show: its own page, with episodes rather than songs.
        if bare.starts_with("MPSP") {
            return self.it().podcast_page(bare).await;
        }
        // Auto mixes (New Release Mix, Replay Mix, ...) are radio playlists.
        // The playlist endpoint rejects them slowly, so go straight to `next`.
        if bare.starts_with("RD") {
            if let Ok(t) = self.it().mix_tracks(bare).await {
                if !t.is_empty() {
                    return Ok(mix_collection(bare, self.mix_title(bare), t));
                }
            }
        }
        let query = self.rp.query();
        let mut p = match query.music_playlist(bare).await {
            Ok(p) => p,
            Err(e) => {
                // Auto mixes (New Release Mix, Replay Mix, ...) are radio
                // playlists (RD*): the playlist endpoint rejects them.
                if bare.starts_with("RD") {
                    let tracks = match self.it().mix_tracks(bare).await {
                        Ok(t) if !t.is_empty() => Ok(t),
                        _ => self.radio_id(bare).await,
                    };
                    if let Ok(tracks) = tracks {
                        if !tracks.is_empty() {
                            return Ok(mix_collection(bare, self.mix_title(bare), tracks));
                        }
                    }
                }
                // Private playlists (new ones are private by default) 404
                // anonymously, and rustypipe can't parse owned ones even
                // signed in ("album playlist containing items from different
                // albums"). Read the page ourselves with the account cookie.
                if self.cookie_header().is_some() {
                    match self.it().playlist_page(bare).await {
                        Ok(mut c) => {
                            stamp_missing_track_covers(&mut c);
                            return Ok(c);
                        }
                        Err(e2) => crate::diag::log(format!("playlist {bare}: innertube fallback: {e2}")),
                    }
                }
                return Err(anyhow!("{e}"));
            }
        };
        // music_playlist only returns the first page (~50-100 tracks).
        // Follow the continuations so the whole playlist shows up.
        if all {
            if let Err(e) = p.tracks.extend_all(&query).await {
                crate::diag::log(format!("playlist {id}: pagination stopped early: {e}"));
            }
        }
        // rustypipe paging has no retry: one dropped request leaves a big
        // playlist short. Liked songs pages with our own retrying InnerTube
        // loop, so use that when the count says tracks are missing.
        let mut extra_tracks: Option<Vec<Track>> = None;
        if all {
            let have = p.tracks.items.len() as u64;
            if p.track_count.is_some_and(|n| n > have) {
                let it = self.it();
                let paged = match it.browse(&format!("VL{bare}"), None).await {
                    Ok(v) => Ok(it.playlist_shelf_tracks(&v).await),
                    Err(e) => Err(e),
                };
                match paged {
                    Ok(t) if t.len() as u64 > have => {
                        crate::diag::log(format!(
                            "playlist {id}: fallback paging {} -> {} tracks",
                            have,
                            t.len()
                        ));
                        extra_tracks = Some(t);
                    }
                    Ok(_) => {}
                    Err(e) => crate::diag::log(format!("playlist {id}: fallback paging: {e}")),
                }
            }
        }
        let mut c = Collection {
            kind: "playlist".into(),
            id: p.id,
            playlist_id: None,
            name: p.name,
            cover: best_thumb(&p.thumbnail),
            artists: Vec::new(),
            artist_ids: Vec::new(),
            author: p.channel.as_ref().map(|c| c.name.clone()),
            year: None,
            description: p.description.as_ref().map(|r| r.to_plaintext_yt_host("www.youtube.com")),
            track_count: p.track_count,
            album_type: None,
            tracks: p.tracks.items.iter().map(track_from).collect(),
            related: p.related_playlists.items.iter().map(playlist_from).collect(),
            owned: false,
            saved: false,
        };
        if let Some(t) = extra_tracks {
            // Keep rustypipe's richer fields (album, covers) for tracks it
            // did load; append the rest in playlist order.
            let known: std::collections::HashMap<String, Track> =
                c.tracks.drain(..).map(|t| (t.id.clone(), t)).collect();
            c.tracks = t
                .into_iter()
                .map(|t| known.get(&t.id).cloned().unwrap_or(t))
                .collect();
        }
        // rustypipe often leaves playlist album columns empty. Fill them
        // from the InnerTube browse (third flex column) when missing.
        if c.tracks.iter().any(|t| t.album.is_none()) {
            if let Err(e) = self.fill_playlist_albums(&mut c).await {
                eprintln!("playlist albums: {e}");
            }
        }
        stamp_missing_track_covers(&mut c);
        Ok(c)
    }

    async fn liked_music_collection(&self) -> Result<Collection> {
        // Prefer our InnerTube browse - rustypipe music_playlist("LM") and
        // sometimes visitor-data fetches panic on 302.
        let tracks = match self.liked_all().await {
            Ok(tracks) if !tracks.is_empty() => tracks,
            Ok(_) | Err(_) => match self.rp.query().music_liked_tracks().await {
                Ok(liked) => liked.tracks.items.iter().map(track_from).collect(),
                Err(e) => return Err(anyhow!("liked music: {e}")),
            },
        };
        let n = tracks.len() as u64;
        let mut c = Collection {
            kind: "playlist".into(),
            id: "LM".into(),
            playlist_id: Some("LM".into()),
            name: "Liked Music".into(),
            cover: tracks.first().and_then(|t| t.cover.clone()),
            artists: Vec::new(),
            artist_ids: Vec::new(),
            author: None,
            year: None,
            description: None,
            track_count: Some(n),
            album_type: None,
            tracks,
            related: Vec::new(),
            owned: true,
            saved: true,
        };
        stamp_missing_track_covers(&mut c);
        Ok(c)
    }

    async fn episodes_collection(&self) -> Result<Collection> {
        // Soft fallback: empty owned playlist rather than panicking in rustypipe.
        let tracks = match self.it().library_browse("FEmusic_liked_episodes").await {
            Ok((tracks, _, _)) => tracks,
            Err(_) => Vec::new(),
        };
        let n = tracks.len() as u64;
        Ok(Collection {
            kind: "playlist".into(),
            id: "SE".into(),
            playlist_id: Some("SE".into()),
            name: "Episodes for later".into(),
            cover: tracks.first().and_then(|t| t.cover.clone()),
            artists: Vec::new(),
            artist_ids: Vec::new(),
            author: None,
            year: None,
            description: None,
            track_count: Some(n),
            album_type: None,
            tracks,
            related: Vec::new(),
            owned: true,
            saved: true,
        })
    }

    async fn fill_playlist_albums(&self, c: &mut Collection) -> Result<()> {
        let browse_id = if c.id.starts_with("VL") {
            c.id.clone()
        } else {
            format!("VL{}", c.id)
        };
        let it = self.it();
        let body = it.browse(&browse_id, None).await?;
        let albums = innertube::albums_from_browse(&body);
        if albums.is_empty() {
            return Ok(());
        }
        for t in &mut c.tracks {
            if t.album.is_none() {
                if let Some((name, aid)) = albums.get(&t.id) {
                    t.album = Some(name.clone());
                    if t.album_id.is_none() {
                        t.album_id = aid.clone();
                    }
                }
            }
        }
        Ok(())
    }

    pub async fn radio(&self, video_id: &str) -> Result<Vec<Track>> {
        if spotify::is_spotify(video_id) {
            return spotify::radio(video_id).await;
        }
        local_files::youtube_only(video_id)?;
        let r = match self.rp.query().music_radio_track(video_id).await {
            Ok(r) if !r.items.is_empty() => r,
            other => {
                if let Err(e) = &other {
                    eprintln!("music_radio_track: {e}");
                }
                self.rp
                    .query()
                    .music_radio(&format!("RDAMVM{video_id}"))
                    .await
                    .map_err(|e| anyhow!("{e}"))?
            }
        };
        let tracks = dedup_tracks(r.items.iter().map(track_from).collect());
        *self.radio.lock().unwrap() = Some(r);
        Ok(tracks)
    }

    /// Next page of the current radio, unique tracks only.
    pub async fn radio_continue(&self) -> Result<Vec<Track>> {
        let page = self.radio.lock().unwrap().clone();
        let Some(p) = page else {
            return Ok(Vec::new());
        };
        if p.is_exhausted() {
            return Ok(Vec::new());
        }
        match p.next(&self.rp.query()).await {
            Ok(Some(n)) => {
                let tracks = dedup_tracks(n.items.iter().map(track_from).collect());
                *self.radio.lock().unwrap() = Some(n);
                Ok(tracks)
            }
            Ok(None) => {
                *self.radio.lock().unwrap() = None;
                Ok(Vec::new())
            }
            Err(e) => Err(anyhow!("{e}")),
        }
    }

    pub async fn radio_playlist(&self, playlist_id: &str) -> Result<Vec<Track>> {
        let r = self
            .rp
            .query()
            .music_radio_playlist(playlist_id)
            .await
            .map_err(|e| anyhow!("{e}"))?;
        Ok(r.items.iter().map(track_from).collect())
    }

    pub async fn radio_id(&self, radio_id: &str) -> Result<Vec<Track>> {
        let r = self
            .rp
            .query()
            .music_radio(radio_id)
            .await
            .map_err(|e| anyhow!("{e}"))?;
        Ok(r.items.iter().map(track_from).collect())
    }

    pub async fn lyrics(&self, video_id: &str) -> Result<Lyrics> {
        if spotify::is_spotify(video_id) {
            // None from Spotify: LRCLIB is tried next.
            return Ok(spotify::lyrics(video_id).await.unwrap_or_default());
        }
        local_files::youtube_only(video_id)?;
        let details = self
            .rp
            .query()
            .music_details(video_id)
            .await
            .map_err(|e| anyhow!("{e}"))?;
        let Some(lid) = details.lyrics_id.clone() else {
            return Ok(Lyrics::default());
        };
        match self.it().timed_lyrics(&lid).await {
            Ok(Some(timed)) if !timed.lines.is_empty() => {
                crate::diag::debug(format!(
                    "lyrics {video_id}: timed {} lines (browse {lid})",
                    timed.lines.len()
                ));
                return Ok(timed);
            }
            Ok(_) => crate::diag::debug(format!(
                "lyrics {video_id}: android browse ok but no timed lines; falling back"
            )),
            Err(e) => crate::diag::soft_fail(
                "lyrics",
                format!("{video_id} timed failed ({e}); falling back to plain"),
            ),
        }
        match self.rp.query().music_lyrics(&lid).await {
            Ok(l) => {
                crate::diag::debug(format!(
                    "lyrics {video_id}: plain fallback body={}b",
                    l.body.len()
                ));
                Ok(innertube::lyrics_from_body(&l.body, &l.footer))
            }
            Err(e) => Err(anyhow!("{e}")),
        }
    }

    pub async fn related(&self, video_id: &str) -> Result<Related> {
        if spotify::is_spotify(video_id) {
            return spotify::related(video_id).await;
        }
        local_files::youtube_only(video_id)?;
        let details = self
            .rp
            .query()
            .music_details(video_id)
            .await
            .map_err(|e| anyhow!("{e}"))?;
        let Some(rid) = details.related_id else {
            return Ok(Related::default());
        };
        let r = self
            .rp
            .query()
            .music_related(rid)
            .await
            .map_err(|e| anyhow!("{e}"))?;
        Ok(Related {
            tracks: dedup_tracks(r.tracks.iter().map(track_from).collect()),
            versions: dedup_tracks(r.other_versions.iter().map(track_from).collect()),
            albums: r.albums.iter().map(album_from).collect(),
            artists: r.artists.iter().map(artist_from).collect(),
            playlists: r.playlists.iter().map(playlist_from).collect(),
        })
    }

    /// Refresh Google's short-lived `__Secure-1PSIDTS` / `3PSIDTS`. A browser
    /// calls this every few minutes; a copied cookie jar that never does gets
    /// treated as signed out after a while (account_menu empty, likes 401),
    /// even though SID/SAPISID still look fine. New values arrive as
    /// Set-Cookie; the emit loop persists them via `take_rotated_header`.
    pub async fn rotate_cookies(&self) -> Result<()> {
        let Some(header) = self.cookie.lock().unwrap().clone() else {
            return Ok(());
        };
        // Device-bound jars always get 401 here; the sign-in webview
        // refresher renews those instead.
        if crate::auth::is_device_bound(&header) {
            crate::auth::health::rotated("skipped (device-bound)");
            return Ok(());
        }
        let resp = self
            .http
            .post("https://accounts.google.com/RotateCookies")
            .header("Content-Type", "application/json")
            .header("Origin", "https://accounts.google.com")
            .header("Cookie", &header)
            .body(r#"[000,"-0000000000000000000"]"#)
            .send()
            .await?;
        let status = resp.status();
        let set: Vec<String> = resp
            .headers()
            .get_all(reqwest::header::SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok().map(|s| s.to_string()))
            .collect();
        crate::diag::log(format!(
            "rotate cookies: HTTP {status} set-cookie={}",
            set.iter()
                .filter_map(|s| s.split('=').next())
                .collect::<Vec<_>>()
                .join(",")
        ));
        crate::auth::health::rotated(&format!(
            "HTTP {} ({} set-cookie)",
            status.as_u16(),
            set.len()
        ));
        if !status.is_success() {
            return Err(anyhow!("RotateCookies: HTTP {status}"));
        }
        if !set.is_empty() {
            crate::auth::note_set_cookies(&set);
            self.harvest_cookies();
        }
        Ok(())
    }

    pub async fn account(&self) -> Result<Option<AccountInfo>> {
        if spotify::active() {
            return Ok(spotify::account_info());
        }
        let acc = self.it().account_menu().await?;
        if let Some(ref a) = acc {
            if !innertube::account_name_is_guest(&a.name) {
                crate::auth::health::account_ok();
            }
            *self.page_id.lock().unwrap() = a.page_id.clone();
            self.account_known.store(true, std::sync::atomic::Ordering::SeqCst);
            crate::diag::log(format!(
                "account: name={} handle={} page_id={}",
                a.name,
                a.handle.as_deref().unwrap_or("-"),
                a.page_id.as_deref().map(|_| "set").unwrap_or("none")
            ));
        } else {
            crate::diag::log("account: account_menu returned none");
            if self.cookie.lock().unwrap().is_some() {
                crate::auth::health::mark_stale("account_menu returned none");
            }
        }
        Ok(acc)
    }

    /// The account, fetched alongside other requests when page_id is already
    /// settled. Otherwise it is resolved before anything else: a brand
    /// account's library is only served with its page id.
    async fn account_first(&self) -> Option<Result<Option<AccountInfo>>> {
        if self.account_known.load(std::sync::atomic::Ordering::SeqCst) {
            None
        } else {
            Some(self.account().await)
        }
    }

    pub async fn like(&self, video_id: &str, action: &str) -> Result<LikeState> {
        if spotify::is_spotify(video_id) {
            return spotify::like(video_id, action).await;
        }
        local_files::youtube_only(video_id)?;
        self.it().like(video_id, action).await
    }

    pub async fn subscribe(&self, channel_id: &str, on: bool) -> Result<()> {
        if spotify::is_spotify(channel_id) {
            return spotify::library_save(channel_id, on).await;
        }
        self.it().subscribe(channel_id, on).await
    }

    pub async fn playlist_create(&self, title: &str) -> Result<String> {
        if spotify::active() {
            return spotify::playlist_create(title, None, None).await;
        }
        self.it().playlist_create(title).await
    }

    pub async fn playlists_containing(&self, video_id: &str) -> Result<Vec<String>> {
        // Spotify can't say which playlists hold a song.
        if spotify::is_spotify(video_id) || spotify::active() {
            return Ok(Vec::new());
        }
        local_files::youtube_only(video_id)?;
        self.it().playlists_containing(video_id).await
    }

    pub async fn playlist_add(&self, playlist_id: &str, video_id: &str) -> Result<()> {
        if spotify::is_spotify(playlist_id) {
            return spotify::playlist_add(playlist_id, &[video_id.to_string()]).await;
        }
        not_spotify(video_id)?;
        local_files::youtube_only(video_id)?;
        self.it().playlist_add(playlist_id, video_id).await
    }

    pub async fn playlist_remove(
        &self,
        playlist_id: &str,
        video_id: &str,
        set_video_id: Option<&str>,
    ) -> Result<()> {
        if spotify::is_spotify(playlist_id) {
            return spotify::playlist_remove(playlist_id, &[video_id.to_string()]).await.map(|_| ());
        }
        local_files::youtube_only(video_id)?;
        self.it()
            .playlist_remove(playlist_id, video_id, set_video_id)
            .await
    }

    pub async fn playlist_privacy(&self, playlist_id: &str) -> Result<Option<String>> {
        if spotify::is_spotify(playlist_id) {
            return spotify::playlist_privacy(playlist_id).await;
        }
        let bare = playlist_id.strip_prefix("VL").unwrap_or(playlist_id);
        self.it().playlist_privacy(bare).await
    }

    pub async fn playlist_set_privacy(&self, playlist_id: &str, privacy: &str) -> Result<()> {
        if spotify::is_spotify(playlist_id) {
            return spotify::playlist_edit(playlist_id, None, None, Some(privacy)).await;
        }
        let bare = playlist_id.strip_prefix("VL").unwrap_or(playlist_id);
        self.it().playlist_set_privacy(bare, privacy).await
    }

    pub async fn playlist_set_description(&self, playlist_id: &str, description: &str) -> Result<()> {
        if spotify::is_spotify(playlist_id) {
            return spotify::playlist_edit(playlist_id, None, Some(description), None).await;
        }
        self.it()
            .playlist_set_description(playlist_id.trim_start_matches("VL"), description)
            .await
    }

    pub async fn playlist_add_all(&self, target: &str, source: &str) -> Result<()> {
        if spotify::is_spotify(target) {
            let from = self.playlist(source).await?;
            let ids: Vec<String> = from.tracks.into_iter().map(|t| t.id).filter(|id| spotify::is_spotify(id)).collect();
            return spotify::playlist_add(target, &ids).await;
        }
        not_spotify(source)?;
        self.it()
            .playlist_add_all(target.trim_start_matches("VL"), source.trim_start_matches("VL"))
            .await
    }

    pub async fn playlist_create_with(
        &self,
        title: &str,
        description: Option<&str>,
        privacy: Option<&str>,
    ) -> Result<String> {
        if spotify::active() {
            return spotify::playlist_create(title, description, privacy).await;
        }
        self.it().playlist_create_with(title, description, privacy).await
    }

    pub async fn playlist_remove_videos(&self, playlist_id: &str, video_ids: &[String]) -> Result<usize> {
        if spotify::is_spotify(playlist_id) {
            return spotify::playlist_remove(playlist_id, video_ids).await;
        }
        for id in video_ids {
            local_files::youtube_only(id)?;
        }
        self.it()
            .playlist_remove_videos(playlist_id.trim_start_matches("VL"), video_ids)
            .await
    }

    pub async fn playlist_remove_duplicates(&self, playlist_id: &str) -> Result<usize> {
        not_spotify(playlist_id)?;
        self.it()
            .playlist_remove_duplicates(playlist_id.trim_start_matches("VL"))
            .await
    }

    pub async fn playlist_move(&self, playlist_id: &str, video_id: &str, to_top: bool) -> Result<()> {
        not_spotify(playlist_id)?;
        local_files::youtube_only(video_id)?;
        self.it()
            .playlist_move(playlist_id.trim_start_matches("VL"), video_id, to_top)
            .await
    }

    pub async fn playlist_delete(&self, playlist_id: &str) -> Result<()> {
        // Spotify keeps a deleted playlist as one nobody follows.
        if spotify::is_spotify(playlist_id) {
            return spotify::library_save(playlist_id, false).await;
        }
        self.it().playlist_delete(playlist_id.trim_start_matches("VL")).await
    }

    pub async fn playlist_copy(&self, source: &str, title: &str) -> Result<String> {
        if spotify::is_spotify(source) || spotify::active() {
            let from = self.playlist(source).await?;
            let ids: Vec<String> = from.tracks.into_iter().map(|t| t.id).filter(|id| spotify::is_spotify(id)).collect();
            let id = spotify::playlist_create(title, None, None).await?;
            spotify::playlist_add(&id, &ids).await?;
            return Ok(id);
        }
        self.it()
            .playlist_copy(source.trim_start_matches("VL"), title)
            .await
    }

    pub async fn playlist_rename(&self, playlist_id: &str, title: &str) -> Result<()> {
        if spotify::is_spotify(playlist_id) {
            return spotify::playlist_edit(playlist_id, Some(title), None, None).await;
        }
        self.it().playlist_rename(playlist_id, title).await
    }

    pub async fn library_save(&self, id: &str, save: bool) -> Result<()> {
        if spotify::is_spotify(id) {
            return spotify::library_save(id, save).await;
        }
        // like/like|removelike needs a playlistId (OLAK5…) or channelId.
        // Album cards / context menus often pass the browse id (MPREb…),
        // which YouTube rejects with 404 NOT_FOUND. Resolve first.
        let target = if id.starts_with("MPREb") {
            let a = self
                .rp
                .query()
                .music_album(id)
                .await
                .map_err(|e| anyhow!("library_save album resolve {id}: {e}"))?;
            a.playlist_id.filter(|p| !p.is_empty()).ok_or_else(|| {
                anyhow!("album {id}: no playlist id to save/remove from library")
            })?
        } else {
            id.strip_prefix("VL").unwrap_or(id).to_string()
        };
        self.it().library_save(&target, save).await
    }

    /// Liked Music as the official app shows it. `FEmusic_liked_videos` alone
    /// misses ~450 songs; the `VLLM` playlist page has them (and the "N songs"
    /// count users compare against). Merge both, VLLM order first.
    async fn liked_all(&self) -> Result<Vec<Track>> {
        let it = self.it();
        let (a, b) = tokio::join!(
            it.library_browse("VLLM"),
            it.library_browse("FEmusic_liked_videos")
        );
        let a = match a {
            Ok((t, _, _)) => t,
            Err(e) => {
                crate::diag::log(format!("liked: VLLM failed: {e}"));
                Vec::new()
            }
        };
        let b = match b {
            Ok((t, _, _)) => t,
            Err(e) => {
                if a.is_empty() {
                    return Err(e);
                }
                Vec::new()
            }
        };
        let mut seen: std::collections::HashSet<String> =
            a.iter().map(|t| t.id.clone()).collect();
        let mut out = a;
        let mut extra = 0;
        for t in b {
            if seen.insert(t.id.clone()) {
                out.push(t);
                extra += 1;
            }
        }
        crate::diag::log(format!("liked: {} tracks (+{extra} only in liked_videos)", out.len()));
        Ok(out)
    }

    /// Sidebar-fast subset of the library: playlists / albums / artists only.
    /// The full load (1500+ liked tracks, history) follows in the background.
    pub async fn library_lite(&self) -> Result<Library> {
        if spotify::active() {
            return spotify::library(true).await;
        }
        if self.cookie_header().is_none() {
            return Ok(Library {
                signed_in: false,
                ..Default::default()
            });
        }
        let early = self.account_first().await;
        let q = self.rp.query();
        let (account, pl, al, ar) = tokio::join!(
            async {
                match early {
                    Some(a) => a,
                    None => self.account().await,
                }
            },
            q.music_saved_playlists(),
            q.music_saved_albums(),
            q.music_saved_artists()
        );
        let mut lib = Library {
            signed_in: true,
            mock: false,
            account: account.ok().flatten(),
            ..Default::default()
        };
        if let Ok(p) = pl {
            lib.playlists = p.items.iter().map(playlist_from).collect();
        }
        if let Ok(a) = al {
            lib.albums = a.items.iter().map(album_from).collect();
        }
        if let Ok(a) = ar {
            lib.artists = a.items.iter().map(artist_from).collect();
        }
        if lib.playlists.is_empty() {
            if let Ok((_, pls, _)) = self.it().library_browse("FEmusic_liked_playlists").await {
                lib.playlists = pls;
            }
        }
        self.enrich_playlist_covers(&mut lib.playlists, 10).await;
        Ok(lib)
    }

    pub async fn library(&self) -> Result<Library> {
        if spotify::active() {
            let l = spotify::library(false).await;
            crate::diag::log(format!(
                "library: from Spotify, {}",
                l.as_ref().map(|l| format!("liked={} playlists={} albums={} artists={}", l.liked.len(), l.playlists.len(), l.albums.len(), l.artists.len())).unwrap_or_else(|e| e.to_string())
            ));
            return l;
        }
        if self.cookie_header().is_none() {
            crate::diag::log("library: no cookie, returning signed_in=false");
            return Ok(Library {
                signed_in: false,
                ..Default::default()
            });
        }
        // Everything at once: one after the other, the liked songs alone kept
        // the sidebar's playlists waiting for many seconds.
        let early = self.account_first().await;
        let q = self.rp.query();
        let (account, pl, al, ar, hist, liked) = tokio::join!(
            async {
                match early {
                    Some(a) => a,
                    None => self.account().await,
                }
            },
            q.music_saved_playlists(),
            q.music_saved_albums(),
            q.music_saved_artists(),
            q.music_history(),
            // InnerTube with continuations (rustypipe stops at ~100).
            self.liked_all()
        );
        let account = account.ok().flatten();
        crate::diag::log(format!(
            "library: account={}",
            account.as_ref().map(|a| a.name.as_str()).unwrap_or("(none)")
        ));
        let mut lib = Library {
            signed_in: true,
            mock: false,
            account,
            ..Default::default()
        };
        // rustypipe first, but it often returns empty / errors when the
        // cookie jar is slightly off. Fall through to InnerTube browses
        // that match music.youtube.com itself.
        match pl {
            Ok(p) => lib.playlists = p.items.iter().map(playlist_from).collect(),
            Err(e) => crate::diag::log(format!("library rustypipe playlists: {e}")),
        }
        match al {
            Ok(a) => lib.albums = a.items.iter().map(album_from).collect(),
            Err(e) => crate::diag::log(format!("library rustypipe albums: {e}")),
        }
        match ar {
            Ok(a) => lib.artists = a.items.iter().map(artist_from).collect(),
            Err(e) => crate::diag::log(format!("library rustypipe artists: {e}")),
        }
        match hist {
            Ok(h) => {
                lib.recents = h.items.iter().map(|hi| track_from(&hi.item)).collect();
            }
            Err(e) => crate::diag::log(format!("library rustypipe history: {e}")),
        }

        let it = self.it();
        match liked {
            Ok(tracks) if !tracks.is_empty() => {
                crate::diag::log(format!("library innertube liked_videos: {} tracks", tracks.len()));
                lib.liked = tracks;
            }
            other => {
                if let Err(e) = &other {
                    crate::diag::log(format!("library innertube liked_videos: {e}"));
                }
                match self.rp.query().music_liked_tracks().await {
                    Ok(liked) => {
                        lib.liked = liked.tracks.items.iter().map(track_from).collect();
                        crate::diag::log(format!(
                            "library rustypipe liked fallback: {} tracks",
                            lib.liked.len()
                        ));
                    }
                    Err(e) => {
                        crate::diag::log(format!("library rustypipe liked: {e}"));
                        match self.rp.query().music_saved_tracks().await {
                            Ok(t) => lib.liked = t.items.iter().map(track_from).collect(),
                            Err(e2) => {
                                crate::diag::log(format!("library rustypipe saved tracks: {e2}"))
                            }
                        }
                    }
                }
            }
        }
        // Liked / saved playlists
        if lib.playlists.is_empty() {
            for id in [
                "FEmusic_liked_playlists",
                "FEmusic_library_landing",
            ] {
                match it.library_browse(id).await {
                    Ok((_, pls, _)) if !pls.is_empty() => {
                        crate::diag::log(format!("library innertube {id}: {} playlists", pls.len()));
                        // landing may mix albums - keep playlist-looking ids
                        for p in pls {
                            if lib.playlists.iter().any(|x| x.id == p.id) {
                                continue;
                            }
                            lib.playlists.push(p);
                        }
                    }
                    Ok((_, _, _)) => crate::diag::log(format!("library innertube {id}: empty")),
                    Err(e) => crate::diag::log(format!("library innertube {id}: {e}")),
                }
            }
        }
        if lib.albums.is_empty() {
            // ytmusicapi uses liked_albums; corpus_track_albums often 400s.
            for id in ["FEmusic_liked_albums"] {
                match it.library_browse(id).await {
                    Ok((_, albs, _)) if !albs.is_empty() => {
                        crate::diag::log(format!("library innertube {id}: {}", albs.len()));
                        lib.albums = albs;
                        break;
                    }
                    Ok((_, _, _)) => {
                        crate::diag::log(format!("library innertube {id}: empty"))
                    }
                    Err(e) => crate::diag::log(format!("library innertube {id}: {e}")),
                }
            }
        }
        if lib.artists.is_empty() {
            match it.library_browse("FEmusic_library_corpus_track_artists").await {
                Ok((_, _, arts)) => {
                    crate::diag::log(format!("library innertube artists: {}", arts.len()));
                    lib.artists = arts;
                }
                Err(e) => crate::diag::log(format!("library innertube artists: {e}")),
            }
        }
        if lib.recents.is_empty() {
            match it.library_browse("FEmusic_history").await {
                Ok((tracks, _, _)) => {
                    crate::diag::log(format!("library innertube history: {}", tracks.len()));
                    lib.recents = tracks;
                }
                Err(e) => crate::diag::log(format!("library innertube history: {e}")),
            }
        }
        // Enrich a handful first so the sidebar paints quickly; the rest keep
        // whatever single cover we already have until the next library refresh.
        self.enrich_playlist_covers(&mut lib.playlists, 10).await;
        self.harvest_cookies();
        crate::diag::log(format!(
            "library done: liked={} playlists={} albums={} artists={} recents={}",
            lib.liked.len(),
            lib.playlists.len(),
            lib.albums.len(),
            lib.artists.len(),
            lib.recents.len()
        ));
        Ok(lib)
    }

    pub async fn history(&self) -> Result<Vec<Track>> {
        if spotify::active() {
            return spotify::history().await;
        }
        let h = self
            .rp
            .query()
            .music_history()
            .await
            .map_err(|e| anyhow!("{e}"))?;
        Ok(h.items.iter().map(|hi| track_from(&hi.item)).collect())
    }

    /// Fill missing / mixart playlist covers from the first tracks (2×2 mosaic).
    /// `limit` caps how many playlists we fetch tiles for (sidebar paint speed).
    async fn enrich_playlist_covers(&self, playlists: &mut [PlaylistCard], limit: usize) {
        let mut need: Vec<usize> = Vec::new();
        for (i, p) in playlists.iter_mut().enumerate() {
            let pid = p.id.trim_start_matches("VL");
            if pid == "LM" || pid == "SE" {
                p.cover = None;
                p.covers.clear();
                continue;
            }
            if p.covers.len() >= 2
                && distinct_cover_count(&p.covers) == 1
                && p.cover.as_deref().is_some_and(usable_cover)
            {
                // Several sizes of the playlist's own art (e.g. Recap):
                // show that art once, not a mosaic of it.
                p.covers.clear();
                continue;
            }
            if distinct_cover_count(&p.covers) >= 2
                && !p.covers.iter().any(|u| u.contains("/pl_c/") || u.contains("/s_p/"))
            {
                // Keep only distinct tiles so the sidebar mosaic isn't 1 art × 4.
                let mut seen = std::collections::HashSet::new();
                p.covers.retain(|u| {
                    usable_cover(u) && seen.insert(thumb_dedupe_key(u))
                });
                p.covers.truncate(4);
                if p.cover.is_none() {
                    p.cover = p.covers.first().cloned();
                }
                continue;
            }
            if p.covers.is_empty()
                && p.cover.as_deref().is_some_and(|u| {
                    usable_cover(u) && !u.contains("/pl_c/") && !u.contains("/s_p/")
                })
            {
                continue;
            }
            need.push(i);
        }
        if need.is_empty() || limit == 0 {
            return;
        }
        need.truncate(limit);

        // Fetch up to 4 playlists at a time (was fully sequential before).
        let mut cursor = 0;
        while cursor < need.len() {
            let batch: Vec<usize> = need[cursor..].iter().copied().take(4).collect();
            cursor += batch.len();
            let ids: Vec<String> = batch.iter().map(|&i| playlists[i].id.clone()).collect();
            let (r0, r1, r2, r3) = tokio::join!(
                self.playlist_cover_tiles(&ids[0]),
                async {
                    if let Some(id) = ids.get(1) {
                        self.playlist_cover_tiles(id).await
                    } else {
                        Ok(Vec::new())
                    }
                },
                async {
                    if let Some(id) = ids.get(2) {
                        self.playlist_cover_tiles(id).await
                    } else {
                        Ok(Vec::new())
                    }
                },
                async {
                    if let Some(id) = ids.get(3) {
                        self.playlist_cover_tiles(id).await
                    } else {
                        Ok(Vec::new())
                    }
                },
            );
            let results = [r0, r1, r2, r3];
            for (slot, res) in results.into_iter().enumerate() {
                if slot >= batch.len() {
                    break;
                }
                let idx = batch[slot];
                match res {
                    Ok(tiles) if !tiles.is_empty() => {
                        let p = &mut playlists[idx];
                        if p.cover.as_deref().is_none_or(|u| !usable_cover(u)) {
                            p.cover = tiles.first().cloned();
                        }
                        if distinct_cover_count(&tiles) >= 2 {
                            p.covers = tiles;
                        } else {
                            // One unique art - single cover, no fake mosaic.
                            p.covers.clear();
                            if let Some(c) = tiles.into_iter().next() {
                                p.cover = Some(c);
                            }
                        }
                    }
                    Ok(_) => {}
                    Err(e) => {
                        crate::diag::log(format!("playlist cover {}: {e}", playlists[idx].id))
                    }
                }
            }
        }
    }

    async fn playlist_cover_tiles(&self, id: &str) -> Result<Vec<String>> {
        if id.trim_start_matches("VL").starts_with("RD") {
            let tracks = self.it().mix_tracks(id.trim_start_matches("VL")).await?;
            let mut seen = std::collections::HashSet::new();
            let mut tiles = Vec::new();
            for t in tracks.iter().take(12) {
                if let Some(c) = t.cover.clone() {
                    if seen.insert(thumb_dedupe_key(&c)) {
                        tiles.push(c);
                        if tiles.len() == 4 {
                            break;
                        }
                    }
                }
            }
            return Ok(tiles);
        }
        let p = match self.rp.query().music_playlist(id).await {
            Ok(p) => p,
            Err(e) => {
                // Private / owned playlists 404 anonymously and rustypipe
                // can't parse them signed in; read the page with the cookie
                // (same fallback as opening the playlist).
                if self.cookie_header().is_some() {
                    let bare = id.trim_start_matches("VL");
                    if let Ok(c) = self.it().playlist_page(bare).await {
                        let mut seen = std::collections::HashSet::new();
                        let mut tiles = Vec::new();
                        for t in c.tracks.iter().take(12) {
                            if let Some(u) = t.cover.clone().filter(|u| usable_cover(u)) {
                                if seen.insert(thumb_dedupe_key(&u)) {
                                    tiles.push(u);
                                    if tiles.len() == 4 {
                                        break;
                                    }
                                }
                            }
                        }
                        if tiles.is_empty() {
                            if let Some(u) = c.cover.filter(|u| usable_cover(u)) {
                                tiles.push(u);
                            }
                        }
                        return Ok(tiles);
                    }
                }
                return Err(anyhow!("{e}"));
            }
        };
        // Prefer distinct track covers for the 2×2 mosaic. YTM header
        // "collage" thumbs are often cropped strips that look broken in-app.
        let mut from_tracks = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for t in p.tracks.items.iter().take(12) {
            if let Some(c) = best_thumb(&t.cover) {
                let key = thumb_dedupe_key(&c);
                if seen.insert(key) {
                    from_tracks.push(c);
                    if from_tracks.len() == 4 {
                        break;
                    }
                }
            }
        }
        if from_tracks.len() >= 2 {
            return Ok(from_tracks);
        }
        let from_header = mosaic_covers(&p.thumbnail);
        if from_header.len() >= 2 {
            return Ok(from_header);
        }
        if let Some(c) = best_thumb(&p.thumbnail) {
            if usable_cover(&c) {
                return Ok(vec![c]);
            }
        }
        Ok(from_tracks)
    }

    /// Resolve a playable audio stream URL.
    ///
    /// rustypipe clients (iOS, then TV, then Android) are tried first so
    /// play can start in-process without spawning yt-dlp. Each URL is
    /// requested with the user-agent of the client that produced it -
    /// googlevideo 403s a mismatched UA, and those URLs are also bound to
    /// the requester's IP and an expiry. The sidecar is the last resort
    /// (never on Android/iOS). Fresh URLs are cached until they expire.
    /// YouTube said this song is gone (removed, copyright claim, private,
    /// terminated). Remembered for a few hours so the queue can skip it.
    /// For a local song: its file is gone.
    pub fn is_unavailable(&self, id: &str) -> bool {
        if self.cache.has_complete(id) {
            return false;
        }
        if local_files::is_local(id) {
            return true;
        }
        let mut g = unavailable().lock().unwrap();
        match g.get(id) {
            Some(at) if at.elapsed() < Duration::from_secs(6 * 3600) => true,
            Some(_) => {
                g.remove(id);
                false
            }
            None => false,
        }
    }

    pub async fn stream(&self, video_id: &str) -> Result<Stream> {
        if local_files::is_local(video_id) {
            return local_stream(video_id).await;
        }
        if spotify::is_spotify(video_id) {
            if self.cache.has_complete(video_id) {
                return Ok(Stream::from_disk(video_id));
            }
            if self.is_offline() {
                return Err(anyhow!("This song isn't downloaded"));
            }
            return spotify::stream(video_id).await;
        }
        if self.is_unavailable(video_id) {
            return Err(anyhow!("This song isn't available on YouTube anymore"));
        }
        // One resolve per song at a time: spamming Next used to start a
        // full client race (and a yt-dlp process) for every press.
        let gate = {
            let mut g = resolving().lock().unwrap();
            g.entry(video_id.to_string())
                .or_insert_with(|| std::sync::Arc::new(tokio::sync::Mutex::new(())))
                .clone()
        };
        let _held = gate.lock().await;
        let res = self.stream_inner(video_id).await;
        drop(_held);
        {
            let mut g = resolving().lock().unwrap();
            if g.get(video_id).is_some_and(|m| std::sync::Arc::strong_count(m) <= 2) {
                g.remove(video_id);
            }
        }
        res
    }

    async fn stream_inner(&self, video_id: &str) -> Result<Stream> {
        if self.is_unavailable(video_id) {
            return Err(anyhow!("This song isn't available on YouTube anymore"));
        }
        // A finished download needs no network at all - start instantly.
        if self.cache.has_complete(video_id) {
            let mut s = Stream::from_disk(video_id);
            // No network to ask, so read the length from the file itself;
            // without it the seek bar stays at 0:00.
            s.duration = crate::decode::file_duration(&self.cache.final_path(video_id));
            return Ok(s);
        }
        if self.is_offline() {
            return Err(anyhow!("Not downloaded - available when you're back online"));
        }
        if let Some(s) = self.cached_stream(video_id) {
            return Ok(s);
        }
        let s = self.resolve_stream_excluding(video_id, &[]).await?;
        self.put_stream(video_id, s.clone());
        Ok(s)
    }

    fn cached_stream(&self, id: &str) -> Option<Stream> {
        {
            let mut g = self.streams.lock().unwrap();
            if let Some(c) = g.get(id) {
                if stream_is_fresh(&c.stream, c.at) && c.stream.duration.is_some_and(|d| d > 0.0) {
                    return Some(c.stream.clone());
                }
            }
            g.remove(id);
        }
        if let Some(s) = self.resolve_disk.get(id, None) {
            self.streams.lock().unwrap().insert(
                id.to_string(),
                CachedStream {
                    stream: s.clone(),
                    at: Instant::now(),
                },
            );
            crate::diag::log(format!("resolve cache hit {id} ({})", s.label()));
            return Some(s);
        }
        None
    }

    fn put_stream(&self, id: &str, stream: Stream) {
        self.resolve_disk.put(id, &stream);
        self.streams.lock().unwrap().insert(
            id.to_string(),
            CachedStream {
                stream,
                at: Instant::now(),
            },
        );
    }

    fn evict_stream(&self, id: &str) {
        self.streams.lock().unwrap().remove(id);
        self.resolve_disk.evict(id);
    }

    /// Drop a cached stream URL and any partial audio so the next play
    /// re-resolves (used after a mid-play 403 or stall).
    pub fn invalidate(&self, id: &str) {
        let url = self
            .streams
            .lock()
            .unwrap()
            .get(id)
            .map(|c| c.stream.url.clone());
        self.evict_stream(id);
        self.cache.forget(id);
        // Only drop this track's body - wiping every incomplete download
        // killed prefetch/blend of the next songs and raced the current play.
        if let Some(url) = url {
            self.bodies.lock().unwrap().remove(&url);
        }
        eprintln!("stream cache: invalidated {id}");
    }

    /// Drop in-memory URL and in-flight body caches (tests / cold play).
    pub fn drop_url_cache(&self) {
        self.streams.lock().unwrap().clear();
        self.bodies.lock().unwrap().clear();
    }

    /// Empty the on-disk audio cache and any in-memory stream URLs.
    pub fn clear_play_cache(&self) {
        self.drop_url_cache();
        self.resolve_disk.clear();
        self.cache.clear();
    }

    async fn resolve_stream(&self, video_id: &str) -> Result<Stream> {
        self.resolve_stream_excluding(video_id, &[]).await
    }

    async fn resolve_stream_excluding(&self, video_id: &str, skip: &[&str]) -> Result<Stream> {
        match self.resolve_race(video_id, skip).await {
            Err(e) if !gone_err(&e.to_string()) && unblock_sources() => {
                crate::diag::log(format!("resolve {video_id}: {e}; trying every source again"));
                self.resolve_race(video_id, skip).await
            }
            r => r,
        }
    }

    async fn resolve_race(&self, video_id: &str, skip: &[&str]) -> Result<Stream> {
        local_files::youtube_only(video_id)?;
        let id = video_id.to_string();
        let skip_s: Vec<String> = skip.iter().map(|s| (*s).to_string()).collect();
        let skip_has = |n: &str| skip_s.iter().any(|s| s == n);

        // Race every client that can produce a playable URL in-process.
        // VISIONOS (no PO token, unobfuscated AAC) and ANDROID go first
        // alongside rustypipe iOS/TV. yt-dlp starts after 1.5s only if
        // nobody has a URL yet - and is cancelled the moment one does.
        // Also skipped for a while after its URLs kept getting 403 on
        // download: they resolve fine but can't be fetched, which used to
        // win every race and loop until "Can't play this track".
        let skip_it = (skip_has("visionos") && skip_has("android")) || innertube_blocked();
        let skip_yd = skip_has("yt-dlp");
        // rustypipe's URLs keep getting 403 too: don't wait on them.
        let skip_rp = !skip_yd && rustypipe_blocked();
        let players = &self.players;
        let id1 = id.clone();
        let innertube_fut = async {
            if skip_it {
                return Err(anyhow!("innertube skipped"));
            }
            players.race(&id1).await
        };

        let rp2 = self.rp.clone();
        let id2 = id.clone();
        let skip_ref_owned = skip_s.clone();
        let rustypipe_fut = async move {
            if skip_rp {
                return Err(anyhow!("rustypipe skipped"));
            }
            // Let VISIONOS (no PO token, real AAC) try first. rustypipe iOS
            // often returns a URL sooner that then 403s or is slower to first
            // sound, and winning the race with it puts us back on yt-dlp.
            tokio::time::sleep(Duration::from_millis(900)).await;
            let skip_ref: Vec<&str> = skip_ref_owned.iter().map(|s| s.as_str()).collect();
            rustypipe_stream(&rp2, &id2, &skip_ref).await
        };

        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            let ytdlp_enabled = !skip_yd;
            let cookies = if self.cookies_file.exists() {
                Some(self.cookies_file.clone())
            } else {
                None
            };
            let q = self.quality();
            let vid = id.clone();
            // Wake yt-dlp early when innertube hits an age-gate - VISIONOS /
            // ANDROID cannot unlock those, and waiting out rustypipe only
            // delays the sidecar that actually can (cookies + JS runtime).
            let age_kick = std::sync::Arc::new(tokio::sync::Notify::new());
            let age_kick_yd = age_kick.clone();
            // Nobody else is in the race: start yt-dlp now, not in 1.5 s.
            let head_start = if skip_it && skip_rp { 0 } else { 1500 };
            let ytdlp_fut = async move {
                if !ytdlp_enabled {
                    return Err(anyhow!("yt-dlp skipped"));
                }
                tokio::select! {
                    _ = age_kick_yd.notified() => {}
                    _ = tokio::time::sleep(Duration::from_millis(head_start)) => {}
                }
                ytdlp_stream(&vid, cookies.as_deref(), &q).await
            };
            tokio::pin!(innertube_fut, rustypipe_fut, ytdlp_fut);
            let mut it_done = false;
            let mut rp_done = false;
            let mut yd_done = false;
            let mut last = None;
            loop {
                tokio::select! {
                    r = &mut innertube_fut, if !it_done => {
                        it_done = true;
                        match r {
                            Ok(s) => {
                                crate::diag::log(format!("resolve {video_id}: {} won", s.label()));
                                return Ok(s);
                            }
                            Err(e) => {
                                let msg = e.to_string();
                                crate::diag::log(format!("resolve {video_id}: innertube {msg}"));
                                if gone_err(&msg) {
                                    // No other client can play a removed
                                    // video: don't wait for rustypipe or
                                    // spawn yt-dlp just to hear it again.
                                    unavailable()
                                        .lock()
                                        .unwrap()
                                        .insert(video_id.to_string(), Instant::now());
                                    crate::diag::log(format!("resolve {video_id}: gone, skipping other clients"));
                                    return Err(anyhow!("This song isn't available on YouTube anymore"));
                                }
                                if age_or_login_err(&msg) {
                                    age_kick.notify_one();
                                }
                                last = Some(e);
                            }
                        }
                    }
                    r = &mut rustypipe_fut, if !rp_done => {
                        rp_done = true;
                        match r {
                            Ok(s) => {
                                crate::diag::log(format!("resolve {video_id}: {} won", s.label()));
                                return Ok(s);
                            }
                            Err(e) => {
                                crate::diag::log(format!("resolve {video_id}: rustypipe {e}"));
                                last = Some(e);
                            }
                        }
                    }
                    r = &mut ytdlp_fut, if !yd_done => {
                        yd_done = true;
                        match r {
                            Ok(s) => {
                                crate::diag::log(format!("resolve {video_id}: yt-dlp won (sidecar, delayed)"));
                                return Ok(s);
                            }
                            Err(e) => {
                                crate::diag::log(format!("resolve {video_id}: yt-dlp {e}"));
                                last = Some(e);
                            }
                        }
                    }
                    else => break,
                }
            }
            Err(last.unwrap_or_else(|| anyhow!("no client resolved {video_id}")))
        }

        #[cfg(any(target_os = "android", target_os = "ios"))]
        {
            match innertube_fut.await {
                Ok(s) => return Ok(s),
                Err(e) => crate::diag::log(format!("resolve {video_id}: innertube {e}")),
            }
            rustypipe_fut.await
        }
    }

    /// Start a progressive download and return once enough of the file is
    /// present to probe and begin decoding (see `READY_BYTES`). The rest
    /// continues in the background.
    ///
    /// On 403/410 (expired or IP-bound URL, or a client/UA mismatch) the
    /// cached URL is dropped and the next client - then the yt-dlp sidecar
    /// - is tried, without surfacing the failure unless every path fails.
    pub async fn start_audio(
        &self,
        video_id: &str,
        stream: &Stream,
    ) -> Result<std::sync::Arc<crate::decode::GrowingBody>> {
        if local_files::is_local(video_id) {
            // Not kept in `bodies`: a lossless file is large and quick to read again.
            let (cache, id) = (self.cache.clone(), video_id.to_string());
            let bytes = tokio::task::spawn_blocking(move || cache.read_complete(&id)).await?;
            let bytes = bytes.ok_or_else(|| anyhow!(local_files::MISSING))?;
            crate::decode::note_audio_head(video_id, &bytes[..bytes.len().min(16)]);
            crate::decode::set_origin(video_id, "local");
            return Ok(crate::decode::GrowingBody::from_complete(bytes));
        }
        if spotify::is_spotify(video_id) {
            #[cfg(feature = "spotify")]
            if spotify::soloist::wait_ready(Duration::from_secs(8)).await {
                // Spotify's own Soloist plays the song; Tarn's player runs a
                // silent stand-in of the same length and Soloist follows it.
                let secs = match stream.duration {
                    Some(d) if d > 0.0 => d,
                    _ => spotify::track_info(video_id).await?.duration.unwrap_or(240) as f64,
                };
                crate::decode::set_lossless(video_id, false);
                crate::decode::set_origin(video_id, "soloist");
                return Ok(crate::decode::GrowingBody::from_complete(spotify::soloist::silence(secs)));
            }
            return self.start_spotify(video_id).await;
        }
        if !video_id.is_empty() {
            if let Some(bytes) = self.cache.read_complete(video_id) {
                if looks_like_audio(&bytes) {
                    let body = crate::decode::GrowingBody::from_complete(bytes);
                    self.remember_body(&stream.url, body.clone());
                    return Ok(body);
                }
                self.cache.forget(video_id);
            }
        }

        let mut stream = stream.clone();
        // The on-disk copy was unusable (checked above) - go to the network.
        if stream.url.starts_with("cache://") {
            if self.is_offline() {
                return Err(anyhow!("Downloaded file is damaged - reconnect to repair it"));
            }
            self.evict_stream(video_id);
            stream = self.resolve_stream(video_id).await?;
            self.put_stream(video_id, stream.clone());
        }
        if !stream_is_fresh(&stream, Instant::now()) {
            self.evict_stream(video_id);
            stream = self.resolve_stream(video_id).await?;
            self.put_stream(video_id, stream.clone());
        }

        let mut skipped: Vec<&str> = Vec::new();
        if !stream.client.is_empty() {
            skipped.push(stream.client);
        }
        loop {
            match self.try_start(&stream, video_id).await {
                Ok(body) => return Ok(body),
                Err(e) => {
                    if !is_freshness_error(&e) {
                        return Err(e);
                    }
                    eprintln!(
                        "audio {}: {e} ({}); trying the next client",
                        video_id,
                        stream.label()
                    );
                    self.forget_attempt(video_id, &stream);
                    match self.resolve_stream_excluding(video_id, &skipped).await {
                        Ok(next) => {
                            if !next.client.is_empty() && !skipped.contains(&next.client) {
                                skipped.push(next.client);
                            } else if next.client == "yt-dlp" && !skipped.contains(&"yt-dlp") {
                                skipped.push("yt-dlp");
                            } else {
                                return Err(e);
                            }
                            self.put_stream(video_id, next.clone());
                            stream = next;
                        }
                        Err(e2) => {
                            eprintln!("audio {video_id}: no more clients: {e2}");
                            return Err(e);
                        }
                    }
                }
            }
        }
    }

    /// A Spotify song: from the cache, from a fetch already running, or a
    /// new fetch through librespot.
    async fn start_spotify(&self, id: &str) -> Result<std::sync::Arc<crate::decode::GrowingBody>> {
        if let Some(bytes) = self.cache.read_complete(id) {
            if looks_like_audio(&bytes) && spotify::cached_ok(id, &self.quality(), &bytes[..bytes.len().min(16)]) {
                crate::decode::note_audio_head(id, &bytes[..bytes.len().min(16)]);
                crate::decode::set_origin(id, "spotify");
                return Ok(crate::decode::GrowingBody::from_complete(bytes));
            }
            // Damaged, or lossy while lossless is asked for: fetch again.
            if !self.is_offline() {
                self.cache.forget(id);
            } else if looks_like_audio(&bytes) {
                crate::decode::set_origin(id, "spotify");
                return Ok(crate::decode::GrowingBody::from_complete(bytes));
            }
        }
        let key = format!("spotify://{id}");
        if let Some(existing) = self.existing_body(&key) {
            crate::decode::set_origin(id, "spotify");
            existing.wait_ready().await?;
            return Ok(existing);
        }
        if self.is_offline() {
            return Err(anyhow!("This song isn't downloaded"));
        }
        // One fetch per song: a prefetch and a click can arrive together.
        let gate = {
            let mut g = resolving().lock().unwrap();
            g.entry(key.clone()).or_insert_with(|| std::sync::Arc::new(tokio::sync::Mutex::new(()))).clone()
        };
        let held = gate.lock().await;
        let body = match self.existing_body(&key) {
            Some(b) => b,
            None if spotify::audio_refused() => {
                drop(held);
                return Box::pin(self.spotify_from_youtube(id)).await;
            }
            None => match spotify::start_audio(id, &self.quality(), Some(self.cache.clone())).await {
                Ok(b) => {
                    self.remember_body(&key, b.clone());
                    b
                }
                // Refused, or any other Spotify failure: the same song
                // from YouTube Music, else Spotify's own error.
                Err(e) => {
                    eprintln!("spotify audio {id}: {e}; playing it from YouTube");
                    drop(held);
                    return Box::pin(self.spotify_from_youtube(id)).await.map_err(|yt| {
                        eprintln!("spotify audio {id}: YouTube didn't have it either: {yt}");
                        e
                    });
                }
            },
        };
        drop(held);
        crate::decode::set_origin(id, "spotify");
        body.wait_ready().await?;
        Ok(body)
    }

    /// Spotify won't give this account its audio (it refuses the keys to some
    /// accounts): play the same song from YouTube Music instead, found by
    /// artist, title and length.
    async fn spotify_from_youtube(&self, id: &str) -> Result<std::sync::Arc<crate::decode::GrowingBody>> {
        let known = yt_twins().lock().unwrap().get(id).cloned();
        let yt = match known {
            Some(v) => v,
            None => {
                let t = spotify::track_info(id).await?;
                let q = format!("{} {}", t.artists.first().cloned().unwrap_or_default(), t.title);
                let found = self.search_tracks_yt(&q).await?;
                let pick = best_twin(&t, &found).ok_or_else(|| anyhow!("Couldn't find this song on YouTube Music"))?;
                yt_twins().lock().unwrap().insert(id.to_string(), pick.clone());
                pick
            }
        };
        crate::decode::set_lossless(id, false);
        crate::decode::set_origin(id, "youtube");
        let stream = self.stream(&yt).await?;
        Box::pin(self.start_audio(&yt, &stream)).await
    }

    async fn try_start(
        &self,
        stream: &Stream,
        video_id: &str,
    ) -> Result<std::sync::Arc<crate::decode::GrowingBody>> {
        if let Some(existing) = self.existing_body(&stream.url) {
            existing.wait_ready().await?;
            return Ok(existing);
        }
        let body = self.spawn_download(video_id, stream);
        body.wait_ready().await?;
        Ok(body)
    }

    fn forget_attempt(&self, video_id: &str, stream: &Stream) {
        self.evict_stream(video_id);
        self.bodies.lock().unwrap().remove(&stream.url);
        if !video_id.is_empty() {
            self.cache.forget(video_id);
        }
    }

    fn existing_body(
        &self,
        url: &str,
    ) -> Option<std::sync::Arc<crate::decode::GrowingBody>> {
        let b = self.bodies.lock().unwrap().get(url).cloned()?;
        if b.error().is_some() {
            return None;
        }
        Some(b)
    }

    /// Keep a few recent song bodies around (current, next, prefetch) and let
    /// the rest go. Every entry is a whole song in RAM: bodies read back from
    /// the disk cache and failed downloads used to stay here forever, so a
    /// long session grew by ~4 MB per song played. Bodies still in use are
    /// shared (Arc) and stay alive with whoever is playing them.
    fn remember_body(&self, url: &str, body: std::sync::Arc<crate::decode::GrowingBody>) {
        const KEEP: usize = 8;
        let mut g = self.bodies.lock().unwrap();
        g.insert(url.to_string(), body);
        if g.len() <= KEEP {
            return;
        }
        // Finished or failed first, then anything only this map holds.
        let mut drop: Vec<String> = g
            .iter()
            .filter(|(k, b)| k.as_str() != url && (b.is_done() || b.error().is_some()))
            .map(|(k, _)| k.clone())
            .collect();
        drop.truncate(g.len() - KEEP);
        for k in &drop {
            g.remove(k);
        }
        if g.len() > KEEP {
            let idle: Vec<String> = g
                .iter()
                .filter(|(k, b)| k.as_str() != url && std::sync::Arc::strong_count(b) == 1)
                .map(|(k, _)| k.clone())
                .take(g.len() - KEEP)
                .collect();
            for k in idle {
                g.remove(&k);
            }
        }
    }

    fn spawn_download(
        &self,
        video_id: &str,
        stream: &Stream,
    ) -> std::sync::Arc<crate::decode::GrowingBody> {
        if let Some(existing) = self.existing_body(&stream.url) {
            return existing;
        }
        let body = crate::decode::GrowingBody::new();
        // Only resume a partial if we're still on the same URL family -
        // a 403 fallback is a new file and cannot be ranged from the old
        // prefix. `forget_attempt` already deleted the part in that case.
        if !video_id.is_empty() {
            if let Some((path, _)) = self.cache.partial(video_id) {
                if let Ok(bytes) = std::fs::read(&path) {
                    if looks_like_audio(&bytes) || bytes.len() > 4096 {
                        body.append(&bytes);
                    }
                }
            }
        }
        self.remember_body(&stream.url, body.clone());
        let stream = stream.clone();
        let body2 = body.clone();
        let cache = self.cache.clone();
        let id = video_id.to_string();
        let rp = self.rp.clone();
        let cookies_file = self.cookies_file.clone();
        let quality = self.quality();
        let players = self.players.clone();
        tokio::spawn(async move {
            let c = if id.is_empty() {
                None
            } else {
                Some((cache, id.clone()))
            };
            if let Err(e) =
                download_into(&stream, &body2, c, &rp, &id, &cookies_file, &quality, Some(players)).await
            {
                if !id.is_empty() {
                    failed_downloads().lock().unwrap().insert(id.clone(), Instant::now());
                }
                body2.fail(e.to_string());
            } else {
                body2.finish();
            }
        });
        body
    }

    /// Resolve the stream and fully download it into the disk cache.
    pub async fn prefetch(&self, video_id: &str) {
        if local_files::is_local(video_id) || self.cache.has_complete(video_id) || self.is_offline() {
            return;
        }
        // A song whose download just failed every way is not retried in the
        // background over and over (that hammering is what makes YouTube
        // stricter); playing it on purpose still tries again.
        if failed_downloads()
            .lock()
            .unwrap()
            .get(video_id)
            .is_some_and(|t| t.elapsed() < Duration::from_secs(10 * 60))
        {
            return;
        }
        if let Ok(stream) = self.stream(video_id).await {
            if let Ok(body) = self.start_audio(video_id, &stream).await {
                let _ = body.wait_done().await;
            }
        }
    }

    /// Wait for a complete download (diagnostics).
    pub async fn fetch_audio(&self, stream: &Stream) -> Result<std::sync::Arc<Vec<u8>>> {
        let body = self.start_audio("", stream).await?;
        body.wait_done().await?;
        Ok(std::sync::Arc::new(body.snapshot()))
    }
}

#[derive(Debug, Clone)]
pub struct Stream {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub duration: Option<f64>,
    pub source: &'static str,
    pub mime: Option<String>,
    /// Client that produced the URL: "ios", "tv", "android", "yt-dlp".
    pub client: &'static str,
    /// Unix timestamp from the `expire=` query param, if present.
    pub expire: Option<u64>,
}

impl Stream {
    /// Placeholder for audio that is already fully on disk.
    pub fn from_disk(id: &str) -> Self {
        Stream {
            url: format!("cache://{id}"),
            headers: Vec::new(),
            duration: None,
            source: "disk",
            mime: Some("audio/mp4".into()),
            client: "",
            expire: None,
        }
    }

    pub fn label(&self) -> String {
        if self.client.is_empty() {
            self.source.to_string()
        } else {
            format!("{}-{}", self.source, self.client)
        }
    }

    pub fn itag(&self) -> Option<u64> {
        url_query_u64(&self.url, "itag")
    }
}

fn stream_is_fresh(stream: &Stream, at: Instant) -> bool {
    let expire = stream.expire.or_else(|| url_expire(&stream.url));
    if let Some(exp) = expire {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        return now + 90 < exp;
    }
    at.elapsed() < STREAM_TTL
}

fn url_query_u64(url: &str, key: &str) -> Option<u64> {
    let q = url.split_once('?').map(|(_, q)| q).unwrap_or(url);
    let prefix = format!("{key}=");
    for pair in q.split('&') {
        if let Some(v) = pair.strip_prefix(&prefix) {
            return v.parse().ok();
        }
    }
    None
}

fn url_expire(url: &str) -> Option<u64> {
    let q = url.split_once('?').map(|(_, q)| q).unwrap_or(url);
    for pair in q.split('&') {
        if let Some(v) = pair.strip_prefix("expire=") {
            return v.parse().ok();
        }
    }
    // Path-style: /expire/1234567890/
    if let Some(i) = url.find("/expire/") {
        let rest = &url[i + 8..];
        let val = rest.split(&['/', '?', '&'][..]).next()?;
        return val.parse().ok();
    }
    None
}

fn is_freshness_error(e: &anyhow::Error) -> bool {
    let s = e.to_string().to_ascii_lowercase();
    s.contains("403")
        || s.contains("401")
        || s.contains("410")
        || s.contains("expired")
        || s.contains("forbidden")
}

/// Stream of one of the user's own files: nothing to resolve.
async fn local_stream(id: &str) -> Result<Stream> {
    let mut s = Stream::from_disk(id);
    let id = id.to_string();
    // The file may sit on a slow network drive.
    let (there, duration) = tokio::task::spawn_blocking(move || (local_files::exists(&id), local_files::duration(&id))).await?;
    if !there {
        return Err(anyhow!(local_files::MISSING));
    }
    s.duration = duration;
    s.mime = None;
    Ok(s)
}

/// Spotify song id → the YouTube Music song played in its place.
fn yt_twins() -> &'static std::sync::Mutex<std::collections::HashMap<String, String>> {
    static M: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, String>>> = std::sync::OnceLock::new();
    M.get_or_init(Default::default)
}

/// The YouTube song that is the Spotify one: same title words and an artist
/// in common, closest in length; else the first result close in length.
fn best_twin(want: &Track, found: &[Track]) -> Option<String> {
    let norm = |s: &str| s.to_lowercase().chars().filter(|c| c.is_alphanumeric() || c.is_whitespace()).collect::<String>();
    let title = norm(want.title.split(" (").next().unwrap_or(&want.title));
    let artists: Vec<String> = want.artists.iter().map(|a| norm(a)).collect();
    let len_gap = |t: &Track| match (want.duration, t.duration) {
        (Some(a), Some(b)) => a.abs_diff(b),
        _ => 30,
    };
    let fits = |t: &Track| len_gap(t) <= 15 && !t.id.is_empty() && !t.is_episode;
    found
        .iter()
        .filter(|t| fits(t) && norm(&t.title).contains(title.trim()) && t.artists.iter().any(|a| artists.contains(&norm(a))))
        .min_by_key(|t| len_gap(t))
        .or_else(|| found.iter().filter(|t| fits(t)).min_by_key(|t| len_gap(t)))
        .map(|t| t.id.clone())
}

/// YouTube Music can't take a Spotify song or playlist.
fn not_spotify(id: &str) -> Result<()> {
    if spotify::is_spotify(id) {
        anyhow::bail!("Not available for Spotify songs and playlists");
    }
    Ok(())
}

/// A Spotify playlist, or Liked Songs while Spotify is the source.
fn spotify_playlist(id: &str) -> bool {
    spotify::is_spotify(id) || (spotify::active() && matches!(id, "LM" | "VLLM"))
}

fn looks_like_audio(bytes: &[u8]) -> bool {
    if bytes.len() < 12 {
        return false;
    }
    if bytes.len() >= 8 && &bytes[4..8] == b"ftyp" {
        return true;
    }
    matches!(
        bytes,
        [b'I', b'D', b'3', ..] | [b'O', b'g', b'g', b'S', ..] | [b'f', b'L', b'a', b'C', ..] | [b'R', b'I', b'F', b'F', ..]
    ) || (bytes[0] == 0xFF && bytes[1] & 0xE0 == 0xE0)
}

fn is_freshness_status(status: reqwest::StatusCode) -> bool {
    matches!(status.as_u16(), 401 | 403 | 410)
}

fn cache_dir() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("tarn")
}

fn tighten_cache(dir: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(rd) = std::fs::read_dir(dir) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_file() {
                    let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600));
                }
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
    }
}

pub fn track_from(t: &TrackItem) -> Track {
    let mut track = Track {
        id: t.id.clone(),
        title: t.name.clone(),
        artists: t.artists.iter().map(|a| a.name.clone()).collect(),
        artist_ids: t.artists.iter().filter_map(|a| a.id.clone()).collect(),
        album: t.album.as_ref().map(|a| a.name.clone()),
        album_id: t.album.as_ref().map(|a| a.id.clone()),
        duration: t.duration.map(normalize_duration),
        cover: best_thumb(&t.cover),
        is_video: matches!(t.track_type, TrackType::Video),
        is_episode: matches!(t.track_type, TrackType::Episode),
    };
    track.ensure_cover();
    track
}

fn artist_from(a: &ArtistItem) -> ArtistCard {
    ArtistCard {
        id: a.id.clone(),
        name: a.name.clone(),
        cover: best_thumb(&a.avatar),
        subscribers: a.subscriber_count,
    }
}

fn mix_collection(id: &str, name: Option<String>, tracks: Vec<Track>) -> Collection {
    let n = tracks.len() as u64;
    let mut c = Collection {
        kind: "playlist".into(),
        id: id.to_string(),
        playlist_id: Some(id.to_string()),
        name: name.unwrap_or_else(|| "Mix".into()),
        cover: tracks.first().and_then(|t| t.cover.clone()),
        artists: Vec::new(),
        artist_ids: Vec::new(),
        author: None,
        year: None,
        description: None,
        track_count: Some(n),
        album_type: None,
        tracks,
        related: Vec::new(),
        owned: false,
        saved: false,
    };
    stamp_missing_track_covers(&mut c);
    c
}

fn playlist_from(p: &MusicPlaylistItem) -> PlaylistCard {
    let covers = mosaic_covers(&p.thumbnail);
    let cover = covers
        .first()
        .cloned()
        .or_else(|| best_thumb(&p.thumbnail).filter(|u| usable_cover(u)));
    PlaylistCard {
        id: podcast_id(p),
        name: p.name.clone(),
        cover,
        covers,
        album_type: p.is_podcast.then(|| "Podcast".to_string()),
        track_count: p.track_count,
        subtitle: p.channel.as_ref().map(|c| c.name.clone()),
        author: p.channel.as_ref().map(|c| c.name.clone()),
        from_ytm: Some(p.from_ytm),
        ..Default::default()
    }
}

fn album_from(a: &AlbumItem) -> PlaylistCard {
    PlaylistCard {
        id: a.id.clone(),
        name: a.name.clone(),
        cover: best_thumb(&a.cover),
        track_count: None,
        subtitle: Some(
            a.artists
                .iter()
                .map(|x| x.name.as_str())
                .collect::<Vec<_>>()
                .join(", "),
        ),
        year: a.year,
        album_type: Some(album_type_str(a.album_type)),
        ..Default::default()
    }
}

fn track_item(t: &TrackItem) -> ShelfItem {
    let tr = track_from(t);
    ShelfItem {
        kind: if tr.is_video { "video" } else { "track" }.into(),
        id: tr.id,
        title: tr.title,
        subtitle: Some(tr.artists.join(", ")),
        cover: tr.cover,
        artists: tr.artists,
        artist_ids: tr.artist_ids,
        album: tr.album,
        album_id: tr.album_id,
        duration: tr.duration,
        is_video: tr.is_video,
        is_episode: tr.is_episode,
        ..Default::default()
    }
}

/// Podcast shows open through their `MPSP…` id (see `Ytm::playlist`).
fn podcast_id(p: &MusicPlaylistItem) -> String {
    if p.is_podcast && !p.id.starts_with("MPSP") {
        format!("MPSP{}", p.id)
    } else {
        p.id.clone()
    }
}

fn artist_item(a: &ArtistItem) -> ShelfItem {
    ShelfItem {
        kind: "artist".into(),
        id: a.id.clone(),
        title: a.name.clone(),
        cover: best_thumb(&a.avatar),
        ..Default::default()
    }
}

fn playlist_item(p: &MusicPlaylistItem) -> ShelfItem {
    ShelfItem {
        kind: "playlist".into(),
        id: podcast_id(p),
        title: p.name.clone(),
        subtitle: p.channel.as_ref().map(|c| c.name.clone()),
        cover: best_thumb(&p.thumbnail),
        track_count: p.track_count,
        ..Default::default()
    }
}

fn album_item(a: &AlbumItem) -> ShelfItem {
    ShelfItem {
        kind: "album".into(),
        id: a.id.clone(),
        title: a.name.clone(),
        subtitle: Some(
            a.artists
                .iter()
                .map(|x| x.name.as_str())
                .collect::<Vec<_>>()
                .join(", "),
        ),
        cover: best_thumb(&a.cover),
        year: a.year,
        album_type: Some(album_type_str(a.album_type)),
        artists: a.artists.iter().map(|x| x.name.clone()).collect(),
        artist_ids: a.artists.iter().filter_map(|x| x.id.clone()).collect(),
        ..Default::default()
    }
}

fn music_item_to_shelf(i: &MusicItem) -> ShelfItem {
    match i {
        MusicItem::Track(t) => track_item(t),
        MusicItem::Album(a) => album_item(a),
        MusicItem::Artist(a) => artist_item(a),
        MusicItem::Playlist(p) => playlist_item(p),
        MusicItem::User(u) => ShelfItem {
            kind: "artist".into(),
            id: u.id.clone(),
            title: u.name.clone(),
            cover: best_thumb(&u.avatar),
            ..Default::default()
        },
    }
}

fn album_type_str(t: AlbumType) -> String {
    match t {
        AlbumType::Ep => "EP",
        AlbumType::Single => "Single",
        AlbumType::Audiobook => "Audiobook",
        AlbumType::Show => "Show",
        _ => "Album",
    }
    .into()
}

fn argb_to_hex(c: u32) -> String {
    format!("#{:06X}", c & 0x00FF_FFFF)
}

/// Album/playlist rows often omit per-track art; copy the collection cover
/// so the player bar has the same image the track list already shows.
fn stamp_missing_track_covers(c: &mut Collection) {
    let album = c.cover.clone().filter(|u| usable_cover(u));
    for t in &mut c.tracks {
        if t.cover.as_deref().is_none_or(|u| !usable_cover(u)) {
            if let Some(cover) = album.clone() {
                t.cover = Some(cover);
            }
        }
        t.ensure_cover();
    }
}

fn best_thumb(thumbs: &[Thumbnail]) -> Option<String> {
    // Prefer a mid/large candidate from the API - do not rewrite size here.
    // Aggressive =w512 upgrades often 404; the frontend sizedCover handles DPR.
    let t = thumbs
        .iter()
        .filter(|t| usable_cover(&t.url))
        .max_by_key(|t| t.width.max(t.height))?;
    Some(t.url.clone())
}

/// True when the URL can load in the Tauri webview without YTM cookies.
fn usable_cover(url: &str) -> bool {
    if url.is_empty() || !url.starts_with("http") {
        return false;
    }
    // Needs music.youtube.com session cookies - broken in the app webview.
    if url.contains("music.youtube.com/image/") || url.contains("/mixart") {
        return false;
    }
    true
}

/// Distinct cover tiles for a playlist mosaic (max 4).
fn mosaic_covers(thumbs: &[Thumbnail]) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for t in thumbs {
        if !usable_cover(&t.url) {
            continue;
        }
        let key = thumb_dedupe_key(&t.url);
        if seen.insert(key) {
            out.push(t.url.clone());
            if out.len() == 4 {
                break;
            }
        }
    }
    out
}

fn thumb_dedupe_key(url: &str) -> String {
    // i.ytimg.com/vi/VIDEO_ID/... → prefer one tile per video
    if let Some(rest) = url.split("/vi/").nth(1) {
        if let Some(id) = rest.split('/').next() {
            if id.len() == 11 {
                return id.to_string();
            }
        }
    }
    let base = url.split('?').next().unwrap_or(url);
    // Same art at =w60 / =w120 / =s88… used to fill all 4 mosaic slots.
    if let Some(i) = base.rfind('=') {
        let prefix = &base[..i];
        if prefix.contains("googleusercontent.com")
            || prefix.contains("ggpht.com")
            || prefix.contains("yt3.")
            || prefix.contains("google.com/image")
        {
            return prefix.to_string();
        }
    }
    strip_size_suffix(base)
}

/// `.../YEARLY_REVIEW_2026_226x226.png` and `..._544x544.png` are one art
/// at two sizes (YouTube lists both as the playlist's thumbnails).
fn strip_size_suffix(base: &str) -> String {
    let (stem, ext) = match base.rfind('.') {
        Some(dot) if dot > base.rfind('/').unwrap_or(0) => (&base[..dot], &base[dot..]),
        _ => (base, ""),
    };
    if let Some(us) = stem.rfind('_') {
        let size = &stem[us + 1..];
        if let Some((w, h)) = size.split_once('x') {
            let num = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
            if num(w) && num(h) {
                return format!("{}{ext}", &stem[..us]);
            }
        }
    }
    base.to_string()
}

fn distinct_cover_count(urls: &[String]) -> usize {
    let mut seen = std::collections::HashSet::new();
    urls.iter()
        .filter(|u| usable_cover(u) && seen.insert(thumb_dedupe_key(u)))
        .count()
}

fn best_thumb_wide(thumbs: &[Thumbnail]) -> Option<String> {
    let t = thumbs.iter().max_by_key(|t| t.width)?;
    let u = &t.url;
    // Channel avatars (yt3) only accept =sN-…, not the album-art w/h suffix.
    if is_yt3(u) {
        return Some(resize_yt3(u, 1280));
    }
    if u.contains("googleusercontent.com") || u.contains("ggpht.com") {
        if let Some(i) = u.rfind('=') {
            return Some(format!("{}=w1280-h400-p-l90-rj", &u[..i]));
        }
    }
    Some(upgrade_cover(u))
}

fn is_yt3(url: &str) -> bool {
    url.contains("yt3.ggpht.com") || url.contains("yt3.googleusercontent.com")
}

fn resize_yt3(url: &str, size: u32) -> String {
    let base = url.rfind('=').map(|i| &url[..i]).unwrap_or(url);
    format!("{base}=s{size}-c-k-c0x00ffffff-no-rj")
}

pub fn upgrade_cover(url: &str) -> String {
    // Signed / special playlist paths break if rewritten.
    if url.contains("sqp=") || url.contains("/pl_c/") || url.contains("/s_p/") {
        return url.to_string();
    }
    if url.contains("music.youtube.com/image/") || url.contains("/mixart") {
        return url.to_string();
    }
    if is_yt3(url) {
        // Avatars use =sN-c-k-…; playlist/album art on yt3 uses =wN-hN-…
        if url.contains("-c-k-") {
            return resize_yt3(url, 512);
        }
        if let Some(i) = url.rfind('=') {
            return format!("{}=w512-h512-l90-rj", &url[..i]);
        }
        return resize_yt3(url, 512);
    }
    if url.contains("googleusercontent.com") || url.contains("ggpht.com") {
        if let Some(i) = url.rfind('=') {
            return format!("{}=w512-h512-l90-rj", &url[..i]);
        }
    }
    if url.contains("i.ytimg.com") && url.contains("/default.jpg") {
        return url.replace("/default.jpg", "/hqdefault.jpg");
    }
    url.to_string()
}

/// googlevideo URLs carry `dur=<seconds>`; use it when the player response
/// has no duration (long videos often omit it).
fn url_dur_secs(url: &str) -> Option<f64> {
    url.split_once('?')?
        .1
        .split('&')
        .find_map(|p| p.strip_prefix("dur="))
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|d| *d > 0.0)
}

fn normalize_duration(d: u32) -> u32 {
    // rustypipe reports seconds. Only treat absurd values (> ~11 days) as
    // milliseconds - the old 10_000 cut-off broke every track over 2h46m.
    if d > 1_000_000 {
        d / 1000
    } else {
        d
    }
}

fn dedup_tracks(tracks: Vec<Track>) -> Vec<Track> {
    let mut seen = std::collections::HashSet::new();
    tracks
        .into_iter()
        .filter(|t| !t.id.is_empty() && seen.insert(t.id.clone()))
        .collect()
}

pub fn seed_first(mut tracks: Vec<Track>, seed: Option<Track>, id: &str) -> Vec<Track> {
    tracks = dedup_tracks(tracks);
    if let Some(pos) = tracks.iter().position(|t| t.id == id) {
        if pos != 0 {
            let t = tracks.remove(pos);
            tracks.insert(0, t);
        }
    } else if let Some(s) = seed {
        if s.id == id {
            tracks.insert(0, s);
        }
    }
    tracks
}

#[allow(clippy::too_many_arguments)]
async fn download_into(
    stream: &Stream,
    body: &crate::decode::GrowingBody,
    cache: Option<(std::sync::Arc<crate::cache::AudioCache>, String)>,
    rp: &RustyPipe,
    video_id: &str,
    cookies_file: &std::path::Path,
    quality: &str,
    players: Option<std::sync::Arc<PlayerHub>>,
) -> Result<()> {
    // A second Range on the same googlevideo URL is what 403s after ~1 MiB
    // when the client has no GVS PO token. VISIONOS (and often others) will
    // serve the *entire* file on a single closed-range request; GrowingBody
    // still signals ready at 256 KiB so first-sound is not delayed.
    const FIRST: u64 = 256 * 1024;
    const CHUNK: u64 = 2 * 1024 * 1024;
    if let Some(n) = url_query_u64(&stream.url, "clen") {
        body.set_content_len(n);
    }
    let mut stream = stream.clone();
    let mut client = download_client(&stream)?;
    let mut ua = stream_ua(&stream);
    let mut stale_tries = 0u32;
    let mut net_tries = 0u32;
    let mut same_client_hits = 0u32;
    let mut last_log = 0u64;
    let mut tried_oneshot = false;
    let mut tried_ytdlp_file = false;

    loop {
        let offset = body.len() as u64;
        if let Some(total) = body.content_len() {
            if offset >= total {
                break;
            }
        }
        // First request: ask for the whole file. If that 403s immediately,
        // fall through to chunked ranges (and re-resolve).
        let end = if offset == 0 && !tried_oneshot {
            tried_oneshot = true;
            body.content_len()
                .map(|t| t.saturating_sub(1))
                .unwrap_or(64 * 1024 * 1024 - 1)
        } else {
            let want = if offset == 0 { FIRST } else { CHUNK };
            match body.content_len() {
                Some(total) => (offset + want - 1).min(total.saturating_sub(1)),
                None => offset + want - 1,
            }
        };
        if end < offset {
            break;
        }
        match download_chunk(&client, &stream, &ua, body, offset, end, cache.as_ref()).await {
            Ok(()) => {
                stale_tries = 0;
                net_tries = 0;
                same_client_hits = 0;
                if let Some((cache, id)) = &cache {
                    let _ = cache.write_part(id, &body.snapshot());
                }
                let got = body.len() as u64;
                if got >= last_log + 256 * 1024 || body.content_len() == Some(got) {
                    let pct = body
                        .content_len()
                        .map(|c| format!(" {:.0}%", 100.0 * got as f64 / c as f64))
                        .unwrap_or_default();
                    eprintln!(
                        "audio: {got} / {:?} bytes{pct} via {}",
                        body.content_len(),
                        stream.label()
                    );
                    last_log = got;
                }
            }
            Err(e) if is_eof_error(&e) => {
                // A 416 is only a real end if we already have the declared
                // length, or we have no length and some audio. A 416 mid-file
                // is a stale URL - re-resolve and resume.
                if body.content_len().is_some_and(|t| body.len() as u64 >= t) {
                    break;
                }
                if body.content_len().is_none() && body.len() >= 64 {
                    eprintln!(
                        "audio: 416 with no content-length at {}; treating as end",
                        body.len()
                    );
                    break;
                }
                eprintln!(
                    "audio: unexpected 416 at {} / {:?}; re-resolving",
                    offset,
                    body.content_len()
                );
                match reresolve_from(
                    rp,
                    video_id,
                    &stream,
                    cookies_file,
                    quality,
                    false,
                    players.as_deref(),
                )
                .await
                {
                    Ok(next) => {
                        stream = next;
                        ua = stream_ua(&stream);
                        client = download_client(&stream)?;
                        stale_tries = 0;
                    }
                    Err(e2) => {
                        eprintln!("audio: re-resolve after 416 failed: {e2}");
                        return Err(e);
                    }
                }
            }
            Err(e) if is_freshness_error(&e) => {
                // Count consecutive 403/410s with no byte progress. Do NOT
                // reset on a "successful" re-resolve - googlevideo can hand
                // back a fresh URL that still 403s at the same offset, and
                // resetting made this an infinite log flood.
                stale_tries += 1;
                same_client_hits += 1;
                crate::diag::log(format!(
                    "audio {video_id} {} bytes {offset}-{end}: {e} ({stale_tries})",
                    stream.label()
                ));
                if stream.source == "innertube" && same_client_hits >= 2 {
                    block_innertube();
                }
                if stream.source == "rustypipe" && same_client_hits >= 2 {
                    block_rustypipe();
                }
                // URLs from every client keep getting 403 when we fetch them
                // ourselves: let yt-dlp download the file (it sends exactly
                // what YouTube expects for its URLs), then carry on from it.
                // yt-dlp's own URL refused is the last URL there is: get the
                // file now instead of resolving yt-dlp again (~6 s each).
                if !tried_ytdlp_file && (stale_tries >= 4 || stream.source == "yt-dlp") {
                    tried_ytdlp_file = true;
                    #[cfg(not(any(target_os = "android", target_os = "ios")))]
                    match ytdlp_download(video_id, cookies_file, quality).await {
                        Ok(bytes) => {
                            let have = body.snapshot();
                            if bytes.len() >= have.len() && bytes[..have.len()] == have[..] {
                                body.set_content_len(bytes.len() as u64);
                                body.append(&bytes[have.len()..]);
                                crate::diag::log(format!(
                                    "audio {video_id}: downloaded by yt-dlp ({} KiB)",
                                    bytes.len() / 1024
                                ));
                                continue;
                            }
                            crate::diag::log(format!(
                                "audio {video_id}: yt-dlp file doesn't match the {} KiB already played",
                                have.len() / 1024
                            ));
                        }
                        Err(e2) => crate::diag::log(format!("audio {video_id}: yt-dlp download: {e2}")),
                    }
                }
                if stale_tries > 8 {
                    return Err(e);
                }
                body.touch();
                tokio::time::sleep(Duration::from_millis(300 * stale_tries as u64)).await;
                match reresolve_from(
                    rp,
                    video_id,
                    &stream,
                    cookies_file,
                    quality,
                    same_client_hits >= 2,
                    players.as_deref(),
                )
                .await
                {
                    Ok(next) => {
                        stream = next;
                        ua = stream_ua(&stream);
                        client = download_client(&stream)?;
                        net_tries = 0;
                    }
                    Err(e2) => {
                        eprintln!("audio: re-resolve failed: {e2}; retrying");
                    }
                }
            }
            Err(e) => {
                net_tries += 1;
                if net_tries > 6 {
                    // One last try: fresh URL, then give up.
                    if let Ok(next) = reresolve_from(
                        rp,
                        video_id,
                        &stream,
                        cookies_file,
                        quality,
                        true,
                        players.as_deref(),
                    )
                    .await
                    {
                        stream = next;
                        ua = stream_ua(&stream);
                        client = download_client(&stream)?;
                        net_tries = 0;
                        continue;
                    }
                    return Err(e);
                }
                let wait = Duration::from_millis(400 * (1u64 << (net_tries - 1).min(4)));
                eprintln!(
                    "audio download retry {net_tries}: {e}; backing off {wait:?}"
                );
                tokio::time::sleep(wait).await;
            }
        }
    }
    if body.len() < 64 {
        return Err(anyhow!("audio download too small ({} bytes)", body.len()));
    }
    if let Some(total) = body.content_len() {
        if (body.len() as u64) < total.saturating_sub(1024) {
            return Err(anyhow!(
                "audio download short: {} of {total} bytes",
                body.len()
            ));
        }
    }
    if let Some((cache, id)) = &cache {
        if let Err(e) = cache.commit(id, &body.snapshot()) {
            eprintln!("cache commit: {e}");
        }
    }
    eprintln!(
        "audio: {} bytes from {} ({})",
        body.len(),
        stream.label(),
        stream.mime.as_deref().unwrap_or("?")
    );
    Ok(())
}

fn download_client(stream: &Stream) -> Result<reqwest::Client> {
    let ua = stream_ua(stream);
    reqwest::Client::builder()
        .user_agent(&ua)
        .http1_only()
        .redirect(reqwest::redirect::Policy::limited(10))
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(90))
        .build()
        .map_err(Into::into)
}

async fn reresolve_from(
    rp: &RustyPipe,
    video_id: &str,
    current: &Stream,
    cookies_file: &std::path::Path,
    quality: &str,
    skip_same: bool,
    players: Option<&PlayerHub>,
) -> Result<Stream> {
    if video_id.is_empty() {
        return Err(anyhow!("cannot re-resolve an empty id"));
    }
    let want = current.itag();
    // Prefer a fresh VISIONOS/ANDROID URL - these complete a full file
    // in one request and do not need a PO token today.
    if let Some(hub) = players.filter(|_| !(skip_same && current.source == "innertube") && !innertube_blocked()) {
        match hub.race(video_id).await {
            Ok(s) if itag_ok(want, s.itag()) || want.is_none() => {
                eprintln!(
                    "audio: re-resolved {} itag={:?} (was {:?})",
                    s.label(),
                    s.itag(),
                    want
                );
                return Ok(s);
            }
            Ok(s) => eprintln!(
                "audio: innertube {} itag {:?} != {:?}",
                s.label(),
                s.itag(),
                want
            ),
            Err(e) => eprintln!("audio: innertube re-resolve: {e}"),
        }
    }
    // Fast path: the same rustypipe client that already worked. A mid-file
    // 403 is a stale URL, not a bad client - don't walk every client
    // (and wait 20-30s) before we can resume.
    // After a couple of fresh same-client URLs also 403 at this offset,
    // skip straight to yt-dlp - looping ios for a minute just stalls
    // the buffer.
    if !skip_same && !(current.source == "rustypipe" && rustypipe_blocked()) {
    if let Some(ctype) = client_type_of(current.client) {
        match rustypipe_one(rp, video_id, ctype).await {
            Ok(s) if itag_ok(want, s.itag()) => {
                eprintln!(
                    "audio: re-resolved {} itag={:?} (was {:?})",
                    s.label(),
                    s.itag(),
                    want
                );
                return Ok(s);
            }
            Ok(s) => eprintln!(
                "audio: same-client {} itag {:?} != {:?}",
                s.label(),
                s.itag(),
                want
            ),
            Err(e) => eprintln!("audio: same-client re-resolve: {e}"),
        }
    }
    } else {
        eprintln!("audio: skipping same-client re-resolve after repeated 403s");
    }
    // yt-dlp next - usually a couple of seconds, faster than probing
    // every rustypipe client with a first-chunk.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let cookies = if cookies_file.exists() {
            Some(cookies_file.to_path_buf())
        } else {
            None
        };
        match ytdlp_stream(video_id, cookies.as_deref(), quality).await {
            Ok(s) if itag_ok(want, s.itag()) || want.is_none() => {
                eprintln!("audio: re-resolved yt-dlp itag={:?}", s.itag());
                return Ok(s);
            }
            Ok(s) => {
                eprintln!(
                    "audio: yt-dlp itag {:?} != {:?}; refusing to splice",
                    s.itag(),
                    want
                );
            }
            Err(e) => crate::diag::log(format!("audio {video_id}: yt-dlp re-resolve: {e}")),
        }
    }
    // Last resort: every remaining rustypipe client.
    let skip: Vec<&str> = vec![current.client];
    match rustypipe_stream(rp, video_id, &skip).await {
        Ok(s) if itag_ok(want, s.itag()) => {
            eprintln!(
                "audio: re-resolved {} itag={:?} (was {:?})",
                s.label(),
                s.itag(),
                want
            );
            return Ok(s);
        }
        Ok(s) => eprintln!(
            "audio: re-resolved {} but itag {:?} != {:?}",
            s.label(),
            s.itag(),
            want
        ),
        Err(e) => crate::diag::log(format!("audio {video_id}: rustypipe re-resolve: {e}")),
    }
    Err(anyhow!("no fresh stream with itag {want:?}"))
}

fn client_type_of(name: &str) -> Option<ClientType> {
    Some(match name {
        "ios" => ClientType::Ios,
        "tv" => ClientType::Tv,
        "android" => ClientType::Android,
        "web-music" | "web_music" => ClientType::DesktopMusic,
        "web" | "desktop" => ClientType::Desktop,
        "mobile" => ClientType::Mobile,
        _ => return None,
    })
}

async fn rustypipe_one(rp: &RustyPipe, id: &str, ctype: ClientType) -> Result<Stream> {
    let mut result = rp.query().player_from_clients(id, &[ctype]).await;
    if result.is_err() {
        tokio::time::sleep(Duration::from_millis(150)).await;
        result = rp.query().player_from_clients(id, &[ctype]).await;
    }
    let player = result.map_err(|e| anyhow!("{e}"))?;
    let used = player.client_type;
    let used_name = client_name(used);
    let audio = pick_audio(&player.audio_streams)
        .ok_or_else(|| anyhow!("no audio streams (client={used_name})"))?;
    let stream = Stream {
        url: audio.url.clone(),
        headers: headers_for(rp, used),
        duration: audio
            .duration_ms
            .map(|ms| ms as f64 / 1000.0)
            .filter(|d| *d > 0.0)
            .or_else(|| url_dur_secs(&audio.url))
            // Videos (not songs) often carry no per-format duration; the
            // video details always have the length.
            .or_else(|| Some(player.details.duration as f64).filter(|d| *d > 0.0)),
        source: "rustypipe",
        mime: Some(audio.mime.clone()),
        client: used_name,
        expire: url_expire(&audio.url),
    };
    // Do not probe with a tiny Range: that counts as the first request,
    // and a second Range on the same URL is what 403s without a PO token.
    // The real download starts a single full-file request instead.
    Ok(stream)
}

fn itag_ok(want: Option<u64>, got: Option<u64>) -> bool {
    match (want, got) {
        (Some(a), Some(b)) => a == b,
        // If either side has no itag, allow - YouTube m4a is almost
        // always itag 140, and a missing param is better than giving up.
        _ => true,
    }
}

fn is_eof_error(e: &anyhow::Error) -> bool {
    e.to_string().contains("416") || e.to_string().contains("audio eof")
}

fn inject_403_at(offset: u64) -> bool {
    use std::sync::atomic::{AtomicBool, Ordering};
    static DONE: AtomicBool = AtomicBool::new(false);
    let Ok(at) = std::env::var("TARN_INJECT_403_AT") else {
        return false;
    };
    let Ok(at) = at.parse::<u64>() else {
        return false;
    };
    if offset >= at && !DONE.swap(true, Ordering::SeqCst) {
        eprintln!("audio: injecting 403 at offset {offset} (TARN_INJECT_403_AT={at})");
        true
    } else {
        false
    }
}

async fn throttle_download(n: usize) {
    let Ok(bps) = std::env::var("TARN_DOWNLOAD_THROTTLE_BPS") else {
        return;
    };
    let Ok(bps) = bps.parse::<u64>() else {
        return;
    };
    if bps == 0 || n == 0 {
        return;
    }
    let ms = (n as u64).saturating_mul(1000).saturating_div(bps).max(1);
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

async fn download_chunk(
    client: &reqwest::Client,
    stream: &Stream,
    ua: &str,
    body: &crate::decode::GrowingBody,
    offset: u64,
    end: u64,
    cache: Option<&(std::sync::Arc<crate::cache::AudioCache>, String)>,
) -> Result<()> {
    let mut req = client.get(&stream.url);
    for (k, v) in &stream.headers {
        if k.eq_ignore_ascii_case("range") || k.eq_ignore_ascii_case("user-agent") {
            continue;
        }
        req = req.header(k.as_str(), v.as_str());
    }
    req = req.header("User-Agent", ua);
    // Closed range only - `bytes=N-` 403s on iOS/TV googlevideo URLs.
    req = req.header("Range", format!("bytes={offset}-{end}"));
    if inject_403_at(offset) {
        return Err(anyhow!("audio download: HTTP 403 Forbidden"));
    }
    let resp = req.send().await.context("audio download")?;
    let status = resp.status();
    if status.as_u16() == 416 {
        if body.len() >= 64 {
            return Err(anyhow!("audio eof"));
        }
        return Err(anyhow!("audio download: HTTP 416"));
    }
    if is_freshness_status(status) {
        return Err(anyhow!("audio download: HTTP {status}"));
    }
    if !status.is_success() {
        return Err(anyhow!("audio download: HTTP {status}"));
    }
    if let Some(cr) = resp.headers().get(reqwest::header::CONTENT_RANGE) {
        if let Ok(s) = cr.to_str() {
            // "bytes 0-1023/2975815"
            if let Some(total) = s.rsplit('/').next() {
                if let Ok(n) = total.parse::<u64>() {
                    // Never shrink a known length - a short 206 must
                    // not convince us the file is only one chunk long.
                    if body.content_len().unwrap_or(0) < n {
                        body.set_content_len(n);
                    }
                }
            }
        }
    } else if status.as_u16() == 200 {
        // A 200 (Range ignored) is the rest of the file from `offset`.
        // Do not treat the first chunk's Content-Length as the whole file
        // if we already know a larger clen.
        if let Some(len) = resp.content_length() {
            let total = len.saturating_add(offset);
            if body.content_len().unwrap_or(0) < total {
                body.set_content_len(total);
            }
        }
    }
    let mut n = 0usize;
    let mut resp = resp;
    while let Some(chunk) = resp.chunk().await.context("audio body")? {
        n += chunk.len();
        crate::netstats::add(crate::netstats::Kind::Audio, chunk.len());
        body.append(&chunk);
        if let Some((cache, id)) = cache {
            let _ = cache.append_part(id, &chunk);
        }
        throttle_download(chunk.len()).await;
    }
    if n == 0 && body.content_len().is_some_and(|t| body.len() as u64 >= t) {
        return Err(anyhow!("audio eof"));
    }
    if n == 0 {
        return Err(anyhow!("audio download: empty chunk at {offset}"));
    }
    Ok(())
}

/// Confirm a googlevideo URL answers with the given client headers.
/// Used so a 403 is caught before we cache the URL or start decoding.
#[allow(dead_code)]
async fn probe_stream(stream: &Stream) -> Result<()> {
    let ua = stream_ua(stream);
    let client = reqwest::Client::builder()
        .user_agent(&ua)
        .http1_only()
        .redirect(reqwest::redirect::Policy::limited(10))
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(12))
        .build()?;
    let mut req = client.get(&stream.url);
    for (k, v) in &stream.headers {
        if k.eq_ignore_ascii_case("range") || k.eq_ignore_ascii_case("user-agent") {
            continue;
        }
        req = req.header(k.as_str(), v.as_str());
    }
    req = req.header("User-Agent", &ua);
    req = req.header("Range", "bytes=0-1023");
    let resp = req.send().await.context("audio probe")?;
    let status = resp.status();
    // Drain a little so the connection is clean, then drop.
    let _ = resp.bytes().await;
    if is_freshness_status(status) {
        return Err(anyhow!("audio download: HTTP {status}"));
    }
    if status.as_u16() == 416 {
        return Ok(());
    }
    if !status.is_success() {
        return Err(anyhow!("audio probe: HTTP {status}"));
    }
    Ok(())
}

fn stream_ua(stream: &Stream) -> String {
    stream
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("user-agent"))
        .map(|(_, v)| v.clone())
        .unwrap_or_else(user_agent)
}

fn client_name(ctype: ClientType) -> &'static str {
    match ctype {
        ClientType::Ios => "ios",
        ClientType::Tv => "tv",
        ClientType::Android => "android",
        ClientType::Mobile => "mobile",
        ClientType::DesktopMusic => "web-music",
        ClientType::Desktop => "web",
        _ => "other",
    }
}

fn headers_for(rp: &RustyPipe, ctype: ClientType) -> Vec<(String, String)> {
    let ua = rp.query().user_agent(ctype).into_owned();
    let mut h = vec![
        ("User-Agent".into(), ua),
        ("Accept".into(), "*/*".into()),
        ("Accept-Language".into(), "en-US,en;q=0.9".into()),
    ];
    match ctype {
        ClientType::Tv => {
            h.push(("Origin".into(), "https://www.youtube.com".into()));
            h.push(("Referer".into(), "https://www.youtube.com/tv".into()));
        }
        ClientType::Desktop | ClientType::DesktopMusic => {
            h.push(("Origin".into(), "https://www.youtube.com".into()));
            h.push(("Referer".into(), "https://www.youtube.com/".into()));
        }
        // Native app clients: UA only. A web Origin on an iOS URL 403s.
        _ => {}
    }
    h
}

async fn rustypipe_stream(rp: &RustyPipe, id: &str, skip: &[&str]) -> Result<Stream> {
    // iOS and TV return unobfuscated URLs and do not need a PO token.
    // Race those two and take the first success; then Android, web_music,
    // web, and mobile, so we only surface an error after every client.
    let mut skip: Vec<&str> = skip.to_vec();
    if !skip.iter().any(|s| *s == "ios" || *s == "tv") {
        let ios = rustypipe_one(rp, id, ClientType::Ios);
        let tv = rustypipe_one(rp, id, ClientType::Tv);
        tokio::pin!(ios, tv);
        let mut ios_done = false;
        let mut tv_done = false;
        loop {
            tokio::select! {
                r = &mut ios, if !ios_done => {
                    ios_done = true;
                    skip.push("ios");
                    match r {
                        Ok(s) => return Ok(s),
                        Err(e) => eprintln!("rustypipe ios (race): {e}"),
                    }
                }
                r = &mut tv, if !tv_done => {
                    tv_done = true;
                    skip.push("tv");
                    match r {
                        Ok(s) => return Ok(s),
                        Err(e) => eprintln!("rustypipe tv (race): {e}"),
                    }
                }
                else => break,
            }
        }
    }
    let order = [
        ClientType::Ios,
        ClientType::Tv,
        ClientType::Android,
        ClientType::DesktopMusic,
        ClientType::Desktop,
        ClientType::Mobile,
    ];
    let mut last = None;
    for ctype in order {
        let name = client_name(ctype);
        if skip.contains(&name) {
            continue;
        }
        let mut result = rp.query().player_from_clients(id, &[ctype]).await;
        if result.is_err() {
            // One retry - Innertube flakes.
            tokio::time::sleep(Duration::from_millis(200)).await;
            result = rp.query().player_from_clients(id, &[ctype]).await;
        }
        match result {
            Ok(player) => {
                let used = player.client_type;
                let used_name = client_name(used);
                let Some(audio) = pick_audio(&player.audio_streams) else {
                    last = Some(anyhow!("no audio streams (client={used_name})"));
                    continue;
                };
                let stream = Stream {
                    url: audio.url.clone(),
                    headers: headers_for(rp, used),
                    duration: audio
                        .duration_ms
                        .map(|ms| ms as f64 / 1000.0)
                        .filter(|d| *d > 0.0)
                        .or_else(|| url_dur_secs(&audio.url))
                        .or_else(|| Some(player.details.duration as f64).filter(|d| *d > 0.0)),
                    source: "rustypipe",
                    mime: Some(audio.mime.clone()),
                    client: used_name,
                    expire: url_expire(&audio.url),
                };
                eprintln!("stream: rustypipe {used_name} ({})", audio.mime);
                return Ok(stream);
            }
            Err(e) => {
                eprintln!("rustypipe {name}: {e}");
                last = Some(anyhow!("{e}"));
            }
        }
    }
    Err(last.unwrap_or_else(|| anyhow!("no rustypipe stream")))
}

fn pick_audio(streams: &[rustypipe::model::AudioStream]) -> Option<&rustypipe::model::AudioStream> {
    // Prefer AAC/m4a: rodio+symphonia decodes it in-process. Opus/webm is a
    // weaker fallback because we do not ship a native opus decoder.
    let usable = |s: &&rustypipe::model::AudioStream| s.drm_systems.is_empty() && !s.url.is_empty();
    let aac = |s: &rustypipe::model::AudioStream| {
        matches!(s.codec, AudioCodec::Mp4a)
            || matches!(s.format, AudioFormat::M4a)
            || s.mime.to_ascii_lowercase().contains("mp4")
            || s.mime.to_ascii_lowercase().contains("aac")
    };
    streams
        .iter()
        .filter(usable)
        .max_by_key(|s| (aac(s), s.average_bitrate.max(s.bitrate)))
}

pub fn user_agent() -> String {
    // Used for InnerTube / page fetches, not for googlevideo. Match the OS
    // so a Windows build does not claim to be Linux Chrome.
    #[cfg(windows)]
    {
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36".into()
    }
    #[cfg(target_os = "macos")]
    {
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36".into()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36".into()
    }
}

fn format_for(quality: &str) -> &'static str {
    // Prefer m4a/AAC for the in-process decoder, but always fall through to
    // `/best` so age-gated clients that only expose a thin format list do
    // not die with "Requested format is not available".
    match quality {
        "low" => "worstaudio[ext=m4a]/worstaudio[acodec*=mp4a]/worstaudio/bestaudio/best",
        "medium" => "bestaudio[abr<=140][ext=m4a]/bestaudio[ext=m4a]/140/bestaudio/best",
        _ => "bestaudio[ext=m4a]/bestaudio[acodec*=mp4a]/140/bestaudio/best",
    }
}

fn format_fallback(quality: &str) -> &'static str {
    match quality {
        "low" => "worstaudio/bestaudio/best",
        _ => "140/bestaudio/best",
    }
}

/// Songs YouTube has taken down for good (as opposed to age gates, region
/// or transient errors another client might get around).
fn gone_err(msg: &str) -> bool {
    let m = msg.to_ascii_lowercase();
    m.contains("copyright")
        || m.contains("has been removed")
        || m.contains("was removed")
        || m.contains("account associated with this video has been terminated")
        || m.contains("video is private")
        || m.contains("no longer available")
}

fn failed_downloads() -> &'static std::sync::Mutex<std::collections::HashMap<String, Instant>> {
    static M: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, Instant>>> =
        std::sync::OnceLock::new();
    M.get_or_init(Default::default)
}

fn innertube_cooldown() -> &'static std::sync::Mutex<Option<Instant>> {
    static M: std::sync::OnceLock<std::sync::Mutex<Option<Instant>>> = std::sync::OnceLock::new();
    M.get_or_init(Default::default)
}

/// VISIONOS / ANDROID URLs are being refused on download right now.
fn innertube_blocked() -> bool {
    innertube_cooldown()
        .lock()
        .unwrap()
        .is_some_and(|t| t.elapsed() < Duration::from_secs(20 * 60))
}

fn block_innertube() {
    let mut g = innertube_cooldown().lock().unwrap();
    if !g.is_some_and(|t| t.elapsed() < Duration::from_secs(20 * 60)) {
        crate::diag::log("innertube: its URLs keep getting 403 on download - using yt-dlp / rustypipe for 20 min");
    }
    *g = Some(Instant::now());
}

fn rustypipe_cooldown() -> &'static std::sync::Mutex<Option<Instant>> {
    static M: std::sync::OnceLock<std::sync::Mutex<Option<Instant>>> = std::sync::OnceLock::new();
    M.get_or_init(Default::default)
}

/// rustypipe's URLs are being refused on download right now, so a new song
/// goes straight to yt-dlp instead of first sitting through their 403s.
/// Only where yt-dlp exists: on Android / iOS rustypipe is the fallback.
fn rustypipe_blocked() -> bool {
    cfg!(not(any(target_os = "android", target_os = "ios")))
        && rustypipe_cooldown()
            .lock()
            .unwrap()
            .is_some_and(|t| t.elapsed() < Duration::from_secs(20 * 60))
}

fn block_rustypipe() {
    if cfg!(any(target_os = "android", target_os = "ios")) {
        return;
    }
    let mut g = rustypipe_cooldown().lock().unwrap();
    if !g.is_some_and(|t| t.elapsed() < Duration::from_secs(20 * 60)) {
        crate::diag::log("rustypipe: its URLs keep getting 403 on download - going straight to yt-dlp for 20 min");
    }
    *g = Some(Instant::now());
}

/// Every source was skipped or failed: try them all again rather than
/// keep a song from playing for 20 minutes.
fn unblock_sources() -> bool {
    let a = innertube_cooldown().lock().unwrap().take().is_some();
    let b = rustypipe_cooldown().lock().unwrap().take().is_some();
    a || b
}

fn unavailable() -> &'static std::sync::Mutex<std::collections::HashMap<String, Instant>> {
    static M: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, Instant>>> =
        std::sync::OnceLock::new();
    M.get_or_init(Default::default)
}

type Gate = std::sync::Arc<tokio::sync::Mutex<()>>;

fn resolving() -> &'static std::sync::Mutex<std::collections::HashMap<String, Gate>> {
    static M: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, Gate>>> =
        std::sync::OnceLock::new();
    M.get_or_init(Default::default)
}

fn age_or_login_err(msg: &str) -> bool {
    let m = msg.to_ascii_lowercase();
    m.contains("age-restrict")
        || m.contains("confirm your age")
        || m.contains("login_required")
        || m.contains("sign in to confirm")
        || m.contains("inappropriate for some users")
}

fn format_unavailable_err(msg: &str) -> bool {
    let m = msg.to_ascii_lowercase();
    m.contains("requested format is not available") || m.contains("only images are available")
}

/// Have yt-dlp download the audio file itself (AAC/m4a for our decoder).
#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn ytdlp_download(id: &str, cookies_file: &std::path::Path, quality: &str) -> Result<Vec<u8>> {
    let bin = crate::ytdlp::ensure()
        .await
        .context("yt-dlp sidecar is not available")?;
    let dir = std::env::temp_dir().join(format!("tarn-ytdlp-{id}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let fmt = match quality {
        "low" => "worstaudio[ext=m4a]/139/140",
        _ => "140/bestaudio[ext=m4a]",
    };
    let mut cmd = Command::new(&bin);
    crate::ytdlp::silence_tokio(&mut cmd);
    cmd.arg("--no-warnings")
        .arg("--no-playlist")
        .arg("--no-progress")
        .arg("--no-part")
        .arg("-f")
        .arg(fmt)
        .arg("-o")
        .arg(dir.join("a.%(ext)s"));
    if let Some(rt) = crate::ytdlp::js_runtime_arg() {
        cmd.arg("--js-runtimes").arg(rt);
    }
    if cookies_file.exists() {
        cmd.arg("--cookies").arg(cookies_file);
    }
    cmd.arg("--").arg(format!("https://www.youtube.com/watch?v={id}"));
    let out = tokio::time::timeout(
        Duration::from_secs(180),
        cmd.stdout(Stdio::null()).stderr(Stdio::piped()).output(),
    )
    .await
    .map_err(|_| anyhow!("yt-dlp download timed out"))??;
    let file = std::fs::read_dir(&dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .find(|p| p.is_file());
    let res = match (out.status.success(), file) {
        (true, Some(path)) => {
            let bytes = std::fs::read(&path)?;
            // yt-dlp downloaded this file itself.
            crate::netstats::add(crate::netstats::Kind::Audio, bytes.len());
            if looks_like_audio(&bytes) {
                Ok(bytes)
            } else {
                Err(anyhow!("yt-dlp file is not playable audio"))
            }
        }
        _ => {
            let err = String::from_utf8_lossy(&out.stderr);
            Err(anyhow!(
                "{}",
                err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("yt-dlp failed")
            ))
        }
    };
    let _ = std::fs::remove_dir_all(&dir);
    res
}

async fn ytdlp_stream(
    id: &str,
    cookies: Option<&std::path::Path>,
    quality: &str,
) -> Result<Stream> {
    let bin = crate::ytdlp::ensure()
        .await
        .context("yt-dlp sidecar is not available")?;
    let url = format!("https://www.youtube.com/watch?v={id}");
    let js = crate::ytdlp::js_runtime_arg();
    if let Some(ref rt) = js {
        crate::diag::log(format!("yt-dlp: js runtime {rt}"));
    } else {
        crate::diag::log(
            "yt-dlp: no JS runtime (deno/node/bun); age-restricted and ciphered formats will fail",
        );
    }
    // Default first (with cookies yt-dlp picks age-capable clients). Then
    // web / web_creator for age-verified accounts, then mobile. Skip the
    // old tv_embedded bypass - YouTube removed it.
    let sets: &[&str] = &[
        "",
        "web",
        "web_creator",
        "mweb",
        "ios",
        "tv",
        "android",
        "web_music",
        "ios,web,web_creator",
    ];
    let formats = [format_for(quality), format_fallback(quality)];
    let mut last_err = None;
    let mut out = None;
    let mut saw_age = false;
    'clients: for (i, set) in sets.iter().enumerate() {
        // After an age-gate hit, skip clients that never unlock it.
        if saw_age && matches!(*set, "android" | "ios" | "web_music") {
            continue;
        }
        for (fi, fmt) in formats.iter().enumerate() {
            let mut cmd = Command::new(&bin);
            crate::ytdlp::silence_tokio(&mut cmd);
            cmd.arg("--no-warnings").arg("--no-playlist").arg("-f").arg(fmt);
            if let Some(ref rt) = js {
                cmd.arg("--js-runtimes").arg(rt);
            }
            if !set.is_empty() {
                cmd.arg("--extractor-args")
                    .arg(format!("youtube:player_client={set}"));
            }
            if let Some(p) = cookies {
                cmd.arg("--cookies").arg(p);
            }
            cmd.arg("-j").arg("--").arg(&url);
            let o = cmd
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .output()
                .await
                .with_context(|| format!("run yt-dlp at {}", bin.display()))?;
            if o.status.success() {
                if !set.is_empty() || fi > 0 {
                    eprintln!(
                        "yt-dlp: ok with player_client={} format_pass={fi}",
                        if set.is_empty() { "(default)" } else { set }
                    );
                }
                out = Some(o);
                break 'clients;
            }
            let err = String::from_utf8_lossy(&o.stderr);
            let line = err.lines().last().unwrap_or("failed").to_string();
            eprintln!(
                "yt-dlp: player_client={} format_pass={fi} failed (exit {:?}): {line}",
                if set.is_empty() { "(default)" } else { set },
                o.status.code()
            );
            if age_or_login_err(&line) {
                saw_age = true;
            }
            last_err = Some(line.clone());
            // Strict m4a filter empty → retry same client with looser -f.
            if fi + 1 < formats.len() && format_unavailable_err(&line) {
                continue;
            }
            break;
        }
        if i + 1 < sets.len() {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
    let out = match out {
        Some(o) => o,
        None => {
            let mut msg = last_err.unwrap_or_else(|| "failed".into());
            if js.is_none() && (age_or_login_err(&msg) || format_unavailable_err(&msg)) {
                msg = format!(
                    "{msg} (install deno or node and restart - yt-dlp needs a JS runtime for age-restricted / ciphered streams)"
                );
            }
            return Err(anyhow!("yt-dlp: {msg}"));
        }
    };
    let v: Value = serde_json::from_slice(&out.stdout).context("yt-dlp json")?;
    let stream_url = v
        .get("url")
        .and_then(|x| x.as_str())
        .ok_or_else(|| anyhow!("yt-dlp returned no url"))?
        .to_string();
    let mut headers = Vec::new();
    if let Some(obj) = v.get("http_headers").and_then(|h| h.as_object()) {
        for (k, val) in obj {
            if let Some(s) = val.as_str() {
                headers.push((k.clone(), s.to_string()));
            }
        }
    }
    if !headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("user-agent"))
    {
        // yt-dlp almost always ships a UA that matches the extractor
        // client. Only fall back if the JSON omitted it.
        headers.push(("User-Agent".into(), user_agent()));
    }
    let duration = v.get("duration").and_then(|d| d.as_f64());
    let mime = v.get("ext").and_then(|x| x.as_str()).map(|s| s.to_string());
    let expire = url_expire(&stream_url);
    eprintln!("stream: yt-dlp ({})", mime.as_deref().unwrap_or("?"));
    Ok(Stream {
        url: stream_url,
        headers,
        duration,
        source: "yt-dlp",
        mime,
        client: "yt-dlp",
        expire,
    })
}

async fn search_ytdlp(query: &str) -> Result<Vec<Track>> {
    let bin = crate::ytdlp::ensure()
        .await
        .context("yt-dlp sidecar is not available")?;
    let q = format!("ytsearch12:{query}");
    let mut cmd = Command::new(&bin);
    crate::ytdlp::silence_tokio(&mut cmd);
    let out = cmd
        .args(["--no-warnings", "--flat-playlist", "-j", "--", &q])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .with_context(|| format!("run yt-dlp at {}", bin.display()))?;
    if !out.status.success() {
        return Err(anyhow!(
            "search failed: {}",
            String::from_utf8_lossy(&out.stderr)
                .lines()
                .last()
                .unwrap_or("?")
        ));
    }
    let mut tracks = Vec::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let id = v.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string();
        if id.is_empty() {
            continue;
        }
        let title = v
            .get("title")
            .and_then(|x| x.as_str())
            .unwrap_or("Unknown")
            .to_string();
        let artist = v
            .get("uploader")
            .or_else(|| v.get("channel"))
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let duration = v.get("duration").and_then(|d| d.as_f64()).map(|d| d as u32);
        let cover = v
            .get("thumbnails")
            .and_then(|t| t.as_array())
            .and_then(|a| a.last())
            .and_then(|t| t.get("url"))
            .and_then(|u| u.as_str())
            .map(upgrade_cover);
        tracks.push(Track {
            id,
            title,
            artists: if artist.is_empty() {
                Vec::new()
            } else {
                vec![artist]
            },
            duration,
            cover,
            ..Default::default()
        });
    }
    Ok(tracks)
}

// UserItem fields - compile will tell us if name/id/avatar differ.

#[cfg(test)]
mod gone_tests {
    use super::*;

    #[test]
    fn knows_the_audio_formats() {
        for head in [&b"\0\0\0\x20ftypM4A "[..], b"ID3\x04\0\0\0\0\0\0\0\0", b"OggS\0\x02\0\0\0\0\0\0", b"fLaC\0\0\0\x22\0\0\0\0", b"RIFF\0\0\0\0WAVE"] {
            assert!(looks_like_audio(head));
        }
        assert!(!looks_like_audio(b"<!doctype html>"));
    }

    #[test]
    fn removed_videos_are_gone_age_gates_are_not() {
        assert!(gone_err("player android: ERROR (It was removed following a copyright removal request by Believe Distribution Service)"));
        assert!(gone_err("This video is private"));
        assert!(!gone_err("LOGIN_REQUIRED (Sign in to confirm your age)"));
        assert!(!gone_err("HTTP 403 Forbidden"));
    }
}

#[cfg(test)]
mod cover_key_tests {
    use super::*;

    #[test]
    fn size_variants_of_one_art_are_one_cover() {
        let a = "https://www.gstatic.com/music/listening_review/YEARLY_REVIEW_2026_226x226.png".to_string();
        let b = "https://www.gstatic.com/music/listening_review/YEARLY_REVIEW_2026_544x544.png".to_string();
        assert_eq!(thumb_dedupe_key(&a), thumb_dedupe_key(&b));
        assert_eq!(distinct_cover_count(&[a, b]), 1);
    }

    #[test]
    fn different_arts_stay_distinct() {
        let a = "https://www.gstatic.com/music/listening_review/YEARLY_REVIEW_2025_V2_226x226.png";
        let b = "https://www.gstatic.com/music/listening_review/YEARLY_REVIEW_2026_226x226.png";
        assert_ne!(thumb_dedupe_key(a), thumb_dedupe_key(b));
        // Not a size suffix: left alone.
        assert_eq!(strip_size_suffix("https://x.com/a/cover_final.png"), "https://x.com/a/cover_final.png");
    }
}

/// Counts the size of every RustyPipe request for Settings > Data used;
/// only warnings and errors are written as report files, as before.
struct CountingReporter(rustypipe::report::FileReporter);

impl rustypipe::report::Reporter for CountingReporter {
    fn report(&self, report: &rustypipe::report::Report) {
        let h = &report.http_request;
        crate::netstats::add(crate::netstats::Kind::Other, h.resp_body.len());
        if let Some(b) = &h.req_body {
            crate::netstats::sent(b.len());
        }
        if report.level > rustypipe::report::Level::DBG {
            self.0.report(report);
        }
    }
}

/// Words of a title or name, lowercased, without "(feat. ...)"-style extras.
fn mv_words(s: &str) -> Vec<String> {
    let mut out = String::new();
    let mut depth = 0;
    for c in s.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = (depth - 1).max(0),
            _ if depth > 0 => {}
            c if c.is_alphanumeric() => out.extend(c.to_lowercase()),
            _ => out.push(' '),
        }
    }
    out.split_whitespace()
        .filter(|w| !matches!(*w, "feat" | "ft" | "the" | "a" | "official" | "video" | "music" | "audio" | "lyrics" | "lyric" | "hd" | "4k"))
        .map(str::to_string)
        .collect()
}

/// The search result (id, title, artists, seconds) most likely to be the
/// song's music video, if any is close enough.
fn pick_music_video(
    title: &str,
    artists: &[String],
    duration: Option<u32>,
    cands: &[(String, String, Vec<String>, Option<u32>)],
) -> Option<String> {
    let want = mv_words(title);
    if want.is_empty() {
        return None;
    }
    let want_artists: Vec<Vec<String>> = artists.iter().map(|a| mv_words(a)).filter(|w| !w.is_empty()).collect();
    let mut best: Option<(f64, &str)> = None;
    for (rank, (id, name, by, secs)) in cands.iter().enumerate() {
        let mut hay = mv_words(name);
        for a in by {
            hay.extend(mv_words(a));
        }
        let hit = want.iter().filter(|w| hay.contains(w)).count() as f64 / want.len() as f64;
        if hit < 0.6 {
            continue;
        }
        let artist_ok = want_artists.is_empty()
            || want_artists.iter().any(|aw| aw.iter().all(|w| hay.contains(w)));
        let mut score = hit * 2. + if artist_ok { 1.5 } else { 0. } - rank as f64 * 0.1;
        // Music videos run longer than the song (intro, outro), rarely shorter.
        if let (Some(s), Some(v)) = (duration, *secs) {
            let d = v as f64 - s as f64;
            if !(-25.0..=240.0).contains(&d) {
                continue;
            }
            score -= d.abs() / 240.;
        }
        if best.map_or(true, |(b, _)| score > b) {
            best = Some((score, id));
        }
    }
    best.filter(|(s, _)| *s >= 2.2).map(|(_, id)| id.to_string())
}

#[cfg(test)]
mod music_video_pick {
    use super::*;

    fn c(id: &str, name: &str, by: &str, secs: u32) -> (String, String, Vec<String>, Option<u32>) {
        (id.into(), name.into(), vec![by.into()], Some(secs))
    }

    #[test]
    fn picks_the_official_video() {
        let cands = vec![
            c("aaaaaaaaaaa", "Something Else", "Other", 200),
            c("bbbbbbbbbbb", "Blinding Lights (Official Video)", "The Weeknd", 262),
            c("ccccccccccc", "Blinding Lights (Live)", "Some Cover Band", 200),
        ];
        let got = pick_music_video("Blinding Lights", &["The Weeknd".into()], Some(200), &cands);
        assert_eq!(got.as_deref(), Some("bbbbbbbbbbb"));
    }

    #[test]
    fn nothing_close_is_none() {
        let cands = vec![c("aaaaaaaaaaa", "Totally Different", "Nobody", 200)];
        assert_eq!(pick_music_video("Blinding Lights", &["The Weeknd".into()], Some(200), &cands), None);
    }
}
