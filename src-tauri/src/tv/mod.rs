//! Play on a TV or a speaker of the network: Chromecast ([`chromecast`]) and
//! DLNA renderers ([`dlna`]), found by [`find`].
//!
//! The device doesn't get a song but the player's own output, crossfades and
//! equalizer included, as an endless WAV read from this computer
//! ([`stream`]). The sound card keeps pulling the mixer, muted, so the clock
//! of the rest of the app stays the same. A device buffers a few seconds; what
//! must be heard at once (a skip, a seek, resuming) starts a new stream, and
//! songs that simply follow one another stay in the same one.
//!
//! While connected the volume slider is the device's.

mod chromecast;
mod dlna;
mod find;
mod stream;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::Result;
use parking_lot::Mutex;
use serde::Serialize;

use crate::player::Player;
pub use find::{find, Target};
pub use stream::{cut, hold, on, push};

/// What the window shows. `name` stays while connecting.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Status {
    pub name: Option<String>,
    pub connected: bool,
    /// Milliseconds the device is behind the player, for the lyrics.
    pub lag: u64,
}

/// How a device says it is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Doing {
    /// Loading, or it didn't say.
    #[default]
    Unknown,
    Playing,
    Paused,
    /// Nothing of ours any more: stopped with its remote, or something else
    /// was sent to it.
    Gone,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Report {
    pub doing: Doing,
    pub volume: Option<f32>,
    /// Seconds of the stream it has played.
    pub at: Option<f64>,
}

trait Device: Send {
    fn mime(&self) -> &'static str;
    fn load(&mut self, url: &str) -> Result<()>;
    fn pause(&mut self) -> Result<()>;
    fn set_volume(&mut self, v: f32) -> Result<()>;
    /// Called about ten times a second. An error ends the session.
    fn poll(&mut self) -> Result<Report>;
    fn close(&mut self);
}

type Emit = Box<dyn Fn(Status) + Send + Sync>;

static STATUS: Mutex<Status> = Mutex::new(Status { name: None, connected: false, lag: 0 });
static EMIT: Mutex<Option<Emit>> = Mutex::new(None);
/// Which session is the wanted one; any other ends itself.
static WANTED: AtomicU64 = AtomicU64::new(0);
static BUSY: AtomicBool = AtomicBool::new(false);

pub fn set_emit(e: impl Fn(Status) + Send + Sync + 'static) {
    *EMIT.lock() = Some(Box::new(e));
}

pub fn status() -> Status {
    STATUS.lock().clone()
}

fn set_status(s: Status) {
    {
        let mut now = STATUS.lock();
        if *now == s {
            return;
        }
        *now = s.clone();
    }
    if let Some(e) = EMIT.lock().as_ref() {
        e(s);
    }
}

/// Back to this computer's sound.
pub fn stop() {
    WANTED.fetch_add(1, Ordering::SeqCst);
}

/// Quitting: stops and gives the device a moment to hear about it.
pub fn shutdown() {
    stop();
    let t = Instant::now();
    while BUSY.load(Ordering::SeqCst) && t.elapsed() < Duration::from_millis(900) {
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Play on `target` from now on. Returns once it plays, or why it can't.
/// `end` hears why a session ended by itself.
pub fn start(player: Player, target: Target, end: impl Fn(String) + Send + 'static) -> Result<()> {
    let me = WANTED.fetch_add(1, Ordering::SeqCst) + 1;
    // The one before restores the volume when it ends.
    let t = Instant::now();
    while BUSY.swap(true, Ordering::SeqCst) {
        if t.elapsed() > Duration::from_secs(6) {
            anyhow::bail!("Still leaving the last device. Try again");
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    set_status(Status { name: Some(target.name.clone()), ..Default::default() });
    let ready = open(&target).and_then(|d| Ok((d, stream::Server::start()?)));
    let (mut dev, server) = match ready {
        Ok(r) => r,
        Err(e) => {
            crate::diag::log(format!("tv: {} ({:?}): {e:#}", target.name, target.kind));
            set_status(Status::default());
            BUSY.store(false, Ordering::SeqCst);
            anyhow::bail!("Couldn't connect to {}", target.name);
        }
    };
    crate::diag::log(format!("tv: connected to {} ({:?}, {})", target.name, target.kind, dev.mime()));
    set_status(Status { name: Some(target.name.clone()), connected: true, lag: 0 });
    let run = move || {
        let before = player.volume();
        stream::begin(player.is_playing());
        // Mutes this computer, now that the stream is on.
        player.set_volume(before);
        let r = drive(&player, dev.as_mut(), &server, me, &target.name);
        dev.close();
        let lag = status().lag;
        stream::finish();
        drop(server);
        player.set_volume(before);
        set_status(Status::default());
        match r {
            Ok(()) => crate::diag::log(format!("tv: disconnected, was {lag} ms behind")),
            Err(e) => {
                crate::diag::log(format!("tv: ended: {e:#} (was {lag} ms behind)"));
                // Don't start blaring from the computer.
                player.pause();
                end(e.to_string());
            }
        }
        BUSY.store(false, Ordering::SeqCst);
    };
    if let Err(e) = std::thread::Builder::new().name("tarn-tv".into()).spawn(run) {
        BUSY.store(false, Ordering::SeqCst);
        return Err(e.into());
    }
    Ok(())
}

fn open(t: &Target) -> Result<Box<dyn Device>> {
    Ok(match t.kind {
        find::Kind::Cast => Box::new(chromecast::Cast::connect(t.addr)?),
        find::Kind::Dlna => Box::new(dlna::Renderer::connect(&t.url)?),
    })
}

/// Keeps the device doing what the player does, until told to stop.
fn drive(player: &Player, dev: &mut dyn Device, server: &stream::Server, me: u64, name: &str) -> Result<()> {
    let mut s = Session::default();
    loop {
        if WANTED.load(Ordering::SeqCst) != me {
            return Ok(());
        }
        if player.track_id().is_some_and(|id| crate::spotify::is_spotify(&id)) {
            anyhow::bail!("Spotify songs only play through Spotify's own player");
        }
        let r = dev.poll()?;
        let now = Instant::now();
        // Volume, whichever side moved it last.
        let v = player.volume();
        match (r.volume, s.volume) {
            (Some(d), None) => {
                player.set_volume(d);
                s.volume = Some(player.volume());
            }
            (_, Some(last)) if (v - last).abs() > 0.004 => {
                dev.set_volume(v)?;
                (s.volume, s.set_at) = (Some(v), Some(now));
            }
            (Some(d), Some(last)) if (d - last).abs() > 0.012 && s.set_at.is_none_or(|t| now - t > Duration::from_secs(2)) => {
                player.set_volume(d);
                s.volume = Some(player.volume());
            }
            _ => {}
        }
        match s.step(stream::now(), r, now) {
            Step::Nothing => {}
            Step::Load(gen) => dev.load(&server.url(gen, dev.mime()))?,
            Step::Pause => {
                // One that can't pause gets silence, which is as good.
                if let Err(e) = dev.pause() {
                    crate::diag::log(format!("tv: pause: {e:#}"));
                }
            }
            Step::PauseHere => player.pause(),
            Step::ResumeHere => player.resume(),
            Step::Leave => anyhow::bail!("Stopped from the device"),
        }
        let lag = s.lag.unwrap_or(0);
        if STATUS.lock().lag.abs_diff(lag) > 80 {
            set_status(Status { name: Some(name.to_string()), connected: true, lag });
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[derive(Debug, PartialEq)]
enum Step {
    Nothing,
    Load(u64),
    Pause,
    PauseHere,
    ResumeHere,
    Leave,
}

/// What the device was told, to tell what it did by itself.
#[derive(Default)]
struct Session {
    /// The stream it was given.
    gen: Option<u64>,
    told_at: Option<Instant>,
    paused: bool,
    /// It played the stream it was given.
    played: bool,
    volume: Option<f32>,
    set_at: Option<Instant>,
    lag: Option<u64>,
}

impl Session {
    fn step(&mut self, s: stream::Now, r: Report, now: Instant) -> Step {
        let settled = self.told_at.is_none_or(|t| now - t > Duration::from_millis(1800));
        if s.held {
            if self.gen.is_some() && !self.paused {
                (self.paused, self.told_at) = (true, Some(now));
                return Step::Pause;
            }
            // Play was pressed on the device.
            if self.paused && self.played && settled && r.doing == Doing::Playing {
                return Step::ResumeHere;
            }
            return Step::Nothing;
        }
        if self.gen != Some(s.gen) {
            // Only once there is sound: a device waits for it in silence, but
            // gives up on a stream with nothing in it.
            if s.ready < 0.3 {
                return Step::Nothing;
            }
            *self = Session { gen: Some(s.gen), told_at: Some(now), volume: self.volume, set_at: self.set_at, ..Default::default() };
            return Step::Load(s.gen);
        }
        match r.doing {
            Doing::Playing => {
                self.played = true;
                if let Some(at) = r.at {
                    // The clock of a renderer has whole seconds: the smallest
                    // distance seen is the closest to the truth.
                    let lag = ((s.ready - at).max(0.0) * 1000.0) as u64;
                    self.lag = Some(self.lag.map_or(lag, |l| l.min(lag)));
                }
            }
            Doing::Paused if self.played && settled => return Step::PauseHere,
            Doing::Gone if self.played && settled => return Step::Leave,
            Doing::Gone if self.told_at.is_some_and(|t| now - t > Duration::from_secs(12)) => return Step::Leave,
            _ => {}
        }
        Step::Nothing
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now(gen: u64, held: bool, ready: f64) -> stream::Now {
        stream::Now { gen, held, ready }
    }
    fn rep(doing: Doing, at: f64) -> Report {
        Report { doing, at: Some(at), volume: None }
    }

    #[test]
    fn loads_once_there_is_sound_and_again_after_a_skip() {
        let (mut s, t) = (Session::default(), Instant::now());
        assert_eq!(s.step(now(1, false, 0.0), Report::default(), t), Step::Nothing);
        assert_eq!(s.step(now(1, false, 0.5), Report::default(), t), Step::Load(1));
        assert_eq!(s.step(now(1, false, 0.6), Report::default(), t), Step::Nothing);
        assert_eq!(s.step(now(2, false, 0.5), rep(Doing::Playing, 9.0), t), Step::Load(2));
    }

    #[test]
    fn pause_and_play_from_either_side() {
        let (mut s, t) = (Session::default(), Instant::now());
        let at = |s: u64| t + Duration::from_secs(s);
        s.step(now(1, false, 0.5), Report::default(), at(0));
        s.step(now(1, false, 4.0), rep(Doing::Playing, 2.0), at(3));
        // Paused on the device.
        assert_eq!(s.step(now(1, false, 9.0), rep(Doing::Paused, 7.0), at(8)), Step::PauseHere);
        assert_eq!(s.step(now(1, true, 9.0), rep(Doing::Paused, 7.0), at(8)), Step::Pause);
        assert_eq!(s.step(now(1, true, 9.0), rep(Doing::Paused, 7.0), at(20)), Step::Nothing);
        // And played again there: resuming makes a new stream.
        assert_eq!(s.step(now(1, true, 9.0), rep(Doing::Playing, 7.0), at(21)), Step::ResumeHere);
        assert_eq!(s.step(now(2, false, 0.5), rep(Doing::Playing, 7.0), at(21)), Step::Load(2));
    }

    #[test]
    fn stopped_on_the_device_ends_it() {
        let (mut s, t) = (Session::default(), Instant::now());
        let at = |s: u64| t + Duration::from_secs(s);
        s.step(now(1, false, 0.5), Report::default(), at(0));
        // Still starting: "stopped" is what it was before.
        assert_eq!(s.step(now(1, false, 1.5), rep(Doing::Gone, 0.0), at(1)), Step::Nothing);
        s.step(now(1, false, 4.0), rep(Doing::Playing, 2.0), at(3));
        assert_eq!(s.step(now(1, false, 9.0), rep(Doing::Gone, 0.0), at(8)), Step::Leave);
    }

    #[test]
    fn the_smallest_distance_is_the_lag() {
        let (mut s, t) = (Session::default(), Instant::now());
        s.step(now(1, false, 0.5), Report::default(), t);
        for (ready, at) in [(5.9, 3.0), (6.4, 4.0), (6.9, 4.0)] {
            s.step(now(1, false, ready), rep(Doing::Playing, at), t);
        }
        assert_eq!(s.lag, Some(2400));
    }
}
