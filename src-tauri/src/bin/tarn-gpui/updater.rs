//! UpdatePrompt.svelte: the updater plugin's check against `latest.json`,
//! the "Update available" dialog and the signature-verified install
//! (the same steps tauri-plugin-updater and rpm_update.rs take).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use gpui::{div, prelude::*, px, AnyElement, Context, MouseButton, Window};
use serde::Deserialize;

use crate::app::Tarn;
use crate::bridge::Bridge;
use crate::i18n::{tr, trf};
use crate::theme::{mix, rgba8};
use crate::ui;

pub const ENDPOINT: &str = "https://github.com/rexsystems/tarn/releases/latest/download/latest.json";
pub const PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEUxQjk2QjZDRjE3M0U0MTQKUldRVTVIUHhiR3U1NFZRditOcUoyWHlob3F0cWwycmg4eGZPODlyOEtVSDk5UmRDRkl3M0x1bksK";

/// The version this build reports to the updater, or `None` for a development
/// build (which never offers updates, like `tauri dev`). The release workflow
/// stamps Cargo.toml with "<base>+<build>" and builds with `RELEASE_TAG` set, so
/// a release build reports its stamped package version. `TARN_VERSION` overrides.
pub fn current_version() -> Option<&'static str> {
    option_env!("TARN_VERSION").or(if option_env!("RELEASE_TAG").is_some_and(|t| !t.is_empty()) { Some(env!("CARGO_PKG_VERSION")) } else { None })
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
    pub platforms: std::collections::HashMap<String, Platform>,
}

#[derive(Clone, Debug)]
pub struct Update {
    pub version: String,
    pub notes: String,
    /// Manifest key; only the Linux installer reads it (error text).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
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
            return Ok(Some(Update { version: m.version.clone(), notes: m.notes.trim().to_string(), target: t, platform: p.clone() }));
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

// ---- install ------------------------------------------------------------------------

fn b64(s: &str) -> Result<String, String> {
    let d = base64::engine::general_purpose::STANDARD.decode(s.trim()).map_err(|e| e.to_string())?;
    String::from_utf8(d).map_err(|_| "signature is not UTF-8".to_string())
}

/// minisign check against the pinned key, plus the signed `version:` in the
/// trusted comment when the signature carries one.
pub fn verify(data: &[u8], sig_b64: &str, announced: &str) -> Result<(), String> {
    let pk = minisign_verify::PublicKey::decode(&b64(PUBKEY)?).map_err(|e| e.to_string())?;
    let sig = minisign_verify::Signature::decode(&b64(sig_b64)?).map_err(|e| e.to_string())?;
    pk.verify(data, &sig, true).map_err(|e| e.to_string())?;
    if let Some(v) = sig.trusted_comment().split('\t').find_map(|f| f.strip_prefix("version:")) {
        let same = match (semver::Version::parse(v.trim_start_matches('v')), semver::Version::parse(announced.trim_start_matches('v'))) {
            (Ok(a), Ok(b)) => a == b,
            _ => v == announced,
        };
        if !same {
            return Err(format!("signed for {v}, announced {announced}"));
        }
    }
    Ok(())
}

/// What to start once the new version is in place.
#[allow(dead_code)] // each platform builds only some of these
pub enum Relaunch {
    Exe(PathBuf),
    #[allow(dead_code)]
    Bundle(PathBuf),
    /// The installer restarts the app itself (Windows).
    None,
}

/// A fresh 0700 directory under `base`.
fn private_dir(base: &Path, tag: &str) -> Result<PathBuf, String> {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let dir = base.join(format!("tarn-{tag}-{}-{nanos}", std::process::id()));
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut b = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(&dir).map_err(|e| format!("Couldn't create a temporary folder: {e}"))?;
    Ok(dir)
}

#[cfg(not(windows))]
fn current_exe() -> PathBuf {
    let p = std::env::current_exe().unwrap_or_default();
    // After a package upgrade Linux reports the old inode as "… (deleted)".
    let s = p.to_string_lossy();
    match s.strip_suffix(" (deleted)") {
        Some(x) => PathBuf::from(x),
        None => p,
    }
}

#[cfg(target_os = "linux")]
fn pkexec(args: &[&std::ffi::OsStr]) -> Result<(), String> {
    let st = std::process::Command::new("pkexec").args(args).status().map_err(|e| format!("Couldn't start pkexec: {e}"))?;
    match st.code() {
        Some(0) => Ok(()),
        // pkexec: 126 = dialog dismissed, 127 = not authorized / wrong password
        Some(126) => Err("cancelled".into()),
        Some(127) => Err("not-authorized".into()),
        Some(c) => Err(format!("installer exited with code {c}")),
        None => Err("installer was interrupted".into()),
    }
}

#[cfg(target_os = "linux")]
fn install_bytes(u: &Update, bytes: &[u8]) -> Result<Relaunch, String> {
    use std::ffi::OsStr;
    use std::io::Read;
    use std::os::unix::fs::PermissionsExt;
    if let Some(img) = std::env::var_os("APPIMAGE").map(PathBuf::from) {
        // AppImage: the payload is the new .AppImage, or a .tar.gz holding it.
        let data: Vec<u8> = if bytes.starts_with(&[0x1f, 0x8b]) {
            let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(bytes));
            let mut found = None;
            for e in ar.entries().map_err(|e| e.to_string())? {
                let mut e = e.map_err(|e| e.to_string())?;
                let is_img = e.path().ok().is_some_and(|p| p.extension() == Some(OsStr::new("AppImage")));
                if is_img {
                    let mut v = vec![];
                    e.read_to_end(&mut v).map_err(|e| e.to_string())?;
                    found = Some(v);
                    break;
                }
            }
            found.ok_or("The update has no AppImage in it")?
        } else if bytes.starts_with(b"\x7fELF") {
            bytes.to_vec()
        } else {
            return Err("The update is not an AppImage".into());
        };
        let perms = std::fs::metadata(&img).map_err(|e| e.to_string())?.permissions();
        let tmp = img.with_extension("AppImage.update");
        std::fs::write(&tmp, &data).map_err(|e| format!("Couldn't save the update: {e}"))?;
        let mut p = perms.clone();
        p.set_mode(perms.mode() | 0o111);
        std::fs::set_permissions(&tmp, p).map_err(|e| e.to_string())?;
        // rename over the running image: the old inode lives on until we exit
        std::fs::rename(&tmp, &img).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("Couldn't replace the AppImage: {e}")
        })?;
        return Ok(Relaunch::Exe(img));
    }
    let (ext, args): (&str, &[&str]) = if bytes.starts_with(&[0xED, 0xAB, 0xEE, 0xDB]) {
        // Unsigned rpm: rpm_update.rs installs the verified file with --nosignature.
        ("rpm", &["rpm", "-U", "--nosignature"])
    } else if bytes.starts_with(b"!<arch>\n") {
        ("deb", &["dpkg", "-i"])
    } else {
        return Err(format!("Unknown update package for {}", u.target));
    };
    let dir = private_dir(&std::env::temp_dir(), "update")?;
    let r = (|| {
        let pkg = dir.join(format!("tarn-update.{ext}"));
        std::fs::write(&pkg, bytes).map_err(|e| format!("Couldn't save the update: {e}"))?;
        let mut a: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
        a.push(pkg.as_os_str());
        pkexec(&a)
    })();
    let _ = std::fs::remove_dir_all(&dir);
    r.map(|_| Relaunch::Exe(current_exe()))
}

#[cfg(target_os = "windows")]
fn install_bytes(u: &Update, bytes: &[u8]) -> Result<Relaunch, String> {
    let dir = private_dir(&std::env::temp_dir(), "updater")?;
    if bytes.starts_with(b"MZ") {
        let exe = dir.join(format!("Tarn-{}-installer.exe", u.version));
        std::fs::write(&exe, bytes).map_err(|e| format!("Couldn't save the update: {e}"))?;
        // NSIS, passive, as an update, restarting Tarn when done.
        std::process::Command::new(&exe).args(["/P", "/UPDATE", "/R"]).spawn().map_err(|e| e.to_string())?;
    } else if bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0]) {
        let msi = dir.join(format!("Tarn-{}-installer.msi", u.version));
        std::fs::write(&msi, bytes).map_err(|e| format!("Couldn't save the update: {e}"))?;
        std::process::Command::new("msiexec").arg("/i").arg(&msi).args(["/passive", "/promptrestart"]).spawn().map_err(|e| e.to_string())?;
    } else {
        return Err("The update is not an installer".into());
    }
    Ok(Relaunch::None)
}

#[cfg(target_os = "macos")]
fn install_bytes(_u: &Update, bytes: &[u8]) -> Result<Relaunch, String> {
    // …/Tarn.app/Contents/MacOS/tarn-gpui → …/Tarn.app
    let exe = current_exe();
    let app = exe.ancestors().nth(3).map(Path::to_path_buf).ok_or("Couldn't find the app bundle")?;
    let parent = app.parent().ok_or("Couldn't find the app folder")?.to_path_buf();
    let work = private_dir(&parent, "update")?;
    let r = (|| {
        let new = work.join("new");
        std::fs::create_dir(&new).map_err(|e| e.to_string())?;
        let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(bytes));
        for e in ar.entries().map_err(|e| e.to_string())? {
            let mut e = e.map_err(|e| e.to_string())?;
            let rel: PathBuf = e.path().map_err(|e| e.to_string())?.iter().skip(1).collect();
            if rel.as_os_str().is_empty() {
                continue;
            }
            let out = new.join(&rel);
            if let Some(p) = out.parent() {
                std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
            }
            e.unpack(&out).map_err(|e| e.to_string())?;
        }
        let old = work.join("old");
        std::fs::rename(&app, &old).map_err(|e| format!("Couldn't move the old app: {e}"))?;
        if let Err(e) = std::fs::rename(&new, &app) {
            let _ = std::fs::rename(&old, &app);
            return Err(format!("Couldn't put the new app in place: {e}"));
        }
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&work);
    r.map(|_| Relaunch::Bundle(app))
}

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
fn install_bytes(_u: &Update, _bytes: &[u8]) -> Result<Relaunch, String> {
    Err("Updates aren't supported on this system".into())
}

/// Download (with progress in thousandths), verify, install.
pub async fn download_install(http: reqwest::Client, u: Update, prog: Arc<AtomicU32>) -> Result<Relaunch, String> {
    let mut r = http.get(&u.platform.url).send().await.map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!("HTTP {}", r.status()));
    }
    let total = r.content_length().unwrap_or(0);
    let mut buf: Vec<u8> = Vec::with_capacity(total as usize);
    while let Some(c) = r.chunk().await.map_err(|e| e.to_string())? {
        buf.extend_from_slice(&c);
        if total > 0 {
            prog.store(((buf.len() as f64 / total as f64).min(1.) * 1000.) as u32, Ordering::Relaxed);
        }
    }
    prog.store(1000, Ordering::Relaxed);
    verify(&buf, &u.platform.signature, &u.version)?;
    tauri::async_runtime::spawn_blocking(move || install_bytes(&u, &buf)).await.map_err(|e| e.to_string())?
}

fn relaunch(r: Relaunch) {
    match r {
        Relaunch::Exe(p) => {
            let args: Vec<_> = std::env::args_os().skip(1).collect();
            let _ = std::process::Command::new(p).args(args).spawn();
        }
        Relaunch::Bundle(app) => {
            let _ = std::process::Command::new("open").arg("-n").arg(app).spawn();
        }
        Relaunch::None => {}
    }
}

impl Tarn {
    /// `installTracked()`.
    pub fn install_update(&mut self, cx: &mut Context<Self>) {
        let Some(u) = self.upd.open.clone() else { return };
        if self.upd.installing {
            return;
        }
        self.upd.installing = true;
        self.upd.err.clear();
        self.upd.progress = Some(0.);
        cx.notify();
        let prog = Arc::new(AtomicU32::new(0));
        let b = cx.global::<Bridge>().clone();
        let fut = b.run(download_install(b.http.clone(), u, prog.clone()));
        // progress poll while installing
        let p2 = prog.clone();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(100)).await;
            let go = this
                .update(cx, |this, cx| {
                    if !this.upd.installing {
                        return false;
                    }
                    let v = p2.load(Ordering::Relaxed) as f32 / 1000.;
                    if this.upd.progress != Some(v) {
                        this.upd.progress = Some(v);
                        cx.notify();
                    }
                    true
                })
                .unwrap_or(false);
            if !go {
                break;
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let r = fut.await.unwrap_or_else(|| Err("interrupted".into()));
            let _ = this.update(cx, |this, cx| match r {
                Ok(rl) => {
                    this.upd.progress = Some(1.);
                    cx.notify();
                    relaunch(rl);
                    cx.quit();
                }
                Err(e) => {
                    eprintln!("update failed: {e}");
                    this.upd.installing = false;
                    this.upd.progress = None;
                    this.upd.err = match e.as_str() {
                        "cancelled" => "Update cancelled.".into(),
                        "not-authorized" => "Couldn't get permission to install the update. Check your password and try again.".into(),
                        _ => "Couldn't install the update. Try again, or download it from the releases page.".into(),
                    };
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn upd_later(&mut self, cx: &mut Context<Self>) {
        if self.upd.installing {
            return;
        }
        self.upd.open = None;
        cx.notify();
    }

    /// `.upd-back` / `.upd`.
    pub fn render_update(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let u = self.upd.open.clone()?;
        let t = ui::theme(cx);
        let inst = self.upd.installing;
        let mut card = div()
            .id("upd")
            .w(px(440.))
            .max_w_full()
            .bg(t.bg_elev)
            .border_1()
            .border_color(t.line_2)
            .rounded(px(16.))
            .shadow(vec![ui::shadow(0., 12., 40., rgba8(0, 0, 0, t.shadow_a))])
            .pt(px(24.))
            .px(px(24.))
            .pb(px(20.))
            .text_color(t.text)
            .font_family(ui::fam(14.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(div().mb(px(8.)).child(ui::spaced(tr("Update available").to_uppercase(), 11., 20., 650., t.accent, 0.08, cx)))
            .child(div().mb(px(12.)).child(ui::txt(22., 28., 700., t.text).child(trf("Tarn {version} is ready", &[("version", &u.version)]))));
        if !u.notes.is_empty() {
            card = card.child(
                div()
                    .id("upd-notes")
                    .max_h(px(160.))
                    .overflow_y_scroll()
                    .mb(px(16.))
                    .child(ui::txt(14., 20., 400., t.text_2).child(u.notes.clone())),
            );
        }
        if let Some(p) = self.upd.progress {
            let pc = (p * 100.).round();
            card = card
                .child(
                    div()
                        .mt(px(8.))
                        .mb(px(6.))
                        .h(px(6.))
                        .rounded(px(3.))
                        .bg(t.bg_active)
                        .overflow_hidden()
                        .child(div().h_full().w(gpui::relative(pc / 100.)).rounded(px(3.)).bg(t.accent)),
                )
                .child(div().mb(px(14.)).child(ui::txt(12., 16., 400., t.text_3).child(if p >= 1. {
                    tr("Restarting…").to_string()
                } else {
                    trf("Downloading {p}%", &[("p", &format!("{pc}"))]).to_string()
                })));
        }
        if !self.upd.err.is_empty() {
            card = card.child(div().mb(px(12.)).child(ui::txt(13., 18., 400., t.danger).child(tr(&self.upd.err).to_string())));
        }
        let (hv, tx) = (t.bg_hover, t.text);
        let go_hv = mix(gpui::white(), t.accent, 0.08);
        let base = |id: &'static str| div().id(id).flex().items_center().min_h(px(36.)).px(px(16.)).rounded(px(18.)).text_size(px(13.)).font_weight(gpui::FontWeight(600.));
        let later = base("upd-later")
            .text_color(t.text_2)
            .when(inst, |d| d.opacity(0.55))
            .when(!inst, |d| d.cursor_pointer().hover(move |s| s.bg(hv).text_color(tx)))
            .child(tr("Later").to_string())
            .on_click(cx.listener(|this, _, _, cx| this.upd_later(cx)));
        let go = base("upd-go")
            .bg(t.accent)
            .text_color(t.accent_fg)
            .when(inst, |d| d.opacity(0.55))
            .when(!inst, |d| d.cursor_pointer().hover(move |s| s.bg(go_hv)))
            .child(if inst { tr("Installing…").to_string() } else { tr("Install and restart").to_string() })
            .on_click(cx.listener(|this, _, _, cx| this.install_update(cx)));
        card = card.child(div().flex().justify_end().gap(px(8.)).mt(px(8.)).child(later).child(go));
        Some(
            div()
                .id("upd-back")
                .absolute()
                .inset_0()
                .p(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba8(0, 0, 0, 0.55))
                .occlude()
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.upd_later(cx)))
                .child(card)
                .into_any_element(),
        )
    }

    /// UpdatePrompt's `onMount`: check 4s after start (release builds only).
    pub fn start_update_check(&mut self, cx: &mut Context<Self>) {
        if current_version().is_none() || std::env::var_os("TARN_FIXTURES").is_some() {
            return;
        }
        self.after(4000, cx, |this, cx| this.check_updates(false, cx));
    }
}

