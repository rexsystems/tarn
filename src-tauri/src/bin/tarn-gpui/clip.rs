//! A short video of the lyrics to share: the lines go by with the singer over
//! the cover's colours, with the song's own sound. Text and cover are drawn
//! once (like the pictures in `card.rs`) and moved about for every frame; the
//! picture is H.264 and the file an ordinary MP4.

use std::path::Path;

use openh264::encoder::{BitRate, Complexity, Encoder, EncoderConfig, FrameRate, IntraFramePeriod, Profile, UsageType, VuiConfig};
use openh264::formats::YUVSlices;
use openh264::OpenH264API;
use resvg::tiny_skia::Pixmap;
use tarn_lib::snip::Sound;

use crate::card::{self, Song};

pub const FPS: u32 = 30;
/// Shorter is hardly a clip, longer no story takes.
pub const MIN: f64 = 6.0;
pub const MAX: f64 = 59.0;
/// Lines one can choose.
pub const LINES: usize = 16;

#[derive(Clone, Debug)]
pub struct Line {
    pub text: String,
    /// Seconds into the song.
    pub at: f64,
    /// Letters sung by a time (spaces not counted), when known.
    pub words: Vec<(f64, u32)>,
}

/// Where a clip of these lines starts and ends. `next` is when the line after
/// them starts, `len` the length of the song.
pub fn span(first: f64, last: f64, next: Option<f64>, len: f64) -> (f64, f64) {
    let from = (first - 0.6).max(0.0);
    let end = next.unwrap_or(last + 6.0).min(last + 9.0).max(last + 1.5);
    let to = end.clamp(from + MIN, from + MAX);
    let to = if len > 1.0 { to.min(len) } else { to };
    (from.min((to - MIN).max(0.0)), to)
}

// ---- drawing -----------------------------------------------------------------------

/// A picture that is blended over the background, in the colours of video.
struct Layer {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    /// Y, U and V in full size, and how much each point covers.
    yuv: Vec<[u8; 3]>,
    a: Vec<u8>,
}

/// One row of a line: only how much each point is covered by text.
struct Row {
    /// Within the lyrics, from the top of the first line.
    y: f32,
    h: usize,
    a: Vec<u8>,
    /// Where each letter ends, in pixels.
    ends: Vec<f32>,
}

struct Drawn {
    line: Line,
    rows: Vec<Row>,
    y: f32,
    h: f32,
    letters: u32,
    until: f64,
}

pub struct Stage {
    w: usize,
    h: usize,
    /// The cover's few colours, brightness brought down.
    small: Vec<[f32; 3]>,
    header: Layer,
    lines: Vec<Drawn>,
    /// Lyrics between these, and the height at which the sung line rests.
    top: f32,
    bottom: f32,
    rest: f32,
    grain: Vec<i8>,
}

const SW: usize = 5;
const SH: usize = 7;
const LEFT: usize = 84;

fn yuv(r: f32, g: f32, b: f32) -> [f32; 3] {
    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    [16.0 + y * 219.0 / 255.0, 128.0 + (b - y) / 1.8556 * 224.0 / 255.0, 128.0 + (r - y) / 1.5748 * 224.0 / 255.0]
}

fn layer(map: &Pixmap) -> Layer {
    let (w, h) = (map.width() as usize, map.height() as usize);
    let px = map.pixels();
    let seen = |x: usize, y: usize| px[y * w + x].alpha() > 0;
    let rows: Vec<usize> = (0..h).filter(|y| (0..w).any(|x| seen(x, *y))).collect();
    let cols: Vec<usize> = (0..w).filter(|x| rows.iter().any(|y| seen(*x, *y))).collect();
    let (y0, y1) = (rows.first().copied().unwrap_or(0) & !1, rows.last().map_or(0, |y| y + 1));
    let (x0, x1) = (cols.first().copied().unwrap_or(0) & !1, cols.last().map_or(0, |x| x + 1));
    let (mut c, mut a) = (vec![], vec![]);
    for y in y0..y1 {
        for x in x0..x1 {
            let p = px[y * w + x].demultiply();
            c.push(yuv(p.red() as f32, p.green() as f32, p.blue() as f32).map(|v| v.round() as u8));
            a.push(p.alpha());
        }
    }
    Layer { x: x0, y: y0, w: x1 - x0, h: y1 - y0, yuv: c, a }
}

/// Zero outside a..b, one inside, softly at both ends.
fn edge(y: f32, a: f32, b: f32, soft: f32) -> f32 {
    ((y - a) / soft).min((b - y) / soft).clamp(0.0, 1.0)
}

fn smooth(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

impl Stage {
    pub fn new(song: &Song, lines: &[Line], size: (u32, u32), to: f64) -> Option<Self> {
        let (w, h) = (size.0 as usize, size.1 as usize);
        let tall = size == card::STORY;
        let art = if tall { 190. } else { 150. };
        // Stories have buttons and names over the top and the bottom.
        let head = if tall { 250. } else { 70. };
        let header = layer(&card::header(song, size, head, art)?);
        let fs = if tall { 82. } else { 66. };
        let mut y = 0f32;
        let mut out: Vec<Drawn> = vec![];
        for l in lines {
            let start = y;
            let mut rows = vec![];
            for (map, ends) in card::text_rows(&l.text, fs, (w - LEFT * 2) as f32)? {
                let a: Vec<u8> = map.pixels().iter().map(|p| p.alpha()).collect();
                rows.push(Row { y, h: map.height() as usize, a, ends });
                y += fs * 1.18;
            }
            let letters = l.text.chars().filter(|c| !c.is_whitespace()).count() as u32;
            out.push(Drawn { line: l.clone(), rows, y: start, h: y - start, letters, until: to });
            y += fs * 0.52;
        }
        for i in 1..out.len() {
            out[i - 1].until = out[i].line.at;
        }
        let small = card::colours(song.cover.as_deref(), SW as u32, SH as u32).into_iter().map(|c| c.map(f32::from)).collect();
        let (top, bottom) = if tall { (head + art + 70., h as f32 - 330.) } else { (head + art + 40., h as f32 - 130.) };
        let grain = (0..64 * 64).map(|i: usize| ((i.wrapping_mul(1973) ^ (i / 64).wrapping_mul(9277)).wrapping_mul(26699) >> 7 & 3) as i8 - 1).collect();
        Some(Self { w, h, small, header, lines: out, top, bottom, rest: top + (bottom - top) * 0.24, grain })
    }

    /// The colours, drifting slowly about.
    fn colour(&self, x: f32, y: f32, t: f32) -> [f32; 3] {
        let u = x + 0.10 * (t * 0.31 + y * 2.6).sin() + 0.05 * (t * 0.47).cos();
        let v = y + 0.09 * (t * 0.27 + x * 2.2).cos() + 0.04 * (t * 0.61).sin();
        let (fx, fy) = (u.clamp(0.0, 1.0) * (SW - 1) as f32, v.clamp(0.0, 1.0) * (SH - 1) as f32);
        let (ix, iy) = ((fx as usize).min(SW - 2), (fy as usize).min(SH - 2));
        let (ax, ay) = (smooth(fx - ix as f32), smooth(fy - iy as f32));
        let at = |x: usize, y: usize| self.small[y * SW + x];
        let (a, b, c, d) = (at(ix, iy), at(ix + 1, iy), at(ix, iy + 1), at(ix + 1, iy + 1));
        let shade = 1.0 - 0.28 * y;
        std::array::from_fn(|k| ((a[k] * (1.0 - ax) + b[k] * ax) * (1.0 - ay) + (c[k] * (1.0 - ax) + d[k] * ax) * ay) * shade)
    }

    fn backdrop(&self, t: f32, out: &mut [Vec<u8>; 3]) {
        const CELL: usize = 40;
        let (cw, ch) = (self.w / CELL + 2, self.h / CELL + 2);
        let grid: Vec<[f32; 3]> = (0..ch)
            .flat_map(|y| (0..cw).map(move |x| (x, y)))
            .map(|(x, y)| {
                let c = self.colour((x * CELL) as f32 / self.w as f32, (y * CELL) as f32 / self.h as f32, t);
                yuv(c[0], c[1], c[2])
            })
            .collect();
        for (plane, half) in [(0usize, 1usize), (1, 2), (2, 2)] {
            let (w, h, cell) = (self.w / half, self.h / half, CELL / half);
            for y in 0..h {
                let (gy, fy) = (y / cell, (y % cell) as f32 / cell as f32);
                let (r0, r1) = (&grid[gy * cw..(gy + 1) * cw], &grid[(gy + 1) * cw..(gy + 2) * cw]);
                let row = &mut out[plane][y * w..(y + 1) * w];
                let grain = &self.grain[(y & 63) * 64..(y & 63) * 64 + 64];
                for gx in 0..w.div_ceil(cell) {
                    let l = r0[gx][plane] * (1.0 - fy) + r1[gx][plane] * fy;
                    let r = r0[gx + 1][plane] * (1.0 - fy) + r1[gx + 1][plane] * fy;
                    let step = (r - l) / cell as f32;
                    let end = ((gx + 1) * cell).min(w);
                    let mut v = l + 0.5;
                    for (x, o) in row[gx * cell..end].iter_mut().enumerate() {
                        // A little grain, or the gradient would show steps.
                        *o = (v + 0.3 * grain[(gx * cell + x) & 63] as f32) as u8;
                        v += step;
                    }
                }
            }
        }
    }

    /// The frame at song time `t`, `from` being where the clip starts.
    pub fn frame(&self, t: f64, from: f64, out: &mut [Vec<u8>; 3]) {
        self.backdrop((t - from) as f32, out);
        let (w, half) = (self.w, self.w / 2);
        let l = &self.header;
        for y in 0..l.h {
            for x in 0..l.w {
                let i = y * l.w + x;
                let a = l.a[i] as i32;
                if a == 0 {
                    continue;
                }
                let mix = |o: &mut u8, v: u8| *o = (*o as i32 + (v as i32 - *o as i32) * a / 255) as u8;
                let (px, py) = (l.x + x, l.y + y);
                mix(&mut out[0][py * w + px], l.yuv[i][0]);
                if px & 1 == 0 && py & 1 == 0 {
                    mix(&mut out[1][py / 2 * half + px / 2], l.yuv[i][1]);
                    mix(&mut out[2][py / 2 * half + px / 2], l.yuv[i][2]);
                }
            }
        }
        self.lyrics(t, out);
    }

    /// One frame as a picture half as big, to look at.
    pub fn still(&self, t: f64, from: f64) -> Option<Vec<u8>> {
        let (w, h) = (self.w, self.h);
        let mut p = [vec![0u8; w * h], vec![0u8; w * h / 4], vec![0u8; w * h / 4]];
        self.frame(t, from, &mut p);
        let img = image::RgbImage::from_fn(w as u32 / 2, h as u32 / 2, |x, y| {
            let (x, y) = (x as usize, y as usize);
            let l = [0, 1, w, w + 1].iter().map(|o| p[0][y * 2 * w + x * 2 + o] as f32).sum::<f32>() / 4.0;
            let (l, u, v) = ((l - 16.0) * 255.0 / 219.0, (p[1][y * (w / 2) + x] as f32 - 128.0) * 255.0 / 224.0, (p[2][y * (w / 2) + x] as f32 - 128.0) * 255.0 / 224.0);
            image::Rgb([l + 1.5748 * v, l - 0.1873 * u - 0.4681 * v, l + 1.8556 * u].map(|c| c.clamp(0.0, 255.0) as u8))
        });
        let mut out = std::io::Cursor::new(vec![]);
        img.write_to(&mut out, image::ImageFormat::Png).ok()?;
        Some(out.into_inner())
    }

    /// How far down the lyrics are scrolled: to each line just before it is sung.
    fn scroll(&self, t: f64) -> f32 {
        let mut y = self.lines.first().map_or(0.0, |l| l.y);
        for p in self.lines.windows(2) {
            let gap = (p[1].line.at - p[0].line.at).max(0.05);
            let len = gap.min(0.55);
            let k = smooth(((t - (p[1].line.at - len * 0.6)) / len) as f32);
            y += (p[1].y - p[0].y) * k;
        }
        y
    }

    fn lyrics(&self, t: f64, out: &mut [Vec<u8>; 3]) {
        let up = self.rest - self.scroll(t);
        for l in &self.lines {
            let y0 = up + l.y;
            if y0 > self.bottom || y0 + l.h < self.top {
                continue;
            }
            // Lights up as it starts, dims once it is over.
            let on = smooth(((t - l.line.at) / 0.18 + 0.5) as f32) * (1.0 - smooth(((t - l.until) / 0.35 + 0.3) as f32));
            let (dim, lit) = (0.34, 1.0);
            let sung = sung(&l.line, t, l.letters);
            let mut before = 0f32;
            for r in &l.rows {
                let n = r.ends.len() as f32;
                // Pixels of this row already sung.
                let edge_x = match sung {
                    None => f32::MAX,
                    Some(s) => {
                        let k = s - before;
                        if k <= 0.0 {
                            -100.0
                        } else if k >= n {
                            f32::MAX
                        } else {
                            let i = k as usize;
                            let a = if i == 0 { 0.0 } else { r.ends[i - 1] };
                            a + (r.ends[i] - a) * (k - i as f32)
                        }
                    }
                };
                before += n;
                self.row(r, up + r.y, on, dim, lit, edge_x, out);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn row(&self, r: &Row, y0: f32, on: f32, dim: f32, lit: f32, edge_x: f32, out: &mut [Vec<u8>; 3]) {
        let w = self.w;
        let (iy, fy) = (y0.floor() as i32, y0 - y0.floor());
        for dy in 0..=r.h {
            let y = iy + dy as i32;
            if y < 0 || y as usize >= self.h {
                continue;
            }
            let fade = edge(y as f32, self.top, self.bottom, 70.0);
            if fade <= 0.0 {
                continue;
            }
            // Between two pixel rows, so that it glides and doesn't jump.
            let a = (dy < r.h).then(|| &r.a[dy * w..(dy + 1) * w]);
            let b = (dy > 0).then(|| &r.a[(dy - 1) * w..dy * w]);
            let py = y as usize;
            for x in LEFT - 10..w - LEFT / 2 {
                let c = a.map_or(0.0, |a| a[x] as f32) * (1.0 - fy) + b.map_or(0.0, |b| b[x] as f32) * fy;
                if c < 1.0 {
                    continue;
                }
                let done = ((edge_x - (x as f32 - LEFT as f32)) / 26.0 + 0.5).clamp(0.0, 1.0);
                let light = dim + (lit - dim) * on * (0.22 + 0.78 * done);
                let k = c / 255.0 * light * fade;
                let o = &mut out[0][py * w + x];
                *o = (*o as f32 + (235.0 - *o as f32) * k) as u8;
                if x & 1 == 0 && py & 1 == 0 {
                    let i = py / 2 * (w / 2) + x / 2;
                    for p in 1..3 {
                        let o = &mut out[p][i];
                        *o = (*o as f32 + (128.0 - *o as f32) * k).round() as u8;
                    }
                }
            }
        }
    }
}

/// Letters of the line sung by `t`; None when the times of words aren't known.
fn sung(l: &Line, t: f64, letters: u32) -> Option<f32> {
    if l.words.is_empty() {
        return None;
    }
    let (mut at, mut n) = (l.at, 0u32);
    for (when, by) in l.words.iter().copied().chain(std::iter::once((f64::MAX, letters))) {
        if t < when {
            if when == f64::MAX {
                return Some(n as f32);
            }
            return Some(n as f32 + (by - n.min(by)) as f32 * (((t - at) / (when - at).max(0.01)).clamp(0.0, 1.0)) as f32);
        }
        (at, n) = (when, by);
    }
    Some(letters as f32)
}

// ---- the film ----------------------------------------------------------------------

/// Draws and encodes `from..to` and writes the file. `go` gets how far it is
/// (0..=1) and says whether to go on.
pub fn film(stage: &Stage, sound: &Sound, from: f64, to: f64, path: &Path, go: &dyn Fn(f32) -> bool) -> Result<(), String> {
    let frames = ((to - from) * FPS as f64).round().max(1.0) as usize;
    let cfg = EncoderConfig::new()
        .bitrate(BitRate::from_bps(if stage.h > 1200 { 7_000_000 } else { 4_500_000 }))
        .max_frame_rate(FrameRate::from_hz(FPS as f32))
        .usage_type(UsageType::CameraVideoRealTime)
        .profile(Profile::High)
        .complexity(Complexity::Medium)
        .intra_frame_period(IntraFramePeriod::from_num_frames(FPS * 2))
        .skip_frames(false)
        .scene_change_detect(false)
        .vui(VuiConfig::bt709());
    let mut enc = Encoder::with_api_config(OpenH264API::from_source(), cfg).map_err(|e| e.to_string())?;
    let (w, h) = (stage.w, stage.h);
    let mut out = [vec![0u8; w * h], vec![0u8; w * h / 4], vec![0u8; w * h / 4]];
    let mut movie = Movie { w: w as u32, h: h as u32, ..Default::default() };
    for i in 0..frames {
        if !go(i as f32 / frames as f32) {
            return Err("cancelled".into());
        }
        stage.frame(from + i as f64 / FPS as f64, from, &mut out);
        let img = YUVSlices::new((&out[0], &out[1], &out[2]), (w, h), (w, w / 2, w / 2));
        let bits = enc.encode(&img).map_err(|e| e.to_string())?;
        let mut nals = vec![];
        for l in 0..bits.num_layers() {
            let Some(l) = bits.layer(l) else { continue };
            nals.extend((0..l.nal_count()).filter_map(|n| l.nal_unit(n)).map(<[u8]>::to_vec));
        }
        movie.picture(&nals);
    }
    if movie.sps.is_empty() || movie.pictures.len() != frames {
        return Err("Couldn't make the video".into());
    }
    std::fs::write(path, movie.file(sound)).map_err(|e| e.to_string())
}

/// Everything that goes into the MP4.
#[derive(Default)]
struct Movie {
    w: u32,
    h: u32,
    sps: Vec<u8>,
    pps: Vec<u8>,
    /// Each with whether it stands on its own.
    pictures: Vec<(Vec<u8>, bool)>,
}

fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(body.len() + 8);
    v.extend((body.len() as u32 + 8).to_be_bytes());
    v.extend(kind);
    v.extend(body);
    v
}

fn all(parts: &[Vec<u8>]) -> Vec<u8> {
    parts.concat()
}

/// Big-endian 32-bit words.
fn words(v: &[u32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_be_bytes()).collect()
}

const UNITY: [u32; 9] = [0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x4000_0000];
const MOVIE_SCALE: u32 = 1000;

impl Movie {
    /// NAL units of one frame, start codes and all.
    fn picture(&mut self, nals: &[Vec<u8>]) {
        let (mut data, mut key) = (vec![], false);
        for n in nals {
            let n = n.strip_prefix(&[0, 0, 0, 1][..]).or_else(|| n.strip_prefix(&[0, 0, 1][..])).unwrap_or(n);
            match n.first().map(|b| b & 31) {
                Some(7) => self.sps = n.to_vec(),
                Some(8) => self.pps = n.to_vec(),
                Some(k) => {
                    key |= k == 5;
                    data.extend((n.len() as u32).to_be_bytes());
                    data.extend(n);
                }
                None => {}
            }
        }
        if !data.is_empty() {
            self.pictures.push((data, key));
        }
    }

    fn file(&self, sound: &Sound) -> Vec<u8> {
        let ftyp = boxed(b"ftyp", &[&b"mp42"[..], &0u32.to_be_bytes(), b"mp42isomavc1"].concat());
        // Half a second of each in turn, as players like it.
        let (vs, aus) = (FPS as usize / 2, (sound.rate as f64 * 0.5 / sound.step as f64).round() as usize);
        let v: Vec<&[u8]> = self.pictures.iter().map(|p| &p.0[..]).collect();
        let a: Vec<&[u8]> = sound.frames.iter().map(|f| &f[..]).collect();
        let (vc, ac): (Vec<_>, Vec<_>) = (v.chunks(vs).collect(), a.chunks(aus.max(1)).collect());
        // The table of contents goes first; its size doesn't depend on what is in it.
        let build = |base: u32| {
            let (mut at, mut vo, mut ao) = (base, vec![], vec![]);
            let len = |c: &[&[u8]]| c.iter().map(|x| x.len() as u32).sum::<u32>();
            for i in 0..vc.len().max(ac.len()) {
                if let Some(c) = vc.get(i) {
                    vo.push(at);
                    at += len(c);
                }
                if let Some(c) = ac.get(i) {
                    ao.push(at);
                    at += len(c);
                }
            }
            self.moov(sound, &v, &a, vs as u32, aus.max(1) as u32, &vo, &ao)
        };
        let size = build(0).len() as u32;
        let mut out = ftyp;
        let base = out.len() as u32 + size + 8;
        out.extend(build(base));
        let total: usize = v.iter().chain(&a).map(|x| x.len()).sum();
        out.extend((total as u32 + 8).to_be_bytes());
        out.extend(b"mdat");
        for i in 0..vc.len().max(ac.len()) {
            for c in [vc.get(i), ac.get(i)].into_iter().flatten() {
                c.iter().for_each(|x| out.extend_from_slice(x));
            }
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn moov(&self, s: &Sound, v: &[&[u8]], a: &[&[u8]], vs: u32, aus: u32, vo: &[u32], ao: &[u32]) -> Vec<u8> {
        let vlen = v.len() as u32 * MOVIE_SCALE / FPS;
        let alen = (a.len() as u64 * s.step as u64 * MOVIE_SCALE as u64 / s.rate as u64) as u32;
        let mvhd = boxed(b"mvhd", &all(&[words(&[0, 0, 0, MOVIE_SCALE, vlen.max(alen), 0x10000, 0x0100_0000, 0, 0]), words(&UNITY), words(&[0, 0, 0, 0, 0, 0, 3])]));
        let avcc = {
            let mut b = vec![1, self.sps[1], self.sps[2], self.sps[3], 0xff, 0xe1];
            b.extend((self.sps.len() as u16).to_be_bytes());
            b.extend(&self.sps);
            b.push(1);
            b.extend((self.pps.len() as u16).to_be_bytes());
            b.extend(&self.pps);
            // High profile says its chroma and depth once more.
            if self.sps[1] >= 100 {
                b.extend([0xfd, 0xf8, 0xf8, 0]);
            }
            boxed(b"avcC", &b)
        };
        let colr = boxed(b"colr", &[&b"nclx"[..], &[0, 1, 0, 1, 0, 1, 0]].concat());
        let avc1 = boxed(
            b"avc1",
            &all(&[vec![0, 0, 0, 0, 0, 0, 0, 1], vec![0; 16], words(&[self.w << 16 | self.h, 0x48_0000, 0x48_0000, 0]), vec![0, 1], vec![0; 32], vec![0, 24, 0xff, 0xff], avcc, colr]),
        );
        let keys: Vec<u32> = self.pictures.iter().enumerate().filter(|(_, p)| p.1).map(|(i, _)| i as u32 + 1).collect();
        let stss = boxed(b"stss", &all(&[words(&[0, keys.len() as u32]), words(&keys)]));
        let video = track(1, vlen, (self.w, self.h), b"vide", boxed(b"vmhd", &words(&[1, 0, 0])), FPS, 1, avc1, v, vs, vo, stss);

        let esds = {
            // AudioSpecificConfig inside three nested descriptors.
            let rate = (a.iter().map(|f| f.len() as u64).sum::<u64>() * 8 * s.rate as u64 / (a.len().max(1) as u64 * s.step as u64)) as u32;
            let info = s.asc.as_ref().map(|c| [&[5, c.len() as u8][..], c].concat()).unwrap_or_default();
            let kind = if s.asc.is_some() { 0x40 } else { 0x6b };
            let dec = [&[4, 13 + info.len() as u8, kind, 0x15, 0, 0, 0][..], &rate.to_be_bytes(), &rate.to_be_bytes(), &info].concat();
            let es = [&[3, 3 + dec.len() as u8 + 3, 0, 1, 0][..], &dec, &[6, 1, 2]].concat();
            boxed(b"esds", &[&[0; 4][..], &es].concat())
        };
        let mp4a = boxed(b"mp4a", &all(&[vec![0, 0, 0, 0, 0, 0, 0, 1], vec![0; 8], vec![0, s.channels as u8, 0, 16, 0, 0, 0, 0], words(&[s.rate << 16]), esds]));
        let audio = track(2, alen, (0, 0), b"soun", boxed(b"smhd", &[0; 8]), s.rate, s.step, mp4a, a, aus, ao, vec![]);
        boxed(b"moov", &all(&[mvhd, video, audio]))
    }
}

#[allow(clippy::too_many_arguments)]
fn track(id: u32, len: u32, size: (u32, u32), kind: &[u8; 4], head: Vec<u8>, scale: u32, step: u32, entry: Vec<u8>, samples: &[&[u8]], per: u32, offsets: &[u32], extra: Vec<u8>) -> Vec<u8> {
    let n = samples.len() as u32;
    let loud = if size.0 == 0 { 0x0100_0000 } else { 0 };
    let tkhd = boxed(b"tkhd", &all(&[words(&[3, 0, 0, id, 0, len, 0, 0, 0, loud]), words(&UNITY), words(&[size.0 << 16, size.1 << 16])]));
    let mdhd = boxed(b"mdhd", &words(&[0, 0, 0, scale, n * step, 0x55c4_0000]));
    let hdlr = boxed(b"hdlr", &[&[0; 8][..], kind, &[0; 12], b"Tarn\0"].concat());
    let dinf = boxed(b"dinf", &boxed(b"dref", &all(&[words(&[0, 1]), boxed(b"url ", &words(&[1]))])));
    let last = n % per;
    let mut runs = vec![1, per, 1];
    if last > 0 && n > per {
        runs.extend([n / per + 1, last, 1]);
    } else if last > 0 {
        runs = vec![1, last, 1];
    }
    let sizes: Vec<u32> = samples.iter().map(|s| s.len() as u32).collect();
    let stbl = boxed(
        b"stbl",
        &all(&[
            boxed(b"stsd", &all(&[words(&[0, 1]), entry])),
            boxed(b"stts", &words(&[0, 1, n, step])),
            boxed(b"stsc", &all(&[words(&[0, runs.len() as u32 / 3]), words(&runs)])),
            boxed(b"stsz", &all(&[words(&[0, 0, n]), words(&sizes)])),
            boxed(b"stco", &all(&[words(&[0, offsets.len() as u32]), words(offsets)])),
            extra,
        ]),
    );
    boxed(b"trak", &all(&[tkhd, boxed(b"mdia", &all(&[mdhd, hdlr, boxed(b"minf", &all(&[head, dinf, stbl]))]))]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stage(size: (u32, u32)) -> Stage {
        let line = |t: &str, at: f64, words: Vec<(f64, u32)>| Line { text: t.into(), at, words };
        let lines = [
            line("The first line of the song", 10.6, vec![(11.0, 3), (11.4, 8), (12.0, 12), (12.6, 21)]),
            line("Și o a doua, mai lungă, care nu încape pe un singur rând deloc", 13.0, vec![]),
            line("The end", 15.5, vec![(16.0, 3), (16.4, 6)]),
        ];
        let song = Song { title: "A song".into(), artists: "Somebody".into(), cover: None };
        Stage::new(&song, &lines, size, 17.0).unwrap()
    }

    #[test]
    fn spans() {
        assert_eq!(span(10.0, 20.0, Some(24.0), 200.0), (9.4, 24.0));
        // At least six seconds, never a long silence at the end.
        assert_eq!(span(10.0, 10.0, Some(12.0), 200.0), (9.4, 15.4));
        assert_eq!(span(10.0, 20.0, Some(80.0), 200.0), (9.4, 29.0));
        let (a, b) = span(196.0, 198.0, None, 200.0);
        assert!((b - 200.0).abs() < 1e-9 && (b - a - 6.0).abs() < 1e-9);
        assert!(span(0.0, 90.0, None, 200.0).1 <= MAX);
    }

    #[test]
    fn letters_sung() {
        let l = Line { text: "ab cd".into(), at: 1.0, words: vec![(2.0, 2), (3.0, 4)] };
        for (t, n) in [(0.5, 0.0), (1.5, 1.0), (2.0, 2.0), (2.5, 3.0), (9.0, 4.0)] {
            assert!((sung(&l, t, 4).unwrap() - n).abs() < 1e-3, "{t}");
        }
        assert!(sung(&Line { words: vec![], ..l }, 2.0, 4).is_none());
    }

    #[test]
    fn a_whole_file() {
        let s = stage(card::SQUARE);
        let sound = Sound { asc: Some(vec![0x12, 0x10]), rate: 44100, channels: 2, step: 1024, frames: vec![vec![0x21; 200]; 44] };
        let path = std::env::temp_dir().join(format!("tarn-clip-{}.mp4", std::process::id()));
        film(&s, &sound, 12.0, 13.0, &path, &|_| true).unwrap();
        let mut f = std::fs::File::open(&path).unwrap();
        let t = crate::mp4d::open(&mut f).expect("our own reader takes it");
        assert_eq!((t.width, t.height, t.samples.len()), (1080, 1080, 30));
        assert!(t.samples[0].sync && (t.samples[29].pts_ms - 966.7).abs() < 1.0);
        assert!(crate::mp4d::annexb(&mut f, &t, &t.samples[0]).is_some_and(|b| b.len() > 1000));
        assert!(film(&s, &sound, 12.0, 13.0, &path, &|p| p < 0.5).is_err());
        let _ = std::fs::remove_file(path);
    }

    /// `TARN_CLIP=song:from:out.mp4 cargo test … -- --ignored real_clip`
    #[test]
    #[ignore = "needs a song"]
    fn real_clip() {
        let v = std::env::var("TARN_CLIP").unwrap();
        let p: Vec<&str> = v.split(':').collect();
        let sound = tarn_lib::snip::sound(std::fs::read(p[0]).unwrap(), 10.0, 17.0).unwrap();
        let t = std::time::Instant::now();
        film(&stage(if p[1] == "square" { card::SQUARE } else { card::STORY }), &sound, 10.0, 17.0, Path::new(p[2]), &|_| true).unwrap();
        eprintln!("{:.1} s of sound, made in {:?}", sound.secs(), t.elapsed());
    }
}
