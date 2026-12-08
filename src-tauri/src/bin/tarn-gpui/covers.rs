//! Cover art: downloaded once into the data dir and shown from disk, so GPUI
//! needs no HTTP client of its own. Only covers that are actually on screen
//! get requested.

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::mpsc::Sender;

use tarn_lib::headless::Core;

use crate::Msg;

pub struct Covers {
    dir: PathBuf,
    ready: HashMap<String, PathBuf>,
    pending: HashSet<String>,
    failed: HashSet<String>,
}

fn file_name(url: &str) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut h);
    format!("{:016x}.img", h.finish())
}

/// YouTube thumbnails come sized for a list row; ask for something sharper.
fn sharper(url: &str) -> String {
    if let Some(i) = url.rfind("=w") {
        if url[i..].contains("-h") && !url[i..].contains('/') {
            return format!("{}=w320-h320-l90-rj", &url[..i]);
        }
    }
    url.to_string()
}

impl Covers {
    pub fn new(dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&dir);
        Self {
            dir,
            ready: HashMap::new(),
            pending: HashSet::new(),
            failed: HashSet::new(),
        }
    }

    /// The local file for `url`, or None while it downloads (started here).
    pub fn get(&mut self, url: &str, core: &Core, tx: &Sender<Msg>) -> Option<PathBuf> {
        if url.is_empty() || self.failed.contains(url) {
            return None;
        }
        if let Some(p) = self.ready.get(url) {
            return Some(p.clone());
        }
        let path = self.dir.join(file_name(url));
        if path.is_file() {
            self.ready.insert(url.to_string(), path.clone());
            return Some(path);
        }
        if self.pending.insert(url.to_string()) {
            let http = core.http();
            let tx = tx.clone();
            let url = url.to_string();
            core.spawn(async move {
                let fetch = async {
                    let resp = http.get(sharper(&url)).send().await.ok()?;
                    if !resp.status().is_success() {
                        return None;
                    }
                    let bytes = resp.bytes().await.ok()?;
                    if bytes.len() < 64 {
                        return None;
                    }
                    let tmp = path.with_extension("part");
                    std::fs::write(&tmp, &bytes).ok()?;
                    std::fs::rename(&tmp, &path).ok()?;
                    Some(())
                };
                let ok = fetch.await.is_some();
                let _ = tx.send(Msg::Cover(url, ok));
            });
        }
        None
    }

    pub fn done(&mut self, url: String, ok: bool) {
        self.pending.remove(&url);
        if ok {
            let path = self.dir.join(file_name(&url));
            self.ready.insert(url, path);
        } else {
            self.failed.insert(url);
        }
    }
}
