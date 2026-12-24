//! Title-bar search (GlobalSearch.svelte + search-cache.ts).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::{
    deferred, div, prelude::*, px, AnyElement, App, AsyncApp, Context, Entity, MouseButton, ScrollHandle, SharedString,
    Subscription, WeakEntity, Window,
};
use serde_json::json;
use tarn_lib::models::{ArtistCard, PlaylistCard, SearchResults, ShelfItem, Track};

use crate::actions::item_to_track;
use crate::app::Tarn;
use crate::bridge::Bridge;
use crate::i18n::tr;
use crate::input::{InputEvent, TextInput};
use crate::theme::{black_a, hex, mix, white_a, with_alpha};
use crate::ui::{self, artists_line, cover, fmt_time, icon, one_line, txt, CoverOpts};

#[derive(Clone)]
struct Hit {
    at: Instant,
    suggestions: Vec<String>,
    results: Option<SearchResults>,
}

thread_local! {
    static MEM: std::cell::RefCell<HashMap<String, Hit>> = Default::default();
}

fn cache_key(q: &str) -> String {
    q.trim().to_lowercase()
}

fn peek(q: &str) -> Option<Hit> {
    let k = cache_key(q);
    if k.is_empty() {
        return None;
    }
    MEM.with(|m| m.borrow().get(&k).filter(|h| h.at.elapsed() < Duration::from_secs(300)).cloned())
}

#[derive(Clone, PartialEq, Debug)]
enum HitKind {
    Recent(String),
    Sug(String),
    Top,
    Song(usize),
    Artist(usize),
    Album(usize),
    All,
}

const SUG_MAX: usize = 4;
const SONG_MAX: usize = 4;
const ARTIST_MAX: usize = 3;
const ALBUM_MAX: usize = 3;

pub struct GlobalSearch {
    tarn: WeakEntity<Tarn>,
    pub input: Entity<TextInput>,
    open: bool,
    suggestions: Vec<String>,
    results: Option<SearchResults>,
    inflight: bool,
    gen: u64,
    active: Option<usize>,
    value: String,
    body_scroll: ScrollHandle,
    _subs: Vec<Subscription>,
}

pub fn song_item(t: &Track) -> ShelfItem {
    ShelfItem {
        kind: if t.is_video { "video" } else { "track" }.into(),
        id: t.id.clone(),
        title: t.title.clone(),
        cover: t.cover.clone(),
        artists: t.artists.clone(),
        artist_ids: t.artist_ids.clone(),
        album: t.album.clone(),
        album_id: t.album_id.clone(),
        duration: t.duration,
        is_video: t.is_video,
        ..Default::default()
    }
}

pub fn as_artist(a: &ArtistCard) -> ShelfItem {
    ShelfItem {
        kind: "artist".into(),
        id: a.id.clone(),
        title: a.name.clone(),
        cover: a.cover.clone(),
        artist_ids: vec![a.id.clone()],
        browse_id: Some(a.id.clone()),
        ..Default::default()
    }
}

pub fn as_album(a: &PlaylistCard) -> ShelfItem {
    ShelfItem {
        kind: "album".into(),
        id: a.id.clone(),
        title: a.name.clone(),
        subtitle: a.subtitle.clone(),
        cover: a.cover.clone(),
        album: Some(a.name.clone()),
        album_id: Some(a.id.clone()),
        browse_id: Some(a.id.clone()),
        year: a.year,
        album_type: a.album_type.clone(),
        ..Default::default()
    }
}

fn kind_label(k: &str) -> String {
    match k {
        "track" => "Song".into(),
        "video" => "Video".into(),
        "artist" => "Artist".into(),
        "album" => "Album".into(),
        "playlist" => "Playlist".into(),
        "" => String::new(),
        k => {
            let mut c = k.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        }
    }
}

impl GlobalSearch {
    pub fn new(tarn: WeakEntity<Tarn>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            let mut i = TextInput::new(tr("Search"), cx);
            i.font_size = 13.;
            i.line_height = 18.;
            i.weight = 500.;
            i
        });
        let sub = cx.subscribe(&input, |this: &mut Self, _, ev: &InputEvent, cx| this.on_input(ev, cx));
        Self {
            tarn,
            input,
            open: false,
            suggestions: vec![],
            results: None,
            inflight: false,
            gen: 0,
            active: None,
            value: String::new(),
            body_scroll: ScrollHandle::new(),
            _subs: vec![sub],
        }
    }

    pub fn set_value(&mut self, v: &str, cx: &mut Context<Self>) {
        self.value = v.to_string();
        self.input.update(cx, |i, cx| i.set_value(v, cx));
        cx.notify();
    }

    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = true;
        self.input.update(cx, |i, cx| {
            i.focus(window, cx);
            i.select_all_text(cx);
        });
        cx.notify();
    }

    fn recent(&self, cx: &App) -> Vec<String> {
        self.tarn.upgrade().map(|t| t.read(cx).search_hist.iter().take(8).cloned().collect()).unwrap_or_default()
    }

    fn songs(&self) -> Vec<Track> {
        self.results.as_ref().map(|r| r.songs.iter().take(SONG_MAX).cloned().collect()).unwrap_or_default()
    }
    fn artists(&self) -> Vec<ArtistCard> {
        self.results.as_ref().map(|r| r.artists.iter().take(ARTIST_MAX).cloned().collect()).unwrap_or_default()
    }
    fn albums(&self) -> Vec<PlaylistCard> {
        self.results.as_ref().map(|r| r.albums.iter().take(ALBUM_MAX).cloned().collect()).unwrap_or_default()
    }
    fn top(&self) -> Option<ShelfItem> {
        self.results.as_ref().and_then(|r| r.top.clone())
    }
    fn sugs(&self) -> Vec<String> {
        self.suggestions.iter().take(SUG_MAX).cloned().collect()
    }

    fn hits(&self, cx: &App) -> Vec<HitKind> {
        let mut out = vec![];
        if self.value.trim().is_empty() {
            for q in self.recent(cx) {
                out.push(HitKind::Recent(q));
            }
            return out;
        }
        for q in self.sugs() {
            out.push(HitKind::Sug(q));
        }
        if self.top().is_some() {
            out.push(HitKind::Top);
        }
        for i in 0..self.songs().len() {
            out.push(HitKind::Song(i));
        }
        for i in 0..self.artists().len() {
            out.push(HitKind::Artist(i));
        }
        for i in 0..self.albums().len() {
            out.push(HitKind::Album(i));
        }
        if !out.is_empty() {
            out.push(HitKind::All);
        }
        out
    }

    fn busy(&self) -> bool {
        self.inflight && !self.value.trim().is_empty()
    }

    fn has_drop(&self, cx: &App) -> bool {
        self.open && (!self.hits(cx).is_empty() || self.busy())
    }

    fn on_input(&mut self, ev: &InputEvent, cx: &mut Context<Self>) {
        match ev {
            InputEvent::Changed(v) => {
                self.open = true;
                self.query(v.clone(), cx);
            }
            InputEvent::Up => {
                if self.has_drop(cx) {
                    self.move_active(-1, cx);
                }
            }
            InputEvent::Down => {
                if self.has_drop(cx) {
                    self.move_active(1, cx);
                }
            }
            InputEvent::Submit => {
                let hits = self.hits(cx);
                match self.active.and_then(|a| hits.get(a).cloned()) {
                    Some(h) if self.has_drop(cx) => self.activate(h, cx),
                    _ => self.see_all(None, cx),
                }
            }
            InputEvent::Escape => {
                if !self.value.is_empty() {
                    self.clear_value(cx);
                } else {
                    self.open = false;
                    if let Some(t) = self.tarn.upgrade() {
                        let fh = t.read(cx).focus.clone();
                        cx.defer(move |cx| {
                            if let Some(w) = cx.active_window() {
                                let _ = w.update(cx, |_, window, cx| window.focus(&fh, cx));
                            }
                        });
                    }
                }
            }
            _ => {}
        }
        cx.notify();
    }

    fn move_active(&mut self, delta: i32, cx: &mut Context<Self>) {
        let n = self.hits(cx).len() as i32;
        if n == 0 {
            return;
        }
        let a = match self.active {
            None => {
                if delta > 0 {
                    0
                } else {
                    n - 1
                }
            }
            Some(a) => (a as i32 + delta + n) % n,
        };
        self.active = Some(a as usize);
        self.body_scroll.scroll_to_item(a as usize);
    }

    fn query(&mut self, q: String, cx: &mut Context<Self>) {
        self.value = q.clone();
        let t = q.trim().to_string();
        if t.is_empty() {
            self.suggestions.clear();
            self.results = None;
            self.inflight = false;
            self.active = None;
            cx.notify();
            return;
        }
        let cached = peek(&t);
        if let Some(h) = cached.clone() {
            self.apply(h);
        }
        self.gen += 1;
        let my = self.gen;
        self.inflight = cached.is_none();
        let bridge = cx.global::<Bridge>().clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(Duration::from_millis(180)).await;
            let still = this.update(cx, |this, _| this.gen == my).unwrap_or(false);
            if !still {
                return;
            }
            let hit = match peek(&t) {
                Some(h) => h,
                None => {
                    let sf = bridge.get::<Vec<String>>("search_suggestions", json!({ "query": t }));
                    let rf = bridge.get::<SearchResults>("search_all", json!({ "query": t }));
                    let (s, r) = futures::join!(sf, rf);
                    let h = Hit { at: Instant::now(), suggestions: s.unwrap_or_default(), results: r.ok() };
                    let k = cache_key(&t);
                    MEM.with(|m| {
                        let mut m = m.borrow_mut();
                        m.insert(k, h.clone());
                        if m.len() > 80 {
                            let oldest = m.iter().min_by_key(|(_, v)| v.at).map(|(k, _)| k.clone());
                            if let Some(o) = oldest {
                                m.remove(&o);
                            }
                        }
                    });
                    h
                }
            };
            let _ = this.update(cx, |this, cx| {
                if my == this.gen {
                    this.inflight = false;
                    if cache_key(&this.value) == cache_key(&t) {
                        this.apply(hit);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn apply(&mut self, h: Hit) {
        self.suggestions = h.suggestions;
        self.results = h.results;
        self.active = None;
    }

    fn record(&self, cx: &mut Context<Self>) {
        let v = self.value.trim().to_string();
        if v.is_empty() {
            return;
        }
        if let Some(t) = self.tarn.upgrade() {
            t.update(cx, |t, _| t.note_search(&v));
        }
    }

    fn blur(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        if let Some(t) = self.tarn.upgrade() {
            let fh = t.read(cx).focus.clone();
            cx.defer(move |cx| {
                if let Some(w) = cx.active_window() {
                    let _ = w.update(cx, |_, window, cx| window.focus(&fh, cx));
                }
            });
        }
    }

    fn see_all(&mut self, q: Option<String>, cx: &mut Context<Self>) {
        let qq = q.unwrap_or_else(|| self.value.clone()).trim().to_string();
        if qq.is_empty() {
            return;
        }
        self.value = qq.clone();
        self.blur(cx);
        self.record(cx);
        if let Some(t) = self.tarn.upgrade() {
            t.update(cx, |t, cx| t.run_search(Some(qq), false, cx));
        }
    }

    fn run_in_place(&mut self, q: String, cx: &mut Context<Self>) {
        let qq = q.trim().to_string();
        if qq.is_empty() {
            return;
        }
        self.open = true;
        self.value = qq.clone();
        self.record(cx);
        self.input.update(cx, |i, cx| i.set_value(&qq, cx));
        self.query(qq, cx);
    }

    fn play_song(&mut self, t: Track, cx: &mut Context<Self>) {
        let queue = match self.results.as_ref().filter(|r| !r.songs.is_empty()) {
            Some(r) => r.songs.clone(),
            None => vec![t.clone()],
        };
        self.record(cx);
        self.blur(cx);
        if let Some(tarn) = self.tarn.upgrade() {
            tarn.update(cx, |tarn, cx| {
                let i = queue.iter().position(|x| x.id == t.id).unwrap_or(0);
                tarn.play_song(&queue, i, cx);
            });
        }
    }

    fn open_item(&mut self, item: ShelfItem, cx: &mut Context<Self>) {
        self.record(cx);
        if item.kind == "track" || item.kind == "video" {
            self.play_song(item_to_track(&item), cx);
            return;
        }
        self.blur(cx);
        if let Some(tarn) = self.tarn.upgrade() {
            tarn.update(cx, |tarn, cx| tarn.open_item(&item, cx));
        }
    }

    fn activate(&mut self, h: HitKind, cx: &mut Context<Self>) {
        match h {
            HitKind::Recent(q) | HitKind::Sug(q) => self.run_in_place(q, cx),
            HitKind::Top => {
                if let Some(t) = self.top() {
                    self.open_item(t, cx)
                }
            }
            HitKind::Song(i) => {
                if let Some(t) = self.songs().get(i).cloned() {
                    self.play_song(t, cx)
                }
            }
            HitKind::Artist(i) => {
                if let Some(a) = self.artists().get(i) {
                    let it = as_artist(a);
                    self.open_item(it, cx)
                }
            }
            HitKind::Album(i) => {
                if let Some(a) = self.albums().get(i) {
                    let it = as_album(a);
                    self.open_item(it, cx)
                }
            }
            HitKind::All => self.see_all(None, cx),
        }
        cx.notify();
    }

    fn clear_value(&mut self, cx: &mut Context<Self>) {
        self.value.clear();
        self.suggestions.clear();
        self.results = None;
        self.active = None;
        self.input.update(cx, |i, cx| i.set_value("", cx));
        cx.notify();
    }

    fn context(&mut self, item: ShelfItem, pos: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        if let Some(tarn) = self.tarn.upgrade() {
            tarn.update(cx, |tarn, cx| tarn.context_item(pos, item, cx));
        }
    }
}

impl Render for GlobalSearch {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = ui::theme(cx);
        let focused = self.input.read(cx).is_focused(window);
        if focused && !self.open {
            self.open = true;
        }
        let open = self.open;
        let lit = open || focused;
        {
            let (tc, ph) = (t.text, t.text_3);
            let acc = t.accent;
            self.input.update(cx, |i, _| {
                i.color = tc;
                i.placeholder_color = ph;
                i.cursor_color = tc;
                i.selection_color = with_alpha(acc, 0.35);
            });
        }
        let light = t.is_light();
        let glass = t.glass > 0;
        let field_bg = if glass {
            mix(t.bg_elev, gpui::transparent_black(), if lit { 0.86 } else { 0.78 })
        } else if lit {
            mix(t.bg_elev, gpui::white(), 0.94)
        } else if light {
            black_a(0.05)
        } else {
            white_a(0.065)
        };
        let field_hover = if lit || glass { field_bg } else if light { black_a(0.08) } else { white_a(0.09) };
        let border = if lit {
            if light { black_a(0.16) } else { white_a(0.16) }
        } else if light {
            black_a(0.06)
        } else {
            white_a(0.06)
        };
        let busy = self.busy();
        let right: AnyElement = if busy {
            div()
                .absolute()
                .right(px(12.))
                .child(ui::spinner_plain(14., 2., t.text_2, with_alpha(t.text, 0.14), 750))
                .into_any_element()
        } else if !self.value.is_empty() {
            let (h, tx) = (mix(mix(t.bg_active, gpui::white(), 70. / 82.), gpui::transparent_black(), 0.82), t.text);
            div()
                .id("gs-clear")
                .absolute()
                .right(px(6.))
                .size(px(22.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(t.text_3)
                .cursor_pointer()
                .hover(move |s| s.bg(h).text_color(tx))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, window, cx| {
                    this.clear_value(cx);
                    this.input.update(cx, |i, cx| i.focus(window, cx));
                }))
                .child(icon("Cancel01Icon", 14.))
                .into_any_element()
        } else if focused && self.tarn.upgrade().is_some_and(|x| x.read(cx).settings.hum_search) {
            let (h, tx) = (t.bg_hover, t.text);
            div()
                .id("gs-hum")
                .absolute()
                .right(px(6.))
                .size(px(22.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(t.text_2)
                .cursor_pointer()
                .hover(move |s| s.bg(h).text_color(tx))
                .tooltip(ui::tooltip(tr("Hum a song to find it")))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open = false;
                    window.blur(cx);
                    if let Some(x) = this.tarn.upgrade() {
                        x.update(cx, |x, cx| x.open_hum(cx));
                    }
                    cx.notify();
                }))
                .child(icon("Mic01Icon", 14.))
                .into_any_element()
        } else {
            div()
                .absolute()
                .right(px(9.))
                .min_w(px(18.))
                .h(px(18.))
                .px(px(5.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.))
                .border_1()
                .border_color(t.line)
                .bg(crate::theme::fade(t.bg_active, 0.7))
                .text_size(px(11.))
                .font_weight(ui::fw(560.))
                .line_height(px(11.))
                .text_color(t.text_3)
                .child("/")
                .into_any_element()
        };
        let field = div()
            .id("gs-field")
            .relative()
            .flex()
            .items_center()
            .h(px(32.))
            .rounded_full()
            .border_1()
            .border_color(border)
            .bg(field_bg)
            .hover(move |s| s.bg(field_hover))
            .when(lit, |d| d.shadow(vec![ui::shadow(0., 6., 18., black_a(0.28))]))
            .child(
                div()
                    .absolute()
                    .left(px(12.))
                    .flex()
                    .text_color(if focused { t.text_2 } else { t.text_3 })
                    .child(icon("Search01Icon", 15.)),
            )
            .child(div().flex().flex_1().h_full().items_center().pl(px(36.)).pr(px(40.)).child(self.input.clone()))
            .child(right);

        let has_drop = self.has_drop(cx);
        let mut root = div()
            .id("gs")
            .relative()
            .w_full()
            .max_w(px(460.))
            .child(field)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                if this.open {
                    this.open = false;
                    cx.notify();
                }
            }));
        if has_drop {
            root = root.child(deferred(self.render_drop(window, cx)).with_priority(2));
        }
        root
    }
}

impl GlobalSearch {
    fn row_base(&self, id: impl Into<gpui::ElementId>, on: bool, t: &crate::theme::Theme) -> gpui::Stateful<gpui::Div> {
        let a = t.bg_active;
        div()
            .id(id)
            // The scrolling body must not squeeze rows below their content
            // (CSS: min-height auto), e.g. the 92px top result.
            .flex_none()
            .flex()
            .items_center()
            .gap(px(12.))
            .w_full()
            .rounded(px(8.))
            .text_color(t.text)
            .cursor_pointer()
            .when(on, |d| d.bg(a))
            .hover(move |s| s.bg(a))
    }

    fn render_drop(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = ui::theme(cx);
        let hits = self.hits(cx);
        let active = self.active.and_then(|a| hits.get(a).cloned());
        let is_on = |h: &HitKind| active.as_ref() == Some(h);
        let show_recent = self.value.trim().is_empty();
        let label = |s: &str| {
            div()
                .px(px(12.))
                .pt(px(10.))
                .pb(px(5.))
                .child(txt(11., 20., 600., t.text_3).child(SharedString::from(tr(s).to_uppercase())))
        };
        let mut body = div().id("gs-body").flex().flex_col().p(px(6.)).overflow_y_scroll().track_scroll(&self.body_scroll);
        let vh = f32::from(window.viewport_size().height);
        let max_body = (vh * 0.58).min(480.);
        body = body.max_h(px(max_body));

        if show_recent {
            body = body.child(label("Recent searches"));
            for q in self.recent(cx) {
                let on = is_on(&HitKind::Recent(q.clone()));
                let (q1, q2) = (q.clone(), q.clone());
                let hov = mix(mix(t.bg_hover, gpui::white(), 40. / 48.), gpui::transparent_black(), 0.48);
                let tx = t.text;
                body = body.child(
                    div()
                        .id(SharedString::from(format!("rec-{q}")))
                        .group("gs-recent")
                        .flex()
                        .items_stretch()
                        .gap(px(2.))
                        .pr(px(2.))
                        .rounded(px(8.))
                        .when(on, |d| d.bg(t.bg_active))
                        .hover(|s| s.bg(t.bg_active))
                        .child(
                            div()
                                .id("t")
                                .flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap(px(12.))
                                .min_h(px(34.))
                                .px(px(10.))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| this.run_in_place(q1.clone(), cx)))
                                .child(div().flex().flex_none().text_color(t.text_3).opacity(0.85).child(icon("HistoryIcon", 15.)))
                                .child(one_line(txt(13., 18., 550., t.text)).child(SharedString::from(q.clone()))),
                        )
                        .child(
                            div()
                                .id("x")
                                .flex()
                                .flex_none()
                                .w(px(28.))
                                .items_center()
                                .justify_center()
                                .rounded(px(6.))
                                .text_color(t.text_3)
                                .cursor_pointer()
                                .opacity(if on { 1. } else { 0. })
                                .group_hover("gs-recent", |s| s.opacity(1.))
                                .hover(move |s| s.bg(hov).text_color(tx))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    if let Some(tarn) = this.tarn.upgrade() {
                                        let q = q2.clone();
                                        tarn.update(cx, |t, cx| {
                                            t.drop_search_hist(&q);
                                            cx.notify();
                                        });
                                    }
                                    cx.notify();
                                }))
                                .child(icon("Cancel01Icon", 13.)),
                        ),
                );
            }
        } else {
            let sugs = self.sugs();
            if !sugs.is_empty() {
                let mut sec = div().flex().flex_col().pt(px(2.)).pb(px(4.));
                for q in sugs {
                    let on = is_on(&HitKind::Sug(q.clone()));
                    let q1 = q.clone();
                    sec = sec.child(
                        self.row_base(SharedString::from(format!("sug-{q}")), on, &t)
                            .min_h(px(34.))
                            .px(px(10.))
                            .on_click(cx.listener(move |this, _, _, cx| this.run_in_place(q1.clone(), cx)))
                            .child(div().flex().flex_none().text_color(t.text_3).opacity(0.85).child(icon("Search01Icon", 15.)))
                            .child(one_line(txt(13., 18., 500., t.text)).child(SharedString::from(q))),
                    );
                }
                body = body.child(sec);
            }
            if let Some(top) = self.top() {
                let on = is_on(&HitKind::Top);
                let artist = top.kind == "artist";
                let sub = top.subtitle.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| artists_line(&top.artists));
                let meta = if sub.is_empty() { kind_label(&top.kind) } else { format!("{} · {}", kind_label(&top.kind), sub) };
                let (top1, top2) = (top.clone(), top.clone());
                body = body.child(label("Top result")).child(
                    self.row_base("gs-top", on, &t)
                        .group("gs-top")
                        .min_h(px(88.))
                        .p(px(10.))
                        .gap(px(14.))
                        .on_click(cx.listener(move |this, _, _, cx| this.open_item(top1.clone(), cx)))
                        .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                            this.context(top2.clone(), e.position, cx)
                        }))
                        .child(self.cov(top.cover.as_deref(), Some(&top.id), 72., if artist { 36. } else { 8. }, 24., on, "gs-top", cx))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .gap(px(2.))
                                .child(one_line(txt(16., 22., 650., t.text)).child(SharedString::from(top.title.clone())))
                                .child(one_line(txt(12., 16., 400., t.text_3)).child(SharedString::from(meta))),
                        ),
                );
            }
            let songs = self.songs();
            if !songs.is_empty() {
                body = body.child(label("Songs"));
                for (i, s) in songs.iter().enumerate() {
                    let on = is_on(&HitKind::Song(i));
                    let (s1, s2) = (s.clone(), s.clone());
                    let g = SharedString::from(format!("gs-song-{i}"));
                    body = body.child(
                        self.row_base(g.clone(), on, &t)
                            .group(g.clone())
                            .min_h(px(52.))
                            .px(px(10.))
                            .py(px(6.))
                            .on_click(cx.listener(move |this, _, _, cx| this.play_song(s1.clone(), cx)))
                            .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                                this.context(song_item(&s2), e.position, cx)
                            }))
                            .child(self.cov(s.cover.as_deref(), Some(&s.id), 40., 6., 16., on, &g, cx))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(2.))
                                    .child(one_line(txt(13., 18., 550., t.text)).child(SharedString::from(s.title.clone())))
                                    .child(one_line(txt(12., 16., 400., t.text_3)).child(SharedString::from(artists_line(&s.artists)))),
                            )
                            .when_some(s.duration.filter(|d| *d > 0), |d, dur| {
                                d.child(txt(12., 16., 400., t.text_3).flex_none().pl(px(8.)).child(SharedString::from(fmt_time(dur as f64))))
                            }),
                    );
                }
            }
            let artists = self.artists();
            if !artists.is_empty() {
                body = body.child(label("Artists"));
                for (i, a) in artists.iter().enumerate() {
                    let on = is_on(&HitKind::Artist(i));
                    let (a1, a2) = (as_artist(a), as_artist(a));
                    body = body.child(
                        self.row_base(SharedString::from(format!("gs-ar-{i}")), on, &t)
                            .min_h(px(52.))
                            .px(px(10.))
                            .py(px(6.))
                            .on_click(cx.listener(move |this, _, _, cx| this.open_item(a1.clone(), cx)))
                            .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                                this.context(a2.clone(), e.position, cx)
                            }))
                            .child(cover(CoverOpts { src: a.cover.as_deref(), w: 40., h: 40., radius: 20., round: true, video_id: None }, cx))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(2.))
                                    .child(one_line(txt(13., 18., 550., t.text)).child(SharedString::from(a.name.clone())))
                                    .child(one_line(txt(12., 16., 400., t.text_3)).child(SharedString::from(tr("Artist")))),
                            ),
                    );
                }
            }
            let albums = self.albums();
            if !albums.is_empty() {
                body = body.child(label("Albums"));
                for (i, a) in albums.iter().enumerate() {
                    let on = is_on(&HitKind::Album(i));
                    let (a1, a2) = (as_album(a), as_album(a));
                    let sub = a
                        .subtitle
                        .clone()
                        .filter(|s| !s.is_empty())
                        .or(a.album_type.clone())
                        .unwrap_or_else(|| "Album".into());
                    let sub = match a.year {
                        Some(y) => format!("{sub} · {y}"),
                        None => sub,
                    };
                    body = body.child(
                        self.row_base(SharedString::from(format!("gs-al-{i}")), on, &t)
                            .min_h(px(52.))
                            .px(px(10.))
                            .py(px(6.))
                            .on_click(cx.listener(move |this, _, _, cx| this.open_item(a1.clone(), cx)))
                            .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                                this.context(a2.clone(), e.position, cx)
                            }))
                            .child(cover(CoverOpts { src: a.cover.as_deref(), w: 40., h: 40., radius: 6., round: false, video_id: None }, cx))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(2.))
                                    .child(one_line(txt(13., 18., 550., t.text)).child(SharedString::from(a.name.clone())))
                                    .child(one_line(txt(12., 16., 400., t.text_3)).child(SharedString::from(sub))),
                            ),
                    );
                }
            }
            if self.busy() && hits.is_empty() {
                let mut sk = div().flex().flex_col().py(px(4.));
                for k in 0..4 {
                    let (w1, w2) = ([0.62, 0.48, 0.70, 0.54][k], [0.34, 0.28, 0.40, 0.30][k]);
                    sk = sk.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .px(px(10.))
                            .py(px(6.))
                            .min_h(px(52.))
                            .child(ui::shimmer(6., t.is_light()).w(px(40.)).h(px(40.)).flex_none())
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .gap(px(7.))
                                    .child(div().w(gpui::relative(w1)).h(px(10.)).child(ui::shimmer(5., t.is_light()).size_full()))
                                    .child(div().w(gpui::relative(w2)).h(px(8.)).child(ui::shimmer(4., t.is_light()).size_full())),
                            ),
                    );
                }
                body = body.child(sk);
            } else if !self.busy() && hits.is_empty() {
                body = body.child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(8.))
                        .px(px(16.))
                        .py(px(26.))
                        .text_color(t.text_3)
                        .text_size(px(13.))
                        .child(div().flex().opacity(0.6).child(icon("Search01Icon", 22.)))
                        .child(SharedString::from(tr("We couldn't find that."))),
                );
            }
        }

        let mut drop = div()
            .id("gs-drop")
            .occlude()
            .child(crate::ui::overlay_mark("search-drop"))
            .absolute()
            .left_0()
            .right_0()
            .top(px(38.))
            .flex()
            .flex_col()
            .max_h(px((vh * 0.7).min(560.)))
            .bg(if t.glass > 0 { mix(t.bg_elev, gpui::transparent_black(), 0.92) } else { mix(t.bg_elev, hex(0x000000), 0.97) })
            .border_1()
            .border_color(if t.is_light() { black_a(0.08) } else { white_a(0.08) })
            .rounded(px(14.))
            .overflow_hidden()
            .shadow(vec![
                ui::shadow(0., 10., 28., black_a(0.42)),
                ui::shadow(0., 28., 64., black_a(0.36)),
            ])
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                // Keep the field focused (mousedown preventDefault).
                window.prevent_default();
                cx.stop_propagation();
            })
            .child(body);
        let has_all_row = !show_recent && !self.value.trim().is_empty() && (self.top().is_some() || !self.songs().is_empty() || !self.suggestions.is_empty());
        if has_all_row {
            let on = is_on(&HitKind::All);
            let a = t.bg_active;
            drop = drop.child(
                div()
                    .id("gs-all")
                    .flex()
                    .items_center()
                    .justify_between()
                    .min_h(px(40.))
                    .px(px(14.))
                    .border_t_1()
                    .border_color(t.line)
                    .text_size(px(13.))
                    .font_weight(ui::fw(560.))
                    .text_color(t.text_2)
                    .cursor_pointer()
                    .when(on, |d| d.bg(a))
                    .hover(move |s| s.bg(a))
                    .on_click(cx.listener(|this, _, _, cx| this.see_all(None, cx)))
                    .child(SharedString::from(tr("See all results")))
                    .child(icon("ArrowRight01Icon", 15.)),
            );
        }
        drop.into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn cov(&self, src: Option<&str>, vid: Option<&str>, size: f32, radius: f32, play: f32, on: bool, group: &str, cx: &mut Context<Self>) -> AnyElement {
        let c = cover(CoverOpts { src, w: size, h: size, radius, round: false, video_id: vid }, cx);
        let g = SharedString::from(group.to_string());
        div()
            .relative()
            .flex_none()
            .size(px(size))
            .rounded(px(radius))
            .overflow_hidden()
            .child(c)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(black_a(0.45))
                    .text_color(gpui::white())
                    .opacity(if on { 1. } else { 0. })
                    .group_hover(g, |s| s.opacity(1.))
                    .child(icon("PlayIcon", play)),
            )
            .into_any_element()
    }
}
