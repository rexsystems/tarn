//! UpdatePrompt.svelte: the updater plugin's check against `latest.json`.
//! The dialog itself lives in dialogs.rs (`render_update`).

use gpui::Context;
use serde::Deserialize;

use crate::app::Tarn;
use crate::bridge::Bridge;
use crate::i18n::tr;

pub const ENDPOINT: &str = "https://github.com/rexsystems/tarn/releases/latest/download/latest.json";
pub const PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEUxQjk2QjZDRjE3M0U0MTQKUldRVTVIUHhiR3U1NFZRditOcUoyWHlob3F0cWwycmg4eGZPODlyOEtVSDk5UmRDRkl3M0x1bksK";

/// The version this build reports to the updater. Release builds set
/// `TARN_VERSION` (like tauri.conf.json's `version` in CI); without it the
/// build counts as a development build and never offers updates.
pub fn current_version() -> Option<&'static str> {
    option_env!("TARN_VERSION")
}

#[derive(Clone, Debug, Deserialize)]
pub struct Platform {
    pub url: String,
    pub signature: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Manifest {
    pub version: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub pub_date: String,
    #[serde(default)]
    pub platforms: std::collections::HashMap<String, Platform>,
}

#[derive(Clone, Debug)]
pub struct Update {
    pub version: String,
    pub notes: String,
    pub date: String,
    pub target: String,
    pub platform: Platform,
}

#[derive(Default)]
pub struct UpdUi {
    pub open: Option<Update>,
    pub progress: Option<f32>,
    pub installing: bool,
    pub err: String,
}

/// `{os}-{arch}` plus the installer flavour, like tauri-plugin-updater.
pub fn targets() -> Vec<String> {
    let os = if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    };
    let arch = if cfg!(target_arch = "aarch64") { "aarch64" } else if cfg!(target_arch = "x86") { "i686" } else { "x86_64" };
    let base = format!("{os}-{arch}");
    let flavour = if os == "windows" {
        Some("nsis")
    } else if os == "linux" {
        if std::env::var_os("APPIMAGE").is_some() {
            Some("appimage")
        } else if std::path::Path::new("/etc/redhat-release").exists() || std::path::Path::new("/etc/fedora-release").exists() {
            Some("rpm")
        } else {
            Some("deb")
        }
    } else {
        Some("app")
    };
    let mut v = vec![];
    if let Some(f) = flavour {
        v.push(format!("{base}-{f}"));
    }
    v.push(base);
    v
}

pub async fn fetch(http: reqwest::Client) -> Result<Option<Update>, String> {
    let Some(cur) = current_version() else { return Ok(None) };
    let r = http.get(ENDPOINT).send().await.map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!("HTTP {}", r.status()));
    }
    let b = r.bytes().await.map_err(|e| e.to_string())?;
    let m: Manifest = serde_json::from_slice(&b).map_err(|e| e.to_string())?;
    let newer = match (semver::Version::parse(m.version.trim_start_matches('v')), semver::Version::parse(cur.trim_start_matches('v'))) {
        (Ok(a), Ok(b)) => a > b,
        _ => false,
    };
    if !newer {
        return Ok(None);
    }
    for t in targets() {
        if let Some(p) = m.platforms.get(&t) {
            return Ok(Some(Update { version: m.version.clone(), notes: m.notes.trim().to_string(), date: m.pub_date.clone(), target: t, platform: p.clone() }));
        }
    }
    Ok(None)
}

impl Tarn {
    /// `run(manual)`.
    pub fn check_updates(&mut self, manual: bool, cx: &mut Context<Self>) {
        self.upd.err.clear();
        if current_version().is_none() {
            if manual {
                self.info(tr("Updates are off in development"), 2500, cx);
            }
            return;
        }
        let b = cx.global::<Bridge>().clone();
        let fut = b.run(fetch(b.http.clone()));
        cx.spawn(async move |this, cx| {
            let r = fut.await.unwrap_or(Ok(None));
            let _ = this.update(cx, |this, cx| {
                match r {
                    Ok(Some(u)) => {
                        this.upd.open = Some(u);
                        this.upd.progress = None;
                        this.upd.installing = false;
                    }
                    _ => {
                        if manual {
                            this.info(tr("You're on the latest version"), 2500, cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
