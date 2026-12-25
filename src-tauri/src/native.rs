//! Backend entry for the native (GPUI) desktop app.
//!
//! The GPUI front end calls the very same commands the Svelte UI calls with
//! `invoke(name, args)` (through the generated `server_api::dispatch`) and
//! gets the very same events (`player`, `auth`, `offline`, ...) from an event
//! bus, so both front ends drive one backend the same way.

use std::sync::Arc;

use serde_json::Value;

use crate::{start_core, App, AppS, Bus, Host};
pub use crate::persist::WinGeom;

/// Handle to the running backend. Cheap to clone.
#[derive(Clone)]
pub struct Backend {
    pub app: AppS,
    pub host: Host,
    pub bus: Bus,
    #[cfg(feature = "native")]
    haptics: crate::haptics::Haptics,
    #[cfg(feature = "native")]
    hub: Arc<crate::integrations::Hub>,
}

impl Backend {
    /// Start the backend: settings, session restore, player loop, offline
    /// workers. Same as the desktop app's setup minus the webview.
    pub fn start() -> anyhow::Result<Self> {
        crate::host::NATIVE_UI.store(true, std::sync::atomic::Ordering::Relaxed);
        crate::win::init();
        let app = Arc::new(App::new()?);
        let bus = Bus::new();
        let host = Host::Server(bus.clone());
        // Before the last queue is restored: it may hold local files.
        {
            let host = host.clone();
            crate::local_files::init(app.store.data_dir(), move || {
                let _ = host.emit("local", ());
            });
        }
        if let Some(sess) = crate::persist::load(app.store.data_dir()) {
            let mut ui = app.ui.lock();
            *ui = crate::persist::UiMem {
                view: sess.view,
                search_q: sess.search_q,
                scroll: sess.scroll,
            };
        }
        {
            let app = app.clone();
            let host = host.clone();
            let args: Vec<String> = std::env::args().collect();
            let cold = crate::jumplist::play_id_from_args(&args);
            tauri::async_runtime::block_on(async move { start_core(app, host, cold) });
        }
        // Pick up files added or removed since last time, once startup is over.
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(8));
            if !crate::local_files::status().folders.is_empty() {
                crate::local_files::rescan();
            }
        });
        crate::output::watch(app.player.clone());
        #[cfg(feature = "spotify")]
        {
            use std::sync::atomic::{AtomicBool, Ordering};
            let was = AtomicBool::new(crate::spotify::active());
            crate::spotify::soloist::want(crate::spotify::active());
            let (app2, host2) = (app.clone(), host.clone());
            crate::spotify::set_emit(Arc::new(move || {
                let is = crate::spotify::active();
                if was.swap(is, Ordering::SeqCst) != is {
                    crate::diag::log(format!("music source: {}", if is { "Spotify" } else { "YouTube Music" }));
                    crate::spotify::soloist::want(is);
                    crate::source_changed(&app2, &host2);
                }
                let _ = host2.emit("spotify", serde_json::json!({}));
            }));
            tauri::async_runtime::spawn(crate::spotify::soloist::follow(app.clone()));
        }
        crate::discord::start(app.clone());
        #[cfg(feature = "tv")]
        {
            let host = host.clone();
            crate::tv::set_emit(move |s| {
                let _ = host.emit("tv", s);
            });
        }
        #[cfg(feature = "stems")]
        {
            let (host, host2, host3) = (host.clone(), host.clone(), host.clone());
            crate::separate::set_emit(Arc::new(move |s| {
                let _ = host.emit("voices", s.clone());
            }));
            crate::separate::follow(crate::VoiceDeck(app.clone()));
            crate::sing::follow(crate::VoiceDeck(app.clone()), move |f| {
                let _ = host2.emit("sang", f);
            });
            let host = host3;
            crate::mashup::set_emit(move |s| {
                let _ = host.emit("mashup", s);
            });
        }
        #[cfg(feature = "native")]
        {
            let (host, host2) = (host.clone(), host.clone());
            crate::hum::set_emit(move |s| {
                let _ = host.emit("hum", s);
            });
            crate::dj::voice::set_emit(move |s| {
                let _ = host2.emit("speech", s);
            });
            crate::hum::follow(app.clone());
            crate::dj::follow(app.clone());
        }
        if app.settings.lock().phone_remote {
            let (app2, host2) = (app.clone(), host.clone());
            tauri::async_runtime::spawn(async move {
                let _ = crate::remote::start(app2, host2).await;
            });
        }
        #[cfg(feature = "native")]
        let hub = {
            let a = app.clone();
            let offline = move || a.settings.lock().offline_mode;
            Arc::new(crate::integrations::Hub::new(app.store.data_dir(), app.player.clone(), offline))
        };
        let me = Self {
            #[cfg(feature = "native")]
            hub,
            app: AppS(app),
            host,
            bus,
            #[cfg(feature = "native")]
            haptics: Default::default(),
        };
        me.open_args(&std::env::args().skip(1).collect::<Vec<_>>(), false);
        Ok(me)
    }

    /// Media keys, MPRIS / SMTC and the user's global hotkeys. Windows needs
    /// the main window's HWND for SMTC, so this runs once the window exists.
    pub fn start_media(&self, hwnd: Option<usize>) {
        crate::mpris::start(self.app.0.clone(), self.host.clone(), hwnd);
        // Windows taskbar preview buttons (Like / Previous / Play / Next).
        #[cfg(windows)]
        crate::thumbbar::start_native(self.app.0.clone(), self.host.clone(), hwnd);
    }

    /// Command line of this or a second launch: a jump-list "play" entry or
    /// a `tarn://join?code=` jam invite. `play` is false at start, where the
    /// cold start already took the jump-list track.
    pub fn open_args(&self, args: &[String], play: bool) {
        if play {
            if let Some(id) = crate::jumplist::play_id_from_args(args) {
                crate::play_from_jumplist(self.host.clone(), self.app.0.clone(), id);
            }
        }
        for a in args {
            if let Some(code) = crate::jam::code_from_deep_link(a) {
                crate::jam::set_invite(code);
                let _ = self.host.emit("jam-invite", ());
            }
        }
    }

    /// macOS Dock menu (Play / Previous / Next / Like / Show); main thread.
    #[cfg(target_os = "macos")]
    pub fn dock_install(&self) {
        crate::dock::install_native();
    }

    /// macOS: keep the Dock menu in step with the player; main thread.
    #[cfg(target_os = "macos")]
    pub fn dock_update(&self, track: String, playing: bool, liked: bool) {
        crate::dock::update_native(track, playing, liked);
    }

    /// Dock menu clicks that the backend runs itself (transport keys).
    pub fn media_action(&self, action: &str) {
        use souvlaki::MediaControlEvent as E;
        let ev = match action {
            "play" => E::Toggle,
            "next" => E::Next,
            "prev" => E::Previous,
            _ => return,
        };
        crate::mpris::dispatch(&self.app.0, ev, "tray or Dock menu");
    }

    /// A transport flag from the command line (`tarn --next`).
    pub fn control(&self, flag: &str) {
        use souvlaki::MediaControlEvent as E;
        match flag {
            // Straight to the player: the media-key path reads a quick repeat
            // of Play or Pause as a toggle.
            // `--play <id>` is the jump list's, hence `--resume`.
            "--resume" => self.app.player.resume(),
            "--pause" => self.app.player.pause(),
            "--play-pause" => self.app.player.toggle(),
            "--next" => crate::mpris::dispatch(&self.app.0, E::Next, "command line"),
            "--prev" => crate::mpris::dispatch(&self.app.0, E::Previous, "command line"),
            _ => {}
        }
    }

    /// Scale the output without changing the saved volume.
    pub fn set_trim(&self, mult: f32) {
        self.app.player.set_trim(mult);
    }

    /// Devices of the network that can play for Tarn. Takes a few seconds.
    #[cfg(feature = "tv")]
    pub async fn tv_find(&self) -> Vec<crate::tv::Target> {
        tauri::async_runtime::spawn_blocking(crate::tv::find).await.unwrap_or_default()
    }

    /// Play on `target` instead of this computer.
    #[cfg(feature = "tv")]
    pub async fn tv_start(&self, target: crate::tv::Target) -> Result<(), String> {
        let (player, host) = (self.app.player.clone(), self.host.clone());
        let end = move |why: String| {
            let _ = host.emit("toast", why);
        };
        tauri::async_runtime::spawn_blocking(move || crate::tv::start(player, target, end)).await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())
    }

    /// The latest of each artist (channel ids), one after another so as not to
    /// be a burden, and with `page` YouTube's own page of new releases.
    #[cfg(feature = "native")]
    pub async fn latest_of(&self, artists: Vec<String>, page: bool) -> (Option<Vec<crate::models::ShelfItem>>, Vec<(String, Vec<crate::models::ShelfItem>)>) {
        let ytm = &self.app.ytm;
        let all = if page { ytm.new_releases().await.ok() } else { None };
        let all = all.map(|h| h.shelves.into_iter().flat_map(|s| s.items).filter(|i| i.kind == "album").collect());
        let mut out = vec![];
        for id in artists {
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            if let Ok(v) = ytm.artist_latest(&id).await {
                out.push((id, v));
            }
        }
        (all, out)
    }

    /// A notification of the system.
    #[cfg(feature = "native")]
    pub fn notify(&self, title: String, body: String) {
        std::thread::spawn(move || crate::mpris::notify(&title, &body, 8000));
    }

    /// The same with buttons. What is clicked comes back as a "notice" event,
    /// together with the song it is about.
    #[cfg(feature = "native")]
    pub fn notify_ready(&self, title: String, body: String, buttons: Vec<(String, String)>, track: Option<crate::models::Track>) {
        let host = self.host.clone();
        std::thread::spawn(move || {
            crate::mpris::ask(&title, &body, &buttons, |action| {
                let _ = host.emit("notice", serde_json::json!({ "action": action, "track": track }));
            })
        });
    }

    /// A whole song decoded, to cut a piece out of.
    #[cfg(feature = "native")]
    pub async fn snip_open(&self, t: crate::models::Track) -> Result<Arc<crate::snip::Song>, String> {
        crate::snip::open(&self.app, t).await
    }

    #[cfg(feature = "native")]
    pub async fn snip_bytes(&self, id: String) -> Result<Vec<u8>, String> {
        crate::snip::bytes(&self.app, &id).await
    }

    /// Saves the piece, and offers it to the phone when there is a network.
    #[cfg(feature = "native")]
    pub async fn save_ringtone(&self, s: Arc<crate::snip::Song>, from: f64, to: f64, fades: bool, page: crate::send::Page) -> Result<(std::path::PathBuf, Option<crate::send::Offer>), String> {
        let cover = crate::mashup::cover(&self.app, &s.track).await;
        let path = tokio::task::spawn_blocking(move || s.save_ringtone(from, to, fades, cover)).await.map_err(|e| e.to_string())??;
        let offer = crate::send::offer(path.clone(), page).await.ok();
        Ok((path, offer))
    }

    /// Beats a minute of the songs that were measured.
    #[cfg(feature = "native")]
    pub fn tempos(&self, ids: &[String]) -> std::collections::HashMap<String, f64> {
        self.app.analysis.step_bpms(ids)
    }

    /// Measure a song that is already here.
    #[cfg(feature = "native")]
    pub fn measure(&self, id: &str) {
        crate::analyze_prefetched(&self.app.ytm, &self.app.player, id);
    }

    /// Play at this speed, in the song's own key; None: as the settings say.
    #[cfg(feature = "native")]
    pub fn set_pace(&self, speed: Option<f64>) {
        self.app.player.set_pace(speed);
    }

    /// Put the voice of one song over the music of another ("mashup" events).
    #[cfg(feature = "stems")]
    pub fn mash_start(&self, voice: crate::models::Track, music: crate::models::Track, nth: usize) {
        tauri::async_runtime::spawn(crate::mashup::start(self.app.inner().clone(), voice, music, nth));
    }

    /// Which songs of `pool` would go with `song` as the voice or the music.
    #[cfg(feature = "stems")]
    pub async fn mash_pairs(&self, song: crate::models::Track, sings: bool, pool: Vec<crate::models::Track>) -> Vec<(f32, crate::models::Track)> {
        crate::mashup::pairs(&self.app, &song, sings, pool).await
    }

    #[cfg(feature = "native")]
    pub fn set_haptics(&self, on: bool) {
        if on {
            self.haptics.start(self.app.player.clone());
        } else {
            self.haptics.stop();
        }
    }

    #[cfg(feature = "native")]
    pub fn set_haptics_max(&self, percent: u32) {
        self.haptics.set_max(percent);
    }

    #[cfg(feature = "native")]
    pub fn haptics_status(&self) -> crate::HapticsStatus {
        self.haptics.status()
    }

    #[cfg(feature = "native")]
    pub fn integrations(&self) -> crate::Integrations {
        self.hub.config()
    }

    #[cfg(feature = "native")]
    pub fn set_integrations(&self, config: crate::Integrations) {
        self.hub.apply(config);
    }

    #[cfg(feature = "native")]
    pub fn integration_note(&self, kind: crate::Integration) -> Option<crate::IntegrationNote> {
        self.hub.note(kind)
    }

    /// Save the playback session; `geom` is the window (physical px).
    pub fn save_session(&self, geom: Option<crate::persist::WinGeom>) {
        crate::persist::save_app(&self.app.0, geom);
    }

    /// The window geometry saved last time.
    pub fn saved_window(&self) -> Option<crate::persist::WinGeom> {
        crate::persist::load(self.app.store.data_dir()).and_then(|s| s.window)
    }

    /// Quitting: save the session and flush listening stats.
    pub fn shutdown(&self, geom: Option<crate::persist::WinGeom>) {
        // A TV would go on waiting for more.
        #[cfg(feature = "tv")]
        crate::tv::shutdown();
        // Soloist is a separate process: it would keep playing after Tarn.
        #[cfg(feature = "spotify")]
        crate::spotify::soloist::stop();
        // Give the stop message a moment to leave before the process does.
        #[cfg(feature = "native")]
        self.hub.shutdown();
        #[cfg(feature = "native")]
        if self.haptics.stop() {
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
        self.save_session(geom);
        self.app.stats.flush();
        crate::close_login_helper();
    }

    /// `invoke(cmd, args)` exactly like the frontend.
    pub async fn invoke(&self, cmd: &str, args: Value) -> Result<Value, String> {
        crate::server_api::dispatch(self.app.clone(), self.host.clone(), cmd, args).await
    }

    /// Run a future on the backend's runtime.
    pub fn spawn<F>(&self, f: F)
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        tauri::async_runtime::spawn(f);
    }

    /// Every backend event as `(name, payload)`.
    pub fn events(&self) -> tokio::sync::broadcast::Receiver<Arc<str>> {
        self.bus.0.subscribe()
    }

    pub fn data_dir(&self) -> std::path::PathBuf {
        self.app.store.data_dir().to_path_buf()
    }
}

/// On-disk copy of a downloaded cover (the `tarncover` protocol's file).
pub fn offline_cover(url: &str) -> Option<std::path::PathBuf> {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in url.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    Some(crate::offline::root_dir().join("covers").join(format!("{h:016x}")))
}

pub use crate::models;

/// Folder of the background-video cache (`bg_video` answers name a file in it).
pub fn bg_video_dir() -> std::path::PathBuf {
    crate::bgvideo::dir()
}
