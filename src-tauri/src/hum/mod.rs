//! "What song is this?": hum, whistle or sing into the microphone, and Tarn
//! finds it among the songs it knows the tune of. Tunes are learned from songs
//! already on this computer (played, downloaded, own files), in the background.
//! With words, and a Whisper model there for lyrics, what was sung is written
//! down too, to look for on YouTube. Nothing recorded is kept or sent.

pub mod tune;

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::decode::GrowingBody;
use crate::models::Track;
use crate::App;

const FILE: &str = "tunes.jsonl";
/// Songs kept.
const KEEP: usize = 6000;
/// The longest that is listened to, and how long a pause ends it.
const LISTEN: f64 = 15.0;
const PAUSE: f64 = 1.8;
/// Raised when tunes are read differently.
const V: u32 = 1;

#[derive(Serialize, Deserialize)]
struct Line {
    v: u32,
    t: Track,
    /// The notes, two hex digits each.
    n: String,
}

struct Book {
    path: PathBuf,
    songs: HashMap<String, (Track, Vec<u8>)>,
    /// Songs to learn, soonest first, and those that couldn't be.
    todo: VecDeque<Track>,
    failed: HashSet<String>,
}

static BOOK: OnceLock<Mutex<Book>> = OnceLock::new();

pub fn init(data_dir: &Path) {
    let _ = BOOK.set(Mutex::new(Book { path: data_dir.join(FILE), songs: HashMap::new(), todo: VecDeque::new(), failed: HashSet::new() }));
}

impl Book {
    fn load(&mut self) {
        let Ok(text) = std::fs::read_to_string(&self.path) else { return };
        let mut lines = 0;
        for l in text.lines() {
            lines += 1;
            if let Some(l) = serde_json::from_str::<Line>(l).ok().filter(|l| l.v == V) {
                if let Ok(n) = hex::decode(&l.n) {
                    self.songs.insert(l.t.id.clone(), (l.t, n));
                }
            }
        }
        if lines > self.songs.len() + 200 || lines > KEEP {
            let out: String = self.songs.values().take(KEEP).filter_map(|(t, n)| line(t, n)).collect();
            let tmp = self.path.with_extension("new");
            if std::fs::write(&tmp, out).is_ok() {
                let _ = std::fs::rename(&tmp, &self.path);
            }
        }
    }

    fn add(&mut self, t: Track, n: Vec<u8>) {
        if let Some(l) = line(&t, &n) {
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&self.path) {
                let _ = f.write_all(l.as_bytes());
            }
        }
        self.songs.insert(t.id.clone(), (t, n));
    }
}

fn line(t: &Track, n: &[u8]) -> Option<String> {
    serde_json::to_string(&Line { v: V, t: t.clone(), n: hex::encode(n) }).ok().map(|s| s + "\n")
}

/// How many songs it can recognize.
pub fn known() -> usize {
    BOOK.get().map_or(0, |b| b.lock().songs.len())
}

pub fn forget() {
    if let Some(b) = BOOK.get() {
        let mut b = b.lock();
        b.songs.clear();
        b.failed.clear();
        let _ = std::fs::remove_file(&b.path);
    }
}

/// Songs worth knowing; those whose audio is on this computer get learned.
pub fn learn(tracks: Vec<Track>) {
    if let Some(b) = BOOK.get() {
        b.lock().todo = tracks.into();
    }
}

/// Learns songs while Tarn runs, one at a time and with long rests.
pub fn follow(app: Arc<App>) {
    let _ = std::thread::Builder::new().name("tunes".into()).spawn(move || {
        let Some(book) = BOOK.get() else { return };
        let mut loaded = false;
        loop {
            std::thread::sleep(Duration::from_secs(3));
            if !app.settings.lock().hum_search {
                continue;
            }
            if !std::mem::replace(&mut loaded, true) {
                book.lock().load();
            }
            // What plays now goes first, once all of it is here.
            let now = app.player.snapshot().track.filter(|t| !t.is_episode);
            let next = {
                let mut b = book.lock();
                let fits = |b: &Book, t: &Track| {
                    !b.songs.contains_key(&t.id) && !b.failed.contains(&t.id) && !crate::spotify::is_spotify(&t.id) && app.ytm.cache.has_complete(&t.id)
                };
                match now.filter(|t| fits(&b, t)) {
                    Some(t) => Some(t),
                    None => loop {
                        match b.todo.pop_front() {
                            Some(t) if fits(&b, &t) => break Some(t),
                            Some(_) => {}
                            None => break None,
                        }
                    },
                }
            };
            let Some(t) = next else { continue };
            let start = Instant::now();
            let notes = app.ytm.cache.read_complete(&t.id).and_then(|b| read(&t.id, b));
            match notes {
                Some(n) => book.lock().add(t, n),
                None => {
                    book.lock().failed.insert(t.id);
                }
            }
            // Never more than about a fifth of one core.
            std::thread::sleep(start.elapsed() * 4);
        }
    });
}

/// The tune of a song file.
fn read(id: &str, bytes: Vec<u8>) -> Option<Vec<u8>> {
    let (rate, pcm) = crate::separate::decode_all(GrowingBody::from_complete(bytes)).ok()?;
    // Karaoke or a mashup had the voice taken out: nothing reads better.
    if let Some(st) = crate::separate::load(id).filter(|s| s.complete() && s.rate == rate) {
        let voice: Vec<f32> = (0..st.len()).flat_map(|i| st.piece(i).unwrap_or(&[]).chunks_exact(2).map(|f| (f[0] as f32 + f[1] as f32) / 65536.0).collect::<Vec<_>>()).collect();
        let n = tune::from_voice(rate, &voice);
        if n.iter().filter(|x| **x != tune::NONE).count() > n.len() / 6 {
            return Some(n);
        }
    }
    Some(tune::from_mix(rate, &pcm)).filter(|n| !n.is_empty())
}

// ---- listening ---------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    #[default]
    Idle,
    Listening,
    Thinking,
    Done,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Status {
    pub phase: Phase,
    /// 0..=1, for the microphone's ring.
    pub level: f32,
    pub secs: f64,
    /// The last notes heard (None: a rest), newest last.
    pub notes: Vec<Option<f32>>,
    pub found: Vec<Found>,
    /// The first one stands out.
    pub sure: bool,
    /// What was sung, when there were words.
    pub words: Option<String>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Found {
    pub track: Track,
    pub score: f32,
    /// Seconds into the song.
    pub at: f32,
}

type Emit = Box<dyn Fn(Status) + Send + Sync>;
static EMIT: OnceLock<Emit> = OnceLock::new();
static RUN: AtomicU64 = AtomicU64::new(0);
/// Asked to stop listening and look for it now.
static ENOUGH: AtomicBool = AtomicBool::new(false);

pub fn set_emit(e: impl Fn(Status) + Send + Sync + 'static) {
    let _ = EMIT.set(Box::new(e));
}

pub fn cancel() {
    RUN.fetch_add(1, Ordering::SeqCst);
}

pub fn enough() {
    ENOUGH.store(true, Ordering::SeqCst);
}

/// Listen to the microphone, then look. Everything comes through [`set_emit`].
pub fn start(mic: Option<String>) {
    let run = RUN.fetch_add(1, Ordering::SeqCst) + 1;
    ENOUGH.store(false, Ordering::SeqCst);
    let _ = std::thread::Builder::new().name("hum".into()).spawn(move || {
        let live = || RUN.load(Ordering::SeqCst) == run;
        let say = |s: Status| {
            if live() {
                if let Some(e) = EMIT.get() {
                    e(s);
                }
            }
        };
        say(Status { phase: Phase::Listening, ..Default::default() });
        let (rate, pcm) = match hear(mic.as_deref(), &live, &say) {
            Ok(x) => x,
            Err(e) => return say(Status { phase: Phase::Done, error: Some(e), ..Default::default() }),
        };
        if !live() {
            return;
        }
        say(Status { phase: Phase::Thinking, ..Default::default() });
        let (found, sure) = find(rate, &pcm);
        // Sure of it: no need to wait for the words.
        if sure {
            say(Status { phase: Phase::Done, found: found.clone(), sure, ..Default::default() });
        }
        // Known words find any song, not only those learned.
        let words = words(rate, &pcm, &live);
        let error = (found.is_empty() && words.is_none()).then(|| "Couldn't make out a tune. Try again, a little louder and longer".to_string());
        say(Status { phase: Phase::Done, found, sure, words, error, ..Default::default() });
    });
}

fn hear(mic: Option<&str>, live: &dyn Fn() -> bool, say: &dyn Fn(Status)) -> Result<(u32, Vec<f32>), String> {
    let mic = crate::sing::open(mic)?;
    let mut pcm: Vec<f32> = vec![];
    let mut notes: VecDeque<Option<f32>> = VecDeque::new();
    let (mut sung, mut rest) = (0.0, 0.0);
    let mut top = 0.004f32;
    let mut done = 0;
    let piece = (mic.rate as f64 * 0.08) as usize;
    while live() && !ENOUGH.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(40));
        if mic.broken.load(Ordering::Relaxed) {
            return Err("The microphone went away".into());
        }
        pcm.extend(mic.buf.lock().drain(..));
        let mut level = 0f32;
        let before = notes.len();
        while done + piece <= pcm.len() {
            let x = &pcm[done..done + piece];
            let loud = (x.iter().map(|v| v * v).sum::<f32>() / piece as f32).sqrt();
            top = top.max(loud);
            level = level.max(loud);
            let n = if loud > (top * 0.12).max(0.002) { crate::sing::note(&crate::whisper::resample(x, mic.rate, 16000)) } else { None };
            notes.push_back(n);
            match n {
                Some(_) => (sung, rest) = (sung + 0.08, 0.0),
                None => rest += 0.08,
            }
            done += piece;
        }
        if notes.len() == before {
            continue;
        }
        while notes.len() > 90 {
            notes.pop_front();
        }
        let secs = pcm.len() as f64 / mic.rate as f64;
        say(Status { phase: Phase::Listening, level: (level * 7.0).min(1.0), secs, notes: notes.iter().copied().collect(), ..Default::default() });
        if secs >= LISTEN || (sung > 5.0 && rest > PAUSE) || (sung < 0.5 && secs > 9.0) {
            break;
        }
    }
    Ok((mic.rate, pcm))
}

/// The best songs, and whether the first one stands out.
fn find(rate: u32, pcm: &[f32]) -> (Vec<Found>, bool) {
    let q = tune::from_voice(rate, pcm);
    if !tune::enough(&q) {
        return (vec![], false);
    }
    let songs: Vec<(Track, Vec<u8>)> = BOOK.get().map(|b| b.lock().songs.values().cloned().collect()).unwrap_or_default();
    let rows: Vec<&[u8]> = songs.iter().map(|s| &s.1[..]).collect();
    let hits = tune::find(&q, &rows);
    let sure = tune::sure(&hits);
    let found = hits.iter().take(if sure { 3 } else { 5 }).filter(|h| h.score > 0.3).map(|h| Found { track: songs[h.song].0.clone(), score: h.score, at: h.at }).collect();
    (found, sure)
}

fn words(rate: u32, pcm: &[f32], live: &dyn Fn() -> bool) -> Option<String> {
    let (model, id) = crate::whisper::installed()?;
    let x = crate::whisper::resample(pcm, rate, 16000);
    let ask = crate::ears::Ask { model, id, aligning: false, gpu: crate::ears::gpu().is_some(), guide: vec![] };
    let stop = Arc::new(AtomicBool::new(false));
    if !live() {
        return None;
    }
    let segs = crate::ears::listen(ask, &x, &stop, Arc::new(|_| {})).ok()?;
    let text = crate::whisper::clean_segments(segs).iter().map(|s| s.text.trim().to_string()).collect::<Vec<_>>().join(" ");
    worded(&text)
}

/// Text that is more than "la la la".
fn worded(text: &str) -> Option<String> {
    let w: Vec<String> = text.split_whitespace().map(crate::whisper::norm).filter(|w| w.chars().count() > 1).collect();
    let kinds: HashSet<&String> = w.iter().collect();
    let hum = |w: &str| ["la", "na", "da", "du", "ta", "ooh", "oh", "ah", "hmm", "hm", "mm", "mmm", "uh", "yeah", "hey", "pa", "ba", "doo", "music", "muzica"].contains(&w);
    (kinds.iter().filter(|w| !hum(w)).count() >= 4).then(|| text.split_whitespace().take(24).collect::<Vec<_>>().join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_worth_looking_for() {
        assert!(worded("la la la na na oh oh yeah").is_none());
        assert!(worded("[Muzică]").is_none());
        assert_eq!(worded("Hello from the other side").as_deref(), Some("Hello from the other side"));
    }

    #[test]
    fn remembers_tunes() {
        let dir = std::env::temp_dir().join(format!("tarn-tunes-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let new = || Book { path: dir.join(FILE), songs: HashMap::new(), todo: VecDeque::new(), failed: HashSet::new() };
        let _ = std::fs::remove_file(dir.join(FILE));
        let mut b = new();
        for i in 0..3u8 {
            b.add(Track { id: format!("s{i}"), title: "T".into(), ..Default::default() }, vec![i, 255, 7]);
        }
        let mut c = new();
        c.load();
        assert_eq!(c.songs.len(), 3);
        assert_eq!(c.songs["s2"].1, [2, 255, 7]);
        let _ = std::fs::remove_dir_all(dir);
    }
}
