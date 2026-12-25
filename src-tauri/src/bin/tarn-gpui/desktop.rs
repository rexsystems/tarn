//! Desktop integration the Tauri shell used to give us: the main window's
//! life (close to tray, show / hide, saved size and place), the tray icon,
//! single instance and the backend's window events.

use std::io::{BufRead, BufReader, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::time::Duration;

use gpui::{
    point, px, size, AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, Global, Pixels, Size, Window,
    WindowBounds, WindowDecorations, WindowOptions,
};
use serde::{Deserialize, Serialize};

use crate::app::Tarn;
use crate::bridge::Bridge;

pub const MIN_W: f32 = 900.;
pub const MIN_H: f32 = 620.;

/// The app's windows and tray, kept across hide / show.
pub struct Desktop {
    pub root: Entity<Tarn>,
    /// The main window while it is shown (on Linux it is closed while hidden
    /// to the tray, the Tauri app's `hide()`).
    pub main: Option<AnyWindowHandle>,
    /// The mini player window and whether it is the tray popup.
    pub mini: Option<(AnyWindowHandle, bool)>,
    /// Lyrics floating on the desktop.
    pub deskly: Option<AnyWindowHandle>,
    /// Last known main window bounds (for reopening and saving).
    pub bounds: Option<WindowBounds>,
    /// Physical/logical ratio of the main window.
    pub scale: f32,
    media_started: bool,
    /// What the main window is called right now.
    title: String,
    tray: Option<tray::Tray>,
    tray_broken: bool,
}

impl Global for Desktop {}

// ---- saved window geometry -------------------------------------------------------

/// Logical px; the Tauri app keeps its own (physical) copy in playback.json.
#[derive(Serialize, Deserialize, Clone, Copy, Debug)]
struct Geom {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    #[serde(default)]
    maximized: bool,
}

fn data_dir() -> PathBuf {
    dirs::data_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("tarn")
}

fn geom_path() -> PathBuf {
    data_dir().join("gpui-window.json")
}

/// Where the main window opens: last time's size and place when it is still
/// on a display, else centered.
pub fn initial_bounds(default: Size<Pixels>, cx: &App) -> WindowBounds {
    let saved = if std::env::var_os("TARN_FIXTURES").is_some() {
        None
    } else {
        std::fs::read(geom_path()).ok().and_then(|b| serde_json::from_slice::<Geom>(&b).ok())
    };
    let Some(g) = saved else {
        return WindowBounds::Windowed(Bounds::centered(None, default, cx));
    };
    let w = g.w.clamp(MIN_W, 8000.);
    let h = g.h.clamp(MIN_H, 8000.);
    // At least 80px of the title bar should sit on a display.
    let tx = g.x + 80f32.min(w);
    let ty = g.y + 24.;
    let on = cx.displays().iter().any(|d| {
        let b = d.bounds();
        let (l, t) = (f32::from(b.origin.x), f32::from(b.origin.y));
        let (r, bt) = (l + f32::from(b.size.width), t + f32::from(b.size.height));
        tx >= l && tx < r && ty >= t && ty < bt
    });
    let b = if on {
        Bounds { origin: point(px(g.x), px(g.y)), size: size(px(w), px(h)) }
    } else {
        Bounds::centered(None, size(px(w), px(h)), cx)
    };
    if g.maximized {
        WindowBounds::Maximized(b)
    } else {
        WindowBounds::Windowed(b)
    }
}

fn save_geom(b: WindowBounds) {
    if std::env::var_os("TARN_FIXTURES").is_some() {
        return;
    }
    let (r, maximized) = match b {
        WindowBounds::Windowed(r) => (r, false),
        WindowBounds::Maximized(r) | WindowBounds::Fullscreen(r) => (r, true),
    };
    let g = Geom {
        x: f32::from(r.origin.x),
        y: f32::from(r.origin.y),
        w: f32::from(r.size.width),
        h: f32::from(r.size.height),
        maximized,
    };
    if let Ok(j) = serde_json::to_vec(&g) {
        let _ = std::fs::create_dir_all(data_dir());
        let _ = std::fs::write(geom_path(), j);
    }
}

// ---- main window -------------------------------------------------------------------

pub fn main_options(bounds: WindowBounds) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(bounds),
        window_min_size: Some(size(px(MIN_W), px(MIN_H))),
        window_decorations: Some(WindowDecorations::Client),
        app_id: Some("tarn".into()),
        titlebar: main_titlebar(),
        // The title bar is ours: we move the window from it ourselves.
        app_owns_titlebar_drag: true,
        ..Default::default()
    }
}

/// macOS keeps its traffic lights over our title bar (tauri.macos.conf.json:
/// Overlay title bar, hidden title, lights at 16,12). Elsewhere the window is
/// undecorated and the title bar draws its own buttons; the title still names
/// the window in the taskbar, Alt+Tab and the window manager.
fn main_titlebar() -> Option<gpui::TitlebarOptions> {
    Some(gpui::TitlebarOptions {
        title: Some(WINDOW_TITLE.into()),
        appears_transparent: true,
        traffic_light_position: cfg!(target_os = "macos").then(|| point(px(16.), px(12.))),
    })
}

pub const WINDOW_TITLE: &str = "Tarn";

/// First window: make the app's state, remember it and wire the window.
pub fn first_window(window: &mut Window, cx: &mut App) -> Entity<Tarn> {
    let root = cx.new(|cx| Tarn::new(window, cx));
    cx.set_global(Desktop {
        root: root.clone(),
        main: Some(window.window_handle()),
        mini: None,
        deskly: None,
        bounds: Some(window.window_bounds()),
        scale: window.scale_factor(),
        media_started: false,
        title: WINDOW_TITLE.into(),
        tray: None,
        tray_broken: false,
    });
    attach(window, &root, cx);
    #[cfg(target_os = "macos")]
    if let Some(be) = cx.global::<Bridge>().be.clone() {
        be.dock_install();
    }
    start_ticker(cx);
    start_single_instance(cx);
    crate::deskly::restore(cx);
    cx.on_app_quit(|cx| {
        if let Some(b) = cx.try_global::<Desktop>().and_then(|d| d.bounds) {
            save_geom(b);
        }
        if cx.has_global::<Desktop>() {
            cx.global_mut::<Desktop>().tray = None;
        }
        let _ = std::fs::remove_file(instance_file());
        let be = cx.global::<Bridge>().be.clone();
        async move {
            if let Some(be) = be {
                be.shutdown(None);
            }
        }
    })
    .detach();
    root
}

fn attach(window: &mut Window, root: &Entity<Tarn>, cx: &mut App) {
    // gpui's macOS window ignores TitlebarOptions::title, so Mission Control,
    // the Window menu and Cmd+` would list an untitled window.
    window.set_window_title(&cx.global::<Desktop>().title);
    #[cfg(windows)]
    if let Some(h) = native_hwnd(window) {
        win32::set_icon(h);
    }
    let fh = root.read(cx).focus.clone();
    window.focus(&fh, cx);
    // The window manager's close (Alt+F4, dock, taskbar) does what the
    // title bar's X does.
    let r = root.clone();
    window.on_window_should_close(cx, move |window, cx| {
        r.update(cx, |t, cx| t.close_window(window, cx));
        false
    });
    if !cx.global::<Desktop>().media_started {
        cx.global_mut::<Desktop>().media_started = true;
        if let Some(be) = cx.global::<Bridge>().be.clone() {
            be.start_media(native_hwnd(window));
        }
    }
}

#[cfg(windows)]
fn native_hwnd(window: &Window) -> Option<usize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get() as usize),
        _ => None,
    }
}

#[cfg(not(windows))]
fn native_hwnd(_: &Window) -> Option<usize> {
    None
}

#[cfg(windows)]
mod win32 {
    use std::ffi::c_void;
    #[link(name = "user32")]
    extern "system" {
        fn ShowWindow(hwnd: *mut c_void, cmd: i32) -> i32;
        fn SetForegroundWindow(hwnd: *mut c_void) -> i32;
        fn IsWindowVisible(hwnd: *mut c_void) -> i32;
        fn LoadImageW(module: *mut c_void, name: *const u16, kind: u32, w: i32, h: i32, flags: u32) -> *mut c_void;
        fn GetDpiForWindow(hwnd: *mut c_void) -> u32;
        fn GetSystemMetricsForDpi(index: i32, dpi: u32) -> i32;
        fn SendMessageW(hwnd: *mut c_void, msg: u32, wp: usize, lp: isize) -> isize;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(name: *const u16) -> *mut c_void;
    }
    /// gpui looks for the icon under resource 1, but Tauri's build puts it
    /// under 32512, so the taskbar preview and Alt+Tab showed a generic one.
    pub fn set_icon(h: usize) {
        const ICON: usize = 32512;
        const IMAGE_ICON: u32 = 1;
        const LR_SHARED: u32 = 0x8000;
        const WM_SETICON: u32 = 0x80;
        let hwnd = h as *mut c_void;
        unsafe {
            let module = GetModuleHandleW(std::ptr::null());
            let dpi = GetDpiForWindow(hwnd).max(96);
            // (ICON_SMALL, SM_CXSMICON), (ICON_BIG, SM_CXICON)
            for (which, metric) in [(0, 49), (1, 11)] {
                let px = GetSystemMetricsForDpi(metric, dpi);
                let icon = LoadImageW(module, ICON as *const u16, IMAGE_ICON, px, px, LR_SHARED);
                if !icon.is_null() {
                    SendMessageW(hwnd, WM_SETICON, which, icon as isize);
                }
            }
        }
    }
    pub fn hide(h: usize) {
        unsafe { ShowWindow(h as *mut c_void, 0) };
    }
    pub fn show(h: usize) {
        unsafe {
            ShowWindow(h as *mut c_void, 9);
            ShowWindow(h as *mut c_void, 5);
            SetForegroundWindow(h as *mut c_void);
        }
    }
    pub fn visible(h: usize) -> bool {
        unsafe { IsWindowVisible(h as *mut c_void) != 0 }
    }
}

fn remember(window: &Window, cx: &mut App) {
    if cx.has_global::<Desktop>() {
        let d = cx.global_mut::<Desktop>();
        d.bounds = Some(window.window_bounds());
        d.scale = window.scale_factor();
    }
}

/// Close to tray: the window goes away, playback and the app stay.
fn hide_to_tray(window: &mut Window, cx: &mut App) {
    remember(window, cx);
    if let Some(b) = cx.global::<Desktop>().bounds {
        save_geom(b);
    }
    #[cfg(windows)]
    if let Some(h) = native_hwnd(window) {
        win32::hide(h);
        return;
    }
    #[cfg(target_os = "macos")]
    {
        cx.hide();
        return;
    }
    #[allow(unreachable_code)]
    {
        cx.global_mut::<Desktop>().main = None;
        window.remove_window();
    }
}

fn main_window_visible(cx: &mut App) -> bool {
    let Some(h) = cx.global::<Desktop>().main else { return false };
    #[cfg(windows)]
    {
        return h
            .update(cx, |_, window, _| native_hwnd(window).map(win32::visible).unwrap_or(true))
            .unwrap_or(false);
    }
    #[allow(unreachable_code)]
    h.update(cx, |_, _, _| ()).is_ok()
}

/// Bring the main window back (reopen it after close to tray).
pub fn show_main(cx: &mut App) {
    if let Some(h) = cx.global::<Desktop>().main {
        let ok = h
            .update(cx, |_, window, _| {
                #[cfg(windows)]
                if let Some(hw) = native_hwnd(window) {
                    win32::show(hw);
                }
                window.activate_window();
            })
            .is_ok();
        if ok {
            cx.activate(true);
            return;
        }
        cx.global_mut::<Desktop>().main = None;
    }
    let root = cx.global::<Desktop>().root.clone();
    let bounds = cx
        .global::<Desktop>()
        .bounds
        .unwrap_or_else(|| initial_bounds(size(px(1240.), px(820.)), cx));
    let r = root.clone();
    let task = cx.open_window(main_options(bounds), move |window, cx| {
        attach(window, &r, cx);
        r
    });
    cx.spawn(async move |cx| match task.await {
        Ok(h) => cx.update(|cx| {
            cx.global_mut::<Desktop>().main = Some(h.into());
            root.update(cx, |_, cx| cx.notify());
            cx.activate(true);
        }),
        Err(e) => eprintln!("window: {e:#}"),
    })
    .detach();
}

/// The tray's "Show / hide Tarn".
fn toggle_main(cx: &mut App) {
    if !main_window_visible(cx) {
        show_main(cx);
        return;
    }
    let root = cx.global::<Desktop>().root.clone();
    root.update(cx, |t, cx| t.send("save_session_now", serde_json::json!({}), cx));
    if let Some(h) = cx.global::<Desktop>().main {
        let _ = h.update(cx, |_, window, cx| hide_to_tray(window, cx));
    }
}

/// Whether the main window is the one being used right now.
pub fn in_front(cx: &mut App) -> bool {
    let Some(h) = cx.global::<Desktop>().main else { return false };
    // It can't be asked while it handles a click or a key, which says it all.
    h.update(cx, |_, window, _| window.is_window_active()).unwrap_or(true) && main_window_visible(cx)
}

/// The "show window" global hotkey: minimize when in front, else bring back.
pub fn hotkey_show(cx: &mut App) {
    if let Some(h) = cx.global::<Desktop>().main {
        let front = h.update(cx, |_, window, _| window.is_window_active()).unwrap_or(false);
        if front && main_window_visible(cx) {
            let _ = h.update(cx, |_, window, _| window.minimize_window());
            return;
        }
    }
    show_main(cx);
}

/// Quit for real (tray menu).
fn quit(cx: &mut App) {
    if let Some(h) = cx.global::<Desktop>().main {
        let _ = h.update(cx, |_, window, cx| remember(window, cx));
    }
    cx.quit();
}

impl Tarn {
    /// The title bar's X and the window manager's close: hide to the tray
    /// when that is on and the tray is up, else quit.
    pub fn close_main(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.close_to_tray && self.settings.tray_icon && tray_active(cx) {
            hide_to_tray(window, cx);
        } else {
            remember(window, cx);
            cx.quit();
        }
    }

    /// The tray's (and the phone remote's) like: the UI owns like state.
    pub fn on_tray_like(&mut self, cx: &mut Context<Self>) {
        if self.player.track.is_some() {
            self.toggle_like(cx);
        }
    }
}

// ---- periodic work: tray, bounds -----------------------------------------------------

fn start_ticker(cx: &mut App) {
    cx.spawn(async move |cx| loop {
        cx.background_executor().timer(Duration::from_millis(150)).await;
        cx.update(tick);
    })
    .detach();
}

fn tick(cx: &mut App) {
    // Keep the last bounds fresh (a hidden or closed window can't tell).
    if let Some(h) = cx.global::<Desktop>().main {
        let _ = h.update(cx, |_, window, cx| remember(window, cx));
    }
    let (want, line, playing, liked) = {
        let t = cx.global::<Desktop>().root.read(cx);
        let line = match t.player.track.as_ref() {
            Some(tr) if tr.artists.is_empty() => tr.title.clone(),
            Some(tr) => format!("{} - {}", tr.title, tr.artists.join(", ")),
            None => String::new(),
        };
        (t.settings.tray_icon, line, t.player.playing, t.player.liked)
    };
    // Loading counts, so the name does not flicker between two songs.
    let active = playing || cx.global::<Desktop>().root.read(cx).player.loading;
    #[cfg(target_os = "macos")]
    if let Some(be) = cx.global::<Bridge>().be.clone() {
        be.dock_update(line.clone(), playing, liked);
    }
    set_title(window_title(&line, active), cx);
    let tip = if line.is_empty() { "Tarn".to_string() } else { format!("{line}\nTarn") };
    // Tray and Dock menu clicks share one event queue.
    for ev in tray::events() {
        match ev {
            tray::Ev::Menu(id) => on_menu(&id, cx),
            tray::Ev::LeftClick(x, y) => crate::mini::toggle_mini(Some((x, y)), cx),
        }
    }
    let fixture = cx.global::<Bridge>().is_fixture();
    let d = cx.global_mut::<Desktop>();
    if want && d.tray.is_none() && !d.tray_broken && !fixture {
        match tray::Tray::new() {
            Ok(t) => d.tray = Some(t),
            Err(e) => {
                eprintln!("tray: {e}");
                d.tray_broken = true;
            }
        }
    } else if !want && d.tray.is_some() {
        d.tray = None;
    }
    if let Some(t) = d.tray.as_mut() {
        t.update((tip, playing, liked));
    }
}

/// The song while one plays, else the app's name.
fn window_title(line: &str, active: bool) -> &str {
    if active && !line.is_empty() {
        line
    } else {
        WINDOW_TITLE
    }
}

/// Name the main window, for the taskbar, its preview and Alt+Tab.
fn set_title(title: &str, cx: &mut App) {
    if cx.global::<Desktop>().title == title {
        return;
    }
    cx.global_mut::<Desktop>().title = title.to_string();
    if let Some(h) = cx.global::<Desktop>().main {
        let _ = h.update(cx, |_, window, _| window.set_window_title(title));
    }
}

/// The tray icon is up (closing the window may hide to it).
pub fn tray_active(cx: &App) -> bool {
    cx.try_global::<Desktop>().is_some_and(|d| d.tray.is_some())
}

fn on_menu(id: &str, cx: &mut App) {
    let root = cx.global::<Desktop>().root.clone();
    match id {
        "show" => toggle_main(cx),
        "dock-show" => show_main(cx),
        // No cursor position from a menu entry: the popup opens centered.
        "mini" => crate::mini::toggle_mini(Some((-1., -1.)), cx),
        "quit" => quit(cx),
        "like" | "dock-like" => root.update(cx, |t, cx| t.on_tray_like(cx)),
        "play" | "next" | "prev" | "dock-play" | "dock-next" | "dock-prev" => {
            if let Some(be) = cx.global::<Bridge>().be.clone() {
                be.media_action(id.trim_start_matches("dock-"));
            }
        }
        _ => {}
    }
}

// ---- single instance -------------------------------------------------------------

#[derive(Serialize, Deserialize)]
struct Hello {
    token: String,
    args: Vec<String>,
}

fn instance_file() -> PathBuf {
    data_dir().join("gpui-instance")
}

/// A second launch hands its command line (jump-list track, jam invite link)
/// to the running app, which comes to the front, and exits. Returns true
/// when this process should go on.
pub fn claim_single_instance() -> bool {
    std::env::var_os("TARN_FIXTURES").is_some() || !hand_over()
}

/// Flags that drive the running app and leave its window where it is.
const CONTROLS: [(&str, &str); 5] = [
    ("--play-pause", "Toggle playback"),
    ("--resume", "Resume"),
    ("--pause", "Pause"),
    ("--next", "Next track"),
    ("--prev", "Previous track"),
];

fn is_control(arg: &str) -> bool {
    CONTROLS.iter().any(|(f, _)| *f == arg)
}

/// `--help` and the transport flags. `Some(exit code)` when this process is done.
pub fn run_cli() -> Option<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("Usage: tarn [OPTION]\n\nWith no option, open Tarn. These control a running Tarn:");
        for (flag, what) in CONTROLS {
            println!("  {flag:<14}{what}");
        }
        return Some(0);
    }
    if !args.iter().any(|a| is_control(a)) {
        return None;
    }
    if hand_over() {
        Some(0)
    } else {
        eprintln!("Tarn isn't running.");
        Some(1)
    }
}

/// Send this command line to the running app. False if there isn't one.
fn hand_over() -> bool {
    let Ok(raw) = std::fs::read_to_string(instance_file()) else { return false };
    let Some((port, token)) = raw.trim().split_once(' ') else { return false };
    let Ok(port) = port.parse::<u16>() else { return false };
    let Ok(mut s) = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(400)) else {
        return false;
    };
    let hello = Hello { token: token.to_string(), args: std::env::args().skip(1).collect() };
    let Ok(mut line) = serde_json::to_string(&hello) else { return false };
    line.push('\n');
    if s.write_all(line.as_bytes()).is_err() {
        return false;
    }
    let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
    let mut ack = String::new();
    BufReader::new(&s).read_line(&mut ack).is_ok() && ack.trim() == "ok"
}

fn start_single_instance(cx: &mut App) {
    if cx.global::<Bridge>().is_fixture() {
        return;
    }
    let Ok(listener) = TcpListener::bind(("127.0.0.1", 0)) else { return };
    let Ok(port) = listener.local_addr().map(|a| a.port()) else { return };
    let token: String = {
        use rand::Rng;
        let mut r = rand::thread_rng();
        (0..32).map(|_| format!("{:x}", r.gen_range(0..16u8))).collect()
    };
    let _ = std::fs::create_dir_all(data_dir());
    let path = instance_file();
    if std::fs::write(&path, format!("{port} {token}")).is_err() {
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<Vec<String>>();
    std::thread::Builder::new()
        .name("tarn-instance".into())
        .spawn(move || {
            for s in listener.incoming().flatten() {
                let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
                let mut line = String::new();
                if BufReader::new(&s).read_line(&mut line).is_err() {
                    continue;
                }
                let Ok(h) = serde_json::from_str::<Hello>(line.trim()) else { continue };
                if h.token != token {
                    continue;
                }
                let _ = (&s).write_all(b"ok\n");
                let _ = tx.unbounded_send(h.args);
            }
        })
        .ok();
    cx.spawn(async move |cx| {
        use futures::StreamExt;
        while let Some(args) = rx.next().await {
            cx.update(|cx| {
                let be = cx.global::<Bridge>().be.clone();
                if args.iter().any(|a| is_control(a)) {
                    if let Some(be) = be {
                        args.iter().for_each(|a| be.control(a));
                    }
                    return;
                }
                show_main(cx);
                if let Some(be) = be {
                    be.open_args(&args, true);
                }
            });
        }
    })
    .detach();
}

// ---- tray icon -------------------------------------------------------------------

mod tray {
    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

    pub enum Ev {
        Menu(String),
        /// Left click (physical px); not delivered by Linux appindicator,
        /// where the menu's "Mini player" covers it.
        LeftClick(f64, f64),
    }

    /// Menu clicks and left clicks since the last call.
    pub fn events() -> Vec<Ev> {
        let mut out = vec![];
        while let Ok(e) = MenuEvent::receiver().try_recv() {
            out.push(Ev::Menu(e.id().0.clone()));
        }
        while let Ok(e) = TrayIconEvent::receiver().try_recv() {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, position, .. } = e {
                out.push(Ev::LeftClick(position.x, position.y));
            }
        }
        out
    }

    /// (tooltip, playing, liked) as last pushed to the OS.
    type State = (String, bool, bool);

    struct Inner {
        icon: TrayIcon,
        play: MenuItem,
        like: MenuItem,
    }

    fn icon() -> Result<Icon, String> {
        let img = image::load_from_memory(include_bytes!("../../../icons/64x64.png")).map_err(|e| e.to_string())?;
        let rgba = img.to_rgba8();
        let (w, h) = rgba.dimensions();
        Icon::from_rgba(rgba.into_raw(), w, h).map_err(|e| e.to_string())
    }

    fn build() -> Result<Inner, String> {
        let show = MenuItem::with_id("show", "Show / hide Tarn", true, None);
        let play = MenuItem::with_id("play", "Play", true, None);
        let next = MenuItem::with_id("next", "Next", true, None);
        let prev = MenuItem::with_id("prev", "Previous", true, None);
        let like = MenuItem::with_id("like", "Like", true, None);
        let mini = MenuItem::with_id("mini", "Mini player", true, None);
        let quit = MenuItem::with_id("quit", "Quit Tarn", true, None);
        let menu = Menu::with_items(&[
            &show,
            &mini,
            &PredefinedMenuItem::separator(),
            &play,
            &next,
            &prev,
            &like,
            &PredefinedMenuItem::separator(),
            &quit,
        ])
        .map_err(|e| e.to_string())?;
        let icon = TrayIconBuilder::new()
            .with_id("tarn-tray")
            .with_menu(Box::new(menu))
            .with_tooltip("Tarn")
            .with_menu_on_left_click(false)
            .with_icon(icon()?)
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Inner { icon, play, like })
    }

    impl Inner {
        fn apply(&self, now: &State, last: &State) {
            let first = last.0.is_empty();
            if first || now.1 != last.1 {
                self.play.set_text(if now.1 { "Pause" } else { "Play" });
            }
            if first || now.2 != last.2 {
                self.like.set_text(if now.2 { "Remove like" } else { "Like" });
            }
            if now.0 != last.0 {
                // Tooltips are limited to 127 chars on Windows.
                let tip: String = now.0.chars().take(120).collect();
                let _ = self.icon.set_tooltip(Some(tip));
            }
        }
    }

    /// appindicator wants a GTK main loop; GPUI has none, so the tray lives
    /// on a thread of its own that pumps GTK.
    #[cfg(target_os = "linux")]
    pub struct Tray {
        tx: std::sync::mpsc::Sender<Option<(State, State)>>,
        last: State,
    }

    #[cfg(target_os = "linux")]
    impl Tray {
        pub fn new() -> Result<Self, String> {
            use std::sync::mpsc::{channel, RecvTimeoutError};
            use std::time::Duration;
            let (tx, rx) = channel::<Option<(State, State)>>();
            let (ok_tx, ok_rx) = channel::<Result<(), String>>();
            std::thread::Builder::new()
                .name("tarn-tray".into())
                .spawn(move || {
                    if gtk::init().is_err() {
                        let _ = ok_tx.send(Err("GTK is not available".into()));
                        return;
                    }
                    // tray-icon panics when no (ayatana-)appindicator library
                    // is installed; keep the app alive and just skip it.
                    let inner = match std::panic::catch_unwind(build) {
                        Ok(Ok(i)) => i,
                        Ok(Err(e)) => {
                            let _ = ok_tx.send(Err(e));
                            return;
                        }
                        Err(_) => {
                            let _ = ok_tx.send(Err("not available on this system".into()));
                            return;
                        }
                    };
                    let _ = ok_tx.send(Ok(()));
                    loop {
                        while gtk::events_pending() {
                            gtk::main_iteration_do(false);
                        }
                        match rx.recv_timeout(Duration::from_millis(30)) {
                            Ok(Some((now, last))) => inner.apply(&now, &last),
                            Ok(None) | Err(RecvTimeoutError::Disconnected) => break,
                            Err(RecvTimeoutError::Timeout) => {}
                        }
                    }
                    drop(inner);
                    while gtk::events_pending() {
                        gtk::main_iteration_do(false);
                    }
                })
                .map_err(|e| e.to_string())?;
            ok_rx.recv_timeout(Duration::from_secs(5)).map_err(|_| "no answer".to_string())??;
            Ok(Self { tx, last: Default::default() })
        }

        pub fn update(&mut self, now: State) {
            if now == self.last {
                return;
            }
            let last = std::mem::replace(&mut self.last, now.clone());
            let _ = self.tx.send(Some((now, last)));
        }
    }

    #[cfg(target_os = "linux")]
    impl Drop for Tray {
        fn drop(&mut self) {
            let _ = self.tx.send(None);
        }
    }

    /// Windows / macOS: the main thread's own event loop drives the tray.
    #[cfg(not(target_os = "linux"))]
    pub struct Tray {
        inner: Inner,
        last: State,
    }

    #[cfg(not(target_os = "linux"))]
    impl Tray {
        pub fn new() -> Result<Self, String> {
            let inner = std::panic::catch_unwind(build).map_err(|_| "not available on this system".to_string())??;
            Ok(Self { inner, last: Default::default() })
        }

        pub fn update(&mut self, now: State) {
            if now == self.last {
                return;
            }
            let last = std::mem::replace(&mut self.last, now.clone());
            self.inner.apply(&now, &last);
        }
    }
}

// ---- resize edges (Linux) ------------------------------------------------------------

/// The undecorated window has no frame to grab on Linux; tao gave the Tauri
/// window a 5px resize border, so do the same with client-side handles.
pub fn resize_handles(window: &Window) -> Option<gpui::AnyElement> {
    use gpui::{div, CursorStyle, InteractiveElement as _, IntoElement as _, MouseButton, ParentElement as _, ResizeEdge, Styled as _};
    if !cfg!(target_os = "linux") {
        return None;
    }
    let gpui::Decorations::Client { tiling } = window.window_decorations() else {
        return None;
    };
    if window.is_maximized() || window.is_fullscreen() || tiling.is_tiled() {
        return None;
    }
    const E: f32 = 5.;
    let handle = |id: &'static str, edge: ResizeEdge, cursor: CursorStyle| {
        div()
            .id(id)
            .absolute()
            .occlude()
            .cursor(cursor)
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                cx.stop_propagation();
                window.start_window_resize(edge);
            })
    };
    Some(
        div()
            .absolute()
            .inset_0()
            .child(handle("rz-t", ResizeEdge::Top, CursorStyle::ResizeUpDown).top_0().left(px(E)).right(px(E)).h(px(E)))
            .child(handle("rz-b", ResizeEdge::Bottom, CursorStyle::ResizeUpDown).bottom_0().left(px(E)).right(px(E)).h(px(E)))
            .child(handle("rz-l", ResizeEdge::Left, CursorStyle::ResizeLeftRight).left_0().top(px(E)).bottom(px(E)).w(px(E)))
            .child(handle("rz-r", ResizeEdge::Right, CursorStyle::ResizeLeftRight).right_0().top(px(E)).bottom(px(E)).w(px(E)))
            .child(handle("rz-tl", ResizeEdge::TopLeft, CursorStyle::ResizeUpLeftDownRight).top_0().left_0().size(px(E)))
            .child(handle("rz-br", ResizeEdge::BottomRight, CursorStyle::ResizeUpLeftDownRight).bottom_0().right_0().size(px(E)))
            .child(handle("rz-tr", ResizeEdge::TopRight, CursorStyle::ResizeUpRightDownLeft).top_0().right_0().size(px(E)))
            .child(handle("rz-bl", ResizeEdge::BottomLeft, CursorStyle::ResizeUpRightDownLeft).bottom_0().left_0().size(px(E)))
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_is_named_after_the_playing_song() {
        assert_eq!(window_title("Song - Artist", true), "Song - Artist");
        assert_eq!(window_title("Song - Artist", false), "Tarn");
        assert_eq!(window_title("", true), "Tarn");
    }
}
