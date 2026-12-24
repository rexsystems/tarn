//! Clickless envelopes, shaped crossfades, and gapless handoff.
//!
//! A single long-lived rodio `Source` sits on the sink. Commands on the
//! audio thread swap or overlap decoders; the callback only mixes samples.
//!
//! Crossfades can use per-side curves and lengths, an optional filter
//! sweep, a beat-aligned start, and varispeed tempo matching of the
//! incoming track (see `transition.rs`). With the default settings all of
//! that is inert and the output matches the classic equal-power blend.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use rodio::Source;

use crate::decode::{AudioSource, Pull};
use crate::transition::{
    dj_levels, frames_to_next_beat, soft_clip, sweep_hz, Beat, Biquad, EnvBuilder, FrameRes, Vari, XfShape, SILENCE,
};

/// Seconds of the outgoing track kept for live tempo analysis.
const TAP_SECS: f32 = 12.0;

/// Everything a single crossfade needs beyond the incoming decoder.
#[derive(Clone, Debug)]
pub struct XfPlan {
    pub shape: XfShape,
    /// Playback rate of the incoming track during the overlap (1 = native).
    pub in_rate: f64,
    /// Outgoing beat grid (period, phase) in source frames of the outgoing
    /// track (see `MixTap::outgoing_clock`); the overlap waits for the next
    /// beat when set.
    pub out_grid: Option<(f64, f64)>,
    /// Seconds for the new track to glide back to rate 1 after the overlap.
    pub return_secs: f32,
    /// Frames already skipped at the head of the incoming decoder
    /// (silence trim / beat alignment) so the position clock stays right.
    pub skipped_frames: u64,
    /// Shorten the overlap when the outgoing track has already gone quiet.
    pub smart: bool,
    /// Change the incoming tempo without changing its pitch.
    pub keylock: bool,
    /// Track time (seconds) the incoming decoder was opened at, before
    /// `skipped_frames`.
    pub origin_s: f64,
    /// Outgoing source frame (same clock as `out_grid`) the overlap should
    /// start on, e.g. AutoMix DJ mode's bar line. Wins over `out_grid`
    /// when it is only a few seconds ahead.
    pub start_at: Option<f64>,
    /// DJ echo out: echo delay in output frames (0 = no echo).
    pub echo_frames: u32,
    /// Extra gain on the incoming deck during the mix (DJ gain matching);
    /// it glides back to 1 over `TRIM_RETURN_SECS` once the mix is done.
    pub level_trim: f32,
}

const TRIM_RETURN_SECS: f32 = 20.0;

impl XfPlan {
    pub fn simple(secs: f32) -> Self {
        Self {
            shape: XfShape::equal_power(secs),
            in_rate: 1.0,
            out_grid: None,
            return_secs: 8.0,
            skipped_frames: 0,
            smart: false,
            keylock: false,
            origin_s: 0.0,
            start_at: None,
            echo_frames: 0,
            level_trim: 1.0,
        }
    }
}

/// Echo feedback for the DJ echo out (each repeat ~5 dB quieter).
const ECHO_FEEDBACK: f32 = 0.55;
use crate::eq::Eq;

/// Fade used for play / pause / resume / seek / skip (~150-300 ms).
pub const CLICK_FADE: f32 = 0.22;

pub struct Mixer {
    inner: Arc<Mutex<Inner>>,
    samples: Arc<AtomicU64>,
    sample_rate: Arc<AtomicU32>,
    channels: Arc<AtomicU32>,
    ended: Arc<AtomicBool>,
    phase: Arc<AtomicU8>,
    buffering: Arc<AtomicBool>,
    recover: Arc<AtomicBool>,
    has_src: Arc<AtomicBool>,
    /// Milliseconds the current track has been continuously silent.
    quiet_ms: Arc<AtomicU32>,
    /// 0 = no UI crossfade; 1..=1000 = progress‰ while a shaped fade runs.
    xf_milli: Arc<AtomicU32>,
}

/// Cheap handle used off the audio callback (analysis threads).
#[derive(Clone)]
pub struct MixTap {
    inner: Arc<Mutex<Inner>>,
}

impl MixTap {
    /// Tempo/phase of what the outgoing track has played recently. `bpm`
    /// is the tempo as heard; `period`/`phase` are in source frames of the
    /// outgoing track (the clock of `outgoing_clock`).
    pub fn outgoing_beat(&self) -> Option<Beat> {
        let (full, low, start, tap_now, pos, rate, sr) = {
            let g = self.inner.lock();
            let t = g.tap.as_ref()?;
            (
                t.full.iter().copied().collect::<Vec<_>>(),
                t.low.iter().copied().collect::<Vec<_>>(),
                t.window_start(),
                t.frames,
                g.cur_pos,
                g.cur_vari.rate.max(0.5),
                g.sr,
            )
        };
        let mut b = crate::transition::analyze(&full, &low, sr)?;
        // Tap frames are output frames; map them onto the source clock.
        let phase_tap = start as f64 + b.phase;
        b.phase = pos - (tap_now as f64 - phase_tap) * rate;
        b.period *= rate;
        Some(b)
    }

    /// (source frames played of the current track since its start,
    /// playback rate, sample rate).
    pub fn outgoing_clock(&self) -> (f64, f64, u32) {
        let g = self.inner.lock();
        (g.cur_pos, g.cur_vari.rate, g.sr)
    }

    pub fn set_analysis(&self, on: bool) {
        let mut g = self.inner.lock();
        if on && g.tap.is_none() {
            let sr = g.sr;
            g.tap = Some(EnvBuilder::new(sr, TAP_SECS));
        } else if !on {
            g.tap = None;
        }
    }
}

struct Inner {
    current: Option<AudioSource>,
    incoming: Option<AudioSource>,
    /// 0 = silent, 1 = full. Applied after the equal-power crossfade mix.
    env: f32,
    env_tgt: f32,
    env_step: f32,
    paused: bool,
    /// Crossfade length and position in frames (not interleaved samples).
    xf_len: u32,
    xf_pos: u32,
    /// Report live progress to the UI (long shaped fades only, not click-cuts).
    xf_ui: bool,
    sr: u32,
    ch: u16,
    /// True once the outgoing decoder ran out and nothing followed.
    finished: bool,
    /// Held frame so every channel shares the same envelope/xf value.
    frame: Vec<i16>,
    frame_i: usize,
    /// Crossfade shape (curves, lengths, filter).
    shape: XfShape,
    /// Output frames to keep playing the outgoing track alone before the
    /// overlap starts (beat alignment).
    xf_wait: u32,
    cur_vari: Vari,
    inc_vari: Vari,
    return_secs: f32,
    lp_out: Vec<Biquad>,
    hp_in: Vec<Biquad>,
    /// DJ transitions: outgoing low cut, and the echo delay line per channel.
    hp_out: Vec<Biquad>,
    echo: Vec<Vec<f32>>,
    echo_i: usize,
    /// Output frames the incoming deck stays parked at the start of a DJ
    /// cut (drop / echo out), so it starts exactly on the cut.
    inc_hold: u32,
    /// Noise riser: its sweeping high-pass and noise state.
    riser_f: Biquad,
    rng: u32,
    /// Live envelope of the current track for tempo analysis (None = off).
    tap: Option<EnvBuilder>,
    quiet_run: u32,
    clock_acc: f64,
    eq: Eq,
    /// Per-deck loudness normalization gain (1 = off / untouched).
    cur_gain: f32,
    cur_gain_tgt: f32,
    cur_gain_step: f32,
    inc_gain: f32,
    /// Incoming gain to glide to once it is promoted (DJ gain matching).
    inc_gain_after: f32,
    /// Gain for the next deck that gets loaded.
    next_gain: f32,
    /// Source frames since track start for the current / incoming deck.
    cur_pos: f64,
    inc_pos: f64,
    /// Playback speed / reverb settings and their live stages.
    fx: Fx,
    speed_stage: Option<Vari>,
    reverb: Option<crate::fx::Reverb>,
    karaoke: Option<crate::karaoke::Karaoke>,
    fx_fmt: (u32, usize),
}

/// User playback effects: speed (1 = normal), keep pitch, reverb wet 0..1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fx {
    pub speed: f64,
    pub keep_pitch: bool,
    pub reverb: f32,
    /// How much of the singer to take out, 0 = karaoke off.
    pub karaoke: f32,
}

impl Default for Fx {
    fn default() -> Self {
        Self { speed: 1.0, keep_pitch: false, reverb: 0.0, karaoke: 0.0 }
    }
}

impl Mixer {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        samples: Arc<AtomicU64>,
        sample_rate: Arc<AtomicU32>,
        channels: Arc<AtomicU32>,
        ended: Arc<AtomicBool>,
        phase: Arc<AtomicU8>,
        buffering: Arc<AtomicBool>,
        recover: Arc<AtomicBool>,
        has_src: Arc<AtomicBool>,
        quiet_ms: Arc<AtomicU32>,
        xf_milli: Arc<AtomicU32>,
    ) -> Self {
        let sr = 44100;
        let ch = 2u16;
        sample_rate.store(sr, Ordering::Relaxed);
        channels.store(ch as u32, Ordering::Relaxed);
        xf_milli.store(0, Ordering::Relaxed);
        Self {
            inner: Arc::new(Mutex::new(Inner {
                current: None,
                incoming: None,
                env: 0.0,
                env_tgt: 0.0,
                env_step: 0.0,
                paused: false,
                xf_len: 0,
                xf_pos: 0,
                xf_ui: false,
                sr,
                ch,
                finished: false,
                frame: Vec::new(),
                frame_i: 0,
                shape: XfShape::equal_power(0.0),
                xf_wait: 0,
                cur_vari: Vari::default(),
                inc_vari: Vari::default(),
                return_secs: 8.0,
                lp_out: Vec::new(),
                hp_in: Vec::new(),
                hp_out: Vec::new(),
                echo: Vec::new(),
                echo_i: 0,
                inc_hold: 0,
                riser_f: Biquad::default(),
                rng: 0x9e37_79b9,
                tap: None,
                quiet_run: 0,
                clock_acc: 0.0,
                cur_gain: 1.0,
                cur_gain_tgt: 1.0,
                cur_gain_step: 0.0,
                inc_gain: 1.0,
                inc_gain_after: 1.0,
                next_gain: 1.0,
                cur_pos: 0.0,
                inc_pos: 0.0,
                eq: Eq::new(sr),
                fx: Fx::default(),
                speed_stage: None,
                reverb: None,
                karaoke: None,
                fx_fmt: (sr, ch as usize),
            })),
            samples,
            sample_rate,
            channels,
            ended,
            phase,
            buffering,
            recover,
            has_src,
            quiet_ms,
            xf_milli,
        }
    }

    pub fn tap(&self) -> MixTap {
        MixTap {
            inner: self.inner.clone(),
        }
    }

    pub fn source(&self) -> MixerSource {
        MixerSource {
            inner: self.inner.clone(),
            samples: self.samples.clone(),
            ended: self.ended.clone(),
            phase: self.phase.clone(),
            buffering: self.buffering.clone(),
            recover: self.recover.clone(),
            quiet_ms: self.quiet_ms.clone(),
            xf_milli: self.xf_milli.clone(),
            viz_n: 0,
            #[cfg(feature = "tv")]
            tv: Vec::new(),
        }
    }

    fn clear_xf_ui(&self) {
        self.xf_milli.store(0, Ordering::Relaxed);
    }

    /// Load a decoder at the given position and stay silent, paused.
    /// Used when restoring a session so Play is instant.
    /// Normalization gain for the next deck loaded by `play`, `arm`,
    /// `crossfade*`, `cut` or `queue_gapless` (seeks keep the current one).
    pub fn set_next_gain(&self, gain: f32) {
        self.inner.lock().next_gain = gain;
    }

    /// Change the gain of what is audible now (the incoming deck during an
    /// overlap), gliding over `secs` so it doesn't jump.
    pub fn set_live_gain(&self, gain: f32, secs: f32) {
        let mut g = self.inner.lock();
        if g.incoming.is_some() {
            g.inc_gain = gain;
        } else {
            g.cur_gain_tgt = gain;
            let frames = (secs.max(0.05) * g.sr.max(1) as f32).max(1.0);
            g.cur_gain_step = ((gain - g.cur_gain).abs() / frames).max(1e-7);
        }
    }

    /// Where in the track the current deck was opened (after a seek etc.).
    pub fn set_origin(&self, secs: f64) {
        let mut g = self.inner.lock();
        g.cur_pos = secs.max(0.0) * g.sr as f64;
    }

    pub fn arm(&self, src: AudioSource) {
        let sr = src.sample_rate().max(1);
        let ch = src.channels().max(1);
        self.sample_rate.store(sr, Ordering::Relaxed);
        self.channels.store(ch as u32, Ordering::Relaxed);
        self.samples.store(0, Ordering::SeqCst);
        self.ended.store(false, Ordering::Relaxed);
        let mut g = self.inner.lock();
        g.sr = sr;
        g.ch = ch;
        g.eq.set_sample_rate(sr);
        g.current = Some(src);
        g.incoming = None;
        g.xf_len = 0;
        g.xf_pos = 0;
        g.xf_ui = false;
        g.new_current();
        g.take_next_gain();
        g.finished = false;
        g.paused = true;
        g.env = 0.0;
        g.env_tgt = 0.0;
        g.env_step = 0.0;
        self.clear_xf_ui();
        self.phase.store(2, Ordering::Relaxed);
        self.has_src.store(true, Ordering::Relaxed);
        self.buffering.store(false, Ordering::Relaxed);
        self.recover.store(false, Ordering::Relaxed);
    }

    pub fn play(&self, src: AudioSource, fade_in: f32) {
        let sr = src.sample_rate().max(1);
        let ch = src.channels().max(1);
        self.sample_rate.store(sr, Ordering::Relaxed);
        self.channels.store(ch as u32, Ordering::Relaxed);
        self.samples.store(0, Ordering::SeqCst);
        self.ended.store(false, Ordering::Relaxed);
        let mut g = self.inner.lock();
        g.sr = sr;
        g.ch = ch;
        g.eq.set_sample_rate(sr);
        g.current = Some(src);
        g.incoming = None;
        g.xf_len = 0;
        g.xf_pos = 0;
        g.xf_ui = false;
        g.new_current();
        g.take_next_gain();
        g.finished = false;
        g.paused = false;
        g.env = 0.0;
        g.set_fade(1.0, fade_in);
        self.clear_xf_ui();
        self.phase.store(1, Ordering::Relaxed);
        self.has_src.store(true, Ordering::Relaxed);
        self.buffering.store(false, Ordering::Relaxed);
        self.recover.store(false, Ordering::Relaxed);
    }

    /// Shaped overlap of the current decoder with `src`.
    pub fn crossfade_plan(&self, src: AudioSource, plan: XfPlan) {
        let sr = src.sample_rate().max(1);
        let ch = src.channels().max(1);
        let mut g = self.inner.lock();
        // A fade is already under way (e.g. Skip pressed near its end): the
        // incoming track is what the listener hears, so it becomes the outgoing
        // deck. Restarting from the old outgoing deck brought that song back
        // at full volume and left the previous crossfade hanging on.
        if g.xf_len > 0 && g.xf_wait == 0 && g.incoming.is_some() {
            g.promote_incoming();
            g.xf_len = 0;
            g.xf_pos = 0;
            g.xf_ui = false;
        }
        // If sample rates differ, fall back to a short cut - rodio won't
        // resample a mid-stream rate change cleanly.
        if g.current.is_none() || g.sr != sr || g.ch != ch {
            drop(g);
            self.play(src, CLICK_FADE);
            // play() zeros the clock; re-apply silence/beat trim so the
            // progress bar matches the audio that already skipped ahead.
            self.apply_skipped_frames(plan.skipped_frames);
            let mut g = self.inner.lock();
            g.cur_pos = plan.origin_s * g.sr as f64 + plan.skipped_frames as f64;
            return;
        }
        let mut secs = plan.shape.secs.clamp(0.05, crate::automix::MAX_BLEND_SECS);
        // Smart start: the outgoing track already went quiet - don't make
        // the listener sit through a long fade-in from silence.
        if plan.smart && g.quiet_run as f32 > 0.5 * g.sr as f32 {
            secs = secs.min(1.0);
        }
        g.incoming = Some(src);
        g.inc_gain = std::mem::replace(&mut g.next_gain, 1.0);
        let trim = if plan.level_trim.is_finite() { plan.level_trim.clamp(0.3, 2.0) } else { 1.0 };
        g.inc_gain_after = g.inc_gain;
        g.inc_gain *= trim;
        g.inc_pos = plan.origin_s * g.sr as f64 + plan.skipped_frames as f64;
        g.xf_len = (secs * g.sr as f32).round().max(1.0) as u32;
        g.xf_pos = 0;
        // Click-cuts are ~0.22s; only shaped fades get a live UI morph.
        g.xf_ui = secs >= 0.55;
        if g.xf_ui {
            self.xf_milli.store(1, Ordering::Relaxed);
        } else {
            self.clear_xf_ui();
        }
        g.shape = plan.shape.clone();
        g.shape.secs = secs;
        g.inc_hold = match plan.shape.dj.cut() {
            Some(c) => (c * g.xf_len as f32).round() as u32,
            None => 0,
        };
        g.riser_f = Biquad::default();
        g.return_secs = plan.return_secs;
        g.inc_vari = if plan.keylock {
            Vari::keylocked(plan.in_rate, sr)
        } else {
            Vari::with_rate(plan.in_rate)
        };
        g.lp_out = vec![Biquad::default(); ch as usize];
        g.hp_in = vec![Biquad::default(); ch as usize];
        g.hp_out = vec![Biquad::default(); ch as usize];
        g.echo = if plan.echo_frames > 0 && plan.shape.dj.active() {
            vec![vec![0.0; plan.echo_frames as usize]; ch as usize]
        } else {
            Vec::new()
        };
        g.echo_i = 0;
        g.xf_wait = 0;
        let rate = g.cur_vari.rate.max(0.5);
        let exact = plan.start_at.map(|f| (f - g.cur_pos) / rate).filter(|w| {
            // Only a few seconds ahead; otherwise fall back to the next beat.
            *w >= 0.0 && *w <= 4.0 * g.sr as f64
        });
        if let Some(w) = exact {
            g.xf_wait = w.round() as u32;
        } else if let Some((period, phase)) = plan.out_grid {
            let wait = frames_to_next_beat(g.cur_pos, phase, period);
            let rate = g.cur_vari.rate.max(0.5);
            // Never hold the overlap back by more than a beat (or 1 s).
            if wait <= period && wait / rate <= g.sr as f64 {
                g.xf_wait = (wait / rate).round() as u32;
            }
        }
        g.finished = false;
        g.paused = false;
        if g.env < 0.5 {
            g.set_fade(1.0, CLICK_FADE);
        }
        g.clock_acc = 0.0;
        self.ended.store(false, Ordering::Relaxed);
        self.phase.store(1, Ordering::Relaxed);
        self.apply_skipped_frames(plan.skipped_frames);
        self.has_src.store(true, Ordering::Relaxed);
        self.buffering.store(false, Ordering::Relaxed);
    }

    /// Seed the position clock after smart-start / beat-align trim.
    pub fn apply_skipped_frames(&self, frames: u64) {
        let ch = self.channels.load(Ordering::Relaxed).max(1) as u64;
        self.samples
            .store(frames.saturating_mul(ch), Ordering::SeqCst);
    }

    /// Short fade-out of the current track, then fade-in of `src` (skip).
    pub fn cut(&self, src: AudioSource, fade: f32, origin_s: f64) {
        // Open the incoming source first; the fade-out happens in the
        // mixer and we swap when quiet. For a tight skip we do a brief
        // env dip then swap - implemented as a very short crossfade so
        // both streams stay aligned with equal-power (no pop).
        let fade = fade.clamp(0.05, 0.5);
        self.crossfade_plan(
            src,
            XfPlan {
                origin_s,
                ..XfPlan::simple(fade)
            },
        );
    }

    pub fn pause(&self) {
        let mut g = self.inner.lock();
        g.set_fade(0.0, CLICK_FADE);
        g.paused = true;
        self.phase.store(2, Ordering::Relaxed);
    }

    pub fn resume(&self) -> bool {
        let mut g = self.inner.lock();
        if g.current.is_none() {
            return false;
        }
        g.paused = false;
        g.set_fade(1.0, CLICK_FADE);
        self.phase.store(1, Ordering::Relaxed);
        self.buffering.store(false, Ordering::Relaxed);
        true
    }

    #[allow(dead_code)]
    pub fn has_current(&self) -> bool {
        self.has_src.load(Ordering::Relaxed) && self.inner.lock().current.is_some()
    }

    pub fn stop(&self) {
        let mut g = self.inner.lock();
        g.set_fade(0.0, CLICK_FADE * 0.7);
        g.incoming = None;
        g.xf_len = 0;
        g.xf_ui = false;
        g.paused = true;
        g.current = None;
        g.new_current();
        g.env = 0.0;
        self.clear_xf_ui();
        self.phase.store(0, Ordering::Relaxed);
        self.has_src.store(false, Ordering::Relaxed);
        self.buffering.store(false, Ordering::Relaxed);
    }

    pub fn seek_swap(&self, src: AudioSource) {
        let sr = src.sample_rate().max(1);
        let ch = src.channels().max(1);
        self.sample_rate.store(sr, Ordering::Relaxed);
        self.channels.store(ch as u32, Ordering::Relaxed);
        let mut g = self.inner.lock();
        g.sr = sr;
        g.ch = ch;
        g.eq.set_sample_rate(sr);
        g.current = Some(src);
        g.incoming = None;
        g.xf_len = 0;
        g.xf_ui = false;
        g.new_current();
        g.finished = false;
        g.paused = false;
        g.env = 0.0;
        g.set_fade(1.0, CLICK_FADE);
        self.clear_xf_ui();
        self.phase.store(1, Ordering::Relaxed);
        self.has_src.store(true, Ordering::Relaxed);
        self.buffering.store(false, Ordering::Relaxed);
        self.recover.store(false, Ordering::Relaxed);
    }

    pub fn is_paused(&self) -> bool {
        self.inner.lock().paused
    }

    pub fn env_quiet(&self) -> bool {
        self.inner.lock().env < 0.02
    }

    pub fn fading_out(&self) {
        self.inner.lock().set_fade(0.0, CLICK_FADE);
    }

    pub fn set_eq(&self, gains: [f32; crate::eq::BANDS], enabled: bool) {
        let mut g = self.inner.lock();
        g.eq.set(gains, enabled);
    }

    /// Playback speed / pitch / reverb. Speed changes glide over ~0.3 s.
    pub fn set_fx(&self, fx: Fx) {
        let mut g = self.inner.lock();
        let old = g.fx;
        g.fx = fx;
        if old.keep_pitch != fx.keep_pitch || (g.speed_stage.is_none() && fx.speed != 1.0) {
            g.rebuild_speed();
        } else {
            let sr = g.sr;
            if let Some(st) = g.speed_stage.as_mut() {
                st.ramp_to(fx.speed, 0.3, sr);
            }
        }
        match (g.reverb.as_mut(), fx.reverb > 0.0) {
            (Some(r), true) => r.mix = fx.reverb,
            (None, true) => {
                let (sr, ch) = (g.sr, g.ch.max(1) as usize);
                g.reverb = Some(crate::fx::Reverb::new(sr, ch, fx.reverb));
            }
            (_, false) => g.reverb = None,
        }
        // Turned off, it fades out and drops itself in `render_fx`.
        match g.karaoke.as_mut() {
            Some(k) => k.set(fx.karaoke),
            None if fx.karaoke > 0.0 => g.karaoke = Some(crate::karaoke::Karaoke::new(g.sr, fx.karaoke)),
            None => {}
        }
    }


    /// Queue `src` to start the instant the current decoder ends (no overlap,
    /// no silence). Used when crossfade is off, and within an album.
    pub fn queue_gapless(&self, src: AudioSource) {
        let sr = src.sample_rate().max(1);
        let ch = src.channels().max(1);
        let mut g = self.inner.lock();
        if g.current.is_none() || g.sr != sr || g.ch != ch {
            drop(g);
            self.play(src, 0.04);
            return;
        }
        g.incoming = Some(src);
        g.inc_gain = std::mem::replace(&mut g.next_gain, 1.0);
        g.inc_pos = 0.0;
        g.xf_len = 0;
        g.xf_pos = 0;
        g.xf_ui = false;
        g.xf_wait = 0;
        g.inc_vari = Vari::default();
        g.finished = false;
        g.paused = false;
        self.clear_xf_ui();
        self.ended.store(false, Ordering::Relaxed);
        self.phase.store(1, Ordering::Relaxed);
        self.has_src.store(true, Ordering::Relaxed);
    }
}

impl Inner {
    /// Reset per-track state when `current` is replaced outright.
    fn new_current(&mut self) {
        self.xf_wait = 0;
        self.cur_vari = Vari::default();
        self.inc_vari = Vari::default();
        self.quiet_run = 0;
        self.clock_acc = 0.0;
        self.cur_pos = 0.0;
        if let Some(t) = self.tap.as_mut() {
            t.reset();
        }
        // Drop audio the speed stage buffered from before a seek / new track.
        if self.speed_stage.is_some() {
            self.rebuild_speed();
        }
    }

    fn rebuild_speed(&mut self) {
        let s = self.fx.speed;
        self.speed_stage = (s != 1.0).then(|| {
            if self.fx.keep_pitch {
                Vari::keylocked(s, self.sr)
            } else {
                Vari::with_rate(s)
            }
        });
    }

    fn rebuild_fx(&mut self) {
        self.rebuild_speed();
        self.reverb = (self.fx.reverb > 0.0)
            .then(|| crate::fx::Reverb::new(self.sr, self.ch.max(1) as usize, self.fx.reverb));
        self.karaoke = (self.fx.karaoke > 0.0).then(|| crate::karaoke::Karaoke::new(self.sr, self.fx.karaoke));
    }

    /// Every deck that sounds already has the voice out (see `stem`).
    fn unsung(&self) -> bool {
        let out = self.current.as_ref().is_none_or(|s| s.unsung());
        let mixing = self.xf_len > 0 && self.xf_wait == 0;
        out && (!mixing || self.incoming.as_ref().is_none_or(|s| s.unsung()))
    }

    fn take_next_gain(&mut self) {
        let g = std::mem::replace(&mut self.next_gain, 1.0);
        self.cur_gain = g;
        self.cur_gain_tgt = g;
        self.cur_gain_step = 0.0;
    }

    /// The incoming decoder becomes current (end of overlap or gapless).
    fn promote_incoming(&mut self) {
        self.current = self.incoming.take();
        self.cur_vari = std::mem::take(&mut self.inc_vari);
        self.cur_gain = std::mem::replace(&mut self.inc_gain, 1.0);
        let after = std::mem::replace(&mut self.inc_gain_after, 1.0);
        self.cur_gain_tgt = self.cur_gain;
        self.cur_gain_step = 0.0;
        if (after - self.cur_gain).abs() > 1e-3 {
            self.cur_gain_tgt = after;
            let frames = TRIM_RETURN_SECS * self.sr.max(1) as f32;
            self.cur_gain_step = ((after - self.cur_gain).abs() / frames).max(1e-7);
        }
        self.cur_pos = self.inc_pos;
        self.inc_pos = 0.0;
        if self.cur_vari.active() {
            let (secs, sr) = (self.return_secs as f64, self.sr);
            self.cur_vari.ramp_to(1.0, secs, sr);
        }
        self.xf_wait = 0;
        self.inc_hold = 0;
        self.quiet_run = 0;
        self.clock_acc = 0.0;
        if let Some(t) = self.tap.as_mut() {
            t.reset();
        }
    }

    fn set_fade(&mut self, tgt: f32, secs: f32) {
        self.env_tgt = tgt.clamp(0.0, 1.0);
        let frames = (secs.max(0.04) * self.sr as f32).max(1.0);
        let dist = (self.env_tgt - self.env).abs().max(0.001);
        self.env_step = dist / frames;
    }

    fn step_env(&mut self) {
        if (self.env - self.env_tgt).abs() <= self.env_step {
            self.env = self.env_tgt;
        } else if self.env < self.env_tgt {
            self.env += self.env_step;
        } else {
            self.env -= self.env_step;
        }
    }
}

pub struct MixerSource {
    inner: Arc<Mutex<Inner>>,
    samples: Arc<AtomicU64>,
    ended: Arc<AtomicBool>,
    phase: Arc<AtomicU8>,
    buffering: Arc<AtomicBool>,
    recover: Arc<AtomicBool>,
    quiet_ms: Arc<AtomicU32>,
    xf_milli: Arc<AtomicU32>,
    /// Samples pushed to the visualizer tap (format refresh counter).
    viz_n: u32,
    /// Samples on their way to a TV.
    #[cfg(feature = "tv")]
    tv: Vec<i16>,
}

fn apply_gain(frame: &mut [i16], gain: f32) {
    for s in frame.iter_mut() {
        *s = (*s as f32 * gain)
            .round()
            .clamp(i16::MIN as f32, i16::MAX as f32) as i16;
    }
}

/// Read one interleaved frame straight from a decoder.
pub fn pull_raw(src: &mut AudioSource, out: &mut [i16]) -> FrameRes {
    for s in out.iter_mut() {
        match src.pull() {
            Pull::Sample(v) => *s = v,
            Pull::Buffering => return FrameRes::Buffering,
            Pull::Ended => return FrameRes::Ended,
            Pull::Stall(e) => return FrameRes::Stall(e),
        }
    }
    FrameRes::Ok
}

impl MixerSource {
    fn pull_frame(&mut self) -> Option<i16> {
        let mut guard = self.inner.lock();
        let g = &mut *guard;
        if g.frame_i < g.frame.len() {
            let v = g.frame[g.frame_i];
            g.frame_i += 1;
            return Some(v);
        }
        // Karaoke with AI ran out of ready song: the live version takes over.
        let live = g.fx.karaoke > 0.0 && !g.unsung();
        if g.fx.speed == 1.0 && g.fx.reverb <= 0.0 && g.speed_stage.is_none() && g.karaoke.is_none() && !live {
            self.render(g);
        } else {
            self.render_fx(g);
        }
        #[cfg(feature = "native")]
        crate::over::mix(&mut g.frame, g.sr, g.paused);
        g.frame_i = 1;
        g.frame.first().copied()
    }

    /// Output stage for playback speed and reverb: pulls mixed frames
    /// through a varispeed (pitch follows tempo) or keylocked time stretch,
    /// then the reverb. The position clock still counts source frames.
    fn render_fx(&self, g: &mut Inner) {
        let ch = g.ch.max(1) as usize;
        if g.fx_fmt != (g.sr, ch) {
            g.fx_fmt = (g.sr, ch);
            g.rebuild_fx();
        }
        let mut out = vec![0i16; ch];
        if let Some(mut st) = g.speed_stage.take() {
            st.pull(&mut out, |f| {
                self.render(g);
                let n = f.len().min(g.frame.len());
                f[..n].copy_from_slice(&g.frame[..n]);
                FrameRes::Ok
            });
            // Settled back at 1x: drop the stage, read the mix directly.
            let settled = g.fx.speed == 1.0
                && st.rate == 1.0
                && (!g.fx.keep_pitch || !st.active());
            if !settled {
                g.speed_stage = Some(st);
            }
        } else {
            self.render(g);
            let n = ch.min(g.frame.len());
            out[..n].copy_from_slice(&g.frame[..n]);
        }
        let live = if g.unsung() { 0.0 } else { g.fx.karaoke };
        if g.karaoke.is_none() && live > 0.0 {
            g.karaoke = Some(crate::karaoke::Karaoke::new(g.sr, live));
        }
        if let Some(k) = g.karaoke.as_mut() {
            k.set(live);
            k.process(&mut out);
            if k.done() {
                g.karaoke = None;
            }
        }
        if let Some(r) = g.reverb.as_mut() {
            r.process(&mut out);
        }
        g.frame = out;
    }

    /// Mix one output frame into `g.frame`.
    fn render(&self, g: &mut Inner) {
        let ch = g.ch.max(1) as usize;
        let mut a = vec![0i16; ch];
        let mut b = vec![0i16; ch];
        let mut a_alive = false;
        let mut b_alive = false;

        let frozen = g.paused && g.env <= 0.02 && g.incoming.is_none();
        let mut a_buf = false;
        let mut a_stall: Option<String> = None;
        let mut b_buf = false;
        // Beat alignment: the outgoing track plays alone until its next beat.
        let waiting = g.xf_len > 0 && g.xf_wait > 0 && g.incoming.is_some();
        let mut held = false;
        if !frozen {
            if let Some(src) = g.current.as_mut() {
                a_alive = true;
                match g.cur_vari.pull(&mut a, |f| pull_raw(src, f)) {
                    FrameRes::Ok => {}
                    FrameRes::Buffering => a_buf = true,
                    FrameRes::Ended => a_alive = false,
                    FrameRes::Stall(e) => {
                        a_stall = Some(e);
                        a_alive = false;
                    }
                }
                if a_alive && !a_buf {
                    g.cur_pos += g.cur_vari.rate;
                    if let Some(t) = g.tap.as_mut() {
                        t.push_frame(&a);
                    }
                    let peak = a.iter().map(|&v| (v as i32).abs()).max().unwrap_or(0);
                    if peak < SILENCE {
                        g.quiet_run = g.quiet_run.saturating_add(1);
                    } else {
                        g.quiet_run = 0;
                    }
                    if g.quiet_run.is_multiple_of(512) {
                        let ms = (g.quiet_run as u64 * 1000 / g.sr.max(1) as u64) as u32;
                        self.quiet_ms.store(ms, Ordering::Relaxed);
                    }
                    if g.cur_gain != g.cur_gain_tgt {
                        let (cur, tgt, step) = (g.cur_gain, g.cur_gain_tgt, g.cur_gain_step);
                        g.cur_gain = if (tgt - cur).abs() <= step {
                            tgt
                        } else {
                            cur + step.copysign(tgt - cur)
                        };
                    }
                    if g.cur_gain != 1.0 {
                        apply_gain(&mut a, g.cur_gain);
                    }
                }
            }
            // Only consume the incoming decoder during a crossfade. For
            // gapless, it stays queued and starts the instant current ends.
            if g.xf_len > 0 && (!waiting || !a_alive) && g.inc_hold > 0 && a_alive {
                // DJ cut: the new song waits, silent, for its moment.
                g.inc_hold -= 1;
                held = true;
            } else if g.xf_len > 0 && (!waiting || !a_alive) {
                if let Some(src) = g.incoming.as_mut() {
                    b_alive = true;
                    match g.inc_vari.pull(&mut b, |f| pull_raw(src, f)) {
                        FrameRes::Ok => {
                            g.inc_pos += g.inc_vari.rate;
                            if g.inc_gain != 1.0 {
                                apply_gain(&mut b, g.inc_gain);
                            }
                        }
                        FrameRes::Buffering => b_buf = true,
                        FrameRes::Ended | FrameRes::Stall(_) => b_alive = false,
                    }
                }
            }
        }
        if waiting {
            if a_alive {
                g.xf_wait -= 1;
            } else {
                g.xf_wait = 0;
            }
        }
        // Which deck drives the position clock this frame, and how fast.
        let mut clock_rate = g.cur_vari.rate;

        // Crossfade handoff.
        let mut mixed = a.clone();
        if g.xf_len > 0 && waiting && a_alive {
            // Still lined up for the beat: outgoing alone, clock held.
            clock_rate = 0.0;
        } else if g.xf_len > 0 && (b_alive || g.incoming.is_some()) {
            let t = (g.xf_pos as f32 / g.xf_len as f32).clamp(0.0, 1.0);
            if g.xf_ui {
                let milli = ((t * 1000.0).round() as u32).clamp(1, 1000);
                self.xf_milli.store(milli, Ordering::Relaxed);
            }
            // Default shape is equal-power: cos/sin of π/2 keeps perceived
            // loudness constant.
            let (go, gi) = g.shape.gains(t);
            let filter = g.shape.filter;
            let dj = g.shape.dj;
            let dj_on = dj.active()
                && g.hp_out.len() >= ch
                && g.hp_in.len() >= ch
                && g.lp_out.len() >= ch;
            if dj_on {
                // DJ transition: three filters, an echo, faders.
                let l = dj_levels(dj, t);
                if g.xf_pos.is_multiple_of(32) {
                    let sr = g.sr as f32;
                    for f in g.hp_out.iter_mut() {
                        f.set_highpass(l.out_hp, sr);
                    }
                    for f in g.lp_out.iter_mut() {
                        f.set_lowpass(l.out_lp, sr);
                    }
                    for f in g.hp_in.iter_mut() {
                        f.set_highpass(l.in_hp, sr);
                    }
                }
                // Both decks near full level mid-mix: a little headroom.
                let trim = 1.0 - 0.15 * l.out_gain.min(l.in_gain);
                let echo_on = g.echo.len() >= ch;
                let ei = g.echo_i;
                // Noise riser (mono), high-passed on a rising sweep.
                let noise = if l.riser > 1e-4 {
                    if g.xf_pos.is_multiple_of(32) {
                        let sr = g.sr as f32;
                        g.riser_f.set_highpass(l.riser_hz, sr);
                    }
                    g.rng ^= g.rng << 13;
                    g.rng ^= g.rng >> 17;
                    g.rng ^= g.rng << 5;
                    let n = (g.rng as f32 / u32::MAX as f32) * 2.0 - 1.0;
                    g.riser_f.process(n * 0.09 * i16::MAX as f32 * l.riser)
                } else {
                    0.0
                };
                for i in 0..ch {
                    let va = g.lp_out[i].process(g.hp_out[i].process(a[i] as f32));
                    let vb = g.hp_in[i].process(b[i] as f32);
                    let mut wet = 0.0;
                    if echo_on {
                        let line = &mut g.echo[i];
                        let y = line[ei];
                        line[ei] = va * l.echo_send + y * ECHO_FEEDBACK;
                        wet = y * l.echo_gain;
                    }
                    let v = (va * l.out_gain + wet + vb * l.in_gain + noise) * trim;
                    mixed[i] = soft_clip(v).round() as i16;
                }
                if echo_on {
                    let n = g.echo[0].len().max(1);
                    g.echo_i = (ei + 1) % n;
                }
            } else if filter.lowpass_out() || filter.highpass_in() {
                let sr = g.sr as f32;
                if g.xf_pos.is_multiple_of(32) {
                    let to = g.shape.out_progress(t);
                    let ti = g.shape.in_progress(t);
                    let lp = sweep_hz(18_000.0, 280.0, to);
                    let hp = sweep_hz(900.0, 20.0, ti);
                    for f in g.lp_out.iter_mut() {
                        f.set_lowpass(lp, sr);
                    }
                    for f in g.hp_in.iter_mut() {
                        f.set_highpass(hp, sr);
                    }
                }
                for i in 0..ch.min(g.lp_out.len()) {
                    if filter.lowpass_out() {
                        a[i] = g.lp_out[i]
                            .process(a[i] as f32)
                            .round()
                            .clamp(i16::MIN as f32, i16::MAX as f32)
                            as i16;
                    }
                    if filter.highpass_in() {
                        b[i] = g.hp_in[i]
                            .process(b[i] as f32)
                            .round()
                            .clamp(i16::MIN as f32, i16::MAX as f32)
                            as i16;
                    }
                }
            }
            if !dj_on {
                for i in 0..ch {
                    let va = a[i] as f32 * go;
                    let vb = b[i] as f32 * gi;
                    mixed[i] = (va + vb).round().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
                }
            }
            // The new song's clock starts when it does.
            clock_rate = if held { 0.0 } else { g.inc_vari.rate };
            g.xf_pos = g.xf_pos.saturating_add(1);
            if g.xf_pos >= g.xf_len || !a_alive {
                let was_ui = g.xf_ui;
                g.promote_incoming();
                g.xf_len = 0;
                g.xf_pos = 0;
                g.xf_ui = false;
                if was_ui {
                    self.xf_milli.store(0, Ordering::Relaxed);
                }
                a_alive = b_alive || g.current.is_some();
            }
        } else if !a_alive {
            if g.incoming.is_some() {
                // Gapless: incoming takes over with no overlap and no silence.
                g.promote_incoming();
                // The new track starts at 0:00. Without this the clock kept the
                // old track's elapsed time, the new one looked finished at once
                // and the player chained through the queue (song spam).
                self.samples.store(0, Ordering::Relaxed);
                mixed = b;
                a_alive = b_alive;
            } else if a_stall.is_some() {
                // Mid-play 403/stall: drop the dead decoder, ask for a
                // re-resolve at the current position. Never auto-advance.
                let _ = g.current.take();
                g.finished = false;
                if let Some(msg) = a_stall.as_ref() {
                    eprintln!(
                        "playback stall: {msg}; re-resolving, not advancing"
                    );
                }
                self.recover.store(true, Ordering::SeqCst);
                self.buffering.store(true, Ordering::Relaxed);
                self.phase.store(4, Ordering::Relaxed);
            } else if a_buf {
                // Still the same track; just waiting on the downloader.
                a_alive = true;
            } else if !frozen && g.current.take().is_some() {
                g.finished = true;
            }
        }

        if a_buf || b_buf {
            if !self.buffering.swap(true, Ordering::Relaxed) {
                eprintln!("underrun: pausing clock, waiting on downloader");
            }
            let ph = self.phase.load(Ordering::Relaxed);
            if ph == 1 {
                self.phase.store(4, Ordering::Relaxed);
            }
        } else if a_alive && self.buffering.swap(false, Ordering::Relaxed) {
            if self.phase.load(Ordering::Relaxed) == 4 {
                self.phase.store(1, Ordering::Relaxed);
            }
            eprintln!("underrun: resumed, clock running");
        }

        if g.finished && g.incoming.is_none() && g.current.is_none() && a_stall.is_none() {
            self.ended.store(true, Ordering::Relaxed);
            self.phase.store(0, Ordering::Relaxed);
            self.buffering.store(false, Ordering::Relaxed);
            g.frame = vec![0; ch];
            return;
        }

        g.step_env();
        // Cosine ease on the click envelope so pause/resume is also smooth.
        let gain = (g.env * std::f32::consts::FRAC_PI_2).sin();
        for s in mixed.iter_mut() {
            *s = (*s as f32 * gain).round() as i16;
        }
        g.eq.process_frame(&mut mixed, ch);
        // The mixer owns the position clock. Do not increment while
        // buffering or paused - that was a source of "time runs, silence".
        // AudioSource used to also increment, doubling the clock (and
        // firing blend/end ~2× early, which skipped ahead).
        // Varispeed advances the clock by the source frames consumed, so
        // at the normal rate of 1 this adds exactly one frame per frame.
        if a_alive && !frozen && !a_buf {
            g.clock_acc += clock_rate;
            let whole = g.clock_acc.floor();
            if whole >= 1.0 {
                g.clock_acc -= whole;
                self.samples
                    .fetch_add(ch as u64 * whole as u64, Ordering::Relaxed);
            }
        }
        g.frame = mixed;
    }
}

impl Iterator for MixerSource {
    type Item = i16;
    fn next(&mut self) -> Option<Self::Item> {
        // Always yield: the sink stays attached for the life of the thread.
        let v = self.pull_frame().unwrap_or(0);
        if crate::viz::on() {
            self.viz_n = self.viz_n.wrapping_add(1);
            if self.viz_n % 4096 == 1 {
                let g = self.inner.lock();
                crate::viz::set_format(g.sr, g.ch);
            }
            crate::viz::push(v);
        }
        #[cfg(feature = "tv")]
        if crate::tv::on() {
            self.tv.push(v);
            // The frame just finished, so channels never get swapped.
            if self.tv.len() >= 1024 {
                let g = self.inner.lock();
                if g.frame_i >= g.frame.len() {
                    crate::tv::push(g.sr, g.ch, &self.tv);
                    self.tv.clear();
                }
            }
        } else if !self.tv.is_empty() {
            self.tv.clear();
        }
        Some(v)
    }
}

impl Source for MixerSource {
    fn current_frame_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> u16 {
        self.inner.lock().ch.max(1)
    }
    fn sample_rate(&self) -> u32 {
        self.inner.lock().sr.max(1)
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

#[cfg(test)]
mod clock_tests {
    use super::*;

    struct Rig {
        mixer: Mixer,
        src: MixerSource,
        samples: Arc<AtomicU64>,
        ended: Arc<AtomicBool>,
        phase: Arc<AtomicU8>,
    }

    fn rig() -> Rig {
        let samples = Arc::new(AtomicU64::new(0));
        let ended = Arc::new(AtomicBool::new(false));
        let phase = Arc::new(AtomicU8::new(0));
        let mixer = Mixer::new(
            samples.clone(),
            Arc::new(AtomicU32::new(44100)),
            Arc::new(AtomicU32::new(2)),
            ended.clone(),
            phase.clone(),
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicU32::new(0)),
            Arc::new(AtomicU32::new(0)),
        );
        let src = mixer.source();
        Rig { mixer, src, samples, ended, phase }
    }

    const SR: u32 = 8000;

    fn track(secs: f32) -> AudioSource {
        let body = crate::decode::GrowingBody::from_complete(crate::local_files::tests::wav(secs, SR, 2, &[]));
        crate::decode::open(body, 0.0).unwrap()
    }

    impl Rig {
        fn clock(&self) -> f64 {
            self.samples.load(Ordering::Relaxed) as f64 / (SR as f64 * 2.0)
        }
        /// Pull `secs` of output.
        fn run(&mut self, secs: f64) {
            for _ in 0..(secs * SR as f64 * 2.0) as usize {
                self.src.next();
            }
        }
        /// Pull until the mixer reports the end (or `max` seconds).
        fn run_to_end(&mut self, max: f64) -> f64 {
            let mut t = 0usize;
            while !self.ended.load(Ordering::Relaxed) && (t as f64) < max * SR as f64 * 2.0 {
                self.src.next();
                t += 1;
            }
            t as f64 / (SR as f64 * 2.0)
        }
    }

    #[test]
    fn gapless_clock_runs_through_the_next_song() {
        let mut r = rig();
        r.mixer.play(track(3.0), 0.01);
        r.run(2.7);
        r.mixer.queue_gapless(track(4.0));
        r.samples.store(0, Ordering::Relaxed); // what Cmd::Gapless does
        r.run(1.0);
        let mid = r.clock();
        let rest = r.run_to_end(10.0);
        println!("gapless: clock after 1s {mid:.2}, end after {rest:.2}s more, clock {:.2} phase {}", r.clock(), r.phase.load(Ordering::Relaxed));
        assert!(r.clock() > 3.5, "clock at end {:.2}", r.clock());
    }

    #[test]
    fn gapless_after_outgoing_already_ended() {
        let mut r = rig();
        r.mixer.play(track(3.0), 0.01);
        r.run_to_end(10.0);
        assert_eq!(r.phase.load(Ordering::Relaxed), 0);
        r.mixer.queue_gapless(track(4.0));
        r.samples.store(0, Ordering::Relaxed);
        let rest = r.run_to_end(10.0);
        println!("late gapless: played {rest:.2}s, clock {:.2}", r.clock());
        assert!(r.clock() > 3.5, "clock at end {:.2}", r.clock());
    }

    #[test]
    fn crossfade_clock_runs_through_the_next_song() {
        let mut r = rig();
        r.mixer.play(track(6.0), 0.01);
        r.run(4.0);
        r.mixer.crossfade_plan(track(5.0), XfPlan::simple(1.5));
        let rest = r.run_to_end(15.0);
        println!("crossfade: played {rest:.2}s, clock {:.2}", r.clock());
        assert!(r.clock() > 4.5, "clock at end {:.2}", r.clock());
    }
}
