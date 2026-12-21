//! Discord Rich Presence: Listening status with album cover.
//! Failures are non-fatal (Discord not running, reconnect, etc).

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use discord_rich_presence::{
    activity::{Activity, ActivityType, Assets, Button, StatusDisplayType, Timestamps},
};

use crate::ytm::upgrade_cover;

/// Public Discord Application ID for Tarn (Rich Presence).
/// Create at https://discord.com/developers/applications (name it Tarn) - no secret needed.
/// Override with env `TARN_DISCORD_CLIENT_ID` for local testing.
fn client_id() -> String {
    std::env::var("TARN_DISCORD_CLIENT_ID").unwrap_or_else(|_| CLIENT_ID.to_string())
}

const CLIENT_ID: &str = "1571320476662497340";

pub fn start(app: Arc<crate::App>) {
    std::thread::Builder::new()
        .name("tarn-discord".into())
        .spawn(move || {
            if let Err(e) = run(app) {
                eprintln!("discord presence: {e}");
            }
        })
        .ok();
}

fn run(app: Arc<crate::App>) -> Result<(), String> {
    let mut client: Option<Conn> = None;
    let mut last_sig: Option<String> = None;
    let mut enabled_last = true;
    let mut clear_needed = false;
    let mut last_conn_err: Option<String> = None;
    // Wall-clock start (now - position) we last told Discord about.
    let mut last_start: Option<f64> = None;

    loop {
        let enabled = app.discord_enabled();
        if !enabled {
            if enabled_last {
                if let Some(c) = client.as_mut() {
                    if c.clear().is_err() {
                        client = None;
                    }
                }
                last_sig = None;
                clear_needed = false;
            }
            enabled_last = false;
            std::thread::sleep(Duration::from_millis(800));
            continue;
        }
        enabled_last = true;

        if client.is_none() {
            match connect() {
                Ok(c) => {
                    eprintln!("discord presence: connected");
                    crate::diag::log("discord presence: connected");
                    last_conn_err = None;
                    client = Some(c);
                    last_sig = None;
                }
                Err(e) => {
                    // Log each distinct failure once so the diagnostics show
                    // why presence is missing (no socket, Discord closed...).
                    if last_conn_err.as_deref() != Some(e.as_str()) {
                        crate::diag::log(format!("discord presence: {e}"));
                        last_conn_err = Some(e.clone());
                    }
                    // Missing app id / Discord closed - quiet backoff.
                    if e.contains("CLIENT_ID") {
                        std::thread::sleep(Duration::from_secs(30));
                    } else {
                        std::thread::sleep(Duration::from_secs(5));
                    }
                    continue;
                }
            }
        }

        let snap = app.player.snapshot();
        let Some(track) = snap.track.as_ref() else {
            if clear_needed {
                if let Some(c) = client.as_mut() {
                    if c.clear().is_err() {
                        client = None;
                    }
                }
                clear_needed = false;
                last_sig = None;
            }
            std::thread::sleep(Duration::from_millis(500));
            continue;
        };

        let artists = track.artists.join(", ");
        let cover = track
            .cover
            .as_deref()
            .map(upgrade_cover)
            .filter(|u| u.starts_with("http"));
        // Only re-send when something visible changes. Re-sending on every
        // position tick makes Discord reload the cover constantly.
        // Optional "Listen along" button while hosting on a jam server.
        let jam_link = if app.settings.lock().jam_discord_button { crate::jam::public_link() } else { None };
        let sig = format!(
            "{}|{}|{}|{}|{}",
            track.id,
            snap.playing,
            cover.as_deref().unwrap_or(""),
            artists,
            jam_link.as_deref().unwrap_or("")
        );
        let now_s = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        let start_est = now_s - snap.position.max(0.0);
        // A seek (or a stall) shifts the implied start time.
        let drifted = snap.playing
            && last_start.is_some_and(|ls| (ls - start_est).abs() > 3.0);

        if Some(&sig) == last_sig.as_ref() && !drifted {
            std::thread::sleep(Duration::from_millis(400));
            continue;
        }

        // Nothing to link to for the user's own files.
        let ytm_url = crate::spotify::web_url(&track.id).or_else(|| {
            (!crate::local_files::is_local(&track.id)).then(|| format!("https://music.youtube.com/watch?v={}", track.id))
        });
        let album = track.album.as_deref().unwrap_or("");
        let large_text = if !album.is_empty() {
            album
        } else if !artists.is_empty() {
            artists.as_str()
        } else {
            "Tarn"
        };

        let mut assets = Assets::new().large_text(large_text);
        if let Some(ref url) = cover {
            assets = assets.large_image(url.as_str());
        }

        let mut activity = Activity::new()
            .activity_type(ActivityType::Listening)
            .status_display_type(StatusDisplayType::Details)
            .details(track.title.as_str())
            .state(if artists.is_empty() {
                "Tarn"
            } else {
                artists.as_str()
            })
            .assets(assets)
            .buttons({
                let mut b = Vec::new();
                if let Some(u) = ytm_url.as_deref() {
                    let label = if crate::spotify::is_spotify(&track.id) { "Play on Spotify" } else { "Play on YouTube Music" };
                    b.push(Button::new(label, u));
                }
                if let Some(l) = jam_link.as_deref() {
                    b.push(Button::new("Listen along", l));
                }
                b
            });

        if snap.playing && snap.duration > 1.0 {
            if let Some(ts) = timestamps(snap.position, snap.duration) {
                activity = activity.timestamps(ts);
            }
        }

        let c = client.as_mut().unwrap();
        match c.set(activity) {
            Ok(None) => {
                last_sig = Some(sig);
                last_start = Some(start_est);
                clear_needed = true;
            }
            Ok(Some(reason)) => {
                // Discord refused this payload (it says why). Log it once per
                // track and don't resend until something changes.
                crate::diag::log(format!("discord presence: rejected: {reason}"));
                last_sig = Some(sig);
                last_start = Some(start_est);
                clear_needed = true;
            }
            Err(e) => {
                eprintln!("discord presence: set_activity: {e}; reconnecting");
                crate::diag::log(format!("discord presence: set_activity: {e}; reconnecting"));
                c.close();
                client = None;
                last_sig = None;
                std::thread::sleep(Duration::from_secs(2));
                continue;
            }
        }

        std::thread::sleep(Duration::from_millis(400));
    }
}

fn connect() -> Result<Conn, String> {
    let id = client_id();
    if id == "REPLACE_ME_DISCORD_APP_ID" || id.is_empty() {
        return Err("set TARN_DISCORD_CLIENT_ID or CLIENT_ID in discord.rs".into());
    }
    Conn::open(&id)
}

/// Our own IPC client on macOS/Linux. The crate's never reads Discord's
/// replies, and they pile up in the socket: on macOS a local socket holds
/// only 8 KB, so after a few songs Discord can't write to us and stops taking
/// updates. Here every reply is read, with a time limit so a Discord that
/// stops answering can never freeze this thread.
#[cfg(unix)]
struct Conn {
    sock: std::os::unix::net::UnixStream,
    buf: Vec<u8>,
}

#[cfg(unix)]
impl Conn {
    const REPLY_WAIT: Duration = Duration::from_secs(4);

    fn open(client_id: &str) -> Result<Self, String> {
        use std::os::unix::net::UnixStream;
        let mut bases: Vec<std::path::PathBuf> = ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"]
            .iter()
            .filter_map(|k| std::env::var_os(k).map(Into::into))
            .collect();
        bases.push("/tmp".into());
        const SUB: [&str; 7] = [
            "",
            "app/com.discordapp.Discord/",
            "app/dev.vencord.Vesktop/",
            ".flatpak/com.discordapp.Discord/xdg-run/",
            ".flatpak/dev.vencord.Vesktop/xdg-run/",
            "snap.discord-canary/",
            "snap.discord/",
        ];
        let mut found = false;
        for base in &bases {
            for sub in SUB {
                for i in 0..10 {
                    let path = base.join(sub).join(format!("discord-ipc-{i}"));
                    if !path.exists() {
                        continue;
                    }
                    found = true;
                    // A stale socket from a crashed Discord refuses; try the next.
                    let Ok(sock) = UnixStream::connect(&path) else { continue };
                    let _ = sock.set_read_timeout(Some(Self::REPLY_WAIT));
                    let _ = sock.set_write_timeout(Some(Self::REPLY_WAIT));
                    let mut c = Self { sock, buf: Vec::new() };
                    c.send(0, &serde_json::json!({ "v": 1, "client_id": client_id }))?;
                    match c.recv()? {
                        Some((2, v)) => return Err(format!("handshake refused: {v}")),
                        Some(_) => return Ok(c),
                        None => return Err("handshake: no answer from Discord".into()),
                    }
                }
            }
        }
        Err(if found { "connect: Discord refused the connection" } else { "connect: Discord is not running" }.into())
    }

    fn send(&mut self, op: u32, v: &serde_json::Value) -> Result<(), String> {
        use std::io::Write;
        let body = v.to_string();
        let mut frame = Vec::with_capacity(8 + body.len());
        frame.extend_from_slice(&op.to_le_bytes());
        frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
        frame.extend_from_slice(body.as_bytes());
        self.sock.write_all(&frame).map_err(|e| format!("write: {e}"))
    }

    /// Next frame, or `None` if Discord said nothing in time. Partial frames
    /// stay in `buf`, so a timeout never loses our place in the stream.
    fn recv(&mut self) -> Result<Option<(u32, serde_json::Value)>, String> {
        use std::io::{ErrorKind, Read};
        loop {
            if self.buf.len() >= 8 {
                let op = u32::from_le_bytes(self.buf[0..4].try_into().unwrap());
                let len = u32::from_le_bytes(self.buf[4..8].try_into().unwrap()) as usize;
                if self.buf.len() >= 8 + len {
                    let v = serde_json::from_slice(&self.buf[8..8 + len]).unwrap_or(serde_json::Value::Null);
                    self.buf.drain(..8 + len);
                    return Ok(Some((op, v)));
                }
            }
            let mut chunk = [0u8; 4096];
            match self.sock.read(&mut chunk) {
                Ok(0) => return Err("Discord closed the connection".into()),
                Ok(n) => self.buf.extend_from_slice(&chunk[..n]),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => return Ok(None),
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(format!("read: {e}")),
            }
        }
    }

    /// Send SET_ACTIVITY and read replies until ours arrives. `Ok(Some(msg))`
    /// is Discord refusing the payload; a late reply (Discord rate-limits
    /// bursts) is skipped next time by its nonce.
    fn command(&mut self, activity: serde_json::Value) -> Result<Option<String>, String> {
        let nonce = format!("{:x}", SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
        let msg = serde_json::json!({
            "cmd": "SET_ACTIVITY",
            "args": { "pid": std::process::id(), "activity": activity },
            "nonce": nonce,
        });
        self.send(1, &msg)?;
        loop {
            let Some((op, v)) = self.recv()? else {
                crate::diag::debug("discord presence: no reply in time");
                return Ok(None);
            };
            match op {
                2 => return Err(format!("closed by Discord: {v}")),
                3 => {
                    self.send(4, &v)?;
                    continue;
                }
                _ => {}
            }
            if v["nonce"] != nonce.as_str() {
                continue;
            }
            if v["evt"] == "ERROR" {
                return Ok(Some(v["data"]["message"].as_str().unwrap_or("unknown error").to_string()));
            }
            return Ok(None);
        }
    }

    fn set(&mut self, a: Activity) -> Result<Option<String>, String> {
        let v = serde_json::to_value(&a).map_err(|e| e.to_string())?;
        self.command(v)
    }

    fn clear(&mut self) -> Result<Option<String>, String> {
        self.command(serde_json::Value::Null)
    }

    fn close(&mut self) {
        let _ = self.send(2, &serde_json::json!({}));
        let _ = self.sock.shutdown(std::net::Shutdown::Both);
    }
}

/// Windows: the crate's named-pipe client.
#[cfg(not(unix))]
struct Conn(discord_rich_presence::DiscordIpcClient);

#[cfg(not(unix))]
impl Conn {
    fn open(client_id: &str) -> Result<Self, String> {
        use discord_rich_presence::DiscordIpc;
        let mut c = discord_rich_presence::DiscordIpcClient::new(client_id);
        c.connect().map_err(|e| format!("connect: {e}"))?;
        Ok(Self(c))
    }
    fn set(&mut self, a: Activity) -> Result<Option<String>, String> {
        use discord_rich_presence::DiscordIpc;
        self.0.set_activity(a).map(|()| None).map_err(|e| e.to_string())
    }
    fn clear(&mut self) -> Result<Option<String>, String> {
        use discord_rich_presence::DiscordIpc;
        self.0.clear_activity().map(|()| None).map_err(|e| e.to_string())
    }
    fn close(&mut self) {
        use discord_rich_presence::DiscordIpc;
        let _ = self.0.close();
    }
}

fn timestamps(position: f64, duration: f64) -> Option<Timestamps> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
    let pos = Duration::from_secs_f64(position.max(0.0));
    let dur = Duration::from_secs_f64(duration.max(0.0));
    let start = now.checked_sub(pos)?;
    let end = start.checked_add(dur)?;
    // discord-rich-presence 1.1 documents ms; IPC historically used seconds.
    // Seconds match working music clients (trackpresence, jellyfin-rpc).
    Some(
        Timestamps::new()
            .start(start.as_secs() as i64)
            .end(end.as_secs() as i64),
    )
}
