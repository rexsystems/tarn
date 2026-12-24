//! Karaoke with AI: splits a song into voice and music on this computer with
//! an MDX-Net model from the Ultimate Vocal Remover project (MIT, credit to
//! UVR and its developers), downloaded once. It runs in plain Rust (rten), so
//! nothing has to be installed and every desktop platform works the same.
//!
//! Work goes piece by piece, about 6 seconds of song each, starting where the
//! listener is, so the clean version takes over a moment after karaoke is
//! turned on. Until a piece is ready the live version (`karaoke`) plays.
//! Finished songs are kept on disk, the most recent ones.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::decode::GrowingBody;
use crate::stem::{self, Stem, PIECE};

const FILE: &str = "UVR-MDX-NET-Inst_HQ_3.onnx";
pub const MODEL_MB: u32 = 67;
const MODEL_SHA256: &str = "317554b07fe1ea5279a77f2b1520a41ea4b93432560c4ffd08792c30fddf9adc";
/// The project's own release, then a mirror.
const URLS: [&str; 2] = [
    "https://github.com/TRvlvr/model_repo/releases/download/all_public_uvr_models/UVR-MDX-NET-Inst_HQ_3.onnx",
    "https://huggingface.co/seanghay/uvr_models/resolve/main/UVR-MDX-NET-Inst_HQ_3.onnx",
];
/// Longer than this is a mix or a podcast.
const MAX_SECS: f64 = 15.0 * 60.0;
/// Voices kept on disk (a 4 minute song is about 40 MB).
const DISK_CAP: u64 = 600_000_000;

pub fn available() -> bool {
    cfg!(feature = "stems") && std::thread::available_parallelism().is_ok_and(|n| n.get() >= 2)
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct Status {
    pub available: bool,
    pub have_model: bool,
    pub model_mb: u32,
    /// 0..=1 while the model downloads.
    pub downloading: Option<f32>,
    /// Song being worked on and how much of it is done.
    pub id: String,
    pub share: f32,
    /// Seconds of song per second of work (0 = not known yet).
    pub speed: f32,
    pub error: Option<String>,
}

struct Sep {
    dir: PathBuf,
    status: Mutex<Status>,
    stop_download: Arc<AtomicBool>,
}

static SEP: OnceLock<Sep> = OnceLock::new();
pub type Emit = Arc<dyn Fn(&Status) + Send + Sync>;
static EMIT: OnceLock<Emit> = OnceLock::new();

pub fn init(data_dir: &Path) {
    let dir = data_dir.join("voices");
    let _ = std::fs::create_dir_all(&dir);
    let _ = SEP.set(Sep { dir, status: Mutex::new(Status::default()), stop_download: Arc::new(AtomicBool::new(false)) });
}

pub fn set_emit(e: Emit) {
    let _ = EMIT.set(e);
}

fn sep() -> Option<&'static Sep> {
    SEP.get()
}

fn model_path(s: &Sep) -> PathBuf {
    s.dir.join(FILE)
}

pub fn have_model() -> bool {
    sep().is_some_and(|s| model_path(s).is_file())
}

pub fn status() -> Status {
    let Some(s) = sep() else { return Status::default() };
    Status { available: available(), have_model: have_model(), model_mb: MODEL_MB, ..s.status.lock().clone() }
}

fn change(f: impl FnOnce(&mut Status)) {
    let Some(s) = sep() else { return };
    let before = s.status.lock().clone();
    f(&mut s.status.lock());
    let now = status();
    let same = before.id == now.id
        && (before.share - now.share).abs() < 0.005
        && before.error == now.error
        && before.speed == now.speed
        && match (before.downloading, now.downloading) {
            (Some(a), Some(b)) => (a - b).abs() < 0.01,
            (a, b) => a == b,
        };
    if same {
        // Not worth telling: put the old progress back so it adds up.
        s.status.lock().downloading = before.downloading;
        return;
    }
    if let Some(e) = EMIT.get() {
        e(&now);
    }
}

/// Get the model. Returns at once when it is here or already on its way.
pub async fn download() -> Result<(), String> {
    let s = sep().ok_or("Not ready")?;
    if !available() {
        return Err("This computer can't run it".into());
    }
    if have_model() || status().downloading.is_some() {
        return Ok(());
    }
    s.stop_download.store(false, Ordering::Relaxed);
    change(|x| {
        x.downloading = Some(0.0);
        x.error = None;
    });
    let r = fetch(s).await;
    change(|x| {
        x.downloading = None;
        x.error = r.as_ref().err().filter(|e| *e != "cancelled").cloned();
    });
    r
}

async fn fetch(s: &Sep) -> Result<(), String> {
    let path = model_path(s);
    let tmp = path.with_extension("new");
    let mut last = String::new();
    for url in URLS {
        let got = crate::whisper::fetch_file(url, &tmp, MODEL_MB as u64 * 1_000_000, &s.stop_download, &|p| change(|x| x.downloading = Some(p))).await;
        if s.stop_download.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        match got {
            Ok(()) => {
                let t = tmp.clone();
                let sum = tokio::task::spawn_blocking(move || sha256(&t)).await.map_err(|e| e.to_string())?;
                if sum.as_deref() == Some(MODEL_SHA256) {
                    return std::fs::rename(&tmp, &path).map_err(|e| e.to_string());
                }
                let _ = std::fs::remove_file(&tmp);
                last = "The downloaded model is damaged".into();
            }
            Err(e) => {
                let _ = std::fs::remove_file(tmp.with_extension("part"));
                last = e;
            }
        }
        crate::diag::soft_fail("voices", format!("{url}: {last}"));
    }
    Err(last)
}

fn sha256(p: &Path) -> Option<String> {
    use sha2::Digest;
    let mut f = std::fs::File::open(p).ok()?;
    let mut h = sha2::Sha256::new();
    std::io::copy(&mut f, &mut h).ok()?;
    Some(hex::encode(h.finalize()))
}

pub fn cancel_download() {
    if let Some(s) = sep() {
        s.stop_download.store(true, Ordering::Relaxed);
    }
}

/// Drop the model and every voice made with it.
pub fn delete() {
    let Some(s) = sep() else { return };
    cancel_download();
    engine::unload();
    stem::drop_all();
    if let Ok(d) = std::fs::read_dir(&s.dir) {
        for e in d.flatten() {
            let _ = std::fs::remove_file(e.path());
        }
    }
    change(|x| {
        *x = Status::default();
        x.error = None;
    });
}

/// Bytes on disk: the model and the kept voices.
pub fn disk() -> u64 {
    sep()
        .and_then(|s| std::fs::read_dir(&s.dir).ok())
        .map(|d| d.flatten().filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum())
        .unwrap_or(0)
}

// ---- kept voices -------------------------------------------------------------------

const MAGIC: &[u8; 8] = b"TRNVOX1\0";

fn voice_path(s: &Sep, id: &str) -> PathBuf {
    use sha2::Digest;
    // Ids of local files hold paths, so the name is a hash of the id.
    s.dir.join(format!("{}.vox", &hex::encode(sha2::Sha256::digest(id.as_bytes()))[..24]))
}

fn save(st: &Stem) {
    let Some(s) = sep() else { return };
    let path = voice_path(s, &st.id);
    let tmp = path.with_extension("tmp");
    if write_voice(&tmp, st).and_then(|_| std::fs::rename(&tmp, &path)).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    evict(&s.dir, DISK_CAP);
}

fn write_voice(path: &Path, st: &Stem) -> std::io::Result<()> {
    use std::io::Write;
    let mut w = std::io::BufWriter::new(std::fs::File::create(path)?);
    w.write_all(MAGIC)?;
    w.write_all(&st.rate.to_le_bytes())?;
    w.write_all(&(st.frames as u64).to_le_bytes())?;
    for i in 0..st.len() {
        let p = st.piece(i).unwrap_or(&[]);
        // Parts without singing take no room.
        let quiet = p.iter().all(|v| *v == 0);
        w.write_all(&(if quiet { 0 } else { p.len() as u32 }).to_le_bytes())?;
        if !quiet {
            for v in p {
                w.write_all(&v.to_le_bytes())?;
            }
        }
    }
    w.flush()
}

fn read_voice(path: &Path, id: &str) -> Option<Stem> {
    let b = std::fs::read(path).ok()?;
    let word = |at: usize| b.get(at..at + 4).map(|x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]));
    if b.get(..8)? != MAGIC {
        return None;
    }
    let rate = word(8)?;
    let frames = u64::from_le_bytes(b.get(12..20)?.try_into().ok()?) as usize;
    if rate == 0 || frames as f64 / rate as f64 > MAX_SECS + 1.0 {
        return None;
    }
    let st = Stem::new(id, rate, frames);
    let mut at = 20;
    for i in 0..st.len() {
        let n = word(at)? as usize;
        at += 4;
        let want = (frames - i * PIECE).min(PIECE) * 2;
        if n == 0 {
            st.put(i, vec![0; want].into());
            continue;
        }
        if n != want {
            return None;
        }
        st.put(i, b.get(at..at + n * 2)?.chunks_exact(2).map(|x| i16::from_le_bytes([x[0], x[1]])).collect());
        at += n * 2;
    }
    let _ = std::fs::File::options().append(true).open(path).and_then(|f| f.set_modified(std::time::SystemTime::now()));
    Some(st)
}

/// Oldest voices go first.
fn evict(dir: &Path, cap: u64) {
    let Ok(d) = std::fs::read_dir(dir) else { return };
    let mut all: Vec<(std::time::SystemTime, u64, PathBuf)> = d
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "vox"))
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((m.modified().ok()?, m.len(), e.path()))
        })
        .collect();
    all.sort();
    let mut sum: u64 = all.iter().map(|a| a.1).sum();
    for (_, n, p) in all {
        if sum <= cap {
            break;
        }
        if std::fs::remove_file(p).is_ok() {
            sum -= n;
        }
    }
}

// ---- work --------------------------------------------------------------------------

/// The voice made earlier, from memory or disk.
pub fn load(id: &str) -> Option<Arc<Stem>> {
    if let Some(s) = stem::get(id) {
        return Some(s);
    }
    let st = Arc::new(read_voice(&voice_path(sep()?, id), id)?);
    stem::keep(st.clone());
    Some(st)
}

/// A whole song as interleaved stereo.
pub fn decode_all(body: Arc<GrowingBody>) -> Result<(u32, Vec<i16>), String> {
    use rodio::Source;
    let mut src = crate::decode::open(body, 0.0).map_err(|e| e.to_string())?;
    let rate = src.sample_rate().max(1);
    // Samples go where the song's own timestamps say, so that a seek later
    // finds the voice in the same place.
    let mut out: Vec<i16> = Vec::new();
    let mut f = [0i16; 2];
    while let crate::transition::FrameRes::Ok = crate::mix::pull_raw(&mut src, &mut f) {
        let i = src.frame().saturating_sub(1) as usize;
        if i as f64 / rate as f64 > MAX_SECS {
            return Err("This is too long".into());
        }
        if out.len() < (i + 1) * 2 {
            out.resize((i + 1) * 2, 0);
        }
        out[i * 2..i * 2 + 2].copy_from_slice(&f);
    }
    if out.len() < rate as usize {
        return Err("Couldn't read the song's audio".into());
    }
    Ok((rate, out))
}

/// How many songs are being worked on, here or for a mashup.
static SPLITS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

struct Splitting;

impl Splitting {
    fn begin() -> Self {
        SPLITS.fetch_add(1, Ordering::SeqCst);
        Self
    }
}

impl Drop for Splitting {
    fn drop(&mut self) {
        SPLITS.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Make the voice of a song, or finish one already begun. `at` says where the
/// listener is (None: from the start). Blocks; `stop` ends it early.
pub fn split(id: &str, body: Arc<GrowingBody>, at: &dyn Fn() -> Option<f64>, stop: &dyn Fn() -> bool, progress: &dyn Fn(f32)) -> Result<Arc<Stem>, String> {
    let s = sep().ok_or("Not ready")?;
    if let Some(st) = load(id).filter(|x| x.complete()) {
        return Ok(st);
    }
    let _busy = Splitting::begin();
    let clean = GrowingBody::from_complete(body.snapshot());
    let (rate, pcm) = decode_all(clean)?;
    // The model learned 44.1 kHz; 48 is close enough to go in as it is.
    if !(40_000..=50_000).contains(&rate) {
        return Err("This song's sample rate isn't supported".into());
    }
    let st = match stem::get(id) {
        Some(x) => x,
        None => {
            let x = Arc::new(Stem::new(id, rate, pcm.len() / 2));
            stem::keep(x.clone());
            x
        }
    };
    body.set_stem(Some(st.clone()));
    let mut took = 0.0f64;
    loop {
        if stop() {
            return Err("cancelled".into());
        }
        let (pos, lead) = match at() {
            // What can't be ready before it is heard is left for later.
            Some(p) => (p, took * 1.1),
            None => (0.0, 0.0),
        };
        let Some(i) = st.next_missing(pos, lead) else { break };
        let t = std::time::Instant::now();
        let voice = engine::piece(&model_path(s), &pcm, i)?;
        if voice.iter().any(|v| *v != 0) {
            took = t.elapsed().as_secs_f64();
            let speed = (PIECE as f64 / rate as f64 / took.max(0.001)) as f32;
            change(|x| x.speed = (speed * 10.0).round() / 10.0);
        }
        st.put(i, voice);
        progress(st.share());
        change(|x| {
            x.id = id.into();
            x.share = st.share();
        });
    }
    save(&st);
    Ok(st)
}

/// What the player tells the worker.
pub trait Deck: Send + Sync + 'static {
    /// Karaoke with AI is on.
    fn wanted(&self) -> bool;
    /// The song heard now, its audio and position.
    fn now(&self) -> Option<(String, Arc<GrowingBody>, f64)>;
    /// The song after it.
    fn next(&self) -> Option<String>;
    /// A song's audio, when it is already here.
    fn audio(&self, id: &str) -> Option<Arc<GrowingBody>>;
}

/// Follows the player and keeps the voice of the current song, then the next
/// one, ready.
pub fn follow(deck: impl Deck) {
    if !available() {
        return;
    }
    let deck = Arc::new(deck);
    let _ = std::thread::Builder::new().name("voices".into()).spawn(move || {
        let mut failed: Vec<String> = Vec::new();
        let mut idle = 0u32;
        loop {
            std::thread::sleep(Duration::from_millis(400));
            if !deck.wanted() || !have_model() {
                idle += 1;
                // Half a minute unused: give the memory back.
                if idle % 75 == 0 && SPLITS.load(Ordering::SeqCst) == 0 {
                    engine::unload();
                }
                continue;
            }
            idle = 0;
            let Some((id, body, _)) = deck.now() else { continue };
            let mut job = None;
            match body.stem() {
                Some(st) if st.complete() => {}
                _ if failed.contains(&id) => {}
                _ => match load(&id).filter(|s| s.complete()) {
                    Some(st) => {
                        body.set_stem(Some(st.clone()));
                        change(|x| {
                            x.id = id.clone();
                            x.share = 1.0;
                        });
                    }
                    None if body.is_complete() => job = Some((id.clone(), body, true)),
                    None => continue,
                },
            }
            if job.is_none() {
                job = deck
                    .next()
                    .filter(|n| *n != id && !failed.contains(n))
                    .filter(|n| !load(n).is_some_and(|s| s.complete()))
                    .and_then(|n| deck.audio(&n).map(|b| (n, b, false)));
            }
            let Some((id, body, here)) = job else { continue };
            let d = deck.clone();
            let (me, d2) = (id.clone(), deck.clone());
            let at = move || d2.now().filter(|(n, _, _)| *n == me).map(|(_, _, p)| p);
            let me = id.clone();
            // Another song came on, or karaoke went off.
            let stop = move || {
                !d.wanted()
                    || match d.now() {
                        Some((n, _, _)) if here => n != me,
                        // Working ahead: stop when the song playing needs it.
                        Some((n, b, _)) => n != me && b.stem().is_none_or(|s| !s.complete()) && b.is_complete(),
                        // Stopped: finish, it may be played again.
                        None => false,
                    }
            };
            match split(&id, body, &at, &stop, &|_| {}) {
                Ok(_) => crate::diag::log(format!("voices: {id} done ({:.1}x)", status().speed)),
                Err(e) if e == "cancelled" => {}
                Err(e) => {
                    crate::diag::soft_fail("voices", format!("{id}: {e}"));
                    failed.push(id.clone());
                    if here {
                        change(|x| x.error = Some(e));
                    }
                }
            }
        }
    });
}

// ---- engine ------------------------------------------------------------------------

#[cfg(feature = "stems")]
mod engine {
    use super::*;
    use realfft::num_complex::Complex32;
    use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};
    use rten::{Model, RunOptions, ThreadPool};
    use rten_tensor::prelude::*;
    use rten_tensor::NdTensor;

    const N: usize = 6144;
    const HOP: usize = 1024;
    const BINS: usize = 3072;
    const T: usize = 256;
    /// Samples in, of which `EDGE` on each side only give context.
    const SPAN: usize = HOP * (T - 1);
    const EDGE: usize = N / 2;
    /// This model's output is a touch quiet.
    const LEVEL: f32 = 1.022;

    pub(super) struct Engine {
        model: Model,
        pool: Arc<ThreadPool>,
        fwd: Arc<dyn RealToComplex<f32>>,
        inv: Arc<dyn ComplexToReal<f32>>,
        window: Vec<f32>,
    }

    static ENGINE: Mutex<Option<Engine>> = Mutex::new(None);

    pub fn unload() {
        *ENGINE.lock() = None;
    }

    fn threads() -> usize {
        let n = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        // Logical cores come in pairs, and the second of a pair adds little.
        // Small computers need every one.
        if n > 4 { (n / 2).max(4) } else { n.saturating_sub(1).max(2) }.min(12)
    }

    impl Engine {
        fn open(path: &Path) -> Result<Self, String> {
            let model = Model::load_file(path).map_err(|e| format!("Couldn't load the model ({e})"))?;
            let mut p = RealFftPlanner::<f32>::new();
            Ok(Self {
                model,
                pool: Arc::new(ThreadPool::with_num_threads(threads())),
                fwd: p.plan_fft_forward(N),
                inv: p.plan_fft_inverse(N),
                window: (0..N).map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / N as f32).cos()).collect(),
            })
        }

        /// Music without the voice for one span, per channel.
        fn music(&self, x: [&[f32]; 2]) -> Result<[Vec<f32>; 2], String> {
            let mut input = NdTensor::<f32, 4>::zeros([1, 4, BINS, T]);
            let mut buf = vec![0f32; N];
            let mut spec = vec![Complex32::default(); N / 2 + 1];
            {
                let data = input.data_mut().ok_or("layout")?;
                for c in 0..2 {
                    // Mirrored at the ends, as the model was taught.
                    let at = |i: isize| -> f32 {
                        let n = SPAN as isize;
                        let i = if i < 0 { -i } else if i >= n { 2 * (n - 1) - i } else { i };
                        x[c][i as usize]
                    };
                    for t in 0..T {
                        let from = (t * HOP) as isize - (N / 2) as isize;
                        for (k, b) in buf.iter_mut().enumerate() {
                            *b = at(from + k as isize) * self.window[k];
                        }
                        self.fwd.process(&mut buf, &mut spec).map_err(|e| e.to_string())?;
                        // The three lowest bins stay out, also as taught.
                        for f in 3..BINS {
                            data[((c * 2) * BINS + f) * T + t] = spec[f].re;
                            data[((c * 2 + 1) * BINS + f) * T + t] = spec[f].im;
                        }
                    }
                }
            }
            let opts = RunOptions::default().with_thread_pool(Some(self.pool.clone()));
            let out = self
                .model
                .run(vec![(self.model.input_ids()[0], input.view().into())], self.model.output_ids(), Some(opts))
                .map_err(|e| format!("The model stopped ({e})"))?;
            let out: NdTensor<f32, 4> = out.into_iter().next().ok_or("no output")?.try_into().map_err(|_| "unexpected output")?;
            if out.shape() != [1, 4, BINS, T] {
                return Err("unexpected output".into());
            }
            let out = out.to_vec();
            let mut res = [vec![0f32; SPAN + N], vec![0f32; SPAN + N]];
            let mut norm = vec![0f32; SPAN + N];
            for t in 0..T {
                for (k, w) in self.window.iter().enumerate() {
                    norm[t * HOP + k] += w * w;
                }
            }
            for (c, r) in res.iter_mut().enumerate() {
                for t in 0..T {
                    spec.fill(Complex32::default());
                    for f in 0..BINS {
                        spec[f] = Complex32::new(out[((c * 2) * BINS + f) * T + t], out[((c * 2 + 1) * BINS + f) * T + t]);
                    }
                    spec[0].im = 0.0;
                    self.inv.process(&mut spec, &mut buf).map_err(|e| e.to_string())?;
                    for (k, b) in buf.iter().enumerate() {
                        r[t * HOP + k] += b * self.window[k] / N as f32;
                    }
                }
                *r = r[N / 2..N / 2 + SPAN].iter().zip(&norm[N / 2..]).map(|(v, n)| v / n.max(1e-8)).collect();
            }
            Ok(res)
        }
    }

    /// The voice in piece `i` of a song (interleaved stereo).
    pub fn piece(model: &Path, pcm: &[i16], i: usize) -> Result<Box<[i16]>, String> {
        let frames = pcm.len() / 2;
        let start = i * PIECE;
        let n = (frames - start.min(frames)).min(PIECE);
        let own = &pcm[start * 2..(start + n) * 2];
        // Silence in, silence out.
        if own.iter().all(|v| v.unsigned_abs() < 16) {
            return Ok(vec![0; n * 2].into());
        }
        let sample = |c: usize, k: usize| -> f32 {
            let p = (start + k) as isize - EDGE as isize;
            if p < 0 || p as usize >= frames {
                0.0
            } else {
                pcm[p as usize * 2 + c] as f32 / 32768.0
            }
        };
        let x: [Vec<f32>; 2] = [0, 1].map(|c| (0..SPAN).map(|k| sample(c, k)).collect());
        let mut g = ENGINE.lock();
        if g.is_none() {
            *g = Some(Engine::open(model)?);
        }
        let y = g.as_ref().ok_or("Not ready")?.music([&x[0], &x[1]])?;
        drop(g);
        let mut out = Vec::with_capacity(n * 2);
        for k in EDGE..EDGE + n {
            for c in 0..2 {
                let v = (x[c][k] - y[c][k] * LEVEL) * 32768.0;
                out.push(v.round().clamp(i16::MIN as f32, i16::MAX as f32) as i16);
            }
        }
        // Below hearing: nothing sung here.
        if out.iter().all(|v| v.unsigned_abs() < 40) {
            out.fill(0);
        }
        Ok(out.into())
    }
}

#[cfg(not(feature = "stems"))]
mod engine {
    use std::path::Path;

    pub fn unload() {}

    pub fn piece(_: &Path, _: &[i16], _: usize) -> Result<Box<[i16]>, String> {
        Err("This computer can't run it".into())
    }
}
