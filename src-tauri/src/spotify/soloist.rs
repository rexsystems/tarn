//! Spotify Soloist: Spotify's own headless player, for accounts that
//! librespot can't play (Spotify refuses them its audio keys).
//!
//! Soloist is a closed binary from Spotify. It may not be shipped with Tarn,
//! so Tarn downloads it from Spotify's servers when the user turns it on (by
//! saving their Soloist key), keeps it in `<data>/spotify/soloist`, and runs
//! it as a child process with its local WebSocket API on 127.0.0.1. Builds
//! expire after 90 days (exit code 10): Tarn then downloads the current one.
//!
//! Soloist plays through the system's audio output itself; Tarn never gets
//! the samples. So while a Spotify song plays through Soloist, Tarn's own
//! player runs a silent stand-in of the same length (see `silence`), which
//! keeps the queue, the position, seeking and "next" working as for any
//! song, and [`sync`] makes Soloist follow it: the same song, play/pause,
//! position and volume. Crossfades, the equalizer and the visualizer don't
//! reach that audio.
//!
//! The first time, Soloist must be paired: the user picks "Tarn" in a Spotify
//! app's device list once (on the same network); Soloist keeps the session.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use futures::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::io::AsyncBufReadExt;
use tokio::sync::mpsc;

use super::account;

/// The name Soloist shows in Spotify's device list.
const DEVICE: &str = "Tarn";

/// What Soloist is doing, for Settings.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "state", content = "detail", rename_all = "snake_case")]
pub enum Status {
    /// No key saved: Soloist isn't used.
    Off,
    /// No Soloist build for this computer (Intel Macs, for one).
    Unsupported,
    Downloading,
    Starting,
    /// Running, waiting for the user to pick "Tarn" in a Spotify app once.
    NeedsPairing,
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
    timestamp_ms: f64,
    speed: f64,
}

impl Remote {
    fn playing(&self) -> bool {
        matches!(self.status.as_str(), "playing" | "buffering")
    }

    fn position(&self) -> f64 {
        let mut ms = self.position_ms;
        if self.status == "playing" && self.timestamp_ms > 0.0 {
            ms += (now_ms() - self.timestamp_ms).max(0.0) * if self.speed > 0.0 { self.speed } else { 1.0 };
        }
        ms / 1000.0
    }
}

fn now_ms() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as f64).unwrap_or(0.0)
}

fn status_slot() -> &'static Mutex<Status> {
    static S: OnceLock<Mutex<Status>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Status::Off))
}

fn remote() -> &'static Mutex<Remote> {
    static R: OnceLock<Mutex<Remote>> = OnceLock::new();
    R.get_or_init(Default::default)
}

fn sender() -> &'static Mutex<Option<mpsc::UnboundedSender<String>>> {
    static S: OnceLock<Mutex<Option<mpsc::UnboundedSender<String>>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(None))
}

fn set_status(s: Status) {
    let mut g = status_slot().lock().unwrap();
    if *g != s {
        crate::diag::log(format!("soloist: {s:?}"));
        *g = s;
    }
}

/// What Soloist is doing.
pub fn status() -> Status {
    status_slot().lock().unwrap().clone()
}

/// Soloist is running, paired and connected: Spotify songs play through it.
pub fn ready() -> bool {
    let r = remote().lock().unwrap();
    r.connected && r.logged_in
}

/// Ready, or ready soon: waits up to `max` while Soloist is still starting
/// (just after launch), so the first song doesn't fall back to YouTube.
pub async fn wait_ready(max: Duration) -> bool {
    let t = Instant::now();
    loop {
        if ready() {
            return true;
        }
        if !matches!(status(), Status::Starting | Status::Downloading) || t.elapsed() >= max {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

/// This computer has a Soloist build.
pub fn supported() -> bool {
    archive().is_some()
}

/// The official archive for this computer.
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

fn base() -> Result<PathBuf> {
    Ok(account::data_dir()?.join("soloist"))
}

fn exe() -> Result<PathBuf> {
    Ok(base()?.join("bin").join(if cfg!(windows) { "soloist.exe" } else { "soloist" }))
}

fn data_dir() -> Result<PathBuf> {
    Ok(base()?.join("data"))
}

/// The key the supervisor runs with; changing it restarts Soloist.
static KEY: Mutex<String> = Mutex::new(String::new());
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Settings changed: start Soloist with this key, or stop it (empty key).
pub fn configure(key: &str) {
    let key = key.trim().to_string();
    {
        let mut g = KEY.lock().unwrap();
        if *g == key {
            return;
        }
        *g = key.clone();
    }
    let gen = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    stop_child();
    if key.is_empty() {
        set_status(Status::Off);
        return;
    }
    if !supported() {
        set_status(Status::Unsupported);
        return;
    }
    tauri::async_runtime::spawn(async move { supervise(key, gen).await });
}

fn current(gen: u64) -> bool {
    GENERATION.load(Ordering::SeqCst) == gen
}

fn child_slot() -> &'static Mutex<Option<u32>> {
    static C: OnceLock<Mutex<Option<u32>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(None))
}

/// Stop the running Soloist (its process id is kept, so this works from
/// anywhere, and on quit).
pub fn stop_child() {
    if let Some(pid) = child_slot().lock().unwrap().take() {
        kill(pid);
    }
    *sender().lock().unwrap() = None;
    *remote().lock().unwrap() = Remote::default();
}

fn kill(pid: u32) {
    #[cfg(unix)]
    let _ = std::process::Command::new("kill").arg(pid.to_string()).status();
    #[cfg(windows)]
    let _ = std::process::Command::new("taskkill").args(["/PID", &pid.to_string(), "/F"]).status();
}

/// A Soloist left running by a Tarn that didn't quit cleanly holds the data
/// directory (one process per directory): stop it.
fn kill_stale() {
    let Ok(pidfile) = data_dir().map(|d| d.join("soloist.pid")) else { return };
    if let Some(pid) = std::fs::read_to_string(&pidfile).ok().and_then(|s| s.trim().parse::<u32>().ok()) {
        kill(pid);
        std::thread::sleep(Duration::from_millis(300));
    }
}

async fn supervise(key: String, gen: u64) {
    let mut wait = 5;
    while current(gen) {
        match run_once(&key, gen).await {
            Ok(code) if !current(gen) => {
                let _ = code;
                break;
            }
            Ok(10) => {
                // This build expired: fetch the current one.
                crate::diag::log("soloist: build expired, downloading the current one");
                if let Ok(p) = exe() {
                    let _ = std::fs::remove_file(p);
                }
                continue;
            }
            Ok(code) => set_status(Status::Failed(format!("Soloist stopped (exit code {code})"))),
            Err(e) => set_status(Status::Failed(e.to_string())),
        }
        *remote().lock().unwrap() = Remote::default();
        tokio::time::sleep(Duration::from_secs(wait)).await;
        wait = (wait * 2).min(120);
    }
}

/// Install if needed, run Soloist until it exits, and return its exit code.
async fn run_once(key: &str, gen: u64) -> Result<i32> {
    let exe = exe()?;
    if !exe.is_file() {
        set_status(Status::Downloading);
        install().await?;
    }
    if !current(gen) {
        return Ok(0);
    }
    set_status(Status::Starting);
    let data = data_dir()?;
    let cache = base()?.join("cache");
    std::fs::create_dir_all(&data)?;
    std::fs::create_dir_all(&cache)?;
    kill_stale();
    let _ = std::fs::remove_file(data.join("ws.port"));
    let mut cmd = tokio::process::Command::new(&exe);
    cmd.arg("--device-name")
        .arg(DEVICE)
        .arg("--api-key")
        .arg(key)
        .arg("--data-dir")
        .arg(&data)
        .arg("--cache-dir")
        .arg(&cache)
        .arg("--ws")
        .arg("127.0.0.1:0")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd.spawn().with_context(|| format!("couldn't start {}", exe.display()))?;
    *child_slot().lock().unwrap() = child.id();
    for out in [child.stdout.take().map(|o| Box::new(o) as Box<dyn tokio::io::AsyncRead + Unpin + Send>), child.stderr.take().map(|e| Box::new(e) as Box<dyn tokio::io::AsyncRead + Unpin + Send>)]
        .into_iter()
        .flatten()
    {
        let key = key.to_string();
        tokio::spawn(async move {
            let mut lines = tokio::io::BufReader::new(out).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                crate::diag::log(format!("soloist: {}", l.replace(&key, "<key>")));
            }
        });
    }
    // The WebSocket's port is written once it listens.
    let port_file = data.join("ws.port");
    let started = Instant::now();
    let port = loop {
        if let Some(p) = std::fs::read_to_string(&port_file).ok().and_then(|s| s.trim().parse::<u16>().ok()) {
            break Some(p);
        }
        if let Ok(Some(code)) = child.try_wait() {
            return Ok(code.code().unwrap_or(1));
        }
        if started.elapsed() > Duration::from_secs(20) {
            break None;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    let Some(port) = port else {
        let _ = child.kill().await;
        bail!("Soloist didn't open its control port");
    };
    let session = tokio::spawn(connect(port, gen));
    let code = child.wait().await.map(|s| s.code().unwrap_or(1)).unwrap_or(1);
    session.abort();
    child_slot().lock().unwrap().take();
    *sender().lock().unwrap() = None;
    Ok(code)
}

/// Download and unpack the official build.
async fn install() -> Result<()> {
    let name = archive().ok_or_else(|| anyhow!("Spotify Soloist isn't available for this computer"))?;
    let url = format!("https://soloist-builds.spotifycdn.com/{name}");
    crate::diag::log(format!("soloist: downloading {url}"));
    let bytes = reqwest::Client::builder()
        .timeout(Duration::from_secs(600))
        .build()?
        .get(&url)
        .send()
        .await?
        .error_for_status()
        .map_err(|e| anyhow!("Couldn't download Soloist: {e}"))?
        .bytes()
        .await?;
    let base = base()?;
    let unpack = base.join("download");
    let _ = std::fs::remove_dir_all(&unpack);
    std::fs::create_dir_all(&unpack)?;
    let archive_path = base.join(name);
    std::fs::write(&archive_path, &bytes)?;
    let (archive2, unpack2) = (archive_path.clone(), unpack.clone());
    tokio::task::spawn_blocking(move || -> Result<()> {
        if archive2.extension().is_some_and(|e| e == "zip") {
            // Windows' tar (bsdtar) reads zip files.
            let ok = std::process::Command::new("tar").arg("-xf").arg(&archive2).arg("-C").arg(&unpack2).status()?.success();
            if !ok {
                bail!("couldn't unpack Soloist");
            }
        } else {
            let gz = flate2::read::GzDecoder::new(std::fs::File::open(&archive2)?);
            tar::Archive::new(gz).unpack(&unpack2)?;
        }
        Ok(())
    })
    .await??;
    let _ = std::fs::remove_file(&archive_path);
    let want = if cfg!(windows) { "soloist.exe" } else { "soloist" };
    let found = find(&unpack, want).ok_or_else(|| anyhow!("the Soloist download had no {want}"))?;
    let exe = exe()?;
    std::fs::create_dir_all(exe.parent().unwrap())?;
    let _ = std::fs::remove_file(&exe);
    std::fs::rename(&found, &exe).or_else(|_| std::fs::copy(&found, &exe).map(|_| ()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755))?;
    }
    let _ = std::fs::remove_dir_all(&unpack);
    let v = tokio::process::Command::new(&exe).arg("--version").output().await?;
    if !v.status.success() {
        bail!("the downloaded Soloist doesn't run");
    }
    crate::diag::log(format!("soloist: installed {}", String::from_utf8_lossy(&v.stdout).lines().next().unwrap_or_default()));
    Ok(())
}

fn find(dir: &std::path::Path, name: &str) -> Option<PathBuf> {
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let p = e.path();
        if p.is_dir() {
            if let Some(f) = find(&p, name) {
                return Some(f);
            }
        } else if p.file_name().is_some_and(|n| n == name) {
            return Some(p);
        }
    }
    None
}

/// Talk to Soloist's WebSocket until it closes.
async fn connect(port: u16, gen: u64) {
    let url = format!("ws://127.0.0.1:{port}");
    let ws = match tokio_tungstenite::connect_async(&url).await {
        Ok((ws, _)) => ws,
        Err(e) => {
            set_status(Status::Failed(format!("Couldn't reach Soloist: {e}")));
            return;
        }
    };
    let (mut write, mut read) = ws.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    *sender().lock().unwrap() = Some(tx.clone());
    remote().lock().unwrap().connected = true;
    let _ = tx.send(json!({"type": "command", "command": "get_auth_state"}).to_string());
    let writer = tokio::spawn(async move {
        while let Some(m) = rx.recv().await {
            if write.send(tokio_tungstenite::tungstenite::Message::Text(m.into())).await.is_err() {
                break;
            }
        }
    });
    // A full state now and then, in case an event was missed.
    let poll_tx = tx.clone();
    let poller = tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(3)).await;
            if poll_tx.send(json!({"type": "command", "command": "get_state"}).to_string()).is_err() {
                break;
            }
        }
    });
    while let Some(Ok(msg)) = read.next().await {
        if !current(gen) {
            break;
        }
        if let tokio_tungstenite::tungstenite::Message::Text(t) = msg {
            if let Ok(v) = serde_json::from_str::<Value>(&t) {
                on_event(&v);
            }
        }
    }
    writer.abort();
    poller.abort();
    let mut r = remote().lock().unwrap();
    r.connected = false;
}

fn on_event(v: &Value) {
    let kind = v["type"].as_str().unwrap_or_default();
    let d = if v["data"].is_object() { &v["data"] } else { v };
    let mut r = remote().lock().unwrap();
    match kind {
        "auth_state" => {
            r.logged_in = d["logged_in"].as_bool().unwrap_or(false);
            r.active = d["is_active"].as_bool().unwrap_or(false);
            let logged_in = r.logged_in;
            drop(r);
            set_status(if logged_in { Status::Ready } else { Status::NeedsPairing });
            return;
        }
        "error" => {
            crate::diag::log(format!("soloist: error {}", d["message"].as_str().unwrap_or_default()));
            return;
        }
        "device_changed" => {
            if let Some(a) = d["is_active"].as_bool() {
                r.active = a;
            }
        }
        _ => {}
    }
    if let Some(s) = d["status"].as_str() {
        r.status = s.to_string();
    }
    if let Some(u) = d.pointer("/item/uri").and_then(Value::as_str) {
        r.uri = u.to_string();
    }
    if let Some(a) = d["is_active"].as_bool() {
        r.active = a;
    }
    let pos = if d["position"].is_object() { &d["position"] } else { d };
    if let Some(ms) = pos["position_ms"].as_f64() {
        r.position_ms = ms;
        r.timestamp_ms = pos["timestamp_ms"].as_f64().unwrap_or_else(now_ms);
        r.speed = pos["speed"].as_f64().unwrap_or(1.0);
    }
    // Playing state means signed in, even if auth_state came first and said no.
    if kind == "playback_state" && !r.logged_in {
        r.logged_in = true;
        drop(r);
        set_status(Status::Ready);
    }
}

fn send(command: &str, extra: Value) {
    let mut m = json!({"type": "command", "command": command});
    if let (Some(o), Value::Object(e)) = (m.as_object_mut(), extra) {
        o.extend(e);
    }
    if let Some(tx) = sender().lock().unwrap().as_ref() {
        let _ = tx.send(m.to_string());
    }
}

/// What Tarn last asked Soloist to do.
#[derive(Default)]
struct Sync {
    /// (song, Tarn's play number): a new pair is a new start.
    key: Option<(String, u64)>,
    started: bool,
    need_seek: Option<f64>,
    last_cmd: Option<Instant>,
    last_seek: Option<Instant>,
    volume: Option<u32>,
}

fn sync_state() -> &'static Mutex<Sync> {
    static S: OnceLock<Mutex<Sync>> = OnceLock::new();
    S.get_or_init(Default::default)
}

static OWNS_PLAYBACK: AtomicBool = AtomicBool::new(false);

/// Make Soloist follow Tarn's player: called a few times a second with what
/// the player is doing. `song` is the current song when it is a Spotify one
/// playing through Soloist, else None (then Soloist is paused).
pub fn sync(song: Option<&str>, play_gen: u64, playing: bool, position: f64, volume: f32) {
    if !ready() {
        return;
    }
    let mut s = sync_state().lock().unwrap();
    let r = remote().lock().unwrap().clone();
    let recent = |t: Option<Instant>, ms: u64| t.is_some_and(|t| t.elapsed() < Duration::from_millis(ms));
    let Some(song) = song else {
        s.key = None;
        s.started = false;
        if OWNS_PLAYBACK.swap(false, Ordering::Relaxed) && r.playing() {
            send("pause", json!({}));
        }
        return;
    };
    let key = (song.to_string(), play_gen);
    if s.key.as_ref() != Some(&key) {
        s.key = Some(key);
        s.started = false;
        s.need_seek = None;
    }
    let vol = (volume.clamp(0.0, 1.0) * 100.0).round() as u32;
    if s.volume != Some(vol) {
        s.volume = Some(vol);
        send("set_volume", json!({"volume": vol}));
    }
    if !s.started {
        if !playing {
            return;
        }
        if !r.active {
            send("activate", json!({}));
        }
        send("play", json!({"uri": song}));
        OWNS_PLAYBACK.store(true, Ordering::Relaxed);
        s.started = true;
        s.last_cmd = Some(Instant::now());
        if position > 1.5 {
            s.need_seek = Some(position);
        }
        return;
    }
    if recent(s.last_cmd, 1200) {
        return;
    }
    if r.uri != song {
        // Soloist moved on by itself (its autoplay), or the play was lost.
        if playing {
            send("play", json!({"uri": song}));
            s.last_cmd = Some(Instant::now());
            s.need_seek = Some(position);
        }
        return;
    }
    if let Some(p) = s.need_seek.take() {
        send("seek", json!({"position_ms": (p * 1000.0) as u64}));
        s.last_seek = Some(Instant::now());
        s.last_cmd = Some(Instant::now());
        return;
    }
    if playing != r.playing() {
        send(if playing { "play" } else { "pause" }, json!({}));
        s.last_cmd = Some(Instant::now());
        return;
    }
    if playing && !recent(s.last_seek, 3000) && (r.position() - position).abs() > 2.5 {
        send("seek", json!({"position_ms": (position * 1000.0) as u64}));
        s.last_seek = Some(Instant::now());
        s.last_cmd = Some(Instant::now());
    }
}

/// A silent WAV file `secs` long: Tarn's player plays it while Soloist plays
/// the song, so everything that follows the player's clock still works.
pub fn silence(secs: f64) -> Vec<u8> {
    const RATE: u32 = 8000;
    let samples = (secs.max(1.0) * RATE as f64) as u32;
    let data_len = samples * 2;
    let mut v = Vec::with_capacity(44 + data_len as usize);
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + data_len).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes()); // PCM
    v.extend_from_slice(&1u16.to_le_bytes()); // mono
    v.extend_from_slice(&RATE.to_le_bytes());
    v.extend_from_slice(&(RATE * 2).to_le_bytes());
    v.extend_from_slice(&2u16.to_le_bytes());
    v.extend_from_slice(&16u16.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend_from_slice(&data_len.to_le_bytes());
    v.resize(44 + data_len as usize, 0);
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_is_a_wav_of_that_length() {
        let w = silence(2.0);
        assert_eq!(&w[..4], b"RIFF");
        assert_eq!(&w[8..12], b"WAVE");
        assert_eq!(w.len(), 44 + 2 * 8000 * 2);
    }

    #[test]
    fn reads_events() {
        on_event(&json!({"type": "playback_state", "status": "playing", "item": {"uri": "spotify:track:x"}, "position": {"position_ms": 1000.0, "timestamp_ms": now_ms(), "speed": 1.0}}));
        let r = remote().lock().unwrap().clone();
        assert_eq!(r.uri, "spotify:track:x");
        assert!(r.playing());
        assert!((r.position() - 1.0).abs() < 0.5);
    }
}
