//! Where the voice of one song goes over the music of another: how its beats
//! map onto the other's, how many semitones it moves, and how good that is.

use super::hear::Heard;

#[derive(Clone, Debug, PartialEq)]
pub struct Fit {
    /// Beats of the voice's song, in its own seconds, at the other's pace
    /// (halved or doubled when that is closer).
    pub beats: Vec<f64>,
    /// Beat `i` of the voice falls on beat `i + offset` of the music.
    pub offset: i64,
    /// Whole semitones the voice moves, tuning aside.
    pub shift: i32,
    pub score: f32,
}

impl Fit {
    /// How much faster the voice gets.
    pub fn speed(&self, music: &Heard) -> f64 {
        let own = (self.beats[self.beats.len() - 1] - self.beats[0]) / (self.beats.len() - 1) as f64;
        own / (60.0 / music.bpm())
    }
}

/// The voice at the pace of the music: as it is, or counted twice as fast or
/// half as fast. Also which source beat each new one starts from.
fn paced(v: &Heard, m: &Heard) -> (Vec<f64>, usize, Vec<usize>) {
    let off = |k: f64| (m.bpm() / (v.bpm() * k)).log2().abs();
    if off(2.0) < off(1.0) && off(2.0) < off(0.5) {
        let mut beats = vec![];
        let mut src = vec![];
        for i in 0..v.beats.len() {
            let next = v.beats.get(i + 1).copied().unwrap_or(2.0 * v.beats[i] - v.beats[i - 1]);
            beats.extend([v.beats[i], (v.beats[i] + next) / 2.0]);
            src.extend([i, i]);
        }
        (beats, v.bar * 2 % 4, src)
    } else if off(0.5) < off(1.0) {
        // Every other beat, the ones bars start on.
        let from = v.bar % 2;
        let src: Vec<usize> = (from..v.beats.len()).step_by(2).collect();
        (src.iter().map(|i| v.beats[*i]).collect(), (v.bar - from) / 2, src)
    } else {
        (v.beats.clone(), v.bar, (0..v.beats.len()).collect())
    }
}

/// Every good way to put the voice of `v` over the music of `m`, best first,
/// each at another place in the song.
pub fn fits(v: &Heard, m: &Heard) -> Vec<Fit> {
    let (beats, bar, src) = paced(v, m);
    if v.sung <= 0.0 || beats.len() < 16 || m.beats.len() < 16 {
        return vec![];
    }
    let sings: Vec<bool> = src.iter().map(|i| v.sings(*i)).collect();
    let total = sings.iter().filter(|s| **s).count().max(1) as f32;
    let there: Vec<bool> = (0..m.beats.len()).map(|i| m.sings(i)).collect();
    let share = there.iter().filter(|s| **s).count() as f32 / there.len() as f32;

    // Harmony by bar: a single beat says little.
    let bars = |n: usize, start: usize, c: &dyn Fn(usize) -> [f32; 12]| -> Vec<[f32; 12]> {
        (0..(n - start) / 4)
            .map(|b| {
                let mut s = [0.0f32; 12];
                for k in 0..4 {
                    for (a, x) in s.iter_mut().zip(c(start + b * 4 + k)) {
                        *a += x;
                    }
                }
                let len = s.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-6);
                s.map(|x| x / len)
            })
            .collect()
    };
    let vb = bars(beats.len(), bar, &|i| v.chroma[src[i]]);
    let mb = bars(m.beats.len(), m.bar, &|i| m.chroma[i]);
    let sung_bars: Vec<f32> = (0..vb.len()).map(|b| (0..4).filter(|k| sings[bar + b * 4 + k]).count() as f32 / 4.0).collect();

    let mut all: Vec<Fit> = vec![];
    for d in -(vb.len() as i64) + 4..=mb.len() as i64 - 4 {
        let offset = d * 4 + m.bar as i64 - bar as i64;
        // Sung beats that have music under them.
        let (mut inside, mut both) = (0.0f32, 0.0f32);
        for (i, _) in sings.iter().enumerate().filter(|(_, s)| **s) {
            if let Some(t) = usize::try_from(i as i64 + offset).ok().and_then(|j| there.get(j)) {
                inside += 1.0;
                both += *t as u8 as f32;
            }
        }
        let kept = inside / total;
        if kept < 0.5 {
            continue;
        }
        // Sung where the other one was sung: verses and choruses line up.
        let together = if share > 0.05 && share < 0.98 { both / inside.max(1.0) - share } else { 0.0 };
        let mut best: Option<(f32, i32)> = None;
        for shift in -6i32..=6 {
            let (mut s, mut w) = (0.0f32, 0.0f32);
            for (b, c) in vb.iter().enumerate().filter(|(b, _)| sung_bars[*b] > 0.0) {
                let Some(o) = usize::try_from(b as i64 + d).ok().and_then(|j| mb.get(j)) else { continue };
                let same: f32 = (0..12).map(|k| c[k] * o[(k as i32 + shift).rem_euclid(12) as usize]).sum();
                s += same * sung_bars[b];
                w += sung_bars[b];
            }
            // A voice moved far stops sounding like itself.
            let far = shift.unsigned_abs() as f32;
            let score = s / w.max(1.0) - 0.02 * far - 0.06 * (far - 3.0).max(0.0);
            if best.is_none_or(|b| score > b.0) {
                best = Some((score, shift));
            }
        }
        let Some((harmony, shift)) = best else { continue };
        all.push(Fit { beats: vec![], offset, shift, score: harmony + 0.5 * together + 0.6 * kept });
    }
    all.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut out: Vec<Fit> = vec![];
    for f in all {
        if out.iter().all(|o| (o.offset - f.offset).abs() >= 16) {
            out.push(Fit { beats: beats.clone(), ..f });
        }
        if out.len() == 8 {
            break;
        }
    }
    out
}

/// How well two songs would go together going by tempo and key alone, 0..=1.
pub fn guess(voice: (Option<f64>, Option<crate::key::Key>), music: (Option<f64>, Option<crate::key::Key>)) -> Option<f32> {
    let (a, b) = (voice.0?, music.0?);
    if a <= 0.0 || b <= 0.0 {
        return None;
    }
    let off = [0.5, 1.0, 2.0].map(|k| (b / (a * k)).log2().abs()).into_iter().fold(f64::MAX, f64::min) as f32;
    // 3% can't be heard, 12% can, and past 25% a voice sounds broken.
    let tempo = 1.0 - (off / 0.33).min(1.0);
    let key = match (voice.1, music.1) {
        (Some(x), Some(y)) => {
            // Moved to the same key, or to its relative one.
            let home = |k: &crate::key::Key| (k.tonic as i32 + if k.minor { 3 } else { 0 }) % 12;
            let d = (home(&y) - home(&x)).rem_euclid(12);
            let d = d.min(12 - d) as f32;
            1.0 - d / 6.0 * 0.8 - if x.minor != y.minor { 0.1 } else { 0.0 }
        }
        _ => 0.5,
    };
    Some((tempo * (0.55 + 0.45 * key)).clamp(0.0, 1.0))
}
