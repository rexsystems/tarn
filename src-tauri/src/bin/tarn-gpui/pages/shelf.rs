//! ShelfRow.svelte + ScrollRow.svelte + the shared `.chips` / `.mood-grid`.

use std::time::Duration;

use gpui::{div, point, prelude::*, px, AnyElement, Context, MouseButton, ScrollHandle, SharedString};
use tarn_lib::models::{MoodChip, Shelf, ShelfItem, Track};

use crate::actions::item_to_track;
use crate::app::Tarn;
use crate::i18n::tr;
use crate::theme::{parse_hex, rgba8, white_a, Theme};
use crate::ui::{self, icon, CoverOpts};

/// CSS `--ease`: cubic-bezier(0.22, 1, 0.36, 1).
pub fn ease(t: f32) -> f32 {
    cubic_bezier(0.22, 1., 0.36, 1., t.clamp(0., 1.))
}

pub fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, x: f32) -> f32 {
    let bx = |t: f32| 3. * (1. - t).powi(2) * t * x1 + 3. * (1. - t) * t * t * x2 + t * t * t;
    let by = |t: f32| 3. * (1. - t).powi(2) * t * y1 + 3. * (1. - t) * t * t * y2 + t * t * t;
    let (mut lo, mut hi) = (0f32, 1f32);
    for _ in 0..24 {
        let mid = (lo + hi) / 2.;
        if bx(mid) < x {
            lo = mid
        } else {
            hi = mid
        }
    }
    by((lo + hi) / 2.)
}

pub fn css_color(s: Option<&str>, fallback: u32) -> gpui::Hsla {
    match s.and_then(parse_hex) {
        Some([r, g, b]) => rgba8(r, g, b, 1.),
        None => crate::theme::hex(fallback),
    }
}

fn is_track(i: &ShelfItem) -> bool {
    i.kind == "track" || i.kind == "video"
}

pub fn tracks_of(items: &[ShelfItem]) -> Vec<Track> {
    items.iter().filter(|i| is_track(i)).map(item_to_track).collect()
}

thread_local! {
    /// `max_offset().x` each row had when it was last rendered.
    static ROW_SEEN: std::cell::RefCell<std::collections::HashMap<String, f32>> = Default::default();
}

/// ResizeObserver stand-in: after layout, re-render when the row's overflow
/// changed since the render that drew its arrows.
pub fn overflow_watch(key: String, h: ScrollHandle, me: gpui::WeakEntity<Tarn>) -> gpui::Canvas<()> {
    gpui::canvas(
        |_, _, _| {},
        move |_, _, _window, cx| {
            let now = f32::from(h.max_offset().x);
            let seen = ROW_SEEN.with(|m| m.borrow().get(&key).copied());
            if seen.map(|s| (s - now).abs() > 0.5).unwrap_or(true) {
                ROW_SEEN.with(|m| m.borrow_mut().insert(key.clone(), now));
                let me = me.clone();
                cx.defer(move |cx| {
                    let _ = me.update(cx, |_, cx| cx.notify());
                });
            }
        },
    )
    .absolute()
    .size_0()
}

/// Width the page content gets (`.page` box minus its 32px side padding).
pub fn page_w() -> f32 {
    ui::anchor_rect("page").map(|(l, _, r, _)| (r - l - 64.).max(200.)).unwrap_or(900.)
}

/// `repeat(auto-fill, minmax(min, 1fr))` -> (columns, column width).
pub fn auto_fill(w: f32, min: f32, gap: f32) -> (usize, f32) {
    let n = (((w + gap) / (min + gap)).floor() as usize).max(1);
    (n, (w - gap * (n as f32 - 1.)) / n as f32)
}

impl Tarn {
    pub fn row_handle(&mut self, key: &str) -> ScrollHandle {
        self.rows.entry(key.to_string()).or_insert_with(ScrollHandle::new).clone()
    }

    /// `el.scrollBy({left, behavior: 'smooth'})`.
    pub fn smooth_x(&mut self, h: ScrollHandle, dx: f32, cx: &mut Context<Self>) {
        let from = f32::from(h.offset().x);
        let max = f32::from(h.max_offset().x.max(px(0.)));
        let to = (from - dx).clamp(-max, 0.);
        cx.spawn(async move |this, cx| {
            let start = std::time::Instant::now();
            loop {
                cx.background_executor().timer(Duration::from_millis(8)).await;
                let k = (start.elapsed().as_secs_f32() / 0.36).min(1.);
                let x = from + (to - from) * cubic_bezier(0.25, 0.1, 0.25, 1., k);
                let y = h.offset().y;
                h.set_offset(point(px(x), y));
                if this.update(cx, |_, cx| cx.notify()).is_err() || k >= 1. {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn render_chips(&mut self, chips: &[MoodChip], cx: &mut Context<Self>) -> AnyElement {
        let t = ui::theme(cx);
        let h = self.row_handle("chips");
        let mut row = div().id("chips").flex().gap(px(8.)).mx(px(-32.)).px(px(32.)).pb(px(18.)).overflow_x_scroll().restrict_scroll_to_axis().track_scroll(&h);
        for (i, c) in chips.iter().enumerate() {
            let on = self.chip.as_deref() == Some(c.title.as_str()) || c.selected;
            let (hb, ht) = (if t.is_light() { crate::theme::black_a(0.1) } else { white_a(0.14) }, t.text);
            let mut b = div()
                .id(("chip", i))
                .flex_none()
                .flex()
                .items_center()
                .h(px(32.))
                .px(px(14.))
                .rounded(px(8.))
                .text_size(px(13.))
                .line_height(px(18.))
                .font_weight(ui::fw(550.))
                .whitespace_nowrap()
                .cursor_pointer()
                .child(c.title.clone());
            if on {
                b = b.bg(t.accent).text_color(t.accent_fg);
            } else {
                b = b
                    .bg(if t.is_light() { crate::theme::black_a(0.06) } else { white_a(0.08) })
                    .text_color(t.text_2)
                    .hover(move |s| s.bg(hb).text_color(ht));
            }
            let (title, params, bid) = (c.title.clone(), c.params.clone(), c.browse_id.clone());
            b = b.on_click(cx.listener(move |this, _, _, cx| this.open_chip(&title, params.clone(), bid.clone(), cx)));
            row = row.child(b);
        }
        row.into_any_element()
    }

    pub fn render_mood_grid(&mut self, key: &str, items: Vec<(String, Option<String>, Option<ShelfItem>)>, cx: &mut Context<Self>) -> AnyElement {
        let (n, cw) = auto_fill(page_w(), 168., 12.);
        let _ = n;
        let mut grid = div().flex().flex_wrap().gap(px(12.));
        for (i, (title, color, item)) in items.into_iter().enumerate() {
            let mut m = div()
                .id(SharedString::from(format!("{key}-m{i}")))
                .relative()
                .flex()
                .items_center()
                .w(px(cw.floor()))
                .h(px(56.))
                .px(px(16.))
                .rounded(px(8.))
                .overflow_hidden()
                .bg(css_color(color.as_deref(), 0x3a4a5c))
                .text_color(gpui::white())
                .text_size(px(15.)).font_family(crate::ui::fam(15.))
                .line_height(px(20.))
                .font_weight(ui::fw(650.))
                .cursor_pointer()
                .child(ui::one_line(div()).child(title))
                .child(div().absolute().right_0().top_0().bottom_0().w(px(8.)).bg(crate::theme::black_a(0.18)));
            if let Some(it) = item {
                let it2 = it.clone();
                m = m
                    .on_click(cx.listener(move |this, _, _, cx| this.open_item(&it, cx)))
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| this.context_item(e.position, it2.clone(), cx)));
            }
            grid = grid.child(m);
        }
        grid.into_any_element()
    }

    pub fn shelf_head(&mut self, key: &str, sub: Option<String>, title: String, nav: Option<ScrollHandle>, cx: &mut Context<Self>) -> gpui::Div {
        let t = ui::theme(cx);
        let mut l = div().min_w_0();
        if let Some(s) = sub.filter(|s| !s.is_empty()) {
            l = l.child(div().mb(px(4.)).child(ui::spaced(s.to_uppercase(), 12., 16., 600., t.text_3, 0.06, cx)));
        }
        l = l.child(ui::spaced(title, 22., 28., 650., t.text, -0.02, cx));
        let mut head = div().flex().items_center().justify_between().gap(px(12.)).mb(px(14.)).child(l);
        if let Some(h) = nav {
            ROW_SEEN.with(|m| m.borrow_mut().insert(key.to_string(), f32::from(h.max_offset().x)));
            let max = -f32::from(h.max_offset().x);
            let x = f32::from(h.offset().x);
            let overflow = -max > 4.;
            let (can_l, can_r) = (overflow && x < -2., overflow && x > max + 2.);
            if overflow {
                let mk = |id: SharedString, ic: &'static str, on: bool, dir: f32, tip: String, h: ScrollHandle, cx: &mut Context<Self>| {
                    let hov = if t.is_light() { crate::theme::black_a(0.12) } else { white_a(0.16) };
                    let mut b = div()
                        .id(id)
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(32.))
                        .rounded_full()
                        .bg(if t.is_light() { crate::theme::black_a(0.06) } else { white_a(0.08) })
                        .text_color(t.text)
                        .child(icon(ic, 18.))
                        .tooltip(ui::tooltip(tip));
                    if on {
                        b = b.cursor_pointer().hover(move |s| s.bg(hov)).on_click(cx.listener(move |this, _, _, cx| {
                            let w = f32::from(h.bounds().size.width);
                            let step = (w * 0.85).floor().max(240.);
                            this.smooth_x(h.clone(), dir * step, cx);
                        }));
                    } else {
                        b = b.opacity(0.28);
                    }
                    b
                };
                head = head.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .flex_none()
                        .child(mk(format!("{key}-l").into(), "ArrowLeft01Icon", can_l, -1., tr("Previous"), h.clone(), cx))
                        .child(mk(format!("{key}-r").into(), "ArrowRight01Icon", can_r, 1., tr("Next"), h.clone(), cx)),
                );
            }
        }
        head
    }

    fn play_shelf_item(&mut self, items: &[ShelfItem], item: &ShelfItem, i: usize, tracks_mode: bool, cx: &mut Context<Self>) {
        if is_track(item) {
            let ts = tracks_of(items);
            let idx = ts.iter().position(|t| t.id == item.id).unwrap_or(i);
            let (ts, idx) = if ts.is_empty() { (vec![item_to_track(item)], 0) } else { let n = ts.len(); (ts, idx.min(n - 1)) };
            if tracks_mode {
                self.play_tracks(&ts, idx, None, cx);
            } else {
                self.play_song(&ts, idx, cx);
            }
            return;
        }
        self.play_collection(item.clone(), false, cx);
    }

    /// `<ShelfRow>`; `play_tracks` = charts (`playTracks`) instead of `playSong`.
    pub fn render_shelf(&mut self, key: &str, shelf: &Shelf, cx: &mut Context<Self>) -> AnyElement {
        self.render_shelf_ex(key, shelf, false, cx)
    }

    pub fn render_shelf_ex(&mut self, key: &str, shelf: &Shelf, tracks_mode: bool, cx: &mut Context<Self>) -> AnyElement {
        self.shelf_tracks_mode = tracks_mode;
        let t = ui::theme(cx);
        let items = shelf.items.clone();
        let all_tracks = !items.is_empty() && items.iter().all(is_track);
        let compact = (shelf.kind == "tracks" || shelf.title.to_lowercase().contains("quick")) && items.len() > 6 && all_tracks;
        let moods = shelf.kind == "moods" || items.iter().all(|i| i.kind == "mood");
        let carousel = !moods && !compact;
        let h = self.row_handle(key);
        // Tarn's own titles, unlike YouTube's, are for Tarn to translate.
        let own = shelf.id.as_deref().is_some_and(|id| id.starts_with("spotify-"));
        let title = if own { tr(&shelf.title) } else { shelf.title.clone() };
        let head = self.shelf_head(key, shelf.subtitle.clone(), title, if carousel { Some(h.clone()) } else { None }, cx);
        let body: AnyElement = if moods {
            self.render_mood_grid(key, items.iter().map(|i| (i.title.clone(), i.color.clone(), Some(i.clone()))).collect(), cx)
        } else if compact {
            self.render_qp(key, &items, &t, cx)
        } else {
            let mut row = div().id(SharedString::from(format!("{key}-row"))).flex().gap(px(12.)).overflow_x_scroll().restrict_scroll_to_axis().track_scroll(&h);
            let artist_shelf = shelf.kind != "albums" && shelf.kind != "playlists" && !shelf.title.to_lowercase().contains("album");
            row = row.child(overflow_watch(key.to_string(), h.clone(), cx.entity().downgrade()));
            for (i, item) in items.iter().enumerate() {
                row = row.child(self.render_card(key, &items, item, i, item.kind == "artist" && artist_shelf, &t, cx));
            }
            row.into_any_element()
        };
        div().mb(px(32.)).child(head).child(body).into_any_element()
    }

    fn render_qp(&mut self, key: &str, items: &[ShelfItem], t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (_, cw) = auto_fill(page_w(), 280., 16.);
        let mut grid = div().flex().flex_wrap().gap_x(px(16.)).gap_y(px(4.)).pb(px(4.));
        let hov = t.bg_hover;
        for (i, item) in items.iter().enumerate() {
            let (all, it, it2) = (items.to_vec(), item.clone(), item.clone());
            let tm = self.shelf_tracks_mode;
            let cov = div()
                .relative()
                .flex_none()
                .size(px(48.))
                .rounded(px(6.))
                .overflow_hidden()
                .child(ui::cover(CoverOpts { src: item.cover.as_deref(), w: 48., h: 48., radius: 6., round: false, video_id: Some(&item.id) }, cx))
                .child(play_ov(18., 6., "qp"));
            let sub = item.subtitle.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| item.artists.join(", "));
            grid = grid.child(
                div()
                    .id(SharedString::from(format!("{key}-q{i}")))
                    .group("qp")
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .w(px(cw.floor()))
                    .h(px(56.))
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hov))
                    .on_click(cx.listener(move |this, _, _, cx| this.play_shelf_item(&all, &it, i, tm, cx)))
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| this.context_item(e.position, it2.clone(), cx)))
                    .child(cov)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(ui::one_line(ui::txt(14., 18., 600., t.text)).child(item.title.clone()))
                            .child(ui::one_line(ui::txt(13., 18., 400., t.text_2)).mt(px(2.)).child(sub)),
                    ),
            );
        }
        grid.into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_card(&mut self, key: &str, items: &[ShelfItem], item: &ShelfItem, i: usize, artist: bool, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (cw, aw) = if artist { (148., 132.) } else { (168., 152.) };
        let hov = t.bg_hover;
        let (all, it) = (items.to_vec(), item.clone());
        let tm = self.shelf_tracks_mode;
        let art = div()
            .id(SharedString::from(format!("{key}-a{i}")))
            .relative()
            .flex_none()
            .size(px(aw))
            .rounded(px(if artist { aw / 2. } else { 8. }))
            .overflow_hidden()
            .bg(t.bg_elev)
            .cursor_pointer()
            .tooltip(ui::tooltip(tr("Play")))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.play_shelf_item(&all, &it, i, tm, cx)
            }))
            .child(ui::cover(
                CoverOpts { src: item.cover.as_deref(), w: aw, h: aw, radius: if artist { aw / 2. } else { 8. }, round: artist, video_id: if is_track(item) { Some(&item.id) } else { None } },
                cx,
            ))
            .child(play_ov(if artist { 28. } else { 36. }, if artist { aw / 2. } else { 8. }, "card"));
        let sub = item
            .subtitle
            .clone()
            .filter(|s| !s.is_empty())
            .or_else(|| Some(item.artists.join(", ")).filter(|s| !s.is_empty()))
            .or_else(|| item.album_type.clone())
            .or_else(|| item.year.map(|y| y.to_string()))
            .unwrap_or_default();
        let (all2, it2, it3) = (items.to_vec(), item.clone(), item.clone());
        let tc = t.text;
        let ca = div()
            .id(SharedString::from(format!("{key}-t{i}")))
            .group("ca")
            .w_full()
            .min_w_0()
            .mt(px(10.))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                if is_track(&it2) {
                    this.play_shelf_item(&all2, &it2, i, tm, cx)
                } else {
                    this.open_item(&it2, cx)
                }
            }))
            .child(
                ui::clamp2(ui::txt(13., 18., 600., tc))
                    .group_hover("ca", |s| s.underline())
                    .child(item.title.clone()),
            )
            .child(ui::one_line(ui::txt(12., 16., 400., t.text_2)).mt(px(2.)).child(sub));
        div()
            .id(SharedString::from(format!("{key}-c{i}")))
            .group("card")
            .flex_none()
            .w(px(cw))
            .overflow_hidden()
            .p(px(8.))
            .rounded(px(12.))
            .hover(move |s| s.bg(hov))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| this.context_item(e.position, it3.clone(), cx)))
            .child(art)
            .child(ca)
            .into_any_element()
    }
}

/// `.play-ov`: dark veil with a play glyph, shown while `group` is hovered.
pub fn play_ov(size: f32, radius: f32, group: &'static str) -> gpui::Div {
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(radius))
        .bg(crate::theme::black_a(0.46))
        .text_color(gpui::white())
        .opacity(0.)
        .group_hover(group, |s| s.opacity(1.))
        .child(icon("PlayIcon", size))
}

pub type Act = std::rc::Rc<dyn Fn(&mut Tarn, &mut Context<Tarn>)>;

impl Tarn {
    /// A `.card` that isn't a ShelfItem (search, library, artist pages): the
    /// art plays, the caption opens.
    #[allow(clippy::too_many_arguments)]
    pub fn plain_card(&mut self, id: String, artist: bool, art: AnyElement, title: String, sub: Option<String>, on_play: Act, on_open: Act, t: &Theme, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let (cw, aw) = if artist { (148., 132.) } else { (168., 152.) };
        let r = if artist { aw / 2. } else { 8. };
        let hov = t.bg_hover;
        let artbox = div()
            .id(SharedString::from(format!("{id}-a")))
            .relative()
            .flex_none()
            .size(px(aw))
            .rounded(px(r))
            .overflow_hidden()
            .bg(t.bg_elev)
            .cursor_pointer()
            .tooltip(ui::tooltip(tr("Play")))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                on_play(this, cx)
            }))
            .child(art)
            .child(play_ov(if artist { 28. } else { 36. }, r, "card"));
        let tc = t.text;
        let mut ca = div()
            .id(SharedString::from(format!("{id}-t")))
            .group("ca")
            .w_full()
            .min_w_0()
            .mt(px(10.))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| on_open(this, cx)))
            .child(ui::clamp2(ui::txt(13., 18., 600., tc)).group_hover("ca", |s| s.underline()).child(title));
        if let Some(sub) = sub {
            ca = ca.child(ui::one_line(ui::txt(12., 16., 400., t.text_2)).mt(px(2.)).child(sub));
        }
        div()
            .id(SharedString::from(id))
            .group("card")
            .flex_none()
            .w(px(cw))
            .overflow_hidden()
            .p(px(8.))
            .rounded(px(12.))
            .hover(move |s| s.bg(hov))
            .child(artbox)
            .child(ca)
    }

    /// `.row`: a horizontal strip that scrolls sideways, no scrollbar.
    pub fn plain_row(&mut self, key: &str, children: Vec<AnyElement>) -> AnyElement {
        let h = self.row_handle(key);
        div()
            .id(SharedString::from(format!("row-{key}")))
            .w_full()
            .min_w_0()
            .flex()
            .gap(px(12.))
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&h)
            .children(children)
            .into_any_element()
    }
}

impl Tarn {
    /// LibShelf.svelte: a titled carousel of cards with prev/next arrows.
    pub fn lib_shelf(&mut self, key: &str, title: String, cards: Vec<AnyElement>, cx: &mut Context<Self>) -> AnyElement {
        let h = self.row_handle(key);
        let head = self.shelf_head(key, None, title, Some(h.clone()), cx);
        let row = div()
            .id(SharedString::from(format!("{key}-row")))
            .flex()
            .gap(px(12.))
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&h)
            .child(overflow_watch(key.to_string(), h.clone(), cx.entity().downgrade()))
            .children(cards);
        div().mb(px(32.)).child(head).child(row).into_any_element()
    }
}
