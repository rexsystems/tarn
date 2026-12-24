//! Export songs as tagged MP3 files the user can keep outside Tarn.
//!
//! Audio comes from the cache when it's already there (downloaded or simply
//! played recently), otherwise it's fetched like any other stream. The AAC is
//! decoded with symphonia, re-encoded with LAME and written with ID3v2 tags
//! (title / artist / album / cover) to `~/Music/Tarn/<collection>/`.
//!
//! One job runs at a time; exports asked for while one is running queue up
//! behind it. Files that already exist are skipped, so exporting a playlist
//! again only adds the songs that are new since last time.

use std::collections::VecDeque;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{anyhow, Context, Result};
use mp3lame_encoder::{Builder, DualPcm, FlushNoGap, MonoPcm, Quality};
use serde::Serialize;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

use crate::models::Track;

struct Job {
    tracks: Vec<Track>,
    dir: PathBuf,
    /// Album exports get "NN - " prefixes so files sort in album order.
    numbered: bool,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Status {
    pub running: bool,
    /// Songs across every queued job.
    pub total: usize,
    pub done: usize,
    pub skipped: usize,
    pub failed: usize,
    pub current: Option<String>,
    /// Folder of the job in progress (or the last one that finished).
    pub dir: Option<String>,
}

#[derive(Default)]
pub struct Exporter {
    jobs: Mutex<VecDeque<Job>>,
    status: Mutex<Status>,
    cancel: AtomicBool,
    running: AtomicBool,
}

/// `~/Music/Tarn`, falling back to Downloads / home when there is no music dir.
pub fn base_dir() -> PathBuf {
    dirs::audio_dir()
        .or_else(dirs::download_dir)
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Tarn")
}

/// Make a string safe as a file or folder name on every desktop OS.
pub fn sanitize(name: &str) -> String {
    let mut s: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let s = s.trim_matches(|c: char| c == '.' || c == ' ').to_string();
    // Keep well clear of the 255-byte name limit (room for prefix + ".mp3").
    let mut out = String::new();
    for c in s.chars() {
        if out.len() + c.len_utf8() > 180 {
            break;
        }
        out.push(c);
    }
    if out.is_empty() {
        "Untitled".into()
    } else {
        out
    }
}

fn file_name(t: &Track, index: usize, numbered: bool) -> String {
    let base = if t.artists.is_empty() {
        t.title.clone()
    } else {
        format!("{} - {}", t.artists.join(", "), t.title)
    };
    let base = sanitize(&base);
    if numbered {
        format!("{:02} - {base}.mp3", index + 1)
    } else {
        format!("{base}.mp3")
    }
}

impl Exporter {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    pub fn cancel(&self) {
        self.jobs.lock().unwrap().clear();
        if self.running.load(Ordering::Relaxed) {
            self.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Queue an export. `folder` is the collection name (None = loose songs
    /// straight in the base dir). Returns the folder the files will land in.
    pub fn enqueue(&self, tracks: Vec<Track>, folder: Option<&str>, numbered: bool) -> PathBuf {
        let mut dir = base_dir();
        if let Some(f) = folder.filter(|f| !f.trim().is_empty()) {
            dir = dir.join(sanitize(f));
        }
        let mut seen = std::collections::HashSet::new();
        let tracks: Vec<Track> = tracks
            .into_iter()
            .filter(|t| !t.id.is_empty() && !crate::local_files::is_local(&t.id) && seen.insert(t.id.clone()))
            .collect();
        {
            let mut st = self.status.lock().unwrap();
            if !self.running.load(Ordering::Relaxed) {
                *st = Status::default();
            }
            st.total += tracks.len();
        }
        self.jobs.lock().unwrap().push_back(Job {
            tracks,
            dir: dir.clone(),
            numbered,
        });
        dir
    }

    /// Run queued jobs until the queue is empty. Safe to call while running:
    /// the second call returns immediately.
    pub async fn run(
        self: Arc<Self>,
        ytm: Arc<crate::ytm::Ytm>,
        http: reqwest::Client,
        offline: Arc<crate::offline::Offline>,
        emit: Arc<dyn Fn(&Status) + Send + Sync>,
    ) {
        if self.running.swap(true, Ordering::SeqCst) {
            return;
        }
        self.cancel.store(false, Ordering::Relaxed);
        self.status.lock().unwrap().running = true;
        emit(&self.status());
        loop {
            let Some(job) = self.jobs.lock().unwrap().pop_front() else {
                break;
            };
            self.status.lock().unwrap().dir = Some(job.dir.to_string_lossy().into());
            if let Err(e) = std::fs::create_dir_all(&job.dir) {
                eprintln!("[export] mkdir {}: {e}", job.dir.display());
                self.status.lock().unwrap().failed += job.tracks.len();
                emit(&self.status());
                continue;
            }
            for (i, t) in job.tracks.iter().enumerate() {
                if self.cancel.load(Ordering::Relaxed) {
                    break;
                }
                let path = job.dir.join(file_name(t, i, job.numbered));
                if path.is_file() {
                    self.status.lock().unwrap().skipped += 1;
                    emit(&self.status());
                    continue;
                }
                self.status.lock().unwrap().current = Some(t.title.clone());
                emit(&self.status());
                match export_one(&ytm, &http, &offline, t, &path).await {
                    Ok(()) => self.status.lock().unwrap().done += 1,
                    Err(e) => {
                        eprintln!("[export] {} ({}): {e:#}", t.title, t.id);
                        self.status.lock().unwrap().failed += 1;
                    }
                }
                emit(&self.status());
            }
            if self.cancel.load(Ordering::Relaxed) {
                break;
            }
        }
        self.jobs.lock().unwrap().clear();
        {
            let mut st = self.status.lock().unwrap();
            st.running = false;
            st.current = None;
        }
        self.running.store(false, Ordering::SeqCst);
        emit(&self.status());
    }
}

pub(crate) async fn audio_bytes(ytm: &crate::ytm::Ytm, id: &str) -> Result<Vec<u8>> {
    if let Some(b) = ytm.cache.read_complete(id) {
        return Ok(b);
    }
    if ytm.is_offline() {
        return Err(anyhow!("offline and not downloaded"));
    }
    let stream = ytm.stream(id).await.context("resolve stream")?;
    let body = ytm.start_audio(id, &stream).await.context("start download")?;
    body.wait_done().await.context("download")?;
    let bytes = body.snapshot();
    if bytes.len() < 1024 {
        return Err(anyhow!("download came back empty"));
    }
    Ok(bytes)
}

pub(crate) async fn cover_bytes(
    http: &reqwest::Client,
    offline: &crate::offline::Offline,
    url: &str,
) -> Option<Vec<u8>> {
    if !url.starts_with("http") {
        return None;
    }
    let big = crate::ytm::upgrade_cover(url);
    if let Ok(r) = http.get(&big).send().await {
        if r.status().is_success() {
            if let Ok(b) = r.bytes().await {
                crate::netstats::add(crate::netstats::Kind::Images, b.len());
                if b.len() > 64 {
                    return Some(b.to_vec());
                }
            }
        }
    }
    // Offline (or the big size failed): use the copy saved for offline use.
    std::fs::read(offline.cover_path(&crate::offline::cover_key(url)))
        .ok()
        .filter(|b| b.len() > 64)
}

async fn export_one(
    ytm: &crate::ytm::Ytm,
    http: &reqwest::Client,
    offline: &crate::offline::Offline,
    t: &Track,
    path: &Path,
) -> Result<()> {
    let audio = audio_bytes(ytm, &t.id).await?;
    let mut track = t.clone();
    track.ensure_cover();
    let cover = match track.cover.as_deref() {
        Some(u) => cover_bytes(http, offline, u).await,
        None => None,
    };
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || -> Result<()> {
        write_song(&path, &transcode(audio)?, &track, cover)
    })
    .await
    .map_err(|e| anyhow!("encoder task: {e}"))?
}

/// Save an MP3 with its tags, whole or not at all.
pub(crate) fn write_song(path: &Path, mp3: &[u8], track: &Track, cover: Option<Vec<u8>>) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("mkdir {}", dir.display()))?;
    }
    let tmp = path.with_extension("mp3.part");
    std::fs::write(&tmp, mp3).with_context(|| format!("write {}", tmp.display()))?;
    if let Err(e) = write_tags(&tmp, track, cover) {
        eprintln!("[export] tags for {}: {e}", track.id);
    }
    std::fs::rename(&tmp, path).context("rename")
}

fn encoder(channels: usize, rate: u32) -> Result<mp3lame_encoder::Encoder> {
    let mut b = Builder::new().ok_or_else(|| anyhow!("lame init"))?;
    b.set_num_channels(channels as u8).map_err(|e| anyhow!("lame channels: {e}"))?;
    b.set_sample_rate(rate).map_err(|e| anyhow!("lame rate: {e}"))?;
    b.set_brate(mp3lame_encoder::Bitrate::Kbps256).map_err(|e| anyhow!("lame bitrate: {e}"))?;
    b.set_quality(Quality::NearBest).map_err(|e| anyhow!("lame quality: {e}"))?;
    b.build().map_err(|e| anyhow!("lame build: {e}"))
}

/// Samples (-1..1) as a 256 kbps MP3.
#[cfg(feature = "stems")]
pub(crate) fn encode(left: &[f32], right: &[f32], rate: u32) -> Result<Vec<u8>> {
    let mut e = encoder(2, rate)?;
    let mut out = Vec::new();
    for (left, right) in left.chunks(1 << 16).zip(right.chunks(1 << 16)) {
        out.reserve(mp3lame_encoder::max_required_buffer_size(left.len()));
        e.encode_to_vec(DualPcm { left, right }, &mut out).map_err(|e| anyhow!("encode: {e}"))?;
    }
    out.reserve(8192);
    e.flush_to_vec::<FlushNoGap>(&mut out).map_err(|e| anyhow!("flush: {e}"))?;
    Ok(out)
}

/// Decode an AAC/MP4 (or MP3) body and encode it as a 256 kbps MP3.
pub fn transcode(audio: Vec<u8>) -> Result<Vec<u8>> {
    let mss = MediaSourceStream::new(Box::new(Cursor::new(audio)), Default::default());
    let mut hint = Hint::new();
    hint.with_extension("m4a");
    let probed = symphonia::default::get_probe()
        .format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default())
        .map_err(|e| anyhow!("probe: {e}"))?;
    let mut format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or_else(|| anyhow!("no audio track"))?
        .clone();
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| anyhow!("codec: {e}"))?;

    let mut enc: Option<mp3lame_encoder::Encoder> = None;
    let mut channels = 0usize;
    let mut out: Vec<u8> = Vec::new();
    let mut buf: Option<SampleBuffer<f32>> = None;
    let mut buf_frames = 0u64;
    let mut left: Vec<f32> = Vec::new();
    let mut right: Vec<f32> = Vec::new();

    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(SymError::ResetRequired) => break,
            Err(e) => return Err(anyhow!("read: {e}")),
        };
        if packet.track_id() != track.id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            // A damaged frame: skip it rather than drop the whole song.
            Err(SymError::DecodeError(_)) => continue,
            Err(e) => return Err(anyhow!("decode: {e}")),
        };
        let spec = *decoded.spec();
        if enc.is_none() {
            channels = spec.channels.count().clamp(1, 2);
            enc = Some(encoder(channels, spec.rate)?);
        }
        let cap = decoded.capacity() as u64;
        if buf.is_none() || buf_frames < cap {
            buf = Some(SampleBuffer::<f32>::new(cap, spec));
            buf_frames = cap;
        }
        let sb = buf.as_mut().unwrap();
        sb.copy_interleaved_ref(decoded);
        let samples = sb.samples();
        let src_ch = spec.channels.count().max(1);
        let frames = samples.len() / src_ch;
        let e = enc.as_mut().unwrap();
        out.reserve(mp3lame_encoder::max_required_buffer_size(frames));
        if channels == 1 {
            e.encode_to_vec(MonoPcm(&samples[..frames]), &mut out)
                .map_err(|e| anyhow!("encode: {e}"))?;
        } else {
            left.clear();
            right.clear();
            for f in samples.chunks_exact(src_ch) {
                left.push(f[0]);
                right.push(f[1]);
            }
            e.encode_to_vec(DualPcm { left: &left, right: &right }, &mut out)
                .map_err(|e| anyhow!("encode: {e}"))?;
        }
    }
    let mut e = enc.ok_or_else(|| anyhow!("no audio decoded"))?;
    out.reserve(8192);
    e.flush_to_vec::<FlushNoGap>(&mut out)
        .map_err(|e| anyhow!("flush: {e}"))?;
    if out.len() < 1024 {
        return Err(anyhow!("encoded file is empty"));
    }
    Ok(out)
}

fn write_tags(path: &Path, t: &Track, cover: Option<Vec<u8>>) -> Result<()> {
    use id3::{frame, Tag, TagLike, Version};
    let mut tag = Tag::new();
    tag.set_title(t.title.clone());
    if !t.artists.is_empty() {
        tag.set_artist(t.artists.join(", "));
    }
    if let Some(a) = t.album.as_ref().filter(|a| !a.is_empty()) {
        tag.set_album(a.clone());
        if let Some(first) = t.artists.first() {
            tag.set_album_artist(first.clone());
        }
    }
    if !t.id.is_empty() {
        tag.add_frame(frame::Comment {
            lang: "eng".into(),
            description: String::new(),
            text: format!("https://music.youtube.com/watch?v={}", t.id),
        });
    }
    if let Some(data) = cover {
        tag.add_frame(frame::Picture {
            mime_type: crate::offline::sniff_image(&data).into(),
            picture_type: frame::PictureType::CoverFront,
            description: String::new(),
            data,
        });
    }
    tag.write_to_path(path, Version::Id3v24)
        .map_err(|e| anyhow!("{e}"))?;
    Ok(())
}

/// Show a folder in the system file manager.
pub fn reveal(dir: &Path) -> Result<()> {
    #[cfg(target_os = "linux")]
    let mut cmd = std::process::Command::new("xdg-open");
    #[cfg(target_os = "macos")]
    let mut cmd = std::process::Command::new("open");
    #[cfg(windows)]
    let mut cmd = std::process::Command::new("explorer");
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    {
        crate::ytdlp::silence_std(&mut cmd);
        cmd.arg(dir).spawn().context("open folder")?;
        Ok(())
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let _ = dir;
        Err(anyhow!("not supported on this platform"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_names() {
        assert_eq!(sanitize("AC/DC: Back <in> Black?"), "AC_DC_ Back _in_ Black_");
        assert_eq!(sanitize("  ..  "), "Untitled");
        assert_eq!(sanitize("a\tb\nc"), "a b c");
        assert!(sanitize(&"x".repeat(500)).len() <= 180);
    }

    #[test]
    fn names_files() {
        let t = Track {
            id: "x".into(),
            title: "Song".into(),
            artists: vec!["A".into(), "B".into()],
            ..Default::default()
        };
        assert_eq!(file_name(&t, 0, false), "A, B - Song.mp3");
        assert_eq!(file_name(&t, 4, true), "05 - A, B - Song.mp3");
    }

    #[test]
    fn encodes_silence() {
        // Round-trip a tiny generated MP3 through the decoder + encoder.
        let mut b = Builder::new().unwrap();
        b.set_num_channels(2).unwrap();
        b.set_sample_rate(44100).unwrap();
        let mut e = b.build().unwrap();
        let pcm = vec![0.0f32; 44100];
        let mut src = Vec::new();
        src.reserve(mp3lame_encoder::max_required_buffer_size(pcm.len()));
        e.encode_to_vec(DualPcm { left: &pcm, right: &pcm }, &mut src).unwrap();
        src.reserve(8192);
        e.flush_to_vec::<FlushNoGap>(&mut src).unwrap();
        let out = transcode(src).unwrap();
        assert!(out.len() > 1024);
    }
}

#[cfg(test)]
mod sample {
    /// `TARN_EXPORT_SAMPLE=/path/x.m4a cargo test --lib real_sample -- --ignored`
    #[test]
    #[ignore]
    fn real_sample() {
        let p = std::env::var("TARN_EXPORT_SAMPLE").unwrap();
        let out = super::transcode(std::fs::read(&p).unwrap()).unwrap();
        let dst = std::env::temp_dir().join("tarn-export-sample.mp3");
        std::fs::write(&dst, out).unwrap();
        eprintln!("wrote {}", dst.display());
    }
}
