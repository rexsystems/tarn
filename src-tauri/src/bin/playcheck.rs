//! Diagnostic: resolve a stream, start progressive decode, and report
//! time-to-first-sound. Used to verify self-contained, near-instant play.
//!
//!   playcheck [video_id]
//!   playcheck --batch
//!
//! Uses Tarn's real data folder; `--batch` clears its audio cache.
//!
//! `--batch` exits with 0 when every song played, 1 when something is broken
//! and 3 when YouTube refused this IP address and nothing else went wrong.

use std::process::Stdio;
use std::time::{Duration, Instant};

use tarn_lib::{decode, player, ytdlp, ytm};
use tokio::io::{AsyncBufReadExt, BufReader};

const EXIT_BROKEN: i32 = 1;
const EXIT_BLOCKED: i32 = 3;
/// From a `--song` child: the audio arrived but didn't decode.
const EXIT_DECODE: i32 = 4;

const SONG_LIMIT: Duration = Duration::from_secs(5 * 60);
/// Stop asking once this many songs in a row were refused and none played.
const BLOCKED_ENOUGH: u32 = 4;

#[tokio::main]
async fn main() {
    tarn_lib::init_tls();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [flag, query] = args.as_slice() {
        if flag == "--song" {
            std::process::exit(run_song(query).await);
        }
    }
    let batch = args.iter().any(|a| a == "--batch");
    let id = args
        .iter()
        .find(|a| !a.starts_with('-'))
        .cloned()
        .unwrap_or_else(|| "dQw4w9WgXcQ".into());

    println!("PATH={}", std::env::var("PATH").unwrap_or_default());
    println!(
        "system yt-dlp: {}",
        which("yt-dlp").unwrap_or_else(|| "not on PATH".into())
    );
    println!(
        "system ffmpeg: {}",
        which("ffmpeg").unwrap_or_else(|| "not on PATH".into())
    );

    let t_boot = Instant::now();
    match ytdlp::ensure().await {
        Ok(p) => {
            println!(
                "yt-dlp: {} ({}) in {} ms (not on the play path)",
                p.display(),
                ytdlp::version(&p).unwrap_or("?".into()),
                t_boot.elapsed().as_millis()
            );
        }
        Err(e) => {
            println!("yt-dlp ensure: {e} (rustypipe-only fallback)");
        }
    }

    let y = ytm::Ytm::new().expect("ytm");

    if batch {
        run_batch(&y).await;
        return;
    }

    match y.search_tracks("daft punk").await {
        Ok(tracks) => {
            println!(
                "search: {} tracks (first: {:?})",
                tracks.len(),
                tracks.first().map(|t| &t.title)
            );
        }
        Err(e) => {
            eprintln!("search failed: {e:#}");
            std::process::exit(1);
        }
    }

    // --- cold play (no cached URL) ---
    let cold = time_to_first_sound(&y, &id)
        .await
        .unwrap_or_else(|e| {
            eprintln!("{e}");
            std::process::exit(1);
        });
    println!(
        "COLD first-sound: {} ms (resolve {} ms, ready {} bytes, source={}, {} Hz {} ch, {} samples) target < 2000",
        cold.total_ms, cold.resolve_ms, cold.ready_bytes, cold.source, cold.sr, cold.ch, cold.samples
    );

    tokio::time::sleep(std::time::Duration::from_millis(200)).await;

    let warm = time_to_first_sound(&y, &id)
        .await
        .unwrap_or_else(|e| {
            eprintln!("{e}");
            std::process::exit(1);
        });
    println!(
        "WARM first-sound: {} ms (resolve {} ms, ready {} bytes, source={}, {} Hz {} ch, {} samples) target < 1000",
        warm.total_ms, warm.resolve_ms, warm.ready_bytes, warm.source, warm.sr, warm.ch, warm.samples
    );

    if cold.samples == 0 || warm.samples == 0 {
        eprintln!("decode produced no samples");
        std::process::exit(1);
    }
    println!("OK: in-process search+playback pipeline works without system yt-dlp or ffmpeg");
}

async fn run_batch(y: &ytm::Ytm) {
    // Cold cache: no leftover URLs or audio files from earlier runs.
    y.clear_play_cache();
    println!("cleared play cache");

    let queries = [
        "Man I Need Olivia Dean",
        "Instant Crush Daft Punk",
        "Blinding Lights The Weeknd",
        "Espresso Sabrina Carpenter",
        "Get Lucky Daft Punk",
        "Anti-Hero Taylor Swift",
        "Good 4 U Olivia Rodrigo",
        "Not Like Us Kendrick Lamar",
        "About Damn Time Lizzo",
        "As It Was Harry Styles",
        "Birds of a Feather Billie Eilish",
        "Die With A Smile Lady Gaga Bruno Mars",
    ];

    let (mut ok, mut blocked, mut skipped, mut failed) = (0u32, 0u32, 0u32, 0u32);
    for q in queries {
        match check_song(q).await {
            Verdict::Played => ok += 1,
            Verdict::Blocked(why) => {
                blocked += 1;
                println!("BLOCKED  {q}: {why}");
            }
            Verdict::Skipped(why) => {
                skipped += 1;
                println!("SKIP  {q}: {why}");
            }
            Verdict::Failed(why) => {
                failed += 1;
                println!("FAIL  {q}: {why}");
            }
        }
        if blocked >= BLOCKED_ENOUGH && ok + skipped + failed == 0 {
            println!("YouTube refused the first {blocked} songs, not trying the rest");
            break;
        }
    }
    println!("BATCH {ok} ok, {blocked} blocked, {skipped} skipped, {failed} failed");
    let code = exit_code(ok, blocked, skipped, failed);
    if code != 0 {
        std::process::exit(code);
    }
}

fn exit_code(ok: u32, blocked: u32, skipped: u32, failed: u32) -> i32 {
    // When most songs are "unavailable", the songs aren't the problem.
    if failed > 0 || skipped > ok + blocked {
        EXIT_BROKEN
    } else if blocked > 0 {
        EXIT_BLOCKED
    } else {
        0
    }
}

#[derive(Debug, PartialEq)]
enum Verdict {
    Played,
    /// YouTube refused this IP address.
    Blocked(String),
    /// This one video can't be played without an account, or at all.
    Skipped(String),
    Failed(String),
}

/// Play one song in a child process. The error Tarn returns names only the
/// last client it tried; the other reasons are only on stderr.
async fn check_song(query: &str) -> Verdict {
    let child = std::env::current_exe().and_then(|exe| {
        tokio::process::Command::new(exe)
            .args(["--song", query])
            .stdin(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
    });
    let mut child = match child {
        Ok(c) => c,
        Err(e) => return Verdict::Failed(format!("could not start the check: {e}")),
    };
    let mut lines = BufReader::new(child.stderr.take().expect("piped stderr")).lines();
    let mut log = Vec::new();
    let done = tokio::time::timeout(SONG_LIMIT, async {
        while let Ok(Some(line)) = lines.next_line().await {
            eprintln!("{line}");
            log.push(line);
        }
        child.wait().await
    })
    .await;
    match done {
        Ok(Ok(status)) => verdict(status.code(), &log),
        Ok(Err(e)) => Verdict::Failed(e.to_string()),
        Err(_) => {
            log.push(format!("no sound after {} s", SONG_LIMIT.as_secs()));
            verdict(None, &log)
        }
    }
}

/// How YouTube (through innertube, rustypipe or yt-dlp) words a refusal that
/// is about the IP address.
const BLOCK_SIGNS: [&str; 9] = [
    "not a bot",
    "(ip-ban)",
    "(vpn-ban)",
    "captcha",
    "http 429",
    "http error 429",
    "status code: 429",
    "too many requests",
    "rate-limited by youtube",
];

const VIDEO_SIGNS: [&str; 8] = [
    "isn't available on youtube anymore",
    "confirm your age",
    "(age-restricted)",
    "inappropriate for some users",
    "(geoblocked)",
    "available in your country",
    "(premium-only)",
    "music premium",
];

fn verdict(code: Option<i32>, log: &[String]) -> Verdict {
    let last = || log.last().cloned().unwrap_or_else(|| format!("exit code {code:?}"));
    let find = |signs: &[&str]| {
        log.iter()
            .find(|l| {
                let l = l.to_lowercase();
                signs.iter().any(|s| l.contains(s))
            })
            .cloned()
    };
    match code {
        Some(0) => Verdict::Played,
        Some(EXIT_DECODE) => Verdict::Failed(last()),
        _ => {
            if let Some(line) = find(&BLOCK_SIGNS) {
                Verdict::Blocked(line)
            } else if let Some(line) = find(&VIDEO_SIGNS) {
                Verdict::Skipped(line)
            } else {
                Verdict::Failed(last())
            }
        }
    }
}

/// Search for `query` and play its first result. Returns the exit code.
async fn run_song(query: &str) -> i32 {
    let y = ytm::Ytm::new().expect("ytm");
    let t0 = Instant::now();
    let tracks = match y.search_tracks(query).await {
        Ok(t) => t,
        Err(e) => {
            eprintln!("search: {e:#}");
            return EXIT_BROKEN;
        }
    };
    let Some(t) = tracks.first() else {
        eprintln!("search returned no tracks");
        return EXIT_BROKEN;
    };
    match time_to_first_sound(&y, &t.id).await {
        Ok(r) => {
            println!(
                "OK    {query} → {} - {}  {} ms (resolve {} ms, {}, {} bytes, {} Hz {} ch)",
                t.id, t.title, r.total_ms, r.resolve_ms, r.source, r.ready_bytes, r.sr, r.ch
            );
            0
        }
        Err(e) => {
            let e = e.to_string();
            eprintln!("{} - {} after {} ms: {e}", t.id, t.title, t0.elapsed().as_millis());
            if e.starts_with("decode failed") {
                EXIT_DECODE
            } else {
                EXIT_BROKEN
            }
        }
    }
}

struct Timing {
    total_ms: u128,
    resolve_ms: u128,
    ready_bytes: usize,
    source: String,
    sr: u32,
    ch: u16,
    samples: usize,
}

async fn time_to_first_sound(y: &ytm::Ytm, id: &str) -> anyhow::Result<Timing> {
    let t0 = Instant::now();
    let stream = y
        .stream(id)
        .await
        .map_err(|e| anyhow::anyhow!("stream failed: {e:#}"))?;
    let resolve_ms = t0.elapsed().as_millis();
    let source = stream.label();
    let body = y
        .start_audio(id, &stream)
        .await
        .map_err(|e| anyhow::anyhow!("start_audio failed: {e:#}"))?;
    let ready_bytes = body.len();
    match decode::decode_head_body(body, 48_000) {
        Ok((sr, ch, samples)) => Ok(Timing {
            total_ms: t0.elapsed().as_millis(),
            resolve_ms,
            ready_bytes,
            source,
            sr,
            ch,
            samples,
        }),
        Err(e) => Err(anyhow::anyhow!("decode failed: {e:#}")),
    }
}

fn which(name: &str) -> Option<String> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let p = dir.join(name);
        if p.is_file() {
            return Some(p.display().to_string());
        }
    }
    None
}

#[allow(dead_code)]
fn _player_decode_head_link() {
    let _ = player::decode_head as fn(&[u8], usize) -> anyhow::Result<(u32, u16, usize)>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failed_with(line: &str) -> Verdict {
        verdict(Some(EXIT_BROKEN), &[line.to_string(), "stream failed: no client".to_string()])
    }

    #[test]
    fn refusals_of_the_ip_are_not_failures() {
        for line in [
            "player visionos: player visionos: LOGIN_REQUIRED (Sign in to confirm you\u{2019}re not a bot)",
            "rustypipe ios: extraction error: content unavailable (ip-ban). Reason (from YT): Sign in",
            "yt-dlp: ERROR: [youtube] abc: Sign in to confirm you're not a bot. Use --cookies",
            "player android: player android: HTTP 429 Too Many Requests",
            "rustypipe search failed: http status code: 429 message: Too Many Requests",
        ] {
            assert!(matches!(failed_with(line), Verdict::Blocked(_)), "{line}");
        }
    }

    #[test]
    fn real_breakage_is_a_failure() {
        for line in [
            "player visionos: player visionos: no AAC url (sabr-only or empty)",
            "player android: player android: HTTP 400 Bad Request",
            "audio abc innertube bytes 0-1: audio download: HTTP 403 Forbidden (1)",
            "rustypipe tv: extraction error: deobfuscation error: could not extract sig",
        ] {
            assert!(matches!(failed_with(line), Verdict::Failed(_)), "{line}");
        }
        let log = ["Sign in to confirm you're not a bot".to_string(), "decode failed: no track".to_string()];
        assert_eq!(verdict(Some(EXIT_DECODE), &log), Verdict::Failed(log[1].clone()));
    }

    #[test]
    fn one_unplayable_video_is_skipped() {
        for line in [
            "stream failed: This song isn't available on YouTube anymore",
            "player android: LOGIN_REQUIRED (Sign in to confirm your age)",
        ] {
            assert!(matches!(failed_with(line), Verdict::Skipped(_)), "{line}");
        }
    }

    #[test]
    fn exit_codes() {
        assert_eq!(exit_code(11, 0, 1, 0), 0);
        assert_eq!(exit_code(3, 9, 0, 0), EXIT_BLOCKED);
        assert_eq!(exit_code(3, 8, 0, 1), EXIT_BROKEN);
        assert_eq!(exit_code(1, 0, 11, 0), EXIT_BROKEN);
    }
}
