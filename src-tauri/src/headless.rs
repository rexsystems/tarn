//! Tarn without the webview: the same backend (session, player, transitions,
//! autoplay, YouTube Music) driven by another front end - the GPUI app in
//! `src/bin/tarn-gpui`. Everything here goes through the same functions the
//! Tauri commands use, so both front ends behave the same.

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::models::{
    AuthStatus, Collection, Home, LikeState, Library, Lyrics, PlayerState, SearchResults, Settings,
    Track,
};
use crate::App;

/// Handle to a running backend. Cheap to clone.
#[derive(Clone)]
pub struct Core {
    app: Arc<App>,
}

impl Core {
    /// Open settings / cache / session store, start the audio engine, restore
    /// the saved YouTube session and run the background loop (crossfades,
    /// end of track, autoplay, cookie rotation).
    pub fn start() -> anyhow::Result<Self> {
        let app = Arc::new(App::new()?);
        {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                crate::restore_session_core(&app, || {}).await;
            });
        }
        tick_loop(app.clone());
        Ok(Self { app })
    }

    /// Run a future on the backend's runtime.
    pub fn spawn<F>(&self, f: F)
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        tauri::async_runtime::spawn(f);
    }

    // ------------------------------------------------------------ player

    pub fn state(&self) -> PlayerState {
        self.app.player.snapshot()
    }

    pub fn toggle(&self) {
        self.app.player.toggle();
    }

    pub fn seek(&self, seconds: f64) {
        self.app.player.seek(seconds);
    }

    pub fn set_volume(&self, volume: f32) {
        self.app.player.set_volume(volume.clamp(0.0, 1.0));
    }

    pub fn set_shuffle(&self, on: bool) {
        self.app.player.set_shuffle(on);
    }

    pub fn cycle_repeat(&self) -> String {
        self.app.player.cycle_repeat()
    }

    pub async fn play(&self, track: Track, queue: Vec<Track>, index: usize) -> Result<(), String> {
        crate::start_playback(&self.app, track, queue, index).await
    }

    pub async fn next(&self) -> Result<(), String> {
        crate::advance(&self.app, true).await
    }

    pub async fn prev(&self) -> Result<(), String> {
        crate::prev_core(&self.app).await
    }

    pub fn queue_add(&self, tracks: Vec<Track>, next: bool) {
        if next {
            self.app.player.insert_next(tracks);
        } else {
            self.app.player.append(tracks);
        }
        let (q, i) = self.app.player.queue_and_index();
        crate::prefetch_ahead(&self.app, &q, i);
    }

    pub async fn radio(&self, id: String) -> Result<(), String> {
        let tracks = self.app.ytm.radio(&id).await.map_err(|e| e.to_string())?;
        let seed = self.app.player.snapshot().track.filter(|t| t.id == id);
        let tracks = crate::ytm::seed_first(tracks, seed, &id);
        let Some(t) = tracks.first().cloned() else {
            return Err("No radio tracks".into());
        };
        crate::start_playback(&self.app, t, tracks, 0).await
    }

    pub async fn like(&self, id: String, action: &str, track: Option<Track>) -> Result<LikeState, String> {
        crate::like_track_core(&self.app, id, action.to_string(), track).await
    }

    /// A message the backend wants shown ("Couldn't play X, skipping").
    pub fn take_toast(&self) -> Option<String> {
        self.app.pending_toast.lock().take()
    }

    // ------------------------------------------------------------ content

    pub async fn home(&self) -> Result<Home, String> {
        crate::wait_session_ready(&self.app).await;
        self.app
            .ytm
            .home(None, |_| {})
            .await
            .map_err(|e| e.to_string())
    }

    pub async fn library(&self) -> Result<Library, String> {
        crate::wait_session_ready(&self.app).await;
        crate::get_library_core(&self.app).await
    }

    pub async fn search(&self, query: String) -> Result<SearchResults, String> {
        self.app.ytm.search_all(&query).await.map_err(|e| e.to_string())
    }

    pub async fn playlist(&self, id: String) -> Result<Collection, String> {
        crate::get_playlist_core(&self.app, id).await
    }

    pub async fn album(&self, id: String) -> Result<Collection, String> {
        crate::wait_for_session(&self.app).await;
        self.app.ytm.album(&id).await.map_err(|e| e.to_string())
    }

    pub async fn lyrics(&self, id: String) -> Result<Lyrics, String> {
        crate::get_lyrics_core(&self.app, id).await
    }

    // ------------------------------------------------------------ account / settings

    pub fn auth(&self) -> AuthStatus {
        self.app.auth.lock().clone()
    }

    pub fn settings(&self) -> Settings {
        self.app.settings.lock().clone()
    }

    pub fn set_settings(&self, settings: Settings) {
        crate::set_settings_core(&self.app, settings);
    }

    /// Where cover images downloaded for the GPUI app are kept.
    pub fn cover_dir(&self) -> std::path::PathBuf {
        self.app.store.data_dir().join("gpui-covers")
    }

    pub fn http(&self) -> reqwest::Client {
        self.app.http.clone()
    }
}

/// The webview build's `emit_loop` without the emitting: the 200 ms heartbeat
/// that starts crossfades, moves on at the end of a track, grows the
/// autoplay queue and keeps the rotated cookies saved.
fn tick_loop(app: Arc<App>) {
    std::thread::spawn(move || {
        let mut last_stats = Instant::now();
        loop {
            std::thread::sleep(Duration::from_millis(200));
            if let Some(header) = app.ytm.harvest_cookies() {
                if let Err(e) = app.store.save(&header) {
                    eprintln!("session persist (rotated cookies): {e}");
                }
            }
            crate::maybe_blend(&app);
            crate::ensure_autoplay_buffer(&app);
            if let Some((track, queue, index, pos, play)) = app.player.take_recover() {
                let app2 = app.clone();
                tauri::async_runtime::spawn(async move {
                    app2.ytm.invalidate(&track.id);
                    let r = crate::start_playback_at(&app2, track, queue, index, pos, !play, false, false)
                        .await;
                    app2.player.recover_finished();
                    if let Err(e) = r {
                        eprintln!("recover failed: {e}; holding track (no skip)");
                    }
                });
            }
            if app.player.take_ended() {
                let app2 = app.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = crate::advance(&app2, false).await;
                });
            }
            if last_stats.elapsed() >= Duration::from_millis(200) {
                let st = app.player.snapshot();
                app.stats.tick(&st);
                last_stats = Instant::now();
            }
        }
    });
}
