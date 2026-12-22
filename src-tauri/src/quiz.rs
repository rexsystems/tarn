//! "Guess the song": plays a few seconds from the middle of a song on an
//! output of its own, so the queue, the history and scrobbling never hear
//! about it.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use rodio::Source;

use crate::decode::{GrowingBody, Pull};

/// Bumped by every play and stop; an older clip fades out and ends.
static RUN: AtomicU64 = AtomicU64::new(0);

struct Clip {
    samples: Vec<i16>,
    sr: u32,
    ch: u16,
}

pub fn stop() {
    RUN.fetch_add(1, Ordering::SeqCst);
}

/// Gets the song onto the disk, so its round starts without a wait.
pub async fn prepare(app: &crate::App, id: &str) -> Result<(), String> {
    app.ytm.prefetch(id).await;
    if app.ytm.cache.has_complete(id) {
        Ok(())
    } else {
        Err("Couldn't load this song".into())
    }
}

/// Plays `secs` of the song from `at`. Returns once it is audible.
pub async fn play(app: &crate::App, id: &str, at: f64, secs: f64) -> Result<(), String> {
    if crate::netaudio::enabled() {
        return Err("The game needs the app itself".into());
    }
    let run = RUN.fetch_add(1, Ordering::SeqCst) + 1;
    prepare(app, id).await?;
    let bytes = app.ytm.cache.read_complete(id).ok_or("Couldn't load this song")?;
    let (at, secs) = (if at.is_finite() { at.max(0.0) } else { 0.0 }, secs.clamp(1.0, 30.0));
    let clip = tokio::task::spawn_blocking(move || cut(GrowingBody::from_complete(bytes), at, secs))
        .await
        .map_err(|e| e.to_string())?
        .ok_or("Couldn't play this song")?;
    if RUN.load(Ordering::SeqCst) != run {
        return Err("stopped".into());
    }
    let volume = app.player.volume();
    let (tx, rx) = tokio::sync::oneshot::channel();
    // The stream can't leave the thread that opened it.
    std::thread::spawn(move || {
        let Some((_stream, handle, _)) = crate::output::open(crate::output::prefs().0.as_deref()) else {
            let _ = tx.send(false);
            return;
        };
        let Ok(sink) = rodio::Sink::try_new(&handle) else {
            let _ = tx.send(false);
            return;
        };
        sink.set_volume(volume);
        sink.append(rodio::buffer::SamplesBuffer::new(clip.ch, clip.sr, clip.samples));
        let _ = tx.send(true);
        while !sink.empty() {
            if RUN.load(Ordering::SeqCst) != run {
                for i in (0..10).rev() {
                    sink.set_volume(volume * i as f32 / 10.0);
                    std::thread::sleep(Duration::from_millis(12));
                }
                break;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
    });
    match rx.await {
        Ok(true) => Ok(()),
        _ => Err("No sound output".into()),
    }
}

/// `secs` of audio from `at`, faded at both ends and brought to about the same
/// loudness as every other clip.
fn cut(body: Arc<GrowingBody>, at: f64, secs: f64) -> Option<Clip> {
    let mut src = crate::decode::open(body, at).ok()?;
    let (sr, ch) = (src.sample_rate().max(1), src.channels().max(1));
    let want = (secs * sr as f64) as usize * ch as usize;
    let mut out = Vec::with_capacity(want);
    while out.len() < want {
        match src.pull() {
            Pull::Sample(v) => out.push(v),
            _ => break,
        }
    }
    out.truncate(out.len() / ch as usize * ch as usize);
    if out.len() < sr as usize * ch as usize {
        return None;
    }
    let rms = (out.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / out.len() as f64).sqrt();
    let peak = out.iter().map(|v| (*v as i32).abs()).max().unwrap_or(1).max(1) as f64;
    let gain = (4500.0 / rms.max(1.0)).min(32000.0 / peak).min(4.0);
    let frames = out.len() / ch as usize;
    let fade = (sr as usize / 5).min(frames / 2) as f64;
    for (f, frame) in out.chunks_exact_mut(ch as usize).enumerate() {
        let g = gain * (f as f64 / fade).min((frames - f) as f64 / fade).min(1.0);
        frame.iter_mut().for_each(|v| *v = (*v as f64 * g) as i16);
    }
    Some(Clip { samples: out, sr, ch })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mono 16-bit WAV of a quiet tone.
    fn wav(secs: u32) -> Vec<u8> {
        let (sr, n) = (22_050u32, 22_050 * secs);
        let mut b = Vec::new();
        b.extend(b"RIFF");
        b.extend((36 + n * 2).to_le_bytes());
        b.extend(b"WAVEfmt ");
        b.extend(16u32.to_le_bytes());
        b.extend([1, 0, 1, 0]);
        b.extend(sr.to_le_bytes());
        b.extend((sr * 2).to_le_bytes());
        b.extend([2, 0, 16, 0]);
        b.extend(b"data");
        b.extend((n * 2).to_le_bytes());
        for i in 0..n {
            b.extend((((i as f32 * 0.1).sin() * 2000.0) as i16).to_le_bytes());
        }
        b
    }

    #[test]
    fn cuts_a_faded_levelled_clip() {
        let c = cut(GrowingBody::from_complete(wav(20)), 5.0, 3.0).unwrap();
        let n = c.samples.len();
        assert_eq!((c.sr, n), (22_050, 66_150 * c.ch as usize));
        assert!(c.samples[0].abs() < 50 && c.samples[n - 1].abs() < 50);
        let mid = &c.samples[n / 3..n / 2];
        let rms = (mid.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / mid.len() as f64).sqrt();
        assert!((3800.0..5000.0).contains(&rms), "{rms}");
        // Past the end there is nothing to play.
        assert!(cut(GrowingBody::from_complete(wav(2)), 60.0, 3.0).is_none_or(|c| !c.samples.is_empty()));
    }
}
