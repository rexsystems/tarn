//! Mashups made on this computer: the voice of one song over the music of
//! another, on its beat and in its key. The voices come from the karaoke model
//! ([`crate::separate`]); the rest is [`hear`], [`fit`], [`bend`] and [`make`].
//! The result is an MP3 in the Music folder, played like any local file.

mod bend;
mod fit;
mod hear;
mod make;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::decode::GrowingBody;
use crate::models::Track;
use crate::{separate, App};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    #[default]
    Idle,
    /// Getting the karaoke model.
    Model,
    /// Getting the songs.
    Audio,
    /// Taking the voice out of the first, then the second.
    Voices,
    /// Finding the beat, and putting them together.
    Mix,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Status {
    pub phase: Phase,
    /// 0..=1 of the whole job.
    pub share: f32,
    pub voice: Option<Track>,
    pub music: Option<Track>,
    pub error: Option<String>,
    pub made: Option<Made>,
}

impl Status {
    pub fn running(&self) -> bool {
        self.phase != Phase::Idle
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Made {
    /// The song among the local files, once it was found there.
    pub track: Option<Track>,
    pub path: String,
    /// Which way of putting them together this is, and how many there are.
    pub nth: usize,
    pub ways: usize,
    /// How much the voice was sped up, and moved in semitones.
    pub speed: f64,
    pub shift: i32,
}

type Emit = Box<dyn Fn(Status) + Send + Sync>;
static STATUS: Mutex<Option<Status>> = Mutex::new(None);
static EMIT: Mutex<Option<Emit>> = Mutex::new(None);
/// The job that may go on; a new number stops the others.
static RUN: AtomicU64 = AtomicU64::new(0);

pub fn set_emit(e: impl Fn(Status) + Send + Sync + 'static) {
    *EMIT.lock() = Some(Box::new(e));
}

pub fn status() -> Status {
    STATUS.lock().clone().unwrap_or_default()
}

fn change(run: u64, f: impl FnOnce(&mut Status)) {
    if RUN.load(Ordering::SeqCst) != run {
        return;
    }
    let now = {
        let mut g = STATUS.lock();
        let s = g.get_or_insert_with(Status::default);
        let before = (s.phase, s.share);
        f(s);
        // A bar that moves by less than this isn't worth a redraw.
        if s.phase == before.0 && s.running() && (s.share - before.1).abs() < 0.004 {
            s.share = before.1;
            return;
        }
        s.clone()
    };
    if let Some(e) = EMIT.lock().as_ref() {
        e(now);
    }
}

pub fn cancel() {
    let run = RUN.fetch_add(1, Ordering::SeqCst) + 1;
    separate::cancel_download();
    change(run, |s| *s = Status::default());
}

/// Which songs of `pool` would go with `song`, best first, from 0 to 1 each.
/// Only songs Tarn has measured (those that were played) can be told.
pub async fn pairs(app: &App, song: &Track, sings: bool, pool: Vec<Track>) -> Vec<(f32, Track)> {
    let an = &app.analysis;
    if !an.has(&song.id) {
        let Ok(bytes) = crate::export::audio_bytes(&app.ytm, &song.id).await else { return vec![] };
        an.enqueue(&song.id, GrowingBody::from_complete(bytes));
        for _ in 0..200 {
            if an.has(&song.id) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    }
    let about = |id: &str| an.get(id).map(|a| (a.bpm(), a.key)).unwrap_or_default();
    let me = about(&song.id);
    let mut out: Vec<(f32, Track)> = pool
        .into_iter()
        .filter(|t| t.id != song.id && !short(&t.title).eq_ignore_ascii_case(short(&song.title)))
        .filter_map(|t| {
            let it = about(&t.id);
            let k = if sings { fit::guess(me, it) } else { fit::guess(it, me) }?;
            (k >= 0.45).then_some((k, t))
        })
        .collect();
    out.sort_by(|a, b| b.0.total_cmp(&a.0));
    // Not ten songs of the same artist.
    let mut n = std::collections::HashMap::<String, u8>::new();
    out.retain(|(_, t)| {
        let c = n.entry(t.artists.first().cloned().unwrap_or_default().to_lowercase()).or_default();
        *c += 1;
        *c <= 2
    });
    out.truncate(12);
    out
}

fn dir() -> PathBuf {
    crate::export::base_dir().join("Mashups")
}

/// Put the voice of `voice` over `music`. `nth` picks another way than the
/// best one. Progress and the result come through [`set_emit`].
pub async fn start(app: Arc<App>, voice: Track, music: Track, nth: usize) {
    let run = RUN.fetch_add(1, Ordering::SeqCst) + 1;
    *STATUS.lock() = None;
    change(run, |s| *s = Status { phase: Phase::Audio, voice: Some(voice.clone()), music: Some(music.clone()), ..Default::default() });
    let r = work(&app, run, &voice, &music, nth).await;
    match r {
        Ok(made) => {
            crate::diag::log(format!("mashup: done, {}", made.path));
            change(run, |s| (s.phase, s.share, s.made) = (Phase::Idle, 1.0, Some(made)));
        }
        Err(e) if e == "cancelled" => {}
        Err(e) => {
            crate::diag::soft_fail("mashup", &e);
            change(run, |s| (s.phase, s.error) = (Phase::Idle, Some(e)));
        }
    }
}

fn current(run: u64) -> bool {
    RUN.load(Ordering::SeqCst) == run
}

async fn work(app: &Arc<App>, run: u64, voice: &Track, music: &Track, nth: usize) -> Result<Made, String> {
    if !separate::available() {
        return Err("This computer can't run it".into());
    }
    if voice.id == music.id {
        return Err("Pick two different songs".into());
    }
    if !separate::have_model() {
        change(run, |s| s.phase = Phase::Model);
        let watch = tokio::spawn(async move {
            while current(run) {
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                if let Some(p) = separate::status().downloading {
                    change(run, |s| s.share = p * 0.2);
                }
            }
        });
        let r = separate::download().await;
        watch.abort();
        r?;
        if !separate::have_model() {
            return Err("cancelled".into());
        }
    }
    let base = status().share;
    change(run, |s| s.phase = Phase::Audio);
    let mut bodies = vec![];
    for (i, t) in [voice, music].into_iter().enumerate() {
        let bytes = crate::export::audio_bytes(&app.ytm, &t.id).await.map_err(|e| {
            crate::diag::log(format!("mashup: {}: {e:#}", t.id));
            "Couldn't get the songs' audio".to_string()
        })?;
        if !current(run) {
            return Err("cancelled".into());
        }
        bodies.push(GrowingBody::from_complete(bytes));
        change(run, |s| s.share = base + 0.04 * (i + 1) as f32);
    }
    let base = base + 0.08;
    let art = [cover(app, voice).await, cover(app, music).await];
    let ids = [voice.id.clone(), music.id.clone()];
    let (v, m) = (voice.clone(), music.clone());
    tokio::task::spawn_blocking(move || {
        change(run, |s| s.phase = Phase::Voices);
        let stop = move || !current(run);
        let mut songs = vec![];
        // What is left of the bar, split between the three long parts.
        let each = (0.85 - base) / 2.0;
        for (i, (id, body)) in ids.iter().zip(bodies).enumerate() {
            let from = base + each * i as f32;
            let (rate, mix) = separate::decode_all(body.clone())?;
            let st = separate::split(id, body, &|| None, &stop, &|p| change(run, |s| s.share = from + each * p))?;
            if st.rate != rate {
                return Err("Couldn't read the song's audio".into());
            }
            let mut one = Vec::with_capacity(mix.len());
            for k in 0..st.len() {
                one.extend_from_slice(st.piece(k).unwrap_or(&[]));
            }
            one.resize(mix.len(), 0);
            songs.push(make::Song { rate, mix, voice: one });
        }
        change(run, |s| (s.phase, s.share) = (Phase::Mix, 0.85));
        let made = make::make(&songs[0], &songs[1], nth, &stop, &|p| change(run, |s| s.share = 0.85 + 0.11 * p))?;
        drop(songs);
        if stop() {
            return Err("cancelled".into());
        }
        let nth = nth % made.ways;
        let more = if nth > 0 { format!(" ({})", nth + 1) } else { String::new() };
        let track = Track {
            title: format!("{} × {}{more}", short(&v.title), short(&m.title)),
            artists: v.artists.iter().take(1).chain(m.artists.iter().take(1)).cloned().collect(),
            album: Some("Tarn mashups".into()),
            ..Default::default()
        };
        let path = dir().join(format!("{}.mp3", crate::export::sanitize(&track.title)));
        let say = |e: anyhow::Error| {
            crate::diag::log(format!("mashup: save: {e:#}"));
            "Couldn't save the mashup".to_string()
        };
        let mp3 = crate::export::encode(&made.left, &made.right, made.rate).map_err(say)?;
        let art = halves(&art);
        crate::export::write_song(&path, &mp3, &track, art).map_err(say)?;
        change(run, |s| s.share = 0.98);
        let track = crate::local_files::adopt(&path);
        Ok(Made { track, path: path.to_string_lossy().into(), nth, ways: made.ways, speed: made.speed, shift: made.fit.shift })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// A title without "(Official Video)" and the like.
fn short(t: &str) -> &str {
    let cut = t.find([' ', '('].as_slice()).and_then(|_| t.find(" (").or_else(|| t.find(" ["))).unwrap_or(t.len());
    let s = t[..cut].trim();
    if s.is_empty() {
        t
    } else {
        s
    }
}

pub(crate) async fn cover(app: &App, t: &Track) -> Option<Vec<u8>> {
    let mut t = t.clone();
    t.ensure_cover();
    let c = t.cover?;
    if crate::local_files::is_cover(&c) {
        return std::fs::read(crate::local_files::cover_path(&c)?).ok();
    }
    crate::export::cover_bytes(&app.http, &app.offline, &c).await
}

/// Both covers in one, cut along the diagonal.
fn halves(art: &[Option<Vec<u8>>; 2]) -> Option<Vec<u8>> {
    const S: u32 = 640;
    let open = |b: &Option<Vec<u8>>| {
        let img = image::load_from_memory(b.as_deref()?).ok()?;
        Some(img.resize_to_fill(S, S, image::imageops::FilterType::Triangle).to_rgb8())
    };
    let (a, b) = match (open(&art[0]), open(&art[1])) {
        (Some(a), Some(b)) => (a, b),
        (Some(a), None) | (None, Some(a)) => (a.clone(), a),
        _ => return None,
    };
    let img = image::RgbImage::from_fn(S, S, |x, y| {
        // Leaning a little, with a thin light line between them.
        let d = (x as f32 - S as f32 / 2.0) + (y as f32 - S as f32 / 2.0) * 0.35;
        match d {
            d if d < -3.0 => *a.get_pixel(x, y),
            d if d > 3.0 => *b.get_pixel(x, y),
            _ => image::Rgb([245, 242, 236]),
        }
    });
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90).encode_image(&img).ok()?;
    Some(out)
}

#[cfg(test)]
fn mash_files(voice: &std::path::Path, music: &std::path::Path, out: &std::path::Path, nth: usize) {
    let song = |p: &std::path::Path| {
        let body = GrowingBody::from_complete(std::fs::read(p).unwrap());
        let (rate, mix) = separate::decode_all(body.clone()).unwrap();
        let st = separate::split(&p.to_string_lossy(), body, &|| None, &|| false, &|_| {}).unwrap();
        let mut v: Vec<i16> = (0..st.len()).flat_map(|k| st.piece(k).unwrap().to_vec()).collect();
        v.resize(mix.len(), 0);
        make::Song { rate, mix, voice: v }
    };
    let made = make::make(&song(voice), &song(music), nth, &|| false, &|_| {}).unwrap();
    eprintln!("{:?} of {}: x{:.3}, {:+} st", made.fit.offset, made.ways, made.speed, made.fit.shift);
    std::fs::write(out, crate::export::encode(&made.left, &made.right, made.rate).unwrap()).unwrap();
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn titles_lose_what_is_in_brackets() {
        assert_eq!(short("Hello (Official Video) [4K]"), "Hello");
        assert_eq!(short("Hello [4K]"), "Hello");
        assert_eq!(short("Hello world"), "Hello world");
        assert_eq!(short("(I Can't Get No) Satisfaction"), "(I Can't Get No) Satisfaction");
    }

    #[test]
    fn covers_are_halved() {
        let one = |c: [u8; 3]| {
            let mut b = Vec::new();
            image::codecs::jpeg::JpegEncoder::new(&mut b).encode_image(&image::RgbImage::from_pixel(100, 60, image::Rgb(c))).unwrap();
            Some(b)
        };
        let img = image::load_from_memory(&halves(&[one([200, 0, 0]), one([0, 0, 200])]).unwrap()).unwrap().to_rgb8();
        let (l, r) = (img.get_pixel(20, 300), img.get_pixel(620, 300));
        assert!(l[0] > 150 && l[2] < 60 && r[2] > 150 && r[0] < 60);
        assert!(halves(&[None, None]).is_none());
    }

    /// `TARN_MASH=voice.mp3:music.mp3:out.mp3 TARN_VOICES=dir cargo test … -- --ignored --nocapture real_files`
    #[test]
    #[ignore = "needs songs and the model"]
    fn real_files() {
        separate::init(Path::new(&std::env::var("TARN_VOICES").unwrap()));
        let v = std::env::var("TARN_MASH").unwrap();
        let p: Vec<&str> = v.split(':').collect();
        let nth = p.get(3).and_then(|n| n.parse().ok()).unwrap_or(0);
        mash_files(Path::new(p[0]), Path::new(p[1]), Path::new(p[2]), nth);
    }
}
