//! The Spotify account: sign-in in the browser, the saved login, and one
//! librespot session shared by audio and Spotify's own APIs.
//!
//! Sign-in is Spotify's own OAuth page (PKCE, Spotify's desktop client id, a
//! redirect to a one-shot listener on 127.0.0.1). The access token is traded
//! for reusable credentials when the session connects; librespot keeps those
//! in `<data>/spotify/credentials.json`, and later launches connect with them.
//! The account's name and picture sit next to them in `account.json` so the
//! UI can show who is signed in without a round trip.

use std::io::Write;
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use librespot_core::authentication::Credentials;
use librespot_core::cache::Cache;
use librespot_core::config::SessionConfig;
use librespot_core::session::Session;
use librespot_oauth::OAuthClientBuilder;
use tokio::sync::Mutex;

use crate::models::AccountInfo;

/// Spotify allows any port on 127.0.0.1 for its desktop client id; this is
/// the one librespot uses.
const OAUTH_PORT: u16 = 5588;

/// What Tarn asks for: playback, the library (read and change), playlists,
/// follows, history and the profile.
const SCOPES: &[&str] = &[
    "streaming",
    "user-read-private",
    "user-read-email",
    "user-library-read",
    "user-library-modify",
    "playlist-read-private",
    "playlist-read-collaborative",
    "playlist-modify-private",
    "playlist-modify-public",
    "user-follow-read",
    "user-follow-modify",
    "user-read-recently-played",
    "user-top-read",
    "user-read-playback-position",
];

const NOT_SIGNED_IN: &str = "Sign in to Spotify first";

const DONE_PAGE: &str = "<!doctype html><meta charset=utf-8><title>Tarn</title>\
<body style=\"font:16px system-ui;background:#181715;color:#eee;display:grid;place-items:center;height:90vh\">\
<p>Signed in to Spotify. You can close this tab and go back to Tarn.</p>";

static DIR: OnceLock<PathBuf> = OnceLock::new();
static LOGIN_WAITING: AtomicBool = AtomicBool::new(false);

fn slot() -> &'static Mutex<Option<Session>> {
    static S: OnceLock<Mutex<Option<Session>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(None))
}

/// Where the login and account live: `<app data>/spotify`. Called once at
/// start-up, before anything else here.
pub fn data_dir_init(app_data: &std::path::Path) {
    let _ = DIR.set(app_data.join("spotify"));
}

pub(super) fn data_dir() -> Result<&'static PathBuf> {
    dir()
}

fn dir() -> Result<&'static PathBuf> {
    DIR.get().ok_or_else(|| anyhow!("Spotify isn't ready yet"))
}

fn cache() -> Result<Cache> {
    let d = dir()?;
    Cache::new(Some(d), None, None, None).map_err(|e| anyhow!("{e}"))
}

fn account_path() -> Result<PathBuf> {
    Ok(dir()?.join("account.json"))
}

/// A Spotify login is saved on this computer.
pub fn signed_in() -> bool {
    dir().is_ok_and(|d| d.join("credentials.json").is_file())
}

/// The signed-in account's name and picture, as saved at sign-in.
pub fn account_info() -> Option<AccountInfo> {
    if !signed_in() {
        return None;
    }
    let bytes = std::fs::read(account_path().ok()?).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn config() -> SessionConfig {
    SessionConfig::default()
}

/// The connected session, connecting with the saved login if needed. A
/// session that dropped (network change, sleep) is replaced.
pub(super) async fn session() -> Result<Session> {
    let mut g = slot().lock().await;
    if let Some(s) = g.as_ref() {
        if !s.is_invalid() {
            return Ok(s.clone());
        }
    }
    let cache = cache()?;
    let creds = cache.credentials().ok_or_else(|| anyhow!(NOT_SIGNED_IN))?;
    let s = Session::new(config(), Some(cache));
    s.connect(creds, true).await.map_err(|e| anyhow!("Couldn't connect to Spotify: {e}"))?;
    *g = Some(s.clone());
    Ok(s)
}

/// Drop the session so the next call connects again (after an error that
/// may mean it went stale).
pub(super) async fn reset() {
    if let Some(s) = slot().lock().await.take() {
        s.shutdown();
    }
}

fn oauth(client_id: &str) -> Result<librespot_oauth::OAuthClient> {
    OAuthClientBuilder::new(client_id, &format!("http://127.0.0.1:{OAUTH_PORT}/login"), SCOPES.to_vec())
        .open_in_browser()
        .with_custom_message(DONE_PAGE)
        .build()
        .map_err(|e| anyhow!("{e}"))
}

/// The session's access token (login5), for the few Web API calls left.
pub(super) async fn token() -> Result<String> {
    let s = session().await?;
    match s.login5().auth_token().await {
        Ok(t) => Ok(t.access_token),
        Err(_) => {
            reset().await;
            let s = session().await?;
            let t = s.login5().auth_token().await.map_err(|e| anyhow!("Spotify sign-in expired: {e}"))?;
            Ok(t.access_token)
        }
    }
}

/// Open Spotify's sign-in page in the browser and wait for the account to
/// come back. Signing in again replaces the saved login.
pub async fn login() -> Result<AccountInfo> {
    // A sign-in left open in the browser still holds the port: end it.
    if LOGIN_WAITING.swap(true, Ordering::SeqCst) {
        if let Ok(mut s) = TcpStream::connect_timeout(&([127, 0, 0, 1], OAUTH_PORT).into(), Duration::from_secs(1)) {
            let _ = s.write_all(b"GET /login?error=cancelled HTTP/1.1\r\n\r\n");
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    let res = login_inner().await;
    LOGIN_WAITING.store(false, Ordering::SeqCst);
    res
}

/// One browser sign-in for `client_id`. The listener blocks until the
/// browser comes back.
async fn browser_token(client_id: &str) -> Result<librespot_oauth::OAuthToken> {
    let client = oauth(client_id)?;
    tokio::task::spawn_blocking(move || client.get_access_token())
        .await?
        .map_err(|e| anyhow!("Spotify sign-in didn't finish: {e}"))
}

async fn login_inner() -> Result<AccountInfo> {
    // Spotify's desktop client id: the same sign-in as Spotify's own app.
    eprintln!("spotify login: browser sign-in");
    let token = browser_token(&config().client_id).await?;
    reset().await;
    let cache = cache()?;
    let s = Session::new(config(), Some(cache));
    s.connect(Credentials::with_access_token(token.access_token.clone()), true)
        .await
        .map_err(|e| anyhow!("Couldn't connect to Spotify: {e}"))?;
    let username = s.username();
    *slot().lock().await = Some(s);
    super::audio::reset_refused();
    eprintln!("spotify login: connected as {username}");

    let info = match super::web::me().await {
        Ok(i) => i,
        Err(e) => {
            eprintln!("spotify login: profile: {e}");
            AccountInfo { name: username.clone(), handle: Some(username), ..Default::default() }
        }
    };
    let path = account_path()?;
    std::fs::write(&path, serde_json::to_vec(&info)?).with_context(|| format!("saving {}", path.display()))?;
    Ok(info)
}

/// Forget the saved login and close the session.
pub async fn sign_out() -> Result<()> {
    reset().await;
    if let Ok(d) = dir() {
        let _ = std::fs::remove_file(d.join("credentials.json"));
        let _ = std::fs::remove_file(d.join("account.json"));
        let _ = std::fs::remove_file(d.join("web-token.json"));
        let _ = std::fs::remove_file(d.join("pathfinder.json"));
        let _ = std::fs::remove_file(d.join("audio-refused"));
    }
    Ok(())
}
