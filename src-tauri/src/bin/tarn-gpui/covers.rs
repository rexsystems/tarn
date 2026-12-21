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
            // Art of a local file is already on this computer.
            if tarn_lib::local_files::is_cover(&src) {
                let px = pw.max(ph);
                let out = me.dir.join(fnv(&format!("{src}|{px}")));
                return tokio::task::spawn_blocking(move || tarn_lib::local_files::cover_thumb(&src, px, &out)).await.ok().flatten();
            }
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
                tarn_lib::netstats::add(tarn_lib::netstats::Kind::Images, bytes.len());
                if bytes.len() < 64 || is_placeholder(&url, &bytes) {
                    continue;
                }
                // Two covers of the same picture (the top result and its row
                // in the songs list) download it at the same time: each
                // writes its own part file, and whichever lands is used.
                static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let tmp = file.with_extension(format!("part{n}"));
                if std::fs::write(&tmp, &bytes).is_ok() && std::fs::rename(&tmp, &file).is_ok() {
                    return Some(file);
                }
                let _ = std::fs::remove_file(&tmp);
                if file.is_file() {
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

/// Separable box blur, run three times (≈ gaussian), on premultiplied RGBA.
fn box_blur(buf: &mut [f32], w: usize, h: usize, r: usize) {
    if r == 0 {
        return;
    }
    let mut tmp = vec![0f32; buf.len()];
    let norm = 1. / (2 * r + 1) as f32;
    for _ in 0..3 {
        // horizontal: buf -> tmp
        for y in 0..h {
            for c in 0..4 {
                let mut acc = 0f32;
                for k in 0..=(2 * r) {
                    let x = k as isize - r as isize;
                    if x >= 0 && (x as usize) < w {
                        acc += buf[(y * w + x as usize) * 4 + c];
                    }
                }
                for x in 0..w {
                    tmp[(y * w + x) * 4 + c] = acc * norm;
                    let add = x + r + 1;
                    if add < w {
                        acc += buf[(y * w + add) * 4 + c];
                    }
                    if x >= r {
                        acc -= buf[(y * w + x - r) * 4 + c];
                    }
                }
            }
        }
        // vertical: tmp -> buf
        for x in 0..w {
            for c in 0..4 {
                let mut acc = 0f32;
                for k in 0..=(2 * r) {
                    let y = k as isize - r as isize;
                    if y >= 0 && (y as usize) < h {
                        acc += tmp[(y as usize * w + x) * 4 + c];
                    }
                }
                for y in 0..h {
                    buf[(y * w + x) * 4 + c] = acc * norm;
                    let add = y + r + 1;
                    if add < h {
                        acc += tmp[(add * w + x) * 4 + c];
                    }
                    if y >= r {
                        acc -= tmp[((y - r) * w + x) * 4 + c];
                    }
                }
            }
        }
    }
}

/// CSS `filter: blur(sigma) saturate(sat)` of a `size`-px cover drawn with
/// `object-fit: cover`. The result is padded by 3σ on every side (the blur
/// bleeds out of the box), so draw it `size + 6σ` wide at `-3σ`.
pub fn blur_file(src: &std::path::Path, out: &std::path::Path, size: f32, sigma: f32, sat: f32, bright: f32) -> bool {
    let Some(img) = image::ImageReader::open(src).ok().and_then(|r| r.with_guessed_format().ok()).and_then(|r| r.decode().ok()) else { return false };
    let scale = 0.25f32;
    let pad = (3. * sigma * scale).round() as u32;
    let inner = (size * scale).round().max(4.) as u32;
    let full = inner + 2 * pad;
    let rgb = img.resize_to_fill(inner, inner, image::imageops::FilterType::Triangle).to_rgba8();
    let (w, h) = (full as usize, full as usize);
    let mut buf = vec![0f32; w * h * 4];
    // saturate matrix (CSS filter effects spec)
    let s = sat;
    let m = [
        0.213 + 0.787 * s, 0.715 - 0.715 * s, 0.072 - 0.072 * s,
        0.213 - 0.213 * s, 0.715 + 0.285 * s, 0.072 - 0.072 * s,
        0.213 - 0.213 * s, 0.715 - 0.715 * s, 0.072 + 0.928 * s,
    ];
    for (x, y, p) in rgb.enumerate_pixels() {
        let [r, g, b, a] = p.0.map(|v| v as f32 / 255.);
        let r2 = (m[0] * r + m[1] * g + m[2] * b).clamp(0., 1.) * bright;
        let g2 = (m[3] * r + m[4] * g + m[5] * b).clamp(0., 1.) * bright;
        let b2 = (m[6] * r + m[7] * g + m[8] * b).clamp(0., 1.) * bright;
        let i = ((y + pad) as usize * w + (x + pad) as usize) * 4;
        buf[i] = r2 * a;
        buf[i + 1] = g2 * a;
        buf[i + 2] = b2 * a;
        buf[i + 3] = a;
    }
    let sg = sigma * scale;
    let r = (((4. * sg * sg + 1.).sqrt() - 1.) / 2.).round() as usize;
    box_blur(&mut buf, w, h, r);
    let mut outimg = image::RgbaImage::new(full, full);
    for (x, y, p) in outimg.enumerate_pixels_mut() {
        let i = (y as usize * w + x as usize) * 4;
        let a = buf[i + 3];
        let un = |v: f32| if a > 0.0001 { (v / a * 255.).round().clamp(0., 255.) as u8 } else { 0 };
        *p = image::Rgba([un(buf[i]), un(buf[i + 1]), un(buf[i + 2]), (a * 255.).round().clamp(0., 255.) as u8]);
    }
    let tmp = out.with_extension("part");
    outimg.save_with_format(&tmp, image::ImageFormat::Png).is_ok() && std::fs::rename(&tmp, out).is_ok()
}

impl Covers {
    /// Blurred (and saturated) copy of a cover, see [`blur_file`].
    pub fn blurred(&self, src: &str, size: f32, sigma: f32, sat: f32, cx: &mut App) -> CoverState {
        self.blurred_ex(src, size, sigma, sat, 1., cx)
    }

    /// `filter: blur(sigma) saturate(sat) brightness(bright)` of a square cover.
    pub fn blurred_ex(&self, src: &str, size: f32, sigma: f32, sat: f32, bright: f32, cx: &mut App) -> CoverState {
        let key = format!("blur:{src}:{size}:{sigma}:{sat}:{bright}");
        if let Some(s) = self.inner.lock().map.get(&key) {
            return s.clone();
        }
        let base = match self.get(src, size, size, None, cx) {
            CoverState::Ready(p) => p,
            other => return other,
        };
        self.inner.lock().map.insert(key.clone(), CoverState::Loading);
        let out = self.dir.join(format!("{}-blur.png", fnv(&key)));
        let me = self.clone();
        let task = cx.background_executor().spawn(async move {
            if out.is_file() || blur_file(&base, &out, size, sigma, sat, bright) {
                Some(out)
            } else {
                None
            }
        });
        cx.spawn(async move |cx: &mut AsyncApp| {
            let res = task.await;
            me.inner.lock().map.insert(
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
