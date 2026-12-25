//! The root of the native UI: the state `App.svelte` keeps (views, loaded
//! pages, player, library, panels, menus), the boot sequence, backend events
//! and navigation. Rendering lives in the screen modules (`shell`, `player`,
//! `pages/*`); they add `impl Tarn` blocks of their own.

use std::collections::HashSet;
use std::time::Duration;

use gpui::{AppContext as _, AsyncApp, Context, Entity, ScrollHandle, Task, WeakEntity, Window};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tarn_lib::models::{
    ArtistPage, AuthStatus, Collection, Explore, GenrePage, Home, Library, Lyrics, PlayerState,
    Related, SearchResults, Settings, ShelfItem, Track,
};

use crate::bridge::Bridge;
use crate::i18n::{tr, trf};
use crate::store;
use crate::theme::{self, Theme};

// ---- views ------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "id")]
pub enum View {
    #[serde(rename = "home")]
    Home,
    #[serde(rename = "explore")]
    Explore,
    #[serde(rename = "search")]
    Search,
    #[serde(rename = "library")]
    Library,
    #[serde(rename = "settings")]
    Settings,
    #[serde(rename = "artist")]
    Artist {
        #[serde(rename = "artistId")]
        artist_id: String,
    },
    #[serde(rename = "album")]
    Album {
        #[serde(rename = "albumId")]
        album_id: String,
    },
    #[serde(rename = "playlist")]
    Playlist {
        #[serde(rename = "playlistId")]
        playlist_id: String,
    },
    #[serde(rename = "genre")]
    Genre {
        #[serde(rename = "genreId")]
        genre_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
    #[serde(rename = "charts")]
    Charts,
    #[serde(rename = "new-releases")]
    NewReleases,
    #[serde(rename = "history")]
    History,
    #[serde(rename = "downloads")]
    Downloads,
    #[serde(rename = "local")]
    Local,
    #[serde(rename = "stats")]
    Stats,
    #[serde(rename = "smart")]
    Smart,
}

impl View {
    pub fn id(&self) -> &'static str {
        match self {
            View::Home => "home",
            View::Explore => "explore",
            View::Search => "search",
            View::Library => "library",
            View::Settings => "settings",
            View::Artist { .. } => "artist",
            View::Album { .. } => "album",
            View::Playlist { .. } => "playlist",
            View::Genre { .. } => "genre",
            View::Charts => "charts",
            View::NewReleases => "new-releases",
            View::History => "history",
            View::Downloads => "downloads",
            View::Local => "local",
            View::Stats => "stats",
            View::Smart => "smart",
        }
    }
    fn online_only(&self) -> bool {
        matches!(self, View::Home | View::Explore | View::Search | View::Charts | View::NewReleases | View::Genre { .. })
    }
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum SearchTab {
    #[default]
    Top,
    Songs,
    Videos,
    Albums,
    Artists,
    Playlists,
    Community,
    Podcasts,
}

#[derive(Clone)]
pub struct HistEntry {
    pub view: View,
    pub scroll: f32,
    pub search_q: String,
    pub results: Option<SearchResults>,
    pub search_tab: SearchTab,
}

// ---- backend payloads not in models.rs ----------------------------------------

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct NetState {
    #[serde(default)]
    pub mode: bool,
    #[serde(default)]
    pub net_down: bool,
    #[serde(default)]
    pub offline: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct OfflineSourceInfo {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub cover: Option<String>,
    pub subtitle: Option<String>,
    #[serde(default)]
    pub total: u64,
    #[serde(default)]
    pub done: u64,
    #[serde(default)]
    pub failed: u64,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct ActiveDl {
    pub id: String,
    pub title: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct OfflineStatus {
    #[serde(default)]
    pub sources: Vec<OfflineSourceInfo>,
    #[serde(default)]
    pub queued: u64,
    #[serde(default)]
    pub active: Vec<ActiveDl>,
    #[serde(default)]
    pub failed: u64,
    #[serde(default)]
    pub bytes: u64,
    #[serde(default)]
    pub downloaded: Vec<String>,
    #[serde(default)]
    pub cached: Vec<String>,
    #[serde(default)]
    pub paused: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct ExportStatus {
    #[serde(default)]
    pub running: bool,
    #[serde(default)]
    pub total: u64,
    #[serde(default)]
    pub done: u64,
    #[serde(default)]
    pub skipped: u64,
    #[serde(default)]
    pub failed: u64,
    pub current: Option<String>,
    pub dir: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct SavedSession {
    pub view: Option<Value>,
    pub search_q: Option<String>,
    pub scroll: Option<f32>,
}

/// `off` from offline.svelte.ts.
#[derive(Default, Clone)]
pub struct Off {
    pub mode: bool,
    pub net_down: bool,
    pub offline: bool,
    pub status: Option<OfflineStatus>,
    pub downloaded: HashSet<String>,
    pub playable: HashSet<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct JamInfo {
    #[serde(default)]
    pub mode: String,
    pub code: Option<String>,
    pub short: Option<String>,
    #[serde(default)]
    pub guests: u32,
    #[serde(default)]
    pub people: Vec<String>,
    pub host_name: Option<String>,
    pub following: Option<String>,
    pub rtt_ms: Option<u32>,
    pub error: Option<String>,
}

// ---- toasts -------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ToastKind {
    Info,
    Error,
    Auth,
}

#[derive(Clone)]
pub struct Toast {
    pub id: u64,
    pub kind: ToastKind,
    pub text: String,
    /// A song that is ready: shown with it, and with buttons to queue it.
    pub song: Option<Track>,
}

// ---- errors.ts ----------------------------------------------------------------

pub fn is_auth_error(e: &str) -> bool {
    let s = e.to_lowercase();
    s.contains("401")
        || s.contains("unauthorized")
        || s.contains("not logged")
        || s.contains("no login")
        || s.contains("unauthenticated")
        || regex_like_sign_in_required(&s)
        || ["authentication failed", "authentication required", "authentication expired", "auth failed", "auth required", "auth expired"]
            .iter()
            .any(|p| s.contains(p))
}

fn regex_like_sign_in_required(s: &str) -> bool {
    // sign.?in required
    s.match_indices("sign").any(|(i, _)| {
        let rest = &s[i + 4..];
        rest.strip_prefix(|c: char| c != 'i').unwrap_or(rest).starts_with("in required")
    })
}

#[cfg(test)]
#[test]
fn errors_in_any_language_can_be_read() {
    assert!(regex_like_sign_in_required("please sign-in required now"));
    assert!(regex_like_sign_in_required("signin required"));
    assert!(!regex_like_sign_in_required("n-am putut reda piesa: țară, îngheț, 歌"));
}

fn friendly_raw(e: &str, fallback: &str) -> String {
    let s = e.trim();
    let low = s.to_lowercase();
    if s.is_empty() {
        return fallback.into();
    }
    // Tarn's own Spotify messages already say what to do.
    if s.starts_with("Spotify") || s.starts_with("Sign in to Spotify") || s.starts_with("This song") {
        return s.into();
    }
    if is_auth_error(s) {
        return "Sign in to continue".into();
    }
    if low.contains("403") || low.contains("forbidden") {
        if ["audio", "download", "stream", "googlevideo"].iter().any(|k| low.contains(k)) {
            return "Can't play this track".into();
        }
        return "You don't have access to this.".into();
    }
    if low.contains("404") || low.contains("not found") {
        return "We couldn't find that.".into();
    }
    if ["network", "failed to fetch", "fetch failed", "connection", "timed out", "timeout", "dns", "offline"]
        .iter()
        .any(|k| low.contains(k))
    {
        return "Can't reach YouTube right now.".into();
    }
    if low.contains("innertube")
        || low.contains("reqwest")
        || low.contains("rpc ")
        || low.contains("error code")
        || low.contains("os error")
        || has_http_code(&low)
    {
        return fallback.into();
    }
    let bad = ["https:", "http:", "error:", "rust", "panic", "stack", "at /"];
    if s.chars().count() < 80 && !bad.iter().any(|k| low.contains(k)) {
        return s.into();
    }
    fallback.into()
}

fn has_http_code(low: &str) -> bool {
    for pre in ["http ", "http", "status code ", "status code", "status ", "status"] {
        if let Some(i) = low.find(pre) {
            if low[i + pre.len()..].chars().next().is_some_and(|c| c.is_ascii_digit()) {
                return true;
            }
        }
    }
    false
}

pub fn friendly_error(e: &str, fallback: &str) -> String {
    tr(&friendly_raw(e, fallback))
}

// ---- home-cache.ts ------------------------------------------------------------

pub fn home_feed_ok(h: Option<&Home>) -> bool {
    let Some(h) = h else { return false };
    if h.shelves.is_empty() {
        return false;
    }
    if h.shelves.len() >= 6 {
        return true;
    }
    h.shelves.iter().any(|s| {
        let t = s.title.to_lowercase();
        ["listen again", "mixed for you", "forgotten", "covers and remix", "daily discover", "new release"]
            .iter()
            .any(|k| t.contains(k))
    })
}

/// A Home from Spotify (its items carry Spotify ids).
pub fn home_is_spotify(h: &Home) -> bool {
    h.shelves.iter().flat_map(|s| &s.items).any(|i| tarn_lib::spotify::is_spotify(&i.id))
}

pub fn is_home_upgrade(next: &Home, prev: Option<&Home>) -> bool {
    let Some(prev) = prev.filter(|p| !p.shelves.is_empty()) else {
        return home_feed_ok(Some(next)) || !next.shelves.is_empty();
    };
    if !home_feed_ok(Some(next)) && home_feed_ok(Some(prev)) {
        return false;
    }
    if prev.shelves.len() >= 8 && next.shelves.len() <= 4 {
        return false;
    }
    if next.shelves.len() + 2 < prev.shelves.len() {
        return false;
    }
    true
}

pub fn home_fingerprint(h: &Home) -> String {
    let chips: Vec<&str> = h.chips.iter().map(|c| c.title.as_str()).collect();
    let shelves: Vec<String> = h
        .shelves
        .iter()
        .map(|s| {
            let ids: Vec<&str> =
                s.items.iter().map(|i| if i.id.is_empty() { i.title.as_str() } else { i.id.as_str() }).collect();
            format!("{}\u{1e}{}", s.title, ids.join(","))
        })
        .collect();
    format!("{}\u{1d}{}\u{1d}{}", chips.join("\u{1f}"), shelves.join("\u{1f}"), h.signed_in as u8)
}

fn home_cache_key(account: &str) -> String {
    format!("tarn.home.v2.{}", if account.is_empty() { "anon" } else { account })
}

fn read_home_cache(account: &str) -> Option<Home> {
    let v: Value = store::get(&home_cache_key(account))?;
    let h: Home = serde_json::from_value(v.get("home").cloned().unwrap_or(v)).ok()?;
    if account != "anon" && !h.signed_in {
        return None;
    }
    // Spotify accounts' keys start with "spotify:": never the other source's Home.
    if !h.shelves.is_empty() && home_is_spotify(&h) != account.starts_with("spotify:") {
        return None;
    }
    Some(h)
}

fn write_home_cache(h: &Home, account: &str) {
    if !h.shelves.is_empty() && home_is_spotify(h) != account.starts_with("spotify:") {
        return;
    }
    let mut t = h.clone();
    for s in &mut t.shelves {
        s.items.truncate(36);
    }
    store::set(&home_cache_key(account), &json!({ "home": t }));
}

fn clear_home_caches() {
    store::remove_prefix("tarn.home.");
}

impl Tarn {
    /// `signOutNow()`.
    pub fn sign_out_now(&mut self, cx: &mut Context<Self>) {
        self.call::<Value>("sign_out", json!({}), cx, |this, _, cx| {
            this.auth = AuthStatus { signed_in: false, mock: false, account: None, store: None };
            this.library = None;
            clear_home_caches();
            this.home = None;
            this.explore = None;
            match this.view {
                View::Home => this.load_home(None, cx),
                View::Explore => this.load_explore(cx),
                _ => {}
            }
        });
    }
}

// ---- context menu targets -----------------------------------------------------

#[derive(Clone, Debug)]
pub struct CtxTarget {
    pub x: f32,
    pub y: f32,
    pub track: Option<Track>,
    pub item: Option<ShelfItem>,
    pub album_id: Option<String>,
    pub artist_id: Option<String>,
}

#[derive(Clone, Debug)]
pub struct CollTarget {
    pub kind: String,
    pub id: String,
    pub title: String,
    pub cover: Option<String>,
    pub subtitle: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum HomeAnim {
    Idle,
    Out,
    In,
}

// ---- the root -----------------------------------------------------------------

pub struct Tarn {
    pub view: View,
    pub home: Option<Home>,
    pub home_boot: bool,
    pub home_anim: HomeAnim,
    pub home_anim_at: std::time::Instant,
    /// Launch animation (splash.rs) plays over the first window.
    pub splash: bool,
    home_apply_gen: u64,
    home_inflight: bool,
    pub explore: Option<Explore>,
    pub search_q: String,
    pub results: Option<SearchResults>,
    pub search_tab: SearchTab,
    pub artist: Option<ArtistPage>,
    pub collection: Option<Collection>,
    pub pl_privacy: Option<crate::ctxmenu::PlPrivacy>,
    pub genre: Option<GenrePage>,
    pub charts: Option<Home>,
    pub releases: Option<Home>,
    pub library: Option<Library>,
    pub history: Option<Vec<Track>>,
    pub auth: AuthStatus,
    pub settings: Settings,
    pub player: PlayerState,
    pub loading: bool,
    page_load: u64,
    pub filter_q: String,
    pub side_q: String,
    pub liked_all: bool,
    pub dl_tracks: Vec<Track>,
    pub local: crate::pages::local::LocalUi,
    pub exp: Option<ExportStatus>,
    pub lib_loading: bool,
    pub lib_partial: bool,
    pub chip: Option<String>,
    pub likes: Vec<Track>,
    pub disliked_ids: Vec<String>,
    pub recents: Vec<Track>,
    pub search_hist: Vec<String>,
    pub back_stack: Vec<HistEntry>,
    pub fwd_stack: Vec<HistEntry>,
    nav_lock: bool,
    pub queue_on: bool,
    pub lyrics_on: bool,
    pub related_on: bool,
    pub panel_focus: Option<&'static str>,
    pub expanded: bool,
    pub np_layer: bool,
    pub np_show: bool,
    pub vol_hud: Option<u32>,
    vol_hud_gen: u64,
    pub vol_before_mute: f32,
    pub lyrics: Option<Lyrics>,
    pub lyrics_for: String,
    pub lyrics_ok: bool,
    pub lyrics_ready: bool,
    /// Whisper lyrics: models, the running job (None until the core answers).
    pub whisper: Option<tarn_lib::whisper::Status>,
    /// Karaoke with AI: its model and the song it works on.
    pub voices: tarn_lib::separate::Status,
    pub related: Option<Related>,
    pub related_for: String,
    pub ctx: Option<CtxTarget>,
    pub menu: Option<crate::menus::Menu>,
    pub menu_kind: Option<&'static str>,
    pub dialog: Option<crate::dialogs::Dialog>,
    pub pui: crate::player::PlayerUi,
    pub pop: crate::popovers::PopUi,
    pub dlg: crate::dialogs::DialogUi,
    pub pnl: crate::panel::PanelUi,
    pub np: crate::np::NpUi,
    pub set: crate::pages::settings::SetUi,
    pub scrob: crate::scrobble::Scrobbler,
    pub upd: crate::updater::UpdUi,
    pub win_w: f32,
    /// Glass state the window background was last set for.
    pub win_glass: Option<bool>,
    pub main_hover: bool,
    pub shelf_tracks_mode: bool,
    pub rows: std::collections::HashMap<String, ScrollHandle>,
    pub confirm_rm: Option<String>,
    pub lib_filter: Option<Entity<crate::widgets::FilterBar>>,
    /// Downloads / History `.lib-filter` bar.
    pub page_filter: Option<Entity<crate::widgets::FilterBar>>,
    pub stats: crate::pages::stats::StatsState,
    pub smart: crate::pages::smart::SmartState,
    pub mixes: crate::pages::mixes::MixState,
    pub pal: crate::palette::PaletteUi,
    pub ly_tr: crate::lytr::LyTr,
    pub sing: crate::singing::SingUi,
    pub volpop: crate::volpop::VolPop,
    pub tv: crate::tv_ui::TvUi,
    pub fresh: crate::fresh::FreshUi,
    pub ring: crate::ring_ui::RingUi,
    pub run: crate::run::RunUi,
    pub hum: crate::hum_ui::HumUi,
    pub speech: crate::pages::settings::extras::SpeechUi,
    pub mash: crate::mash_ui::MashUi,
    pub alarm: crate::alarm::AlarmUi,
    pub votes: crate::votes_ui::VoteUi,
    pub quiz: crate::quiz_ui::QuizUi,
    pub card: crate::card_ui::CardUi,
    pub party: crate::party::PartyState,
    pub wr: crate::pages::wrapped::WrappedState,
    pub tables: std::collections::HashMap<String, crate::pages::tracktable::TableState>,
    pub win_h: f32,
    pub acct_menu: Option<(f32, f32, bool)>,
    /// First account-menu item has focus (focused on open, like the webview).
    pub am_focus: bool,
    pub focus: gpui::FocusHandle,
    pub side_filter: Option<Entity<crate::widgets::FilterBar>>,
    pub off: Off,
    pub toasts: Vec<Toast>,
    /// The one under the mouse stays.
    pub toast_over: Option<u64>,
    /// The song Whisper was asked by hand to write the lyrics of.
    pub whisper_asked: Option<Track>,
    toast_seq: u64,
    pub pending_rating: Option<(String, bool, bool)>,
    pub like_seq: u64,
    pub like_seqs: std::collections::HashMap<String, u64>,
    pub jam: Option<JamInfo>,
    pub wave: Option<Vec<f32>>,
    wave_for: String,
    pub playlist_seq: u64,
    pub main_scroll: ScrollHandle,
    pub side_scroll: ScrollHandle,
    pub search: Option<Entity<crate::search::GlobalSearch>>,
    _events: Option<Task<()>>,
    lib_refresh: Option<Task<()>>,
}

impl Tarn {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut me = Self {
            view: View::Home,
            home: None,
            home_boot: true,
            home_anim: HomeAnim::Idle,
            home_anim_at: std::time::Instant::now(),
            splash: crate::splash::take(),
            home_apply_gen: 0,
            home_inflight: false,
            explore: None,
            search_q: String::new(),
            results: None,
            search_tab: SearchTab::Top,
            artist: None,
            collection: None,
            pl_privacy: None,
            genre: None,
            charts: None,
            releases: None,
            library: None,
            history: None,
            auth: AuthStatus::default(),
            settings: Settings::default(),
            player: PlayerState::default(),
            loading: false,
            page_load: 0,
            filter_q: String::new(),
            side_q: String::new(),
            liked_all: false,
            dl_tracks: vec![],
            local: Default::default(),
            exp: None,
            lib_loading: false,
            lib_partial: false,
            chip: None,
            likes: store::local_likes(),
            disliked_ids: store::disliked_ids(),
            recents: store::local_recents(),
            search_hist: store::search_history(),
            back_stack: vec![],
            fwd_stack: vec![],
            nav_lock: false,
            queue_on: false,
            lyrics_on: false,
            related_on: false,
            panel_focus: None,
            expanded: false,
            np_layer: false,
            np_show: true,
            vol_hud: None,
            vol_hud_gen: 0,
            vol_before_mute: 0.85,
            lyrics: None,
            lyrics_for: String::new(),
            lyrics_ok: false,
            lyrics_ready: false,
            whisper: None,
            voices: Default::default(),
            related: None,
            related_for: String::new(),
            ctx: None,
            menu: None,
            menu_kind: None,
            dialog: None,
            pui: Tarn::init_player_ui(cx),
            pop: Tarn::init_popovers(cx),
            dlg: Tarn::init_dialogs(cx),
            pnl: Tarn::init_panel(cx),
            np: Tarn::init_np(cx),
            set: crate::pages::settings::SetUi::new(cx),
            scrob: Default::default(),
            upd: Default::default(),
            win_w: 1240.,
            win_glass: None,
            main_hover: false,
            shelf_tracks_mode: false,
            rows: Default::default(),
            confirm_rm: None,
            lib_filter: None,
            page_filter: None,
            stats: Default::default(),
            smart: Default::default(),
            mixes: Default::default(),
            pal: Tarn::init_palette(cx),
            ly_tr: Default::default(),
            sing: Tarn::init_sing(cx),
            volpop: Default::default(),
            tv: Default::default(),
            fresh: crate::fresh::FreshUi::load(),
            ring: Default::default(),
            run: crate::run::RunUi::load(),
            hum: Default::default(),
            speech: crate::pages::settings::extras::SpeechUi::load(),
            mash: Default::default(),
            alarm: crate::alarm::AlarmUi::load(),
            votes: Default::default(),
            quiz: Default::default(),
            card: Default::default(),
            party: Default::default(),
            wr: Default::default(),
            tables: Default::default(),
            win_h: 820.,
            acct_menu: None,
            am_focus: false,
            focus: cx.focus_handle(),
            side_filter: None,
            off: Off::default(),
            toasts: vec![],
            toast_over: None,
            whisper_asked: None,
            toast_seq: 1,
            pending_rating: None,
            like_seq: 0,
            like_seqs: Default::default(),
            jam: None,
            wave: None,
            wave_for: String::new(),
            playlist_seq: 0,
            main_scroll: ScrollHandle::new(),
            side_scroll: ScrollHandle::new(),
            search: None,
            _events: None,
            lib_refresh: None,
        };
        let weak = cx.entity().downgrade();
        me.search = Some(cx.new(|cx| crate::search::GlobalSearch::new(weak, window, cx)));
        let sf = cx.new(|cx| crate::widgets::FilterBar::new(tr("Filter playlists"), true, window, cx));
        cx.subscribe(&sf, |this: &mut Self, _, ev: &crate::widgets::FilterEvent, cx| match ev {
            crate::widgets::FilterEvent::Changed(q) => {
                this.side_q = q.clone();
                cx.notify();
            }
        })
        .detach();
        me.side_filter = Some(sf);
        let lf = cx.new(|cx| {
            let mut f = crate::widgets::FilterBar::new(tr("Search your library  (Ctrl+F)"), false, window, cx);
            f.lib = true;
            f
        });
        cx.subscribe(&lf, |this: &mut Self, _, ev: &crate::widgets::FilterEvent, cx| match ev {
            crate::widgets::FilterEvent::Changed(q) => {
                this.filter_q = q.clone();
                cx.notify();
            }
        })
        .detach();
        me.lib_filter = Some(lf);
        let pf = cx.new(|cx| crate::widgets::FilterBar::new(tr("Search downloads  (Ctrl+F)"), false, window, cx));
        cx.subscribe(&pf, |this: &mut Self, _, ev: &crate::widgets::FilterEvent, cx| match ev {
            crate::widgets::FilterEvent::Changed(q) => {
                this.filter_q = q.clone();
                cx.notify();
            }
        })
        .detach();
        me.page_filter = Some(pf);
        me._events = Some(me.listen_events(cx));
        me.start_popovers(cx);
        me.start_alarm(cx);
        me.start_fresh(cx);
        // Tunes to learn: what is known half a minute in, and again later.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(30)).await;
            while this.update(cx, |this, cx| this.hum_learn(cx)).is_ok() {
                cx.background_executor().timer(Duration::from_secs(3 * 3600)).await;
            }
        })
        .detach();
        me.boot(cx);
        me.watch_party_code(cx);
        me.start_update_check(cx);
        me
    }

    // ---- backend calls ---------------------------------------------------------

    /// `invoke(cmd, args)` and hand the decoded answer to `f` on the UI thread.
    pub fn call<T: DeserializeOwned + 'static>(
        &self,
        cmd: &str,
        args: Value,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Self, Result<T, String>, &mut Context<Self>) + 'static,
    ) {
        let fut = cx.global::<Bridge>().get::<T>(cmd, args);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let r = fut.await;
            let _ = this.update(cx, |this, cx| {
                f(this, r, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Fire and forget; errors become a toast with `fallback` when given.
    pub fn send(&self, cmd: &str, args: Value, cx: &mut Context<Self>) {
        cx.global::<Bridge>().send(cmd, args);
    }

    pub fn send_or_fail(&self, cmd: &str, args: Value, fallback: &'static str, cx: &mut Context<Self>) {
        self.call::<Value>(cmd, args, cx, move |this, r, cx| {
            if let Err(e) = r {
                this.fail(&e, fallback, cx);
            }
        });
    }

    pub fn after(&self, ms: u64, cx: &mut Context<Self>, f: impl FnOnce(&mut Self, &mut Context<Self>) + 'static) {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(Duration::from_millis(ms)).await;
            let _ = this.update(cx, |this, cx| {
                f(this, cx);
                cx.notify();
            });
        })
        .detach();
    }

    // ---- toasts ----------------------------------------------------------------

    pub fn toast(&mut self, text: impl Into<String>, kind: ToastKind, hold_ms: u64, cx: &mut Context<Self>) -> u64 {
        let id = self.toast_seq;
        self.toast_seq += 1;
        if kind == ToastKind::Auth {
            self.toasts.retain(|t| t.kind != ToastKind::Auth);
        }
        self.toasts.push(Toast { id, kind, text: text.into(), song: None });
        if self.toasts.len() > 4 {
            let n = self.toasts.len() - 4;
            self.toasts.drain(0..n);
        }
        if kind != ToastKind::Auth && hold_ms > 0 {
            self.after(hold_ms, cx, move |this, _| this.dismiss_toast(id));
        }
        cx.notify();
        id
    }

    pub fn dismiss_toast(&mut self, id: u64) {
        self.toasts.retain(|t| t.id != id);
    }

    pub fn info(&mut self, text: impl Into<String>, hold: u64, cx: &mut Context<Self>) {
        self.toast(text, ToastKind::Info, hold, cx);
    }

    pub fn auth_prompt(&mut self, reason: &str, cx: &mut Context<Self>) {
        let text = match reason {
            "like" => "Sign in to like songs".to_string(),
            "dislike" => "Sign in to dislike songs".into(),
            "save" => "Sign in to save this to your library".into(),
            "playlist" => "Sign in to add songs to a playlist".into(),
            "subscribe" => "Sign in to subscribe".into(),
            "expired" => "Your session expired. Sign in again.".into(),
            "continue" => "Sign in to continue".into(),
            r if r.starts_with("Sign in") => r.to_string(),
            r => format!("Sign in to {r}"),
        };
        self.toast(text, ToastKind::Auth, 0, cx);
    }

    pub fn fail(&mut self, e: &str, fallback: &str, cx: &mut Context<Self>) {
        if is_auth_error(e) {
            self.auth_prompt("expired", cx);
            return;
        }
        let msg = friendly_error(e, fallback);
        self.toast(msg, ToastKind::Error, 4200, cx);
    }

    // ---- page loading flag -------------------------------------------------------

    fn begin_page_load(&mut self) -> u64 {
        self.loading = true;
        self.page_load += 1;
        self.page_load
    }

    fn end_page_load(&mut self, token: u64) {
        if token == self.page_load {
            self.loading = false;
        }
    }

    // ---- theme -------------------------------------------------------------------

    /// theme.ts: mode, accent (fixed or from the cover), glass, floating.
    pub fn apply_theme(&mut self, cx: &mut Context<Self>) {
        let mode = match self.settings.theme.as_str() {
            "light" => theme::Mode::Light,
            "oled" => theme::Mode::Oled,
            "system" => {
                if dark_light_is_light() {
                    theme::Mode::Light
                } else {
                    theme::Mode::Dark
                }
            }
            _ => theme::Mode::Dark,
        };
        let accent = self.party_accent().or_else(|| {
            self.settings
                .accent_color
                .as_deref()
                .and_then(theme::parse_hex)
                .or(self.player.accent)
        });
        let t = Theme::new(mode, accent, self.settings.transparency, self.settings.floating_ui);
        cx.set_global(t);
    }

    /// Spotify is the music source now (and signed in).
    pub fn on_spotify(&self) -> bool {
        self.auth.store.as_deref() == Some("spotify")
    }

    /// The song playing is Spotify's: Tarn's own sound tools don't reach it.
    pub fn spotify_song(&self) -> bool {
        self.player.track.as_ref().is_some_and(|t| tarn_lib::spotify::is_spotify(&t.id))
    }

    pub fn account_key(&self) -> String {
        if self.auth.signed_in {
            let name = self.auth.account.as_ref().map(|a| a.name.clone()).unwrap_or_else(|| "user".into());
            // A Spotify account's Home is kept apart from a YouTube one of the same name.
            if self.on_spotify() {
                return format!("spotify:{name}");
            }
            name
        } else {
            "anon".into()
        }
    }

    // ---- boot (onMount) -----------------------------------------------------------

    fn boot(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = store::load_side_panel() {
            self.apply_side_panel(&p);
        }
        self.call::<PlayerState>("get_state", json!({}), cx, |this, r, cx| {
            if let Ok(p) = r {
                this.set_player(p, cx);
            }
            this.boot2(cx);
        });
        self.call::<ExportStatus>("export_status", json!({}), cx, |this, r, _| {
            if let Ok(s) = r {
                this.exp = Some(s);
            }
        });
        self.whisper_refresh(cx);
        self.voices_refresh(cx);
    }

    fn boot2(&mut self, cx: &mut Context<Self>) {
        self.call::<NetState>("net_state", json!({}), cx, |this, r, cx| {
            if let Ok(n) = r {
                this.off.mode = n.mode;
                this.off.net_down = n.net_down;
                this.off.offline = n.offline;
            }
            this.refresh_offline(cx);
            this.call::<AuthStatus>("auth_status", json!({}), cx, |this, r, cx| {
                if let Ok(a) = r {
                    this.auth = a;
                }
                this.call::<Settings>("get_settings", json!({}), cx, |this, r, cx| {
                    if let Ok(s) = r {
                        this.settings = s;
                    }
                    crate::i18n::set_locale(crate::i18n::resolve(&this.settings.ui_language));
                    this.apply_theme(cx);
                    this.boot3(cx);
                });
            });
        });
    }

    fn boot3(&mut self, cx: &mut Context<Self>) {
        let acct = self.account_key();
        if self.auth.signed_in {
            store::remove(&home_cache_key("anon"));
        }
        self.call::<Option<Home>>("get_home_cached", json!({}), cx, move |this, r, cx| {
            if let Ok(Some(h)) = r {
                if !h.shelves.is_empty() {
                    this.home = Some(h);
                }
            }
            if this.home.is_none() {
                this.home = read_home_cache(&acct);
            }
            if let Some(h) = this.home.clone() {
                this.home_boot = false;
                write_home_cache(&h, &acct);
            }
            let after_lib = |this: &mut Self, cx: &mut Context<Self>| {
                if !this.auth.signed_in {
                    if let Some(t) = this.player.track.as_ref() {
                        if store::is_local_liked(&t.id) {
                            this.player.liked = true;
                        }
                    }
                }
                this.call::<Option<SavedSession>>("saved_session", json!({}), cx, |this, r, cx| {
                    if let Ok(Some(sess)) = r {
                        if let Some(q) = sess.search_q.clone().filter(|q| !q.is_empty()) {
                            this.set_search_q(&q, cx);
                        }
                        if let Some(v) = sess.view.and_then(|v| serde_json::from_value::<View>(v).ok()) {
                            let scroll = sess.scroll.unwrap_or(0.);
                            this.go_opts(v.clone(), true, scroll, cx);
                            if v == View::Search {
                                if let Some(q) = sess.search_q.filter(|q| !q.is_empty()) {
                                    this.run_search(Some(q), true, cx);
                                }
                            }
                        }
                    }
                    if this.view == View::Home {
                        this.load_home(None, cx);
                    }
                    if this.auth.signed_in {
                        this.load_library(None, None, cx);
                    } else {
                        this.poll_auth(0, cx);
                    }
                });
            };
            if this.auth.signed_in {
                this.call::<Option<Library>>("get_library_cached", json!({}), cx, move |this, r, cx| {
                    if let Ok(Some(l)) = r {
                        this.library = Some(l);
                        this.lib_partial = true;
                        this.lib_loading = false;
                    }
                    after_lib(this, cx);
                });
            } else {
                after_lib(this, cx);
            }
        });
    }

    fn poll_auth(&mut self, tries: u32, cx: &mut Context<Self>) {
        let delay = if tries == 0 { 400 } else { 500 };
        if cx.global::<Bridge>().is_fixture() {
            return;
        }
        self.after(delay, cx, move |this, cx| {
            this.call::<AuthStatus>("auth_status", json!({}), cx, move |this, r, cx| match r {
                Ok(a) if a.signed_in => {
                    this.auth = a;
                    this.call::<Option<Library>>("get_library_cached", json!({}), cx, |this, r, _| {
                        if let Ok(Some(l)) = r {
                            if this.library.is_none() {
                                this.library = Some(l);
                                this.lib_partial = true;
                                this.lib_loading = false;
                            }
                        }
                    });
                    this.load_library(Some(4), None, cx);
                    if this.home.is_none() {
                        this.load_home(None, cx);
                    }
                }
                _ => {
                    if tries + 1 < 20 {
                        this.poll_auth(tries + 1, cx);
                    }
                }
            });
        });
    }

    // ---- events (listen) -------------------------------------------------------------

    fn listen_events(&self, cx: &mut Context<Self>) -> Task<()> {
        let mut rx = cx.global::<Bridge>().events();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            use futures::StreamExt;
            while let Some((name, payload)) = rx.next().await {
                if this
                    .update(cx, |this, cx| {
                        this.on_event(&name, payload, cx);
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
    }

    fn on_event(&mut self, name: &str, payload: Value, cx: &mut Context<Self>) {
        match name {
            "player" => {
                if let Ok(mut next) = serde_json::from_value::<PlayerState>(payload) {
                    if next.queue_same {
                        next.queue = std::mem::take(&mut self.player.queue);
                    }
                    if let (Some((id, liked, disliked)), Some(t)) = (self.pending_rating.as_ref(), next.track.as_ref()) {
                        if &t.id == id {
                            next.liked = *liked;
                            next.disliked = *disliked;
                        }
                    } else if let Some(t) = next.track.as_ref() {
                        let id = t.id.clone();
                        if !next.liked && self.known_liked_id(&id) {
                            next.liked = true;
                            next.disliked = false;
                        }
                        if !next.liked && self.is_disliked(&id) {
                            next.disliked = true;
                        }
                    }
                    if let Some(e) = next.error.clone() {
                        if is_auth_error(&e) {
                            next.error = None;
                            self.auth_prompt("expired", cx);
                        } else {
                            next.error = Some(friendly_error(&e, "Can't play this track"));
                        }
                    }
                    self.set_player(next, cx);
                    cx.notify();
                }
            }
            "toast" => {
                if let Some(s) = payload.as_str().filter(|s| !s.is_empty()) {
                    self.info(tr(s), 3600, cx);
                }
            }
            "hotkey" | "tray" => match payload.as_str() {
                Some("show_window") => cx.defer(crate::desktop::hotkey_show),
                Some("like") if self.player.track.is_some() => self.toggle_like(cx),
                Some("dislike") if self.player.track.is_some() => self.toggle_dislike(cx),
                _ => {}
            },
            "jam-invite" => self.take_jam_invite(cx),
            "export" => {
                if let Ok(s) = serde_json::from_value::<ExportStatus>(payload) {
                    let was = self.exp.as_ref().is_some_and(|e| e.running);
                    if was && !s.running {
                        let n = s.done + s.skipped;
                        if s.failed > 0 {
                            let m = trf("Exported {n} songs as MP3, {f} failed", &[("n", &n.to_string()), ("f", &s.failed.to_string())]);
                            self.toast(m, ToastKind::Error, 6000, cx);
                        } else if n > 0 {
                            let m = trf(
                                "Exported {n} songs as MP3 to {dir}",
                                &[("n", &n.to_string()), ("dir", s.dir.as_deref().unwrap_or(""))],
                            );
                            self.info(m.clone(), 6000, cx);
                            self.ready(tr("The export is ready"), m, None, true, cx);
                        }
                    }
                    self.exp = Some(s);
                    cx.notify();
                }
            }
            "whisper" => {
                if let Ok(s) = serde_json::from_value::<tarn_lib::whisper::Status>(payload) {
                    self.on_whisper_event(s, cx);
                }
            }
            // Its account or its player changed state.
            "spotify" => cx.notify(),
            "tv" => {
                if let Ok(n) = serde_json::from_value(payload) {
                    self.on_tv(n, cx);
                }
            }
            "hum" => {
                if let Ok(s) = serde_json::from_value(payload) {
                    self.on_hum(s, cx);
                }
            }
            "speech" => {
                if let Ok(s) = serde_json::from_value(payload) {
                    self.speech.now = s;
                    cx.notify();
                }
            }
            "notice" => self.on_notice(payload, cx),
            "mashup" => {
                if let Ok(s) = serde_json::from_value(payload) {
                    self.on_mash(s, cx);
                }
            }
            "voices" => {
                if let Ok(s) = serde_json::from_value::<tarn_lib::separate::Status>(payload) {
                    self.voices = s;
                    cx.notify();
                }
            }
            "sang" => {
                if let Ok(f) = serde_json::from_value::<tarn_lib::sing::Finished>(payload) {
                    self.on_sang(f, cx);
                }
            }
            "auth" => self.on_auth_event(payload, cx),
            "home-partial" => {
                if self.chip.is_some() {
                    return;
                }
                if let Ok(h) = serde_json::from_value::<Home>(payload) {
                    if h.shelves.is_empty() || !is_home_upgrade(&h, self.home.as_ref()) || home_is_spotify(&h) != self.on_spotify() {
                        return;
                    }
                    let ok = home_feed_ok(Some(&h));
                    self.home = Some(h.clone());
                    self.home_boot = false;
                    if self.view == View::Home {
                        self.loading = false;
                    }
                    if ok {
                        write_home_cache(&h, &self.account_key());
                    }
                    cx.notify();
                }
            }
            // The folders were scanned, or a scan moved on.
            "local" => {
                if self.view == View::Local {
                    self.load_local();
                    cx.notify();
                }
            }
            "offline" => {
                self.after(250, cx, |this, cx| this.refresh_offline(cx));
            }
            "net" => {
                if let Ok(n) = serde_json::from_value::<NetState>(payload) {
                    let was = self.off.offline;
                    self.off.mode = n.mode;
                    self.off.net_down = n.net_down;
                    self.off.offline = n.offline;
                    self.refresh_offline(cx);
                    let offline = self.off.offline;
                    if offline && !was {
                        let m = if self.off.mode {
                            tr("Offline mode: only downloaded songs play")
                        } else {
                            tr("You're offline. Downloaded music still plays")
                        };
                        self.info(m, 4200, cx);
                        if self.view.online_only() {
                            self.go_opts(View::Downloads, true, 0., cx);
                        }
                    } else if !offline && was {
                        self.info(tr("Back online"), 2500, cx);
                        if self.auth.signed_in {
                            self.load_library(Some(1), None, cx);
                        }
                        if self.view == View::Home {
                            self.load_home(None, cx);
                        }
                    }
                    cx.notify();
                }
            }
            "tray-mini" => {
                crate::mini::open_mini(cx);
            }
            _ => {}
        }
    }

    fn on_auth_event(&mut self, payload: Value, cx: &mut Context<Self>) {
        // The backend could not renew the session: YouTube answers as
        // signed out, so the library would just look empty. Ask for a new
        // sign-in instead.
        if payload.get("expired").and_then(|b| b.as_bool()) == Some(true) {
            self.auth_prompt("expired", cx);
            return;
        }
        if payload.get("error").and_then(|e| e.as_str()).is_some_and(|e| !e.is_empty()) {
            self.toast(
                tr("Sign-in didn't work: YouTube Music still sees you as signed out. Close the sign-in window and try again; if it keeps failing, send the diagnostics."),
                ToastKind::Error,
                9000,
                cx,
            );
        }
        self.call::<AuthStatus>("auth_status", json!({}), cx, |this, r, cx| {
            let Ok(a) = r else { return };
            let was = this.auth.signed_in;
            let was_name = this.auth.account.as_ref().map(|a| a.name.clone());
            let was_spotify = this.on_spotify();
            this.auth = a.clone();
            if this.on_spotify() != was_spotify {
                // YouTube Music <-> Spotify: nothing from the other source
                // stays on screen. Paint this source's last Home at once.
                this.home = read_home_cache(&this.account_key());
                this.home_boot = this.home.is_none();
                this.home_inflight = false;
                this.chip = None;
                this.explore = None;
                this.library = None;
                if a.signed_in {
                    this.load_library(Some(4), Some(0), cx);
                }
                // Pages of the other source too, search results included.
                if matches!(this.view, View::Search | View::Explore | View::Charts | View::NewReleases | View::History | View::Artist { .. } | View::Album { .. } | View::Playlist { .. } | View::Genre { .. }) {
                    this.set_search_q("", cx);
                    this.go(View::Home, cx);
                }
                this.load_home(None, cx);
                cx.notify();
                return;
            }
            if a.signed_in != was {
                this.explore = None;
                if !a.signed_in {
                    clear_home_caches();
                    this.send("clear_home_cache", json!({}), cx);
                    this.home = None;
                    this.home_boot = true;
                } else {
                    store::remove(&home_cache_key("anon"));
                    let acct = this.account_key();
                    if this.home.as_ref().is_none_or(|h| h.shelves.is_empty()) {
                        if let Some(h) = read_home_cache(&acct) {
                            this.home = Some(h);
                            this.home_boot = false;
                        }
                    }
                }
            } else if a.signed_in
                && was_name.is_some()
                && a.account.as_ref().is_some_and(|x| Some(&x.name) != was_name.as_ref())
            {
                clear_home_caches();
                this.send("clear_home_cache", json!({}), cx);
                this.home = None;
                this.home_boot = true;
            }
            if a.signed_in {
                // Signed in with a live account again: an old "session
                // expired" prompt no longer applies.
                if a.account.is_some() {
                    this.toasts.retain(|t| t.kind != ToastKind::Auth);
                }
                this.load_library(Some(if was { 2 } else { 4 }), None, cx);
                this.load_home(None, cx);
                if this.view == View::Explore {
                    this.load_explore(cx);
                }
            } else if was {
                this.library = None;
                this.load_home(None, cx);
            }
        });
    }

    pub fn refresh_offline(&mut self, cx: &mut Context<Self>) {
        self.call::<OfflineStatus>("offline_status", json!({}), cx, |this, r, _| {
            if let Ok(s) = r {
                this.off.downloaded = s.downloaded.iter().cloned().collect();
                this.off.playable = s.downloaded.iter().chain(s.cached.iter()).cloned().collect();
                this.off.status = Some(s);
            }
        });
    }

    pub fn set_player(&mut self, p: PlayerState, cx: &mut Context<Self>) {
        let accent_changed = p.accent != self.player.accent;
        let track_changed = p.track.as_ref().map(|t| &t.id) != self.player.track.as_ref().map(|t| &t.id);
        if p.position != self.player.position || p.playing != self.player.playing || track_changed {
            let (pos, playing) = (p.position, p.playing);
            self.ly_clock((pos - self.tv_lag()).max(0.), playing);
        }
        if p.queue.len() != self.player.queue.len() || p.queue.iter().zip(&self.player.queue).any(|(a, b)| a.id != b.id) {
            // Backend caught up: fall back to the authoritative list.
            if self.pnl.drag.is_none() {
                self.pnl.local = None;
            }
        }
        self.player = p;
        {
            let b = cx.global::<crate::bridge::Bridge>().clone();
            self.scrob.update(self.player.track.as_ref(), self.player.position, self.player.duration, self.player.playing, &b);
        }
        if accent_changed && self.settings.accent_color.is_none() {
            self.apply_theme(cx);
        }
        if track_changed {
            self.on_track_change(cx);
        }
        self.saved_track_changed(cx);
        self.sleep_check(cx);
    }

    /// Effects keyed on the current track (lyrics/related panels, waveform).
    fn on_track_change(&mut self, cx: &mut Context<Self>) {
        self.refresh_wave(cx);
        self.panel_track_changed(cx);
    }

    /// The waveform `$effect` (track id and the setting).
    pub fn refresh_wave(&mut self, cx: &mut Context<Self>) {
        let id = self.player.track.as_ref().map(|t| t.id.clone()).unwrap_or_default();
        if self.settings.seek_waveform && !id.is_empty() && id != self.wave_for {
            self.wave_for = id.clone();
            self.wave = None;
            let want = id.clone();
            self.call::<Option<Vec<f32>>>("track_wave", json!({ "id": id }), cx, move |this, r, _| {
                if this.wave_for == want {
                    this.wave = r.ok().flatten();
                }
            });
        } else if !self.settings.seek_waveform {
            self.wave = None;
            self.wave_for.clear();
        }
    }

    // ---- navigation ------------------------------------------------------------------

    fn view_key(&self, v: &View) -> String {
        let mut s = serde_json::to_string(v).unwrap_or_default();
        if *v == View::Search {
            s.push_str("::");
            s.push_str(&self.search_q);
        }
        s
    }

    fn snapshot(&self) -> HistEntry {
        HistEntry {
            view: self.view.clone(),
            scroll: -f32::from(self.main_scroll.offset().y),
            search_q: self.search_q.clone(),
            results: self.results.clone(),
            search_tab: self.search_tab,
        }
    }

    pub fn remember_ui(&self, cx: &mut Context<Self>) {
        let ui = json!({
            "view": self.view,
            "search_q": if self.search_q.is_empty() { Value::Null } else { json!(self.search_q) },
            "scroll": -f32::from(self.main_scroll.offset().y),
        });
        self.send("remember_ui", json!({ "ui": ui }), cx);
    }

    fn fill_view(&mut self, cx: &mut Context<Self>) {
        self.ctx = None;
        match self.view.clone() {
            View::Home if self.home.is_none() => self.load_home(None, cx),
            View::Explore if self.explore.is_none() => self.load_explore(cx),
            View::Library => self.load_library(None, Some(0), cx),
            View::Artist { artist_id } => self.load_artist(artist_id, cx),
            View::Album { album_id } => self.load_album(album_id, cx),
            View::Playlist { playlist_id } => self.load_playlist(playlist_id, cx),
            View::Genre { genre_id, .. } => self.load_genre(genre_id, cx),
            View::Charts => self.load_charts(cx),
            View::NewReleases => self.load_releases(cx),
            View::History => self.load_history(cx),
            View::Downloads => self.load_downloads(cx),
            View::Local => self.load_local(),
            View::Stats => self.open_stats(cx),
            View::Smart => self.open_smart(cx),
            _ => {}
        }
    }

    pub fn go(&mut self, v: View, cx: &mut Context<Self>) {
        self.go_opts(v, false, 0., cx);
    }

    pub fn go_opts(&mut self, mut v: View, replace: bool, scroll: f32, cx: &mut Context<Self>) {
        if self.off.offline {
            if v.online_only() {
                v = View::Downloads;
            } else if matches!(v, View::Artist { .. }) {
                self.info(tr("Artist pages need a connection"), 2600, cx);
                return;
            }
        }
        if !replace && (self.expanded || self.np_layer) {
            self.close_expanded(cx);
        }
        if !replace && !self.nav_lock && self.view_key(&v) != self.view_key(&self.view) {
            let snap = self.snapshot();
            self.back_stack.push(snap);
            self.fwd_stack.clear();
        }
        if self.view != v {
            self.filter_q.clear();
            for f in [self.lib_filter.clone(), self.page_filter.clone()].into_iter().flatten() {
                f.update(cx, |f, cx| f.clear(cx));
            }
            self.confirm_rm = None;
            self.liked_all = false;
        }
        self.view = v;
        self.ctx = None;
        self.fill_view(cx);
        self.scroll_main_to(scroll, cx);
        self.remember_ui(cx);
        cx.notify();
    }

    fn scroll_main_to(&mut self, top: f32, cx: &mut Context<Self>) {
        self.main_scroll.set_offset(gpui::point(gpui::px(0.), gpui::px(-top)));
        // Content height may not be known yet (page still loading): retry
        // after the next layout like the webview's requestAnimationFrame.
        if top > 0. {
            self.after(60, cx, move |this, _| {
                this.main_scroll.set_offset(gpui::point(gpui::px(0.), gpui::px(-top)));
            });
        }
    }

    fn apply_entry(&mut self, e: HistEntry, cx: &mut Context<Self>) {
        self.nav_lock = true;
        self.view = e.view;
        self.set_search_q(&e.search_q, cx);
        self.results = e.results;
        self.search_tab = e.search_tab;
        self.filter_q.clear();
        self.fill_view(cx);
        let top = e.scroll;
        self.scroll_main_to(top, cx);
        self.nav_lock = false;
        self.remember_ui(cx);
        cx.notify();
    }

    pub fn go_back(&mut self, cx: &mut Context<Self>) {
        let Some(prev) = self.back_stack.pop() else { return };
        let snap = self.snapshot();
        self.fwd_stack.push(snap);
        self.apply_entry(prev, cx);
    }

    pub fn go_fwd(&mut self, cx: &mut Context<Self>) {
        let Some(next) = self.fwd_stack.pop() else { return };
        let snap = self.snapshot();
        self.back_stack.push(snap);
        self.apply_entry(next, cx);
    }

    pub fn go_home(&mut self, cx: &mut Context<Self>) {
        self.chip = None;
        self.go(View::Home, cx);
        if self.home.is_none() {
            if let Some(h) = read_home_cache(&self.account_key()) {
                self.home = Some(h);
                self.home_boot = false;
            }
        }
        self.load_home(None, cx);
    }

    pub fn need_account(&mut self, reason: &str, cx: &mut Context<Self>) -> bool {
        if self.auth.signed_in {
            return false;
        }
        self.auth_prompt(reason, cx);
        true
    }

    pub fn set_search_q(&mut self, q: &str, cx: &mut Context<Self>) {
        self.search_q = q.to_string();
        if let Some(s) = self.search.clone() {
            let q = q.to_string();
            cx.defer(move |cx| {
                s.update(cx, |s, cx| s.set_value(&q, cx));
            });
        }
    }

    // ---- loaders -----------------------------------------------------------------------

    pub fn load_home(&mut self, params: Option<String>, cx: &mut Context<Self>) {
        if params.is_none() {
            if self.home_inflight {
                return;
            }
            self.home_inflight = true;
        }
        if self.off.offline {
            self.loading = false;
            self.home_boot = false;
            self.home_inflight = false;
            if self.view == View::Home {
                self.go_opts(View::Downloads, true, 0., cx);
            }
            return;
        }
        let quiet = params.is_none() && self.home.is_some();
        let token = if quiet { None } else { Some(self.begin_page_load()) };
        let with_params = params.is_some();
        let spotify = self.on_spotify();
        self.call::<Home>("get_home", json!({ "params": params }), cx, move |this, r, cx| {
            if this.on_spotify() != spotify {
                // Asked before a source switch: the switch loads its own.
                if let Some(t) = token {
                    this.end_page_load(t);
                }
                return;
            }
            if !with_params {
                this.home_inflight = false;
            }
            match r {
                Ok(h) => {
                    let before = this.home.clone();
                    let upgrade = is_home_upgrade(&h, before.as_ref());
                    let ok = home_feed_ok(Some(&h));
                    this.apply_home(h.clone(), quiet && before.is_some(), cx);
                    if !with_params && ok && upgrade {
                        write_home_cache(&h, &this.account_key());
                    }
                }
                Err(e) => {
                    if this.home.is_none() {
                        this.fail(&e, "Couldn't load Home", cx);
                    }
                }
            }
            if let Some(t) = token {
                this.end_page_load(t);
            }
            this.home_boot = false;
        });
    }

    fn apply_home(&mut self, h: Home, animate: bool, cx: &mut Context<Self>) {
        self.home_apply_gen += 1;
        let gen = self.home_apply_gen;
        let prev = self.home.clone();
        if let Some(p) = prev.as_ref() {
            if !is_home_upgrade(&h, Some(p)) {
                self.home_anim = HomeAnim::Idle;
                return;
            }
        }
        let changed = prev.as_ref().is_some_and(|p| home_fingerprint(p) != home_fingerprint(&h));
        if animate && changed {
            self.set_home_anim(HomeAnim::Out);
            self.after(220, cx, move |this, cx| {
                if gen != this.home_apply_gen {
                    return;
                }
                this.home = Some(h);
                this.set_home_anim(HomeAnim::In);
                this.after(520, cx, move |this, _| {
                    if gen == this.home_apply_gen {
                        this.set_home_anim(HomeAnim::Idle);
                    }
                });
            });
            return;
        }
        let first = prev.is_none();
        self.home = Some(h);
        self.set_home_anim(if first { HomeAnim::In } else { HomeAnim::Idle });
        if first {
            self.after(520, cx, move |this, _| {
                if gen == this.home_apply_gen {
                    this.set_home_anim(HomeAnim::Idle);
                }
            });
        }
    }

    fn set_home_anim(&mut self, a: HomeAnim) {
        self.home_anim = a;
        self.home_anim_at = std::time::Instant::now();
    }

    pub fn clear_home_feed_cache(&mut self, cx: &mut Context<Self>) {
        clear_home_caches();
        self.send("clear_home_cache", json!({}), cx);
        self.home = None;
        self.home_anim = HomeAnim::Idle;
        self.home_boot = true;
        self.info(tr("Home feed cache cleared"), 2500, cx);
        if self.view == View::Home && !self.off.offline {
            self.load_home(None, cx);
        } else {
            self.home_boot = false;
        }
    }

    pub fn load_explore(&mut self, cx: &mut Context<Self>) {
        if self.off.offline {
            return;
        }
        let token = self.begin_page_load();
        self.call::<Explore>("get_explore", json!({}), cx, move |this, r, cx| {
            match r {
                Ok(e) => this.explore = Some(e),
                Err(e) => this.fail(&e, "Couldn't load Explore", cx),
            }
            this.end_page_load(token);
        });
    }

    pub fn load_artist(&mut self, id: String, cx: &mut Context<Self>) {
        let token = self.begin_page_load();
        self.artist = None;
        self.call::<ArtistPage>("get_artist", json!({ "id": id }), cx, move |this, r, cx| {
            match r {
                Ok(a) => this.artist = Some(a),
                Err(e) => this.fail(&e, "Couldn't load this artist", cx),
            }
            this.end_page_load(token);
        });
    }

    /// Playlist/album with a downloaded copy as the offline (or failure) fallback.
    pub fn open_collection(
        &mut self,
        kind: &'static str,
        id: String,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Self, Result<Collection, String>, &mut Context<Self>) + 'static,
    ) {
        if crate::mixes::is_mix(&id) {
            return self.open_mix(id, cx, f);
        }
        let offline = self.off.offline;
        let id2 = id.clone();
        let local = move |this: &mut Self, err: String, cx: &mut Context<Self>, f: Box<dyn FnOnce(&mut Self, Result<Collection, String>, &mut Context<Self>)>| {
            this.call::<Option<Collection>>("offline_collection", json!({ "id": id2 }), cx, move |this, r, cx| {
                match r.ok().flatten() {
                    Some(c) => f(this, Ok(c), cx),
                    None => f(this, Err(err), cx),
                }
            });
        };
        if offline {
            local(self, "Not downloaded. Available when you're back online".into(), cx, Box::new(f));
            return;
        }
        let cmd = if kind == "album" { "get_album" } else { "get_playlist" };
        self.call::<Collection>(cmd, json!({ "id": id }), cx, move |this, r, cx| match r {
            Ok(c) => f(this, Ok(c), cx),
            Err(e) => local(this, e, cx, Box::new(f)),
        });
    }

    pub fn load_album(&mut self, id: String, cx: &mut Context<Self>) {
        self.playlist_seq += 1;
        let token = self.begin_page_load();
        self.collection = None;
        self.open_collection("album", id, cx, move |this, r, cx| {
            match r {
                Ok(c) => this.collection = Some(c),
                Err(e) => this.fail(&e, "Couldn't load this album", cx),
            }
            this.end_page_load(token);
        });
    }

    pub fn load_playlist(&mut self, id: String, cx: &mut Context<Self>) {
        if id.starts_with("pending:") {
            self.collection = None;
            return;
        }
        self.playlist_seq += 1;
        let seq = self.playlist_seq;
        self.load_privacy(&id, seq, cx);
        let token = self.begin_page_load();
        self.collection = None;
        // Made here every day: nothing to fetch, nothing to remember.
        let is_mix = crate::mixes::is_mix(&id);
        let is_liked = id == "LM" || id == "VLLM";
        if is_liked && self.library.as_ref().is_some_and(|l| !l.liked.is_empty()) {
            let all = &self.library.as_ref().unwrap().liked;
            self.collection = Some(Collection {
                kind: "playlist".into(),
                id: "LM".into(),
                playlist_id: Some("LM".into()),
                name: if self.on_spotify() { "Liked Songs" } else { "Liked Music" }.into(),
                cover: all.first().and_then(|t| t.cover.clone()),
                track_count: Some(all.len() as u64),
                tracks: all.iter().take(100).cloned().collect(),
                owned: true,
                saved: true,
                ..Default::default()
            });
            self.end_page_load(token);
        } else if !is_liked && !is_mix {
            if let Some(c) = pl_cached(&id) {
                self.collection = Some(c);
                self.end_page_load(token);
            } else if !self.off.offline {
                self.call::<Collection>("get_playlist_head", json!({ "id": id }), cx, move |this, r, _| {
                    if seq != this.playlist_seq {
                        return;
                    }
                    if let Ok(c) = r {
                        if this.collection.is_none() {
                            this.collection = Some(c);
                            this.end_page_load(token);
                        }
                    }
                });
            }
        }
        let id2 = id.clone();
        self.open_collection("playlist", id, cx, move |this, r, cx| {
            if seq != this.playlist_seq {
                return;
            }
            match r {
                Ok(c) => {
                    if !is_liked && !is_mix {
                        pl_remember(&id2, &c);
                    }
                    this.collection = Some(c);
                }
                Err(e) => {
                    if this.collection.is_none() {
                        this.fail(&e, "Couldn't load this playlist", cx);
                    }
                }
            }
            this.end_page_load(token);
        });
    }

    pub fn load_genre(&mut self, id: String, cx: &mut Context<Self>) {
        let token = self.begin_page_load();
        self.genre = None;
        self.call::<GenrePage>("get_genre", json!({ "id": id }), cx, move |this, r, cx| {
            match r {
                Ok(g) => this.genre = Some(g),
                Err(e) => this.fail(&e, "Couldn't load this page", cx),
            }
            this.end_page_load(token);
        });
    }

    pub fn load_charts(&mut self, cx: &mut Context<Self>) {
        let token = self.begin_page_load();
        self.call::<Home>("get_charts", json!({}), cx, move |this, r, cx| {
            match r {
                Ok(h) => this.charts = Some(h),
                Err(e) => this.fail(&e, "Couldn't load charts", cx),
            }
            this.end_page_load(token);
        });
    }

    pub fn load_releases(&mut self, cx: &mut Context<Self>) {
        let token = self.begin_page_load();
        self.call::<Home>("get_new_releases", json!({}), cx, move |this, r, cx| {
            match r {
                Ok(h) => this.releases = Some(h),
                Err(e) => this.fail(&e, "Couldn't load new releases", cx),
            }
            this.end_page_load(token);
        });
    }

    pub fn load_history(&mut self, cx: &mut Context<Self>) {
        let token = self.begin_page_load();
        if self.off.offline {
            self.history = Some(vec![]);
            self.end_page_load(token);
            return;
        }
        self.call::<Vec<Track>>("get_history", json!({}), cx, move |this, r, cx| {
            match r {
                Ok(h) => this.history = Some(h),
                Err(e) => {
                    this.fail(&e, "Couldn't load history", cx);
                    this.history = Some(vec![]);
                }
            }
            this.end_page_load(token);
        });
    }

    pub fn load_downloads(&mut self, cx: &mut Context<Self>) {
        self.call::<Vec<Track>>("offline_tracks", json!({}), cx, |this, r, _| {
            if let Ok(t) = r {
                this.dl_tracks = t;
            }
        });
        self.refresh_offline(cx);
    }

    pub fn load_library(&mut self, retries: Option<u32>, defer_ms: Option<u64>, cx: &mut Context<Self>) {
        if !self.auth.signed_in {
            self.lib_loading = false;
            return;
        }
        if self.library.is_none() {
            self.lib_loading = true;
        }
        if self.off.offline {
            if self.library.is_none() {
                self.call::<Option<Library>>("get_library_cached", json!({}), cx, |this, r, _| {
                    this.library = r.ok().flatten();
                });
            }
            self.lib_loading = false;
            self.lib_partial = false;
            return;
        }
        let cached_ok = self
            .library
            .as_ref()
            .is_some_and(|l| l.liked.len() >= 20 || l.playlists.len() >= 3);
        let defer = defer_ms.unwrap_or(if cached_ok { 2500 } else { 0 });
        let retries = retries.unwrap_or(3);
        if self.library.is_none() {
            let spotify = self.on_spotify();
            self.call::<Library>("get_library_lite", json!({}), cx, move |this, r, _| {
                if let Ok(lite) = r {
                    if this.library.is_none()
                        && this.on_spotify() == spotify
                        && lite.signed_in
                        && (!lite.playlists.is_empty() || !lite.artists.is_empty() || !lite.albums.is_empty())
                    {
                        this.library = Some(lite);
                        this.lib_partial = true;
                    }
                }
            });
        }
        self.lib_refresh = None;
        if defer > 0 {
            self.lib_loading = false;
            self.lib_partial = true;
            self.lib_refresh = Some(cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                cx.background_executor().timer(Duration::from_millis(defer)).await;
                let _ = this.update(cx, |this, cx| this.library_full(retries, 0, cx));
            }));
            return;
        }
        self.library_full(retries, 0, cx);
    }

    fn library_full(&mut self, retries: u32, attempt: u32, cx: &mut Context<Self>) {
        let spotify = self.on_spotify();
        self.call::<Library>("get_library", json!({}), cx, move |this, r, cx| match r {
            // Asked before a source switch: the switch loads its own.
            _ if this.on_spotify() != spotify => {}
            Ok(l) => {
                let empty = l.playlists.is_empty() && l.liked.is_empty() && l.albums.is_empty() && l.artists.is_empty();
                // Signed out here while auth says signed in: the session's
                // cookies are not applied yet. That can take a few seconds.
                let not_ready = !l.signed_in && this.auth.signed_in;
                let max = if not_ready { retries.max(10) } else { retries };
                if (empty || not_ready) && attempt < max && this.auth.signed_in {
                    let wait = (350 + attempt as u64 * 250).min(1500);
                    this.after(wait, cx, move |this, cx| this.library_full(retries, attempt + 1, cx));
                    return;
                }
                if not_ready && this.library.as_ref().is_some_and(|o| o.signed_in) {
                    this.lib_loading = false;
                    this.lib_partial = false;
                    return;
                }
                let mut l = l;
                let had = this.library.as_ref().map(|o| o.playlists.clone()).unwrap_or_default();
                if l.playlists.is_empty() && !had.is_empty() {
                    // A failed playlists request comes back as an empty list:
                    // keep the sidebar as it was and ask again.
                    l.playlists = had;
                    if attempt < retries {
                        this.after(1500 + attempt as u64 * 1000, cx, move |this, cx| this.library_full(retries, attempt + 1, cx));
                    }
                }
                this.library = Some(this.with_pending(l));
                if let Some(id) = this.player.track.as_ref().map(|t| t.id.clone()) {
                    if this.known_liked_id(&id) {
                        this.player.liked = true;
                        this.player.disliked = false;
                    }
                }
                this.lib_loading = false;
                this.lib_partial = false;
            }
            Err(e) => {
                this.fail(&e, "Couldn't load your library", cx);
                if this.library.is_none() {
                    this.library = Some(Library {
                        signed_in: this.auth.signed_in,
                        mock: this.auth.mock,
                        account: this.auth.account.clone(),
                        ..Default::default()
                    });
                }
                this.lib_loading = false;
                this.lib_partial = false;
            }
        });
    }

    pub fn run_search(&mut self, q: Option<String>, replace: bool, cx: &mut Context<Self>) {
        let qq = q.unwrap_or_else(|| self.search_q.clone()).trim().to_string();
        if qq.is_empty() {
            return;
        }
        self.set_search_q(&qq, cx);
        self.search_hist = store::record_search(&qq);
        self.results = None;
        let token = self.begin_page_load();
        if self.view != View::Search {
            self.go_opts(View::Search, replace, 0., cx);
        } else {
            self.remember_ui(cx);
        }
        self.call::<SearchResults>("search_all", json!({ "query": qq }), cx, move |this, r, cx| {
            match r {
                Ok(res) => {
                    this.results = Some(res);
                    this.search_tab = SearchTab::Top;
                }
                Err(e) => this.fail(&e, "Couldn't search", cx),
            }
            this.end_page_load(token);
        });
    }

    pub fn note_search(&mut self, q: &str) {
        self.search_hist = store::record_search(q);
    }

    pub fn drop_search_hist(&mut self, q: &str) {
        self.search_hist = store::remove_search(q);
    }

    // ---- likes -------------------------------------------------------------------------

    pub fn is_disliked(&self, id: &str) -> bool {
        self.disliked_ids.iter().any(|x| x == id)
    }

    pub fn set_disliked(&mut self, id: &str, on: bool) {
        let has = self.is_disliked(id);
        if on == has {
            return;
        }
        if on {
            self.disliked_ids.push(id.to_string());
            let n = self.disliked_ids.len();
            if n > 2000 {
                self.disliked_ids.drain(0..n - 2000);
            }
        } else {
            self.disliked_ids.retain(|x| x != id);
        }
        store::set_disliked_ids(&self.disliked_ids);
    }

    pub fn known_liked_id(&self, id: &str) -> bool {
        if id.is_empty() {
            return false;
        }
        if store::is_local_liked(id) {
            return true;
        }
        self.library.as_ref().is_some_and(|l| l.liked.iter().any(|t| t.id == id))
    }

    pub fn track_is_liked(&self, t: &Track) -> bool {
        if self.player.track.as_ref().is_some_and(|p| p.id == t.id) {
            return self.player.liked;
        }
        self.known_liked_id(&t.id)
    }

    // ---- panels ----------------------------------------------------------------------

    pub fn side_panel_on(&self) -> bool {
        self.queue_on || self.lyrics_on || self.related_on
    }

    pub fn side_panel_view(&self) -> Option<&'static str> {
        match self.panel_focus {
            Some("queue") if self.queue_on => return Some("queue"),
            Some("lyrics") if self.lyrics_on => return Some("lyrics"),
            Some("related") if self.related_on => return Some("related"),
            _ => {}
        }
        if self.related_on {
            Some("related")
        } else if self.lyrics_on {
            Some("lyrics")
        } else if self.queue_on {
            Some("queue")
        } else {
            None
        }
    }

    pub fn apply_side_panel(&mut self, tab: &str) {
        self.queue_on = tab == "queue";
        self.lyrics_on = tab == "lyrics";
        self.related_on = tab == "related";
        self.panel_focus = match tab {
            "queue" => Some("queue"),
            "lyrics" => Some("lyrics"),
            "related" => Some("related"),
            _ => None,
        };
    }

    pub fn close_panels(&mut self, cx: &mut Context<Self>) {
        self.queue_on = false;
        self.lyrics_on = false;
        self.related_on = false;
        self.panel_focus = None;
        store::save_side_panel(None);
        cx.notify();
    }

    /// openPanel: player chrome toggles. Side panel: exclusive tabs; fullscreen:
    /// queue and lyrics can both stay open.
    pub fn open_panel(&mut self, tab: &'static str, cx: &mut Context<Self>) {
        if tab == "lyrics" && self.lyrics_dis() && !self.lyrics_on {
            return;
        }
        if self.expanded {
            match tab {
                "queue" => {
                    self.queue_on = !self.queue_on;
                    if self.queue_on {
                        self.panel_focus = Some("queue");
                    }
                }
                "lyrics" => {
                    self.lyrics_on = !self.lyrics_on;
                    if self.lyrics_on {
                        self.panel_focus = Some("lyrics");
                    }
                }
                _ => {
                    self.related_on = !self.related_on;
                    if self.related_on {
                        self.queue_on = false;
                        self.lyrics_on = false;
                        self.panel_focus = Some("related");
                    } else {
                        self.panel_focus = if self.queue_on { Some("queue") } else if self.lyrics_on { Some("lyrics") } else { None };
                    }
                }
            }
            let any = self.side_panel_on();
            let save = if tab == "related" { self.panel_focus } else if any { self.panel_focus.or(Some(tab)) } else { None };
            store::save_side_panel(save);
        } else {
            let on = match tab {
                "queue" => self.queue_on,
                "lyrics" => self.lyrics_on,
                _ => self.related_on,
            };
            let next = if on { "" } else { tab };
            self.apply_side_panel(next);
            store::save_side_panel(if on { None } else { Some(tab) });
        }
        self.panel_track_changed(cx);
        cx.notify();
    }

    /// Lyrics for every track (the Lyrics tab's disabled state needs them);
    /// related only while its panel is open.
    pub fn panel_track_changed(&mut self, cx: &mut Context<Self>) {
        let id = self.player.track.as_ref().map(|t| t.id.clone()).unwrap_or_default();
        if id.is_empty() {
            // Keep the panel mode across brief track gaps (next/crossfade).
            self.lyrics = None;
            self.lyrics_for.clear();
            self.lyrics_ok = false;
            self.lyrics_ready = false;
            self.related = None;
            self.related_for.clear();
            return;
        }
        if self.lyrics_for != id {
            self.lyrics_for = id.clone();
            self.lyrics = None;
            self.lyrics_ok = false;
            self.lyrics_ready = false;
            let want = id.clone();
            let fail = |this: &mut Self| {
                this.lyrics = Some(Lyrics::default());
                this.lyrics_ok = false;
                this.lyrics_ready = true;
            };
            if self.off.offline {
                fail(self);
            } else {
                self.call::<Lyrics>("get_lyrics", json!({ "id": id }), cx, move |this, r, cx| {
                    if this.lyrics_for != want {
                        return;
                    }
                    match r {
                        Ok(l) => {
                            this.lyrics_ok = !l.lines.is_empty();
                            this.lyrics = Some(l);
                            this.lyrics_ready = true;
                            this.whisper_auto(cx);
                        }
                        Err(_) => fail(this),
                    }
                });
            }
        }
        if self.related_on && self.related_for != id {
            self.related_for = id.clone();
            self.related = None;
            if self.off.offline {
                self.related = Some(Related::default());
            } else {
                let want = id.clone();
                self.call::<Related>("get_related", json!({ "id": id }), cx, move |this, r, _| {
                    if this.related_for == want {
                        this.related = Some(match r {
                            Ok(mut r) => {
                                r.tracks = crate::actions::dedupe_tracks(&r.tracks);
                                r.versions = crate::actions::dedupe_tracks(&r.versions);
                                r
                            }
                            Err(_) => Related::default(),
                        });
                    }
                });
            }
        }
    }

    // ---- expanded now playing ----------------------------------------------------------

    pub fn open_expanded(&mut self, cx: &mut Context<Self>) {
        if self.player.track.is_none() {
            return;
        }
        self.expanded = true;
        self.np_layer = true;
        self.np_show = true;
        self.np_opened(cx);
        self.panel_track_changed(cx);
        cx.notify();
    }

    pub fn close_expanded(&mut self, cx: &mut Context<Self>) {
        if !self.expanded {
            return;
        }
        self.expanded = false;
        self.np_closed(cx);
        cx.notify();
    }

    pub fn toggle_expanded(&mut self, cx: &mut Context<Self>) {
        if self.expanded {
            self.close_expanded(cx);
        } else {
            self.open_expanded(cx);
        }
    }

    // ---- misc ----------------------------------------------------------------------------

    pub fn load_privacy(&mut self, id: &str, seq: u64, cx: &mut Context<Self>) {
        self.load_privacy_real(id, seq, cx);
    }

    pub fn show_vol_hud(&mut self, v: f32, cx: &mut Context<Self>) {
        self.vol_hud = Some((v * 100.).round() as u32);
        self.vol_hud_gen += 1;
        let g = self.vol_hud_gen;
        self.after(900, cx, move |this, _| {
            if this.vol_hud_gen == g {
                this.vol_hud = None;
            }
        });
    }
}

// ---- playlist cache (plCached / plRemember) ------------------------------------------

const PL_CACHE_KEY: &str = "tarn.plcache.v1";

thread_local! {
    static PL_MEM: std::cell::RefCell<std::collections::HashMap<String, Collection>> = Default::default();
}

fn bare(id: &str) -> String {
    id.strip_prefix("VL").unwrap_or(id).to_string()
}

pub fn pl_cached(id: &str) -> Option<Collection> {
    let b = bare(id);
    if let Some(c) = PL_MEM.with(|m| m.borrow().get(&b).cloned()) {
        return Some(c);
    }
    let all: serde_json::Map<String, Value> = store::get(PL_CACHE_KEY)?;
    all.get(&b).and_then(|v| serde_json::from_value(v.clone()).ok())
}

pub fn pl_forget(id: &str) {
    let b = bare(id);
    PL_MEM.with(|m| m.borrow_mut().remove(&b));
}

pub fn pl_remember(id: &str, c: &Collection) {
    let b = bare(id);
    PL_MEM.with(|m| m.borrow_mut().insert(b.clone(), c.clone()));
    let mut all: serde_json::Map<String, Value> = store::get(PL_CACHE_KEY).unwrap_or_default();
    all.remove(&b);
    let mut head = c.clone();
    head.tracks.truncate(100);
    if let Ok(v) = serde_json::to_value(&head) {
        all.insert(b, v);
    }
    while all.len() > 25 {
        let k = all.keys().next().cloned();
        if let Some(k) = k {
            all.remove(&k);
        }
    }
    store::set(PL_CACHE_KEY, &all);
}

/// "system" theme: ask the desktop (GTK / freedesktop portal) if light is preferred.
fn dark_light_is_light() -> bool {
    std::env::var("GTK_THEME").map(|t| !t.to_lowercase().contains("dark")).unwrap_or(false)
}
