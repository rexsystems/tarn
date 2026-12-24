//! Hands one file made here (a clip, a ringtone) to the phone: a QR code with
//! an address on the local network where only that file is. It goes away after
//! a quarter of an hour, or when the next one is offered.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::remote;

const OPEN_FOR: Duration = Duration::from_secs(15 * 60);

/// Texts of the page on the phone.
#[derive(Clone, Debug)]
pub struct Page {
    pub title: String,
    pub save: String,
    pub hint: String,
}

#[derive(Clone, Debug)]
pub struct Offer {
    pub url: String,
    pub qr_svg: String,
}

struct Served {
    path: PathBuf,
    token: String,
    page: Page,
}

/// The offer that counts; a new number ends the others.
static RUN: AtomicU64 = AtomicU64::new(0);

pub fn stop() {
    RUN.fetch_add(1, Ordering::SeqCst);
}

pub async fn offer(path: PathBuf, page: Page) -> Result<Offer, String> {
    let ip = remote::lan_ip().ok_or("No local network found")?;
    let l = TcpListener::bind(("0.0.0.0", 0)).await.map_err(|e| format!("Couldn't open a port: {e}"))?;
    let port = l.local_addr().map_err(|e| e.to_string())?.port();
    // Short, so that the code is easy to scan; it lives for minutes.
    let token = remote::new_token()[..16].to_string();
    let url = format!("http://{}/{token}", std::net::SocketAddr::new(ip, port));
    let qr_svg = remote::qr(&url).ok_or("Couldn't make the QR code")?;
    let run = RUN.fetch_add(1, Ordering::SeqCst) + 1;
    let s = Arc::new(Served { path, token, page });
    tauri::async_runtime::spawn(async move {
        let end = tokio::time::Instant::now() + OPEN_FOR;
        while RUN.load(Ordering::SeqCst) == run && tokio::time::Instant::now() < end {
            let Ok(Ok((sock, peer))) = tokio::time::timeout(Duration::from_secs(1), l.accept()).await else { continue };
            if remote::is_local_peer(peer.ip()) {
                let s = s.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = tokio::time::timeout(Duration::from_secs(300), serve(&s, sock)).await;
                });
            }
        }
    });
    Ok(Offer { url, qr_svg })
}

fn mime(p: &Path) -> &'static str {
    match p.extension().and_then(|e| e.to_str()) {
        Some("mp4") => "video/mp4",
        Some("mp3") => "audio/mpeg",
        Some("m4a") => "audio/mp4",
        _ => "application/octet-stream",
    }
}

/// `bytes=a-b`, `bytes=a-` or `bytes=-n` as first and last byte.
fn range(h: &str, len: u64) -> Option<(u64, u64)> {
    let (a, b) = h.trim().strip_prefix("bytes=")?.split_once('-')?;
    let (a, b) = match (a.trim().parse::<u64>(), b.trim().parse::<u64>()) {
        (Ok(a), Ok(b)) => (a, b.min(len.saturating_sub(1))),
        (Ok(a), Err(_)) => (a, len.saturating_sub(1)),
        (Err(_), Ok(n)) => (len.saturating_sub(n), len.saturating_sub(1)),
        _ => return None,
    };
    (a <= b && a < len).then_some((a, b))
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn html(s: &Served) -> String {
    let (t, src) = (esc(&s.page.title), format!("/{}/f", s.token));
    let player = if mime(&s.path).starts_with("video") {
        format!(r#"<video src="{src}" controls playsinline loop></video>"#)
    } else {
        format!(r#"<audio src="{src}" controls></audio>"#)
    };
    format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>{t}</title><style>body{{margin:0;min-height:100vh;box-sizing:border-box;padding:28px 20px;display:flex;flex-direction:column;align-items:center;justify-content:center;gap:20px;background:#12100e;color:#f5f2ec;font:16px/1.45 system-ui,sans-serif;text-align:center}}video{{max-width:100%;max-height:62vh;border-radius:16px}}audio{{width:100%;max-width:420px}}h1{{font-size:20px;margin:0}}a{{display:block;box-sizing:border-box;width:100%;max-width:420px;padding:16px;border-radius:999px;background:#e0a458;color:#1a1410;font-weight:700;text-decoration:none}}p{{margin:0;max-width:420px;color:#b8b0a6;font-size:14px}}</style></head><body><h1>{t}</h1>{player}<a href="{src}?save" download>{}</a><p>{}</p></body></html>"#,
        esc(&s.page.save),
        esc(&s.page.hint)
    )
}

async fn serve(s: &Served, mut sock: TcpStream) -> std::io::Result<()> {
    let mut buf = Vec::with_capacity(1024);
    let mut b = [0u8; 1024];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = sock.read(&mut b).await?;
        if n == 0 || buf.len() > 16 * 1024 {
            return Ok(());
        }
        buf.extend_from_slice(&b[..n]);
    }
    let head = String::from_utf8_lossy(&buf).to_string();
    let mut first = head.lines().next().unwrap_or("").split(' ');
    let (method, path) = (first.next().unwrap_or(""), first.next().unwrap_or(""));
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let mut parts = path.trim_start_matches('/').split('/');
    let ok = matches!(method, "GET" | "HEAD") && remote::token_ok(parts.next().unwrap_or(""), &s.token);
    let file = match parts.next() {
        None | Some("") => false,
        Some("f") => true,
        _ => return plain(&mut sock, "404 Not Found").await,
    };
    if !ok {
        return plain(&mut sock, "404 Not Found").await;
    }
    if !file {
        let body = html(s);
        let h = format!("HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n", body.len());
        sock.write_all(h.as_bytes()).await?;
        if method == "GET" {
            sock.write_all(body.as_bytes()).await?;
        }
        return sock.flush().await;
    }
    let mut f = tokio::fs::File::open(&s.path).await?;
    let len = f.metadata().await?.len();
    let asked = head.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("range")).and_then(|(_, v)| range(v, len)));
    let (a, z) = asked.unwrap_or((0, len.saturating_sub(1)));
    let mut h = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n",
        if asked.is_some() { "206 Partial Content" } else { "200 OK" },
        mime(&s.path),
        if len == 0 { 0 } else { z - a + 1 }
    );
    if asked.is_some() {
        h += &format!("Content-Range: bytes {a}-{z}/{len}\r\n");
    }
    if query == "save" {
        let name = s.path.file_name().and_then(|n| n.to_str()).unwrap_or("tarn");
        let plain: String = name.chars().map(|c| if c.is_ascii() && c != '"' && c != '\\' { c } else { '_' }).collect();
        let full: String = name.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
        h += &format!("Content-Disposition: attachment; filename=\"{plain}\"; filename*=UTF-8''{full}\r\n");
    }
    h += "\r\n";
    sock.write_all(h.as_bytes()).await?;
    if method == "GET" && len > 0 {
        f.seek(std::io::SeekFrom::Start(a)).await?;
        tokio::io::copy(&mut f.take(z - a + 1), &mut sock).await?;
    }
    sock.flush().await
}

async fn plain(sock: &mut TcpStream, status: &str) -> std::io::Result<()> {
    sock.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()).await?;
    sock.flush().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        assert_eq!(range("bytes=0-1", 100), Some((0, 1)));
        assert_eq!(range(" bytes=90-", 100), Some((90, 99)));
        assert_eq!(range("bytes=-10", 100), Some((90, 99)));
        assert_eq!(range("bytes=50-900", 100), Some((50, 99)));
        assert_eq!(range("bytes=100-", 100), None);
        assert_eq!(range("lines=1-2", 100), None);
    }

    #[tokio::test]
    async fn only_with_the_token() {
        let path = std::env::temp_dir().join(format!("tarn-send-{}.mp3", std::process::id()));
        std::fs::write(&path, b"0123456789").unwrap();
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = l.local_addr().unwrap();
        let s = Arc::new(Served { path: path.clone(), token: "abc123".into(), page: Page { title: "A <b>".into(), save: "Save".into(), hint: "Hint".into() } });
        tokio::spawn(async move {
            while let Ok((sock, _)) = l.accept().await {
                let _ = serve(&s, sock).await;
            }
        });
        let get = |p: &'static str, extra: &'static str| async move {
            let mut c = TcpStream::connect(at).await.unwrap();
            c.write_all(format!("GET {p} HTTP/1.1\r\nHost: x\r\n{extra}\r\n").as_bytes()).await.unwrap();
            let mut out = String::new();
            c.read_to_string(&mut out).await.unwrap();
            out
        };
        assert!(get("/abc123", "").await.contains("A &lt;b&gt;"));
        assert!(get("/abc123/f", "").await.ends_with("\r\n\r\n0123456789"));
        let part = get("/abc123/f", "Range: bytes=2-4\r\n").await;
        assert!(part.starts_with("HTTP/1.1 206") && part.contains("Content-Range: bytes 2-4/10") && part.ends_with("\r\n\r\n234"));
        assert!(get("/abc123/f?save", "").await.contains("attachment"));
        for p in ["/", "/wrong", "/wrong/f", "/abc123/../../etc/passwd", "/abc1234/f"] {
            assert!(get(p, "").await.starts_with("HTTP/1.1 404"), "{p}");
        }
        let _ = std::fs::remove_file(path);
    }
}
