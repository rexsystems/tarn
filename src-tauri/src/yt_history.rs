//! Songs played in Tarn, told to YouTube: they show up in the account's history
//! and its recommendations learn from them. Off unless asked for in Settings.

use crate::models::PlayerState;

/// What YouTube Music's own player calls a play; shorter songs need half.
const HEARD: f64 = 30.0;

/// Watches the player and says when a song has been heard for long enough.
#[derive(Default)]
pub struct Watch {
    id: String,
    heard: f64,
    last: f64,
    told: bool,
}

impl Watch {
    /// The id of a song that counts from now on.
    pub fn tick(&mut self, st: &PlayerState) -> Option<String> {
        let id = st.track.as_ref().map(|t| t.id.as_str()).unwrap_or("");
        let again = self.told && st.position + 5.0 < self.last && st.position < 3.0;
        if id != self.id || again {
            *self = Self { id: id.to_string(), last: st.position, ..Default::default() };
        }
        let d = st.position - self.last;
        self.last = st.position;
        if st.playing && d > 0.0 && d < 2.0 {
            self.heard += d;
        }
        let need = if st.duration > 1.0 { HEARD.min(st.duration / 2.0) } else { HEARD };
        let youtube = !id.is_empty() && !crate::local_files::is_local(id) && !crate::spotify::is_spotify(id);
        if self.told || !youtube || self.heard < need {
            return None;
        }
        self.told = true;
        Some(id.to_string())
    }
}

/// The address to visit, from what the player said to report a play to.
/// The account's cookies go along, so only YouTube's own will do.
pub fn report_url(base: &str, nonce: &str) -> Option<String> {
    let mut u = url::Url::parse(base).ok()?;
    let host = u.host_str()?;
    if u.scheme() != "https" || !(host == "youtube.com" || host.ends_with(".youtube.com")) {
        return None;
    }
    u.query_pairs_mut().append_pair("ver", "2").append_pair("c", "WEB_REMIX").append_pair("cpn", nonce);
    Some(u.into())
}

/// A client playback nonce, as the web player makes them.
pub fn nonce() -> String {
    use rand::Rng;
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_";
    let mut r = rand::thread_rng();
    (0..16).map(|_| CHARS[r.gen_range(0..CHARS.len())] as char).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Track;

    fn st(id: &str, position: f64, playing: bool) -> PlayerState {
        PlayerState { track: Some(Track { id: id.into(), ..Default::default() }), position, playing, duration: 200.0, ..Default::default() }
    }
    fn listen(w: &mut Watch, id: &str, from: u32, to: u32) -> Vec<String> {
        (from..to).filter_map(|i| w.tick(&st(id, i as f64, true))).collect()
    }

    #[test]
    fn counts_once_after_half_a_minute() {
        let mut w = Watch::default();
        assert!(listen(&mut w, "a", 0, 30).is_empty());
        assert_eq!(listen(&mut w, "a", 30, 190), ["a"]);
        // Played again from the start.
        assert_eq!(listen(&mut w, "a", 0, 60), ["a"]);
    }

    #[test]
    fn skips_seeks_and_other_sources_dont_count() {
        let mut w = Watch::default();
        assert!(listen(&mut w, "a", 0, 20).is_empty());
        assert!(listen(&mut w, "a", 150, 158).is_empty());
        assert!(listen(&mut w, "b", 0, 20).is_empty());
        assert!(listen(&mut w, "spotify:track:x", 0, 90).is_empty());
    }

    #[test]
    fn only_reports_to_youtube() {
        let u = report_url("https://s.youtube.com/api/stats/playback?cl=1&docid=x", "abc").unwrap();
        assert_eq!(u, "https://s.youtube.com/api/stats/playback?cl=1&docid=x&ver=2&c=WEB_REMIX&cpn=abc");
        for bad in ["https://youtube.com.evil.net/x", "http://s.youtube.com/x", "https://notyoutube.com/x", ""] {
            assert!(report_url(bad, "abc").is_none(), "{bad}");
        }
        assert_eq!(nonce().len(), 16);
    }
}
