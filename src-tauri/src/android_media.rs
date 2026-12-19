//! Android media notification bridge.
//!
//! The Kotlin `PlaybackService` (foreground service + MediaSession) polls
//! `nativeState()` about once a second and sends button presses back through
//! `nativeAction()`. Keeping it pull-based means Rust never needs a JavaVM
//! handle or an Activity reference.

use std::sync::{Arc, OnceLock};

use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jdouble, jstring, JNI_TRUE};
use jni::JNIEnv;

use crate::player::NextChoice;

static APP: OnceLock<Arc<crate::App>> = OnceLock::new();

pub fn start(app: Arc<crate::App>) {
    let _ = APP.set(app);
}

fn state_json() -> String {
    let Some(app) = APP.get() else {
        return "{}".into();
    };
    let login = crate::login::android::take_request();
    let snap = app.player.snapshot();
    let cast = crate::cast::status();
    let playing = if cast.connected { cast.playing } else { snap.playing };
    let position = if cast.connected { cast.position } else { snap.position };
    let duration = if cast.connected && cast.duration > 0.0 {
        cast.duration
    } else {
        snap.duration
    };
    match snap.track.as_ref() {
        Some(t) => serde_json::json!({
            "login": login,
            "has": true,
            "id": t.id,
            "title": t.title,
            "artist": t.artists.join(", "),
            "album": t.album,
            "cover": t.cover,
            "playing": playing,
            "position": position.max(0.0),
            "duration": duration.max(0.0),
        })
        .to_string(),
        None => serde_json::json!({ "has": false, "login": login }).to_string(),
    }
}

fn act(action: &str) {
    let Some(app) = APP.get().cloned() else {
        return;
    };
    let casting = crate::cast::is_connected();
    match action {
        "toggle" => {
            if casting {
                if crate::cast::status().playing {
                    crate::cast::send_pause();
                } else {
                    crate::cast::send_play();
                }
            } else {
                app.player.toggle();
            }
        }
        "play" => {
            if casting {
                crate::cast::send_play();
            } else if app.player.snapshot().track.is_none() {
                let app2 = app.clone();
                tauri::async_runtime::spawn(async move {
                    let (mut q, mut idx) = app2.player.queue_and_index();
                    if q.is_empty() {
                        q = app2.recent.list();
                        idx = 0;
                    }
                    if q.is_empty() {
                        q = app2.liked_tracks.lock().clone();
                        idx = 0;
                    }
                    if let Some(t) = q.get(idx).cloned() {
                        let _ = crate::start_playback(&app2, t, q, idx).await;
                    }
                });
            } else {
                app.player.resume();
            }
        }
        "pause" => {
            if casting {
                crate::cast::send_pause();
            } else {
                app.player.pause();
            }
        }
        "stop" => {
            if casting {
                crate::cast::send_pause();
            } else {
                app.player.stop();
            }
        }
        "next" => {
            tauri::async_runtime::spawn(async move {
                if let Err(e) = crate::advance(&app, true).await {
                    eprintln!("media next: {e}");
                }
            });
        }
        "prev" => {
            tauri::async_runtime::spawn(async move {
                match app.player.prev_choice() {
                    NextChoice::SeekZero => app.player.seek(0.0),
                    NextChoice::Play(i) => {
                        let (q, _) = app.player.queue_and_index();
                        if let Some(t) = q.get(i).cloned() {
                            let _ = crate::start_playback(&app, t, q, i).await;
                        }
                    }
                    _ => {}
                }
            });
        }
        other => {
            if let Some(secs) = other.strip_prefix("seek:").and_then(|s| s.parse::<f64>().ok()) {
                if casting {
                    crate::cast::send_seek(secs.max(0.0));
                } else {
                    app.player.seek(secs.max(0.0));
                }
            }
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_app_tarn_desktop_MediaBridge_nativeState(
    env: JNIEnv,
    _class: JClass,
) -> jstring {
    env.new_string(state_json())
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_app_tarn_desktop_MediaBridge_nativeAction(
    mut env: JNIEnv,
    _class: JClass,
    action: JString,
) {
    if let Ok(s) = env.get_string(&action) {
        let a: String = s.into();
        act(&a);
    }
}

#[no_mangle]
pub extern "system" fn Java_app_tarn_desktop_MediaBridge_nativeLoginCookies(
    mut env: JNIEnv,
    _class: JClass,
    header: JString,
) {
    if let Ok(s) = env.get_string(&header) {
        crate::login::android::finish(s.into());
    }
}

#[no_mangle]
pub extern "system" fn Java_app_tarn_desktop_MediaBridge_nativeLoginCancel(
    _env: JNIEnv,
    _class: JClass,
) {
    crate::login::android::cancel();
}

#[no_mangle]
pub extern "system" fn Java_app_tarn_desktop_MediaBridge_nativeCastPoll(
    env: JNIEnv,
    _class: JClass,
) -> jstring {
    let s = crate::cast::poll_cmd().unwrap_or_default();
    env.new_string(s)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_app_tarn_desktop_MediaBridge_nativeCastState(
    mut env: JNIEnv,
    _class: JClass,
    connected: jboolean,
    device: JString,
    playing: jboolean,
    position: jdouble,
    duration: jdouble,
) {
    let dev: Option<String> = env.get_string(&device).ok().map(Into::into);
    crate::cast::update_from_kotlin(
        connected == JNI_TRUE,
        dev,
        playing == JNI_TRUE,
        position,
        duration,
    );
}

fn browse_json(parent_id: &str) -> String {
    if parent_id == "__ROOT__" {
        return serde_json::Value::Array(vec![
            serde_json::json!({ "id": "__QUEUE__", "title": "Up Next", "subtitle": "Current queue", "cover": "", "browsable": true, "playable": false }),
            serde_json::json!({ "id": "__LIKED__", "title": "Liked Music", "subtitle": "Your liked songs", "cover": "", "browsable": true, "playable": false }),
            serde_json::json!({ "id": "__RECENT__", "title": "Recently Played", "subtitle": "Recent tracks", "cover": "", "browsable": true, "playable": false }),
            serde_json::json!({ "id": "__PLAYLISTS__", "title": "Playlists", "subtitle": "Your library playlists", "cover": "", "browsable": true, "playable": false }),
        ])
        .to_string();
    }
    let Some(app) = APP.get().cloned() else {
        return "[]".into();
    };
    let track_item = |id: String, t: &crate::models::Track| {
        serde_json::json!({
            "id": id,
            "title": t.title,
            "subtitle": t.artists.join(", "),
            "cover": t.cover.as_deref().unwrap_or(""),
            "browsable": false,
            "playable": true,
        })
    };
    let items: Vec<serde_json::Value> = match parent_id {
        "__QUEUE__" => {
            let (q, _) = app.player.queue_and_index();
            q.iter()
                .take(80)
                .enumerate()
                .map(|(i, t)| track_item(format!("queue:{i}:{}", t.id), t))
                .collect()
        }
        "__LIKED__" => {
            let mut list = app.liked_tracks.lock().clone();
            if list.is_empty() {
                if let Ok(lib) = tauri::async_runtime::block_on(app.ytm.library()) {
                    list = lib.liked;
                }
            }
            list.iter()
                .take(80)
                .map(|t| track_item(format!("liked:{}", t.id), t))
                .collect()
        }
        "__RECENT__" => app
            .recent
            .list()
            .iter()
            .take(80)
            .map(|t| track_item(format!("recent:{}", t.id), t))
            .collect(),
        "__PLAYLISTS__" => match tauri::async_runtime::block_on(app.ytm.library()) {
            Ok(lib) => lib
                .playlists
                .iter()
                .take(50)
                .map(|p| {
                    serde_json::json!({
                        "id": format!("playlist:{}", p.id),
                        "title": p.name,
                        "subtitle": p.subtitle.as_deref().unwrap_or("Playlist"),
                        "cover": p.cover.as_deref().unwrap_or(""),
                        "browsable": true,
                        "playable": false,
                    })
                })
                .collect(),
            Err(_) => Vec::new(),
        },
        other => {
            if let Some(pid) = other.strip_prefix("playlist:") {
                match tauri::async_runtime::block_on(app.ytm.playlist(pid)) {
                    Ok(col) => col
                        .tracks
                        .iter()
                        .take(100)
                        .enumerate()
                        .map(|(i, t)| track_item(format!("pltrack:{pid}:{i}:{}", t.id), t))
                        .collect(),
                    Err(_) => Vec::new(),
                }
            } else {
                Vec::new()
            }
        }
    };
    serde_json::Value::Array(items).to_string()
}

fn play_media_id(media_id: &str) {
    let Some(app) = APP.get().cloned() else {
        return;
    };
    let id = media_id.to_string();
    tauri::async_runtime::spawn(async move {
        if let Some(rest) = id.strip_prefix("queue:") {
            if let Some((idx_s, _)) = rest.split_once(':') {
                if let Ok(idx) = idx_s.parse::<usize>() {
                    let (q, _) = app.player.queue_and_index();
                    if let Some(t) = q.get(idx).cloned() {
                        let _ = crate::start_playback(&app, t, q, idx).await;
                    }
                }
            }
            return;
        }
        if let Some(vid) = id.strip_prefix("liked:") {
            let mut list = app.liked_tracks.lock().clone();
            if list.is_empty() {
                if let Ok(lib) = app.ytm.library().await {
                    list = lib.liked;
                }
            }
            if let Some(idx) = list.iter().position(|t| t.id == vid) {
                let t = list[idx].clone();
                let _ = crate::start_playback(&app, t, list, idx).await;
            }
            return;
        }
        if let Some(vid) = id.strip_prefix("recent:") {
            let list = app.recent.list();
            if let Some(idx) = list.iter().position(|t| t.id == vid) {
                let t = list[idx].clone();
                let _ = crate::start_playback(&app, t, list, idx).await;
            }
            return;
        }
        if let Some(rest) = id.strip_prefix("pltrack:") {
            let mut parts = rest.splitn(3, ':');
            if let (Some(pid), Some(idx_s), Some(_vid)) = (parts.next(), parts.next(), parts.next()) {
                if let Ok(idx) = idx_s.parse::<usize>() {
                    if let Ok(col) = app.ytm.playlist(pid).await {
                        if let Some(t) = col.tracks.get(idx).cloned() {
                            let _ = crate::start_playback(&app, t, col.tracks, idx).await;
                        }
                    }
                }
            }
        }
    });
}

fn play_from_search(query: &str) {
    let Some(app) = APP.get().cloned() else {
        return;
    };
    let q = query.trim().to_string();
    if q.is_empty() {
        app.player.resume();
        return;
    }
    tauri::async_runtime::spawn(async move {
        if let Ok(tracks) = app.ytm.search_tracks(&q).await {
            if let Some(first) = tracks.first().cloned() {
                let _ = crate::start_playback(&app, first, tracks, 0).await;
            }
        }
    });
}

#[no_mangle]
pub extern "system" fn Java_app_tarn_desktop_MediaBridge_nativeBrowse(
    mut env: JNIEnv,
    _class: JClass,
    parent_id: JString,
) -> jstring {
    let pid: String = env.get_string(&parent_id).map(Into::into).unwrap_or_default();
    let json = std::panic::catch_unwind(|| browse_json(&pid)).unwrap_or_else(|_| "[]".into());
    env.new_string(json)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_app_tarn_desktop_MediaBridge_nativePlayMediaId(
    mut env: JNIEnv,
    _class: JClass,
    media_id: JString,
) {
    if let Ok(s) = env.get_string(&media_id) {
        let id: String = s.into();
        play_media_id(&id);
    }
}

#[no_mangle]
pub extern "system" fn Java_app_tarn_desktop_MediaBridge_nativePlayFromSearch(
    mut env: JNIEnv,
    _class: JClass,
    query: JString,
) {
    if let Ok(s) = env.get_string(&query) {
        let q: String = s.into();
        play_from_search(&q);
    }
}

#[no_mangle]
pub extern "system" fn Java_app_tarn_desktop_MediaBridge_nativeAudioRouteChanged(
    _env: JNIEnv,
    _class: JClass,
) {
    if let Some(app) = APP.get() {
        if !crate::cast::is_connected() {
            app.player.set_output_device(None);
        }
    }
}
