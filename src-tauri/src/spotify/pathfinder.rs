//! Spotify's own GraphQL API ("pathfinder", api-partner.spotify.com), the one
//! the Spotify apps use for search, Home, the library, albums, artists and
//! playlists. It takes the signed-in session's token, so it needs no
//! developer app and has none of the Web API's shared rate limit.
//!
//! Queries are "persisted": each operation is named by the hash of its query
//! text, as the web player sends it. The hashes change when Spotify ships a
//! new web player; an unknown one answers 412, and then the current ones are
//! read again from the web player's own scripts (and kept on disk).

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use reqwest::StatusCode;
use serde_json::{json, Value};

use super::account;

const URL: &str = "https://api-partner.spotify.com/pathfinder/v2/query";
/// Pathfinder turns away unknown clients by User-Agent.
const UA: &str = "Spotify/127700358 OSX/0 (Tarn)";

/// The hashes as of the web player of December 2026.
const KNOWN: &[(&str, &str)] = &[
    ("searchDesktop", "dd4baf2c2759133c5422531bda654eadd8363589991778e0496abb8b9d9a40bc"),
    ("home", "b15801631eddd11480e2ffff75f2e7e68678c3f2fa4e9893829ee6b7dff1ff0b"),
    ("libraryV3", "83c39c86ce0bd2f045ba068154ef1bf7a75483951fa1c7f1bf28a77b9540f38c"),
    ("fetchLibraryTracks", "087278b20b743578a6262c2b0b4bcd20d879c503cc359a2285baf083ef944240"),
    ("fetchPlaylist", "9d10e82a075b6d371a5a8161fc8b1b802ca55971d52bb79d127a0251a432c57e"),
    ("getAlbum", "0b6ce3511e1b02e4a40fa95440f992acbe85080eb308af9194322d708fc1914f"),
    ("queryArtistOverview", "eafb1620d783ece118e72fbfede2b0064483e029d3c1aafafa1c2de0e25a89e7"),
    ("profileAttributes", "08ffb4730af3746e04a8301396f20875dbbce10c75243803091a9274eacc8ac0"),
    ("areEntitiesInLibrary", "134337999233cc6fdd6b1e6dbf94841409f04a946c5c7b744b09ba0dfe5a85ed"),
    ("addToLibrary", "896ebcb47815681340860d121cb5d494e157e2a78d3950385cd54e0393c67148"),
    ("removeFromLibrary", "896ebcb47815681340860d121cb5d494e157e2a78d3950385cd54e0393c67148"),
    ("addToPlaylist", "b907ad6b088d5bf7680fa81198996d58398c2d55dfcdf59fcc959e0be98a418a"),
    ("removeFromPlaylist", "b907ad6b088d5bf7680fa81198996d58398c2d55dfcdf59fcc959e0be98a418a"),
];

fn http() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| reqwest::Client::builder().timeout(Duration::from_secs(30)).build().unwrap_or_default())
}

fn hashes() -> &'static Mutex<HashMap<String, String>> {
    static H: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    H.get_or_init(|| {
        let mut m: HashMap<String, String> = KNOWN.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        if let Some(saved) = saved_path().and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice::<HashMap<String, String>>(&b).ok()) {
            m.extend(saved);
        }
        Mutex::new(m)
    })
}

fn saved_path() -> Option<std::path::PathBuf> {
    account::data_dir().ok().map(|d| d.join("pathfinder.json"))
}

fn hash(op: &str) -> Result<String> {
    hashes().lock().unwrap().get(op).cloned().ok_or_else(|| anyhow!("Spotify: unknown query {op}"))
}

/// Every `"name","query|mutation","<hash>"` in a web player script.
fn scan(js: &str, out: &mut HashMap<String, String>) {
    for kind in ["\",\"query\",\"", "\",\"mutation\",\""] {
        for (i, _) in js.match_indices(kind) {
            let name_start = js[..i].rfind('"').map(|p| p + 1);
            let h = js.get(i + kind.len()..i + kind.len() + 64);
            let (Some(a), Some(h)) = (name_start, h) else { continue };
            let name = &js[a..i];
            if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric()) && h.chars().all(|c| c.is_ascii_hexdigit()) && js[i + kind.len() + 64..].starts_with('"') {
                out.insert(name.to_string(), h.to_string());
            }
        }
    }
}

/// The text between `start` and the next `end` after it, for each match.
fn between<'a>(s: &'a str, start: &'a str, end: char) -> impl Iterator<Item = &'a str> {
    s.match_indices(start).filter_map(move |(i, _)| {
        let rest = &s[i + start.len()..];
        rest.find(end).map(|j| &rest[..j])
    })
}

/// Read the current hashes from open.spotify.com's scripts: the main bundle,
/// and the search page's chunk (search is loaded on demand).
async fn refresh() -> Result<()> {
    static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _g = LOCK.lock().await;
    let browser = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36";
    let page = http().get("https://open.spotify.com/").header("user-agent", browser).send().await?.text().await?;
    let main = between(&page, "src=\"", '"')
        .find(|u| u.contains("/cdn/build/web-player/web-player.") && u.ends_with(".js"))
        .ok_or_else(|| anyhow!("no web player script"))?
        .to_string();
    let base = main.rsplit_once('/').map(|(b, _)| b.to_string()).unwrap_or_default();
    let js = http().get(&main).send().await?.text().await?;
    let mut found = HashMap::new();
    scan(&js, &mut found);
    // The chunk's file is "<name>.<hash>.js": its number maps to both.
    let number = js.find(":\"xpui-routes-search\"").and_then(|i| {
        let digits = js[..i].chars().rev().take_while(|c| c.is_ascii_digit()).count();
        (digits > 0).then(|| js[i - digits..i].to_string())
    });
    if let Some(n) = number {
        for sep in [",", "{"] {
            for h in between(&js, &format!("{sep}{n}:\""), '"') {
                if h.len() != 8 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
                    continue;
                }
                let url = format!("{base}/xpui-routes-search.{h}.js");
                if let Ok(r) = http().get(&url).send().await {
                    if r.status().is_success() {
                        if let Ok(t) = r.text().await {
                            scan(&t, &mut found);
                        }
                    }
                }
            }
        }
    }
    if found.is_empty() {
        bail!("no queries in the web player");
    }
    crate::diag::log(format!("spotify: read {} pathfinder queries from the web player", found.len()));
    let mut g = hashes().lock().unwrap();
    g.extend(found);
    if let Some(p) = saved_path() {
        let _ = std::fs::write(p, serde_json::to_vec(&*g).unwrap_or_default());
    }
    Ok(())
}

/// Run one operation and return its `data`.
pub(super) async fn query(op: &str, variables: Value) -> Result<Value> {
    let mut refreshed = false;
    let mut fresh_token = false;
    for attempt in 0..5 {
        let session = account::session().await?;
        let token = match session.login5().auth_token().await {
            Ok(t) => t.access_token,
            Err(_) if !fresh_token => {
                fresh_token = true;
                account::reset().await;
                continue;
            }
            Err(e) => bail!("Spotify sign-in expired, sign in again ({e})"),
        };
        let client_token = session.spclient().client_token().await.unwrap_or_default();
        let body = json!({
            "variables": variables,
            "operationName": op,
            "extensions": { "persistedQuery": { "version": 1, "sha256Hash": hash(op)? } },
        });
        let mut req = http()
            .post(URL)
            .bearer_auth(&token)
            .header("user-agent", UA)
            .header("app-platform", "WebPlayer")
            .header("accept", "application/json")
            .json(&body);
        if !client_token.is_empty() {
            req = req.header("client-token", client_token);
        }
        let resp = req.send().await.map_err(|e| anyhow!("Spotify didn't answer: {e}"))?;
        let status = resp.status();
        match status {
            StatusCode::TOO_MANY_REQUESTS => {
                let wait = resp.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok()).unwrap_or(2);
                if wait > 10 || attempt >= 3 {
                    bail!("Spotify is busy, try again in {wait} seconds");
                }
                tokio::time::sleep(Duration::from_secs(wait.max(1))).await;
                continue;
            }
            StatusCode::UNAUTHORIZED if !fresh_token => {
                fresh_token = true;
                account::reset().await;
                continue;
            }
            StatusCode::PRECONDITION_FAILED if !refreshed => {
                // A new web player: read its hashes and try again.
                refreshed = true;
                if let Err(e) = refresh().await {
                    crate::diag::log(format!("spotify: reading the web player's queries failed: {e}"));
                }
                continue;
            }
            _ => {}
        }
        let text = resp.text().await.unwrap_or_default();
        let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if !status.is_success() {
            let msg = v.pointer("/errors/0/message").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| status.to_string());
            bail!("Spotify: {msg}");
        }
        let data = v["data"].clone();
        if data.is_null() {
            let msg = v.pointer("/errors/0/message").and_then(Value::as_str).unwrap_or("no answer");
            bail!("Spotify: {msg}");
        }
        return Ok(data);
    }
    bail!("Spotify is busy, try again in a moment")
}

#[cfg(test)]
mod tests {
    #[test]
    fn scans_web_player_queries() {
        let mut m = std::collections::HashMap::new();
        let h = "a".repeat(64);
        super::scan(&format!(r#"x=new a5.l("libraryV3","query","{h}",null),y=new a5.l("addToLibrary","mutation","{h}",null)"#), &mut m);
        assert_eq!(m.len(), 2);
        assert_eq!(m["libraryV3"], h);
    }

    #[tokio::test]
    #[ignore]
    async fn reads_hashes_from_the_web_player() {
        crate::init_tls();
        super::refresh().await.unwrap();
        let g = super::hashes().lock().unwrap();
        println!("HASH searchDesktop={:?} libraryV3={:?} n={}", g.get("searchDesktop"), g.get("libraryV3"), g.len());
        assert!(g.contains_key("searchDesktop"));
    }
}
