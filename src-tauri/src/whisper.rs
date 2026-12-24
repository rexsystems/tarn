//! Lyrics made on this computer with Whisper (whisper.cpp) when YouTube Music
//! and LRCLIB have nothing synced for a song.
//!
//! - No lyrics at all: the song is transcribed and each phrase becomes a timed
//!   line.
//! - Plain (unsynced) lyrics: the song is transcribed and the known lines are
//!   matched to the words Whisper heard, so the real text gets timings.
//!
//! The model (a ggml file from the whisper.cpp project) is downloaded once on
//! first use into `<data dir>/whisper/models`; results are kept per video id in
//! `<data dir>/whisper/lyrics`, so a song is only ever processed once.
//!
//! The engine runs in a process of its own (see `ears`), on the graphics card
//! when there is one. It is built only with the `whisper` feature (desktop GPUI app) and
//! not on Windows ARM64 (ggml needs clang there); elsewhere `available()` is
//! false and the commands answer with an error.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::models::{LyricLine, Lyrics};

/// Of the saved lyrics. Older ones still show.
const VERSION: u32 = 2;
/// Longer than this is a mix or a podcast, not a song.
const MAX_SECS: f64 = 20.0 * 60.0;
/// Lines longer than this (characters) are split at a word.
const MAX_LINE: usize = 44;
const MODEL_BASE: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main";

pub struct ModelSpec {
    pub id: &'static str,
    pub file: &'static str,
    /// Download size, MB (shown before downloading).
    pub mb: u32,
    /// The slower file earlier versions got. Still used where it is there.
    pub old: &'static str,
}

/// Multilingual models, smallest first. "balanced" is the default.
pub const MODELS: [ModelSpec; 3] = [
    ModelSpec { id: "fast", file: "ggml-base-q8_0.bin", mb: 82, old: "ggml-base-q5_1.bin" },
    ModelSpec { id: "balanced", file: "ggml-small-q8_0.bin", mb: 264, old: "ggml-small-q5_1.bin" },
    ModelSpec { id: "best", file: "ggml-large-v3-turbo-q5_0.bin", mb: 547, old: "" },
];

/// "auto" is the largest model where a graphics card makes it quick, and the
/// middle one elsewhere.
pub fn pick(id: &str) -> &str {
    match id {
        "auto" | "" => {
            if crate::ears::gpu().is_some() {
                "best"
            } else {
                "balanced"
            }
        }
        x => x,
    }
}

pub fn spec(id: &str) -> &'static ModelSpec {
    MODELS.iter().find(|m| m.id == id).unwrap_or(&MODELS[1])
}

/// True when this build can run Whisper on this computer.
pub fn available() -> bool {
    cfg!(tarn_whisper) && cpu_ok()
}

/// ggml is built for AVX2 + FMA + F16C on x86 (.cargo/config.toml): an older
/// processor would crash on the first instruction it doesn't know.
fn cpu_ok() -> bool {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        std::arch::is_x86_feature_detected!("avx2")
            && std::arch::is_x86_feature_detected!("fma")
            && std::arch::is_x86_feature_detected!("f16c")
    }
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    {
        true
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct ModelInfo {
    pub id: String,
    pub mb: u32,
    pub downloaded: bool,
}

/// The one generation that runs at a time.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct Job {
    /// Video id.
    pub id: String,
    pub model: String,
    /// "model" (downloading it) | "audio" (getting the song) | "listen"
    /// (transcribing) | "done" | "error" | "cancelled"
    pub phase: String,
    /// 0..=1 within the phase (model download and listening).
    pub progress: f32,
    /// Timing known lyrics rather than writing new ones.
    #[serde(default)]
    pub align: bool,
    pub error: Option<String>,
    /// What has been heard so far, so it can be read while the rest is made.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<LyricLine>,
}

impl Job {
    pub fn running(&self) -> bool {
        matches!(self.phase.as_str(), "model" | "audio" | "listen")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct Status {
    pub available: bool,
    pub models: Vec<ModelInfo>,
    pub job: Option<Job>,
    /// Songs with Whisper lyrics kept on disk.
    #[serde(default)]
    pub cached: usize,
    /// The graphics card it runs on.
    #[serde(default)]
    pub gpu: Option<String>,
    /// What "auto" comes to on this computer.
    #[serde(default)]
    pub auto: String,
}

struct Gen {
    dir: PathBuf,
    job: Mutex<Option<Job>>,
    cancel: Mutex<Arc<AtomicBool>>,
    token: AtomicU64,
}

static GEN: OnceLock<Gen> = OnceLock::new();

pub fn init(data_dir: &Path) {
    let dir = data_dir.join("whisper");
    let _ = std::fs::create_dir_all(dir.join("models"));
    let _ = std::fs::create_dir_all(dir.join("lyrics"));
    let _ = GEN.set(Gen {
        dir,
        job: Mutex::new(None),
        cancel: Mutex::new(Arc::new(AtomicBool::new(false))),
        token: AtomicU64::new(0),
    });
}

fn gen() -> Option<&'static Gen> {
    GEN.get()
}

fn model_path(g: &Gen, m: &ModelSpec) -> PathBuf {
    let dir = g.dir.join("models");
    let (new, old) = (dir.join(m.file), dir.join(m.old));
    if !m.old.is_empty() && !new.is_file() && old.is_file() {
        old
    } else {
        new
    }
}

fn lyrics_path(g: &Gen, id: &str) -> PathBuf {
    let safe: String = id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
    g.dir.join("lyrics").join(format!("{safe}.json"))
}

/// The best model that is already here, for a few seconds of singing.
#[cfg(feature = "native")]
pub(crate) fn installed() -> Option<(PathBuf, String)> {
    let g = gen().filter(|_| available())?;
    MODELS.iter().rev().map(|m| (model_path(g, m), m.id.to_string())).find(|(p, _)| p.is_file())
}

pub fn any_model() -> bool {
    gen().is_some_and(|g| MODELS.iter().any(|m| model_path(g, m).is_file()))
}

pub fn status() -> Status {
    let Some(g) = gen() else { return Status::default() };
    let models = MODELS
        .iter()
        .map(|m| ModelInfo { id: m.id.into(), mb: m.mb, downloaded: model_path(g, m).is_file() })
        .collect();
    let cached = std::fs::read_dir(g.dir.join("lyrics")).map(|d| d.flatten().count()).unwrap_or(0);
    let auto = if available() { pick("auto") } else { "balanced" }.to_string();
    let gpu = available().then(crate::ears::gpu).flatten();
    Status { available: available(), models, job: g.job.lock().clone(), cached, gpu, auto }
}

#[derive(Serialize, Deserialize)]
struct Saved {
    v: u32,
    lyrics: Lyrics,
}

/// Whisper lyrics made earlier for this video, if any.
pub fn cached(id: &str) -> Option<Lyrics> {
    let g = gen()?;
    let s: Saved = serde_json::from_slice(&std::fs::read(lyrics_path(g, id)).ok()?).ok()?;
    (s.v <= VERSION && !s.lyrics.lines.is_empty()).then_some(s.lyrics)
}

fn save(id: &str, l: &Lyrics) {
    if let Some(g) = gen() {
        let s = Saved { v: VERSION, lyrics: l.clone() };
        if let Ok(b) = serde_json::to_vec(&s) {
            let _ = std::fs::write(lyrics_path(g, id), b);
        }
    }
}

/// Drop the Whisper lyrics of one song.
pub fn forget(id: &str) {
    if let Some(g) = gen() {
        let _ = std::fs::remove_file(lyrics_path(g, id));
    }
}

/// Drop every song's Whisper lyrics.
pub fn clear_cache() {
    if let Some(g) = gen() {
        if let Ok(d) = std::fs::read_dir(g.dir.join("lyrics")) {
            for e in d.flatten() {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

pub fn delete_model(id: &str) {
    if let Some(g) = gen() {
        let m = spec(id);
        let busy = g.job.lock().as_ref().is_some_and(|j| j.running() && j.model == m.id);
        if !busy {
            let path = model_path(g, m);
            let _ = std::fs::remove_file(path.with_extension("part"));
            let _ = std::fs::remove_file(path);
        }
    }
}

pub fn cancel() {
    if let Some(g) = gen() {
        g.cancel.lock().store(true, Ordering::Relaxed);
    }
}

pub type Emit = Arc<dyn Fn(&Status) + Send + Sync>;

/// Updates the job of run `token` (ignored once another run replaced it) and
/// tells the UI, at most once per percent of progress.
struct Reporter {
    token: u64,
    emit: Emit,
    last: Mutex<(String, f32)>,
}

impl Reporter {
    /// One more phrase was heard.
    fn line(&self, text: &str, ms: u32) {
        let Some(g) = gen() else { return };
        if g.token.load(Ordering::SeqCst) != self.token {
            return;
        }
        {
            let mut j = g.job.lock();
            let Some(j) = j.as_mut() else { return };
            if j.lines.last().is_some_and(|l| l.text == text) {
                return;
            }
            j.lines.push(LyricLine { text: text.into(), start_ms: Some(ms), words: Vec::new() });
        }
        (self.emit)(&status());
    }

    fn set(&self, phase: &str, progress: f32, error: Option<String>) {
        let Some(g) = gen() else { return };
        {
            let mut last = self.last.lock();
            if last.0 == phase && (progress - last.1).abs() < 0.01 && error.is_none() {
                return;
            }
            *last = (phase.to_string(), progress);
        }
        if g.token.load(Ordering::SeqCst) != self.token {
            return;
        }
        {
            let mut j = g.job.lock();
            let Some(j) = j.as_mut() else { return };
            j.phase = phase.into();
            j.progress = progress.clamp(0., 1.);
            j.error = error;
        }
        (self.emit)(&status());
    }
}

/// Start making lyrics for `id` in the background. `plain` are known
/// unsynced lyrics to time, if any. Replaces a run for another song.
pub fn start(
    ytm: Arc<crate::ytm::Ytm>,
    id: String,
    model: String,
    plain: Option<Lyrics>,
    duration: Option<f64>,
    emit: Emit,
) -> Result<(), String> {
    let g = gen().ok_or("Whisper isn't ready")?;
    if !available() {
        return Err("Whisper lyrics aren't available on this device".into());
    }
    if duration.is_some_and(|d| d > MAX_SECS) {
        return Err("This is too long for Whisper lyrics".into());
    }
    {
        let j = g.job.lock();
        if j.as_ref().is_some_and(|j| j.running() && j.id == id) {
            return Ok(());
        }
    }
    let model = spec(pick(&model)).id.to_string();
    let flag = Arc::new(AtomicBool::new(false));
    {
        let mut c = g.cancel.lock();
        c.store(true, Ordering::Relaxed);
        *c = flag.clone();
    }
    let token = g.token.fetch_add(1, Ordering::SeqCst) + 1;
    let plain = plain.filter(|l| !l.synced && l.lines.iter().any(|x| !x.text.trim().is_empty()));
    *g.job.lock() = Some(Job {
        id: id.clone(),
        model: model.clone(),
        phase: "audio".into(),
        progress: 0.,
        align: plain.is_some(),
        error: None,
        lines: Vec::new(),
    });
    let rep = Arc::new(Reporter { token, emit: emit.clone(), last: Mutex::new((String::new(), -1.)) });
    emit(&status());
    tauri::async_runtime::spawn(async move {
        let r = run(&ytm, &id, &model, plain, &flag, &rep).await;
        match r {
            Ok(l) => {
                save(&id, &l);
                crate::diag::log(format!("whisper: {id} {} lines ({model})", l.lines.len()));
                rep.set("done", 1., None);
            }
            Err(_) if flag.load(Ordering::Relaxed) => rep.set("cancelled", 0., None),
            Err(e) => {
                crate::diag::soft_fail("whisper", format!("{id}: {e}"));
                rep.set("error", 0., Some(e));
            }
        }
    });
    Ok(())
}

async fn run(
    ytm: &Arc<crate::ytm::Ytm>,
    id: &str,
    model: &str,
    plain: Option<Lyrics>,
    cancel: &Arc<AtomicBool>,
    rep: &Arc<Reporter>,
) -> Result<Lyrics, String> {
    let g = gen().ok_or("Whisper isn't ready")?;
    let m = spec(model);
    let path = model_path(g, m);
    if !path.is_file() {
        rep.set("model", 0., None);
        download_model(m, &path, cancel, rep).await?;
    }
    rep.set("audio", 0., None);
    let bytes = song_audio(ytm, id).await?;
    if cancel.load(Ordering::Relaxed) {
        return Err("cancelled".into());
    }
    rep.set("listen", 0., None);
    let (cancel, rep, model) = (cancel.clone(), rep.clone(), m.id);
    tauri::async_runtime::spawn_blocking(move || -> Result<Lyrics, String> {
        let pcm = decode_16k(bytes)?;
        if pcm.len() as f64 / 16000. > MAX_SECS {
            return Err("This is too long for Whisper lyrics".into());
        }
        make(&path, model, &pcm, plain, &cancel, &rep)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The song's audio in, lyrics out.
fn make(path: &Path, model: &str, pcm: &[f32], plain: Option<Lyrics>, cancel: &Arc<AtomicBool>, rep: &Arc<Reporter>) -> Result<Lyrics, String> {
    let texts: Vec<String> = plain.iter().flat_map(|p| p.lines.iter().map(|l| l.text.clone())).collect();
    let ask = crate::ears::Ask { model: path.to_path_buf(), id: model.into(), aligning: plain.is_some(), gpu: crate::ears::gpu().is_some(), guide: Vec::new() };
    let live = plain.is_none();
    let listen = |ask: crate::ears::Ask| {
        let rep = rep.clone();
        crate::ears::listen(
            ask,
            pcm,
            cancel,
            Arc::new(move |s| match s {
                crate::ears::Say::Progress(p) => rep.set("listen", p, None),
                crate::ears::Say::Line(text, a, b) if live => {
                    let seg = Seg { text, t0: a, t1: b, words: Vec::new(), no_speech: 0. };
                    if let Some(x) = clean_segments(vec![seg]).first() {
                        rep.line(&tidy(&x.text), a);
                    }
                }
                _ => {}
            }),
        )
        .map(clean_segments)
    };
    match plain {
        Some(p) => {
            let words = |segs: &[Seg]| segs.iter().flat_map(|s| s.words.iter().cloned()).collect::<Vec<Word>>();
            let mut best = align(&texts, &words(&listen(ask.clone())?));
            // Hard to make out (metal, thick accents): listen again with the
            // lyrics in hand.
            if best.as_ref().is_none_or(|a| a.share < 0.5) {
                let guide = texts.iter().flat_map(|l| l.split_whitespace()).map(str::to_string).collect();
                let again = align(&texts, &words(&listen(crate::ears::Ask { guide, ..ask })?));
                if again.as_ref().map(|a| a.share) > best.as_ref().map(|a| a.share) {
                    best = again;
                }
            }
            let a = best.ok_or("Whisper couldn't follow the vocals in this song")?;
            let drafts = texts.into_iter().zip(a.lines).filter(|(t, _)| !t.trim().is_empty()).map(|(text, l)| Draft { text, start: l.start, words: l.words }).collect();
            Ok(Lyrics { source: p.source, lines: finish(drafts), synced: true, generated: Some("whisper-sync".into()) })
        }
        None => {
            let lines = finish(to_lines(&listen(ask)?));
            if lines.len() < 2 {
                return Err("Whisper didn't hear any words in this song".into());
            }
            Ok(Lyrics { source: None, lines, synced: true, generated: Some("whisper".into()) })
        }
    }
}

/// For `examples/lyrics_check.rs`: one song both ways, outside the app.
pub struct Check {
    pub secs: f64,
    pub written: Lyrics,
    pub write_took: f64,
    pub timed: Lyrics,
    pub time_took: f64,
}

pub fn check(model: &Path, id: &str, bytes: Vec<u8>, lines: Vec<String>, write: bool) -> Result<Check, String> {
    let pcm = decode_16k(bytes)?;
    let rep = Arc::new(Reporter { token: 0, emit: Arc::new(|_| {}), last: Mutex::new((String::new(), 0.)) });
    let cancel = Arc::new(AtomicBool::new(false));
    let t = std::time::Instant::now();
    let written = if write { make(model, id, &pcm, None, &cancel, &rep)? } else { Lyrics::default() };
    let write_took = t.elapsed().as_secs_f64();
    let known = Lyrics { lines: lines.iter().map(|l| LyricLine { text: l.clone(), ..Default::default() }).collect(), ..Default::default() };
    let t = std::time::Instant::now();
    let timed = make(model, id, &pcm, Some(known), &cancel, &rep)?;
    let time_took = t.elapsed().as_secs_f64();
    Ok(Check { secs: pcm.len() as f64 / 16000., written, write_took, timed, time_took })
}

/// The song's audio: from the cache, else downloaded (and cached for playing).
async fn song_audio(ytm: &Arc<crate::ytm::Ytm>, id: &str) -> Result<Vec<u8>, String> {
    if let Some(b) = ytm.cache.read_complete(id) {
        return Ok(b);
    }
    ytm.prefetch(id).await;
    if let Some(b) = ytm.cache.read_complete(id) {
        return Ok(b);
    }
    let stream = ytm.stream(id).await.map_err(|e| e.to_string())?;
    let body = ytm.fetch_audio(&stream).await.map_err(|e| e.to_string())?;
    Ok(body.as_ref().clone())
}

async fn download_model(m: &ModelSpec, path: &Path, cancel: &AtomicBool, rep: &Reporter) -> Result<(), String> {
    let url = format!("{MODEL_BASE}/{}", m.file);
    fetch_file(&url, path, m.mb as u64 * 1_000_000, cancel, &|p| rep.set("model", p, None)).await?;
    // ggml files start with the magic 0x67676d6c ("lmgg" on disk).
    let mut head = [0u8; 4];
    let ok = std::fs::File::open(path).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head)).is_ok() && &head == b"lmgg";
    if !ok {
        let _ = std::fs::remove_file(path);
        return Err("The downloaded Whisper model is damaged".into());
    }
    Ok(())
}

/// What one request of a download came to.
enum Got {
    Done,
    /// Worth another go (dropped connection, stall, short body, 5xx).
    Retry(String),
    Fail(String),
}

/// Download `url` to `path` through `path.part`, picking up where a dropped
/// connection (or an earlier run) left off. `guess` sizes the progress bar
/// until the server says how big the file is.
pub(crate) async fn fetch_file(url: &str, path: &Path, guess: u64, cancel: &AtomicBool, progress: &(dyn Fn(f32) + Sync)) -> Result<(), String> {
    let http = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(20))
        .user_agent(concat!("tarn/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.to_string())?;
    let part = path.with_extension("part");
    let mut total: Option<u64> = None;
    let mut fails = 0u32;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        let have = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        if total == Some(have) {
            break;
        }
        match fetch_once(&http, url, &part, have, &mut total, guess, cancel, progress).await {
            Got::Done => {
                let have = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
                if total.is_none_or(|t| t == have) {
                    break;
                }
                fails += 1;
                if fails >= 6 {
                    return Err("The model download was incomplete".into());
                }
            }
            Got::Retry(e) => {
                fails += 1;
                if fails >= 6 {
                    return Err(e);
                }
                tokio::time::sleep(std::time::Duration::from_secs(fails as u64)).await;
            }
            Got::Fail(e) => return Err(e),
        }
    }
    std::fs::rename(&part, path).map_err(|e| e.to_string())
}

#[allow(clippy::too_many_arguments)]
async fn fetch_once(
    http: &reqwest::Client,
    url: &str,
    part: &Path,
    have: u64,
    total: &mut Option<u64>,
    guess: u64,
    cancel: &AtomicBool,
    progress: &(dyn Fn(f32) + Sync),
) -> Got {
    use std::io::Write;
    let mut req = http.get(url);
    if have > 0 {
        req = req.header(reqwest::header::RANGE, format!("bytes={have}-"));
    }
    let mut resp = match req.send().await {
        Ok(r) => r,
        Err(e) => return Got::Retry(format!("Couldn't download the model ({e})")),
    };
    let st = resp.status();
    if st == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
        // The part file doesn't fit what the server has: start over.
        let _ = std::fs::remove_file(part);
        return Got::Retry("The model download was incomplete".into());
    }
    if st.is_server_error() || st == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Got::Retry(format!("Couldn't download the model ({st})"));
    }
    if !st.is_success() {
        return Got::Fail(format!("Couldn't download the model ({st})"));
    }
    // Read the size before the body: reqwest's content_length() is what is
    // left to read, so it says 0 once the body is in.
    let len = resp.content_length();
    let resumed = st == reqwest::StatusCode::PARTIAL_CONTENT;
    let start = if resumed {
        // "bytes 1000-1999/2000"
        let cr = resp.headers().get(reqwest::header::CONTENT_RANGE).and_then(|v| v.to_str().ok()).unwrap_or("");
        let from = cr.strip_prefix("bytes ").and_then(|r| r.split('-').next()).and_then(|n| n.trim().parse::<u64>().ok());
        if from != Some(have) {
            let _ = std::fs::remove_file(part);
            return Got::Retry("The model download was incomplete".into());
        }
        if let Some(t) = cr.rsplit('/').next().and_then(|n| n.trim().parse::<u64>().ok()) {
            *total = Some(t);
        } else if let Some(l) = len {
            *total = Some(have + l);
        }
        have
    } else {
        *total = len;
        0
    };
    let f = if resumed { std::fs::OpenOptions::new().append(true).open(part) } else { std::fs::File::create(part) };
    let mut f = match f {
        Ok(f) => f,
        Err(e) => return Got::Fail(e.to_string()),
    };
    let size = total.unwrap_or(guess).max(1);
    let mut at = start;
    progress(at as f32 / size as f32);
    loop {
        if cancel.load(Ordering::Relaxed) {
            // Keep the part file: Try again picks up from here.
            return Got::Fail("cancelled".into());
        }
        let chunk = match tokio::time::timeout(std::time::Duration::from_secs(45), resp.chunk()).await {
            Ok(Ok(Some(c))) => c,
            Ok(Ok(None)) => break,
            Ok(Err(e)) => return Got::Retry(format!("Couldn't download the model ({e})")),
            Err(_) => return Got::Retry("The model download stalled".into()),
        };
        crate::netstats::add(crate::netstats::Kind::Other, chunk.len());
        if let Err(e) = f.write_all(&chunk) {
            return Got::Fail(e.to_string());
        }
        at += chunk.len() as u64;
        progress((at as f32 / size as f32).min(1.));
    }
    if let Err(e) = f.flush() {
        return Got::Fail(e.to_string());
    }
    Got::Done
}

// ---- audio -------------------------------------------------------------------------

/// Decode a whole song to 16 kHz mono floats (what Whisper takes).
fn decode_16k(bytes: Vec<u8>) -> Result<Vec<f32>, String> {
    use rodio::Source;
    let mut src = crate::decode::open(crate::decode::GrowingBody::from_complete(bytes), 0.0).map_err(|e| e.to_string())?;
    let sr = src.sample_rate().max(1);
    let ch = src.channels().max(1) as usize;
    let mut f = vec![0i16; ch];
    let mut mono = Vec::new();
    while let crate::transition::FrameRes::Ok = crate::mix::pull_raw(&mut src, &mut f) {
        let s: i32 = f.iter().map(|&v| v as i32).sum();
        mono.push(s as f32 / (ch as f32 * 32768.));
    }
    if mono.len() < sr as usize {
        return Err("Couldn't read the song's audio".into());
    }
    Ok(resample(&mono, sr, 16000))
}

/// Band-limited resampling (windowed sinc, polyphase table).
pub fn resample(x: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || x.is_empty() {
        return x.to_vec();
    }
    const PHASES: usize = 256;
    const ZC: f64 = 12.; // zero crossings each side
    let ratio = from as f64 / to as f64;
    // Cutoff just under the lower Nyquist, in input samples.
    let fc = 0.95 / ratio.max(1.);
    let half = (ZC / fc).ceil() as isize;
    let taps = (2 * half + 1) as usize;
    let mut table = vec![0f32; PHASES * taps];
    for p in 0..PHASES {
        let frac = p as f64 / PHASES as f64;
        let mut sum = 0.;
        for k in 0..taps {
            let t = (k as isize - half) as f64 - frac;
            let sinc = if t.abs() < 1e-9 { 1. } else { (std::f64::consts::PI * fc * t).sin() / (std::f64::consts::PI * fc * t) };
            let w = t / (half as f64 + 1.);
            let win = if w.abs() >= 1. { 0. } else { 0.42 + 0.5 * (std::f64::consts::PI * w).cos() + 0.08 * (2. * std::f64::consts::PI * w).cos() };
            let v = fc * sinc * win;
            table[p * taps + k] = v as f32;
            sum += v;
        }
        // Unity gain at DC for every phase.
        for k in 0..taps {
            table[p * taps + k] /= sum as f32;
        }
    }
    let n_out = ((x.len() as f64) / ratio).floor() as usize;
    let mut out = Vec::with_capacity(n_out);
    for n in 0..n_out {
        let pos = n as f64 * ratio;
        let i = pos.floor() as isize;
        let p = (((pos - i as f64) * PHASES as f64) as usize).min(PHASES - 1);
        let row = &table[p * taps..(p + 1) * taps];
        let mut acc = 0f32;
        for (k, h) in row.iter().enumerate() {
            let j = i + k as isize - half;
            if j >= 0 && (j as usize) < x.len() {
                acc += x[j as usize] * h;
            }
        }
        out.push(acc);
    }
    out
}

// ---- text --------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Word {
    pub text: String,
    /// Start, ms.
    pub t: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Seg {
    pub text: String,
    pub t0: u32,
    pub t1: u32,
    pub words: Vec<Word>,
    pub no_speech: f32,
}

/// Lowercase, accents and punctuation off ("Ce-ți" -> "ceti").
pub fn norm(w: &str) -> String {
    let mut out = String::new();
    for c in w.chars().flat_map(|c| c.to_lowercase()) {
        let c = match c {
            'ă' | 'â' | 'á' | 'à' | 'ä' | 'ã' | 'å' => 'a',
            'î' | 'í' | 'ì' | 'ï' => 'i',
            'ș' | 'ş' | 'ś' | 'š' => 's',
            'ț' | 'ţ' => 't',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ø' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' | 'ć' | 'č' => 'c',
            'ñ' | 'ń' => 'n',
            'ž' | 'ź' | 'ż' => 'z',
            'ł' => 'l',
            c => c,
        };
        if c.is_alphanumeric() {
            out.push(c);
        }
    }
    out
}

/// Bracketed notes Whisper writes for sounds ("[Music]", "(upbeat music)").
fn strip_notes(s: &str) -> String {
    const SOUNDS: [&str; 12] = [
        "music", "instrumental", "applause", "laugh", "sing", "vocaliz", "humming", "upbeat", "muzic", "cheer", "silence", "inaudible",
    ];
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find(['[', '(', '*']) {
        let close = match rest.as_bytes()[i] {
            b'[' => ']',
            b'(' => ')',
            _ => '*',
        };
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find(close) {
            Some(j) => {
                let inner = after[..j].to_lowercase();
                // Square brackets and *stars* are always notes; parentheses
                // only when they name a sound (backing vocals stay).
                if close == ')' && !SOUNDS.iter().any(|w| inner.contains(w)) {
                    out.push_str(&rest[i..i + 1 + j + 1]);
                }
                rest = &after[j + 1..];
            }
            None => {
                out.push_str(&rest[i..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out.replace(['♪', '♫', '♬', '♩'], " ").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Captions-site credits Whisper learned from subtitles and writes over
/// music it can't make out.
fn is_credit(s: &str) -> bool {
    const BAD: [&str; 10] = [
        "for watching", "subscribe", "subtitles", "subtitrare", "subtitrari", "amara.org", "vizionare", "untertitel", "sous-titr", "transcribed by",
    ];
    let l = s.to_lowercase();
    BAD.iter().any(|b| l.contains(b)) || l.contains("www.") || l.contains(".com")
}

/// Four words or more within 30 ms: nobody sang those, Whisper filled a part
/// without singing with something it knows (or was told).
fn drop_piled(words: Vec<Word>) -> Vec<Word> {
    let t: Vec<u32> = words.iter().map(|w| w.t).collect();
    let piled = |i: usize| t[i.saturating_sub(6)..(i + 7).min(t.len())].iter().filter(|x| x.abs_diff(t[i]) < 30).count() >= 4;
    let keep: Vec<bool> = (0..t.len()).map(|i| !piled(i)).collect();
    words.into_iter().zip(keep).filter(|(_, k)| *k).map(|(w, _)| w).collect()
}

/// Drop notes, credits, near-silent segments and repeat loops.
pub fn clean_segments(segs: Vec<Seg>) -> Vec<Seg> {
    let mut out: Vec<Seg> = Vec::new();
    for mut s in segs {
        let text = strip_notes(&s.text);
        if norm(&text).is_empty() || is_credit(&text) || s.no_speech > 0.85 {
            continue;
        }
        // Whisper stuck in a loop repeats a line every few hundred ms.
        if let Some(p) = out.last() {
            if norm(&p.text) == norm(&text) && s.t0.saturating_sub(p.t0) < 1500 {
                continue;
            }
        }
        s.words.retain(|w| !norm(&w.text).is_empty());
        let before = s.words.len();
        s.words = drop_piled(s.words);
        if s.words.len() * 2 < before {
            continue;
        }
        s.text = text;
        out.push(s);
    }
    out
}

fn tidy(s: &str) -> String {
    let s = s.trim();
    let s = if s.ends_with("...") || s.ends_with('…') { s } else { s.trim_end_matches(['.', ',', ';']) };
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// A line on its way to becoming lyrics.
#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    pub text: String,
    pub start: u32,
    /// Letters in each word, and when it starts if that is known.
    pub words: Vec<(u32, Option<u32>)>,
}

fn letters(s: &str) -> u32 {
    s.chars().filter(|c| !c.is_whitespace()).count() as u32
}

/// One timed line per phrase; long phrases split at the word nearest a
/// balanced point (after punctuation when there is some).
pub fn to_lines(segs: &[Seg]) -> Vec<Draft> {
    let mut lines: Vec<Draft> = Vec::new();
    for s in segs {
        let len = s.text.chars().count();
        if len <= MAX_LINE || s.words.len() < 4 {
            // A phrase's own start is when the sound chunk begins; its first
            // word knows better.
            let start = s.words.first().map(|w| w.t.max(s.t0)).unwrap_or(s.t0);
            push_draft(&mut lines, &s.text, start, &s.words.iter().collect::<Vec<_>>());
            continue;
        }
        let parts = len.div_ceil(MAX_LINE).max(2);
        let target = len as f32 / parts as f32;
        let mut cur: Vec<&Word> = Vec::new();
        let mut cur_len = 0usize;
        for (i, w) in s.words.iter().enumerate() {
            let wl = w.text.trim().chars().count() + 1;
            let left = s.words.len() - i;
            let punct = cur.last().is_some_and(|p| p.text.trim_end().ends_with([',', '.', '?', '!', ';']));
            let full = cur_len as f32 >= target || (punct && cur_len as f32 >= target * 0.6);
            if !cur.is_empty() && full && left >= 2 {
                push_words(&mut lines, &cur);
                cur.clear();
                cur_len = 0;
            }
            cur.push(w);
            cur_len += wl;
        }
        if !cur.is_empty() {
            push_words(&mut lines, &cur);
        }
    }
    // Keep times increasing.
    let mut last = 0u32;
    for l in &mut lines {
        l.start = l.start.max(last);
        last = l.start + 1;
    }
    lines
}

fn push_words(lines: &mut Vec<Draft>, ws: &[&Word]) {
    let text: String = ws.iter().map(|w| w.text.as_str()).collect::<String>();
    push_draft(lines, &text, ws[0].t, ws);
}

fn push_draft(lines: &mut Vec<Draft>, text: &str, start: u32, ws: &[&Word]) {
    let text = tidy(text);
    if !text.is_empty() {
        lines.push(Draft { text, start, words: ws.iter().map(|w| (letters(&w.text), Some(w.t))).collect() });
    }
}

// ---- timing ------------------------------------------------------------------------

/// whisper.cpp puts a sung word about this late. Measured on songs timed by
/// hand (`examples/lyrics_check.rs`): with it two lines in three start within
/// 0.3 s of the truth, without it half of them. Looking for the voice in the
/// sound itself did no better.
const LATE: u32 = 200;

/// Final times for lines and their words.
fn finish(drafts: Vec<Draft>) -> Vec<LyricLine> {
    let drafts: Vec<Draft> = drafts.into_iter().filter(|d| !d.text.trim().is_empty()).collect();
    let starts: Vec<u32> = drafts.iter().map(|d| d.start.saturating_sub(LATE)).collect();
    drafts
        .into_iter()
        .enumerate()
        .map(|(i, d)| LyricLine { text: d.text, start_ms: Some(starts[i]), words: word_times(&d.words, starts[i], starts.get(i + 1).copied().unwrap_or(u32::MAX)) })
        .collect()
}

/// (ms, letters sung) points for one line. Words nobody heard are spread
/// between their neighbours.
fn word_times(words: &[(u32, Option<u32>)], start: u32, next: u32) -> Vec<(u32, u32)> {
    let known = words.iter().skip(1).filter(|w| w.1.is_some()).count();
    // Nothing to go by: the player's own estimate is as good.
    if words.len() < 2 || known * 2 < words.len() - 1 {
        return Vec::new();
    }
    let mut at: Vec<Option<f64>> = words.iter().map(|w| w.1.map(|t| t.saturating_sub(LATE) as f64)).collect();
    at[0] = Some(start as f64);
    let mut last = start as f64;
    for a in at.iter_mut().skip(1) {
        match a {
            Some(t) if *t > last && *t < next as f64 => last = *t,
            _ => *a = None,
        }
    }
    let before: Vec<u32> = words.iter().scan(0, |n, w| { let b = *n; *n += w.0; Some(b) }).collect();
    let total = before.last().copied().unwrap_or(0) + words.last().map(|w| w.0).unwrap_or(0);
    // A word takes about 110 ms a letter, less when the next one is there.
    let long = |n: u32| n as f64 * 110. + 120.;
    let points: Vec<(f64, u32)> = at.iter().zip(&before).filter_map(|(t, b)| t.map(|t| (t, *b))).collect();
    let mut out: Vec<(u32, u32)> = Vec::new();
    for (k, &(t, b)) in points.iter().enumerate() {
        let (tn, bn) = points.get(k + 1).copied().unwrap_or((next as f64, total));
        out.push((t as u32, b));
        let end = t + long(bn - b);
        if end < tn {
            out.push((end as u32, bn));
        }
    }
    if out.last().is_some_and(|l| l.1 < total) && next != u32::MAX {
        out.push((next, total));
    }
    out
}

fn similar(a: &str, b: &str) -> f32 {
    if a == b {
        return 1.;
    }
    let (n, m) = (a.chars().count(), b.chars().count());
    if n < 3 || m < 3 {
        return -0.5;
    }
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=m).collect();
    for i in 1..=n {
        let mut cur = vec![i; m + 1];
        for j in 1..=m {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        prev = cur;
    }
    let ratio = 1. - prev[m] as f32 / n.max(m) as f32;
    if ratio >= 0.7 {
        0.6
    } else {
        -0.5
    }
}

/// Known lyrics with times.
pub struct Aligned {
    pub lines: Vec<AlignedLine>,
    /// Share of the words Whisper heard too.
    pub share: f32,
}

#[derive(Debug, Clone, Default)]
pub struct AlignedLine {
    pub start: u32,
    /// As in `Draft`.
    pub words: Vec<(u32, Option<u32>)>,
}

/// Which known word is which heard word: (known, heard) pairs in order
/// (Needleman-Wunsch, free gaps at both ends of what was heard). With
/// `partly`, the song isn't over yet and the rest of the lyrics is free too.
fn pair_up(known: &[String], heard: &[String], partly: bool) -> Vec<(usize, usize)> {
    let (n, m) = (known.len(), heard.len());
    if n == 0 || m == 0 {
        return Vec::new();
    }
    const GAP: f32 = -0.3;
    let idx = |i: usize, j: usize| i * (m + 1) + j;
    let mut sc = vec![0f32; (n + 1) * (m + 1)];
    let mut bt = vec![0u8; (n + 1) * (m + 1)]; // 1 diag, 2 up (skip known word), 3 left (skip heard word)
    for i in 1..=n {
        // Leading heard words are free; leading known words cost a gap.
        sc[idx(i, 0)] = sc[idx(i - 1, 0)] + GAP;
        bt[idx(i, 0)] = 2;
    }
    for j in 1..=m {
        bt[idx(0, j)] = 3;
    }
    for i in 1..=n {
        for j in 1..=m {
            let d = sc[idx(i - 1, j - 1)] + similar(&known[i - 1], &heard[j - 1]);
            let u = sc[idx(i - 1, j)] + GAP;
            let l = sc[idx(i, j - 1)] + if i == n { 0. } else { GAP };
            let (v, b) = if d >= u && d >= l { (d, 1) } else if u >= l { (u, 2) } else { (l, 3) };
            sc[idx(i, j)] = v;
            bt[idx(i, j)] = b;
        }
    }
    let mut i = n;
    if partly {
        i = (0..=n).max_by(|a, b| sc[idx(*a, m)].total_cmp(&sc[idx(*b, m)])).unwrap_or(n);
    }
    let mut j = m;
    let mut out = Vec::new();
    while i > 0 || j > 0 {
        match bt[idx(i, j)] {
            1 => {
                if similar(&known[i - 1], &heard[j - 1]) > 0. {
                    out.push((i - 1, j - 1));
                }
                i -= 1;
                j -= 1;
            }
            2 => i -= 1,
            _ => j -= 1,
        }
    }
    out.reverse();
    out
}

/// Times for every line of known lyrics, from the words Whisper heard. Each
/// line starts at its first matched word, and lines with no match are spread
/// between their neighbours. None when too little matched to trust.
pub fn align(lines: &[String], heard: &[Word]) -> Option<Aligned> {
    let mut lw: Vec<(usize, usize)> = Vec::new(); // (line, word index in line)
    let mut known: Vec<String> = Vec::new();
    let mut words: Vec<Vec<(u32, Option<u32>)>> = vec![Vec::new(); lines.len()];
    for (li, l) in lines.iter().enumerate() {
        for w in l.split_whitespace() {
            let n = norm(w);
            if n.is_empty() {
                // A lone dash still fills with the word before it.
                if let Some(p) = words[li].last_mut() {
                    p.0 += letters(w);
                }
                continue;
            }
            lw.push((li, words[li].len()));
            words[li].push((letters(w), None));
            known.push(n);
        }
    }
    let hw: Vec<String> = heard.iter().map(|w| norm(&w.text)).collect();
    let pairs = pair_up(&known, &hw, false);
    for &(a, b) in &pairs {
        let (li, wi) = lw[a];
        words[li][wi].1 = Some(heard[b].t);
    }
    let real: Vec<usize> = (0..lines.len()).filter(|&i| !words[i].is_empty()).collect();
    let hits = |i: usize| words[i].iter().filter(|w| w.1.is_some()).count();
    // Words before the first one heard were sung just before it.
    let first = |i: usize| words[i].iter().enumerate().find_map(|(k, w)| w.1.map(|t| t.saturating_sub(k as u32 * 280)));
    let hit = real.iter().filter(|&&i| hits(i) > 0).count();
    let share = pairs.len() as f32 / known.len().max(1) as f32;
    if hit < 3.min(real.len()).max(1) || (hit as f32) < 0.3 * real.len() as f32 || share < 0.2 {
        return None;
    }
    // The chain of lines with the most heard words that a singer could
    // manage: a stray "you" matched a verse too early must not drag the rest.
    let cand: Vec<(usize, u32, f32)> = real.iter().filter_map(|&i| first(i).map(|t| (i, t, hits(i) as f32 - 0.5))).collect();
    let mut need = vec![0f32; lines.len() + 1]; // least time for the lines before
    for i in 0..lines.len() {
        need[i + 1] = need[i] + words[i].iter().map(|w| w.0).sum::<u32>() as f32 * 25.;
    }
    let mut best: Vec<(f32, Option<usize>)> = Vec::with_capacity(cand.len());
    for (k, &(i, t, w)) in cand.iter().enumerate() {
        let from = (0..k)
            .filter(|&p| t as f32 >= cand[p].1 as f32 + need[i] - need[cand[p].0])
            .max_by(|a, b| best[*a].0.total_cmp(&best[*b].0));
        best.push((w + from.map(|p| best[p].0).unwrap_or(0.), from));
    }
    let mut at = (0..best.len()).max_by(|a, b| best[*a].0.total_cmp(&best[*b].0));
    let mut starts: Vec<Option<u32>> = vec![None; lines.len()];
    while let Some(k) = at {
        starts[cand[k].0] = Some(cand[k].1);
        at = best[k].1;
    }
    for &i in &real {
        if starts[i].is_none() {
            words[i].iter_mut().for_each(|w| w.1 = None);
        }
    }
    // Fill the gaps.
    let order: Vec<(usize, u32)> = real.iter().enumerate().filter_map(|(k, &i)| starts[i].map(|t| (k, t))).collect();
    let mut out: Vec<AlignedLine> = words.into_iter().map(|words| AlignedLine { start: 0, words }).collect();
    let mut last = 0u32;
    for (k, &i) in real.iter().enumerate() {
        let before = order.iter().rev().find(|(x, _)| *x <= k);
        let after = order.iter().find(|(x, _)| *x > k);
        let t = match (before, after) {
            (Some(&(a, ta)), _) if a == k => ta,
            (Some(&(a, ta)), Some(&(b, tb))) => ta + (tb.saturating_sub(ta) as f32 * (k - a) as f32 / (b - a) as f32) as u32,
            (Some(&(a, ta)), None) => ta + (k - a) as u32 * 3000,
            (None, Some(&(b, tb))) => tb.saturating_sub((b - k) as u32 * 3000),
            (None, None) => 0,
        };
        out[i].start = t.max(last);
        last = out[i].start + 100;
    }
    Some(Aligned { lines: out, share })
}

// ---- engine ------------------------------------------------------------------------

pub use engine::{gpu_here, hear};

/// This build can use a graphics card at all.
pub const GPU_BUILD: bool = cfg!(any(tarn_vulkan, all(tarn_whisper, target_os = "macos", target_arch = "aarch64")));

#[cfg(tarn_whisper)]
mod engine {
    use super::{drop_piled, norm, pair_up, Seg, Word};
    use crate::ears::{Ask, Say};
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use whisper_rs::{DtwMode, DtwModelPreset, DtwParameters, FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState};

    fn preset(model: &str) -> DtwModelPreset {
        match model {
            "fast" => DtwModelPreset::Base,
            "best" => DtwModelPreset::LargeV3Turbo,
            _ => DtwModelPreset::Small,
        }
    }

    /// whisper.cpp asks this between steps; true stops the run.
    unsafe extern "C" fn should_stop(ud: *mut c_void) -> bool {
        !ud.is_null() && unsafe { (*(ud as *const AtomicBool)).load(Ordering::Relaxed) }
    }

    /// whisper.cpp's error codes say little on their own.
    fn explain(e: whisper_rs::WhisperError) -> String {
        match e {
            whisper_rs::WhisperError::GenericError(c @ -6) => format!("Whisper stopped while listening to the song (error {c})"),
            whisper_rs::WhisperError::GenericError(c @ -9..=-7) => format!("Whisper stopped while writing the words (error {c})"),
            whisper_rs::WhisperError::GenericError(c @ -2) => format!("Whisper couldn't read the song's audio (error {c})"),
            whisper_rs::WhisperError::GenericError(c @ -3) => format!("Whisper couldn't tell the song's language (error {c})"),
            whisper_rs::WhisperError::GenericError(c) => format!("Whisper stopped (error {c})"),
            other => other.to_string(),
        }
    }

    #[cfg(test)]
    #[test]
    fn stop_reads_the_flag() {
        let flag = Arc::new(AtomicBool::new(false));
        let ud = Arc::as_ptr(&flag) as *mut c_void;
        assert!(!unsafe { should_stop(ud) });
        flag.store(true, Ordering::Relaxed);
        assert!(unsafe { should_stop(ud) });
        assert!(!unsafe { should_stop(std::ptr::null_mut()) });
    }

    fn threads() -> usize {
        // The worker gives way to everything else (see `ears`), so on a small
        // computer it may have every core.
        let n = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        if n > 4 { (n * 3 / 4).clamp(4, 8) } else { n }
    }

    /// Vulkan drivers that only pretend, on the processor and slower than it.
    #[cfg(tarn_vulkan)]
    fn card() -> Option<(i32, String)> {
        if !crate::ears::vulkan::there() {
            return None;
        }
        const FAKE: [&str; 4] = ["llvmpipe", "SwiftShader", "Microsoft Basic", "softpipe"];
        let any = std::env::var_os("TARN_ANY_GPU").is_some();
        whisper_rs::vulkan::list_devices().into_iter().find(|d| any || !FAKE.iter().any(|f| d.name.contains(f))).map(|d| (d.id, d.name))
    }

    /// The graphics card this process can use.
    pub fn gpu_here() -> Option<String> {
        #[cfg(tarn_vulkan)]
        return card().map(|c| c.1);
        #[cfg(not(tarn_vulkan))]
        return super::GPU_BUILD.then(|| "Apple".to_string());
    }

    /// Listen to a song (16 kHz mono). Phrases go to `say` as they are heard.
    pub fn hear(ask: &Ask, pcm: &[f32], cancel: &Arc<AtomicBool>, say: Arc<dyn Fn(Say) + Send + Sync>) -> Result<Vec<Seg>, String> {
        whisper_rs::install_logging_hooks();
        let mut cp = WhisperContextParameters::default();
        cp.flash_attn(false);
        cp.dtw_parameters(DtwParameters { mode: DtwMode::ModelPreset { model_preset: preset(&ask.id) }, ..Default::default() });
        #[cfg(tarn_vulkan)]
        {
            crate::ears::vulkan::link();
            crate::ears::vulkan::OFF.store(!ask.gpu, Ordering::Relaxed);
            match ask.gpu.then(card).flatten() {
                Some((id, name)) => {
                    cp.use_gpu(true).gpu_device(id);
                    say(Say::On(name));
                }
                None => {
                    cp.use_gpu(false);
                }
            }
        }
        let path = ask.model.to_str().ok_or("bad model path")?;
        let ctx = WhisperContext::new_with_params(path, cp).map_err(|e| format!("Couldn't load the Whisper model ({e})"))?;
        let mut state = ctx.create_state().map_err(|e| e.to_string())?;
        let lang = language(&mut state, pcm, cancel)?;
        if ask.guide.is_empty() {
            let mut p = params(ask, lang, cancel);
            let s2 = say.clone();
            p.set_progress_callback_safe(move |pc: i32| s2(Say::Progress(pc as f32 / 100.)));
            p.set_segment_callback_safe_lossy(move |d: whisper_rs::SegmentCallbackData| {
                say(Say::Line(d.text.trim().to_string(), (d.start_timestamp.max(0) * 10) as u32, (d.end_timestamp.max(0) * 10) as u32));
            });
            let r = state.full(p, pcm);
            r.map_err(|e| if cancel.load(Ordering::Relaxed) { "cancelled".to_string() } else { explain(e) })?;
            return Ok(collect(&ctx, &state, 0));
        }
        // Half a minute at a time, each with the lyrics that should come next.
        const WINDOW: usize = 30 * 16000;
        let known: Vec<String> = ask.guide.iter().map(|w| norm(w)).collect();
        let (mut at, mut next) = (0usize, 0usize);
        let mut out: Vec<Seg> = Vec::new();
        while at + 16000 < pcm.len() {
            let end = (at + WINDOW).min(pcm.len());
            let mut p = params(ask, lang, cancel);
            let hint = ask.guide[next.min(ask.guide.len())..].iter().take(50).map(String::as_str).collect::<Vec<_>>().join(" ").replace('\0', "");
            p.set_initial_prompt(&hint);
            state.full(p, &pcm[at..end]).map_err(|e| if cancel.load(Ordering::Relaxed) { "cancelled".to_string() } else { explain(e) })?;
            let mut segs = collect(&ctx, &state, (at / 16) as u32);
            for s in &mut segs {
                s.words = drop_piled(std::mem::take(&mut s.words));
            }
            // The last words of a window may be cut in half: leave them to
            // the next one.
            let mut resume = end;
            if end < pcm.len() {
                let limit = (end / 16) as u32 - 3000;
                if let Some(t) = segs.iter().flat_map(|s| &s.words).map(|w| w.t).find(|t| *t >= limit) {
                    for s in &mut segs {
                        s.words.retain(|w| w.t < limit);
                    }
                    resume = (t as usize * 16).max(at + 5 * 16000);
                }
            }
            out.extend(segs);
            at = resume;
            let heard: Vec<String> = out.iter().flat_map(|s| &s.words).map(|w| norm(&w.text)).collect();
            if let Some((k, _)) = pair_up(&known, &heard, true).last() {
                next = k + 1;
            }
            say(Say::Progress(at as f32 / pcm.len() as f32));
        }
        Ok(out)
    }

    /// Where the singing is, not on the intro.
    fn language(state: &mut WhisperState, pcm: &[f32], cancel: &AtomicBool) -> Result<Option<&'static str>, String> {
        let secs = pcm.len() as f32 / 16000.;
        if secs <= 60. {
            return Ok(None);
        }
        let n = threads();
        state.pcm_to_mel(pcm, n).map_err(|e| e.to_string())?;
        let mut sum: Vec<f32> = Vec::new();
        for f in [0.3f32, 0.5, 0.7] {
            if cancel.load(Ordering::Relaxed) {
                return Err("cancelled".into());
            }
            if let Ok((_, p)) = state.lang_detect((secs * f * 1000.) as usize, n) {
                // Sure already: the other places would say the same.
                if p.iter().any(|v| *v > 0.9) {
                    sum = p;
                    break;
                }
                if sum.is_empty() {
                    sum = vec![0.; p.len()];
                }
                for (s, v) in sum.iter_mut().zip(p) {
                    *s += v;
                }
            }
        }
        Ok(sum.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).and_then(|(i, _)| whisper_rs::get_lang_str(i as i32)))
    }

    fn params<'a>(ask: &Ask, lang: Option<&'a str>, cancel: &Arc<AtomicBool>) -> FullParams<'a, 'a> {
        // Known words need only their times. On the processor the search over
        // five candidates takes twice as long and hears songs no better.
        let mut p = FullParams::new(if ask.aligning || !ask.gpu {
            SamplingStrategy::Greedy { best_of: 1 }
        } else {
            SamplingStrategy::BeamSearch { beam_size: 5, patience: -1. }
        });
        p.set_n_threads(threads() as i32);
        p.set_language(Some(lang.unwrap_or("auto")));
        p.set_translate(false);
        // Music makes Whisper repeat itself when it sees its own last words.
        p.set_no_context(true);
        p.set_token_timestamps(true);
        p.set_suppress_nst(true);
        // Where it can't make out the words it tries again with more freedom,
        // six times by default, each try as slow as the first. Three will do.
        p.set_temperature_inc(0.4);
        p.set_print_progress(false);
        p.set_print_realtime(false);
        p.set_print_special(false);
        p.set_print_timestamps(false);
        // Not set_abort_callback_safe: in whisper-rs 0.16 it hands whisper.cpp a pointer of
        // the wrong type, so the callback reads stray memory and can stop the encoder at
        // random (error -6, seen on Windows). Point straight at the flag instead, which
        // the caller of `hear` keeps alive until the end.
        unsafe {
            p.set_abort_callback(Some(should_stop));
            p.set_abort_callback_user_data(Arc::as_ptr(cancel) as *mut c_void);
        }
        p
    }

    /// What the last run heard, `from` ms into the song.
    fn collect(ctx: &WhisperContext, state: &WhisperState, from: u32) -> Vec<Seg> {
        let eot = ctx.token_eot();
        let mut out = Vec::new();
        for s in state.as_iter() {
            let text = s.to_str_lossy().map(|t| t.into_owned()).unwrap_or_default();
            // Letters outside ASCII can be cut between two tokens: put the
            // bytes together before reading them as text.
            let mut words: Vec<(Vec<u8>, u32)> = Vec::new();
            for k in 0..s.n_tokens() {
                let Some(tok) = s.get_token(k) else { continue };
                let d = tok.token_data();
                if d.id >= eot {
                    continue;
                }
                let piece = tok.to_bytes().map(|t| t.to_vec()).unwrap_or_default();
                let t = if d.t_dtw >= 0 { d.t_dtw } else { d.t0 };
                let ms = from + (t.max(0) * 10) as u32;
                match words.last_mut() {
                    Some(w) if !piece.starts_with(b" ") => w.0.extend(piece),
                    _ => words.push((piece, ms)),
                }
            }
            out.push(Seg {
                text: text.trim().to_string(),
                t0: from + (s.start_timestamp().max(0) * 10) as u32,
                t1: from + (s.end_timestamp().max(0) * 10) as u32,
                words: words.into_iter().map(|(b, t)| Word { text: String::from_utf8_lossy(&b).into_owned(), t }).collect(),
                no_speech: s.no_speech_probability(),
            });
        }
        out
    }
}

#[cfg(not(tarn_whisper))]
mod engine {
    use super::Seg;
    use crate::ears::{Ask, Say};
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    pub fn gpu_here() -> Option<String> {
        None
    }

    pub fn hear(_: &Ask, _: &[f32], _: &Arc<AtomicBool>, _: Arc<dyn Fn(Say) + Send + Sync>) -> Result<Vec<Seg>, String> {
        Err("Whisper lyrics aren't available on this device".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(text: &str, t: u32) -> Word {
        Word { text: text.into(), t }
    }

    fn seg(text: &str, t0: u32) -> Seg {
        let words = text.split(' ').enumerate().map(|(i, x)| w(&format!(" {x}"), t0 + i as u32 * 300)).collect();
        Seg { text: text.into(), t0, t1: t0 + 2000, words, no_speech: 0.1 }
    }

    #[test]
    fn notes_and_credits_are_dropped() {
        let segs = vec![
            seg("[Music]", 0),
            seg("♪ ♪", 500),
            seg("Thanks for watching!", 900),
            seg("the river runs slow tonight", 4000),
            seg("the river runs slow tonight", 4300),
            seg("(upbeat music) lanterns over the bay", 9000),
            seg("we walk (we walk) along", 12000),
        ];
        let c = clean_segments(segs);
        let texts: Vec<&str> = c.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(texts, ["the river runs slow tonight", "lanterns over the bay", "we walk (we walk) along"]);
    }

    #[test]
    fn long_phrases_split_at_words() {
        let s = seg("paper boats drift past the harbour wall, and nobody waits for the morning bus", 1000);
        let l = to_lines(&[s]);
        assert!(l.len() >= 2, "{l:?}");
        assert!(l.iter().all(|x| x.text.chars().count() <= MAX_LINE + 8), "{l:?}");
        assert_eq!(l[0].start, 1000);
        assert!(l[1].start > 1000);
        assert!(l[0].text.starts_with('P'));
        // Splits after the comma.
        assert!(l[0].text.ends_with("wall"), "{l:?}");
    }

    #[test]
    fn known_lines_get_times() {
        let lines: Vec<String> = ["Paper boats on the water", "", "Copper skies above the town", "Nobody knows my name", "Count the windows one by one"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        // Heard with mistakes and an extra word.
        let heard = vec![
            w("uh", 1000),
            w("paper", 2000),
            w("boat", 2300),
            w("on", 2600),
            w("the", 2800),
            w("water", 3000),
            w("copper", 8000),
            w("sky", 8300),
            w("above", 8600),
            w("the", 8900),
            w("town", 9200),
            w("count", 20000),
            w("the", 20300),
            w("windows", 20600),
            w("one", 20900),
            w("by", 21200),
            w("one", 21500),
        ];
        let a = align(&lines, &heard).expect("aligned");
        let t: Vec<u32> = a.lines.iter().map(|l| l.start).collect();
        assert_eq!(t[0], 2000);
        assert_eq!(t[2], 8000);
        assert_eq!(t[4], 20000);
        // The line Whisper missed sits between its neighbours.
        assert!(t[3] > 8000 && t[3] < 20000, "{t:?}");
    }

    #[test]
    fn a_stray_match_does_not_drag_the_song() {
        let lines: Vec<String> = ["you came down the river with a lantern", "nobody on the harbour wall was singing", "you left before the morning ferry", "and the river kept the light"].iter().map(|s| s.to_string()).collect();
        let mut heard: Vec<Word> = "nobody on the harbour wall was singing you left before the morning ferry and the river kept the light".split(' ').enumerate().map(|(i, x)| w(x, 20_000 + i as u32 * 400)).collect();
        // One "you" from somewhere in the last verse.
        heard.push(w("you", 60_000));
        let a = align(&lines, &heard).unwrap();
        assert_eq!(a.lines[1].start, 20_000);
        assert_eq!(a.lines[2].start, 22_800);
        assert!(a.lines[0].start < 20_000);
    }

    #[test]
    fn words_fill_as_they_are_sung() {
        // "Paper boats drift": 5, 5, 5 letters. The middle one wasn't heard.
        let p = word_times(&[(5, Some(1200)), (5, None), (5, Some(3200)), (4, Some(3700))], 1000, 9000);
        assert_eq!(p.first(), Some(&(1000, 0)));
        assert!(p.contains(&(3000, 10)) && p.contains(&(3500, 15)), "{p:?}");
        assert_eq!(p.last().unwrap().1, 19);
        assert!(p.windows(2).all(|x| x[0].0 < x[1].0 && x[0].1 <= x[1].1), "{p:?}");
        // It doesn't crawl through the pause before the next line.
        assert!(p.last().unwrap().0 < 5000);
        assert!(word_times(&[(5, Some(0)), (5, None), (5, None)], 0, 9000).is_empty());
    }

    #[test]
    fn many_words_at_once_are_not_singing() {
        let mut s = seg("light your heart as we go", 60_000);
        for w in &mut s.words[1..5] {
            w.t = 60_300;
        }
        let kept = drop_piled(s.words.clone());
        assert_eq!(kept.iter().map(|w| w.t).collect::<Vec<_>>(), [60_000, 61_500]);
        // A phrase that is mostly that goes whole.
        assert!(clean_segments(vec![s]).is_empty());
        assert_eq!(clean_segments(vec![seg("light your heart as we go", 0)]).len(), 1);
    }

    #[test]
    fn unrelated_words_dont_align() {
        let lines: Vec<String> = ["Paper boats on the water", "Copper skies above the town", "Count the windows"].iter().map(|s| s.to_string()).collect();
        let heard: Vec<Word> = ["green", "tables", "running", "fast", "under", "stars"].iter().enumerate().map(|(i, x)| w(x, i as u32 * 500)).collect();
        assert!(align(&lines, &heard).is_none());
    }

    #[test]
    fn accents_fold() {
        assert_eq!(norm("Ți-am"), "tiam");
        assert_eq!(norm("ÎNCĂ,"), "inca");
    }

    #[test]
    fn resample_keeps_low_tones_and_drops_high_ones() {
        let sr = 44100;
        let tone = |f: f32| -> Vec<f32> { (0..sr * 2).map(|i| (i as f32 / sr as f32 * f * std::f32::consts::TAU).sin()).collect() };
        let rms = |x: &[f32]| (x[2000..x.len() - 2000].iter().map(|v| v * v).sum::<f32>() / (x.len() - 4000) as f32).sqrt();
        let low = resample(&tone(440.), sr as u32, 16000);
        let high = resample(&tone(12000.), sr as u32, 16000);
        assert!((low.len() as i64 - 32000).abs() <= 1);
        assert!((rms(&low) - 0.707).abs() < 0.02, "{}", rms(&low));
        assert!(rms(&high) < 0.02, "{}", rms(&high));
    }
}

#[cfg(test)]
mod download_tests {
    use super::fetch_file;
    use std::io::{Read, Write};
    use std::sync::atomic::AtomicBool;

    /// A tiny HTTP server for `body`. The first `drops` answers stop halfway
    /// (a dropped connection); Range requests get 206.
    fn serve(body: Vec<u8>, drops: usize, ranges: bool) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/m.bin", l.local_addr().unwrap());
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for (n, c) in l.incoming().enumerate() {
                let Ok(mut c) = c else { break };
                let mut buf = [0u8; 4096];
                let k = c.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..k]).to_lowercase();
                let from = req
                    .lines()
                    .find_map(|l| l.strip_prefix("range: bytes="))
                    .and_then(|r| r.trim_end_matches('-').trim_end_matches("-\r").split('-').next().map(|x| x.trim().to_string()))
                    .and_then(|x| x.parse::<usize>().ok())
                    .filter(|_| ranges);
                log.lock().unwrap().push(from.map(|f| format!("range {f}")).unwrap_or("full".into()));
                let (head, part) = match from {
                    Some(f) => (format!("HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\nConnection: close\r\n\r\n", body.len() - f, f, body.len() - 1, body.len()), &body[f..]),
                    None => (format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()), &body[..]),
                };
                let _ = c.write_all(head.as_bytes());
                let cut = if n < drops { part.len() / 2 } else { part.len() };
                let _ = c.write_all(&part[..cut]);
                let _ = c.flush();
            }
        });
        (url, seen)
    }

    fn body() -> Vec<u8> {
        let mut b = b"lmgg".to_vec();
        b.extend((0..300_000u32).map(|i| (i % 251) as u8));
        b
    }

    #[tokio::test]
    async fn whole_file_is_kept() {
        let dir = std::env::temp_dir().join(format!("tarn-wdl-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("a.bin");
        let (url, _) = serve(body(), 0, true);
        fetch_file(&url, &path, 1, &AtomicBool::new(false), &|_| {}).await.unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), body());
        assert!(!path.with_extension("part").exists());
    }

    #[tokio::test]
    async fn dropped_download_resumes() {
        let dir = std::env::temp_dir().join(format!("tarn-wdl-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("b.bin");
        let (url, seen) = serve(body(), 1, true);
        fetch_file(&url, &path, 1, &AtomicBool::new(false), &|_| {}).await.unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), body());
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen[0], "full");
        assert!(seen[1].starts_with("range "), "{seen:?}");
    }

    #[tokio::test]
    async fn server_without_ranges_starts_over() {
        let dir = std::env::temp_dir().join(format!("tarn-wdl-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("c.bin");
        let (url, _) = serve(body(), 1, false);
        fetch_file(&url, &path, 1, &AtomicBool::new(false), &|_| {}).await.unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), body());
    }
}
