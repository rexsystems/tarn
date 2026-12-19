//! Anonymous usage statistics (Umami, self-hosted): which screens are used and
//! on which platform / version. No song titles, searches, accounts or IDs of
//! playlists / artists - only the screen's name ("home", "search"...).
//! Off with Settings > Connections & privacy > Anonymous statistics.
//!
//! Sent from Rust to Umami's `/api/send`, not through Umami's JS tracker: no
//! remote script in the app, no CSP change, nothing for an ad blocker to
//! break. Umami counts visitors without cookies (hash of IP + user agent,
//! rotated daily).

use std::sync::OnceLock;

use parking_lot::Mutex;

use crate::App;

const HOST: &str = "https://stats.694206767.xyz";
/// Umami website ID of "app.tarn.rexsystems.me". Empty: nothing is sent.
const WEBSITE_ID: &str = "809be8b4-f3c7-4710-b82e-ec6c570739c0";
const HOSTNAME: &str = "app.tarn.rexsystems.me";

fn http() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

/// Umami reads the OS / device from the user agent and drops anything that
/// looks like a bot, so send a regular browser one for this platform.
fn user_agent() -> &'static str {
    if cfg!(target_os = "windows") {
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"
    } else if cfg!(target_os = "macos") {
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.2 Safari/605.1.15"
    } else if cfg!(target_os = "android") {
        "Mozilla/5.0 (Linux; Android 14; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36"
    } else if cfg!(target_os = "ios") {
        "Mozilla/5.0 (iPhone; CPU iPhone OS 18_2 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.2 Mobile/15E148 Safari/604.1"
    } else {
        "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"
    }
}

fn platform() -> &'static str {
    if crate::netaudio::enabled() {
        "server"
    } else if cfg!(any(target_os = "android", target_os = "ios")) {
        "mobile"
    } else {
        "desktop"
    }
}

fn enabled(app: &App) -> bool {
    !WEBSITE_ID.is_empty() && app.settings.lock().analytics
}

/// Screen names only: lowercase letters and dashes, nothing that could be an ID.
fn clean_view(view: &str) -> Option<&str> {
    let ok = !view.is_empty()
        && view.len() <= 24
        && view.bytes().all(|b| b.is_ascii_lowercase() || b == b'-');
    ok.then_some(view)
}

fn send(app: &App, url: String, title: String, event: Option<&'static str>, screen: Option<String>) {
    let language = app.settings.lock().language.clone();
    let mut payload = serde_json::json!({
        "website": WEBSITE_ID,
        "hostname": HOSTNAME,
        "language": language,
        "referrer": "",
        "screen": screen.unwrap_or_default(),
        "title": title,
        "url": url,
    });
    if let Some(name) = event {
        payload["name"] = name.into();
        payload["data"] = serde_json::json!({
            "version": env!("CARGO_PKG_VERSION"),
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "platform": platform(),
        });
    }
    let body = serde_json::json!({ "type": "event", "payload": payload });
    tauri::async_runtime::spawn(async move {
        let r = http()
            .post(format!("{HOST}/api/send"))
            .header(reqwest::header::USER_AGENT, user_agent())
            .json(&body)
            .send()
            .await;
        if let Err(e) = r {
            crate::diag::log(format!("analytics: {e}"));
        }
    });
}

/// Once per launch: an "app-open" event with version / OS / platform.
pub fn app_opened(app: &App) {
    if !enabled(app) {
        return;
    }
    send(app, "/".into(), "Tarn".into(), Some("app-open"), None);
}

/// A screen was opened (`view` like "home", "search", "settings").
pub fn view(app: &App, view: &str, screen: Option<String>) {
    static LAST: Mutex<String> = Mutex::new(String::new());
    if !enabled(app) {
        return;
    }
    let Some(view) = clean_view(view) else {
        return;
    };
    {
        let mut last = LAST.lock();
        if *last == view {
            return;
        }
        *last = view.to_string();
    }
    let screen = screen.filter(|s| s.len() <= 12 && s.bytes().all(|b| b.is_ascii_digit() || b == b'x'));
    send(app, format!("/{view}"), view.to_string(), None, screen);
}

#[cfg(test)]
mod tests {
    use super::clean_view;

    #[test]
    fn only_plain_screen_names() {
        assert_eq!(clean_view("home"), Some("home"));
        assert_eq!(clean_view("new-releases"), Some("new-releases"));
        assert_eq!(clean_view("playlist/PL123"), None);
        assert_eq!(clean_view("Home"), None);
        assert_eq!(clean_view(""), None);
    }
}
