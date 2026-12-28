//! Counts how many people use Tarn: one anonymous ping a day to
//! stats.rexsystems.me with a random install ID (made on this device, not tied
//! to any account), the version, OS, CPU and platform. Nothing else: no songs,
//! searches, account or IP address is stored. Always on, unlike the screen
//! statistics in analytics.rs; development builds don't count.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rand::RngCore;

use crate::App;

const URL: &str = "https://stats.rexsystems.me/v1/ping";
const ID_FILE: &str = "usage-id";
const DAY_FILE: &str = "usage-day";
/// Tarn can stay open for days, so the day is checked again now and then.
const RECHECK: Duration = Duration::from_secs(3 * 60 * 60);

fn read(path: &Path) -> Option<String> {
    let s = std::fs::read_to_string(path).ok()?;
    let s = s.trim().to_string();
    (!s.is_empty()).then_some(s)
}

fn valid_id(id: &str) -> bool {
    (8..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The random ID of this install, made the first time it's needed.
fn install_id(dir: &Path) -> String {
    let path = dir.join(ID_FILE);
    if let Some(id) = read(&path).filter(|id| valid_id(id)) {
        return id;
    }
    let mut bytes = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut bytes);
    let id: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(&path, &id);
    id
}

fn today_utc() -> String {
    // Days since 1970 in UTC, as YYYY-MM-DD, without pulling in a date crate.
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    civil_date((secs / 86_400) as i64)
}

/// Howard Hinnant's days-to-civil algorithm.
fn civil_date(days: i64) -> String {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

fn os() -> &'static str {
    match std::env::consts::OS {
        "macos" => "macos",
        "windows" => "windows",
        "linux" => "linux",
        "android" => "android",
        "ios" => "ios",
        _ => "unknown",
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

fn body(install_id: &str) -> serde_json::Value {
    serde_json::json!({
        "app": "tarn",
        "install_id": install_id,
        "version": env!("CARGO_PKG_VERSION"),
        "os": os(),
        "arch": std::env::consts::ARCH,
        "platform": platform(),
    })
}

async fn ping_once(dir: &Path) {
    let day = today_utc();
    let day_path = dir.join(DAY_FILE);
    if read(&day_path).as_deref() == Some(day.as_str()) {
        return;
    }
    let sent = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
        .post(URL)
        .json(&body(&install_id(dir)))
        .send()
        .await;
    match sent {
        // Offline or blocked: try again at the next check.
        Ok(res) if res.status().is_success() => {
            let _ = std::fs::write(&day_path, &day);
        }
        Ok(res) => crate::diag::log(format!("usage count: HTTP {}", res.status())),
        Err(e) => crate::diag::log(format!("usage count: {e}")),
    }
}

/// Called once at start: pings today, then checks again every few hours.
pub fn start(app: &App) {
    if cfg!(debug_assertions) {
        return;
    }
    let dir: PathBuf = app.store.data_dir().to_path_buf();
    tauri::async_runtime::spawn(async move {
        loop {
            ping_once(&dir).await;
            tokio::time::sleep(RECHECK).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_utc_calendar_days() {
        assert_eq!(civil_date(0), "1970-01-01");
        assert_eq!(civil_date(20_450), "2025-12-28");
        assert_eq!(civil_date(11_016), "2000-02-29");
        assert_eq!(today_utc().len(), 10);
    }

    #[test]
    fn only_the_counted_fields_are_sent() {
        let b = body("0123456789abcdef");
        let mut keys: Vec<_> = b.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            ["app", "arch", "install_id", "os", "platform", "version"]
        );
    }

    #[test]
    fn the_install_id_is_kept() {
        let dir = std::env::temp_dir().join(format!("tarn-usage-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let a = install_id(&dir);
        assert!(valid_id(&a) && a.len() == 32);
        assert_eq!(a, install_id(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
