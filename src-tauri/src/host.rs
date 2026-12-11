//! What a command runs against: the shared [`App`] plus where events go.
//!
//! The desktop app gets both from Tauri (`State<Arc<App>>`, `AppHandle`). The
//! web server (`tarn-server`) has no Tauri window, so commands take these two
//! wrappers instead: Tauri still extracts them exactly like before, and the
//! server builds them itself. Same command code either way.

use std::ops::Deref;
use std::sync::Arc;

use serde::Serialize;
use tauri::ipc::{CommandArg, CommandItem, InvokeError};
use tauri::{AppHandle, Runtime, State};

use crate::App;

/// `State<Arc<App>>` that can also be made outside Tauri.
#[derive(Clone)]
pub struct AppS(pub Arc<App>);

impl AppS {
    /// Same as `State::inner`.
    pub fn inner(&self) -> &Arc<App> {
        &self.0
    }
}

impl Deref for AppS {
    type Target = Arc<App>;
    fn deref(&self) -> &Arc<App> {
        &self.0
    }
}

impl<'de, R: Runtime> CommandArg<'de, R> for AppS {
    fn from_command(command: CommandItem<'de, R>) -> Result<Self, InvokeError> {
        let st: State<'_, Arc<App>> = CommandArg::from_command(command)?;
        Ok(AppS(st.inner().clone()))
    }
}

/// Server-side event fan-out: every event as one JSON text frame
/// `{"event": ..., "payload": ...}` for the web clients' WebSocket.
#[derive(Clone)]
pub struct Bus(pub tokio::sync::broadcast::Sender<Arc<str>>);

impl Bus {
    pub fn new() -> Self {
        Bus(tokio::sync::broadcast::channel(512).0)
    }

    pub fn send<S: Serialize>(&self, event: &str, payload: &S) {
        if self.0.receiver_count() == 0 {
            return;
        }
        let frame = serde_json::json!({ "event": event, "payload": payload });
        if let Ok(text) = serde_json::to_string(&frame) {
            let _ = self.0.send(text.into());
        }
    }
}

impl Default for Bus {
    fn default() -> Self {
        Self::new()
    }
}

/// `AppHandle` stand-in: the Tauri app, or the server's event bus.
#[derive(Clone)]
pub enum Host {
    Tauri(AppHandle),
    Server(Bus),
}

impl Host {
    /// Like `tauri::Emitter::emit`.
    pub fn emit<S: Serialize + Clone>(&self, event: &str, payload: S) -> tauri::Result<()> {
        match self {
            Host::Tauri(h) => tauri::Emitter::emit(h, event, payload),
            Host::Server(bus) => {
                bus.send(event, &payload);
                Ok(())
            }
        }
    }

    /// The Tauri handle for desktop-only work (windows, tray, dock...).
    pub fn tauri(&self) -> Option<&AppHandle> {
        match self {
            Host::Tauri(h) => Some(h),
            Host::Server(_) => None,
        }
    }

    pub fn is_server(&self) -> bool {
        matches!(self, Host::Server(_))
    }

    /// A desktop app with a window: Tauri, or the native (GPUI) app, which
    /// runs on the server bus but is still a desktop app for the user.
    pub fn is_desktop(&self) -> bool {
        matches!(self, Host::Tauri(_)) || NATIVE_UI.load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// Set by the native (GPUI) desktop app at start.
pub static NATIVE_UI: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

impl From<AppHandle> for Host {
    fn from(h: AppHandle) -> Self {
        Host::Tauri(h)
    }
}

impl<'de> CommandArg<'de, tauri::Wry> for Host {
    fn from_command(command: CommandItem<'de, tauri::Wry>) -> Result<Self, InvokeError> {
        let h: AppHandle = CommandArg::from_command(command)?;
        Ok(Host::Tauri(h))
    }
}
