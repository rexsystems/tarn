//! Spotify.
//!
//! - Importing a public playlist from its link, with no account ([`embed`]).
//! - In the desktop app, Spotify as the music source: sign in with a Spotify
//!   account (Premium), then search, Home, the library, albums, artists and
//!   playlists come from Spotify, and songs play Spotify's own audio, fetched
//!   and decrypted in-process by librespot (an unofficial client library) and
//!   decoded by Tarn like any other song, so crossfades, AutoMix, the
//!   equalizer, the cache and downloads all work.
//!
//! Ids keep Spotify's own URI form, `spotify:track:<id>`, `spotify:album:<id>`,
//! `spotify:artist:<id>`, `spotify:playlist:<id>`, and [`LIKED`] for the
//! account's Liked Songs. Commands that get such an id go to Spotify whatever
//! the chosen source; search, Home and the library follow the source.

mod embed;
pub use embed::{playlist, playlist_id};

#[cfg(feature = "spotify")]
mod account;
#[cfg(feature = "spotify")]
mod audio;
#[cfg(feature = "spotify")]
mod meta;
#[cfg(feature = "spotify")]
mod pathfinder;
#[cfg(feature = "spotify")]
pub mod soloist;
#[cfg(feature = "spotify")]
mod web;

use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(feature = "spotify")]
pub use account::{account_info, data_dir_init, login, sign_out, signed_in};
#[cfg(feature = "spotify")]
pub use audio::{audio_refused, cached_ok, start_audio, stream};

/// One song's details, through the session.
#[cfg(feature = "spotify")]
pub async fn track_info(id: &str) -> anyhow::Result<crate::models::Track> {
    meta::tracks(&[id.to_string()]).await?.pop().ok_or_else(|| anyhow::anyhow!("Couldn't load the song from Spotify"))
}
#[cfg(feature = "spotify")]
pub use web::{
    album, artist, history, home, library, library_save, like, lyrics, playlist as playlist_page, playlist_add, playlist_create, playlist_edit,
    playlist_privacy, playlist_remove, radio, related, search_all, search_tracks,
};

#[cfg(not(feature = "spotify"))]
pub use off::*;

/// Without Spotify in the build: no account, and every request says so.
#[cfg(not(feature = "spotify"))]
mod off {
    use std::sync::Arc;

    use anyhow::{bail, Result};

    use crate::models::*;

    macro_rules! off {
        ($($name:ident($($arg:ident: $ty:ty),*) -> $ret:ty;)*) => {
            $(pub async fn $name($($arg: $ty),*) -> Result<$ret> {
                $(let _ = $arg;)*
                bail!(super::UNSUPPORTED)
            })*
        };
    }

    off! {
        login() -> AccountInfo;
        sign_out() -> ();
        stream(id: &str) -> crate::ytm::Stream;
        start_audio(id: &str, quality: &str, cache: Option<Arc<crate::cache::AudioCache>>) -> Arc<crate::decode::GrowingBody>;
        album(id: &str) -> Collection;
        artist(id: &str) -> ArtistPage;
        history() -> Vec<Track>;
        home() -> Home;
        library(lite: bool) -> Library;
        library_save(id: &str, save: bool) -> ();
        like(id: &str, action: &str) -> LikeState;
        lyrics(id: &str) -> Lyrics;
        playlist_page(id: &str) -> Collection;
        radio(id: &str) -> Vec<Track>;
        related(id: &str) -> Related;
        search_all(query: &str) -> SearchResults;
        search_tracks(query: &str) -> Vec<Track>;
        playlist_create(title: &str, description: Option<&str>, privacy: Option<&str>) -> String;
        playlist_add(playlist: &str, tracks: &[String]) -> ();
        playlist_remove(playlist: &str, tracks: &[String]) -> usize;
        playlist_edit(playlist: &str, name: Option<&str>, description: Option<&str>, privacy: Option<&str>) -> ();
        playlist_privacy(playlist: &str) -> Option<String>;
    }

    pub fn signed_in() -> bool {
        false
    }

    pub fn account_info() -> Option<AccountInfo> {
        None
    }

    pub fn cached_ok(_: &str, _: &str, _: &[u8]) -> bool {
        true
    }

    pub fn audio_refused() -> bool {
        false
    }

    pub async fn track_info(_: &str) -> Result<Track> {
        bail!(super::UNSUPPORTED)
    }
}

/// The account's Liked Songs, as a playlist id.
pub const LIKED: &str = "spotify:collection";

/// Said when a Spotify song or page is asked for in a build without Spotify.
pub const UNSUPPORTED: &str = "Spotify isn't available in this version of Tarn";

/// A Spotify id (track, album, artist, playlist or Liked Songs).
pub fn is_spotify(id: &str) -> bool {
    id.starts_with("spotify:")
}

/// The open.spotify.com page of a Spotify id (`spotify:<kind>:<id>`).
pub fn web_url(id: &str) -> Option<String> {
    let mut parts = id.splitn(3, ':');
    match (parts.next(), parts.next(), parts.next()) {
        (Some("spotify"), Some(kind), Some(rest)) => Some(format!("https://open.spotify.com/{kind}/{rest}")),
        (Some("spotify"), Some("collection"), None) => Some("https://open.spotify.com/collection/tracks".into()),
        _ => None,
    }
}

/// Spotify is built into this version of Tarn.
pub const fn available() -> bool {
    cfg!(feature = "spotify")
}

static CHOSEN: AtomicBool = AtomicBool::new(false);

/// The music source from Settings: "spotify" or anything else (YouTube Music).
pub fn set_source(source: &str) {
    CHOSEN.store(available() && source == "spotify", Ordering::Relaxed);
}

/// Spotify was picked as the music source in Settings.
pub fn chosen() -> bool {
    CHOSEN.load(Ordering::Relaxed)
}

/// Search, Home and the library come from Spotify: it is the chosen source
/// and an account is signed in.
pub fn active() -> bool {
    chosen() && signed_in()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spotify_ids() {
        assert!(is_spotify("spotify:track:4uLU6hMCjMI75M1A2tKUQC"));
        assert!(is_spotify(LIKED));
        assert!(!is_spotify("dQw4w9WgXcQ"));
        assert!(!is_spotify("local:abc"));
        assert_eq!(web_url("spotify:track:abc").as_deref(), Some("https://open.spotify.com/track/abc"));
        assert_eq!(web_url(LIKED).as_deref(), Some("https://open.spotify.com/collection/tracks"));
        assert_eq!(web_url("dQw4w9WgXcQ"), None);
    }
}

#[cfg(all(test, feature = "spotify"))]
mod tls_tests {
    /// With librespot in the build two rustls providers are compiled in; a
    /// TLS client made without naming one must still work after `init_tls`.
    #[test]
    fn tls_clients_work_with_both_providers_compiled() {
        crate::init_tls();
        let _ = rustls::ClientConfig::builder();
    }
}

/// Live checks against a real account: `TARN_SPOTIFY_LIVE=<app data dir>
/// cargo test --features spotify --lib spotify::live -- --ignored --nocapture`.
#[cfg(all(test, feature = "spotify"))]
mod live {
    fn setup() -> bool {
        let Some(dir) = std::env::var_os("TARN_SPOTIFY_LIVE") else { return false };
        crate::init_tls();
        data_dir_init(std::path::Path::new(&dir));
        true
    }
    use super::*;

    #[tokio::test]
    #[ignore]
    async fn session_metadata() {
        if !setup() {
            return;
        }
        let t = meta::tracks(&["spotify:track:4uLU6hMCjMI75M1A2tKUQC".to_string(), "spotify:track:0DiWol3AO6WpXZgp0goxAV".to_string()]).await;
        println!("tracks: {:?}", t.map(|v| v.iter().map(|t| format!("{} - {} ({:?})", t.artists.join(", "), t.title, t.cover.is_some())).collect::<Vec<_>>()));
        let top = meta::top_tracks("spotify:artist:4tZwfgrHOc3mvqYlEYSvVi").await;
        println!("top: {:?}", top.map(|v| v.iter().map(|t| t.title.clone()).collect::<Vec<_>>()));
        let r = web::radio("spotify:track:0DiWol3AO6WpXZgp0goxAV").await;
        println!("radio: {:?}", r.map(|v| v.len()));
        let l = web::lyrics("spotify:track:0DiWol3AO6WpXZgp0goxAV").await;
        println!("lyrics: {:?}", l.map(|l| (l.synced, l.lines.len(), l.source)));
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn audio_plays() {
        if !setup() {
            return;
        }
        let sess = account::session().await.unwrap();
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        println!("audio account: type={:?} catalogue={:?} country={}", sess.get_user_attribute("type"), sess.get_user_attribute("catalogue"), sess.country());
        for q in ["high", "lossless"] {
            let id = format!("spotify:track:0DiWol3AO6WpXZgp0goxAV");
            let r = audio::start_audio(&id, q, None).await;
            let body = match r {
                Ok(b) => b,
                Err(e) => {
                    println!("audio {q}: ERR {e}");
                    continue;
                }
            };
            body.wait_done().await.unwrap();
            let head = body.snapshot();
            println!("audio {q}: {} bytes, head {:?}, lossless={}", head.len(), String::from_utf8_lossy(&head[..4]), crate::decode::is_lossless(&id));
            let src = crate::decode::open(body, 0.0).unwrap();
            use rodio::Source;
            println!("audio {q}: {} Hz {} ch, {} samples decoded", src.sample_rate(), src.channels(), src.take(44100 * 2 * 5).count());
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn plays_through_ytm() {
        if !setup() {
            return;
        }
        let ytm = crate::ytm::Ytm::new().unwrap();
        let id = "spotify:track:0DiWol3AO6WpXZgp0goxAV";
        let st = ytm.stream(id).await.unwrap();
        let body = ytm.start_audio(id, &st).await;
        match body {
            Ok(b) => {
                println!("ytm: refused={} body {} bytes so far", audio_refused(), b.len());
                let src = crate::decode::open(b, 0.0).unwrap();
                use rodio::Source;
                println!("ytm: {} Hz, {} samples", src.sample_rate(), src.take(44100 * 2 * 3).count());
            }
            Err(e) => println!("ytm: ERR {e}"),
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn catalog() {
        if !setup() {
            return;
        }
        let me = web::me().await;
        println!("CAT me: {:?}", me.map(|m| (m.name, m.handle, m.photo.is_some())));
        let q = std::env::var("CAT_Q").unwrap_or_else(|_| "daft punk".into());
        let r = web::search_all(&q).await.unwrap();
        println!("CAT top: {:?}", r.top.as_ref().map(|t| (&t.kind, &t.title, &t.cover)));
        println!("CAT artists: {:?}", r.artists.iter().take(5).map(|a| &a.name).collect::<Vec<_>>());
        println!("CAT search: top={:?} songs={} albums={} artists={} playlists={}", r.top.map(|t| t.title), r.songs.len(), r.albums.len(), r.artists.len(), r.playlists.len());
        println!("CAT search song: {:?}", r.songs.first().map(|t| (&t.title, &t.artists, &t.album, t.duration, t.cover.is_some())));
        let h = web::home().await.unwrap();
        println!("CAT home: {:?}", h.shelves.iter().map(|s| format!("{} ({} {})", s.title, s.items.len(), s.kind)).collect::<Vec<_>>());
        let l = web::library(false).await.unwrap();
        println!("CAT library: playlists={} liked={} albums={} artists={} recents={}", l.playlists.len(), l.liked.len(), l.albums.len(), l.artists.len(), l.recents.len());
        if let Some(p) = l.playlists.first() {
            let c = web::playlist(&p.id).await.unwrap();
            println!("CAT playlist {}: {} tracks owned={} saved={} first={:?}", c.name, c.tracks.len(), c.owned, c.saved, c.tracks.first().map(|t| &t.title));
        }
        let al = web::album("spotify:album:4m2880jivSbbyEGAKfITCa").await.unwrap();
        println!("CAT album {} {:?}: {} tracks, related={} cover={}", al.name, al.year, al.tracks.len(), al.related.len(), al.cover.is_some());
        let ar = web::artist("spotify:artist:4tZwfgrHOc3mvqYlEYSvVi").await.unwrap();
        println!("CAT artist {}: top={} albums={} singles={} similar={} followers={:?} header={}", ar.name, ar.tracks.len(), ar.albums.len(), ar.singles.len(), ar.similar.len(), ar.subscribers, ar.header.is_some());
        let liked_before = l.liked.iter().any(|t| t.id == "spotify:track:0DiWol3AO6WpXZgp0goxAV");
        if !liked_before {
            web::like("spotify:track:0DiWol3AO6WpXZgp0goxAV", "like").await.unwrap();
            let after = web::playlist(LIKED).await.unwrap();
            println!("CAT like: now liked={}", after.tracks.iter().any(|t| t.id == "spotify:track:0DiWol3AO6WpXZgp0goxAV"));
            web::like("spotify:track:0DiWol3AO6WpXZgp0goxAV", "removelike").await.unwrap();
            let after = web::playlist(LIKED).await.unwrap();
            println!("CAT unlike: now liked={}", after.tracks.iter().any(|t| t.id == "spotify:track:0DiWol3AO6WpXZgp0goxAV"));
        }
    }
}
