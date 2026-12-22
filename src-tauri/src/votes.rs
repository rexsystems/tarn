//! Party: friends on the same Wi-Fi scan a QR code, ask for songs and vote.
//! The song with the most votes plays next.
//!
//! This is its own small server with its own token, not the phone remote:
//! guests can search, ask and vote, and nothing else. They can't skip, seek,
//! change the volume or see the rest of the queue, and the link dies with the
//! party. Requests sit right after the playing song, ahead of the host's own
//! queue, which carries on when they run out.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::net::{TcpListener, TcpStream};

use crate::models::Track;
use crate::remote::{is_local_peer, json, lan_ip, new_token, qr, query_param, read_request, respond, token_ok, url_decode};

const PAGE: &str = include_str!("party/index.html");
const DEFAULT_PORT: u16 = 47_802;
const MAX_CONNS: usize = 64;
/// Songs one guest can have waiting at a time.
const PER_GUEST: usize = 5;
const MAX_WAITING: usize = 100;
const MAX_GUESTS: usize = 200;
/// A phone polls every couple of seconds; quiet for this long = gone.
const GONE: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, Default, Serialize)]
pub struct PartyInfo {
    pub running: bool,
    pub url: Option<String>,
    pub qr_svg: Option<String>,
    pub guests: usize,
    pub requests: Vec<Request>,
    /// Who asked for the song that is playing.
    pub now_by: Option<String>,
    /// Requests played so far.
    pub played: usize,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Request {
    pub key: u64,
    pub track: Track,
    /// Name of the guest who asked for it.
    pub by: String,
    pub votes: usize,
    #[serde(skip)]
    by_id: String,
    #[serde(skip)]
    voters: Vec<String>,
    /// It has been put in the player's queue.
    #[serde(skip)]
    placed: bool,
}

struct Guest {
    name: String,
    seen: Instant,
}

#[derive(Default)]
struct Party {
    requests: Vec<Request>,
    guests: HashMap<String, Guest>,
    /// Songs the search returned. Guests ask by id, so nothing they send ends
    /// up in the player as is.
    found: HashMap<String, Track>,
    next_key: u64,
    /// Song that is playing because somebody asked for it, and who.
    now: Option<(String, String)>,
    played: usize,
}

/// What to change in the player's queue.
#[derive(Debug, PartialEq)]
struct Move {
    /// Positions to take out, last first.
    remove: Vec<usize>,
    next: Vec<String>,
}

impl Party {
    fn sort(&mut self) {
        // Same votes: whoever asked first.
        self.requests.sort_by(|a, b| b.votes.cmp(&a.votes).then(a.key.cmp(&b.key)));
    }

    fn vote(&mut self, key: u64, guest: &str) -> bool {
        let Some(r) = self.requests.iter_mut().find(|r| r.key == key) else { return false };
        match r.voters.iter().position(|v| v == guest) {
            Some(i) => {
                r.voters.remove(i);
            }
            None => r.voters.push(guest.to_string()),
        }
        r.votes = r.voters.len();
        self.sort();
        true
    }

    fn ask(&mut self, id: &str, guest: &str, playing: Option<&str>) -> Result<(), &'static str> {
        if playing == Some(id) {
            return Err("playing");
        }
        // Asking for a song that is already waiting is a vote for it.
        if let Some(r) = self.requests.iter().find(|r| r.track.id == id) {
            if !r.voters.iter().any(|v| v == guest) {
                let key = r.key;
                self.vote(key, guest);
            }
            return Ok(());
        }
        let track = self.found.get(id).cloned().ok_or("unknown")?;
        if self.requests.len() >= MAX_WAITING || self.requests.iter().filter(|r| r.by_id == guest).count() >= PER_GUEST {
            return Err("limit");
        }
        self.next_key += 1;
        self.requests.push(Request {
            key: self.next_key,
            track,
            by: self.guests.get(guest).map(|g| g.name.clone()).unwrap_or_default(),
            votes: 1,
            by_id: guest.to_string(),
            voters: vec![guest.to_string()],
            placed: false,
        });
        self.sort();
        Ok(())
    }

    /// What is playing is no longer waiting.
    fn started(&mut self, playing: Option<&str>) {
        if let Some(id) = playing {
            if let Some(i) = self.requests.iter().position(|r| r.track.id == id) {
                let r = self.requests.remove(i);
                self.now = Some((r.track.id, r.by));
                self.played += 1;
            }
            if self.now.as_ref().is_some_and(|n| n.0 != id) {
                self.now = None;
            }
        }
    }

    /// Follows the player: drops what has started (or was taken out of the
    /// queue by the host), and says what to move so requests come next, most
    /// voted first.
    fn follow(&mut self, queue: &[String], index: usize, playing: Option<&str>) -> Option<Move> {
        self.started(playing);
        let start = (index + 1).min(queue.len());
        let upcoming = &queue[start..];
        self.requests.retain(|r| !r.placed || upcoming.contains(&r.track.id));
        let next: Vec<String> = self.requests.iter().map(|r| r.track.id.clone()).collect();
        if upcoming.starts_with(&next) {
            self.requests.iter_mut().for_each(|r| r.placed = true);
            return None;
        }
        // Take our own copies back out; songs the host queued stay put.
        let mut remove: Vec<usize> =
            self.requests.iter().filter(|r| r.placed).filter_map(|r| upcoming.iter().position(|id| *id == r.track.id)).map(|i| start + i).collect();
        remove.sort_unstable_by(|a, b| b.cmp(a));
        self.requests.iter_mut().for_each(|r| r.placed = true);
        Some(Move { remove, next })
    }
}

struct Running {
    url: String,
    qr_svg: String,
    token: String,
    party: Party,
    stop: tokio::sync::watch::Sender<bool>,
}

static STATE: Mutex<Option<Running>> = Mutex::new(None);

pub fn info() -> PartyInfo {
    let g = STATE.lock();
    let Some(r) = &*g else { return PartyInfo::default() };
    PartyInfo {
        running: true,
        url: Some(r.url.clone()),
        qr_svg: Some(r.qr_svg.clone()),
        guests: r.party.guests.values().filter(|g| g.seen.elapsed() < GONE).count(),
        requests: r.party.requests.clone(),
        now_by: r.party.now.as_ref().map(|n| n.1.clone()),
        played: r.party.played,
        error: None,
    }
}

pub fn stop() {
    if let Some(r) = STATE.lock().take() {
        let _ = r.stop.send(true);
    }
}

/// The host takes a request off the list (and out of the queue).
pub fn remove(app: &crate::App, key: u64) {
    let id = {
        let mut g = STATE.lock();
        let Some(r) = g.as_mut() else { return };
        let Some(i) = r.party.requests.iter().position(|q| q.key == key) else { return };
        let q = r.party.requests.remove(i);
        q.placed.then_some(q.track.id)
    };
    if let Some(id) = id {
        let (queue, index) = app.player.queue_and_index();
        if let Some(i) = queue.iter().skip(index + 1).position(|t| t.id == id) {
            app.player.remove_at(index + 1 + i);
        }
    }
}

pub async fn start(app: Arc<crate::App>) -> PartyInfo {
    if STATE.lock().is_some() {
        return info();
    }
    let fail = |e: String| PartyInfo { error: Some(e), ..Default::default() };
    let listener = match TcpListener::bind(("0.0.0.0", DEFAULT_PORT)).await {
        Ok(l) => l,
        Err(_) => match TcpListener::bind(("0.0.0.0", 0)).await {
            Ok(l) => l,
            Err(e) => return fail(format!("Couldn't open a port: {e}")),
        },
    };
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(DEFAULT_PORT);
    let Some(ip) = lan_ip() else { return fail("No local network found".into()) };
    // Shorter than the remote's token: it opens nothing but this page.
    let token = new_token()[..16].to_string();
    let url = format!("http://{}/#{token}", SocketAddr::new(ip, port));
    let Some(qr_svg) = qr(&url) else { return fail("Couldn't make the QR code".into()) };
    let (tx, rx) = tokio::sync::watch::channel(false);
    *STATE.lock() = Some(Running { url, qr_svg, token, party: Party::default(), stop: tx });
    // Repeating one song would keep every request waiting.
    if app.player.snapshot().repeat == "one" {
        app.player.set_repeat("off");
    }
    crate::diag::log(format!("party: listening on port {port}"));
    tauri::async_runtime::spawn(serve(listener, app, rx));
    info()
}

async fn serve(listener: TcpListener, app: Arc<crate::App>, mut stop: tokio::sync::watch::Receiver<bool>) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let conns = Arc::new(AtomicUsize::new(0));
    let mut every = tokio::time::interval(Duration::from_secs(1));
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = stop.changed() => break,
            _ = every.tick() => sync(&app),
            acc = listener.accept() => {
                let Ok((sock, peer)) = acc else { continue };
                if !is_local_peer(peer.ip()) || conns.load(Ordering::Relaxed) >= MAX_CONNS {
                    continue;
                }
                let (app, conns) = (app.clone(), conns.clone());
                conns.fetch_add(1, Ordering::Relaxed);
                tauri::async_runtime::spawn(async move {
                    let _ = tokio::time::timeout(Duration::from_secs(15), handle(&app, sock)).await;
                    conns.fetch_sub(1, Ordering::Relaxed);
                });
            }
        }
    }
    crate::diag::log("party: ended");
}

/// Brings the player's queue in line with the votes.
fn sync(app: &Arc<crate::App>) {
    let s = app.player.snapshot();
    // Mid-blend the next song is already decided; wait for it to take over.
    if app.player.xfade_active() {
        if let Some(r) = STATE.lock().as_mut() {
            r.party.started(s.track.as_ref().map(|t| t.id.as_str()));
        }
        return;
    }
    let (queue, index) = app.player.queue_and_index();
    let ids: Vec<String> = queue.iter().map(|t| t.id.clone()).collect();
    let mut g = STATE.lock();
    let Some(r) = g.as_mut() else { return };
    let playing = s.track.as_ref().map(|t| t.id.as_str());
    let was = index + 1 >= queue.len();
    if let Some(m) = r.party.follow(&ids, index, playing) {
        for i in m.remove {
            app.player.remove_at(i);
        }
        let next: Vec<Track> = r.party.requests.iter().map(|q| q.track.clone()).collect();
        if playing.is_none() && queue.is_empty() {
            // Nothing on yet: the first request starts the music.
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let Some(t) = next.first().cloned() else { return };
                if let Err(e) = crate::start_playback(&app, t, next, 0).await {
                    crate::diag::log(format!("party: couldn't start: {e}"));
                }
            });
            return;
        }
        app.player.insert_next(next);
        // The queue had run out and the music stopped: pick it up again.
        if was && app.player.ran_out() {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let _ = crate::advance(&app, true).await;
            });
        }
    }
}

#[derive(Serialize)]
struct Shown<'a> {
    key: u64,
    id: &'a str,
    title: &'a str,
    artists: &'a [String],
    cover: Option<&'a str>,
    by: &'a str,
    votes: usize,
    /// This guest voted for it / asked for it.
    voted: bool,
    own: bool,
}

#[derive(Serialize)]
struct Page<'a> {
    now: Option<Shown<'a>>,
    playing: bool,
    requests: Vec<Shown<'a>>,
    left: usize,
    guests: usize,
}

#[derive(Deserialize)]
struct Ask {
    #[serde(default)]
    name: String,
    #[serde(default)]
    id: String,
    #[serde(default)]
    key: u64,
}

fn clean_name(s: &str) -> String {
    let s: String = s.chars().filter(|c| !c.is_control()).collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(24).collect()
}

/// Covers go to phones only as web addresses.
fn web_cover(t: &Track) -> Option<&str> {
    t.cover.as_deref().filter(|c| c.starts_with("https://"))
}

async fn handle(app: &Arc<crate::App>, mut sock: TcpStream) {
    let Some(req) = read_request(&mut sock).await else { return };
    let path = req.path.split('?').next().unwrap_or("/").to_string();
    if req.method == "GET" && (path == "/" || path == "/index.html") {
        respond(&mut sock, "200 OK", "text/html; charset=utf-8", PAGE.as_bytes()).await;
        return;
    }
    let ok = {
        let g = STATE.lock();
        g.as_ref().is_some_and(|r| req.token.as_deref().is_some_and(|t| token_ok(t, &r.token)))
    };
    if !ok {
        respond(&mut sock, "401 Unauthorized", "text/plain", b"party over").await;
        return;
    }
    let guest = req.guest.clone().unwrap_or_default();
    if !(8..=40).contains(&guest.len()) || !guest.bytes().all(|b| b.is_ascii_alphanumeric()) {
        respond(&mut sock, "400 Bad Request", "text/plain", b"no guest").await;
        return;
    }
    let full = {
        let mut g = STATE.lock();
        let Some(r) = g.as_mut() else { return };
        let known = r.party.guests.contains_key(&guest);
        if known || r.party.guests.len() < MAX_GUESTS {
            r.party.guests.entry(guest.clone()).or_insert(Guest { name: String::new(), seen: Instant::now() }).seen = Instant::now();
        }
        !known && r.party.guests.len() >= MAX_GUESTS
    };
    if full {
        respond(&mut sock, "503 Service Unavailable", "text/plain", b"full").await;
        return;
    }
    match (req.method.as_str(), path.as_str()) {
        ("GET", "/api/party") => {
            let body = page(app, &guest);
            respond(&mut sock, "200 OK", "application/json", &body).await;
        }
        ("GET", "/api/search") => {
            let q = query_param(&req.path, "q").map(url_decode).unwrap_or_default();
            let q: String = q.trim().chars().take(100).collect();
            if q.is_empty() || app.is_offline() {
                json(&mut sock, &Vec::<Track>::new()).await;
                return;
            }
            match app.ytm.search_tracks(&q).await {
                Ok(mut tracks) => {
                    tracks.retain(|t| !t.id.is_empty() && !t.is_episode);
                    tracks.truncate(20);
                    tracks.iter_mut().for_each(|t| t.ensure_cover());
                    if let Some(r) = STATE.lock().as_mut() {
                        if r.party.found.len() > 5000 {
                            r.party.found.clear();
                        }
                        r.party.found.extend(tracks.iter().map(|t| (t.id.clone(), t.clone())));
                    }
                    json(&mut sock, &tracks).await;
                }
                Err(e) => {
                    crate::diag::log(format!("party: search failed: {e}"));
                    respond(&mut sock, "502 Bad Gateway", "text/plain", b"search failed").await;
                }
            }
        }
        ("POST", "/api/hello" | "/api/ask" | "/api/vote" | "/api/undo") => {
            let Ok(a) = serde_json::from_slice::<Ask>(&req.body) else {
                respond(&mut sock, "400 Bad Request", "text/plain", b"bad request").await;
                return;
            };
            let playing = app.player.snapshot().track.map(|t| t.id);
            let done = {
                let mut g = STATE.lock();
                let Some(r) = g.as_mut() else { return };
                let p = &mut r.party;
                match path.as_str() {
                    "/api/hello" => {
                        let name = clean_name(&a.name);
                        p.requests.iter_mut().filter(|r| r.by_id == guest).for_each(|r| r.by = name.clone());
                        if let Some(g) = p.guests.get_mut(&guest) {
                            g.name = name;
                        }
                        Ok(())
                    }
                    "/api/ask" => p.ask(&a.id, &guest, playing.as_deref()),
                    "/api/vote" => p.vote(a.key, &guest).then_some(()).ok_or("gone"),
                    _ => {
                        let own = p.requests.iter().any(|r| r.key == a.key && r.by_id == guest);
                        own.then_some(()).ok_or("gone")
                    }
                }
            };
            match done {
                Ok(()) => {
                    if path == "/api/undo" {
                        remove(app, a.key);
                    }
                    if path != "/api/hello" {
                        sync(app);
                    }
                    let body = page(app, &guest);
                    respond(&mut sock, "200 OK", "application/json", &body).await;
                }
                Err(why) => respond(&mut sock, "409 Conflict", "text/plain", why.as_bytes()).await,
            }
        }
        _ => respond(&mut sock, "404 Not Found", "text/plain", b"not found").await,
    }
}

/// The party as one guest sees it.
fn page(app: &Arc<crate::App>, guest: &str) -> Vec<u8> {
    let s = app.player.snapshot();
    let g = STATE.lock();
    let Some(r) = g.as_ref() else { return b"{}".to_vec() };
    let p = &r.party;
    let now = s.track.as_ref().map(|t| Shown {
        key: 0,
        id: "",
        title: &t.title,
        artists: &t.artists,
        cover: web_cover(t),
        by: p.now.as_ref().filter(|n| n.0 == t.id).map(|n| n.1.as_str()).unwrap_or(""),
        votes: 0,
        voted: false,
        own: false,
    });
    let requests: Vec<Shown> = p
        .requests
        .iter()
        .map(|q| Shown {
            key: q.key,
            id: &q.track.id,
            title: &q.track.title,
            artists: &q.track.artists,
            cover: web_cover(&q.track),
            by: &q.by,
            votes: q.votes,
            voted: q.voters.iter().any(|v| v == guest),
            own: q.by_id == guest,
        })
        .collect();
    let mine = p.requests.iter().filter(|q| q.by_id == guest).count();
    serde_json::to_vec(&Page {
        now,
        playing: s.playing,
        requests,
        left: PER_GUEST.saturating_sub(mine),
        guests: p.guests.values().filter(|g| g.seen.elapsed() < GONE).count(),
    })
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn party(ids: &[&str]) -> Party {
        let mut p = Party::default();
        for id in ids {
            p.found.insert(id.to_string(), Track { id: id.to_string(), title: id.to_uppercase(), ..Default::default() });
        }
        p
    }

    fn q(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|s| s.to_string()).collect()
    }

    fn waiting(p: &Party) -> Vec<&str> {
        p.requests.iter().map(|r| r.track.id.as_str()).collect()
    }

    #[test]
    fn most_votes_first_then_first_come() {
        let mut p = party(&["a", "b", "c"]);
        for (id, who) in [("a", "ana"), ("b", "ion"), ("c", "ion")] {
            p.ask(id, who, None).unwrap();
        }
        assert_eq!(waiting(&p), ["a", "b", "c"]);
        // Asking for one that waits is a vote, once.
        p.ask("c", "ana", None).unwrap();
        p.ask("c", "ana", None).unwrap();
        assert_eq!((waiting(&p), p.requests[0].votes), (vec!["c", "a", "b"], 2));
        // A second tap takes the vote back.
        let key = p.requests[0].key;
        assert!(p.vote(key, "ana"));
        assert_eq!(waiting(&p), ["a", "b", "c"]);
        assert!(!p.vote(99, "ana"));
    }

    #[test]
    fn guests_have_limits() {
        let ids = ["a", "b", "c", "d", "e", "f"];
        let mut p = party(&ids);
        for id in &ids[..5] {
            p.ask(id, "ana", None).unwrap();
        }
        assert_eq!(p.ask("f", "ana", None), Err("limit"));
        assert_eq!(p.ask("f", "ion", Some("f")), Err("playing"));
        assert_eq!(p.ask("local:/etc/passwd", "ion", None), Err("unknown"));
        p.ask("f", "ion", None).unwrap();
    }

    #[test]
    fn follows_the_player() {
        let mut p = party(&["a", "b", "c"]);
        p.ask("a", "ana", None).unwrap();
        p.ask("b", "ion", None).unwrap();
        // Requests go right after the playing song, before the host's queue.
        let m = p.follow(&q(&["x", "y", "z"]), 0, Some("x"));
        assert_eq!(m, Some(Move { remove: vec![], next: q(&["a", "b"]) }));
        assert_eq!(p.follow(&q(&["x", "a", "b", "y", "z"]), 0, Some("x")), None);
        // A vote changes the order: ours come out, last first, and go back in.
        let key = p.requests[1].key;
        p.vote(key, "ana");
        let m = p.follow(&q(&["x", "a", "b", "y", "z"]), 0, Some("x"));
        assert_eq!(m, Some(Move { remove: vec![2, 1], next: q(&["b", "a"]) }));
        // It starts: off the list, and the page says who asked.
        assert_eq!(p.follow(&q(&["x", "b", "a", "y", "z"]), 1, Some("b")), None);
        assert_eq!((waiting(&p), p.now.clone(), p.played), (vec!["a"], Some(("b".into(), String::new())), 1));
        // The host took it out of the queue: gone here too, not put back.
        assert_eq!(p.follow(&q(&["x", "b", "y", "z"]), 1, Some("b")), None);
        assert!(p.requests.is_empty());
        p.follow(&q(&["x", "b", "y", "z"]), 2, Some("y"));
        assert_eq!(p.now, None);
    }

    #[test]
    fn names_are_cleaned() {
        assert_eq!(clean_name("  Ana\n Maria  "), "Ana Maria");
        assert_eq!(clean_name(&"x".repeat(99)).len(), 24);
    }
}
