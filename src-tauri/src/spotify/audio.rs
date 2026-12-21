//! A Spotify song's audio: the encrypted file fetched by librespot, decrypted
//! here, and appended to a [`GrowingBody`] as it arrives, like a YouTube
//! download. Spotify's Vorbis files have one extra page in front (loudness
//! data), which is cut off so the body is a plain Ogg file that symphonia
//! opens; FLAC (lossless) and MP3 files are used as they are. The finished
//! file goes into the audio cache, so a song heard once plays from disk and
//! can be downloaded for offline.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{anyhow, bail, Result};
use librespot_audio::{AudioDecrypt, AudioFile};
use librespot_core::{FileId, Session, SpotifyId, SpotifyUri};
use librespot_metadata::audio::{AudioFileFormat, AudioFiles, AudioItem};

use super::account;
use crate::cache::AudioCache;
use crate::decode::GrowingBody;
use crate::ytm::Stream;

/// Bytes before the Ogg stream in Spotify's Vorbis files.
const OGG_HEADER_END: u64 = 0xa7;

/// Files found for a song: (track id after any regional replacement, files,
/// length in seconds). Kept so `stream` and `start_audio` ask once.
fn files() -> &'static Mutex<HashMap<String, (SpotifyId, AudioFiles, f64)>> {
    static F: OnceLock<Mutex<HashMap<String, (SpotifyId, AudioFiles, f64)>>> = OnceLock::new();
    F.get_or_init(Default::default)
}

async fn lookup(session: &Session, id: &str) -> Result<(SpotifyId, AudioFiles, f64)> {
    if let Some(hit) = files().lock().unwrap().get(id).cloned() {
        return Ok(hit);
    }
    let uri = SpotifyUri::from_uri(id).map_err(|_| anyhow!("Not a Spotify song: {id}"))?;
    let item = AudioItem::get_file(session, uri).await.map_err(|e| anyhow!("Couldn't load the song from Spotify: {e}"))?;
    let item = playable(session, item).await.ok_or_else(|| anyhow!("This song isn't available on Spotify in your country"))?;
    let track: SpotifyId = (&item.track_id).try_into().map_err(|_| anyhow!("Not a Spotify song: {id}"))?;
    let hit = (track, item.files, item.duration_ms as f64 / 1000.0);
    let mut g = files().lock().unwrap();
    if g.len() > 256 {
        g.clear();
    }
    g.insert(id.to_string(), hit.clone());
    Ok(hit)
}

/// The song, or a version Spotify offers in its place in this country.
async fn playable(session: &Session, item: AudioItem) -> Option<AudioItem> {
    if item.availability.is_err() {
        return None;
    }
    if !item.files.is_empty() {
        return Some(item);
    }
    for alt in item.alternatives.map(|a| a.0).unwrap_or_default() {
        if let Ok(a) = AudioItem::get_file(session, alt).await {
            if a.availability.is_ok() && !a.files.is_empty() {
                return Some(a);
            }
        }
    }
    None
}

/// Formats to try, best first for the chosen quality. Ogg Vorbis before
/// MP3: the MP3 copies are not offered to every account. "lossless" tries
/// Spotify's FLAC files first (accounts with Lossless), then the best Vorbis.
fn formats(quality: &str) -> Vec<AudioFileFormat> {
    use AudioFileFormat::*;
    match quality {
        "low" => vec![OGG_VORBIS_96, MP3_96, OGG_VORBIS_160, MP3_160, MP3_256, OGG_VORBIS_320, MP3_320],
        "medium" => vec![OGG_VORBIS_160, MP3_160, OGG_VORBIS_96, MP3_96, MP3_256, OGG_VORBIS_320, MP3_320],
        "lossless" => vec![FLAC_FLAC_24BIT, FLAC_FLAC, OGG_VORBIS_320, MP3_320, MP3_256, OGG_VORBIS_160, MP3_160, OGG_VORBIS_96, MP3_96],
        _ => vec![OGG_VORBIS_320, MP3_320, MP3_256, OGG_VORBIS_160, MP3_160, OGG_VORBIS_96, MP3_96],
    }
}

fn is_lossless(f: AudioFileFormat) -> bool {
    matches!(f, AudioFileFormat::FLAC_FLAC | AudioFileFormat::FLAC_FLAC_24BIT)
}

/// How fast librespot should fetch: about the format's bitrate.
fn bytes_per_second(f: AudioFileFormat) -> usize {
    use AudioFileFormat::*;
    let kbps = match f {
        OGG_VORBIS_96 | MP3_96 => 96,
        OGG_VORBIS_160 | MP3_160 => 160,
        MP3_256 => 256,
        FLAC_FLAC => 1000,
        FLAC_FLAC_24BIT => 1600,
        _ => 320,
    };
    kbps * 1000 / 8
}

/// Spotify refused the audio keys to this account (it does so for some
/// Premium accounts, librespot issue #1649): songs then play from YouTube.
/// Remembered on disk for a while, so each launch doesn't spend seconds
/// being refused again before its first song plays.
static REFUSED: AtomicBool = AtomicBool::new(false);
/// How long a refusal is believed before Spotify is asked again.
const REFUSED_FOR: std::time::Duration = std::time::Duration::from_secs(12 * 3600);

fn refused_path() -> Option<std::path::PathBuf> {
    account::data_dir().ok().map(|d| d.join("audio-refused"))
}

pub fn audio_refused() -> bool {
    if REFUSED.load(Ordering::Relaxed) {
        return true;
    }
    let fresh = refused_path()
        .and_then(|p| std::fs::metadata(p).ok())
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age < REFUSED_FOR);
    if fresh {
        REFUSED.store(true, Ordering::Relaxed);
    }
    fresh
}

fn mark_refused() {
    REFUSED.store(true, Ordering::Relaxed);
    if let Some(p) = refused_path() {
        let _ = std::fs::write(p, b"");
    }
}

/// Signing in again tries Spotify's audio again.
pub(super) fn reset_refused() {
    REFUSED.store(false, Ordering::Relaxed);
    if let Some(p) = refused_path() {
        let _ = std::fs::remove_file(p);
    }
}

/// Songs with no lossless copy this account can open, so "lossless" does not
/// try (and download) again every time.
fn no_lossless() -> &'static Mutex<std::collections::HashSet<String>> {
    static S: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();
    S.get_or_init(Default::default)
}

/// A cached copy is still what the quality setting asks for: with
/// "lossless", a lossy copy of a song that has a lossless one is not.
pub fn cached_ok(id: &str, quality: &str, head: &[u8]) -> bool {
    quality != "lossless" || head.starts_with(b"fLaC") || no_lossless().lock().unwrap().contains(id)
}

/// What the player needs before the audio: where it comes from and how long
/// the song is.
pub async fn stream(id: &str) -> Result<Stream> {
    let session = account::session().await?;
    let (_, _, secs) = lookup(&session, id).await?;
    Ok(Stream {
        url: format!("spotify://{id}"),
        headers: Vec::new(),
        duration: Some(secs),
        source: "spotify",
        mime: None,
        client: "spotify",
        expire: None,
    })
}

/// Start fetching the song and return its body at once; it fills in the
/// background (wait on `wait_ready` before decoding). The whole file is
/// saved to `cache` when it is done.
pub async fn start_audio(id: &str, quality: &str, cache: Option<Arc<AudioCache>>) -> Result<Arc<GrowingBody>> {
    let session = account::session().await?;
    // Spotify gives its audio to Premium accounts only: a Free one plays
    // from YouTube Music (and so without Spotify's ads).
    if session.get_user_attribute("type").is_some_and(|t| t != "premium") {
        mark_refused();
        bail!("Spotify Free doesn't unlock songs for other apps (no audio key)");
    }
    let (track, files, secs) = match lookup(&session, id).await {
        Ok(x) => x,
        Err(e) => {
            // A dropped session fails every request: connect again once.
            account::reset().await;
            let session = account::session().await?;
            lookup(&session, id).await.map_err(|_| e)?
        }
    };
    let session = account::session().await?;
    let wanted: Vec<(AudioFileFormat, FileId)> = formats(quality).into_iter().filter_map(|f| files.get(&f).map(|id| (f, *id))).collect();
    if wanted.is_empty() {
        bail!("This song has no audio Tarn can play");
    }
    if quality == "lossless" && !wanted.iter().any(|(f, _)| is_lossless(*f)) {
        no_lossless().lock().unwrap().insert(id.to_string());
    }
    // The first format that opens, unlocks and decrypts to what it should be.
    let mut last = None;
    let mut opened = None;
    for (format, file) in wanted {
        match open_decrypted(&session, track, file, format).await {
            Ok(f) => {
                opened = Some((format, f));
                break;
            }
            Err(e) => {
                crate::diag::log(format!("spotify {id} {format:?}: {e}"));
                if is_lossless(format) {
                    no_lossless().lock().unwrap().insert(id.to_string());
                }
                // A lossy file refused its key: the account is refused, and
                // every other file would be too (each try takes seconds).
                let refused = !is_lossless(format) && e.to_string().contains("audio key error");
                last = Some(e);
                if refused {
                    break;
                }
            }
        }
    }
    let Some((format, (mut file, len))) = opened else {
        if last.as_ref().is_some_and(|e| e.to_string().contains("audio key error")) {
            mark_refused();
        }
        return Err(last.unwrap_or_else(|| anyhow!("This song has no audio Tarn can play")));
    };
    crate::decode::set_lossless(id, is_lossless(format));
    let body = GrowingBody::new();
    body.set_duration(secs);
    let offset = if AudioFiles::is_ogg_vorbis(format) { OGG_HEADER_END } else { 0 };
    if len > offset {
        body.set_content_len(len - offset);
    }
    let (body2, id) = (body.clone(), id.to_string());
    tokio::task::spawn_blocking(move || {
        match copy(&mut file, offset, &body2, cache.as_deref().map(|c| (c, id.as_str()))) {
            Ok(()) => {
                body2.finish();
                if let Some(c) = cache {
                    if let Err(e) = c.commit(&id, &body2.snapshot()) {
                        crate::diag::log(format!("spotify cache {id}: {e}"));
                    }
                }
            }
            Err(e) => body2.fail(format!("Spotify download stopped: {e}")),
        }
    });
    Ok(body)
}

type Decrypted = AudioDecrypt<AudioFile>;

/// Open one of the song's files, get its key and check that it decrypts to
/// the format it claims (a wrong key would play noise). Returns the file at
/// its start and its length.
async fn open_decrypted(session: &Session, track: SpotifyId, file: FileId, format: AudioFileFormat) -> Result<(Decrypted, u64)> {
    let encrypted = AudioFile::open(session, file, bytes_per_second(format))
        .await
        .map_err(|e| anyhow!("Couldn't download the song from Spotify: {e}"))?;
    let len = encrypted.get_stream_loader_controller().map(|c| c.len() as u64).unwrap_or(0);
    // Spotify refuses keys to free accounts, to some Premium ones, and lossless
    // ones to accounts without Lossless.
    let key = session
        .audio_key()
        .request(track, file)
        .await
        .map_err(|e| anyhow!("Spotify wouldn't unlock this song: {e}"))?;
    let mut f = AudioDecrypt::new(Some(key), encrypted);
    let f = tokio::task::spawn_blocking(move || -> Result<Decrypted> {
        let mut head = [0u8; 4];
        f.read_exact(&mut head)?;
        let expect: &[u8] = if is_lossless(format) {
            b"fLaC"
        } else if AudioFiles::is_ogg_vorbis(format) {
            b"OggS"
        } else {
            &head
        };
        if head != expect {
            bail!("the file didn't decrypt to {format:?}");
        }
        f.seek(SeekFrom::Start(0))?;
        Ok(f)
    })
    .await??;
    Ok((f, len))
}

/// Read the decrypted file from `offset` to the end into `body` (and the
/// cache's part file). Blocks while librespot fetches.
fn copy(file: &mut (impl Read + Seek), offset: u64, body: &GrowingBody, cache: Option<(&AudioCache, &str)>) -> Result<()> {
    file.seek(SeekFrom::Start(offset))?;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            return Ok(());
        }
        body.append(&buf[..n]);
        if let Some((c, id)) = cache {
            let _ = c.append_part(id, &buf[..n]);
        }
    }
}
