//! TrackTable.svelte, virtualised: rows are a fixed 56px, so only the rows
//! near the main scroller's viewport are built (the webview renders in
//! 60-row chunks; this keeps 10k-track playlists instant).

use std::rc::Rc;
use std::sync::Arc;

use gpui::{canvas, div, prelude::*, px, AnyElement, Context, MouseButton, Pixels, Point, ScrollHandle, SharedString};
use tarn_lib::local_files::is_local;
use tarn_lib::models::Track;
use serde_json::json;

use crate::app::{Tarn, View};
use crate::i18n::tr;
use crate::pages::shelf::play_ov;
use crate::theme::Theme;
use crate::ui::{self, icon, CoverOpts};

pub const ROW_H: f32 = 56.;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SortKey {
    Title,
    Artist,
    Album,
    Duration,
}

pub type OnPlay = Rc<dyn Fn(&mut Tarn, usize, Vec<Track>, &mut Context<Tarn>)>;
pub type OnCtx = Rc<dyn Fn(&mut Tarn, Point<Pixels>, Track, usize, &mut Context<Tarn>)>;

#[derive(Clone)]
pub struct TableOpts {
    pub id: String,
    pub show_album: bool,
    pub show_cover: bool,
    pub numbered: bool,
    pub sortable: bool,
    /// Resets the sort when it changes.
    pub sort_id: String,
    pub fallback_cover: Option<String>,
    pub on_play: OnPlay,
    pub on_ctx: OnCtx,
    pub on_more: Option<OnCtx>,
}

impl TableOpts {
    pub fn new(id: impl Into<String>, on_play: OnPlay, on_ctx: OnCtx) -> Self {
        let id = id.into();
        Self { sort_id: id.clone(), id, show_album: true, show_cover: true, numbered: true, sortable: false, fallback_cover: None, on_play, on_ctx, on_more: None }
    }
}

#[derive(Default)]
pub struct TableState {
    pub sort: Option<(SortKey, i8)>,
    pub sort_id: String,
    pub prewarmed: String,
    /// A shared list as last sorted, so a big one is not sorted every frame.
    sorted: Option<Sorted>,
}

/// The list as it came, how it was sorted, the result.
type Sorted = (Arc<Vec<Track>>, (SortKey, i8), Arc<Vec<Track>>);

thread_local! {
    /// Rows-container top in main-scroll content coordinates, per table.
    static TOPS: std::cell::RefCell<std::collections::HashMap<String, f32>> = Default::default();
}

fn sort_val(t: &Track, k: SortKey) -> Option<String> {
    match k {
        SortKey::Title => Some(t.title.clone()).filter(|s| !s.is_empty()),
        SortKey::Artist => t.artists.first().cloned().filter(|s| !s.is_empty()),
        SortKey::Album => t.album.clone().filter(|s| !s.is_empty()),
        SortKey::Duration => t.duration.filter(|d| *d > 0).map(|d| format!("{d:010}")),
    }
}

/// `localeCompare(..., {sensitivity: 'base', numeric: true})`, close enough.
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let fold = |s: &str| -> Vec<char> { s.chars().flat_map(|c| c.to_lowercase()).map(strip_accent).collect() };
    let (a, b) = (fold(a), fold(b));
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i].is_ascii_digit() && b[j].is_ascii_digit() {
            let si = i;
            while i < a.len() && a[i].is_ascii_digit() {
                i += 1;
            }
            let sj = j;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            let na: String = a[si..i].iter().collect();
            let nb: String = b[sj..j].iter().collect();
            let (na, nb) = (na.trim_start_matches('0'), nb.trim_start_matches('0'));
            let o = na.len().cmp(&nb.len()).then(na.cmp(nb));
            if o.is_ne() {
                return o;
            }
            continue;
        }
        let o = a[i].cmp(&b[j]);
        if o.is_ne() {
            return o;
        }
        i += 1;
        j += 1;
    }
    (a.len() - i).cmp(&(b.len() - j))
}

pub fn strip_accent(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'è' | 'é' | 'ê' | 'ë' | 'ę' | 'ě' => 'e',
        'ì' | 'í' | 'î' | 'ï' => 'i',
        'ñ' | 'ń' | 'ň' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' => 'o',
        'ù' | 'ú' | 'û' | 'ü' | 'ů' => 'u',
        'ý' | 'ÿ' => 'y',
        'ș' | 'ş' | 'ś' | 'š' => 's',
        'ț' | 'ţ' | 'ť' => 't',
        'ž' | 'ź' | 'ż' => 'z',
        'ł' => 'l',
        'đ' | 'ď' => 'd',
        'ř' => 'r',
        _ => c,
    }
}

pub fn fmt_dur(s: u32) -> String {
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

impl Tarn {
    fn table_state(&mut self, o: &TableOpts) -> &mut TableState {
        let st = self.tables.entry(o.id.clone()).or_default();
        if st.sort_id != o.sort_id {
            st.sort_id = o.sort_id.clone();
            st.sort = None;
        }
        st
    }

    pub fn render_tracks(&mut self, tracks: &[Track], o: TableOpts, cx: &mut Context<Self>) -> AnyElement {
        self.render_tracks_shared(Arc::new(tracks.to_vec()), o, cx)
    }

    /// [`Self::render_tracks`] without a copy, for lists that can be huge.
    pub fn render_tracks_shared(&mut self, tracks: Arc<Vec<Track>>, o: TableOpts, cx: &mut Context<Self>) -> AnyElement {
        let t = ui::theme(cx);
        // Prewarm stream resolve for the first rows.
        let key: String = tracks.iter().take(8).map(|t| t.id.as_str()).collect::<Vec<_>>().join(",");
        let st = self.table_state(&o);
        let sort = st.sort;
        if st.prewarmed != key {
            st.prewarmed = key;
            if !self.off.offline {
                for tr in tracks.iter().take(8).filter(|t| !t.id.is_empty() && !is_local(&t.id)) {
                    self.send("prefetch", json!({ "id": tr.id }), cx);
                }
            }
        }
        let had = self.tables.get(&o.id).and_then(|s| s.sorted.as_ref());
        let ordered: Arc<Vec<Track>> = match (o.sortable, sort) {
            (true, Some(by)) if had.is_some_and(|(l, b, _)| Arc::ptr_eq(l, &tracks) && *b == by) => had.expect("sorted").2.clone(),
            (true, Some((k, dir))) => {
                let mut v: Vec<(usize, Option<String>, Track)> = tracks.iter().cloned().enumerate().map(|(i, t)| (i, sort_val(&t, k), t)).collect();
                v.sort_by(|a, b| match (&a.1, &b.1) {
                    (None, None) => a.0.cmp(&b.0),
                    (None, _) => std::cmp::Ordering::Greater,
                    (_, None) => std::cmp::Ordering::Less,
                    (Some(x), Some(y)) => {
                        let c = natural_cmp(x, y);
                        if c.is_eq() {
                            a.0.cmp(&b.0)
                        } else if dir < 0 {
                            c.reverse()
                        } else {
                            c
                        }
                    }
                });
                let out = Arc::new(v.into_iter().map(|x| x.2).collect::<Vec<_>>());
                // Worth keeping only if the caller keeps the list too.
                if Arc::strong_count(&tracks) > 1 {
                    if let Some(s) = self.tables.get_mut(&o.id) {
                        s.sorted = Some((tracks.clone(), (k, dir), out.clone()));
                    }
                }
                out
            }
            _ => tracks.clone(),
        };

        // Column widths (auto table layout: album 28% of the table).
        let tw = crate::pages::shelf::page_w();
        let album_w = if o.show_album { tw * 0.28 } else { 0. };

        // ---- header
        let th = |s: String| ui::spaced(s.to_uppercase(), 12., 16., 600., t.text_3, 0.04, cx);
        let mut head = div().flex().items_center().border_b_1().border_color(t.line);
        if o.numbered {
            head = head.child(div().w(px(36.)).flex_none().px(px(10.)).py(px(8.)).child(ui::spaced("#", 12., 16., 600., t.text_3, 0.04, cx)));
        }
        let arrow = |k: SortKey| match sort {
            Some((sk, d)) if sk == k => if d > 0 { " ▲" } else { " ▼" },
            _ => "",
        };
        let sort_btn = |id: &'static str, k: SortKey, label: String, cx: &mut Context<Self>| {
            let oid = o.id.clone();
            let tc = t.text;
            div()
                .id(id)
                .mr(px(14.))
                .cursor_pointer()
                .text_color(t.text_3)
                .hover(move |s| s.text_color(tc))
                .child(ui::spaced(format!("{}{}", label.to_uppercase(), arrow(k)), 12., 16., 600., t.text_3, 0.04, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let st = this.tables.entry(oid.clone()).or_default();
                    st.sort = match st.sort {
                        Some((sk, 1)) if sk == k => Some((k, -1)),
                        Some((sk, _)) if sk == k => None,
                        _ => Some((k, 1)),
                    };
                    cx.notify();
                }))
        };
        if o.sortable {
            head = head.child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .px(px(10.))
                    .py(px(8.))
                    .child(sort_btn("srt-t", SortKey::Title, tr("Title"), cx))
                    .child(sort_btn("srt-a", SortKey::Artist, tr("Artist"), cx)),
            );
            if o.show_album {
                head = head.child(div().w(px(album_w)).flex_none().px(px(10.)).py(px(8.)).child(sort_btn("srt-al", SortKey::Album, tr("Album"), cx)));
            }
            head = head.child(div().w(px(72.)).flex_none().px(px(10.)).py(px(8.)).child(sort_btn("srt-d", SortKey::Duration, tr("Time"), cx)));
        } else {
            head = head.child(div().flex_1().min_w_0().px(px(10.)).py(px(8.)).child(th(tr("Title"))));
            if o.show_album {
                head = head.child(div().w(px(album_w)).flex_none().px(px(10.)).py(px(8.)).child(th(tr("Album"))));
            }
            head = head.child(div().w(px(56.)).flex_none().py(px(8.)).child(div().h(px(16.))));
        }
        head = head.child(div().w(px(56.)).flex_none());

        // ---- visible range
        let n = ordered.len();
        let h = self.main_scroll.clone();
        let vp_h = f32::from(h.bounds().size.height).max(600.);
        let scroll_y = -f32::from(h.offset().y);
        let top = TOPS.with(|m| m.borrow().get(&o.id).copied()).unwrap_or(0.);
        let over = 800.;
        let first = (((scroll_y - over - top) / ROW_H).floor().max(0.) as usize).min(n);
        let last = ((((scroll_y + vp_h + over - top) / ROW_H).ceil().max(0.)) as usize).min(n).max(first.min(n));
        let last = if top == 0. && first == 0 { last.max(n.min(30)) } else { last };

        let id2 = o.id.clone();
        let h2 = h.clone();
        let me = cx.entity().downgrade();
        let watch = canvas(
            |_, _, _| {},
            move |b, _, _, cx| {
                let y = f32::from(b.origin.y - h2.bounds().origin.y - h2.offset().y);
                let old = TOPS.with(|m| m.borrow().get(&id2).copied());
                if old.map(|o| (o - y).abs() > 0.5).unwrap_or(true) {
                    TOPS.with(|m| m.borrow_mut().insert(id2.clone(), y));
                    let me = me.clone();
                    cx.defer(move |cx| {
                        let _ = me.update(cx, |_, cx| cx.notify());
                    });
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_0();

        let mut rows = div().relative().flex().flex_col().child(watch);
        if first > 0 {
            rows = rows.child(div().h(px(first as f32 * ROW_H)).flex_none());
        }
        for i in first..last {
            rows = rows.child(self.track_row(&ordered, i, &o, album_w, &t, cx));
        }
        if last < n {
            rows = rows.child(div().h(px((n - last) as f32 * ROW_H)).flex_none());
        }
        div().w_full().child(head).child(rows).into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn track_row(&mut self, all: &Arc<Vec<Track>>, i: usize, o: &TableOpts, album_w: f32, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let tr_ = &all[i];
        let cur = self.player.track.as_ref().map(|x| x.id == tr_.id).unwrap_or(false) && !tr_.id.is_empty();
        let gone = self.gone_offline(&tr_.id);
        // Its artist and album have no page.
        let local = is_local(&tr_.id);
        let row_id = SharedString::from(format!("{}-r{i}", o.id));
        let (hov, dim) = (t.bg_hover, t.accent_dim);
        let mut row = div()
            .id(row_id)
            .group("trow")
            .flex()
            .items_center()
            .h(px(ROW_H))
            .flex_none()
            .text_size(px(14.))
            .line_height(px(20.));
        row = if cur { row.bg(dim) } else { row.hover(move |s| s.bg(hov)) };
        if gone {
            row = row.opacity(0.38);
        }
        // play / context / prefetch
        {
            let (all2, play) = (all.clone(), o.on_play.clone());
            row = row.on_click(cx.listener(move |this, e: &gpui::ClickEvent, _, cx| {
                if e.click_count() >= 2 {
                    play(this, i, (*all2).clone(), cx);
                }
            }));
            let (tk, ctx) = (tr_.clone(), o.on_ctx.clone());
            row = row.on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| ctx(this, e.position, tk.clone(), i, cx)));
            let vid = tr_.id.clone();
            row = row.on_hover(cx.listener(move |this, on: &bool, _, cx| {
                if *on && !vid.is_empty() && !local && !this.off.offline {
                    this.send("prefetch", json!({ "id": vid }), cx);
                }
            }));
        }
        if o.numbered {
            let idx: AnyElement = if cur && self.player.playing {
                div().text_color(t.accent).child("●").into_any_element()
            } else {
                div().child((i + 1).to_string()).into_any_element()
            };
            row = row.child(div().w(px(36.)).flex_none().px(px(10.)).flex().justify_end().text_size(px(13.)).text_color(t.text_3).child(idx));
        }
        // title + artists
        let mut cell = div().flex().items_center().gap(px(12.)).min_w_0();
        if o.show_cover {
            let (all2, play) = (all.clone(), o.on_play.clone());
            let src = tr_.cover.clone().or_else(|| o.fallback_cover.clone());
            cell = cell.child(
                div()
                    .id(SharedString::from(format!("{}-cv{i}", o.id)))
                    .group("cov")
                    .relative()
                    .flex_none()
                    .size(px(40.))
                    .rounded(px(4.))
                    .overflow_hidden()
                    .bg(t.bg_elev)
                    .cursor_pointer()
                    .tooltip(ui::tooltip(tr("Play")))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        play(this, i, (*all2).clone(), cx)
                    }))
                    .child(ui::cover(CoverOpts { src: src.as_deref(), w: 40., h: 40., radius: 4., round: false, video_id: Some(&tr_.id) }, cx))
                    .child(play_ov(16., 4., "trow")),
            );
        }
        let mut artists = div().flex().flex_wrap().text_size(px(13.)).line_height(px(18.)).text_color(t.text_2);
        for (k, a) in tr_.artists.iter().enumerate() {
            if k > 0 {
                artists = artists.child(div().mr(px(3.5)).child(","));
            }
            let aid = tr_.artist_ids.get(k).cloned().unwrap_or_default();
            let tc = t.text;
            artists = artists.child(
                div()
                    .id(SharedString::from(format!("{}-ar{i}-{k}", o.id)))
                    .when(!local, |d| d.cursor_pointer().hover(move |s| s.text_color(tc).underline()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.go_artist(&aid, cx)
                    }))
                    .child(a.clone()),
            );
        }
        cell = cell.child(
            div()
                .min_w_0()
                .child(ui::one_line(div()).font_weight(ui::fw(600.)).text_color(t.text).child(tr_.title.clone()))
                .child(artists),
        );
        row = row.child(div().flex_1().min_w_0().px(px(10.)).py(px(6.)).child(cell));
        if o.show_album {
            let mut c = div().w(px(album_w)).flex_none().px(px(10.)).min_w_0().overflow_hidden();
            if let Some(al) = tr_.album.clone().filter(|s| !s.is_empty()) {
                let alid = tr_.album_id.clone();
                let tc = t.text;
                c = c.child(
                    ui::one_line(div())
                        .id(SharedString::from(format!("{}-al{i}", o.id)))
                        .text_size(px(13.))
                        .line_height(px(18.))
                        .text_color(t.text_2)
                        .when(!local, |d| d.cursor_pointer().hover(move |s| s.text_color(tc).underline()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(id) = alid.clone() {
                                this.go(View::Album { album_id: id }, cx)
                            }
                        }))
                        .child(al),
                );
            }
            row = row.child(c);
        }
        let dur_w = if o.sortable { 72. } else { 56. };
        let dtxt = tr_.duration.filter(|d| *d > 0).map(fmt_dur).unwrap_or_default();
        let mut dur = div().w(px(dur_w)).flex_none().px(px(10.)).flex().items_center().justify_end().text_color(t.text_3);
        if self.off.downloaded.contains(&tr_.id) {
            let ic = div().mr(px(8.)).text_color(t.accent).child(icon("Download04Icon", 13.)).id(SharedString::from(format!("{}-dl{i}", o.id))).tooltip(ui::tooltip(tr("Downloaded")));
            // tabular digits ~8.2px, colon ~3.8px at 14px
            let tw: f32 = dtxt.chars().map(|c| if c == ':' { 3.8 } else { 8.2 }).sum();
            if 13. + 8. + tw > dur_w - 20. {
                // the cell is too narrow, so the inline icon and the time
                // wrap onto two right-aligned lines, as in the webview
                dur = dur.flex_col().items_end().justify_center().child(div().h(px(20.)).flex().items_center().child(ic)).child(div().h(px(20.)).flex().items_center().child(dtxt));
            } else {
                dur = dur.child(ic).child(dtxt);
            }
        } else {
            dur = dur.child(dtxt);
        }
        row = row.child(dur);
        let (tk, more) = (tr_.clone(), o.on_more.clone().unwrap_or(o.on_ctx.clone()));
        let hb = t.bg_hover;
        let btn = div()
            .id(SharedString::from(format!("{}-m{i}", o.id)))
            .flex()
            .items_center()
            .justify_center()
            .size(px(36.))
            .rounded(px(10.))
            .text_color(t.text_2)
            .cursor_pointer()
            .hover(move |s| s.bg(hb))
            .tooltip(ui::tooltip(tr("More")))
            .on_click(cx.listener(move |this, e: &gpui::ClickEvent, _, cx| {
                cx.stop_propagation();
                more(this, e.position(), tk.clone(), i, cx)
            }))
            .child(icon("MoreHorizontalIcon", 18.));
        let mut acts = div().w(px(56.)).flex_none().px(px(10.)).flex().justify_end().child(btn);
        if !cur {
            acts = acts.opacity(0.).group_hover("trow", |s| s.opacity(1.));
        }
        row.child(acts).into_any_element()
    }
}

#[allow(dead_code)]
fn _assert_handle(_: ScrollHandle) {}
