//! Spotify Soloist: Spotify's own headless player, which makes the sound of
//! Spotify songs in Tarn.
//!
//! Soloist is a closed program from Spotify that may not be passed on, so
//! Tarn downloads it from Spotify once the user saves their Soloist key, and
//! again when a build expires (after 90 days, exit code 10). The key goes
//! straight to `soloist setup-api-key`, which keeps it; Tarn doesn't. It runs
//! as a child process with its WebSocket API on 127.0.0.1. The first time,
//! the user picks "Tarn" in a Spotify app's list of devices.
//!
//! Soloist plays to the speakers itself. While it does, Tarn's own player
//! runs a silent stand-in ([`silence`]), so the queue, seeking, "next", the
//! media keys and everything else work as for any song. The two are kept
//! together by [`decide`]: Tarn says what to play, Soloist says where it is.
//!
//! Playlists of others are different: Spotify doesn't tell apps their songs,
//! but Soloist plays them. [`play_context`] starts one there and Tarn's queue
//! is filled from what Soloist says comes next.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use futures::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

use super::auth;
use crate::models::Track;

/// The name in Spotify's list of devices.
pub const DEVICE: &str = "Tarn";
/// The stand-in goes on this much longer than the song: Soloist ends it.
const SPARE: f64 = 4.0;

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    /// No key saved.
    Off,
    /// Spotify has no Soloist for this computer.
    Unsupported,
    /// Percent.
    Downloading(u8),
    Starting,
    /// Waiting for the user to pick "Tarn" in a Spotify app.
    NeedsPairing,
    /// It was picked, and is signing in.
    Pairing,
    /// It was picked, and Spotify turned the sign-in down: nearly always the key.
    Refused,
    Ready,
    Failed(String),
}

#[derive(Clone, Debug, Default)]
struct Remote {
    connected: bool,
    logged_in: bool,
    active: bool,
    status: String,
    uri: String,
    position_ms: f64,
    at_ms: f64,
    speed: f64,
    /// Its clock is this much behind this computer's (when that is a lot).
    skew: f64,
    /// When it last logged that a song broke off.
    broke: f64,
    quality: String,
    /// What it is playing and what comes next, as it tells them.
    item: Option<Track>,
    upcoming: Vec<Track>,
}

impl Remote {
    /// Nothing known yet, but for how its clock runs.
    fn blank(&self) -> Self {
        Self { skew: self.skew, ..Default::default() }
    }

    fn playing(&self) -> bool {
        matches!(self.status.as_str(), "playing" | "buffering")
    }

    fn position(&self, now_ms: f64) -> f64 {
        let mut ms = self.position_ms;
        if self.status == "playing" && self.at_ms > 0.0 {
            ms += (now_ms - self.at_ms).max(0.0) * self.speed;
        }
        ms / 1000.0
    }
}

fn now_ms() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as f64).unwrap_or(0.0)
}

struct Shared {
    status: Status,
    remote: Remote,
    tx: Option<mpsc::UnboundedSender<String>>,
    /// The process, to stop it from anywhere.
    pid: Option<u32>,
    /// The last thing Soloist complained about.
    said: String,
    /// Since it started: a Spotify app looked at it, and one picked it.
    seen: bool,
    asked: Option<Instant>,
}

fn shared() -> std::sync::MutexGuard<'static, Shared> {
    static S: OnceLock<Mutex<Shared>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Shared { status: Status::Off, remote: Remote::default(), tx: None, pid: None, said: String::new(), seen: false, asked: None }))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn set_status(s: Status) {
    let mut g = shared();
    if g.status == s {
        return;
    }
    if !matches!((&g.status, &s), (Status::Downloading(_), Status::Downloading(_))) {
        crate::diag::log(format!("soloist: {s:?}"));
    }
    g.status = s;
    drop(g);
    super::changed();
}

pub fn status() -> Status {
    shared().status.clone()
}

/// Running and paired: Spotify songs can play.
pub fn ready() -> bool {
    let g = shared();
    g.remote.connected && g.remote.logged_in
}

/// Waiting to be picked, and no Spotify app has reached it: something, mostly
/// a firewall, is in the way.
pub fn unseen() -> bool {
    let g = shared();
    g.status == Status::NeedsPairing && !g.seen
}

/// "lossless", "very_high"…: what is playing now.
pub fn quality() -> Option<String> {
    let g = shared();
    (g.remote.playing() && !g.remote.quality.is_empty()).then(|| g.remote.quality.clone())
}

/// Ready, waiting a little when Tarn has only just started it.
pub async fn wait_ready(max: Duration) -> bool {
    let t = Instant::now();
    while !ready() {
        if !matches!(status(), Status::Starting) || t.elapsed() >= max {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    true
}

/// Why a Spotify song can't play now, for the user.
pub fn why_not() -> &'static str {
    match status() {
        Status::Off => "Spotify: add your Soloist key in Settings to hear Spotify songs",
        Status::Unsupported => "Spotify has no player for this kind of computer",
        Status::Downloading(_) => "Spotify's player is still downloading",
        Status::NeedsPairing | Status::Pairing => "Spotify: pick “Tarn” in the devices list of the Spotify app first",
        Status::Refused => "Spotify refused the Soloist key. See Settings",
        _ => "Spotify's player isn't working. See Settings",
    }
}

fn archive() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some("soloist_release_osx_arm64.tar.gz"),
        ("linux", "x86_64") => Some("soloist_release_x86_64.tar.gz"),
        ("linux", "aarch64") => Some("soloist_release_arm64.tar.gz"),
        ("linux", "arm") => Some("soloist_release_arm32.tar.gz"),
        ("windows", "x86_64") => Some("soloist_release_windows_x86_64.zip"),
        _ => None,
    }
}

pub fn supported() -> bool {
    archive().is_some()
}

fn base() -> PathBuf {
    auth::dir().join("soloist")
}

fn exe() -> PathBuf {
    base().join("bin").join(if cfg!(windows) { "soloist.exe" } else { "soloist" })
}

fn data() -> PathBuf {
    base().join("data")
}

/// There while a key is saved (the key itself is Soloist's to keep).
fn marker() -> PathBuf {
    base().join("key-saved")
}

/// There once it has been signed in.
fn paired() -> PathBuf {
    base().join("paired")
}

pub fn has_key() -> bool {
    marker().is_file()
}

/// Which run is the current one; a new number ends the others.
static RUN: AtomicU64 = AtomicU64::new(0);
static ON: AtomicBool = AtomicBool::new(false);
/// It was stopped only to be started afresh.
static AGAIN: AtomicBool = AtomicBool::new(false);

/// Start Soloist afresh, when it is stuck.
fn restart() {
    let Some(pid) = shared().pid else { return };
    AGAIN.store(true, Ordering::SeqCst);
    std::thread::spawn(move || kill(pid));
}

pub(super) fn init() {
    if !supported() {
        set_status(Status::Unsupported);
    }
}

/// Run Soloist (Spotify is the source, or is being set up), or stop it.
pub fn want(on: bool) {
    let on = on && supported() && has_key();
    if ON.swap(on, Ordering::SeqCst) == on {
        return;
    }
    let run = RUN.fetch_add(1, Ordering::SeqCst) + 1;
    stop();
    if on {
        set_status(Status::Starting);
        tauri::async_runtime::spawn(supervise(run));
    } else if supported() {
        set_status(Status::Off);
    }
}

/// Soloist takes any text for a key and only fails later, while pairing.
fn check_key(key: &str) -> Result<()> {
    if key.len() == 32 && key.chars().all(|c| c.is_ascii_hexdigit()) {
        bail!("Spotify: that's the Client ID or Client Secret. The Soloist key is on another page and starts with spak_");
    }
    if !key.starts_with("spak_") || key.len() < 12 || key.len() > 4096 || !key.chars().all(|c| c.is_ascii_graphic()) {
        bail!("Spotify: that isn't a Soloist key. It starts with spak_");
    }
    Ok(())
}

/// Save the user's key, fetching Soloist if needed, and start it.
pub async fn set_key(key: &str) -> Result<()> {
    let key = key.trim();
    check_key(key)?;
    if !supported() {
        bail!(why_not());
    }
    want(false);
    let r = async {
        if !exe().is_file() {
            install().await?;
        }
        // A session made with another key doesn't work with this one, and one
        // that was turned down spoils the next try.
        tokio::task::spawn_blocking(|| {
            stop_stale();
            wipe(&data());
            let _ = std::fs::remove_file(paired());
        })
        .await?;
        std::fs::create_dir_all(data())?;
        save_key(key).await?;
        std::fs::write(marker(), b"")?;
        anyhow::Ok(())
    }
    .await;
    if let Err(e) = r {
        set_status(Status::Failed(e.to_string()));
        return Err(e);
    }
    want(true);
    Ok(())
}

/// Remove Soloist with its key, its Spotify session and its cache.
pub fn remove() {
    want(false);
    wipe(&base());
    if supported() {
        set_status(Status::Off);
    }
}

/// Delete a folder Soloist used. Its files are in use until it is gone.
fn wipe(dir: &Path) {
    for _ in 0..10 {
        if std::fs::remove_dir_all(dir).is_ok() || !dir.exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

/// The key goes in on stdin, never on a command line others can read.
async fn save_key(key: &str) -> Result<()> {
    let mut cmd = tokio::process::Command::new(exe());
    crate::ytdlp::silence_tokio(&mut cmd);
    let mut child = cmd
        .arg("setup-api-key")
        .arg("--data-dir")
        .arg(data())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("Spotify's player doesn't start")?;
    if let Some(mut i) = child.stdin.take() {
        i.write_all(format!("{key}\n").as_bytes()).await?;
    }
    let out = tokio::time::timeout(Duration::from_secs(30), child.wait_with_output()).await.map_err(|_| anyhow!("Spotify's player didn't take the key"))??;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or_default().replace(key, "<key>");
        crate::diag::log(format!("soloist: setup-api-key {}: {why}", out.status));
        bail!("Spotify's player didn't take the key");
    }
    Ok(())
}

fn current(run: u64) -> bool {
    RUN.load(Ordering::SeqCst) == run
}

/// Stop the process now (also when Tarn quits).
pub fn stop() {
    let pid = {
        let mut g = shared();
        g.tx = None;
        g.remote = g.remote.blank();
        g.pid.take()
    };
    if let Some(pid) = pid {
        kill(pid);
    }
}

fn quiet(program: &str) -> std::process::Command {
    let mut c = std::process::Command::new(program);
    crate::ytdlp::silence_std(&mut c);
    c.stdout(Stdio::null()).stderr(Stdio::null());
    c
}

fn kill(pid: u32) {
    #[cfg(unix)]
    let _ = quiet("kill").arg(pid.to_string()).status();
    #[cfg(windows)]
    let _ = quiet("taskkill").args(["/PID", &pid.to_string(), "/F"]).status();
}

/// The process with this id is a Soloist. Ids are used again, so a number
/// left in a file may belong to something else by now.
fn is_soloist(pid: u32) -> bool {
    #[cfg(unix)]
    let out = quiet("ps").args(["-p", &pid.to_string(), "-o", "comm="]).stdout(Stdio::piped()).output();
    #[cfg(windows)]
    let out = quiet("tasklist").args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"]).stdout(Stdio::piped()).output();
    out.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).to_lowercase().contains("soloist"))
}

/// One left by a Tarn that crashed holds the data folder: stop it.
fn stop_stale() {
    let Some(pid) = std::fs::read_to_string(data().join("soloist.pid")).ok().and_then(|s| s.trim().parse().ok()) else { return };
    if is_soloist(pid) {
        kill(pid);
        std::thread::sleep(Duration::from_millis(400));
    }
}

async fn supervise(run: u64) {
    let mut wait = 1;
    let mut renewed = false;
    while current(run) {
        let started = Instant::now();
        let r = run_once(run).await;
        if !current(run) {
            return;
        }
        {
            let mut g = shared();
            g.remote = g.remote.blank();
            g.tx = None;
            g.pid = None;
        }
        if AGAIN.swap(false, Ordering::SeqCst) {
            // Spoiled files in there stop a song too. The sign-in is elsewhere.
            let _ = tokio::task::spawn_blocking(|| wipe(&base().join("cache"))).await;
            continue;
        }
        match r {
            Ok(10) if !renewed => {
                crate::diag::log("soloist: this build has expired, getting the current one");
                renewed = true;
                let _ = std::fs::remove_file(exe());
                continue;
            }
            Ok(code) => {
                let said = shared().said.clone();
                set_status(Status::Failed(if said.is_empty() { format!("it stopped (code {code})") } else { said }));
            }
            Err(e) => set_status(Status::Failed(e.to_string())),
        }
        if started.elapsed() > Duration::from_secs(600) {
            (wait, renewed) = (1, false);
        }
        tokio::time::sleep(Duration::from_secs(wait)).await;
        wait = (wait * 2).min(120);
    }
}

/// Run Soloist until it exits; its exit code.
async fn run_once(run: u64) -> Result<i32> {
    if !exe().is_file() {
        install().await?;
    }
    set_status(Status::Starting);
    let (data, cache) = (data(), base().join("cache"));
    std::fs::create_dir_all(&data)?;
    std::fs::create_dir_all(&cache)?;
    tokio::task::spawn_blocking(stop_stale).await?;
    let port_file = data.join("ws.port");
    let _ = std::fs::remove_file(&port_file);
    if !current(run) {
        return Ok(0);
    }
    let mut cmd = tokio::process::Command::new(exe());
    crate::ytdlp::silence_tokio(&mut cmd);
    cmd.args(["--device-name", DEVICE, "--integrator-name", "Tarn", "--ws", "127.0.0.1:0", "--cache-size", "1000"])
        .args((!paired().exists()).then_some("--verbose"))
        .arg("--data-dir")
        .arg(&data)
        .arg("--cache-dir")
        .arg(&cache)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd.spawn().context("Spotify's player doesn't start")?;
    {
        let mut g = shared();
        g.pid = child.id();
        g.said.clear();
        (g.seen, g.asked) = (false, None);
    }
    let _ = child.stdout.take().map(listen);
    let _ = child.stderr.take().map(listen);
    let started = Instant::now();
    let port = loop {
        if let Some(p) = std::fs::read_to_string(&port_file).ok().and_then(|s| s.trim().parse::<u16>().ok()) {
            break p;
        }
        if let Some(code) = child.try_wait()? {
            return Ok(code.code().unwrap_or(1));
        }
        if started.elapsed() > Duration::from_secs(20) {
            let _ = child.kill().await;
            bail!("it didn't open its control port");
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let talk = tokio::spawn(async move {
        // The connection may drop on its own; Soloist goes on playing.
        while current(run) {
            if let Err(e) = connect(port, run).await {
                crate::diag::log(format!("soloist: {e}"));
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    });
    let code = child.wait().await;
    talk.abort();
    Ok(code?.code().unwrap_or(1))
}

/// What Soloist only says in its log.
#[derive(Clone, Copy, Debug, PartialEq)]
enum News {
    /// A Spotify app asked what it is.
    Seen,
    /// It was picked in one.
    Asked,
    /// Spotify didn't sign it in.
    Refused,
}

fn news(line: &str) -> Option<News> {
    let l = line.to_lowercase();
    let has = |all: &[&str]| all.iter().any(|w| l.contains(w));
    if has(&["received adduser"]) {
        Some(News::Asked)
    } else if has(&["received getinfo"]) {
        Some(News::Seen)
    } else if has(&["login failed", "session_access_denied", "session_auth_code_grant_failure", "session_auth_info_not_found", "session creation via connect failed", "connect session creation failed"]) {
        Some(News::Refused)
    } else {
        None
    }
}

/// Before pairing it tells everything; this much of it helps.
fn worth_noting(line: &str) -> bool {
    let l = line.to_lowercase();
    ["error", "fail", "denied", "warn", "login", "zeroconf", "expired", "api key", "api-key", "ready", "running", "soloist "].iter().any(|w| l.contains(w))
}

fn heard(n: News) {
    let mut g = shared();
    match n {
        News::Seen => {
            let first = !std::mem::replace(&mut g.seen, true);
            drop(g);
            if first {
                super::changed();
            }
        }
        News::Asked => {
            let at = Instant::now();
            (g.seen, g.asked) = (true, Some(at));
            drop(g);
            set_status(Status::Pairing);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(45)).await;
                if shared().asked == Some(at) && status() == Status::Pairing {
                    crate::diag::log("soloist: picked, but it never signed in");
                    set_status(Status::Failed("Tarn was picked, but Spotify never finished connecting. Pick it again, or change the key".into()));
                }
            });
        }
        News::Refused if g.status == Status::Ready => {}
        News::Refused if g.asked.is_none() && paired().exists() => {
            // Its saved sign-in, tried once at the start: without internet yet
            // that fails too, and it wouldn't try again by itself.
            g.said = "Spotify didn't sign it in. Trying again".into();
            let pid = g.pid;
            drop(g);
            if let Some(pid) = pid {
                std::thread::spawn(move || kill(pid));
            }
        }
        News::Refused => {
            drop(g);
            set_status(Status::Refused);
        }
    }
}

/// Windows: let Spotify apps of this network reach Soloist. Asks for an
/// administrator, and takes away the rule that blocks it, which Windows makes
/// when its own question about it is dismissed.
#[cfg(windows)]
pub fn allow_in_firewall() {
    use windows::core::{w, HSTRING, PCWSTR};
    let exe = exe();
    let run = format!(
        r#"/d /s /c "netsh advfirewall firewall delete rule name=all dir=in program="{0}" & netsh advfirewall firewall add rule name="Tarn: Spotify" dir=in action=allow program="{0}" remoteip=localsubnet profile=any enable=yes""#,
        exe.display()
    );
    // SAFETY: plain strings that outlive the call.
    let r = unsafe { windows::Win32::UI::Shell::ShellExecuteW(None, w!("runas"), w!("cmd.exe"), &HSTRING::from(run), PCWSTR::null(), windows::Win32::UI::WindowsAndMessaging::SW_HIDE) };
    crate::diag::log(format!("soloist: firewall rule asked for ({})", r.0 as isize));
}

/// Soloist's own messages go in Tarn's log.
fn listen(out: impl tokio::io::AsyncRead + Unpin + Send + 'static) {
    tokio::spawn(async move {
        let mut lines = tokio::io::BufReader::new(out).lines();
        while let Ok(Some(l)) = lines.next_line().await {
            let l = l.trim();
            if l.is_empty() {
                continue;
            }
            let news = news(l);
            if !worth_noting(l) && news.is_none() {
                continue;
            }
            // Neither keys nor tokens go in the log, which people share.
            let l: String = l.split(' ').map(|w| if w.contains("spak_") || w.len() > 64 { "<secret>" } else { w }).collect::<Vec<_>>().join(" ");
            // Spotify apps look at it every few seconds.
            if news != Some(News::Seen) || !shared().seen {
                crate::diag::log(format!("soloist: {l}"));
            }
            match news {
                Some(n) => heard(n),
                None if l.to_lowercase().contains("error") => {
                    let mut g = shared();
                    if l.to_lowercase().contains("player error") {
                        g.remote.broke = now_ms();
                    }
                    g.said = l.chars().take(160).collect();
                }
                None => {}
            }
        }
    });
}

/// Download and unpack the official build.
async fn install() -> Result<()> {
    let name = archive().ok_or_else(|| anyhow!(why_not()))?;
    let host = "https://soloist-builds.spotifycdn.com".to_string();
    #[cfg(debug_assertions)]
    let host = std::env::var("TARN_SOLOIST_HOST").unwrap_or(host);
    let url = format!("{host}/{name}");
    crate::diag::log(format!("soloist: downloading {url}"));
    set_status(Status::Downloading(0));
    let r = reqwest::Client::builder().connect_timeout(Duration::from_secs(20)).read_timeout(Duration::from_secs(60)).build()?.get(&url).send().await;
    let r = r.and_then(|r| r.error_for_status()).map_err(|e| {
        crate::diag::log(format!("soloist: download: {e}"));
        anyhow!("Spotify's player couldn't be downloaded")
    })?;
    let total = r.content_length().unwrap_or(0);
    let mut bytes = Vec::with_capacity(total as usize);
    let mut body = r.bytes_stream();
    while let Some(part) = body.next().await {
        bytes.extend_from_slice(&part.context("Spotify's player couldn't be downloaded")?);
        if total > 0 {
            set_status(Status::Downloading((bytes.len() as u64 * 100 / total) as u8));
        }
    }
    let base = base();
    tokio::task::spawn_blocking(move || unpack(&base, name, &bytes)).await??;
    let mut cmd = tokio::process::Command::new(exe());
    crate::ytdlp::silence_tokio(&mut cmd);
    let v = cmd.arg("--version").output().await.context("Spotify's player doesn't start")?;
    crate::diag::log(format!("soloist: installed {}", String::from_utf8_lossy(&v.stdout).lines().next().unwrap_or_default()));
    Ok(())
}

fn unpack(base: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    let tmp = base.join("download");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp)?;
    if name.ends_with(".zip") {
        let file = tmp.join(name);
        std::fs::write(&file, bytes)?;
        // Windows' own tar reads zip files; another one first in PATH may not.
        let own = std::env::var_os("SystemRoot").map(|r| Path::new(&r).join("System32").join("tar.exe")).filter(|p| p.is_file());
        let tar = own.as_deref().and_then(Path::to_str).unwrap_or("tar");
        if !quiet(tar).arg("-xf").arg(&file).arg("-C").arg(&tmp).status()?.success() {
            bail!("Spotify's player couldn't be unpacked");
        }
    } else {
        tar::Archive::new(flate2::read::GzDecoder::new(bytes)).unpack(&tmp).context("Spotify's player couldn't be unpacked")?;
    }
    let to = exe();
    let want = to.file_name().unwrap_or_default().to_os_string();
    let found = find(&tmp, &want).ok_or_else(|| anyhow!("Spotify's player couldn't be unpacked"))?;
    // Anything it came with stays beside it.
    let (from, bin) = (found.parent().unwrap_or(&tmp).to_path_buf(), base.join("bin"));
    let _ = std::fs::remove_file(tmp.join(name));
    let _ = std::fs::remove_dir_all(&bin);
    std::fs::rename(&from, &bin)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&to, std::fs::Permissions::from_mode(0o755))?;
    }
    let _ = std::fs::remove_dir_all(&tmp);
    Ok(())
}

fn find(dir: &Path, name: &std::ffi::OsStr) -> Option<PathBuf> {
    std::fs::read_dir(dir).ok()?.flatten().find_map(|e| {
        let p = e.path();
        if p.is_dir() {
            find(&p, name)
        } else {
            (p.file_name() == Some(name)).then_some(p)
        }
    })
}

/// Talk to Soloist until the connection closes.
async fn connect(port: u16, run: u64) -> Result<()> {
    use tokio_tungstenite::tungstenite::Message;
    let (ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}")).await.context("can't reach it")?;
    let (mut write, mut read) = ws.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    {
        let mut g = shared();
        g.tx = Some(tx);
        g.remote = Remote { connected: true, ..g.remote.blank() };
    }
    send("get_auth_state", json!({}));
    // A whole state now and then, in case an event went missing.
    let mut tick = tokio::time::interval(Duration::from_secs(4));
    loop {
        tokio::select! {
            m = rx.recv() => match m {
                Some(m) => write.send(Message::Text(m.into())).await?,
                None => return Ok(()),
            },
            m = read.next() => match m {
                Some(Ok(Message::Text(t))) => {
                    if !current(run) {
                        return Ok(());
                    }
                    if let Ok(v) = serde_json::from_str::<Value>(&t) {
                        on_event(&v);
                    }
                }
                Some(Ok(Message::Close(_))) | None => {
                    shared().remote.connected = false;
                    return Ok(());
                }
                Some(Ok(_)) => {}
                Some(Err(e)) => {
                    shared().remote.connected = false;
                    return Err(e.into());
                }
            },
            _ = tick.tick() => {
                if shared().remote.logged_in {
                    send("get_state", json!({}));
                }
            }
        }
    }
}

fn on_event(v: &Value) {
    let mut g = shared();
    let was = g.remote.logged_in;
    let known = g.status == Status::Ready || g.status == Status::NeedsPairing;
    let before = (g.remote.status.clone(), g.remote.active);
    apply(&mut g.remote, v, now_ms());
    if before != (g.remote.status.clone(), g.remote.active) && !g.remote.status.is_empty() {
        let r = &g.remote;
        crate::diag::log(format!("soloist: {} at {:.1} s{}", r.status, r.position(now_ms()), if r.active { "" } else { ", another device has it" }));
    }
    if v["type"] == "error" {
        let m = v["message"].as_str().unwrap_or_default().to_string();
        crate::diag::log(format!("soloist: error: {m}"));
        g.said = m;
    }
    let is = g.remote.logged_in;
    drop(g);
    if v["type"] == "auth_state" || is != was || !known && is {
        if is {
            let _ = std::fs::write(paired(), b"");
            set_status(Status::Ready);
        } else if !matches!(status(), Status::Pairing | Status::Refused) {
            // Those two say more than "not signed in".
            set_status(Status::NeedsPairing);
        }
    }
}

fn set_item(r: &mut Remote, item: &Value) {
    r.uri = item["uri"].as_str().unwrap_or_default().to_string();
    r.item = entity(item);
}

/// A song as Soloist describes it.
fn entity(v: &Value) -> Option<Track> {
    let id = v["uri"].as_str().filter(|u| u.starts_with("spotify:track:"))?;
    let d = &v["decorations"];
    let name = |e: &Value| e.pointer("/decorations/identity/name").and_then(Value::as_str).map(str::to_string);
    let covers = d.pointer("/visual_identity/cover").and_then(Value::as_array);
    let cover = ["default", "large", "xlarge", "small"]
        .iter()
        .find_map(|size| covers?.iter().find(|c| c["size"] == *size)?["url"].as_str())
        .map(str::to_string);
    let by: Vec<&Value> = d["creators"].as_array().into_iter().flatten().map(|c| &c["entity"]).filter(|e| name(e).is_some()).collect();
    let album = &d["parent"]["entity"];
    Some(Track {
        id: id.to_string(),
        title: d.pointer("/identity/name")?.as_str()?.to_string(),
        artists: by.iter().filter_map(|e| name(e)).collect(),
        artist_ids: by.iter().map(|e| e["uri"].as_str().unwrap_or_default().to_string()).collect(),
        album: name(album),
        album_id: album["uri"].as_str().filter(|u| !u.is_empty()).map(str::to_string),
        duration: d.pointer("/playback/duration_ms").and_then(Value::as_u64).map(|ms| ((ms + 500) / 1000) as u32),
        cover,
        ..Default::default()
    })
}

fn apply(r: &mut Remote, v: &Value, now: f64) {
    match v["type"].as_str().unwrap_or_default() {
        "auth_state" => r.logged_in = v["logged_in"].as_bool().unwrap_or(false),
        // Only sent to someone signed in.
        "playback_state" => {
            r.logged_in = true;
            set_item(r, &v["item"]);
        }
        "track_changed" => set_item(r, &v["item"]),
        "queue_changed" => {
            r.upcoming = v["upcoming"].as_array().into_iter().flatten().filter_map(|e| entity(&e["item"])).collect();
        }
        _ => {}
    }
    if let Some(a) = v["is_active"].as_bool() {
        r.active = a;
    }
    if let Some(s) = v["status"].as_str() {
        r.status = s.to_string();
    }
    if let Some(q) = v.pointer("/audio_quality/tier").and_then(Value::as_str) {
        r.quality = q.to_string();
    }
    if let Some(ms) = v.pointer("/position/position_ms").and_then(Value::as_f64) {
        r.position_ms = ms;
        let at = v.pointer("/position/timestamp_ms").and_then(Value::as_f64);
        if let Some(at) = at.filter(|_| v["type"] == "position_sync") {
            // Sent the moment it happens. A clock that is off by more than a
            // message takes would put the song somewhere else.
            r.skew = Some(now - at).filter(|d| d.abs() > 1500.0).unwrap_or(0.0);
        }
        r.at_ms = at.map_or(now, |at| (at + r.skew).min(now));
        r.speed = v.pointer("/position/speed").and_then(Value::as_f64).unwrap_or(1.0);
    }
}

fn send(command: &str, extra: Value) {
    let mut m = json!({ "type": "command", "command": command });
    if let (Some(o), Value::Object(e)) = (m.as_object_mut(), extra) {
        o.extend(e);
    }
    if let Some(tx) = &shared().tx {
        let _ = tx.send(m.to_string());
    }
}

// ---- keeping the two together ----------------------------------------------

/// What Tarn's player is doing. `song`: the current one, when it is Spotify's.
#[derive(Clone, Debug, Default)]
struct Local {
    song: Option<String>,
    /// Changes with every new play, also of the same song.
    gen: u64,
    /// Changes when the user seeks.
    seeks: u64,
    playing: bool,
    loading: bool,
    position: f64,
    duration: f64,
    volume: u32,
    /// Soloist is in a playlist of its own ([`play_context`]).
    follow: bool,
    /// The song after this one in Tarn's queue.
    next: Option<String>,
    title: String,
    /// Soloist wasn't started afresh a moment ago.
    may_restart: bool,
}

#[derive(Clone, Debug, PartialEq)]
enum Act {
    Tell(&'static str, Value),
    /// Move Tarn's clock, which isn't a seek.
    Clock(f64),
    /// The song is over.
    End,
    Pause,
    Resume,
    /// Soloist is stuck: start it afresh.
    Restart,
    /// Soloist doesn't play it, or stopped in the middle (true).
    GiveUp(bool),
}

#[derive(Default)]
struct Link {
    key: Option<(String, u64)>,
    stage: Stage,
    seeks: u64,
    /// What Tarn's player last did, to know who changed first.
    playing: bool,
    volume: Option<u32>,
    /// Nothing Soloist says counts until then: it is still doing as told.
    settle: f64,
    /// Tarn is the one that made Soloist play.
    ours: bool,
    /// What Soloist calls the song, when that isn't its id: Spotify plays
    /// another copy where the one asked for isn't available.
    alias: String,
    /// What it was playing when last asked for something.
    before: String,
    /// How far the song was really heard: where it goes on after a stop.
    good: f64,
    /// Told to go there; it may not have listened while it was loading.
    aim: Option<f64>,
    /// Standing still, or playing something else, since then.
    still: Option<f64>,
    /// Times it was put right, and where in the song that was last.
    fixes: u8,
    fixed_at: f64,
    /// Soloist went away and is back.
    back: bool,
}

/// No sound for this long is a stop: before the song is first heard, in the
/// middle of it, and when Soloist itself says it plays nothing.
const SLOW_START: f64 = 12_000.0;
const STUCK: f64 = 8_000.0;
const STOPPED: f64 = 2_500.0;

#[derive(Default, Clone, Copy, Debug, PartialEq)]
enum Stage {
    /// Not asked for yet.
    #[default]
    Idle,
    /// Asked for at a time, to start at a position; asked this many times.
    Asked(f64, f64, u8),
    Playing,
    /// It ended; Tarn's player is moving on.
    Over,
}

/// What Soloist plays is another copy of the song, not some other one.
fn same_song(r: &Remote, p: &Local) -> bool {
    let Some(t) = &r.item else { return true };
    let len = t.duration.map_or(0.0, f64::from);
    len == 0.0 || p.duration == 0.0 || (len - p.duration).abs() < 5.0 || t.title.eq_ignore_ascii_case(&p.title)
}

/// What to do next. `now` in milliseconds.
fn decide(l: &mut Link, r: &Remote, p: &Local, now: f64) -> Vec<Act> {
    let mut out = Vec::new();
    let Some(song) = &p.song else {
        if l.ours && r.playing() {
            out.push(Act::Tell("pause", json!({})));
        }
        *l = Link { volume: l.volume, ..Default::default() };
        return out;
    };
    let key = (song.clone(), p.gen);
    if l.key.as_ref() != Some(&key) {
        *l = Link { key: Some(key), seeks: p.seeks, volume: l.volume, ours: l.ours, ..Default::default() };
        if p.follow && r.playing() && r.uri == *song && p.position < 3.0 {
            // Soloist went on to it by itself.
            (l.stage, l.playing, l.ours, l.settle) = (Stage::Playing, true, true, now + 600.0);
        }
    }
    let is_it = r.uri == *song || !l.alias.is_empty() && r.uri == l.alias;
    if l.volume != Some(p.volume) {
        l.volume = Some(p.volume);
        out.push(Act::Tell("set_volume", json!({ "volume": p.volume })));
    }
    if p.loading {
        return out;
    }
    let ask = |l: &mut Link, at: f64, times: u8, out: &mut Vec<Act>| {
        if !r.active {
            out.push(Act::Tell("activate", json!({})));
        }
        if p.follow && times == 1 && at < 1.0 && r.upcoming.first().is_some_and(|t| t.id == *song) {
            // Keeps Soloist in the playlist.
            out.push(Act::Tell("skip_next", json!({})));
        } else {
            out.push(Act::Tell("play", json!({ "uri": song })));
        }
        l.before = r.uri.clone();
        l.stage = Stage::Asked(now, at, times);
        l.ours = true;
        l.playing = true;
        (l.good, l.aim, l.still) = (at, None, None);
    };
    // It doesn't go on by itself: ask again, then with a fresh Soloist.
    let fix = |l: &mut Link, out: &mut Vec<Act>| {
        let at = l.good;
        if at > l.fixed_at + 20.0 {
            l.fixes = 0;
        }
        (l.fixes, l.fixed_at) = (l.fixes + 1, at);
        match l.fixes {
            1 => ask(l, at, 1, out),
            2 if p.may_restart => {
                out.push(Act::Restart);
                l.stage = Stage::Asked(now, at, 1);
                l.still = None;
            }
            _ => {
                out.push(Act::GiveUp(at > 1.0));
                (l.stage, l.fixes, l.still) = (Stage::Idle, 0, None);
            }
        }
    };
    if std::mem::take(&mut l.back) && p.playing && !matches!(l.stage, Stage::Idle | Stage::Over) {
        let at = l.good;
        ask(l, at, 1, &mut out);
        return out;
    }
    match l.stage {
        Stage::Idle => {
            if p.playing {
                ask(l, p.position, 1, &mut out);
            } else if l.ours && r.playing() && now >= l.settle {
                // The song before goes on until the new one is asked for.
                out.push(Act::Tell("pause", json!({})));
                l.settle = now + 1500.0;
            }
        }
        Stage::Asked(since, mut at, times) => {
            if p.seeks != l.seeks {
                l.seeks = p.seeks;
                at = p.position;
                l.good = at;
                l.stage = Stage::Asked(since, at, times);
            }
            // The song before may still be reported for a moment.
            let other = !is_it && !r.uri.is_empty() && (r.uri != l.before || r.position(now) < 3.0);
            if other && r.playing() && r.at_ms >= since - 500.0 && !same_song(r, p) {
                // It can't play this one and went on to one of its own choice.
                if now - *l.still.get_or_insert(now) > 1000.0 {
                    out.push(Act::GiveUp(false));
                    (l.stage, l.still) = (Stage::Idle, None);
                }
                return out;
            }
            let new = is_it || other;
            if new && r.playing() && r.at_ms >= since - 500.0 {
                if !is_it {
                    l.alias = r.uri.clone();
                }
                l.stage = Stage::Playing;
                l.settle = now + 600.0;
                l.playing = true;
                l.still = None;
                if at > 1.5 {
                    l.aim = Some(at);
                    out.push(Act::Tell("seek", json!({ "position_ms": (at * 1000.0) as u64 })));
                    l.settle = now + 1500.0;
                }
                return out;
            }
            // Time stands still until there is sound.
            if (p.position - at).abs() > 0.3 {
                out.push(Act::Clock(at));
            }
            if now - since > 9000.0 {
                if !p.playing {
                    l.stage = Stage::Idle;
                } else if times >= 2 {
                    l.fixes = l.fixes.max(1);
                    fix(l, &mut out);
                } else {
                    ask(l, at, times + 1, &mut out);
                }
            }
        }
        Stage::Over => {
            if p.playing && (p.seeks != l.seeks || now >= l.settle && p.position < p.duration - 5.0) {
                // The same song again (repeat).
                l.seeks = p.seeks;
                ask(l, p.position, 1, &mut out);
            } else if !p.playing && r.playing() && now >= l.settle {
                // The queue is over, but Soloist goes on by itself.
                out.push(Act::Tell("pause", json!({})));
                l.settle = now + 1500.0;
            }
        }
        Stage::Playing => {
            let there = r.position(now);
            let near_end = p.duration > 0.0 && p.position > p.duration - 5.0;
            if p.seeks != l.seeks {
                l.seeks = p.seeks;
                if !is_it || !r.playing() && p.playing {
                    // It had stopped (the end of the song): from the top.
                    ask(l, p.position, 1, &mut out);
                } else {
                    out.push(Act::Tell("seek", json!({ "position_ms": (p.position * 1000.0) as u64 })));
                    l.settle = now + 1500.0;
                    (l.good, l.aim, l.still) = (p.position, None, None);
                }
                return out;
            }
            if p.playing != l.playing {
                // Paused or resumed in Tarn.
                l.playing = p.playing;
                l.still = None;
                if p.playing && !is_it {
                    ask(l, p.position, 1, &mut out);
                } else {
                    out.push(Act::Tell(if p.playing { "play" } else { "pause" }, json!({})));
                    l.settle = now + 1500.0;
                }
                return out;
            }
            if now < l.settle {
                return out;
            }
            let sounding = is_it && r.status == "playing";
            let broke = r.broke > 0.0 && now - r.broke < 10_000.0;
            if !is_it || r.status == "idle" || near_end && (!r.playing() || there < 3.0) {
                let went_on = p.follow && r.playing() && p.next.as_deref() == Some(r.uri.as_str());
                if near_end || went_on {
                    out.push(Act::End);
                    l.stage = Stage::Over;
                    l.settle = now + 1500.0;
                    return out;
                }
                if !p.playing {
                    if r.playing() && l.ours {
                        out.push(Act::Tell("pause", json!({})));
                        l.settle = now + 1500.0;
                    }
                    return out;
                }
            }
            if p.playing && !sounding && (r.status != "paused" || broke) {
                // It says "idle" for a moment between other things too.
                let for_ms = now - *l.still.get_or_insert(now);
                let elsewhere = !is_it && r.playing() || !r.active;
                if elsewhere && for_ms > 1000.0 && !broke {
                    // Something else was picked in a Spotify app: that one
                    // has it now. Tarn's song starts over when resumed.
                    l.stage = Stage::Idle;
                    l.playing = false;
                    l.ours = false;
                    l.still = None;
                    out.push(Act::Pause);
                    return out;
                }
                if near_end && for_ms > STOPPED {
                    // It often stops a second or two early.
                    out.push(Act::End);
                    l.stage = Stage::Over;
                    l.settle = now + 1500.0;
                    return out;
                }
                let limit = if r.status != "buffering" || !is_it {
                    STOPPED
                } else if l.good < 1.0 && l.fixes == 0 {
                    SLOW_START
                } else {
                    STUCK
                };
                if for_ms > limit {
                    fix(l, &mut out);
                } else if (p.position - l.good).abs() > 0.3 {
                    // Time stands still with it.
                    out.push(Act::Clock(l.good));
                }
                return out;
            }
            l.still = None;
            if r.playing() != p.playing {
                // Paused or resumed in a Spotify app.
                l.playing = r.playing();
                out.push(if r.playing() { Act::Resume } else { Act::Pause });
                l.settle = now + 700.0;
                return out;
            }
            if sounding {
                if let Some(at) = l.aim.take().filter(|at| there + 2.5 < *at) {
                    out.push(Act::Tell("seek", json!({ "position_ms": (at * 1000.0) as u64 })));
                    l.settle = now + 1500.0;
                    return out;
                }
                l.good = there;
            }
            if r.status == "playing" && (there - p.position).abs() > 0.4 {
                out.push(Act::Clock(there));
                l.settle = now + 400.0;
            }
        }
    }
    out
}

/// The playlist Soloist plays by itself, and the queue made from it.
static FOLLOW: AtomicBool = AtomicBool::new(false);

/// Have Soloist play a playlist whose songs Spotify doesn't tell apps. The
/// songs it says it plays now and next.
pub async fn play_context(uri: &str, shuffle: bool) -> Result<Vec<Track>> {
    if !wait_ready(Duration::from_secs(10)).await {
        bail!(why_not());
    }
    let (active, before) = {
        let mut g = shared();
        g.remote.upcoming.clear();
        g.said.clear();
        (g.remote.active, now_ms())
    };
    if !active {
        send("activate", json!({}));
    }
    send("set_shuffle", json!({ "enabled": shuffle }));
    send("play", json!({ "uri": uri }));
    let t = Instant::now();
    let mut asked = false;
    while t.elapsed() < Duration::from_secs(10) {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let r = shared().remote.clone();
        if !r.playing() || r.at_ms < before || r.position(now_ms()) > 12.0 {
            continue;
        }
        let Some(now) = r.item else { continue };
        if !asked {
            asked = true;
            send("get_queue", json!({}));
        }
        // The queue comes a moment after the song.
        if !r.upcoming.is_empty() || t.elapsed() > Duration::from_secs(4) {
            let mut all = vec![now];
            all.extend(r.upcoming);
            super::web::remember(&all);
            FOLLOW.store(true, Ordering::SeqCst);
            return Ok(all);
        }
    }
    let said = shared().said.clone();
    crate::diag::log(format!("soloist: didn't play {uri} ({said})"));
    bail!("Spotify didn't start this playlist")
}

/// Keeps Soloist and Tarn's player together for as long as Tarn runs.
pub(crate) async fn follow(app: std::sync::Arc<crate::App>) {
    let player = app.player.clone();
    // The player bar has little room for words.
    let fail = |why: &str| {
        player.pause();
        player.set_error(why.into());
        *app.pending_toast.lock() = Some(why.into());
    };
    let mut link = Link::default();
    // Soloist is away since then, in the middle of a song.
    let mut gone: Option<Instant> = None;
    let mut restarted: Option<Instant> = None;
    loop {
        let s = player.snapshot();
        let song = s.track.as_ref().map(|t| t.id.clone()).filter(|id| super::is_spotify(id));
        let on = song.is_some() || link.ours;
        let mut waiting = false;
        if on && ready() {
            link.back |= gone.take().is_some();
            let next = s.queue.get(s.index + 1).map(|t| t.id.clone());
            let local = Local {
                follow: FOLLOW.load(Ordering::SeqCst),
                next: next.clone(),
                song,
                gen: player.play_gen(),
                seeks: player.seeks(),
                playing: s.playing,
                loading: s.loading,
                position: s.position,
                duration: s.duration,
                volume: (s.volume.clamp(0.0, 1.0) * 100.0).round() as u32,
                title: s.track.as_ref().map(|t| t.title.clone()).unwrap_or_default(),
                may_restart: restarted.is_none_or(|t| t.elapsed() > Duration::from_secs(120)),
            };
            let remote = shared().remote.clone();
            if local.follow && !remote.upcoming.is_empty() && next.is_none() && local.playing {
                // More of the playlist, before Tarn's queue runs out.
                super::web::remember(&remote.upcoming);
                player.append_unique(remote.upcoming.clone());
            }
            let now = now_ms();
            let fixes = link.fixes;
            for act in decide(&mut link, &remote, &local, now) {
                match act {
                    Act::Tell(c, v) => {
                        if c == "play" && v["uri"].is_string() {
                            // A song by itself: Soloist leaves the playlist.
                            FOLLOW.store(false, Ordering::SeqCst);
                        }
                        send(c, v)
                    }
                    Act::Clock(t) => player.clock(t),
                    Act::End => player.clock(s.duration + SPARE - 0.15),
                    Act::Pause => player.pause(),
                    Act::Resume => player.resume(),
                    Act::Restart => {
                        crate::diag::log("soloist: stuck, starting it afresh");
                        restarted = Some(Instant::now());
                        restart();
                    }
                    Act::GiveUp(midway) => {
                        let said = shared().said.clone();
                        crate::diag::log(format!("soloist: didn't play {:?}, stopped midway: {midway} ({said})", local.song));
                        fail(if midway { STOPS } else { "Spotify didn't start this song" });
                    }
                }
            }
            if link.fixes > fixes {
                crate::diag::log(format!("soloist: no sound at {:.1} s ({:?}), try {}", link.good, remote.status, link.fixes));
            }
            waiting = link.still.is_some_and(|t| now - t > 700.0) || matches!(link.stage, Stage::Asked(t, ..) if now - t > 700.0);
        } else if on && s.playing && !s.loading && link.key.is_some() {
            // Soloist went away mid-song. Mostly it is back in a few seconds:
            // the song stands still until then.
            let since = *gone.get_or_insert_with(Instant::now);
            if player.seeks() != link.seeks {
                (link.seeks, link.good) = (player.seeks(), s.position);
            }
            if since.elapsed() > Duration::from_secs(20) || matches!(status(), Status::Off | Status::Unsupported) {
                (link, gone) = (Link::default(), None);
                fail(why_not());
            } else {
                waiting = true;
                if (s.position - link.good).abs() > 0.3 {
                    player.clock(link.good);
                }
            }
        } else {
            gone = None;
        }
        player.set_waiting(waiting && s.playing);
        tokio::time::sleep(Duration::from_millis(if on { 100 } else { 400 })).await;
    }
}

/// Said when a song stopped in the middle and nothing got it going again.
const STOPS: &str = "Spotify stopped sending the sound. It may be having problems: try again in a few minutes";

/// A silent WAV file for a song of `secs`: what Tarn's player plays while
/// Soloist plays the song.
pub(crate) fn silence(secs: f64) -> Vec<u8> {
    const RATE: u32 = 8000;
    let len = ((secs.max(1.0) + SPARE) * RATE as f64) as u32 * 2;
    let mut v = Vec::with_capacity(44 + len as usize);
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + len).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes()); // PCM
    v.extend_from_slice(&1u16.to_le_bytes()); // mono
    v.extend_from_slice(&RATE.to_le_bytes());
    v.extend_from_slice(&(RATE * 2).to_le_bytes());
    v.extend_from_slice(&2u16.to_le_bytes());
    v.extend_from_slice(&16u16.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend_from_slice(&len.to_le_bytes());
    v.resize(44 + len as usize, 0);
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(pos: f64) -> Local {
        Local { song: Some("spotify:track:a".into()), gen: 1, playing: true, position: pos, duration: 200.0, volume: 50, ..Default::default() }
    }

    fn remote(uri: &str, status: &str, pos: f64, at: f64) -> Remote {
        Remote {
            connected: true,
            logged_in: true,
            active: true,
            status: status.into(),
            uri: uri.into(),
            position_ms: pos * 1000.0,
            at_ms: at,
            speed: 1.0,
            ..Default::default()
        }
    }

    fn told(a: &[Act]) -> Vec<&str> {
        a.iter().filter_map(|a| if let Act::Tell(c, _) = a { Some(*c) } else { None }).collect()
    }

    /// A link with the song playing, settled.
    fn playing() -> Link {
        let mut l = Link::default();
        decide(&mut l, &remote("", "idle", 0.0, 0.0), &local(0.0), 1000.0);
        decide(&mut l, &remote("spotify:track:a", "playing", 0.0, 2000.0), &local(0.1), 2000.0);
        assert_eq!(l.stage, Stage::Playing);
        l
    }

    #[test]
    fn only_takes_a_soloist_key() {
        assert!(check_key("spak_0123456789abcdef").is_ok());
        let why = |k: &str| check_key(k).unwrap_err().to_string();
        assert!(why("0123456789abcdef0123456789ABCDEF").contains("Client Secret"));
        assert!(why("something else").contains("spak_") && why("spak_").contains("spak_"));
    }

    #[test]
    fn reads_what_happens_while_pairing() {
        // Lines of real logs, of the plain and the verbose kind.
        assert_eq!(news("01:00:38.359 I [f:302] zeroconf: received getInfo"), Some(News::Seen));
        assert_eq!(news("01:00:54.247 I [f:186] zeroconf: received addUser"), Some(News::Asked));
        for l in ["2026-08-17 18:57:22.241: login failed: make sure --api-key is valid", "Session creation via Connect failed, error: session_auth_code_grant_failure", "E [f:813] Connect session creation failed: session_invalid_connect_auth_token"] {
            assert_eq!(news(l), Some(News::Refused), "{l}");
        }
        assert_eq!(news("waiting for login"), None);
        assert!(worth_noting("waiting for login") && !worth_noting("cache: 12 files"));
    }

    #[test]
    fn starts_and_holds_the_clock_until_there_is_sound() {
        let mut l = Link::default();
        let gone = Remote { active: false, ..remote("", "idle", 0.0, 0.0) };
        assert_eq!(told(&decide(&mut l, &gone, &local(0.0), 1000.0)), ["set_volume", "activate", "play"]);
        assert_eq!(decide(&mut l, &gone, &local(0.8), 1800.0), [Act::Clock(0.0)]);
        // The song before is still what Soloist reports.
        assert!(decide(&mut l, &remote("spotify:track:z", "playing", 90.0, 1700.0), &local(0.1), 1900.0).is_empty());
        assert!(decide(&mut l, &remote("spotify:track:a", "playing", 0.0, 2000.0), &local(0.2), 2000.0).is_empty());
        assert_eq!(l.stage, Stage::Playing);
    }

    #[test]
    fn resumes_where_it_was_and_replays_the_same_song() {
        let mut l = Link::default();
        decide(&mut l, &remote("", "idle", 0.0, 0.0), &local(80.0), 1000.0);
        assert_eq!(told(&decide(&mut l, &remote("spotify:track:a", "playing", 0.0, 1500.0), &local(80.0), 1500.0)), ["seek"]);
        let again = Local { gen: 2, ..local(0.0) };
        assert_eq!(told(&decide(&mut l, &remote("spotify:track:a", "playing", 90.0, 9000.0), &again, 9000.0)), ["play"]);
        // Not taken for the new start: that is the state from before.
        assert!(decide(&mut l, &remote("spotify:track:a", "playing", 90.0, 8000.0), &again, 9100.0).is_empty());
        assert_ne!(l.stage, Stage::Playing);
    }

    #[test]
    fn follows_soloists_clock_but_sends_the_users_seeks() {
        let mut l = playing();
        assert_eq!(decide(&mut l, &remote("spotify:track:a", "playing", 30.0, 9000.0), &local(31.0), 9000.0), [Act::Clock(30.0)]);
        let sought = Local { seeks: 1, ..local(120.0) };
        assert_eq!(told(&decide(&mut l, &remote("spotify:track:a", "playing", 31.0, 10000.0), &sought, 10000.0)), ["seek"]);
        // Until it has happened, the old position isn't followed back.
        assert!(decide(&mut l, &remote("spotify:track:a", "playing", 31.0, 10000.0), &sought, 10200.0).is_empty());
    }

    #[test]
    fn pauses_from_either_side() {
        let mut l = playing();
        let paused = Local { playing: false, ..local(40.0) };
        assert_eq!(told(&decide(&mut l, &remote("spotify:track:a", "playing", 40.0, 9000.0), &paused, 9000.0)), ["pause"]);
        assert!(decide(&mut l, &remote("spotify:track:a", "paused", 40.0, 9200.0), &paused, 20000.0).is_empty());
        // Resumed on the phone.
        assert_eq!(decide(&mut l, &remote("spotify:track:a", "playing", 40.0, 21000.0), &paused, 21000.0), [Act::Resume]);
        // And paused there.
        assert_eq!(decide(&mut l, &remote("spotify:track:a", "paused", 45.0, 30000.0), &local(45.0), 30000.0), [Act::Pause]);
    }

    #[test]
    fn soloist_ends_the_song() {
        for r in [remote("", "idle", 0.0, 90000.0), remote("spotify:track:other", "playing", 0.2, 90000.0), remote("spotify:track:a", "paused", 200.0, 90000.0)] {
            let mut l = playing();
            assert_eq!(decide(&mut l, &r, &local(199.0), 90000.0), [Act::End], "{r:?}");
            assert!(decide(&mut l, &r, &local(200.0), 90100.0).is_empty());
            let stopped = Local { playing: false, ..local(200.0) };
            assert!(decide(&mut l, &r, &stopped, 90200.0).is_empty());
            // Nothing after it: what Soloist picks by itself is silenced.
            assert_eq!(told(&decide(&mut l, &r, &stopped, 92000.0)).len(), r.playing() as usize);
        }
    }

    #[test]
    fn something_picked_on_the_phone_takes_over() {
        let mut l = playing();
        // Not at the first word of it: some of that is only passing.
        assert!(!decide(&mut l, &remote("spotify:track:other", "playing", 1.8, 7800.0), &local(50.0), 7800.0).contains(&Act::Pause));
        assert_eq!(decide(&mut l, &remote("spotify:track:other", "playing", 3.0, 9000.0), &local(50.0), 9000.0), [Act::Pause]);
        let paused = Local { playing: false, ..local(50.0) };
        assert!(decide(&mut l, &remote("spotify:track:other", "playing", 9.0, 15000.0), &paused, 15000.0).is_empty());
        // Resuming in Tarn takes it back, from where it was.
        assert_eq!(told(&decide(&mut l, &remote("spotify:track:other", "playing", 12.0, 18000.0), &local(50.0), 18000.0)), ["play"]);
        assert!(matches!(l.stage, Stage::Asked(_, at, 1) if at == 50.0));
    }

    /// Plays until 9 s, then Soloist only says `status`. What it does about
    /// it, second by second.
    fn stops(status: &str, uri: &str, may_restart: bool) -> (Link, Vec<(u32, Act)>) {
        let mut l = playing();
        assert!(decide(&mut l, &remote("spotify:track:a", "playing", 9.0, 11000.0), &local(9.0), 11000.0).is_empty());
        assert_eq!(l.good, 9.0);
        let mut acts = vec![];
        for t in 1..60 {
            let now = 11000.0 + t as f64 * 1000.0;
            let p = Local { may_restart, playing: !acts.iter().any(|(_, a)| matches!(a, Act::GiveUp(_))), ..local(9.4) };
            for a in decide(&mut l, &remote(uri, status, 9.0, now), &p, now) {
                if a != Act::Clock(9.0) {
                    acts.push((t, a));
                }
            }
        }
        (l, acts)
    }

    #[test]
    fn a_song_that_stops_midway_is_put_right_or_given_up() {
        let play = || Act::Tell("play", json!({ "uri": "spotify:track:a" }));
        let seek = || Act::Tell("seek", json!({ "position_ms": 9000 }));
        for (status, uri) in [("buffering", "spotify:track:a"), ("idle", ""), ("idle", "spotify:track:a")] {
            let (l, acts) = stops(status, uri, true);
            let only: Vec<_> = acts.iter().map(|a| a.1.clone()).filter(|a| !matches!(a, Act::Tell("pause", _))).collect();
            // Asked again, from where it was, then a fresh Soloist, then the truth.
            assert_eq!(only.iter().find(|a| **a != seek()), Some(&play()), "{status}: {acts:?}");
            assert!(only.contains(&Act::Restart), "{status}: {acts:?}");
            assert_eq!(only.last(), Some(&Act::GiveUp(true)), "{status}: {acts:?}");
            assert_eq!(l.stage, Stage::Idle);
            let (_, acts) = stops(status, uri, false);
            assert!(!acts.iter().any(|a| a.1 == Act::Restart) && acts.iter().any(|a| a.1 == Act::GiveUp(true)), "{acts:?}");
        }
    }

    #[test]
    fn goes_on_after_a_stop_and_after_soloist_was_away() {
        let mut l = playing();
        decide(&mut l, &remote("spotify:track:a", "playing", 9.0, 11000.0), &local(9.0), 11000.0);
        // A short wait for the network is no reason to do anything but wait.
        assert_eq!(decide(&mut l, &remote("spotify:track:a", "buffering", 9.0, 12000.0), &local(10.0), 12000.0), [Act::Clock(9.0)]);
        assert!(decide(&mut l, &remote("spotify:track:a", "playing", 9.1, 16000.0), &local(9.0), 16000.0).is_empty());
        assert_eq!((l.still, l.fixes), (None, 0));
        // It crashed and is back, knowing nothing.
        l.back = true;
        let fresh = Remote { active: false, ..remote("", "idle", 0.0, 0.0) };
        assert_eq!(told(&decide(&mut l, &fresh, &local(9.2), 20000.0)), ["activate", "play"]);
        assert_eq!(told(&decide(&mut l, &remote("spotify:track:a", "playing", 0.0, 21000.0), &local(9.1), 21000.0)), ["seek"]);
        // It didn't listen: told once more.
        assert_eq!(told(&decide(&mut l, &remote("spotify:track:a", "playing", 0.0, 21000.0), &local(9.1), 23000.0)), ["seek"]);
        assert_eq!(decide(&mut l, &remote("spotify:track:a", "playing", 9.1, 23500.0), &local(12.0), 25000.0).len(), 1);
    }

    #[test]
    fn a_song_it_cant_play_isnt_mistaken_for_the_next_one() {
        let mut l = Link::default();
        decide(&mut l, &remote("spotify:track:z", "playing", 50.0, 900.0), &local(0.0), 1000.0);
        let own = |at| Remote { item: Some(Track { title: "Not this".into(), duration: Some(140), ..Default::default() }), ..remote("spotify:track:own", "playing", 0.2, at) };
        assert!(decide(&mut l, &own(2000.0), &local(0.0), 2000.0).is_empty());
        assert_eq!(decide(&mut l, &own(2000.0), &local(0.0), 3100.0), [Act::GiveUp(false)]);
        assert_eq!(told(&decide(&mut l, &own(2000.0), &Local { playing: false, ..local(0.0) }, 3200.0)), ["pause"]);
    }

    #[test]
    fn a_computer_whose_clock_is_wrong_still_follows() {
        let mut r = Remote::default();
        let at = |kind: &str, ts: f64, pos: u32| json!({ "type": kind, "status": "playing", "item": { "uri": "spotify:track:a" }, "position": { "position_ms": pos, "timestamp_ms": ts, "speed": 1.0 } });
        // Soloist's clock is a minute behind.
        apply(&mut r, &at("position_sync", 40_000.0, 0), 100_000.0);
        assert_eq!((r.at_ms, r.position(103_000.0)), (100_000.0, 3.0));
        apply(&mut r, &at("playback_state", 40_000.0, 0), 104_000.0);
        assert_eq!(r.position(105_000.0), 5.0);
        // A right one is left alone, late messages too.
        apply(&mut r, &at("position_sync", 200_000.0, 0), 200_300.0);
        assert_eq!(r.position(201_000.0), 1.0);
    }

    #[test]
    fn another_copy_of_the_song_is_the_song() {
        let mut l = Link::default();
        decide(&mut l, &remote("spotify:track:z", "playing", 50.0, 900.0), &local(0.0), 1000.0);
        assert!(decide(&mut l, &remote("spotify:track:copy", "playing", 0.1, 2000.0), &local(0.0), 2000.0).is_empty());
        assert_eq!(l.stage, Stage::Playing);
        assert_eq!(decide(&mut l, &remote("spotify:track:copy", "playing", 30.0, 9000.0), &local(31.0), 9000.0), [Act::Clock(30.0)]);
        assert_eq!(decide(&mut l, &remote("spotify:track:copy", "paused", 30.0, 9000.0), &local(30.0), 12000.0), [Act::Pause]);
    }

    #[test]
    fn in_a_playlist_of_others_soloist_leads() {
        let b = Track { id: "spotify:track:b".into(), ..Default::default() };
        let song = |id: &str, gen, pos| Local { song: Some(format!("spotify:track:{id}")), gen, follow: true, next: Some("spotify:track:b".into()), ..local(pos) };
        let mut l = Link::default();
        // It plays already: nothing to ask for.
        assert_eq!(told(&decide(&mut l, &remote("spotify:track:a", "playing", 1.0, 1000.0), &song("a", 1, 0.0), 1000.0)), ["set_volume"]);
        assert_eq!(l.stage, Stage::Playing);
        // It goes on to the next one: so does Tarn, without asking.
        let on = remote("spotify:track:b", "playing", 0.2, 9000.0);
        assert_eq!(decide(&mut l, &on, &song("a", 1, 150.0), 9000.0), [Act::End]);
        assert!(decide(&mut l, &on, &song("b", 2, 0.0), 9500.0).is_empty());
        // Next, pressed in Tarn.
        let mut l = Link::default();
        decide(&mut l, &remote("spotify:track:a", "playing", 1.0, 1000.0), &song("a", 1, 0.0), 1000.0);
        let r = Remote { upcoming: vec![b], ..remote("spotify:track:a", "playing", 9.0, 9000.0) };
        assert_eq!(told(&decide(&mut l, &r, &song("b", 2, 0.0), 9000.0)), ["skip_next"]);
    }

    #[test]
    fn a_youtube_song_silences_soloist_once() {
        let mut l = playing();
        let other = Local { song: None, ..local(0.0) };
        let r = remote("spotify:track:a", "playing", 5.0, 9000.0);
        assert_eq!(told(&decide(&mut l, &r, &other, 9000.0)), ["pause"]);
        assert!(decide(&mut l, &r, &other, 9100.0).is_empty());
    }

    #[test]
    fn asks_twice_then_gives_up() {
        let mut l = Link::default();
        let r = remote("", "idle", 0.0, 0.0);
        decide(&mut l, &r, &local(0.0), 1000.0);
        assert_eq!(told(&decide(&mut l, &r, &local(0.0), 10100.0)), ["play"]);
        assert_eq!(decide(&mut l, &r, &local(0.0), 19200.0), [Act::GiveUp(false)]);
    }

    #[test]
    fn reads_the_documented_messages() {
        let mut r = Remote::default();
        apply(&mut r, &json!({ "type": "auth_state", "logged_in": true, "is_active": false, "device_name": "Tarn" }), 0.0);
        assert!(r.logged_in && !r.active);
        apply(
            &mut r,
            &json!({
                "type": "playback_state", "status": "playing", "audio_quality": { "tier": "lossless", "source_bit_depth": 24 },
                "item": { "uri": "spotify:track:x", "entity_type": "track" }, "is_active": true, "volume": 65,
                "position": { "position_ms": 45000, "timestamp_ms": 1_000_000.0, "speed": 1.0 }
            }), 1_000_100.0);
        assert_eq!((r.uri.as_str(), r.active, r.quality.as_str()), ("spotify:track:x", true, "lossless"));
        assert!((r.position(1_002_000.0) - 47.0).abs() < 1e-6);
        apply(&mut r, &json!({ "type": "playback_changed", "status": "paused" }), 0.0);
        assert!((r.position(1_009_000.0) - 45.0).abs() < 1e-6);
        apply(&mut r, &json!({ "type": "track_changed", "item": { "uri": "spotify:track:y" } }), 0.0);
        assert_eq!(r.uri, "spotify:track:y");
        apply(&mut r, &json!({ "type": "queue_changed", "previous": [], "upcoming": [ { "uid": "1", "source": "context", "item": {
            "uri": "spotify:track:n", "entity_type": "track", "decorations": {
                "identity": { "name": "Next Song" },
                "visual_identity": { "cover": [ { "url": "big", "size": "large" }, { "url": "mid", "size": "default" } ] },
                "parent": { "entity": { "uri": "spotify:album:r", "decorations": { "identity": { "name": "Record" } } } },
                "creators": [ { "entity": { "uri": "spotify:artist:p", "decorations": { "identity": { "name": "Person" } } } } ],
                "playback": { "duration_ms": 210000, "content_ratings": [] }
            } } } ] }), 0.0);
        let t = &r.upcoming[0];
        assert_eq!((t.title.as_str(), t.artists[0].as_str(), t.album.as_deref()), ("Next Song", "Person", Some("Record")));
        assert_eq!((t.duration, t.cover.as_deref()), (Some(210), Some("mid")));
    }

    #[test]
    fn silence_is_a_wav_a_little_longer_than_the_song() {
        let w = silence(2.0);
        assert_eq!((&w[..4], &w[8..12]), (&b"RIFF"[..], &b"WAVE"[..]));
        assert_eq!(w.len(), 44 + (2.0 + SPARE) as usize * 8000 * 2);
    }
}
