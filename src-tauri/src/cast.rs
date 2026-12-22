//! Android Google Cast bridge + local LAN HTTP audio proxy.
//!
//! Kotlin's `CastManager` (Google Cast SDK + MediaRouter) polls `poll_cmd()`
//! from the main thread and reports Cast session / playback state back through
//! `update_from_kotlin(...)`. When casting is active, `lib.rs` routes
//! play/pause/seek/next to `CastManager` and serves the track audio (from disk
//! cache or upstream YouTube Music with Range support) over a LAN HTTP socket.

use serde::Serialize;

#[derive(Clone, Debug, Default, Serialize)]
pub struct CastStatus {
    pub available: bool,
    pub connected: bool,
    pub device: Option<String>,
    pub playing: bool,
    pub position: f64,
    pub duration: f64,
}

#[cfg(target_os = "android")]
mod imp {
    use super::CastStatus;
    use crate::models::Track;
    use crate::App;
    use parking_lot::Mutex;
    use std::collections::VecDeque;
    use std::sync::{Arc, OnceLock};
    use tauri::Emitter;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncSeekExt, AsyncWriteExt, BufReader};
    use tokio::net::{TcpListener, TcpStream};

    static APP: OnceLock<Arc<App>> = OnceLock::new();
    static HANDLE: OnceLock<tauri::AppHandle> = OnceLock::new();
    static PORT: OnceLock<u16> = OnceLock::new();
    static HTTP: OnceLock<reqwest::Client> = OnceLock::new();

    fn stream_http() -> &'static reqwest::Client {
        HTTP.get_or_init(|| {
            reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(10))
                .build()
                .unwrap_or_else(|_| reqwest::Client::new())
        })
    }
    static STATUS: Mutex<CastStatus> = Mutex::new(CastStatus {
        available: true,
        connected: false,
        device: None,
        playing: false,
        position: 0.0,
        duration: 0.0,
    });
    static CMDS: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());
    /// Secret part of every proxy URL, so other devices on the network can't
    /// use the phone (and its YouTube session) as an open audio proxy.
    static TOKEN: OnceLock<String> = OnceLock::new();
    /// Only songs actually sent to a Cast device are served.
    static ALLOWED: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());
    const ALLOWED_MAX: usize = 64;

    fn token() -> &'static str {
        TOKEN.get_or_init(|| {
            use rand::Rng;
            const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
            let mut rng = rand::thread_rng();
            (0..32).map(|_| CHARS[rng.gen_range(0..CHARS.len())] as char).collect()
        })
    }

    fn allow(id: &str) {
        let mut a = ALLOWED.lock();
        if !a.iter().any(|x| x == id) {
            a.push_back(id.to_string());
            while a.len() > ALLOWED_MAX {
                a.pop_front();
            }
        }
    }

    fn is_allowed(id: &str) -> bool {
        ALLOWED.lock().iter().any(|x| x == id)
    }

    fn valid_id(id: &str) -> bool {
        id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    }

    fn same(a: &str, b: &str) -> bool {
        a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
    }

    pub fn start(app: Arc<App>, handle: tauri::AppHandle) {
        let _ = APP.set(app);
        let _ = HANDLE.set(handle);
    }

    /// The LAN proxy, started on the first cast (not at launch): a Cast device
    /// fetches the audio from it. Returns its port, 0 if it couldn't start.
    fn ensure_server() -> u16 {
        if let Some(p) = PORT.get() {
            return *p;
        }
        let Some(app) = APP.get().cloned() else {
            return 0;
        };
        // Bound right here so the port is known before the Cast device asks.
        let std_listener = match std::net::TcpListener::bind("0.0.0.0:0") {
            Ok(l) => l,
            Err(e) => {
                eprintln!("cast proxy: bind failed: {e}");
                return 0;
            }
        };
        let Ok(addr) = std_listener.local_addr() else {
            return 0;
        };
        if std_listener.set_nonblocking(true).is_err() {
            return 0;
        }
        if PORT.set(addr.port()).is_err() {
            // Another thread won the race; drop ours.
            return PORT.get().copied().unwrap_or(0);
        }
        tauri::async_runtime::spawn(async move {
            let Ok(listener) = TcpListener::from_std(std_listener) else {
                eprintln!("cast proxy: listener failed");
                return;
            };
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    continue;
                };
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(e) = handle_conn(stream, app).await {
                        eprintln!("cast proxy: {e}");
                    }
                });
            }
        });
        addr.port()
    }

    pub fn status() -> CastStatus {
        STATUS.lock().clone()
    }

    pub fn is_connected() -> bool {
        STATUS.lock().connected
    }

    pub fn open_picker() {
        push_cmd(serde_json::json!({ "cmd": "open" }));
    }

    pub fn send_play() {
        if STATUS.lock().duration <= 0.0 {
            if let Some(app) = APP.get().cloned() {
                let snap = app.player.snapshot();
                if let Some(track) = snap.track {
                    let pos = snap.position.max(0.0);
                    tauri::async_runtime::spawn(async move {
                        let (url, mime, dur) = match app.ytm.stream(&track.id).await {
                            Ok(s) => (Some(s.url), s.mime, s.duration),
                            Err(_) => (None, None, None),
                        };
                        load_track(&track, url.as_deref(), mime.as_deref(), dur, pos, true);
                    });
                    return;
                }
            }
        }
        push_cmd(serde_json::json!({ "cmd": "play" }));
    }

    pub fn send_pause() {
        push_cmd(serde_json::json!({ "cmd": "pause" }));
    }

    pub fn send_seek(position: f64) {
        push_cmd(serde_json::json!({ "cmd": "seek", "position": position.max(0.0) }));
    }

    pub fn load_track(
        track: &Track,
        direct_url: Option<&str>,
        mime: Option<&str>,
        duration: Option<f64>,
        position: f64,
        playing: bool,
    ) {
        let port = ensure_server();
        allow(&track.id);
        let dur = duration
            .or_else(|| track.duration.map(|d| d as f64))
            .unwrap_or(0.0);
        let direct = direct_url
            .filter(|u| !u.is_empty() && !u.starts_with("cache://") && !u.starts_with(crate::ytm::BY_FILE))
            .unwrap_or("");
        let clean_mime = mime
            .and_then(|m| m.split(';').next())
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .unwrap_or("audio/mp4");
        push_cmd(serde_json::json!({
            "cmd": "load",
            "id": track.id,
            "title": track.title,
            "artist": track.artists.join(", "),
            "album": track.album.as_deref().unwrap_or(""),
            "cover": track.cover.as_deref().unwrap_or(""),
            "direct_url": direct,
            "port": port,
            "path": format!("/cast/{}/{}", token(), track.id),
            "mime": clean_mime,
            "position": position.max(0.0),
            "duration": dur.max(0.0),
            "playing": playing,
        }));
    }

    pub fn poll_cmd() -> Option<String> {
        CMDS.lock().pop_front()
    }

    pub fn update_from_kotlin(
        connected: bool,
        device: Option<String>,
        playing: bool,
        position: f64,
        duration: f64,
    ) {
        let was_connected = {
            let mut st = STATUS.lock();
            let prev = st.connected;
            st.available = true;
            st.connected = connected;
            st.device = device.filter(|s| !s.is_empty());
            st.playing = connected && playing;
            st.position = if connected { position.max(0.0) } else { 0.0 };
            st.duration = if connected { duration.max(0.0) } else { 0.0 };
            prev
        };
        let Some(app) = APP.get().cloned() else {
            return;
        };
        if let Some(h) = HANDLE.get() {
            let _ = h.emit("cast", status());
        }

        if !was_connected && connected {
            let snap = app.player.snapshot();
            let was_playing = snap.playing;
            app.player.pause();
            if let Some(track) = snap.track {
                let pos = snap.position.max(0.0);
                tauri::async_runtime::spawn(async move {
                    let (url, mime, dur) = match app.ytm.stream(&track.id).await {
                        Ok(s) => (Some(s.url), s.mime, s.duration),
                        Err(_) => (None, None, None),
                    };
                    load_track(&track, url.as_deref(), mime.as_deref(), dur, pos, was_playing);
                });
            }
        }
    }

    fn push_cmd(val: serde_json::Value) {
        let mut q = CMDS.lock();
        if q.len() >= 16 {
            q.pop_front();
        }
        q.push_back(val.to_string());
    }

    fn parse_range(raw: &str, total: u64) -> Option<(u64, u64)> {
        let s = raw.trim().strip_prefix("bytes=")?;
        let (a, b) = s.split_once('-')?;
        if a.is_empty() {
            let suffix: u64 = b.trim().parse().ok()?;
            if suffix == 0 || total == 0 {
                return None;
            }
            let start = total.saturating_sub(suffix);
            return Some((start, total - 1));
        }
        let start: u64 = a.trim().parse().ok()?;
        if start >= total {
            return None;
        }
        let end = if b.trim().is_empty() {
            total - 1
        } else {
            b.trim().parse::<u64>().ok()?.min(total - 1)
        };
        (start <= end).then_some((start, end))
    }

    async fn write_error(sock: &mut TcpStream, code: &str) -> anyhow::Result<()> {
        let body = format!("HTTP/1.1 {code}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        sock.write_all(body.as_bytes()).await?;
        Ok(())
    }

    async fn handle_conn(mut sock: TcpStream, app: Arc<App>) -> anyhow::Result<()> {
        let mut reader = BufReader::new(&mut sock);
        let mut req_line = String::new();
        if reader.read_line(&mut req_line).await? == 0 {
            return Ok(());
        }
        let mut parts = req_line.split_whitespace();
        let method = parts.next().unwrap_or("");
        let target = parts.next().unwrap_or("");

        let mut range_hdr: Option<String> = None;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).await? == 0 {
                break;
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                break;
            }
            if let Some((k, v)) = trimmed.split_once(':') {
                if k.trim().eq_ignore_ascii_case("range") {
                    range_hdr = Some(v.trim().to_string());
                }
            }
        }
        drop(reader);

        if method == "OPTIONS" {
            let hdr = "HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, HEAD, OPTIONS\r\nAccess-Control-Allow-Headers: Range, Content-Type\r\nAccess-Control-Expose-Headers: Content-Length, Content-Range, Accept-Ranges\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            sock.write_all(hdr.as_bytes()).await?;
            return Ok(());
        }
        if method != "GET" && method != "HEAD" {
            return write_error(&mut sock, "405 Method Not Allowed").await;
        }
        let path = target.split('?').next().unwrap_or("");
        // /cast/<token>/<video id>, and only songs sent to the Cast device.
        let Some((tok, id)) = path.strip_prefix("/cast/").and_then(|r| r.split_once('/')) else {
            return write_error(&mut sock, "404 Not Found").await;
        };
        if !same(tok, token()) || !valid_id(id) || !is_allowed(id) {
            return write_error(&mut sock, "404 Not Found").await;
        }
        let is_head = method == "HEAD";

        // Only yt-dlp can fetch it right now: get the whole song first.
        if !app.ytm.cache.has_complete(id) && app.ytm.stream(id).await.is_ok_and(|s| s.url.starts_with(crate::ytm::BY_FILE)) {
            app.ytm.prefetch(id).await;
        }
        if app.ytm.cache.has_complete(id) {
            let file_path = app.ytm.cache.final_path(id);
            let mut file = tokio::fs::File::open(&file_path).await?;
            let total = file.metadata().await?.len();
            let (status, start, end) = match range_hdr.as_deref().and_then(|r| parse_range(r, total)) {
                Some((s, e)) => ("206 Partial Content", s, e),
                None => ("200 OK", 0, total.saturating_sub(1)),
            };
            let len = if total == 0 { 0 } else { end - start + 1 };
            let mut hdr = format!(
                "HTTP/1.1 {status}\r\nContent-Type: audio/mp4\r\nAccept-Ranges: bytes\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Expose-Headers: Content-Length, Content-Range, Accept-Ranges\r\nContent-Length: {len}\r\nConnection: close\r\n"
            );
            if status.starts_with("206") {
                hdr.push_str(&format!("Content-Range: bytes {start}-{end}/{total}\r\n"));
            }
            hdr.push_str("\r\n");
            sock.write_all(hdr.as_bytes()).await?;
            if !is_head && len > 0 {
                file.seek(std::io::SeekFrom::Start(start)).await?;
                let mut remaining = len;
                let mut buf = vec![0u8; 64 * 1024];
                while remaining > 0 {
                    let want = (remaining as usize).min(buf.len());
                    let n = file.read(&mut buf[..want]).await?;
                    if n == 0 {
                        break;
                    }
                    sock.write_all(&buf[..n]).await?;
                    remaining -= n as u64;
                }
            }
            return Ok(());
        }

        let stream = match app.ytm.stream(id).await {
            Ok(s) => s,
            Err(_) => return write_error(&mut sock, "404 Not Found").await,
        };
        let http = stream_http();
        let mut req = if is_head {
            http.head(&stream.url)
        } else {
            http.get(&stream.url)
        };
        for (k, v) in &stream.headers {
            req = req.header(k.as_str(), v.as_str());
        }
        if let Some(r) = &range_hdr {
            req = req.header("Range", r.as_str());
        }
        let mut resp = req.send().await?;
        let status_code = resp.status();
        let status_line = if status_code.as_u16() == 206 {
            "206 Partial Content"
        } else if status_code.is_success() {
            "200 OK"
        } else {
            return write_error(&mut sock, "502 Bad Gateway").await;
        };
        let ctype = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string())
            .or(stream.mime.clone())
            .unwrap_or_else(|| "audio/mp4".to_string());
        let clen = resp
            .headers()
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());
        let crange = resp
            .headers()
            .get(reqwest::header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());

        let mut hdr = format!(
            "HTTP/1.1 {status_line}\r\nContent-Type: {ctype}\r\nAccept-Ranges: bytes\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Expose-Headers: Content-Length, Content-Range, Accept-Ranges\r\nConnection: close\r\n"
        );
        if let Some(l) = clen {
            hdr.push_str(&format!("Content-Length: {l}\r\n"));
        }
        if let Some(cr) = crange {
            hdr.push_str(&format!("Content-Range: {cr}\r\n"));
        }
        hdr.push_str("\r\n");
        sock.write_all(hdr.as_bytes()).await?;
        if !is_head {
            while let Some(bytes) = resp.chunk().await? {
                sock.write_all(&bytes).await?;
            }
        }
        Ok(())
    }
}

#[cfg(not(target_os = "android"))]
mod imp {
    use super::CastStatus;
    use crate::models::Track;
    use crate::App;
    use std::sync::Arc;

    pub fn start(_app: Arc<App>, _handle: tauri::AppHandle) {}
    pub fn status() -> CastStatus {
        CastStatus::default()
    }
    pub fn is_connected() -> bool {
        false
    }
    pub fn open_picker() {}
    pub fn send_play() {}
    pub fn send_pause() {}
    pub fn send_seek(_position: f64) {}
    pub fn load_track(
        _track: &Track,
        _direct_url: Option<&str>,
        _mime: Option<&str>,
        _duration: Option<f64>,
        _position: f64,
        _playing: bool,
    ) {
    }
    pub fn poll_cmd() -> Option<String> {
        None
    }
    pub fn update_from_kotlin(
        _connected: bool,
        _device: Option<String>,
        _playing: bool,
        _position: f64,
        _duration: f64,
    ) {
    }
}

pub use imp::*;
