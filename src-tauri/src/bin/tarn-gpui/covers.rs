//! Cover art like `Cover.svelte` + `cover.ts`: sized CDN URLs, the same
//! fallback ladder (sized -> original -> video thumb -> downloaded copy), a
//! disk cache, and a shimmer until the picture is there.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use gpui::{App, AsyncApp};
use parking_lot::Mutex;

use crate::bridge::Bridge;

#[derive(Clone, Debug)]
pub enum CoverState {
    Loading,
    Ready(Arc<std::path::Path>),
    Failed,
}

#[derive(Default)]
struct Inner {
    map: HashMap<String, CoverState>,
}

#[derive(Clone)]
pub struct Covers {
    inner: Arc<Mutex<Inner>>,
    dir: PathBuf,
}

impl gpui::Global for Covers {}

fn fnv(url: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in url.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

fn is_yt3(u: &str) -> bool {
    u.contains("yt3.ggpht.com") || u.contains("yt3.googleusercontent.com")
}

fn yt_video_thumb(url: &str, width: u32) -> Option<String> {
    let rest = url.strip_prefix("https://i.ytimg.com/vi/")?;
    let (id, file) = rest.split_once('/')?;
    if id.len() != 11 {
        return None;
    }
    let (name, query) = match file.split_once('?') {
        Some((n, q)) => (n, Some(q)),
        None => (file, None),
    };
    let name = name.strip_suffix(".jpg")?;
    if query.is_some() && !matches!(name, "default" | "hqdefault" | "sddefault") && name.parse::<u32>().is_err() {
        return Some(url.to_string());
    }
    Some(format!(
        "https://i.ytimg.com/vi/{id}/{}.jpg",
        if width > 320 { "hq720" } else { "mqdefault" }
    ))
}

/// `sizedCover` from cover.ts.
pub fn sized_cover(url: &str, w: u32, h: u32) -> String {
    if url.is_empty() {
        return String::new();
    }
    if let Some(v) = yt_video_thumb(url, w) {
        return v;
    }
    if url.contains("sqp=")
        || url.contains("/pl_c/")
        || url.contains("/s_p/")
        || url.contains("/mixart")
        || url.contains("music.youtube.com/image/")
    {
        return url.to_string();
    }
    if is_yt3(url) {
        let base = match url.rfind('=') {
            Some(i) => &url[..i],
            None => url,
        };
        let has_s = url.contains("-c-k-")
            || url
                .match_indices(['=', '/'])
                .any(|(i, _)| url[i + 1..].starts_with('s') && url[i + 2..].chars().next().is_some_and(|c| c.is_ascii_digit()));
        if has_s {
            return format!("{base}=s{}-c-k-c0x00ffffff-no-rj", w.max(h));
        }
        return format!("{base}=w{w}-h{h}-l90-rj");
    }
    if url.contains("googleusercontent.com") || url.contains("ggpht.com") {
        let Some(i) = url.rfind('=') else { return url.to_string() };
        let suffix = &url[i + 1..];
        if suffix.starts_with('s') && (suffix.contains("-c-k-") || suffix.contains("-c-c0x")) {
            return format!("{}=s{}-c-k-c0x00ffffff-no-rj", &url[..i], w.max(h));
        }
        return format!("{}=w{}-h{}-l90-rj", &url[..i], w.min(544), h.min(544));
    }
    url.to_string()
}

fn lower_yt_thumb(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://i.ytimg.com/vi/")?;
    let (id, file) = rest.split_once('/')?;
    let name = file.split('?').next()?.strip_suffix(".jpg")?;
    match name {
        "mqdefault" => Some(format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg")),
        "hqdefault" | "default" => None,
        _ => Some(format!("https://i.ytimg.com/vi/{id}/mqdefault.jpg")),
    }
}

pub fn yt_thumb(id: &str) -> String {
    format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg")
}

pub fn is_video_id(id: &str) -> bool {
    id.len() == 11 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// `coverFor`: API art, else the public video thumb.
pub fn cover_for(id: &str, cover: Option<&str>) -> Option<String> {
    if id.is_empty() {
        return None;
    }
    if let Some(c) = cover {
        if c.starts_with("http") && !c.contains("music.youtube.com/image/") && !c.contains("/mixart") {
            return Some(c.to_string());
        }
    }
    if is_video_id(id) {
        return Some(yt_thumb(id));
    }
    cover.map(|c| c.to_string())
}

/// i.ytimg's grey 120x90 "no thumbnail" answer.
fn is_placeholder(url: &str, bytes: &[u8]) -> bool {
    if !url.contains("i.ytimg.com/") || url.contains("/default.jpg") {
        return false;
    }
    image::load_from_memory(bytes).map(|i| i.width() == 120 && i.height() == 90).unwrap_or(false)
}

impl Covers {
    pub fn new(dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&dir);
        Self { inner: Default::default(), dir }
    }

    /// Key for (url, css size): same as the webview's sized request.
    fn key(src: &str, w: u32, h: u32) -> String {
        format!("{src}|{w}x{h}")
    }

    /// Current state; starts the download the first time.
    pub fn get(&self, src: &str, w: f32, h: f32, video_id: Option<&str>, cx: &mut App) -> CoverState {
        if src.is_empty() || src.contains("playlist-empty-state") {
            return CoverState::Failed;
        }
        // Request 2x like Cover.svelte (fixed size per element: one cache entry).
        let (pw, ph) = ((w * 2.).round() as u32, (h * 2.).round() as u32);
        let key = Self::key(src, pw, ph);
        if let Some(s) = self.inner.lock().map.get(&key) {
            return s.clone();
        }
        self.inner.lock().map.insert(key.clone(), CoverState::Loading);
        let me = self.clone();
        let bridge = cx.global::<Bridge>().clone();
        let http = bridge.http.clone();
        let src = src.to_string();
        let vid = video_id.map(|s| s.to_string());
        let task = bridge.run(async move {
            let mut ladder: Vec<String> = Vec::new();
            let sized = sized_cover(&src, pw, ph);
            ladder.push(sized.clone());
            let mut cur = sized.clone();
            while let Some(l) = lower_yt_thumb(&cur) {
                ladder.push(l.clone());
                cur = l;
            }
            if sized != src {
                ladder.push(src.clone());
            }
            if let Some(v) = vid.filter(|v| is_video_id(v)) {
                ladder.push(yt_thumb(&v));
            }
            for url in ladder {
                let file = me.dir.join(fnv(&url));
                if file.is_file() {
                    return Some(file);
                }
                let Ok(resp) = http.get(&url).send().await else { continue };
                if !resp.status().is_success() {
                    continue;
                }
                let Ok(bytes) = resp.bytes().await else { continue };
                if bytes.len() < 64 || is_placeholder(&url, &bytes) {
                    continue;
                }
                let tmp = file.with_extension("part");
                if std::fs::write(&tmp, &bytes).is_ok() && std::fs::rename(&tmp, &file).is_ok() {
                    return Some(file);
                }
            }
            // Downloaded copy (offline art) as the last resort.
            let local = tarn_lib::native::offline_cover(&src);
            local.filter(|p| p.is_file())
        });
        let me2 = self.clone();
        cx.spawn(async move |cx: &mut AsyncApp| {
            let res = task.await.flatten();
            me2.inner.lock().map.insert(
                key,
                match res {
                    Some(p) => CoverState::Ready(Arc::from(p.as_path())),
                    None => CoverState::Failed,
                },
            );
            let _ = cx.update(|cx| cx.refresh_windows());
        })
        .detach();
        CoverState::Loading
    }
}
