//! Karaoke score: listens to the microphone while karaoke with AI plays and
//! compares the tune with the singer's, whose voice `separate` has on its
//! own. An octave up or down counts the same, so anyone can sing anything.
//! Nothing is recorded: sound is turned into notes as it comes and dropped.
//!
//! The sound comes out of the speakers and back into the microphone late, by
//! an amount that differs for every computer (Bluetooth: a lot). So the score
//! is kept for several delays at once and the best one counts.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::stem::{Stem, PIECE};

/// Notes are looked at 50 times a second.
pub const STEP: f64 = 0.02;
const SR: usize = 16000;
const HOP: usize = 320;
const WIN: usize = 1024;
/// Delays tried, 30 ms apart.
const LAGS: usize = 27;
const LAG: f64 = 0.03;

// ---- pitch -------------------------------------------------------------------------

/// The note (MIDI number, with fractions) in `WIN` samples at 16 kHz, if
/// there is one: McLeod's normalized difference.
pub(crate) fn note(x: &[f32]) -> Option<f32> {
    const LO: usize = SR / 1000;
    const HI: usize = SR / 75;
    let x = x.get(..WIN)?;
    let mean = x.iter().sum::<f32>() / WIN as f32;
    let mut b = [0f32; WIN];
    for (o, v) in b.iter_mut().zip(x) {
        *o = v - mean;
    }
    let energy: f32 = b.iter().map(|v| v * v).sum();
    if energy / (WIN as f32) < 1e-6 {
        return None;
    }
    let mut n = [0f32; HI + 2];
    // Both ends of the sum lose samples as the lag grows.
    let mut m = 2.0 * energy;
    for lag in 1..HI + 2 {
        m -= b[WIN - lag] * b[WIN - lag] + b[lag - 1] * b[lag - 1];
        if lag >= LO - 1 {
            let r: f32 = b[..WIN - lag].iter().zip(&b[lag..]).map(|(p, q)| p * q).sum();
            n[lag] = 2.0 * r / m.max(1e-9);
        }
    }
    let peak = |k: usize| n[k] > n[k - 1] && n[k] >= n[k + 1] && n[k] > 0.0;
    let top = (LO..=HI).filter(|&k| peak(k)).map(|k| n[k]).fold(0f32, f32::max);
    if top < 0.72 {
        return None;
    }
    // The first peak nearly as high as the highest, or it lands an octave low.
    let k = (LO..=HI).find(|&k| peak(k) && n[k] > 0.88 * top)?;
    let (a, c, d) = (n[k - 1], n[k], n[k + 1]);
    let shift = 0.5 * (a - d) / (a - 2.0 * c + d).min(-1e-9);
    let hz = SR as f32 / (k as f32 + shift.clamp(-0.5, 0.5));
    Some(69.0 + 12.0 * (hz / 440.0).log2())
}

/// Distance between two notes in semitones, whatever the octave.
fn apart(a: f32, b: f32) -> f32 {
    let d = (a - b).rem_euclid(12.0);
    d.min(12.0 - d)
}

/// The song's tune, worked out piece by piece as the voice becomes ready.
struct Tune {
    stem: Arc<Stem>,
    have: Vec<bool>,
    /// Per `STEP`; NaN where nobody sings.
    notes: Vec<f32>,
}

impl Tune {
    fn new(stem: Arc<Stem>) -> Self {
        let n = (stem.frames as f64 / stem.rate as f64 / STEP) as usize + 1;
        Self { have: vec![false; stem.len()], notes: vec![f32::NAN; n], stem }
    }

    /// Do one more ready piece, the one at `secs` or after it first.
    fn work(&mut self, secs: f64) {
        let n = self.have.len();
        let from = ((secs * self.stem.rate as f64) as usize / PIECE).min(n);
        let Some(i) = (from..n).chain(0..from).find(|&i| !self.have[i] && self.stem.piece(i).is_some()) else { return };
        self.have[i] = true;
        let Some(p) = self.stem.piece(i) else { return };
        let mono: Vec<f32> = p.chunks_exact(2).map(|f| (f[0] as f32 + f[1] as f32) / 65536.0).collect();
        let x = crate::whisper::resample(&mono, self.stem.rate, SR as u32);
        let start = i as f64 * PIECE as f64 / self.stem.rate as f64;
        let mut got: Vec<(usize, f32)> = Vec::new();
        let mut k = 0;
        while k + WIN <= x.len() {
            let mid = start + (k + WIN / 2) as f64 / SR as f64;
            let v = &x[k..k + WIN];
            let loud = (v.iter().map(|v| v * v).sum::<f32>() / WIN as f32).sqrt();
            // Below this it is what the model left behind, not singing.
            let v = if loud > 0.012 { note(v) } else { None };
            got.push(((mid / STEP) as usize, v.unwrap_or(f32::NAN)));
            k += HOP;
        }
        // One odd frame out of five is a slip of the detector.
        for j in 0..got.len() {
            let around: Vec<f32> = got[j.saturating_sub(2)..(j + 3).min(got.len())].iter().map(|g| g.1).filter(|v| !v.is_nan()).collect();
            let v = got[j].1;
            let ok = !v.is_nan() && around.iter().filter(|a| (**a - v).abs() < 1.5).count() >= 3;
            if let Some(o) = self.notes.get_mut(got[j].0) {
                *o = if ok { v } else { f32::NAN };
            }
        }
    }

    fn at(&self, secs: f64) -> Option<f32> {
        if secs < 0.0 {
            return None;
        }
        self.notes.get((secs / STEP) as usize).copied().filter(|v| !v.is_nan())
    }
}

// ---- score -------------------------------------------------------------------------

/// Points so far, for every delay tried.
#[derive(Clone)]
struct Score {
    hit: [f64; LAGS],
    all: [f64; LAGS],
}

impl Default for Score {
    fn default() -> Self {
        Self { hit: [0.0; LAGS], all: [0.0; LAGS] }
    }
}

impl Score {
    /// One moment: what the microphone heard at song time `secs`.
    fn add(&mut self, tune: &Tune, secs: f64, sung: Option<f32>) {
        for i in 0..LAGS {
            let Some(want) = tune.at(secs - i as f64 * LAG) else { continue };
            self.all[i] += 1.0;
            self.hit[i] += match sung.map(|s| apart(s, want)) {
                Some(d) if d <= 1.0 => 1.0,
                Some(d) if d <= 2.0 => 0.5,
                _ => 0.0,
            };
        }
    }

    fn best(&self) -> usize {
        (0..LAGS).max_by(|a, b| self.share(*a).total_cmp(&self.share(*b))).unwrap_or(0)
    }

    fn share(&self, i: usize) -> f64 {
        self.hit[i] / self.all[i].max(1.0)
    }

    /// 0..=10000. Nobody lands on every frame: 85% of them is a perfect show.
    fn points(&self) -> u32 {
        ((self.share(self.best()) / 0.85).min(1.0) * 1000.0).round() as u32 * 10
    }
}

pub fn stars(points: u32) -> u32 {
    match points {
        0..=1499 => 0,
        1500..=3499 => 1,
        3500..=5499 => 2,
        5500..=7299 => 3,
        7300..=8799 => 4,
        _ => 5,
    }
}

// ---- session -----------------------------------------------------------------------

/// What the screen shows.
#[derive(Clone, Default)]
pub struct Live {
    pub on: bool,
    /// Loudness of the microphone, 0..=1.
    pub level: f32,
    pub points: u32,
    /// The tune from 2 s ago to 5 s ahead: (seconds from now, note).
    pub tune: Vec<(f32, f32)>,
    /// What was sung in the last 2 s, moved to the tune's octave.
    pub sung: Vec<(f32, f32, bool)>,
    /// The microphone couldn't be opened.
    pub error: Option<String>,
    /// The voice of this song isn't ready yet, so there is nothing to compare.
    pub waiting: bool,
}

/// How a song went.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Finished {
    pub id: String,
    pub points: u32,
    pub stars: u32,
    pub best: u32,
    pub record: bool,
}

static LIVE: Mutex<Option<Live>> = Mutex::new(None);
static BESTS: OnceLock<(PathBuf, Mutex<HashMap<String, u32>>)> = OnceLock::new();

pub fn live() -> Live {
    LIVE.lock().clone().unwrap_or_default()
}

pub fn init(data_dir: &Path) {
    let path = data_dir.join("karaoke-scores.json");
    let map = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let _ = BESTS.set((path, Mutex::new(map)));
}

fn record(id: &str, points: u32) -> (u32, bool) {
    let Some((path, map)) = BESTS.get() else { return (points, true) };
    let mut m = map.lock();
    let old = m.get(id).copied().unwrap_or(0);
    if points > old {
        m.insert(id.into(), points);
        if let Ok(b) = serde_json::to_vec(&*m) {
            let _ = std::fs::write(path, b);
        }
    }
    (points.max(old), points > old)
}

pub fn microphones() -> Vec<String> {
    use rodio::cpal::traits::{DeviceTrait, HostTrait};
    crate::output::quiet_alsa();
    let mut v: Vec<String> = rodio::cpal::default_host().input_devices().map(|d| d.filter_map(|d| d.name().ok()).collect()).unwrap_or_default();
    v.dedup();
    v
}

/// The microphone, turned into 16 kHz mono in `buf`.
pub(crate) struct Mic {
    _stream: rodio::cpal::Stream,
    pub buf: Arc<Mutex<VecDeque<f32>>>,
    pub rate: u32,
    pub broken: Arc<AtomicBool>,
}

pub(crate) fn open(name: Option<&str>) -> Result<Mic, String> {
    use rodio::cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use rodio::cpal::{FromSample, Sample, SampleFormat, SizedSample};
    crate::output::quiet_alsa();
    let host = rodio::cpal::default_host();
    let dev = name
        .and_then(|n| host.input_devices().ok()?.find(|d| d.name().ok().as_deref() == Some(n)))
        .or_else(|| host.default_input_device())
        .ok_or("No microphone found")?;
    let cfg = dev.default_input_config().map_err(|e| format!("Couldn't open the microphone ({e})"))?;
    let (rate, ch) = (cfg.sample_rate().0, cfg.channels().max(1) as usize);
    let buf = Arc::new(Mutex::new(VecDeque::new()));
    let broken = Arc::new(AtomicBool::new(false));

    fn build<T: SizedSample>(dev: &rodio::cpal::Device, cfg: &rodio::cpal::StreamConfig, ch: usize, buf: Arc<Mutex<VecDeque<f32>>>, broken: Arc<AtomicBool>) -> Result<rodio::cpal::Stream, rodio::cpal::BuildStreamError>
    where
        f32: FromSample<T>,
    {
        let cap = cfg.sample_rate.0 as usize * 2;
        dev.build_input_stream(
            cfg,
            move |d: &[T], _: &_| {
                let mut b = buf.lock();
                b.extend(d.chunks(ch).map(|f| f.iter().map(|s| f32::from_sample(*s)).sum::<f32>() / ch as f32));
                let extra = b.len().saturating_sub(cap);
                b.drain(..extra);
            },
            move |_| broken.store(true, Ordering::Relaxed),
            None,
        )
    }
    let c = cfg.config();
    let (b, k) = (buf.clone(), broken.clone());
    let stream = match cfg.sample_format() {
        SampleFormat::F32 => build::<f32>(&dev, &c, ch, b, k),
        SampleFormat::I16 => build::<i16>(&dev, &c, ch, b, k),
        SampleFormat::U16 => build::<u16>(&dev, &c, ch, b, k),
        SampleFormat::I32 => build::<i32>(&dev, &c, ch, b, k),
        SampleFormat::U8 => build::<u8>(&dev, &c, ch, b, k),
        f => return Err(format!("Couldn't open the microphone ({f})")),
    }
    .map_err(|e| format!("Couldn't open the microphone ({e})"))?;
    stream.play().map_err(|e| format!("Couldn't open the microphone ({e})"))?;
    Ok(Mic { _stream: stream, buf, rate, broken })
}

/// What the session needs to know about the player.
pub trait Stage: Send + 'static {
    /// The microphone to use while karaoke with AI and the score are on
    /// (inside: None = system default).
    fn wanted(&self) -> Option<Option<String>>;
    /// Song, its voice, position, length, and whether it is playing.
    fn now(&self) -> Option<(String, Option<Arc<Stem>>, f64, f64, bool)>;
}

static RUN: AtomicU64 = AtomicU64::new(0);

/// Watches the stage and keeps score. `done` hears how each song went.
pub fn follow(stage: impl Stage, done: impl Fn(Finished) + Send + 'static) {
    let run = RUN.fetch_add(1, Ordering::SeqCst) + 1;
    let _ = std::thread::Builder::new().name("singing".into()).spawn(move || {
        while RUN.load(Ordering::SeqCst) == run {
            match stage.wanted() {
                Some(mic) => session(&stage, mic, &done),
                None => std::thread::sleep(Duration::from_millis(400)),
            }
        }
    });
}

fn session(stage: &impl Stage, name: Option<String>, done: &dyn Fn(Finished)) {
    let show = |l: Option<Live>| *LIVE.lock() = l;
    let mic = match open(name.as_deref()) {
        Ok(m) => m,
        Err(e) => {
            show(Some(Live { on: true, error: Some(e), ..Default::default() }));
            // Try again now and then, in case it gets plugged in.
            for _ in 0..12 {
                if stage.wanted() != Some(name.clone()) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
            if stage.wanted().is_none() {
                show(None);
            }
            return;
        }
    };
    let mut song: Option<(String, Tune, Score, f64)> = None;
    let mut raw: Vec<f32> = Vec::new();
    let mut ear: VecDeque<f32> = VecDeque::new();
    // Steps left out keep the microphone's rate, whatever it is.
    let step = mic.rate as f64 / SR as f64;
    let mut quiet = 0.0f32;
    let mut heard: VecDeque<(f64, Option<f32>)> = VecDeque::new();
    let finish = |s: Option<(String, Tune, Score, f64)>, len: f64| {
        let Some((id, _, score, _)) = s else { return };
        let i = score.best();
        // Too little sung or heard to say anything.
        if score.all[i] * STEP < 20.0 || score.all[i] * STEP < len * 0.1 || score.hit[i] * STEP < 3.0 {
            return;
        }
        let points = score.points();
        let (best, record) = record(&id, points);
        done(Finished { stars: stars(points), id, points, best, record });
    };
    let mut len = 0.0;
    while stage.wanted() == Some(name.clone()) && !mic.broken.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(20));
        let now = stage.now();
        let fresh: Vec<f32> = mic.buf.lock().drain(..).collect();
        raw.extend(fresh);
        // Down to 16 kHz: averages of the samples in between, which is filter
        // enough for finding a note under 1 kHz.
        let n = (raw.len() as f64 / step) as usize;
        for k in 0..n {
            let (a, b) = ((k as f64 * step) as usize, (((k + 1) as f64 * step) as usize).max((k as f64 * step) as usize + 1));
            let s = &raw[a..b.min(raw.len())];
            ear.push_back(s.iter().sum::<f32>() / s.len().max(1) as f32);
        }
        raw.drain(..((n as f64 * step) as usize).min(raw.len()));

        let Some((id, stem, pos, dur, playing)) = now else { continue };
        if song.as_ref().is_some_and(|s| s.0 != id) {
            finish(song.take(), len);
            heard.clear();
        }
        len = dur;
        if song.is_none() {
            if let Some(st) = stem {
                song = Some((id.clone(), Tune::new(st), Score::default(), pos));
            }
        }
        let mut level = 0f32;
        let mut frames: Vec<Option<f32>> = Vec::new();
        while ear.len() >= WIN {
            let w: Vec<f32> = ear.iter().take(WIN).copied().collect();
            ear.drain(..HOP);
            let loud = (w.iter().map(|v| v * v).sum::<f32>() / WIN as f32).sqrt();
            level = level.max(loud);
            // The room (and the music from the speakers) sets the bar: it
            // falls at once and rises slowly.
            quiet = if loud < quiet || quiet == 0.0 { loud } else { quiet + (loud - quiet) * 0.002 };
            frames.push(if loud > (quiet * 1.8).max(0.004) { note(&w) } else { None });
        }
        // Over and back at the start (on repeat, or nothing after it).
        if song.as_ref().is_some_and(|s| pos < 8.0 && s.3 > (dur * 0.9).max(pos + 5.0)) {
            finish(song.take(), dur);
            heard.clear();
            continue;
        }
        let Some((_, tune, score, last)) = song.as_mut() else {
            show(Some(Live { on: true, level: (level * 6.0).min(1.0), waiting: true, ..Default::default() }));
            continue;
        };
        tune.work(pos);
        // Went back to the start before the end: a new try.
        if pos + 5.0 < *last && pos < 8.0 {
            *score = Score::default();
            heard.clear();
        }
        *last = pos;
        if playing {
            let count = frames.len();
            for (k, f) in frames.into_iter().enumerate() {
                // The newest one ends now; its middle was half a window ago.
                let t = pos - (count - 1 - k) as f64 * STEP - WIN as f64 / 2.0 / SR as f64;
                score.add(tune, t, f);
                heard.push_back((t, f));
            }
        }
        let lag = score.best() as f64 * LAG;
        while heard.front().is_some_and(|h| h.0 < pos - 3.0 || h.0 > pos + 1.0) {
            heard.pop_front();
        }
        let first = ((pos - 2.0).max(0.0) / STEP) as usize;
        let window: Vec<(f32, f32)> = (first..(first + 350).min(tune.notes.len()))
            .filter(|&k| !tune.notes[k].is_nan())
            .map(|k| ((k as f64 * STEP - pos) as f32, tune.notes[k]))
            .collect();
        // Without a note to follow, stay near the last one.
        let mut near = window.first().map(|w| w.1).unwrap_or(60.0);
        let sung = heard
            .iter()
            .filter_map(|&(t, f)| {
                let f = f?;
                let want = tune.at(t - lag);
                near = want.unwrap_or(near);
                let up = ((near - f) / 12.0).round() * 12.0;
                Some(((t - lag - pos) as f32, f + up, want.is_some_and(|w| apart(f, w) <= 1.0)))
            })
            .collect();
        let waiting = window.is_empty() && !tune.stem.complete() && tune.stem.ahead(pos) < 1.0;
        show(Some(Live { on: true, level: (level * 6.0).min(1.0), points: score.points(), tune: window, sung, error: None, waiting }));
    }
    // Turned off near the end still counts.
    if song.as_ref().is_some_and(|s| len > 0.0 && s.3 > len * 0.6) {
        finish(song.take(), len);
    }
    show(None);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f32, secs: f32, sr: f32) -> Vec<f32> {
        (0..(secs * sr) as usize).map(|i| (1..6).map(|h| (i as f32 / sr * hz * h as f32 * std::f32::consts::TAU).sin() / h as f32).sum::<f32>() * 0.2).collect()
    }

    #[test]
    fn notes_are_heard_right() {
        for (hz, midi) in [(110.0, 45.0), (220.0, 57.0), (440.0, 69.0), (659.26, 76.0)] {
            let n = note(&tone(hz, 0.1, 16000.0)).unwrap();
            assert!((n - midi).abs() < 0.2, "{hz}: {n}");
        }
        let mut seed = 1u32;
        let noise: Vec<f32> = (0..WIN)
            .map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                (seed >> 16) as f32 / 65536.0 - 0.5
            })
            .collect();
        assert_eq!(note(&noise), None);
        assert_eq!(note(&[0.0; WIN]), None);
    }

    fn tune() -> Tune {
        // Half-second notes with pauses, 5 s of song and some.
        let mut pcm = Vec::new();
        for hz in [220.0, 246.9, 261.6, 293.7, 329.6, 261.6, 220.0, 196.0] {
            pcm.extend(tone(hz, 0.45, 44100.0));
            pcm.extend(vec![0.0; 6615]);
        }
        let frames = pcm.len();
        let st = Stem::new("t", 44100, frames);
        for i in 0..st.len() {
            st.put(i, pcm[i * PIECE..((i + 1) * PIECE).min(frames)].iter().flat_map(|v| [(v * 30000.0) as i16; 2]).collect());
        }
        let mut t = Tune::new(Arc::new(st));
        while t.have.iter().any(|h| !h) {
            t.work(0.0);
        }
        t
    }

    #[test]
    fn singing_along_late_and_an_octave_down_is_perfect() {
        let t = tune();
        let (mut good, mut flat, mut silent) = (Score::default(), Score::default(), Score::default());
        for k in 0..230 {
            let at = k as f64 * STEP;
            // 210 ms late, an octave lower.
            good.add(&t, at, t.at(at - 0.21).map(|n| n - 12.0));
            flat.add(&t, at, Some(54.5));
            silent.add(&t, at, None);
        }
        assert_eq!(good.best(), 7);
        assert!(good.points() > 9500, "{}", good.points());
        assert_eq!(stars(good.points()), 5);
        assert!(flat.points() < 4000, "{}", flat.points());
        assert_eq!(silent.points(), 0);
    }
}
