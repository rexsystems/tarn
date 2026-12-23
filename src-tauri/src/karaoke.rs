//! Karaoke: turns the singer down while a song plays, without a model or a
//! download. Lead vocals are nearly always mixed dead centre, so the sound is
//! cut into short overlapping spectra and, bin by bin, whatever is the same in
//! both channels is taken out. The bass stays (it is centred too, but below
//! the voice), and so do most drum hits, which are told apart from singing by
//! being wide in frequency and short in time.
//!
//! What it can't do: remove backing vocals panned to the sides, or work on a
//! song that is mono, where everything is in the centre. Mono songs play as
//! they are and `mono()` says so.

use std::f32::consts::PI;
use std::sync::atomic::{AtomicBool, Ordering};

/// Frames of history that tell a held note from a drum hit.
const PAST: usize = 9;
/// Bins either side for the same job across frequency.
const WIDE: usize = 8;
/// Share of a drum hit that is kept in the centre.
const KEEP_HITS: f32 = 0.4;

static MONO: AtomicBool = AtomicBool::new(false);

/// The song playing now has nothing on the sides, so the voice can't be found.
pub fn mono() -> bool {
    MONO.load(Ordering::Relaxed)
}

struct Fft {
    n: usize,
    tw: Vec<(f32, f32)>,
    rev: Vec<u32>,
}

impl Fft {
    fn new(n: usize) -> Self {
        let bits = n.trailing_zeros();
        Self {
            n,
            tw: (0..n / 2).map(|k| (2.0 * PI * k as f32 / n as f32).sin_cos()).map(|(s, c)| (c, -s)).collect(),
            rev: (0..n as u32).map(|i| i.reverse_bits() >> (32 - bits)).collect(),
        }
    }

    /// In place, forward. The inverse is the same with re and im swapped.
    fn run(&self, re: &mut [f32], im: &mut [f32]) {
        for (i, &j) in self.rev.iter().enumerate() {
            let j = j as usize;
            if i < j {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let mut len = 2;
        while len <= self.n {
            let (half, step) = (len / 2, self.n / len);
            for (r, i) in re.chunks_exact_mut(len).zip(im.chunks_exact_mut(len)) {
                let (ra, rb) = r.split_at_mut(half);
                let (ia, ib) = i.split_at_mut(half);
                for k in 0..half {
                    let (c, s) = self.tw[k * step];
                    let tr = rb[k] * c - ib[k] * s;
                    let ti = rb[k] * s + ib[k] * c;
                    rb[k] = ra[k] - tr;
                    ib[k] = ia[k] - ti;
                    ra[k] += tr;
                    ia[k] += ti;
                }
            }
            len <<= 1;
        }
    }
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn median(v: &mut [f32]) -> f32 {
    let m = v.len() / 2;
    *v.select_nth_unstable_by(m, |a, b| a.total_cmp(b)).1
}

pub struct Karaoke {
    n: usize,
    hop: usize,
    fft: Fft,
    window: Vec<f32>,
    /// How much of each bin may go: none in the bass, all where voices are.
    band: Vec<f32>,
    /// Input and overlap-add output rings, left and right.
    input: [Vec<f32>; 2],
    output: [Vec<f32>; 2],
    at: usize,
    since: usize,
    fed: usize,
    /// Work buffers: left in `re`, right in `im`.
    re: Vec<f32>,
    im: Vec<f32>,
    mag: Vec<f32>,
    past: Vec<[f32; PAST]>,
    past_at: usize,
    /// Smoothed share removed per bin.
    cut: Vec<f32>,
    /// Wanted and current amount, 0..=1.
    want: f32,
    amount: f32,
    /// 0 = input straight through, 1 = through this stage (which is late by
    /// one window), so turning it on and off never clicks.
    blend: f32,
    blend_step: f32,
    mid_e: f32,
    side_e: f32,
    is_mono: bool,
}

impl Karaoke {
    pub fn new(sr: u32, amount: f32) -> Self {
        let n = if sr > 60_000 { 8192 } else { 4096 };
        let bin = sr.max(8000) as f32 / n as f32;
        let bins = n / 2 + 1;
        Self {
            n,
            hop: n / 4,
            fft: Fft::new(n),
            window: (0..n).map(|i| (0.5 - 0.5 * (2.0 * PI * i as f32 / n as f32).cos()).sqrt()).collect(),
            band: (0..bins)
                .map(|k| {
                    let f = k as f32 * bin;
                    smoothstep(140.0, 280.0, f) * (1.0 - 0.6 * smoothstep(9_000.0, 14_000.0, f))
                })
                .collect(),
            input: [vec![0.0; n], vec![0.0; n]],
            output: [vec![0.0; n], vec![0.0; n]],
            at: 0,
            since: 0,
            fed: 0,
            re: vec![0.0; n],
            im: vec![0.0; n],
            mag: vec![0.0; bins],
            past: vec![[0.0; PAST]; bins],
            past_at: 0,
            cut: vec![0.0; bins],
            want: amount.clamp(0.0, 1.0),
            amount: amount.clamp(0.0, 1.0),
            blend: 0.0,
            // 25 ms.
            blend_step: 1.0 / (sr.max(8000) as f32 * 0.025),
            mid_e: 0.0,
            side_e: 0.0,
            is_mono: false,
        }
    }

    pub fn set(&mut self, amount: f32) {
        self.want = amount.clamp(0.0, 1.0);
    }

    /// Turned off and faded out: the stage can go.
    pub fn done(&self) -> bool {
        self.want <= 0.0 && self.blend <= 0.0
    }

    /// One interleaved frame in place.
    pub fn process(&mut self, frame: &mut [i16]) {
        if frame.len() < 2 {
            self.blend = if self.want > 0.0 { 1.0 } else { 0.0 };
            return;
        }
        let dry = [frame[0] as f32, frame[1] as f32];
        let mut wet = [0f32; 2];
        for c in 0..2 {
            self.input[c][self.at] = dry[c];
            wet[c] = std::mem::take(&mut self.output[c][self.at]);
        }
        self.at = (self.at + 1) % self.n;
        self.since += 1;
        self.fed = (self.fed + 1).min(self.n * 2);
        if self.since == self.hop {
            self.since = 0;
            self.block();
        }
        // The first full window has to come out before it can be heard.
        let ready = self.fed >= self.n * 2 || (self.fed > self.n + self.hop && self.want > 0.0);
        let to = if self.want > 0.0 && ready { 1.0 } else { 0.0 };
        // Off: let the voice come back first, then drop the delay.
        if to > self.blend {
            self.blend = (self.blend + self.blend_step).min(1.0);
        } else if to < self.blend && self.amount < 0.02 {
            self.blend = (self.blend - self.blend_step).max(0.0);
        }
        for c in 0..2 {
            let v = dry[c] + (wet[c] - dry[c]) * self.blend;
            frame[c] = v.round().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
        }
    }

    fn block(&mut self) {
        let n = self.n;
        for i in 0..n {
            let j = (self.at + i) % n;
            self.re[i] = self.input[0][j] * self.window[i];
            self.im[i] = self.input[1][j] * self.window[i];
        }
        self.fft.run(&mut self.re, &mut self.im);
        self.amount += (self.want - self.amount) * 0.25;
        if (self.want - self.amount).abs() < 0.01 {
            self.amount = self.want;
        }

        // One transform carried both channels: pull them apart.
        let bins = n / 2 + 1;
        let split = |re: &[f32], im: &[f32], k: usize| {
            let j = (n - k) % n;
            let l = ((re[k] + re[j]) * 0.5, (im[k] - im[j]) * 0.5);
            let r = ((im[k] + im[j]) * 0.5, (re[j] - re[k]) * 0.5);
            (l, r)
        };
        let (mut mid_e, mut side_e) = (0f32, 0f32);
        for k in 0..bins {
            let (l, r) = split(&self.re, &self.im, k);
            let m = ((l.0 + r.0) * 0.5, (l.1 + r.1) * 0.5);
            let s = ((l.0 - r.0) * 0.5, (l.1 - r.1) * 0.5);
            let e = m.0 * m.0 + m.1 * m.1;
            mid_e += e;
            side_e += s.0 * s.0 + s.1 * s.1;
            self.mag[k] = e.sqrt();
            self.past[k][self.past_at] = self.mag[k];
        }
        self.past_at = (self.past_at + 1) % PAST;
        self.watch_mono(mid_e, side_e);
        let amount = if self.is_mono { 0.0 } else { self.amount };

        for k in 0..bins {
            let (l, r) = split(&self.re, &self.im, k);
            let band = self.band[k];
            if band > 0.0 {
                let e = l.0 * l.0 + l.1 * l.1 + r.0 * r.0 + r.1 * r.1;
                // 1 = the same in both channels, 0 = unrelated, -1 = opposite.
                let same = if e > 1.0 { 2.0 * (l.0 * r.0 + l.1 * r.1) / e } else { 0.0 };
                let centre = smoothstep(0.25, 0.85, same);
                let hit = if centre > 0.0 { self.hit(k) } else { 0.0 };
                let to = centre * (1.0 - KEEP_HITS * hit) * band;
                let speed = if to > self.cut[k] { 0.7 } else { 0.4 };
                self.cut[k] += (to - self.cut[k]) * speed;
            }
            let g = self.cut[k] * amount;
            let c = ((l.0 + r.0) * 0.5 * g, (l.1 + r.1) * 0.5 * g);
            let (l, r) = ((l.0 - c.0, l.1 - c.1), (r.0 - c.0, r.1 - c.1));
            // Back into one spectrum: left + i * right.
            let j = (n - k) % n;
            self.re[k] = l.0 - r.1;
            self.im[k] = l.1 + r.0;
            if j != k {
                self.re[j] = l.0 + r.1;
                self.im[j] = r.0 - l.1;
            }
        }
        // Swapped arguments = inverse transform.
        self.fft.run(&mut self.im, &mut self.re);
        // The two windows add up to 2 with a quarter hop.
        let k = 0.5 / n as f32;
        for i in 0..n {
            let j = (self.at + i) % n;
            self.output[0][j] += self.re[i] * self.window[i] * k;
            self.output[1][j] += self.im[i] * self.window[i] * k;
        }
    }

    /// How much bin `k` looks like a drum hit, 0..=1: louder than it has been,
    /// and no louder than its neighbours.
    fn hit(&self, k: usize) -> f32 {
        let mut t = self.past[k];
        let held = median(&mut t);
        let (a, b) = (k.saturating_sub(WIDE), (k + WIDE + 1).min(self.mag.len()));
        let mut f = [0f32; 2 * WIDE + 1];
        let f = &mut f[..b - a];
        f.copy_from_slice(&self.mag[a..b]);
        let wide = median(f);
        let (w2, h2) = (wide * wide, held * held);
        w2 / (w2 + h2 + 1.0) * (wide / (self.mag[k] + 1.0)).min(1.0)
    }

    fn watch_mono(&mut self, mid: f32, side: f32) {
        // Averages over about two seconds; silence says nothing.
        if mid + side > 1e6 {
            self.mid_e += (mid - self.mid_e) * 0.012;
            self.side_e += (side - self.side_e) * 0.012;
        }
        let ratio = self.side_e / self.mid_e.max(1.0);
        let heard = self.fed >= self.n * 2 && self.mid_e > 1e5;
        self.is_mono = heard && ratio < if self.is_mono { 0.0015 } else { 0.0008 };
        MONO.store(self.is_mono, Ordering::Relaxed);
    }
}

impl Drop for Karaoke {
    fn drop(&mut self) {
        MONO.store(false, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: u32 = 44_100;

    fn tone(f: f32, i: usize) -> f32 {
        (2.0 * PI * f * i as f32 / SR as f32).sin()
    }

    /// Level of `f` Hz in one channel over the last second.
    fn level(x: &[[i16; 2]], ch: usize, f: f32) -> f32 {
        let x = &x[x.len() - SR as usize..];
        let (mut c, mut s) = (0f64, 0f64);
        for (i, v) in x.iter().enumerate() {
            let a = 2.0 * std::f64::consts::PI * f as f64 * i as f64 / SR as f64;
            c += v[ch] as f64 * a.cos();
            s += v[ch] as f64 * a.sin();
        }
        ((c * c + s * s).sqrt() * 2.0 / x.len() as f64) as f32
    }

    fn run(k: &mut Karaoke, secs: usize, f: impl Fn(usize) -> [f32; 2]) -> Vec<[i16; 2]> {
        (0..SR as usize * secs)
            .map(|i| {
                let v = f(i);
                let mut x = [v[0] as i16, v[1] as i16];
                k.process(&mut x);
                x
            })
            .collect()
    }

    /// Bass and voice in the middle, a guitar on each side.
    fn song(i: usize) -> [f32; 2] {
        let mid = 6000.0 * tone(70.0, i) + 5000.0 * tone(440.0, i) + 3000.0 * tone(880.0, i);
        [mid + 4000.0 * tone(1500.0, i), mid + 4000.0 * tone(2100.0, i)]
    }

    #[test]
    fn takes_the_centre_and_leaves_the_rest() {
        let mut k = Karaoke::new(SR, 1.0);
        let y = run(&mut k, 4, song);
        assert!(!k.is_mono);
        assert!(level(&y, 0, 440.0) < 5000.0 * 0.05, "voice {}", level(&y, 0, 440.0));
        assert!(level(&y, 1, 880.0) < 3000.0 * 0.05);
        assert!((level(&y, 0, 70.0) - 6000.0).abs() < 300.0, "bass {}", level(&y, 0, 70.0));
        assert!((level(&y, 0, 1500.0) - 4000.0).abs() < 400.0, "left {}", level(&y, 0, 1500.0));
        assert!((level(&y, 1, 2100.0) - 4000.0).abs() < 400.0);
        // Half way: the voice is quieter, not gone.
        k.set(0.5);
        let y = run(&mut k, 3, song);
        let v = level(&y, 0, 440.0);
        assert!((1800.0..3200.0).contains(&v), "half {v}");
    }

    #[test]
    fn off_gives_the_song_back_and_ends() {
        let mut k = Karaoke::new(SR, 1.0);
        run(&mut k, 2, song);
        assert!(!k.done());
        k.set(0.0);
        let y = run(&mut k, 2, song);
        assert!(k.done());
        for (i, v) in y.iter().enumerate().skip(y.len() - 1000) {
            let s = song(i);
            assert!((v[0] as f32 - s[0]).abs() <= 1.0 && (v[1] as f32 - s[1]).abs() <= 1.0);
        }
    }

    #[test]
    fn nothing_removed_sounds_the_same() {
        // Unity through the stage: the windows have to add up.
        let mut k = Karaoke::new(SR, 0.001);
        let y = run(&mut k, 3, song);
        for i in SR as usize * 2..SR as usize * 3 {
            let s = song(i - 4096);
            assert!((y[i][0] as f32 - s[0]).abs() < 40.0, "{i}: {} vs {}", y[i][0], s[0]);
        }
    }

    #[test]
    fn mono_is_left_alone() {
        let mut k = Karaoke::new(SR, 1.0);
        let y = run(&mut k, 5, |i| [5000.0 * tone(440.0, i); 2]);
        assert!(k.is_mono);
        assert!((level(&y, 0, 440.0) - 5000.0).abs() < 100.0, "{}", level(&y, 0, 440.0));
    }

    #[test]
    fn drum_hits_mostly_stay() {
        let noise = |i: usize| {
            let mut x = (i as u32).wrapping_mul(0x9e37_79b9) ^ 0x5bd1_e995;
            x ^= x >> 15;
            x = x.wrapping_mul(0x85eb_ca6b);
            x ^= x >> 13;
            (x as f32 / u32::MAX as f32 - 0.5) * 2.0
        };
        // A 30 ms burst in the centre twice a second, over quiet sides.
        let beat = move |i: usize| {
            let t = i % (SR as usize / 2);
            let hit = if t < 1300 { 12000.0 * noise(i) * (1.0 - t as f32 / 1300.0) } else { 0.0 };
            [hit + 600.0 * tone(1500.0, i), hit + 600.0 * tone(2100.0, i)]
        };
        let power = |y: &[[i16; 2]]| y.iter().map(|v| (v[0] as f64).powi(2)).sum::<f64>().sqrt();
        let dry: Vec<[i16; 2]> = (0..SR as usize * 4).map(|i| [beat(i)[0] as i16, 0]).collect();
        let y = run(&mut Karaoke::new(SR, 1.0), 4, beat);
        let kept = power(&y[SR as usize * 2..]) / power(&dry[SR as usize * 2..]);
        assert!(kept > 0.4, "kept {kept}");
    }
}
