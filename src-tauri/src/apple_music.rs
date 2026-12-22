//! Import from Apple Music: the songs of a shared playlist or album link.
//!
//! The public page (no Apple account needed) carries its content as JSON in a
//! `serialized-server-data` script. The JSON's outer shape changes now and
//! then, so songs are found by what they look like, not by a fixed path.

use std::sync::OnceLock;
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;

const HOST: &str = "music.apple.com";
const MAX_BYTES: usize = 12 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Row {
    pub title: String,
    pub artist: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Shared {
    pub name: String,
    pub rows: Vec<Row>,
    /// Songs the page says it has, when it says so (long playlists may only
    /// come in part).
    pub total: Option<u64>,
}

fn client() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            // Apple redirects between storefronts; never leave its host.
            .redirect(reqwest::redirect::Policy::custom(|a| {
                if a.previous().len() < 5 && a.url().scheme() == "https" && a.url().host_str() == Some(HOST) {
                    a.follow()
                } else {
                    a.stop()
                }
            }))
            .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")
            .build()
            .unwrap_or_default()
    })
}

/// A playlist or album page on music.apple.com, or None.
pub fn valid_link(link: &str) -> Option<url::Url> {
    let u = url::Url::parse(link.trim()).ok()?;
    let ok = u.scheme() == "https"
        && u.host_str() == Some(HOST)
        && u.path_segments()?.any(|s| s == "playlist" || s == "album");
    ok.then_some(u)
}

fn unescape(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

fn script<'a>(html: &'a str, id: &str) -> Option<&'a str> {
    let at = html
        .find(&format!("id=\"{id}\""))
        .or_else(|| html.find(&format!("id={id}")))?;
    let start = at + html[at..].find('>')? + 1;
    let end = start + html[start..].find("</script>")?;
    Some(html[start..end].trim())
}

fn meta(html: &str, name: &str) -> Option<String> {
    let at = html.find(&format!("\"{name}\""))?;
    let from = html[..at].rfind('<')?;
    let tag = &html[from..from + html[from..].find('>')?];
    let c = tag.find("content=\"")? + 9;
    let end = c + tag[c..].find('"')?;
    Some(unescape(tag[c..end].trim())).filter(|s| !s.is_empty())
}

struct Found {
    row: Row,
    /// Its id says it's a row of the track list.
    lockup: bool,
    timed: bool,
}

fn walk(v: &Value, out: &mut Vec<Found>, total: &mut Option<u64>) {
    match v {
        Value::Array(a) => a.iter().for_each(|x| walk(x, out, total)),
        Value::Object(o) => {
            let text = |k: &str| o.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
            if let Some(n) = o.get("trackCount").and_then(Value::as_u64) {
                *total = Some(total.unwrap_or(0).max(n));
            }
            if let (Some(title), Some(artist)) = (text("title"), text("artistName")) {
                out.push(Found {
                    row: Row { title: title.into(), artist: artist.into() },
                    lockup: text("id").is_some_and(|i| i.starts_with("track-lockup")),
                    timed: o.get("duration").is_some_and(Value::is_number),
                });
                return;
            }
            o.values().for_each(|x| walk(x, out, total));
        }
        _ => {}
    }
}

fn parse(html: &str) -> Option<Shared> {
    let data: Value = serde_json::from_str(script(html, "serialized-server-data")?).ok()?;
    let (mut found, mut total) = (Vec::new(), None);
    walk(&data, &mut found, &mut total);
    // The page also lists other things ("Featured artists", more by...).
    let rows: Vec<Row> = if found.iter().any(|f| f.lockup) {
        found.into_iter().filter(|f| f.lockup).map(|f| f.row).collect()
    } else {
        found.into_iter().filter(|f| f.timed).map(|f| f.row).collect()
    };
    if rows.is_empty() {
        return None;
    }
    let name = meta(html, "apple:title")
        .or_else(|| meta(html, "og:title"))
        .map(|n| {
            let n = n.trim_end_matches(" on Apple Music");
            n.trim_end_matches(" - Apple Music").trim().to_string()
        })
        .unwrap_or_else(|| "Apple Music".into());
    let total = total.filter(|t| *t > rows.len() as u64);
    Some(Shared { name, rows, total })
}

/// The songs behind a shared Apple Music link.
pub async fn shared(link: &str) -> Result<Shared, String> {
    let u = valid_link(link).ok_or("Not an Apple Music playlist or album link")?;
    let resp = client().get(u).send().await.map_err(|e| format!("Couldn't open the link: {e}"))?;
    if !resp.status().is_success() {
        return Err(match resp.status().as_u16() {
            404 => "Apple Music doesn't have this playlist, or it isn't shared publicly".into(),
            n => format!("Apple Music answered with HTTP {n}"),
        });
    }
    let bytes = resp.bytes().await.map_err(|e| format!("Couldn't read the page: {e}"))?;
    if bytes.len() > MAX_BYTES {
        return Err("The page is too large".into());
    }
    parse(&String::from_utf8_lossy(&bytes))
        .ok_or_else(|| "Couldn't find any songs on that page. Export the playlist to a file instead.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_apple_music_lists() {
        assert!(valid_link("https://music.apple.com/ro/playlist/chill/pl.u-abc123").is_some());
        assert!(valid_link(" https://music.apple.com/us/album/x/123?l=ro ").is_some());
        for bad in [
            "http://music.apple.com/ro/playlist/x/pl.1",
            "https://music.apple.com.evil.com/playlist/x",
            "https://evil.com/music.apple.com/playlist/x",
            "https://music.apple.com/ro/artist/x/1",
            "file:///etc/passwd",
            "nope",
        ] {
            assert!(valid_link(bad).is_none(), "{bad}");
        }
    }

    const PAGE: &str = r#"<html><head><meta name="apple:title" content="Chill &amp; Co">
      <script type="application/json" id="serialized-server-data">[{"data":{"sections":[
        {"items":[{"id":"header","title":"Chill","trackCount":3}]},
        {"items":[
          {"id":"track-lockup - pl.1 - 1","title":"One","artistName":"A, B","duration":1000},
          {"id":"track-lockup - pl.1 - 2","title":"Two","artistName":"C","duration":2000}]},
        {"items":[{"id":"other","title":"Some video","artistName":"D"}]}
      ]}}]</script></head></html>"#;

    #[test]
    fn finds_the_track_list() {
        let s = parse(PAGE).unwrap();
        assert_eq!(s.name, "Chill & Co");
        assert_eq!(s.rows, vec![
            Row { title: "One".into(), artist: "A, B".into() },
            Row { title: "Two".into(), artist: "C".into() },
        ]);
        assert_eq!(s.total, Some(3));
    }

    #[test]
    fn other_shapes() {
        let other = PAGE.replace("track-lockup", "row");
        assert_eq!(parse(&other).unwrap().rows.len(), 2);
        assert!(parse("<html>no data</html>").is_none());
    }
}
