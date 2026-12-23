//! scrobble.ts: Last.fm and ListenBrainz scrobbling straight from the UI.
//! The config lives in the UI store under the same key as the webview's
//! localStorage. The Last.fm password is only used once for a session key.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tarn_lib::local_files::is_local;
use tarn_lib::models::Track;

use crate::bridge::Bridge;
use crate::store;

const KEY: &str = "tarn.scrobble.v1";
const LFM: &str = "https://ws.audioscrobbler.com/2.0/";
const LB: &str = "https://api.listenbrainz.org/1/submit-listens";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LastfmCfg {
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub secret: String,
    #[serde(default)]
    pub session: String,
    #[serde(default)]
    pub user: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LbCfg {
    #[serde(default)]
    pub token: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ScrobbleConfig {
    #[serde(default)]
    pub lastfm: LastfmCfg,
    #[serde(default)]
    pub listenbrainz: LbCfg,
}

pub fn load_config() -> ScrobbleConfig {
    store::get::<ScrobbleConfig>(KEY).unwrap_or_default()
}

pub fn save_config(c: &ScrobbleConfig) {
    store::set(KEY, c);
}

/// RFC 1321 MD5 (Last.fm signs its requests with it).
pub fn md5(input: &str) -> String {
    let msg = input.as_bytes();
    let n = msg.len();
    let total = ((n + 8) / 64 + 1) * 64;
    let mut buf = vec![0u8; total];
    buf[..n].copy_from_slice(msg);
    buf[n] = 0x80;
    buf[total - 8..].copy_from_slice(&((n as u64).wrapping_mul(8)).to_le_bytes());
    const S: [u32; 16] = [7, 12, 17, 22, 5, 9, 14, 20, 4, 11, 16, 23, 6, 10, 15, 21];
    let k: Vec<u32> = (0..64).map(|i| ((i as f64 + 1.).sin().abs() * 4294967296.) as u32).collect();
    let (mut a0, mut b0, mut c0, mut d0) = (0x67452301u32, 0xefcdab89u32, 0x98badcfeu32, 0x10325476u32);
    for chunk in buf.chunks(64) {
        let m: Vec<u32> = (0..16).map(|i| u32::from_le_bytes([chunk[i * 4], chunk[i * 4 + 1], chunk[i * 4 + 2], chunk[i * 4 + 3]])).collect();
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | (!b & d), i),
                16..=31 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(k[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(S[(i >> 4) * 4 + (i % 4)]));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    [a0, b0, c0, d0].iter().flat_map(|w| w.to_le_bytes()).map(|b| format!("{b:02x}")).collect()
}

async fn lfm_call(http: reqwest::Client, cfg: LastfmCfg, params: Vec<(String, String)>, with_session: bool) -> Result<Value, String> {
    let mut p: BTreeMap<String, String> = params.into_iter().collect();
    p.insert("api_key".into(), cfg.api_key.clone());
    if with_session {
        p.insert("sk".into(), cfg.session.clone());
    }
    let sig: String = p.iter().map(|(k, v)| format!("{k}{v}")).collect();
    let body = {
        let mut ser = url::form_urlencoded::Serializer::new(String::new());
        for (k, v) in &p {
            ser.append_pair(k, v);
        }
        ser.append_pair("api_sig", &md5(&(sig + &cfg.secret)));
        ser.append_pair("format", "json");
        ser.finish()
    };
    let res = http
        .post(LFM)
        .header("Content-Type", "application/x-www-form-urlencoded;charset=UTF-8")
        .body({
            tarn_lib::netstats::sent(body.len());
            body
        })
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = res.status();
    let j: Value = res.bytes().await.ok().and_then(|b| serde_json::from_slice(count(b).as_ref()).ok()).unwrap_or(json!({}));
    if let Some(e) = j.get("error").filter(|e| !e.is_null()) {
        return Err(j.get("message").and_then(|m| m.as_str()).map(String::from).unwrap_or_else(|| format!("Last.fm error {e}")));
    }
    if !status.is_success() {
        return Err(format!("Last.fm HTTP {}", status.as_u16()));
    }
    Ok(j)
}

/// `lastfmLogin`: username + password -> (session key, user name).
pub async fn lastfm_login(http: reqwest::Client, api_key: String, secret: String, user: String, password: String) -> Result<(String, String), String> {
    let cfg = LastfmCfg { api_key, secret, session: String::new(), user: user.clone() };
    let j = lfm_call(
        http,
        cfg,
        vec![("method".into(), "auth.getMobileSession".into()), ("username".into(), user.clone()), ("password".into(), password)],
        false,
    )
    .await?;
    let s = j.get("session").ok_or("Last.fm did not return a session")?;
    let key = s.get("key").and_then(|k| k.as_str()).ok_or("Last.fm did not return a session")?;
    let name = s.get("name").and_then(|k| k.as_str()).filter(|n| !n.is_empty()).map(String::from).unwrap_or(user);
    Ok((key.to_string(), name))
}

/// `listenbrainzCheck`: the token's user name.
pub async fn listenbrainz_check(http: reqwest::Client, token: String) -> Result<String, String> {
    let res = http
        .get("https://api.listenbrainz.org/1/validate-token")
        .header("Authorization", format!("Token {token}"))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let j: Value = res.bytes().await.ok().and_then(|b| serde_json::from_slice(count(b).as_ref()).ok()).unwrap_or(json!({}));
    if !j.get("valid").and_then(|v| v.as_bool()).unwrap_or(false) {
        return Err(j.get("message").and_then(|m| m.as_str()).unwrap_or("Invalid token").to_string());
    }
    Ok(j.get("user_name").and_then(|u| u.as_str()).unwrap_or("").to_string())
}

async fn lb_submit(http: reqwest::Client, token: String, kind: &'static str, t: Track, listened_at: Option<i64>) -> Result<(), String> {
    let mut info = json!({
        "media_player": "Tarn",
        "submission_client": "Tarn",
    });
    if let Some(u) = tarn_lib::spotify::web_url(&t.id) {
        info["music_service"] = json!("spotify.com");
        info["origin_url"] = json!(u);
    } else if !t.id.is_empty() && !is_local(&t.id) {
        info["music_service"] = json!("music.youtube.com");
        info["origin_url"] = json!(format!("https://music.youtube.com/watch?v={}", t.id));
    }
    if let Some(d) = t.duration.filter(|d| *d > 0) {
        info["duration_ms"] = json!(d as u64 * 1000);
    }
    let mut meta = json!({ "track_name": t.title, "artist_name": t.artists.join(", "), "additional_info": info });
    if let Some(a) = t.album.as_ref() {
        meta["release_name"] = json!(a);
    }
    let mut item = json!({ "track_metadata": meta });
    if let Some(at) = listened_at {
        item["listened_at"] = json!(at);
    }
    let body = json!({ "listen_type": kind, "payload": [item] });
    let res = http
        .post(LB)
        .header("Authorization", format!("Token {token}"))
        .header("Content-Type", "application/json")
        .body({
            let b = serde_json::to_vec(&body).unwrap_or_default();
            tarn_lib::netstats::sent(b.len());
            b
        })
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !res.status().is_success() {
        return Err(format!("ListenBrainz HTTP {}", res.status().as_u16()));
    }
    Ok(())
}

/// `Scrobbler`: fed with every player update.
#[derive(Default)]
pub struct Scrobbler {
    id: Option<String>,
    started_at: i64,
    played: f64,
    last_pos: f64,
    sent: bool,
    cfg: Option<ScrobbleConfig>,
}

fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

impl Scrobbler {
    pub fn reload(&mut self) {
        self.cfg = Some(load_config());
    }

    fn cfg(&mut self) -> &ScrobbleConfig {
        self.cfg.get_or_insert_with(load_config)
    }

    fn active(&mut self) -> (bool, bool) {
        let c = self.cfg();
        (!c.lastfm.api_key.is_empty() && !c.lastfm.secret.is_empty() && !c.lastfm.session.is_empty(), !c.listenbrainz.token.is_empty())
    }

    pub fn update(&mut self, track: Option<&Track>, position: f64, duration: f64, playing: bool, bridge: &Bridge) {
        let (lfm, lb) = self.active();
        if !lfm && !lb {
            return;
        }
        // Last.fm and ListenBrainz are for music: podcast episodes are not sent.
        // Nor is a local file without tags: all it has is a file name.
        let Some(track) = track.filter(|t| !t.id.is_empty() && !t.title.is_empty() && !t.is_episode && !(is_local(&t.id) && t.artists.is_empty())) else { return };
        let new_track = self.id.as_deref() != Some(track.id.as_str());
        let restarted = !new_track && self.sent && position + 5. < self.last_pos && position < 5.;
        if new_track || restarted {
            self.id = Some(track.id.clone());
            self.started_at = now_secs();
            self.played = 0.;
            self.last_pos = position;
            self.sent = false;
            if playing {
                self.now_playing(track, duration, bridge);
            }
        }
        if playing {
            let dt = position - self.last_pos;
            if dt > 0. && dt <= 3. {
                self.played += dt;
            }
        }
        self.last_pos = position;
        if !self.sent && duration > 30. && self.played >= (duration / 2.).min(240.) {
            self.sent = true;
            self.scrobble(track, duration, bridge);
        }
    }

    fn primary_artist(t: &Track) -> String {
        t.artists.first().cloned().unwrap_or_default()
    }

    fn now_playing(&mut self, t: &Track, duration: f64, bridge: &Bridge) {
        let (lfm, lb) = self.active();
        let cfg = self.cfg().clone();
        if lfm {
            let mut p = vec![("method".to_string(), "track.updateNowPlaying".to_string()), ("artist".into(), Self::primary_artist(t)), ("track".into(), t.title.clone())];
            if let Some(a) = &t.album {
                p.push(("album".into(), a.clone()));
            }
            if duration > 0. {
                p.push(("duration".into(), (duration.round() as i64).to_string()));
            }
            let fut = lfm_call(bridge.http.clone(), cfg.lastfm.clone(), p, true);
            drop(bridge.run(async move {
                let _ = fut.await;
            }));
        }
        if lb {
            let fut = lb_submit(bridge.http.clone(), cfg.listenbrainz.token.clone(), "playing_now", t.clone(), None);
            drop(bridge.run(async move {
                let _ = fut.await;
            }));
        }
    }

    fn scrobble(&mut self, t: &Track, duration: f64, bridge: &Bridge) {
        let (lfm, lb) = self.active();
        let cfg = self.cfg().clone();
        let at = self.started_at;
        if lfm {
            let mut p = vec![
                ("method".to_string(), "track.scrobble".to_string()),
                ("artist[0]".into(), Self::primary_artist(t)),
                ("track[0]".into(), t.title.clone()),
                ("timestamp[0]".into(), at.to_string()),
            ];
            if let Some(a) = &t.album {
                p.push(("album[0]".into(), a.clone()));
            }
            if duration > 0. {
                p.push(("duration[0]".into(), (duration.round() as i64).to_string()));
            }
            let fut = lfm_call(bridge.http.clone(), cfg.lastfm.clone(), p, true);
            drop(bridge.run(async move {
                let _ = fut.await;
            }));
        }
        if lb {
            let fut = lb_submit(bridge.http.clone(), cfg.listenbrainz.token.clone(), "single", t.clone(), Some(at));
            drop(bridge.run(async move {
                let _ = fut.await;
            }));
        }
    }
}

/// Count a response body for Settings > Data used.
fn count<B: AsRef<[u8]>>(b: B) -> B {
    tarn_lib::netstats::add(tarn_lib::netstats::Kind::Other, b.as_ref().len());
    b
}

#[cfg(test)]
mod tests {
    #[test]
    fn md5_vectors() {
        assert_eq!(super::md5(""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(super::md5("The quick brown fox jumps over the lazy dog"), "9e107d9d372bb6826bd81d3542a419d6");
    }
}
