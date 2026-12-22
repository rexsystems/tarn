//! How good and how quick lyrics made on the computer are, on songs whose
//! lyrics were timed by hand:
//!
//!   git clone --depth 1 https://github.com/f90/jamendolyrics
//!   cargo run --release --features whisper --example lyrics_check -- jamendolyrics ggml-small-q5_1.bin balanced [--timed] [songs...]
//!
//! Prints, per song: words wrong when written from nothing, and how far lines
//! are from the truth when known lyrics are timed.

use std::path::{Path, PathBuf};

fn main() {
    if tarn_lib::ears::worker_main() {
        return;
    }
    let mut args = std::env::args().skip(1);
    let (dir, model, id) = (PathBuf::from(args.next().expect("dataset")), PathBuf::from(args.next().expect("model")), args.next().expect("model id"));
    let mut songs: Vec<String> = args.collect();
    // Only the timing of known lyrics.
    let write = !songs.iter().any(|s| s == "--timed");
    songs.retain(|s| s != "--timed");
    if songs.is_empty() {
        songs = ["HILA_-_Give_Me_the_Same", "Avercage_-_Embers", "JASON_MILLER_-_CROWD_PLEASER", "Ridgway_-_Fire_Inside"].map(String::from).to_vec();
    }
    println!("graphics card: {:?}", tarn_lib::ears::gpu());
    let (mut wer, mut near, mut mid) = (vec![], vec![], vec![]);
    for s in &songs {
        match one(&dir, &model, &id, write, s) {
            Ok((w, n, m)) => {
                wer.push(w);
                near.push(n);
                mid.push(m);
            }
            Err(e) => println!("{s}: {e}"),
        }
    }
    let avg = |v: &[f64]| v.iter().sum::<f64>() / v.len().max(1) as f64;
    println!("ALL: words wrong {:.0}%, lines within 0.3 s {:.0}%, median {:.2} s", avg(&wer) * 100., avg(&near) * 100., avg(&mid));
}

fn one(dir: &Path, model: &Path, id: &str, write: bool, song: &str) -> Result<(f64, f64, f64), String> {
    let bytes = std::fs::read(dir.join("mp3").join(format!("{song}.mp3"))).map_err(|e| e.to_string())?;
    let csv = std::fs::read_to_string(dir.join("annotations/lines").join(format!("{song}.csv"))).map_err(|e| e.to_string())?;
    let truth: Vec<(f64, String)> = csv
        .lines()
        .skip(1)
        .filter_map(|l| {
            let mut c = l.splitn(3, ',');
            let t = c.next()?.parse().ok()?;
            c.next();
            Some((t, c.next()?.trim_matches('"').to_string()))
        })
        .collect();
    let words = |s: &str| s.split_whitespace().map(tarn_lib::whisper::norm).filter(|w| !w.is_empty()).collect::<Vec<_>>();
    let r = tarn_lib::whisper::check(model, id, bytes, truth.iter().map(|t| t.1.clone()).collect(), write)?;
    let want: Vec<String> = truth.iter().flat_map(|t| words(&t.1)).collect();
    let got: Vec<String> = r.written.lines.iter().flat_map(|l| words(&l.text)).collect();
    let wer = edits(&want, &got) as f64 / want.len() as f64;
    let mut off: Vec<f64> = truth.iter().zip(&r.timed.lines).map(|(t, l)| l.start_ms.unwrap_or(0) as f64 / 1000. - t.0).collect();
    let mut signed = off.clone();
    signed.sort_by(f64::total_cmp);
    off.iter_mut().for_each(|v| *v = v.abs());
    let near = off.iter().filter(|v| **v < 0.3).count() as f64 / off.len() as f64;
    off.sort_by(f64::total_cmp);
    let mid = off[off.len() / 2];
    println!(
        "{song:32} {:4.0} s song | written in {:5.1} s, words wrong {:3.0}% | timed in {:5.1} s, within 0.3 s {:3.0}%, median {mid:.2} s, lean {:+.2} s",
        r.secs, r.write_took, wer * 100., r.time_took, near * 100., signed[signed.len() / 2]
    );
    Ok((wer, near, mid))
}

fn edits(a: &[String], b: &[String]) -> usize {
    let mut p: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut c = vec![i + 1];
        for (j, y) in b.iter().enumerate() {
            c.push((p[j + 1] + 1).min(c[j] + 1).min(p[j] + usize::from(x != y)));
        }
        p = c;
    }
    p[b.len()]
}
