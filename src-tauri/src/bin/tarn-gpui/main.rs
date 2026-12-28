//! Tarn desktop app drawn natively with GPUI (no webview).
//!
//!   cargo run --release --features native --bin tarn-gpui
//!
//! Every screen mirrors the Svelte UI in `src/`; the backend is the same
//! command dispatcher (`server_api::dispatch`) the webview calls.

// No console window behind the app on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod app;
mod applelib;
mod assets;
mod bridge;
mod card;
mod card_ui;
mod clip;
mod covers;
mod ctxmenu;
mod desktop;
mod dialogs;
mod filter;
mod fresh;
mod hum_ui;
mod i18n;
mod input;
mod keys;
mod panel;
mod party;
mod menus;
mod alarm;
mod deskly;
mod mini;
mod tv_ui;
mod mixes;
mod palette;
mod np;
mod bgv;
mod mp4d;
mod lytr;
mod lyx;
mod mash_ui;
mod llook;
mod pages;
mod player;
mod popovers;
mod quiz_ui;
mod scrollbar;
mod ready;
mod ring_ui;
mod run;
mod scrobble;
mod search;
mod shell;
mod singing;
mod slider;
mod splash;
mod smart;
mod store;
mod theme;
mod ui;
mod updater;
mod volpop;
mod votes_ui;
mod widgets;
mod wgen;

use std::borrow::Cow;

use gpui::{px, size, App, Bounds, WindowBounds};

fn load_fonts(cx: &App) {
    #[allow(unused_mut)]
    let fonts: Vec<Cow<'static, [u8]>> = vec![
        Cow::Borrowed(include_bytes!("fonts/Inter-400.ttf")),
        Cow::Borrowed(include_bytes!("fonts/Inter-450.ttf")),
        Cow::Borrowed(include_bytes!("fonts/Inter-500.ttf")),
        Cow::Borrowed(include_bytes!("fonts/Inter-550.ttf")),
        Cow::Borrowed(include_bytes!("fonts/Inter-600.ttf")),
        Cow::Borrowed(include_bytes!("fonts/Inter-650.ttf")),
        Cow::Borrowed(include_bytes!("fonts/Inter-700.ttf")),
        Cow::Borrowed(include_bytes!("fonts/Inter-750.ttf")),
        Cow::Borrowed(include_bytes!("fonts/Inter-800.ttf")),
        Cow::Borrowed(include_bytes!("fonts/Inter-850.ttf")),
        Cow::Borrowed(include_bytes!("fonts/Inter-900.ttf")),
    ];
    // WebKitGTK ignores `font-optical-sizing: auto` (every size renders the
    // opsz 14 default), while WebView2 and WKWebView follow it; match each.
    #[cfg(not(target_os = "linux"))]
    let fonts = {
        let mut f = fonts;
        f.extend([
            // Optical-size instances (InterVariable opsz 15..32, `font-optical-sizing: auto`).
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-15-400.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-15-500.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-15-550.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-15-600.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-15-650.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-15-700.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-15-800.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-16-400.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-16-500.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-16-550.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-16-600.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-16-650.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-16-700.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-16-800.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-18-400.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-18-500.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-18-550.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-18-600.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-18-650.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-18-700.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-18-800.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-20-400.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-20-500.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-20-550.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-20-600.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-20-650.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-20-700.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-20-800.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-22-400.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-22-500.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-22-550.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-22-600.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-22-650.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-22-700.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-22-800.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-24-400.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-24-500.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-24-550.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-24-600.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-24-650.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-24-700.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-24-800.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-28-400.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-28-500.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-28-550.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-28-600.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-28-650.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-28-700.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-28-800.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-32-400.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-32-500.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-32-550.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-32-600.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-32-650.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-32-700.ttf")[..]),
            Cow::Borrowed(&include_bytes!("fonts/opsz/Inter-32-800.ttf")[..]),
        ]);
        f
    };
    if let Err(e) = cx.text_system().add_fonts(fonts) {
        eprintln!("fonts: {e:#}");
    }
}

fn main() {
    // Lyrics made with Whisper run as their own process (see ears.rs).
    if tarn_lib::ears::worker_main() {
        return;
    }
    // The sign-in window runs as its own small process (see lib.rs).
    if std::env::args().nth(1).as_deref() == Some("--login-helper") {
        tarn_lib::login_helper();
        return;
    }
    // Renews a device-bound Google session in the sign-in profile, hidden.
    if std::env::args().nth(1).as_deref() == Some("--refresh-helper") {
        tarn_lib::refresh_helper();
        return;
    }
    // Release checks: play a short tone the way playback does (pulse.rs).
    #[cfg(target_os = "linux")]
    if std::env::args().nth(1).as_deref() == Some("--audio-check") {
        std::process::exit(tarn_lib::audio_check());
    }
    if let Some(code) = desktop::run_cli() {
        std::process::exit(code);
    }
    env_logger::init();
    // Closest match to WebKit's grayscale text weight.
    if std::env::var_os("GPUI_FONTS_GRAYSCALE_ENHANCED_CONTRAST").is_none() {
        std::env::set_var("GPUI_FONTS_GRAYSCALE_ENHANCED_CONTRAST", "0");
    }
    // A second launch hands over to the running app and exits.
    if !desktop::claim_single_instance() {
        return;
    }
    let bridge = bridge::Bridge::start().expect("backend");
    let app = gpui_platform::application().with_assets(assets::Assets);
    // macOS: clicking the Dock icon brings the window back, like RunEvent::Reopen.
    app.on_reopen(|cx| desktop::show_main(cx));
    app.run(move |cx: &mut App| {
        // Hiding to the tray closes the main window; the app lives on.
        cx.set_quit_mode(gpui::QuitMode::Explicit);
        load_fonts(cx);
        // WebKitGTK and GNOME default to grayscale antialiasing.
        cx.set_text_rendering_mode(gpui::TextRenderingMode::Grayscale);
        input::bind_keys(cx);
        store::init(bridge.data_dir());
        i18n::set_locale(i18n::system_locale());
        let covers = covers::Covers::new(bridge.data_dir().join("gpui-covers"));
        cx.set_global(bridge);
        cx.set_global(covers);
        cx.set_global(theme::Theme::new(theme::Mode::Dark, None, 0, false));
        let win = std::env::var("TARN_WIN")
            .ok()
            .and_then(|v| v.split_once('x').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?))));
        let bounds = match win {
            Some((w, h)) => WindowBounds::Windowed(Bounds::centered(None, size(px(w), px(h)), cx)),
            None => desktop::initial_bounds(size(px(1240.), px(820.)), cx),
        };
        cx.open_window(desktop::main_options(bounds), desktop::first_window).detach();
        cx.activate(true);
    });
}
