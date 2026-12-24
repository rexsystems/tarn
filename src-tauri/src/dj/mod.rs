//! The DJ: between songs a voice says what that was and what comes next, over
//! the end of one song and the start of the other, like on the radio. Off
//! until turned on. The voice is made here ([`voice`]), the words too
//! ([`lines`]); nothing is sent anywhere.

pub mod lines;
pub mod voice;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{Datelike, Timelike};

use crate::models::Track;
use crate::over::Sound;
use crate::player::NextChoice;
use crate::App;

use lines::{About, Lang, Talker, When};

/// What is left of the music under the voice.
const UNDER: f32 = 0.2;

/// The language of the app's menus, which the DJ speaks too. Not
/// `Settings::language`: that is what YouTube Music answers in.
static RO: AtomicBool = AtomicBool::new(false);

pub fn speak_ro(on: bool) {
    RO.store(on, Ordering::Relaxed);
}

fn lang() -> Lang {
    if RO.load(Ordering::Relaxed) { Lang::Ro } else { Lang::En }
}

struct Ready {
    /// The songs it is about.
    from: String,
    to: String,
    lang: Lang,
    /// None: it couldn't be made, don't try again for these two.
    pcm: Option<Arc<Vec<f32>>>,
}

fn when() -> When {
    let n = chrono::Local::now();
    When { hour: n.hour(), minute: n.minute(), month: n.month(), day: n.day(), weekday: n.weekday().num_days_from_monday() }
}

fn about(app: &App, before: &Track, next: &Track) -> About {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let all = app.stats.listens(now.saturating_sub(400 * 86400));
    let mut a = About { known: all.len() > 50, again: before.artists.first().is_some_and(|x| next.artists.first() == Some(x)), ..Default::default() };
    for l in all.iter().filter(|l| l.track.id == next.id) {
        let days = (now.saturating_sub(l.at) / 86400) as u32;
        a.month += u32::from(days < 30);
        a.last = Some(a.last.map_or(days, |d| d.min(days)));
    }
    a
}

/// Seconds before the change at which a talk of `secs` starts.
fn lead(secs: f64) -> f64 {
    (secs * 0.45).clamp(1.0, 6.0)
}

fn speak(text: &str, lang: Lang, voice: usize) -> Result<Arc<Vec<f32>>, String> {
    // Loaded for this one line: it takes half a second, and gives the memory back.
    let s = voice::Speaker::open()?;
    Ok(Arc::new(voice::on_air(&s.say(text, lang.tag(), voice)?)))
}

/// Say something now, to hear the voice in Settings.
pub fn sample(voice: usize) -> Result<(), String> {
    let l = lang();
    let text = match l {
        Lang::Ro => "Salut! Eu o să-ți spun ce ai ascultat și ce urmează. Hai cu muzica!",
        Lang::En => "Hi! I'll be telling you what you just heard, and what's coming up. On with the music!",
    };
    let pcm = speak(text, l, voice)?;
    crate::over::play(Sound { rate: voice::RATE, pcm, music: UNDER, with_music: false });
    Ok(())
}

pub fn follow(app: Arc<App>) {
    let _ = std::thread::Builder::new().name("dj".into()).spawn(move || {
        let mut talker = Talker::default();
        let mut cur = String::new();
        let mut since = Instant::now();
        // Changes since the last talk. The first one is always announced.
        let mut quiet = u32::MAX / 2;
        let mut ready: Option<Ready> = None;
        // What is being said, and the song it leads to.
        let mut talking: Option<(u64, String, String)> = None;
        loop {
            std::thread::sleep(Duration::from_millis(200));
            let (on, every, voice) = {
                let s = app.settings.lock();
                (s.talking_dj, s.dj_every.max(1), s.dj_voice as usize)
            };
            if !on || !voice::have_model() {
                if let Some((id, ..)) = talking.take() {
                    if crate::over::playing().is_some_and(|p| p.0 == id) {
                        crate::over::stop();
                    }
                }
                (ready, quiet) = (None, u32::MAX / 2);
                std::thread::sleep(Duration::from_millis(800));
                continue;
            }
            let s = app.player.snapshot();
            let Some(now) = s.track.clone() else { continue };
            if now.id != cur {
                // Somewhere else than announced: not another word about it.
                if let Some((id, from, to)) = talking.take() {
                    if now.id != to && now.id != from && crate::over::playing().is_some_and(|p| p.0 == id) {
                        crate::over::stop();
                    }
                }
                cur = now.id.clone();
                since = Instant::now();
                quiet = quiet.saturating_add(1);
            }
            if s.loading || !s.playing || s.loop_b.is_some() || s.duration < 40.0 || quiet.saturating_add(1) < every {
                continue;
            }
            // Spotify's sound doesn't come through here, and nobody talks over a story.
            let fits = |t: &Track| !t.id.is_empty() && !t.is_episode && !crate::spotify::is_spotify(&t.id);
            let (queue, index) = app.player.queue_and_index();
            let next = match app.player.next_choice(false) {
                NextChoice::Play(i) if i != index => i,
                _ => continue,
            };
            let Some(to) = queue.get(next).filter(|t| fits(t) && fits(&now)).cloned() else { continue };
            // The music may end before the file does.
            let end = app.analysis.get(&now.id).map(|a| a.music_end_s as f64).filter(|e| *e > s.duration - 30.0 && *e > 30.0).unwrap_or(s.duration).min(s.duration);
            let blend = if app.player.should_crossfade(Some(&now), &to, false) { app.player.crossfade_secs() as f64 } else { 0.0 };
            let left = end - blend - s.position;
            let l = lang();
            if ready.as_ref().is_none_or(|r| r.from != now.id || r.to != to.id || r.lang != l) {
                // Not while someone is skipping through, and not too early: the
                // queue may still change.
                if since.elapsed() < Duration::from_secs(4) || !(8.0..75.0).contains(&left) {
                    continue;
                }
                let text = talker.line(&now, &to, queue.get(next + 1), &about(&app, &now, &to), when(), l, &mut rand::thread_rng());
                let t = Instant::now();
                let pcm = match speak(&text, l, voice) {
                    Ok(p) => {
                        crate::diag::log(format!("dj: {:.1} s of talk made in {:.1} s", p.len() as f64 / 2.0 / voice::RATE as f64, t.elapsed().as_secs_f64()));
                        Some(p)
                    }
                    Err(e) => {
                        crate::diag::soft_fail("dj", e);
                        None
                    }
                };
                ready = Some(Ready { from: now.id.clone(), to: to.id.clone(), lang: l, pcm });
                continue;
            }
            let Some(pcm) = ready.as_ref().and_then(|r| r.pcm.clone()) else { continue };
            let secs = pcm.len() as f64 / 2.0 / voice::RATE as f64;
            if left <= lead(secs) && left > -1.0 && crate::over::playing().is_none() {
                let id = crate::over::play(Sound { rate: voice::RATE, pcm, music: UNDER, with_music: true });
                talking = Some((id, now.id.clone(), to.id.clone()));
                (ready, quiet) = (None, 0);
            }
        }
    });
}
