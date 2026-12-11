//! Desktop integration the Tauri shell used to give us (tray, hiding to tray).

use gpui::{Context, Window};

use crate::app::Tarn;

pub fn hide_to_tray(window: &mut Window, _cx: &mut Context<Tarn>) {
    window.minimize_window();
}
