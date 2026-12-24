//! Tunes as rows of notes, and finding the one somebody hums.
//!
//! A song's tune is read ten times a second: from its voice where karaoke or
//! a mashup already took it out, otherwise from the whole mix, following the
//! line that stands out most. Notes are kept without their octave, since
//! people hum where it suits them. The hummed row is then slid along every
//! song at several speeds; the key is whatever makes the most notes agree.

use realfft::num_complex::Complex32;
use realfft::RealFftPlanner;

/// Notes a second.
pub const HZ: usize = 10;
/// Nobody sings here.
pub const NONE: u8 = 255;
/// Steps of a semitone, and of an octave.
const FINE: i32 = 20;
const OCT: i32 = 12 * FINE;

/// A MIDI note with fractions, without its octave.
fn fold(n: f32) -> u8 {
    ((n * FINE as f32).round() as i32).rem_euclid(OCT) as u8
}

/// Distance around the octave.
fn apart(a: i32, b: i32) -> i32 {
    let d = (a - b).rem_euclid(OCT);
    d.min(OCT - d)
}

// ---- reading -----------------------------------------------------------------------

/// Rate the mix is read at, the window and the step (20 a second).
const SR: u32 = 11025;
const N: usize = 2048;
const HOP: usize = 551;
/// Pitches followed: from A2, a third of a semitone apart, over three octaves
/// and a bit.
const PER: usize = 3;
const PITCHES: usize = 39 * PER;
const LOW: f32 = 45.0;

/// The leading tune of a whole mix (interleaved stereo).
pub fn from_mix(rate: u32, pcm: &[i16]) -> Vec<u8> {
    let part = |side: bool| -> Vec<f32> {
        let x: Vec<f32> = pcm.chunks_exact(2).map(|f| (f[0] as f32 + if side { -(f[1] as f32) } else { f[1] as f32 }) / 65536.0).collect();
        crate::whisper::resample(&x, rate, SR)
    };
    let (mid, side) = (part(false), part(true));
    let frames = mid.len().saturating_sub(N) / HOP;
    if frames < HZ * 2 {
        return vec![];
    }
    let mut plan = RealFftPlanner::<f32>::new();
    let fft = plan.plan_fft_forward(N);
    let win: Vec<f32> = (0..N).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / N as f32).cos()).collect();
    let mut buf = vec![0f32; N];
    let mut spec = vec![Complex32::default(); N / 2 + 1];
    let mut mags = |x: &[f32], at: usize, out: &mut Vec<f32>| {
        for (b, (s, w)) in buf.iter_mut().zip(x[at..at + N].iter().zip(&win)) {
            *b = s * w;
        }
        let _ = fft.process(&mut buf, &mut spec);
        out.clear();
        out.extend(spec.iter().map(|c| c.norm()));
    };
    let hz = SR as f32 / N as f32;
    let (lo, hi) = ((90.0 / hz) as usize, (4500.0 / hz) as usize);
    // Singers sit around the middle of what is followed.
    let taste: Vec<f32> = (0..PITCHES)
        .map(|p| {
            let n = LOW + p as f32 / PER as f32;
            (-((n - 62.0) / 14.0).powi(2)).exp()
        })
        .collect();
    let mut sal: Vec<f32> = vec![0.0; frames * PITCHES];
    let (mut m, mut s) = (vec![], vec![]);
    for t in 0..frames {
        mags(&mid, t * HOP, &mut m);
        mags(&side, t * HOP, &mut s);
        // Voices are in the middle: what is to the sides counts less.
        for (a, b) in m.iter_mut().zip(&s) {
            *a = (*a - 0.775 * b).max(0.1 * *a);
        }
        let top = m[lo..hi].iter().cloned().fold(1e-6, f32::max);
        let row = &mut sal[t * PITCHES..(t + 1) * PITCHES];
        for k in lo..hi {
            let (a, b, c) = (m[k - 1], m[k], m[k + 1]);
            if b < a || b <= c || b < top * 0.03 {
                continue;
            }
            let (la, lb, lc) = (a.max(1e-9).ln(), b.max(1e-9).ln(), c.max(1e-9).ln());
            let f = (k as f32 + (0.5 * (la - lc) / (la - 2.0 * lb + lc).min(-1e-6)).clamp(-0.5, 0.5)) * hz;
            // The top of the spectrum is quieter by nature.
            let w = b.powf(0.6) * (f / 440.0).clamp(0.3, 4.0).powf(0.19);
            let mut g = 1.0;
            for h in 1..=10 {
                let n = 69.0 + 12.0 * (f / h as f32 / 440.0).log2();
                let p = (n - LOW) * PER as f32;
                if p < -1.0 {
                    break;
                }
                for q in (p.floor() as i32 - 1)..=(p.floor() as i32 + 2) {
                    if (0..PITCHES as i32).contains(&q) {
                        let d = (q as f32 - p).abs() / (0.55 * PER as f32);
                        if d < 1.0 {
                            row[q as usize] += w * g * (d * std::f32::consts::FRAC_PI_2).cos().powi(2);
                        }
                    }
                }
                g *= 0.608;
            }
        }
        for (r, k) in row.iter_mut().zip(&taste) {
            *r *= k;
        }
    }
    // What stays for long is the chords, not the tune: a second either way.
    let mut sum = vec![0f32; frames + 1];
    for p in 0..PITCHES {
        for t in 0..frames {
            sum[t + 1] = sum[t] + sal[t * PITCHES + p];
        }
        for t in 0..frames {
            let (a, b) = (t.saturating_sub(20), (t + 21).min(frames));
            let v = &mut sal[t * PITCHES + p];
            *v = (*v - 0.525 * (sum[b] - sum[a]) / (b - a) as f32).max(0.0);
        }
    }
    let path = follow(&sal, frames);
    // Rests: where the line is far weaker than usual.
    let strength: Vec<f32> = (0..frames).map(|t| sal[t * PITCHES + path[t]]).collect();
    let mut sorted = strength.clone();
    sorted.sort_by(f32::total_cmp);
    let floor = sorted[frames / 2] * 0.35;
    let notes: Vec<f32> = (0..frames)
        .map(|t| {
            if strength[t] < floor {
                return f32::NAN;
            }
            // Between the steps, by the shape of the peak.
            let (p, row) = (path[t], &sal[t * PITCHES..(t + 1) * PITCHES]);
            let (a, b, c) = (if p > 0 { row[p - 1] } else { 0.0 }, row[p], row.get(p + 1).copied().unwrap_or(0.0));
            let d = if b >= a && b >= c { 0.5 * (a - c) / (a - 2.0 * b + c).min(-1e-9) } else { 0.0 };
            LOW + (p as f32 + d.clamp(-0.5, 0.5)) / PER as f32
        })
        .collect();
    thin(&notes, HOP as f64 / SR as f64)
}

/// The line through the salience that is strong and doesn't jump about.
fn follow(sal: &[f32], frames: usize) -> Vec<usize> {
    const REACH: usize = 7 * PER;
    let mean = sal.iter().sum::<f32>() / sal.len() as f32;
    let step = |d: usize| mean * (0.574 * (d as f32 / PER as f32)).min(1.6);
    let costs: Vec<f32> = (0..=REACH).map(step).collect();
    let far = mean * 2.238;
    let mut best = sal[..PITCHES].to_vec();
    let mut from = vec![0u8; frames * PITCHES];
    let mut next = vec![0f32; PITCHES];
    for t in 1..frames {
        let (top, at) = best.iter().enumerate().fold((f32::MIN, 0), |m, (i, v)| if *v > m.0 { (*v, i) } else { m });
        for p in 0..PITCHES {
            let (mut v, mut w) = (top - far, at);
            for q in p.saturating_sub(REACH)..=(p + REACH).min(PITCHES - 1) {
                let c = best[q] - costs[p.abs_diff(q)];
                if c > v {
                    (v, w) = (c, q);
                }
            }
            next[p] = v + sal[t * PITCHES + p] - top;
            from[t * PITCHES + p] = w as u8;
        }
        std::mem::swap(&mut best, &mut next);
    }
    let mut p = best.iter().enumerate().fold((f32::MIN, 0), |m, (i, v)| if *v > m.0 { (*v, i) } else { m }).1;
    let mut path = vec![0; frames];
    for t in (0..frames).rev() {
        path[t] = p;
        p = from[t * PITCHES + p] as usize;
    }
    path
}

/// Notes every `step` seconds (NaN: none) into [`HZ`] a second: the middle one
/// of those around, which drops slips and vibrato.
fn thin(notes: &[f32], step: f64) -> Vec<u8> {
    let secs = notes.len() as f64 * step;
    let half = 0.075;
    (0..(secs * HZ as f64) as usize)
        .map(|i| {
            let mid = (i as f64 + 0.5) / HZ as f64;
            let (a, b) = ((((mid - half) / step).round().max(0.0)) as usize, (((mid + half) / step).round() as usize).min(notes.len()));
            let mut v: Vec<f32> = notes[a.min(b)..b].iter().copied().filter(|n| !n.is_nan()).collect();
            if v.is_empty() || v.len() * 2 < b - a.min(b) {
                return NONE;
            }
            v.sort_by(f32::total_cmp);
            fold(v[v.len() / 2])
        })
        .collect()
}

/// One voice alone: taken out of a song, or at the microphone.
pub fn from_voice(rate: u32, mono: &[f32]) -> Vec<u8> {
    const VR: u32 = 16000;
    const WIN: usize = 1024;
    const STEP: usize = 320;
    let x = crate::whisper::resample(mono, rate, VR);
    let loud = |v: &[f32]| (v.iter().map(|s| s * s).sum::<f32>() / v.len() as f32).sqrt();
    let frames = x.len().saturating_sub(WIN) / STEP;
    let levels: Vec<f32> = (0..frames).map(|i| loud(&x[i * STEP..i * STEP + WIN])).collect();
    let mut sorted = levels.clone();
    sorted.sort_by(f32::total_cmp);
    // Against the loud parts, so that a quiet microphone does too.
    let floor = (sorted.get(frames * 9 / 10).copied().unwrap_or(0.0) * 0.1).max(0.0015);
    let notes: Vec<f32> = (0..frames).map(|i| if levels[i] > floor { crate::sing::note(&x[i * STEP..i * STEP + WIN]).unwrap_or(f32::NAN) } else { f32::NAN }).collect();
    // One odd reading out of five is a slip.
    let clean: Vec<f32> = (0..frames)
        .map(|i| {
            let v = notes[i];
            let near = notes[i.saturating_sub(2)..(i + 3).min(frames)].iter().filter(|a| (**a - v).abs() < 1.5).count();
            if near >= 3 { v } else { f32::NAN }
        })
        .collect();
    thin(&clean, STEP as f64 / VR as f64)
}

// ---- finding -----------------------------------------------------------------------

/// Enough of a tune to look for: long enough, and more than one note.
pub fn enough(q: &[u8]) -> bool {
    let n: Vec<u8> = q.iter().copied().filter(|n| *n != NONE).collect();
    let mut seen = [0u32; 12];
    n.iter().for_each(|x| seen[(*x as i32 / FINE) as usize % 12] += 1);
    n.len() >= HZ * 4 && seen.iter().filter(|c| **c >= 2).count() >= 3
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Hit {
    pub song: usize,
    /// 0..=1: how much of what was hummed is there.
    pub score: f32,
    /// Where in the song, seconds.
    pub at: f32,
}

/// The first one is clearly better than the second. In trials with 600 songs
/// this was right 62 times out of 63.
pub fn sure(h: &[Hit]) -> bool {
    match h {
        [] => false,
        [a] => a.score > 0.55,
        [a, b, ..] => a.score > 0.45 && a.score - b.score >= 0.03,
    }
}

/// Speeds tried: people hum slower or faster than the record.
const SPEEDS: [f32; 11] = [0.72, 0.78, 0.84, 0.9, 0.95, 1.0, 1.06, 1.12, 1.2, 1.28, 1.38];

/// The songs that have the hummed tune in them, best first.
pub fn find(q: &[u8], songs: &[&[u8]]) -> Vec<Hit> {
    let a = q.iter().position(|n| *n != NONE).unwrap_or(0);
    let b = q.iter().rposition(|n| *n != NONE).map_or(0, |i| i + 1);
    let q = &q[a.min(b)..b];
    if !enough(q) {
        return vec![];
    }
    let workers = std::thread::available_parallelism().map_or(2, |n| n.get()).clamp(1, 8);
    let chunk = songs.len().div_ceil(workers).max(1);
    let mut hits: Vec<Hit> = std::thread::scope(|s| {
        let work: Vec<_> = songs
            .chunks(chunk)
            .enumerate()
            .map(|(i, c)| s.spawn(move || c.iter().enumerate().filter_map(|(k, song)| look(q, song).map(|(score, at)| Hit { song: i * chunk + k, score, at })).collect::<Vec<_>>()))
            .collect();
        work.into_iter().flat_map(|w| w.join().unwrap_or_default()).collect()
    });
    hits.sort_by(|a, b| b.score.total_cmp(&a.score));
    hits
}

/// How well `q` fits the best place of a song, and where that is.
fn look(q: &[u8], song: &[u8]) -> Option<(f32, f32)> {
    let sung: Vec<(usize, u8)> = q.iter().copied().enumerate().step_by(2).filter(|(_, n)| *n != NONE).collect();
    // Rough: every place, every speed, straight.
    let mut tops: Vec<(f32, usize, f32, i32)> = vec![];
    let (mut all, mut count) = (0f64, 0u32);
    for speed in SPEEDS {
        let span = (q.len() as f32 * speed) as usize;
        let at: Vec<(usize, u8)> = sung.iter().map(|(i, n)| ((*i as f32 * speed) as usize, *n)).collect();
        for start in (0..song.len().saturating_sub(span * 3 / 4)).step_by(3) {
            let mut h = [0u16; 24];
            for (i, n) in &at {
                if let Some(m) = song.get(start + i).filter(|m| **m != NONE) {
                    h[((*m as i32 - *n as i32).rem_euclid(OCT) / 10) as usize] += 1;
                }
            }
            let (mut top, mut key) = (0, 0);
            for k in 0..24 {
                let v = h[(k + 23) % 24] + h[k] + h[(k + 1) % 24];
                if v > top {
                    (top, key) = (v, k);
                }
            }
            let v = top as f32 / at.len() as f32;
            all += v as f64;
            count += 1;
            if tops.len() < 6 || v > tops[5].0 {
                // One per place.
                if let Some(t) = tops.iter_mut().find(|t| t.1.abs_diff(start) < 12) {
                    if v > t.0 {
                        *t = (v, start, speed, key as i32 * 10 + 5);
                    }
                } else {
                    tops.push((v, start, speed, key as i32 * 10 + 5));
                }
                tops.sort_by(|a, b| b.0.total_cmp(&a.0));
                tops.truncate(6);
            }
        }
    }
    if count == 0 {
        return None;
    }
    // Close: along the song at the hummer's own uneven pace.
    let usual = (all / count as f64) as f32;
    tops.iter()
        .map(|&(_, start, speed, key)| {
            let v = (-1..=1).map(|d| pace(q, song, start, speed, key + d * 7)).fold(0f32, f32::max);
            // A song of few long notes fits everything a little.
            (v - 0.35 * usual, start as f32 / HZ as f32)
        })
        .max_by(|a, b| a.0.total_cmp(&b.0))
}

/// Share of `q` that agrees with the song from about `start`, letting the pace
/// wander by up to a second.
fn pace(q: &[u8], song: &[u8], start: usize, speed: f32, key: i32) -> f32 {
    const WANDER: i32 = 10;
    const W: usize = WANDER as usize * 2 + 1;
    let mut best = [0f32; W];
    let mut sung = 0f32;
    for (i, n) in q.iter().enumerate() {
        let mid = start as i32 + (i as f32 * speed).round() as i32;
        let gain = |w: usize| -> f32 {
            if *n == NONE {
                return 0.0;
            }
            match usize::try_from(mid + w as i32 - WANDER).ok().and_then(|j| song.get(j)) {
                Some(&m) if m != NONE => {
                    let d = apart(m as i32 - *n as i32, key) as f32 / FINE as f32;
                    // Within a third of a semitone is right, over one wrong.
                    (1.35 - 1.05 * d).clamp(-0.25, 1.0)
                }
                _ => 0.0,
            }
        };
        sung += f32::from(*n != NONE);
        let mut next = [f32::MIN; W];
        for (w, x) in next.iter_mut().enumerate() {
            let stay = best[w];
            let on = if w > 0 { best[w - 1] - 0.12 } else { f32::MIN };
            let back = if w + 1 < W { best[w + 1] - 0.12 } else { f32::MIN };
            *x = stay.max(on).max(back) + gain(w);
        }
        best = next;
    }
    best.iter().cloned().fold(0f32, f32::max) / sung.max(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tune out of (MIDI note, seconds), as a singer over chords would have it.
    fn sing(tune: &[(f32, f32)], rate: u32, chords: bool) -> Vec<i16> {
        let mut out = vec![];
        let (mut phase, mut t) = (0f32, 0f32);
        for (n, secs) in tune {
            for i in 0..(secs * rate as f32) as usize {
                let k = i as f32 / rate as f32;
                let f = 440.0 * 2f32.powf((n + 0.3 * (k * 34.0).sin() * (k * 4.0).min(1.0) - 69.0) / 12.0);
                phase += std::f32::consts::TAU * f / rate as f32;
                t += 1.0 / rate as f32;
                let env = (k * 30.0).min(1.0) * ((secs - k) * 20.0).min(1.0);
                let v: f32 = (1..8).map(|h| (phase * h as f32).sin() / h as f32).sum::<f32>() * env * 0.16;
                // Guitar to the left, organ to the right, the singer in the middle.
                let c = |m: f32, d: f32| (t * std::f32::consts::TAU * 440.0 * 2f32.powf((m - 69.0) / 12.0)).sin() * d;
                let (l, r) = if chords { (c(48.0, 0.12) + c(55.0, 0.08), c(52.0, 0.1) + c(60.0, 0.08)) } else { (0.0, 0.0) };
                out.extend([((v + l) * 20000.0) as i16, ((v + r) * 20000.0) as i16]);
            }
        }
        out
    }

    fn tune(seed: u32, notes: usize) -> Vec<(f32, f32)> {
        let mut x = seed;
        let mut next = |n: u32| {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            (x >> 16) % n
        };
        let scale = [60.0, 62.0, 64.0, 65.0, 67.0, 69.0, 71.0, 72.0];
        let mut at = 3i32;
        (0..notes)
            .map(|_| {
                at = (at + next(5) as i32 - 2).clamp(0, 7);
                (scale[at as usize], [0.25, 0.25, 0.5, 0.75][next(4) as usize])
            })
            .collect()
    }

    #[test]
    fn finds_what_is_hummed() {
        let songs: Vec<Vec<u8>> = (0..12).map(|i| from_mix(22050, &sing(&tune(i * 77 + 5, 90), 22050, true))).collect();
        let rows: Vec<&[u8]> = songs.iter().map(|s| &s[..]).collect();
        for (song, key, pace) in [(3usize, 4.0f32, 1.1f32), (7, -5.0, 0.9), (10, 7.4, 1.0)] {
            // Eight seconds from the middle, elsewhere, slower or faster, alone.
            let all = tune(song as u32 * 77 + 5, 90);
            let part: Vec<(f32, f32)> = all[30..52].iter().map(|(n, s)| (n + key, s * pace)).collect();
            let start: f32 = all[..30].iter().map(|n| n.1).sum();
            let pcm = sing(&part, 48000, false);
            let mono: Vec<f32> = pcm.chunks_exact(2).map(|f| f[0] as f32 / 32768.0).collect();
            let q = from_voice(48000, &mono);
            let h = find(&q, &rows);
            assert_eq!(h[0].song, song, "{h:?}");
            assert!((h[0].at - start).abs() < 1.5 && sure(&h), "{} {:?}", start, &h[..2]);
        }
    }

    #[test]
    fn not_everything_is_a_tune() {
        assert!(!enough(&[NONE; 100]));
        assert!(!enough(&[40; 100]));
        assert!(find(&[40; 100], &[&[40; 500][..]]).is_empty());
        assert!(from_mix(44100, &[0; 1000]).is_empty());
    }
}
