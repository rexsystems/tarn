//! tarn-server: Tarn in the browser, hosted at home.
//!
//! The same backend as the desktop app (player, AutoMix, offline, stats,
//! YouTube Music session...) without a window. The UI is the regular Svelte
//! app built for the web (`pnpm build:web`, embedded in the binary); it calls
//! the desktop app's commands over HTTP and gets events and sound over
//! WebSockets.
//!
//! Environment:
//! * `TARN_PORT` (8484), `TARN_BIND` (0.0.0.0)
//! * `TARN_PASSWORD` - password for the web UI. Unset: one is generated and
//!   printed on first start. Empty (`TARN_PASSWORD=`): no password (only on a
//!   network you trust).
//! * `XDG_DATA_HOME` - where Tarn keeps its data (Docker: /data).

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use parking_lot::Mutex;
use rand::Rng;
use serde::{Deserialize, Serialize};

use crate::{start_core, App, AppS, Bus, Host};

#[derive(rust_embed::RustEmbed)]
#[folder = "../dist-web/"]
#[allow_missing = true]
struct Web;

const COOKIE: &str = "tarn_key";

#[derive(Clone)]
struct Srv {
    app: AppS,
    host: Host,
    bus: Bus,
    /// None: no password.
    password: Option<String>,
    token: String,
    fails: Arc<Mutex<(Instant, u32)>>,
}

#[derive(Serialize, Deserialize, Default)]
struct Saved {
    password: String,
    token: String,
}

fn random_string(n: usize) -> String {
    const CHARS: &[u8] = b"abcdefghjkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut rng = rand::thread_rng();
    (0..n).map(|_| CHARS[rng.gen_range(0..CHARS.len())] as char).collect()
}

/// Password + cookie token, kept in the data dir so logins survive restarts.
fn credentials(dir: &std::path::Path) -> (Option<String>, String, bool) {
    let path = dir.join("server.json");
    let mut saved: Saved = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let mut generated = false;
    if saved.token.is_empty() {
        saved.token = random_string(40);
    }
    let password = match std::env::var("TARN_PASSWORD") {
        Ok(p) if p.is_empty() => None,
        Ok(p) => {
            // A changed password logs every browser out.
            if saved.password != p {
                saved.password = p.clone();
                saved.token = random_string(40);
            }
            Some(p)
        }
        Err(_) => {
            if saved.password.is_empty() {
                saved.password = random_string(12);
                generated = true;
            }
            Some(saved.password.clone())
        }
    };
    if let Ok(bytes) = serde_json::to_vec_pretty(&saved) {
        let _ = std::fs::write(&path, bytes);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
    }
    (password, saved.token, generated)
}

fn authed(s: &Srv, headers: &HeaderMap) -> bool {
    if s.password.is_none() {
        return true;
    }
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .any(|(k, v)| k == COOKIE && constant_eq(v.as_bytes(), s.token.as_bytes()))
}

fn constant_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn unauthorized() -> Response {
    (StatusCode::UNAUTHORIZED, Json(serde_json::json!({ "error": "login" }))).into_response()
}

fn error(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(serde_json::json!({ "error": msg.into() }))).into_response()
}

// ------------------------------------------------------------------ handlers

async fn session(State(s): State<Srv>, headers: HeaderMap) -> Response {
    Json(serde_json::json!({
        "authed": authed(&s, &headers),
        "password": s.password.is_some(),
    }))
    .into_response()
}

#[derive(Deserialize)]
struct LoginBody {
    password: String,
}

async fn login(State(s): State<Srv>, Json(body): Json<LoginBody>) -> Response {
    let Some(pw) = s.password.as_ref() else {
        return StatusCode::NO_CONTENT.into_response();
    };
    {
        let mut f = s.fails.lock();
        if f.0.elapsed() > Duration::from_secs(60) {
            *f = (Instant::now(), 0);
        }
        if f.1 >= 10 {
            return error(StatusCode::TOO_MANY_REQUESTS, "too many attempts");
        }
    }
    if !constant_eq(body.password.trim().as_bytes(), pw.as_bytes()) {
        s.fails.lock().1 += 1;
        // Slow down guessing.
        tokio::time::sleep(Duration::from_millis(400)).await;
        return error(StatusCode::FORBIDDEN, "wrong password");
    }
    let cookie = format!(
        "{COOKIE}={}; Path=/; Max-Age=31536000; HttpOnly; SameSite=Lax",
        s.token
    );
    ([(header::SET_COOKIE, cookie)], StatusCode::NO_CONTENT).into_response()
}

async fn invoke(
    State(s): State<Srv>,
    Path(cmd): Path<String>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if !authed(&s, &headers) {
        return unauthorized();
    }
    let args: serde_json::Value = if body.is_empty() {
        serde_json::Value::Null
    } else {
        match serde_json::from_slice(&body) {
            Ok(v) => v,
            Err(e) => return error(StatusCode::BAD_REQUEST, format!("bad JSON: {e}")),
        }
    };
    // A panicking command must not take the server down.
    let task = tokio::spawn({
        let (app, host) = (s.app.clone(), s.host.clone());
        async move { crate::server_api::dispatch(app, host, &cmd, args).await }
    });
    match task.await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => error(StatusCode::BAD_REQUEST, e),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, format!("command failed: {e}")),
    }
}

async fn events(State(s): State<Srv>, headers: HeaderMap, ws: WebSocketUpgrade) -> Response {
    if !authed(&s, &headers) {
        return unauthorized();
    }
    let rx = s.bus.0.subscribe();
    ws.on_upgrade(move |socket| events_loop(socket, rx))
}

async fn events_loop(mut socket: WebSocket, mut rx: tokio::sync::broadcast::Receiver<Arc<str>>) {
    use tokio::sync::broadcast::error::RecvError;
    loop {
        tokio::select! {
            msg = rx.recv() => match msg {
                Ok(text) => {
                    if socket.send(Message::Text(text.as_ref().into())).await.is_err() {
                        return;
                    }
                }
                // Slow tab: skipped some events; the next "player" resyncs it.
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return,
            },
            incoming = socket.recv() => match incoming {
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return,
                _ => {}
            },
        }
    }
}

async fn audio(State(s): State<Srv>, headers: HeaderMap, ws: WebSocketUpgrade) -> Response {
    if !authed(&s, &headers) {
        return unauthorized();
    }
    ws.on_upgrade(move |socket| audio_loop(socket))
}

async fn audio_loop(mut socket: WebSocket) {
    use tokio::sync::broadcast::error::RecvError;
    let mut rx = crate::netaudio::subscribe();
    loop {
        tokio::select! {
            frame = rx.recv() => match frame {
                Ok(f) => {
                    let bytes = axum::body::Bytes::copy_from_slice(&f);
                    if socket.send(Message::Binary(bytes)).await.is_err() {
                        return;
                    }
                }
                // Too far behind (slow network): skip ahead to live audio.
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return,
            },
            incoming = socket.recv() => match incoming {
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return,
                _ => {}
            },
        }
    }
}

#[derive(Deserialize)]
struct SignInBody {
    cookies: String,
}

/// YouTube Music sign-in for the browser: a cookies.txt / JSON export or a
/// raw Cookie header, from a browser signed in to music.youtube.com.
async fn web_sign_in(
    State(s): State<Srv>,
    headers: HeaderMap,
    Json(body): Json<SignInBody>,
) -> Response {
    if !authed(&s, &headers) {
        return unauthorized();
    }
    let Some(header) = crate::server_cookies::to_header(&body.cookies) else {
        return error(
            StatusCode::BAD_REQUEST,
            "No YouTube cookies found. Export them while signed in to music.youtube.com.",
        );
    };
    if !crate::auth::session_complete_from_header(&header) {
        return error(
            StatusCode::BAD_REQUEST,
            "These cookies are missing the sign-in ones (SID, __Secure-3PSID...). Export them again while signed in.",
        );
    }
    match crate::apply_session(&s.app, header).await {
        Ok(()) => {
            s.app
                .session_ready
                .store(true, std::sync::atomic::Ordering::SeqCst);
            let _ = s.host.emit("auth", serde_json::json!({ "signed_in": true }));
            StatusCode::NO_CONTENT.into_response()
        }
        Err(e) => error(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

fn valid_cover_name(name: &str) -> bool {
    name.len() == 16 && name.chars().all(|c| c.is_ascii_hexdigit())
}

async fn cover(State(s): State<Srv>, headers: HeaderMap, Path(name): Path<String>) -> Response {
    if !authed(&s, &headers) {
        return unauthorized();
    }
    if !valid_cover_name(&name) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let path = crate::offline::root_dir().join("covers").join(&name);
    match tokio::fs::read(path).await {
        Ok(bytes) => (
            [
                (header::CONTENT_TYPE, crate::offline::sniff_image(&bytes).to_string()),
                (header::CACHE_CONTROL, "max-age=86400".to_string()),
            ],
            bytes,
        )
            .into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn video(
    State(s): State<Srv>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    if !authed(&s, &headers) {
        return unauthorized();
    }
    let mut req = tauri::http::Request::builder().uri(format!("/{name}"));
    if let Some(r) = headers.get(header::RANGE) {
        req = req.header(header::RANGE, r.clone());
    }
    let Ok(req) = req.body(Vec::new()) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let resp = tokio::task::spawn_blocking(move || crate::bgvideo::serve(&req)).await;
    match resp {
        Ok(r) => {
            let (parts, body) = r.into_parts();
            Response::from_parts(parts, Body::from(body))
        }
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

async fn static_file(uri: axum::http::Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    let (file, name) = match Web::get(path) {
        Some(f) => (f, path),
        // Unknown paths are app routes: serve the app.
        None if !path.starts_with("api/") && !path.starts_with("assets/") => match Web::get("index.html") {
            Some(f) => (f, "index.html"),
            None => return missing_ui(),
        },
        None => return StatusCode::NOT_FOUND.into_response(),
    };
    let mime = file.metadata.mimetype().to_string();
    let cache = if name.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    (
        [(header::CONTENT_TYPE, mime), (header::CACHE_CONTROL, cache.to_string())],
        file.data.into_owned(),
    )
        .into_response()
}

fn missing_ui() -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        "This tarn-server was built without its web UI. Run `pnpm build:web` before building it.",
    )
        .into_response()
}

fn lan_ip() -> Option<IpAddr> {
    let s = std::net::UdpSocket::bind(("0.0.0.0", 0)).ok()?;
    s.connect(("8.8.8.8", 80)).ok()?;
    s.local_addr().ok().map(|a| a.ip())
}

/// Run tarn-server (blocks).
pub fn run() {
    let port: u16 = std::env::var("TARN_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(8484);
    let bind: IpAddr = std::env::var("TARN_BIND")
        .ok()
        .and_then(|b| b.parse().ok())
        .unwrap_or(IpAddr::from([0, 0, 0, 0]));

    // Before the player starts: its output goes to the browsers.
    crate::netaudio::enable();
    let app = match App::new() {
        Ok(a) => Arc::new(a),
        Err(e) => {
            eprintln!("tarn-server: failed to start: {e}");
            std::process::exit(1);
        }
    };
    let (password, token, generated) = credentials(app.store.data_dir());
    let bus = Bus::new();
    let host = Host::Server(bus.clone());
    let srv = Srv {
        app: AppS(app.clone()),
        host: host.clone(),
        bus,
        password: password.clone(),
        token,
        fails: Arc::new(Mutex::new((Instant::now(), 0))),
    };

    // The backend's background work runs on Tauri's runtime; the web server
    // gets a runtime of its own so a slow background job never stalls pages.
    tauri::async_runtime::spawn({
        let app = app.clone();
        async move { start_core(app, host, None) }
    });
    let web_rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("tarn-web")
        .enable_all()
        .build()
        .expect("web runtime");
    web_rt.block_on(async move {
        let router = Router::new()
            .route("/api/session", get(session))
            .route("/api/login", post(login))
            .route("/api/version", get(version))
            .route("/api/invoke/{cmd}", post(invoke))
            .route("/api/events", get(events))
            .route("/api/audio", get(audio))
            .route("/api/web_sign_in", post(web_sign_in))
            .route("/api/cover/{name}", get(cover))
            .route("/api/video/{name}", get(video))
            .fallback(static_file)
            .with_state(srv);
        let addr = SocketAddr::new(bind, port);
        let listener = match tokio::net::TcpListener::bind(addr).await {
            Ok(l) => l,
            Err(e) => {
                eprintln!("tarn-server: can't listen on {addr}: {e}");
                std::process::exit(1);
            }
        };
        let shown = if bind.is_unspecified() {
            lan_ip().unwrap_or(IpAddr::from([127, 0, 0, 1]))
        } else {
            bind
        };
        println!();
        println!("  Tarn Server {} is running", env!("CARGO_PKG_VERSION"));
        println!("  Open:      http://{shown}:{port}");
        match &password {
            Some(p) if generated => println!("  Password:  {p}   (new - change it with TARN_PASSWORD)"),
            Some(p) => println!("  Password:  {p}"),
            None => println!("  Password:  none (TARN_PASSWORD is empty)"),
        }
        println!("  Data:      {}", app.store.data_dir().display());
        println!();
        if let Err(e) = axum::serve(listener, router).await {
            eprintln!("tarn-server: {e}");
            std::process::exit(1);
        }
    });
}
