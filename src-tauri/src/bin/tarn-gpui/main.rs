//! Tarn desktop app drawn natively with GPUI (no webview).
//!
//!   cargo run --release --features native --bin tarn-gpui
//!
//! Every screen mirrors the Svelte UI in `src/`; the backend is the same
//! command dispatcher (`server_api::dispatch`) the webview calls.

mod actions;
mod app;
mod assets;
mod bridge;
mod covers;
mod desktop;
mod dialogs;
mod filter;
mod i18n;
mod input;
mod menus;
mod mini;
mod pages;
mod player;
mod popovers;
mod scrollbar;
mod search;
mod shell;
mod slider;
mod store;
mod theme;
mod ui;
mod widgets;

use std::borrow::Cow;

use gpui::{prelude::*, px, size, App, Bounds, WindowBounds, WindowDecorations, WindowOptions};

fn load_fonts(cx: &App) {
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
    if let Err(e) = cx.text_system().add_fonts(fonts) {
        eprintln!("fonts: {e:#}");
    }
}

fn main() {
    env_logger::init();
    let bridge = bridge::Bridge::start().expect("backend");
    gpui_platform::application().with_assets(assets::Assets).run(move |cx: &mut App| {
        load_fonts(cx);
        input::bind_keys(cx);
        store::init(bridge.data_dir());
        i18n::set_locale(i18n::system_locale());
        let covers = covers::Covers::new(bridge.data_dir().join("gpui-covers"));
        cx.set_global(bridge);
        cx.set_global(covers);
        cx.set_global(theme::Theme::new(theme::Mode::Dark, None, 0, false));
        let (w, h) = std::env::var("TARN_WIN")
            .ok()
            .and_then(|v| v.split_once('x').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?))))
            .unwrap_or((1240f32, 820f32));
        let bounds = Bounds::centered(None, size(px(w), px(h)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(900.), px(620.))),
                window_decorations: Some(WindowDecorations::Client),
                app_id: Some("tarn".into()),
                titlebar: None,
                ..Default::default()
            },
            |window, cx| {
                let root = cx.new(|cx| app::Tarn::new(window, cx));
                let fh = root.read(cx).focus.clone();
                window.focus(&fh, cx);
                root
            },
        )
        .detach();
        cx.activate(true);
    });
}
