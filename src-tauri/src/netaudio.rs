//! Audio for tarn-server: instead of a sound card, the player's mixed output
//! (crossfades, AutoMix, EQ, normalize - everything) is read at real-time
//! speed and sent to every listening browser as small 16-bit PCM chunks.
//!
//! Frame layout (little endian): `u32 sample_rate, u16 channels, u16 0`, then
//! interleaved `i16` samples. One frame is ~20 ms. Silence (paused, nothing
//! queued) isn't sent at all.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use rodio::Source;
use tokio::sync::broadcast;

static ENABLED: AtomicBool = AtomicBool::new(false);

fn tx() -> &'static broadcast::Sender<Arc<[u8]>> {
    static TX: OnceLock<broadcast::Sender<Arc<[u8]>>> = OnceLock::new();
    // ~2.5 s of 20 ms frames; a listener further behind skips ahead.
    TX.get_or_init(|| broadcast::channel(128).0)
}

/// Switch the player to network output. Call before the player starts.
pub fn enable() {
    ENABLED.store(true, Ordering::SeqCst);
    let _ = tx();
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::SeqCst)
}

/// A new listener (one per browser tab).
pub fn subscribe() -> broadcast::Receiver<Arc<[u8]>> {
    tx().subscribe()
}

pub fn listeners() -> usize {
    tx().receiver_count()
}

/// Pull `out` in real time on a thread of its own and broadcast it.
pub fn pump<S>(mut out: S)
where
    S: Source<Item = f32> + Send + 'static,
{
    std::thread::Builder::new()
        .name("netaudio".into())
        .spawn(move || {
            let mut clock = Instant::now();
            let mut ahead = Duration::ZERO;
            loop {
                let rate = out.sample_rate().max(8000);
                let channels = out.channels().max(1);
                let frames = (rate / 50) as usize; // 20 ms
                let n = frames * channels as usize;
                let mut buf = Vec::with_capacity(8 + n * 2);
                buf.extend_from_slice(&rate.to_le_bytes());
                buf.extend_from_slice(&channels.to_le_bytes());
                buf.extend_from_slice(&0u16.to_le_bytes());
                let mut loud = false;
                for _ in 0..n {
                    let v = out.next().unwrap_or(0.0);
                    let s = (v.clamp(-1.0, 1.0) * 32767.0) as i16;
                    loud |= s != 0;
                    buf.extend_from_slice(&s.to_le_bytes());
                }
                if loud && listeners() > 0 {
                    let _ = tx().send(buf.into());
                }
                // Real-time pacing: the mixer (and so the playback position)
                // advances exactly as fast as the music is heard.
                ahead += Duration::from_secs_f64(frames as f64 / rate as f64);
                let elapsed = clock.elapsed();
                if ahead > elapsed {
                    std::thread::sleep(ahead - elapsed);
                } else if elapsed - ahead > Duration::from_millis(250) {
                    // Fell far behind (suspended VM, heavy load): don't burst.
                    clock = Instant::now();
                    ahead = Duration::ZERO;
                }
            }
        })
        .expect("netaudio thread");
}
