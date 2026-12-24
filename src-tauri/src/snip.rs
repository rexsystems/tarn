//! A piece cut out of a song: ringtones, and the sound of a clip.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use symphonia::core::codecs::{CODEC_TYPE_AAC, CODEC_TYPE_NULL};
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

use crate::decode::GrowingBody;
use crate::models::Track;
use crate::App;

/// Phones take no more than this as a ringtone (iPhone: under 30 s).
pub const RING_MAX: f64 = 29.5;
pub const RING_MIN: f64 = 3.0;

/// A whole song, decoded.
pub struct Song {
    pub track: Track,
    pub rate: u32,
    /// Interleaved stereo.
    pub pcm: Vec<i16>,
}

pub async fn open(app: &App, track: Track) -> Result<Arc<Song>, String> {
    let bytes = bytes(app, &track.id).await?;
    tokio::task::spawn_blocking(move || {
        let (rate, pcm) = crate::separate::decode_all(GrowingBody::from_complete(bytes))?;
        Ok(Arc::new(Song { track, rate, pcm }))
    })
    .await
    .map_err(|e| e.to_string())?
}

pub async fn bytes(app: &App, id: &str) -> Result<Vec<u8>, String> {
    crate::export::audio_bytes(&app.ytm, id).await.map_err(|e| {
        crate::diag::log(format!("snip: {id}: {e:#}"));
        "Couldn't get the song's audio".to_string()
    })
}

impl Song {
    pub fn secs(&self) -> f64 {
        (self.pcm.len() / 2) as f64 / self.rate as f64
    }

    /// Loudness (RMS) of `n` equal parts, 0..=1 of the loudest.
    pub fn wave(&self, n: usize) -> Vec<f32> {
        let frames = self.pcm.len() / 2;
        let part = (frames / n.max(1)).max(1);
        let mut v: Vec<f32> = (0..n)
            .map(|i| {
                let p = &self.pcm[(i * part * 2).min(self.pcm.len())..((i + 1) * part * 2).min(self.pcm.len())];
                (p.iter().step_by(7).map(|x| (*x as f32).powi(2)).sum::<f32>() / (p.len() / 7).max(1) as f32).sqrt()
            })
            .collect();
        let top = v.iter().cloned().fold(1.0, f32::max);
        v.iter_mut().for_each(|x| *x /= top);
        v
    }

    /// Where a ringtone of `len` seconds would start best: the loudest stretch
    /// (mostly the chorus), from where the sound jumps up.
    pub fn best_start(&self, len: f64) -> f64 {
        const STEP: f64 = 0.05;
        let n = (self.secs() / STEP) as usize;
        let span = (len / STEP) as usize;
        if n <= span + 1 {
            return 0.0;
        }
        let w = self.wave(n);
        let mut sum = 0f32;
        let sums: Vec<f32> = std::iter::once(0.0).chain(w.iter().map(|x| {
            sum += x * x;
            sum
        })).collect();
        let k = (0..n - span).max_by(|a, b| (sums[a + span] - sums[*a]).total_cmp(&(sums[b + span] - sums[*b]))).unwrap_or(0);
        // The sharpest rise within a second and a half.
        let rise = |i: usize| w[i..(i + 3).min(n)].iter().sum::<f32>() - w[i.saturating_sub(3)..i].iter().sum::<f32>();
        let near = k.saturating_sub(30).max(3)..(k + 30).min(n - span);
        near.max_by(|a, b| rise(*a).total_cmp(&rise(*b))).unwrap_or(k) as f64 * STEP
    }

    /// The piece as interleaved floats, faded at both ends.
    pub fn cut(&self, from: f64, to: f64, fade_in: f64, fade_out: f64) -> Vec<f32> {
        let at = |s: f64| ((s.max(0.0) * self.rate as f64) as usize).min(self.pcm.len() / 2);
        let (a, b) = (at(from), at(to).max(at(from)));
        let n = b - a;
        let (fi, fo) = ((fade_in * self.rate as f64).max(1.0), (fade_out * self.rate as f64).max(1.0));
        self.pcm[a * 2..b * 2]
            .chunks_exact(2)
            .enumerate()
            .flat_map(|(i, f)| {
                let g = ((i as f64 / fi).min((n - 1 - i) as f64 / fo)).min(1.0);
                let g = (g * std::f64::consts::FRAC_PI_2).sin() as f32 / 32768.0;
                [f[0] as f32 * g, f[1] as f32 * g]
            })
            .collect()
    }

    /// Saves the piece as an MP3 with the song's name and cover.
    pub fn save_ringtone(&self, from: f64, to: f64, fades: bool, cover: Option<Vec<u8>>) -> Result<PathBuf, String> {
        let to = to.min(from + RING_MAX);
        let (fi, fo) = if fades { (0.25, 1.5) } else { (0.004, 0.02) };
        let x = self.cut(from, to, fi, fo);
        let (l, r): (Vec<f32>, Vec<f32>) = x.chunks_exact(2).map(|f| (f[0], f[1])).unzip();
        let mut t = self.track.clone();
        t.id = String::new();
        t.album = Some("Tarn ringtones".into());
        let dir = crate::export::base_dir().join("Ringtones");
        let path = free_name(&dir, &file_stem(&self.track), "mp3");
        let say = |e: anyhow::Error| {
            crate::diag::log(format!("ringtone: {e:#}"));
            "Couldn't save the ringtone".to_string()
        };
        let mp3 = crate::export::encode(&l, &r, self.rate).map_err(say)?;
        crate::export::write_song(&path, &mp3, &t, cover).map_err(say)?;
        Ok(path)
    }
}

/// "Artist - Title" without "(Official Video)" and the like.
pub fn file_stem(t: &Track) -> String {
    let title = t.title.split([' ']).collect::<Vec<_>>().join(" ");
    let title = title.split_once(" (").map_or(title.as_str(), |(a, _)| a).trim();
    let title = if title.is_empty() { t.title.as_str() } else { title };
    let s = match t.artists.first() {
        Some(a) => format!("{a} - {title}"),
        None => title.to_string(),
    };
    crate::export::sanitize(&s)
}

/// `name.ext` in `dir`, or "name (2).ext" and so on when there is one already.
pub fn free_name(dir: &Path, name: &str, ext: &str) -> PathBuf {
    let first = dir.join(format!("{name}.{ext}"));
    if !first.exists() {
        return first;
    }
    (2..).map(|n| dir.join(format!("{name} ({n}).{ext}"))).find(|p| !p.exists()).unwrap_or(first)
}

/// The sound of a clip, in frames that go into an MP4 as they are.
pub struct Sound {
    /// The AAC decoder setup; None: the frames are MP3.
    pub asc: Option<Vec<u8>>,
    pub rate: u32,
    pub channels: u16,
    /// Samples in a frame.
    pub step: u32,
    pub frames: Vec<Vec<u8>>,
}

impl Sound {
    pub fn secs(&self) -> f64 {
        self.frames.len() as f64 * self.step as f64 / self.rate as f64
    }
}

/// Cuts `from..to` seconds out of a song file. AAC (what YouTube has) is taken
/// as it is, everything else is made into MP3.
pub fn sound(bytes: Vec<u8>, from: f64, to: f64) -> Result<Sound, String> {
    if let Some(s) = aac(&bytes, from, to) {
        return Ok(s);
    }
    let (rate, pcm) = crate::separate::decode_all(GrowingBody::from_complete(bytes))?;
    let song = Song { track: Track::default(), rate, pcm };
    let x = song.cut(from, to, 0.05, 0.4);
    let (l, r): (Vec<f32>, Vec<f32>) = x.chunks_exact(2).map(|f| (f[0], f[1])).unzip();
    let mp3 = crate::export::encode(&l, &r, rate).map_err(|e| e.to_string())?;
    let frames = mp3_frames(&mp3);
    let step = if rate >= 32000 { 1152 } else { 576 };
    if frames.is_empty() {
        return Err("Couldn't read the song's audio".into());
    }
    Ok(Sound { asc: None, rate, channels: 2, step, frames })
}

fn aac(bytes: &[u8], from: f64, to: f64) -> Option<Sound> {
    let src = MediaSourceStream::new(Box::new(std::io::Cursor::new(bytes.to_vec())), Default::default());
    let mut f = symphonia::default::get_probe().format(&Hint::new(), src, &FormatOptions::default(), &MetadataOptions::default()).ok()?.format;
    let t = f.tracks().iter().find(|t| t.codec_params.codec != CODEC_TYPE_NULL)?;
    if t.codec_params.codec != CODEC_TYPE_AAC {
        return None;
    }
    let id = t.id;
    let asc = t.codec_params.extra_data.as_ref()?.to_vec();
    let (rate, channels) = asc_format(&asc)?;
    let base = t.codec_params.time_base?;
    let mut frames = vec![];
    while let Ok(p) = f.next_packet() {
        if p.track_id() != id {
            continue;
        }
        let at = base.calc_time(p.ts());
        let at = at.seconds as f64 + at.frac;
        if at >= to {
            break;
        }
        if at >= from - 0.5 / 43.0 {
            frames.push(p.data.to_vec());
        }
    }
    (!frames.is_empty()).then_some(Sound { asc: Some(asc), rate, channels, step: 1024, frames })
}

/// Rate and channels of an AudioSpecificConfig. Only plain AAC-LC: with SBR a
/// frame holds twice as much.
fn asc_format(asc: &[u8]) -> Option<(u32, u16)> {
    const RATES: [u32; 13] = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350];
    let (a, b) = (*asc.first()? as u32, *asc.get(1)? as u32);
    if a >> 3 != 2 {
        return None;
    }
    let rate = *RATES.get(((a & 7) << 1 | b >> 7) as usize)?;
    let ch = (b >> 3 & 15) as u16;
    ((1..=2).contains(&ch) && rate >= 32000).then_some((rate, ch))
}

/// Splits an MP3 stream (layer III) into its frames.
fn mp3_frames(b: &[u8]) -> Vec<Vec<u8>> {
    const V1: [u32; 15] = [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320];
    const V2: [u32; 15] = [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];
    let mut out = vec![];
    let mut i = 0;
    while i + 4 <= b.len() {
        if b[i] != 0xff || b[i + 1] & 0xe6 != 0xe2 {
            i += 1;
            continue;
        }
        let v1 = b[i + 1] & 0x18 == 0x18;
        let rate = [44100, 48000, 32000, 0][(b[i + 2] >> 2 & 3) as usize] / match b[i + 1] >> 3 & 3 { 3 => 1, 2 => 2, _ => 4 };
        let kbps = *(if v1 { &V1 } else { &V2 }).get((b[i + 2] >> 4) as usize).unwrap_or(&0);
        if rate == 0 || kbps == 0 {
            i += 1;
            continue;
        }
        let len = ((if v1 { 144_000 } else { 72_000 }) * kbps / rate + (b[i + 2] >> 1 & 1) as u32) as usize;
        if i + len > b.len() {
            break;
        }
        out.push(b[i..i + len].to_vec());
        i += len;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(secs: usize, loud: std::ops::Range<usize>) -> Song {
        let rate = 44100;
        let pcm = (0..secs * rate)
            .flat_map(|i| {
                let a = if loud.contains(&(i / rate)) { 20000.0 } else { 4000.0 };
                [((i as f32 * 0.06).sin() * a) as i16; 2]
            })
            .collect();
        Song { track: Track { title: "A song (Official Video)".into(), artists: vec!["Some/one".into()], ..Default::default() }, rate: rate as u32, pcm }
    }

    #[test]
    fn starts_at_the_loud_part() {
        let s = song(90, 40..72);
        let a = s.best_start(25.0);
        // Any start that keeps it inside would be as loud: the jump decides.
        assert!((39.8..=47.1).contains(&a), "{a}");
        assert_eq!(song(20, 0..5).best_start(25.0), 0.0);
        let x = s.cut(40.0, 50.0, 0.25, 1.5);
        assert_eq!(x.len(), 441000 * 2);
        let peak = |a: usize| x[a * 2..(a + 2000) * 2].iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!(peak(0) < 0.2 && peak(200000) > 0.55 && peak(438900) < 0.15);
        assert_eq!(file_stem(&s.track), "Some_one - A song");
    }

    #[test]
    fn mp3_in_frames() {
        let s = song(3, 0..3);
        let x = s.cut(0.0, 3.0, 0.1, 0.1);
        let (l, r): (Vec<f32>, Vec<f32>) = x.chunks_exact(2).map(|f| (f[0], f[1])).unzip();
        let mp3 = crate::export::encode(&l, &r, 44100).unwrap();
        let f = mp3_frames(&mp3);
        assert_eq!(f.iter().map(Vec::len).sum::<usize>(), mp3.len());
        let secs = f.len() as f64 * 1152.0 / 44100.0;
        assert!((3.0..3.2).contains(&secs), "{secs}");
        assert_eq!(asc_format(&[0x12, 0x10]), Some((44100, 2)));
        assert_eq!(asc_format(&[0x11, 0x90]), Some((48000, 2)));
        assert_eq!(asc_format(&[0x2b, 0x92]), None);
    }
}
