//! The Spotify account. Spotify lets a free app like Tarn have a handful of
//! users only, so everybody signs in through an app of their own: they make
//! one on developer.spotify.com and give Tarn its Client ID (not a secret).
//! Sign-in is Spotify's page in the browser (OAuth with PKCE), which comes
//! back to a listener on this computer. Tarn never sees the password.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use rand::Rng;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::models::AccountInfo;

/// What the user's Spotify app must list as its redirect address. Spotify
/// takes any port on this address when the path is the same.
pub const REDIRECT: &str = "http://127.0.0.1:8898/callback";
const PORT: u16 = 8898;

const SCOPES: &str = "user-read-private user-library-read user-library-modify user-follow-read user-follow-modify \
playlist-read-private playlist-read-collaborative playlist-modify-private playlist-modify-public \
user-read-recently-played user-top-read";

#[derive(Default, Clone, Serialize, Deserialize)]
struct Login {
    #[serde(default)]
    client_id: String,
    #[serde(default)]
    refresh: String,
    #[serde(default)]
    account: Option<AccountInfo>,
    /// Spotify's user name: which playlists are the user's own.
    #[serde(default)]
    user: String,
}

#[derive(Default)]
struct State {
    file: PathBuf,
    login: Login,
    token: Option<(String, Instant)>,
}

fn state() -> &'static Mutex<State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(Default::default)
}

fn lock() -> std::sync::MutexGuard<'static, State> {
    state().lock().unwrap_or_else(|e| e.into_inner())
}

pub(super) fn init(app_data: &Path) {
    let dir = app_data.join("spotify");
    let _ = std::fs::create_dir_all(&dir);
    let file = dir.join("login.json");
    let login = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    *lock() = State { file, login, token: None };
}

pub(super) fn dir() -> PathBuf {
    lock().file.parent().map(Path::to_path_buf).unwrap_or_default()
}

fn save(s: &State) {
    let Ok(bytes) = serde_json::to_vec(&s.login) else { return };
    let tmp = s.file.with_extension("part");
    let write = || -> std::io::Result<()> {
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        std::io::Write::write_all(&mut o.open(&tmp)?, &bytes)?;
        std::fs::rename(&tmp, &s.file)
    };
    if let Err(e) = write() {
        crate::diag::log(format!("spotify: couldn't save the sign-in: {e}"));
    }
}

/// An account is signed in.
pub fn signed_in() -> bool {
    !lock().login.refresh.is_empty()
}

/// The signed-in account's name and picture, as of the last sign-in.
pub fn account_info() -> Option<AccountInfo> {
    let s = lock();
    (!s.login.refresh.is_empty()).then(|| s.login.account.clone().unwrap_or_else(|| AccountInfo { name: "Spotify".into(), ..Default::default() }))
}

pub(super) fn user() -> String {
    lock().login.user.clone()
}

/// The Client ID used last, to fill the field in.
pub fn client_id() -> String {
    lock().login.client_id.clone()
}

pub(super) fn sign_out() {
    let mut s = lock();
    s.login = Login { client_id: s.login.client_id.clone(), ..Default::default() };
    s.token = None;
    save(&s);
}

fn accounts() -> String {
    #[cfg(debug_assertions)]
    if let Ok(u) = std::env::var("TARN_SPOTIFY_ACCOUNTS") {
        return u;
    }
    "https://accounts.spotify.com".into()
}

fn http() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| reqwest::Client::builder().timeout(Duration::from_secs(20)).build().unwrap_or_default())
}

fn random(len: usize) -> String {
    let mut r = rand::thread_rng();
    (0..len).map(|_| r.sample(rand::distributions::Alphanumeric) as char).collect()
}

fn challenge(verifier: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

fn turn() -> &'static tokio::sync::watch::Sender<u64> {
    static T: OnceLock<tokio::sync::watch::Sender<u64>> = OnceLock::new();
    T.get_or_init(|| tokio::sync::watch::channel(0).0)
}

/// Stop waiting for the browser.
pub fn cancel_login() {
    turn().send_modify(|n| *n += 1);
}

/// Sign in: `open` is handed Spotify's page to show in the browser, then this
/// waits for it to come back.
pub async fn login(client_id: &str, open: impl FnOnce(String)) -> Result<AccountInfo> {
    let client_id = client_id.trim().to_string();
    if client_id.len() != 32 || !client_id.chars().all(|c| c.is_ascii_hexdigit()) {
        bail!("Spotify: that isn't a Client ID. It has 32 letters and digits and is on your app's page");
    }
    // Only one sign-in at a time: a new one ends the last.
    cancel_login();
    let mut cancelled = turn().subscribe();
    cancelled.borrow_and_update();
    let listener = match tokio::net::TcpListener::bind(("127.0.0.1", PORT)).await {
        Ok(l) => l,
        Err(_) => tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.context("Spotify: no free port for the sign-in")?,
    };
    let redirect = format!("http://127.0.0.1:{}/callback", listener.local_addr()?.port());
    let (verifier, check) = (random(96), random(24));
    let page = url::Url::parse_with_params(
        &format!("{}/authorize", accounts()),
        &[
            ("client_id", client_id.as_str()),
            ("response_type", "code"),
            ("redirect_uri", &redirect),
            ("state", &check),
            ("scope", SCOPES),
            ("code_challenge_method", "S256"),
            ("code_challenge", &challenge(&verifier)),
        ],
    )?;
    crate::diag::log("spotify: waiting for the sign-in in the browser");
    open(page.into());
    let code = tokio::select! {
        r = tokio::time::timeout(Duration::from_secs(600), callback(listener, &check)) => {
            r.map_err(|_| anyhow!("Spotify: the sign-in took too long. Try again"))??
        }
        _ = cancelled.changed() => bail!("cancelled"),
    };
    let v = token(&[
        ("grant_type", "authorization_code"),
        ("code", &code),
        ("redirect_uri", &redirect),
        ("client_id", &client_id),
        ("code_verifier", &verifier),
    ])
    .await?;
    let refresh = v["refresh_token"].as_str().filter(|s| !s.is_empty()).ok_or_else(|| anyhow!("Spotify: the sign-in didn't finish. Try again"))?;
    super::web::forget();
    {
        let mut s = lock();
        s.login = Login { client_id, refresh: refresh.to_string(), ..Default::default() };
        s.token = keep(&v);
    }
    // Whether the account may use the app shows on the first request.
    match super::web::me().await {
        Ok((account, user)) => {
            let mut s = lock();
            s.login.account = Some(account.clone());
            s.login.user = user;
            save(&s);
            crate::diag::log("spotify: signed in");
            drop(s);
            super::changed();
            Ok(account)
        }
        Err(e) => {
            sign_out();
            Err(e)
        }
    }
}

/// Wait for Spotify's page to call back with a code.
async fn callback(listener: tokio::net::TcpListener, check: &str) -> Result<String> {
    loop {
        let (mut sock, _) = listener.accept().await?;
        let mut buf = Vec::new();
        let mut part = [0u8; 2048];
        // The request line is all that matters.
        while !buf.contains(&b'\n') && buf.len() < 16_384 {
            match tokio::time::timeout(Duration::from_secs(5), sock.read(&mut part)).await {
                Ok(Ok(n)) if n > 0 => buf.extend_from_slice(&part[..n]),
                _ => break,
            }
        }
        let head = String::from_utf8_lossy(&buf);
        let path = head.split_whitespace().nth(1).unwrap_or_default().to_string();
        let answer = read_callback(&path, check);
        let (status, text) = match &answer {
            None => ("404 Not Found", ""),
            Some(Ok(_)) => ("200 OK", "Signed in. You can close this page and go back to Tarn."),
            Some(Err(_)) => ("200 OK", "The sign-in didn't work. Go back to Tarn and try again."),
        };
        let html = format!(
            "<!doctype html><meta charset=utf-8><title>Tarn</title><body style=\"font:16px system-ui;display:grid;place-items:center;height:90vh;background:#14120f;color:#eee\"><p>{text}</p>"
        );
        let _ = sock
            .write_all(format!("HTTP/1.1 {status}\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}", html.len()).as_bytes())
            .await;
        let _ = sock.shutdown().await;
        if let Some(r) = answer {
            return r;
        }
    }
}

/// The code in a callback's path. None: not the callback (a favicon, or
/// someone else's request, whose `state` doesn't match).
fn read_callback(path: &str, check: &str) -> Option<Result<String>> {
    let url = url::Url::parse(&format!("http://127.0.0.1{path}")).ok()?;
    if url.path() != "/callback" {
        return None;
    }
    let get = |k: &str| url.query_pairs().find(|(n, _)| n == k).map(|(_, v)| v.into_owned());
    if get("state").as_deref() != Some(check) {
        return None;
    }
    Some(match (get("code"), get("error")) {
        (Some(code), _) if !code.is_empty() => Ok(code),
        (_, Some(e)) if e == "access_denied" => Err(anyhow!("Spotify: the sign-in was refused in the browser")),
        (_, e) => Err(anyhow!("Spotify: the sign-in didn't work ({})", e.unwrap_or_else(|| "no code".into()))),
    })
}

async fn token(form: &[(&str, &str)]) -> Result<Value> {
    let r = http().post(format!("{}/api/token", accounts())).form(form).send().await.map_err(|_| anyhow!("Spotify can't be reached right now"))?;
    let status = r.status();
    let v: Value = r.json().await.unwrap_or(Value::Null);
    if status.is_success() && v["access_token"].is_string() {
        return Ok(v);
    }
    let code = v["error"].as_str().unwrap_or_default();
    crate::diag::log(format!("spotify: token {status} {code}"));
    if code == "invalid_client" {
        bail!("Spotify doesn't know this Client ID. Copy it again from your app's page");
    }
    if code == "invalid_grant" {
        bail!(EXPIRED);
    }
    bail!("Spotify: the sign-in didn't work ({status})")
}

const EXPIRED: &str = "Sign in to Spotify again: the sign-in has expired";

fn keep(v: &Value) -> Option<(String, Instant)> {
    let secs = v["expires_in"].as_u64().unwrap_or(3600);
    Some((v["access_token"].as_str()?.to_string(), Instant::now() + Duration::from_secs(secs.saturating_sub(90))))
}

/// A token for the Web API, renewed when it is about to run out. `stale`:
/// one Spotify has just refused.
pub(super) async fn access(stale: Option<&str>) -> Result<String> {
    // One renewal at a time: each gives a new refresh token.
    static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _one = ONE.lock().await;
    let (client_id, refresh) = {
        let s = lock();
        if let Some((t, until)) = &s.token {
            if *until > Instant::now() && Some(t.as_str()) != stale {
                return Ok(t.clone());
            }
        }
        (s.login.client_id.clone(), s.login.refresh.clone())
    };
    if refresh.is_empty() {
        bail!("Sign in to Spotify first");
    }
    let r = token(&[("grant_type", "refresh_token"), ("refresh_token", &refresh), ("client_id", &client_id)]).await;
    let mut s = lock();
    if s.login.refresh != refresh {
        // Signed out, or in again, meanwhile.
        bail!("Sign in to Spotify first");
    }
    match r {
        Ok(v) => {
            if let Some(new) = v["refresh_token"].as_str().filter(|x| !x.is_empty()) {
                s.login.refresh = new.to_string();
                save(&s);
            }
            s.token = keep(&v);
            s.token.as_ref().map(|t| t.0.clone()).ok_or_else(|| anyhow!("Spotify: no token"))
        }
        Err(e) => {
            if e.to_string() == EXPIRED {
                s.login.refresh.clear();
                s.token = None;
                save(&s);
                drop(s);
                super::changed();
            }
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_challenge_is_the_one_from_the_standard() {
        // RFC 7636, appendix B.
        assert_eq!(challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }

    #[test]
    fn only_the_right_callback_counts() {
        assert_eq!(read_callback("/callback?code=abc&state=s1", "s1").unwrap().unwrap(), "abc");
        assert!(read_callback("/callback?code=abc&state=other", "s1").is_none());
        assert!(read_callback("/favicon.ico", "s1").is_none());
        assert!(read_callback("/callback?error=access_denied&state=s1", "s1").unwrap().is_err());
    }
}
