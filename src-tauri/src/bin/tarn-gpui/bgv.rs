//! The music video behind the fullscreen player (BgVideo.svelte).
//!
//! The backend downloads the video track (H.264 MP4, <= 480p) into its cache;
//! here a decoder thread follows the song: it maps song time to video time
//! through the segments, seeks to the keyframe before it on a jump and
//! decodes forward, and hands the frame due now to the UI as a texture.
//! Only H.264 files are played (the backend picks those first); anything
//! else counts as a video that failed to load, which `<video>` would show
//! as nothing too.

use std::collections::VecDeque;
use std::io::BufReader;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::{prelude::*, *};
use serde::Deserialize;
use serde_json::json;

use crate::app::Tarn as TarnApp;
use crate::mp4d;
use crate::np::Tw;

#[derive(Deserialize, Clone, Debug)]
pub struct VideoSeg {
    pub primary_ms: f64,
    pub counterpart_ms: f64,
    pub duration_ms: f64,
}

#[derive(Deserialize, Clone, Debug)]
pub struct BgVideoInfo {
    pub file: String,
    #[allow(dead_code)]
    pub video_id: String,
    #[serde(default)]
    pub segments: Vec<VideoSeg>,
}

/// Song ms -> video ms; `None` when the video has nothing for that moment.
fn to_video(ms: f64, segs: &[VideoSeg]) -> Option<f64> {
    if segs.is_empty() {
        return Some(ms);
    }
    segs.iter()
        .find(|g| ms >= g.primary_ms && ms < g.primary_ms + g.duration_ms)
        .map(|g| g.counterpart_ms + (ms - g.primary_ms))
}

/// What the UI tells the decoder.
struct Clock {
    song_ms: f64,
    at: Instant,
    playing: bool,
    rate: f64,
    alive: bool,
}

/// What the decoder tells the UI.
#[derive(Default)]
struct Out {
    gen: u64,
    frame: Option<Arc<RenderImage>>,
    ready: bool,
    failed: bool,
    covered: bool,
}

pub struct Decoder {
    clock: Arc<Mutex<Clock>>,
    out: Arc<Mutex<Out>>,
}

impl Drop for Decoder {
    fn drop(&mut self) {
        self.clock.lock().unwrap().alive = false;
    }
}

impl Decoder {
    fn start(path: PathBuf, segs: Vec<VideoSeg>, song_ms: f64, playing: bool, rate: f64) -> Self {
        let clock = Arc::new(Mutex::new(Clock { song_ms, at: Instant::now(), playing, rate, alive: true }));
        let out = Arc::new(Mutex::new(Out { covered: true, ..Default::default() }));
        let (c, o) = (clock.clone(), out.clone());
        let ok = std::thread::Builder::new()
            .name("tarn-bgvideo".into())
            .spawn(move || {
                if run(&path, &segs, &c, &o).is_none() {
                    o.lock().unwrap().failed = true;
                }
            })
            .is_ok();
        if !ok {
            out.lock().unwrap().failed = true;
        }
        Decoder { clock, out }
    }

    fn tell(&self, song_ms: f64, playing: bool, rate: f64) {
        let mut c = self.clock.lock().unwrap();
        c.song_ms = song_ms;
        c.at = Instant::now();
        c.playing = playing;
        c.rate = rate;
    }
}

fn new_dec() -> Option<openh264::decoder::Decoder> {
    use openh264::decoder::{Decoder, DecoderConfig, Flush};
    // No flush after each packet: B-frames need the reorder buffer.
    Decoder::with_api_config(openh264::OpenH264API::from_source(), DecoderConfig::new().flush_after_decode(Flush::NoFlush)).ok()
}

fn bgra(y: &openh264::decoder::DecodedYUV) -> (u32, u32, Vec<u8>) {
    use openh264::formats::YUVSource;
    let (w, h) = y.dimensions();
    let mut px = vec![0u8; w * h * 4];
    y.write_rgba8(&mut px);
    for p in px.chunks_exact_mut(4) {
        p.swap(0, 2);
    }
    (w as u32, h as u32, px)
}

/// The decoder thread. `None`: the file can't be played.
fn run(path: &std::path::Path, segs: &[VideoSeg], clock: &Mutex<Clock>, out: &Mutex<Out>) -> Option<()> {
    let mut f = BufReader::new(std::fs::File::open(path).ok()?);
    let tr = mp4d::open(&mut f)?;
    let n = tr.samples.len();
    let keys: Vec<usize> = (0..n).filter(|&i| tr.samples[i].sync).collect();
    if keys.is_empty() {
        return None;
    }
    // Frame length (for the end of the video and for what to convert).
    let mut pts: Vec<f64> = tr.samples.iter().map(|s| s.pts_ms).collect();
    pts.sort_by(|a, b| a.total_cmp(b));
    let fd = if n > 1 { ((pts[n - 1] - pts[0]) / (n - 1) as f64).max(1.) } else { 33. };
    let end = pts[n - 1] + fd;

    let mut dec: Option<openh264::decoder::Decoder> = None;
    let mut feed = 0usize;
    let mut fed: Vec<f64> = vec![];
    let mut frames: VecDeque<(f64, Option<(u32, u32, Vec<u8>)>)> = VecDeque::new();
    let mut cur = f64::NEG_INFINITY;
    let mut eos = false;
    let mut errors = 0;

    loop {
        let (song, playing, rate) = {
            let c = clock.lock().unwrap();
            if !c.alive {
                return Some(());
            }
            let el = if c.playing { c.at.elapsed().as_secs_f64() * 1000. * c.rate } else { 0. };
            (c.song_ms + el, c.playing, c.rate.max(0.1))
        };
        let vt = match to_video(song, segs) {
            Some(v) if v < end - 50. => v,
            _ => {
                out.lock().unwrap().covered = false;
                std::thread::sleep(Duration::from_millis(40));
                continue;
            }
        };
        out.lock().unwrap().covered = true;

        // The keyframe to start from for `vt`, and the one the decoder is in.
        let key = keys.iter().rev().find(|&&k| tr.samples[k].pts_ms <= vt).copied().unwrap_or(keys[0]);
        let fed_key = keys.iter().rev().find(|&&k| k < feed.max(1)).copied().unwrap_or(0);
        if dec.is_none() || vt < cur - fd * 0.5 || key > fed_key {
            dec = new_dec();
            dec.as_ref()?;
            feed = key;
            fed.clear();
            frames.clear();
            cur = f64::NEG_INFINITY;
            eos = false;
        }
        let d = dec.as_mut()?;

        // Decode until a frame after `vt` is waiting (or the file ends).
        let mut budget = 0;
        while !eos && budget < 600 && frames.back().is_none_or(|x| x.0 <= vt) {
            budget += 1;
            if feed < n {
                let s = &tr.samples[feed];
                feed += 1;
                let Some(pkt) = mp4d::annexb(&mut f, &tr, s) else { continue };
                fed.push(s.pts_ms);
                match d.decode(&pkt) {
                    Ok(Some(y)) => {
                        let i = (0..fed.len()).min_by(|&a, &b| fed[a].total_cmp(&fed[b])).unwrap_or(0);
                        let p = fed.swap_remove(i);
                        frames.push_back((p, (p >= vt - 3. * fd).then(|| bgra(&y))));
                    }
                    Ok(None) => {}
                    Err(_) => {
                        errors += 1;
                        if errors > 40 && out.lock().unwrap().gen == 0 {
                            return None;
                        }
                    }
                }
            } else {
                eos = true;
                fed.sort_by(|a, b| a.total_cmp(b));
                if let Ok(rest) = d.flush_remaining() {
                    for y in rest {
                        if fed.is_empty() {
                            break;
                        }
                        let p = fed.remove(0);
                        frames.push_back((p, (p >= vt - 3. * fd).then(|| bgra(&y))));
                    }
                }
            }
        }

        // Show the last frame due.
        let mut pick = None;
        while frames.front().is_some_and(|x| x.0 <= vt) {
            pick = frames.pop_front();
        }
        if let Some((p, Some((w, h, px)))) = pick {
            if let Some(buf) = image::RgbaImage::from_raw(w, h, px) {
                let img = Arc::new(RenderImage::new(vec![image::Frame::new(buf)]));
                let mut o = out.lock().unwrap();
                o.frame = Some(img);
                o.gen += 1;
                o.ready = true;
                cur = p;
            }
        }

        let wait = match frames.front() {
            Some(x) if playing => ((x.0 - vt) / rate).clamp(2., 30.),
            _ if eos && frames.is_empty() => 40.,
            _ => 25.,
        };
        std::thread::sleep(Duration::from_millis(wait as u64));
    }
}

pub struct BgvUi {
    req_for: String,
    info: Option<BgVideoInfo>,
    dec: Option<Decoder>,
    /// Bumped whenever the decoder is replaced, so an old poll loop ends.
    epoch: u64,
    seen_gen: u64,
    frame: Option<Arc<RenderImage>>,
    /// Textures to free once they are no longer on screen.
    old: Vec<Arc<RenderImage>>,
    /// `.bgv.on` (opacity .7s ease); also fades the cover backdrop and veil.
    pub fade: Tw,
    /// The cover steps aside (`.np.has-video:not(.has-lyrics) .np-main`, .6s).
    pub aside: Tw,
}

impl Default for BgvUi {
    fn default() -> Self {
        BgvUi { req_for: String::new(), info: None, dec: None, epoch: 0, seen_gen: 0, frame: None, old: vec![], fade: Tw::new(false), aside: Tw::new(false) }
    }
}

impl BgvUi {
    /// `shown` in BgVideo.svelte.
    pub fn shown(&self) -> bool {
        let Some(d) = &self.dec else { return false };
        let o = d.out.lock().unwrap();
        o.ready && !o.failed && o.covered
    }
}

impl TarnApp {
    /// Keep the video in step with the player; call from the now playing render.
    pub fn bgv_sync(&mut self, cx: &mut Context<Self>) {
        let id = self.player.track.as_ref().map(|t| t.id.clone()).unwrap_or_default();
        let wanted = self.settings.bg_video && self.np_layer && !id.is_empty() && !tarn_lib::local_files::is_local(&id);
        if !wanted {
            if !self.np.bgv.req_for.is_empty() || self.np.bgv.dec.is_some() {
                self.np.bgv.req_for.clear();
                self.np.bgv.info = None;
                self.bgv_set_dec(None);
            }
            self.np.bgv.fade.set(false, 700.);
            return;
        }
        if self.np.bgv.req_for != id {
            self.np.bgv.req_for = id.clone();
            self.np.bgv.info = None;
            self.bgv_set_dec(None);
            let is_video = self.player.track.as_ref().is_some_and(|t| t.is_video);
            self.bgv_fetch(id, is_video, 1, cx);
        }
        let ms = self.ly_ms();
        if let Some(d) = &self.np.bgv.dec {
            d.tell(ms, self.player.playing, self.rate());
        }
        let shown = self.np.bgv.shown();
        self.np.bgv.fade.set(shown, 700.);
    }

    fn rate(&self) -> f64 {
        if self.settings.speed > 0. { self.settings.speed } else { 1. }
    }

    /// The lookup can come back empty or fail for a song that does have a
    /// video (flaky answer, slow first download): try once more.
    fn bgv_fetch(&mut self, id: String, is_video: bool, left: u32, cx: &mut Context<Self>) {
        let want = id.clone();
        let meta = self.player.track.as_ref().filter(|t| t.id == id).map(|t| json!({ "title": t.title, "artists": t.artists, "duration": t.duration }));
        self.call::<Option<BgVideoInfo>>("bg_video", json!({ "id": id, "isVideo": is_video, "meta": meta }), cx, move |this, r, cx| {
            if this.np.bgv.req_for != want {
                return;
            }
            match r {
                Ok(Some(info)) => {
                    let path = if std::path::Path::new(&info.file).is_absolute() { PathBuf::from(&info.file) } else { tarn_lib::native::bg_video_dir().join(&info.file) };
                    let d = Decoder::start(path, info.segments.clone(), this.ly_ms(), this.player.playing, this.rate());
                    this.np.bgv.info = Some(info);
                    this.bgv_set_dec(Some(d));
                    this.bgv_poll(cx);
                }
                _ if left > 0 => {
                    let id = want.clone();
                    this.after(2500, cx, move |this, cx| {
                        if this.np.bgv.req_for == id {
                            this.bgv_fetch(id, is_video, left - 1, cx);
                        }
                    });
                }
                _ => {}
            }
        });
    }

    fn bgv_set_dec(&mut self, d: Option<Decoder>) {
        self.np.bgv.epoch += 1;
        self.np.bgv.dec = d;
        self.np.bgv.seen_gen = 0;
        if let Some(f) = self.np.bgv.frame.take() {
            self.np.bgv.old.push(f);
        }
    }

    /// Re-render when the decoder has a new frame or the video shows / hides.
    fn bgv_poll(&mut self, cx: &mut Context<Self>) {
        let epoch = self.np.bgv.epoch;
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut was = false;
            loop {
                cx.background_executor().timer(Duration::from_millis(15)).await;
                let go = this
                    .update(cx, |this, cx| {
                        if this.np.bgv.epoch != epoch || this.np.bgv.dec.is_none() {
                            return false;
                        }
                        let ms = this.ly_ms();
                        let rate = this.rate();
                        let d = this.np.bgv.dec.as_ref().unwrap();
                        d.tell(ms, this.player.playing, rate);
                        let gen = d.out.lock().unwrap().gen;
                        let shown = this.np.bgv.shown();
                        if gen != this.np.bgv.seen_gen || shown != was {
                            was = shown;
                            cx.notify();
                        }
                        true
                    })
                    .unwrap_or(false);
                if !go {
                    break;
                }
            }
        })
        .detach();
    }

    /// The video layer and its shade (`.bgv`), under the stage.
    pub fn render_bgv(&mut self, h: f32, window: &mut Window) -> Option<AnyElement> {
        let k = self.np.bgv.fade.k_by(700., crate::np::ease_css);
        if self.np.bgv.fade.running(700.) {
            window.request_animation_frame();
        }
        for f in self.np.bgv.old.drain(..) {
            let _ = window.drop_image(f);
        }
        if let Some(d) = &self.np.bgv.dec {
            let o = d.out.lock().unwrap();
            if o.gen != self.np.bgv.seen_gen {
                self.np.bgv.seen_gen = o.gen;
                if let Some(nf) = o.frame.clone() {
                    if let Some(prev) = self.np.bgv.frame.replace(nf) {
                        self.np.bgv.old.push(prev);
                    }
                }
            }
        }
        // Turned off: the video goes at once (BgVideo unmounts), only the
        // backdrop fades back.
        if k <= 0.001 || self.np.bgv.dec.is_none() && self.np.bgv.req_for.is_empty() {
            return None;
        }
        let frame = self.np.bgv.frame.clone();
        let dim = (self.settings.bg_video_dim as f32).clamp(0., 80.) / 100.;
        let black = |a: f32| gpui::hsla(0., 0., 0., a);
        Some(
            div()
                .absolute()
                .inset_0()
                .bg(black(1.))
                .opacity(k)
                .child(
                    canvas(
                        |_, _, _| {},
                        move |b, _, window, _| {
                            let Some(img) = frame.clone() else { return };
                            // object-fit: cover
                            let sz = img.size(0);
                            let (iw, ih) = (sz.width.0 as f32, sz.height.0 as f32);
                            if iw <= 0. || ih <= 0. {
                                return;
                            }
                            let (bw, bh) = (f32::from(b.size.width), f32::from(b.size.height));
                            let s = (bw / iw).max(bh / ih);
                            let (dw, dh) = (iw * s, ih * s);
                            let ib = Bounds::new(point(b.origin.x + px((bw - dw) / 2.), b.origin.y + px((bh - dh) / 2.)), size(px(dw), px(dh)));
                            let _ = window.paint_image(b, ib, Corners::default(), img, 0, false);
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
                // Darken evenly, a bit more at the top and bottom where the chrome sits.
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top_0()
                        .h(px(0.22 * h))
                        .bg(linear_gradient(180., linear_color_stop(black(0.35), 0.), linear_color_stop(black(0.), 1.))),
                )
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .h(px(0.30 * h))
                        .bg(linear_gradient(180., linear_color_stop(black(0.), 0.), linear_color_stop(black(0.45), 1.))),
                )
                .child(div().absolute().inset_0().bg(black(dim)))
                .into_any_element(),
        )
    }
}
