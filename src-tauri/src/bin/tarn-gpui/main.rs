//! Tarn with a native GPUI interface (experimental).
//!
//! Same backend as the webview app (`tarn_lib::headless::Core`): playback,
//! crossfades / AutoMix, autoplay, YouTube Music session. The YouTube sign-in
//! itself still happens in the regular Tarn app; this window uses the session
//! it saved.
//!
//!   cargo run --release --features gpui --bin tarn-gpui

mod covers;
mod icons;

use std::ops::Range;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use gpui::{
    div, img, prelude::*, px, rgb, rgba, size, svg, uniform_list, AnyElement, App as GpuiApp,
    Application, Bounds, ClickEvent, Context, FocusHandle, FontWeight, Hsla, KeyDownEvent,
    MouseButton, MouseDownEvent, ObjectFit, ScrollHandle, SharedString, Window, WindowBounds,
    WindowOptions,
};
use tarn_lib::headless::Core;
use tarn_lib::models::{
    Collection, Home, Library, Lyrics, PlayerState, PlaylistCard, SearchResults, Settings,
    ShelfItem, Track,
};

use covers::Covers;

// ---------------------------------------------------------------- theme

const BG: u32 = 0x0e0e10;
const SIDEBAR: u32 = 0x141416;
const PANEL: u32 = 0x18181b;
const CARD: u32 = 0x1f1f23;
const HOVER: u32 = 0x2a2a30;
const LINE: u32 = 0x2c2c33;
const TEXT: u32 = 0xf4f4f5;
const TEXT2: u32 = 0xa1a1aa;
const TEXT3: u32 = 0x71717a;
const ACCENT: u32 = 0xff5c8a;

fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}

fn fmt_time(secs: f64) -> String {
    if !secs.is_finite() || secs < 0.0 {
        return "0:00".into();
    }
    let s = secs as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

// ---------------------------------------------------------------- state

/// Results coming back from the backend (tokio) to the UI thread.
pub enum Msg {
    Home(Result<Home, String>),
    Library(Result<Library, String>),
    Search(String, Result<SearchResults, String>),
    Collection(Result<Collection, String>),
    Lyrics(String, Result<Lyrics, String>),
    Cover(String, bool),
    Error(String),
}

#[derive(Clone)]
enum Page {
    Home,
    Search,
    Library,
    Collection(Box<Collection>),
    Loading(String),
    Settings,
}

#[derive(Clone, Copy, PartialEq)]
enum Panel {
    None,
    Queue,
    Lyrics,
}

struct Tarn {
    core: Core,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    page: Page,
    back: Vec<Page>,
    home: Option<Home>,
    home_error: Option<String>,
    library: Option<Library>,
    search: Option<SearchResults>,
    searching: bool,
    query: String,
    search_focus: FocusHandle,
    player: PlayerState,
    queue: Vec<Track>,
    lyrics: Option<(String, Lyrics)>,
    lyrics_for: Option<String>,
    lyrics_scroll: ScrollHandle,
    last_line: Option<usize>,
    panel: Panel,
    covers: Covers,
    toast: Option<(String, Instant)>,
    settings: Settings,
}

fn shelf_track(it: &ShelfItem) -> Track {
    Track {
        id: it.id.clone(),
        title: it.title.clone(),
        artists: it.artists.clone(),
        artist_ids: it.artist_ids.clone(),
        album: it.album.clone(),
        album_id: it.album_id.clone(),
        duration: it.duration,
        cover: it.cover.clone(),
        is_video: it.is_video,
    }
}

fn is_playable(kind: &str) -> bool {
    matches!(kind, "song" | "video" | "track" | "episode")
}

impl Tarn {
    fn new(core: Core, cx: &mut Context<Self>) -> Self {
        let (tx, rx) = channel();
        let covers = Covers::new(core.cover_dir());
        let settings = core.settings();
        let player = core.state();
        let mut me = Self {
            core,
            tx,
            rx,
            page: Page::Home,
            back: Vec::new(),
            home: None,
            home_error: None,
            library: None,
            search: None,
            searching: false,
            query: String::new(),
            search_focus: cx.focus_handle(),
            queue: player.queue.clone(),
            player,
            lyrics: None,
            lyrics_for: None,
            lyrics_scroll: ScrollHandle::new(),
            last_line: None,
            panel: Panel::None,
            covers,
            toast: None,
            settings,
        };
        me.load_home();
        me.load_library();

        // UI heartbeat: apply backend results and follow the player.
        cx.spawn(async move |this, cx| {
            let mut n = 0u32;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                n = n.wrapping_add(1);
                let ok = this.update(cx, |this, cx| {
                    let mut changed = this.drain();
                    if n % 4 == 0 {
                        changed |= this.refresh_player();
                    }
                    if changed {
                        cx.notify();
                    }
                });
                if ok.is_err() {
                    break;
                }
            }
        })
        .detach();
        me
    }

    // ------------------------------------------------------------ backend calls

    fn load_home(&mut self) {
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.core.spawn(async move {
            let _ = tx.send(Msg::Home(core.home().await));
        });
    }

    fn load_library(&mut self) {
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.core.spawn(async move {
            let _ = tx.send(Msg::Library(core.library().await));
        });
    }

    fn run_search(&mut self) {
        let q = self.query.trim().to_string();
        if q.is_empty() {
            return;
        }
        self.searching = true;
        self.go(Page::Search);
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.core.spawn(async move {
            let r = core.search(q.clone()).await;
            let _ = tx.send(Msg::Search(q, r));
        });
    }

    fn open_playlist(&mut self, id: String, name: String) {
        self.go(Page::Loading(name));
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.core.spawn(async move {
            let _ = tx.send(Msg::Collection(core.playlist(id).await));
        });
    }

    fn open_album(&mut self, id: String, name: String) {
        self.go(Page::Loading(name));
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.core.spawn(async move {
            let _ = tx.send(Msg::Collection(core.album(id).await));
        });
    }

    fn play(&mut self, tracks: Vec<Track>, index: usize) {
        let Some(t) = tracks.get(index).cloned() else {
            return;
        };
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.core.spawn(async move {
            if let Err(e) = core.play(t, tracks, index).await {
                let _ = tx.send(Msg::Error(e));
            }
        });
    }

    fn next(&mut self) {
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.core.spawn(async move {
            if let Err(e) = core.next().await {
                let _ = tx.send(Msg::Error(e));
            }
        });
    }

    fn prev(&mut self) {
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.core.spawn(async move {
            if let Err(e) = core.prev().await {
                let _ = tx.send(Msg::Error(e));
            }
        });
    }

    fn rate(&mut self, action: &'static str) {
        let Some(t) = self.player.track.clone() else {
            return;
        };
        let action = match action {
            "like" if self.player.liked => "removelike",
            "dislike" if self.player.disliked => "removelike",
            a => a,
        };
        // Optimistic, the backend confirms on the next tick.
        self.player.liked = action == "like";
        self.player.disliked = action == "dislike";
        let core = self.core.clone();
        let tx = self.tx.clone();
        let skip = action == "dislike";
        self.core.spawn(async move {
            if let Err(e) = core.like(t.id.clone(), action, Some(t)).await {
                let _ = tx.send(Msg::Error(e));
            } else if skip {
                let _ = core.next().await;
            }
        });
    }

    fn radio(&mut self) {
        let Some(id) = self.player.track.as_ref().map(|t| t.id.clone()) else {
            return;
        };
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.core.spawn(async move {
            if let Err(e) = core.radio(id).await {
                let _ = tx.send(Msg::Error(e));
            }
        });
        self.notice("Starting radio…");
    }

    fn save_settings(&mut self) {
        self.core.set_settings(self.settings.clone());
    }

    fn notice(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }

    fn go(&mut self, page: Page) {
        let cur = std::mem::replace(&mut self.page, page);
        if !matches!(cur, Page::Loading(_)) {
            self.back.push(cur);
            if self.back.len() > 30 {
                self.back.remove(0);
            }
        }
    }

    fn go_back(&mut self) {
        if let Some(p) = self.back.pop() {
            self.page = p;
        }
    }

    // ------------------------------------------------------------ heartbeat

    fn drain(&mut self) -> bool {
        let mut changed = false;
        while let Ok(msg) = self.rx.try_recv() {
            changed = true;
            match msg {
                Msg::Home(Ok(h)) => {
                    self.home = Some(h);
                    self.home_error = None;
                }
                Msg::Home(Err(e)) => self.home_error = Some(e),
                Msg::Library(Ok(l)) => self.library = Some(l),
                Msg::Library(Err(_)) => {}
                Msg::Search(q, r) => {
                    if q == self.query.trim() {
                        self.searching = false;
                        match r {
                            Ok(s) => self.search = Some(s),
                            Err(e) => self.notice(format!("Search failed: {e}")),
                        }
                    }
                }
                Msg::Collection(Ok(col)) => {
                    if matches!(self.page, Page::Loading(_)) {
                        self.page = Page::Collection(Box::new(col));
                    }
                }
                Msg::Collection(Err(e)) => {
                    if matches!(self.page, Page::Loading(_)) {
                        self.go_back();
                    }
                    self.notice(format!("Couldn't open: {e}"));
                }
                Msg::Lyrics(id, r) => {
                    if self.lyrics_for.as_deref() == Some(id.as_str()) {
                        self.lyrics = r.ok().map(|l| (id, l));
                        self.last_line = None;
                    }
                }
                Msg::Cover(url, ok) => self.covers.done(url, ok),
                Msg::Error(e) => self.notice(e),
            }
        }
        if let Some(t) = self.core.take_toast() {
            self.notice(t);
            changed = true;
        }
        if self
            .toast
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() > Duration::from_secs(4))
        {
            self.toast = None;
            changed = true;
        }
        changed
    }

    fn refresh_player(&mut self) -> bool {
        let st = self.core.state();
        if !st.queue_same && (!st.queue.is_empty() || st.track.is_none()) {
            self.queue = st.queue.clone();
        }
        let track_changed =
            st.track.as_ref().map(|t| &t.id) != self.player.track.as_ref().map(|t| &t.id);
        self.player = st;
        if track_changed || (self.panel == Panel::Lyrics && self.lyrics_for.is_none()) {
            self.fetch_lyrics_if_needed();
        }
        // Keep the sung line in view.
        if self.panel == Panel::Lyrics {
            let line = self.active_line();
            if line != self.last_line {
                self.last_line = line;
                if let Some(i) = line {
                    self.lyrics_scroll.scroll_to_item(i);
                }
            }
        }
        true
    }

    fn fetch_lyrics_if_needed(&mut self) {
        if self.panel != Panel::Lyrics {
            return;
        }
        let Some(id) = self.player.track.as_ref().map(|t| t.id.clone()) else {
            return;
        };
        if self.lyrics_for.as_deref() == Some(id.as_str()) {
            return;
        }
        self.lyrics_for = Some(id.clone());
        self.lyrics = None;
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.core.spawn(async move {
            let r = core.lyrics(id.clone()).await;
            let _ = tx.send(Msg::Lyrics(id, r));
        });
    }

    fn active_line(&self) -> Option<usize> {
        let (_, l) = self.lyrics.as_ref()?;
        if !l.synced {
            return None;
        }
        let ms = (self.player.position * 1000.0) as u32;
        let mut active = None;
        for (i, line) in l.lines.iter().enumerate() {
            match line.start_ms {
                Some(s) if s <= ms => active = Some(i),
                Some(_) => break,
                None => {}
            }
        }
        active
    }

    // ------------------------------------------------------------ input

    fn on_search_key(&mut self, ev: &KeyDownEvent, _w: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        match k.key.as_str() {
            "backspace" => {
                self.query.pop();
            }
            "enter" => self.run_search(),
            "escape" => self.query.clear(),
            _ => {
                if !k.modifiers.control && !k.modifiers.platform && !k.modifiers.alt {
                    if let Some(ch) = k.key_char.as_ref() {
                        if !ch.chars().any(|c| c.is_control()) {
                            self.query.push_str(ch);
                        }
                    }
                }
            }
        }
        cx.notify();
    }

    // ------------------------------------------------------------ small pieces

    fn icon(name: &str, size_px: f32, color: Hsla) -> impl IntoElement {
        svg()
            .path(icons::path(name))
            .size(px(size_px))
            .flex_none()
            .text_color(color)
    }

    fn cover(&mut self, url: Option<&str>, size_px: f32, radius: f32) -> AnyElement {
        let path = url.and_then(|u| self.covers.get(u, &self.core, &self.tx));
        match path {
            Some(p) => img(p)
                .size(px(size_px))
                .flex_none()
                .rounded(px(radius))
                .object_fit(ObjectFit::Cover)
                .into_any_element(),
            None => div()
                .size(px(size_px))
                .flex_none()
                .rounded(px(radius))
                .bg(c(CARD))
                .into_any_element(),
        }
    }

    fn icon_button(
        &self,
        id: &'static str,
        icon: &str,
        size_px: f32,
        active: bool,
        cx: &mut Context<Self>,
        on: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .size(px(size_px + 16.0))
            .rounded_full()
            .cursor_pointer()
            .hover(|s| s.bg(c(HOVER)))
            .child(Self::icon(icon, size_px, if active { c(ACCENT) } else { c(TEXT2) }))
            .on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                on(this, cx);
                cx.notify();
            }))
    }

    fn nav_item(
        &self,
        id: &'static str,
        icon: &str,
        label: &'static str,
        active: bool,
        cx: &mut Context<Self>,
        on: impl Fn(&mut Self) + 'static,
    ) -> impl IntoElement {
        div()
            .id(id)
            .flex()
            .items_center()
            .gap_3()
            .px_3()
            .py_2()
            .rounded_md()
            .cursor_pointer()
            .when(active, |d| d.bg(c(HOVER)))
            .hover(|s| s.bg(c(HOVER)))
            .child(Self::icon(icon, 20.0, if active { c(TEXT) } else { c(TEXT2) }))
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if active { c(TEXT) } else { c(TEXT2) })
                    .child(label),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                on(this);
                cx.notify();
            }))
    }

    // ------------------------------------------------------------ sidebar

    fn render_sidebar(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let page = self.page.clone();
        let auth = self.core.auth();
        let account = if auth.signed_in {
            auth.account
                .as_ref()
                .map(|a| a.name.clone())
                .unwrap_or_else(|| "Signed in".into())
        } else {
            "Not signed in".into()
        };
        div()
            .flex()
            .flex_col()
            .w(px(220.0))
            .h_full()
            .flex_none()
            .bg(c(SIDEBAR))
            .border_r_1()
            .border_color(c(LINE))
            .p_3()
            .gap_1()
            .child(
                div()
                    .px_3()
                    .py_3()
                    .text_xl()
                    .font_weight(FontWeight::BOLD)
                    .text_color(c(TEXT))
                    .child("Tarn"),
            )
            .child(self.nav_item("nav-home", "home", "Home", matches!(page, Page::Home), cx, |t| {
                t.go(Page::Home)
            }))
            .child(self.nav_item("nav-search", "search", "Search", matches!(page, Page::Search), cx, |t| {
                t.go(Page::Search)
            }))
            .child(self.nav_item(
                "nav-library",
                "library",
                "Library",
                matches!(page, Page::Library),
                cx,
                |t| {
                    t.go(Page::Library);
                    if t.library.is_none() {
                        t.load_library();
                    }
                },
            ))
            .child(self.nav_item("nav-liked", "heart", "Liked Music", false, cx, |t| {
                t.open_playlist("LM".into(), "Liked Music".into())
            }))
            .child(self.nav_item(
                "nav-settings",
                "settings",
                "Settings",
                matches!(page, Page::Settings),
                cx,
                |t| t.go(Page::Settings),
            ))
            .child(div().flex_1())
            .child(
                div()
                    .px_3()
                    .py_2()
                    .text_xs()
                    .text_color(c(TEXT3))
                    .child(account),
            )
            .into_any_element()
    }

    // ------------------------------------------------------------ top bar

    fn render_topbar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let focused = self.search_focus.is_focused(window);
        let text: SharedString = if self.query.is_empty() && !focused {
            "Search songs, albums, playlists".into()
        } else if focused {
            format!("{}|", self.query).into()
        } else {
            self.query.clone().into()
        };
        div()
            .flex()
            .items_center()
            .gap_3()
            .px_6()
            .h(px(64.0))
            .flex_none()
            .child(self.icon_button("back", "back", 20.0, false, cx, |t, _| t.go_back()))
            .child(
                div()
                    .id("search-box")
                    .track_focus(&self.search_focus)
                    .flex()
                    .items_center()
                    .gap_2()
                    .w(px(420.0))
                    .h(px(40.0))
                    .px_3()
                    .rounded_full()
                    .bg(c(CARD))
                    .border_1()
                    .border_color(if focused { c(ACCENT) } else { c(LINE) })
                    .cursor_text()
                    .child(Self::icon("search", 18.0, c(TEXT3)))
                    .child(
                        div()
                            .text_sm()
                            .text_color(if self.query.is_empty() { c(TEXT3) } else { c(TEXT) })
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(text),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _: &MouseDownEvent, window, cx| {
                            window.focus(&this.search_focus);
                            cx.notify();
                        }),
                    )
                    .on_key_down(cx.listener(Self::on_search_key)),
            )
            .into_any_element()
    }

    // ------------------------------------------------------------ pages

    fn render_card(&mut self, id: usize, title: String, subtitle: String, cover: Option<String>, cx: &mut Context<Self>, on: impl Fn(&mut Self) + 'static) -> AnyElement {
        let art = self.cover(cover.as_deref(), 160.0, 8.0);
        div()
            .id(("card", id))
            .flex()
            .flex_col()
            .gap_2()
            .w(px(176.0))
            .flex_none()
            .p_2()
            .rounded_lg()
            .cursor_pointer()
            .hover(|s| s.bg(c(HOVER)))
            .child(art)
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(c(TEXT))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(title),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(c(TEXT2))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(subtitle),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                on(this);
                cx.notify();
            }))
            .into_any_element()
    }

    fn open_item(&mut self, shelf: &[ShelfItem], i: usize) {
        let Some(it) = shelf.get(i) else { return };
        if is_playable(&it.kind) {
            let tracks: Vec<Track> = shelf
                .iter()
                .filter(|x| is_playable(&x.kind))
                .map(shelf_track)
                .collect();
            let idx = tracks.iter().position(|t| t.id == it.id).unwrap_or(0);
            self.play(tracks, idx);
            return;
        }
        match it.kind.as_str() {
            "album" => {
                let id = it.browse_id.clone().unwrap_or_else(|| it.id.clone());
                self.open_album(id, it.title.clone());
            }
            "playlist" => {
                let id = it.playlist_id.clone().unwrap_or_else(|| it.id.clone());
                self.open_playlist(id, it.title.clone());
            }
            "artist" => self.notice("Artist pages aren't in the GPUI build yet"),
            _ => {}
        }
    }

    fn render_home(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(home) = self.home.clone() else {
            let msg = match &self.home_error {
                Some(e) => format!("Couldn't load Home: {e}"),
                None => "Loading Home…".into(),
            };
            return div().p_6().text_color(c(TEXT2)).child(msg).into_any_element();
        };
        let mut col = div().flex().flex_col().gap_6().px_6().pb_6();
        for (si, shelf) in home.shelves.iter().enumerate().take(24) {
            let items: Vec<ShelfItem> = shelf.items.iter().take(20).cloned().collect();
            let mut row = div().id(("shelf", si)).flex().gap_2().overflow_x_scroll();
            for (ii, it) in items.iter().enumerate() {
                let sub = it
                    .subtitle
                    .clone()
                    .unwrap_or_else(|| it.artists.join(", "));
                let shelf_items = items.clone();
                row = row.child(self.render_card(
                    si * 1000 + ii,
                    it.title.clone(),
                    sub,
                    it.cover.clone(),
                    cx,
                    move |t| t.open_item(&shelf_items, ii),
                ));
            }
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_xl()
                            .font_weight(FontWeight::BOLD)
                            .text_color(c(TEXT))
                            .child(shelf.title.clone()),
                    )
                    .child(row),
            );
        }
        div()
            .id("home-scroll")
            .size_full()
            .overflow_y_scroll()
            .child(col)
            .into_any_element()
    }

    fn card_grid(&mut self, base: usize, cards: &[PlaylistCard], album: bool, cx: &mut Context<Self>) -> AnyElement {
        let mut grid = div().flex().flex_wrap().gap_2();
        for (i, p) in cards.iter().enumerate().take(60) {
            let id = p.id.clone();
            let name = p.name.clone();
            let sub = p
                .subtitle
                .clone()
                .or_else(|| p.author.clone())
                .unwrap_or_default();
            grid = grid.child(self.render_card(base + i, p.name.clone(), sub, p.cover.clone(), cx, move |t| {
                if album {
                    t.open_album(id.clone(), name.clone());
                } else {
                    t.open_playlist(id.clone(), name.clone());
                }
            }));
        }
        grid.into_any_element()
    }

    fn section_title(title: &str) -> impl IntoElement {
        div()
            .pt_4()
            .pb_2()
            .text_xl()
            .font_weight(FontWeight::BOLD)
            .text_color(c(TEXT))
            .child(title.to_string())
    }

    fn render_library(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(lib) = self.library.clone() else {
            return div()
                .p_6()
                .text_color(c(TEXT2))
                .child("Loading your library…")
                .into_any_element();
        };
        if !lib.signed_in {
            return div()
                .p_6()
                .text_color(c(TEXT2))
                .child("Sign in once in the regular Tarn app - this window uses the session it saved.")
                .into_any_element();
        }
        let mut col = div().flex().flex_col().px_6().pb_6();
        let liked = self.render_card(
            900_000,
            "Liked Music".into(),
            format!("{} songs", lib.liked.len()),
            lib.liked.first().and_then(|t| t.cover.clone()),
            cx,
            |t| t.open_playlist("LM".into(), "Liked Music".into()),
        );
        col = col
            .child(Self::section_title("Playlists"))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(liked)
                    .child(self.card_grid(910_000, &lib.playlists, false, cx)),
            );
        if !lib.albums.is_empty() {
            col = col
                .child(Self::section_title("Albums"))
                .child(self.card_grid(920_000, &lib.albums, true, cx));
        }
        div()
            .id("library-scroll")
            .size_full()
            .overflow_y_scroll()
            .child(col)
            .into_any_element()
    }

    fn track_row(&mut self, i: usize, t: &Track, list: std::rc::Rc<Vec<Track>>, cx: &mut Context<Self>) -> AnyElement {
        let current = self.player.track.as_ref().is_some_and(|p| p.id == t.id);
        let art = self.cover(t.cover.as_deref(), 40.0, 4.0);
        let dur = t.duration.map(|d| fmt_time(d as f64)).unwrap_or_default();
        div()
            .id(("row", i))
            .flex()
            .items_center()
            .gap_3()
            .h(px(52.0))
            .px_3()
            .rounded_md()
            .cursor_pointer()
            .hover(|s| s.bg(c(HOVER)))
            .child(
                div()
                    .w(px(28.0))
                    .text_xs()
                    .text_color(if current { c(ACCENT) } else { c(TEXT3) })
                    .child(format!("{}", i + 1)),
            )
            .child(art)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.0))
                    .child(
                        div()
                            .text_sm()
                            .text_color(if current { c(ACCENT) } else { c(TEXT) })
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(t.title.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(c(TEXT2))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(t.artists.join(", ")),
                    ),
            )
            .child(div().text_xs().text_color(c(TEXT3)).child(dur))
            .on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                this.play(list.as_ref().clone(), i);
                cx.notify();
            }))
            .into_any_element()
    }

    fn render_collection(&mut self, col: &Collection, cx: &mut Context<Self>) -> AnyElement {
        let tracks = std::rc::Rc::new(col.tracks.clone());
        let art = self.cover(col.cover.as_deref(), 168.0, 10.0);
        let sub = {
            let mut parts = Vec::new();
            if !col.artists.is_empty() {
                parts.push(col.artists.join(", "));
            } else if let Some(a) = &col.author {
                parts.push(a.clone());
            }
            if let Some(y) = col.year {
                parts.push(y.to_string());
            }
            parts.push(format!("{} songs", col.tracks.len()));
            parts.join(" • ")
        };
        let play_all = {
            let t = tracks.clone();
            cx.listener(move |this, _: &ClickEvent, _w, cx| {
                this.core.set_shuffle(false);
                this.play(t.as_ref().clone(), 0);
                cx.notify();
            })
        };
        let shuffle_all = {
            let t = tracks.clone();
            cx.listener(move |this, _: &ClickEvent, _w, cx| {
                if t.is_empty() {
                    return;
                }
                this.core.set_shuffle(true);
                let start = (Instant::now().elapsed().subsec_nanos() as usize
                    ^ std::process::id() as usize)
                    % t.len();
                this.play(t.as_ref().clone(), start);
                cx.notify();
            })
        };
        let header = div()
            .flex()
            .items_end()
            .gap_6()
            .px_6()
            .pb_4()
            .flex_none()
            .child(art)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .min_w(px(0.0))
                    .child(
                        div()
                            .text_xs()
                            .text_color(c(TEXT2))
                            .child(if col.kind == "album" { "ALBUM" } else { "PLAYLIST" }),
                    )
                    .child(
                        div()
                            .text_3xl()
                            .font_weight(FontWeight::BOLD)
                            .text_color(c(TEXT))
                            .child(col.name.clone()),
                    )
                    .child(div().text_sm().text_color(c(TEXT2)).child(sub))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .pt_2()
                            .child(
                                div()
                                    .id("play-all")
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .px_4()
                                    .py_2()
                                    .rounded_full()
                                    .bg(c(ACCENT))
                                    .text_color(c(0x111111))
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .cursor_pointer()
                                    .child(Self::icon("play", 18.0, c(0x111111)))
                                    .child("Play")
                                    .on_click(play_all),
                            )
                            .child(
                                div()
                                    .id("shuffle-all")
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .px_4()
                                    .py_2()
                                    .rounded_full()
                                    .border_1()
                                    .border_color(c(LINE))
                                    .text_color(c(TEXT))
                                    .text_sm()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(HOVER)))
                                    .child(Self::icon("shuffle", 18.0, c(TEXT)))
                                    .child("Shuffle")
                                    .on_click(shuffle_all),
                            ),
                    ),
            );
        let count = tracks.len();
        let list_tracks = tracks.clone();
        let list = uniform_list(
            "tracks",
            count,
            cx.processor(move |this, range: Range<usize>, _w, cx| {
                range
                    .map(|i| {
                        let t = list_tracks[i].clone();
                        this.track_row(i, &t, list_tracks.clone(), cx)
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .flex_1()
        .px_3();
        div()
            .flex()
            .flex_col()
            .size_full()
            .pt_2()
            .child(header)
            .child(list)
            .into_any_element()
    }

    fn render_search(&mut self, cx: &mut Context<Self>) -> AnyElement {
        if self.searching {
            return div().p_6().text_color(c(TEXT2)).child("Searching…").into_any_element();
        }
        let Some(res) = self.search.clone() else {
            return div()
                .p_6()
                .text_color(c(TEXT2))
                .child("Type in the search box and press Enter.")
                .into_any_element();
        };
        let songs = std::rc::Rc::new(res.songs.iter().chain(res.videos.iter()).take(30).cloned().collect::<Vec<_>>());
        let mut col = div().flex().flex_col().px_6().pb_6();
        if !songs.is_empty() {
            col = col.child(Self::section_title("Songs"));
            for i in 0..songs.len().min(12) {
                let t = songs[i].clone();
                col = col.child(self.track_row(i, &t, songs.clone(), cx));
            }
        }
        if !res.albums.is_empty() {
            col = col
                .child(Self::section_title("Albums"))
                .child(self.card_grid(800_000, &res.albums, true, cx));
        }
        if !res.playlists.is_empty() {
            col = col
                .child(Self::section_title("Playlists"))
                .child(self.card_grid(810_000, &res.playlists, false, cx));
        }
        div()
            .id("search-scroll")
            .size_full()
            .overflow_y_scroll()
            .child(col)
            .into_any_element()
    }

    fn toggle_row(
        &self,
        id: &'static str,
        label: &'static str,
        hint: &'static str,
        on: bool,
        cx: &mut Context<Self>,
        flip: impl Fn(&mut Settings) + 'static,
    ) -> impl IntoElement {
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .p_4()
            .rounded_lg()
            .bg(c(PANEL))
            .cursor_pointer()
            .hover(|s| s.bg(c(HOVER)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_sm().text_color(c(TEXT)).child(label))
                    .child(div().text_xs().text_color(c(TEXT2)).child(hint)),
            )
            .child(
                div()
                    .w(px(40.0))
                    .h(px(22.0))
                    .flex_none()
                    .rounded_full()
                    .p(px(3.0))
                    .flex()
                    .when(on, |d| d.justify_end())
                    .bg(if on { c(ACCENT) } else { c(LINE) })
                    .child(div().size(px(16.0)).rounded_full().bg(c(TEXT))),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                flip(&mut this.settings);
                this.save_settings();
                cx.notify();
            }))
    }

    fn render_settings(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let s = self.settings.clone();
        let quality = |q: &'static str, label: &'static str, cur: &str, cx: &mut Context<Self>| {
            let active = cur == q;
            div()
                .id(q)
                .px_4()
                .py_2()
                .rounded_full()
                .text_sm()
                .cursor_pointer()
                .bg(if active { c(ACCENT) } else { c(CARD) })
                .text_color(if active { c(0x111111) } else { c(TEXT) })
                .child(label)
                .on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                    this.settings.quality = q.to_string();
                    this.save_settings();
                    cx.notify();
                }))
        };
        let auth = self.core.auth();
        div()
            .id("settings-scroll")
            .size_full()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .px_6()
                    .pb_6()
                    .max_w(px(760.0))
                    .child(Self::section_title("Playback"))
                    .child(self.toggle_row(
                        "s-automix",
                        "AutoMix",
                        "Blend songs like a DJ: timing per song, tempo and beat matching",
                        s.automix,
                        cx,
                        |s| s.automix = !s.automix,
                    ))
                    .child(self.toggle_row(
                        "s-crossfade",
                        "Crossfade",
                        "Fade between songs",
                        s.crossfade,
                        cx,
                        |s| s.crossfade = !s.crossfade,
                    ))
                    .child(self.toggle_row(
                        "s-normalize",
                        "Normalize volume",
                        "Play every song at a similar loudness",
                        s.normalize,
                        cx,
                        |s| s.normalize = !s.normalize,
                    ))
                    .child(self.toggle_row(
                        "s-autoplay",
                        "Autoplay",
                        "Keep playing similar songs when the queue ends",
                        s.autoplay,
                        cx,
                        |s| s.autoplay = !s.autoplay,
                    ))
                    .child(self.toggle_row(
                        "s-lrclib",
                        "Lyrics from LRCLIB",
                        "Synced lyrics when YouTube Music has none",
                        s.lyrics_lrclib,
                        cx,
                        |s| s.lyrics_lrclib = !s.lyrics_lrclib,
                    ))
                    .child(Self::section_title("Audio quality"))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(quality("low", "Low", &s.quality, cx))
                            .child(quality("medium", "Medium", &s.quality, cx))
                            .child(quality("high", "High", &s.quality, cx)),
                    )
                    .child(Self::section_title("Account"))
                    .child(
                        div().text_sm().text_color(c(TEXT2)).child(if auth.signed_in {
                            format!(
                                "Signed in as {}. Sign in / out from the regular Tarn app.",
                                auth.account.map(|a| a.name).unwrap_or_else(|| "your account".into())
                            )
                        } else {
                            "Not signed in. Sign in once in the regular Tarn app - this window uses the session it saved, then restart it.".into()
                        }),
                    ),
            )
            .into_any_element()
    }

    fn render_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        match self.page.clone() {
            Page::Home => self.render_home(cx),
            Page::Search => self.render_search(cx),
            Page::Library => self.render_library(cx),
            Page::Collection(col) => self.render_collection(&col, cx),
            Page::Loading(name) => div()
                .p_6()
                .text_color(c(TEXT2))
                .child(format!("Opening {name}…"))
                .into_any_element(),
            Page::Settings => self.render_settings(cx),
        }
    }

    // ------------------------------------------------------------ side panel

    fn render_panel(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let body = match self.panel {
            Panel::None => return None,
            Panel::Queue => self.render_queue(cx),
            Panel::Lyrics => self.render_lyrics(cx),
        };
        Some(
            div()
                .flex()
                .flex_col()
                .w(px(360.0))
                .h_full()
                .flex_none()
                .bg(c(PANEL))
                .border_l_1()
                .border_color(c(LINE))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px_4()
                        .h(px(56.0))
                        .flex_none()
                        .child(
                            div()
                                .text_lg()
                                .font_weight(FontWeight::BOLD)
                                .text_color(c(TEXT))
                                .child(if self.panel == Panel::Queue { "Up next" } else { "Lyrics" }),
                        )
                        .child(self.icon_button("panel-close", "close", 18.0, false, cx, |t, _| {
                            t.panel = Panel::None
                        })),
                )
                .child(body)
                .into_any_element(),
        )
    }

    fn render_queue(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let queue = std::rc::Rc::new(self.queue.clone());
        let count = queue.len();
        let current = self.player.index;
        let q = queue.clone();
        uniform_list(
            "queue",
            count,
            cx.processor(move |this, range: Range<usize>, _w, cx| {
                range
                    .map(|i| {
                        let t = q[i].clone();
                        let art = this.cover(t.cover.as_deref(), 36.0, 4.0);
                        let is_cur = i == current;
                        div()
                            .id(("q", i))
                            .flex()
                            .items_center()
                            .gap_3()
                            .h(px(48.0))
                            .px_4()
                            .cursor_pointer()
                            .when(is_cur, |d| d.bg(c(HOVER)))
                            .hover(|s| s.bg(c(HOVER)))
                            .child(art)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .child(
                                        div()
                                            .text_sm()
                                            .text_color(if is_cur { c(ACCENT) } else { c(TEXT) })
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .child(t.title.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(c(TEXT2))
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .child(t.artists.join(", ")),
                                    ),
                            )
                            .on_click({
                                let q = q.clone();
                                cx.listener(move |this, _: &ClickEvent, _w, cx| {
                                    this.play(q.as_ref().clone(), i);
                                    cx.notify();
                                })
                            })
                            .into_any_element()
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .flex_1()
        .into_any_element()
    }

    fn render_lyrics(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some((_, lyrics)) = self.lyrics.clone() else {
            let msg = if self.player.track.is_none() {
                "Play something to see its lyrics."
            } else {
                "Looking for lyrics…"
            };
            return div().p_4().text_sm().text_color(c(TEXT2)).child(msg).into_any_element();
        };
        if lyrics.lines.is_empty() {
            return div()
                .p_4()
                .text_sm()
                .text_color(c(TEXT2))
                .child("No lyrics for this song.")
                .into_any_element();
        }
        let active = self.active_line();
        let mut list = div()
            .id("lyrics")
            .flex()
            .flex_col()
            .gap_3()
            .px_5()
            .py_6()
            .flex_1()
            .overflow_y_scroll()
            .track_scroll(&self.lyrics_scroll);
        for (i, line) in lyrics.lines.iter().enumerate() {
            let is_active = active == Some(i);
            let past = active.is_some_and(|a| i < a);
            let start = line.start_ms;
            let text = if line.text.trim().is_empty() { "♪".to_string() } else { line.text.clone() };
            list = list.child(
                div()
                    .id(("ly", i))
                    .text_lg()
                    .font_weight(if is_active { FontWeight::BOLD } else { FontWeight::MEDIUM })
                    .text_color(if is_active {
                        c(TEXT)
                    } else if past {
                        c(TEXT3)
                    } else {
                        c(TEXT2)
                    })
                    .cursor_pointer()
                    .child(text)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                        if let Some(ms) = start {
                            this.core.seek(ms as f64 / 1000.0);
                        }
                        cx.notify();
                    })),
            );
        }
        if let Some(src) = lyrics.source.clone() {
            list = list.child(div().pt_4().text_xs().text_color(c(TEXT3)).child(src));
        }
        list.into_any_element()
    }

    // ------------------------------------------------------------ player bar

    fn render_player(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.player.clone();
        let accent = c(ACCENT);
        let (title, artist, cover) = match &p.track {
            Some(t) => (t.title.clone(), t.artists.join(", "), t.cover.clone()),
            None => ("Nothing playing".to_string(), String::new(), None),
        };
        let art = self.cover(cover.as_deref(), 56.0, 6.0);

        // Seek bar: 120 clickable segments (exact position without needing
        // the element's bounds).
        const SEG: usize = 120;
        let frac = if p.duration > 0.0 {
            (p.position / p.duration).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let filled = (frac * SEG as f64).round() as usize;
        let mut seek = div().flex().items_center().flex_1().h(px(16.0));
        for i in 0..SEG {
            let dur = p.duration;
            seek = seek.child(
                div()
                    .id(("seek", i))
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .child(
                        div()
                            .w_full()
                            .h(px(4.0))
                            .bg(if i < filled { accent } else { c(LINE) }),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                        if dur > 0.0 {
                            this.core.seek(dur * (i as f64 + 0.5) / SEG as f64);
                        }
                        cx.notify();
                    })),
            );
        }

        // Volume: 20 segments.
        const VSEG: usize = 20;
        let vfilled = (p.volume.clamp(0.0, 1.0) * VSEG as f32).round() as usize;
        let mut vol = div().flex().items_center().w(px(110.0)).h(px(16.0));
        for i in 0..VSEG {
            vol = vol.child(
                div()
                    .id(("vol", i))
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .child(
                        div()
                            .w_full()
                            .h(px(4.0))
                            .bg(if i < vfilled { c(TEXT2) } else { c(LINE) }),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                        this.core.set_volume((i + 1) as f32 / VSEG as f32);
                        cx.notify();
                    })),
            );
        }

        let repeat_icon = if p.repeat == "one" { "repeat-one" } else { "repeat" };
        let play_icon = if p.playing { "pause" } else { "play" };
        div()
            .flex()
            .items_center()
            .gap_4()
            .h(px(92.0))
            .px_4()
            .flex_none()
            .bg(c(SIDEBAR))
            .border_t_1()
            .border_color(c(LINE))
            // left: now playing
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .w(px(320.0))
                    .flex_none()
                    .min_w(px(0.0))
                    .child(art)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.0))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(c(TEXT))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(c(TEXT2))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .child(artist),
                            ),
                    )
                    .child(self.icon_button(
                        "like",
                        if p.liked { "heart" } else { "heart-outline" },
                        20.0,
                        p.liked,
                        cx,
                        |t, _| t.rate("like"),
                    ))
                    .child(self.icon_button("dislike", "dislike", 18.0, p.disliked, cx, |t, _| {
                        t.rate("dislike")
                    })),
            )
            // centre: transport + seek
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .flex_1()
                    .min_w(px(0.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(self.icon_button("shuffle", "shuffle", 18.0, p.shuffle, cx, |t, _| {
                                let on = !t.player.shuffle;
                                t.core.set_shuffle(on);
                                t.player.shuffle = on;
                            }))
                            .child(self.icon_button("prev", "prev", 24.0, false, cx, |t, _| t.prev()))
                            .child(
                                div()
                                    .id("play")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(44.0))
                                    .rounded_full()
                                    .bg(c(TEXT))
                                    .cursor_pointer()
                                    .child(Self::icon(play_icon, 24.0, c(0x111111)))
                                    .on_click(cx.listener(|this, _: &ClickEvent, _w, cx| {
                                        this.core.toggle();
                                        this.player.playing = !this.player.playing;
                                        cx.notify();
                                    })),
                            )
                            .child(self.icon_button("next", "next", 24.0, false, cx, |t, _| t.next()))
                            .child(self.icon_button(
                                "repeat",
                                repeat_icon,
                                18.0,
                                p.repeat != "off",
                                cx,
                                |t, _| {
                                    t.player.repeat = t.core.cycle_repeat();
                                },
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .w_full()
                            .max_w(px(640.0))
                            .child(
                                div()
                                    .w(px(40.0))
                                    .text_xs()
                                    .text_color(c(TEXT3))
                                    .child(fmt_time(p.position)),
                            )
                            .child(seek)
                            .child(
                                div()
                                    .w(px(40.0))
                                    .text_xs()
                                    .text_color(c(TEXT3))
                                    .child(fmt_time(p.duration)),
                            ),
                    ),
            )
            // right: panels + volume
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_1()
                    .w(px(320.0))
                    .flex_none()
                    .child(self.icon_button("radio", "radio", 18.0, false, cx, |t, _| t.radio()))
                    .child(self.icon_button(
                        "lyrics-btn",
                        "lyrics",
                        20.0,
                        self.panel == Panel::Lyrics,
                        cx,
                        |t, _| {
                            t.panel = if t.panel == Panel::Lyrics { Panel::None } else { Panel::Lyrics };
                            t.fetch_lyrics_if_needed();
                        },
                    ))
                    .child(self.icon_button(
                        "queue-btn",
                        "queue",
                        20.0,
                        self.panel == Panel::Queue,
                        cx,
                        |t, _| {
                            t.panel = if t.panel == Panel::Queue { Panel::None } else { Panel::Queue };
                        },
                    ))
                    .child(Self::icon("volume", 20.0, c(TEXT2)))
                    .child(vol),
            )
            .into_any_element()
    }
}

impl Render for Tarn {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sidebar = self.render_sidebar(cx);
        let topbar = self.render_topbar(window, cx);
        let page = self.render_page(cx);
        let panel = self.render_panel(cx);
        let player = self.render_player(cx);
        let toast = self.toast.as_ref().map(|(m, _)| m.clone());
        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(c(BG))
            .text_color(c(TEXT))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h(px(0.0))
                    .child(sidebar)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.0))
                            .child(topbar)
                            .child(div().flex_1().min_h(px(0.0)).child(page)),
                    )
                    .children(panel),
            )
            .child(player)
            .when_some(toast, |d, msg| {
                d.child(
                    div()
                        .absolute()
                        .bottom(px(108.0))
                        .left(px(0.0))
                        .right(px(0.0))
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .px_4()
                                .py_2()
                                .rounded_lg()
                                .bg(rgba(0x2a2a30f2))
                                .border_1()
                                .border_color(c(LINE))
                                .text_sm()
                                .text_color(c(TEXT))
                                .child(msg),
                        ),
                )
            })
    }
}

fn main() {
    let core = match Core::start() {
        Ok(core) => core,
        Err(e) => {
            eprintln!("tarn-gpui: couldn't start the backend: {e}");
            std::process::exit(1);
        }
    };
    Application::new()
        .with_assets(icons::Assets)
        .run(move |cx: &mut GpuiApp| {
            let bounds = Bounds::centered(None, size(px(1280.0), px(820.0)), cx);
            let core = core.clone();
            let opened = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(960.0), px(600.0))),
                    ..Default::default()
                },
                move |_window, cx| cx.new(|cx| Tarn::new(core, cx)),
            );
            if let Err(e) = opened {
                eprintln!("tarn-gpui: couldn't open a window: {e}");
                cx.quit();
                return;
            }
            cx.on_window_closed(|cx| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            cx.activate(true);
        });
}
