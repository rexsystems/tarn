//! Puts the voice of one song over the music of another.

use super::fit::{fits, Fit};
use super::hear::{hear, Heard};
use crate::transition::{soft_clip, Biquad};

/// A song and its voice, both interleaved stereo.
pub struct Song {
    pub rate: u32,
    pub mix: Vec<i16>,
    pub voice: Vec<i16>,
}

pub struct Made {
    pub rate: u32,
    /// -1..1.
    pub left: Vec<f32>,
    pub right: Vec<f32>,
    pub fit: Fit,
    /// How many ways there were to choose from.
    pub ways: usize,
    pub speed: f64,
}

/// `nth` picks among the ways the two go together, best first.
pub fn make(v: &Song, m: &Song, nth: usize, stop: &dyn Fn() -> bool, progress: &dyn Fn(f32)) -> Result<Made, String> {
    let hv = hear(v.rate, &v.mix, &v.voice, false)?;
    progress(0.15);
    if stop() {
        return Err("cancelled".into());
    }
    if hv.sung <= 0.0 {
        return Err("Couldn't find a voice in the first song".into());
    }
    let hm = hear(m.rate, &m.mix, &m.voice, true)?;
    progress(0.3);
    let all = fits(&hv, &hm);
    let fit = all.get(nth % all.len().max(1)).cloned().ok_or("These two songs don't fit together")?;
    let speed = fit.speed(&hm);
    let frames = m.mix.len() / 2;
    let clean = clear_voice(v, &hv);
    let semis = fit.shift as f32 + hm.tuning - hv.tuning;
    let voice = super::bend::bend(&clean, v.rate, m.rate, frames, semis, path(&fit, &hm), stop, &|p| progress(0.3 + 0.6 * p)).ok_or("cancelled")?;
    let (from, to) = keep(&fit, &hv, &hm);
    let (left, right) = blend(m, &hm, &hv, &voice, from, to);
    progress(1.0);
    crate::diag::log(format!(
        "mashup: voice {:.1} bpm, music {:.1} bpm, x{speed:.3}, {semis:+.2} semitones, offset {}, score {:.2}, way {} of {}",
        hv.bpm(),
        hm.bpm(),
        fit.offset,
        fit.score,
        nth % all.len() + 1,
        all.len()
    ));
    Ok(Made { rate: m.rate, left, right, fit, ways: all.len(), speed })
}

/// Which second of the voice is heard at a second of the music.
pub fn path<'a>(fit: &'a Fit, m: &'a Heard) -> impl Fn(f64) -> f64 + 'a {
    let along = |b: &[f64], at: f64| {
        // Past either end the pulse just goes on.
        let i = (at.floor() as i64).clamp(0, b.len() as i64 - 2) as usize;
        b[i] + (b[i + 1] - b[i]) * (at - i as f64)
    };
    move |t| {
        let b = &m.beats;
        let j = b.partition_point(|x| *x <= t).clamp(1, b.len() - 1) - 1;
        let beat = j as f64 + (t - b[j]) / (b[j + 1] - b[j]);
        along(&fit.beats, beat - fit.offset as f64)
    }
}

/// The voice without the rumble and the traces of its own song that are left
/// between the lines, which would play out of time.
fn clear_voice(v: &Song, h: &Heard) -> Vec<f32> {
    let step = v.rate as usize / 100;
    let floor = h.sung * 0.022;
    let loud: Vec<bool> = v
        .voice
        .chunks(step * 2)
        .map(|c| {
            let e: f64 = c.iter().map(|s| (*s as f64 / 32768.0).powi(2)).sum();
            (e / c.len().max(1) as f64).sqrt() as f32 > floor
        })
        .collect();
    // Open a little early and close late, so no word loses its edges.
    let open: Vec<f32> = (0..loud.len()).map(|i| loud[i.saturating_sub(18)..(i + 4).min(loud.len())].iter().any(|l| *l) as u8 as f32).collect();
    let mut cut = [Biquad::default(); 2];
    cut.iter_mut().for_each(|b| b.set_highpass(90.0, v.rate as f32));
    let mut g = 0.0f32;
    let mut out = Vec::with_capacity(v.voice.len());
    for (i, f) in v.voice.chunks_exact(2).enumerate() {
        g += (open.get(i / step).copied().unwrap_or(0.0) - g) * 0.0015;
        for ch in 0..2 {
            out.push(cut[ch].process(f[ch] as f32 / 32768.0) * g);
        }
    }
    out
}

/// The part worth hearing, in seconds of the music: not a minute of music
/// before the first word, nor half a song after the last one.
fn keep(fit: &Fit, v: &Heard, m: &Heard) -> (f64, f64) {
    let own = fit.beats.len() as f64 / v.beats.len() as f64;
    let sung: Vec<i64> = (0..v.beats.len()).filter(|i| v.sings(*i)).map(|i| (i as f64 * own) as i64 + fit.offset).filter(|j| (0..m.beats.len() as i64).contains(j)).collect();
    let (Some(first), Some(last)) = (sung.first(), sung.last()) else { return (0.0, m.secs) };
    let beat = |j: i64| m.beats[j.clamp(0, m.beats.len() as i64 - 1) as usize];
    let from = if beat(*first) > 40.0 { beat(first - 32 - (first - m.bar as i64).rem_euclid(4)) } else { 0.0 };
    let end = beat(last + 20 - (last - m.bar as i64).rem_euclid(4));
    let to = if m.secs - end > 25.0 { end } else { m.secs };
    (from.max(0.0), to)
}

fn blend(m: &Song, hm: &Heard, hv: &Heard, voice: &[f32], from: f64, to: f64) -> (Vec<f32>, Vec<f32>) {
    let rate = m.rate as f64;
    let under: f32 = {
        let e: f64 = m.mix.iter().zip(&m.voice).step_by(7).map(|(a, b)| ((*a as f64 - *b as f64) / 32768.0).powi(2)).sum();
        (e / (m.mix.len() / 7).max(1) as f64).sqrt() as f32
    };
    // As loud as whoever sang there before, within what keeps a voice on top of
    // the music without drowning it. What little the model hears in an
    // instrumental says nothing.
    let aim = hm.sung.clamp(under * 0.8, under * 1.5);
    let gain = (aim / hv.sung.max(1e-4)).clamp(0.2, 5.0);
    let (a, b) = ((from * rate) as usize, ((to * rate) as usize).min(m.mix.len() / 2));
    let beat = 60.0 / hm.bpm() * rate;
    let (rise, fall) = (if a > 0 { beat } else { 1.0 }, if b < m.mix.len() / 2 { beat * 8.0 } else { 1.0 });
    let mut out = [Vec::with_capacity(b - a), Vec::with_capacity(b - a)];
    let mut top = 0.0f32;
    for i in a..b {
        let edge = ((i - a) as f64 / rise).min((b - i) as f64 / fall).clamp(0.0, 1.0) as f32;
        let edge = (edge * std::f32::consts::FRAC_PI_2).sin();
        for (ch, o) in out.iter_mut().enumerate() {
            let k = i * 2 + ch;
            let music = m.mix[k] as f32 - m.voice.get(k).copied().unwrap_or(0) as f32;
            let s = (music + voice.get(k).copied().unwrap_or(0.0) * gain * 32768.0) * edge;
            top = top.max(s.abs());
            o.push(s);
        }
    }
    // Room for both, and the last peaks bent rather than cut.
    let fit = (i16::MAX as f32 * 1.12 / top.max(1.0)).min(1.0);
    let [mut l, mut r] = out;
    for s in l.iter_mut().chain(r.iter_mut()) {
        *s = soft_clip(*s * fit) / 32768.0;
    }
    (l, r)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::f64::consts::TAU;

    /// A made-up song: drums, bass and chords, and a voice that sings whole
    /// notes of the melody on the beat, from bar 8 to the last but four.
    pub(crate) fn song(rate: u32, bpm: f64, key: i32, bars: usize, lead: f64, cents: f64) -> Song {
        let beat = 60.0 / bpm;
        let secs = lead + bars as f64 * 4.0 * beat + 1.0;
        let n = (secs * rate as f64) as usize;
        let hz = |note: i32| 440.0 * 2f64.powf(((note + key) as f64 - 69.0 + cents / 100.0) / 12.0);
        // I V vi IV, and a tune over it.
        let roots = [48, 55, 57, 53];
        let third = [4, 4, 3, 4];
        let tune = [64, 67, 72, 71, 67, 74, 71, 67, 69, 72, 76, 72, 65, 69, 72, 69];
        let (mut mix, mut voice) = (Vec::with_capacity(n * 2), Vec::with_capacity(n * 2));
        let mut seed = 1u32;
        for i in 0..n {
            let t = i as f64 / rate as f64 - lead;
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let noise = seed as f64 / u32::MAX as f64 * 2.0 - 1.0;
            let (mut m, mut v) = (0.0, 0.0);
            let b = t / beat;
            if t >= 0.0 && b < bars as f64 * 4.0 {
                let (k, x) = (b as usize, b.fract() * beat);
                let bar = k / 4 % 4;
                m += (TAU * (50.0 * x + 6.0 * (1.0 - (-x * 30.0).exp()))).sin() * (-x * 14.0).exp() * if k % 4 == 0 { 0.5 } else { 0.35 };
                if k % 2 == 1 {
                    m += noise * (-x * 25.0).exp() * 0.25;
                }
                m += noise * (-(b * 2.0).fract() * beat * 45.0).exp() * 0.06;
                let c = [0, third[bar], 7];
                m += c.iter().map(|d| (1..5).map(|h| (TAU * hz(roots[bar] + 12 + d) * h as f64 * t).sin() / h as f64).sum::<f64>()).sum::<f64>() * 0.035;
                m += (TAU * hz(roots[bar] - 12) * t).sin() * 0.12;
                if k >= 32 && k / 4 + 4 < bars && k / 16 % 4 != 3 {
                    let f = hz(tune[k % 16]);
                    let e = (x * 40.0).min(1.0) * ((beat - x) * 25.0).clamp(0.0, 1.0);
                    v = (1..12).map(|h| (TAU * f * h as f64 * t).sin() / h as f64 * if h < 5 { 1.0 } else { 0.4 }).sum::<f64>() * 0.11 * e;
                }
            }
            let q = |x: f64| (x * 32000.0).clamp(-32768.0, 32767.0) as i16;
            mix.extend([q(m + v); 2]);
            voice.extend([q(v); 2]);
        }
        Song { rate, mix, voice }
    }

    #[test]
    fn hears_the_beat_the_bar_and_the_tuning() {
        for (bpm, lead, cents) in [(92.0, 0.7, 0.0), (128.0, 1.3, 30.0), (111.3, 0.2, -25.0)] {
            let s = song(44100, bpm, 0, 40, lead, cents);
            let h = hear(s.rate, &s.mix, &s.voice, true).unwrap();
            assert!((h.bpm() - bpm).abs() < 0.3, "{bpm}: {}", h.bpm());
            let beat = 60.0 / bpm;
            // On the beat (the measure sits a little early, the same for all).
            let off: Vec<f64> = h.beats[20..100].iter().map(|b| ((b - lead) / beat + 0.5).rem_euclid(1.0) - 0.5).collect();
            let mean = off.iter().sum::<f64>() / off.len() as f64 * beat;
            assert!(mean.abs() < 0.035 && off.iter().all(|o| (o * beat - mean).abs() < 0.006), "{bpm}: {mean}");
            let first = ((h.beats[h.bar + 40] - lead) / beat).round() as i64;
            assert_eq!(first.rem_euclid(4), 0, "{bpm}: bars");
            assert!((h.tuning * 100.0 - cents as f32).abs() < 6.0, "{cents}: {}", h.tuning);
        }
    }

    #[test]
    fn the_voice_lands_on_the_beat_and_in_key() {
        // 100 bpm in C under a voice from 108 bpm in Bb, a little flat.
        let music = song(44100, 100.0, 0, 36, 0.5, 0.0);
        let singer = song(48000, 108.0, -2, 32, 1.1, -20.0);
        let hv = hear(singer.rate, &singer.mix, &singer.voice, false).unwrap();
        let hm = hear(music.rate, &music.mix, &music.voice, true).unwrap();
        let all = fits(&hv, &hm);
        let f = &all[0];
        assert_eq!(f.shift, 2, "{:?}", all.iter().map(|f| (f.offset, f.shift, f.score)).collect::<Vec<_>>());
        assert!((f.speed(&hm) - 100.0 / 108.0).abs() < 0.005, "{}", f.speed(&hm));
        // A bar of one starts with a bar of the other, on the same chord.
        let p = path(f, &hm);
        let beat = (p(0.5 + 40.0 * 0.6) - 1.1) / (60.0 / 108.0);
        assert!((beat - beat.round()).abs() < 0.03, "{beat}");
        assert_eq!(beat.round() as i64 % 16, 40 % 16, "{beat}");
        let made = make(&singer, &music, 0, &|| false, &|_| {}).unwrap();
        assert!(made.left.iter().all(|s| s.abs() <= 1.0) && made.ways >= 2);
        assert!(made.left.len() as f64 / 44100.0 > 50.0);
    }

    #[test]
    fn counts_double_time() {
        let music = song(44100, 140.0, 0, 64, 0.3, 0.0);
        let singer = song(44100, 72.0, 0, 32, 0.3, 0.0);
        let hv = hear(singer.rate, &singer.mix, &singer.voice, false).unwrap();
        let hm = hear(music.rate, &music.mix, &music.voice, true).unwrap();
        let f = &fits(&hv, &hm)[0];
        // However each was counted, the voice hardly changes pace.
        assert!((f.speed(&hm) - 70.0 / 72.0).abs() < 0.01, "{} {} {}", f.speed(&hm), hv.bpm(), hm.bpm());
    }

    #[test]
    fn guesses_who_goes_with_whom() {
        use crate::key::Key;
        let k = |tonic, minor| Some(Key { tonic, minor, confidence: 1.0 });
        let g = |a: (f64, u8, bool), b: (f64, u8, bool)| super::super::fit::guess((Some(a.0), k(a.1, a.2)), (Some(b.0), k(b.1, b.2))).unwrap();
        let twin = g((120.0, 0, false), (121.0, 0, false));
        assert!(twin > 0.95);
        assert!(g((120.0, 0, false), (61.0, 2, false)) > 0.7, "half time, two up");
        assert!(g((120.0, 0, false), (121.0, 6, false)) < twin);
        assert!(g((120.0, 0, false), (88.0, 0, false)) < 0.1);
    }
}
