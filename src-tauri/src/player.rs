use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use parking_lot::Mutex;
use rodio::Sink;

use crate::analysis::{Analyzer, TrackAnalysis};
use crate::models::{PlayerState, Track};
use crate::transition::XfConfig;
use crate::ytm::Stream;

/// Commands sent to the audio thread.
enum Cmd {
    Play(Arc<crate::decode::GrowingBody>, f64),
    Arm(Arc<crate::decode::GrowingBody>, f64),
    Crossfade(Arc<crate::decode::GrowingBody>, f64, Box<XfConfig>, Box<XfHints>),
    /// Analysis for a crossfade finished off-thread; `u64` is the command
    /// generation it was started for (stale results are dropped).
    XfReady(Box<crate::decode::AudioSource>, Box<crate::mix::XfPlan>, u64),
    Gapless(Arc<crate::decode::GrowingBody>, f64),
    Cut(Arc<crate::decode::GrowingBody>, f64),
    Pause,
    Resume,
    Stop,
    Seek(f64),
    Volume(f32),
    Eq([f32; crate::eq::BANDS], bool),
    Fx(crate::mix::Fx),
    /// Move playback to another output device (None = system default).
    Output(Option<String>),
    /// Loudness gain for the deck loaded by the next play-type command.
    NextGain(f32),
    /// Loudness gain for what is audible now (its analysis just finished).
    LiveGain(f32),
}

/// Cached analysis of both sides of a crossfade (see `analysis.rs`).
#[derive(Default)]
struct XfHints {
    out: Option<TrackAnalysis>,
    inc: Option<TrackAnalysis>,
    /// AutoMix DJ mode: the move planned for this pair of songs.
    dj: Option<crate::automix::DjPlan>,
    /// Loudness normalization is on (both decks already levelled).
    normalized: bool,
}

/// How to start a new decoder relative to whatever is already playing.
#[derive(Clone, Copy, Debug)]
pub enum PlayStyle {
    /// Fade in from silence (first track, or a hard start).
    Fresh,
    /// Decode and sit paused at `start` (session restore).
    Armed,
    /// Short equal-power dip when skipping.
    Cut,
    /// Shaped overlap of `f32` seconds (curves/BPM from the transition
    /// settings).
    Crossfade(f32),
    /// Queue the decoder to start the instant the current one ends.
    Gapless,
}

/// Shortest A-B loop worth repeating.
const AB_MIN_S: f64 = 1.0;
/// B stays this far from the end so the track can't finish before the jump back.
const AB_END_GAP_S: f64 = 0.6;

struct AbLoop {
    id: String,
    a: f64,
    b: Option<f64>,
}

#[derive(Clone)]
pub struct Player {
    tx: std::sync::mpsc::Sender<Cmd>,
    state: Arc<Mutex<PlayerState>>,
    /// Playback position in samples (f32 interleaved) from the start of the
    /// current source, plus the seek origin stored in `state.position`.
    samples: Arc<AtomicU64>,
    sample_rate: Arc<AtomicU32>,
    channels: Arc<AtomicU32>,
    ended: Arc<AtomicBool>,
    /// 0 = idle, 1 = playing, 2 = paused, 3 = loading
    phase: Arc<AtomicU8>,
    current_audio: Arc<Mutex<Option<Arc<crate::decode::GrowingBody>>>>,
    xf_on: Arc<AtomicBool>,
    xf_ms: Arc<AtomicU32>,
    xf_manual: Arc<AtomicBool>,
    album_cont: Arc<AtomicBool>,
    /// Curves, filter, smart start, and BPM matching settings.
    xf_cfg: Arc<Mutex<XfConfig>>,
    /// How long the current track has been silent (smart start).
    quiet_ms: Arc<AtomicU32>,
    blending: Arc<AtomicBool>,
    /// If the user hits play while a session is still arming.
    want_play: Arc<AtomicBool>,
    buffering: Arc<AtomicBool>,
    /// Spotify's player isn't making sound yet (see spotify::soloist).
    waiting: Arc<AtomicBool>,
    recover: Arc<AtomicBool>,
    has_src: Arc<AtomicBool>,
    recovering: Arc<AtomicBool>,
    last_ended: Arc<Mutex<Option<String>>>,
    last_recover: Arc<Mutex<Option<Instant>>>,
    /// (track id, count) of premature track-ends turned into re-resolves.
    early_ends: Arc<Mutex<(String, u32)>>,
    /// Where a premature end cut the song off: the re-resolve picks up there.
    recover_at: Arc<Mutex<Option<f64>>>,
    /// Set by adopt_track after a successful blend; take_ended must not
    /// also advance (that restarted the same song or skipped ahead).
    blend_adopted: Arc<AtomicBool>,
    /// Bumped on every prepare/play so a stale crossfade from the previous
    /// queue cannot adopt into the new one.
    play_gen: Arc<AtomicU64>,
    /// Next track to show in the UI once the mixer actually starts it.
    /// Avoids "new title, old audio" while crossfade analysis is in flight.
    pending_adopt: Arc<Mutex<Option<(Track, usize, u64)>>>,
    /// Like/dislike for the pending adopt track. Applied with the title swap
    /// so the heart does not flip to the next song mid-crossfade.
    pending_rating: Arc<Mutex<Option<(bool, bool)>>>,
    /// Original playlist order while shuffle is on (for restore + Up next).
    linear_queue: Arc<Mutex<Option<Linear>>>,
    /// Per-track loudness / beat cache.
    analyzer: Arc<Mutex<Option<Arc<Analyzer>>>>,
    /// Loudness normalization target in LUFS (None = off).
    normalize: Arc<Mutex<Option<f32>>>,
    /// Video id of the track the mixer is (about to be) playing.
    audible: Arc<Mutex<String>>,
    /// Auto-DJ wants upcoming tracks analysed.
    auto_dj: Arc<AtomicBool>,
    /// AutoMix: per-transition timing chosen from the outgoing track.
    automix: Arc<AtomicBool>,
    /// AutoMix DJ mode (phrase mixes, EQ bass swap, echo out).
    automix_dj: Arc<AtomicBool>,
    /// DJ move planned for the blend being started: (out id, in id, plan).
    dj_plan: Arc<Mutex<Option<(String, String, crate::automix::DjPlan)>>>,
    /// Last DJ move played, so the set stays varied.
    last_dj: Arc<Mutex<Option<crate::transition::DjStyle>>>,
    waveform: Arc<AtomicBool>,
    /// Mashups and running look songs up by tempo and key.
    measure: Arc<AtomicBool>,
    /// The speed asked for (speed, keep pitch, reverb, karaoke), and the one
    /// that goes before it while songs follow one's steps.
    fx: Arc<Mutex<((f64, bool, f64, f64), Option<f64>)>>,
    /// Live crossfade progress‰ from the mixer (0 = idle).
    xf_milli: Arc<AtomicU32>,
    /// Outgoing track while a shaped crossfade is audible (for the UI morph).
    xfade_from: Arc<Mutex<Option<Track>>>,
    /// Last manual Next/Prev/pick time — rapid skips skip the long fade.
    last_manual: Arc<Mutex<Option<Instant>>>,
    ab: Arc<Mutex<Option<AbLoop>>>,
    /// How many times [`Self::seek`] was called.
    seeks: Arc<AtomicU64>,
}

impl Player {
    pub fn start() -> Self {
        let (tx, rx) = std::sync::mpsc::channel::<Cmd>();
        let state = Arc::new(Mutex::new(PlayerState::default()));
        let samples = Arc::new(AtomicU64::new(0));
        let sample_rate = Arc::new(AtomicU32::new(44100));
        let channels = Arc::new(AtomicU32::new(2));
        let ended = Arc::new(AtomicBool::new(false));
        let phase = Arc::new(AtomicU8::new(0));
        let current_audio = Arc::new(Mutex::new(None));
        let xf_on = Arc::new(AtomicBool::new(true));
        let xf_ms = Arc::new(AtomicU32::new(4000));
        let xf_manual = Arc::new(AtomicBool::new(true));
        let album_cont = Arc::new(AtomicBool::new(true));
        let xf_cfg = Arc::new(Mutex::new(XfConfig::simple(4.0)));
        let quiet_ms = Arc::new(AtomicU32::new(0));
        let blending = Arc::new(AtomicBool::new(false));
        let want_play = Arc::new(AtomicBool::new(false));
        let buffering = Arc::new(AtomicBool::new(false));
        let recover = Arc::new(AtomicBool::new(false));
        let has_src = Arc::new(AtomicBool::new(false));
        let recovering = Arc::new(AtomicBool::new(false));
        let last_ended = Arc::new(Mutex::new(None));
        let last_recover = Arc::new(Mutex::new(None));
        let early_ends = Arc::new(Mutex::new((String::new(), 0u32)));
        let blend_adopted = Arc::new(AtomicBool::new(false));
        let play_gen = Arc::new(AtomicU64::new(0));
        let pending_adopt = Arc::new(Mutex::new(None));
        let pending_rating = Arc::new(Mutex::new(None));
        let linear_queue = Arc::new(Mutex::new(None));
        let xf_milli = Arc::new(AtomicU32::new(0));
        let xfade_from = Arc::new(Mutex::new(None));
        let last_manual = Arc::new(Mutex::new(None));

        let samples_t = samples.clone();
        let rate_t = sample_rate.clone();
        let ch_t = channels.clone();
        let ended_t = ended.clone();
        let phase_t = phase.clone();
        let audio_t = current_audio.clone();
        let state_t = state.clone();
        let buffering_t = buffering.clone();
        let recover_t = recover.clone();
        let has_src_t = has_src.clone();
        let tx_t = tx.clone();
        let cfg_t = xf_cfg.clone();
        let quiet_t = quiet_ms.clone();
        let pending_t = pending_adopt.clone();
        let pending_rating_t = pending_rating.clone();
        let play_gen_t = play_gen.clone();
        let blend_adopted_t = blend_adopted.clone();
        let quiet_ms_t = quiet_ms.clone();
        let blending_t = blending.clone();
        let last_ended_t = last_ended.clone();
        let xf_milli_t = xf_milli.clone();

        std::thread::Builder::new()
            .name("tarn-audio".into())
            .spawn(move || {
                audio_thread(
                    rx,
                    samples_t,
                    rate_t,
                    ch_t,
                    ended_t,
                    phase_t,
                    audio_t,
                    state_t,
                    buffering_t,
                    recover_t,
                    has_src_t,
                    xf_milli_t,
                    AudioExtras {
                        tx: tx_t,
                        cfg: cfg_t,
                        quiet_ms: quiet_t,
                        pending_adopt: pending_t,
                        pending_rating: pending_rating_t,
                        play_gen: play_gen_t,
                        blend_adopted: blend_adopted_t,
                        quiet_clear: quiet_ms_t,
                        blending: blending_t,
                        last_ended: last_ended_t,
                    },
                )
            })
            .expect("audio thread");

        Self {
            tx,
            state,
            samples,
            sample_rate,
            channels,
            ended,
            phase,
            current_audio,
            xf_on,
            xf_ms,
            xf_manual,
            album_cont,
            xf_cfg,
            quiet_ms,
            blending,
            want_play,
            buffering,
            recover,
            has_src,
            recovering,
            last_ended,
            last_recover,
            early_ends,
            blend_adopted,
            play_gen,
            pending_adopt,
            pending_rating,
            linear_queue,
            recover_at: Arc::new(Mutex::new(None)),
            waiting: Default::default(),
            analyzer: Arc::new(Mutex::new(None)),
            normalize: Arc::new(Mutex::new(None)),
            audible: Arc::new(Mutex::new(String::new())),
            auto_dj: Arc::new(AtomicBool::new(false)),
            automix: Arc::new(AtomicBool::new(false)),
            automix_dj: Arc::new(AtomicBool::new(false)),
            dj_plan: Arc::new(Mutex::new(None)),
            last_dj: Arc::new(Mutex::new(None)),
            waveform: Arc::new(AtomicBool::new(false)),
            measure: Arc::new(AtomicBool::new(false)),
            fx: Arc::new(Mutex::new(((1.0, false, 0.0, 0.0), None))),
            xf_milli,
            xfade_from,
            last_manual,
            ab: Arc::new(Mutex::new(None)),
            seeks: Arc::new(AtomicU64::new(0)),
        }
    }

    fn same_track_set(a: &[Track], b: &[Track]) -> bool {
        if a.len() != b.len() {
            return false;
        }
        let mut aa: Vec<&str> = a.iter().map(|t| t.id.as_str()).collect();
        let mut bb: Vec<&str> = b.iter().map(|t| t.id.as_str()).collect();
        aa.sort_unstable();
        bb.sort_unstable();
        aa == bb
    }

    /// Put the current track first, shuffle the rest. Updates `index` to 0.
    /// Shuffle `queue` with the current entry first. Returns, for each new
    /// position, where that entry was before (the shuffle map).
    fn shuffle_queue_view(queue: &mut Vec<Track>, index: &mut usize) -> Vec<usize> {
        use rand::seq::SliceRandom;
        if queue.len() <= 1 {
            *index = 0;
            return (0..queue.len()).collect();
        }
        let cur = (*index).min(queue.len() - 1);
        let mut rest: Vec<usize> = (0..queue.len()).filter(|&i| i != cur).collect();
        rest.shuffle(&mut rand::thread_rng());
        // Smart shuffle: artists spread out, recently heard songs last.
        let prev = crate::smart::artist_key(&queue[cur]);
        let rest = crate::smart::spread_order(queue, rest, Some(&prev));
        let order: Vec<usize> = std::iter::once(cur).chain(rest).collect();
        *queue = order.iter().map(|&i| queue[i].clone()).collect();
        *index = 0;
        order
    }

    /// Start shuffling `linear` with entry `index` playing first.
    fn shuffled(linear: Vec<Track>, index: usize) -> (Vec<Track>, usize, Linear) {
        let mut q = linear.clone();
        let mut i = index;
        let map = Self::shuffle_queue_view(&mut q, &mut i);
        (q, i, Linear { tracks: linear, map })
    }

    pub fn play_gen(&self) -> u64 {
        self.play_gen.load(Ordering::SeqCst)
    }

    pub fn snapshot(&self) -> PlayerState {
        let mut s = self.state.lock().clone();
        let rate = self.sample_rate.load(Ordering::Relaxed).max(1) as f64
            * self.channels.load(Ordering::Relaxed).max(1) as f64;
        let extra = self.samples.load(Ordering::Relaxed) as f64 / rate;
        let ph = self.phase.load(Ordering::Relaxed);
        // `position` in state is the seek origin; add consumed samples.
        // Phase 4 (buffering) keeps the last position: the mixer pauses the
        // clock, so `extra` does not run ahead of the audio.
        if ph != 0 {
            s.position = (s.position + extra).min(if s.duration > 0.0 {
                s.duration
            } else {
                f64::MAX
            });
        }
        s.playing = ph == 1 || ph == 4;
        s.loading = ph == 3;
        let body = self.current_audio.lock().clone();
        // Only the mixer/phase own the UI buffering bit. OR-ing the body's
        // transient wait flag left the play button spinning while audio was
        // already flowing (e.g. after a seek wait_len that never cleared it).
        s.buffering = ph == 4 || self.buffering.load(Ordering::Relaxed) || s.playing && self.waiting.load(Ordering::Relaxed);
        s.buffered = match body {
            Some(b) => b.buffered_secs(s.duration),
            None => if s.duration > 0.0 && !s.loading { s.duration } else { 0.0 },
        };
        let milli = self.xf_milli.load(Ordering::Relaxed);
        let arming = self.blending.load(Ordering::Relaxed)
            || self.pending_adopt.lock().is_some();
        let mut from = self.xfade_from.lock();
        if milli > 0 {
            s.xfade = Some((milli as f64 / 1000.0).clamp(0.0, 1.0));
            s.xfade_from = from.clone();
        } else if arming && from.is_some() {
            // Analysis / beat-wait: hold the ghost at 0 until audio overlaps.
            s.xfade = Some(0.0);
            s.xfade_from = from.clone();
        } else {
            *from = None;
            s.xfade = None;
            s.xfade_from = None;
        }
        let mut ab = self.ab.lock();
        if ab.as_ref().is_some_and(|l| s.track.as_ref().map(|t| &t.id) != Some(&l.id)) {
            *ab = None;
        }
        s.loop_a = ab.as_ref().map(|l| l.a);
        s.loop_b = ab.as_ref().and_then(|l| l.b);
        s
    }

    /// One press marks A, the next marks B and starts looping, the third clears.
    pub fn cycle_ab_loop(&self) {
        let s = self.snapshot();
        // A blend already under way would leave the track regardless.
        if s.loading || self.xfade_active() || self.blending.load(Ordering::Relaxed) {
            return;
        }
        let Some(id) = s.track.map(|t| t.id) else { return };
        let mut ab = self.ab.lock();
        *ab = match ab.take() {
            None => Some(AbLoop { id, a: s.position, b: None }),
            Some(l) if l.b.is_none() => {
                let end = if s.duration > 0.0 { s.duration - AB_END_GAP_S } else { f64::MAX };
                let b = s.position.min(end);
                if b - l.a >= AB_MIN_S {
                    Some(AbLoop { b: Some(b), ..l })
                } else {
                    Some(AbLoop { a: s.position, ..l })
                }
            }
            Some(_) => None,
        };
    }

    /// Jump back to A once playback reaches B. True when it jumped.
    pub fn ab_tick(&self) -> bool {
        // Seeking would cancel a blend that is already running.
        if self.phase.load(Ordering::Relaxed) != 1 || self.blending.load(Ordering::Relaxed) {
            return false;
        }
        let s = self.snapshot();
        match (s.loop_a, s.loop_b) {
            (Some(a), Some(b)) if s.position >= b => {
                self.seek(a);
                true
            }
            _ => false,
        }
    }

    /// True while a shaped crossfade is reporting UI progress (or arming).
    /// The song heard now (or mixing in), its audio and position.
    pub fn heard(&self) -> Option<(String, Arc<crate::decode::GrowingBody>, f64)> {
        let id = self.audible.lock().clone();
        let audio = self.current_audio.lock().clone()?;
        (!id.is_empty()).then(|| (id, audio, self.snapshot().position))
    }

    /// The current song played to its end and nothing came after it.
    #[cfg(desktop)]
    pub fn ran_out(&self) -> bool {
        let id = self.state.lock().track.as_ref().map(|t| t.id.clone());
        self.phase.load(Ordering::Relaxed) == 0 && id.is_some() && *self.last_ended.lock() == id
    }

    pub fn xfade_active(&self) -> bool {
        self.xf_milli.load(Ordering::Relaxed) > 0 || self.xfade_from.lock().is_some()
    }

    pub fn set_loading(&self, track: Track, queue: Vec<Track>, index: usize) {
        self.prepare(track, queue, index, 0.0, true);
    }

    pub fn prepare(
        &self,
        track: Track,
        queue: Vec<Track>,
        index: usize,
        position: f64,
        loading: bool,
    ) {
        // Invalidate any in-flight end-of-track blend from the previous queue.
        self.play_gen.fetch_add(1, Ordering::SeqCst);
        *self.pending_adopt.lock() = None;
        *self.pending_rating.lock() = None;
        self.ended.store(false, Ordering::Relaxed);
        self.recover.store(false, Ordering::Relaxed);
        *self.recover_at.lock() = None;
        self.buffering.store(false, Ordering::Relaxed);
        self.blending.store(false, Ordering::Relaxed);
        self.blend_adopted.store(false, Ordering::SeqCst);
        *self.last_ended.lock() = None;
        *self.xfade_from.lock() = None;
        self.xf_milli.store(0, Ordering::Relaxed);
        self.quiet_ms.store(0, Ordering::Relaxed);
        self.phase
            .store(if loading { 3 } else { 2 }, Ordering::Relaxed);
        {
            let mut ab = self.ab.lock();
            if ab.as_ref().is_some_and(|l| l.id != track.id) {
                *ab = None;
            }
        }
        self.want_play.store(false, Ordering::Relaxed);
        let mut track = track;
        track.ensure_cover();
        let mut queue = queue;
        for t in &mut queue {
            t.ensure_cover();
        }
        let mut s = self.state.lock();
        // Always take the new track's length (0 = not known yet). Keeping the
        // previous track's value would show the wrong total and leave the seek
        // bar pointing at the wrong length until the stream reports its own.
        s.duration = track
            .duration
            .filter(|&d| d > 0)
            .map(|d| d as f64)
            .unwrap_or(0.0);
        s.track = Some(track);
        s.loading = loading;
        s.playing = false;
        s.position = position.max(0.0);
        s.error = None;
        Self::install_queue(&mut s, &self.linear_queue, queue, index);
    }

    /// Manual skip / pick-another-track with crossfade (or cut): keep the
    /// outgoing title, duration, index and seek clock until the mixer
    /// actually starts the overlap. Early `prepare()` used to swap in the
    /// next track at position 0 while `samples` still held the old elapsed
    /// time, so the bar snapped to the end of the new song mid-fade.
    ///
    /// Returns the (possibly shuffle-remapped) queue index for `queue_adopt`.
    pub fn begin_manual_blend(&self, queue: Vec<Track>, index: usize) -> usize {
        self.play_gen.fetch_add(1, Ordering::SeqCst);
        *self.ab.lock() = None;
        *self.pending_adopt.lock() = None;
        // Keep pending_rating: start_playback stashes the next heart before this.
        self.ended.store(false, Ordering::Relaxed);
        self.recover.store(false, Ordering::Relaxed);
        self.buffering.store(false, Ordering::Relaxed);
        self.blending.store(true, Ordering::Relaxed);
        self.blend_adopted.store(false, Ordering::SeqCst);
        *self.last_ended.lock() = None;
        self.quiet_ms.store(0, Ordering::Relaxed);
        let mut queue = queue;
        for t in &mut queue {
            t.ensure_cover();
        }
        let mut s = self.state.lock();
        s.error = None;
        // Keep showing the outgoing index until adopt; only refresh the list.
        let keep = s.index;
        let mapped = Self::install_queue(&mut s, &self.linear_queue, queue, index);
        s.index = keep.min(s.queue.len().saturating_sub(1));
        mapped
    }

    fn install_queue(
        s: &mut PlayerState,
        linear_queue: &Arc<Mutex<Option<Linear>>>,
        queue: Vec<Track>,
        index: usize,
    ) -> usize {
        if s.shuffle {
            let mut lin = linear_queue.lock();
            if let Some(l) = lin
                .as_mut()
                .filter(|l| Self::same_track_set(&l.tracks, &queue))
            {
                // Same playlist (e.g. click in Up next) - keep linear, keep order.
                if !same_ids(&s.queue, &queue) {
                    l.map = l.match_map(&queue);
                }
                s.queue = queue;
                s.index = index;
                index
            } else {
                // New playlist while shuffle is on: remember linear, show shuffled.
                let (q, i, l) = Self::shuffled(queue, index);
                *lin = Some(l);
                s.queue = q;
                s.index = i;
                i
            }
        } else {
            *linear_queue.lock() = None;
            s.queue = queue;
            s.index = index;
            index
        }
    }



    pub fn set_accent(&self, rgb: Option<[u8; 3]>) {
        self.state.lock().accent = rgb;
    }

    pub fn set_error(&self, msg: String) {
        self.phase.store(0, Ordering::Relaxed);
        self.buffering.store(false, Ordering::Relaxed);
        self.recover.store(false, Ordering::Relaxed);
        let mut s = self.state.lock();
        s.loading = false;
        s.playing = false;
        s.error = Some(msg);
    }

    /// Remember a track's length once it's known, so lists (Up next) that
    /// were given a track without one can show it. Matched by id.
    pub fn fill_track_duration(&self, id: &str, d: f64) {
        if d <= 0.0 {
            return;
        }
        let secs = d.round() as u32;
        let mut s = self.state.lock();
        let fill = |t: &mut Track| {
            if t.id == id && t.duration.map_or(true, |x| x == 0) {
                t.duration = Some(secs);
            }
        };
        if let Some(t) = s.track.as_mut() {
            fill(t);
        }
        for t in s.queue.iter_mut() {
            fill(t);
        }
    }

    /// Put the artist on songs that were given without one, by id. Queues
    /// saved while fan uploads were taken for podcast episodes have such
    /// songs, so whether it is an episode is corrected too.
    pub fn fill_missing_artists(&self, known: &std::collections::HashMap<&str, &Track>) -> usize {
        let mut n = 0;
        let mut fill = |t: &mut Track| {
            if !t.artists.is_empty() {
                return;
            }
            if let Some(k) = known.get(t.id.as_str()).filter(|k| !k.artists.is_empty()) {
                t.artists = k.artists.clone();
                t.artist_ids = k.artist_ids.clone();
                t.is_episode = k.is_episode;
                if t.album.is_none() {
                    t.album = k.album.clone();
                    t.album_id = k.album_id.clone();
                }
                n += 1;
            }
        };
        let mut s = self.state.lock();
        if let Some(t) = s.track.as_mut() {
            fill(t);
        }
        for t in s.queue.iter_mut() {
            fill(t);
        }
        n
    }

    pub fn set_duration(&self, d: f64) {
        let mut s = self.state.lock();
        if d > 0.0 {
            s.duration = d;
            if let Some(b) = self.current_audio.lock().as_ref() {
                b.set_duration(d);
            }
        }
    }

    pub fn play_stream(
        &self,
        _stream: Stream,
        audio: Arc<crate::decode::GrowingBody>,
        start: f64,
        style: PlayStyle,
    ) -> Result<()> {
        {
            let dur = self.state.lock().duration;
            if dur > 0.0 {
                audio.set_duration(dur);
            }
        }
        *self.current_audio.lock() = Some(audio.clone());
        let body = audio.clone();
        let blendish = matches!(
            style,
            PlayStyle::Crossfade(_) | PlayStyle::Gapless | PlayStyle::Cut
        );
        // Natural end-blend queues adopt first; keep the outgoing clock so
        // the UI doesn't show the next title at 0:00 while old audio plays.
        // Manual next/prepare already swapped the track - reset as usual.
        let keep_clock = self.pending_adopt.lock().is_some();
        if !keep_clock {
            self.samples.store(0, Ordering::Relaxed);
            let mut s = self.state.lock();
            s.position = start;
        }
        self.ended.store(false, Ordering::Relaxed);
        if !blendish {
            *self.last_ended.lock() = None;
        }
        self.recovering.store(false, Ordering::Relaxed);
        self.blending.store(blendish, Ordering::Relaxed);
        // Which track this audio is: a queued blend adopts later, otherwise
        // the state already shows it.
        let in_id = match self.pending_adopt.lock().as_ref() {
            Some((t, _, _)) => t.id.clone(),
            None => self
                .state
                .lock()
                .track
                .as_ref()
                .map(|t| t.id.clone())
                .unwrap_or_default(),
        };
        // Karaoke with AI already did this one.
        if let Some(s) = crate::stem::get(&in_id) {
            body.set_stem(Some(s));
        }
        let out_id = std::mem::replace(&mut *self.audible.lock(), in_id.clone());
        // Stash the audible/UI track so the front-end can morph covers while
        // the mixer overlaps. Arm progress immediately so analysis wait does
        // not clear the ghost on the next snapshot. Short cuts clear it.
        if matches!(style, PlayStyle::Crossfade(_)) {
            let outgoing = self.state.lock().track.clone();
            *self.xfade_from.lock() = outgoing;
            // 1‰ placeholder until the mixer reports real progress.
            if self.xf_milli.load(Ordering::Relaxed) == 0 {
                self.xf_milli.store(1, Ordering::Relaxed);
            }
        } else {
            *self.xfade_from.lock() = None;
            self.xf_milli.store(0, Ordering::Relaxed);
        }
        self.analyze(&in_id, audio.clone());
        let _ = self.tx.send(Cmd::NextGain(self.gain_for(&in_id)));
        let cmd = match style {
            PlayStyle::Fresh => Cmd::Play(audio, start),
            PlayStyle::Armed => {
                if self.want_play.load(Ordering::Relaxed) {
                    Cmd::Play(audio, start)
                } else {
                    Cmd::Arm(audio, start)
                }
            }
            PlayStyle::Cut => Cmd::Cut(audio, start),
            PlayStyle::Crossfade(s) => {
                let mut cfg = self.xf_cfg.lock().clone();
                cfg.shape.secs = s;
                let hints = if cfg.bpm_match || cfg.smart {
                    XfHints {
                        out: self.cached(&out_id),
                        inc: self.cached(&in_id),
                        dj: self
                            .dj_plan
                            .lock()
                            .take()
                            .filter(|(o, i, _)| *o == out_id && *i == in_id)
                            .map(|(_, _, p)| p),
                        normalized: self.normalize.lock().is_some(),
                    }
                } else {
                    XfHints::default()
                };
                Cmd::Crossfade(audio, start, Box::new(cfg), Box::new(hints))
            }
            PlayStyle::Gapless => Cmd::Gapless(audio, start),
        };
        self.tx
            .send(cmd)
            .map_err(|_| anyhow!("audio thread died"))?;
        // The blend itself is underway; clear the "due" latch so the next
        // track can be armed later. User-skip blending is already applied.
        if matches!(style, PlayStyle::Cut | PlayStyle::Fresh | PlayStyle::Armed) {
            self.blending.store(false, Ordering::Relaxed);
        }
        Ok(())
    }

    pub fn set_crossfade(&self, on: bool, seconds: f64, album_continuity: bool, manual: bool) {
        self.xf_on.store(on, Ordering::Relaxed);
        let ms = (seconds.clamp(0.0, 20.0) * 1000.0).round() as u32;
        self.xf_ms.store(ms, Ordering::Relaxed);
        self.album_cont.store(album_continuity, Ordering::Relaxed);
        self.xf_manual.store(manual, Ordering::Relaxed);
        self.xf_cfg.lock().shape.secs = ms as f32 / 1000.0;
    }

    /// Curves, filter sweep, smart start, and BPM matching.
    pub fn set_analyzer(&self, a: Arc<Analyzer>) {
        *self.analyzer.lock() = Some(a);
    }

    /// Loudness normalization on/off and its target level (LUFS).
    pub fn set_normalize(&self, on: bool, target: f32) {
        let new = on.then_some(target.clamp(-30.0, -5.0));
        let old = std::mem::replace(&mut *self.normalize.lock(), new);
        if old != new {
            // Re-level the playing track right away.
            let id = self.audible.lock().clone();
            let _ = self.tx.send(Cmd::LiveGain(self.gain_for(&id)));
        }
    }

    /// True when a feature needs per-track analysis (normalization or BPM
    /// matching), so nothing is decoded in the background otherwise.
    pub fn wants_analysis(&self) -> bool {
        self.normalize.lock().is_some()
            || self.xf_cfg.lock().bpm_match
            || self.auto_dj.load(Ordering::Relaxed)
            || self.automix.load(Ordering::Relaxed)
            || self.waveform.load(Ordering::Relaxed)
            || self.measure.load(Ordering::Relaxed)
    }

    pub fn set_measure(&self, on: bool) {
        self.measure.store(on, Ordering::Relaxed);
    }

    /// Analyse tracks so the seek bar can show their waveform.
    pub fn set_waveform(&self, on: bool) {
        self.waveform.store(on, Ordering::Relaxed);
    }

    pub fn set_automix(&self, on: bool, style: crate::automix::Style) {
        self.automix.store(on, Ordering::Relaxed);
        self.automix_dj
            .store(style == crate::automix::Style::Dj, Ordering::Relaxed);
    }

    fn automix_style(&self) -> crate::automix::Style {
        if self.automix_dj.load(Ordering::Relaxed) {
            crate::automix::Style::Dj
        } else {
            crate::automix::Style::Normal
        }
    }

    pub fn automix_on(&self) -> bool {
        self.automix.load(Ordering::Relaxed)
    }

    pub fn set_auto_dj(&self, on: bool) {
        self.auto_dj.store(on, Ordering::Relaxed);
    }

    /// Queue a complete (or downloading) body for analysis when useful.
    pub fn analyze(&self, id: &str, body: Arc<crate::decode::GrowingBody>) {
        if !self.wants_analysis() || crate::spotify::is_spotify(id) {
            return;
        }
        if let Some(a) = self.analyzer.lock().clone() {
            a.enqueue(id, body);
        }
    }

    fn cached(&self, id: &str) -> Option<TrackAnalysis> {
        self.analyzer.lock().as_ref()?.get(id)
    }

    /// Normalization gain for a track (1 = unchanged).
    fn gain_for(&self, id: &str) -> f32 {
        let Some(target) = *self.normalize.lock() else {
            return 1.0;
        };
        self.cached(id).map(|a| a.gain_for(target)).unwrap_or(1.0)
    }

    /// Called by the analyzer when a track has been measured.
    pub fn analysis_ready(&self, id: &str) {
        if self.normalize.lock().is_some() && *self.audible.lock() == id {
            let _ = self.tx.send(Cmd::LiveGain(self.gain_for(id)));
        }
    }

    pub fn set_transition(&self, cfg: XfConfig) {
        let mut cur = self.xf_cfg.lock();
        let secs = cur.shape.secs;
        *cur = cfg;
        // Duration is owned by set_crossfade.
        cur.shape.secs = secs;
    }

    pub fn crossfade_secs(&self) -> f32 {
        self.xf_ms.load(Ordering::Relaxed) as f32 / 1000.0
    }

    /// `manual` is Next/Prev/clicking another track. Natural end-of-track
    /// handoffs pass `false` and only need the main crossfade toggle.
    ///
    /// Call [`Self::note_manual_nav`] after the play decision so probing this
    /// twice (or a resolve retry) cannot poison the rapid-skip window.
    pub fn should_crossfade(&self, from: Option<&Track>, to: &Track, manual: bool) -> bool {
        if !self.xf_on.load(Ordering::Relaxed) {
            return false;
        }
        // Talk is never blended: a podcast episode starts and ends clean.
        if to.is_episode || from.is_some_and(|f| f.is_episode) {
            return false;
        }
        // Spotify's player makes the sound of its songs, one at a time.
        if crate::spotify::is_spotify(&to.id) || from.is_some_and(|f| crate::spotify::is_spotify(&f.id)) {
            return false;
        }
        if manual && !self.xf_manual.load(Ordering::Relaxed) {
            return false;
        }
        if self.crossfade_secs() < 0.05 {
            return false;
        }
        if self.album_cont.load(Ordering::Relaxed) && albums_match(from, to) {
            return false;
        }
        // Mash next/prev while a shaped fade is already audible, or within 2s
        // of the last manual nav: cut hard so long fades don't stack.
        if manual && self.rapid_manual_nav() {
            return false;
        }
        true
    }

    /// True when the user is mashing skip (or skipping mid-fade).
    pub fn rapid_manual_nav(&self) -> bool {
        if self.xf_milli.load(Ordering::Relaxed) > 0 {
            return true;
        }
        self.last_manual
            .lock()
            .map(|t| t.elapsed() < Duration::from_millis(2000))
            .unwrap_or(false)
    }

    /// Mark a user Next/Prev/pick so a second press within 2s skips the fade.
    pub fn note_manual_nav(&self) {
        *self.last_manual.lock() = Some(Instant::now());
    }

    /// If we're close enough to the end, latch a blend and return the next
    /// track so the caller can prefetch a decoder and hand it back.
    pub fn blend_due(&self) -> Option<(Track, usize, PlayStyle)> {
        if self.blending.load(Ordering::Relaxed) {
            return None;
        }
        if self.phase.load(Ordering::Relaxed) != 1 {
            return None;
        }
        let s = self.snapshot();
        if !s.playing || s.duration <= 1.0 || s.loop_b.is_some() {
            return None;
        }
        // A Spotify song ends when Spotify's player says so.
        if s.track.as_ref().is_some_and(|t| crate::spotify::is_spotify(&t.id)) {
            return None;
        }
        let (track, index) = match self.next_choice(false) {
            NextChoice::Play(i) => s.queue.get(i).cloned().map(|t| (t, i))?,
            _ => return None,
        };
        if s.track.as_ref().map(|t| t.id.as_str()) == Some(track.id.as_str()) && s.repeat != "one" {
            return None;
        }
        let xf = self.should_crossfade(s.track.as_ref(), &track, false);
        let (smart, bpm) = {
            let c = self.xf_cfg.lock();
            (c.smart, c.bpm_match)
        };
        // Analysis runs off-thread and beat alignment may wait up to a
        // beat, so start a little earlier when those are on.
        let extra = if bpm {
            1.2
        } else if smart {
            0.4
        } else {
            0.0
        };
        // AutoMix: start where the outgoing track's analysis says (outro,
        // bar line, music end) with a length to match. DJ mode plans a move
        // from both songs.
        let automix = xf && self.automix.load(Ordering::Relaxed);
        let out_id = s.track.as_ref().map(|t| t.id.clone()).unwrap_or_default();
        let out_a = if automix { self.cached(&out_id) } else { None };
        let dj = (automix && self.automix_style() == crate::automix::Style::Dj)
            .then(|| {
                let max_pct = self.xf_cfg.lock().bpm_max_pct as f64;
                let inc = self.cached(&track.id);
                let prev = *self.last_dj.lock();
                crate::automix::dj_plan(out_a.as_ref()?, inc.as_ref(), s.duration, max_pct, prev)
            })
            .flatten();
        let mix = automix.then(|| match dj {
            Some(p) => crate::automix::MixPoint { start_s: p.start_s, secs: p.secs },
            None => crate::automix::mix_point(out_a.as_ref(), s.duration),
        });
        let lead = match mix {
            Some(m) => (s.duration - m.start_s).max(0.0) + extra,
            None if xf => self.crossfade_secs() as f64 + 0.2 + extra,
            None => 0.35,
        };
        // Smart start: the outgoing track has trailed off into silence
        // near its end - move on instead of playing dead air.
        let quiet_tail = xf
            && smart
            && s.duration - s.position < 15.0
            && self.quiet_ms.load(Ordering::Relaxed) >= 2000;
        if !quiet_tail && s.position + 0.04 < (s.duration - lead).max(0.0) {
            return None;
        }
        self.blending.store(true, Ordering::Relaxed);
        *self.dj_plan.lock() = dj.map(|p| (out_id, track.id.clone(), p));
        *self.last_dj.lock() = dj.map(|p| p.style);
        let style = if let Some(m) = mix {
            // Starting late (seek near the end, analysis arrived late):
            // fit the blend into what is left.
            let left = (s.duration - s.position - 0.2).max(1.0) as f32;
            PlayStyle::Crossfade(m.secs.min(left))
        } else if xf {
            PlayStyle::Crossfade(self.crossfade_secs())
        } else {
            PlayStyle::Gapless
        };
        Some((track, index, style))
    }

    pub fn clear_blending(&self) {
        self.blending.store(false, Ordering::Relaxed);
        *self.pending_adopt.lock() = None;
        *self.pending_rating.lock() = None;
        // Aborted blend: drop the morph ghost so the UI doesn't hang mid-fade.
        if self.xf_milli.load(Ordering::Relaxed) == 0 {
            *self.xfade_from.lock() = None;
        }
    }

    /// Show `track` in the UI only after the mixer has started it.
    pub fn queue_adopt(&self, track: Track, index: usize) {
        let gen = self.play_gen.load(Ordering::SeqCst);
        *self.pending_adopt.lock() = Some((track, index, gen));
    }

    /// Heart state to apply when the pending adopt track becomes visible.
    pub fn set_pending_rating(&self, liked: bool, disliked: bool) {
        *self.pending_rating.lock() = Some((liked, disliked));
    }

    pub fn adopt_track(&self, track: Track, index: usize) {
        self.ended.store(false, Ordering::Relaxed);
        // Remember the outgoing track so a late Ended from its decoder
        // is not treated as "this (new) track finished".
        let prev = self
            .state
            .lock()
            .track
            .as_ref()
            .map(|t| t.id.clone())
            .unwrap_or_default();
        if !prev.is_empty() {
            *self.last_ended.lock() = Some(prev);
        }
        self.blend_adopted.store(true, Ordering::SeqCst);
        self.quiet_ms.store(0, Ordering::Relaxed);
        let rating = self.pending_rating.lock().take();
        let mut track = track;
        track.ensure_cover();
        let mut s = self.state.lock();
        // Keep any better cover already on the queue entry.
        if track.cover.is_none() {
            if let Some(q) = s.queue.get(index).and_then(|t| t.cover.clone()) {
                track.cover = Some(q);
            }
        } else if let Some(slot) = s.queue.get_mut(index) {
            if slot.cover.as_deref().is_none_or(|u| u.contains("/mixart")) {
                slot.cover = track.cover.clone();
            }
        }
        if let Some(d) = track.duration.filter(|&d| d > 0) {
            s.duration = d as f64;
        }
        s.track = Some(track);
        s.index = index;
        s.loading = false;
        s.playing = true;
        s.position = 0.0;
        s.error = None;
        // Never carry the outgoing song's heart / thumbs-down over.
        let (liked, disliked) = rating.unwrap_or((false, false));
        s.liked = liked;
        s.disliked = disliked;
        self.blending.store(false, Ordering::Relaxed);
    }

    pub fn pause(&self) {
        // Reflect it now: the audio thread applies Pause a moment later, and a
        // second quick key press must already see "paused".
        if matches!(self.phase.load(Ordering::Relaxed), 1 | 4) {
            self.phase.store(2, Ordering::Relaxed);
        }
        let _ = self.tx.send(Cmd::Pause);
    }
    pub fn resume(&self) {
        if !self.has_src.load(Ordering::Relaxed) {
            self.request_recover(true);
            return;
        }
        if self.phase.load(Ordering::Relaxed) == 2 {
            self.phase.store(1, Ordering::Relaxed);
        }
        let _ = self.tx.send(Cmd::Resume);
    }
    pub fn toggle(&self) {
        match self.phase.load(Ordering::Relaxed) {
            1 | 4 => self.pause(),
            2 => self.resume(),
            3 => {
                // Still arming a restored track - play as soon as it's ready.
                let on = !self.want_play.load(Ordering::Relaxed);
                self.want_play.store(on, Ordering::Relaxed);
            }
            _ => {
                // Phase 0: the decoder is dead. Re-resolve at the current
                // position rather than no-op (Play used to do nothing).
                if self.state.lock().track.is_some() {
                    self.request_recover(true);
                }
            }
        }
    }

    pub fn request_recover(&self, play: bool) {
        if play {
            self.want_play.store(true, Ordering::Relaxed);
        }
        self.recover.store(true, Ordering::SeqCst);
        eprintln!(
            "recover: requested at {:.2}s (play={play})",
            self.snapshot().position
        );
    }

    /// One-shot: the emit loop re-resolves the current track at `position`.
    pub fn take_recover(&self) -> Option<(Track, Vec<Track>, usize, f64, bool)> {
        if !self.recover.swap(false, Ordering::SeqCst) {
            return None;
        }
        // Near the natural end, prefer auto-advance / autoplay over a
        // mid-track re-resolve - otherwise the last song sticks forever.
        {
            let s = self.snapshot();
            let pos = (*self.recover_at.lock()).unwrap_or(s.position);
            if s.duration > 1.0 && pos >= (s.duration - 1.5).max(0.0) {
                eprintln!(
                    "recover: at end ({:.2}/{:.2}); treating as track-end",
                    pos, s.duration
                );
                *self.recover_at.lock() = None;
                self.ended.store(true, Ordering::Relaxed);
                self.buffering.store(false, Ordering::Relaxed);
                return None;
            }
        }
        {
            let mut last = self.last_recover.lock();
            if let Some(t) = *last {
                if t.elapsed() < Duration::from_secs(2) {
                    eprintln!("recover: backing off (last attempt {:.1}s ago)", t.elapsed().as_secs_f32());
                    // Put the flag back so a later tick can retry.
                    self.recover.store(true, Ordering::SeqCst);
                    return None;
                }
            }
            *last = Some(Instant::now());
        }
        if self.recovering.swap(true, Ordering::SeqCst) {
            return None;
        }
        let s = self.snapshot();
        let pos = self.recover_at.lock().take().unwrap_or(s.position);
        let track = s.track.clone()?;
        let play = self.want_play.load(Ordering::Relaxed) || s.playing || s.buffering;
        crate::diag::log(format!("recover: re-resolving {} at {pos:.1}s", track.id));
        Some((track, s.queue, s.index, pos, play))
    }

    pub fn recover_finished(&self) {
        self.recovering.store(false, Ordering::SeqCst);
    }

    /// How far into the song the mixer got, also after it stopped at the
    /// end (the snapshot then shows only the open position).
    fn played_secs(&self) -> f64 {
        let s = self.state.lock();
        let rate = self.sample_rate.load(Ordering::Relaxed).max(1) as f64
            * self.channels.load(Ordering::Relaxed).max(1) as f64;
        let played = s.position + self.samples.load(Ordering::Relaxed) as f64 / rate;
        if s.duration > 0.0 { played.min(s.duration) } else { played }
    }

    pub fn is_buffering(&self) -> bool {
        self.buffering.load(Ordering::Relaxed) || self.phase.load(Ordering::Relaxed) == 4
    }
    pub fn stop(&self) {
        let _ = self.tx.send(Cmd::Stop);
    }
    pub fn seek(&self, secs: f64) {
        let secs = secs.max(0.0);
        let dur = self.state.lock().duration;
        let secs = if dur > 0.0 { secs.min(dur) } else { secs };
        {
            // Seeking past B is how you leave the loop.
            let mut ab = self.ab.lock();
            if ab.as_ref().and_then(|l| l.b).is_some_and(|b| secs > b + 0.25) {
                *ab = None;
            }
        }
        self.seeks.fetch_add(1, Ordering::SeqCst);
        self.clock(secs);
    }
    /// Move to `secs` without it counting as a seek: a Spotify song's clock
    /// follows Spotify's player (see spotify::soloist).
    pub(crate) fn clock(&self, secs: f64) {
        self.samples.store(0, Ordering::Relaxed);
        self.state.lock().position = secs;
        let _ = self.tx.send(Cmd::Seek(secs));
    }
    /// Show that the song is waiting for Spotify's player.
    #[cfg(feature = "spotify")]
    pub(crate) fn set_waiting(&self, on: bool) {
        self.waiting.store(on, Ordering::Relaxed);
    }
    #[cfg(feature = "spotify")]
    pub(crate) fn seeks(&self) -> u64 {
        self.seeks.load(Ordering::SeqCst)
    }
    pub fn set_volume(&self, v: f32) {
        let v = (v.clamp(0.0, 1.0) * 100.0).round() / 100.0;
        self.state.lock().volume = v;
        let _ = self.tx.send(Cmd::Volume(v));
    }

    /// Scale the output without touching the saved volume (party mode).
    pub fn set_trim(&self, mult: f32) {
        let v = (self.state.lock().volume * mult).clamp(0.0, 1.0);
        let _ = self.tx.send(Cmd::Volume(v));
    }

    pub fn set_eq(&self, gains: [f32; crate::eq::BANDS], enabled: bool) {
        let mut cleaned = [0.0f32; crate::eq::BANDS];
        for i in 0..crate::eq::BANDS {
            cleaned[i] = (gains[i].clamp(-12.0, 12.0) * 10.0).round() / 10.0;
        }
        let _ = self.tx.send(Cmd::Eq(cleaned, enabled));
    }
    /// Playback speed (0.5..=2), keep pitch, reverb wet (0..=1),
    /// karaoke (0 = off, 1 = the singer is gone).
    pub fn set_fx(&self, speed: f64, keep_pitch: bool, reverb: f64, karaoke: f64) {
        self.fx.lock().0 = (speed, keep_pitch, reverb, karaoke);
        self.send_fx();
    }

    /// Play at this speed whatever the settings say, in the song's own key
    /// (None: as set again). Changes glide.
    pub fn set_pace(&self, speed: Option<f64>) {
        let before = std::mem::replace(&mut self.fx.lock().1, speed);
        if before != speed {
            self.send_fx();
        }
    }

    fn send_fx(&self) {
        let ((speed, keep_pitch, reverb, karaoke), pace) = *self.fx.lock();
        let (speed, keep_pitch) = pace.map_or((speed, keep_pitch), |p| (p, true));
        let speed = if speed.is_finite() { (speed.clamp(0.5, 2.0) * 1000.0).round() / 1000.0 } else { 1.0 };
        let reverb = if reverb.is_finite() { reverb.clamp(0.0, 1.0) as f32 } else { 0.0 };
        let karaoke = if karaoke.is_finite() { karaoke.clamp(0.0, 1.0) as f32 } else { 0.0 };
        let _ = self.tx.send(Cmd::Fx(crate::mix::Fx { speed, keep_pitch, reverb, karaoke }));
    }
    /// Reopen the audio output on `name` (None = system default).
    pub fn set_output_device(&self, name: Option<String>) {
        let _ = self.tx.send(Cmd::Output(name));
    }
    pub fn take_ended(&self) -> bool {
        if self.blending.load(Ordering::Relaxed) {
            // Blend never adopted and the outgoing track finished - drop the
            // latch so natural advance (and Next) can recover instead of
            // sitting in silence with a stuck "next".
            if self.ended.swap(false, Ordering::Relaxed) {
                eprintln!("track-end during blend (no adopt); clearing blend latch");
                self.blending.store(false, Ordering::Relaxed);
                let id = self
                    .state
                    .lock()
                    .track
                    .as_ref()
                    .map(|t| t.id.clone())
                    .unwrap_or_default();
                let mut last = self.last_ended.lock();
                if !id.is_empty() && last.as_deref() == Some(id.as_str()) {
                    return false;
                }
                *last = Some(id.clone());
                eprintln!("track-end {id} (complete, blend recovered)");
                return true;
            }
            return false;
        }
        // Successful crossfade/gapless already adopted the next track.
        // The outgoing decoder ending must not start another advance
        // (that restarted the same song, or skipped one ahead).
        if self.blend_adopted.swap(false, Ordering::SeqCst) {
            self.ended.store(false, Ordering::Relaxed);
            return false;
        }
        if self.recovering.load(Ordering::Relaxed) || self.recover.load(Ordering::Relaxed) {
            let s = self.snapshot();
            if s.duration > 1.0 && s.position >= (s.duration - 1.5).max(0.0) {
                // Let track-end win so autoplay can extend the queue.
                self.recover.store(false, Ordering::SeqCst);
            } else {
                self.ended.store(false, Ordering::Relaxed);
                return false;
            }
        }
        if !self.ended.swap(false, Ordering::Relaxed) {
            return false;
        }
        // The decoder said "finished" far from the real end: a truncated
        // download or a dropped connection, not a finished song. Advancing
        // here is what made songs change by themselves mid-listen. Re-resolve
        // the same track instead (twice at most, then give up and advance).
        {
            let s = self.snapshot();
            // The mixer has stopped (phase 0), so the snapshot shows only
            // where this song was opened (0:00), not how far it played. Every
            // song that ended without a blend looked "cut off" at 0.0s and
            // was started again from the top - after a fresh download.
            let played = self.played_secs();
            if s.duration > 30.0 && played < s.duration - 8.0 {
                if let Some(t) = s.track.as_ref() {
                    let mut e = self.early_ends.lock();
                    if e.0 != t.id {
                        *e = (t.id.clone(), 0);
                    }
                    if e.1 < 2 {
                        e.1 += 1;
                        crate::diag::log(format!(
                            "track-end at {:.1}/{:.1}s is premature ({}); re-resolving instead of advancing",
                            played, s.duration, t.id
                        ));
                        drop(e);
                        *self.recover_at.lock() = Some(played);
                        // Keep playing after the re-resolve (phase is 0 now).
                        self.want_play.store(true, Ordering::Relaxed);
                        self.recover.store(true, Ordering::SeqCst);
                        return false;
                    }
                }
            }
        }
        // A new track is still resolving (UI already shows it). The old
        // decoder ending now is stale: advancing would skip the track the
        // user just picked.
        if self.state.lock().loading {
            eprintln!("track-end ignored (next track still loading)");
            return false;
        }
        let id = self
            .state
            .lock()
            .track
            .as_ref()
            .map(|t| t.id.clone())
            .unwrap_or_default();
        let mut last = self.last_ended.lock();
        if !id.is_empty() && last.as_deref() == Some(id.as_str()) {
            eprintln!("track-end ignored (already ended {id})");
            return false;
        }
        *last = Some(id.clone());
        eprintln!("track-end {id} (complete)");
        true
    }
    /// Sound is coming out (not paused, loading or buffering).
    #[cfg(feature = "native")]
    pub fn is_playing(&self) -> bool {
        self.phase.load(Ordering::Relaxed) == 1
    }

    /// Id of the current song.
    #[cfg(feature = "tv")]
    pub fn track_id(&self) -> Option<String> {
        self.state.lock().track.as_ref().map(|t| t.id.clone())
    }
    pub fn volume(&self) -> f32 {
        self.state.lock().volume
    }
    pub fn queue_and_index(&self) -> (Vec<Track>, usize) {
        let s = self.state.lock();
        (s.queue.clone(), s.index)
    }
    pub fn set_index(&self, i: usize) {
        self.state.lock().index = i;
    }

    pub fn set_shuffle(&self, on: bool) {
        let mut s = self.state.lock();
        if on == s.shuffle {
            return;
        }
        if on {
            let mut lin = self.linear_queue.lock();
            let cur_id = s
                .track
                .as_ref()
                .map(|t| t.id.clone())
                .or_else(|| s.queue.get(s.index).map(|t| t.id.clone()));
            // Where the playing entry is in the order being shuffled. By
            // position, not id: the same song can be queued twice.
            let (source, cur_idx) = match lin.take() {
                Some(l) => {
                    let at = l.linear_index(&s.queue, s.index, cur_id.as_deref());
                    (l.tracks, at)
                }
                None => {
                    let at = nearest_copy(&s.queue, s.index, cur_id.as_deref());
                    (s.queue.clone(), at)
                }
            };
            let (q, i, l) = Self::shuffled(source, cur_idx);
            *lin = Some(l);
            s.queue = q;
            s.index = i;
            // Keep track pointer on the same song (now at 0).
            if let Some(t) = s.queue.first().cloned() {
                s.track = Some(t);
            }
            s.shuffle = true;
            crate::diag::log(format!(
                "shuffle on: queue={} current={}",
                s.queue.len(),
                s.queue.first().map(|t| t.id.as_str()).unwrap_or("-")
            ));
        } else {
            s.shuffle = false;
            if let Some(linear) = self.linear_queue.lock().take() {
                let cur_id = s
                    .track
                    .as_ref()
                    .map(|t| t.id.clone())
                    .or_else(|| s.queue.get(s.index).map(|t| t.id.clone()));
                // Back to the copy that is actually playing, not the first
                // one with the same id.
                let at = linear.linear_index(&s.queue, s.index, cur_id.as_deref());
                s.queue = linear.tracks;
                s.index = at;
                crate::diag::log(format!(
                    "shuffle off: restored linear, index={}",
                    s.index
                ));
            } else {
                crate::diag::log("shuffle off: no linear snapshot");
            }
        }
    }

    pub fn set_repeat(&self, mode: &str) {
        let mode = match mode {
            "all" | "one" => mode,
            _ => "off",
        };
        self.state.lock().repeat = mode.into();
    }

    pub fn cycle_repeat(&self) -> String {
        let mut s = self.state.lock();
        s.repeat = match s.repeat.as_str() {
            "off" => "all".into(),
            "all" => "one".into(),
            _ => "off".into(),
        };
        s.repeat.clone()
    }

    pub fn set_autoplay(&self, on: bool) {
        self.state.lock().autoplay = on;
    }

    pub fn set_rating(&self, liked: bool, disliked: bool) {
        let mut s = self.state.lock();
        s.liked = liked;
        s.disliked = disliked;
    }

    /// Rate `id` only if it is still the song on screen. A like/dislike
    /// answer arrives after the network round trip; by then a dislike has
    /// usually skipped to the next song, which must not inherit the rating.
    pub fn set_rating_for(&self, id: &str, liked: bool, disliked: bool) {
        let mut s = self.state.lock();
        if s.track.as_ref().is_some_and(|t| t.id == id) {
            s.liked = liked;
            s.disliked = disliked;
        }
    }

    pub fn insert_next(&self, tracks: Vec<Track>) {
        let mut s = self.state.lock();
        let i = s.index.saturating_add(1).min(s.queue.len());
        let cur_id = s.queue.get(s.index).map(|t| t.id.clone());
        let at = self
            .linear_queue
            .lock()
            .as_ref()
            .map(|l| (l.linear_index(&s.queue, s.index, cur_id.as_deref()) + 1).min(l.tracks.len()));
        for (k, t) in tracks.iter().enumerate() {
            s.queue.insert(i + k, t.clone());
        }
        if let (Some(lin), Some(at)) = (self.linear_queue.lock().as_mut(), at) {
            let n = tracks.len();
            let valid = lin.map.len() + n == s.queue.len();
            for (k, t) in tracks.into_iter().enumerate() {
                lin.tracks.insert(at + k, t);
            }
            if valid {
                for m in lin.map.iter_mut().filter(|m| **m >= at) {
                    *m += n;
                }
                for k in 0..n {
                    lin.map.insert(i + k, at + k);
                }
            } else {
                lin.map = lin.match_map(&s.queue);
            }
        }
    }

    pub fn append(&self, tracks: Vec<Track>) {
        let mut s = self.state.lock();
        s.queue.extend(tracks.iter().cloned());
        if let Some(lin) = self.linear_queue.lock().as_mut() {
            lin.push_back(tracks, s.queue.len());
        }
    }

    pub fn append_unique(&self, tracks: Vec<Track>) {
        let mut s = self.state.lock();
        let existing: std::collections::HashSet<_> =
            s.queue.iter().map(|t| t.id.clone()).collect();
        let mut added = Vec::new();
        for mut t in tracks {
            if !t.id.is_empty() && !existing.contains(&t.id) {
                t.ensure_cover();
                added.push(t.clone());
                s.queue.push(t);
            }
        }
        if let Some(lin) = self.linear_queue.lock().as_mut() {
            lin.push_back(added, s.queue.len());
        }
    }

    /// Swap the queue without interrupting the current source. Used when
    /// starting radio of the track that is already playing.
    pub fn replace_queue(&self, queue: Vec<Track>, index: usize) {
        let mut queue = queue;
        for t in &mut queue {
            t.ensure_cover();
        }
        let mut s = self.state.lock();
        if s.shuffle {
            let (q, i, l) = Self::shuffled(queue, index);
            *self.linear_queue.lock() = Some(l);
            s.queue = q;
            s.index = i;
        } else {
            *self.linear_queue.lock() = None;
            s.queue = queue;
            s.index = index;
        }
    }

    /// Drop everything after the current track (keeps what is playing).
    pub fn clear_upcoming(&self) {
        let mut s = self.state.lock();
        let keep = s.index.saturating_add(1);
        if keep >= s.queue.len() {
            return;
        }
        let full = s.queue.len();
        s.queue.truncate(keep);
        if let Some(lin) = self.linear_queue.lock().as_mut() {
            if lin.map.len() == full {
                // Keep exactly the entries still queued, in linear order.
                let mut kept: Vec<usize> = lin.map[..keep].to_vec();
                kept.sort_unstable();
                let tracks = kept.iter().map(|&i| lin.tracks[i].clone()).collect();
                lin.map = lin.map[..keep]
                    .iter()
                    .map(|m| kept.binary_search(m).unwrap_or(0))
                    .collect();
                lin.tracks = tracks;
            } else {
                let ids: std::collections::HashSet<String> =
                    s.queue.iter().map(|t| t.id.clone()).collect();
                lin.tracks.retain(|t| ids.contains(&t.id));
                lin.map = lin.match_map(&s.queue);
            }
        }
    }

    pub fn remove_at(&self, i: usize) {
        let mut s = self.state.lock();
        // The playing entry can't be removed - the audio would keep going
        // while the queue pointed at the next song.
        if i == s.index {
            return;
        }
        if i < s.queue.len() {
            let full = s.queue.len();
            let removed_id = s.queue[i].id.clone();
            s.queue.remove(i);
            if s.index > i {
                s.index -= 1;
            }
            if s.index >= s.queue.len() && !s.queue.is_empty() {
                s.index = s.queue.len() - 1;
            }
            if let Some(lin) = self.linear_queue.lock().as_mut() {
                if lin.map.len() == full && lin.map[i] < lin.tracks.len() {
                    // Only that copy: the same song may be queued again.
                    let li = lin.map.remove(i);
                    lin.tracks.remove(li);
                    for m in lin.map.iter_mut().filter(|m| **m > li) {
                        *m -= 1;
                    }
                } else {
                    lin.tracks.retain(|t| t.id != removed_id);
                    lin.map = lin.match_map(&s.queue);
                }
            }
        }
    }

    /// Replace `queue[start..]` (currently `expected`, by id) with the same
    /// tracks in `new_ids` order. Returns false if the queue changed since
    /// the caller looked at it.
    pub fn reorder_window(&self, start: usize, expected: &[String], new_ids: &[String]) -> bool {
        let mut s = self.state.lock();
        let end = start + expected.len();
        if s.shuffle
            || end > s.queue.len()
            || start <= s.index
            || expected.len() != new_ids.len()
            || !s.queue[start..end].iter().zip(expected).all(|(t, id)| &t.id == id)
        {
            return false;
        }
        let mut pool: Vec<Option<Track>> = s.queue[start..end].iter().cloned().map(Some).collect();
        let mut out = Vec::with_capacity(pool.len());
        for id in new_ids {
            let Some(t) = pool.iter_mut().find(|t| t.as_ref().is_some_and(|t| &t.id == id)) else {
                return false;
            };
            out.extend(t.take());
        }
        s.queue.splice(start..end, out);
        true
    }

    pub fn move_item(&self, from: usize, to: usize) {
        let mut s = self.state.lock();
        if from >= s.queue.len() || to >= s.queue.len() || from == to {
            return;
        }
        let full = s.queue.len();
        let t = s.queue.remove(from);
        s.queue.insert(to, t);
        if let Some(lin) = self.linear_queue.lock().as_mut() {
            if lin.map.len() == full {
                let m = lin.map.remove(from);
                lin.map.insert(to, m);
            }
        }
        if s.index == from {
            s.index = to;
        } else if from < s.index && to >= s.index {
            s.index -= 1;
        } else if from > s.index && to <= s.index {
            s.index += 1;
        }
    }

    /// What to do when the current track ends or the user hits next.
    pub fn next_choice(&self, user: bool) -> NextChoice {
        let s = self.state.lock();
        if s.queue.is_empty() {
            return NextChoice::Stop;
        }
        if !user && s.repeat == "one" {
            return NextChoice::Play(s.index);
        }
        // Shuffle reorders the queue itself so Up next matches playback;
        // advance is just sequential through that view.
        let n = s.index + 1;
        if n < s.queue.len() {
            NextChoice::Play(n)
        } else if s.repeat == "all" {
            NextChoice::Play(0)
        } else if s.autoplay {
            NextChoice::Autoplay
        } else if user {
            // Manual next on the last track with autoplay off: restart
            // current rather than wrapping to queue[0] (felt like old
            // playlist songs coming back).
            NextChoice::SeekZero
        } else {
            NextChoice::Stop
        }
    }

    pub fn prev_choice(&self) -> NextChoice {
        let snap = self.snapshot();
        if snap.position > 3.0 {
            return NextChoice::SeekZero;
        }
        let s = self.state.lock();
        if s.queue.is_empty() {
            return NextChoice::Stop;
        }
        if s.index == 0 {
            if s.repeat == "all" {
                NextChoice::Play(s.queue.len() - 1)
            } else {
                NextChoice::SeekZero
            }
        } else {
            NextChoice::Play(s.index - 1)
        }
    }
}

#[derive(Debug, Clone)]
pub enum NextChoice {
    Play(usize),
    Autoplay,
    SeekZero,
    Stop,
}

/// Extra handles the audio thread needs for analysed crossfades.
struct AudioExtras {
    tx: std::sync::mpsc::Sender<Cmd>,
    cfg: Arc<Mutex<XfConfig>>,
    quiet_ms: Arc<AtomicU32>,
    pending_adopt: Arc<Mutex<Option<(Track, usize, u64)>>>,
    pending_rating: Arc<Mutex<Option<(bool, bool)>>>,
    play_gen: Arc<AtomicU64>,
    blend_adopted: Arc<AtomicBool>,
    quiet_clear: Arc<AtomicU32>,
    blending: Arc<AtomicBool>,
    last_ended: Arc<Mutex<Option<String>>>,
}

fn flush_pending_adopt(extras: &AudioExtras, state: &Mutex<PlayerState>) {
    let Some((mut track, index, gen)) = extras.pending_adopt.lock().take() else {
        return;
    };
    if extras.play_gen.load(Ordering::SeqCst) != gen {
        return;
    }
    track.ensure_cover();
    let rating = extras.pending_rating.lock().take();
    let mut s = state.lock();
    if track.cover.is_none() {
        if let Some(q) = s.queue.get(index).and_then(|t| t.cover.clone()) {
            track.cover = Some(q);
        }
    } else if let Some(slot) = s.queue.get_mut(index) {
        if slot.cover.as_deref().is_none_or(|u| u.contains("/mixart")) {
            slot.cover = track.cover.clone();
        }
    }
    let prev = s.track.as_ref().map(|t| t.id.clone()).unwrap_or_default();
    // Prefer a known length on the incoming track so the seek bar doesn't
    // keep the outgoing duration after a mid-song skip crossfade.
    if let Some(d) = track.duration.filter(|&d| d > 0) {
        s.duration = d as f64;
    }
    s.track = Some(track);
    s.index = index;
    s.loading = false;
    s.playing = true;
    s.position = 0.0;
    s.error = None;
    if let Some((liked, disliked)) = rating {
        s.liked = liked;
        s.disliked = disliked;
    }
    drop(s);
    if !prev.is_empty() {
        *extras.last_ended.lock() = Some(prev);
    }
    extras.blend_adopted.store(true, Ordering::SeqCst);
    extras.quiet_clear.store(0, Ordering::Relaxed);
    extras.blending.store(false, Ordering::Relaxed);
}

/// The loudness of this computer: silent while a TV has the sound.
fn here(v: f32) -> f32 {
    #[cfg(feature = "tv")]
    if crate::tv::on() {
        return 0.0;
    }
    v
}

/// What the player did to the sound, for a TV that is playing it.
fn tell_tv(_did: Did) {
    #[cfg(feature = "tv")]
    match _did {
        Did::Jump { natural } => crate::tv::cut(natural),
        Did::Pause => crate::tv::hold(),
    }
}

#[cfg_attr(not(feature = "tv"), allow(dead_code))]
enum Did {
    /// `natural`: a song after the one that just ended.
    Jump { natural: bool },
    Pause,
}

#[allow(clippy::too_many_arguments)]
fn audio_thread(
    rx: std::sync::mpsc::Receiver<Cmd>,
    samples: Arc<AtomicU64>,
    sample_rate: Arc<AtomicU32>,
    channels: Arc<AtomicU32>,
    ended: Arc<AtomicBool>,
    phase: Arc<AtomicU8>,
    current_audio: Arc<Mutex<Option<Arc<crate::decode::GrowingBody>>>>,
    state: Arc<Mutex<PlayerState>>,
    buffering: Arc<AtomicBool>,
    recover: Arc<AtomicBool>,
    has_src: Arc<AtomicBool>,
    xf_milli: Arc<AtomicU32>,
    extras: AudioExtras,
) {
    let wanted = crate::output::prefs().0;
    // tarn-server: no sound card - an idle sink whose output is streamed to
    // the browsers instead (see `netaudio`). Same mixer, so crossfades,
    // AutoMix, EQ and normalize all still apply.
    let network = crate::netaudio::enabled();
    // Linux "System default": straight to PulseAudio / PipeWire (pulse.rs).
    #[cfg(target_os = "linux")]
    let mut _server: Option<crate::pulse::Stream> = None;
    #[cfg(target_os = "linux")]
    let server_sink = || -> Option<(Sink, crate::pulse::Stream)> {
        let (sink, out) = Sink::new_idle();
        match crate::pulse::pump(out) {
            Ok(s) => Some((sink, s)),
            Err(e) => {
                crate::diag::log(format!("audio output: sound server: {e}; using ALSA"));
                None
            }
        }
    };
    #[cfg(target_os = "linux")]
    let on_server = if network || wanted.is_some() { None } else { server_sink() };
    #[cfg(not(target_os = "linux"))]
    let on_server: Option<(Sink, ())> = None;
    let (mut _stream, mut sink) = if network {
        let (sink, out) = Sink::new_idle();
        crate::netaudio::pump(out);
        (None, sink)
    } else if let Some((sink, _s)) = on_server {
        #[cfg(target_os = "linux")]
        {
            _server = Some(_s);
        }
        (None, sink)
    } else {
        match crate::output::open(wanted.as_deref()) {
            Some((s, h, _)) => (Some(s), Sink::try_new(&h).expect("sink")),
            None => {
                // Keep the thread alive so commands don't fail the whole app.
                for _ in rx {
                    // discard
                }
                return;
            }
        }
    };
    sink.set_volume(state.lock().volume);
    let mix = crate::mix::Mixer::new(
        samples.clone(),
        sample_rate.clone(),
        channels.clone(),
        ended.clone(),
        phase.clone(),
        buffering.clone(),
        recover.clone(),
        has_src.clone(),
        extras.quiet_ms.clone(),
        xf_milli,
    );
    sink.append(mix.source());
    sink.play();
    let tap = mix.tap();
    // Bumped by every command that changes what should be playing, so a
    // slow crossfade analysis can't land on top of a newer action.
    let mut generation: u64 = 0;
    // Normalization gain for the next deck, and whether a crossfade is
    // still being analysed (so a live gain lands on the right deck).
    let mut next_gain: f32 = 1.0;
    let mut xf_pending = false;

    loop {
        let cmd = rx.recv_timeout(Duration::from_millis(80));
        // The live tempo tap only runs while BPM matching is on.
        let bpm_on = extras.cfg.lock().bpm_match;
        tap.set_analysis(bpm_on);
        if matches!(
            cmd,
            Ok(Cmd::Play(..)
                | Cmd::Arm(..)
                | Cmd::Crossfade(..)
                | Cmd::Gapless(..)
                | Cmd::Cut(..)
                | Cmd::Stop
                | Cmd::Seek(_))
        ) {
            generation = generation.wrapping_add(1);
            xf_pending = false;
        }
        if matches!(
            cmd,
            Ok(Cmd::Play(..) | Cmd::Arm(..) | Cmd::Crossfade(..) | Cmd::Gapless(..) | Cmd::Cut(..))
        ) {
            mix.set_next_gain(next_gain);
        }
        match cmd {
            Ok(Cmd::Play(audio, start)) => {
                match make_source(audio, start) {
                    Ok(src) => {
                        {
                            // The new song is playing now: an end from here on
                            // is its own, not a stale one from the song before
                            // (take_ended ignores ends while this is set).
                            let mut s = state.lock();
                            s.position = start;
                            s.loading = false;
                        }
                        tell_tv(Did::Jump { natural: phase.load(Ordering::Relaxed) == 0 });
                        mix.play(src, crate::mix::CLICK_FADE);
                        mix.set_origin(start);
                    }
                    Err(e) => {
                        eprintln!("decode: {e}");
                        state.lock().error = Some("Can't play this track".into());
                        phase.store(0, Ordering::Relaxed);
                        buffering.store(false, Ordering::Relaxed);
                        // Don't auto-advance from the audio thread - the
                        // emit loop / user decides. Mid-play reopen misses
                        // used to leave the UI spinning on buffering.
                    }
                }
            }
            Ok(Cmd::Arm(audio, start)) => {
                match make_source(audio.clone(), start) {
                    Ok(src) => {
                        let mut s = state.lock();
                        s.position = start;
                        s.loading = false;
                        s.playing = false;
                        drop(s);
                        mix.arm(src);
                        tell_tv(Did::Pause);
                        mix.set_origin(start);
                    }
                    Err(e) => {
                        eprintln!("arm: {e}");
                        if !audio.is_complete() {
                            // Still downloading - retry via recover instead of
                            // sticking "Can't play" on a restore seek.
                            buffering.store(true, Ordering::Relaxed);
                            recover.store(true, Ordering::SeqCst);
                        } else {
                            state.lock().error = Some("Can't play this track".into());
                            phase.store(0, Ordering::Relaxed);
                        }
                    }
                }
            }
            Ok(Cmd::Crossfade(audio, start, cfg, hints)) => {
                if cfg.needs_analysis() {
                    let tx = extras.tx.clone();
                    let tap = tap.clone();
                    let gen = generation;
                    xf_pending = true;
                    let spawned = std::thread::Builder::new()
                        .name("tarn-xf-analysis".into())
                        .spawn(move || match prepare_transition(audio, start, &cfg, &tap, &hints) {
                            Ok((src, plan)) => {
                                let _ = tx.send(Cmd::XfReady(Box::new(src), Box::new(plan), gen));
                            }
                            Err(e) => eprintln!("crossfade: {e}"),
                        });
                    if let Err(e) = spawned {
                        eprintln!("crossfade: analysis thread: {e}");
                    }
                } else {
                    match make_source(audio, start) {
                        Ok(src) => {
                            let plan = crate::mix::XfPlan {
                                origin_s: start,
                                ..plain_plan(&cfg)
                            };
                            mix.crossfade_plan(src, plan);
                            flush_pending_adopt(&extras, &state);
                        }
                        Err(e) => eprintln!("crossfade: {e}"),
                    }
                }
            }
            Ok(Cmd::XfReady(src, plan, gen)) => {
                if gen == generation {
                    xf_pending = false;
                    mix.set_next_gain(next_gain);
                }
                if gen != generation {
                    eprintln!("crossfade: analysis superseded, dropping");
                    *extras.pending_adopt.lock() = None;
                    *extras.pending_rating.lock() = None;
                } else if mix.is_paused() {
                    // Paused while analysing: swap silently, stay paused.
                    let skipped = plan.skipped_frames;
                    mix.arm(*src);
                    // arm() zeros the clock; keep smart-start / beat trim.
                    mix.apply_skipped_frames(skipped);
                    let sr = sample_rate.load(Ordering::Relaxed).max(1) as f64;
                    mix.set_origin(plan.origin_s + skipped as f64 / sr);
                    flush_pending_adopt(&extras, &state);
                } else {
                    mix.crossfade_plan(*src, *plan);
                    flush_pending_adopt(&extras, &state);
                }
            }
            Ok(Cmd::Gapless(audio, start)) => {
                match make_source(audio, start) {
                    Ok(src) => {
                        mix.queue_gapless(src);
                        // The UI switches to the new track now (position 0);
                        // restart the clock so it doesn't read as already over.
                        samples.store(0, Ordering::Relaxed);
                        flush_pending_adopt(&extras, &state);
                    }
                    Err(e) => eprintln!("gapless: {e}"),
                }
            }
            Ok(Cmd::Cut(audio, start)) => {
                match make_source(audio, start) {
                    Ok(src) => {
                        tell_tv(Did::Jump { natural: false });
                        mix.cut(src, crate::mix::CLICK_FADE, start);
                        flush_pending_adopt(&extras, &state);
                    }
                    Err(e) => eprintln!("cut: {e}"),
                }
            }
            Ok(Cmd::Pause) => {
                tell_tv(Did::Pause);
                mix.pause()
            }
            Ok(Cmd::Resume) => {
                tell_tv(Did::Jump { natural: true });
                if !mix.resume() {
                    eprintln!("resume: no decoder; requesting re-resolve");
                    recover.store(true, Ordering::SeqCst);
                }
            }
            Ok(Cmd::Stop) => {
                tell_tv(Did::Pause);
                mix.stop()
            }
            Ok(Cmd::Seek(secs)) => {
                // Fade out so the cut isn't a pop, then swap the decoder.
                mix.fading_out();
                let t0 = std::time::Instant::now();
                while !mix.env_quiet() && t0.elapsed() < Duration::from_millis(280) {
                    std::thread::sleep(Duration::from_millis(4));
                }
                let audio = current_audio.lock().clone();
                if let Some(audio) = audio {
                    let needed = audio
                        .bytes_for_secs(secs)
                        .saturating_add(crate::decode::READY_BYTES);
                    audio.request_urgent(needed as u64);
                    if audio.len() < needed && !audio.is_done() {
                        eprintln!(
                            "seek: fetching {needed} bytes for {secs:.2}s (have {})",
                            audio.len()
                        );
                        buffering.store(true, Ordering::Relaxed);
                        phase.store(4, Ordering::Relaxed);
                        let _ = audio.wait_len(needed, Duration::from_secs(30));
                        audio.set_buffering(false);
                    }
                    match make_source(audio.clone(), secs) {
                        Ok(src) => {
                            samples.store(0, Ordering::SeqCst);
                            state.lock().position = secs;
                            tell_tv(Did::Jump { natural: false });
                            mix.seek_swap(src);
                            mix.set_origin(secs);
                            buffering.store(false, Ordering::Relaxed);
                        }
                        Err(e) => {
                            eprintln!("seek: {e}");
                            if !audio.is_complete() {
                                recover.store(true, Ordering::SeqCst);
                            }
                        }
                    }
                }
            }
            Ok(Cmd::Volume(v)) => sink.set_volume(here(v)),
            Ok(Cmd::Output(_)) if network => {}
            Ok(Cmd::Output(name)) => {
                // Same mixer, new device: the old sink stops pulling before
                // the new one starts, so nothing plays twice.
                #[cfg(target_os = "linux")]
                if name.is_none() {
                    // The sound server follows the desktop's default output itself.
                    if _server.is_some() {
                        continue;
                    }
                    if let Some((new_sink, s)) = server_sink() {
                        new_sink.set_volume(here(state.lock().volume));
                        sink.stop();
                        new_sink.append(mix.source());
                        new_sink.play();
                        sink = new_sink;
                        _stream = None;
                        _server = Some(s);
                        continue;
                    }
                }
                if let Some((s, h, _)) = crate::output::open(name.as_deref()) {
                    match Sink::try_new(&h) {
                        Ok(new_sink) => {
                            new_sink.set_volume(here(state.lock().volume));
                            sink.stop();
                            new_sink.append(mix.source());
                            new_sink.play();
                            sink = new_sink;
                            _stream = Some(s);
                            #[cfg(target_os = "linux")]
                            {
                                _server = None;
                            }
                        }
                        Err(e) => eprintln!("audio output: sink: {e}"),
                    }
                }
            }
            Ok(Cmd::Eq(gains, on)) => mix.set_eq(gains, on),
            Ok(Cmd::Fx(fx)) => mix.set_fx(fx),
            Ok(Cmd::NextGain(g)) => next_gain = g,
            Ok(Cmd::LiveGain(g)) => {
                if xf_pending {
                    // The track it belongs to isn't in the mixer yet.
                    next_gain = g;
                } else {
                    mix.set_live_gain(g, 2.0);
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn albums_match(from: Option<&Track>, to: &Track) -> bool {
    let Some(a) = from else {
        return false;
    };
    if let (Some(id1), Some(id2)) = (a.album_id.as_ref(), to.album_id.as_ref()) {
        if !id1.is_empty() && id1 == id2 {
            return true;
        }
    }
    if let (Some(n1), Some(n2)) = (a.album.as_ref(), to.album.as_ref()) {
        if !n1.is_empty() && n1.eq_ignore_ascii_case(n2) {
            let share = a.artists.iter().any(|x| to.artists.iter().any(|y| x.eq_ignore_ascii_case(y)));
            if share || a.artists.is_empty() || to.artists.is_empty() {
                return true;
            }
        }
    }
    false
}

/// Decode a few samples so callers can verify the in-process pipeline
/// without opening an audio device.
pub fn decode_head(audio: &[u8], n: usize) -> Result<(u32, u16, usize)> {
    crate::decode::decode_head(audio, n)
}

fn make_source(
    audio: Arc<crate::decode::GrowingBody>,
    start: f64,
) -> Result<crate::decode::AudioSource> {
    crate::decode::open(audio, start)
}

fn plain_plan(cfg: &XfConfig) -> crate::mix::XfPlan {
    crate::mix::XfPlan {
        shape: cfg.shape.clone(),
        return_secs: cfg.bpm_return_secs,
        keylock: cfg.keylock,
        smart: cfg.smart,
        ..crate::mix::XfPlan::simple(cfg.shape.secs)
    }
}

/// Open the incoming decoder and work out how to blend into it: trim its
/// leading silence, detect both tempos, pick a playback rate within the
/// allowed change, and line up beats. Runs off the audio thread.
fn prepare_transition(
    audio: Arc<crate::decode::GrowingBody>,
    start: f64,
    cfg: &XfConfig,
    tap: &crate::mix::MixTap,
    hints: &XfHints,
) -> Result<(crate::decode::AudioSource, crate::mix::XfPlan)> {
    use crate::transition::{analyze, match_rate, EnvBuilder, FrameRes, MIN_CONFIDENCE, SILENCE};
    use rodio::Source;
    let t0 = Instant::now();
    let mut src = make_source(audio.clone(), start)?;
    let sr = src.sample_rate().max(1);
    let sr_f = sr as f64;
    let ch = src.channels().max(1) as usize;
    let mut plan = crate::mix::XfPlan {
        origin_s: start,
        ..plain_plan(cfg)
    };

    // Incoming head: (bpm, first beat in frames from `start`, confidence).
    let mut in_beat: Option<(f64, f64)> = None;
    let mut lead_silence = 0u64;
    if let Some(a) = hints.inc.as_ref() {
        // Cached analysis: no probe decode needed, and it works for
        // mid-track starts too.
        if start <= 0.05 {
            lead_silence = ((a.lead_silence_s as f64 - start).max(0.0) * sr_f) as u64;
        }
        if let Some(g) = a.head {
            in_beat = Some((g.bpm, (g.phase_s - start) * sr_f));
        }
    } else if start <= 0.05 {
        // Look at the head of the incoming track with a second decoder so
        // the playback one stays untouched. Only from the top: a mid-track
        // start would make the decoder wait for the whole download.
        let mut env = EnvBuilder::new(sr, 12.0);
        if let Ok(mut probe) = make_source(audio.clone(), start) {
            let max_frames = 10 * sr as u64;
            let mut f = vec![0i16; ch];
            let mut heard = false;
            while env.frames < max_frames && t0.elapsed() < Duration::from_millis(1500) {
                if !matches!(crate::mix::pull_raw(&mut probe, &mut f), FrameRes::Ok) {
                    break;
                }
                if !heard {
                    let peak = f.iter().map(|&v| (v as i32).abs()).max().unwrap_or(0);
                    if peak >= SILENCE {
                        heard = true;
                    } else {
                        lead_silence += 1;
                    }
                }
                env.push_frame(&f);
            }
            if !heard {
                lead_silence = 0;
            }
        }
        if cfg.bpm_match {
            let full: Vec<f32> = env.full.iter().copied().collect();
            let low: Vec<f32> = env.low.iter().copied().collect();
            in_beat = analyze(&full, &low, sr)
                .filter(|b| b.confidence >= MIN_CONFIDENCE)
                .map(|b| (b.bpm, env.window_start() as f64 + b.phase));
        }
    }

    let mut skip = 0u64;
    if cfg.smart {
        skip = lead_silence.min(8 * sr as u64);
    }
    // DJ mode: outgoing beat period (source frames) and whether the tempos
    // could be matched decide between an EQ mix and an echo out.
    let mut out_period: Option<f64> = None;
    let mut matched = false;
    if cfg.bpm_match {
        // Outgoing: the live tap when it heard enough, else the cached
        // grid of the track's ending (e.g. a skip right after it started).
        let live = tap
            .outgoing_beat()
            .filter(|b| b.confidence >= MIN_CONFIDENCE)
            .map(|b| (b.bpm, b.period, b.phase));
        let cached = || {
            let g = hints.out.as_ref()?.tail?;
            let (_, rate, out_sr) = tap.outgoing_clock();
            let out_sr = out_sr.max(1) as f64;
            Some((g.bpm * rate, g.period_s() * out_sr, g.phase_s * out_sr))
        };
        let outb = live.or_else(cached);
        out_period = outb.map(|b| b.1);
        match (outb, in_beat) {
            (Some((o_bpm, o_period, o_phase)), Some((i_bpm, i_phase))) => {
                if let Some((rate, eff)) = match_rate(o_bpm, i_bpm, cfg.bpm_max_pct as f64) {
                    plan.in_rate = rate;
                    matched = true;
                    eprintln!(
                        "bpm: out {:.1} / in {:.1} (as {:.1}) → incoming at {:.2}%{}",
                        o_bpm,
                        i_bpm,
                        eff,
                        (rate - 1.0) * 100.0,
                        if hints.inc.is_some() || hints.out.is_some() { " (cached)" } else { "" }
                    );
                    if cfg.beat_align {
                        let p_in = 60.0 * sr_f / eff;
                        let k = ((skip as f64 - i_phase) / p_in).ceil().max(0.0);
                        let first = i_phase + k * p_in;
                        if first >= skip as f64 && first - (skip as f64) <= p_in {
                            skip = first.round() as u64;
                        }
                        plan.out_grid = Some((o_period, o_phase));
                    }
                } else {
                    eprintln!(
                        "bpm: out {:.1} / in {:.1} needs more than ±{:.1}%, not matching",
                        o_bpm, i_bpm, cfg.bpm_max_pct
                    );
                }
            }
            _ => eprintln!("bpm: tempo unclear, crossfading without matching"),
        }
    }
    if cfg.shape.dj == crate::transition::DjStyle::Auto {
        use crate::transition::DjStyle;
        let (_, _, out_sr) = tap.outgoing_clock();
        let out_sr = out_sr.max(1) as f64;
        let planned = hints.dj;
        let mut style = match planned {
            Some(p) => p.style,
            // A skip, or no plan: decide from what was heard.
            None if matched => DjStyle::EqSwap,
            None if out_period.is_some() => DjStyle::EchoOut,
            None => DjStyle::Off,
        };
        // The beatmatch the plan counted on did not happen live.
        if style == DjStyle::EqSwap && !matched {
            style = if out_period.is_some() || planned.is_some() {
                DjStyle::EchoOut
            } else {
                DjStyle::Off
            };
        }
        if style.active() {
            // Come in straight on the drop (or past a quiet intro) when that
            // part is downloaded.
            let at = planned
                .and_then(|p| if p.style == style { p.in_start_s } else { p.entry_s })
                .filter(|t| *t > start);
            let dur = hints.inc.as_ref().map(|a| a.duration_s as f64).unwrap_or(0.0);
            let ready = |t: f64| audio.is_complete() || audio.buffered_secs(dur) >= t + 20.0;
            match at.filter(|t| ready(*t)) {
                Some(t) => skip = ((t - start) * sr_f).round() as u64,
                None if style == DjStyle::Drop => style = DjStyle::EchoOut,
                None => {}
            }
        }
        // Gain-match the new song to the old one like a DJ's trim knob
        // (unless normalization already levels them); it glides back to its
        // own level after the mix.
        if !hints.normalized {
            if let (Some(o), Some(i)) = (hints.out.as_ref(), hints.inc.as_ref()) {
                let db = (o.lufs - i.lufs).clamp(-8.0, 4.0);
                if db.is_finite() && db.abs() >= 1.0 {
                    plan.level_trim = 10f32.powf(db / 20.0);
                }
            }
        }
        plan.shape.dj = style;
        if style.active() {
            let beat_frames = out_period
                .or_else(|| planned.map(|p| p.beat_s * out_sr))
                .filter(|p| *p > 0.0);
            if let Some(p) = planned {
                plan.shape.secs = plan.shape.secs.min(p.secs);
                plan.start_at = Some(p.start_s * out_sr);
            } else if style == DjStyle::EchoOut {
                // Unplanned echo out (a skip): a bar or two of build.
                let beat_s = beat_frames.map(|f| f / out_sr).unwrap_or(0.5);
                let build = (4.0 * beat_s).clamp(1.5, 3.0) as f32;
                plan.shape.secs = plan.shape.secs.min(build / DjStyle::ECHO_CUT);
            }
            if style.cut().is_some() {
                // Echo on the dotted eighth of the old song's beat.
                let f = beat_frames.unwrap_or(0.5 * out_sr);
                plan.echo_frames = (0.75 * f).round().clamp(1.0, 2.0 * out_sr) as u32;
            }
        }
        eprintln!(
            "automix dj: {:?}, {:.1}s{}",
            style,
            plan.shape.secs,
            if style == DjStyle::Drop { format!(", in at {:.1}s", (start * sr_f + skip as f64) / sr_f) } else { String::new() }
        );
    }
    if skip > 0 {
        let skip_secs = skip as f64 / sr_f;
        // Prefer a real seek so the decoder timeline matches the clock.
        // Frame-pulling also works, but a later play()/arm() that forgot
        // skipped_frames left the progress bar at 0 while audio was ahead.
        match make_source(audio.clone(), start + skip_secs) {
            Ok(s) => {
                src = s;
                plan.skipped_frames = skip;
                eprintln!(
                    "smart-start: skipped {skip_secs:.2}s of lead silence/beat align"
                );
            }
            Err(_) => {
                let mut f = vec![0i16; ch];
                let mut done = 0u64;
                while done < skip {
                    if !matches!(crate::mix::pull_raw(&mut src, &mut f), FrameRes::Ok) {
                        break;
                    }
                    done += 1;
                }
                plan.skipped_frames = done;
            }
        }
    }
    Ok((src, plan))
}



/// The queue in its original order while shuffle is on, plus where each
/// entry of the shuffled queue came from. Positions, not ids: the same song
/// can be queued more than once.
#[derive(Clone, Debug, Default)]
struct Linear {
    tracks: Vec<Track>,
    /// `map[i]`: index in `tracks` of shuffled entry `i`. Stale (and ignored)
    /// when its length differs from the shuffled queue's.
    map: Vec<usize>,
}

impl Linear {
    /// Linear position of shuffled entry `index` (song `id`).
    fn linear_index(&self, queue: &[Track], index: usize, id: Option<&str>) -> usize {
        if self.map.len() == queue.len() {
            if let Some(&li) = self.map.get(index) {
                if self.tracks.get(li).is_some_and(|t| id.is_none_or(|id| t.id == id)) {
                    return li;
                }
            }
        }
        nearest_copy(&self.tracks, index, id)
    }

    /// Best-effort map for a shuffled `queue` whose origin is unknown: each
    /// entry takes the first unused linear copy of its song.
    fn match_map(&self, queue: &[Track]) -> Vec<usize> {
        let mut used = vec![false; self.tracks.len()];
        let mut map = Vec::with_capacity(queue.len());
        for t in queue {
            let Some(li) = (0..self.tracks.len()).find(|&i| !used[i] && self.tracks[i].id == t.id) else {
                return Vec::new();
            };
            used[li] = true;
            map.push(li);
        }
        map
    }

    /// Tracks added to the end of both orders; `queue_len` is the shuffled
    /// queue's length after adding them.
    fn push_back(&mut self, tracks: Vec<Track>, queue_len: usize) {
        let start = self.tracks.len();
        let n = tracks.len();
        let valid = self.map.len() + n == queue_len;
        self.tracks.extend(tracks);
        if valid {
            self.map.extend(start..start + n);
        }
    }
}

fn same_ids(a: &[Track], b: &[Track]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.id == y.id)
}

/// `index` if `queue[index]` is song `id`, else the copy of `id` closest to
/// it (or `index` clamped when the song isn't there).
pub(crate) fn nearest_copy(queue: &[Track], index: usize, id: Option<&str>) -> usize {
    let index = index.min(queue.len().saturating_sub(1));
    let Some(id) = id else { return index };
    if queue.get(index).is_some_and(|t| t.id == id) {
        return index;
    }
    queue
        .iter()
        .enumerate()
        .filter(|(_, t)| t.id == id)
        .min_by_key(|(i, _)| i.abs_diff(index))
        .map(|(i, _)| i)
        .unwrap_or(index)
}

#[cfg(test)]
mod crossfade_tests {
    use super::*;
    use crate::models::Track;

    fn t(id: &str, title: &str) -> Track {
        Track {
            id: id.into(),
            title: title.into(),
            duration: Some(10),
            ..Default::default()
        }
    }

    fn queue(n: usize) -> Vec<Track> {
        (0..n)
            .map(|i| t(&format!("t{i}"), &format!("Track {i}")))
            .collect()
    }

    fn arm(p: &Player, q: Vec<Track>, index: usize, pos: f64, dur: f64) {
        p.prepare(q[index].clone(), q, index, pos, false);
        p.state.lock().duration = dur;
        p.state.lock().position = pos;
        p.phase.store(1, Ordering::Relaxed);
        p.samples.store(0, Ordering::Relaxed);
        p.sample_rate.store(48000, Ordering::Relaxed);
        p.channels.store(2, Ordering::Relaxed);
        p.blending.store(false, Ordering::Relaxed);
        p.blend_adopted.store(false, Ordering::Relaxed);
        p.ended.store(false, Ordering::Relaxed);
        *p.last_ended.lock() = None;
    }

    fn run_xf_across(p: &Player, q: Vec<Track>, repeat: &str, shuffle: bool) -> Vec<String> {
        p.set_crossfade(true, 2.0, false, true);
        p.set_repeat(repeat);
        p.set_shuffle(shuffle);
        let n = q.len();
        arm(p, q.clone(), 0, 8.2, 10.0);
        let mut order = vec![p.snapshot().track.unwrap().id.clone()];
        let steps = if repeat == "one" { 3 } else { n + 2 };
        for _ in 0..steps {
            let Some((track, index, _style)) = p.blend_due() else {
                // If blend didn't fire, simulate a natural end.
                p.ended.store(true, Ordering::Relaxed);
                if p.take_ended() {
                    match p.next_choice(false) {
                        NextChoice::Play(i) => {
                            let q = p.queue_and_index().0;
                            if let Some(t) = q.get(i).cloned() {
                                arm(p, q, i, 8.2, 10.0);
                                order.push(t.id);
                            }
                        }
                        _ => break,
                    }
                } else {
                    break;
                }
                continue;
            };
            // Adopt the blended-in track, then the outgoing decoder ends.
            let id = track.id.clone();
            p.adopt_track(track, index);
            p.ended.store(true, Ordering::Relaxed);
            let advanced = p.take_ended();
            assert!(
                !advanced,
                "take_ended must not advance after a successful blend (would replay or skip); repeat={repeat} shuffle={shuffle}"
            );
            order.push(id);
            // Sit near the end of the newly adopted track so the next blend fires.
            p.state.lock().position = 8.2;
            p.state.lock().duration = 10.0;
            p.phase.store(1, Ordering::Relaxed);
            p.samples.store(0, Ordering::Relaxed);
            p.blending.store(false, Ordering::Relaxed);
            // blend_adopted already cleared by take_ended
        }
        order
    }

    #[test]
    fn ab_loop_marks_wraps_and_blocks_the_blend() {
        let p = Player::start();
        arm(&p, queue(2), 0, 10.0, 100.0);
        p.cycle_ab_loop();
        assert_eq!((p.snapshot().loop_a, p.snapshot().loop_b), (Some(10.0), None));
        arm(&p, queue(2), 0, 99.9, 100.0);
        p.cycle_ab_loop();
        assert_eq!(p.snapshot().loop_b, Some(100.0 - AB_END_GAP_S));
        assert!(p.blend_due().is_none());
        assert!(p.ab_tick());
        assert_eq!(p.snapshot().loop_a, Some(10.0));
        p.cycle_ab_loop();
        assert_eq!(p.snapshot().loop_a, None);
    }

    #[test]
    fn ab_loop_ends_on_track_change_and_on_seeking_past_b() {
        let p = Player::start();
        arm(&p, queue(2), 0, 10.0, 100.0);
        p.cycle_ab_loop();
        arm(&p, queue(2), 0, 20.0, 100.0);
        p.cycle_ab_loop();
        p.seek(50.0);
        assert_eq!(p.snapshot().loop_a, None);
        arm(&p, queue(2), 0, 10.0, 100.0);
        p.cycle_ab_loop();
        arm(&p, queue(2), 1, 0.0, 100.0);
        assert_eq!(p.snapshot().loop_a, None);
    }

    #[test]
    fn crossfade_repeat_off_plays_each_once_then_stops() {
        let p = Player::start();
        let order = run_xf_across(&p, queue(5), "off", false);
        assert_eq!(
            order,
            vec!["t0", "t1", "t2", "t3", "t4"],
            "repeat-off must advance 0..4 and not restart t0 or repeat a song"
        );
    }

    #[test]
    fn crossfade_repeat_all_wraps_to_first() {
        let p = Player::start();
        let order = run_xf_across(&p, queue(5), "all", false);
        assert_eq!(&order[..5], &["t0", "t1", "t2", "t3", "t4"][..]);
        assert_eq!(order.get(5).map(String::as_str), Some("t0"), "repeat-all wraps");
    }

    #[test]
    fn crossfade_repeat_one_stays_on_same() {
        let p = Player::start();
        let order = run_xf_across(&p, queue(5), "one", false);
        assert!(order.len() >= 2, "got {order:?}");
        assert!(
            order.iter().all(|id| id == "t0"),
            "repeat-one must keep the same track, got {order:?}"
        );
    }

    #[test]
    fn rapid_manual_skip_skips_crossfade() {
        let p = Player::start();
        p.set_crossfade(true, 4.0, false, true);
        let a = t("a", "A");
        let b = t("b", "B");
        let c = t("c", "C");
        assert!(p.should_crossfade(Some(&a), &b, true), "first skip fades");
        p.note_manual_nav();
        assert!(
            !p.should_crossfade(Some(&b), &c, true),
            "second skip within 2s must cut"
        );
        // Natural end-of-track handoff is unaffected by the manual timer.
        assert!(p.should_crossfade(Some(&b), &c, false));
    }

    #[test]
    fn manual_skip_during_live_fade_skips_crossfade() {
        let p = Player::start();
        p.set_crossfade(true, 4.0, false, true);
        let a = t("a", "A");
        let b = t("b", "B");
        p.xf_milli.store(400, Ordering::Relaxed);
        assert!(
            !p.should_crossfade(Some(&a), &b, true),
            "skip while a shaped fade is audible must cut"
        );
    }

    #[test]
    fn probing_should_crossfade_does_not_poison_rapid_window() {
        let p = Player::start();
        p.set_crossfade(true, 4.0, false, true);
        let a = t("a", "A");
        let b = t("b", "B");
        assert!(p.should_crossfade(Some(&a), &b, true));
        assert!(
            p.should_crossfade(Some(&a), &b, true),
            "without note_manual_nav, a second probe must still allow fade"
        );
    }

    #[test]
    fn crossfade_shuffle_never_repeats_immediately() {
        let p = Player::start();
        let order = run_xf_across(&p, queue(5), "off", true);
        assert!(order.len() >= 2, "got {order:?}");
        for w in order.windows(2) {
            assert_ne!(w[0], w[1], "shuffle must not pick the current track again: {order:?}");
        }
    }

    #[test]
    fn shuffle_reorders_queue_and_restores() {
        let p = Player::start();
        let q = queue(8);
        let original: Vec<String> = q.iter().map(|t| t.id.clone()).collect();
        arm(&p, q, 3, 1.0, 10.0);
        p.set_shuffle(true);
        let on = p.snapshot();
        assert!(on.shuffle);
        assert_eq!(on.index, 0, "current track moves to front of Up next");
        assert_eq!(on.queue[0].id, original[3]);
        let shuffled_ids: Vec<_> = on.queue.iter().map(|t| t.id.clone()).collect();
        assert_ne!(
            shuffled_ids, original,
            "Up next order should change when shuffle turns on"
        );
        // Sequential next through the shuffled view.
        assert!(matches!(p.next_choice(true), NextChoice::Play(1)));

        p.set_shuffle(false);
        let off = p.snapshot();
        assert!(!off.shuffle);
        let restored: Vec<_> = off.queue.iter().map(|t| t.id.clone()).collect();
        assert_eq!(restored, original);
        assert_eq!(off.index, 3);
    }

    #[test]
    fn next_choice_repeat_off_all_one() {
        let p = Player::start();
        let q = queue(3);
        arm(&p, q.clone(), 0, 1.0, 10.0);
        p.set_repeat("off");
        p.set_shuffle(false);
        assert!(matches!(p.next_choice(false), NextChoice::Play(1)));
        arm(&p, q.clone(), 2, 1.0, 10.0);
        p.set_repeat("off");
        p.set_autoplay(false);
        assert!(matches!(p.next_choice(false), NextChoice::Stop));
        p.set_autoplay(true);
        assert!(matches!(p.next_choice(false), NextChoice::Autoplay));
        p.set_repeat("all");
        assert!(matches!(p.next_choice(false), NextChoice::Play(0)));
        p.set_repeat("one");
        assert!(matches!(p.next_choice(false), NextChoice::Play(2)));
    }
}

#[cfg(test)]
mod reorder_tests {
    use super::*;

    #[test]
    fn reorders_only_an_unchanged_window() {
        let p = Player::start();
        let q: Vec<Track> = (0..6)
            .map(|i| Track { id: format!("t{i}"), ..Default::default() })
            .collect();
        p.replace_queue(q, 0);
        let ids = |p: &Player| p.queue_and_index().0.iter().map(|t| t.id.clone()).collect::<Vec<_>>();
        let win: Vec<String> = ["t2", "t3", "t4", "t5"].iter().map(|s| s.to_string()).collect();
        let new: Vec<String> = ["t4", "t2", "t5", "t3"].iter().map(|s| s.to_string()).collect();
        assert!(p.reorder_window(2, &win, &new));
        assert_eq!(ids(&p), ["t0", "t1", "t4", "t2", "t5", "t3"]);
        // Stale view of the queue: refuse.
        assert!(!p.reorder_window(2, &win, &new));
        // Never touches the current track.
        let w0: Vec<String> = ["t0", "t1"].iter().map(|s| s.to_string()).collect();
        assert!(!p.reorder_window(0, &w0, &w0));
    }
}

#[cfg(test)]
mod dj_render {
    //! Offline render of AutoMix DJ transitions between real cached songs,
    //! for listening and level checks:
    //! `TARN_DATA=~/.local/share/tarn TARN_OUT=/tmp/x cargo test --lib
    //! dj_render -- --ignored --nocapture`
    use super::*;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8};

    fn wav(path: &std::path::Path, sr: u32, ch: u16, s: &[i16]) {
        let mut b = Vec::with_capacity(44 + s.len() * 2);
        let data = (s.len() * 2) as u32;
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + data).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&ch.to_le_bytes());
        b.extend_from_slice(&sr.to_le_bytes());
        b.extend_from_slice(&(sr * ch as u32 * 2).to_le_bytes());
        b.extend_from_slice(&(ch * 2).to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&data.to_le_bytes());
        for v in s {
            b.extend_from_slice(&v.to_le_bytes());
        }
        std::fs::write(path, b).unwrap();
    }

    fn body(dir: &std::path::Path, id: &str) -> Arc<crate::decode::GrowingBody> {
        let bytes = std::fs::read(dir.join("audio-cache").join(format!("{id}.m4a"))).unwrap();
        crate::decode::GrowingBody::from_complete(bytes)
    }

    #[test]
    #[ignore]
    fn render_dj_transitions() {
        use crate::automix::{config, dj_plan, Style};
        use crate::transition::DjStyle;
        let dir = std::path::PathBuf::from(std::env::var("TARN_DATA").expect("TARN_DATA"));
        let out_dir = std::path::PathBuf::from(std::env::var("TARN_OUT").expect("TARN_OUT"));
        std::fs::create_dir_all(&out_dir).unwrap();
        let db: HashMap<String, TrackAnalysis> =
            serde_json::from_slice(&std::fs::read(dir.join("analysis.json")).unwrap()).unwrap();
        let mut ids: Vec<&String> = db.keys().collect();
        ids.sort();
        let want = std::env::var("TARN_PER_STYLE").ok().and_then(|v| v.parse().ok()).unwrap_or(2usize);
        let mut done: HashMap<DjStyle, usize> = HashMap::new();
        for (i, o) in ids.iter().enumerate() {
            let inc_id = ids[(i + 1) % ids.len()];
            let (oa, ia) = (db[*o].clone(), db[inc_id].clone());
            let dur = oa.duration_s as f64;
            let Some(plan) = dj_plan(&oa, Some(&ia), dur, 10.0, None) else { continue };
            let n = done.entry(plan.style).or_default();
            if *n >= want {
                continue;
            }
            *n += 1;
            let mut cfg = config(&XfConfig::simple(6.0), Style::Dj);
            cfg.shape.secs = plan.secs;
            let mixer = crate::mix::Mixer::new(
                Arc::new(AtomicU64::new(0)),
                Arc::new(AtomicU32::new(44100)),
                Arc::new(AtomicU32::new(2)),
                Arc::new(AtomicBool::new(false)),
                Arc::new(AtomicU8::new(0)),
                Arc::new(AtomicBool::new(false)),
                Arc::new(AtomicBool::new(false)),
                Arc::new(AtomicBool::new(false)),
                Arc::new(AtomicU32::new(0)),
                Arc::new(AtomicU32::new(0)),
            );
            let t0 = (plan.start_s - 10.0).max(0.0);
            mixer.play(crate::decode::open(body(&dir, o), t0).unwrap(), 0.01);
            mixer.set_origin(t0);
            let tap = mixer.tap();
            tap.set_analysis(true);
            let mut src = mixer.source();
            let (_, _, sr) = tap.outgoing_clock();
            let ch = 2usize;
            let mut pcm: Vec<i16> = Vec::new();
            while tap.outgoing_clock().0 < (plan.start_s - 1.2) * sr as f64 {
                pcm.push(src.next().unwrap());
            }
            let hints = XfHints { out: Some(oa.clone()), inc: Some(ia.clone()), dj: Some(plan), normalized: false };
            let (isrc, xplan) = prepare_transition(body(&dir, inc_id), 0.0, &cfg, &tap, &hints).unwrap();
            let style = xplan.shape.dj;
            mixer.crossfade_plan(isrc, xplan);
            let total = ((plan.secs as f64 + 16.0) * sr as f64) as usize * ch;
            for _ in 0..total {
                pcm.push(src.next().unwrap());
            }
            // Loudness timeline (0.5 s RMS, dBFS) and clipping.
            let win = sr as usize / 2 * ch;
            let line: Vec<String> = pcm
                .chunks(win)
                .map(|c| {
                    let r = (c.iter().map(|&v| (v as f64).powi(2)).sum::<f64>() / c.len() as f64).sqrt();
                    format!("{:.0}", 20.0 * (r / 32768.0).max(1e-6).log10())
                })
                .collect();
            let clipped = pcm.iter().filter(|v| v.unsigned_abs() >= 32760).count();
            let name = format!("{:?}-{}-{}.wav", style, &o[..4], &inc_id[..4]);
            println!(
                "{name}: planned {:?} start {:.2}s secs {:.1} in_at {:?} lufs {:.1}/{:.1}; clipped {clipped}\n  dB/0.5s (from {:.1}s): {}",
                plan.style, plan.start_s, plan.secs, plan.in_start_s, oa.lufs, ia.lufs, t0, line.join(" ")
            );
            wav(&out_dir.join(name), sr, ch as u16, &pcm);
        }
    }
}

#[cfg(test)]
mod shuffle_dup_tests {
    use super::*;

    /// Same song id "a" three times; titles tell the copies apart.
    fn q() -> Vec<Track> {
        [("a", "a1"), ("b", "b"), ("a", "a2"), ("c", "c"), ("a", "a3"), ("d", "d")]
            .iter()
            .map(|(id, title)| Track { id: id.to_string(), title: title.to_string(), ..Default::default() })
            .collect()
    }

    fn current(p: &Player) -> (usize, String) {
        let (queue, i) = p.queue_and_index();
        (i, queue[i].title.clone())
    }

    #[test]
    fn shuffle_off_returns_to_the_copy_that_was_playing() {
        for start in [0, 2, 4] {
            let p = Player::start();
            let queue = q();
            p.prepare(queue[start].clone(), queue.clone(), start, 0.0, false);
            p.set_shuffle(true);
            assert_eq!(current(&p).0, 0);
            p.set_shuffle(false);
            assert_eq!(current(&p), (start, queue[start].title.clone()));
        }
    }

    #[test]
    fn map_survives_queue_edits_while_shuffled() {
        let p = Player::start();
        let queue = q();
        p.prepare(queue[4].clone(), queue, 4, 0.0, false);
        p.set_shuffle(true);
        // Drop one other copy of "a" from Up next, add songs, move one.
        let (sq, _) = p.queue_and_index();
        let other_a = sq.iter().enumerate().skip(1).find(|(_, t)| t.id == "a").map(|(i, _)| i).unwrap();
        let gone = sq[other_a].title.clone();
        p.remove_at(other_a);
        p.insert_next(vec![Track { id: "x".into(), title: "x".into(), ..Default::default() }]);
        p.append(vec![Track { id: "a".into(), title: "a4".into(), ..Default::default() }]);
        p.move_item(1, 3);
        p.set_shuffle(false);
        let (lin, i) = p.queue_and_index();
        let titles: Vec<&str> = lin.iter().map(|t| t.title.as_str()).collect();
        assert_eq!(lin[i].title, "a3", "{titles:?}");
        assert!(!titles.contains(&gone.as_str()), "{titles:?}");
        // "x" was queued right after the playing copy; "a4" at the end.
        assert_eq!(titles[i + 1], "x", "{titles:?}");
        assert_eq!(*titles.last().unwrap(), "a4");
        assert_eq!(titles.len(), 7);
    }
}

#[cfg(test)]
mod natural_end_tests {
    use super::*;

    /// A song that plays to its real end (no blend took over) must advance,
    /// not be taken for a cut-off download and started again.
    #[test]
    #[ignore]
    fn natural_end_is_not_premature() {
        crate::netaudio::enable();
        let p = Player::start();
        let a = Track { id: "a".into(), title: "a".into(), duration: Some(31), ..Default::default() };
        let b = Track { id: "b".into(), title: "b".into(), duration: Some(31), ..Default::default() };
        p.prepare(a.clone(), vec![a, b], 0, 0.0, true);
        let body = crate::decode::GrowingBody::from_complete(crate::local_files::tests::wav(31.0, 8000, 2, &[]));
        p.play_stream(crate::ytm::Stream::from_disk("a"), body, 0.0, PlayStyle::Fresh).unwrap();
        let t0 = Instant::now();
        let mut advanced = false;
        while t0.elapsed() < Duration::from_secs(40) {
            std::thread::sleep(Duration::from_millis(200));
            if p.take_recover().is_some() {
                panic!("natural end at {:.1}s was re-resolved as premature", t0.elapsed().as_secs_f32());
            }
            if p.take_ended() {
                advanced = true;
                break;
            }
        }
        assert!(advanced, "never advanced");
    }
}
