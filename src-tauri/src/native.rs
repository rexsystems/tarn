//! Backend entry for the native (GPUI) desktop app.
//!
//! The GPUI front end calls the very same commands the Svelte UI calls with
//! `invoke(name, args)` (through the generated `server_api::dispatch`) and
//! gets the very same events (`player`, `auth`, `offline`, ...) from an event
//! bus, so both front ends drive one backend the same way.

use std::sync::Arc;

use serde_json::Value;

use crate::{start_core, App, AppS, Bus, Host};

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
            tauri::async_runtime::block_on(async move { start_core(app, host, None) });
        }
        crate::output::watch(app.player.clone());
        crate::discord::start(app.clone());
        Ok(Self { app: AppS(app), host, bus })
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
