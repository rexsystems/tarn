//! What the webview kept in `localStorage`, as one JSON file next to the
//! other app data (`ui-store.json`). Same keys as the Svelte code so the
//! helpers below read like `local.ts`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;
use tarn_lib::models::Track;

struct Store {
    path: PathBuf,
    map: BTreeMap<String, Value>,
}

static STORE: OnceLock<Mutex<Store>> = OnceLock::new();

pub fn init(dir: PathBuf) {
    let path = dir.join("ui-store.json");
    let map = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let _ = STORE.set(Mutex::new(Store { path, map }));
}

fn with<R>(f: impl FnOnce(&mut Store) -> R) -> Option<R> {
    let m = STORE.get()?;
    let mut g = m.lock().ok()?;
    Some(f(&mut g))
}

pub fn get<T: DeserializeOwned>(key: &str) -> Option<T> {
    with(|s| s.map.get(key).cloned()).flatten().and_then(|v| serde_json::from_value(v).ok())
}

pub fn set<T: Serialize>(key: &str, v: &T) {
    let Ok(v) = serde_json::to_value(v) else { return };
    with(|s| {
        s.map.insert(key.to_string(), v);
        flush(s);
    });
}

pub fn remove(key: &str) {
    with(|s| {
        if s.map.remove(key).is_some() {
            flush(s);
        }
    });
}

pub fn remove_prefix(prefix: &str) {
    with(|s| {
        let before = s.map.len();
        s.map.retain(|k, _| !k.starts_with(prefix));
        if s.map.len() != before {
            flush(s);
        }
    });
}

fn flush(s: &Store) {
    if let Ok(b) = serde_json::to_vec(&s.map) {
        let tmp = s.path.with_extension("json.part");
        if std::fs::write(&tmp, b).is_ok() {
            let _ = std::fs::rename(&tmp, &s.path);
        }
    }
}

// ---- local.ts -------------------------------------------------------------

const LIKES_KEY: &str = "tarn.likes.v1";
const RECENTS_KEY: &str = "tarn.recents.v1";
const MAX_LIKES: usize = 500;
const MAX_RECENTS: usize = 80;
const SEARCH_HIST_KEY: &str = "tarn.search_hist.v1";
const MAX_SEARCH_HIST: usize = 12;
const SIDE_PANEL_KEY: &str = "tarn.side_panel.v1";

pub fn local_likes() -> Vec<Track> {
    get::<Vec<Track>>(LIKES_KEY).unwrap_or_default().into_iter().filter(|t| !t.id.is_empty()).collect()
}

pub fn is_local_liked(id: &str) -> bool {
    !id.is_empty() && local_likes().iter().any(|t| t.id == id)
}

pub fn set_local_liked(track: &Track, on: bool) -> Vec<Track> {
    let mut list: Vec<Track> = local_likes().into_iter().filter(|t| t.id != track.id).collect();
    if on {
        list.insert(0, track.clone());
        list.truncate(MAX_LIKES);
    }
    set(LIKES_KEY, &list);
    list
}

pub fn local_recents() -> Vec<Track> {
    get::<Vec<Track>>(RECENTS_KEY).unwrap_or_default().into_iter().filter(|t| !t.id.is_empty()).collect()
}

pub fn record_recent(track: &Track) -> Vec<Track> {
    if track.id.is_empty() {
        return local_recents();
    }
    let mut list = vec![track.clone()];
    list.extend(local_recents().into_iter().filter(|t| t.id != track.id));
    list.truncate(MAX_RECENTS);
    set(RECENTS_KEY, &list);
    list
}

pub fn search_history() -> Vec<String> {
    get::<Vec<Value>>(SEARCH_HIST_KEY)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
        .filter(|s| !s.is_empty())
        .take(MAX_SEARCH_HIST)
        .collect()
}

pub fn record_search(q: &str) -> Vec<String> {
    let qq = q.trim();
    if qq.is_empty() {
        return search_history();
    }
    let key = qq.to_lowercase();
    let mut list = vec![qq.to_string()];
    list.extend(search_history().into_iter().filter(|x| x.to_lowercase() != key));
    list.truncate(MAX_SEARCH_HIST);
    set(SEARCH_HIST_KEY, &list);
    list
}

pub fn remove_search(q: &str) -> Vec<String> {
    let key = q.trim().to_lowercase();
    let list: Vec<String> = search_history().into_iter().filter(|x| x.to_lowercase() != key).collect();
    set(SEARCH_HIST_KEY, &list);
    list
}

pub fn clear_search_history() -> Vec<String> {
    set::<Vec<String>>(SEARCH_HIST_KEY, &vec![]);
    vec![]
}

pub fn load_side_panel() -> Option<String> {
    get::<String>(SIDE_PANEL_KEY).filter(|v| matches!(v.as_str(), "queue" | "lyrics" | "related"))
}

pub fn save_side_panel(id: Option<&str>) {
    set(SIDE_PANEL_KEY, &id);
}

// ---- dislikes (App.svelte DISLIKE_KEY) -------------------------------------

const DISLIKE_KEY: &str = "tarn.disliked.v1";

pub fn disliked_ids() -> Vec<String> {
    get::<Vec<String>>(DISLIKE_KEY).unwrap_or_default()
}

pub fn set_disliked_ids(ids: &[String]) {
    set(DISLIKE_KEY, &ids);
}

// ---- pinnedPlaylists.svelte.ts -------------------------------------------------------

const PIN_KEY: &str = "tarn.pinnedPlaylists.v1";

fn bare(id: &str) -> &str {
    id.strip_prefix("VL").unwrap_or(id)
}

pub fn pinned_ids() -> Vec<String> {
    get(PIN_KEY).unwrap_or_default()
}

pub fn is_pinned(id: &str) -> bool {
    pinned_ids().iter().any(|x| x == bare(id))
}

pub fn toggle_pinned(id: &str) -> bool {
    let b = bare(id).to_string();
    let mut ids = pinned_ids();
    if ids.contains(&b) {
        ids.retain(|x| x != &b);
    } else {
        ids.insert(0, b.clone());
    }
    set(PIN_KEY, &ids);
    ids.contains(&b)
}

pub fn with_pinned_first<T: Clone>(list: &[T], id: impl Fn(&T) -> String) -> Vec<T> {
    let pins = pinned_ids();
    if pins.is_empty() {
        return list.to_vec();
    }
    let rank = |x: &T| pins.iter().position(|p| p == bare(&id(x)));
    let mut top: Vec<(usize, T)> = list.iter().filter_map(|x| rank(x).map(|r| (r, x.clone()))).collect();
    top.sort_by_key(|(r, _)| *r);
    let mut out: Vec<T> = top.into_iter().map(|(_, x)| x).collect();
    out.extend(list.iter().filter(|x| rank(x).is_none()).cloned());
    out
}

// ---- customCovers.svelte.ts: files instead of data URLs ------------------------------

fn custom_dir() -> Option<PathBuf> {
    with(|s| s.path.parent().map(|p| p.join("custom-covers"))).flatten()
}

/// `<id>-<n>.jpg`: a new name per change so the image cache never shows the old one.
pub fn custom_cover(id: &str) -> Option<PathBuf> {
    let d = custom_dir()?;
    let b = bare(id);
    let mut best: Option<(u128, PathBuf)> = None;
    for e in std::fs::read_dir(&d).ok()?.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let Some(stem) = name.strip_suffix(".jpg") else { continue };
        let n = if stem == b {
            0
        } else if let Some(v) = stem.strip_prefix(b).and_then(|r| r.strip_prefix('-')).and_then(|v| v.parse::<u128>().ok()) {
            v
        } else {
            continue;
        };
        if best.as_ref().is_none_or(|(m, _)| n >= *m) {
            best = Some((n, e.path()));
        }
    }
    best.map(|(_, p)| p)
}

pub fn set_custom_cover(id: &str, jpeg: &[u8]) -> Option<PathBuf> {
    clear_custom_cover(id);
    let d = custom_dir()?;
    std::fs::create_dir_all(&d).ok()?;
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(1);
    let p = d.join(format!("{}-{n}.jpg", bare(id)));
    std::fs::write(&p, jpeg).ok()?;
    Some(p)
}

pub fn clear_custom_cover(id: &str) {
    while let Some(p) = custom_cover(id) {
        if std::fs::remove_file(&p).is_err() {
            break;
        }
    }
}

pub fn acct_top() -> bool {
    get::<String>("tarn.acctInTitlebar").as_deref() != Some("0")
}

pub fn set_acct_top(v: bool) {
    set("tarn.acctInTitlebar", &if v { "1" } else { "0" });
}
