//! Spotify as the music source (desktop app), on Spotify's official pieces:
//!
//! - **Soloist**, Spotify's own headless player, makes the sound ([`soloist`]).
//!   It needs a Premium account and a personal key.
//! - The **Web API** gives search, the library, playlists, albums and artists
//!   ([`web`]), signed in through the user's own Spotify app ([`auth`]).
//! - A public playlist's list of songs from its link, without an account
//!   ([`embed`]).
//!
//! Spotify and YouTube Music are never mixed: search, Home and the library
//! follow the chosen source, and a queue holds songs of one of them. Spotify's
//! rules for apps ask for that, and also for no crossfades, downloads, lyrics
//! or videos over its songs, so those stay off for them.
//!
//! Ids keep Spotify's URI form: `spotify:track:<id>`, `spotify:album:<id>`,
//! `spotify:artist:<id>`, `spotify:playlist:<id>`.

#[cfg(feature = "native")]
pub mod embed;
#[cfg(feature = "spotify")]
mod auth;
#[cfg(feature = "spotify")]
pub mod soloist;
#[cfg(feature = "spotify")]
mod web;

use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(feature = "native")]
pub use embed::{playlist, playlist_id};
#[cfg(feature = "spotify")]
pub use auth::{account_info, cancel_login, client_id, login, signed_in, REDIRECT};
#[cfg(feature = "spotify")]
pub use web::{
    album, artist, history, home, library, library_save, like, playlist_add, playlist_create, playlist_edit, playlist_page, playlist_privacy,
    playlist_remove, radio, related, search_all, search_tracks, track_info, HIDDEN,
};

#[cfg(not(feature = "spotify"))]
pub use off::*;

/// Where the account and Soloist live: `<app data>/spotify`.
#[cfg(feature = "spotify")]
pub fn init(app_data: &std::path::Path) {
    auth::init(app_data);
    soloist::init();
}

#[cfg(feature = "spotify")]
type Emit = std::sync::Arc<dyn Fn() + Send + Sync>;

#[cfg(feature = "spotify")]
fn emit() -> &'static std::sync::Mutex<Option<Emit>> {
    static E: std::sync::OnceLock<std::sync::Mutex<Option<Emit>>> = std::sync::OnceLock::new();
    E.get_or_init(Default::default)
}

/// Called when the account or Soloist changes state.
#[cfg(feature = "spotify")]
pub fn set_emit(e: Emit) {
    *emit().lock().unwrap() = Some(e);
}

#[cfg(feature = "spotify")]
pub(crate) fn changed() {
    let e = emit().lock().unwrap().clone();
    if let Some(e) = e {
        e();
    }
}

/// Forget the Spotify account.
#[cfg(feature = "spotify")]
pub fn sign_out() {
    auth::sign_out();
    web::forget();
    changed();
}

/// Without Spotify in the build: no account, and every request says so.
#[cfg(not(feature = "spotify"))]
mod off {
    use anyhow::{bail, Result};

    use crate::models::*;

    macro_rules! off {
        ($($name:ident($($arg:ident: $ty:ty),*) -> $ret:ty;)*) => {
            $(pub async fn $name($($arg: $ty),*) -> Result<$ret> {
                $(let _ = $arg;)*
                bail!("Spotify isn't available in this version of Tarn")
            })*
        };
    }

    off! {
        track_info(id: &str) -> Track;
        album(id: &str) -> Collection;
        artist(id: &str) -> ArtistPage;
        history() -> Vec<Track>;
        home() -> Home;
        library(lite: bool) -> Library;
        library_save(id: &str, save: bool) -> ();
        like(id: &str, action: &str) -> LikeState;
        playlist_page(id: &str, whole: bool) -> Collection;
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

    pub fn sign_out() {}
}

/// A Spotify id (track, album, artist or playlist).
pub fn is_spotify(id: &str) -> bool {
    id.starts_with("spotify:")
}

/// The open.spotify.com page of a Spotify id.
pub fn web_url(id: &str) -> Option<String> {
    let mut parts = id.splitn(3, ':');
    match (parts.next(), parts.next(), parts.next()) {
        (Some("spotify"), Some(kind), Some(rest)) => Some(format!("https://open.spotify.com/{kind}/{rest}")),
        _ => None,
    }
}

static CHOSEN: AtomicBool = AtomicBool::new(false);

/// The music source from the settings: "spotify", or anything else for
/// YouTube Music.
pub fn set_source(source: &str) {
    CHOSEN.store(cfg!(feature = "spotify") && source == "spotify", Ordering::Relaxed);
}

/// Search, Home and the library come from Spotify: it is the chosen source
/// and an account is signed in.
pub fn active() -> bool {
    CHOSEN.load(Ordering::Relaxed) && signed_in()
}

/// Said when songs of both sources would end up in one queue.
pub const NO_MIX: &str = "Spotify and YouTube songs can't be in the same queue";

/// The two songs may not share a queue: one is Spotify's, the other isn't.
pub fn mixes(a: &str, b: &str) -> bool {
    is_spotify(a) != is_spotify(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spotify_ids() {
        assert!(is_spotify("spotify:track:4uLU6hMCjMI75M1A2tKUQC"));
        assert!(!is_spotify("dQw4w9WgXcQ"));
        assert!(!is_spotify("local:abc"));
        assert_eq!(web_url("spotify:track:abc").as_deref(), Some("https://open.spotify.com/track/abc"));
        assert_eq!(web_url("dQw4w9WgXcQ"), None);
        assert!(mixes("spotify:track:a", "dQw4w9WgXcQ"));
        assert!(!mixes("spotify:track:a", "spotify:track:b"));
    }
}
