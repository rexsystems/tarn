//! Isolated sign-in webview. Cookie values are never logged.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Result};
use tauri::webview::{PageLoadEvent, WebviewWindowBuilder};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl};

use crate::auth::{
    cookie_names, is_youtube_related, session_complete_from_cookies, session_ready_from_cookies,
    to_header, CookieRec,
};
use crate::diag;

const LOGIN_LABEL: &str = "login";

/// accounts.google.com → music.youtube.com after a successful sign-in.
const LOGIN_URL: &str = "https://accounts.google.com/ServiceLogin?service=youtube&passive=true&continue=https%3A%2F%2Fmusic.youtube.com%2F&followup=https%3A%2F%2Fmusic.youtube.com%2F&hl=en";

type OnSession = Arc<
    dyn Fn(String) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send>> + Send + Sync,
>;

/// `on_session` is called with the Cookie header once a complete session is
/// captured. It should persist the session and verify it (account menu).
/// Return `Ok` to close the window; `Err` to keep polling.
pub fn open_login(
    app: AppHandle,
    on_session: impl Fn(String) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send>>
        + Send
        + Sync
        + 'static,
) -> Result<()> {
    // Phones have no second window: a native LoginActivity (Kotlin WebView)
    // does the sign-in and hands the cookies back through JNI.
    #[cfg(target_os = "android")]
    {
        android::request(app, Arc::new(on_session));
        return Ok(());
    }
    #[cfg(not(target_os = "android"))]
    if let Some(w) = app.get_webview_window(LOGIN_LABEL) {
        let _ = w.set_focus();
        return Ok(());
    }

    let done = Arc::new(AtomicBool::new(false));
    let on_session: OnSession = Arc::new(on_session);
    let app_for_load = app.clone();
    let done_for_load = done.clone();
    let on_for_load = on_session.clone();

    let data_dir = dirs::data_dir()
        .or_else(dirs::cache_dir)
        .unwrap_or_else(std::env::temp_dir)
        .join("tarn")
        .join("login-webview");
    // Wipe stale Google cookies from failed attempts so we don't capture an
    // old *.youtube.com jar while still on accounts.google.com.
    let _ = std::fs::remove_dir_all(&data_dir);
    let _ = std::fs::create_dir_all(&data_dir);

    let url: url::Url = LOGIN_URL.parse().map_err(|e| anyhow!("{e}"))?;

    // Isolated data dir, but NOT incognito: incognito can drop LOGIN_INFO /
    // __Secure-3PSID before we read them, which is why a first sign-in
    // often "doesn't take" and a second attempt is needed.
    let mut builder = WebviewWindowBuilder::new(&app, LOGIN_LABEL, WebviewUrl::External(url))
        .title("Sign in")
        .inner_size(520.0, 760.0)
        .resizable(true);
    #[cfg(desktop)]
    {
        builder = builder.center();
    }
    builder = builder.data_directory(data_dir);

    let builder = builder.on_page_load(move |window, payload| {
        if payload.event() != PageLoadEvent::Finished {
            return;
        }
        if done_for_load.load(Ordering::SeqCst) {
            return;
        }
        let href = payload.url().clone();
        let host = href.host_str().unwrap_or("");
        let on_music = host == "music.youtube.com" || host.ends_with(".music.youtube.com");
        // Which Google account the page is on (several signed in: authuser=1..).
        let authuser = href
            .query_pairs()
            .find(|(k, _)| k == "authuser")
            .map(|(_, v)| format!(" authuser={v}"))
            .unwrap_or_default();
        diag::log(format!(
            "login: page load {host}{}{authuser}",
            if on_music { " (ytm)" } else { "" }
        ));
        if !on_music {
            return;
        }
        // Kick a poller. We do not capture on this first Finished - the
        // first music.youtube.com document is often a redirect, before
        // the account menu and the full cookie jar are present.
        let done = done_for_load.clone();
        let on_session = on_for_load.clone();
        let app = app_for_load.clone();
        tauri::async_runtime::spawn(async move {
            poll_for_session(window, done, on_session, app).await;
        });
    });

    let win = builder.build().map_err(|e| anyhow!("login window: {e}"))?;
    let app_close = app.clone();
    let done_close = done.clone();
    let on_for_poll = on_session.clone();
    let done_for_poll = done.clone();
    let app_for_poll = app.clone();
    let win_for_poll = win.clone();
    // Also poll even if PageLoadEvent is missed (WebView2 on Windows).
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(2)).await;
        poll_for_session(win_for_poll, done_for_poll, on_for_poll, app_for_poll).await;
    });
    win.on_window_event(move |ev| {
        if let tauri::WindowEvent::Destroyed = ev {
            if !done_close.load(Ordering::SeqCst) {
                let _ = app_close.emit(
                    "auth",
                    serde_json::json!({ "signed_in": false, "cancelled": true }),
                );
            }
        }
    });
    Ok(())
}

fn on_music_host(window: &tauri::WebviewWindow) -> bool {
    match window.url() {
        Ok(u) => {
            let host = u.host_str().unwrap_or("");
            host == "music.youtube.com" || host.ends_with(".music.youtube.com")
        }
        Err(_) => false,
    }
}

async fn poll_for_session(
    window: tauri::WebviewWindow,
    done: Arc<AtomicBool>,
    on_session: OnSession,
    app: AppHandle,
) {
    // Up to ~90s: Google sign-in often sits on accounts.google.com for a while.
    // Never capture until the webview is actually on music.youtube.com — the
    // early 2s fallback poller used to grab .google.com cookies and close.
    for i in 0..180 {
        if done.load(Ordering::SeqCst) {
            return;
        }
        if window.cookies().is_err() {
            // Window gone.
            return;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        if done.load(Ordering::SeqCst) {
            return;
        }
        if !on_music_host(&window) {
            if i % 10 == 0 {
                let host = window
                    .url()
                    .ok()
                    .and_then(|u| u.host_str().map(|h| h.to_string()))
                    .unwrap_or_else(|| "?".into());
                diag::log(format!("login: waiting for music.youtube.com (on {host})"));
            }
            continue;
        }
        let cookies = match collect_cookies(&window) {
            Ok(c) => c,
            Err(e) => {
                diag::log(format!("login cookies: {e}"));
                continue;
            }
        };
        let names = cookie_names(&cookies);
        if !session_ready_from_cookies(&cookies) {
            if i % 8 == 0 {
                diag::log(format!(
                    "login: waiting for auth cookies (have: {names:?})"
                ));
            }
            continue;
        }
        // Need *.youtube.com SAPISID/SID — google.com twins alone fail Innertube.
        if !session_complete_from_cookies(&cookies) {
            if i % 4 == 0 {
                diag::log(format!(
                    "login: waiting for youtube-domain cookies ({names:?})"
                ));
            }
            continue;
        }
        let header = to_header(&cookies);
        diag::log(format!(
            "login: capturing session ({} cookies: {:?}, host=music.youtube.com)",
            names.len(),
            names
        ));
        // Await apply on this task - never block_on / recv from the async
        // runtime (that used to deadlock and leave the window open).
        match on_session(header).await {
            Ok(()) => {
                if done.swap(true, Ordering::SeqCst) {
                    return;
                }
                diag::log("login: session accepted");
                let _ = app.emit("auth", serde_json::json!({ "signed_in": true }));
                // Leave the profile on disk (cookie rotation). Just close
                // the visible window; a hidden refresher can reuse it.
                let _ = window.close();
                return;
            }
            Err(e) => {
                diag::log(format!("login: apply failed ({e}), will retry"));
                // Keep the window open and try again with fresher cookies.
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
    diag::log("login: timed out waiting for a complete session");
    if !done.load(Ordering::SeqCst) {
        // Tell the user instead of leaving a window that never closes.
        let _ = app.emit(
            "auth",
            serde_json::json!({
                "signed_in": false,
                "error": "YouTube Music did not accept this sign-in",
            }),
        );
    }
}

fn collect_cookies(window: &tauri::WebviewWindow) -> Result<Vec<CookieRec>> {
    let raw = window.cookies().map_err(|e| anyhow!("{e}"))?;
    let mut out = Vec::new();
    for c in raw {
        let domain = cookie_domain(&c);
        if !is_youtube_related(&domain) {
            continue;
        }
        let rec = CookieRec {
            name: cookie_name(&c),
            value: cookie_value(&c),
            domain,
            path: cookie_path(&c),
            secure: cookie_secure(&c),
            expires: None,
        };
        if !rec.name.is_empty() {
            out.push(rec);
        }
    }
    Ok(out)
}

const REFRESH_LABEL: &str = "cookie-refresh";

fn login_data_dir() -> std::path::PathBuf {
    dirs::data_dir()
        .or_else(dirs::cache_dir)
        .unwrap_or_else(std::env::temp_dir)
        .join("tarn")
        .join("login-webview")
}

/// Fresh cookie header from the sign-in webview profile, or `None` when
/// there is no usable profile.
///
/// Some Google accounts use device-bound sessions (`__Secure-*PSIDRTS`):
/// the short-lived cookies can only be renewed by the browser that holds
/// the signing key, i.e. the WebView2 profile the user signed in with. A
/// copied jar sent from reqwest goes "signed out" once they lapse. Loading
/// music.youtube.com in that profile (hidden) lets Chromium renew them,
/// and we copy the result.
pub async fn refresh_from_profile(app: &AppHandle) -> Result<Option<String>> {
    #[cfg(target_os = "android")]
    {
        let _ = app;
        return Ok(None);
    }
    #[cfg(not(target_os = "android"))]
    {
        let dir = login_data_dir();
        if !dir.exists() {
            diag::log("session refresh: no sign-in profile on disk (signed in before this build?) - sign in again once");
            return Ok(None);
        }
        // A sign-in in progress owns the profile.
        if app.get_webview_window(LOGIN_LABEL).is_some() {
            diag::log("session refresh: skipped, sign-in window is open");
            return Ok(None);
        }
        if let Some(w) = app.get_webview_window(REFRESH_LABEL) {
            let _ = w.close();
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let url: url::Url = "https://music.youtube.com/"
            .parse()
            .map_err(|e| anyhow!("{e}"))?;
        let builder = WebviewWindowBuilder::new(app, REFRESH_LABEL, WebviewUrl::External(url))
            .title("Tarn")
            .inner_size(400.0, 300.0)
            .visible(false);
        // No taskbar on phones (and no such builder method on iOS).
        #[cfg(desktop)]
        let builder = builder.skip_taskbar(true);
        let win = builder
            .data_directory(dir)
            .build()
            .map_err(|e| anyhow!("refresh webview: {e}"))?;
        let started = std::time::Instant::now();
        diag::log("session refresh: hidden profile window opened");
        // Give the page time to load and Chromium time to renew the bound
        // cookies (it does so before sending requests that need them). At
        // least 8s, then until the jar is complete on music.youtube.com,
        // at most 30s.
        let mut cookies = Vec::new();
        let mut host = String::from("?");
        for i in 0..30u32 {
            tokio::time::sleep(Duration::from_secs(1)).await;
            host = win
                .url()
                .ok()
                .and_then(|u| u.host_str().map(|h| h.to_string()))
                .unwrap_or_else(|| "?".into());
            if i < 7 {
                continue;
            }
            match collect_cookies(&win) {
                Ok(c) => cookies = c,
                Err(e) => {
                    diag::log(format!("session refresh: cookies read failed: {e}"));
                    continue;
                }
            }
            if on_music_host(&win) && session_complete_from_cookies(&cookies) {
                break;
            }
        }
        let _ = win.close();
        let secs = started.elapsed().as_secs();
        if host.contains("accounts.google.com") {
            // Google sent the profile to the sign-in page: the stored
            // session itself is gone, only a new sign-in helps.
            diag::log(format!(
                "session refresh: profile landed on {host} after {secs}s - Google ended this session, sign in again"
            ));
            return Ok(None);
        }
        if !session_complete_from_cookies(&cookies) {
            diag::log(format!(
                "session refresh: profile has no complete session after {secs}s on {host} ({:?})",
                cookie_names(&cookies)
            ));
            return Ok(None);
        }
        diag::log(format!(
            "session refresh: profile ok after {secs}s on {host} ({} cookies)",
            cookies.len()
        ));
        Ok(Some(to_header(&cookies)))
    }
}

/// Names only - used by the TARN_TEST_COOKIE_EXTRACT path.
pub async fn extract_public_cookie_names(app: AppHandle) -> Result<Vec<String>> {
    let url: url::Url = "https://music.youtube.com/"
        .parse()
        .map_err(|e| anyhow!("{e}"))?;
    let label = "cookie-extract";
    if let Some(w) = app.get_webview_window(label) {
        let _ = w.close();
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let win = WebviewWindowBuilder::new(&app, label, WebviewUrl::External(url))
        .title("Tarn")
        .inner_size(400.0, 300.0)
        .visible(false)
        .build()
        .map_err(|e| anyhow!("{e}"))?;
    for _ in 0..25 {
        tokio::time::sleep(Duration::from_millis(200)).await;
        if let Ok(list) = collect_cookies(&win) {
            if !list.is_empty() {
                let names = cookie_names(&list);
                let _ = win.close();
                return Ok(names);
            }
        }
    }
    let names = match collect_cookies(&win) {
        Ok(c) => cookie_names(&c),
        Err(_) => Vec::new(),
    };
    let _ = win.close();
    Ok(names)
}

fn cookie_name(c: &tauri::webview::cookie::Cookie<'_>) -> String {
    c.name().to_string()
}
fn cookie_value(c: &tauri::webview::cookie::Cookie<'_>) -> String {
    c.value().to_string()
}
fn cookie_domain(c: &tauri::webview::cookie::Cookie<'_>) -> String {
    c.domain().unwrap_or("").to_string()
}
fn cookie_path(c: &tauri::webview::cookie::Cookie<'_>) -> String {
    c.path().unwrap_or("/").to_string()
}
fn cookie_secure(c: &tauri::webview::cookie::Cookie<'_>) -> bool {
    c.secure().unwrap_or(true)
}

/// Android sign-in plumbing. The Kotlin side polls `take_request()` (via
/// `nativeState`) to learn it should open `LoginActivity`, then reports the
/// captured cookie header with `finish()` or backs out with `cancel()`.
#[cfg(target_os = "android")]
pub mod android {
    use super::*;
    use std::sync::Mutex;

    static PENDING: Mutex<Option<(OnSession, AppHandle)>> = Mutex::new(None);
    static WANT: AtomicBool = AtomicBool::new(false);

    pub(super) fn request(app: AppHandle, on_session: OnSession) {
        *PENDING.lock().unwrap() = Some((on_session, app));
        WANT.store(true, Ordering::SeqCst);
        diag::log("login: requested native sign-in");
    }

    pub fn take_request() -> bool {
        WANT.swap(false, Ordering::SeqCst)
    }

    pub fn finish(header: String) {
        let Some((on_session, app)) = PENDING.lock().unwrap().take() else {
            return;
        };
        tauri::async_runtime::spawn(async move {
            match on_session(header).await {
                Ok(()) => {
                    diag::log("login: session accepted");
                    let _ = app.emit("auth", serde_json::json!({ "signed_in": true }));
                }
                Err(e) => {
                    diag::log(format!("login: apply failed ({e})"));
                    let _ = app.emit("auth", serde_json::json!({ "signed_in": false }));
                }
            }
        });
    }

    pub fn cancel() {
        if let Some((_, app)) = PENDING.lock().unwrap().take() {
            let _ = app.emit(
                "auth",
                serde_json::json!({ "signed_in": false, "cancelled": true }),
            );
        }
    }
}
