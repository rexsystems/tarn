//! The GPUI side of `invoke()` / `listen()`: every call goes through the same
//! command dispatcher the Svelte UI uses, and backend events come back as
//! `(name, payload)` pairs.
//!
//! `TARN_FIXTURES=<dir>` runs the UI on `<dir>/<command>.json` answers instead
//! of the real backend (screenshots, layout work); see scripts/gpui-ref.

use std::path::PathBuf;
use std::sync::Arc;

use futures::channel::oneshot;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tarn_lib::native::Backend;

#[derive(Clone)]
pub struct Bridge {
    pub be: Option<Backend>,
    pub fixtures: Option<PathBuf>,
    pub http: reqwest::Client,
}

impl gpui::Global for Bridge {}

pub type Reply = Result<Value, String>;

impl Bridge {
    pub fn start() -> anyhow::Result<Self> {
        let fixtures = std::env::var_os("TARN_FIXTURES").map(PathBuf::from);
        let be = if fixtures.is_some() { None } else { Some(Backend::start()?) };
        let http = reqwest::Client::builder()
            .user_agent("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0 Safari/537.36")
            .build()?;
        Ok(Self { be, fixtures, http })
    }

    pub fn is_fixture(&self) -> bool {
        self.fixtures.is_some()
    }

    /// `invoke(cmd, args)`; resolves on any executor.
    pub fn call(&self, cmd: &str, args: Value) -> impl std::future::Future<Output = Reply> + 'static {
        let (tx, rx) = oneshot::channel();
        if let Some(dir) = &self.fixtures {
            let path = dir.join(format!("{cmd}.json"));
            let v = std::fs::read(&path)
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or(Value::Null);
            let _ = tx.send(Ok(v));
        } else if let Some(be) = self.be.clone() {
            let cmd = cmd.to_string();
            tauri::async_runtime::spawn(async move {
                let r = be.invoke(&cmd, args).await;
                if let Err(e) = &r {
                    eprintln!("invoke {cmd}: {e}");
                }
                let _ = tx.send(r);
            });
        } else {
            let _ = tx.send(Err("no backend".into()));
        }
        async move { rx.await.unwrap_or_else(|_| Err("cancelled".into())) }
    }

    /// Typed `invoke`.
    pub fn get<T: DeserializeOwned + 'static>(
        &self,
        cmd: &str,
        args: Value,
    ) -> impl std::future::Future<Output = Result<T, String>> + 'static {
        let f = self.call(cmd, args);
        async move {
            let v = f.await?;
            serde_json::from_value(v).map_err(|e| e.to_string())
        }
    }

    /// Fire and forget.
    pub fn send(&self, cmd: &str, args: Value) {
        let f = self.call(cmd, args);
        std::mem::drop(tauri::async_runtime::spawn(async move {
            let _ = f.await;
        }));
    }

    /// Backend events, forwarded from the bus thread.
    pub fn events(&self) -> futures::channel::mpsc::UnboundedReceiver<(String, Value)> {
        let (tx, rx) = futures::channel::mpsc::unbounded();
        if let Some(be) = &self.be {
            let mut sub = be.events();
            std::thread::Builder::new()
                .name("tarn-events".into())
                .spawn(move || loop {
                    match sub.blocking_recv() {
                        Ok(frame) => {
                            let Ok(v) = serde_json::from_str::<Value>(&frame) else { continue };
                            let name = v.get("event").and_then(|e| e.as_str()).unwrap_or_default().to_string();
                            let payload = v.get("payload").cloned().unwrap_or(Value::Null);
                            if tx.unbounded_send((name, payload)).is_err() {
                                return;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(_) => return,
                    }
                })
                .ok();
        }
        rx
    }

    /// Run a future on the backend runtime and get its result anywhere.
    pub fn run<T: Send + 'static>(
        &self,
        f: impl std::future::Future<Output = T> + Send + 'static,
    ) -> impl std::future::Future<Output = Option<T>> + 'static {
        let (tx, rx) = oneshot::channel();
        tauri::async_runtime::spawn(async move {
            let _ = tx.send(f.await);
        });
        async move { rx.await.ok() }
    }

    pub fn data_dir(&self) -> PathBuf {
        match &self.be {
            Some(be) => be.data_dir(),
            None => std::env::temp_dir().join("tarn-gpui-fixture"),
        }
    }
}

pub type Shared<T> = Arc<T>;
