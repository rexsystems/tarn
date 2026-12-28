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
pub const RELEASES: &str = "https://github.com/rexsystems/tarn/releases/latest";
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
        Some(windows_flavour())
    } else if os == "linux" {
        linux_flavour()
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
    tarn_lib::netstats::add(tarn_lib::netstats::Kind::Other, b.len());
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
    b.create(&dir).map_err(|e| format!("couldn't create a temporary folder ({e})"))?;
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

/// How this copy of Tarn was installed: the package that owns the running
/// binary decides which update file fits (an openSUSE or Arch system has
/// neither /etc/redhat-release nor dpkg).
#[cfg(target_os = "linux")]
fn linux_flavour() -> Option<&'static str> {
    if std::env::var_os("APPIMAGE").is_some() {
        return Some("appimage");
    }
    match linux_package() {
        Some(Pkg::Deb) => Some("deb"),
        Some(Pkg::Rpm) => Some("rpm"),
        None => None,
    }
}

#[cfg(not(target_os = "linux"))]
fn linux_flavour() -> Option<&'static str> {
    None
}

/// The MSI installs for every user under Program Files, the setup.exe for
/// one user under AppData: update with the same kind, or Tarn ends up
/// installed twice and the Start menu keeps opening the old one.
fn windows_flavour() -> &'static str {
    let exe = std::env::current_exe().unwrap_or_default();
    let under = |var: &str| std::env::var_os(var).is_some_and(|d| !d.is_empty() && exe.starts_with(d));
    if under("ProgramFiles") || under("ProgramW6432") || under("ProgramFiles(x86)") {
        "msi"
    } else {
        "nsis"
    }
}

#[cfg(target_os = "linux")]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pkg {
    Deb,
    Rpm,
}

#[cfg(target_os = "linux")]
fn linux_package() -> Option<Pkg> {
    let exe = current_exe();
    if exe != Path::new("/usr/bin/tarn") {
        return None;
    }
    if Path::new("/var/lib/dpkg/info/tarn.list").exists() {
        return Some(Pkg::Deb);
    }
    let owned_by_rpm = which("rpm").is_some_and(|rpm| {
        std::process::Command::new(rpm).arg("-qf").arg(&exe).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success())
    });
    owned_by_rpm.then_some(Pkg::Rpm)
}

/// The installed package's version, to check an install really happened
/// (some password prompts don't pass the installer's exit code on).
#[cfg(target_os = "linux")]
fn installed_version(pkg: Pkg) -> Option<String> {
    let out = match pkg {
        Pkg::Deb => std::process::Command::new("dpkg-query").args(["-W", "-f=${Version}", "tarn"]).output().ok()?,
        Pkg::Rpm => std::process::Command::new("rpm").args(["-q", "--qf", "%{VERSION}", "-f", "/usr/bin/tarn"]).output().ok()?,
    };
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

#[cfg(target_os = "linux")]
fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_else(|| "/usr/local/bin:/usr/bin:/bin".into());
    std::env::split_paths(&path)
        .chain([PathBuf::from("/usr/sbin"), PathBuf::from("/sbin")])
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

/// Every desktop has some way to ask for the administrator password; this
/// tries them in turn: polkit (pkexec), KDE's kdesu, then sudo with a
/// graphical password prompt (zenity, kdialog or an ssh-askpass).
#[cfg(target_os = "linux")]
const NO_ROOT_PROMPT: &str = "Tarn couldn't find a way to ask for your password on this desktop (pkexec, kdesu, zenity or kdialog). Download the update from the releases page and install it with your software center.";

#[cfg(target_os = "linux")]
fn sh_quote(s: &std::ffi::OsStr) -> String {
    format!("'{}'", s.to_string_lossy().replace('\'', "'\\''"))
}

/// The installer's last meaningful line (apt's "W:"/"N:" notices don't say why).
#[cfg(target_os = "linux")]
fn last_line(err: &str) -> String {
    err.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("W:") && !l.starts_with("N:"))
        .next_back()
        .unwrap_or("")
        .chars()
        .take(240)
        .collect()
}

#[cfg(target_os = "linux")]
fn installer_error(code: Option<i32>, err: &str) -> String {
    for l in err.lines().filter(|l| !l.trim().is_empty()) {
        eprintln!("installer: {l}");
    }
    let last = last_line(err);
    if err.contains("lock") && (err.contains("dpkg") || err.contains("apt") || err.contains("rpm") || err.contains("zypp")) {
        return "another program kept installing software for more than two minutes. Wait for it to finish".into();
    }
    if err.contains("is not in the sudoers file") || err.contains("not allowed to run sudo") {
        return "your account isn't allowed to install software (it isn't an administrator)".into();
    }
    match code {
        None => "the installer was interrupted".into(),
        Some(c) if last.is_empty() => format!("the installer exited with code {c}"),
        Some(_) => format!("the installer said: {last}"),
    }
}

/// Runs `args` as root. Err("cancelled") / Err("not-authorized") when the
/// person closed the prompt or the password was wrong.
#[cfg(target_os = "linux")]
fn as_root(args: &[&std::ffi::OsStr]) -> Result<(), String> {
    use std::process::{Command, Stdio};
    if let Some(pk) = which("pkexec") {
        let out = Command::new(pk).args(args).stdin(Stdio::null()).output().map_err(|e| format!("couldn't start pkexec ({e})"))?;
        let err = String::from_utf8_lossy(&out.stderr);
        match out.status.code() {
            Some(0) => return Ok(()),
            // pkexec: 126 = dialog dismissed, 127 = not authorized / wrong password / no agent
            Some(126) => return Err("cancelled".into()),
            // No polkit password prompt running (some window managers): try the next way.
            Some(127) if err.contains("authentication agent") || err.contains("No session for") => {
                eprintln!("installer: pkexec: {}", last_line(&err));
            }
            Some(127) => return Err("not-authorized".into()),
            c => return Err(installer_error(c, &err)),
        }
    }
    let cmdline = args.iter().map(|a| sh_quote(a)).collect::<Vec<_>>().join(" ");
    let kdesu = ["/usr/lib/x86_64-linux-gnu/libexec/kf6/kdesu", "/usr/lib/x86_64-linux-gnu/libexec/kf5/kdesu", "/usr/lib/aarch64-linux-gnu/libexec/kf6/kdesu", "/usr/lib/aarch64-linux-gnu/libexec/kf5/kdesu", "/usr/libexec/kf6/kdesu", "/usr/libexec/kf5/kdesu", "/usr/lib/kf6/kdesu", "/usr/lib/kf5/kdesu"]
        .iter()
        .map(PathBuf::from)
        .find(|p| p.is_file())
        .or_else(|| which("kdesu"));
    if let Some(kdesu) = kdesu {
        // kdesu runs a shell line; stderr goes to a file we can read back.
        let dir = private_dir(&std::env::temp_dir(), "su")?;
        let log = dir.join("installer.log");
        let line = format!("{cmdline} 2>{}", sh_quote(log.as_os_str()));
        let st = Command::new(kdesu).args(["-n", "-c"]).arg(&line).stdin(Stdio::null()).status().map_err(|e| format!("couldn't start kdesu ({e})"));
        let err = std::fs::read_to_string(&log).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        let st = st?;
        return match st.code() {
            Some(0) => Ok(()),
            // kdesu: closed without a password, or a wrong one.
            Some(_) if err.is_empty() => Err("cancelled".into()),
            c => Err(installer_error(c, &err)),
        };
    }
    let prompt = ["zenity", "kdialog", "ksshaskpass", "ssh-askpass", "lxqt-openssh-askpass"].iter().find_map(|n| which(n).map(|p| (*n, p)));
    if let (Some(sudo), Some((kind, prompt))) = (which("sudo"), prompt) {
        let dir = private_dir(&std::env::temp_dir(), "askpass")?;
        let askpass = dir.join("askpass");
        let ask = match kind {
            "zenity" => format!("exec {} --password --title='Tarn update'", sh_quote(prompt.as_os_str())),
            "kdialog" => format!("exec {} --title 'Tarn update' --password 'Enter your password to install the Tarn update'", sh_quote(prompt.as_os_str())),
            _ => format!("exec {} 'Enter your password to install the Tarn update'", sh_quote(prompt.as_os_str())),
        };
        let r = (|| {
            use std::os::unix::fs::PermissionsExt;
            std::fs::write(&askpass, format!("#!/bin/sh\n{ask}\n")).map_err(|e| e.to_string())?;
            std::fs::set_permissions(&askpass, std::fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
            let out = Command::new(sudo).arg("-A").arg("--").args(args).env("SUDO_ASKPASS", &askpass).stdin(Stdio::null()).output().map_err(|e| format!("couldn't start sudo ({e})"))?;
            let err = String::from_utf8_lossy(&out.stderr);
            match out.status.code() {
                Some(0) => Ok(()),
                _ if err.contains("no password was provided") => Err("cancelled".into()),
                _ if err.contains("incorrect password attempt") => Err("not-authorized".into()),
                c => Err(installer_error(c, &err)),
            }
        })();
        let _ = std::fs::remove_dir_all(&dir);
        return r;
    }
    Err(NO_ROOT_PROMPT.into())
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
            found.ok_or("the update has no AppImage in it")?
        } else if bytes.starts_with(b"\x7fELF") {
            bytes.to_vec()
        } else {
            return Err("the update is not an AppImage".into());
        };
        let perms = std::fs::metadata(&img).map_err(|e| e.to_string())?.permissions();
        let tmp = img.with_extension("AppImage.update");
        match std::fs::write(&tmp, &data) {
            Ok(()) => {
                let mut p = perms.clone();
                p.set_mode(perms.mode() | 0o111);
                std::fs::set_permissions(&tmp, p).map_err(|e| e.to_string())?;
                // rename over the running image: the old inode lives on until we exit
                std::fs::rename(&tmp, &img).map_err(|e| {
                    let _ = std::fs::remove_file(&tmp);
                    format!("couldn't replace the AppImage ({e})")
                })?;
            }
            // The AppImage sits in a folder only an administrator can change (/opt).
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                let dir = private_dir(&std::env::temp_dir(), "update")?;
                let r = (|| {
                    let new = dir.join("Tarn.AppImage");
                    std::fs::write(&new, &data).map_err(|e| format!("couldn't save the update ({e})"))?;
                    as_root(&[OsStr::new("install"), OsStr::new("-m"), OsStr::new("0755"), new.as_os_str(), img.as_os_str()])
                })();
                let _ = std::fs::remove_dir_all(&dir);
                r?;
            }
            Err(e) => return Err(format!("couldn't save the update ({e})")),
        }
        return Ok(Relaunch::Exe(img));
    }
    let Some(pkg) = linux_package() else {
        return Err("Tarn was installed by your package manager or by hand. Update it the same way, or download the update from the releases page.".into());
    };
    let is_rpm = bytes.starts_with(&[0xED, 0xAB, 0xEE, 0xDB]);
    let is_deb = bytes.starts_with(b"!<arch>\n");
    if (pkg == Pkg::Rpm && !is_rpm) || (pkg == Pkg::Deb && !is_deb) {
        return Err(format!("unknown update package for {}", u.target));
    }
    let (ext, args): (&str, Vec<&str>) = match pkg {
        // apt waits for a busy package manager (Discover, unattended-upgrades)
        // instead of failing on dpkg's lock, and pulls in new dependencies.
        Pkg::Deb if which("apt-get").is_some() => ("deb", vec!["apt-get", "install", "-y", "--no-remove", "--allow-downgrades", "-o", "DPkg::Lock::Timeout=120"]),
        Pkg::Deb => ("deb", vec!["dpkg", "-i"]),
        // The file's minisign signature is already checked (verify()).
        Pkg::Rpm if which("dnf").is_some() => ("rpm", vec!["dnf", "install", "-y", "--nogpgcheck"]),
        Pkg::Rpm if which("zypper").is_some() => ("rpm", vec!["env", "ZYPP_LOCK_TIMEOUT=120", "zypper", "--non-interactive", "install", "--allow-unsigned-rpm"]),
        Pkg::Rpm => ("rpm", vec!["rpm", "-U", "--nosignature"]),
    };
    let dir = private_dir(&std::env::temp_dir(), "update")?;
    let r = (|| {
        let file = dir.join(format!("tarn-update.{ext}"));
        std::fs::write(&file, bytes).map_err(|e| format!("couldn't save the update ({e})"))?;
        // apt and dnf read local files as another user; the folder is ours alone.
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755));
        let _ = std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644));
        let mut a: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
        a.push(file.as_os_str());
        as_root(&a)
    })();
    let _ = std::fs::remove_dir_all(&dir);
    // Trust what's installed over what the prompt said.
    let now = installed_version(pkg);
    let updated = now.as_deref().is_some_and(|v| v.trim_start_matches('v') == u.version.trim_start_matches('v'));
    match r {
        _ if updated => Ok(Relaunch::Exe(current_exe())),
        Ok(()) => Err(format!("the installer finished, but Tarn {} is still installed", now.unwrap_or_else(|| "?".into()))),
        Err(e) => Err(e),
    }
}

#[cfg(target_os = "windows")]
fn install_bytes(u: &Update, bytes: &[u8]) -> Result<Relaunch, String> {
    let dir = private_dir(&std::env::temp_dir(), "updater")?;
    if bytes.starts_with(b"MZ") {
        let exe = dir.join(format!("Tarn-{}-installer.exe", u.version));
        std::fs::write(&exe, bytes).map_err(|e| format!("couldn't save the update ({e})"))?;
        // NSIS, passive, as an update, restarting Tarn when done.
        if let Err(e) = std::process::Command::new(&exe).args(["/P", "/UPDATE", "/R"]).spawn() {
            // 740: the installer asks for administrator rights, which
            // CreateProcess can't give; Start-Process -Verb RunAs shows the UAC prompt.
            if e.raw_os_error() != Some(740) {
                return Err(format!("couldn't start the installer ({e})"));
            }
            let path = exe.to_string_lossy().replace('\'', "''");
            let cmd = format!("Start-Process -FilePath '{path}' -ArgumentList '/P','/UPDATE','/R' -Verb RunAs");
            let st = std::process::Command::new("powershell")
                .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &cmd])
                .status()
                .map_err(|e| format!("couldn't start the installer ({e})"))?;
            if !st.success() {
                return Err("cancelled".into());
            }
        }
    } else if bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0]) {
        let msi = dir.join(format!("Tarn-{}-installer.msi", u.version));
        std::fs::write(&msi, bytes).map_err(|e| format!("couldn't save the update ({e})"))?;
        std::process::Command::new("msiexec").arg("/i").arg(&msi).args(["/passive", "/promptrestart"]).spawn().map_err(|e| format!("couldn't start the installer ({e})"))?;
    } else {
        return Err("the download is not an installer".into());
    }
    Ok(Relaunch::None)
}

/// Said when Tarn runs from the disk image or from a quarantined copy that
/// macOS moved to a hidden read-only folder ("App Translocation").
#[cfg(target_os = "macos")]
const MOVE_TO_APPS: &str = "Tarn is running from the disk image or a read-only folder. Move Tarn to your Applications folder, open it from there and try again.";

#[cfg(target_os = "macos")]
fn unpack_app(bytes: &[u8], into: &Path) -> Result<(), String> {
    std::fs::create_dir(into).map_err(|e| e.to_string())?;
    let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(bytes));
    for e in ar.entries().map_err(|e| format!("the update archive is damaged ({e})"))? {
        let mut e = e.map_err(|e| format!("the update archive is damaged ({e})"))?;
        let rel: PathBuf = e.path().map_err(|e| e.to_string())?.iter().skip(1).collect();
        if rel.as_os_str().is_empty() {
            continue;
        }
        let out = into.join(&rel);
        if let Some(p) = out.parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        e.unpack(&out).map_err(|e| format!("couldn't unpack the update ({e})"))?;
    }
    Ok(())
}

/// EROFS, or a path macOS translocated: nothing can be written next to the app.
#[cfg(target_os = "macos")]
fn read_only(e: &std::io::Error, app: &Path) -> bool {
    e.raw_os_error() == Some(30) || app.to_string_lossy().contains("/AppTranslocation/")
}

/// EPERM / EACCES: a standard account, or macOS's App Management protection.
#[cfg(target_os = "macos")]
fn denied(e: &std::io::Error) -> bool {
    matches!(e.raw_os_error(), Some(1) | Some(13)) || e.kind() == std::io::ErrorKind::PermissionDenied
}

/// Swap `app` for `new` as an administrator, after the macOS password prompt.
#[cfg(target_os = "macos")]
fn swap_as_admin(app: &Path, new: &Path) -> Result<(), String> {
    fn q(p: &Path) -> String {
        format!("'{}'", p.to_string_lossy().replace('\'', "'\\''"))
    }
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let old = app.with_file_name(format!(".tarn-old-{}-{nanos}.app", std::process::id()));
    let (a, n, o) = (q(app), q(new), q(&old));
    let script = format!("/bin/mv {a} {o} || exit 1; if /usr/bin/ditto {n} {a}; then /bin/rm -rf {o}; else /bin/rm -rf {a}; /bin/mv {o} {a}; exit 1; fi");
    let out = std::process::Command::new("/usr/bin/osascript")
        .args(["-e", "on run argv", "-e", "do shell script (item 1 of argv) with administrator privileges", "-e", "end run"])
        .arg(&script)
        .output()
        .map_err(|e| format!("couldn't ask for permission ({e})"))?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    if err.contains("-128") {
        return Err("cancelled".into());
    }
    Err(format!("macOS didn't let Tarn replace itself ({})", err.trim()))
}

#[cfg(target_os = "macos")]
fn install_bytes(_u: &Update, bytes: &[u8]) -> Result<Relaunch, String> {
    // …/Tarn.app/Contents/MacOS/tarn → …/Tarn.app
    let exe = current_exe();
    let app = exe.ancestors().nth(3).map(Path::to_path_buf).ok_or("couldn't find the app bundle")?;
    let parent = app.parent().ok_or("couldn't find the app folder")?.to_path_buf();
    if app.to_string_lossy().contains("/AppTranslocation/") {
        return Err(MOVE_TO_APPS.into());
    }
    // Fast path: unpack next to the app and swap with two renames.
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let work = parent.join(format!("tarn-update-{}-{nanos}", std::process::id()));
    let mut db = std::fs::DirBuilder::new();
    std::os::unix::fs::DirBuilderExt::mode(&mut db, 0o700);
    match db.create(&work) {
        Ok(()) => {
            let r = (|| {
                let new = work.join("new");
                unpack_app(bytes, &new)?;
                let old = work.join("old");
                match std::fs::rename(&app, &old) {
                    Ok(()) => {}
                    Err(e) if denied(&e) => return swap_as_admin(&app, &new),
                    Err(e) => return Err(format!("couldn't move the old app ({e})")),
                }
                if let Err(e) = std::fs::rename(&new, &app) {
                    let _ = std::fs::rename(&old, &app);
                    return Err(format!("couldn't put the new app in place ({e})"));
                }
                Ok(())
            })();
            let _ = std::fs::remove_dir_all(&work);
            r.map(|_| Relaunch::Bundle(app))
        }
        Err(e) if read_only(&e, &app) => Err(MOVE_TO_APPS.into()),
        // No write access to the Applications folder: unpack in our own temp
        // folder and let an administrator put it in place.
        Err(e) if denied(&e) => {
            let tmp = private_dir(&std::env::temp_dir(), "update")?;
            let r = (|| {
                let new = tmp.join("Tarn.app");
                unpack_app(bytes, &new)?;
                swap_as_admin(&app, &new)
            })();
            let _ = std::fs::remove_dir_all(&tmp);
            r.map(|_| Relaunch::Bundle(app))
        }
        Err(e) => Err(format!("couldn't write next to the app ({e})")),
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
fn install_bytes(_u: &Update, _bytes: &[u8]) -> Result<Relaunch, String> {
    Err("Updates aren't supported on this system".into())
}

/// Download (with progress in thousandths), verify, install.
pub async fn download_install(http: reqwest::Client, u: Update, prog: Arc<AtomicU32>) -> Result<Relaunch, String> {
    let mut r = http.get(&u.platform.url).send().await.map_err(|e| format!("the download failed ({e})"))?;
    if !r.status().is_success() {
        return Err(format!("the download failed (HTTP {})", r.status()));
    }
    let total = r.content_length().unwrap_or(0);
    let mut buf: Vec<u8> = Vec::with_capacity(total as usize);
    while let Some(c) = r.chunk().await.map_err(|e| format!("the download stopped ({e})"))? {
        buf.extend_from_slice(&c);
        tarn_lib::netstats::add(tarn_lib::netstats::Kind::Other, c.len());
        if total > 0 {
            prog.store(((buf.len() as f64 / total as f64).min(1.) * 1000.) as u32, Ordering::Relaxed);
        }
    }
    prog.store(1000, Ordering::Relaxed);
    verify(&buf, &u.platform.signature, &u.version).map_err(|e| format!("the download didn't pass the signature check ({e})"))?;
    tauri::async_runtime::spawn_blocking(move || install_bytes(&u, &buf)).await.map_err(|e| format!("the installer stopped ({e})"))?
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
                        "cancelled" => tr("Update cancelled."),
                        "not-authorized" => tr("Couldn't get permission to install the update. Check your password and try again."),
                        // A whole sentence already says what to do.
                        _ if e.starts_with(char::is_uppercase) => tr(&e),
                        _ => trf("Couldn't install the update: {reason}. Try again, or download it from the releases page.", &[("reason", e.trim_end_matches('.'))]),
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
            card = card.child(div().mb(px(12.)).child(ui::txt(13., 18., 400., t.danger).child(self.upd.err.clone())));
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
        let failed = !self.upd.err.is_empty() && !inst;
        let releases = failed.then(|| {
            base("upd-releases")
                .text_color(t.text_2)
                .cursor_pointer()
                .hover(move |s| s.bg(hv).text_color(tx))
                .child(tr("Releases page").to_string())
                .on_click(|_, _, cx| cx.open_url(RELEASES))
        });
        card = card.child(div().flex().justify_end().gap(px(8.)).mt(px(8.)).children(releases).child(later).child(go));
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
                .child(crate::ui::overlay_mark("update"))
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

