//! Linux: play straight to the desktop's sound server over the PulseAudio
//! protocol, which PulseAudio and PipeWire (pipewire-pulse) both speak.
//!
//! cpal only talks ALSA, and ALSA's `default` reaches the sound server only
//! when the distribution routes it there (pipewire-alsa, PulseAudio's ALSA
//! config). Where it doesn't, as on a Debian without pipewire-alsa, `default`
//! is the bare sound card, which the server already holds: Tarn played
//! nothing and didn't show in the volume mixer. This talks to the server
//! itself (pure Rust, no libpulse), so "System default" works the same on
//! every desktop and Tarn shows up in the mixer like any other app.
//!
//! The player's mixer runs on an idle rodio sink; a thread here pulls its
//! samples whenever the server asks for more, so the server's clock paces
//! playback, as a sound card would.

use std::io::BufReader;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use pulseaudio::protocol;
use rodio::source::UniformSourceIterator;
use rodio::Source;

const RATE: u32 = 48_000;
const CHANNELS: u16 = 2;
const FRAME: u32 = CHANNELS as u32 * 4;

/// Ends the stream when dropped.
pub struct Stream {
    stop: Arc<AtomicBool>,
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

struct Conn {
    sock: BufReader<UnixStream>,
    version: u16,
    channel: u32,
    requested: u32,
}

fn connect() -> Result<(BufReader<UnixStream>, u16), String> {
    let path = pulseaudio::socket_path_from_env().ok_or("no PulseAudio or PipeWire socket")?;
    let s = UnixStream::connect(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
    let mut sock = BufReader::new(s);
    let cookie = pulseaudio::cookie_path_from_env().and_then(|p| std::fs::read(p).ok()).unwrap_or_default();
    let auth = protocol::AuthParams { version: protocol::MAX_VERSION, supports_shm: false, supports_memfd: false, cookie };
    protocol::write_command_message(sock.get_mut(), 0, &protocol::Command::Auth(auth), protocol::MAX_VERSION).map_err(|e| e.to_string())?;
    let (_, reply) = protocol::read_reply_message::<protocol::AuthReply>(&mut sock, protocol::MAX_VERSION).map_err(|e| e.to_string())?;
    let version = protocol::MAX_VERSION.min(reply.version);
    let mut props = protocol::Props::new();
    props.set(protocol::Prop::ApplicationName, c"Tarn");
    props.set(protocol::Prop::ApplicationId, c"tarn");
    props.set(protocol::Prop::ApplicationIconName, c"tarn");
    protocol::write_command_message(sock.get_mut(), 1, &protocol::Command::SetClientName(props), version).map_err(|e| e.to_string())?;
    protocol::read_reply_message::<protocol::SetClientNameReply>(&mut sock, version).map_err(|e| e.to_string())?;
    Ok((sock, version))
}

fn open_stream() -> Result<Conn, String> {
    let (mut sock, version) = connect()?;
    let mut props = protocol::Props::new();
    props.set(protocol::Prop::MediaName, c"Tarn");
    props.set(protocol::Prop::MediaRole, c"music");
    props.set(protocol::Prop::ApplicationIconName, c"tarn");
    let ms = |n: u32| RATE / 1000 * n * FRAME;
    let params = protocol::PlaybackStreamParams {
        sample_spec: protocol::SampleSpec { format: protocol::SampleFormat::Float32Le, channels: CHANNELS as u8, sample_rate: RATE },
        channel_map: protocol::ChannelMap::stereo(),
        cvolume: Some(protocol::ChannelVolume::norm(CHANNELS as u8)),
        // Short enough that pause, seek and volume answer at once.
        buffer_attr: protocol::stream::BufferAttr {
            max_length: u32::MAX,
            target_length: ms(150),
            pre_buffering: ms(40),
            minimum_request_length: ms(20),
            fragment_size: u32::MAX,
        },
        flags: protocol::stream::StreamFlags { adjust_latency: true, ..Default::default() },
        props,
        ..Default::default()
    };
    protocol::write_command_message(sock.get_mut(), 2, &protocol::Command::CreatePlaybackStream(params), version).map_err(|e| e.to_string())?;
    let (_, info) = protocol::read_reply_message::<protocol::CreatePlaybackStreamReply>(&mut sock, version).map_err(|e| e.to_string())?;
    // Playing, the server asks for more every few ms; a long silence means
    // it's gone, and the stream is opened again.
    let _ = sock.get_ref().set_read_timeout(Some(Duration::from_secs(30)));
    Ok(Conn { sock, version, channel: info.channel, requested: info.requested_bytes })
}

/// Bytes of interleaved f32 stereo at 48 kHz, pulled from `src`.
fn fill<S: Iterator<Item = f32>>(src: &mut S, bytes: u32, buf: &mut Vec<u8>) {
    let n = (bytes / FRAME * FRAME) as usize / 4;
    buf.clear();
    buf.reserve(n * 4);
    for _ in 0..n {
        buf.extend_from_slice(&src.next().unwrap_or(0.0).to_le_bytes());
    }
}

/// Feeds the server until `stop` or the connection fails.
fn serve<S: Iterator<Item = f32>>(mut c: Conn, src: &mut S, stop: &AtomicBool) -> Result<(), String> {
    let mut buf = Vec::new();
    if c.requested > 0 {
        fill(src, c.requested, &mut buf);
        protocol::write_memblock(c.sock.get_mut(), c.channel, &buf, 0).map_err(|e| e.to_string())?;
    }
    while !stop.load(Ordering::SeqCst) {
        let (_, msg) = protocol::read_command_message(&mut c.sock, c.version).map_err(|e| e.to_string())?;
        match msg {
            protocol::Command::Request(r) if r.channel == c.channel => {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                fill(src, r.length, &mut buf);
                protocol::write_memblock(c.sock.get_mut(), c.channel, &buf, 0).map_err(|e| e.to_string())?;
            }
            protocol::Command::PlaybackStreamKilled(_) => return Err("the sound server closed the stream".into()),
            protocol::Command::Error(e) => return Err(format!("sound server error {e:?}")),
            // Started, Underflow, moved to another output, suspended: nothing to do.
            _ => {}
        }
    }
    Ok(())
}

/// Plays `out` (the player's idle sink) through the sound server. Fails when
/// no server answers, so the caller can fall back to ALSA.
pub fn pump<S>(out: S) -> Result<Stream, String>
where
    S: Source<Item = f32> + Send + 'static,
{
    if std::env::var_os("TARN_NO_PULSE").is_some() {
        return Err("TARN_NO_PULSE is set".into());
    }
    let first = open_stream()?;
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    std::thread::Builder::new()
        .name("tarn-pulse".into())
        .spawn(move || {
            let mut src = UniformSourceIterator::<S, f32>::new(out, CHANNELS, RATE);
            let mut conn = Some(first);
            while !flag.load(Ordering::SeqCst) {
                let c = match conn.take() {
                    Some(c) => c,
                    None => match open_stream() {
                        Ok(c) => {
                            crate::diag::log("audio output: sound server back");
                            c
                        }
                        Err(_) => {
                            // Server restarting (PipeWire update, log out of a
                            // session): keep the mixer moving silently.
                            for _ in 0..(RATE as usize * CHANNELS as usize / 2) {
                                let _ = src.next();
                            }
                            std::thread::sleep(Duration::from_millis(500));
                            continue;
                        }
                    },
                };
                if let Err(e) = serve(c, &mut src, &flag) {
                    crate::diag::log(format!("audio output: sound server: {e}"));
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(Stream { stop })
}

/// `tarn --audio-check`: play a short tone the way playback does and say
/// where it went. Used by the release checks; exits non-zero on silence.
pub fn audio_check() -> i32 {
    let tone = rodio::source::SineWave::new(440.0).take_duration(Duration::from_secs(3)).amplify(0.2);
    let (sink, out) = rodio::Sink::new_idle();
    match pump(out) {
        Ok(_s) => {
            sink.append(tone);
            println!("audio output: sound server (PulseAudio protocol)");
            sink.sleep_until_end();
            return 0;
        }
        Err(e) => eprintln!("audio output: sound server: {e}"),
    }
    let tone = rodio::source::SineWave::new(440.0).take_duration(Duration::from_secs(3)).amplify(0.2);
    match crate::output::open(None) {
        Some((_s, h, _)) => match rodio::Sink::try_new(&h) {
            Ok(sink) => {
                sink.append(tone);
                println!("audio output: ALSA");
                sink.sleep_until_end();
                0
            }
            Err(e) => {
                eprintln!("audio output: {e}");
                1
            }
        },
        None => {
            eprintln!("audio output: no sound device");
            1
        }
    }
}
