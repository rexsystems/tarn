//! Whisper in a process of its own (`tarn --lyrics-worker`). Reasons: a
//! graphics driver that crashes takes the worker down and not the music, the
//! memory is back the moment it ends, and it can run at a low priority.
//!
//! The parent writes one line of JSON and the song (16 kHz floats) to the
//! worker, and reads JSON lines back: progress, lines as they are heard, and
//! at the end everything with word times. If it dies on the graphics card it
//! is started again on the processor.
//!
//! Where the app is not the one that can start itself like that (tests, the
//! server) the same code runs in place.

use std::io::{BufRead, Read, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::whisper::Seg;

pub const FLAG: &str = "--lyrics-worker";
/// `--lyrics-worker gpu`: say which graphics card there is and exit.
const PROBE: &str = "gpu";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Ask {
    pub model: std::path::PathBuf,
    /// Model id ("fast", ...), for its word-timing preset.
    pub id: String,
    /// Only times are needed, the words are known.
    pub aligning: bool,
    pub gpu: bool,
    /// Known lyrics, word by word, to lead Whisper through a hard song.
    #[serde(default)]
    pub guide: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Say {
    Progress(f32),
    /// A phrase, as soon as it is heard: text, start and end in ms.
    Line(String, u32, u32),
    /// What it runs on.
    On(String),
    Done(Vec<Seg>),
    Failed(String),
}

/// Set by the desktop app: it answers to `FLAG`.
static SPAWNS: AtomicBool = AtomicBool::new(false);

/// Call first thing in `main`. True: this process was a worker and is done.
pub fn worker_main() -> bool {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() != Some(FLAG) {
        SPAWNS.store(true, Ordering::Relaxed);
        return false;
    }
    lower_priority();
    let say = |s: &Say| {
        let mut o = std::io::stdout().lock();
        if serde_json::to_writer(&mut o, s).is_ok() {
            let _ = o.write_all(b"\n");
            let _ = o.flush();
        }
    };
    if args.next().as_deref() == Some(PROBE) {
        say(&Say::On(crate::whisper::gpu_here().unwrap_or_default()));
        return true;
    }
    let r = read_job().and_then(|(ask, pcm)| {
        // The parent stops the work by ending this process.
        crate::whisper::hear(&ask, &pcm, &Arc::new(AtomicBool::new(false)), Arc::new(move |s| say(&s)))
    });
    say(&match r {
        Ok(segs) => Say::Done(segs),
        Err(e) => Say::Failed(e),
    });
    true
}

fn read_job() -> Result<(Ask, Vec<f32>), String> {
    let mut i = std::io::BufReader::with_capacity(1 << 20, std::io::stdin().lock());
    let mut head = String::new();
    i.read_line(&mut head).map_err(|e| e.to_string())?;
    let ask: Ask = serde_json::from_str(&head).map_err(|e| e.to_string())?;
    let mut raw = Vec::new();
    i.read_to_end(&mut raw).map_err(|e| e.to_string())?;
    Ok((ask, raw.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect()))
}

#[cfg(unix)]
fn lower_priority() {
    extern "C" {
        fn nice(inc: i32) -> i32;
    }
    // SAFETY: plain libc call without pointers.
    unsafe { nice(10) };
}

#[cfg(not(unix))]
fn lower_priority() {}

fn command() -> Result<Command, String> {
    let mut c = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    c.arg(FLAG);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
        c.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
    }
    Ok(c)
}

/// Name of the graphics card Whisper can use, if any. Asked once, in a
/// process of its own, because that is where a bad driver shows.
pub fn gpu() -> Option<String> {
    static GPU: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    GPU.get_or_init(|| {
        if !crate::whisper::GPU_BUILD || !SPAWNS.load(Ordering::Relaxed) {
            return None;
        }
        let out = command().ok()?.arg(PROBE).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
        let name = out.status.success().then(|| {
            String::from_utf8_lossy(&out.stdout).lines().find_map(|l| match serde_json::from_str(l) {
                Ok(Say::On(n)) if !n.is_empty() => Some(n),
                _ => None,
            })
        });
        let name = name.flatten();
        crate::diag::log(format!("whisper: graphics card: {}", name.as_deref().unwrap_or("none")));
        name
    })
    .clone()
}

enum End {
    Done(Vec<Seg>),
    Failed(String),
    /// The process went away without an answer.
    Died,
}

/// Listen to a song. Blocks. `say` gets progress and lines on the way.
pub fn listen(mut ask: Ask, pcm: &[f32], cancel: &Arc<AtomicBool>, say: Arc<dyn Fn(Say) + Send + Sync>) -> Result<Vec<Seg>, String> {
    if !SPAWNS.load(Ordering::Relaxed) {
        return crate::whisper::hear(&ask, pcm, cancel, say);
    }
    loop {
        match run(&ask, pcm, cancel, &say)? {
            End::Done(s) => return Ok(s),
            End::Failed(_) | End::Died if ask.gpu && !cancel.load(Ordering::Relaxed) => {
                crate::diag::soft_fail("whisper", "it stopped on the graphics card, using the processor");
                ask.gpu = false;
                say(Say::Progress(0.0));
            }
            End::Failed(e) => return Err(e),
            End::Died => return Err("Whisper stopped unexpectedly".into()),
        }
    }
}

fn run(ask: &Ask, pcm: &[f32], cancel: &AtomicBool, say: &Arc<dyn Fn(Say) + Send + Sync>) -> Result<End, String> {
    let mut child = command()?
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        // For looking into a worker that stops.
        .stderr(if std::env::var_os("TARN_WORKER_LOG").is_some() { Stdio::inherit() } else { Stdio::null() })
        .spawn()
        .map_err(|e| format!("Couldn't start Whisper ({e})"))?;
    let (mut stdin, stdout) = (child.stdin.take().ok_or("stdin")?, child.stdout.take().ok_or("stdout")?);
    let head = serde_json::to_string(ask).map_err(|e| e.to_string())?;
    let end = std::thread::scope(|sc| {
        sc.spawn(move || {
            // Fails when the worker is gone; the reader below notices.
            let mut w = std::io::BufWriter::with_capacity(1 << 20, &mut stdin);
            let _ = writeln!(w, "{head}");
            for v in pcm {
                if w.write_all(&v.to_le_bytes()).is_err() {
                    break;
                }
            }
            let _ = w.flush();
        });
        let (tx, rx) = std::sync::mpsc::channel::<Say>();
        sc.spawn(move || {
            for l in std::io::BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Ok(s) = serde_json::from_str::<Say>(&l) {
                    if tx.send(s).is_err() {
                        break;
                    }
                }
            }
        });
        loop {
            if cancel.load(Ordering::Relaxed) {
                let _ = child.kill();
                return Err("cancelled".to_string());
            }
            match rx.recv_timeout(std::time::Duration::from_millis(100)) {
                Ok(Say::Done(s)) => return Ok(End::Done(s)),
                Ok(Say::Failed(e)) => return Ok(End::Failed(e)),
                Ok(s) => say(s),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => return Ok(End::Died),
            }
        }
    });
    let _ = child.kill();
    let _ = child.wait();
    end
}

/// ggml's Vulkan code needs three functions from the Vulkan loader. Linked the
/// usual way, a computer without the loader could not start Tarn at all, so
/// they are ours: they look for the loader when asked, and when there is none
/// (or the card is not wanted) say that Vulkan is too old.
#[cfg(tarn_vulkan)]
pub mod vulkan {
    use std::ffi::{c_char, c_void, CStr};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::OnceLock;

    type Get = unsafe extern "system" fn(*mut c_void, *const c_char) -> *const c_void;
    type Features = unsafe extern "system" fn(*mut c_void, *mut c_void);
    type CopyBuffer = unsafe extern "system" fn(*mut c_void, u64, u64, u32, *const c_void);

    #[derive(Clone, Copy)]
    struct Loader {
        get: Get,
        features: Features,
        copy: CopyBuffer,
    }

    pub static OFF: AtomicBool = AtomicBool::new(false);

    /// The loader's own functions. It stays loaded for good.
    fn loader() -> Option<Loader> {
        static LOADER: OnceLock<Option<Loader>> = OnceLock::new();
        *LOADER.get_or_init(|| {
            let names: &[&str] = if cfg!(windows) { &["vulkan-1.dll"] } else { &["libvulkan.so.1", "libvulkan.so"] };
            names.iter().find_map(|n| {
                // SAFETY: the Vulkan loader and its documented functions.
                unsafe {
                    let lib = libloading::Library::new(n).ok()?;
                    let get = *lib.get::<Get>(b"vkGetInstanceProcAddr\0").ok()?;
                    let features = *lib.get::<Features>(b"vkGetPhysicalDeviceFeatures2\0").ok()?;
                    let copy = *lib.get::<CopyBuffer>(b"vkCmdCopyBuffer\0").ok()?;
                    std::mem::forget(lib);
                    Some(Loader { get, features, copy })
                }
            })
        })
    }

    /// There is a loader to ask.
    pub fn there() -> bool {
        loader().is_some()
    }

    /// Mention them, so that the linker takes them from here.
    pub fn link() {
        std::hint::black_box([vkGetInstanceProcAddr as *const c_void, vkGetPhysicalDeviceFeatures2 as *const c_void, vkCmdCopyBuffer as *const c_void]);
    }

    unsafe extern "system" fn too_old(version: *mut u32) -> i32 {
        if !version.is_null() {
            *version = 1 << 22;
        }
        0
    }

    /// # Safety
    /// As in the Vulkan specification.
    #[no_mangle]
    pub unsafe extern "system" fn vkGetInstanceProcAddr(instance: *mut c_void, name: *const c_char) -> *const c_void {
        if !OFF.load(Ordering::Relaxed) {
            if let Some(l) = loader() {
                return (l.get)(instance, name);
            }
        }
        if !name.is_null() && CStr::from_ptr(name).to_bytes() == b"vkEnumerateInstanceVersion" {
            return too_old as *const c_void;
        }
        std::ptr::null()
    }

    /// # Safety
    /// As in the Vulkan specification. Without the loader there is no device
    /// to ask about, so this isn't reached.
    #[no_mangle]
    pub unsafe extern "system" fn vkGetPhysicalDeviceFeatures2(device: *mut c_void, out: *mut c_void) {
        if let Some(l) = loader() {
            (l.features)(device, out);
        }
    }

    /// # Safety
    /// As in the Vulkan specification. Not reached without the loader either.
    #[no_mangle]
    pub unsafe extern "system" fn vkCmdCopyBuffer(commands: *mut c_void, from: u64, to: u64, count: u32, regions: *const c_void) {
        if let Some(l) = loader() {
            (l.copy)(commands, from, to, count, regions);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_survive_the_trip() {
        let seg = Seg { text: "Înc-o dată".into(), t0: 10, t1: 20, words: vec![], no_speech: 0.5 };
        for s in [Say::Progress(0.5), Say::Line("a\nb".into(), 1, 2), Say::Done(vec![seg.clone()]), Say::Failed("x".into())] {
            let l = serde_json::to_string(&s).unwrap();
            assert!(!l.contains('\n'));
            let b: Say = serde_json::from_str(&l).unwrap();
            assert_eq!(format!("{s:?}"), format!("{b:?}"));
        }
    }
}
