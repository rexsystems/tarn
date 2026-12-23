//! A public Spotify playlist as "Artist - Title" lines, read from the page
//! Spotify serves for embeds (no account or API key). It lists the first
//! tracks only, and breaks if Spotify changes that page.

use serde_json::Value;

/// The playlist id in an `open.spotify.com` link or a `spotify:` URI.
pub fn playlist_id(text: &str) -> Option<String> {
    let text = text.trim();
    let rest = text.strip_prefix("spotify:playlist:").or_else(|| {
        let after = text.strip_prefix("https://open.spotify.com/")?;
        after.split_once("playlist/").map(|(_, id)| id)
    })?;
    let id: String = rest.chars().take_while(char::is_ascii_alphanumeric).collect();
    let end = rest[id.len()..].chars().next();
    (id.len() == 22 && matches!(end, None | Some('?' | '/'))).then_some(id)
}

/// Playlist name and one line per track.
fn parse(page: &str) -> Option<(String, Vec<String>)> {
    let start = page.split_once(r#"<script id="__NEXT_DATA__" type="application/json">"#)?.1;
    let data: Value = serde_json::from_str(start.split_once("</script>")?.0).ok()?;
    let entity = data.pointer("/props/pageProps/state/data/entity")?;
    let lines: Vec<String> = entity["trackList"]
        .as_array()?
        .iter()
        .filter_map(|t| {
            let title = t["title"].as_str()?.replace(['\n', '\r'], " ");
            // "A,\u{a0}B": the first artist finds the song best.
            let artist = t["subtitle"].as_str()?.split(",\u{a0}").next()?.replace(['\n', '\r'], " ");
            Some(format!("{artist} - {title}"))
        })
        .collect();
    let name = entity["name"].as_str().unwrap_or("Spotify playlist").to_string();
    (!lines.is_empty()).then_some((name, lines))
}

pub async fn playlist(http: reqwest::Client, id: String) -> Result<(String, Vec<String>), String> {
    let page = http
        .get(format!("https://open.spotify.com/embed/playlist/{id}"))
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| e.to_string())?
        .text()
        .await
        .map_err(|e| e.to_string())?;
    parse(&page).ok_or_else(|| "no songs found (is the playlist public?)".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_id_in_links() {
        let id = "37i9dQZF1DXcBWIGoYBM5M";
        for link in [
            format!("https://open.spotify.com/playlist/{id}"),
            format!(" https://open.spotify.com/intl-ro/playlist/{id}?si=abc "),
            format!("spotify:playlist:{id}"),
        ] {
            assert_eq!(playlist_id(&link).as_deref(), Some(id), "{link}");
        }
        assert_eq!(playlist_id("Imran Khan - Imaginary"), None);
        assert_eq!(playlist_id("https://open.spotify.com/playlist/short"), None);
        assert_eq!(playlist_id(&format!("https://evil.example/playlist/{id}")), None);
    }

    #[test]
    fn reads_tracks_from_the_embed_page() {
        let json = r#"{"props":{"pageProps":{"state":{"data":{"entity":{"name":"Mix","trackList":[{"title":"Song","subtitle":"Ana, Bob"}]}}}}}}"#;
        let json = json.replace("Ana, ", "Ana,\u{a0}");
        let page = format!(r#"<html><script id="__NEXT_DATA__" type="application/json">{json}</script></html>"#);
        assert_eq!(parse(&page), Some(("Mix".to_string(), vec!["Ana - Song".to_string()])));
        assert_eq!(parse("<html></html>"), None);
    }

    #[tokio::test]
    #[ignore = "needs the network"]
    async fn reads_a_real_public_playlist() {
        let (name, lines) = playlist(reqwest::Client::new(), "37i9dQZF1DXcBWIGoYBM5M".into()).await.unwrap();
        println!("{name}: {} songs, first: {}", lines.len(), lines[0]);
        assert!(lines.len() > 10 && lines.iter().all(|l| l.contains(" - ")));
    }
}
