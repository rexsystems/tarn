mod auth;
mod automix;
mod diag;
mod cache;
mod offline;
mod export;
mod color;
pub mod decode;
mod eq;
mod fx;
pub mod ears;
pub mod karaoke;
pub mod separate;
#[cfg(feature = "stems")]
pub mod mashup;
/// Laid over the music: the DJ's voice, a preview.
#[cfg(feature = "native")]
pub mod over;
/// Finds the song somebody hums.
#[cfg(feature = "native")]
pub mod hum;
/// Talks between songs, like on the radio.
#[cfg(feature = "native")]
pub mod dj;
#[cfg(feature = "native")]
pub mod send;
#[cfg(feature = "native")]
pub mod snip;
#[cfg(desktop)]
pub mod sing;
pub mod stem;
mod viz;
#[cfg(feature = "native")]
mod haptics;
#[cfg(feature = "native")]
mod integrations;
pub mod spotify;
#[cfg(feature = "native")]
pub use integrations::{home_assistant_yaml, Config as Integrations, Kind as Integration, Note as IntegrationNote, OVERLAY_URL};
#[cfg(feature = "native")]
pub use haptics::Status as HapticsStatus;
mod output;
#[cfg(target_os = "linux")]
mod pulse;
#[cfg(target_os = "linux")]
pub use pulse::audio_check;
mod innertube;
mod player_client;
mod login;
mod mix;
mod transition;
mod stats;
mod yt_history;
mod episodes;
// Only the native app has the page; the others just know what a local id is.
#[cfg_attr(not(feature = "native"), allow(dead_code))]
pub mod local_files;
pub mod netstats;
mod smart;
mod analytics;
mod usage_count;
mod apple_music;
mod translate;
pub mod host;
pub mod netaudio;
#[cfg(any(feature = "server", feature = "native"))]
mod server_api;
#[cfg(feature = "server")]
mod server_cookies;
#[cfg(feature = "native")]
pub mod native;
#[cfg(feature = "server")]
pub mod server;
pub use host::{AppS, Bus, Host};
mod account_cache;
mod jumplist;
mod analysis;
mod lrclib;
pub mod whisper;
mod bgvideo;
mod key;
mod autodj;
mod sponsorblock;
#[cfg(desktop)]
mod mpris;
#[cfg(desktop)]
mod discord;
#[cfg(desktop)]
mod tray;
#[cfg(windows)]
mod thumbbar;
#[cfg(target_os = "macos")]
mod dock;
pub mod remote;
#[cfg(desktop)]
mod votes;
mod quiz;
mod jam;
mod rpm_update;
pub mod cast;
#[cfg(feature = "tv")]
pub mod tv;
// Phones: system media session / Discord presence are desktop-only for now.
#[cfg(target_os = "android")]
mod android_media;
#[cfg(target_os = "ios")]
mod ios_media;
#[cfg(target_os = "ios")]
mod ios_bridge;
#[cfg(mobile)]
mod mpris {
    pub type WindowHandle = Option<usize>;
    pub fn start(app: std::sync::Arc<crate::App>, handle: crate::Host, _: WindowHandle) {
        #[allow(unused_variables)]
        let handle = match handle {
            crate::Host::Tauri(h) => h,
            crate::Host::Server(_) => return,
        };
        // Android: the Kotlin foreground service polls this for its notification.
        #[cfg(target_os = "android")]
        {
            crate::cast::start(app.clone(), handle.clone());
            crate::android_media::start(app);
        }
        // iOS: lock-screen Now Playing + remote commands.
        #[cfg(target_os = "ios")]
        crate::ios_bridge::start(app, handle);
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let _ = (app, handle);
    }
}
#[cfg(mobile)]
mod discord {
    pub fn start(_: std::sync::Arc<crate::App>) {}
}
pub mod models;
mod persist;
mod win;
pub mod player;
pub mod ytdlp;
pub mod ytm;

use std::sync::Arc;

use models::{
    ArtistPage, AuthStatus, Collection, Explore, GenrePage, Home, Library, LikeState, Lyrics,
    PlayerState, Related, SearchResults, Settings, Track,
};
use parking_lot::Mutex;
use player::{NextChoice, Player};
use tauri::Manager;
use ytm::Ytm;

use crate::auth::SessionStore;

#[derive(serde::Serialize, Clone, Debug)]
pub struct NetState {
    /// The user switched offline mode on.
    pub mode: bool,
    /// The connection is down (detected).
    pub net_down: bool,
    /// Effective: mode || net_down.
    pub offline: bool,
}

pub struct App {
    ytm: std::sync::Arc<Ytm>,
    pub player: Player,
    http: reqwest::Client,
    store: SessionStore,
    settings: Mutex<Settings>,
    auth: Mutex<AuthStatus>,
    notify: Mutex<bool>,
    discord: Mutex<bool>,
    pub ui: Mutex<persist::UiMem>,
    pub pending_toast: Mutex<Option<String>>,
    skip_fails: std::sync::atomic::AtomicU32,
    /// Serialises library loads; callers that waited reuse the fresh result.
    library_slot: tokio::sync::Mutex<(u64, Option<Library>)>,
    library_calls: std::sync::atomic::AtomicU64,
    /// Serialises default Home loads (no chip params) so refresh spam shares one fetch.
    home_slot: tokio::sync::Mutex<(u64, Option<Home>)>,
    home_calls: std::sync::atomic::AtomicU64,
    /// Set when `restore_session` finishes (ok or empty) so Home doesn't race cookies.
    session_ready: std::sync::atomic::AtomicBool,
    /// Seed id currently being fetched for autoplay queue growth.
    autoplay_fetching: Mutex<Option<String>>,
    /// Video ids known to be in Liked Music (from library + like toggles).
    liked_ids: Mutex<std::collections::HashSet<String>>,
    /// Last library liked track list - used to open LM without rustypipe.
    liked_tracks: Mutex<Vec<Track>>,
    pub offline: std::sync::Arc<offline::Offline>,
    /// MP3 export queue (Export to MP3 on playlists / albums / liked).
    exporter: std::sync::Arc<export::Exporter>,
    /// True while music.youtube.com is unreachable (checked in the background).
    net_down: std::sync::atomic::AtomicBool,
    /// Earliest time a failed blend may be retried while offline.
    blend_retry: Mutex<Option<std::time::Instant>>,
    /// Local listening history for the Stats page.
    pub stats: stats::Stats,
    /// Recently played tracks for the Windows taskbar Jump List.
    pub recent: jumplist::Recent,
    /// Per-track loudness / beat-grid cache.
    pub analysis: std::sync::Arc<analysis::Analyzer>,
    /// SponsorBlock "music_offtopic" segments (used when the setting is on).
    sponsorblock: std::sync::Arc<sponsorblock::SponsorBlock>,
}

impl App {
    fn new() -> anyhow::Result<Self> {
        let store = SessionStore::new()?;
        let mut settings = load_settings(store.data_dir());
        smart::init(store.data_dir());
        netstats::init(store.data_dir());
        whisper::init(store.data_dir());
        // "balanced" was the default before "auto": whoever has no model yet
        // never chose it.
        if settings.lyrics_whisper_model == "balanced" && !whisper::any_model() {
            settings.lyrics_whisper_model = "auto".into();
        }
        // On from before it had a switch of its own.
        settings.karaoke_show |= settings.karaoke;
        separate::init(store.data_dir());
        #[cfg(feature = "native")]
        dj::voice::init(store.data_dir());
        #[cfg(feature = "native")]
        hum::init(store.data_dir());
        #[cfg(desktop)]
        sing::init(store.data_dir());
        stem::set_cut(settings.karaoke_ai_cut());
        #[cfg(feature = "spotify")]
        spotify::init(store.data_dir());
        let ytm = std::sync::Arc::new(Ytm::new()?);
        ytm.apply_settings(&settings);
        ytm.set_offline(settings.offline_mode);
        let offline = offline::Offline::open(&ytm.cache);
        let mock = std::env::var("TARN_MOCK_AUTH").ok().as_deref() == Some("1");
        let auth = if mock {
            AuthStatus {
                signed_in: true,
                mock: true,
                account: Some(models::AccountInfo {
                    name: "Alex Stefan".into(),
                    photo: None,
                    handle: Some("@preview".into()),
                    page_id: None,
                }),
                store: Some("mock".into()),
            }
        } else {
            // Signed in last time: show the account right away (name, photo,
            // cached playlists) instead of "Sign in" until the keyring read and
            // cookie restore finish. restore_session corrects it if the stored
            // session turns out to be gone.
            match account_cache::load(store.data_dir()) {
                Some(account) => AuthStatus {
                    signed_in: true,
                    mock: false,
                    account: Some(account),
                    store: None,
                },
                None => AuthStatus::default(),
            }
        };
        let player = Player::start();
        player.set_autoplay(settings.autoplay);
        player.set_automix(settings.automix, settings.automix_style());
        player.set_crossfade(
            settings.xf_on(),
            settings.xf_secs(),
            settings.album_continuity,
            settings.crossfade_manual,
        );
        player.set_eq(settings.eq_bands, settings.eq_enabled);
        player.set_fx(settings.speed, settings.speed_keep_pitch, settings.reverb, settings.karaoke_cut());
        player.set_measure(cfg!(feature = "native") && (settings.mashups || settings.run_mode));
        output::set_prefs(settings.output_device.clone(), settings.output_auto_switch);
        if settings.output_device.is_some() {
            player.set_output_device(settings.output_device.clone());
        }
        player.set_transition(settings.transition());
        let analysis = analysis::Analyzer::open(store.data_dir());
        player.set_analyzer(analysis.clone());
        {
            let p = player.clone();
            analysis.on_done(Box::new(move |id, _| p.analysis_ready(id)));
        }
        player.set_normalize(settings.normalize, settings.normalize_target);
        player.set_auto_dj(settings.auto_dj);
        player.set_waveform(settings.seek_waveform);
        if let Some(sess) = persist::load(store.data_dir()) {
            // Volume / shuffle / repeat / queue metadata - audio is armed later.
            player.set_volume(sess.volume);
            player.set_shuffle(sess.shuffle);
            player.set_repeat(&sess.repeat);
        }
        let stats = stats::Stats::open(store.data_dir(), settings.listening_stats);
        let recent = jumplist::Recent::open(store.data_dir());
        // First run / empty file: fill from the local listen log.
        recent.seed_from_listens(&stats.listens(0));
        Ok(Self {
            ytm,
            player,
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(12))
                .build()?,
            store,
            notify: Mutex::new(settings.notifications),
            discord: Mutex::new(settings.discord_presence),
            settings: Mutex::new(settings),
            auth: Mutex::new(auth),
            ui: Mutex::new(persist::UiMem::default()),
            pending_toast: Mutex::new(None),
            skip_fails: std::sync::atomic::AtomicU32::new(0),
            library_slot: tokio::sync::Mutex::new((0, None)),
            library_calls: std::sync::atomic::AtomicU64::new(0),
            home_slot: tokio::sync::Mutex::new((0, None)),
            home_calls: std::sync::atomic::AtomicU64::new(0),
            session_ready: std::sync::atomic::AtomicBool::new(is_mock()),
            autoplay_fetching: Mutex::new(None),
            liked_ids: Mutex::new(std::collections::HashSet::new()),
            liked_tracks: Mutex::new(Vec::new()),
            offline,
            exporter: export::Exporter::new(),
            net_down: std::sync::atomic::AtomicBool::new(false),
            blend_retry: Mutex::new(None),
            stats,
            recent,
            analysis,
            sponsorblock: sponsorblock::SponsorBlock::new(),
        })
    }

    /// Offline for any reason: the user's toggle or a dead connection.
    pub fn is_offline(&self) -> bool {
        self.ytm.is_offline()
    }

    /// Recompute the effective offline flag. Returns true if it changed.
    fn refresh_offline(&self) -> bool {
        let mode = self.settings.lock().offline_mode;
        let down = self.net_down.load(std::sync::atomic::Ordering::Relaxed);
        let was = self.ytm.is_offline();
        let now = mode || down;
        self.ytm.set_offline(now);
        if was && !now {
            self.offline.requeue_missing(&self.ytm.cache);
        }
        was != now
    }

    fn net_state(&self) -> NetState {
        NetState {
            mode: self.settings.lock().offline_mode,
            net_down: self.net_down.load(std::sync::atomic::Ordering::Relaxed),
            offline: self.ytm.is_offline(),
        }
    }

    pub fn notifications_enabled(&self) -> bool {
        *self.notify.lock()
    }

    pub fn discord_enabled(&self) -> bool {
        *self.discord.lock()
    }

    pub fn remember_liked(&self, ids: impl IntoIterator<Item = String>) {
        let mut g = self.liked_ids.lock();
        for id in ids {
            if !id.is_empty() {
                g.insert(id);
            }
        }
    }

    /// Replace the liked-id set from a full Liked Music snapshot.
    /// Insert-only refresh left unliked ids sticky for the whole session.
    /// An empty replace is ignored so a failed/partial library fetch cannot
    /// wipe every heart mid-play (that made likes flash then disappear).
    pub fn remember_liked_tracks(&self, tracks: Vec<Track>) {
        if tracks.is_empty() {
            return;
        }
        let mut g = self.liked_ids.lock();
        g.clear();
        for t in &tracks {
            if !t.id.is_empty() {
                g.insert(t.id.clone());
            }
        }
        drop(g);
        *self.liked_tracks.lock() = tracks;
    }

    pub fn clear_liked(&self) {
        self.liked_ids.lock().clear();
        self.liked_tracks.lock().clear();
    }

    pub fn liked_music_snapshot(&self) -> Option<Collection> {
        let tracks = self.liked_tracks.lock().clone();
        if tracks.is_empty() {
            return None;
        }
        let n = tracks.len() as u64;
        Some(Collection {
            kind: "playlist".into(),
            id: "LM".into(),
            playlist_id: Some("LM".into()),
            name: if spotify::active() { "Liked Songs" } else { "Liked Music" }.into(),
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

    pub fn set_liked_id(&self, id: &str, liked: bool) {
        if id.is_empty() {
            return;
        }
        let mut g = self.liked_ids.lock();
        if liked {
            g.insert(id.to_string());
        } else {
            g.remove(id);
        }
    }

    pub fn is_liked_id(&self, id: &str) -> bool {
        !id.is_empty() && self.liked_ids.lock().contains(id)
    }

    pub fn apply_known_rating(&self, id: &str) {
        let liked = self.is_liked_id(id);
        self.player.set_rating(liked, false);
    }
}

pub fn notify_icon() -> Option<String> {
    for p in [
        "/usr/share/icons/hicolor/256x256/apps/tarn.png",
        "/usr/share/pixmaps/tarn.png",
    ] {
        if std::path::Path::new(p).exists() {
            return Some(p.into());
        }
    }
    // Fall back to a copy of the bundled icon in the data dir so Windows
    // toasts and unpackaged runs have a file path to point at.
    let dir = dirs::data_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join(".local/share")))
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join("tarn");
    let dest = dir.join("notify.png");
    if !dest.exists() {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(&dest, include_bytes!("../icons/icon.png"));
    }
    if dest.is_file() {
        return Some(dest.to_string_lossy().into());
    }
    None
}

fn load_settings(dir: &std::path::Path) -> Settings {
    let p = dir.join("settings.json");
    if let Ok(s) = std::fs::read_to_string(&p) {
        if let Ok(raw) = serde_json::from_str::<serde_json::Value>(&s) {
            if let Ok(mut v) = serde_json::from_value::<Settings>(raw.clone()) {
                // One-shot: older builds defaulted notifications to on, and
                // that value was saved. Flip those to off exactly once.
                if raw.get("notifications_migrated").is_none() {
                    if v.notifications {
                        eprintln!(
                            "settings: migrating notifications from on (old default) to off"
                        );
                    }
                    v.notifications = false;
                    v.notifications_migrated = true;
                    save_settings(dir, &v);
                }
                return v;
            }
        }
    }
    Settings::default()
}

fn save_settings(dir: &std::path::Path, s: &Settings) {
    let p = dir.join("settings.json");
    if let Ok(j) = serde_json::to_string_pretty(s) {
        let _ = std::fs::write(p, j);
    }
}

fn is_mock() -> bool {
    std::env::var("TARN_MOCK_AUTH").ok().as_deref() == Some("1")
}

fn mock_library() -> Library {
    Library {
        signed_in: true,
        mock: true,
        account: Some(models::AccountInfo {
            name: "Alex Stefan".into(),
            photo: None,
            handle: Some("@preview".into()),
            page_id: None,
        }),
        playlists: vec![
            models::PlaylistCard {
                id: "LM".into(),
                name: "Liked".into(),
                cover: None,
                track_count: Some(128),
                ..Default::default()
            },
            models::PlaylistCard {
                id: "PLmock1".into(),
                name: "Evening".into(),
                cover: None,
                track_count: Some(42),
                ..Default::default()
            },
        ],
        liked: Vec::new(),
        albums: Vec::new(),
        artists: Vec::new(),
        recents: Vec::new(),
    }
}

async fn restore_session(app: &App, handle: &Host) {
    if is_mock() {
        app.session_ready
            .store(true, std::sync::atomic::Ordering::SeqCst);
        return;
    }
    match app.store.load() {
        Ok(Some((header, kind))) => {
            if !auth::session_ready_from_header(&header) {
                crate::diag::log("restore session: stored header not ready; ignoring");
            } else if let Err(e) = app.ytm.set_cookie_header(Some(header.clone())).await {
                eprintln!("restore session: {e}");
            } else {
                let store_label = match kind {
                    auth::StoreKind::Keyring => "keyring",
                    auth::StoreKind::EncryptedFile => "encrypted_file",
                };
                let complete = auth::session_complete_from_header(&header);
                // Mark signed-in as soon as cookies are applied so the UI does
                // not flash "Sign in" while account_menu is still in flight.
                if complete {
                    {
                        let mut a = app.auth.lock();
                        a.signed_in = true;
                        a.mock = false;
                        a.store = Some(store_label.into());
                    }
                    let _ = handle.emit(
                        "auth",
                        serde_json::json!({ "signed_in": true, "restored": true }),
                    );
                }
                // Unblock Home / library waiters before the slow account fetch.
                app.session_ready
                    .store(true, std::sync::atomic::Ordering::SeqCst);
                // Refresh PSIDTS first: a jar left unrotated since the last
                // run is what makes Google answer as signed out.
                if let Err(e) = app.ytm.rotate_cookies().await {
                    crate::diag::log(format!("restore session: {e}"));
                }
                // Cold start: account_menu often flakes (network / SAPISIDHASH
                // race). Retry a few times before deciding.
                let mut account = None;
                // Network errors at boot say nothing about the session; only a
                // real "guest" answer from YouTube may sign us out.
                let mut said_guest = false;
                for attempt in 0..3u32 {
                    match app.ytm.account().await {
                        Ok(Some(a)) if !crate::innertube::account_name_is_guest(&a.name) => {
                            account = Some(a);
                        }
                        Ok(_) => said_guest = true,
                        Err(e) => crate::diag::log(format!("restore session: account check failed: {e}")),
                    }
                    if account.is_some() {
                        break;
                    }
                    if attempt + 1 < 3 {
                        tokio::time::sleep(std::time::Duration::from_millis(
                            400 * (attempt as u64 + 1),
                        ))
                        .await;
                    }
                }
                if account.is_none() && complete {
                    // Device-bound sessions can only be renewed by the
                    // sign-in webview profile; let it refresh, then retry.
                    if refresh_session_from_webview(app, handle).await {
                        account = app
                            .ytm
                            .account()
                            .await
                            .ok()
                            .flatten()
                            .filter(|a| !crate::innertube::account_name_is_guest(&a.name));
                    }
                }
                if account.is_none() && !complete && said_guest {
                    // Google-only jar → guest "Settings" menu. Safe to drop.
                    eprintln!("restore session: incomplete cookies; clearing");
                    crate::diag::log("restore session: incomplete session — clearing");
                    let _ = app.ytm.set_cookie_header(None).await;
                    let _ = app.store.clear();
                    *app.auth.lock() = AuthStatus::default();
                } else {
                    // Keep a complete jar even when account_menu flakes.
                    // Clearing here logged people out on every relaunch.
                    if account.is_none() {
                        crate::diag::log(
                            "restore session: account verify failed; keeping stored cookies",
                        );
                    }
                    let mut a = app.auth.lock();
                    a.signed_in = true;
                    a.mock = false;
                    // Flaky verify: keep the cached name/photo, not "Signed in".
                    if account.is_some() {
                        a.account = account;
                    }
                    a.store = Some(store_label.into());
                }
                return;
            }
        }
        Ok(None) => {}
        Err(e) => eprintln!("session load: {e}"),
    }
    // Nothing usable stored: undo the "signed in last time" guess from App::new.
    {
        let mut a = app.auth.lock();
        if a.signed_in && a.store.is_none() && !a.mock {
            *a = AuthStatus::default();
        }
    }
    app.session_ready
        .store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Seconds to wait before refreshing a signed-out session again after
/// `failed` refreshes in a row did not bring it back: 1, 2, 4, 8 minutes,
/// then every 15. Each try may open a hidden browser window, and retrying
/// every minute forever helps nobody.
fn stale_retry_secs(failed: u32) -> u64 {
    const FIRST: u64 = 60;
    const MAX: u64 = 15 * 60;
    (FIRST << failed.min(4)).min(MAX)
}

/// Copy renewed cookies out of the sign-in webview profile (see
/// `login::refresh_from_profile`). True when a session was applied.
async fn refresh_session_from_webview(app: &App, handle: &Host) -> bool {
    use crate::auth::health;
    let before = app.ytm.cookie_header().unwrap_or_default();
    // Only the desktop app has the sign-in webview profile. The Tauri app
    // opens the hidden window itself; the native (GPUI) app has no webview,
    // so a small `--refresh-helper` process does it. Without that helper a
    // device-bound session was never renewed in the native app and Google
    // signed it out a while after every sign-in.
    let fresh = if let Some(tauri_handle) = handle.tauri() {
        login::refresh_from_profile(tauri_handle).await
    } else {
        #[cfg(desktop)]
        {
            // A plain jar renews itself through RotateCookies; only a
            // device-bound or signed-out one needs the browser profile.
            if !handle.is_desktop()
                || (!crate::auth::is_device_bound(&before) && !health::get().stale)
            {
                return false;
            }
            refresh_via_helper().await
        }
        #[cfg(not(desktop))]
        {
            return false;
        }
    };
    match fresh {
        Ok(Some(header)) => {
            let changed = crate::auth::changed_cookie_names(&before, &header);
            crate::diag::log(format!(
                "session refresh: device_bound={} changed={:?}",
                crate::auth::is_device_bound(&header),
                changed
            ));
            if changed.is_empty() {
                health::refreshed(true, "unchanged");
                return true;
            }
            if let Err(e) = app.store.save(&header) {
                crate::diag::log(format!("session refresh: save failed: {e}"));
            }
            if let Err(e) = app.ytm.set_cookie_header(Some(header)).await {
                crate::diag::log(format!("session refresh: apply failed: {e}"));
                health::refreshed(false, "apply failed");
                return false;
            }
            crate::diag::log("session refresh: cookies renewed from sign-in profile");
            health::refreshed(true, &format!("renewed {} cookies", changed.len()));
            true
        }
        Ok(None) => {
            health::refreshed(false, "no usable sign-in profile");
            false
        }
        Err(e) => {
            crate::diag::log(format!("session refresh: {e}"));
            health::refreshed(false, "error");
            false
        }
    }
}

async fn wait_session_ready(app: &App) {
    for _ in 0..100 {
        if app
            .session_ready
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(40)).await;
    }
}

#[tauri::command]
async fn search_tracks(app: AppS, query: String) -> Result<Vec<Track>, String> {
    app.ytm.search_tracks(&query).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn search_suggestions(app: AppS, query: String) -> Result<Vec<String>, String> {
    if spotify::active() {
        return Ok(Vec::new());
    }
    app.ytm
        .search_suggestions(&query)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn search_all(app: AppS, query: String) -> Result<SearchResults, String> {
    app.ytm.search_all(&query).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_home(
    app: AppS,
    handle: Host,
    params: Option<String>,
) -> Result<Home, String> {
    // Chip filters are one-shot; default Home is single-flight + disk-cached.
    if params.is_some() {
        wait_session_ready(&app).await;
        return app
            .ytm
            .home(params.as_deref(), |_| {})
            .await
            .map_err(|e| e.to_string());
    }

    // Don't race session restore - that was painting a logged-out 3-shelf Home
    // over the personalized cache (Listen again / New releases / …).
    wait_session_ready(&app).await;
    for _ in 0..30 {
        let signed = app.auth.lock().signed_in;
        let cookies = app.ytm.cookie_header().is_some();
        if cookies || !signed {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(40)).await;
    }

    let ticket = app
        .home_calls
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let mut slot = app.home_slot.lock().await;
    let spotify_home = spotify::active();
    let home = match &slot.1 {
        // Only a Home from the source chosen now.
        Some(h) if slot.0 > ticket && home_feed_ok(h) && home_is_spotify(h) == spotify_home => h.clone(),
        _ => {
            let handle2 = handle.clone();
            let h = app
                .ytm
                .home(None, move |partial| {
                    if home_feed_ok(partial) {
                        let _ = handle2.emit("home-partial", partial.clone());
                    }
                })
                .await
                .map_err(|e| e.to_string())?;
            // The source changed while it loaded: don't keep it.
            if spotify::active() == spotify_home {
                slot.0 = app
                    .home_calls
                    .load(std::sync::atomic::Ordering::SeqCst);
                slot.1 = Some(h.clone());
                save_home_cache(&app, &h);
            }
            h
        }
    };
    // Mix-art placeholders need a few `next` lookups - do them after the UI
    // already has Home, then push a partial with real covers.
    // YouTube mixes only: Spotify's covers come with its Home.
    if home.signed_in && !spotify_home {
        let app2 = app.inner().clone();
        let handle2 = handle.clone();
        let mut home2 = home.clone();
        tauri::async_runtime::spawn(async move {
            app2.ytm.fill_mix_covers(&mut home2).await;
            if home_feed_ok(&home2) {
                {
                    let mut slot = app2.home_slot.lock().await;
                    if let Some(cur) = slot.1.as_mut() {
                        // Keep shelf structure; only patch covers we resolved.
                        for (i, sh) in home2.shelves.iter().enumerate() {
                            if let Some(dst) = cur.shelves.get_mut(i) {
                                for (j, it) in sh.items.iter().enumerate() {
                                    if let Some(slot_it) = dst.items.get_mut(j) {
                                        if slot_it.id == it.id {
                                            if let Some(c) = it.cover.clone() {
                                                slot_it.cover = Some(c);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        home2 = cur.clone();
                    }
                }
                save_home_cache(&app2, &home2);
                let _ = handle2.emit("home-partial", home2);
            }
        });
    }
    Ok(home)
}

/// A loaded library is from the source chosen now (one from before a
/// switch can still sit in the shared slot while the switch happens).
fn library_from_source(l: &Library) -> bool {
    let first = l.playlists.iter().map(|p| &p.id).filter(|id| !matches!(id.as_str(), "LM" | "SE")).chain(l.liked.iter().map(|t| &t.id)).next();
    first.is_some_and(|id| spotify::is_spotify(id) == spotify::active())
}

/// A Home from Spotify (its items carry Spotify ids).
fn home_is_spotify(h: &Home) -> bool {
    h.shelves.iter().flat_map(|s| &s.items).any(|i| spotify::is_spotify(&i.id))
}

/// Personalized Home is usually fat; a 3-shelf Throwback/Quick picks blob is
/// the logged-out race we must not treat as a successful refresh.
pub(crate) fn home_feed_ok(h: &Home) -> bool {
    if h.shelves.is_empty() {
        return false;
    }
    if h.shelves.len() >= 6 {
        return true;
    }
    h.shelves.iter().any(|s| {
        let t = s.title.to_lowercase();
        t.contains("listen again")
            || t.contains("mixed for you")
            || t.contains("forgotten")
            || t.contains("covers and remix")
            || t.contains("daily discover")
            || t.contains("new release")
    })
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct HomeCacheFile {
    account: Option<String>,
    home: Home,
}

fn home_cache_path(app: &App) -> std::path::PathBuf {
    app.store.data_dir().join(if spotify::active() { "home-cache-spotify.json" } else { "home-cache.json" })
}

/// Who is signed in: the Spotify account while Spotify is the source, else
/// the YouTube Music one.
fn source_auth(app: &App) -> AuthStatus {
    if spotify::active() {
        return AuthStatus { signed_in: true, mock: false, account: spotify::account_info(), store: Some("spotify".into()) };
    }
    app.auth.lock().clone()
}

/// The music source changed or its account did: drop what was loaded from
/// the other one, and have the UI ask again.
#[cfg(feature = "native")]
pub(crate) fn source_changed(app: &App, handle: &Host) {
    if let Ok(mut slot) = app.home_slot.try_lock() {
        slot.1 = None;
    }
    if let Ok(mut slot) = app.library_slot.try_lock() {
        slot.1 = None;
    }
    app.clear_liked();
    let _ = handle.emit("auth", serde_json::json!({}));
}

fn save_home_cache(app: &App, home: &Home) {
    if !home_feed_ok(home) {
        crate::diag::log(format!(
            "home cache: skip thin feed ({} shelves)",
            home.shelves.len()
        ));
        return;
    }
    // Never a Home from the other source (one that finished loading after a switch).
    if home_is_spotify(home) != spotify::active() {
        return;
    }
    let account = source_auth(app).account.map(|a| a.name);
    // Don't persist a logged-out snapshot over a signed-in account.
    if account.is_some() && !home.signed_in {
        return;
    }
    // Keep a richer disk snapshot if this live result is thinner.
    if let Ok(bytes) = std::fs::read(home_cache_path(app)) {
        if let Ok(prev) = serde_json::from_slice::<HomeCacheFile>(&bytes) {
            if home_is_spotify(&prev.home) == spotify::active() && prev.home.shelves.len() > home.shelves.len().saturating_add(2) {
                crate::diag::log(format!(
                    "home cache: keep richer snapshot ({} > {} shelves)",
                    prev.home.shelves.len(),
                    home.shelves.len()
                ));
                return;
            }
        }
    }
    let path = home_cache_path(app);
    let file = HomeCacheFile {
        account,
        home: home.clone(),
    };
    if let Ok(json) = serde_json::to_vec(&file) {
        std::thread::spawn(move || {
            let tmp = path.with_extension("json.tmp");
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        });
    }
}

/// Instant Home paint while the live feed refreshes in the background.
#[tauri::command]
fn get_home_cached(app: AppS) -> Option<Home> {
    let bytes = std::fs::read(home_cache_path(&app)).ok()?;
    let file: HomeCacheFile = serde_json::from_slice(&bytes).ok()?;
    if file.home.shelves.is_empty() || home_is_spotify(&file.home) != spotify::active() {
        return None;
    }
    let auth = source_auth(&app);
    let name = auth.account.as_ref().map(|a| a.name.clone());
    let signed = auth.signed_in;
    if signed {
        match (name.as_deref(), file.account.as_deref()) {
            // Same account.
            (Some(n), Some(a)) if n == a => Some(file.home),
            // Different named account - never flash the wrong feed.
            (Some(_), Some(_)) => None,
            // Account name not restored yet, or cache written before name landed:
            // still paint the last signed-in snapshot so Home isn't blank.
            (_, _) if file.home.signed_in => Some(file.home),
            _ => None,
        }
    } else if file.account.is_none() && !file.home.signed_in {
        Some(file.home)
    } else {
        None
    }
}

#[tauri::command]
fn clear_home_cache(app: AppS) -> Result<(), String> {
    let path = home_cache_path(&app);
    let _ = std::fs::remove_file(path);
    if let Ok(mut slot) = app.home_slot.try_lock() {
        slot.1 = None;
    }
    Ok(())
}

#[tauri::command]
async fn get_explore(app: AppS) -> Result<Explore, String> {
    app.ytm.explore().await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_genre(app: AppS, id: String) -> Result<GenrePage, String> {
    app.ytm.genre(&id).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_charts(app: AppS) -> Result<Home, String> {
    app.ytm.charts_page().await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_new_releases(app: AppS) -> Result<Home, String> {
    app.ytm.new_releases().await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_artist(app: AppS, id: String) -> Result<ArtistPage, String> {
    app.ytm.artist(&id).await.map_err(|e| e.to_string())
}

/// Lightweight artist portrait for Stats (and similar) - no full page payload.
#[tauri::command]
async fn get_artist_cover(app: AppS, id: String) -> Result<Option<String>, String> {
    app.ytm.artist_cover(&id).await.map_err(|e| e.to_string())
}

/// Session restore runs in the background after launch. A page restored from
/// the last session asks before it finishes, so the request goes out without
/// the account: Liked Music comes back as a 100-track public list and private
/// playlists fail or come back partial. Wait for the cookies (up to 10s) when
/// a saved session exists; a signed-out user does not wait.
async fn wait_for_session(app: &App) {
    if app.ytm.cookie_header().is_some() || !matches!(app.store.load(), Ok(Some(_))) {
        return;
    }
    for _ in 0..100 {
        if app.ytm.cookie_header().is_some() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

#[tauri::command]
async fn get_album(app: AppS, id: String) -> Result<Collection, String> {
    wait_for_session(&app).await;
    app.ytm.album(&id).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_playlist(app: AppS, id: String) -> Result<Collection, String> {
    let bare = id.strip_prefix("VL").unwrap_or(&id);
    if bare == "LM" {
        if let Some(c) = app.liked_music_snapshot() {
            return Ok(c);
        }
        wait_for_session(&app).await;
        // The full library load holds this lock while it runs; wait for it
        // instead of paging Liked Music a second time in parallel, which has
        // returned only the first 100 tracks.
        // If nobody has started loading it yet (this page was asked first,
        // e.g. restored from the last session), load it here and share it.
        let ticket = app
            .library_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let mut slot = app.library_slot.lock().await;
        let lib = match &slot.1 {
            Some(l) if slot.0 > ticket && library_from_source(l) => Some(l.clone()),
            _ => match app.ytm.library().await {
                Ok(l) => {
                    if l.signed_in {
                        slot.0 = app
                            .library_calls
                            .load(std::sync::atomic::Ordering::SeqCst);
                        slot.1 = Some(l.clone());
                    }
                    Some(l)
                }
                Err(_) => None,
            },
        };
        drop(slot);
        if let Some(lib) = lib {
            if lib.signed_in && !lib.liked.is_empty() {
                app.remember_liked_tracks(lib.liked);
                if let Some(c) = app.liked_music_snapshot() {
                    return Ok(c);
                }
            }
        }
    }
    wait_for_session(&app).await;
    app.ytm.playlist(&id).await.map_err(|e| e.to_string())
}

/// First page of a playlist for an instant paint; `get_playlist` follows with
/// the whole list. Liked Music is already cached whole, so it is not split.
#[tauri::command]
async fn get_playlist_head(app: AppS, id: String) -> Result<Collection, String> {
    let bare = id.strip_prefix("VL").unwrap_or(&id);
    if bare == "LM" {
        return get_playlist(app, id).await;
    }
    wait_for_session(&app).await;
    app.ytm.playlist_head(&id).await.map_err(|e| e.to_string())
}

/// Music video to show behind the fullscreen player, if the song has one.
#[tauri::command]
async fn bg_video(
    app: AppS,
    id: String,
    is_video: bool,
) -> Result<Option<bgvideo::BgVideo>, String> {
    if spotify::is_spotify(&id) {
        return Ok(None);
    }
    bgvideo::resolve(&app.ytm, &id, is_video)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn bg_video_cache_size() -> u64 {
    bgvideo::cache_bytes()
}

#[tauri::command]
fn bg_video_cache_clear() {
    bgvideo::clear_cache();
}

#[tauri::command]
async fn get_lyrics(app: AppS, id: String) -> Result<Lyrics, String> {
    let best = lyrics_online(&app, &id).await;
    // Nothing synced online: lyrics Whisper made earlier for this song.
    if !matches!(&best, Ok(l) if l.synced) {
        if let Some(w) = whisper::cached(&id) {
            return Ok(w);
        }
    }
    best
}

pub(crate) async fn lyrics_online(app: &App, id: &str) -> Result<Lyrics, String> {
    let id = id.to_string();
    // Spotify's rules keep other services' lyrics off its songs.
    if spotify::is_spotify(&id) {
        return Ok(Lyrics::default());
    }
    let yt = if local_files::is_local(&id) {
        Ok(Lyrics::default())
    } else {
        app.ytm.lyrics(&id).await.map_err(|e| e.to_string())
    };
    if matches!(&yt, Ok(l) if l.synced) || !app.settings.lock().lyrics_lrclib {
        return yt;
    }
    // No timed lyrics from YouTube Music: try LRCLIB for the track we know.
    let track = {
        let (queue, _) = app.player.queue_and_index();
        queue.into_iter().find(|t| t.id == id)
    };
    if let Some(track) = track {
        if let Some(l) = lrclib::lyrics(&track).await {
            let yt_empty = !matches!(&yt, Ok(y) if !y.lines.is_empty());
            if l.synced || yt_empty {
                return Ok(l);
            }
        }
    }
    yt
}

/// Karaoke with AI: the model, and the song being worked on.
#[tauri::command]
fn voices_status() -> separate::Status {
    separate::status()
}

#[tauri::command]
async fn voices_download() -> Result<(), String> {
    separate::download().await
}

#[tauri::command]
fn voices_cancel() {
    separate::cancel_download();
}

/// Drop the model and the voices made with it.
#[tauri::command]
fn voices_delete() {
    separate::delete();
}

/// The player, as the voice worker sees it.
#[cfg(feature = "stems")]
pub(crate) struct VoiceDeck(pub(crate) std::sync::Arc<App>);

#[cfg(feature = "stems")]
impl separate::Deck for VoiceDeck {
    fn wanted(&self) -> bool {
        let s = self.0.settings.lock();
        s.karaoke && s.karaoke_ai
    }
    fn now(&self) -> Option<(String, std::sync::Arc<decode::GrowingBody>, f64)> {
        self.0.player.heard().filter(|(id, _, _)| !spotify::is_spotify(id))
    }
    fn next(&self) -> Option<String> {
        let (q, i) = self.0.player.queue_and_index();
        q.get(i + 1).map(|t| t.id.clone())
    }
    fn audio(&self, id: &str) -> Option<std::sync::Arc<decode::GrowingBody>> {
        self.0.ytm.cache.read_complete(id).map(decode::GrowingBody::from_complete)
    }
}

#[cfg(all(feature = "stems", desktop))]
impl sing::Stage for VoiceDeck {
    fn wanted(&self) -> Option<Option<String>> {
        let s = self.0.settings.lock();
        (s.karaoke && s.karaoke_ai && s.karaoke_mic && separate::have_model()).then(|| s.karaoke_mic_device.clone())
    }
    fn now(&self) -> Option<(String, Option<std::sync::Arc<stem::Stem>>, f64, f64, bool)> {
        let (id, body, _) = separate::Deck::now(self)?;
        let s = self.0.player.snapshot();
        Some((id, body.stem(), s.position, s.duration, s.playing))
    }
}

/// Microphones for the karaoke score.
#[tauri::command]
fn microphones() -> Vec<String> {
    #[cfg(desktop)]
    return sing::microphones();
    #[cfg(not(desktop))]
    Vec::new()
}

/// Whisper lyrics: models, the running job, songs done.
#[tauri::command]
fn whisper_status() -> whisper::Status {
    whisper::status()
}

/// Make lyrics for a song with Whisper (in the background; progress comes as
/// `whisper` events). Times the song's plain lyrics when it has some.
#[tauri::command]
async fn whisper_generate(app: AppS, handle: Host, id: String) -> Result<(), String> {
    if id.is_empty() {
        return Err("No song".into());
    }
    if spotify::is_spotify(&id) {
        return Err("Not for Spotify songs".into());
    }
    whisper::forget(&id);
    let plain = lyrics_online(&app, &id).await.ok().filter(|l| !l.synced && !l.lines.is_empty());
    let duration = {
        let (queue, _) = app.player.queue_and_index();
        queue.iter().find(|t| t.id == id).and_then(|t| t.duration).map(f64::from)
    };
    let model = app.settings.lock().lyrics_whisper_model.clone();
    let h = handle.clone();
    let emit: whisper::Emit = Arc::new(move |s| {
        let _ = h.emit("whisper", s.clone());
    });
    whisper::start(app.ytm.clone(), id, model, plain, duration, emit)
}

#[tauri::command]
fn whisper_cancel() {
    whisper::cancel();
}

/// Back to no lyrics for this song.
#[tauri::command]
fn whisper_forget(id: String) {
    whisper::forget(&id);
}

#[tauri::command]
fn whisper_delete_model(model: String) {
    whisper::delete_model(&model);
}

#[tauri::command]
fn whisper_clear() {
    whisper::clear_cache();
}

#[tauri::command]
async fn get_related(app: AppS, id: String) -> Result<Related, String> {
    if local_files::is_local(&id) {
        return Ok(Related::default());
    }
    app.ytm.related(&id).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn start_radio(app: AppS, id: String) -> Result<(), String> {
    let snap = app.player.snapshot();
    let seed = snap.track.clone().filter(|t| t.id == id);
    let mut tracks = app.ytm.radio(&id).await.map_err(|e| e.to_string())?;
    // A song's radio is music only; an episode's may hold other episodes.
    if !seed.as_ref().is_some_and(|t| t.is_episode) {
        tracks.retain(|t| !t.is_episode || t.id == id);
    }
    let tracks = crate::ytm::seed_first(tracks, seed, &id);
    if tracks.is_empty() {
        return Err("No radio tracks".into());
    }
    // Already playing this seed: replace the queue without restarting.
    if snap.track.as_ref().map(|t| t.id.as_str()) == Some(id.as_str())
        && (snap.playing || snap.loading)
    {
        app.player.replace_queue(tracks.clone(), 0);
        prefetch_ahead(&app, &tracks, 0);
        return Ok(());
    }
    let t = tracks[0].clone();
    start_playback(&app, t, tracks, 0).await
}

/// Click on one song in search results or a Home shelf: play it now, then
/// queue its radio like YouTube Music does. Queueing the rest of the list
/// instead meant a search for one song played other uploads of that same
/// song next, and Home always played the same shelf in the same order.
#[tauri::command]
async fn play_song_radio(
    app: AppS,
    handle: Host,
    track: Track,
) -> Result<(), String> {
    let seed = track.clone();
    start_playback(&app, track, vec![seed.clone()], 0).await?;
    // A podcast episode plays on its own: no song radio queued behind it.
    // A local file has none.
    if seed.is_episode || local_files::is_local(&seed.id) {
        return Ok(());
    }
    let app = app.inner().clone();
    tauri::async_runtime::spawn(async move {
        let radio = match app.ytm.radio(&seed.id).await {
            Ok(r) => r,
            Err(e) => {
                diag::log(format!("song radio {}: {e}", seed.id));
                return;
            }
        };
        let raw = radio.len();
        // Drops the seed, other uploads of the same song, recently heard
        // songs, and caps tracks per artist.
        let picked = smart::pick_autoplay(radio, std::slice::from_ref(&seed), 40);
        // Only if the user is still on this song alone (no newer click).
        let (queue, index) = app.player.queue_and_index();
        if queue.len() != 1 || queue.get(index).map(|t| t.id.as_str()) != Some(seed.id.as_str()) {
            return;
        }
        let mut tracks = vec![queue[0].clone()];
        tracks.extend(picked);
        diag::log(format!(
            "song radio {}: queued {} of {raw} radio tracks",
            seed.id,
            tracks.len() - 1
        ));
        app.player.replace_queue(tracks.clone(), 0);
        prefetch_ahead(&app, &tracks, 0);
        let _ = handle.emit("player", app.player.snapshot());
    });
    Ok(())
}

#[tauri::command]
async fn start_artist_radio(app: AppS, radio_id: String) -> Result<(), String> {
    let tracks = app
        .ytm
        .radio_id(&radio_id)
        .await
        .map_err(|e| e.to_string())?;
    let tracks = crate::ytm::seed_first(tracks, None, "");
    if tracks.is_empty() {
        return Err("No radio tracks".into());
    }
    let t = tracks[0].clone();
    start_playback(&app, t, tracks, 0).await
}

#[tauri::command]
async fn play(
    app: AppS,
    track: Track,
    queue: Vec<Track>,
    index: usize,
) -> Result<(), String> {
    start_playback(&app, track, queue, index).await
}

pub(crate) async fn start_playback(
    app: &App,
    track: Track,
    queue: Vec<Track>,
    index: usize,
) -> Result<(), String> {
    // Explicit click: never silently substitute another song on failure.
    start_playback_at(app, track, queue, index, 0.0, false, true, false).await
}

/// Jump List / second-instance `--play <id>`: look up metadata we stored, then play.
fn play_from_jumplist(handle: Host, app: Arc<App>, id: String) {
    tauri::async_runtime::spawn(async move {
        let mut track = app.recent.get(&id).unwrap_or_else(|| Track {
            id: id.clone(),
            title: id.clone(),
            ..Default::default()
        });
        track.ensure_cover();
        let queue = vec![track.clone()];
        if let Err(e) = start_playback(&app, track, queue, 0).await {
            eprintln!("jumplist play {id}: {e}");
            *app.pending_toast.lock() = Some(format!("Couldn't play from Jump List: {e}"));
        }
        let _ = handle.emit("player", app.player.snapshot());
    });
}

pub(crate) async fn start_playback_at(
    app: &App,
    track: Track,
    queue: Vec<Track>,
    index: usize,
    start: f64,
    paused: bool,
    // True for Next/Prev/clicking a track; false for natural end advance.
    manual: bool,
    // Auto-advance on failure (queue play / next). Never for mid-track
    // recover or session restore - that was skipping while listening.
    skip_on_fail: bool,
) -> Result<(), String> {
    let id = track.id.clone();
    // Offline: only downloaded songs can play. Hop over the rest when moving
    // through the queue; refuse an explicit click with a clear reason.
    // A missing local file is not about the connection: it fails below.
    let (mut queue, mut index) = (queue, index);
    if queue.iter().any(|t| spotify::mixes(&id, &t.id)) {
        // From lists made of everything heard (stats, history).
        index -= queue.iter().take(index).filter(|t| spotify::mixes(&id, &t.id)).count();
        queue.retain(|t| !spotify::mixes(&id, &t.id));
    }
    if app.is_offline() && !local_files::is_local(&id) && !app.ytm.cache.has_complete(&id) {
        if skip_on_fail {
            let next = queue
                .iter()
                .enumerate()
                .skip(index + 1)
                .find(|(_, t)| app.ytm.cache.has_complete(&t.id))
                .map(|(i, t)| (i, t.clone()));
            if let Some((i, t)) = next {
                return Box::pin(start_playback_at(
                    app, t, queue, i, start, paused, manual, skip_on_fail,
                ))
                .await;
            }
            *app.pending_toast.lock() = Some("No more downloaded songs in the queue".into());
            return Err("Offline - nothing else downloaded".into());
        }
        let msg = "Not downloaded - available when you're back online".to_string();
        app.player.set_error(msg.clone());
        *app.pending_toast.lock() = Some(format!("{} isn't downloaded", track.title));
        return Err(msg);
    }
    let mut track = track;
    track.ensure_cover();
    // A podcast episode picks up where it was left.
    let start = if start <= 0.0 && track.is_episode {
        episodes::resume_at(app.store.data_dir(), &track.id).unwrap_or(0.0)
    } else {
        start
    };
    let cover = track.cover.clone();
    let snap = app.player.snapshot();
    let same = snap
        .track
        .as_ref()
        .is_some_and(|t| t.id == track.id);
    // Mid-track re-resolve must not crossfade or cut into itself, and must
    // keep the current position (set_loading used to zero it).
    let style = if paused {
        crate::player::PlayStyle::Armed
    } else if same && start > 0.05 {
        crate::player::PlayStyle::Fresh
    } else if snap.playing && snap.track.as_ref().is_some_and(|t| !spotify::is_spotify(&t.id)) && !spotify::is_spotify(&track.id) {
        if app.player.should_crossfade(snap.track.as_ref(), &track, manual) {
            crate::player::PlayStyle::Crossfade(app.player.crossfade_secs())
        } else {
            crate::player::PlayStyle::Cut
        }
    } else {
        crate::player::PlayStyle::Fresh
    };
    if manual {
        // After the decision so a resolve retry cannot trip the rapid window.
        app.player.note_manual_nav();
    }
    diag::log(format!(
        "play: {:?}{} {} → {}",
        style,
        if manual { " (manual)" } else { "" },
        snap.track.as_ref().map(|t| t.id.as_str()).unwrap_or("-"),
        track.id,
    ));
    // Overlap styles: keep the outgoing UI/clock until the mixer starts the
    // fade (same idea as natural end-blend). Swapping early made the seek bar
    // jump to the end of the next song while the old one was still audible.
    let defer_ui = matches!(
        style,
        crate::player::PlayStyle::Crossfade(_) | crate::player::PlayStyle::Cut
    ) && snap.playing
        && snap.track.is_some();
    // Heart follows the audible/UI track. During crossfade/cut the outgoing
    // title stays on screen, so stash the next rating and apply it on adopt.
    // For Fresh/Armed, apply *after* prepare so we don't briefly keep the
    // previous track's heart (prepare leaves liked untouched).
    let known_liked = app.is_liked_id(&id);
    if defer_ui {
        app.player.set_pending_rating(known_liked, false);
    }
    let index = if defer_ui {
        app.player.begin_manual_blend(queue.clone(), index)
    } else {
        if let Some(d) = track.duration {
            app.player.set_duration(d as f64);
        }
        app.player
            .prepare(track.clone(), queue.clone(), index, start, true);
        app.apply_known_rating(&id);
        index
    };
    let gen = app.player.play_gen();
    #[cfg(target_os = "ios")]
    if !paused {
        crate::ios_media::ensure_playback_session();
    }

    // Cover/accent is decorative - never block the play path on it.
    if let Some(url) = cover {
        let http = app.http.clone();
        let player = app.player.clone();
        tauri::async_runtime::spawn(async move {
            if local_files::is_cover(&url) {
                if let Some(rgb) = local_files::cover_path(&url)
                    .and_then(|p| std::fs::read(p).ok())
                    .and_then(|b| color::accent_from_bytes(&b))
                {
                    player.set_accent(Some(rgb));
                }
                return;
            }
            if let Ok(resp) = http.get(&url).send().await {
                if let Ok(bytes) = resp.bytes().await {
                    netstats::add(netstats::Kind::Images, bytes.len());
                    if let Some(rgb) = color::accent_from_bytes(&bytes) {
                        player.set_accent(Some(rgb));
                    }
                }
            }
        });
    }

    match app.ytm.stream(&id).await {
        Ok(stream) => {
            if app.player.play_gen() != gen {
                return Ok(());
            }
            let next_dur = stream.duration;
            if !defer_ui {
                if let Some(d) = next_dur {
                    app.player.set_duration(d);
                    app.player.fill_track_duration(&id, d);
                }
            } else if let Some(d) = next_dur {
                // Don't touch the outgoing duration; stash on the body so the
                // first snapshot after adopt is right.
                app.player.fill_track_duration(&id, d);
            }
            if crate::cast::is_connected() {
                if defer_ui {
                    if let Some(d) = next_dur {
                        track.duration = Some(d.round().max(0.0) as u32);
                    }
                    app.player.prepare(track.clone(), queue.clone(), index, start, false);
                    app.apply_known_rating(&id);
                }
                app.player.pause();
                app.skip_fails.store(0, std::sync::atomic::Ordering::Relaxed);
                crate::cast::load_track(
                    &track,
                    Some(&stream.url),
                    stream.mime.as_deref(),
                    next_dur,
                    start,
                    !paused,
                );
                prefetch_ahead(app, &queue, index);
                return Ok(());
            }
            match app.ytm.start_audio(&id, &stream).await {
                Ok(audio) => {
                    if app.player.play_gen() != gen {
                        return Ok(());
                    }
                    if defer_ui {
                        if let Some(d) = next_dur {
                            audio.set_duration(d);
                            track.duration = Some(d.round().max(0.0) as u32);
                        }
                        app.player.queue_adopt(track.clone(), index);
                    }
                    let r = app
                        .player
                        .play_stream(stream, audio, start, style)
                        .map_err(|e| e.to_string());
                    if app.player.play_gen() != gen {
                        // A newer play() won the race - don't prefetch for us.
                        return Ok(());
                    }
                    if r.is_ok() {
                        app.skip_fails.store(0, std::sync::atomic::Ordering::Relaxed);
                        if defer_ui {
                            if let Some(d) = next_dur {
                                // If adopt already flushed, keep duration in sync.
                                app.player.set_duration(d);
                            }
                        }
                    } else if defer_ui {
                        app.player.clear_blending();
                    }
                    prefetch_ahead(app, &queue, index);
                    r
                }
                Err(e) => {
                    if app.player.play_gen() != gen {
                        return Ok(());
                    }
                    if defer_ui {
                        app.player.clear_blending();
                    }
                    let msg = short_err(&e.to_string());
                    playback_failed(app, &track, &queue, index, msg, skip_on_fail).await
                }
            }
        }
        Err(e) => {
            if app.player.play_gen() != gen {
                return Ok(());
            }
            if defer_ui {
                app.player.clear_blending();
            }
            let msg = short_err(&e.to_string());
            playback_failed(app, &track, &queue, index, msg, skip_on_fail).await
        }
    }
}

/// After every client and yt-dlp path has failed, optionally skip to the
/// next track. Mid-track recover / session restore must not auto-advance
/// (a 403→re-resolve miss used to skip while the user was still listening).
/// Stop after three consecutive skips when advancing through the queue.
async fn playback_failed(
    app: &App,
    track: &Track,
    queue: &[Track],
    index: usize,
    msg: String,
    skip_on_fail: bool,
) -> Result<(), String> {
    let title = track.title.clone();
    #[cfg(feature = "spotify")]
    if spotify::is_spotify(&track.id) && !spotify::soloist::ready() {
        // The next one wouldn't play either.
        app.player.set_error(msg.clone());
        *app.pending_toast.lock() = Some(msg.clone());
        return Err(msg);
    }
    if !skip_on_fail {
        eprintln!("playback failed (hold): {msg} - {title}");
        app.player.set_error(msg.clone());
        *app.pending_toast.lock() = Some(format!("Couldn't play {title}"));
        return Err(msg);
    }
    let n = app
        .skip_fails
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        + 1;
    let failed_id = track.id.clone();
    eprintln!("playback failed ({n}): {msg} - {title}");
    if n > 3 {
        app.player.set_error(msg.clone());
        return Err(msg);
    }
    *app.pending_toast.lock() = Some(format!("Couldn't play {title}, skipping"));
    // Go past the song that failed, not "next after the current one": during
    // a crossfade / cut the failed song never became current, so advancing
    // from the current track picked the same broken song again and again.
    // Songs YouTube says are gone are hopped over without another try.
    let after = queue
        .iter()
        .enumerate()
        .skip(index + 1)
        .find(|(_, t)| !app.ytm.is_unavailable(&t.id))
        .map(|(i, t)| (i, t.clone()));
    if let Some((i, t)) = after {
        let res = Box::pin(start_playback_at(
            app,
            t,
            queue.to_vec(),
            i,
            0.0,
            false,
            false,
            true,
        ))
        .await;
        if res.is_err() {
            app.player.set_error(msg.clone());
        }
        return res;
    }
    match Box::pin(advance(app, false)).await {
        Ok(()) => {
            let still = app.player.snapshot();
            if still.track.as_ref().is_some_and(|t| t.id == failed_id) {
                app.player.set_error(msg.clone());
                Err(msg)
            } else {
                Ok(())
            }
        }
        Err(_) => {
            app.player.set_error(msg.clone());
            Err(msg)
        }
    }
}


async fn restore_playback(app: &App) {
    let Some(sess) = persist::load(app.store.data_dir()) else {
        return;
    };
    {
        let mut ui = app.ui.lock();
        if ui.view.is_none() {
            *ui = persist::UiMem {
                view: sess.view.clone(),
                search_q: sess.search_q.clone(),
                scroll: sess.scroll,
            };
        }
    }
    persist::apply_player_prefs(app, &sess);
    if sess.queue.is_empty() {
        return;
    }
    let idx = sess.index.min(sess.queue.len() - 1);
    let track = sess.queue[idx].clone();
    let queue = sess.queue.clone();
    let pos = {
        let dur = track.duration.map(|d| d as f64).unwrap_or(0.0);
        let p = sess.position.max(0.0);
        if dur > 1.0 {
            p.min(dur - 0.4).max(0.0)
        } else {
            p
        }
    };
    let resume = app.settings.lock().resume_on_start;
    // paused=true arms silently; paused=false starts playback immediately.
    if let Err(e) = start_playback_at(app, track, queue, idx, pos, !resume, false, false).await {
        eprintln!("restore playback: {e}");
    }
}

/// Similar tracks for when the queue runs out (autoplay).
/// More songs for autoplay. Mixes the running radio, the seed's related
/// songs and sometimes a radio of another song you played lately, then drops
/// what's already queued or heard recently (see `smart`).
async fn fetch_autoplay_more(
    ytm: &crate::ytm::Ytm,
    player: &crate::player::Player,
    seed_id: &str,
) -> Vec<Track> {
    if seed_id.is_empty() {
        return Vec::new();
    }
    const BATCH: usize = 25;
    let (queue, index) = player.queue_and_index();
    let seed_track = queue
        .get(index)
        .filter(|t| t.id == seed_id)
        .or_else(|| queue.iter().find(|t| t.id == seed_id))
        .cloned();
    // After a podcast episode, autoplay stops instead of guessing at music
    // (or more talk) from it.
    // The same after a local file: YouTube does not know it.
    if seed_track.as_ref().is_some_and(|t| t.is_episode) || local_files::is_local(seed_id) {
        return Vec::new();
    }
    // A Spotify song: Spotify's radio for it, and now and then for another
    // Spotify song heard lately (YouTube's radio would mix in its songs).
    if spotify::is_spotify(seed_id) {
        let mut pool = ytm.radio(seed_id).await.unwrap_or_else(|e| {
            eprintln!("autoplay spotify radio: {e}");
            Vec::new()
        });
        if let Some(alt) = seed_track.as_ref().and_then(smart::alt_seed).filter(|a| spotify::is_spotify(a)) {
            if smart::pick_autoplay(pool.clone(), &queue, BATCH).len() < 10 || rand::random::<f32>() < 0.35 {
                pool.extend(ytm.radio(&alt).await.unwrap_or_default());
            }
        }
        return smart::pick_autoplay(pool, &queue, BATCH);
    }
    let mut pool: Vec<Track> = Vec::new();
    match ytm.radio_continue().await {
        Ok(m) => pool.extend(m),
        Err(e) => eprintln!("autoplay radio_continue: {e}"),
    }
    let fresh = |pool: &[Track]| smart::pick_autoplay(pool.to_vec(), &queue, BATCH).len();
    // Same radio for too long, or it ran dry: branch out from another song
    // you listened to (still your taste, different neighbourhood).
    let reseed = fresh(&pool) < 10 || rand::random::<f32>() < 0.35;
    if reseed {
        let alt = seed_track.as_ref().and_then(smart::alt_seed).filter(|a| !spotify::is_spotify(a));
        let radio_seed = alt.as_deref().unwrap_or(seed_id);
        match ytm.radio(radio_seed).await {
            Ok(m) => {
                diag::log(format!("autoplay: re-seeded radio from {radio_seed}"));
                pool.extend(m);
            }
            Err(e) => eprintln!("autoplay radio: {e}"),
        }
    }
    if fresh(&pool) < 15 {
        match ytm.related(seed_id).await {
            Ok(r) => pool.extend(r.tracks),
            Err(e) => eprintln!("autoplay related: {e}"),
        }
    }
    let picked = smart::pick_autoplay(pool, &queue, BATCH);
    if !picked.is_empty() {
        return picked;
    }
    // Last resort: the plain radio of the seed.
    match ytm.radio(seed_id).await {
        Ok(m) => smart::pick_autoplay(m, &queue, BATCH),
        Err(e) => {
            eprintln!("autoplay radio: {e}");
            Vec::new()
        }
    }
}

fn prefetch_ahead(app: &App, queue: &[Track], index: usize) {
    if app.is_offline() {
        return;
    }
    let ids: Vec<String> = queue
        .iter()
        .skip(index + 1)
        .take(3)
        // An hour of talk is not worth downloading before it's asked for.
        .filter(|t| !t.is_episode)
        .map(|t| t.id.clone())
        .filter(|id| !id.is_empty())
        .collect();
    let remaining = queue.len().saturating_sub(index + 1);
    let seed = queue
        .get(index)
        .map(|t| t.id.clone())
        .unwrap_or_default();
    let ytm = app.ytm.clone();
    let player = app.player.clone();
    tauri::async_runtime::spawn(async move {
        // Don't steal bandwidth from a starving current track.
        for _ in 0..40 {
            if !player.is_buffering() {
                let st = player.snapshot();
                if st.buffered >= st.position + 10.0
                    || (st.duration > 0.0 && st.buffered + 0.4 >= st.duration)
                    || st.track.is_none()
                {
                    break;
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
        for id in &ids {
            if player.is_buffering() {
                break;
            }
            ytm.prefetch(id).await;
            analyze_prefetched(&ytm, &player, id);
        }
        // Grow the queue before the last song ends so Up next / blend see it.
        if remaining < 3 && player.snapshot().autoplay {
            let more = fetch_autoplay_more(&ytm, &player, &seed).await;
            if !more.is_empty() && player.snapshot().autoplay {
                player.append_unique(more.clone());
                for t in more.iter().take(3) {
                    ytm.prefetch(&t.id).await;
                }
            }
        }
    });
}

/// Measure a fully cached track in the background (loudness / beat grid)
/// so it is ready before it plays. No-op unless a feature needs it.
pub(crate) fn analyze_prefetched(ytm: &std::sync::Arc<Ytm>, player: &Player, id: &str) {
    if !player.wants_analysis() || !ytm.cache.has_complete(id) {
        return;
    }
    let (ytm, player, id) = (ytm.clone(), player.clone(), id.to_string());
    tauri::async_runtime::spawn_blocking(move || {
        if let Some(bytes) = ytm.cache.read_complete(&id) {
            player.analyze(&id, crate::decode::GrowingBody::from_complete(bytes));
        }
    });
}

/// Phone remote: start the LAN control page and return its URL + QR code.
#[cfg(desktop)]
#[tauri::command]
async fn remote_start(app: AppS, handle: Host) -> Result<remote::RemoteInfo, String> {
    if !handle.is_desktop() {
        return Err("The phone remote isn't needed in Tarn Server - open it in the browser".into());
    }
    let info = remote::start(app.inner().clone(), handle).await;
    if info.running {
        let mut s = app.settings.lock().clone();
        if !s.phone_remote {
            s.phone_remote = true;
            save_settings(app.store.data_dir(), &s);
            *app.settings.lock() = s;
        }
    }
    Ok(info)
}

#[cfg(desktop)]
#[tauri::command]
fn remote_stop(app: AppS) {
    remote::stop();
    let mut s = app.settings.lock().clone();
    if s.phone_remote {
        s.phone_remote = false;
        save_settings(app.store.data_dir(), &s);
        *app.settings.lock() = s;
    }
}

#[cfg(desktop)]
#[tauri::command]
fn remote_status() -> remote::RemoteInfo {
    remote::info()
}

/// Phone remote: replace the link. The old one stops working right away.
#[cfg(desktop)]
#[tauri::command]
async fn remote_new_link(app: AppS, handle: Host) -> Result<remote::RemoteInfo, String> {
    remote::forget_token(app.store.data_dir());
    if !remote::info().running {
        return Ok(remote::info());
    }
    remote_start(app, handle).await
}

/// Party: friends ask for songs and vote from their phones.
#[cfg(desktop)]
#[tauri::command]
async fn party_start(app: AppS, handle: Host) -> Result<votes::PartyInfo, String> {
    if !handle.is_desktop() {
        return Err("Parties run in the desktop app".into());
    }
    Ok(votes::start(app.inner().clone()).await)
}

#[cfg(desktop)]
#[tauri::command]
fn party_stop() {
    votes::stop();
}

#[cfg(desktop)]
#[tauri::command]
fn party_status() -> votes::PartyInfo {
    votes::info()
}

#[cfg(desktop)]
#[tauri::command]
fn party_remove(app: AppS, key: u64) {
    votes::remove(app.inner(), key);
}

/// Guess the song: load a song ahead of its round.
#[tauri::command]
async fn quiz_prepare(app: AppS, id: String) -> Result<(), String> {
    quiz::prepare(app.inner(), &id).await
}

/// Guess the song: play a few seconds of it.
#[tauri::command]
async fn quiz_play(app: AppS, id: String, at: f64, secs: f64) -> Result<(), String> {
    quiz::play(app.inner(), &id, at, secs).await
}

#[tauri::command]
fn quiz_stop() {
    quiz::stop();
}

/// Listen together: host a session on this network, or on a self-hosted relay
/// when `server` is given.
#[cfg(desktop)]
#[tauri::command]
async fn jam_host(
    app: AppS,
    server: Option<String>,
    password: Option<String>,
    name: Option<String>,
) -> Result<jam::JamInfo, String> {
    let relay = server.map(|s| (s, password.unwrap_or_default()));
    Ok(jam::host(app.inner().clone(), relay, &name.unwrap_or_default()).await)
}

/// Listen together: follow a host by its join code.
#[cfg(desktop)]
#[tauri::command]
fn jam_join(app: AppS, code: String, name: Option<String>) -> jam::JamInfo {
    jam::join(app.inner().clone(), &code, &name.unwrap_or_default())
}

#[cfg(desktop)]
#[tauri::command]
fn jam_leave() {
    jam::stop();
}

#[cfg(desktop)]
#[tauri::command]
fn jam_status() -> jam::JamInfo {
    jam::info()
}

/// A pending invite from a tarn://join link, if any.
#[tauri::command]
fn jam_take_invite() -> Option<String> {
    #[cfg(desktop)]
    {
        jam::take_invite()
    }
    #[cfg(not(desktop))]
    {
        None
    }
}

/// Guest: add a song to the host's queue.
#[cfg(desktop)]
#[tauri::command]
async fn jam_add(track: Track) -> Result<(), String> {
    jam::add_to_host(track).await
}

#[cfg(mobile)]
#[tauri::command]
fn party_start() -> Result<(), String> {
    Err("Parties run in the desktop app".into())
}

#[cfg(mobile)]
#[tauri::command]
fn party_stop() -> Result<(), String> {
    Err("Parties run in the desktop app".into())
}

#[cfg(mobile)]
#[tauri::command]
fn party_status() -> Result<(), String> {
    Err("Parties run in the desktop app".into())
}

#[cfg(mobile)]
#[tauri::command]
fn party_remove(_key: u64) -> Result<(), String> {
    Err("Parties run in the desktop app".into())
}

#[cfg(mobile)]
#[tauri::command]
fn remote_start(_app: AppS, _handle: Host) -> Result<remote::RemoteInfo, String> {
    Err("The phone remote runs on the desktop app".into())
}

#[cfg(mobile)]
#[tauri::command]
fn remote_stop(_app: AppS) {
    // No-op on mobile
}

#[cfg(mobile)]
#[tauri::command]
fn remote_status() -> remote::RemoteInfo {
    remote::info()
}

/// Phone remote: replace the link. The old one stops working right away.
#[cfg(mobile)]
#[tauri::command]
async fn remote_new_link(_app: AppS, _handle: Host) -> Result<remote::RemoteInfo, String> {
    Err("The phone remote runs on the desktop app".into())
}

/// Listen together: host a session on this network, or on a self-hosted relay
/// when `server` is given.
#[cfg(mobile)]
#[tauri::command]
async fn jam_host(_app: AppS, _server: Option<String>, _password: Option<String>, _name: Option<String>) -> Result<jam::JamInfo, String> {
    Err("Listen together runs on the desktop app".into())
}

/// Listen together: follow a host by its join code.
#[cfg(mobile)]
#[tauri::command]
fn jam_join(_app: AppS, _code: String, _name: Option<String>) -> jam::JamInfo {
    jam::info()
}

#[cfg(mobile)]
#[tauri::command]
fn jam_leave() {
    // No-op on mobile
}

#[cfg(mobile)]
#[tauri::command]
fn jam_status() -> jam::JamInfo {
    jam::info()
}

/// Guest: add a song to the host's queue.
#[cfg(mobile)]
#[tauri::command]
async fn jam_add(_app: AppS, _track: Track) -> Result<(), String> {
    Err("Listen together runs on the desktop app".into())
}

/// Cached beat grids of a track (None until it has been analysed).
#[tauri::command]
fn track_beat(app: AppS, id: String) -> Option<(Option<analysis::Grid>, Option<analysis::Grid>, f32)> {
    app.analysis.get(&id).map(|a| (a.head, a.tail, a.duration_s))
}

/// Waveform overview of a track for the seek bar (None until analysed).
#[tauri::command]
fn track_wave(app: AppS, id: String) -> Option<Vec<u8>> {
    if !app.player.wants_analysis() {
        return None;
    }
    if let Some(a) = app.analysis.get(&id) {
        return (!a.wave.is_empty()).then_some(a.wave);
    }
    // Played before the feature was on: measure it from the cache now.
    if !app.analysis.busy(&id) {
        analyze_prefetched(&app.ytm, &app.player, &id);
    }
    None
}

/// Turn the visualizer audio tap on while the fullscreen player shows it.
#[tauri::command]
fn set_visualizer(on: bool) {
    viz::set_on(on);
}

/// Current output spectrum: `bands` levels 0..=1 (low to high).
#[tauri::command]
fn viz_frame(bands: usize) -> Vec<f32> {
    if !viz::on() {
        return Vec::new();
    }
    viz::spectrum(bands)
}

/// Output devices for the settings picker.
#[tauri::command]
fn output_devices() -> output::Devices {
    output::list()
}

/// Cached tempo for each of `ids` that has been analysed (smart playlists).
#[tauri::command]
fn track_bpms(app: AppS, ids: Vec<String>) -> std::collections::HashMap<String, f64> {
    app.analysis.bpms(&ids)
}

#[tauri::command]
fn analysis_count(app: AppS) -> usize {
    app.analysis.len()
}

#[tauri::command]
fn clear_analysis(app: AppS) {
    app.analysis.clear();
}

#[tauri::command]
async fn prefetch(app: AppS, id: String) -> Result<(), String> {
    if id.is_empty() {
        return Ok(());
    }
    let ytm = app.ytm.clone();
    tauri::async_runtime::spawn(async move {
        ytm.prefetch(&id).await;
    });
    Ok(())
}

fn short_err(s: &str) -> String {
    friendly_err(s, "Can't play this track")
}

fn friendly_err(s: &str, fallback: &str) -> String {
    let s = s.trim();
    let low = s.to_lowercase();
    if s.is_empty() {
        return fallback.into();
    }
    if low.contains("401") || low.contains("unauthorized") || low.contains("not logged") {
        return "Sign in to continue".into();
    }
    if low.contains("403") || low.contains("forbidden") {
        // googlevideo 403s are expired/throttled URLs, not a permission error.
        if low.contains("audio") || low.contains("download") || low.contains("stream") {
            return "Can't play this track".into();
        }
        return "You don't have access to this.".into();
    }
    if low.contains("404") || low.contains("not found") {
        return "We couldn't find that.".into();
    }
    if low.contains("timed out")
        || low.contains("timeout")
        || low.contains("connection")
        || low.contains("network")
        || low.contains("dns")
    {
        return "Can't reach YouTube right now.".into();
    }
    if low.contains("innertube")
        || low.contains("http ")
        || low.contains("status code")
        || low.contains("reqwest")
        || low.contains("os error")
        || s.len() > 120
    {
        return fallback.into();
    }
    s.to_string()
}

#[tauri::command]
fn pause(app: AppS) {
    if crate::cast::is_connected() {
        crate::cast::send_pause();
    }
    app.player.pause();
}

#[tauri::command]
fn resume(app: AppS) {
    if crate::cast::is_connected() {
        crate::cast::send_play();
        return;
    }
    #[cfg(target_os = "ios")]
    crate::ios_media::ensure_playback_session();
    app.player.resume();
}

#[tauri::command]
fn toggle(app: AppS) {
    if crate::cast::is_connected() {
        if crate::cast::status().playing {
            crate::cast::send_pause();
        } else {
            crate::cast::send_play();
        }
        return;
    }
    #[cfg(target_os = "ios")]
    if !app.player.snapshot().playing {
        crate::ios_media::ensure_playback_session();
    }
    app.player.toggle();
}

#[tauri::command]
fn seek(app: AppS, seconds: f64) {
    if crate::cast::is_connected() {
        crate::cast::send_seek(seconds);
        return;
    }
    app.player.seek(seconds);
}

#[tauri::command]
fn cast_status() -> cast::CastStatus {
    cast::status()
}

#[tauri::command]
fn cast_open() {
    cast::open_picker();
}

#[tauri::command]
fn set_volume(app: AppS, volume: f32) {
    app.player.set_volume(volume);
}

#[tauri::command]
fn ab_loop(app: AppS, handle: Host) {
    app.player.cycle_ab_loop();
    let _ = handle.emit("player", app.player.snapshot());
}

#[tauri::command]
fn get_state(app: AppS) -> PlayerState {
    app.player.snapshot()
}

#[tauri::command]
fn set_shuffle(app: AppS, on: bool) {
    app.player.set_shuffle(on);
}

#[tauri::command]
fn set_repeat(app: AppS, mode: String) {
    app.player.set_repeat(&mode);
}

#[tauri::command]
fn cycle_repeat(app: AppS) -> String {
    app.player.cycle_repeat()
}

/// Play a Spotify playlist whose songs only Spotify's player knows.
#[tauri::command]
async fn play_context(app: AppS, id: String, shuffle: bool) -> Result<(), String> {
    #[cfg(feature = "spotify")]
    {
        let tracks = spotify::soloist::play_context(&id, shuffle).await.map_err(|e| e.to_string())?;
        let first = tracks[0].clone();
        return start_playback(&app, first, tracks, 0).await;
    }
    #[cfg(not(feature = "spotify"))]
    {
        let _ = (app, id, shuffle);
        Err("Spotify isn't available in this version of Tarn".into())
    }
}

#[tauri::command]
fn queue_add(app: AppS, tracks: Vec<Track>, next: bool) {
    let mut tracks = tracks;
    if let Some(cur) = app.player.snapshot().track {
        tracks.retain(|t| !spotify::mixes(&cur.id, &t.id));
        if tracks.is_empty() {
            *app.pending_toast.lock() = Some(spotify::NO_MIX.into());
            return;
        }
    }
    if next {
        app.player.insert_next(tracks);
    } else {
        app.player.append(tracks);
    }
    let (q, i) = app.player.queue_and_index();
    prefetch_ahead(&app, &q, i);
}

#[tauri::command]
fn queue_remove(app: AppS, index: usize) {
    if jam::is_guest() {
        return;
    }
    app.player.remove_at(index);
    let (q, i) = app.player.queue_and_index();
    prefetch_ahead(&app, &q, i);
}

#[tauri::command]
fn queue_clear_upcoming(app: AppS) {
    if jam::is_guest() {
        return;
    }
    app.player.clear_upcoming();
}

#[tauri::command]
fn queue_move(app: AppS, from: usize, to: usize) {
    if jam::is_guest() {
        return;
    }
    app.player.move_item(from, to);
    let (q, i) = app.player.queue_and_index();
    prefetch_ahead(&app, &q, i);
}

#[tauri::command]
async fn next(app: AppS) -> Result<(), String> {
    advance(&app, true).await
}

#[tauri::command]
async fn prev(app: AppS) -> Result<(), String> {
    if jam::is_guest() {
        return Ok(());
    }
    match app.player.prev_choice() {
        NextChoice::SeekZero => {
            app.player.seek(0.0);
            Ok(())
        }
        NextChoice::Play(i) => {
            let (queue, _) = app.player.queue_and_index();
            if let Some(t) = queue.get(i).cloned() {
                start_playback(&app, t, queue, i).await
            } else {
                Ok(())
            }
        }
        _ => Ok(()),
    }
}

pub(crate) async fn advance(app: &App, user: bool) -> Result<(), String> {
    // In someone else's Listen along the host picks the songs: a guest's own
    // skip or end-of-track must not fight the follow loop.
    if jam::is_guest() {
        return Ok(());
    }
    {
        let snap = app.player.snapshot();
        diag::log(format!(
            "advance: user={user} from {:?} at {:.1}/{:.1}s",
            snap.track.as_ref().map(|t| t.id.as_str()),
            snap.position,
            snap.duration
        ));
    }
    match app.player.next_choice(user) {
        NextChoice::Play(i) => {
            let (queue, _) = app.player.queue_and_index();
            // Hop over songs YouTube already told us are gone (removed,
            // copyright, private) instead of failing on them every time.
            // A missing local file is tried, so the user is told about it.
            let i = (i..queue.len())
                .find(|&k| local_files::is_local(&queue[k].id) || !app.ytm.is_unavailable(&queue[k].id))
                .unwrap_or(i);
            if let Some(t) = queue.get(i).cloned() {
                start_playback_at(app, t, queue, i, 0.0, false, user, true).await
            } else {
                Ok(())
            }
        }
        NextChoice::Autoplay => {
            if app.is_offline() {
                *app.pending_toast.lock() = Some("You're offline - no more downloaded songs".into());
                return Ok(());
            }
            let (queue, index) = app.player.queue_and_index();
            let id = queue.get(index).map(|t| t.id.clone());
            let Some(id) = id else {
                return Ok(());
            };
            // An episode or a local file ended the queue: stop there, quietly.
            if queue.get(index).is_some_and(|t| t.is_episode) || local_files::is_local(&id) {
                return Ok(());
            }
            let more = fetch_autoplay_more(&app.ytm, &app.player, &id).await;
            if more.is_empty() {
                eprintln!("autoplay: no similar tracks for {id}");
                *app.pending_toast.lock() = Some("Couldn't find more to play".into());
                return Ok(());
            }
            app.player.append_unique(more);
            let (queue, index) = app.player.queue_and_index();
            let i = index + 1;
            if let Some(t) = queue.get(i).cloned() {
                // Autoplay continuation is a natural advance, not a user skip.
                start_playback_at(app, t, queue, i, 0.0, false, user, true).await
            } else {
                eprintln!("autoplay: appended tracks but none after index {index}");
                Ok(())
            }
        }
        NextChoice::SeekZero => {
            app.player.seek(0.0);
            Ok(())
        }
        NextChoice::Stop => Ok(()),
    }
}

#[tauri::command]
async fn like_track(
    app: AppS,
    id: String,
    action: String,
    track: Option<Track>,
) -> Result<LikeState, String> {
    local_files::youtube_only(&id).map_err(|e| e.to_string())?;
    if is_mock() {
        let st = match action.as_str() {
            "like" => LikeState {
                liked: true,
                disliked: false,
            },
            "dislike" => LikeState {
                liked: false,
                disliked: true,
            },
            _ => LikeState::default(),
        };
        app.player.set_rating_for(&id, st.liked, st.disliked);
        app.set_liked_id(&id, st.liked);
        if st.liked {
            if let Some(t) = track.clone() {
                let mut g = app.liked_tracks.lock();
                if !g.iter().any(|x| x.id == t.id) {
                    g.insert(0, t);
                }
            }
        } else {
            app.liked_tracks.lock().retain(|t| t.id != id);
        }
        patch_library_liked(&app, &id, st.liked, track.as_ref()).await;
        return Ok(st);
    }
    let st = app
        .ytm
        .like(&id, &action)
        .await
        .map_err(|e| e.to_string())?;
    app.player.set_rating_for(&id, st.liked, st.disliked);
    app.set_liked_id(&id, st.liked);
    if st.liked {
        // Show the new like in the Liked Music list right away instead of
        // waiting for the next library reload (the list is a cached snapshot).
        if let Some(t) = track.clone() {
            let mut g = app.liked_tracks.lock();
            if !g.iter().any(|x| x.id == t.id) {
                g.insert(0, t);
            }
        }
    } else {
        app.liked_tracks.lock().retain(|t| t.id != id);
    }
    // Keep the in-memory library slot + disk cache in sync so a later paint
    // (or the player "known liked" fallback) does not revive a removed like.
    patch_library_liked(&app, &id, st.liked, track.as_ref()).await;
    Ok(st)
}

#[tauri::command]
async fn subscribe_artist(
    app: AppS,
    id: String,
    on: bool,
) -> Result<(), String> {
    app.ytm.subscribe(&id, on).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn playlist_create(app: AppS, title: String) -> Result<String, String> {
    app.ytm.playlist_create(&title).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn playlists_containing(
    app: AppS,
    video_id: String,
) -> Result<Vec<String>, String> {
    app.ytm
        .playlists_containing(&video_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn playlist_add(
    app: AppS,
    playlist_id: String,
    video_id: String,
) -> Result<(), String> {
    app.ytm
        .playlist_add(&playlist_id, &video_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn playlist_remove(
    app: AppS,
    playlist_id: String,
    video_id: String,
) -> Result<(), String> {
    app.ytm
        .playlist_remove(&playlist_id, &video_id, None)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn playlist_privacy(
    app: AppS,
    playlist_id: String,
) -> Result<Option<String>, String> {
    if is_mock() {
        return Ok(None);
    }
    app.ytm
        .playlist_privacy(&playlist_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn playlist_set_privacy(
    app: AppS,
    playlist_id: String,
    privacy: String,
) -> Result<(), String> {
    app.ytm
        .playlist_set_privacy(&playlist_id, &privacy)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn playlist_rename(
    app: AppS,
    playlist_id: String,
    title: String,
) -> Result<(), String> {
    app.ytm
        .playlist_rename(&playlist_id, &title)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn playlist_set_description(
    app: AppS,
    playlist_id: String,
    description: String,
) -> Result<(), String> {
    app.ytm
        .playlist_set_description(&playlist_id, &description)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn playlist_add_all(
    app: AppS,
    target: String,
    source: String,
) -> Result<(), String> {
    app.ytm
        .playlist_add_all(&target, &source)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn playlist_create_with(
    app: AppS,
    title: String,
    description: Option<String>,
    privacy: Option<String>,
) -> Result<String, String> {
    app.ytm
        .playlist_create_with(&title, description.as_deref(), privacy.as_deref())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn playlist_remove_videos(
    app: AppS,
    playlist_id: String,
    video_ids: Vec<String>,
) -> Result<usize, String> {
    app.ytm
        .playlist_remove_videos(&playlist_id, &video_ids)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn playlist_remove_duplicates(
    app: AppS,
    playlist_id: String,
) -> Result<usize, String> {
    app.ytm
        .playlist_remove_duplicates(&playlist_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn playlist_move(
    app: AppS,
    playlist_id: String,
    video_id: String,
    to_top: bool,
) -> Result<(), String> {
    app.ytm
        .playlist_move(&playlist_id, &video_id, to_top)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn playlist_delete(app: AppS, playlist_id: String) -> Result<(), String> {
    app.ytm
        .playlist_delete(&playlist_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn playlist_copy(
    app: AppS,
    source: String,
    title: String,
) -> Result<String, String> {
    app.ytm
        .playlist_copy(&source, &title)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn library_save(
    app: AppS,
    id: String,
    save: bool,
) -> Result<(), String> {
    app.ytm.library_save(&id, save).await.map_err(|e| e.to_string())
}

fn library_cache_path(app: &App) -> std::path::PathBuf {
    app.store.data_dir().join(if spotify::active() { "library-cache-spotify.json" } else { "library-cache.json" })
}

fn save_library_cache(app: &App, lib: &Library) {
    if !lib.signed_in || (lib.liked.is_empty() && lib.playlists.is_empty()) {
        return;
    }
    let path = library_cache_path(app);
    if let Ok(json) = serde_json::to_vec(lib) {
        std::thread::spawn(move || {
            let tmp = path.with_extension("json.tmp");
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        });
    }
}

async fn patch_library_liked(app: &App, id: &str, liked: bool, track: Option<&Track>) {
    let mut slot = app.library_slot.lock().await;
    let Some(lib) = slot.1.as_mut() else {
        return;
    };
    if liked {
        if let Some(t) = track {
            if !lib.liked.iter().any(|x| x.id == t.id) {
                lib.liked.insert(0, t.clone());
            }
        }
    } else {
        lib.liked.retain(|t| t.id != id);
    }
    save_library_cache(app, lib);
}

/// Last full library from disk, for an instant sidebar / Liked list while
/// the fresh one loads. Prefer the matching account; if auth has no name
/// yet (session still settling), still return a signed-in cache so the
/// playlist sidebar is not skeletons for seconds.
#[tauri::command]
fn get_library_cached(app: AppS) -> Option<Library> {
    let auth = source_auth(&app);
    if !auth.signed_in {
        return None;
    }
    let bytes = std::fs::read(library_cache_path(&app)).ok()?;
    let lib: Library = serde_json::from_slice(&bytes).ok()?;
    if !lib.signed_in {
        return None;
    }
    if let Some(name) = auth.account.as_ref().map(|a| a.name.as_str()) {
        if let Some(saved) = lib.account.as_ref().map(|a| a.name.as_str()) {
            if saved != name {
                return None;
            }
        }
    }
    if lib.playlists.is_empty() && lib.liked.is_empty() {
        return None;
    }
    // Seed hearts before the full library round-trip finishes.
    if !lib.liked.is_empty() {
        app.remember_liked_tracks(lib.liked.clone());
        if let Some(id) = app.player.snapshot().track.as_ref().map(|t| t.id.clone()) {
            app.apply_known_rating(&id);
        }
    }
    Some(lib)
}

#[tauri::command]
async fn get_library_lite(app: AppS) -> Result<Library, String> {
    if is_mock() {
        return Ok(mock_library());
    }
    app.ytm.library_lite().await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_library(app: AppS) -> Result<Library, String> {
    if is_mock() {
        return Ok(mock_library());
    }
    // Session restore runs in the background; a very early library call can
    // see signed_in with cookies not applied yet (or the reverse). Wait briefly.
    for _ in 0..30 {
        let signed = app.auth.lock().signed_in;
        let cookies = app.ytm.cookie_header().is_some();
        if cookies || !signed {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(40)).await;
    }
    // The UI asked twice at startup, which downloaded the 1000+ liked tracks
    // twice in parallel and starved playback. Join the in-flight load.
    let ticket = app
        .library_calls
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let mut slot = app.library_slot.lock().await;
    let lib = match &slot.1 {
        Some(l) if slot.0 > ticket && library_from_source(l) => l.clone(),
        _ => {
            let l = app.ytm.library().await.map_err(|e| e.to_string())?;
            slot.0 = app
                .library_calls
                .load(std::sync::atomic::Ordering::SeqCst);
            slot.1 = Some(l.clone());
            l
        }
    };
    drop(slot);
    if lib.playlists.is_empty() {
        // An empty list here is far more often a failed request than an
        // account without playlists: keep the last known ones on disk.
        let mut keep = lib.clone();
        if let Some(prev) = std::fs::read(library_cache_path(&app))
            .ok()
            .and_then(|b| serde_json::from_slice::<Library>(&b).ok())
            .filter(|p| p.account.as_ref().map(|a| &a.name) == lib.account.as_ref().map(|a| &a.name))
        {
            keep.playlists = prev.playlists;
        }
        save_library_cache(&app, &keep);
    } else {
        save_library_cache(&app, &lib);
    }
    let known: std::collections::HashMap<&str, &Track> =
        lib.liked.iter().map(|t| (t.id.as_str(), t)).collect();
    app.player.fill_missing_artists(&known);
    app.remember_liked_tracks(lib.liked.clone());
    if let Some(id) = app.player.snapshot().track.as_ref().map(|t| t.id.clone()) {
        app.apply_known_rating(&id);
    }
    Ok(lib)
}

#[tauri::command]
async fn get_history(app: AppS) -> Result<Vec<Track>, String> {
    app.ytm.history().await.map_err(|e| e.to_string())
}

#[tauri::command]
fn auth_status(app: AppS) -> AuthStatus {
    source_auth(&app)
}

#[tauri::command]
async fn open_login(app: AppS, handle: Host) -> Result<(), String> {
    if is_mock() {
        return Ok(());
    }
    #[cfg(desktop)]
    if !matches!(handle, Host::Tauri(_)) && handle.is_desktop() {
        // Native (GPUI) app: the same sign-in window, run by a small Tauri
        // helper process (`--login-helper`) that hands the cookies back here.
        return login_via_helper(app.inner().clone(), handle);
    }
    let Some(handle) = handle.tauri().cloned() else {
        return Err("web-login".into());
    };
    let app_ref = app.inner().clone();
    login::open_login(handle, move |header| {
        let app_ref = app_ref.clone();
        Box::pin(async move {
            apply_session(&app_ref, header)
                .await
                .map_err(|e| e.to_string())
        })
    })
    .map_err(|e| e.to_string())
}

/// One sign-in helper at a time (the Tauri app focuses its open login window).
#[cfg(desktop)]
static LOGIN_HELPER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
#[cfg(desktop)]
static LOGIN_CHILD: Mutex<Option<std::process::Child>> = Mutex::new(None);

/// Closes an open sign-in window when the native app quits.
#[cfg(desktop)]
pub fn close_login_helper() {
    if let Some(mut c) = LOGIN_CHILD.lock().take() {
        let _ = c.kill();
        let _ = c.wait();
    }
}

/// Runs `<this exe> --login-helper` and talks to it over its stdin/stdout:
/// `HDR <cookie header>` → we apply it and answer `ok` / `err`;
/// `EVT <json>` → an `auth` event to pass on. Cookie values are never logged.
#[cfg(desktop)]
fn login_via_helper(app: Arc<App>, handle: Host) -> Result<(), String> {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Command, Stdio};
    use std::sync::atomic::Ordering;

    if LOGIN_HELPER.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => {
            LOGIN_HELPER.store(false, Ordering::SeqCst);
            return Err(e.to_string());
        }
    };
    let mut child = match Command::new(exe)
        .arg("--login-helper")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            LOGIN_HELPER.store(false, Ordering::SeqCst);
            return Err(format!("login window: {e}"));
        }
    };
    let (Some(mut to_helper), Some(from_helper)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        LOGIN_HELPER.store(false, Ordering::SeqCst);
        return Err("login window: no pipe".into());
    };
    crate::diag::log("login: helper started");
    *LOGIN_CHILD.lock() = Some(child);
    std::thread::spawn(move || {
        let mut told = false;
        for line in BufReader::new(from_helper).lines() {
            let Ok(line) = line else { break };
            if let Some(header) = line.strip_prefix("HDR ") {
                let res = tauri::async_runtime::block_on(apply_session(&app, header.to_string()));
                let answer = match &res {
                    Ok(()) => "ok\n".to_string(),
                    Err(e) => format!("err {}\n", e.to_string().replace('\n', " ")),
                };
                if res.is_ok() {
                    told = true;
                    let _ = handle.emit("auth", serde_json::json!({ "signed_in": true }));
                }
                let _ = to_helper.write_all(answer.as_bytes());
                let _ = to_helper.flush();
            } else if let Some(evt) = line.strip_prefix("EVT ") {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(evt) {
                    // The success event comes from us, after the apply.
                    if v.get("signed_in").and_then(|b| b.as_bool()) != Some(true) {
                        told = true;
                        let _ = handle.emit("auth", v);
                    }
                }
            }
        }
        if let Some(mut c) = LOGIN_CHILD.lock().take() {
            let _ = c.wait();
        }
        if !told {
            let _ = handle.emit(
                "auth",
                serde_json::json!({ "signed_in": false, "cancelled": true }),
            );
        }
        crate::diag::log("login: helper closed");
        LOGIN_HELPER.store(false, Ordering::SeqCst);
    });
    Ok(())
}

/// `tarn-gpui --login-helper`: only the sign-in window, as a small Tauri app.
/// Sends the captured cookie header to the parent on stdout and waits for its
/// verdict on stdin, so a session the parent rejects keeps the window open.
#[cfg(desktop)]
pub fn login_helper() {
    use std::io::{BufRead, Write};
    use tauri::Listener;

    let stdin = Arc::new(Mutex::new(std::io::BufReader::new(std::io::stdin())));
    let mut ctx = context();
    ctx.config_mut().app.windows.clear();
    ctx.config_mut().app.tray_icon = None;
    let app = tauri::Builder::default()
        .setup(move |app| {
            app.listen("auth", |ev| {
                let mut out = std::io::stdout().lock();
                let _ = writeln!(out, "EVT {}", ev.payload());
                let _ = out.flush();
            });
            let stdin = stdin.clone();
            login::open_login(app.handle().clone(), move |header| {
                let stdin = stdin.clone();
                Box::pin(async move {
                    {
                        let mut out = std::io::stdout().lock();
                        writeln!(out, "HDR {header}").map_err(|e| e.to_string())?;
                        out.flush().map_err(|e| e.to_string())?;
                    }
                    let answer = tauri::async_runtime::spawn_blocking(move || {
                        let mut line = String::new();
                        let _ = stdin.lock().read_line(&mut line);
                        line
                    })
                    .await
                    .map_err(|e| e.to_string())?;
                    match answer.trim() {
                        "ok" => Ok(()),
                        "" => Err("parent closed".to_string()),
                        e => Err(e.trim_start_matches("err ").to_string()),
                    }
                })
            })?;
            Ok(())
        })
        .build(ctx);
    match app {
        Ok(app) => app.run(|_, _| {}),
        Err(e) => eprintln!("login helper: {e}"),
    }
}

/// Runs `<this exe> --refresh-helper` and reads its answer: `HDR <cookie
/// header>` with the renewed session, or `NONE` when the sign-in profile
/// has no usable session. Cookie values are never logged.
#[cfg(desktop)]
async fn refresh_via_helper() -> anyhow::Result<Option<String>> {
    use std::process::Stdio;
    use std::sync::atomic::Ordering;
    use tokio::io::{AsyncBufReadExt, BufReader};

    // The sign-in window owns the profile while it is open.
    if LOGIN_HELPER.load(Ordering::SeqCst) {
        crate::diag::log("session refresh: skipped, sign-in window is open");
        return Ok(None);
    }
    let exe = std::env::current_exe()?;
    let mut child = tokio::process::Command::new(exe)
        .arg("--refresh-helper")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| anyhow::anyhow!("refresh helper: {e}"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow::anyhow!("refresh helper: no pipe"))?;
    let read = async {
        let mut lines = BufReader::new(stdout).lines();
        while let Some(line) = lines.next_line().await? {
            if let Some(header) = line.strip_prefix("HDR ") {
                return Ok::<_, std::io::Error>(Some(header.to_string()));
            }
            if line.trim() == "NONE" {
                return Ok(None);
            }
        }
        Ok(None)
    };
    // The helper gives up after ~30s on its own; this only guards a hang.
    let answer = tokio::time::timeout(std::time::Duration::from_secs(75), read).await;
    let _ = child.start_kill();
    let _ = child.wait().await;
    match answer {
        Ok(Ok(header)) => Ok(header.filter(|h| auth::session_complete_from_header(h))),
        Ok(Err(e)) => Err(anyhow::anyhow!("refresh helper: {e}")),
        Err(_) => Err(anyhow::anyhow!("refresh helper timed out")),
    }
}

/// `tarn-gpui --refresh-helper`: loads music.youtube.com once, hidden, in
/// the sign-in webview profile so the browser renews a device-bound
/// session, prints the renewed cookie header on stdout and exits.
#[cfg(desktop)]
pub fn refresh_helper() {
    use std::io::Write;

    let mut ctx = context();
    ctx.config_mut().app.windows.clear();
    ctx.config_mut().app.tray_icon = None;
    let app = tauri::Builder::default()
        .setup(|app| {
            // No Dock icon for a window nobody sees.
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let line = match login::refresh_from_profile(&handle).await {
                    Ok(Some(header)) => format!("HDR {header}"),
                    Ok(None) => "NONE".to_string(),
                    Err(e) => {
                        crate::diag::log(format!("session refresh: {e}"));
                        "NONE".to_string()
                    }
                };
                {
                    let mut out = std::io::stdout().lock();
                    let _ = writeln!(out, "{line}");
                    let _ = out.flush();
                }
                handle.exit(0);
            });
            Ok(())
        })
        .build(ctx);
    match app {
        // Closing the hidden window must not end the process before the
        // answer is written; only the explicit exit above does.
        Ok(app) => app.run(|_, ev| {
            if let tauri::RunEvent::ExitRequested { api, code: None, .. } = ev {
                api.prevent_exit();
            }
        }),
        Err(e) => {
            eprintln!("refresh helper: {e}");
            println!("NONE");
        }
    }
}

async fn apply_session(app: &App, header: String) -> anyhow::Result<()> {
    let complete = crate::auth::session_complete_from_header(&header);
    crate::diag::log(format!(
        "apply_session: cookies={:?} complete={}",
        crate::auth::header_cookie_names(&header),
        complete
    ));
    let kind = app.store.save(&header)?;
    crate::diag::log(format!("apply_session: stored as {kind:?}"));
    app.ytm.set_cookie_header(Some(header)).await?;
    let account = app.ytm.account().await.ok().flatten();
    crate::diag::log(format!(
        "apply_session: account={}",
        account.as_ref().map(|a| a.name.as_str()).unwrap_or("(none)")
    ));
    // account_menu can 200 with only the Premium CTA / "Settings" chrome when
    // SAPISIDHASH used the wrong-domain cookie. Keep the login window open.
    let Some(account) = account.filter(|a| !crate::innertube::account_name_is_guest(&a.name))
    else {
        if complete {
            // Cookies look real — keep them. Wiping here deleted a good session
            // when the user re-opened Sign in while account_menu was flaky.
            let mut a = app.auth.lock();
            a.signed_in = true;
            a.mock = false;
            a.account = None;
            a.store = Some(match kind {
                auth::StoreKind::Keyring => "keyring".into(),
                auth::StoreKind::EncryptedFile => "encrypted_file".into(),
            });
            crate::diag::log("apply_session: account pending; keeping complete cookies");
            return Ok(());
        }
        let _ = app.ytm.set_cookie_header(None).await;
        let _ = app.store.clear();
        anyhow::bail!("account menu looks logged out; retrying with fresher cookies");
    };
    let mut a = app.auth.lock();
    a.signed_in = true;
    a.mock = false;
    a.account = Some(account);
    a.store = Some(match kind {
        auth::StoreKind::Keyring => "keyring".into(),
        auth::StoreKind::EncryptedFile => "encrypted_file".into(),
    });
    Ok(())
}

/// Lets the frontend leave a line in the diagnostics (layout metrics on phones).
#[tauri::command]
fn diag_note(msg: String) {
    crate::diag::log(format!("ui: {}", msg.chars().take(400).collect::<String>()));
}

#[tauri::command]
fn diagnostics(app: AppS) -> String {
    let auth = app.auth.lock().clone();
    let cookie = app.ytm.cookie_header();
    let names = cookie
        .as_deref()
        .map(crate::auth::header_cookie_names)
        .unwrap_or_default();
    let ready = cookie
        .as_deref()
        .is_some_and(crate::auth::session_ready_from_header);
    let complete = cookie
        .as_deref()
        .is_some_and(crate::auth::session_complete_from_header);
    let mut out = String::new();
    out.push_str(&format!(
        "tarn diagnostics\nsigned_in={} mock={} store={:?}\naccount={} handle={}\ncookie_names={:?}\nsession_ready={} session_complete={}\n\n",
        auth.signed_in,
        auth.mock,
        auth.store,
        auth.account.as_ref().map(|a| a.name.as_str()).unwrap_or("-"),
        auth.account.as_ref().and_then(|a| a.handle.clone()).unwrap_or_default(),
        names,
        ready,
        complete,
    ));
    out.push_str(&format!(
        "device_bound={} {}

",
        cookie.as_deref().is_some_and(crate::auth::is_device_bound),
        crate::auth::health::summary()
    ));
    let session_tail = crate::diag::session_log_tail(80);
    if !session_tail.is_empty() {
        out.push_str("session log (persistent, last 80):
");
        out.push_str(&session_tail);
        out.push_str("

this run:
");
    }
    out.push_str(&crate::diag::dump());
    out
}

#[tauri::command]
async fn sign_out(app: AppS) -> Result<(), String> {
    if spotify::active() {
        spotify::sign_out();
        app.player.set_rating(false, false);
        return Ok(());
    }
    let _ = app.store.clear();
    let _ = app.ytm.set_cookie_header(None).await;
    *app.auth.lock() = AuthStatus::default();
    app.clear_liked();
    app.player.set_rating(false, false);
    Ok(())
}

#[tauri::command]
fn get_settings(app: AppS) -> Settings {
    app.settings.lock().clone()
}

#[tauri::command]
fn set_settings(app: AppS, handle: Host, settings: Settings) {
    let mut settings = settings;
    // Keep the one-shot flag so a later load does not flip the user off again.
    settings.notifications_migrated = true;
    // Phone remote on/off is owned by remote_start / remote_stop so a stale
    // frontend settings blob cannot wipe the remembered preference.
    settings.phone_remote = app.settings.lock().phone_remote;
    let source_moved = app.settings.lock().music_source != settings.music_source;
    app.ytm.apply_settings(&settings);
    *app.notify.lock() = settings.notifications;
    *app.discord.lock() = settings.discord_presence;
    app.player.set_autoplay(settings.autoplay);
    app.player.set_automix(settings.automix, settings.automix_style());
    app.player.set_crossfade(
        settings.xf_on(),
        settings.xf_secs(),
        settings.album_continuity,
        settings.crossfade_manual,
    );
    let mut bands = settings.eq_bands;
    for g in bands.iter_mut() {
        *g = g.clamp(-12.0, 12.0);
    }
    settings.eq_bands = bands;
    app.player.set_eq(settings.eq_bands, settings.eq_enabled);
    app.player.set_fx(settings.speed, settings.speed_keep_pitch, settings.reverb, settings.karaoke_cut());
    app.player.set_measure(cfg!(feature = "native") && (settings.mashups || settings.run_mode));
    stem::set_cut(settings.karaoke_ai_cut());
    {
        let before = output::prefs().0;
        output::set_prefs(settings.output_device.clone(), settings.output_auto_switch);
        let now = output::prefs().0;
        if before != now {
            app.player.set_output_device(now);
        }
    }
    app.player.set_transition(settings.transition());
    app.stats.set_enabled(settings.listening_stats);
    #[cfg(desktop)]
    if app.settings.lock().global_hotkeys != settings.global_hotkeys {
        mpris::set_user_hotkeys(settings.global_hotkeys.clone());
    }
    #[cfg(desktop)]
    if let Some(h) = handle.tauri() {
        tray::apply(h, settings.tray_icon);
    }
    app.player
        .set_normalize(settings.normalize, settings.normalize_target);
    app.player.set_auto_dj(settings.auto_dj);
    app.player.set_waveform(settings.seek_waveform);
    save_settings(app.store.data_dir(), &settings);
    *app.settings.lock() = settings;
    if source_moved {
        #[cfg(feature = "spotify")]
        spotify::changed();
    }
    if app.refresh_offline() {
        let _ = handle.emit("net", app.net_state());
    }
}



// ---------------------------------------------------------------- offline

#[tauri::command]
fn net_state(app: AppS) -> NetState {
    app.net_state()
}

#[tauri::command]
fn set_offline_mode(app: AppS, handle: Host, on: bool) {
    {
        let mut s = app.settings.lock();
        s.offline_mode = on;
        save_settings(app.store.data_dir(), &s);
    }
    app.refresh_offline();
    let _ = handle.emit("net", app.net_state());
}

#[tauri::command]
fn offline_status(app: AppS) -> offline::Status {
    app.offline.status(&app.ytm.cache)
}

#[tauri::command]
fn offline_download(
    app: AppS,
    handle: Host,
    source: offline::Source,
    tracks: Vec<Track>,
) {
    let id = source.id.clone();
    let tracks: Vec<Track> = tracks.into_iter().filter(|t| !spotify::is_spotify(&t.id)).collect();
    if tracks.is_empty() {
        *app.pending_toast.lock() = Some("Spotify songs can't be downloaded".into());
        return;
    }
    app.offline.add_source(&app.ytm.cache, source, tracks);
    let _ = handle.emit("offline", ());
    let off = app.offline.clone();
    let http = app.http.clone();
    tauri::async_runtime::spawn(async move {
        off.fetch_source_covers(&http, &id).await;
        let _ = handle.emit("offline", ());
    });
}

#[tauri::command]
fn offline_remove(app: AppS, handle: Host, id: String) {
    app.offline.remove_source(&app.ytm.cache, &id);
    let _ = handle.emit("offline", ());
}

#[tauri::command]
fn offline_cancel(app: AppS, handle: Host, id: Option<String>) {
    match id {
        Some(id) => app.offline.cancel_source(&app.ytm.cache, &id),
        None => app.offline.cancel_all(&app.ytm.cache),
    }
    let _ = handle.emit("offline", ());
}

#[tauri::command]
fn offline_remove_all(app: AppS, handle: Host) {
    app.offline.remove_all(&app.ytm.cache);
    let _ = handle.emit("offline", ());
}

#[tauri::command]
fn offline_retry(app: AppS, handle: Host) {
    app.offline.retry_failed(&app.ytm.cache);
    let _ = handle.emit("offline", ());
}

#[tauri::command]
fn offline_pause(app: AppS, handle: Host, on: bool) {
    app.offline.set_paused(on);
    let _ = handle.emit("offline", ());
}

#[tauri::command]
fn offline_collection(app: AppS, id: String) -> Option<Collection> {
    app.offline.collection(&app.ytm.cache, &id)
}

/// Export songs as tagged MP3s under ~/Music/Tarn/<folder>/. Returns the folder.
#[tauri::command]
fn export_mp3(
    app: AppS,
    handle: Host,
    tracks: Vec<Track>,
    folder: Option<String>,
    numbered: Option<bool>,
) -> Result<String, String> {
    if cfg!(mobile) {
        return Err("MP3 export is only available on desktop".into());
    }
    let tracks: Vec<Track> = tracks.into_iter().filter(|t| !spotify::is_spotify(&t.id)).collect();
    if tracks.iter().all(|t| local_files::is_local(&t.id)) {
        return Err("Nothing to export".into());
    }
    let dir = app
        .exporter
        .enqueue(tracks, folder.as_deref(), numbered.unwrap_or(false));
    let ex = app.exporter.clone();
    let ytm = app.ytm.clone();
    let http = app.http.clone();
    let off = app.offline.clone();
    let h = handle.clone();
    let emit: Arc<dyn Fn(&export::Status) + Send + Sync> = Arc::new(move |s| {
        let _ = h.emit("export", s.clone());
    });
    tauri::async_runtime::spawn(ex.run(ytm, http, off, emit));
    Ok(dir.to_string_lossy().into())
}

#[tauri::command]
fn export_status(app: AppS) -> export::Status {
    app.exporter.status()
}

#[tauri::command]
fn export_cancel(app: AppS) {
    app.exporter.cancel();
}

#[tauri::command]
fn export_reveal(app: AppS, dir: Option<String>) -> Result<(), String> {
    let dir = dir
        .or_else(|| app.exporter.status().dir)
        .map(std::path::PathBuf::from)
        .unwrap_or_else(export::base_dir);
    let _ = std::fs::create_dir_all(&dir);
    export::reveal(&dir).map_err(|e| e.to_string())
}

#[tauri::command]
fn offline_tracks(app: AppS) -> Vec<Track> {
    app.offline.all_tracks(&app.ytm.cache)
}

/// Background reachability check; flips the effective offline flag.
fn net_loop(handle: Host, app: Arc<App>) {
    tauri::async_runtime::spawn(async move {
        let mut misses = 0u8;
        loop {
            let ok = tokio::time::timeout(
                std::time::Duration::from_secs(4),
                tokio::net::TcpStream::connect(("music.youtube.com", 443)),
            )
            .await
            .map(|r| r.is_ok())
            .unwrap_or(false);
            let down_now = app.net_down.load(std::sync::atomic::Ordering::Relaxed);
            if ok {
                misses = 0;
                if down_now {
                    app.net_down.store(false, std::sync::atomic::Ordering::Relaxed);
                    app.refresh_offline();
                    let _ = handle.emit("net", app.net_state());
                }
            } else {
                misses = misses.saturating_add(1);
                // Two misses in a row, so one dropped packet doesn't flip us.
                if misses >= 2 && !down_now {
                    app.net_down.store(true, std::sync::atomic::Ordering::Relaxed);
                    app.refresh_offline();
                    let _ = handle.emit("net", app.net_state());
                }
            }
            let wait = if app.net_down.load(std::sync::atomic::Ordering::Relaxed) { 4 } else { 10 };
            tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
        }
    });
}

#[tauri::command]
fn remember_ui(app: AppS, ui: persist::UiMem) {
    *app.ui.lock() = ui;
}

#[tauri::command]
fn saved_session(app: AppS) -> Option<persist::SavedSession> {
    let mut sess = persist::load(app.store.data_dir());
    if let Some(s) = sess.as_mut() {
        let ui = app.ui.lock();
        if s.view.is_none() {
            s.view = ui.view.clone();
            s.search_q = ui.search_q.clone();
            s.scroll = ui.scroll;
        }
    }
    sess
}

#[tauri::command]
fn save_session_now(app: AppS, handle: Host) {
    match handle.tauri() {
        Some(h) => persist::save(h),
        None => persist::save_app(&app, None),
    }
}

/// Listens recorded for the Stats page since `since` (unix seconds).
#[tauri::command]
async fn get_listens(app: AppS, since: u64) -> Result<Vec<stats::Listen>, String> {
    let app = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || app.stats.listens(since))
        .await
        .map_err(|e| e.to_string())
}

/// Songs skipped since `since` (unix seconds), for the daily mixes.
#[tauri::command]
async fn get_skips(app: AppS, since: u64) -> Result<Vec<stats::Skip>, String> {
    let app = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || app.stats.skips(since))
        .await
        .map_err(|e| e.to_string())
}

/// Translation and reading for lyric lines (only when the user turned it on).
#[tauri::command]
async fn translate_lyrics(
    app: AppS,
    lines: Vec<String>,
    to: String,
) -> Result<translate::LyricsTranslation, String> {
    let r = translate::lyrics(app.store.data_dir(), lines, &to).await;
    if let Err(e) = &r {
        diag::log(e.clone());
    }
    r
}

/// Songs of a shared Apple Music playlist / album link.
#[tauri::command]
async fn apple_music_shared(url: String) -> Result<apple_music::Shared, String> {
    apple_music::shared(&url).await
}

#[tauri::command]
fn clear_listens(app: AppS) {
    app.stats.clear();
}

/// Data Tarn has downloaded and sent, this session and all time.
#[tauri::command]
fn net_usage() -> netstats::Usage {
    netstats::usage()
}

#[tauri::command]
fn reset_net_usage() {
    netstats::reset();
}

/// Global hotkeys that could not be registered ("action: reason").
#[tauri::command]
fn hotkey_errors() -> Vec<String> {
    #[cfg(desktop)]
    {
        mpris::hotkey_errors()
    }
    #[cfg(mobile)]
    {
        Vec::new()
    }
}

#[tauri::command]
fn cache_stats(app: AppS) -> (u64, u64) {
    (app.ytm.cache.used_bytes(), app.ytm.cache.max_bytes())
}

#[tauri::command]
async fn extract_cookie_names(handle: Host) -> Result<Vec<String>, String> {
    let Some(handle) = handle.tauri().cloned() else {
        return Err("Not available in Tarn Server".into());
    };
    login::extract_public_cookie_names(handle)
        .await
        .map_err(|e| e.to_string())
}


fn main_hwnd(tauri_app: &tauri::App) -> crate::mpris::WindowHandle {
    #[cfg(windows)]
    {
        use tauri::Manager;
        let Some(win) = tauri_app.get_webview_window("main") else {
            eprintln!("media controls: no main window for HWND");
            return None;
        };
        match win.hwnd() {
            Ok(h) => Some(h.0 as usize),
            Err(e) => {
                eprintln!("media controls: hwnd: {e}");
                None
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = tauri_app;
        None
    }
}


fn maybe_blend(app: &Arc<App>) {
    if let Some(at) = *app.blend_retry.lock() {
        if std::time::Instant::now() < at {
            return;
        }
    }
    let Some((track, index, style)) = app.player.blend_due() else {
        return;
    };
    {
        let snap = app.player.snapshot();
        diag::log(format!(
            "blend: due, {:?} at {:.1}/{:.1}s -> {} ({})",
            snap.track.as_ref().map(|t| t.id.as_str()),
            snap.position,
            snap.duration,
            track.id,
            track.title
        ));
    }
    let gen = app.player.play_gen();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let id = track.id.clone();
        let result = async {
            let stream = app.ytm.stream(&id).await.map_err(|e| e.to_string())?;
            let next_dur = stream.duration;
            let audio = app
                .ytm
                .start_audio(&id, &stream)
                .await
                .map_err(|e| e.to_string())?;
            // User started a different playlist/queue while we were resolving.
            if app.player.play_gen() != gen {
                eprintln!("blend: aborted (queue replaced during resolve)");
                app.player.clear_blending();
                return Ok(());
            }
            let still = app.player.queue_and_index().0.get(index).map(|t| t.id.as_str())
                == Some(id.as_str());
            if !still {
                eprintln!("blend: aborted (index no longer matches {id})");
                app.player.clear_blending();
                return Ok(());
            }
            // Last chance before touching the mixer - a newer play() may
            // have already prepared a different queue.
            if app.player.play_gen() != gen {
                eprintln!("blend: aborted (queue replaced before stream)");
                app.player.clear_blending();
                return Ok(());
            }
            // Queue the UI swap before the mixer command so XfReady can
            // adopt as soon as audio actually starts - never before.
            // Heart must flip with the title, not while the outgoing song shows.
            app.player
                .set_pending_rating(app.is_liked_id(&id), false);
            app.player.queue_adopt(track, index);
            if let Some(d) = next_dur {
                // Stash on the body so the first snapshot after adopt is right.
                audio.set_duration(d);
            }
            app.player
                .play_stream(stream, audio, 0.0, style)
                .map_err(|e| e.to_string())?;
            if app.player.play_gen() != gen {
                eprintln!("blend: aborted after stream (queue replaced)");
                app.player.clear_blending();
                return Ok(());
            }
            if let Some(d) = next_dur {
                // If adopt already flushed, keep duration in sync.
                app.player.set_duration(d);
                app.player.fill_track_duration(&id, d);
            }
            let (q, _) = app.player.queue_and_index();
            prefetch_ahead(&app, &q, index);
            Ok::<(), String>(())
        }
        .await;
        if let Err(e) = result {
            eprintln!("blend: {e}");
            app.player.clear_blending();
            // Offline and the next song isn't downloaded (or its local file is
            // gone): don't hammer it every tick - the normal end-of-track
            // advance will skip ahead.
            if app.is_offline() || local_files::is_local(&id) {
                *app.blend_retry.lock() =
                    Some(std::time::Instant::now() + std::time::Duration::from_secs(4));
            }
        }
    });
}

fn ensure_autoplay_buffer(app: &Arc<App>) {
    if app.is_offline() {
        return;
    }
    let snap = app.player.snapshot();
    if !snap.autoplay || !snap.playing {
        return;
    }
    let remaining = snap.queue.len().saturating_sub(snap.index + 1);
    if remaining > 0 {
        return;
    }
    if snap.duration <= 1.0 || snap.position < (snap.duration - 30.0).max(0.0) {
        return;
    }
    let Some(seed) = snap.track.as_ref().map(|t| t.id.clone()).filter(|id| !local_files::is_local(id)) else {
        return;
    };
    {
        let mut slot = app.autoplay_fetching.lock();
        if slot.as_deref() == Some(seed.as_str()) {
            return;
        }
        *slot = Some(seed.clone());
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let more = fetch_autoplay_more(&app.ytm, &app.player, &seed).await;
        if !more.is_empty() && app.player.snapshot().autoplay {
            let n = more.len();
            app.player.append_unique(more.clone());
            eprintln!("autoplay: prefilled +{n} before end of {seed}");
            for t in more.iter().take(3) {
                app.ytm.prefetch(&t.id).await;
            }
        }
        let mut slot = app.autoplay_fetching.lock();
        if slot.as_deref() == Some(seed.as_str()) {
            *slot = None;
        }
    });
}

/// Cheap fingerprint of the queue (order, ids and the fields the UI shows).
fn queue_signature(queue: &[Track]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    queue.len().hash(&mut h);
    for t in queue {
        t.id.hash(&mut h);
        t.title.hash(&mut h);
        t.artists.is_empty().hash(&mut h);
        t.cover.hash(&mut h);
        t.duration.hash(&mut h);
    }
    h.finish()
}

/// Skip a music video's off-topic intro / outro when SponsorBlock is on.
fn sponsorblock_tick(app: &Arc<App>, handle: &Host) {
    if !app.settings.lock().sponsorblock || app.is_offline() {
        return;
    }
    let st = app.player.snapshot();
    let Some(track) = st.track.as_ref() else { return };
    // "music_offtopic" segments are about music videos, not podcasts.
    if !st.playing || st.loading || track.is_episode {
        return;
    }
    match app.sponsorblock.check(&app.http, &track.id, st.position, st.duration) {
        Some(sponsorblock::Action::Seek(to)) => {
            diag::log(format!("sponsorblock: skip {:.1}s -> {to:.1}s", st.position));
            app.player.seek(to);
            let _ = handle.emit("toast", "Skipped non-music section");
        }
        Some(sponsorblock::Action::Next) => {
            diag::log("sponsorblock: skip off-topic outro");
            let app2 = app.clone();
            let handle2 = handle.clone();
            tauri::async_runtime::spawn(async move {
                let _ = advance(&app2, false).await;
                let _ = handle2.emit("player", app2.player.snapshot());
            });
        }
        None => {}
    }
}

fn emit_loop(handle: Host, app: Arc<App>) {
    std::thread::spawn(move || {
        let mut last_save = std::time::Instant::now();
        // The queue can be thousands of tracks: send it when it changes (and
        // now and then, to resync), not with every 200 ms position update.
        let mut last_queue_sig: Option<u64> = None;
        let mut yt_plays = yt_history::Watch::default();
        let mut artist_asked = std::collections::HashSet::<String>::new();
        let mut last_account_key = String::from("\u{0}");
        let mut last_queue_sent = std::time::Instant::now();
        loop {
            // Keep a steady 200 ms tick even during audio crossfade. A 50 ms
            // emit storm was thrashing WebView2 (dual-layer morph + tray).
            std::thread::sleep(std::time::Duration::from_millis(200));
            if let Some(header) = app.ytm.take_rotated_header() {
                if let Err(e) = app.store.save(&header) {
                    eprintln!("session persist (rotated cookies): {e}");
                }
            }
            app.player.ab_tick();
            maybe_blend(&app);
            ensure_autoplay_buffer(&app);
            if let Some((track, queue, index, pos, play)) = app.player.take_recover() {
                let app2 = app.clone();
                let handle2 = handle.clone();
                tauri::async_runtime::spawn(async move {
                    eprintln!(
                        "recover: re-resolving {} at {:.2}s (play={play})",
                        track.id, pos
                    );
                    app2.ytm.invalidate(&track.id);
                    // Never auto-skip on recover failure - stay on this track.
                    let r = start_playback_at(
                        &app2, track, queue, index, pos, !play, false, false,
                    )
                    .await;
                    app2.player.recover_finished();
                    if let Err(e) = r {
                        eprintln!("recover failed: {e}; holding track (no skip)");
                    }
                    let _ = handle2.emit("player", app2.player.snapshot());
                });
            }
            if app.player.take_ended() {
                let app2 = app.clone();
                let handle2 = handle.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = advance(&app2, false).await;
                    let _ = handle2.emit("player", app2.player.snapshot());
                });
            }
            sponsorblock_tick(&app, &handle);
            if let Some(msg) = app.pending_toast.lock().take() {
                let _ = handle.emit("toast", msg);
            }
            let mut st = app.player.snapshot();
            app.stats.tick(&st);
            if let Some(id) = yt_plays.tick(&st) {
                let on = app.settings.lock().youtube_history;
                if on && app.auth.lock().signed_in {
                    let app2 = app.clone();
                    tauri::async_runtime::spawn(async move {
                        match app2.ytm.add_to_history(&id).await {
                            Ok(()) => diag::log(format!("youtube history: added {id}")),
                            Err(e) => diag::log(format!("youtube history: {id}: {e}")),
                        }
                    });
                }
            }
            episodes::tick(app.store.data_dir(), &st);
            // A song without an artist: ask YouTube, once per song.
            if let Some(t) = st.track.as_ref().filter(|t| t.artists.is_empty() && !t.id.is_empty()) {
                if !local_files::is_local(&t.id) && !spotify::is_spotify(&t.id) && artist_asked.insert(t.id.clone()) {
                    let (app2, id) = (app.clone(), t.id.clone());
                    tauri::async_runtime::spawn(async move {
                        match app2.ytm.track_info(&id).await {
                            Ok(Some(t)) => {
                                let known = std::collections::HashMap::from([(id.as_str(), &t)]);
                                let n = app2.player.fill_missing_artists(&known);
                                diag::log(format!("artist {id}: was missing, now {:?} ({n} places)", t.artists));
                            }
                            Ok(None) => diag::log(format!("artist {id}: missing, YouTube has none")),
                            Err(e) => diag::log(format!("artist {id}: missing, {e}")),
                        }
                    });
                }
            }
            // Keep the on-disk account in step (sign-in, sign-out, name fill).
            if app.session_ready.load(std::sync::atomic::Ordering::Relaxed) {
                let a = app.auth.lock().clone();
                let key = if a.mock {
                    None
                } else if a.signed_in {
                    a.account.as_ref().map(|x| format!("{}|{:?}|{:?}", x.name, x.photo, x.handle))
                } else {
                    Some(String::new())
                };
                if let Some(key) = key {
                    if key != last_account_key {
                        last_account_key = key;
                        let acc = if a.signed_in { a.account.as_ref() } else { None };
                        account_cache::store(app.store.data_dir(), acc);
                    }
                }
            }
            if let Some(t) = st.track.as_ref() {
                smart::note(t);
                if app.recent.note(t) {
                    let list = app.recent.list();
                    std::thread::spawn(move || jumplist::publish(&list));
                }
            }
            let sig = queue_signature(&st.queue);
            if last_queue_sig == Some(sig)
                && last_queue_sent.elapsed() < std::time::Duration::from_secs(10)
            {
                st.queue = Vec::new();
                st.queue_same = true;
            } else {
                last_queue_sig = Some(sig);
                last_queue_sent = std::time::Instant::now();
            }
            if let Some(h) = handle.tauri() {
                #[cfg(desktop)]
                tray::update(h, &st);
                #[cfg(target_os = "macos")]
                dock::update(h, &st);
                let _ = h;
            }
            #[cfg(windows)]
            if handle.is_desktop() {
                thumbbar::update(&st);
            }
            let _ = handle.emit("player", st);
            if last_save.elapsed() >= std::time::Duration::from_secs(3) {
                match handle.tauri() {
                    Some(h) => persist::save(h),
                    None => persist::save_app(&app, None),
                }
                last_save = std::time::Instant::now();
            }
        }
    });
}

/// Android has no HOME / XDG dirs, so `dirs::data_dir()` and friends resolve to
/// read-only paths ("failed to start: Read-only file system"). Point them at
/// the app's private storage before anything touches the disk.
#[cfg(target_os = "android")]
fn init_android_dirs() {
    let pkg = std::fs::read("/proc/self/cmdline")
        .ok()
        .and_then(|b| {
            let end = b.iter().position(|c| *c == 0).unwrap_or(b.len());
            String::from_utf8(b[..end].to_vec()).ok()
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "app.tarn.desktop".to_string());
    let base = std::path::PathBuf::from("/data/data").join(&pkg);
    let files = base.join("files");
    let cache = base.join("cache");
    for d in [&files, &cache, &files.join("config")] {
        let _ = std::fs::create_dir_all(d);
    }
    std::env::set_var("HOME", &files);
    std::env::set_var("XDG_DATA_HOME", &files);
    std::env::set_var("XDG_CONFIG_HOME", files.join("config"));
    std::env::set_var("XDG_CACHE_HOME", &cache);
    std::env::set_var("XDG_RUNTIME_DIR", &cache);
    std::env::set_var("TMPDIR", &cache);
}

/// Everything that keeps Tarn running behind the UI: session restore and
/// refresh, playback restore, the player/state event loop, network watch,
/// offline workers. Shared by the desktop app and `tarn-server`.
pub(crate) fn start_core(app: Arc<App>, handle: Host, cold_play: Option<String>) {
    analytics::app_opened(&app);
    usage_count::start(&app);
    let app_restore = app.clone();
    let handle_restore = handle.clone();
    // Keep the session alive the way a browser does, or YouTube
    // answers as signed out after a while on some accounts. Every
    // 8 minutes, and within ~30s of a 401 / empty account menu.
    let app_rotate = app.clone();
    let handle_rotate = handle.clone();
    tauri::async_runtime::spawn(async move {
        use crate::auth::health;
        const PERIOD: u64 = 8 * 60;
        // Refreshes in a row that left YouTube answering as signed out.
        let mut failed_in_row: u32 = 0;
        // The UI was told the session ended (once per episode).
        let mut told_expired = false;
        // When this loop last tried, whether or not a refresh was recorded
        // (a host without a sign-in profile records none).
        let mut last_try: u64 = 0;
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            if !app_rotate.auth.lock().signed_in || is_mock() {
                failed_in_row = 0;
                told_expired = false;
                continue;
            }
            let h = health::get();
            let since = health::now().saturating_sub(h.last_refresh_at.max(last_try));
            let due = last_try == 0 || since >= PERIOD;
            let retry = stale_retry_secs(failed_in_row);
            let urgent = h.stale && since >= retry;
            if !due && !urgent {
                continue;
            }
            last_try = health::now();
            crate::diag::log(format!(
                "session refresh: start ({})",
                if urgent { format!("stale: {}", h.stale_reason) } else { "periodic".into() }
            ));
            refresh_session_from_webview(&app_rotate, &handle_rotate).await;
            if let Err(e) = app_rotate.ytm.rotate_cookies().await {
                crate::diag::log(format!("rotate cookies: {e}"));
            }
            // Verify: account_menu marks the session ok or stale.
            let acc = app_rotate
                .ytm
                .account()
                .await
                .ok()
                .flatten()
                .filter(|a| !crate::innertube::account_name_is_guest(&a.name));
            crate::diag::log(format!(
                "session refresh: verify account={} | {}",
                if acc.is_some() { "ok" } else { "NONE" },
                health::summary()
            ));
            if let Some(acc) = acc {
                failed_in_row = 0;
                told_expired = false;
                let had = app_rotate.auth.lock().account.is_some();
                app_rotate.auth.lock().account = Some(acc);
                if !had || urgent {
                    // Let the UI reload library / playlists.
                    let _ = handle_rotate.emit(
                        "auth",
                        serde_json::json!({ "signed_in": true }),
                    );
                }
            } else if health::get().stale {
                failed_in_row = failed_in_row.saturating_add(1);
                // Two refreshes could not bring the account back: Google
                // ended this session. Say so instead of showing an empty
                // library as if the user had no playlists.
                if failed_in_row >= 2 && !told_expired {
                    told_expired = true;
                    crate::diag::log(
                        "session refresh: still signed out after refresh - asking the user to sign in again",
                    );
                    let _ = handle_rotate.emit(
                        "auth",
                        serde_json::json!({ "signed_in": true, "expired": true }),
                    );
                }
            }
        }
    });
    tauri::async_runtime::spawn(async move {
        restore_session(&app_restore, &handle_restore).await;
        // The UI may have painted the cached account; tell it the
        // stored session is gone.
        if !app_restore.auth.lock().signed_in {
            let _ = handle_restore.emit(
                "auth",
                serde_json::json!({ "signed_in": false, "restored": true }),
            );
        }
        // Frontend often mounts before restore finishes and would keep
        // signed_in=false forever without this - library/playlists stay empty
        // until a manual reload.
        if app_restore.auth.lock().signed_in {
            let _ = handle_restore.emit(
                "auth",
                serde_json::json!({ "signed_in": true, "restored": true }),
            );
            // Fill account name later if cold-start verify missed it.
            if app_restore.auth.lock().account.is_none() {
                let app_acc = app_restore.clone();
                let handle_acc = handle_restore.clone();
                tauri::async_runtime::spawn(async move {
                    for delay_ms in [1500u64, 4000, 8000] {
                        tokio::time::sleep(std::time::Duration::from_millis(delay_ms))
                            .await;
                        if !app_acc.auth.lock().signed_in {
                            return;
                        }
                        if app_acc.auth.lock().account.is_some() {
                            return;
                        }
                        let Some(account) = app_acc
                            .ytm
                            .account()
                            .await
                            .ok()
                            .flatten()
                            .filter(|a| {
                                !crate::innertube::account_name_is_guest(&a.name)
                            })
                        else {
                            continue;
                        };
                        app_acc.auth.lock().account = Some(account);
                        let _ = handle_acc.emit(
                            "auth",
                            serde_json::json!({ "signed_in": true, "restored": true }),
                        );
                        return;
                    }
                });
            }
        }
        // Jump List / CLI `--play` wins over the previous session.
        if let Some(id) = cold_play {
            play_from_jumplist(handle_restore.clone(), app_restore, id);
        } else {
            restore_playback(&app_restore).await;
        }
    });
    app.ytm.prewarm_players();
    tauri::async_runtime::spawn(async {
        crate::ytdlp::maybe_update().await;
    });
    // Populate the taskbar Jump List from disk (or seeded listens).
    {
        let list = app.recent.list();
        if !list.is_empty() {
            std::thread::spawn(move || jumplist::publish(&list));
        }
    }
    emit_loop(handle.clone(), app.clone());
    autodj::start(app.clone());
    net_loop(handle.clone(), app.clone());
    {
        let h = handle.clone();
        let emit: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let _ = h.emit("offline", ());
        });
        app.offline.spawn_workers(
            app.ytm.clone(),
            app.player.clone(),
            app.http.clone(),
            emit,
        );
    }
}

/// The bundled Tauri context (config + frontend assets), built once.
fn context() -> tauri::Context<tauri::Wry> {
    tauri::generate_context!()
}


/// The UI opened a screen ("home", "search"...): anonymous statistics.
#[tauri::command]
fn track_view(app: AppS, view: String, screen: Option<String>) {
    analytics::view(&app, &view, screen);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(target_os = "android")]
    init_android_dirs();
    // iOS: must be set before the audio output opens, or the OS silences us
    // in the background / when the screen locks.
    #[cfg(target_os = "ios")]
    if let Err(e) = crate::ios_media::setup_audio_session() {
        eprintln!("ios audio session: {e}");
    }
    crate::win::init();
    // WebKitGTK compositing often blurs glyphs at fractional DPI on X11, but
    // on Wayland forcing it off causes black flicker. Keep it off only on X11.
    if std::env::var_os("WEBKIT_DISABLE_COMPOSITING_MODE").is_none() {
        let on_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
        let value = if on_wayland { "0" } else { "1" };
        std::env::set_var("WEBKIT_DISABLE_COMPOSITING_MODE", value);
    }
    let app = match App::new() {
        Ok(a) => Arc::new(a),
        Err(e) => {
            eprintln!("failed to start: {e}");
            std::process::exit(1);
        }
    };

    let launch_play = jumplist::play_id_from_args(
        &std::env::args().collect::<Vec<_>>(),
    );
    let app_for_setup = app.clone();
    let mut builder = tauri::Builder::default().manage(app);
    #[cfg(desktop)]
    {
        builder = builder
            // Must be the first plugin: a second launch hands over to the
            // running instance (brings its window back, even from the tray)
            // and exits instead of opening another copy.
            .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
                tray::show_window(app);
                if let Some(id) = jumplist::play_id_from_args(&argv) {
                    if let Some(state) = app.try_state::<Arc<App>>() {
                        play_from_jumplist(app.clone().into(), state.inner().clone(), id);
                    }
                }
            }))
            .plugin(tauri_plugin_deep_link::init())
            .plugin(tauri_plugin_updater::Builder::new().build())
            .plugin(tauri_plugin_process::init());
    }
    builder
        // Off the main thread: a range can be the rest of a large file.
        .register_asynchronous_uri_scheme_protocol("tarnvideo", |_ctx, req, responder| {
            std::thread::spawn(move || responder.respond(bgvideo::serve(&req)));
        })
        .register_uri_scheme_protocol("tarncover", |_ctx, req| {
            let name = req
                .uri()
                .path()
                .trim_start_matches('/')
                .to_string();
            let ok = name.len() == 16 && name.chars().all(|c| c.is_ascii_hexdigit());
            let path = offline::root_dir().join("covers").join(&name);
            match ok.then(|| std::fs::read(path).ok()).flatten() {
                Some(bytes) => tauri::http::Response::builder()
                    .header("Content-Type", offline::sniff_image(&bytes))
                    .header("Cache-Control", "max-age=86400")
                    .header("Access-Control-Allow-Origin", "*")
                    .body(bytes)
                    .unwrap(),
                None => tauri::http::Response::builder()
                    .status(404)
                    .body(Vec::new())
                    .unwrap(),
            }
        })
        .setup(move |tauri_app| {
            let handle = tauri_app.handle().clone();
            let app = app_for_setup.clone();
            #[cfg(desktop)]
            {
                use tauri::Emitter;
                use tauri_plugin_deep_link::DeepLinkExt;
                // tarn://join?code=... from the jam server's invite page.
                #[cfg(any(target_os = "linux", windows))]
                let _ = tauri_app.deep_link().register_all();
                let h = handle.clone();
                tauri_app.deep_link().on_open_url(move |ev| {
                    for u in ev.urls() {
                        if let Some(code) = jam::code_from_deep_link(u.as_str()) {
                            jam::set_invite(code);
                            tray::show_window(&h);
                            let _ = h.emit("jam-invite", ());
                        }
                    }
                });
            }
            if let Some(win) = tauri_app.get_webview_window("main") {
                if let Some(sess) = persist::load(app.store.data_dir()) {
                    if let Some(g) = sess.window.as_ref() {
                        persist::apply_window(&win, g);
                    }
                    {
                        let mut ui = app.ui.lock();
                        *ui = persist::UiMem {
                            view: sess.view,
                            search_q: sess.search_q,
                            scroll: sess.scroll,
                        };
                    }
                }
                let _ = win.show();
                let _ = win.set_focus();
            }
            start_core(app.clone(), Host::Tauri(handle.clone()), launch_play.clone());
            output::watch(app.player.clone());
            #[cfg(desktop)]
            tray::apply(&handle, app.settings.lock().tray_icon);
            #[cfg(desktop)]
            if app.settings.lock().phone_remote {
                let app2 = app.clone();
                let h = Host::Tauri(handle.clone());
                tauri::async_runtime::spawn(async move {
                    let _ = remote::start(app2, h).await;
                });
            }
            let hwnd = main_hwnd(tauri_app);
            mpris::start(app.clone(), Host::Tauri(handle.clone()), hwnd);
            #[cfg(windows)]
            thumbbar::start(app.clone(), handle.clone(), hwnd);
            #[cfg(target_os = "macos")]
            dock::start(app.clone(), &handle);
            discord::start(app.clone());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            track_view,
            rpm_update::rpm_update_supported,
            rpm_update::install_rpm_update,
            bg_video,
            bg_video_cache_size,
            bg_video_cache_clear,
            search_tracks,
            search_suggestions,
            search_all,
            get_home,
            get_home_cached,
            clear_home_cache,
            get_explore,
            get_genre,
            get_charts,
            get_new_releases,
            get_artist,
            get_artist_cover,
            get_album,
            get_playlist,
            get_playlist_head,
            get_lyrics,
            whisper_status,
            whisper_generate,
            whisper_cancel,
            whisper_forget,
            whisper_delete_model,
            whisper_clear,
            voices_status,
            voices_download,
            voices_cancel,
            voices_delete,
            microphones,
            get_related,
            start_radio,
            play_song_radio,
            start_artist_radio,
            play,
            pause,
            resume,
            toggle,
            seek,
            set_volume,
            ab_loop,
            get_state,
            set_shuffle,
            set_repeat,
            cycle_repeat,
            play_context,
            queue_add,
            queue_remove,
            queue_move,
            queue_clear_upcoming,
            net_state,
            set_offline_mode,
            offline_status,
            offline_download,
            offline_remove,
            offline_remove_all,
            offline_cancel,
            offline_retry,
            offline_pause,
            offline_collection,
            offline_tracks,
            export_mp3,
            export_status,
            export_cancel,
            export_reveal,
            next,
            prev,
            like_track,
            subscribe_artist,
            playlist_create,
            playlist_add,
            playlists_containing,
            playlist_remove,
            playlist_rename,
            playlist_set_description,
            playlist_add_all,
            playlist_delete,
            playlist_create_with,
            playlist_remove_videos,
            playlist_remove_duplicates,
            playlist_move,
            playlist_copy,
            playlist_privacy,
            playlist_set_privacy,
            library_save,
            get_library,
            get_library_lite,
            get_library_cached,
            get_history,
            auth_status,
            open_login,
            sign_out,
            diagnostics,
            diag_note,
            get_settings,
            set_settings,
            extract_cookie_names,
            prefetch,
            analysis_count,
            track_beat,
            track_wave,
            set_visualizer,
            viz_frame,
            output_devices,
            cast_status,
            cast_open,
            track_bpms,
            remote_start,
            remote_stop,
            remote_status,
            remote_new_link,
            party_start,
            party_stop,
            party_status,
            party_remove,
            quiz_prepare,
            quiz_play,
            quiz_stop,
            jam_host,
            jam_join,
            jam_leave,
            jam_status,
            jam_add,
            jam_take_invite,
            clear_analysis,
            cache_stats,
            get_listens,
            get_skips,
            translate_lyrics,
            apple_music_shared,
            clear_listens,
            net_usage,
            reset_net_usage,
            hotkey_errors,
            remember_ui,
            saved_session,
            save_session_now,
        ])
        .build(context())
        .expect("tarn failed to start")
        .run(|handle, event| {
            use tauri::{RunEvent, WindowEvent};
            match event {
                RunEvent::WindowEvent { label, event, .. } if label == "main" => {
                    // Close to tray: hide instead of quitting.
                    #[cfg(desktop)]
                    if let WindowEvent::CloseRequested { api, .. } = &event {
                        let to_tray = handle
                            .try_state::<Arc<App>>()
                            .is_some_and(|a| a.settings.lock().close_to_tray);
                        if to_tray && tray::active(handle) {
                            api.prevent_close();
                            persist::save(handle);
                            if let Some(w) = handle.get_webview_window("main") {
                                let _ = w.hide();
                            }
                            return;
                        }
                    }
                    if matches!(
                        event,
                        WindowEvent::CloseRequested { .. } | WindowEvent::Destroyed
                    ) {
                        persist::save(handle);
                    }
                }
                RunEvent::ExitRequested { .. } | RunEvent::Exit => {
                    persist::save(handle);
                    if let Some(app) = handle.try_state::<Arc<App>>() {
                        app.stats.flush();
                        episodes::flush(app.store.data_dir());
                    }
                }
                // macOS: clicking the Dock icon brings a hidden window back.
                #[cfg(target_os = "macos")]
                RunEvent::Reopen { .. } => tray::show_window(handle),
                _ => {}
            }
        });
}

#[cfg(test)]
mod settings_tests {
    use super::*;
    use std::fs;

    fn tmp_dir(name: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!(
            "tarn-settings-{}-{}",
            name,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn fresh_profile_notifications_off() {
        let dir = tmp_dir("fresh");
        let s = load_settings(&dir);
        assert!(!s.notifications);
        assert!(s.notifications_migrated);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn old_default_on_migrates_once() {
        let dir = tmp_dir("old-on");
        // A settings.json written by a build that defaulted notifications to on,
        // without the migration flag.
        fs::write(
            dir.join("settings.json"),
            r#"{
                "quality": "high",
                "language": "en",
                "region": "US",
                "notifications": true,
                "autoplay": true,
                "cache_max_mb": 1024,
                "crossfade": true,
                "crossfade_seconds": 4.0,
                "album_continuity": true
            }"#,
        )
        .unwrap();
        let s = load_settings(&dir);
        assert!(!s.notifications, "old default on must flip to off");
        assert!(s.notifications_migrated);
        // User turns them back on; a later load must not flip again.
        let mut on = s.clone();
        on.notifications = true;
        save_settings(&dir, &on);
        let again = load_settings(&dir);
        assert!(again.notifications, "must not re-migrate after the one-shot");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn old_settings_get_neutral_transition_defaults() {
        let dir = tmp_dir("xf-defaults");
        fs::write(
            dir.join("settings.json"),
            r#"{
                "quality": "high",
                "language": "en",
                "region": "US",
                "notifications": false,
                "autoplay": true,
                "cache_max_mb": 1024,
                "crossfade": true,
                "crossfade_seconds": 4.0,
                "album_continuity": true
            }"#,
        )
        .unwrap();
        let s = load_settings(&dir);
        let t = s.transition();
        // Missing keys must reproduce the classic equal-power blend.
        assert_eq!(t.shape, crate::transition::XfShape::equal_power(4.0));
        assert!(!t.smart && !t.bpm_match);
        assert!(s.crossfade_manual);
        // New keys round-trip.
        let mut c = s.clone();
        c.crossfade_curve_in = "s_curve".into();
        c.crossfade_filter = "sweep".into();
        c.bpm_match = true;
        c.bpm_max_change = 4.0;
        save_settings(&dir, &c);
        let again = load_settings(&dir);
        let t = again.transition();
        assert_eq!(t.shape.curve_in, crate::transition::Curve::Smooth);
        assert_eq!(t.shape.filter, crate::transition::FilterSweep::Sweep);
        assert!(t.bpm_match);
        assert!((t.bpm_max_pct - 4.0).abs() < 1e-6);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn already_off_still_gets_the_flag() {
        let dir = tmp_dir("old-off");
        fs::write(
            dir.join("settings.json"),
            r#"{
                "quality": "high",
                "language": "en",
                "region": "US",
                "notifications": false,
                "autoplay": true,
                "cache_max_mb": 1024,
                "crossfade": true,
                "crossfade_seconds": 4.0,
                "album_continuity": true
            }"#,
        )
        .unwrap();
        let s = load_settings(&dir);
        assert!(!s.notifications);
        assert!(s.notifications_migrated);
        let _ = fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod session_refresh_tests {
    use super::stale_retry_secs;

    #[test]
    fn stale_retry_backs_off_to_fifteen_minutes() {
        assert_eq!(stale_retry_secs(0), 60);
        assert_eq!(stale_retry_secs(1), 120);
        assert_eq!(stale_retry_secs(3), 480);
        assert_eq!(stale_retry_secs(4), 900);
        assert_eq!(stale_retry_secs(40), 900);
    }
}
