//! Reads text aloud on this computer with Supertonic 3 (Supertone Inc., code
//! MIT, weights OpenRAIL-M), packed for sherpa-onnx and downloaded once. Four
//! small networks: how long it takes to say, what is said, the sound taking
//! shape in a few steps out of noise, and the sound itself. All in plain Rust
//! (rten), like karaoke. Letters go in as they are, so there is nothing to
//! install for any language.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use parking_lot::Mutex;
use rand::Rng;
use rten::{Model, RunOptions, ThreadPool, ValueOrView};
use rten_tensor::prelude::*;
use rten_tensor::{NdTensor, Tensor};
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

const URL: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/tts-models/sherpa-onnx-supertonic-3-tts-int8-2026-05-11.tar.bz2";
const SHA256: &str = "82fa96f91c4ef8abaae3a14a3f4153facf88bed821d1f7331cec2700f432c427";
pub const MODEL_MB: u32 = 129;
const NETS: [&str; 4] = ["duration_predictor", "text_encoder", "vector_estimator", "vocoder"];
const EXTRA: [&str; 2] = ["unicode_indexer.bin", "voice.bin"];

pub const RATE: u32 = 44100;
/// Samples in one step of the sound taking shape.
const CHUNK: usize = 512 * 6;
const LATENT: usize = 144;
const STEPS: usize = 8;
/// A little brisker than it learned, as on the radio.
const SPEED: f32 = 1.15;
/// Voices in the file: five women, five men.
pub const VOICES: usize = 10;
const STYLE: (usize, usize) = (50 * 256, 8 * 16);

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct Status {
    pub have_model: bool,
    pub model_mb: u32,
    /// 0..=1 while the model downloads.
    pub downloading: Option<f32>,
    pub error: Option<String>,
}

struct Home {
    dir: PathBuf,
    status: Mutex<Status>,
    stop: Arc<AtomicBool>,
}

static HOME: OnceLock<Home> = OnceLock::new();
type Emit = Box<dyn Fn(Status) + Send + Sync>;
static EMIT: OnceLock<Emit> = OnceLock::new();

pub fn init(data_dir: &Path) {
    let _ = HOME.set(Home { dir: data_dir.join("speech"), status: Mutex::default(), stop: Arc::default() });
}

pub fn set_emit(e: impl Fn(Status) + Send + Sync + 'static) {
    let _ = EMIT.set(Box::new(e));
}

fn net(dir: &Path, n: &str) -> PathBuf {
    dir.join(format!("{n}.int8.onnx"))
}

pub fn have_model() -> bool {
    HOME.get().is_some_and(|h| NETS.iter().map(|n| net(&h.dir, n)).chain(EXTRA.iter().map(|e| h.dir.join(e))).all(|p| p.is_file()))
}

pub fn status() -> Status {
    let s = HOME.get().map(|h| h.status.lock().clone()).unwrap_or_default();
    Status { have_model: have_model(), model_mb: MODEL_MB, ..s }
}

fn change(f: impl FnOnce(&mut Status)) {
    let Some(h) = HOME.get() else { return };
    let before = h.status.lock().clone();
    f(&mut h.status.lock());
    let now = h.status.lock().clone();
    // Not every hundredth of a megabyte.
    if let (Some(a), Some(b)) = (before.downloading, now.downloading) {
        if (b - a).abs() < 0.01 && b < 1.0 {
            h.status.lock().downloading = Some(a);
            return;
        }
    }
    if before != now {
        if let Some(e) = EMIT.get() {
            e(status());
        }
    }
}

pub async fn download() -> Result<(), String> {
    let h = HOME.get().ok_or("Not ready")?;
    if have_model() || status().downloading.is_some() {
        return Ok(());
    }
    h.stop.store(false, Ordering::Relaxed);
    change(|s| *s = Status { downloading: Some(0.0), ..Default::default() });
    let r = fetch(h).await;
    if let Err(e) = &r {
        if e != "cancelled" {
            crate::diag::soft_fail("speech", e);
        }
    }
    change(|s| *s = Status { error: r.as_ref().err().filter(|e| *e != "cancelled").cloned(), ..Default::default() });
    r
}

pub fn cancel_download() {
    if let Some(h) = HOME.get() {
        h.stop.store(true, Ordering::Relaxed);
    }
}

pub fn delete_model() {
    if let Some(h) = HOME.get() {
        let _ = std::fs::remove_dir_all(&h.dir);
        if let Some(e) = EMIT.get() {
            e(status());
        }
    }
}

async fn fetch(h: &'static Home) -> Result<(), String> {
    std::fs::create_dir_all(&h.dir).map_err(|e| e.to_string())?;
    let tmp = h.dir.join("speech.tar.bz2");
    let got = crate::whisper::fetch_file(URL, &tmp, MODEL_MB as u64 * 1_000_000, &h.stop, &|p| change(|s| s.downloading = Some(p * 0.95))).await;
    if h.stop.load(Ordering::Relaxed) {
        return Err("cancelled".into());
    }
    got?;
    let r = tokio::task::spawn_blocking(move || {
        use sha2::Digest;
        let mut f = std::fs::File::open(&tmp).map_err(|e| e.to_string())?;
        let mut sum = sha2::Sha256::new();
        std::io::copy(&mut f, &mut sum).map_err(|e| e.to_string())?;
        let r = if hex::encode(sum.finalize()) == SHA256 { unpack(&tmp, &h.dir) } else { Err("The downloaded model is damaged".into()) };
        let _ = std::fs::remove_file(&tmp);
        r
    })
    .await
    .map_err(|e| e.to_string())?;
    r
}

/// Takes the files that are needed out of the archive, whatever folder they
/// are in there.
fn unpack(tar: &Path, dir: &Path) -> Result<(), String> {
    let f = std::fs::File::open(tar).map_err(|e| e.to_string())?;
    let mut a = tar::Archive::new(bzip2::read::BzDecoder::new(std::io::BufReader::new(f)));
    let want: Vec<String> = NETS.iter().map(|n| format!("{n}.int8.onnx")).chain(EXTRA.iter().map(|e| e.to_string())).collect();
    for e in a.entries().map_err(|e| e.to_string())? {
        let mut e = e.map_err(|e| e.to_string())?;
        let name = e.path().ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string())).unwrap_or_default();
        if want.contains(&name) {
            let part = dir.join(format!("{name}.part"));
            let mut out = std::fs::File::create(&part).map_err(|e| e.to_string())?;
            std::io::copy(&mut e, &mut out).map_err(|e| e.to_string())?;
            std::fs::rename(&part, dir.join(&name)).map_err(|e| e.to_string())?;
        }
    }
    if want.iter().all(|w| dir.join(w).is_file()) {
        Ok(())
    } else {
        Err("The downloaded model is damaged".into())
    }
}

/// The networks, loaded. About 200 MB, so it is kept only while needed.
pub struct Speaker {
    nets: Vec<Model>,
    index: Vec<i32>,
    styles: Vec<f32>,
    pool: Arc<ThreadPool>,
}

impl Speaker {
    pub fn open() -> Result<Self, String> {
        Self::open_in(&HOME.get().ok_or("Not ready")?.dir)
    }

    fn open_in(dir: &Path) -> Result<Self, String> {
        let nets = NETS.iter().map(|n| Model::load_file(net(dir, n)).map_err(|e| format!("Couldn't load the voice ({n}: {e})"))).collect::<Result<Vec<_>, _>>()?;
        let read = |n: &str| std::fs::read(dir.join(n)).map_err(|e| format!("Couldn't load the voice ({e})"));
        let index = read(EXTRA[0])?.chunks_exact(4).map(|c| i32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        // Six 64-bit sizes, then the numbers of both kinds of style.
        let v = read(EXTRA[1])?;
        let styles: Vec<f32> = v.get(48..).unwrap_or(&[]).chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        if styles.len() < VOICES * (STYLE.0 + STYLE.1) {
            return Err("Couldn't load the voice".into());
        }
        let threads = std::thread::available_parallelism().map_or(2, |n| n.get() / 2).clamp(2, 6);
        Ok(Self { nets, index, styles, pool: Arc::new(ThreadPool::with_num_threads(threads)) })
    }

    fn run(&self, net: usize, input: Vec<(&str, ValueOrView)>) -> Result<Tensor<f32>, String> {
        let m = &self.nets[net];
        let input = input.into_iter().map(|(k, v)| m.node_id(k).map(|id| (id, v))).collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())?;
        let opts = RunOptions::default().with_thread_pool(Some(self.pool.clone()));
        let mut out = m.run(input, m.output_ids(), Some(opts)).map_err(|e| e.to_string())?;
        if out.is_empty() {
            return Err("no output".into());
        }
        out.remove(0).try_into().map_err(|_| "odd output".to_string())
    }

    /// Mono at [`RATE`]. A few sentences at most: the model loses its way in
    /// long texts.
    pub fn say(&self, text: &str, lang: &str, voice: usize) -> Result<Vec<f32>, String> {
        let ids: Vec<i32> = letters(text, lang).chars().filter_map(|c| self.index.get(c as usize).copied().filter(|i| *i >= 0)).collect();
        let n = ids.len();
        let voice = voice.min(VOICES - 1);
        let ids = NdTensor::from_data([1, n], ids);
        let text_mask = NdTensor::from_data([1, 1, n], vec![1f32; n]);
        let sound = NdTensor::from_data([1, 50, 256], self.styles[voice * STYLE.0..(voice + 1) * STYLE.0].to_vec());
        let from = VOICES * STYLE.0 + voice * STYLE.1;
        let pace = NdTensor::from_data([1, 8, 16], self.styles[from..from + STYLE.1].to_vec());

        let secs = self.run(0, vec![("text_ids", ids.view().into()), ("style_dp", pace.view().into()), ("text_mask", text_mask.view().into())])?;
        let secs = (secs.iter().next().copied().unwrap_or(0.0) / SPEED).clamp(0.2, 40.0);
        let emb = self.run(1, vec![("text_ids", ids.view().into()), ("style_ttl", sound.view().into()), ("text_mask", text_mask.view().into())])?;

        let len = ((secs * RATE as f32) as usize).div_ceil(CHUNK);
        let mask = NdTensor::from_data([1, 1, len], vec![1f32; len]);
        let mut x = Tensor::from_data(&[1, LATENT, len], noise(LATENT * len));
        let total = NdTensor::from_data([1], vec![STEPS as f32]);
        for i in 0..STEPS {
            let step = NdTensor::from_data([1], vec![i as f32]);
            x = self.run(
                2,
                vec![
                    ("noisy_latent", x.view().into()),
                    ("text_emb", emb.view().into()),
                    ("style_ttl", sound.view().into()),
                    ("latent_mask", mask.view().into()),
                    ("text_mask", text_mask.view().into()),
                    ("current_step", step.view().into()),
                    ("total_step", total.view().into()),
                ],
            )?;
        }
        let wav = self.run(3, vec![("latent", x.view().into())])?;
        let v: Vec<f32> = wav.iter().copied().take((secs * RATE as f32) as usize).collect();
        if v.iter().any(|x| !x.is_finite()) {
            return Err("odd output".into());
        }
        Ok(v)
    }
}

fn noise(n: usize) -> Vec<f32> {
    let mut r = rand::thread_rng();
    (0..n)
        .map(|_| {
            let (a, b): (f32, f32) = (r.gen_range(1e-7..1.0), r.gen_range(0.0..std::f32::consts::TAU));
            (-2.0 * a.ln()).sqrt() * b.cos()
        })
        .collect()
}

/// Text the way the model learned it: letters apart from their accents, plain
/// punctuation, an end, and the language around it.
fn letters(text: &str, lang: &str) -> String {
    let mut s = String::with_capacity(text.len() + 16);
    for c in text.nfkd() {
        match c {
            '–' | '—' | '‑' => s.push('-'),
            '“' | '”' | '„' | '«' | '»' => s.push('"'),
            '‘' | '’' | '´' | '`' => s.push('\''),
            '_' | '[' | ']' | '|' | '/' | '#' | '→' | '←' | '\\' | '♥' | '☆' | '♡' | '©' | '™' => s.push(' '),
            c if c.is_control() => s.push(' '),
            c => s.push(c),
        }
    }
    let mut s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if !s.ends_with(['.', '!', '?', ';', ':', ',', '\'', '"', ')', '…']) {
        s.push('.');
    }
    format!("<{lang}>{s}</{lang}>")
}

/// Ready for the air: even, close and as loud as the music around it.
pub fn on_air(x: &[f32]) -> Vec<f32> {
    use crate::transition::Biquad;
    let mut low = Biquad::default();
    low.set_highpass(85.0, RATE as f32);
    let mut air = Biquad::default();
    air.set_high_shelf(3200.0, 3.0, RATE as f32);
    let mut v: Vec<f32> = x.iter().map(|s| air.process(low.process(*s))).collect();
    // Quiet syllables come up to the loud ones.
    let (up, down) = (1.0 - (-1.0 / (0.004 * RATE as f32)).exp(), 1.0 - (-1.0 / (0.12 * RATE as f32)).exp());
    let mut level = 0f32;
    let top = v.iter().fold(0f32, |m, s| m.max(s.abs())).max(1e-4);
    for s in &mut v {
        let a = s.abs() / top;
        level += (a - level) * if a > level { up } else { down };
        let over = (level / 0.12).max(1.0);
        *s = *s / top * over.powf(-0.6);
    }
    let loud: Vec<f32> = v.chunks(2205).map(|c| c.iter().map(|s| s * s).sum::<f32>() / c.len() as f32).filter(|e| *e > 1e-4).collect();
    let rms = (loud.iter().sum::<f32>() / loud.len().max(1) as f32).sqrt().max(1e-4);
    let gain = 0.2 / rms;
    let mut out = Vec::with_capacity(v.len() * 2);
    for s in v {
        let s = (s * gain).tanh() * 0.95;
        out.extend([s, s]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_as_learned() {
        assert_eq!(letters("Știi  „asta” – bine", "ro"), "<ro>S\u{326}tii \"asta\" - bine.</ro>");
        assert_eq!(letters("Go!", "en"), "<en>Go!</en>");
    }

    #[test]
    fn loud_enough() {
        let x: Vec<f32> = (0..RATE as usize).map(|i| (i as f32 * 0.03).sin() * if i % 20000 < 10000 { 0.02 } else { 0.2 }).collect();
        let y = on_air(&x);
        assert_eq!(y.len(), x.len() * 2);
        assert!(y.iter().all(|v| v.abs() <= 0.95));
        let rms = (y.iter().map(|v| v * v).sum::<f32>() / y.len() as f32).sqrt();
        assert!((0.1..0.3).contains(&rms), "{rms}");
    }

    /// `TARN_SPEECH_TAR=file cargo test … -- --ignored unpacks`
    #[test]
    #[ignore = "needs the downloaded archive"]
    fn unpacks() {
        let dir = std::env::temp_dir().join(format!("tarn-speech-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let t = std::time::Instant::now();
        unpack(Path::new(&std::env::var("TARN_SPEECH_TAR").unwrap()), &dir).unwrap();
        eprintln!("unpacked in {:?}", t.elapsed());
        assert!(Speaker::open_in(&dir).is_ok());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// `TARN_SPEECH=dir TARN_SAY=text cargo test … -- --ignored says`
    #[test]
    #[ignore = "needs the model"]
    fn says() {
        let dir = std::env::var("TARN_SPEECH").unwrap();
        let text = std::env::var("TARN_SAY").unwrap();
        let t = std::time::Instant::now();
        let s = Speaker::open_in(Path::new(&dir)).unwrap();
        let lang = std::env::var("TARN_SAY_LANG").unwrap_or("ro".into());
        let voice = std::env::var("TARN_SAY_VOICE").ok().and_then(|v| v.parse().ok()).unwrap_or(8);
        let x = on_air(&s.say(&text, &lang, voice).unwrap());
        eprintln!("{:.1} s in {:?}", x.len() as f32 / 2.0 / RATE as f32, t.elapsed());
        let raw: Vec<u8> = x.iter().flat_map(|v| ((v * 32767.0) as i16).to_le_bytes()).collect();
        std::fs::write("/tmp/dj/say.raw", raw).unwrap();
    }
}
