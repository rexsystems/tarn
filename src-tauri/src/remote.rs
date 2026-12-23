//! Phone remote (desktop only): a tiny LAN-only HTTP server that serves one
//! control page. The desktop shows a QR code with
//! `http://<lan-ip>:<port>/#<token>`; every API call must carry that random
//! token in the `X-Tarn-Token` header. The token is kept in the data folder, so
//! the link survives restarts and apps like Islet stay connected; `new_link`
//! replaces it. Preference to keep it on is stored in settings and restored on
//! launch. Connections from public (non-LAN) addresses are refused.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use crate::host::Host;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::models::{Lyrics, Track};

/// Built from `src/remote` via `pnpm run build:remote` (Svelte → single HTML).
const PAGE: &str = include_str!("remote/index.html");
/// Tried first so the port (and QR host) stay stable between runs; falls back to any port.
const DEFAULT_PORT: u16 = 47_801;
const MAX_HEADER: usize = 8 * 1024;
const MAX_BODY: usize = 16 * 1024;
const MAX_CONNS: usize = 16;

#[derive(Clone, Debug, Default, Serialize)]
pub struct RemoteInfo {
    pub running: bool,
    pub url: Option<String>,
    /// QR code of `url` as an SVG document.
    pub qr_svg: Option<String>,
    pub error: Option<String>,
}

#[cfg(desktop)]
struct Running {
    url: String,
    qr_svg: String,
    stop: tokio::sync::watch::Sender<bool>,
}

#[cfg(desktop)]
static STATE: Mutex<Option<Running>> = Mutex::new(None);

#[cfg(desktop)]
pub fn info() -> RemoteInfo {
    match &*STATE.lock() {
        Some(r) => RemoteInfo { running: true, url: Some(r.url.clone()), qr_svg: Some(r.qr_svg.clone()), error: None },
        None => RemoteInfo::default(),
    }
}

#[cfg(not(desktop))]
pub fn info() -> RemoteInfo {
    RemoteInfo::default()
}

#[cfg(desktop)]
pub fn stop() {
    if let Some(r) = STATE.lock().take() {
        let _ = r.stop.send(true);
    }
}

#[cfg(not(desktop))]
pub fn stop() {}

#[cfg(desktop)]
pub async fn start(app: Arc<crate::App>, handle: Host) -> RemoteInfo {
    stop();
    let listener = match TcpListener::bind(("0.0.0.0", DEFAULT_PORT)).await {
        Ok(l) => l,
        Err(_) => match TcpListener::bind(("0.0.0.0", 0)).await {
            Ok(l) => l,
            Err(e) => return RemoteInfo { error: Some(format!("Couldn't open a port: {e}")), ..Default::default() },
        },
    };
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(DEFAULT_PORT);
    let Some(ip) = lan_ip() else {
        return RemoteInfo { error: Some("No local network found".into()), ..Default::default() };
    };
    let token = saved_token(app.store.data_dir());
    let url = format!("http://{}/#{token}", SocketAddr::new(ip, port));
    let qr_svg = match qr(&url) {
        Some(s) => s,
        None => return RemoteInfo { error: Some("Couldn't make the QR code".into()), ..Default::default() },
    };
    let (tx, rx) = tokio::sync::watch::channel(false);
    *STATE.lock() = Some(Running { url: url.clone(), qr_svg: qr_svg.clone(), stop: tx });
    crate::diag::log(format!("remote: listening on port {port}"));
    let srv = Arc::new(Server { app, handle, token, lyrics: Mutex::new(None), conns: Default::default() });
    tauri::async_runtime::spawn(serve(listener, srv, rx));
    RemoteInfo { running: true, url: Some(url), qr_svg: Some(qr_svg), error: None }
}

#[cfg(not(desktop))]
pub async fn start(_app: Arc<crate::App>, _handle: Host) -> RemoteInfo {
    RemoteInfo { running: false, url: None, qr_svg: None, error: Some("Phone remote runs on desktop".into()) }
}

pub(crate) fn new_token() -> String {
    let mut b = [0u8; 24];
    rand::rngs::OsRng.fill_bytes(&mut b);
    hex::encode(b)
}

const TOKEN_FILE: &str = "remote-token";

/// The saved token, or a new one written to the data folder (owner-only on Unix).
fn saved_token(dir: &std::path::Path) -> String {
    let path = dir.join(TOKEN_FILE);
    if let Ok(t) = std::fs::read_to_string(&path) {
        let t = t.trim();
        if t.len() == 48 && t.bytes().all(|b| b.is_ascii_hexdigit()) {
            return t.to_string();
        }
    }
    let token = new_token();
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    if let Ok(mut f) = open.open(&path) {
        let _ = std::io::Write::write_all(&mut f, token.as_bytes());
    }
    token
}

/// Drops the saved token; the next start makes a new link and the old one stops working.
pub fn forget_token(dir: &std::path::Path) {
    let _ = std::fs::remove_file(dir.join(TOKEN_FILE));
}

/// The address other devices on the LAN reach us at. Connecting a UDP
/// socket sends nothing; it only asks the OS which interface it would use.
#[cfg(desktop)]
pub(crate) fn lan_ip() -> Option<IpAddr> {
    #[cfg(debug_assertions)]
    if let Some(ip) = std::env::var("TARN_LAN_IP").ok().and_then(|v| v.parse().ok()) {
        return Some(ip);
    }
    let s = std::net::UdpSocket::bind(("0.0.0.0", 0)).ok()?;
    s.connect(("192.0.2.1", 9)).ok()?; // TEST-NET-1, never routed
    let ip = s.local_addr().ok()?.ip();
    (!ip.is_unspecified() && !ip.is_loopback()).then_some(ip)
}

#[cfg(desktop)]
pub(crate) fn qr(text: &str) -> Option<String> {
    use qrcode::render::svg;
    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    Some(
        code.render::<svg::Color>()
            .min_dimensions(220, 220)
            .quiet_zone(true)
            .dark_color(svg::Color("#000000"))
            .light_color(svg::Color("#ffffff"))
            .build(),
    )
}

/// Only private, link-local and loopback peers may talk to the remote.
pub(crate) fn is_local_peer(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => v.is_private() || v.is_loopback() || v.is_link_local(),
        IpAddr::V6(v) => {
            if let Some(v4) = v.to_ipv4_mapped() {
                return is_local_peer(IpAddr::V4(v4));
            }
            let s = v.segments()[0];
            v.is_loopback() || (s & 0xfe00) == 0xfc00 || (s & 0xffc0) == 0xfe80
        }
    }
}

/// Constant-time token check.
#[cfg(desktop)]
pub(crate) fn token_ok(given: &str, want: &str) -> bool {
    let (a, b) = (given.as_bytes(), want.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(desktop)]
struct Server {
    app: Arc<crate::App>,
    handle: Host,
    token: String,
    lyrics: Mutex<Option<(String, Lyrics)>>,
    conns: std::sync::atomic::AtomicUsize,
}

#[cfg(desktop)]
async fn serve(listener: TcpListener, srv: Arc<Server>, mut stop: tokio::sync::watch::Receiver<bool>) {
    use std::sync::atomic::Ordering;
    loop {
        tokio::select! {
            _ = stop.changed() => break,
            acc = listener.accept() => {
                let Ok((sock, peer)) = acc else { continue };
                if !is_local_peer(peer.ip()) || srv.conns.load(Ordering::Relaxed) >= MAX_CONNS {
                    drop(sock);
                    continue;
                }
                let srv = srv.clone();
                srv.conns.fetch_add(1, Ordering::Relaxed);
                tauri::async_runtime::spawn(async move {
                    let _ = tokio::time::timeout(Duration::from_secs(10), handle_conn(&srv, sock)).await;
                    srv.conns.fetch_sub(1, Ordering::Relaxed);
                });
            }
        }
    }
    crate::diag::log("remote: stopped");
}

#[cfg(desktop)]
pub(crate) struct Request {
    pub method: String,
    pub path: String,
    pub token: Option<String>,
    /// Party guests only (`votes.rs`).
    pub guest: Option<String>,
    pub body: Vec<u8>,
}

#[cfg(desktop)]
pub(crate) async fn read_request(sock: &mut TcpStream) -> Option<Request> {
    let mut buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 1024];
    let head_end = loop {
        let n = sock.read(&mut tmp).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break p;
        }
        if buf.len() > MAX_HEADER {
            return None;
        }
    };
    let head = std::str::from_utf8(&buf[..head_end]).ok()?;
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let method = first.next()?.to_string();
    let path = first.next()?.to_string();
    let mut len = 0usize;
    let mut token = None;
    let mut guest = None;
    for l in lines {
        let Some((k, v)) = l.split_once(':') else { continue };
        let v = v.trim();
        match k.trim().to_ascii_lowercase().as_str() {
            "content-length" => len = v.parse().ok()?,
            "x-tarn-token" => token = Some(v.to_string()),
            "x-tarn-guest" => guest = Some(v.to_string()),
            _ => {}
        }
    }
    if len > MAX_BODY {
        return None;
    }
    let mut body = buf[head_end + 4..].to_vec();
    while body.len() < len {
        let n = sock.read(&mut tmp).await.ok()?;
        if n == 0 {
            return None;
        }
        body.extend_from_slice(&tmp[..n]);
    }
    body.truncate(len);
    Some(Request { method, path, token, guest, body })
}

#[cfg(desktop)]
pub(crate) async fn respond(sock: &mut TcpStream, status: &str, ctype: &str, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nX-Frame-Options: DENY\r\n\
         Content-Security-Policy: default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src https: data:; connect-src 'self'\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    let _ = sock.write_all(head.as_bytes()).await;
    let _ = sock.write_all(body).await;
    let _ = sock.flush().await;
}

#[cfg(desktop)]
pub(crate) async fn json<T: Serialize>(sock: &mut TcpStream, v: &T) {
    let b = serde_json::to_vec(v).unwrap_or_default();
    respond(sock, "200 OK", "application/json", &b).await;
}

#[derive(Serialize)]
#[cfg(desktop)]
struct RemoteState<'a> {
    track: Option<&'a Track>,
    playing: bool,
    position: f64,
    duration: f64,
    volume: f32,
    liked: bool,
    disliked: bool,
    shuffle: bool,
    repeat: &'a str,
    index: usize,
    /// Up to 50 songs from the current one on.
    queue: &'a [std::borrow::Cow<'a, Track>],
    queue_start: usize,
}

#[derive(Deserialize)]
#[cfg(desktop)]
struct Cmd {
    cmd: String,
    #[serde(default)]
    value: Option<f64>,
    #[serde(default)]
    track: Option<Track>,
}

pub(crate) fn query_param<'a>(path: &'a str, key: &str) -> Option<&'a str> {
    let q = path.split_once('?')?.1;
    for part in q.split('&') {
        let (k, v) = part.split_once('=')?;
        if k == key {
            return Some(v);
        }
    }
    None
}

pub(crate) fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let h = || -> Option<u8> {
                    let a = (bytes[i + 1] as char).to_digit(16)?;
                    let b = (bytes[i + 2] as char).to_digit(16)?;
                    Some(((a as u8) << 4) | (b as u8))
                };
                if let Some(b) = h() {
                    out.push(b);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(desktop)]
async fn handle_conn(srv: &Server, mut sock: TcpStream) {
    let Some(req) = read_request(&mut sock).await else { return };
    let raw_path = req.path.as_str();
    let path = raw_path.split('?').next().unwrap_or("/");
    if req.method == "GET" && (path == "/" || path == "/index.html") {
        respond(&mut sock, "200 OK", "text/html; charset=utf-8", PAGE.as_bytes()).await;
        return;
    }
    if !path.starts_with("/api/") {
        respond(&mut sock, "404 Not Found", "text/plain", b"not found").await;
        return;
    }
    if !req.token.as_deref().is_some_and(|t| token_ok(t, &srv.token)) {
        respond(&mut sock, "401 Unauthorized", "text/plain", b"bad token").await;
        return;
    }
    let app = &srv.app;
    match (req.method.as_str(), path) {
        ("GET", "/api/state") => {
            let s = app.player.snapshot();
            let (queue, index) = app.player.queue_and_index();
            let start = index.min(queue.len());
            let end = (start + 50).min(queue.len());
            // The page works with queue positions: ids of local files stay here.
            let track = s.track.as_ref().map(crate::local_files::for_remote);
            let shown: Vec<_> = queue[start..end].iter().map(crate::local_files::for_remote).collect();
            json(&mut sock, &RemoteState {
                track: track.as_deref(),
                playing: s.playing,
                position: s.position,
                duration: s.duration,
                volume: s.volume,
                liked: s.liked,
                disliked: s.disliked,
                shuffle: s.shuffle,
                repeat: &s.repeat,
                index,
                queue: &shown,
                queue_start: start,
            })
            .await;
        }
        ("GET", "/api/search") => {
            let q = query_param(raw_path, "q").map(url_decode).unwrap_or_default();
            let q = q.trim().to_string();
            if q.is_empty() {
                json(&mut sock, &Vec::<Track>::new()).await;
                return;
            }
            if app.settings.lock().offline_mode {
                respond(&mut sock, "503 Service Unavailable", "text/plain", b"offline").await;
                return;
            }
            match app.ytm.search_tracks(&q).await {
                Ok(mut tracks) => {
                    tracks.truncate(25);
                    for t in &mut tracks {
                        t.ensure_cover();
                    }
                    json(&mut sock, &tracks).await;
                }
                Err(e) => {
                    crate::diag::log(format!("remote: search failed: {e}"));
                    respond(&mut sock, "502 Bad Gateway", "text/plain", b"search failed").await;
                }
            }
        }
        ("GET", "/api/lyrics") => {
            let id = app.player.snapshot().track.map(|t| t.id).unwrap_or_default();
            if id.is_empty() {
                json(&mut sock, &Lyrics::default()).await;
                return;
            }
            let cached = srv.lyrics.lock().as_ref().filter(|(i, _)| *i == id).map(|(_, l)| l.clone());
            let l = match cached {
                Some(l) => l,
                None => {
                    let l = if crate::local_files::is_local(&id) {
                        crate::lyrics_online(app, &id).await.unwrap_or_default()
                    } else {
                        app.ytm.lyrics(&id).await.unwrap_or_default()
                    };
                    *srv.lyrics.lock() = Some((id, l.clone()));
                    l
                }
            };
            json(&mut sock, &l).await;
        }
        ("POST", "/api/cmd") => {
            let Ok(c) = serde_json::from_slice::<Cmd>(&req.body) else {
                respond(&mut sock, "400 Bad Request", "text/plain", b"bad command").await;
                return;
            };
            run_cmd(srv, c).await;
            respond(&mut sock, "204 No Content", "text/plain", b"").await;
        }
        _ => respond(&mut sock, "404 Not Found", "text/plain", b"not found").await,
    }
}

#[cfg(desktop)]
async fn run_cmd(srv: &Server, c: Cmd) {
    use souvlaki::MediaControlEvent as E;
    let app = &srv.app;
    match c.cmd.as_str() {
        "toggle" => app.player.toggle(),
        "next" => crate::mpris::dispatch(app, E::Next, "phone remote"),
        "prev" => crate::mpris::dispatch(app, E::Previous, "phone remote"),
        "seek" => {
            if let Some(v) = c.value.filter(|v| v.is_finite() && *v >= 0.0) {
                app.player.seek(v);
            }
        }
        "volume" => {
            if let Some(v) = c.value.filter(|v| v.is_finite()) {
                let v = v.clamp(0.0, 1.0) as f32;
                app.player.set_volume(v);
            }
        }
        "like" => {
            let _ = srv.handle.emit("tray", "like");
        }
        "dislike" => {
            let _ = srv.handle.emit("tray", "dislike");
        }
        "shuffle" => {
            let on = !app.player.snapshot().shuffle;
            app.player.set_shuffle(on);
        }
        "repeat" => {
            let next = match app.player.snapshot().repeat.as_str() {
                "off" => "all",
                "all" => "one",
                _ => "off",
            };
            app.player.set_repeat(next);
        }
        "play_index" => {
            let Some(i) = c.value.filter(|v| v.is_finite() && *v >= 0.0).map(|v| v as usize) else { return };
            let (queue, _) = app.player.queue_and_index();
            if let Some(t) = queue.get(i).cloned() {
                if let Err(e) = crate::start_playback(app, t, queue, i).await {
                    crate::diag::log(format!("remote: play_index failed: {e}"));
                }
            }
        }
        "play_track" => {
            let Some(mut t) = c.track else { return };
            if t.id.trim().is_empty() {
                return;
            }
            t.ensure_cover();
            let queue = vec![t.clone()];
            if let Err(e) = crate::start_playback(app, t, queue, 0).await {
                crate::diag::log(format!("remote: play_track failed: {e}"));
            }
        }
        "queue_next" => {
            let Some(mut t) = c.track else { return };
            if t.id.trim().is_empty() {
                return;
            }
            t.ensure_cover();
            app.player.insert_next(vec![t]);
        }
        "queue_add" => {
            let Some(mut t) = c.track else { return };
            if t.id.trim().is_empty() {
                return;
            }
            t.ensure_cover();
            app.player.append(vec![t]);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_lan_peers() {
        for ok in ["192.168.1.20", "10.0.0.5", "172.16.3.4", "127.0.0.1", "169.254.1.1", "::1", "fe80::1", "fd00::2", "::ffff:192.168.0.9"] {
            assert!(is_local_peer(ok.parse().unwrap()), "{ok}");
        }
        for bad in ["8.8.8.8", "1.1.1.1", "2001:4860::8888", "::ffff:8.8.8.8", "172.32.0.1"] {
            assert!(!is_local_peer(bad.parse().unwrap()), "{bad}");
        }
    }

    #[test]
    fn token_survives_and_resets() {
        let dir = std::env::temp_dir().join(format!("tarn-remote-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let first = saved_token(&dir);
        assert_eq!(first.len(), 48);
        assert_eq!(saved_token(&dir), first);
        forget_token(&dir);
        assert_ne!(saved_token(&dir), first);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn token_compare() {
        let t = new_token();
        assert_eq!(t.len(), 48);
        assert!(token_ok(&t, &t));
        assert!(!token_ok("", &t));
        assert!(!token_ok(&t[..47], &t));
        assert_ne!(new_token(), t);
    }

    #[tokio::test]
    async fn parses_request_with_token_and_body() {
        let l = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = l.local_addr().unwrap();
        let client = tokio::spawn(async move {
            let mut c = TcpStream::connect(addr).await.unwrap();
            let body = br#"{"cmd":"seek","value":12.5}"#;
            let head = format!(
                "POST /api/cmd HTTP/1.1\r\nHost: x\r\nX-Tarn-Token: abc\r\nContent-Length: {}\r\n\r\n",
                body.len()
            );
            c.write_all(head.as_bytes()).await.unwrap();
            c.write_all(body).await.unwrap();
            c
        });
        let (mut s, _) = l.accept().await.unwrap();
        let r = read_request(&mut s).await.unwrap();
        let _c = client.await.unwrap();
        assert_eq!((r.method.as_str(), r.path.as_str(), r.token.as_deref()), ("POST", "/api/cmd", Some("abc")));
        let c: Cmd = serde_json::from_slice(&r.body).unwrap();
        assert_eq!((c.cmd.as_str(), c.value), ("seek", Some(12.5)));
    }

    #[test]
    fn page_has_no_external_assets() {
        assert!(!PAGE.contains("src=\"http"));
        assert!(PAGE.contains("X-Tarn-Token"));
        assert!(PAGE.contains("/api/search"));
        assert!(PAGE.contains("play_track"));
    }

    #[test]
    fn qr_renders() {
        let s = qr("http://192.168.1.2:47801/#abc").unwrap();
        assert!(s.contains("<svg"));
    }
}
