//! Music files already on this computer (the "Local files" page).
//!
//! The user picks folders; a background scan lists what Tarn can decode and
//! keeps the result in `local-files.json` in the data dir. Every file gets an
//! id made from its path (`local:<hash>`), and [`crate::cache::AudioCache`]
//! resolves those ids here, so the player and AutoMix treat a local song like
//! a downloaded one.
//!
//! The user's files are only ever opened for reading. Nothing in here writes,
//! moves or deletes outside Tarn's own data dir, and neither a path nor a
//! local id is sent to anybody (see [`is_local`] and [`for_remote`]).

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Seek;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, UNIX_EPOCH};

use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::{MetadataOptions, MetadataRevision, StandardTagKey, StandardVisualKey};
use symphonia::core::probe::Hint;

use crate::models::Track;

const PREFIX: &str = "local:";
const COVER_PREFIX: &str = "local-cover:";
const FILE: &str = "local-files.json";
const COVERS: &str = "local-covers";
const EXTENSIONS: [&str; 8] = ["mp3", "m4a", "aac", "flac", "ogg", "oga", "wav", "wave"];
/// A song is played from memory, so a huge file is left out.
const MAX_BYTES: u64 = 1024 * 1024 * 1024;
const MIN_BYTES: u64 = 64;
/// Embedded art is stored no larger than this (px).
const COVER_SIZE: u32 = 800;
const MAX_DEPTH: usize = 64;
/// How often a long first scan shows what it found so far.
const PUBLISH_EVERY: Duration = Duration::from_secs(4);

/// Shown when a song's file is gone.
pub const MISSING: &str = "This file is missing or was moved";
/// Shown for actions that only exist on YouTube.
pub const YT_ONLY: &str = "Not available for local files";

// ---- ids ------------------------------------------------------------------

/// A song from the user's own files. Its id means nothing outside this
/// computer: never send it anywhere.
pub fn is_local(id: &str) -> bool {
    id.starts_with(PREFIX)
}

/// Guard for everything that sends a video id to YouTube.
pub fn youtube_only(id: &str) -> anyhow::Result<()> {
    if is_local(id) {
        anyhow::bail!(YT_ONLY)
    }
    Ok(())
}

/// Windows paths ignore case, so the same file always gets the same id.
fn norm(path: &str) -> String {
    if cfg!(windows) {
        path.replace('/', "\\").to_lowercase()
    } else {
        path.to_string()
    }
}

fn short_hash(bytes: &[u8]) -> String {
    hex::encode(&Sha256::digest(bytes)[..16])
}

fn id_for(path: &str) -> String {
    format!("{PREFIX}{}", short_hash(norm(path).as_bytes()))
}

fn under(path: &str, folder: &str) -> bool {
    Path::new(&norm(path)).starts_with(norm(folder))
}

/// A track as the phone remote may see it: no local id, no local cover.
/// Stays the same for as long as Tarn runs, so the page can tell songs apart.
pub fn for_remote(t: &Track) -> Cow<'_, Track> {
    static SALT: OnceLock<[u8; 16]> = OnceLock::new();
    if !is_local(&t.id) {
        return Cow::Borrowed(t);
    }
    let mut b = SALT.get_or_init(rand::random).to_vec();
    b.extend_from_slice(t.id.as_bytes());
    Cow::Owned(Track { id: format!("file-{}", &short_hash(&b)[..12]), cover: None, ..t.clone() })
}

// ---- store ----------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Entry {
    path: String,
    size: u64,
    mtime: u64,
    #[serde(default)]
    album_artist: String,
    #[serde(default)]
    disc: u32,
    #[serde(default)]
    no: u32,
    /// Tags not read: the file is still in the cloud (OneDrive and similar).
    #[serde(default)]
    unread: bool,
    track: Track,
}

#[derive(Default, Serialize, Deserialize)]
struct Data {
    folders: Vec<String>,
    files: Vec<Entry>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Folder {
    pub path: String,
    pub songs: usize,
    /// Could not be read in the last scan (unplugged drive, deleted folder).
    pub missing: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub folders: Vec<Folder>,
    pub scanning: bool,
    pub done: usize,
    pub total: usize,
    /// Audio files the last scan could not read or decode.
    pub skipped: usize,
}

#[derive(Default)]
struct State {
    folders: Vec<Folder>,
    files: HashMap<String, Entry>,
    /// Sorted for the page: artist, album, track number.
    list: Arc<Vec<Track>>,
    skipped: usize,
}

#[derive(Default)]
struct Run {
    on: bool,
    again: bool,
    done: usize,
    total: usize,
}

type Notify = Box<dyn Fn() + Send + Sync>;

struct Store {
    dir: PathBuf,
    state: RwLock<State>,
    run: Mutex<Run>,
    /// One writer of `local-files.json` at a time.
    io: Mutex<()>,
    notify: Notify,
}

static STORE: RwLock<Option<Arc<Store>>> = RwLock::new(None);

fn store() -> Option<Arc<Store>> {
    STORE.read().clone()
}

/// Load the list. `notify` runs when it changed or a scan moved on.
pub fn init(data_dir: &Path, notify: impl Fn() + Send + Sync + 'static) {
    *STORE.write() = Some(Arc::new(Store::open(data_dir, Box::new(notify))));
}

pub fn status() -> Status {
    store().map(|s| s.status()).unwrap_or_default()
}

pub fn tracks() -> Arc<Vec<Track>> {
    store().map(|s| s.state.read().list.clone()).unwrap_or_default()
}

/// Remember folders and scan them. Returns how many were new.
pub fn add_folders(paths: &[PathBuf]) -> usize {
    let Some(s) = store() else { return 0 };
    let n = s.add(paths);
    if n > 0 {
        s.start_scan();
    }
    n
}

/// Forget a folder and its songs. The files stay where they are.
pub fn remove_folder(path: &str) {
    let Some(s) = store() else { return };
    s.remove(path);
    std::thread::spawn(move || s.save());
}

pub fn rescan() {
    if let Some(s) = store() {
        s.start_scan();
    }
}

/// Take in a file Tarn just made, remembering its folder, and give it back as a
/// song. Waits for the scan; None when that takes too long.
#[cfg(feature = "stems")]
pub(crate) fn adopt(path: &Path) -> Option<Track> {
    let s = store()?;
    let p = path.to_str()?;
    let known = s.state.read().folders.iter().any(|f| under(p, &f.path));
    if !known {
        s.add(&[path.parent()?.to_path_buf()]);
    }
    s.start_scan();
    let id = id_for(p);
    for _ in 0..200 {
        std::thread::sleep(Duration::from_millis(100));
        if let Some(t) = s.state.read().list.iter().find(|t| t.id == id) {
            return Some(t.clone());
        }
    }
    None
}

/// The file behind a local id, whether or not it is still there.
fn path_of(id: &str) -> Option<PathBuf> {
    store()?.state.read().files.get(id).map(|e| PathBuf::from(&e.path))
}

/// True while the file behind a local id is there to play.
pub fn exists(id: &str) -> bool {
    path_of(id).and_then(|p| fs::metadata(p).ok()).is_some_and(|m| m.is_file() && m.len() > MIN_BYTES)
}

/// The whole file, for playing or measuring.
pub fn read(id: &str) -> Option<Vec<u8>> {
    let path = path_of(id)?;
    let len = fs::metadata(&path).ok()?.len();
    if !(MIN_BYTES..=MAX_BYTES).contains(&len) {
        return None;
    }
    fs::read(path).ok()
}

/// Length in seconds, from the scan or else from the file itself.
pub fn duration(id: &str) -> Option<f64> {
    let known = store()?.state.read().files.get(id)?.track.duration;
    match known.filter(|d| *d > 0) {
        Some(d) => Some(d as f64),
        None => crate::decode::file_duration(&path_of(id)?),
    }
}

// ---- covers ---------------------------------------------------------------

pub fn is_cover(src: &str) -> bool {
    src.starts_with(COVER_PREFIX)
}

fn cover_file(dir: &Path, src: &str) -> Option<PathBuf> {
    // The name is always a hash: anything else could point outside the folder.
    let name = src.strip_prefix(COVER_PREFIX)?;
    let ok = name.len() == 32 && name.bytes().all(|b| b.is_ascii_hexdigit());
    ok.then(|| dir.join(COVERS).join(format!("{name}.jpg")))
}

/// Tarn's copy of a local song's art, if it has one.
pub fn cover_path(src: &str) -> Option<PathBuf> {
    cover_file(&store()?.dir, src).filter(|p| p.is_file())
}

/// Art scaled to `px` for a small spot, written to `out` the first time.
/// Decoded pictures stay in memory, so a long list must not use the large one.
pub fn cover_thumb(src: &str, px: u32, out: &Path) -> Option<PathBuf> {
    let full = cover_path(src)?;
    if px >= COVER_SIZE / 2 {
        return Some(full);
    }
    if !out.is_file() {
        let img = image::open(&full).ok()?.thumbnail(px, px).to_rgb8();
        let mut jpg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpg, 88).encode_image(&img).ok()?;
        let tmp = out.with_extension("part");
        fs::write(&tmp, jpg).ok()?;
        fs::rename(&tmp, out).ok()?;
    }
    Some(out.to_path_buf())
}

/// A cover for the system's media controls: local art as a `file://` url.
pub fn media_cover(cover: Option<&str>) -> Option<String> {
    let c = cover?;
    if !is_cover(c) {
        return Some(c.to_string());
    }
    let p = cover_path(c)?;
    if cfg!(windows) {
        // Handed to Windows as a plain path once `file://` is cut off.
        Some(format!("file://{}", p.display()))
    } else {
        url::Url::from_file_path(p).ok().map(String::from)
    }
}

/// Keep embedded art in the data dir, once per picture.
fn save_cover(dir: &Path, data: &[u8]) -> Option<String> {
    let src = format!("{COVER_PREFIX}{}", short_hash(data));
    let file = cover_file(dir, &src)?;
    if file.is_file() {
        return Some(src);
    }
    let mut img = image::ImageReader::new(std::io::Cursor::new(data)).with_guessed_format().ok()?.decode().ok()?;
    if img.width().max(img.height()) > COVER_SIZE {
        img = img.thumbnail(COVER_SIZE, COVER_SIZE);
    }
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88).encode_image(&img.to_rgb8()).ok()?;
    fs::create_dir_all(file.parent()?).ok()?;
    let tmp = file.with_extension("part");
    fs::write(&tmp, out).ok()?;
    fs::rename(&tmp, &file).ok()?;
    Some(src)
}

// ---- tags -----------------------------------------------------------------

#[derive(Default, Debug)]
struct Tags {
    title: String,
    artists: Vec<String>,
    album: String,
    album_artist: String,
    disc: u32,
    no: u32,
    duration: Option<f64>,
    cover: Option<Vec<u8>>,
}

enum Tagged {
    Song(Box<Tags>),
    /// Not something Tarn can play.
    Unsupported,
    /// Could not be opened right now (in use, no permission).
    Locked,
}

impl Tags {
    /// Take what is still missing from one block of tags.
    fn absorb(&mut self, rev: &MetadataRevision) {
        let mut artists = Vec::new();
        for t in rev.tags() {
            let text: String = t.value.to_string().trim_matches(['\0', ' ', '\n', '\r', '\t']).chars().take(300).collect();
            if text.is_empty() {
                continue;
            }
            // "3/12" is track 3.
            let num = || text.split('/').next().and_then(|n| n.trim().parse().ok()).unwrap_or(0);
            match t.std_key {
                Some(StandardTagKey::TrackTitle) if self.title.is_empty() => self.title = text,
                Some(StandardTagKey::Artist) => {
                    artists.extend(text.split(['\0', ';']).map(|a| a.trim().to_string()).filter(|a| !a.is_empty()))
                }
                Some(StandardTagKey::Album) if self.album.is_empty() => self.album = text,
                Some(StandardTagKey::AlbumArtist) if self.album_artist.is_empty() => self.album_artist = text,
                Some(StandardTagKey::TrackNumber) if self.no == 0 => self.no = num(),
                Some(StandardTagKey::DiscNumber) if self.disc == 0 => self.disc = num(),
                _ => {}
            }
        }
        if self.artists.is_empty() {
            self.artists = artists;
        }
        if self.cover.is_none() {
            let pics = rev.visuals();
            let pic = pics.iter().find(|v| v.usage == Some(StandardVisualKey::FrontCover)).or(pics.first());
            self.cover = pic.map(|v| v.data.to_vec());
        }
    }
}

/// Read tags and length, and make sure the audio really decodes.
fn read_tags(path: &Path) -> Tagged {
    let Ok(mut file) = fs::File::open(path) else { return Tagged::Locked };
    let guessed = crate::decode::mp3_length_is_guessed(&mut file);
    if file.seek(std::io::SeekFrom::Start(0)).is_err() {
        return Tagged::Locked;
    }
    let size = file.metadata().map(|m| m.len()).unwrap_or(0);
    let mut hint = Hint::new();
    if let Some(e) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(e);
    }
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let opts = FormatOptions { enable_gapless: !guessed, ..Default::default() };
    let Ok(mut probed) = symphonia::default::get_probe().format(&hint, mss, &opts, &MetadataOptions::default()) else {
        return Tagged::Unsupported;
    };
    let mut tags = Tags::default();
    if let Some(rev) = probed.format.metadata().skip_to_latest() {
        tags.absorb(rev);
    }
    if let Some(mut m) = probed.metadata.get() {
        if let Some(rev) = m.skip_to_latest() {
            tags.absorb(rev);
        }
    }
    let Some(track) = probed.format.tracks().iter().find(|t| t.codec_params.codec != CODEC_TYPE_NULL).cloned() else {
        return Tagged::Unsupported;
    };
    let p = &track.codec_params;
    let Ok(mut dec) = symphonia::default::get_codecs().make(p, &DecoderOptions::default()) else {
        return Tagged::Unsupported;
    };
    // The length in the header; a streamed MP4 says 0. When there is none to
    // trust, the file is read to the end and its ticks are counted.
    let length = p.n_frames.unwrap_or(0);
    let mut trusted = length > 0 && !guessed;
    let mut ticks = 0u64;
    let mut sizes: Vec<u64> = Vec::new();
    let mut decoded = false;
    let mut bad = 0;
    while let Ok(packet) = probed.format.next_packet() {
        if packet.track_id() != track.id {
            continue;
        }
        ticks += packet.dur;
        if !decoded {
            match dec.decode(&packet) {
                Ok(b) => decoded = b.frames() > 0,
                Err(SymError::DecodeError(_)) if bad < 24 => bad += 1,
                Err(_) => return Tagged::Unsupported,
            }
        }
        if !trusted && length > 0 && sizes.len() < 100 {
            // A guess is right when the bitrate is fixed and fits the file size.
            sizes.push(packet.buf().len() as u64);
            if sizes.len() == 100 {
                let fits = size * 100 * packet.dur / sizes.iter().sum::<u64>().max(1);
                let steady = sizes.iter().max().zip(sizes.iter().min()).is_some_and(|(a, b)| a - b <= 1);
                trusted = steady && fits.abs_diff(length) * 50 < fits;
            }
        }
        if decoded && trusted {
            break;
        }
    }
    if !decoded {
        return Tagged::Unsupported;
    }
    let ticks = if trusted { length } else { ticks };
    tags.duration = match (p.time_base, p.sample_rate) {
        (Some(tb), _) => {
            let t = tb.calc_time(ticks);
            Some(t.seconds as f64 + t.frac)
        }
        (None, Some(sr)) if sr > 0 => Some(ticks as f64 / sr as f64),
        _ => None,
    };
    Tagged::Song(Box::new(tags))
}

// ---- scan -----------------------------------------------------------------

struct Found {
    path: String,
    size: u64,
    mtime: u64,
    /// Reading it would download it first.
    cloud: bool,
}

#[cfg(windows)]
fn in_cloud(m: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    // OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS
    m.file_attributes() & (0x1000 | 0x4_0000 | 0x40_0000) != 0
}

#[cfg(not(windows))]
fn in_cloud(_: &fs::Metadata) -> bool {
    false
}

fn is_audio(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| EXTENSIONS.contains(&e.to_lowercase().as_str()))
}

/// Every audio file under `root`, and the folders that could not be read.
/// `skip` is Tarn's own data dir: its cached songs are not the user's files.
fn walk(root: &Path, skip: &Path) -> (Vec<Found>, Vec<String>) {
    let real = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let skip = real(skip);
    let mut files = Vec::new();
    let mut unread = Vec::new();
    // Links can point back up: each real folder is visited once.
    let mut seen = HashSet::new();
    let mut stack = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        let at = real(&dir);
        if at == skip || !seen.insert(at) {
            continue;
        }
        let Ok(rd) = fs::read_dir(&dir) else {
            unread.extend(dir.to_str().map(String::from));
            continue;
        };
        for e in rd {
            let Ok(e) = e else {
                unread.extend(dir.to_str().map(String::from));
                continue;
            };
            let name = e.file_name();
            let name = name.to_string_lossy();
            // Hidden files, macOS "._" leftovers and the recycle bin.
            if name.starts_with('.') || name.eq_ignore_ascii_case("$RECYCLE.BIN") {
                continue;
            }
            let path = e.path();
            let link = e.file_type().is_ok_and(|t| t.is_symlink());
            let Ok(m) = (if link { fs::metadata(&path) } else { e.metadata() }) else { continue };
            if m.is_dir() {
                if depth < MAX_DEPTH {
                    stack.push((path, depth + 1));
                }
            } else if m.is_file() && is_audio(&path) {
                let Some(p) = path.to_str() else { continue };
                let mtime = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok());
                files.push(Found {
                    path: p.to_string(),
                    size: m.len(),
                    mtime: mtime.map(|d| d.as_millis() as u64).unwrap_or(0),
                    cloud: in_cloud(&m),
                });
            }
        }
    }
    (files, unread)
}

impl Store {
    fn open(dir: &Path, notify: Notify) -> Self {
        let data: Data = fs::read(dir.join(FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let s = Self { dir: dir.to_path_buf(), state: Default::default(), run: Default::default(), io: Mutex::new(()), notify };
        {
            let mut st = s.state.write();
            st.folders = data.folders.into_iter().map(|path| Folder { path, ..Default::default() }).collect();
            st.files = data.files.into_iter().map(|e| (e.track.id.clone(), e)).collect();
            st.refresh();
        }
        s
    }

    fn status(&self) -> Status {
        let st = self.state.read();
        let r = self.run.lock();
        Status { folders: st.folders.clone(), scanning: r.on, done: r.done, total: r.total, skipped: st.skipped }
    }

    fn save(&self) {
        let _one = self.io.lock();
        let json = {
            let st = self.state.read();
            serde_json::to_vec(&Data {
                folders: st.folders.iter().map(|f| f.path.clone()).collect(),
                files: st.files.values().cloned().collect(),
            })
        };
        let tmp = self.dir.join(format!("{FILE}.tmp"));
        let res = json.map_err(std::io::Error::other).and_then(|j| fs::write(&tmp, j)).and_then(|_| fs::rename(&tmp, self.dir.join(FILE)));
        if let Err(e) = res {
            eprintln!("local files: could not save the list: {}", e.kind());
        }
    }

    fn add(&self, paths: &[PathBuf]) -> usize {
        let mut n = 0;
        let mut st = self.state.write();
        for p in paths.iter().filter_map(|p| p.to_str()) {
            if !st.folders.iter().any(|f| norm(&f.path) == norm(p)) {
                st.folders.push(Folder { path: p.to_string(), ..Default::default() });
                n += 1;
            }
        }
        n
    }

    fn remove(&self, path: &str) {
        let mut st = self.state.write();
        st.folders.retain(|f| f.path != path);
        st.drop_strays();
        st.refresh();
    }

    fn start_scan(self: &Arc<Self>) {
        {
            let mut r = self.run.lock();
            if r.on {
                r.again = true;
                return;
            }
            *r = Run { on: true, ..Default::default() };
        }
        let me = self.clone();
        let spawned = std::thread::Builder::new().name("tarn-local-scan".into()).spawn(move || {
            loop {
                me.scan();
                let mut r = me.run.lock();
                if !r.again {
                    r.on = false;
                    break;
                }
                r.again = false;
            }
            (me.notify)();
        });
        if spawned.is_err() {
            self.run.lock().on = false;
        }
    }

    /// One pass over every folder. Files that did not change are not read again.
    fn scan(&self) {
        let (roots, old) = {
            let st = self.state.read();
            (st.folders.iter().map(|f| f.path.clone()).collect::<Vec<_>>(), st.files.clone())
        };
        let mut files = Vec::new();
        let mut unread = Vec::new();
        let mut seen = HashSet::new();
        for r in &roots {
            let (f, u) = walk(Path::new(r), &self.dir);
            files.extend(f.into_iter().map(|f| (id_for(&f.path), f)).filter(|(id, _)| seen.insert(id.clone())));
            unread.extend(u);
        }
        {
            let mut r = self.run.lock();
            r.done = 0;
            r.total = files.len();
        }
        (self.notify)();

        let mut fresh = HashMap::new();
        let mut skipped = 0;
        let (mut shown, mut told) = (Instant::now(), Instant::now());
        for (i, (id, f)) in files.iter().enumerate() {
            match self.entry(id, f, old.get(id)) {
                Some(e) => drop(fresh.insert(id.clone(), e)),
                None => skipped += 1,
            }
            self.run.lock().done = i + 1;
            if shown.elapsed() > PUBLISH_EVERY {
                let mut st = self.state.write();
                st.files.extend(fresh.iter().map(|(k, v)| (k.clone(), v.clone())));
                st.drop_strays();
                st.refresh();
                drop(st);
                self.save();
                shown = Instant::now();
            }
            if told.elapsed() > Duration::from_millis(300) {
                told = Instant::now();
                (self.notify)();
            }
        }
        // A drive that is not plugged in keeps its songs in the list.
        for (id, e) in old {
            if unread.iter().any(|d| under(&e.path, d)) {
                fresh.entry(id).or_insert(e);
            }
        }
        {
            let mut st = self.state.write();
            st.files = fresh;
            st.skipped = skipped;
            for f in &mut st.folders {
                f.missing = unread.contains(&f.path);
            }
            // A folder may have been removed while this ran.
            st.drop_strays();
            st.refresh();
        }
        self.save();
        self.drop_old_covers();
    }

    fn entry(&self, id: &str, f: &Found, old: Option<&Entry>) -> Option<Entry> {
        if !(MIN_BYTES + 1..=MAX_BYTES).contains(&f.size) {
            return None;
        }
        if let Some(o) = old.filter(|o| o.size == f.size && o.mtime == f.mtime && (!o.unread || f.cloud)) {
            let art = o.track.cover.as_deref().and_then(|c| cover_file(&self.dir, c));
            if art.is_none_or(|p| p.is_file()) {
                return Some(o.clone());
            }
        }
        let path = Path::new(&f.path);
        let tags = if f.cloud {
            Tags::default()
        } else {
            // A damaged file must not stop the scan of the others.
            match std::panic::catch_unwind(|| read_tags(path)) {
                Ok(Tagged::Song(t)) => *t,
                Ok(Tagged::Locked) => return old.cloned(),
                Ok(Tagged::Unsupported) | Err(_) => return None,
            }
        };
        let some = |s: &str| Some(s.to_string()).filter(|s| !s.is_empty());
        let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        Some(Entry {
            path: f.path.clone(),
            size: f.size,
            mtime: f.mtime,
            disc: tags.disc,
            no: tags.no,
            unread: f.cloud,
            track: Track {
                id: id.to_string(),
                title: some(&tags.title).unwrap_or(name),
                artists: if tags.artists.is_empty() { some(&tags.album_artist).into_iter().collect() } else { tags.artists },
                album: some(&tags.album),
                duration: tags.duration.map(|d| d.round() as u32).filter(|d| *d > 0),
                cover: tags.cover.as_deref().and_then(|c| save_cover(&self.dir, c)),
                ..Default::default()
            },
            album_artist: tags.album_artist,
        })
    }

    /// Delete stored art no song uses any more (only in Tarn's own folder).
    fn drop_old_covers(&self) {
        let used: HashSet<PathBuf> = {
            let st = self.state.read();
            st.files.values().filter_map(|e| cover_file(&self.dir, e.track.cover.as_deref()?)).collect()
        };
        for e in fs::read_dir(self.dir.join(COVERS)).into_iter().flatten().flatten() {
            if !used.contains(&e.path()) {
                let _ = fs::remove_file(e.path());
            }
        }
    }
}

impl State {
    /// Forget songs that are in none of the folders.
    fn drop_strays(&mut self) {
        let folders = &self.folders;
        self.files.retain(|_, e| folders.iter().any(|f| under(&e.path, &f.path)));
    }

    /// Rebuild the sorted list and the song count of each folder.
    fn refresh(&mut self) {
        let mut v: Vec<(&Entry, String, String)> = self
            .files
            .values()
            .map(|e| {
                let by = Some(&e.album_artist).filter(|a| !a.is_empty()).or(e.track.artists.first());
                (e, by.map(|a| a.to_lowercase()).unwrap_or_default(), e.track.album.as_deref().unwrap_or("").to_lowercase())
            })
            .collect();
        v.sort_by(|(a, aa, al), (b, ba, bl)| {
            // Songs without an artist go last.
            (aa.is_empty(), aa, al, a.disc, a.no).cmp(&(ba.is_empty(), ba, bl, b.disc, b.no)).then_with(|| a.path.cmp(&b.path))
        });
        self.list = Arc::new(v.into_iter().map(|(e, ..)| e.track.clone()).collect());
        for f in &mut self.folders {
            f.songs = self.files.values().filter(|e| under(&e.path, &f.path)).count();
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The store is one per process: tests that use it take turns.
    static TURN: Mutex<()> = Mutex::new(());

    pub(crate) struct Fixture {
        _turn: parking_lot::MutexGuard<'static, ()>,
        pub root: PathBuf,
        pub music: PathBuf,
        pub data: PathBuf,
    }

    impl Fixture {
        pub(crate) fn new(tag: &str) -> Self {
            let turn = TURN.lock();
            let root = std::env::temp_dir().join(format!("tarn-local-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            let (music, data) = (root.join("music"), root.join("data"));
            fs::create_dir_all(&music).unwrap();
            fs::create_dir_all(&data).unwrap();
            init(&data, || {});
            Self { _turn: turn, root, music, data }
        }

        pub(crate) fn scan(&self) {
            store().unwrap().scan();
        }

        /// Add a folder and scan it on this thread.
        pub(crate) fn add(&self, dir: &Path) {
            store().unwrap().add(&[dir.to_path_buf()]);
            self.scan();
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            *STORE.write() = None;
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    /// A 16-bit PCM wav of a sine, with RIFF INFO tags.
    pub(crate) fn wav(secs: f32, sr: u32, ch: u16, info: &[(&str, &str)]) -> Vec<u8> {
        let frames = (secs * sr as f32) as usize;
        let mut pcm = Vec::with_capacity(frames * ch as usize * 2);
        for i in 0..frames {
            let v = ((i as f32 * 440. * std::f32::consts::TAU / sr as f32).sin() * 12000.) as i16;
            for _ in 0..ch {
                pcm.extend_from_slice(&v.to_le_bytes());
            }
        }
        let mut list = b"INFO".to_vec();
        for (k, v) in info {
            let mut b = v.as_bytes().to_vec();
            b.push(0);
            list.extend_from_slice(k.as_bytes());
            list.extend_from_slice(&(b.len() as u32).to_le_bytes());
            if b.len() % 2 == 1 {
                b.push(0);
            }
            list.extend_from_slice(&b);
        }
        let mut body = b"WAVEfmt ".to_vec();
        body.extend_from_slice(&16u32.to_le_bytes());
        body.extend_from_slice(&1u16.to_le_bytes());
        body.extend_from_slice(&ch.to_le_bytes());
        body.extend_from_slice(&sr.to_le_bytes());
        body.extend_from_slice(&(sr * ch as u32 * 2).to_le_bytes());
        body.extend_from_slice(&(ch * 2).to_le_bytes());
        body.extend_from_slice(&16u16.to_le_bytes());
        if !info.is_empty() {
            body.extend_from_slice(b"LIST");
            body.extend_from_slice(&(list.len() as u32).to_le_bytes());
            body.extend_from_slice(&list);
        }
        body.extend_from_slice(b"data");
        body.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
        body.extend_from_slice(&pcm);
        let mut out = b"RIFF".to_vec();
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&body);
        out
    }

    fn titles() -> Vec<String> {
        tracks().iter().map(|t| t.title.clone()).collect()
    }

    /// Every file under `dir` with its bytes.
    pub(crate) fn contents(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut out = Vec::new();
        for e in fs::read_dir(dir).unwrap().flatten() {
            if e.path().is_dir() {
                out.extend(contents(&e.path()));
            } else {
                out.push((e.path(), fs::read(e.path()).unwrap()));
            }
        }
        out.sort();
        out
    }

    #[test]
    fn finds_nested_audio_and_ignores_the_rest() {
        let f = Fixture::new("nested");
        let deep = f.music.join("A").join("B");
        fs::create_dir_all(&deep).unwrap();
        fs::write(f.music.join("top.wav"), wav(1.2, 8000, 1, &[])).unwrap();
        fs::write(deep.join("deep.WAV"), wav(1.2, 8000, 2, &[])).unwrap();
        fs::write(f.music.join("notes.txt"), [b'x'; 500]).unwrap();
        fs::write(f.music.join("cover.jpg"), [7; 500]).unwrap();
        // Named like audio, but it is not.
        fs::write(f.music.join("broken.mp3"), vec![0; 5000]).unwrap();
        fs::write(f.music.join("empty.flac"), []).unwrap();
        fs::write(f.music.join("._top.wav"), wav(1.2, 8000, 1, &[])).unwrap();
        let before = contents(&f.music);
        f.add(&f.music);
        assert_eq!(titles(), ["deep", "top"]);
        let st = status();
        assert_eq!((st.skipped, st.done, st.total), (2, 4, 4));
        assert_eq!(st.folders, [Folder { path: f.music.to_str().unwrap().into(), songs: 2, missing: false }]);
        assert_eq!(contents(&f.music), before);
    }

    #[test]
    fn tags_or_else_the_file_name() {
        let f = Fixture::new("tags");
        let tagged = wav(1.0, 8000, 1, &[("INAM", "Song"), ("IART", "Ana; Dan"), ("IPRD", "Record")]);
        fs::write(f.music.join("01.wav"), tagged).unwrap();
        fs::write(f.music.join("My song (live).wav"), wav(2.0, 8000, 1, &[])).unwrap();
        f.add(&f.music);
        let list = tracks();
        assert_eq!(list[0].title, "Song");
        assert_eq!(list[0].artists, ["Ana", "Dan"]);
        assert_eq!(list[0].album.as_deref(), Some("Record"));
        assert_eq!(list[0].duration, Some(1));
        // Nothing to go by: the file name, and last in the list.
        assert_eq!(list[1].title, "My song (live)");
        assert!(list[1].artists.is_empty() && list[1].album.is_none());
        assert_eq!(list[1].duration, Some(2));
    }

    #[test]
    fn mp3_tags_and_cover() {
        use id3::TagLike;
        use mp3lame_encoder::{Builder, FlushNoGap, InterleavedPcm};
        let f = Fixture::new("mp3");
        let mut b = Builder::new().unwrap();
        b.set_num_channels(2).unwrap();
        b.set_sample_rate(44100).unwrap();
        let mut enc = b.build().unwrap();
        let pcm: Vec<i16> = (0..44100 * 2 * 3).map(|i| ((i / 2) as f32 * 0.06).sin() as i16 * 9000).collect();
        let mut mp3 = Vec::with_capacity(mp3lame_encoder::max_required_buffer_size(pcm.len()) + 7200);
        enc.encode_to_vec(InterleavedPcm(&pcm), &mut mp3).unwrap();
        enc.flush_to_vec::<FlushNoGap>(&mut mp3).unwrap();
        let mut art = Vec::new();
        let img = image::RgbImage::from_pixel(1200, 1000, image::Rgb([200, 30, 30]));
        img.write_to(&mut std::io::Cursor::new(&mut art), image::ImageFormat::Png).unwrap();
        for (i, name) in ["b.mp3", "a.mp3"].iter().enumerate() {
            let path = f.music.join(name);
            fs::write(&path, &mp3).unwrap();
            let mut tag = id3::Tag::new();
            tag.set_title(format!("Piesă {}", 2 - i));
            tag.set_artist("Trupa");
            tag.set_album("Disc");
            tag.set_track(2 - i as u32);
            tag.set_total_tracks(9);
            tag.add_frame(id3::frame::Picture {
                mime_type: "image/png".into(),
                picture_type: id3::frame::PictureType::CoverFront,
                description: String::new(),
                data: art.clone(),
            });
            tag.write_to_path(&path, id3::Version::Id3v24).unwrap();
        }
        f.add(&f.music);
        assert_eq!(titles(), ["Piesă 1", "Piesă 2"]);
        let t = &tracks()[0];
        assert_eq!((t.artists[0].as_str(), t.album.as_deref(), t.duration), ("Trupa", Some("Disc"), Some(3)));
        // One picture for both songs, shrunk, in Tarn's folder.
        let cover = cover_path(t.cover.as_deref().unwrap()).unwrap();
        assert!(cover.starts_with(&f.data));
        assert_eq!(fs::read_dir(f.data.join(COVERS)).unwrap().count(), 1);
        let size = image::image_dimensions(&cover).unwrap();
        assert_eq!(size, (800, 667));
        assert!(media_cover(t.cover.as_deref()).unwrap().starts_with("file://"));
        let out = f.root.join("thumb");
        let src = t.cover.as_deref().unwrap();
        assert_eq!(cover_thumb(src, 80, &out).unwrap(), out);
        assert_eq!(image::load_from_memory(&fs::read(&out).unwrap()).unwrap().width(), 80);
        assert_eq!(cover_thumb(src, 1200, &out).unwrap(), cover);
        // No song uses it any more: only the stored copy goes.
        remove_folder(f.music.to_str().unwrap());
        f.scan();
        assert_eq!(fs::read_dir(f.data.join(COVERS)).unwrap().count(), 0);
        assert_eq!(contents(&f.music).len(), 2);
    }

    /// The other formats need an encoder; skipped where ffmpeg is missing.
    #[test]
    fn flac_ogg_and_m4a() {
        let f = Fixture::new("formats");
        let src = f.root.join("src.wav");
        fs::write(&src, wav(3.0, 44100, 2, &[])).unwrap();
        let make = |name: &str, args: &[&str]| {
            std::process::Command::new("ffmpeg")
                .args(["-y", "-loglevel", "error", "-i"])
                .arg(&src)
                .args(["-metadata", "title=T", "-metadata", "artist=A", "-metadata", "album=B"])
                .args(args)
                .arg(f.music.join(name))
                .status()
                .is_ok_and(|s| s.success())
        };
        let mut want = Vec::new();
        for (name, args) in [
            ("a.flac", &["-c:a", "flac"][..]),
            ("b.flac", &["-c:a", "flac", "-ar", "96000", "-ac", "6", "-sample_fmt", "s32"][..]),
            ("c.ogg", &["-c:a", "libvorbis"][..]),
            ("d.m4a", &["-c:a", "aac"][..]),
            ("e.aac", &["-c:a", "aac"][..]),
            // No length in the header: it has to be counted.
            ("g.m4a", &["-c:a", "aac", "-movflags", "frag_keyframe+empty_moov"][..]),
            // An old variable bitrate MP3 without a length.
            ("h.mp3", &["-c:a", "libmp3lame", "-q:a", "2", "-write_xing", "0"][..]),
        ] {
            if make(name, args) {
                want.push(name);
            }
        }
        if want.is_empty() {
            eprintln!("skipping: no ffmpeg");
            return;
        }
        // Opus is not supported and must not be listed as if it were.
        let opus = make("f.ogg", &["-c:a", "libopus"]);
        f.add(&f.music);
        eprintln!("checked: {want:?}, opus: {opus}");
        assert_eq!(tracks().len(), want.len());
        assert_eq!(status().skipped, opus as usize);
        for t in tracks().iter() {
            assert_eq!(t.duration, Some(3), "{}", path_of(&t.id).unwrap().display());
            // ADTS has no tags.
            if t.title != "e" {
                assert_eq!((t.title.as_str(), t.artists[0].as_str(), t.album.as_deref()), ("T", "A", Some("B")));
            }
            let body = crate::decode::GrowingBody::from_complete(read(&t.id).unwrap());
            let mut src = crate::decode::open(body, 1.0).expect(&t.title);
            let mut n = 0;
            while let crate::decode::Pull::Sample(_) = src.pull() {
                n += 1;
            }
            let secs = n as f64 / 2. / rodio::Source::sample_rate(&src) as f64;
            assert!((1.7..2.3).contains(&secs), "{secs} s left after a seek to 1 s of 3");
            // What AutoMix and loudness work from.
            let body = crate::decode::GrowingBody::from_complete(read(&t.id).unwrap());
            let a = crate::analysis::measure_body(body).unwrap();
            assert!((2.8..3.2).contains(&a.duration_s) && a.lufs > -40.);
        }
    }

    /// Scan real files: `TARN_MUSIC=<folder> cargo test --lib scan_a_folder -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn scan_a_folder() {
        let dir = PathBuf::from(std::env::var("TARN_MUSIC").expect("TARN_MUSIC"));
        let f = Fixture::new("folder");
        let before = contents(&dir);
        let at = Instant::now();
        f.add(&dir);
        eprintln!("{:?} in {:?}", status(), at.elapsed());
        for t in tracks().iter() {
            let body = crate::decode::GrowingBody::from_complete(read(&t.id).unwrap());
            let head = crate::decode::decode_head_body(body, 20_000);
            eprintln!("{} | {:?} | {:?} | {:?} s | cover {} | {head:?}", t.title, t.artists, t.album, t.duration, t.cover.is_some());
        }
        assert_eq!(contents(&dir), before);
    }

    #[test]
    fn ids_stay_the_same() {
        let f = Fixture::new("ids");
        fs::write(f.music.join("a.wav"), wav(1.0, 8000, 1, &[])).unwrap();
        f.add(&f.music);
        let id = tracks()[0].id.clone();
        assert!(is_local(&id) && id.len() == PREFIX.len() + 32);
        assert!(!id.contains("music"));
        // New tags, same place: same song.
        fs::write(f.music.join("a.wav"), wav(2.0, 8000, 1, &[("INAM", "New")])).unwrap();
        f.scan();
        assert_eq!((tracks()[0].id.clone(), titles()), (id.clone(), vec!["New".to_string()]));
        // And after a restart.
        init(&f.data, || {});
        assert_eq!(tracks()[0].id, id);
        assert_eq!(status().folders[0].songs, 1);
        assert_ne!(id_for("/m/a.wav"), id_for("/m/b.wav"));
        if cfg!(windows) {
            assert_eq!(id_for(r"C:\Music\A.wav"), id_for("c:/music/a.wav"));
        }
    }

    #[test]
    fn removed_files_and_folders_are_forgotten() {
        let f = Fixture::new("removed");
        let (one, two) = (f.music.join("one"), f.music.join("two"));
        fs::create_dir_all(&one).unwrap();
        fs::create_dir_all(&two).unwrap();
        for p in [one.join("a.wav"), one.join("b.wav"), two.join("c.wav")] {
            fs::write(p, wav(1.0, 8000, 1, &[])).unwrap();
        }
        // The second folder is inside the first: no song twice.
        f.add(&f.music);
        f.add(&two);
        assert_eq!(titles(), ["a", "b", "c"]);
        let gone = tracks()[0].id.clone();
        assert!(exists(&gone));
        fs::remove_file(one.join("a.wav")).unwrap();
        assert!(!exists(&gone) && read(&gone).is_none());
        f.scan();
        assert_eq!(titles(), ["b", "c"]);
        remove_folder(f.music.to_str().unwrap());
        assert_eq!(titles(), ["c"]);
        remove_folder(two.to_str().unwrap());
        assert!(tracks().is_empty() && status().folders.is_empty());
        assert!(one.join("b.wav").is_file() && two.join("c.wav").is_file());
    }

    #[test]
    fn an_unplugged_drive_keeps_its_songs() {
        let f = Fixture::new("drive");
        let drive = f.root.join("usb");
        fs::create_dir_all(&drive).unwrap();
        fs::write(drive.join("a.wav"), wav(1.0, 8000, 1, &[])).unwrap();
        f.add(&drive);
        let id = tracks()[0].id.clone();
        fs::rename(&drive, f.root.join("away")).unwrap();
        f.scan();
        assert_eq!(titles(), ["a"]);
        assert!(status().folders[0].missing && !exists(&id));
        fs::rename(f.root.join("away"), &drive).unwrap();
        f.scan();
        assert!(!status().folders[0].missing && exists(&id));
    }

    #[test]
    fn tarns_own_folder_is_left_out() {
        let f = Fixture::new("own");
        fs::create_dir_all(f.data.join("audio-cache")).unwrap();
        fs::write(f.data.join("audio-cache").join("x.wav"), wav(1.0, 8000, 1, &[])).unwrap();
        fs::write(f.music.join("a.wav"), wav(1.0, 8000, 1, &[])).unwrap();
        f.add(&f.root);
        assert_eq!(titles(), ["a"]);
    }

    #[test]
    fn nothing_local_leaves_the_computer() {
        let f = Fixture::new("private");
        fs::write(f.music.join("a.wav"), wav(1.0, 8000, 1, &[])).unwrap();
        f.add(&f.music);
        let t = tracks()[0].clone();
        assert!(youtube_only(&t.id).is_err());
        assert!(youtube_only("dQw4w9WgXcQ").is_ok() && !is_local("dQw4w9WgXcQ"));
        let shown = for_remote(&t).into_owned();
        assert!(!is_local(&shown.id) && shown.cover.is_none() && shown.title == t.title);
        assert_eq!(for_remote(&t).id, shown.id);
        let yt = Track { id: "dQw4w9WgXcQ".into(), cover: Some("https://x/y.jpg".into()), ..Default::default() };
        assert_eq!(*for_remote(&yt), yt);
        // A cover name from outside cannot reach other files.
        for bad in ["local-cover:../../secret", "local-cover:", "https://x/y.jpg"] {
            assert!(cover_path(bad).is_none());
        }
    }
}
