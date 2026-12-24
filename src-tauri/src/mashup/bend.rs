//! Bends a voice in time and in pitch, each on its own: a phase vocoder that
//! reads the song along any path and keeps each harmonic's neighbours locked
//! to it. The shape of the mouth (the formants) stays where it was, so a voice
//! moved up doesn't turn into a chipmunk.

use realfft::num_complex::Complex32;
use realfft::RealFftPlanner;

const N: usize = 2048;
const HOP: usize = 512;
const BINS: usize = N / 2 + 1;

/// `voice` is stereo at `rate`. The result is stereo at `out_rate`, `frames`
/// long; the sound at second `t` of it comes from second `path(t)` of the
/// voice, `semitones` higher.
pub fn bend(voice: &[f32], rate: u32, out_rate: u32, frames: usize, semitones: f32, path: impl Fn(f64) -> f64, stop: &dyn Fn() -> bool, progress: &dyn Fn(f32)) -> Option<Vec<f32>> {
    let ratio = 2f64.powf(semitones as f64 / 12.0);
    let mut planner = RealFftPlanner::<f32>::new();
    let (fwd, inv) = (planner.plan_fft_forward(N), planner.plan_fft_inverse(N));
    let window: Vec<f32> = (0..N).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / N as f32).cos()).collect();

    // First the stretched voice, at its old pitch and `ratio` times too long;
    // reading that `ratio` times faster is what moves the pitch.
    let long = (frames as f64 / out_rate as f64 * ratio * rate as f64) as usize + N;
    let mut slow = vec![0.0f32; long * 2];
    let mut x = vec![0.0f32; N];
    let mut spec = [fwd.make_output_vec(), fwd.make_output_vec(), fwd.make_output_vec()];
    let mut back = inv.make_output_vec();
    let mut phase = vec![0.0f32; BINS];
    let mut mag = vec![0.0f32; BINS];
    let mut peaks: Vec<usize> = vec![];
    let mut shape = Shape::new(&mut planner);
    let total = voice.len() / 2;
    let mut was_quiet = true;
    // Harmonics that would end up over what the rate can hold.
    let top = ((BINS - 1) as f64 * (1.0f64).min(out_rate as f64 / rate as f64) / ratio.max(1.0)) as usize;
    let steps = long / HOP;
    for step in 0..steps {
        if step % 256 == 0 {
            if stop() {
                return None;
            }
            progress(step as f32 / steps as f32);
        }
        let mid = step * HOP;
        let from = (path(mid as f64 / rate as f64 / ratio) * rate as f64).round() as i64 - (N / 2) as i64;
        let grab = |x: &mut [f32], at: i64, ch: usize| {
            let mut e = 0.0;
            for (i, v) in x.iter_mut().enumerate() {
                let k = at + i as i64;
                let f = if k >= 0 && (k as usize) < total { &voice[k as usize * 2..k as usize * 2 + 2] } else { &[0.0, 0.0] };
                let s = if ch < 2 { f[ch] } else { f[0] + f[1] };
                e += s * s;
                *v = s * window[i];
            }
            e
        };
        let mut energy = 0.0;
        for ch in 0..2 {
            energy += grab(&mut x, from, ch);
            fwd.process(&mut x, &mut spec[ch]).ok()?;
        }
        if energy < 1e-7 {
            was_quiet = true;
            continue;
        }
        // The moment one hop earlier, for how far each harmonic turns.
        let before = grab(&mut x, from - HOP as i64, 2);
        fwd.process(&mut x, &mut spec[2]).ok()?;
        let both: Vec<Complex32> = (0..BINS).map(|k| spec[0][k] + spec[1][k]).collect();
        for (m, c) in mag.iter_mut().zip(&both) {
            *m = c.norm();
        }
        if was_quiet || before * 40.0 < energy {
            // Something starts here: take it as it is, attack included.
            for (p, c) in phase.iter_mut().zip(&both) {
                *p = c.arg();
            }
            was_quiet = false;
        } else {
            peaks.clear();
            let floor = mag.iter().copied().fold(0.0f32, f32::max) * 1e-4;
            for k in 2..BINS - 2 {
                let m = mag[k];
                if m > floor && m > mag[k - 1] && m >= mag[k + 1] && m > mag[k - 2] && m >= mag[k + 2] {
                    peaks.push(k);
                }
            }
            let old = std::mem::take(&mut phase);
            phase = both.iter().map(|c| c.arg()).collect();
            let mut start = 0;
            for (i, &p) in peaks.iter().enumerate() {
                let end = peaks.get(i + 1).map_or(BINS, |q| (p + q) / 2 + 1);
                let turn = both[p].arg() - spec[2][p].arg();
                let add = old[p] + turn - both[p].arg();
                for v in &mut phase[start..end] {
                    *v += add;
                }
                start = end;
            }
            for p in &mut phase {
                *p = (*p + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
            }
        }
        let gain = if semitones.abs() > 0.2 { Some(shape.keep(&mag, ratio as f32)) } else { None };
        for ch in 0..2 {
            for k in 0..BINS {
                let turn = phase[k] - both[k].arg();
                let g = if k > top { 0.0 } else { gain.map_or(1.0, |g| g[k]) };
                spec[ch][k] *= Complex32::new(turn.cos(), turn.sin()) * g;
            }
            spec[ch][0].im = 0.0;
            spec[ch][BINS - 1].im = 0.0;
            inv.process(&mut spec[ch], &mut back).ok()?;
            // Hann twice, four times over, adds up to 1.5.
            let g = 1.0 / (N as f32 * 1.5);
            for i in 0..N {
                let at = mid + i;
                if at < N / 2 || at - N / 2 >= long {
                    continue;
                }
                slow[(at - N / 2) * 2 + ch] += back[i] * window[i] * g;
            }
        }
    }

    let speed = ratio * rate as f64 / out_rate as f64;
    let mut out = vec![0.0f32; frames * 2];
    for (n, f) in out.chunks_exact_mut(2).enumerate() {
        let at = n as f64 * speed;
        let i = at as usize;
        let t = (at - i as f64) as f32;
        if i + 2 >= long {
            break;
        }
        for (ch, v) in f.iter_mut().enumerate() {
            let s = |k: usize| slow[k * 2 + ch];
            let (a, b, c, d) = (if i > 0 { s(i - 1) } else { 0.0 }, s(i), s(i + 1), s(i + 2));
            // Hermite.
            let (c1, c2, c3) = (0.5 * (c - a), a - 2.5 * b + 2.0 * c - 0.5 * d, 0.5 * (d - a) + 1.5 * (b - c));
            *v = ((c3 * t + c2) * t + c1) * t + b;
        }
    }
    Some(out)
}

/// The spectrum's outline, and what puts it back after a move.
struct Shape {
    fwd: std::sync::Arc<dyn realfft::RealToComplex<f32>>,
    inv: std::sync::Arc<dyn realfft::ComplexToReal<f32>>,
    gain: Vec<f32>,
}

impl Shape {
    fn new(p: &mut RealFftPlanner<f32>) -> Self {
        Self { fwd: p.plan_fft_forward(N), inv: p.plan_fft_inverse(N), gain: vec![1.0; BINS] }
    }

    fn outline(&self, mag: &[f32]) -> Vec<f32> {
        // Only slow changes along the spectrum: the mouth, not the harmonics.
        const KEEP: usize = 44;
        let top = mag.iter().copied().fold(0.0f32, f32::max).max(1e-9);
        let mut logs: Vec<f32> = mag.iter().map(|m| (m / top).max(1e-4).ln()).collect();
        let first = logs.clone();
        let mut env = logs.clone();
        // A few rounds climb from the middle of the harmonics to their tips.
        for _ in 0..4 {
            let mut c: Vec<Complex32> = logs.iter().map(|v| Complex32::new(*v, 0.0)).collect();
            let mut cep = self.inv.make_output_vec();
            if self.inv.process(&mut c, &mut cep).is_err() {
                return first;
            }
            for v in &mut cep[KEEP..N - KEEP + 1] {
                *v = 0.0;
            }
            let mut o = self.fwd.make_output_vec();
            if self.fwd.process(&mut cep, &mut o).is_err() {
                return first;
            }
            env = o.iter().map(|c| c.re / N as f32).collect();
            for (l, (e, f)) in logs.iter_mut().zip(env.iter().zip(&first)) {
                *l = f.max(*e);
            }
        }
        env
    }

    /// Each harmonic gets the loudness the outline has where it is going.
    fn keep(&mut self, mag: &[f32], ratio: f32) -> &[f32] {
        let env = self.outline(mag);
        for (k, g) in self.gain.iter_mut().enumerate() {
            let to = k as f32 * ratio;
            let i = to as usize;
            let there = if i + 1 < BINS { env[i] + (env[i + 1] - env[i]) * (to - i as f32) } else { env[BINS - 1] };
            *g = (there - env[k]).clamp(-1.4, 1.4).exp();
        }
        &self.gain
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32, secs: f64, f: impl Fn(f64) -> f64) -> Vec<f32> {
        (0..(rate as f64 * secs) as usize).flat_map(|i| [(f(i as f64 / rate as f64) * 0.4) as f32; 2]).collect()
    }
    fn pitch(s: &[f32], rate: u32) -> f64 {
        let m: Vec<f32> = s.chunks_exact(2).take(8192).map(|f| f[0]).collect();
        let like: Vec<f32> = (0..rate as usize / 80).map(|lag| m[..m.len() - lag].iter().zip(&m[lag..]).map(|(a, b)| a * b).sum::<f32>() / (m.len() - lag) as f32).collect();
        // The first peak that is about as good as no shift at all.
        let lag = (rate as usize / 1000..like.len() - 1).find(|l| like[*l] > like[0] * 0.85 && like[*l] >= like[l - 1] && like[*l] > like[l + 1]).unwrap();
        let (a, b, c) = (like[lag - 1] as f64, like[lag] as f64, like[lag + 1] as f64);
        rate as f64 / (lag as f64 + 0.5 * (a - c) / (a - 2.0 * b + c))
    }

    #[test]
    fn time_and_pitch_move_on_their_own() {
        let sr = 44100;
        let v = tone(sr, 4.0, |t| (1..6).map(|h| (std::f64::consts::TAU * 220.0 * h as f64 * t).sin() / h as f64).sum());
        // Twice as slow, same pitch.
        let out = bend(&v, sr, sr, sr as usize * 6, 0.0, |t| t / 2.0, &|| false, &|_| {}).unwrap();
        assert!((pitch(&out[sr as usize * 4..sr as usize * 6], sr) - 220.0).abs() < 2.0);
        assert!(out[sr as usize * 11..].iter().any(|v| v.abs() > 0.1), "still sounding at 5.5 s");
        // Same time, a fifth up, into another rate.
        let out = bend(&v, sr, 48000, 48000 * 3, 7.0, |t| t, &|| false, &|_| {}).unwrap();
        let p = pitch(&out[48000 * 2..48000 * 4], 48000);
        assert!((p - 329.6).abs() < 4.0, "{p}");
    }

    #[test]
    fn untouched_it_stays_what_it_was() {
        let sr = 44100;
        let v = tone(sr, 2.0, |t| (std::f64::consts::TAU * 330.0 * t).sin() * (t * 3.0).sin());
        let out = bend(&v, sr, sr, v.len() / 2, 0.0, |t| t, &|| false, &|_| {}).unwrap();
        let (a, b) = (&v[N * 2..v.len() - N * 4], &out[N * 2..v.len() - N * 4]);
        let err: f32 = a.iter().zip(b).map(|(x, y)| (x - y).powi(2)).sum::<f32>() / a.iter().map(|x| x * x).sum::<f32>();
        assert!(err < 0.02, "{err}");
    }

    #[test]
    fn a_hit_lands_where_the_path_says() {
        let sr = 44100u32;
        let mut v = vec![0.0f32; sr as usize * 2 * 4];
        for (i, f) in v[sr as usize * 2 * 2..].chunks_exact_mut(2).take(4000).enumerate() {
            let s = (i as f32 * 0.2).sin() * (-(i as f32) / 800.0).exp();
            f.fill(s);
        }
        // From second 2 to second 1.6.
        let out = bend(&v, sr, sr, sr as usize * 3, 2.0, |t| t * 1.25, &|| false, &|_| {}).unwrap();
        let top = out.iter().map(|v| v.abs()).fold(0.0, f32::max);
        let first = out.iter().position(|v| v.abs() > top * 0.4).unwrap() as f64 / 2.0 / sr as f64;
        assert!((first - 1.6).abs() < 0.015, "{first}");
    }
}
