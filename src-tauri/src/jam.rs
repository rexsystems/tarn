//! Listen together ("jam"), desktop only and off by default. A minimal
//! host-as-server design for one local network:
//!
//! * The **host** runs a small HTTP endpoint and shares a join code
//!   (`<lan-ip>:<port>#<token>`). It keeps full control of playback.
//! * **Guests** poll the host once a second and follow its track, position
//!   and play/pause state (seeking when they drift more than ~1.5 s). They
//!   can add songs to the host's queue.
//!
//! The token is random per session and only kept in memory. In LAN mode only
//! private, link-local and loopback peers are accepted.
//!
//! For sessions over the internet the host can instead push its state to a
//! self-hosted relay (see `server/` in the repo). Rooms there have a 6-digit
//! code people can type by hand; the invite link is
//! `https://jam.example.com/r/<code>` and guests poll the relay, so nobody
//! needs an open port at home.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::models::Track;

const DEFAULT_PORT: u16 = 47_811;
const MAX_HEADER: usize = 8 * 1024;
const MAX_BODY: usize = 16 * 1024;
const MAX_CONNS: usize = 32;
/// Guests further off than this get seeked back in line.
const DRIFT_S: f64 = 1.5;
const POLL: Duration = Duration::from_millis(1000);
/// How long a guest waits for a song it started loading before trying again.
const LOAD_GRACE: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, Default, Serialize)]
pub struct JamInfo {
    /// "off" | "hosting" | "joined"
    pub mode: String,
    /// Join code to share while hosting (an invite link on a jam server).
    pub code: Option<String>,
    /// The 6-digit room code on a jam server, to read out or type by hand.
    pub short: Option<String>,
    /// Guests seen in the last 10 s (host).
    pub guests: usize,
    /// Host's current track title (guest).
    pub following: Option<String>,
    /// Round trip to the host in ms (guest).
    pub rtt_ms: Option<u32>,
    pub error: Option<String>,
    /// Display names of everyone in the session (guests, from the host's view;
    /// the other listeners, from a guest's view). Names only.
    pub people: Vec<String>,
    /// The host's display name (guest).
    pub host_name: Option<String>,
}

/// What the host publishes.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct JamState {
    pub track: Option<Track>,
    pub playing: bool,
    pub position: f64,
    pub loading: bool,
    /// Up to 20 songs after the current one.
    pub upcoming: Vec<Track>,
    /// Who is hosting, and who is listening (names only). Older hosts
    /// simply leave them empty.
    #[serde(default)]
    pub host_name: String,
    #[serde(default)]
    pub guests: Vec<String>,
}

enum Session {
    Host {
        code: String,
        short: Option<String>,
        stop: tokio::sync::watch::Sender<bool>,
        guests: Arc<Mutex<HashMap<IpAddr, (String, Instant)>>>,
        relay: Arc<RelayStatus>,
    },
    Guest { stop: tokio::sync::watch::Sender<bool>, status: Arc<Mutex<GuestStatus>> },
}

/// What the relay pusher reports back to the host's UI.
#[derive(Default)]
struct RelayStatus {
    guests: std::sync::atomic::AtomicUsize,
    names: Mutex<Vec<String>>,
    error: Mutex<Option<String>>,
}

#[derive(Default, Clone)]
struct GuestStatus {
    host_name: Option<String>,
    people: Vec<String>,
    following: Option<String>,
    rtt_ms: Option<u32>,
    error: Option<String>,
}

static SESSION: Mutex<Option<Session>> = Mutex::new(None);
/// Where a guest sends "add to queue" (base url, token).
/// The display name this app uses in a session.
static MY_NAME: Mutex<String> = Mutex::new(String::new());

/// Names are shown to other people: no control characters, at most 24 chars.
pub fn clean_name(raw: &str) -> String {
    raw.chars().filter(|c| !c.is_control()).collect::<String>().trim().chars().take(24).collect()
}

fn my_name() -> String {
    let n = MY_NAME.lock().clone();
    if n.is_empty() { "Guest".into() } else { n }
}

/// True while this app is following someone else's session. Guests don't skip,
/// reorder or auto-advance on their own: the host drives, they follow.
pub fn is_guest() -> bool {
    matches!(&*SESSION.lock(), Some(Session::Guest { .. }))
}

static GUEST_TARGET: Mutex<Option<Target>> = Mutex::new(None);

pub fn info() -> JamInfo {
    match &*SESSION.lock() {
        None => JamInfo { mode: "off".into(), ..Default::default() },
        Some(Session::Host { code, short, guests, relay, .. }) => {
            let mut g = guests.lock();
            g.retain(|_, (_, t)| t.elapsed() < Duration::from_secs(10));
            let mut people: Vec<String> = g.values().map(|(n, _)| n.clone()).collect();
            people.extend(relay.names.lock().iter().cloned());
            people.sort();
            let n = people.len();
            JamInfo {
                mode: "hosting".into(),
                code: Some(code.clone()),
                short: short.clone(),
                guests: n,
                people,
                error: relay.error.lock().clone(),
                ..Default::default()
            }
        }
        Some(Session::Guest { status, .. }) => {
            let s = status.lock().clone();
            JamInfo {
                mode: "joined".into(),
                following: s.following,
                rtt_ms: s.rtt_ms,
                error: s.error,
                people: s.people,
                host_name: s.host_name,
                ..Default::default()
            }
        }
    }
}

/// The shareable https link of the session being hosted on a jam server (None
/// for LAN sessions: a private address is no use to people on Discord).
pub fn public_link() -> Option<String> {
    match &*SESSION.lock() {
        Some(Session::Host { code, .. }) if code.starts_with("https://") => Some(code.clone()),
        _ => None,
    }
}

/// An invite opened from a `tarn://join` link, waiting for the UI to ask the
/// user before joining (we never join automatically).
static INVITE: Mutex<Option<String>> = Mutex::new(None);

pub fn set_invite(code: String) {
    *INVITE.lock() = Some(code);
}

pub fn take_invite() -> Option<String> {
    INVITE.lock().take()
}

/// Pull the join code out of a `tarn://join?code=<urlencoded code>` link.
pub fn code_from_deep_link(link: &str) -> Option<String> {
    let u = url::Url::parse(link).ok()?;
    if u.scheme() != "tarn" || u.host_str() != Some("join") {
        return None;
    }
    let code = u.query_pairs().find(|(k, _)| k == "code")?.1.into_owned();
    parse_code(&code).map(|_| code)
}

pub fn stop() {
    *GUEST_TARGET.lock() = None;
    match SESSION.lock().take() {
        Some(Session::Host { stop, .. }) | Some(Session::Guest { stop, .. }) => {
            let _ = stop.send(true);
        }
        None => {}
    }
}

// ------------------------------------------------------------------ host

/// Start hosting. With `server` set, rooms live on that relay (URL, optional
/// password); otherwise guests connect straight to this machine on the LAN.
pub async fn host(app: Arc<crate::App>, server: Option<(String, String)>, name: &str) -> JamInfo {
    stop();
    *MY_NAME.lock() = clean_name(name);
    if let Some((url, password)) = server.filter(|(u, _)| !u.trim().is_empty()) {
        return host_relay(app, &url, &password).await;
    }
    let listener = match TcpListener::bind(("0.0.0.0", DEFAULT_PORT)).await {
        Ok(l) => l,
        Err(_) => match TcpListener::bind(("0.0.0.0", 0)).await {
            Ok(l) => l,
            Err(e) => return err_info(format!("Couldn't open a port: {e}")),
        },
    };
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(DEFAULT_PORT);
    let Some(ip) = lan_ip() else { return err_info("No local network found".into()) };
    let token = new_token();
    let code = format!("{}#{token}", SocketAddr::new(ip, port));
    let (tx, rx) = tokio::sync::watch::channel(false);
    let guests: Arc<Mutex<HashMap<IpAddr, (String, Instant)>>> = Default::default();
    *SESSION.lock() = Some(Session::Host { code, short: None, stop: tx, guests: guests.clone(), relay: Default::default() });
    crate::diag::log(format!("jam: hosting on port {port}"));
    let srv = Arc::new(Host { app, token, guests, conns: Default::default() });
    tauri::async_runtime::spawn(serve(listener, srv, rx));
    info()
}

/// Normalise what the user typed into `https://host[:port]` (no trailing slash).
/// Plain http is only allowed for local addresses: the join token and the
/// server password must not cross the internet unencrypted.
pub fn normalize_server(input: &str) -> Result<String, String> {
    let raw = input.trim();
    let with_scheme = if raw.contains("://") { raw.to_string() } else { format!("https://{raw}") };
    let u = url::Url::parse(&with_scheme).map_err(|_| "That server address doesn't look right".to_string())?;
    let host = u.host_str().ok_or("That server address doesn't look right")?;
    let local = host == "localhost"
        || host.parse::<IpAddr>().is_ok_and(is_local_peer)
        || host.trim_matches(['[', ']']).parse::<IpAddr>().is_ok_and(is_local_peer);
    match u.scheme() {
        "https" => {}
        "http" if local => {}
        "http" => return Err("Use https:// for a server outside your network".into()),
        _ => return Err("That server address doesn't look right".into()),
    }
    let mut base = format!("{}://{}", u.scheme(), host);
    if let Some(p) = u.port() {
        base.push_str(&format!(":{p}"));
    }
    Ok(base)
}

#[derive(Deserialize)]
struct Created {
    room: String,
    host_key: String,
    /// Older servers: rooms also need this join token.
    #[serde(default)]
    token: String,
}

#[derive(Deserialize, Default)]
struct PushReply {
    #[serde(default)]
    guests: usize,
    #[serde(default)]
    names: Vec<String>,
    #[serde(default)]
    adds: Vec<Track>,
}

async fn host_relay(app: Arc<crate::App>, server: &str, password: &str) -> JamInfo {
    let base = match normalize_server(server) {
        Ok(b) => b,
        Err(e) => return err_info(e),
    };
    let http = reqwest::Client::new();
    let mut req = http.post(format!("{base}/v1/rooms")).timeout(Duration::from_secs(8));
    if !password.is_empty() {
        req = req.bearer_auth(password);
    }
    let created: Created = match req.send().await {
        Ok(r) if r.status() == reqwest::StatusCode::UNAUTHORIZED => return err_info("Wrong server password".into()),
        Ok(r) if r.status().is_success() => match crate::netstats::json(r).await {
            Ok(c) => c,
            Err(_) => return err_info("That doesn't look like a Tarn jam server".into()),
        },
        Ok(r) => return err_info(format!("The server answered {}", r.status())),
        Err(_) => return err_info("Can't reach the server".into()),
    };
    let short = is_short_code(&created.room).then(|| created.room.clone());
    // New servers join by code alone; older ones still want the token.
    let code = if short.is_some() || created.token.is_empty() {
        format!("{base}/r/{}", created.room)
    } else {
        format!("{base}/r/{}#{}", created.room, created.token)
    };
    let (tx, rx) = tokio::sync::watch::channel(false);
    let relay: Arc<RelayStatus> = Default::default();
    *SESSION.lock() = Some(Session::Host { code, short, stop: tx, guests: Default::default(), relay: relay.clone() });
    crate::diag::log("jam: hosting on a relay");
    tauri::async_runtime::spawn(push_loop(app, http, base, created, relay, rx));
    info()
}

async fn push_loop(
    app: Arc<crate::App>,
    http: reqwest::Client,
    base: String,
    room: Created,
    status: Arc<RelayStatus>,
    mut stop: tokio::sync::watch::Receiver<bool>,
) {
    let url = format!("{base}/v1/rooms/{}", room.room);
    loop {
        tokio::select! {
            _ = stop.changed() => break,
            _ = tokio::time::sleep(POLL) => {}
        }
        let state = host_state(&app);
        let res = http
            .put(format!("{url}/state"))
            .header("X-Tarn-Host", &room.host_key)
            .timeout(Duration::from_secs(4))
            .json(&state)
            .send()
            .await;
        match res {
            Ok(r) if r.status().is_success() => {
                crate::netstats::sent_json(&state);
                let reply: PushReply = crate::netstats::json(r).await.unwrap_or_default();
                status.guests.store(reply.guests, std::sync::atomic::Ordering::Relaxed);
                *status.names.lock() = reply.names;
                *status.error.lock() = None;
                let adds: Vec<Track> = reply.adds.into_iter().filter(sharable).collect();
                if !adds.is_empty() {
                    crate::diag::log(format!("jam: {} song(s) added by guests", adds.len()));
                    app.player.append(adds);
                }
            }
            Ok(r) if r.status() == reqwest::StatusCode::NOT_FOUND => {
                // The server takes the room back on the next push when it can;
                // this only sticks if someone else got the code meanwhile.
                *status.error.lock() = Some("The server dropped this room, stop and host again".into());
            }
            Ok(r) => *status.error.lock() = Some(format!("The server answered {}", r.status())),
            Err(_) => *status.error.lock() = Some("Can't reach the server".into()),
        }
    }
    let _ = http
        .delete(&url)
        .header("X-Tarn-Host", &room.host_key)
        .timeout(Duration::from_secs(3))
        .send()
        .await;
    crate::diag::log("jam: relay host stopped");
}

fn err_info(e: String) -> JamInfo {
    JamInfo { mode: "off".into(), error: Some(e), ..Default::default() }
}

struct Host {
    app: Arc<crate::App>,
    token: String,
    guests: Arc<Mutex<HashMap<IpAddr, (String, Instant)>>>,
    conns: std::sync::atomic::AtomicUsize,
}

/// Songs guests can play too: the host's local files stay on this computer,
/// and Spotify songs need the host's Spotify account.
fn sharable(t: &Track) -> bool {
    !t.id.is_empty() && !crate::local_files::is_local(&t.id) && !crate::spotify::is_spotify(&t.id)
}

fn host_state(app: &crate::App) -> JamState {
    let s = app.player.snapshot();
    let (queue, index) = app.player.queue_and_index();
    let upcoming = queue.iter().skip(index + 1).filter(|t| sharable(t)).take(20).cloned().collect();
    let track = s.track.filter(sharable);
    JamState {
        playing: s.playing && track.is_some(),
        track,
        position: s.position,
        loading: s.loading,
        upcoming,
        host_name: my_name(),
        guests: Vec::new(),
    }
}

async fn serve(listener: TcpListener, srv: Arc<Host>, mut stop: tokio::sync::watch::Receiver<bool>) {
    use std::sync::atomic::Ordering;
    loop {
        tokio::select! {
            _ = stop.changed() => break,
            acc = listener.accept() => {
                let Ok((sock, peer)) = acc else { continue };
                if !is_local_peer(peer.ip()) || srv.conns.load(Ordering::Relaxed) >= MAX_CONNS {
                    continue;
                }
                let srv = srv.clone();
                srv.conns.fetch_add(1, Ordering::Relaxed);
                tauri::async_runtime::spawn(async move {
                    let _ = tokio::time::timeout(Duration::from_secs(10), handle_conn(&srv, sock, peer.ip())).await;
                    srv.conns.fetch_sub(1, Ordering::Relaxed);
                });
            }
        }
    }
    crate::diag::log("jam: host stopped");
}

async fn handle_conn(srv: &Host, mut sock: TcpStream, peer: IpAddr) {
    let Some(req) = read_request(&mut sock).await else { return };
    if !req.token.as_deref().is_some_and(|t| token_ok(t, &srv.token)) {
        respond(&mut sock, "401 Unauthorized", b"bad token").await;
        return;
    }
    let name = {
        let n = clean_name(&req.name.clone().unwrap_or_default());
        if n.is_empty() { "Guest".to_string() } else { n }
    };
    let mut state_guests = Vec::new();
    {
        let mut g = srv.guests.lock();
        g.insert(peer, (name, Instant::now()));
        g.retain(|_, (_, t)| t.elapsed() < Duration::from_secs(10));
        state_guests.extend(g.values().map(|(n, _)| n.clone()));
        state_guests.sort();
    }
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/jam/state") => {
            let mut st = host_state(&srv.app);
            st.guests = state_guests;
            let b = serde_json::to_vec(&st).unwrap_or_default();
            crate::netstats::sent(b.len());
            respond(&mut sock, "200 OK", &b).await;
        }
        ("POST", "/jam/add") => match serde_json::from_slice::<Track>(&req.body) {
            Ok(t) if sharable(&t) => {
                crate::diag::log(format!("jam: guest added {}", t.id));
                srv.app.player.append(vec![t]);
                respond(&mut sock, "204 No Content", b"").await;
            }
            _ => respond(&mut sock, "400 Bad Request", b"bad track").await,
        },
        _ => respond(&mut sock, "404 Not Found", b"not found").await,
    }
}

// ----------------------------------------------------------------- guest

/// Where a guest talks to: the host directly (LAN) or a relay room.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub base: String,
    pub state_path: String,
    pub add_path: String,
    pub token: String,
    /// Random id (so two guests on one network count separately) and name.
    pub guest_id: String,
    pub name: String,
}

fn good_token(t: &str) -> bool {
    t.len() >= 16 && t.chars().all(|c| c.is_ascii_hexdigit())
}

/// A jam server room code: 6 digits.
pub fn is_short_code(c: &str) -> bool {
    c.len() == 6 && c.bytes().all(|b| b.is_ascii_digit())
}

/// Parse "192.168.1.5:47811#token" (LAN, also accepts a leading http://) or
/// "https://server/r/<room>[#token]" (relay; older servers need the token).
pub fn parse_code(code: &str) -> Option<Target> {
    let c = code.trim();
    if let Some(rest) = c.strip_prefix("https://").or_else(|| c.strip_prefix("http://")) {
        if let Some((hostpart, tail)) = rest.split_once("/r/") {
            let (room, token) = tail.split_once('#').unwrap_or((tail, ""));
            let room = room.trim_end_matches('/');
            let token = token.trim();
            if room.is_empty() || !room.chars().all(|c| c.is_ascii_alphanumeric()) {
                return None;
            }
            // Without a token, only a code-joined room (6 digits) makes sense.
            if !(good_token(token) || (token.is_empty() && is_short_code(room))) {
                return None;
            }
            let scheme = if c.starts_with("https://") { "https" } else { "http" };
            let base = normalize_server(&format!("{scheme}://{hostpart}")).ok()?;
            return Some(Target {
                base,
                state_path: format!("/v1/rooms/{room}/state"),
                add_path: format!("/v1/rooms/{room}/add"),
                token: token.to_string(),
                guest_id: String::new(),
                name: String::new(),
            });
        }
    }
    let c = c.trim_start_matches("http://").trim_start_matches("tarn-jam://");
    let (addr, token) = c.split_once('#')?;
    let addr: SocketAddr = addr.trim_end_matches('/').parse().ok()?;
    let token = token.trim();
    if !good_token(token) || !is_local_peer(addr.ip()) {
        return None;
    }
    Some(Target {
        base: format!("http://{addr}"),
        state_path: "/jam/state".into(),
        add_path: "/jam/add".into(),
        token: token.to_string(),
        guest_id: String::new(),
        name: String::new(),
    })
}

pub fn join(app: Arc<crate::App>, code: &str, name: &str) -> JamInfo {
    stop();
    let Some(mut target) = parse_code(code) else {
        return err_info("That join code doesn't look right".into());
    };
    *MY_NAME.lock() = clean_name(name);
    target.name = my_name();
    target.guest_id = new_token()[..16].to_string();
    let (tx, rx) = tokio::sync::watch::channel(false);
    let status: Arc<Mutex<GuestStatus>> = Default::default();
    *SESSION.lock() = Some(Session::Guest { stop: tx, status: status.clone() });
    *GUEST_TARGET.lock() = Some(target.clone());
    crate::diag::log("jam: joined a session");
    tauri::async_runtime::spawn(follow(app, target, status, rx));
    info()
}

pub async fn add_to_host(track: Track) -> Result<(), String> {
    if !sharable(&track) {
        return Err(crate::local_files::YT_ONLY.into());
    }
    let Some(t) = GUEST_TARGET.lock().clone() else {
        return Err("Not in a listen-together session".into());
    };
    let r = with_token(reqwest::Client::new().post(format!("{}{}", t.base, t.add_path)), &t.token)
        .header("X-Tarn-Name", encode_name(&t.name))
        .timeout(Duration::from_secs(4))
        .json(&track)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    crate::netstats::sent_json(&track);
    if r.status().is_success() { Ok(()) } else { Err(format!("Host answered {}", r.status())) }
}

/// What a guest should do to match the host. Pure, for tests.
#[derive(Debug, PartialEq)]
pub enum SyncAction {
    None,
    Pause,
    Resume,
    Seek(f64),
    /// Load the host's track at this position (paused if the host is).
    Load { start: f64, paused: bool },
}

pub fn plan(host: &JamState, host_pos: f64, mine: &crate::models::PlayerState) -> SyncAction {
    let Some(ht) = host.track.as_ref() else {
        return if mine.playing { SyncAction::Pause } else { SyncAction::None };
    };
    if mine.track.as_ref().map(|t| t.id.as_str()) != Some(ht.id.as_str()) {
        return SyncAction::Load { start: host_pos.max(0.0), paused: !host.playing };
    }
    if mine.loading || host.loading {
        return SyncAction::None;
    }
    if host.playing != mine.playing {
        return if host.playing { SyncAction::Resume } else { SyncAction::Pause };
    }
    if (mine.position - host_pos).abs() > DRIFT_S {
        return SyncAction::Seek(host_pos.max(0.0));
    }
    SyncAction::None
}

async fn follow(
    app: Arc<crate::App>,
    target: Target,
    status: Arc<Mutex<GuestStatus>>,
    mut stop: tokio::sync::watch::Receiver<bool>,
) {
    let http = reqwest::Client::new();
    let mut last_upcoming: Vec<String> = Vec::new();
    // The host's song we last started loading. While a crossfade runs the
    // player still shows the old song, so without this every poll restarted
    // the new one and the guest never got onto it.
    let mut loading: Option<(String, Instant)> = None;
    loop {
        tokio::select! {
            _ = stop.changed() => break,
            _ = tokio::time::sleep(POLL) => {}
        }
        let t0 = Instant::now();
        let res = with_token(http.get(format!("{}{}", target.base, target.state_path)), &target.token)
            .header("X-Tarn-Name", encode_name(&target.name))
            .header("X-Tarn-Guest", &target.guest_id)
            .timeout(Duration::from_secs(3))
            .send()
            .await;
        let host: JamState = match res {
            Ok(r)
                if r.status() == reqwest::StatusCode::UNAUTHORIZED || r.status() == reqwest::StatusCode::NOT_FOUND =>
            {
                status.lock().error = Some("The host ended the session".into());
                continue;
            }
            Ok(r) if r.status() == reqwest::StatusCode::TOO_MANY_REQUESTS => {
                status.lock().error = Some("The server is busy, retrying".into());
                continue;
            }
            Ok(r) => match crate::netstats::json::<JamState>(r).await {
                Ok(mut s) => {
                    // Ids of somebody else's files mean nothing here.
                    s.track = s.track.filter(sharable);
                    s.upcoming.retain(sharable);
                    s
                }
                Err(e) => {
                    status.lock().error = Some(format!("Bad answer from host: {e}"));
                    continue;
                }
            },
            Err(_) => {
                status.lock().error = Some("Can't reach the host".into());
                continue;
            }
        };
        let rtt = t0.elapsed();
        {
            let mut s = status.lock();
            s.error = None;
            s.rtt_ms = Some(rtt.as_millis().min(u32::MAX as u128) as u32);
            s.following = host.track.as_ref().map(|t| t.title.clone());
            s.host_name = Some(host.host_name.clone()).filter(|n| !n.is_empty());
            s.people = host.guests.clone();
        }
        // The host's position was read about half a round trip ago.
        let host_pos = host.position + if host.playing { rtt.as_secs_f64() / 2.0 } else { 0.0 };
        let mine = app.player.snapshot();
        let host_id = host.track.as_ref().map(|t| t.id.clone());
        if mine.track.as_ref().map(|t| &t.id) == host_id.as_ref() {
            loading = None;
        }
        let mut action = plan(&host, host_pos, &mine);
        if matches!(action, SyncAction::Load { .. })
            && loading.as_ref().is_some_and(|(id, at)| Some(id) == host_id.as_ref() && at.elapsed() < LOAD_GRACE)
        {
            action = SyncAction::None;
        }
        let upcoming: Vec<String> = host.upcoming.iter().map(|t| t.id.clone()).collect();
        match action {
            SyncAction::None => {}
            SyncAction::Pause => app.player.pause(),
            SyncAction::Resume => app.player.resume(),
            SyncAction::Seek(p) => app.player.seek(p),
            SyncAction::Load { start, paused } => {
                let Some(t) = host.track.clone() else { continue };
                let mut queue = vec![t.clone()];
                queue.extend(host.upcoming.iter().cloned());
                last_upcoming = upcoming.clone();
                loading = Some((t.id.clone(), Instant::now()));
                if let Err(e) = crate::start_playback_at(&app, t, queue, 0, start, paused, true, false).await {
                    loading = None;
                    status.lock().error = Some(format!("Couldn't play the host's song: {e}"));
                }
                continue;
            }
        }
        // Keep the guest's "up next" in step with the host.
        if upcoming != last_upcoming {
            last_upcoming = upcoming;
            app.player.clear_upcoming();
            app.player.append(host.upcoming);
        }
    }
    crate::diag::log("jam: left the session");
}

// ---------------------------------------------------------------- shared

/// Code-joined relay rooms have no token; LAN hosts and older servers do.
fn with_token(req: reqwest::RequestBuilder, token: &str) -> reqwest::RequestBuilder {
    if token.is_empty() { req } else { req.header("X-Tarn-Token", token) }
}

/// Names travel percent-encoded in a header so any character survives.
fn encode_name(n: &str) -> String {
    url::form_urlencoded::byte_serialize(n.as_bytes()).collect()
}

fn decode_name(v: &str) -> String {
    url::form_urlencoded::parse(format!("n={v}").as_bytes()).next().map(|(_, v)| v.into_owned()).unwrap_or_default()
}

fn new_token() -> String {
    let mut b = [0u8; 24];
    rand::rngs::OsRng.fill_bytes(&mut b);
    hex::encode(b)
}

fn lan_ip() -> Option<IpAddr> {
    let s = std::net::UdpSocket::bind(("0.0.0.0", 0)).ok()?;
    s.connect(("192.0.2.1", 9)).ok()?; // TEST-NET-1: nothing is sent
    let ip = s.local_addr().ok()?.ip();
    (!ip.is_unspecified() && !ip.is_loopback()).then_some(ip)
}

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

fn token_ok(given: &str, want: &str) -> bool {
    let (a, b) = (given.as_bytes(), want.as_bytes());
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

struct Request {
    method: String,
    path: String,
    token: Option<String>,
    name: Option<String>,
    body: Vec<u8>,
}

async fn read_request(sock: &mut TcpStream) -> Option<Request> {
    let mut buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 2048];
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
    let path = first.next()?.split('?').next()?.to_string();
    let (mut len, mut token, mut name) = (0usize, None, None);
    for l in lines {
        let Some((k, v)) = l.split_once(':') else { continue };
        match k.trim().to_ascii_lowercase().as_str() {
            "content-length" => len = v.trim().parse().ok()?,
            "x-tarn-token" => token = Some(v.trim().to_string()),
            "x-tarn-name" => name = Some(decode_name(v.trim())),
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
    Some(Request { method, path, token, name, body })
}

async fn respond(sock: &mut TcpStream, status: &str, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = sock.write_all(head.as_bytes()).await;
    let _ = sock.write_all(body).await;
    let _ = sock.flush().await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::PlayerState;

    fn track(id: &str) -> Track {
        Track { id: id.into(), title: id.into(), ..Default::default() }
    }

    #[test]
    fn local_files_are_not_shared() {
        assert!(sharable(&track("dQw4w9WgXcQ")));
        assert!(!sharable(&track("local:0123")) && !sharable(&track("")));
    }

    fn host(id: Option<&str>, playing: bool, pos: f64) -> JamState {
        JamState { track: id.map(track), playing, position: pos, loading: false, upcoming: vec![], host_name: String::new(), guests: vec![] }
    }

    fn me(id: Option<&str>, playing: bool, pos: f64) -> PlayerState {
        PlayerState { track: id.map(track), playing, position: pos, ..Default::default() }
    }

    #[test]
    fn plans_sync() {
        assert_eq!(plan(&host(Some("a"), true, 10.0), 10.0, &me(None, false, 0.0)), SyncAction::Load { start: 10.0, paused: false });
        assert_eq!(plan(&host(Some("a"), false, 5.0), 5.0, &me(Some("b"), true, 1.0)), SyncAction::Load { start: 5.0, paused: true });
        assert_eq!(plan(&host(Some("a"), true, 10.0), 10.0, &me(Some("a"), false, 10.0)), SyncAction::Resume);
        assert_eq!(plan(&host(Some("a"), false, 10.0), 10.0, &me(Some("a"), true, 10.0)), SyncAction::Pause);
        assert_eq!(plan(&host(Some("a"), true, 10.0), 10.0, &me(Some("a"), true, 10.8)), SyncAction::None);
        assert_eq!(plan(&host(Some("a"), true, 10.0), 10.0, &me(Some("a"), true, 14.0)), SyncAction::Seek(10.0));
        assert_eq!(plan(&host(None, false, 0.0), 0.0, &me(Some("a"), true, 3.0)), SyncAction::Pause);
    }

    #[test]
    fn join_codes() {
        let tok = "0123456789abcdef0123456789abcdef";
        let t = parse_code(&format!(" 192.168.1.5:47811#{tok} ")).unwrap();
        assert_eq!((t.base.as_str(), t.token.as_str()), ("http://192.168.1.5:47811", tok));
        let r = parse_code(&format!("https://jam.example.com/r/abc123#{tok}")).unwrap();
        assert_eq!((r.base.as_str(), r.state_path.as_str()), ("https://jam.example.com", "/v1/rooms/abc123/state"));
        assert!(parse_code(&format!("http://jam.example.com/r/abc123#{tok}")).is_none(), "plain http to the internet is refused");
        assert!(parse_code(&format!("https://jam.example.com/r/ab/../c#{tok}")).is_none());
        let s = parse_code("https://jam.example.com/r/482913").unwrap();
        assert_eq!((s.state_path.as_str(), s.token.as_str()), ("/v1/rooms/482913/state", ""));
        assert!(parse_code("https://jam.example.com/r/482913/").is_some());
        assert!(parse_code("https://jam.example.com/r/abc123").is_none(), "old-style rooms still need a token");
        assert!(parse_code("https://jam.example.com/r/48291").is_none());
        assert!(parse_code(&format!("http://127.0.0.1:8080/r/abc123#{tok}")).is_some());
        assert!(parse_code(&format!("http://10.0.0.2:5000/#{tok}")).is_some());
        assert!(parse_code(&format!("8.8.8.8:47811#{tok}")).is_none(), "public hosts are refused");
        assert!(parse_code("192.168.1.5:47811#short").is_none());
        assert!(parse_code("192.168.1.5:47811").is_none());
    }

    #[test]
    fn deep_links() {
        let tok = "0123456789abcdef0123456789abcdef";
        let code = format!("https://jam.example.com/r/abc123#{tok}");
        let enc: String = url::form_urlencoded::byte_serialize(code.as_bytes()).collect();
        assert_eq!(code_from_deep_link(&format!("tarn://join?code={enc}")), Some(code));
        assert!(code_from_deep_link("tarn://join?code=nope").is_none());
        assert!(code_from_deep_link(&format!("https://x/?code={enc}")).is_none());
        assert!(code_from_deep_link("tarn://other?code=1").is_none());
    }

    #[test]
    fn names() {
        assert_eq!(decode_name(&encode_name("Ștefan & co")), "Ștefan & co");
        assert_eq!(clean_name("  a\u{0}b\n  "), "ab");
        assert_eq!(clean_name(&"x".repeat(100)).chars().count(), 24);
    }

    #[test]
    fn tokens() {
        let t = new_token();
        assert!(token_ok(&t, &t) && !token_ok(&t[1..], &t) && t.len() == 48);
    }
}
