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
        crate::output::watch(app.player.clone());
        crate::discord::start(app.clone());
        if app.settings.lock().phone_remote {
            let (app2, host2) = (app.clone(), host.clone());
            tauri::async_runtime::spawn(async move {
                let _ = crate::remote::start(app2, host2).await;
            });
        }
        let me = Self { app: AppS(app), host, bus };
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
        crate::mpris::dispatch(&self.app.0, ev);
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
