//! The voice of a song on its own, made by `separate` (karaoke with AI).
//! It fills in piece by piece while the song plays. The decoder takes it out
//! of the sound sample by sample wherever a piece is ready, and the live
//! version in `karaoke` covers the rest.

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use parking_lot::Mutex;

/// Frames per piece: what the model gives back in one go.
pub const PIECE: usize = 1024 * 255 - 6144;
/// Songs kept in memory: the one playing, the one mixing in, the next.
const KEEP: usize = 3;

pub struct Stem {
    pub id: String,
    pub rate: u32,
    /// Length of the song in frames.
    pub frames: usize,
    pieces: Vec<OnceLock<Box<[i16]>>>,
    done: AtomicUsize,
}

impl Stem {
    pub fn new(id: &str, rate: u32, frames: usize) -> Self {
        let n = frames.div_ceil(PIECE);
        Self { id: id.into(), rate, frames, pieces: (0..n).map(|_| OnceLock::new()).collect(), done: AtomicUsize::new(0) }
    }

    pub fn len(&self) -> usize {
        self.pieces.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    /// Stereo, interleaved, `PIECE` frames (the last one may be shorter).
    pub fn put(&self, i: usize, voice: Box<[i16]>) {
        if self.pieces.get(i).is_some_and(|p| p.set(voice).is_ok()) {
            self.done.fetch_add(1, Ordering::Release);
        }
    }

    pub fn piece(&self, i: usize) -> Option<&[i16]> {
        self.pieces.get(i)?.get().map(|p| &p[..])
    }

    pub fn complete(&self) -> bool {
        self.done.load(Ordering::Acquire) >= self.pieces.len()
    }

    /// How much is ready, 0..=1.
    pub fn share(&self) -> f32 {
        self.done.load(Ordering::Acquire) as f32 / self.pieces.len().max(1) as f32
    }

    /// Seconds ready without a gap from `secs` on.
    pub fn ahead(&self, secs: f64) -> f64 {
        let at = (secs.max(0.0) * self.rate as f64) as usize;
        let mut i = at / PIECE;
        while self.piece(i).is_some() {
            i += 1;
        }
        ((i * PIECE).min(self.frames)).saturating_sub(at) as f64 / self.rate.max(1) as f64
    }

    /// The piece to make next: the first missing one the listener will still
    /// reach (`lead` seconds from now), then whatever was left behind.
    pub fn next_missing(&self, secs: f64, lead: f64) -> Option<usize> {
        let from = ((secs + lead).max(0.0) * self.rate as f64) as usize / PIECE;
        (from.min(self.len())..self.len()).chain(0..from.min(self.len())).find(|&i| self.piece(i).is_none())
    }

    /// Every frame of `at..at + n` is ready (past the end counts as ready).
    fn has(&self, at: usize, n: usize) -> bool {
        let last = (at + n.max(1) - 1).min(self.frames.saturating_sub(1));
        at >= self.frames || (at / PIECE..=last / PIECE).all(|i| self.piece(i).is_some())
    }

    /// Take the voice out of interleaved stereo `out`, which starts at frame
    /// `at`, going from gain `g0` to `g1`.
    fn take(&self, at: usize, out: &mut [i16], g0: f32, g1: f32) {
        let n = (out.len() / 2).max(1) as f32;
        for (k, f) in out.chunks_exact_mut(2).enumerate() {
            let p = at + k;
            let Some(v) = self.piece(p / PIECE) else { continue };
            let j = p % PIECE * 2;
            let Some(v) = v.get(j..j + 2) else { continue };
            let g = g0 + (g1 - g0) * (k as f32 / n);
            for c in 0..2 {
                f[c] = (f[c] as f32 - g * v[c] as f32).round().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
            }
        }
    }
}

/// How much of the voice to take out, 0 = karaoke off or AI off.
static CUT: AtomicU32 = AtomicU32::new(0);

pub fn set_cut(v: f32) {
    CUT.store(v.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
}

fn cut() -> f32 {
    f32::from_bits(CUT.load(Ordering::Relaxed))
}

static RECENT: Mutex<Vec<Arc<Stem>>> = Mutex::new(Vec::new());

pub fn get(id: &str) -> Option<Arc<Stem>> {
    RECENT.lock().iter().find(|s| s.id == id).cloned()
}

pub fn keep(s: Arc<Stem>) {
    let mut r = RECENT.lock();
    r.retain(|x| x.id != s.id);
    r.push(s);
    let n = r.len();
    if n > KEEP {
        r.drain(..n - KEEP);
    }
}

pub fn drop_all() {
    RECENT.lock().clear();
}

/// The decoder's side: which gain it is at.
#[derive(Default)]
pub struct Unsing {
    gain: f32,
}

impl Unsing {
    /// The voice is out of what was decoded last, so nothing else has to.
    pub fn covers(&self) -> bool {
        self.gain > 0.0
    }

    /// One decoded packet, starting at frame `at` of the song.
    pub fn run(&mut self, stem: Option<&Stem>, rate: u32, at: u64, out: &mut [i16]) {
        let Some(s) = stem.filter(|s| s.rate == rate) else {
            self.gain = 0.0;
            return;
        };
        let (at, n) = (at as usize, out.len() / 2);
        // A little ahead too, so the voice fades back in before a gap.
        let want = if s.has(at, n + rate as usize / 10) { cut() } else { 0.0 };
        if want > 0.0 || self.gain > 0.0 {
            s.take(at, out, self.gain, want);
            self.gain = want;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_piece_is_the_one_the_listener_reaches() {
        let s = Stem::new("a", 44100, PIECE * 6 + 10);
        let piece = PIECE as f64 / 44100.0;
        assert_eq!(s.len(), 7);
        assert_eq!(s.next_missing(piece * 2.5, 0.0), Some(2));
        assert_eq!(s.next_missing(piece * 2.5, piece), Some(3));
        for i in 2..7 {
            s.put(i, vec![0; 2 * PIECE].into());
        }
        assert_eq!(s.next_missing(piece * 2.5, 0.0), Some(0));
        assert!((s.ahead(piece * 2.5) - (piece * 3.5 + 10. / 44100.)).abs() < 0.01);
        assert!(!s.complete());
        s.put(0, vec![].into());
        s.put(1, vec![].into());
        assert!(s.complete());
        assert_eq!(s.next_missing(0.0, 0.0), None);
    }

    #[test]
    fn voice_comes_out_exactly_and_fades_at_gaps() {
        let frames = PIECE * 2;
        let s = Stem::new("b", 44100, frames);
        s.put(0, (0..PIECE * 2).map(|i| ((i / 2 * 37) % 4000) as i16 - 2000).collect());
        set_cut(1.0);
        let mut u = Unsing::default();
        let mut at = 0usize;
        let mut last_gain = 0.0;
        while at < PIECE + 4096 {
            // Backing of 100 on both sides plus the voice.
            let mut out: Vec<i16> = (at..at + 1024)
                .flat_map(|p| {
                    let v = s.piece(p / PIECE).map(|x| x[p % PIECE * 2]).unwrap_or(500);
                    [v + 100, v + 100]
                })
                .collect();
            u.run(Some(&s), 44100, at as u64, &mut out);
            if at > 2048 && at + 1024 + 4410 < PIECE {
                assert!(out.iter().all(|&x| x == 100), "at {at}");
                assert!(u.covers());
            }
            last_gain = u.gain;
            at += 1024;
        }
        assert_eq!(last_gain, 0.0);
        set_cut(0.0);
    }
}
