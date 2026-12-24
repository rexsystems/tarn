//! Per-track audio analysis, cached on disk: integrated loudness (for
//! volume normalization), peak, leading/trailing silence, and beat grids
//! for the start and end of the track (for BPM matching).
//!
//! Analysis runs on a background thread over complete audio bodies
//! (prefetched or fully downloaded), so a track is usually measured before
//! it starts playing. Results are keyed by video id.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::decode::GrowingBody;
use crate::transition::{analyze, Biquad, EnvBuilder, FrameRes, MIN_CONFIDENCE, SILENCE};

/// Bumped when the measurement changes so stale entries are recomputed.
const VERSION: u32 = 2;
/// Bars in the stored waveform overview.
pub const WAVE_BINS: usize = 240;
/// Waveform resolution while decoding, in blocks per second.
const WAVE_RATE: u32 = 20;
/// Entries kept on disk before the oldest are dropped.
const MAX_ENTRIES: usize = 4000;
/// Seconds analysed at each end of the track for the beat grids.
const GRID_SECS: f32 = 20.0;

/// A beat grid in track time.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Grid {
    pub bpm: f64,
    /// Time of one beat, in seconds from the start of the track.
    pub phase_s: f64,
    pub confidence: f64,
}

impl Grid {
    pub fn period_s(&self) -> f64 {
        60.0 / self.bpm.max(1.0)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TrackAnalysis {
    #[serde(default)]
    pub v: u32,
    /// Integrated loudness, LUFS (ITU-R BS.1770 style, gated).
    pub lufs: f32,
    /// Sample peak, 0..=1.
    pub peak: f32,
    pub duration_s: f32,
    /// Seconds of silence before the music starts.
    pub lead_silence_s: f32,
    /// Time the music ends (trailing silence starts), in seconds.
    pub music_end_s: f32,
    pub head: Option<Grid>,
    pub tail: Option<Grid>,
    /// Unix seconds when measured (oldest entries are evicted first).
    #[serde(default)]
    pub at: u64,
    /// RMS-envelope overview for the seek bar: `WAVE_BINS` values 0..=255,
    /// scaled to the loudest bin.
    #[serde(default)]
    pub wave: Vec<u8>,
    /// Musical key (None = atonal / not enough material).
    #[serde(default)]
    pub key: Option<crate::key::Key>,
}

impl TrackAnalysis {
    /// Best tempo estimate for the whole track: the more confident of the
    /// intro / outro grids. None when neither has a usable beat.
    pub fn bpm(&self) -> Option<f64> {
        [self.head, self.tail]
            .into_iter()
            .flatten()
            .filter(|g| g.bpm.is_finite() && g.bpm > 0.0 && g.confidence > 0.0)
            .max_by(|a, b| a.confidence.total_cmp(&b.confidence))
            .map(|g| g.bpm)
    }

    /// The tempo one would walk or run to. Where the intro and the outro don't
    /// agree, one of them was usually heard a third or a half off: the one
    /// that people step to is taken.
    #[cfg(feature = "native")]
    pub fn step_bpm(&self) -> Option<f64> {
        let usual = |b: f64| (84.0..=186.0).contains(&b);
        match (self.head, self.tail) {
            (Some(a), Some(b)) if a.confidence > 0.0 && b.confidence > 0.0 && (a.bpm / b.bpm - 1.0).abs() > 0.04 && usual(a.bpm) != usual(b.bpm) => Some(if usual(a.bpm) { a.bpm } else { b.bpm }),
            _ => self.bpm(),
        }
    }

    /// Linear gain that brings this track to `target_lufs`, limited so the
    /// peak stays under -1 dBFS and the change within -12..+6 dB.
    pub fn gain_for(&self, target_lufs: f32) -> f32 {
        let mut db = (target_lufs - self.lufs).clamp(-12.0, 6.0);
        if self.peak > 0.0 {
            let headroom = -1.0 - 20.0 * self.peak.log10();
            db = db.min(headroom.max(0.0));
        }
        10f32.powf(db / 20.0)
    }
}

type DoneFn = Box<dyn Fn(&str, &TrackAnalysis) + Send + Sync>;

pub struct Analyzer {
    path: PathBuf,
    db: Mutex<HashMap<String, TrackAnalysis>>,
    pending: Mutex<HashSet<String>>,
    tx: std::sync::mpsc::Sender<(String, Arc<GrowingBody>)>,
    on_done: Mutex<Option<DoneFn>>,
    dirty: Mutex<Option<Instant>>,
}

impl Analyzer {
    pub fn open(dir: &std::path::Path) -> Arc<Self> {
        let path = dir.join("analysis.json");
        let db: HashMap<String, TrackAnalysis> = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let (tx, rx) = std::sync::mpsc::channel::<(String, Arc<GrowingBody>)>();
        let me = Arc::new(Self {
            path,
            db: Mutex::new(db.into_iter().filter(|(_, a)| a.v == VERSION).collect()),
            pending: Mutex::new(HashSet::new()),
            tx,
            on_done: Mutex::new(None),
            dirty: Mutex::new(None),
        });
        let weak = Arc::downgrade(&me);
        let _ = std::thread::Builder::new()
            .name("tarn-analysis".into())
            .spawn(move || {
                loop {
                    match rx.recv_timeout(Duration::from_secs(6)) {
                        Ok((id, body)) => {
                            let Some(me) = weak.upgrade() else { break };
                            me.run_one(&id, body);
                            me.flush_if_due(false);
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                            let Some(me) = weak.upgrade() else { break };
                            me.flush_if_due(false);
                        }
                        Err(_) => break,
                    }
                }
            });
        me
    }

    pub fn on_done(&self, f: DoneFn) {
        *self.on_done.lock() = Some(f);
    }

    pub fn get(&self, id: &str) -> Option<TrackAnalysis> {
        if id.is_empty() {
            return None;
        }
        self.db.lock().get(id).cloned()
    }

    /// Tempo of every cached track among `ids` (others are left out).
    pub fn bpms(&self, ids: &[String]) -> HashMap<String, f64> {
        let db = self.db.lock();
        ids.iter()
            .filter_map(|id| db.get(id).and_then(|a| a.bpm()).map(|b| (id.clone(), b)))
            .collect()
    }

    /// The same, as steps would count it.
    #[cfg(feature = "native")]
    pub fn step_bpms(&self, ids: &[String]) -> HashMap<String, f64> {
        let db = self.db.lock();
        ids.iter().filter_map(|id| db.get(id).and_then(|a| a.step_bpm()).map(|b| (id.clone(), b))).collect()
    }

    pub fn has(&self, id: &str) -> bool {
        self.db.lock().contains_key(id)
    }

    pub fn len(&self) -> usize {
        self.db.lock().len()
    }

    pub fn clear(&self) {
        self.db.lock().clear();
        let _ = std::fs::remove_file(&self.path);
    }

    /// True while `id` is queued or being measured.
    pub fn busy(&self, id: &str) -> bool {
        self.pending.lock().contains(id)
    }

    /// Queue a body for analysis (no-op if cached or already queued).
    pub fn enqueue(&self, id: &str, body: Arc<GrowingBody>) {
        if id.is_empty() || self.has(id) {
            return;
        }
        if !self.pending.lock().insert(id.to_string()) {
            return;
        }
        let _ = self.tx.send((id.to_string(), body));
    }

    fn run_one(&self, id: &str, body: Arc<GrowingBody>) {
        // Wait for the full download (prefetches are usually done already).
        let t0 = Instant::now();
        while !body.is_complete() {
            // Give up on failed or abandoned downloads (only we hold it).
            if body.error().is_some()
                || Arc::strong_count(&body) == 1
                || t0.elapsed() > Duration::from_secs(600)
            {
                self.pending.lock().remove(id);
                return;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        let started = Instant::now();
        let res = measure_body(body);
        self.pending.lock().remove(id);
        match res {
            Some(mut a) => {
                a.at = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                crate::diag::log(format!(
                    "analysis: {id} {:.1} LUFS peak {:.2} head {:?} tail {:?} key {} ({} ms)",
                    a.lufs,
                    a.peak,
                    a.head.map(|g| (g.bpm * 10.0).round() / 10.0),
                    a.tail.map(|g| (g.bpm * 10.0).round() / 10.0),
                    a.key
                        .map(|k| format!("{} ({})", k.camelot_str(), k.name()))
                        .unwrap_or_else(|| "-".into()),
                    started.elapsed().as_millis()
                ));
                self.insert(id, a.clone());
                if let Some(f) = self.on_done.lock().as_ref() {
                    f(id, &a);
                }
            }
            None => eprintln!("analysis: {id} could not be measured"),
        }
    }

    fn insert(&self, id: &str, a: TrackAnalysis) {
        let mut db = self.db.lock();
        db.insert(id.to_string(), a);
        if db.len() > MAX_ENTRIES {
            let mut ages: Vec<(u64, String)> = db.iter().map(|(k, v)| (v.at, k.clone())).collect();
            ages.sort();
            for (_, k) in ages.into_iter().take(db.len() - MAX_ENTRIES) {
                db.remove(&k);
            }
        }
        drop(db);
        let mut d = self.dirty.lock();
        if d.is_none() {
            *d = Some(Instant::now());
        }
    }

    /// Write the cache if it changed and a few seconds passed (or `force`).
    pub fn flush_if_due(&self, force: bool) {
        let due = match *self.dirty.lock() {
            Some(t) => force || t.elapsed() > Duration::from_secs(5),
            None => false,
        };
        if !due && !force {
            return;
        }
        if self.dirty.lock().is_none() {
            return;
        }
        let bytes = serde_json::to_vec(&*self.db.lock()).unwrap_or_default();
        let tmp = self.path.with_extension("json.tmp");
        if std::fs::write(&tmp, bytes).is_ok() && std::fs::rename(&tmp, &self.path).is_ok() {
            *self.dirty.lock() = None;
        }
    }
}

/// Gated loudness meter with an approximate K-weighting filter.
pub struct Loudness {
    pre: Vec<Biquad>,
    hp: Vec<Biquad>,
    block: usize,
    n: usize,
    acc: f64,
    blocks: Vec<f64>,
    pub peak: f32,
}

impl Loudness {
    pub fn new(sr: u32, ch: usize) -> Self {
        let sr_f = sr.max(1) as f32;
        let mut pre = vec![Biquad::default(); ch];
        let mut hp = vec![Biquad::default(); ch];
        for f in pre.iter_mut() {
            f.set_high_shelf(1681.0, 4.0, sr_f);
        }
        for f in hp.iter_mut() {
            f.set_highpass(38.0, sr_f);
        }
        Self {
            pre,
            hp,
            // 400 ms blocks (non-overlapping is close enough for gating).
            block: (sr as usize * 2 / 5).max(1),
            n: 0,
            acc: 0.0,
            blocks: Vec::new(),
            peak: 0.0,
        }
    }

    pub fn push_frame(&mut self, frame: &[i16]) {
        let mut ms = 0f64;
        for (c, &v) in frame.iter().enumerate().take(self.pre.len()) {
            let x = v as f32 / 32768.0;
            self.peak = self.peak.max(x.abs());
            let y = self.hp[c].process(self.pre[c].process(x));
            ms += (y as f64) * (y as f64);
        }
        self.acc += ms;
        self.n += 1;
        if self.n >= self.block {
            self.blocks.push(self.acc / self.n as f64);
            self.acc = 0.0;
            self.n = 0;
        }
    }

    /// Integrated loudness in LUFS, or None for silence.
    pub fn lufs(&self) -> Option<f32> {
        let to_lufs = |ms: f64| -0.691 + 10.0 * ms.max(1e-12).log10();
        let abs: Vec<f64> = self
            .blocks
            .iter()
            .copied()
            .filter(|&m| to_lufs(m) > -70.0)
            .collect();
        if abs.is_empty() {
            return None;
        }
        let mean = abs.iter().sum::<f64>() / abs.len() as f64;
        let rel = to_lufs(mean) - 10.0;
        let gated: Vec<f64> = abs.into_iter().filter(|&m| to_lufs(m) > rel).collect();
        if gated.is_empty() {
            return None;
        }
        Some(to_lufs(gated.iter().sum::<f64>() / gated.len() as f64) as f32)
    }
}

/// Decode a complete body and measure it.
pub fn measure_body(body: Arc<GrowingBody>) -> Option<TrackAnalysis> {
    use rodio::Source;
    let mut src = crate::decode::open(body, 0.0).ok()?;
    let sr = src.sample_rate().max(1);
    let ch = src.channels().max(1) as usize;
    let mut f = vec![0i16; ch];
    let mut meter = Loudness::new(sr, ch);
    let mut head = EnvBuilder::new(sr, GRID_SECS);
    let mut tail = EnvBuilder::new(sr, GRID_SECS);
    let head_frames = (GRID_SECS * sr as f32) as u64;
    let mut frames = 0u64;
    let mut first_sound: Option<u64> = None;
    let mut last_sound = 0u64;
    let block = (sr / WAVE_RATE).max(1) as u64;
    let mut blocks: Vec<u16> = Vec::new();
    let mut block_sq = 0f64;
    let mut keys = crate::key::KeyDetector::new(sr);
    while let FrameRes::Ok = crate::mix::pull_raw(&mut src, &mut f) {
        meter.push_frame(&f);
        keys.push_frame(&f);
        let peak = f.iter().map(|&v| (v as i32).abs()).max().unwrap_or(0);
        block_sq += (peak as f64) * (peak as f64);
        if (frames + 1).is_multiple_of(block) {
            blocks.push((block_sq / block as f64).sqrt().min(u16::MAX as f64) as u16);
            block_sq = 0.0;
        }
        if peak >= SILENCE {
            first_sound.get_or_insert(frames);
            last_sound = frames;
        }
        if frames < head_frames {
            head.push_frame(&f);
        }
        tail.push_frame(&f);
        frames += 1;
    }
    if frames < sr as u64 {
        return None;
    }
    let sr_f = sr as f64;
    let grid = |e: &EnvBuilder| -> Option<Grid> {
        let full: Vec<f32> = e.full.iter().copied().collect();
        let low: Vec<f32> = e.low.iter().copied().collect();
        let b = analyze(&full, &low, sr)?;
        (b.confidence >= MIN_CONFIDENCE).then(|| Grid {
            bpm: b.bpm,
            phase_s: (e.window_start() as f64 + b.phase) / sr_f,
            confidence: b.confidence,
        })
    };
    Some(TrackAnalysis {
        v: VERSION,
        lufs: meter.lufs().unwrap_or(-70.0),
        peak: meter.peak,
        duration_s: (frames as f64 / sr_f) as f32,
        lead_silence_s: (first_sound.unwrap_or(0) as f64 / sr_f) as f32,
        music_end_s: ((last_sound + 1) as f64 / sr_f) as f32,
        head: grid(&head),
        tail: grid(&tail),
        at: 0,
        wave: overview(&blocks, WAVE_BINS),
        key: keys.finish(),
    })
}

/// Downsample per-block levels to `bins` bars scaled to 0..=255 (mean of
/// each bin's blocks, relative to the loudest bin, slightly expanded so
/// verses and drops read apart on compressed masters).
pub fn overview(blocks: &[u16], bins: usize) -> Vec<u8> {
    if blocks.is_empty() || bins == 0 {
        return Vec::new();
    }
    let raw: Vec<f32> = (0..bins)
        .map(|i| {
            let a = i * blocks.len() / bins;
            let b = ((i + 1) * blocks.len() / bins).max(a + 1).min(blocks.len());
            let s = &blocks[a.min(blocks.len() - 1)..b];
            s.iter().map(|&v| v as f32).sum::<f32>() / s.len() as f32
        })
        .collect();
    let top = raw.iter().copied().fold(0.0f32, f32::max);
    if top <= 0.0 {
        return vec![0; bins];
    }
    raw.iter()
        .map(|v| ((v / top).powf(1.6) * 255.0).round() as u8)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(sr: u32, secs: f32, amp: f32) -> Vec<i16> {
        (0..(sr as f32 * secs) as usize)
            .map(|i| {
                ((2.0 * std::f32::consts::PI * 1000.0 * i as f32 / sr as f32).sin() * amp * 32767.0)
                    as i16
            })
            .collect()
    }

    fn meter_of(s: &[i16], sr: u32) -> Loudness {
        let mut m = Loudness::new(sr, 2);
        for &v in s {
            m.push_frame(&[v, v]);
        }
        m
    }

    #[test]
    fn loudness_tracks_level() {
        let sr = 48000;
        let loud = meter_of(&sine(sr, 4.0, 0.5), sr).lufs().unwrap();
        let quiet = meter_of(&sine(sr, 4.0, 0.05), sr).lufs().unwrap();
        // 20 dB amplitude difference → ~20 LU.
        assert!((loud - quiet - 20.0).abs() < 0.5, "{loud} vs {quiet}");
        // A 1 kHz stereo sine at -6 dBFS is about -6 LUFS with K-weighting
        // (+0.7 dB shelf at 1 kHz, +3 dB for two channels, -3 dB sine RMS).
        assert!(loud > -9.0 && loud < -3.0, "{loud}");
    }

    #[test]
    fn overview_scales_and_resamples() {
        let blocks: Vec<u16> = (0..1000).map(|i| if i < 500 { 1000 } else { 4000 }).collect();
        let w = overview(&blocks, 10);
        assert_eq!(w.len(), 10);
        assert_eq!(w[9], 255);
        assert!(w[0] > 0 && w[0] < 255);
        assert!(w[..5].iter().all(|&v| v == w[0]));
        // Fewer blocks than bins still fills every bar.
        assert_eq!(overview(&[10, 20], 6).len(), 6);
        assert!(overview(&[], 6).is_empty());
        assert_eq!(overview(&[0, 0], 3), vec![0, 0, 0]);
    }

    #[test]
    fn bpm_prefers_confident_grid() {
        let g = |bpm, confidence| Some(Grid { bpm, phase_s: 0.0, confidence });
        let mut a = TrackAnalysis {
            v: 0, lufs: -14.0, peak: 1.0, duration_s: 200.0, lead_silence_s: 0.0,
            music_end_s: 200.0, head: g(120.0, 0.3), tail: g(128.0, 0.8), at: 0,
            wave: Vec::new(), key: None,
        };
        assert_eq!(a.bpm(), Some(128.0));
        a.tail = None;
        assert_eq!(a.bpm(), Some(120.0));
        a.head = g(0.0, 0.9);
        assert_eq!(a.bpm(), None);
    }

    #[test]
    fn silence_has_no_loudness() {
        assert!(meter_of(&vec![0i16; 48000 * 2], 48000).lufs().is_none());
    }

    #[test]
    fn gain_is_limited_by_peak_and_range() {
        let a = TrackAnalysis {
            v: VERSION,
            lufs: -20.0,
            peak: 0.5,
            duration_s: 100.0,
            lead_silence_s: 0.0,
            music_end_s: 100.0,
            head: None,
            tail: None,
            at: 0,
            wave: Vec::new(),
            key: None,
        };
        // Wants +6 dB, but the peak (−6 dBFS) only allows +5 dB.
        let g = a.gain_for(-14.0);
        assert!(
            (20.0 * g.log10() - 5.02).abs() < 0.05,
            "{}",
            20.0 * g.log10()
        );
        let loud = TrackAnalysis {
            lufs: -5.0,
            peak: 1.0,
            ..a.clone()
        };
        assert!((20.0 * loud.gain_for(-14.0).log10() + 9.0).abs() < 0.01);
        let very = TrackAnalysis { lufs: 10.0, ..loud };
        assert!((20.0 * very.gain_for(-14.0).log10() + 12.0).abs() < 0.01);
    }

    #[test]
    fn cache_round_trips_and_drops_old_versions() {
        let dir = std::env::temp_dir().join(format!("tarn-analysis-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = TrackAnalysis {
            v: VERSION,
            lufs: -9.5,
            peak: 0.9,
            duration_s: 200.0,
            lead_silence_s: 0.2,
            music_end_s: 198.0,
            head: Some(Grid {
                bpm: 124.0,
                phase_s: 0.25,
                confidence: 3.0,
            }),
            tail: None,
            at: 1,
            wave: vec![0, 128, 255],
            key: None,
        };
        {
            let an = Analyzer::open(&dir);
            an.insert("abc", a.clone());
            an.insert("old", TrackAnalysis { v: 0, ..a.clone() });
            an.flush_if_due(true);
        }
        let an = Analyzer::open(&dir);
        assert_eq!(an.get("abc"), Some(a));
        assert!(an.get("old").is_none());
        an.clear();
        assert_eq!(an.len(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
