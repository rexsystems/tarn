//! Sound laid over what is playing: the DJ's voice, and the piece being cut
//! for a ringtone. The music goes down under it and comes back after.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use parking_lot::Mutex;

/// Interleaved stereo, -1..1.
#[derive(Clone)]
pub struct Sound {
    pub rate: u32,
    pub pcm: Arc<Vec<f32>>,
    /// What is left of the music while it plays, 0..=1.
    pub music: f32,
    /// Stops when the music is paused, and goes on with it.
    pub with_music: bool,
}

struct Now {
    id: u64,
    sound: Sound,
    /// In frames of the sound.
    at: f64,
    /// Asked to stop: fades out.
    ending: bool,
    gain: f32,
}

struct State {
    now: Option<Now>,
    /// The gain the music has right now.
    duck: f32,
}

/// Something plays, or the music is still coming back up.
static ON: AtomicBool = AtomicBool::new(false);
static IDS: AtomicU64 = AtomicU64::new(0);
static STATE: Mutex<State> = Mutex::new(State { now: None, duck: 1.0 });

/// Starts at once, in place of whatever was there.
pub fn play(sound: Sound) -> u64 {
    let id = IDS.fetch_add(1, Ordering::SeqCst) + 1;
    let mut s = STATE.lock();
    s.now = Some(Now { id, sound, at: 0.0, ending: false, gain: 1.0 });
    ON.store(true, Ordering::Release);
    id
}

pub fn stop() {
    if let Some(n) = STATE.lock().now.as_mut() {
        n.ending = true;
    }
}

/// What plays now and how far it got, in seconds.
pub fn playing() -> Option<(u64, f64)> {
    let s = STATE.lock();
    s.now.as_ref().filter(|n| !n.ending).map(|n| (n.id, n.at / n.sound.rate.max(1) as f64))
}

/// Called by the mixer with every finished frame.
pub fn mix(frame: &mut [i16], rate: u32, paused: bool) {
    if !ON.load(Ordering::Acquire) {
        return;
    }
    run(&mut STATE.lock(), frame, rate, paused);
}

fn run(s: &mut State, frame: &mut [i16], rate: u32, paused: bool) {
    let rate = rate.max(1) as f32;
    let mut voice = [0f32; 2];
    let mut aim = 1.0;
    let mut over = false;
    if let Some(n) = s.now.as_mut() {
        let held = paused && n.sound.with_music;
        if !n.ending {
            aim = n.sound.music;
        }
        if !held {
            let pcm = &n.sound.pcm;
            let frames = pcm.len() / 2;
            let i = n.at as usize;
            if i >= frames {
                over = true;
            } else {
                let f = (n.at - i as f64) as f32;
                let get = |k: usize, c: usize| pcm.get(k * 2 + c).copied().unwrap_or(0.0);
                for (c, v) in voice.iter_mut().enumerate() {
                    *v = (get(i, c) * (1.0 - f) + get(i + 1, c) * f) * n.gain;
                }
                n.at += n.sound.rate as f64 / rate as f64;
            }
        }
        if n.ending {
            n.gain -= 1.0 / (0.08 * rate);
            over |= n.gain <= 0.0 || held;
        }
        // The music starts coming back as the last word ends.
        let left = (n.sound.pcm.len() / 2) as f64 - n.at;
        if left < n.sound.rate as f64 * 0.15 {
            aim = 1.0;
        }
    }
    if over {
        s.now = None;
    }
    // Down in about a quarter of a second, up more slowly.
    let secs = if aim < s.duck { 0.09 } else { 0.35 };
    s.duck += (aim - s.duck) / (secs * rate);
    if s.now.is_none() && s.duck > 0.999 {
        s.duck = 1.0;
        ON.store(false, Ordering::Release);
    }
    for (c, x) in frame.iter_mut().enumerate() {
        let v = if c < 2 { voice[c.min(1)] } else { 0.0 };
        *x = (*x as f32 * s.duck + v * 32767.0).clamp(-32768.0, 32767.0) as i16;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn music_goes_down_and_comes_back() {
        let sound = Sound { rate: 24000, pcm: Arc::new(vec![0.25; 24000 * 2]), music: 0.2, with_music: true };
        let mut s = State { now: Some(Now { id: 1, sound, at: 0.0, ending: false, gain: 1.0 }), duck: 1.0 };
        let at = |s: &mut State, secs: f32, paused: bool| {
            let mut f = [0i16; 2];
            for _ in 0..(secs * 48000.0) as usize {
                f = [10000, 10000];
                run(s, &mut f, 48000, paused);
            }
            f[0] as f32
        };
        // Half a second in: a fifth of the music, and the voice.
        let v = at(&mut s, 0.5, false);
        assert!((v - (2000.0 + 8191.0)).abs() < 200.0, "{v}");
        // Paused with the music: nothing moves on.
        let before = s.now.as_ref().unwrap().at;
        at(&mut s, 1.0, true);
        assert_eq!(s.now.as_ref().unwrap().at, before);
        // One second of sound at half the rate is over after a second.
        at(&mut s, 0.6, false);
        assert!(s.now.is_none());
        let v = at(&mut s, 3.0, false);
        assert!(v > 9950.0, "{v}");
    }
}
