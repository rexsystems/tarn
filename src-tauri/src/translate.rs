//! Lyrics translation and romanization ("how it's read"), off by default.
//!
//! Uses the public endpoint Google Translate's own widgets use: no key, no
//! account, only the lyric lines are sent. Results are kept on disk per song
//! text + language, so a song is looked up once.
//!
//! Lines are sent joined by newlines. When the answer doesn't come back with
//! the same number of lines the batch is split in half and asked again, so a
//! translation can never end up under the wrong line.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

const API: &str = "https://translate.googleapis.com/translate_a/single";
/// Characters per request.
const BATCH: usize = 1500;
/// Requests for one song, splits included.
const MAX_REQUESTS: usize = 24;
/// Longest lyrics accepted, characters.
const MAX_CHARS: usize = 24_000;
/// Songs kept on disk.
const CACHE_FILES: usize = 600;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TrLine {
    /// Translation; None when the line already is in that language.
    pub text: Option<String>,
    /// Latin-script reading; None for lines already in Latin script.
    pub roman: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LyricsTranslation {
    /// Language the lyrics are in, as detected ("ko").
    pub lang: Option<String>,
    /// One entry per line sent.
    pub lines: Vec<TrLine>,
}

fn client() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(12))
            .user_agent("Mozilla/5.0")
            .build()
            .unwrap_or_default()
    })
}

fn valid_lang(to: &str) -> bool {
    (2..=8).contains(&to.len()) && to.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn primary(lang: &str) -> &str {
    lang.split('-').next().unwrap_or(lang)
}

fn is_latin(c: char) -> bool {
    let u = c as u32;
    u <= 0x024F || (0x1E00..=0x1EFF).contains(&u) || (0x2000..=0x2BFF).contains(&u)
}

/// Has letters a Latin-script reader can't read.
fn needs_roman(line: &str) -> bool {
    line.chars().any(|c| c.is_alphabetic() && !is_latin(c))
}

fn is_han(c: char) -> bool {
    matches!(c as u32, 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FFFF)
}

/// Offline reading for when Google sends none. Japanese kanji have no
/// context-free reading, so lines with them are left alone.
fn local_roman(line: &str, lang: Option<&str>) -> Option<String> {
    if line.chars().any(is_han) && primary(lang.unwrap_or("")) != "zh" {
        return None;
    }
    let s = any_ascii::any_ascii(line);
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    (!s.is_empty()).then_some(s)
}

struct Reply {
    lang: Option<String>,
    text: Vec<String>,
    roman: Option<Vec<String>>,
}

fn split_lines(s: &str) -> Vec<String> {
    s.trim_end_matches('\n')
        .split('\n')
        .map(|l| l.trim().to_string())
        .collect()
}

/// `[[["Salut\n","안녕\n",..],["Te iubesc","사랑해",..],[null,null,null,"annyeong\nsalanghae"]],null,"ko",..]`
fn parse(v: &Value) -> Option<Reply> {
    let parts = v.get(0)?.as_array()?;
    let mut text = String::new();
    let mut roman = String::new();
    for p in parts {
        if let Some(t) = p.get(0).and_then(Value::as_str) {
            text.push_str(t);
        }
        if let Some(r) = p.get(3).and_then(Value::as_str) {
            roman.push_str(r);
        }
    }
    if text.trim().is_empty() {
        return None;
    }
    Some(Reply {
        lang: v.get(2).and_then(Value::as_str).map(str::to_string),
        text: split_lines(&text),
        roman: (!roman.trim().is_empty()).then(|| split_lines(&roman)),
    })
}

async fn ask(lines: &[String], to: &str) -> Result<Reply, String> {
    let q = lines.join("\n");
    let body = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("q", &q)
        .finish();
    let resp = client()
        .post(format!(
            "{API}?client=gtx&sl=auto&tl={to}&dt=t&dt=rm&ie=UTF-8&oe=UTF-8"
        ))
        .header(
            reqwest::header::CONTENT_TYPE,
            "application/x-www-form-urlencoded;charset=utf-8",
        )
        .body(body)
        .send()
        .await
        .map_err(|e| format!("translate: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("translate: HTTP {}", resp.status().as_u16()));
    }
    let bytes = resp.bytes().await.map_err(|e| format!("translate: {e}"))?;
    let v: Value = serde_json::from_slice(&bytes).map_err(|e| format!("translate: {e}"))?;
    parse(&v).ok_or_else(|| "translate: unexpected answer".to_string())
}

/// Put a reply under its lines. None: line counts differ, split and retry.
fn align(lines: &[String], reply: &Reply, to: &str) -> Option<Vec<TrLine>> {
    if reply.text.len() != lines.len() {
        return None;
    }
    let same = reply.lang.as_deref().is_some_and(|l| primary(l) == primary(to));
    let roman = reply.roman.as_ref().filter(|r| r.len() == lines.len());
    Some(
        lines
            .iter()
            .enumerate()
            .map(|(i, src)| {
                let t = reply.text[i].trim();
                let text = (!same && !t.is_empty() && t.to_lowercase() != src.trim().to_lowercase())
                    .then(|| t.to_string());
                let roman = needs_roman(src)
                    .then(|| {
                        roman
                            .map(|r| r[i].trim().to_string())
                            .filter(|r| !r.is_empty())
                            .or_else(|| local_roman(src, reply.lang.as_deref()))
                    })
                    .flatten();
                TrLine { text, roman }
            })
            .collect(),
    )
}

fn batches(lines: &[String]) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let (mut from, mut chars) = (0, 0);
    for (i, l) in lines.iter().enumerate() {
        let n = l.chars().count() + 1;
        if i > from && chars + n > BATCH {
            out.push(from..i);
            from = i;
            chars = 0;
        }
        chars += n;
    }
    if from < lines.len() {
        out.push(from..lines.len());
    }
    out
}

fn cache_file(dir: &Path, lines: &[String], to: &str) -> PathBuf {
    let mut h = Sha256::new();
    h.update(to.as_bytes());
    for l in lines {
        h.update(b"\n");
        h.update(l.as_bytes());
    }
    let name: String = h.finalize().iter().take(12).map(|b| format!("{b:02x}")).collect();
    dir.join("translations").join(format!("{name}.json"))
}

fn store(path: &Path, tr: &LyricsTranslation) {
    let Some(dir) = path.parent() else { return };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    if let Ok(b) = serde_json::to_vec(tr) {
        let _ = std::fs::write(path, b);
    }
    // Oldest out.
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<_> = rd
        .flatten()
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    if files.len() > CACHE_FILES {
        files.sort();
        for (_, p) in files.iter().take(files.len() - CACHE_FILES) {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Translate `lines` to `to`; same number of entries back, in order.
pub async fn lyrics(dir: &Path, lines: Vec<String>, to: &str) -> Result<LyricsTranslation, String> {
    if !valid_lang(to) {
        return Err("translate: bad language".into());
    }
    if lines.iter().map(|l| l.chars().count()).sum::<usize>() > MAX_CHARS {
        return Err("translate: lyrics too long".into());
    }
    let path = cache_file(dir, &lines, to);
    if let Some(hit) = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice::<LyricsTranslation>(&b).ok())
        .filter(|t| t.lines.len() == lines.len())
    {
        return Ok(hit);
    }

    // Each different line once (choruses repeat), notes and blanks not at all.
    let clean = |l: &str| l.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut seen = HashSet::new();
    let uniq: Vec<String> = lines
        .iter()
        .map(|l| clean(l))
        .filter(|l| l.chars().any(char::is_alphabetic) && seen.insert(l.clone()))
        .collect();

    let mut done: HashMap<String, TrLine> = HashMap::new();
    let mut langs: HashMap<String, usize> = HashMap::new();
    let mut todo = batches(&uniq);
    todo.reverse();
    let mut requests = 0;
    let mut complete = true;
    while let Some(r) = todo.pop() {
        if requests >= MAX_REQUESTS {
            complete = false;
            break;
        }
        requests += 1;
        let part = &uniq[r.clone()];
        let reply = ask(part, to).await?;
        match align(part, &reply, to) {
            Some(tr) => {
                if let Some(l) = reply.lang {
                    *langs.entry(l).or_default() += part.len();
                }
                done.extend(part.iter().cloned().zip(tr));
            }
            None if part.len() > 1 => {
                let mid = r.start + part.len() / 2;
                todo.push(mid..r.end);
                todo.push(r.start..mid);
            }
            // One line that came back as several: join them.
            None => {
                let joined = Reply {
                    lang: reply.lang,
                    text: vec![reply.text.join(" ")],
                    roman: reply.roman.map(|r| vec![r.join(" ")]),
                };
                if let Some(tr) = align(part, &joined, to) {
                    done.extend(part.iter().cloned().zip(tr));
                }
            }
        }
    }
    let out = LyricsTranslation {
        lang: langs.into_iter().max_by_key(|(_, n)| *n).map(|(l, _)| l),
        lines: lines
            .iter()
            .map(|l| done.get(&clean(l)).cloned().unwrap_or_default())
            .collect(),
    };
    if complete {
        store(&path, &out);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn parses_translation_and_reading() {
        let v = json!([[
            ["Salut\n", "안녕\n", null, null, 10],
            ["Te iubesc", "사랑해", null, null, 3],
            [null, null, null, "annyeong\nsalanghae"]
        ], null, "ko"]);
        let r = parse(&v).unwrap();
        let out = align(&s(&["안녕", "사랑해"]), &r, "ro").unwrap();
        assert_eq!(out[0].text.as_deref(), Some("Salut"));
        assert_eq!(out[1].roman.as_deref(), Some("salanghae"));
    }

    #[test]
    fn different_line_count_is_never_misaligned() {
        let r = Reply { lang: Some("ko".into()), text: s(&["a b"]), roman: None };
        assert!(align(&s(&["하나", "둘"]), &r, "en").is_none());
        // Reading with another line count is dropped, not shifted: the
        // offline one steps in.
        let r = Reply { lang: Some("ko".into()), text: s(&["one", "two"]), roman: Some(s(&["x"])) };
        let out = align(&s(&["하나", "둘"]), &r, "en").unwrap();
        assert_ne!(out[0].roman.as_deref(), Some("x"));
        assert!(out[0].roman.as_deref().is_some_and(|r| r.is_ascii()));
    }

    #[test]
    fn same_language_and_untouched_lines_show_nothing() {
        let r = Reply { lang: Some("en".into()), text: s(&["Hello there"]), roman: None };
        assert_eq!(align(&s(&["Hello there"]), &r, "en").unwrap()[0], TrLine::default());
        let r = Reply { lang: Some("ko".into()), text: s(&["Oh yeah"]), roman: None };
        assert_eq!(align(&s(&["oh yeah"]), &r, "en").unwrap()[0], TrLine::default());
    }

    #[test]
    fn readings_only_where_needed() {
        assert!(!needs_roman("Să cântăm – “iubire” ♪"));
        assert!(needs_roman("사랑해 baby"));
        assert!(needs_roman("Катюша"));
        // Kanji out of context: no made-up reading.
        assert!(local_roman("君の名は", Some("ja")).is_none());
        assert!(local_roman("ありがとう", Some("ja")).is_some());
    }

    #[test]
    fn batches_cover_every_line_once() {
        let lines: Vec<String> = (0..200).map(|i| format!("line number {i} with some words")).collect();
        let b = batches(&lines);
        assert!(b.len() > 1);
        assert_eq!(b.iter().flat_map(|r| r.clone()).collect::<Vec<_>>(), (0..200).collect::<Vec<_>>());
        assert!(batches(&[]).is_empty());
    }

    #[test]
    fn language_code_is_checked() {
        assert!(valid_lang("ro") && valid_lang("zh-CN"));
        assert!(!valid_lang("") && !valid_lang("ro&x=1") && !valid_lang("ro/../"));
    }
}
