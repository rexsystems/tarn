//! The mixer's output as an endless WAV over HTTP.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use parking_lot::Mutex;

pub const RATE: u32 = 44100;
const PER_SEC: u64 = RATE as u64 * 2;
/// Kept for a device that connects late or asks twice.
const KEEP: u64 = PER_SEC * 15;

static ON: AtomicBool = AtomicBool::new(false);
static RING: Mutex<Ring> = Mutex::new(Ring::new());

struct Ring {
    /// Stereo samples at [`RATE`].
    buf: VecDeque<i16>,
    /// Samples dropped from the front so far.
    base: u64,
    /// Which stream, and the sample it starts at.
    gen: u64,
    mark: u64,
    /// Nothing but silence since `mark`, which moves along with it.
    quiet: bool,
    held: bool,
    /// The sample until which the song before may still be fading out.
    fading: u64,
    /// Resampling: the frame before and the place between it and the next.
    last: [i16; 2],
    frac: f64,
}

/// Where the current stream is.
#[derive(Clone, Copy, Debug)]
pub struct Now {
    pub gen: u64,
    /// Paused.
    pub held: bool,
    /// Seconds of sound in the stream.
    pub ready: f64,
}

impl Ring {
    const fn new() -> Self {
        Self { buf: VecDeque::new(), base: 0, gen: 0, mark: 0, quiet: true, held: false, fading: 0, last: [0; 2], frac: 0.0 }
    }

    fn end(&self) -> u64 {
        self.base + self.buf.len() as u64
    }

    fn cut(&mut self) {
        self.gen += 1;
        // Paused, there was nothing left to fade.
        self.fading = self.end() + if self.held { 0 } else { PER_SEC / 10 };
        (self.mark, self.quiet, self.held) = (self.end(), true, false);
    }

    fn push(&mut self, rate: u32, ch: u16, pcm: &[i16]) {
        let ch = ch.max(1) as usize;
        let step = rate.max(1) as f64 / RATE as f64;
        let mut heard = false;
        for f in pcm.chunks_exact(ch) {
            let next = [f[0], f[(ch > 1) as usize]];
            heard |= next != [0, 0];
            if rate == RATE {
                self.buf.extend(next);
            } else {
                while self.frac < 1.0 {
                    let mix = |a: i16, b: i16| (a as f64 + (b as f64 - a as f64) * self.frac) as i16;
                    let out = [mix(self.last[0], next[0]), mix(self.last[1], next[1])];
                    self.buf.extend(out);
                    self.frac += step;
                }
                self.frac -= 1.0;
            }
            self.last = next;
        }
        if self.quiet {
            if heard && self.end() >= self.fading {
                self.quiet = false;
            } else {
                self.mark = self.end();
            }
        }
        while self.buf.len() as u64 > KEEP {
            self.buf.drain(..2 * 512);
            self.base += 2 * 512;
        }
    }

    /// Where a device that connects now starts.
    fn entry(&self) -> u64 {
        if self.end() - self.mark > PER_SEC * 10 {
            // It lost the connection: near the live end.
            self.end() - PER_SEC
        } else {
            self.mark.max(self.base)
        }
    }
}

pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

pub(super) fn begin(playing: bool) {
    let mut r = RING.lock();
    r.cut();
    r.held = !playing;
    drop(r);
    ON.store(true, Ordering::SeqCst);
}

pub(super) fn finish() {
    ON.store(false, Ordering::SeqCst);
    let mut r = RING.lock();
    r.cut();
    r.buf = VecDeque::new();
    r.mark = r.base;
}

/// The sound jumps: what the device still has of the old one is dropped.
/// `natural` when a song only follows the one that ended, whose last seconds
/// the device hasn't played yet.
pub fn cut(natural: bool) {
    if on() {
        let mut r = RING.lock();
        if !natural || r.held {
            r.cut();
        }
    }
}

/// Paused.
pub fn hold() {
    if on() {
        RING.lock().held = true;
    }
}

/// From the audio callback, interleaved.
pub fn push(rate: u32, ch: u16, pcm: &[i16]) {
    RING.lock().push(rate, ch, pcm);
}

pub(super) fn now() -> Now {
    let r = RING.lock();
    Now { gen: r.gen, held: r.held, ready: (r.end() - r.mark) as f64 / PER_SEC as f64 }
}

/// Serves the stream to devices of the network until dropped.
pub(super) struct Server {
    addr: SocketAddr,
    token: String,
    open: Arc<AtomicBool>,
}

impl Server {
    pub fn start() -> Result<Self> {
        let ip = crate::remote::lan_ip().context("no local network")?;
        Self::on(ip)
    }

    fn on(ip: IpAddr) -> Result<Self> {
        let listener = TcpListener::bind((ip, 0))?;
        listener.set_nonblocking(true)?;
        let me = Self { addr: listener.local_addr()?, token: crate::remote::new_token(), open: Arc::new(AtomicBool::new(true)) };
        let (open, token) = (me.open.clone(), me.token.clone());
        std::thread::Builder::new().name("tarn-tv-http".into()).spawn(move || {
            while open.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((sock, peer)) if crate::remote::is_local_peer(peer.ip()) => {
                        let (open, token) = (open.clone(), token.clone());
                        let _ = std::thread::Builder::new().name("tarn-tv-send".into()).spawn(move || {
                            let _ = serve(sock, &token, &open);
                        });
                    }
                    Ok(_) => {}
                    Err(_) => std::thread::sleep(Duration::from_millis(30)),
                }
            }
        })?;
        Ok(me)
    }

    pub fn url(&self, gen: u64, mime: &str) -> String {
        let ext = if mime.starts_with("audio/L16") { "pcm" } else { "wav" };
        format!("http://{}/{}/{gen}.{ext}", self.addr, self.token)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.open.store(false, Ordering::SeqCst);
    }
}

fn serve(mut sock: TcpStream, token: &str, open: &AtomicBool) -> Result<()> {
    sock.set_nonblocking(false)?;
    sock.set_read_timeout(Some(Duration::from_secs(5)))?;
    sock.set_write_timeout(Some(Duration::from_millis(400)))?;
    let mut head = Vec::new();
    let mut b = [0u8; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = sock.read(&mut b)?;
        if n == 0 || head.len() > 8192 {
            return Ok(());
        }
        head.extend_from_slice(&b[..n]);
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let mut line = head.lines().next().unwrap_or_default().split(' ');
    let (method, path) = (line.next().unwrap_or_default(), line.next().unwrap_or_default());
    let mut parts = path.trim_start_matches('/').splitn(2, '/');
    let given = parts.next().unwrap_or_default();
    let file = parts.next().unwrap_or_default();
    let known = crate::remote::token_ok(given, token);
    if known && file == "tarn.png" {
        let png = include_bytes!("../../icons/128x128@2x.png");
        write!(sock, "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", png.len())?;
        sock.write_all(png)?;
        return Ok(());
    }
    let gen = file.split_once('.').and_then(|(g, ext)| Some((g.parse::<u64>().ok()?, ext)));
    let Some((gen, ext)) = gen.filter(|(g, _)| known && *g == RING.lock().gen) else {
        write!(sock, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
        return Ok(());
    };
    let raw = ext == "pcm";
    // A Chromecast is fine with a stream of unknown length; renderers of the
    // DLNA kind often want one, so they get one too long to ever end.
    let chunked = head.to_ascii_lowercase().contains("crkey");
    let length = if chunked { "Transfer-Encoding: chunked".to_string() } else { format!("Content-Length: {}", u32::MAX) };
    let mime = if raw { L16 } else { "audio/wav" };
    write!(
        sock,
        "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\n{length}\r\nAccept-Ranges: none\r\nCache-Control: no-cache\r\nAccess-Control-Allow-Origin: *\r\ntransferMode.dlna.org: Streaming\r\nConnection: close\r\n\r\n"
    )?;
    if method == "HEAD" {
        return Ok(());
    }
    crate::diag::log(format!("tv: stream {gen} asked for ({})", head.lines().find(|l| l.to_ascii_lowercase().starts_with("user-agent")).unwrap_or("no user agent")));
    let live = || open.load(Ordering::SeqCst) && RING.lock().gen == gen;
    let mut out = Sender { sock, chunked, live: &live };
    if !raw {
        out.send(&wav_header())?;
    }
    let mut at = RING.lock().entry();
    let mut bytes = Vec::with_capacity(16384);
    while live() {
        bytes.clear();
        {
            let r = RING.lock();
            // Too slow for its own good: skip ahead, on a whole frame.
            at = at.max(r.base);
            let from = (at - r.base) as usize;
            for s in r.buf.range(from..(from + 8192).min(r.buf.len())) {
                bytes.extend(if raw { s.to_be_bytes() } else { s.to_le_bytes() });
            }
        }
        if bytes.is_empty() {
            std::thread::sleep(Duration::from_millis(15));
            continue;
        }
        at += bytes.len() as u64 / 2;
        out.send(&bytes)?;
    }
    Ok(())
}

pub const L16: &str = "audio/L16;rate=44100;channels=2";

struct Sender<'a> {
    sock: TcpStream,
    chunked: bool,
    live: &'a dyn Fn() -> bool,
}

impl Sender<'_> {
    fn send(&mut self, data: &[u8]) -> Result<()> {
        if self.chunked {
            self.all(format!("{:x}\r\n", data.len()).as_bytes())?;
            self.all(data)?;
            self.all(b"\r\n")
        } else {
            self.all(data)
        }
    }

    /// A paused device reads nothing for a long time: wait, but only for as
    /// long as this stream is the current one.
    fn all(&mut self, mut data: &[u8]) -> Result<()> {
        use std::io::ErrorKind::{Interrupted, TimedOut, WouldBlock};
        while !data.is_empty() {
            match self.sock.write(data) {
                Ok(0) => anyhow::bail!("closed"),
                Ok(n) => data = &data[n..],
                Err(e) if matches!(e.kind(), WouldBlock | TimedOut | Interrupted) => {
                    if !(self.live)() {
                        anyhow::bail!("over");
                    }
                }
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }
}

/// 16-bit stereo, as long as the format can say.
fn wav_header() -> [u8; 44] {
    let mut h = [0u8; 44];
    let mut put = |at: usize, b: &[u8]| h[at..at + b.len()].copy_from_slice(b);
    put(0, b"RIFF");
    put(4, &u32::MAX.to_le_bytes());
    put(8, b"WAVEfmt ");
    put(16, &16u32.to_le_bytes());
    put(20, &1u16.to_le_bytes());
    put(22, &2u16.to_le_bytes());
    put(24, &RATE.to_le_bytes());
    put(28, &(RATE * 4).to_le_bytes());
    put(32, &4u16.to_le_bytes());
    put(34, &16u16.to_le_bytes());
    put(36, b"data");
    put(40, &u32::MAX.to_le_bytes());
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stream_starts_at_the_first_sound() {
        let mut r = Ring::new();
        r.push(RATE, 2, &[0; 100]);
        r.held = true;
        r.cut();
        r.push(RATE, 2, &[0; 40]);
        assert_eq!((r.mark, r.end()), (140, 140));
        r.push(RATE, 2, &[5; 40]);
        r.push(RATE, 2, &[0; 40]);
        assert_eq!((r.mark, r.end(), r.entry()), (140, 220, 140));
        // A skip: the end of the old song stays out.
        r.cut();
        r.push(RATE, 2, &[5; 40]);
        assert_eq!(r.mark, 260);
        r.push(RATE, 2, &vec![5; PER_SEC as usize / 10]);
        r.push(RATE, 2, &[5; 40]);
        assert_eq!(r.end() - r.mark, 40 + PER_SEC / 10);
    }

    #[test]
    fn other_rates_and_mono_become_stereo_at_the_streams_rate() {
        let mut r = Ring::new();
        r.push(48000, 1, &vec![1000; 48000]);
        let frames = r.buf.len() / 2;
        assert!((frames as i64 - RATE as i64).abs() < 3, "{frames}");
        assert_eq!(r.buf[2000], 1000);
        let mut r = Ring::new();
        r.push(22050, 2, &vec![7; 22050 * 2]);
        assert!((r.buf.len() as i64 / 2 - RATE as i64).abs() < 3);
    }

    #[test]
    fn keeps_the_last_seconds_only() {
        let mut r = Ring::new();
        for _ in 0..40 {
            r.push(RATE, 2, &vec![3; PER_SEC as usize]);
        }
        assert!(r.buf.len() as u64 <= KEEP);
        assert_eq!(r.end(), PER_SEC * 40);
        // Reconnecting long after the start.
        assert_eq!(r.entry(), PER_SEC * 39);
    }

    #[test]
    fn serves_only_the_current_stream_to_who_knows_the_link() {
        let s = Server::on(IpAddr::from([127, 0, 0, 1])).unwrap();
        begin(true);
        push(RATE, 2, &vec![258; PER_SEC as usize / 5]);
        let get = |path: &str| {
            let mut c = TcpStream::connect(s.addr).unwrap();
            c.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            write!(c, "GET {path} HTTP/1.1\r\n\r\n").unwrap();
            c
        };
        let gen = now().gen;
        let mut c = get(s.url(gen, "audio/wav").strip_prefix(&format!("http://{}", s.addr)).unwrap());
        let mut got = Vec::new();
        let mut b = [0u8; 512];
        while !got.windows(8).any(|w| w == [2, 1, 2, 1, 2, 1, 2, 1]) {
            let n = c.read(&mut b).unwrap();
            assert!(n > 0);
            got.extend_from_slice(&b[..n]);
        }
        let text = String::from_utf8_lossy(&got).into_owned();
        assert!(text.starts_with("HTTP/1.1 200") && text.contains("RIFF") && text.contains("Content-Length: 4294967295"));
        // A skip ends it.
        cut(false);
        let mut rest = Vec::new();
        c.read_to_end(&mut rest).unwrap();
        for bad in [format!("/nope/{}.wav", gen + 1), format!("/{}/{gen}.wav", s.token)] {
            let mut t = String::new();
            get(&bad).read_to_string(&mut t).unwrap();
            assert!(t.starts_with("HTTP/1.1 404"), "{bad}");
        }
        finish();
    }
}
