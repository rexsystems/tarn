//! What a mashup has to know about a song: where every beat falls, which one
//! starts the bar, the harmony over each, where it is sung, and how far from
//! concert pitch it was made.

use std::sync::Arc;

use realfft::num_complex::Complex32;
use realfft::{RealFftPlanner, RealToComplex};

pub struct Heard {
    pub secs: f64,
    /// Seconds. They cover the whole song, silence included.
    pub beats: Vec<f64>,
    /// Which of the first four starts a bar.
    pub bar: usize,
    /// Harmony over each beat: mean 0, length 1 (or all 0 where there is none).
    pub chroma: Vec<[f32; 12]>,
    /// Loudness of the voice over each beat (RMS, 0..=1).
    pub voice: Vec<f32>,
    /// Loudness of the voice where it is sung.
    pub sung: f32,
    /// Semitones above concert pitch, -0.5..0.5.
    pub tuning: f32,
}

impl Heard {
    pub fn bpm(&self) -> f64 {
        let n = self.beats.len();
        if n < 2 {
            return 0.0;
        }
        60.0 * (n - 1) as f64 / (self.beats[n - 1] - self.beats[0]).max(1e-6)
    }

    /// The voice counts over this beat.
    pub fn sings(&self, beat: usize) -> bool {
        self.sung > 0.0 && self.voice.get(beat).is_some_and(|v| *v > self.sung * 0.3)
    }
}

const N: usize = 2048;
const HOP: usize = 512;
const LONG: usize = 8192;

/// `mix` and `voice` are the same song, interleaved stereo. With `music`, the
/// harmony is that of the song without its voice.
pub fn hear(rate: u32, mix: &[i16], voice: &[i16], music: bool) -> Result<Heard, String> {
    let frames = mix.len() / 2;
    let secs = frames as f64 / rate as f64;
    if secs < 20.0 {
        return Err("This song is too short".into());
    }
    let mono: Vec<f32> = mix.chunks_exact(2).map(|f| (f[0] as f32 + f[1] as f32) / 65536.0).collect();
    let (onset, low) = onsets(&mono, rate);
    let per_sec = rate as f64 / HOP as f64;
    let period = tempo(&onset, per_sec).ok_or("Couldn't find the beat of this song")?;
    let at = |frame: f64| (frame * HOP as f64 + N as f64 / 2.0) / rate as f64;
    let beats = steady(&track(&onset, period), period);
    let beats = cover_all(beats.iter().map(|b| at(*b)).collect(), secs);
    if beats.len() < 32 {
        return Err("Couldn't find the beat of this song".into());
    }
    let harmony: Vec<f32> = if music {
        mono.iter().enumerate().map(|(i, m)| m - voice.get(i * 2..i * 2 + 2).map_or(0.0, |v| (v[0] as f32 + v[1] as f32) / 65536.0)).collect()
    } else {
        mono
    };
    let (chroma, tuning) = harmonies(&harmony, rate, &beats);
    let span = |i: usize| {
        let a = (beats[i] * rate as f64) as usize;
        let b = beats.get(i + 1).map_or(frames, |t| (*t * rate as f64) as usize);
        (a.min(frames), b.min(frames))
    };
    let loud: Vec<f32> = (0..beats.len())
        .map(|i| {
            let (a, b) = span(i);
            rms(voice.get(a * 2..b * 2).unwrap_or(&[]))
        })
        .collect();
    let bar = downbeat(&beats, &low, &chroma, |t| ((t * rate as f64 - N as f64 / 2.0) / HOP as f64).round());
    Ok(Heard { secs, bar, chroma: chroma.into_iter().map(level).collect(), sung: sung(&loud), voice: loud, beats, tuning })
}

fn rms(s: &[i16]) -> f32 {
    if s.is_empty() {
        return 0.0;
    }
    let e: f64 = s.iter().map(|v| (*v as f64 / 32768.0).powi(2)).sum();
    (e / s.len() as f64).sqrt() as f32
}

/// The loudness of the louder part of the beats that are sung at all.
fn sung(loud: &[f32]) -> f32 {
    let mut v: Vec<f32> = loud.iter().copied().filter(|x| *x > 0.004).collect();
    if v.len() < 8 {
        return 0.0;
    }
    v.sort_by(f32::total_cmp);
    v[v.len() * 7 / 10]
}

fn hann(n: usize) -> Vec<f32> {
    (0..n).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / n as f32).cos()).collect()
}

struct Spectra {
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    x: Vec<f32>,
    out: Vec<Complex32>,
}

impl Spectra {
    fn new(n: usize) -> Self {
        let fft = RealFftPlanner::new().plan_fft_forward(n);
        Self { out: fft.make_output_vec(), x: vec![0.0; n], window: hann(n), fft }
    }

    fn at(&mut self, s: &[f32], from: usize) -> &[Complex32] {
        for (i, x) in self.x.iter_mut().enumerate() {
            *x = s.get(from + i).copied().unwrap_or(0.0) * self.window[i];
        }
        let _ = self.fft.process(&mut self.x, &mut self.out);
        &self.out
    }
}

/// How much starts at each moment, over the whole spectrum and in the bass.
fn onsets(mono: &[f32], rate: u32) -> (Vec<f32>, Vec<f32>) {
    let hz = rate as f32 / N as f32;
    let mel = |f: f32| 2595.0 * (1.0 + f / 700.0).log10();
    let (lo, hi) = (mel(30.0), mel(11_000.0));
    const BANDS: usize = 40;
    // The band each bin belongs to.
    let band: Vec<Option<usize>> = (0..=N / 2)
        .map(|k| {
            let m = (mel(k as f32 * hz) - lo) / (hi - lo);
            (0.0..1.0).contains(&m).then(|| (m * BANDS as f32) as usize)
        })
        .collect();
    let mut sp = Spectra::new(N);
    let n = (mono.len().saturating_sub(N)) / HOP + 1;
    let mut past: [[f32; BANDS]; 2] = [[0.0; BANDS]; 2];
    let (mut all, mut low) = (Vec::with_capacity(n), Vec::with_capacity(n));
    for t in 0..n {
        let mut e = [0.0f32; BANDS];
        for (k, c) in sp.at(mono, t * HOP).iter().enumerate() {
            if let Some(b) = band[k] {
                e[b] += c.norm();
            }
        }
        for v in &mut e {
            *v = (1.0 + 20.0 * *v).ln();
        }
        let rise = |b: usize| (e[b] - past[0][b]).max(0.0);
        // Bands under ~150 Hz.
        let deep = ((mel(150.0) - lo) / (hi - lo) * BANDS as f32).ceil() as usize;
        all.push((0..BANDS).map(rise).sum::<f32>());
        low.push((0..deep.max(1)).map(rise).sum::<f32>());
        past = [past[1], e];
    }
    // Against what is around it, so that quiet verses count like choruses.
    let flat = |x: Vec<f32>| {
        let w = (rate as usize / HOP) * 2;
        let mut sums = vec![0.0f64];
        for v in &x {
            sums.push(sums[sums.len() - 1] + *v as f64);
        }
        let out: Vec<f32> = (0..x.len())
            .map(|i| {
                let (a, b) = (i.saturating_sub(w), (i + w).min(x.len()));
                (x[i] - ((sums[b] - sums[a]) / (b - a).max(1) as f64) as f32).max(0.0)
            })
            .collect();
        let sd = (out.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / out.len().max(1) as f64).sqrt().max(1e-9) as f32;
        out.into_iter().map(|v| (v / sd).min(6.0)).collect::<Vec<f32>>()
    };
    (flat(all), flat(low))
}

/// Frames per beat of the whole song.
fn tempo(onset: &[f32], per_sec: f64) -> Option<f64> {
    let top = (per_sec * 60.0 / 50.0) as usize * 4;
    if onset.len() < top * 2 {
        return None;
    }
    let ac: Vec<f64> = (0..=top).map(|lag| onset[lag..].iter().zip(onset).map(|(a, b)| (*a * *b) as f64).sum::<f64>() / (onset.len() - lag) as f64).collect();
    if ac[0] <= 0.0 {
        return None;
    }
    let near = |x: f64| {
        let i = x.floor() as usize;
        let f = x - i as f64;
        ac.get(i).copied().unwrap_or(0.0) * (1.0 - f) + ac.get(i + 1).copied().unwrap_or(0.0) * f
    };
    let mut best = (0.0, 0.0);
    let mut lag = per_sec * 60.0 / 190.0;
    while lag < per_sec * 60.0 / 60.0 {
        let bpm = per_sec * 60.0 / lag;
        // Most songs are felt around 115; bars repeat better than beats.
        let felt = (-0.5 * ((bpm / 115.0).log2() / 0.8).powi(2)).exp();
        let s = felt * (near(lag) + 0.7 * near(lag * 2.0) + 0.7 * near(lag * 4.0) + 0.2 * near(lag * 3.0));
        if s > best.0 {
            best = (s, lag);
        }
        lag += 0.05;
    }
    (best.0 > ac[0] * 0.05).then_some(best.1)
}

/// The best run of beats about `period` frames apart (dynamic programming).
fn track(onset: &[f32], period: f64) -> Vec<f64> {
    const TIGHT: f64 = 120.0;
    let (near, far) = ((period * 0.6).round() as usize, (period * 1.6).round() as usize);
    let cost: Vec<f64> = (near..=far).map(|d| -TIGHT * (d as f64 / period).ln().powi(2)).collect();
    let mut score = vec![0.0f64; onset.len()];
    let mut from = vec![usize::MAX; onset.len()];
    for t in 0..onset.len() {
        let mut best = (0.0, usize::MAX);
        for d in near..=far.min(t) {
            let s = score[t - d] + cost[d - near];
            if s > best.0 {
                best = (s, t - d);
            }
        }
        score[t] = onset[t] as f64 + best.0;
        from[t] = best.1;
    }
    let tail = onset.len().saturating_sub(far * 2);
    let Some(mut t) = (tail..onset.len()).max_by(|a, b| score[*a].total_cmp(&score[*b])) else { return vec![] };
    let mut out = vec![];
    while t != usize::MAX {
        out.push(t as f64);
        t = from[t];
    }
    out.reverse();
    out
}

/// Beats land on whole frames and wobble with the playing: a straight line
/// through the ones around each gives where the pulse is.
fn steady(beats: &[f64], period: f64) -> Vec<f64> {
    const AROUND: usize = 12;
    (0..beats.len())
        .map(|i| {
            let (a, b) = (i.saturating_sub(AROUND), (i + AROUND + 1).min(beats.len()));
            let n = (b - a) as f64;
            let (mx, my) = ((a..b).map(|k| k as f64).sum::<f64>() / n, beats[a..b].iter().sum::<f64>() / n);
            let (mut sxy, mut sxx) = (0.0, 0.0);
            for k in a..b {
                sxy += (k as f64 - mx) * (beats[k] - my);
                sxx += (k as f64 - mx).powi(2);
            }
            let slope = if sxx > 0.0 { sxy / sxx } else { period };
            my + slope * (i as f64 - mx)
        })
        .collect()
}

/// Go on with the same pulse to both ends of the song.
fn cover_all(mut beats: Vec<f64>, secs: f64) -> Vec<f64> {
    if beats.len() < 8 {
        return beats;
    }
    let first = (beats[7] - beats[0]) / 7.0;
    let mut head = vec![];
    let mut t = beats[0] - first;
    while t >= 0.0 {
        head.push(t);
        t -= first;
    }
    head.reverse();
    head.append(&mut beats);
    let n = head.len();
    let last = (head[n - 1] - head[n - 8]) / 7.0;
    let mut t = head[n - 1] + last;
    while t < secs {
        head.push(t);
        t += last;
    }
    head
}

/// The harmony between beats, and how far off concert pitch it is.
fn harmonies(x: &[f32], rate: u32, beats: &[f64]) -> (Vec<[f32; 12]>, f32) {
    let hz = rate as f64 / LONG as f64;
    let (from, to) = ((60.0 / hz) as usize, (2100.0 / hz) as usize);
    let hop = LONG / 4;
    let mut sp = Spectra::new(LONG);
    let n = x.len().saturating_sub(LONG) / hop + 1;
    // Notes as peaks: (note, strength) by moment, tuning found on the way.
    let mut notes: Vec<Vec<(f32, f32)>> = Vec::with_capacity(n);
    let mut lean = Complex32::new(0.0, 0.0);
    for t in 0..n {
        let mag: Vec<f32> = sp.at(x, t * hop)[from - 1..=to + 1].iter().map(|c| c.norm()).collect();
        let top = mag.iter().copied().fold(0.0f32, f32::max);
        let mut here = vec![];
        if top > 0.05 {
            for k in 1..mag.len() - 1 {
                let (a, b, c) = (mag[k - 1], mag[k], mag[k + 1]);
                if b > a && b >= c && b > top * 0.03 {
                    let off = 0.5 * (a - c) / (a - 2.0 * b + c).min(-1e-9);
                    let f = (from - 1 + k) as f64 + off as f64;
                    let note = 69.0 + 12.0 * (f * hz / 440.0).log2() as f32;
                    here.push((note, b.sqrt()));
                    let turn = std::f32::consts::TAU * (note - note.round());
                    lean += Complex32::new(turn.cos(), turn.sin()) * b.sqrt();
                }
            }
        }
        notes.push(here);
    }
    let tuning = if lean.norm() > 0.0 { lean.im.atan2(lean.re) / std::f32::consts::TAU } else { 0.0 };
    let mut out = vec![[0.0f32; 12]; beats.len()];
    let mut b = 0;
    for (t, here) in notes.iter().enumerate() {
        let at = (t * hop + LONG / 2) as f64 / rate as f64;
        while b + 1 < beats.len() && beats[b + 1] <= at {
            b += 1;
        }
        for (note, w) in here {
            out[b][(note - tuning).round().rem_euclid(12.0) as usize % 12] += w;
        }
    }
    (out, tuning)
}

fn level(mut c: [f32; 12]) -> [f32; 12] {
    let mean = c.iter().sum::<f32>() / 12.0;
    c.iter_mut().for_each(|v| *v -= mean);
    let len = c.iter().map(|v| v * v).sum::<f32>().sqrt();
    if len < 1e-6 {
        return [0.0; 12];
    }
    c.iter_mut().for_each(|v| *v /= len);
    c
}

/// Bars start where the bass comes in and the chord changes.
fn downbeat(beats: &[f64], low: &[f32], chroma: &[[f32; 12]], frame: impl Fn(f64) -> f64) -> usize {
    let hit: Vec<f32> = beats
        .iter()
        .map(|t| {
            let f = frame(*t) as i64;
            (f - 2..=f + 2).filter_map(|i| low.get(usize::try_from(i).ok()?)).copied().fold(0.0, f32::max)
        })
        .collect();
    let lv: Vec<[f32; 12]> = chroma.iter().map(|c| level(*c)).collect();
    // A chord holds for beats: compare two before with two after.
    let turn: Vec<f32> = (0..beats.len())
        .map(|i| {
            if i < 2 || i + 1 >= lv.len() {
                return 0.0;
            }
            let sum = |a: usize| -> [f32; 12] { level(std::array::from_fn(|k| lv[a][k] + lv[a + 1][k])) };
            1.0 - sum(i - 2).iter().zip(sum(i)).map(|(a, b)| a * b).sum::<f32>()
        })
        .collect();
    let norm = |v: &[f32]| (v.iter().sum::<f32>() / v.len().max(1) as f32).max(1e-6);
    let (h, c) = (norm(&hit), norm(&turn));
    let mut sum = [0.0f32; 4];
    for i in 0..beats.len() {
        sum[i % 4] += 0.6 * hit[i] / h + turn[i] / c;
    }
    (0..4).max_by(|a, b| sum[*a].total_cmp(&sum[*b])).unwrap_or(0)
}
