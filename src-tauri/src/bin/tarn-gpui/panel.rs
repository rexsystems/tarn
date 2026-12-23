//! The side panel (App.svelte `aside.panel`: queue, lyrics, related) and
//! QueueList.svelte, which the fullscreen player reuses.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{canvas, div, prelude::*, px, AnyElement, Bounds, Context, Div, Entity, Hsla, MouseButton, MouseMoveEvent, MouseUpEvent, Pixels, ScrollHandle, SharedString, Window};
use serde_json::json;
use tarn_lib::local_files::{self, is_local};
use tarn_lib::models::{Lyrics, Related, Track};

use crate::app::{Tarn, View};
use crate::i18n::{tr, trf};
use crate::input::{InputEvent, TextInput};
use crate::pages::shelf::Act;
use crate::theme::{mix, rgba8, Theme};
use crate::ui::{self, fw, icon, Btn, CoverOpts, IconBtn};

/// Queue rows kept in the tree at once; more are added while scrolling.
pub const PAGE: usize = 40;
const MAX_HITS: usize = 100;
/// sideReveal / `.main` margin transition.
const REVEAL_MS: f32 = 320.;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum QVariant {
    Panel,
    Np,
}

pub struct QDrag {
    pub from: usize,
    pub over: usize,
    pub y: f32,
    pub variant: QVariant,
}

pub struct PanelUi {
    pub qsearch: Entity<TextInput>,
    pub scroll: ScrollHandle,
    pub hover: bool,
    /// Extra already-played rows revealed above the current one.
    pub back: usize,
    pub limit: usize,
    pub np_limit: usize,
    pub drag: Option<QDrag>,
    /// (queue index, top, height) of every row painted this frame.
    pub rows: Rc<RefCell<Vec<(usize, f32, f32)>>>,
    /// Optimistic order while a move is in flight.
    pub local: Option<Vec<Track>>,
    pub local_seq: u64,
    /// The tab shown last (kept while the panel animates out).
    pub last_view: Option<&'static str>,
    pub vis: bool,
    pub vis_t0: Option<Instant>,
    pub inited: bool,
    // ---- lyrics clock / follow ----
    pub ly_pos: f64,
    pub ly_t: Instant,
    /// Clock error (s) being eased in after `ly_t` instead of jumping to it.
    pub ly_slew: f64,
    pub ly_key: Option<(bool, usize)>,
    pub ly_focus: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub ly_center: bool,
    pub ly_fresh: bool,
    pub ly_anim: Option<LyAnim>,
}

/// Lyrics timing derived from the smooth clock (App.svelte lyGaps etc).
#[derive(Clone, Default)]
pub struct LyState {
    pub active: Option<usize>,
    pub gaps: Vec<Option<(f64, f64)>>,
    pub gap_now: Option<usize>,
    pub gap_p: f64,
    pub progress: f64,
}

/// People sing ~12 letters/s; don't stretch the fill across long pauses.
fn sung_ms(text: &str) -> f64 {
    (text.chars().count() as f64 * 85.).max(900.)
}

/// 0..1 through a line whose words have their own times.
fn sung_share(words: &[(u32, u32)], ms: f64) -> Option<f64> {
    let total = words.last()?.1.max(1) as f64;
    let k = words.partition_point(|w| w.0 as f64 <= ms);
    if k == 0 {
        return Some(0.);
    }
    let (t0, n0) = words[k - 1];
    let Some(&(t1, n1)) = words.get(k) else { return Some(1.) };
    let p = (ms - t0 as f64) / (t1 - t0).max(1) as f64;
    Some((n0 as f64 + (n1 as f64 - n0 as f64) * p) / total)
}

#[cfg(test)]
#[test]
fn letters_follow_the_words() {
    // Two words of five letters with a pause between them.
    let w = [(1000, 0), (1500, 5), (3000, 5), (3500, 10)];
    let at = |ms| sung_share(&w, ms).unwrap();
    assert_eq!((at(500.), at(1000.), at(1250.), at(2000.), at(3250.), at(9000.)), (0., 0., 0.25, 0.5, 0.75, 1.));
    assert_eq!(sung_share(&[], 5.), None);
}

pub fn ly_state(l: Option<&Lyrics>, ms: f64, dots: bool) -> LyState {
    let mut s = LyState::default();
    let Some(l) = l.filter(|l| l.synced) else { return s };
    for (i, ln) in l.lines.iter().enumerate() {
        if ln.start_ms.is_some_and(|st| st as f64 <= ms) {
            s.active = Some(i);
        }
    }
    let mut prev_end = 0.;
    for (i, ln) in l.lines.iter().enumerate() {
        let Some(st) = ln.start_ms.map(|v| v as f64) else {
            s.gaps.push(None);
            continue;
        };
        let gap_start = if i == 0 { 0. } else { prev_end + 400. };
        let min = if i == 0 { 5000. } else { 4500. };
        s.gaps.push((st - gap_start >= min).then_some((gap_start, st)));
        prev_end = ln.words.last().map(|w| w.0 as f64).unwrap_or(st + sung_ms(&ln.text));
    }
    if dots {
        s.gap_now = s.gaps.iter().position(|g| g.is_some_and(|(a, b)| ms >= a && ms < b));
    }
    if let Some(g) = s.gap_now.and_then(|i| s.gaps[i]) {
        s.gap_p = (ms - g.0) / (g.1 - g.0);
    }
    if let Some(a) = s.active {
        let ln = &l.lines[a];
        let start = ln.start_ms.unwrap_or(0) as f64;
        let next = l.lines[a + 1..].iter().find_map(|n| n.start_ms).map(|v| v as f64).unwrap_or(f64::INFINITY);
        let dur = (next - start).min(sung_ms(&ln.text));
        s.progress = if let Some(p) = sung_share(&ln.words, ms) {
            p
        } else if !dur.is_finite() || dur <= 0. { 1. } else { ((ms - start) / dur).clamp(0., 1.) };
    }
    s
}

fn cubic_out(p: f32) -> f32 {
    1. - (1. - p).powi(3)
}

impl Tarn {
    pub fn init_panel(cx: &mut Context<Self>) -> PanelUi {
        let qsearch = cx.new(|cx| {
            let mut i = TextInput::new(tr("Search in queue"), cx);
            i.font_size = 13.;
            i.line_height = 20.;
            i
        });
        cx.subscribe(&qsearch, |this: &mut Self, _, ev: &InputEvent, cx| {
            match ev {
                InputEvent::Changed(_) => {
                    this.pnl.scroll.set_offset(gpui::point(px(0.), px(0.)));
                    cx.notify();
                }
                // WebKit clears a search field on Escape.
                InputEvent::Escape => {
                    this.pnl.qsearch.update(cx, |i, cx| i.set_value("", cx));
                    cx.notify();
                }
                _ => {}
            }
        })
        .detach();
        PanelUi {
            qsearch,
            scroll: ScrollHandle::new(),
            hover: false,
            back: 0,
            limit: PAGE,
            np_limit: PAGE,
            drag: None,
            rows: Rc::new(RefCell::new(vec![])),
            local: None,
            local_seq: 0,
            last_view: None,
            vis: false,
            vis_t0: None,
            inited: false,
            ly_pos: 0.,
            ly_t: Instant::now(),
            ly_slew: 0.,
            ly_key: None,
            ly_focus: Rc::new(Cell::new(None)),
            ly_center: false,
            ly_fresh: true,
            ly_anim: None,
        }
    }

    // ---- lyrics clock --------------------------------------------------------------

    /// The backend position ticks coarsely (5 Hz, in audio-buffer steps); run a
    /// local clock between ticks and ease each tick's error in over `LY_SLEW` so the
    /// lyrics never jump a few ms on a tick (that read as a stutter in the fill).
    pub fn ly_clock(&mut self, pos: f64, playing: bool) {
        let now = Instant::now();
        let est = if self.player.playing { self.ly_at(now) } else { self.pnl.ly_pos };
        let err = pos - est;
        if !playing || err.abs() > 0.35 {
            self.pnl.ly_pos = pos;
            self.pnl.ly_slew = 0.;
        } else {
            self.pnl.ly_pos = est;
            self.pnl.ly_slew = err;
        }
        self.pnl.ly_t = now;
    }

    /// The local clock (s) at `now` while playing.
    fn ly_at(&self, now: Instant) -> f64 {
        let el = now.saturating_duration_since(self.pnl.ly_t).as_secs_f64();
        self.pnl.ly_pos + el + self.pnl.ly_slew * (el / LY_SLEW).min(1.)
    }

    pub fn ly_ms(&self) -> f64 {
        if self.player.playing {
            self.ly_at(Instant::now()) * 1000.
        } else {
            self.pnl.ly_pos * 1000.
        }
    }

    pub fn ly_now(&self) -> LyState {
        ly_state(self.lyrics.as_ref(), self.ly_ms(), self.settings.lyrics_dots)
    }

    // ---- tabs -------------------------------------------------------------------------

    /// Side-panel tabs: switch to a tab (does not toggle closed).
    pub fn show_panel(&mut self, tab: &'static str, cx: &mut Context<Self>) {
        if tab == "lyrics" && self.lyrics_dis() {
            return;
        }
        if self.expanded {
            self.open_panel(tab, cx);
            return;
        }
        self.apply_side_panel(tab);
        crate::store::save_side_panel(Some(tab));
        self.panel_track_changed(cx);
        cx.notify();
    }

    fn queue_tracks(&self) -> &[Track] {
        self.pnl.local.as_deref().unwrap_or(&self.player.queue)
    }

    /// The queue's "More" menu: save as playlist, clear what's ahead.
    fn queue_more(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        let mut entries = vec![crate::menus::MenuEntry::new(tr("Save as playlist"), |this, _, cx| this.save_queue_prompt(cx)).icon("PlayListAddIcon")];
        if self.player.queue.len().saturating_sub(self.player.index) > 1 {
            entries.push(crate::menus::MenuEntry::new(tr("Clear"), |this, _, cx| this.send("queue_clear_upcoming", json!({}), cx)).icon("Delete02Icon").danger());
        }
        self.open_menu(x, y, entries, cx);
    }

    pub fn save_queue_prompt(&mut self, cx: &mut Context<Self>) {
        let mut seen = std::collections::HashSet::new();
        // Local files cannot be in a YouTube playlist.
        let ids: Vec<String> = self.player.queue.iter().map(|t| t.id.clone()).filter(|id| !id.is_empty() && !is_local(id) && seen.insert(id.clone())).collect();
        if ids.is_empty() {
            if !self.player.queue.is_empty() {
                self.info(tr(local_files::YT_ONLY), 2200, cx);
            }
            return;
        }
        if self.need_account("playlist", cx) {
            return;
        }
        self.open_prompt(tr("Playlist name"), "Queue".into(), move |this, title, cx| this.save_queue_as(title, ids.clone(), cx), cx);
    }

    fn save_queue_as(&mut self, title: String, ids: Vec<String>, cx: &mut Context<Self>) {
        let n = ids.len().to_string();
        self.toast(trf("Saving {n} songs…", &[("n", &n)]), crate::app::ToastKind::Info, 2000, cx);
        self.call::<String>("playlist_create", json!({ "title": title }), cx, move |this, r, cx| match r {
            Ok(pid) => this.save_queue_step(pid, title.clone(), ids.clone(), 0, cx),
            Err(e) => this.fail(&e, "Couldn't save the queue", cx),
        });
    }

    pub fn save_queue_step(&mut self, pid: String, title: String, ids: Vec<String>, i: usize, cx: &mut Context<Self>) {
        if i >= ids.len() {
            let n = ids.len().to_string();
            self.toast(trf("Saved “{title}” ({n} songs)", &[("title", &title), ("n", &n)]), crate::app::ToastKind::Info, 2800, cx);
            self.load_library(None, Some(0), cx);
            return;
        }
        let vid = ids[i].clone();
        self.call::<serde_json::Value>("playlist_add", json!({ "playlistId": pid, "videoId": vid }), cx, move |this, r, cx| match r {
            Ok(_) => this.save_queue_step(pid.clone(), title.clone(), ids.clone(), i + 1, cx),
            Err(e) => this.fail(&e, "Couldn't create this playlist", cx),
        });
    }

    fn queue_move(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        let mut next = self.queue_tracks().to_vec();
        if from >= next.len() || to >= next.len() {
            return;
        }
        let m = next.remove(from);
        next.insert(to, m);
        self.pnl.local = Some(next);
        self.pnl.local_seq += 1;
        let seq = self.pnl.local_seq;
        self.call::<serde_json::Value>("queue_move", json!({ "from": from, "to": to }), cx, move |this, _, cx| {
            // The next state tick carries the real order; drop the override.
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(250)).await;
                this.update(cx, |this, cx| {
                    if this.pnl.local_seq == seq && this.pnl.drag.is_none() {
                        this.pnl.local = None;
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
            let _ = this;
        });
        cx.notify();
    }

    // ---- drag to reorder ---------------------------------------------------------------

    fn slot_at(&self, y: f32, end: usize) -> usize {
        for (i, top, h) in self.pnl.rows.borrow().iter() {
            if y < top + h / 2. {
                return *i;
            }
        }
        end
    }

    fn drag_move(&mut self, y: f32, cx: &mut Context<Self>) {
        let Some(d) = self.pnl.drag.as_mut() else { return };
        d.y = y;
        cx.notify();
    }

    fn drag_end(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.pnl.drag.take() else { return };
        let to = if d.over > d.from { d.over - 1 } else { d.over };
        if to != d.from {
            self.queue_move(d.from, to, cx);
        }
        cx.notify();
    }

    /// Each frame of a drag: scroll near the edges, then find the drop slot.
    fn drag_tick(&mut self, first: usize, end: usize, scroller: &ScrollHandle, window: &mut Window) {
        let Some(y) = self.pnl.drag.as_ref().map(|d| d.y) else { return };
        let r = scroller.bounds();
        let (top, bottom) = (f32::from(r.top()), f32::from(r.bottom()));
        let edge = 44.;
        let mut off = scroller.offset();
        let max = f32::from(scroller.max_offset().y);
        if y < top + edge {
            off.y = (off.y + px(((top + edge - y) / 4.).ceil())).min(px(0.));
        } else if y > bottom - edge {
            off.y = (off.y - px(((y - (bottom - edge)) / 4.).ceil())).max(px(-max));
        }
        scroller.set_offset(off);
        let over = self.slot_at(y, end).max(first);
        if let Some(d) = self.pnl.drag.as_mut() {
            d.over = over;
        }
        window.request_animation_frame();
    }

    // ---- QueueList.svelte ---------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    pub fn queue_list(&mut self, variant: QVariant, scroller: ScrollHandle, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let np = variant == QVariant::Np;
        let tracks: Vec<Track> = self.queue_tracks().to_vec();
        let index = self.player.index;
        let q = if np { String::new() } else { self.pnl.qsearch.read(cx).value().to_string() };
        let searching = !np && !q.trim().is_empty();
        let first = if np { (index / 10 * 10).saturating_sub(10) } else { index.saturating_sub(3 + self.pnl.back) };
        let limit = if np { self.pnl.np_limit } else { self.pnl.limit };
        let end = tracks.len().min(first + limit);
        let rows: Vec<(usize, Track)> = if searching {
            let toks = crate::filter::tokens(&q);
            tracks.iter().enumerate().filter(|(_, t)| crate::filter::matches(&crate::filter::track_hay(t), &toks)).take(MAX_HITS).map(|(i, t)| (i, t.clone())).collect()
        } else {
            tracks.iter().enumerate().skip(first).take(end.saturating_sub(first)).map(|(i, t)| (i, t.clone())).collect()
        };

        // More rows once the list is scrolled near its end (IntersectionObserver).
        if !searching && end < tracks.len() {
            let left = f32::from(scroller.max_offset().y) + f32::from(scroller.offset().y);
            if left < 400. && f32::from(scroller.bounds().size.height) > 0. {
                if np {
                    self.pnl.np_limit += PAGE;
                } else {
                    self.pnl.limit += PAGE;
                }
                cx.notify();
            }
        }

        let dragging = self.pnl.drag.as_ref().is_some_and(|d| d.variant == variant);
        if dragging {
            self.drag_tick(first, end, &scroller, window);
        }
        let drag = self.pnl.drag.as_ref().filter(|d| d.variant == variant).map(|d| (d.from, d.over));
        self.pnl.rows.borrow_mut().clear();

        // colours
        let lt = rgba8(245, 243, 240, 1.);
        let (tn_c, ta_c, dur_c, rm_c, grip_c) = if np {
            (lt, rgba8(245, 243, 240, 0.55), rgba8(245, 243, 240, 0.55), rgba8(245, 243, 240, 0.55), rgba8(245, 243, 240, 0.45))
        } else {
            (t.text, t.text_3, t.text_3, t.text_2, t.text_3)
        };
        let hov = if np { rgba8(245, 243, 240, 0.08) } else { t.bg_hover };
        let accent = t.accent_a(1.);

        let mut list = div().relative().w_full().flex().flex_col();
        if searching && rows.is_empty() {
            list = list.child(ui::txt(13., 20., 400., t.text_3).py(px(14.)).px(px(4.)).child(format!("No songs match “{q}”")));
        }
        if first > 0 && !np && !searching {
            let (c3, c1) = (t.text_3, t.text);
            list = list.child(
                div()
                    .id("q-earlier")
                    .w_full()
                    .py(px(8.))
                    .px(px(4.))
                    .mb(px(2.))
                    .text_size(px(12.))
                    .line_height(px(20.))
                    .text_color(c3)
                    .cursor_pointer()
                    .hover(move |s| s.text_color(c1))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.pnl.back += PAGE;
                        cx.notify();
                    }))
                    .child(format!("Show earlier ({first})")),
            );
        }
        let rows_rc = self.pnl.rows.clone();
        for (i, tr_) in rows {
            let now = i == index;
            let played = i < index;
            let gone = self.gone_offline(&tr_.id);
            let lifted = drag.is_some_and(|(f, _)| f == i);
            let drop_before = drag.is_some_and(|(f, o)| o == i && f != i && f + 1 != i);
            let downloaded = self.off.downloaded.contains(&tr_.id);
            let group: SharedString = format!("qr{}", if np { "n" } else { "p" }).into();
            let tn = ui::one_line(ui::txt(13., 18., if now { 650. } else { 550. }, tn_c)).child(tr_.title.clone());
            let ta_col = if now { if np { ta_c } else { t.text_2 } } else { ta_c };
            let ta = ui::one_line(ui::txt(12., 16., 400., ta_col)).child(ui::artists_line(&tr_.artists));
            let cover_r = if np { 12. } else { 6. };
            let mut cov = div().flex_none().rounded(px(cover_r)).child(ui::cover(
                CoverOpts { src: tr_.cover.as_deref(), w: 40., h: 40., radius: cover_r, round: false, video_id: Some(&tr_.id) },
                cx,
            ));
            if np {
                cov = cov.shadow(vec![ui::shadow(0., 3., 10., rgba8(0, 0, 0, 0.4))]);
            }
            let g2 = group.clone();
            let grip = div()
                .id(SharedString::from(format!("qg{i}")))
                .absolute()
                .left(px(5.))
                .top_0()
                .bottom_0()
                .flex()
                .items_center()
                .child(
                    div()
                        .id(SharedString::from(format!("qgi{i}")))
                        .w(px(14.))
                        .h(px(36.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .text_color(grip_c)
                        .cursor_grab()
                        .when(!dragging, |d| d.opacity(0.).group_hover(g2.clone(), |s| s.opacity(1.)))
                        .hover({
                            let c = if np { grip_c } else { t.text };
                            move |s| s.text_color(c)
                        })
                        .when(!dragging, |d| d.tooltip(ui::tooltip(tr("Drag to reorder"))))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                if this.pnl.qsearch.read(cx).value().trim().is_empty() || variant == QVariant::Np {
                                    this.pnl.drag = Some(QDrag { from: i, over: i, y: f32::from(e.position.y), variant });
                                    cx.notify();
                                }
                            }),
                        )
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(icon("DragDropVerticalIcon", 16.)),
                );
            let mut row = div()
                .id(SharedString::from(format!("qr{}-{i}-{}", if np { "n" } else { "p" }, tr_.id)))
                .group(group.clone())
                .relative()
                .flex()
                .items_center()
                .gap(px(12.))
                .min_h(px(52.))
                .w_full()
                .when(np, |d| d.pt(px(7.)).pb(px(7.)).pr(px(12.)))
                .when(!np, |d| d.pt(px(5.)).pb(px(5.)).pr(px(6.)))
                .pl(px(22.))
                .rounded(px(if np { 18. } else { 8. }))
                .child(grip)
                .child(cov)
                .child(div().flex_1().min_w_0().child(tn).child(ta));
            if !now {
                row = row.hover(move |s| s.bg(hov));
            }
            if played {
                row = row.opacity(0.48);
            }
            if gone {
                row = row.opacity(0.38);
            }
            if lifted {
                row = row.opacity(0.45);
            }
            if downloaded {
                let dc = if np { rgba8(245, 243, 240, 0.55) } else { t.text_3 };
                row = row.child(div().id(SharedString::from(format!("qdl{i}"))).flex_none().text_color(dc).opacity(0.8).tooltip(ui::tooltip(tr("Downloaded"))).child(icon("Download04Icon", 13.)));
            }
            if now {
                let c = if np { rgba8(245, 243, 240, 0.8) } else { t.text_2 };
                row = row.child(div().flex_none().child(ui::spaced(tr("Playing"), 11., 20., 550., c, 0.02, cx)));
            } else {
                if let Some(d) = tr_.duration.filter(|d| *d > 0) {
                    row = row.child(ui::txt(12., 20., 400., dur_c).flex_none().group_hover(group.clone(), |s| s.invisible()).child(ui::fmt_time(d as f64)));
                }
                let (ha, hc) = if np { (rgba8(255, 255, 255, 0.12), gpui::white()) } else { (t.bg_active, t.text) };
                row = row.child(
                    div()
                        .id(SharedString::from(format!("qrm{i}")))
                        .flex_none()
                        .size(px(28.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(rm_c)
                        .cursor_pointer()
                        .opacity(0.)
                        .group_hover(group.clone(), |s| s.opacity(1.))
                        .hover(move |s| s.bg(ha).text_color(hc))
                        .tooltip(ui::tooltip(tr("Remove from queue")))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.send("queue_remove", json!({ "index": i }), cx);
                        }))
                        .child(icon("Cancel01Icon", 16.)),
                );
            }
            if drop_before {
                row = row.child(div().absolute().left(px(8.)).right(px(8.)).top(px(-1.)).h(px(2.)).rounded(px(2.)).bg(accent));
            }
            let rc = rows_rc.clone();
            let tr2 = tr_.clone();
            let vid = tr_.id.clone();
            row = row
                .child(
                    canvas(
                        move |b, _, _| rc.borrow_mut().push((i, f32::from(b.top()), f32::from(b.size.height))),
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let q = this.player.queue.clone();
                    this.play_tracks(&q, i, None, cx);
                }))
                .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| this.context_track(e.position, tr2.clone(), cx)))
                .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                    if *on && !vid.is_empty() {
                        this.send("prefetch", json!({ "id": vid }), cx);
                    }
                }));
            list = list.child(row);
        }
        if !searching {
            if let Some((f, o)) = drag {
                if end == tracks.len() && o >= tracks.len() && f + 1 != tracks.len() {
                    list = list.child(div().mx(px(8.)).h(px(2.)).rounded(px(2.)).bg(accent));
                }
            }
        }
        if dragging {
            // Pointer capture: follow the pointer anywhere in the window.
            let ent = cx.entity().downgrade();
            list = list.child(
                canvas(
                    |_, _, _| {},
                    move |_, _, window, _| {
                        let e1 = ent.clone();
                        window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                            if phase == gpui::DispatchPhase::Bubble {
                                if let Some(s) = e1.upgrade() {
                                    s.update(cx, |s, cx| s.drag_move(f32::from(e.position.y), cx));
                                }
                            }
                        });
                        let e2 = ent.clone();
                        window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                            if phase == gpui::DispatchPhase::Bubble && e.button == MouseButton::Left {
                                if let Some(s) = e2.upgrade() {
                                    s.update(cx, |s, cx| s.drag_end(cx));
                                }
                            }
                        });
                    },
                )
                .absolute()
                .size_0(),
            );
        }
        let mut out = div().w_full();
        if !np && self.player.queue.len() > 8 {
            let f = self.pnl.qsearch.read(cx).is_focused(window);
            let has_q = !self.pnl.qsearch.read(cx).value().is_empty();
            let bc = if f { mix(t.text, gpui::transparent_black(), 0.28) } else { t.line };
            out = out.child(
                div()
                    .w_full()
                    .mb(px(10.))
                    .py(px(9.))
                    .px(px(12.))
                    .rounded(px(10.))
                    .bg(t.bg_elev)
                    .border_1()
                    .border_color(bc)
                    .flex()
                    .items_center()
                    .child(div().flex_1().min_w_0().child(self.pnl.qsearch.clone()))
                    .when(has_q, |d| {
                        d.child(
                            div()
                                .id("qsearch-clear")
                                .flex_none()
                                .ml(px(4.))
                                .cursor_default()
                                .text_color(rgba8(189, 188, 185, 1.))
                                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.pnl.qsearch.update(cx, |i, cx| i.set_value("", cx));
                                    cx.notify();
                                }))
                                .child(gpui::svg().path("svg/search-clear").w(px(14.)).h(px(10.)).text_color(rgba8(189, 188, 185, 1.))),
                        )
                    }),
            );
        }
        out.child(list).into_any_element()
    }

    // ---- the panel ----------------------------------------------------------------------

    /// Wraps the main scroller: `.main.with-panel` margin and the panel itself.
    pub fn with_side_panel(&mut self, main: gpui::Stateful<gpui::Div>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let want = self.side_panel_on() && !self.np_layer && self.side_panel_view().is_some();
        if !self.pnl.inited {
            self.pnl.inited = true;
            self.pnl.vis = want;
        } else if want != self.pnl.vis {
            self.pnl.vis = want;
            self.pnl.vis_t0 = Some(Instant::now());
        }
        let p = match self.pnl.vis_t0 {
            Some(t0) => (t0.elapsed().as_secs_f32() * 1000. / REVEAL_MS).min(1.),
            None => 1.,
        };
        if p >= 1. {
            self.pnl.vis_t0 = None;
        } else {
            window.request_animation_frame();
        }
        let e = cubic_out(p);
        let k = if self.pnl.vis { e } else { 1. - e };
        if let Some(v) = self.side_panel_view() {
            if self.pnl.last_view != Some(v) {
                if self.pnl.last_view == Some("queue") {
                    self.pnl.back = 0;
                    self.pnl.limit = PAGE;
                    self.pnl.qsearch.update(cx, |i, cx| i.set_value("", cx));
                }
                self.pnl.ly_fresh = true;
                self.pnl.ly_anim = None;
                self.pnl.last_view = Some(v);
            }
        }
        let floating = ui::theme(cx).floating;
        let w = if floating { 340. } else { 360. };
        let margin = if floating { w + 18. } else { w };
        let mut wrap = div().relative().flex().flex_1().min_h_0().min_w_0().child(main.mr(px(margin * k)));
        if k > 0. {
            if let Some(panel) = self.render_side_panel(w, window, cx) {
                wrap = wrap.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .right_0()
                        .w(px(w))
                        .opacity(k)
                        .child(div().relative().left(px((1. - k) * 20.)).size_full().child(panel)),
                );
            }
        }
        wrap.into_any_element()
    }

    fn render_side_panel(&mut self, w: f32, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let view = self.side_panel_view().or(self.pnl.last_view)?;
        let t = ui::theme(cx);
        let floating = t.floating;
        let tab = |id: &'static str, label: String, on: bool, disabled: bool, t: &Theme| {
            let (c3, c1, acc) = (t.text_3, t.text, t.accent);
            div()
                .id(SharedString::from(format!("ptab-{id}")))
                .relative()
                .flex_none()
                .h(px(36.))
                .px(px(12.))
                .flex()
                .items_center()
                .text_size(px(13.))
                .font_weight(fw(if on { 650. } else { 550. }))
                .text_color(if on { c1 } else { c3 })
                .when(!disabled, |d| d.cursor_pointer().hover(move |s| s.text_color(c1)))
                .when(disabled, |d| d.opacity(0.35))
                .child(label)
                .when(on, |d| d.child(div().absolute().left(px(10.)).right(px(10.)).bottom(px(-1.)).h(px(2.)).rounded_t(px(2.)).bg(acc)))
        };
        let lyr_dis = self.lyrics_dis();
        let head = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .pt(px(10.))
            .pr(px(8.))
            .pl(px(14.))
            .min_h(px(44.))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .border_b_1()
                    .border_color(t.line)
                    .child(tab("queue", tr("Queue"), view == "queue", false, &t).on_click(cx.listener(|this, _, _, cx| this.show_panel("queue", cx))))
                    .child(tab("lyrics", tr("Lyrics"), view == "lyrics", lyr_dis, &t).on_click(cx.listener(|this, _, _, cx| this.show_panel("lyrics", cx))))
                    .child(tab("related", tr("Related"), view == "related", false, &t).on_click(cx.listener(|this, _, _, cx| this.show_panel("related", cx)))),
            )
            .child(
                IconBtn::new("panel-close", "Cancel01Icon", 22.)
                    .btn(Btn::Lg)
                    .render(&t)
                    .tooltip(ui::tooltip(tr("Close")))
                    .on_click(cx.listener(|this, _, _, cx| this.close_panels(cx))),
            );
        let body: AnyElement = match view {
            "queue" => self.panel_queue(&t, window, cx),
            "lyrics" => self.panel_lyrics(&t, window, cx),
            _ => self.panel_related(&t, cx),
        };
        let scroll = div()
            .id("panel-b")
            .size_full()
            .overflow_y_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&self.pnl.scroll)
            .pt(px(12.))
            .px(px(12.))
            .pb(px(20.))
            .child(body);
        let body_wrap = div()
            .id("panel-bw")
            .relative()
            .flex_1()
            .min_h_0()
            .on_hover(cx.listener(|this, on: &bool, _, cx| {
                this.pnl.hover = *on;
                cx.notify();
            }))
            .child(scroll)
            .child(crate::scrollbar::Scrollbar::new("panel-sb", self.pnl.scroll.clone()).reveal(self.pnl.hover).render(&t));
        let mut aside = div()
            .id("side-panel")
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .occlude()
            .w(px(w))
            .child(head)
            .child(body_wrap);
        if floating {
            aside = aside.border_1().border_color(if t.glass > 0 { t.glass_edge() } else { t.line }).rounded(px(16.)).bg(if t.glass > 0 { t.glass_surface(t.bg_side, false) } else { mix(t.bg_elev, gpui::transparent_black(), 0.88) }).shadow(vec![ui::shadow(0., 12., 40., rgba8(0, 0, 0, 0.32))]);
        } else {
            aside = aside.bg(t.glass_surface(t.bg_side, false)).border_l_1().border_color(if t.glass > 0 { t.glass_edge() } else { t.line });
        }
        Some(aside.into_any_element())
    }

    fn panel_queue(&mut self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let mut col = div().w_full();
        if !self.player.queue.is_empty() {
            let n = self.player.queue.len().saturating_sub(self.player.index + 1).to_string();
            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .pb(px(10.))
                    .px(px(2.))
                    .child(div().flex_1().min_w_0().overflow_hidden().child(ui::spaced(trf("{n} up next", &[("n", &n)]), 12., 20., 550., t.text_3, 0.01, cx)))
                    .child(
                        IconBtn::new("q-more", "MoreHorizontalIcon", 18.)
                            .render(t)
                            .tooltip(ui::tooltip(tr("More")))
                            .child(ui::anchor("q-more"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some((x, _y, w, h)) = ui::anchor_rect("q-more") {
                                    this.queue_more((x + w - 220.).max(8.), _y + h + 6., cx);
                                }
                            })),
                    ),
            );
        }
        let sc = self.pnl.scroll.clone();
        col.child(self.queue_list(QVariant::Panel, sc, t, window, cx)).into_any_element()
    }

    fn panel_related(&mut self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(r) = self.related.clone() else {
            let mut sk = div().w_full();
            for _ in 0..8 {
                sk = sk.child(crate::pages::skeleton::track(t.is_light()));
            }
            return sk.into_any_element();
        };
        if r.tracks.is_empty() && r.versions.is_empty() && r.artists.is_empty() && r.albums.is_empty() && r.playlists.is_empty() {
            return ui::txt(14., 20., 400., t.text_3).py(px(24.)).child(tr("Nothing related for this track")).into_any_element();
        }
        let title = |s: String, t: &Theme, cx: &mut Context<Self>| div().mt(px(16.)).mx(px(8.)).mb(px(8.)).child(ui::spaced(s, 16., 28., 650., t.text, -0.02, cx));
        let mut col = div().w_full().flex().flex_col();
        let track_rows = |key: &str, list: &[Track], col: gpui::Div, this: &mut Self, cx: &mut Context<Self>| {
            let mut col = col;
            for (i, tk) in list.iter().enumerate() {
                let (all, tk2) = (list.to_vec(), tk.clone());
                let hov = t.bg_hover;
                col = col.child(
                    div()
                        .id(SharedString::from(format!("{key}{i}")))
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .min_h(px(52.))
                        .py(px(6.))
                        .px(px(8.))
                        .rounded(px(10.))
                        .w_full()
                        .cursor_pointer()
                        .hover(move |s| s.bg(hov))
                        .on_click(cx.listener(move |this, _, _, cx| this.play_tracks(&all, i, None, cx)))
                        .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| this.context_track(e.position, tk2.clone(), cx)))
                        .child(ui::cover(CoverOpts { src: tk.cover.as_deref(), w: 40., h: 40., radius: 6., round: false, video_id: None }, cx))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(ui::one_line(ui::txt(13., 18., 550., t.text)).child(tk.title.clone()))
                                .child(ui::one_line(ui::txt(12., 16., 400., t.text_3)).child(ui::artists_line(&tk.artists))),
                        ),
                );
            }
            let _ = this;
            col
        };
        col = track_rows("rel-t", &r.tracks, col, self, cx);
        if !r.versions.is_empty() {
            col = col.child(title(tr("Other versions"), t, cx));
            col = track_rows("rel-v", &r.versions, col, self, cx);
        }
        if !r.artists.is_empty() {
            col = col.child(title(tr("Artists"), t, cx));
            let mut cards = vec![];
            for (i, a) in r.artists.iter().enumerate() {
                let art = ui::cover(CoverOpts { src: a.cover.as_deref(), w: 132., h: 132., radius: 66., round: true, video_id: None }, cx);
                let id = a.id.clone();
                let open: Act = Rc::new(move |this, cx| this.go(View::Artist { artist_id: id.clone() }, cx));
                let target = crate::app::CollTarget { kind: "artist".into(), id: a.id.clone(), title: a.name.clone(), cover: a.cover.clone(), subtitle: None };
                cards.push(self.open_card(format!("rel-a{i}"), true, art, a.name.clone(), open, target, t, cx).into_any_element());
            }
            col = col.child(self.plain_row("rel-artists", cards));
        }
        if !r.albums.is_empty() {
            col = col.child(title(tr("Albums"), t, cx));
            let mut cards = vec![];
            for (i, a) in r.albums.iter().enumerate() {
                let art = ui::cover(CoverOpts { src: a.cover.as_deref(), w: 152., h: 152., radius: 8., round: false, video_id: None }, cx);
                let (id1, c1, id2) = (a.id.clone(), a.cover.clone(), a.id.clone());
                let play: Act = Rc::new(move |this, cx| this.play_album_id(&id1, c1.clone(), cx));
                let open: Act = Rc::new(move |this, cx| this.go(View::Album { album_id: id2.clone() }, cx));
                let target = crate::app::CollTarget { kind: "album".into(), id: a.id.clone(), title: a.name.clone(), cover: a.cover.clone(), subtitle: a.subtitle.clone() };
                let card = self.plain_card(format!("rel-al{i}"), false, art, a.name.clone(), Some(a.subtitle.clone().unwrap_or_default()), play, open, t, cx);
                cards.push(card.on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| this.ctx_coll(e.position, target.clone(), cx))).into_any_element());
            }
            col = col.child(self.plain_row("rel-albums", cards));
        }
        if !r.playlists.is_empty() {
            col = col.child(title(tr("Playlists"), t, cx));
            let mut cards = vec![];
            for (i, p) in r.playlists.iter().enumerate() {
                let art = ui::playlist_cover(&p.id, &p.name, p.cover.as_deref(), &p.covers, 152., 8., cx);
                let (id1, c1, id2) = (p.id.clone(), p.cover.clone().or_else(|| p.covers.first().cloned()), p.id.clone());
                let play: Act = Rc::new(move |this, cx| this.play_playlist_id(&id1, c1.clone(), cx));
                let open: Act = Rc::new(move |this, cx| this.go(View::Playlist { playlist_id: id2.clone() }, cx));
                let target = crate::app::CollTarget { kind: "playlist".into(), id: p.id.clone(), title: p.name.clone(), cover: p.cover.clone(), subtitle: None };
                let card = self.plain_card(format!("rel-p{i}"), false, art, p.name.clone(), Some(p.subtitle.clone().unwrap_or_default()), play, open, t, cx);
                cards.push(card.on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| this.ctx_coll(e.position, target.clone(), cx))).into_any_element());
            }
            col = col.child(self.plain_row("rel-playlists", cards));
        }
        col.into_any_element()
    }

    // ---- lyrics -------------------------------------------------------------------------

    fn panel_lyrics(&mut self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let scale = (self.settings.lyrics_size / 100.) as f32;
        let mut col = div().w_full().pt(px(12.)).px(px(16.)).pb(px(32.));
        let wh = self.whisper_block(crate::wgen::Look::panel(t), cx);
        let Some(l) = self.lyrics.clone().filter(|l| !l.lines.is_empty()) else {
            return match wh {
                Some(b) => col.child(div().pt(px(24.)).child(b)),
                None => col.child(div().py(px(24.))),
            }
            .into_any_element();
        };
        let (wh_top, wh_end) = if l.generated.is_some() { (None, wh) } else { (wh, None) };
        self.ly_tr_tick(cx);
        let st = self.ly_now();
        if l.synced && self.player.playing {
            window.request_animation_frame();
        }
        // Keep the active line (or the gap dots) centred.
        let key = if let Some(g) = st.gap_now { Some((true, g)) } else { st.active.map(|a| (false, a)) };
        if self.pnl.ly_fresh {
            // Opening the tab doesn't jump; only a new line does.
            self.pnl.ly_fresh = false;
            self.pnl.ly_key = key;
        } else if key.is_some() && key != self.pnl.ly_key && l.synced {
            self.pnl.ly_key = key;
            self.pnl.ly_center = true;
            self.pnl.ly_focus.set(None);
        }
        self.ly_follow(window);

        if !l.synced {
            col = col.child(ui::txt(13., 18., 500., t.text_3).mb(px(16.)).child(tr("Lyrics for this aren't synced yet")));
        }
        if let Some(b) = wh_top {
            col = col.child(div().mb(px(20.)).child(b));
        }
        col = col.child(
            div()
                .flex()
                .justify_end()
                .gap(px(2.))
                .mb(px(4.))
                .children((self.settings.karaoke_show && !self.spotify_song()).then(|| {
                    IconBtn::new("ly-sing", "Mic01Icon", 18.)
                        .on(self.settings.karaoke)
                        .render(t)
                        .tooltip(ui::tooltip(tr("Karaoke: turn the voice down")))
                        .on_click(cx.listener(|this, _, _, cx| {
                            let on = !this.settings.karaoke;
                            this.set_karaoke(on, cx)
                        }))
                }))
                .children(l.synced.then(|| {
                    IconBtn::new("ly-desk", "SubtitleIcon", 18.)
                        .on(crate::deskly::is_open())
                        .render(t)
                        .tooltip(ui::tooltip(tr("Lyrics on the desktop")))
                        .on_click(|_, _, cx| cx.defer(crate::deskly::toggle))
                }))
                .child(
                    IconBtn::new("ly-card", "Image01Icon", 18.)
                        .render(t)
                        .tooltip(ui::tooltip(tr("Share lyrics as picture")))
                        .on_click(cx.listener(|this, _, _, cx| this.open_lyric_card(None, cx))),
                ),
        );
        let focus = self.pnl.ly_focus.clone();
        for (i, ln) in l.lines.iter().enumerate() {
            if self.settings.lyrics_dots && st.gaps.get(i).copied().flatten().is_some() {
                let on = st.gap_now == Some(i);
                let mut g = gap_dots(on, if on { st.gap_p } else { 0. }, t.text);
                if on {
                    let f = focus.clone();
                    g = g.child(canvas(move |b, _, _| f.set(Some(b)), |_, _, _, _| {}).absolute().inset_0());
                }
                col = col.child(g);
            }
            let on = st.active == Some(i) && st.gap_now.is_none();
            let stat = !l.synced || ln.start_ms.is_none();
            let (size, weight, color) = if on { (20. * scale, 650., t.text) } else { (18. * scale, 500., t.text_3) };
            let lh = 32. * scale;
            let mut line = div()
                .id(SharedString::from(format!("ly{i}")))
                .relative()
                .w_full()
                .mb(px(2.))
                .text_size(px(size))
                .font_family(ui::fam(size))
                .line_height(px(lh))
                .font_weight(fw(weight))
                .text_color(color)
                .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| this.lyric_menu(e.position, i, cx)));
            if !stat {
                let s = ln.start_ms.unwrap_or(0) as f64 / 1000.;
                line = line.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                    this.commit_seek(s, cx);
                    this.ly_clock(s, this.player.playing);
                }));
            }
            if on && self.settings.lyrics_karaoke {
                line = line.child(karaoke(&ln.text, st.progress, size, lh, weight, t, self.settings.lyrics_glow));
            } else if !ln.text.is_empty() {
                line = line.child(ln.text.clone());
            }
            let c = if on { t.text_2 } else { t.text_3 };
            line = line.children(sub_lines(self.ly_sub(i), 14. * scale, c));
            if on {
                let f = focus.clone();
                line = line.child(canvas(move |b, _, _| f.set(Some(b)), |_, _, _, _| {}).absolute().inset_0());
            }
            col = col.child(line);
        }
        if let Some(src) = l.source.clone() {
            col = col.child(ui::txt(12., 16., 400., t.text_3).mt(px(24.)).child(src));
        }
        if let Some(b) = wh_end {
            col = col.child(div().mt(px(16.)).child(b));
        }
        col.into_any_element()
    }

    /// Right click on a lyric line.
    pub fn lyric_menu(&mut self, at: gpui::Point<gpui::Pixels>, i: usize, cx: &mut Context<Self>) {
        let mut out = vec![crate::menus::MenuEntry::new(tr("Share as picture"), move |this, _, cx| this.open_lyric_card(Some(i), cx)).icon("Image01Icon")];
        if let Some(text) = self.lyrics.as_ref().and_then(|l| l.lines.get(i)).map(|l| l.text.clone()).filter(|t| !t.trim().is_empty()) {
            out.push(crate::menus::MenuEntry::new(tr("Copy line"), move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()))).icon("Copy01Icon"));
        }
        self.open_menu(f32::from(at.x), f32::from(at.y), out, cx);
    }

    /// `scrollIntoView({ block: 'center', behavior: 'smooth' })` on the focus line.
    fn ly_follow(&mut self, window: &mut Window) {
        let sc = self.pnl.scroll.clone();
        if self.pnl.ly_center {
            if let Some(b) = self.pnl.ly_focus.get() {
                self.pnl.ly_center = false;
                let vb = sc.bounds();
                let off = -f32::from(sc.offset().y);
                let max = f32::from(sc.max_offset().y);
                let y = f32::from(b.top()) - f32::from(vb.top()) + off;
                let to = (y - f32::from(vb.size.height) / 2. + f32::from(b.size.height) / 2.).clamp(0., max);
                let dist = (to - off).abs();
                if dist >= 1. {
                    self.pnl.ly_anim = Some(LyAnim::start(off, to));
                }
            } else {
                window.request_animation_frame();
            }
        }
        if let Some(a) = self.pnl.ly_anim.as_ref() {
            let (y, done) = a.now(window.scale_factor());
            sc.set_offset(gpui::point(px(0.), px(-y)));
            if done {
                self.pnl.ly_anim = None;
            } else {
                window.request_animation_frame();
            }
        }
    }
}

/// `.ly-tr`: how a line reads, then its translation, under the line itself.
pub fn sub_lines(s: crate::lytr::Sub, size: f32, color: Hsla) -> Option<Div> {
    if s == Default::default() {
        return None;
    }
    let row = |text: String, a: f32| ui::txt(size, (size * 1.4).round(), 500., Hsla { a: color.a * a, ..color }).child(text);
    Some(div().w_full().pb(px(size * 0.45)).children(s.roman.map(|r| row(r, 0.75))).children(s.text.map(|x| row(x, 1.))))
}

/// `.ly-gap`: three dots that fill while an instrumental gap runs.
pub fn gap_dots(on: bool, gp: f64, c: Hsla) -> gpui::Div {
    let mut row = div().relative().flex().items_center().gap(px(10.)).h(px(34.)).pl(px(6.));
    let breathe = if on {
        let ph = (crate::ui::epoch_secs() % 2.4) / 2.4;
        1. + 0.12 * (0.5 - 0.5 * (ph * std::f64::consts::TAU).cos()) as f32
    } else {
        0.6
    };
    for k in 0..3 {
        let a = 0.25 + ((gp * 3. - k as f64).clamp(0., 1.) as f32) * 0.75;
        let d = 12. * breathe;
        row = row.child(div().size(px(d)).rounded_full().bg(c).opacity(a));
    }
    row.opacity(if on { 1. } else { 0. })
}

/// One karaoke letter. `c` is its fill (0..1). The glow is a soft halo the size of the
/// glyph (like CSS `text-shadow`), not a box the height of the line, and `pop` scales
/// the letter about its centre without moving its neighbours (like `transform: scale()`).
#[allow(clippy::too_many_arguments)]
pub fn kchar(ch: char, c: f32, col: Hsla, size: f32, lh: f32, lift: f32, glow: Option<(f32, Hsla)>, pop: f32, under: Option<Hsla>) -> Div {
    let s = ch.to_string();
    let mut el = div().relative().flex_none().top(px((1. - c) * lift));
    if let Some(u) = under {
        // A text-shadow whose blur is 0 is a sharp copy of the letter under it; it
        // shows through a see-through letter (the unsung part of the Now playing line).
        el = el.child(div().absolute().top_0().left_0().text_color(u).child(s.clone()));
    }
    if let Some((r, gc)) = glow {
        if r > 0.5 {
            // text-shadow blur r is a gaussian of sigma r/2 around the strokes; a
            // rounded blob over the glyph's ink with the same blur reads the same.
            let gh = size * 0.62;
            el = el.child(
                div()
                    .absolute()
                    .left(px(size * 0.06))
                    .right(px(size * 0.06))
                    .top(px((lh - gh) / 2. + size * 0.04))
                    .h(px(gh))
                    .rounded(px(gh / 2.))
                    .shadow(vec![ui::shadow(0., 0., r * 0.8, gc)]),
            );
        }
    }
    if pop > 1.001 {
        // the layout copy keeps the width; the visible letter is drawn scaled on top
        el = el.child(div().invisible().child(s.clone())).child(
            div()
                .absolute()
                .left(px(-size))
                .right(px(-size))
                .top(px(-(lh * (pop - 1.)) / 2.))
                .flex()
                .justify_center()
                .text_size(px(crate::np::qsize(size * pop)))
                .line_height(px(lh * pop))
                .text_color(col)
                .child(s),
        );
    } else {
        el = el.text_color(col).child(s);
    }
    el
}

/// The karaoke letter fill: each letter's colour (and lift) follows the line progress.
pub fn karaoke(text: &str, p: f64, size: f32, lh: f32, weight: f32, t: &Theme, glow: bool) -> AnyElement {
    let text = text.trim();
    let words: Vec<Vec<char>> = text.split_whitespace().map(|w| w.chars().collect()).collect();
    let n = (words.iter().map(|w| w.len() + 1).sum::<usize>()).saturating_sub(1).max(1) as f64;
    let mut wrap = div().flex().flex_wrap().w_full();
    let mut off = 0usize;
    for (wi, w) in words.iter().enumerate() {
        let mut word = div().flex().flex_none();
        for (ci, ch) in w.iter().enumerate() {
            let i = (off + ci) as f64;
            let c = ((p * (n + 5.) - i) / 5.).clamp(0., 1.) as f32;
            let col = mix(t.text, t.text_3, c);
            // text-shadow: 0 0 calc(c*(1-c)*56px) rgba(accent, 0.9)
            let g = glow.then(|| (c * (1. - c) * 56., t.accent_a(0.9 * GLOW_INK)));
            word = word.child(kchar(*ch, c, col, size, lh, 2., g, 1., None));
        }
        if wi + 1 < words.len() {
            word = word.child(div().child("\u{a0}"));
        }
        off += w.len() + 1;
        wrap = wrap.child(word);
    }
    let _ = weight;
    wrap.into_any_element()
}

/// How much of a glyph's box its strokes cover: a blurred blob carries this share of
/// the colour that a blurred text outline would.
pub const GLOW_INK: f32 = 0.6;

/// The lyrics follow scroll (App.svelte `easeScroll`: quartic ease-out, 450–900 ms).
pub struct LyAnim {
    from: f32,
    to: f32,
    t0: Instant,
    dur: f32,
}

impl LyAnim {
    pub fn start(off: f32, to: f32) -> Self {
        let dist = (to - off).abs();
        Self { from: off, to, t0: Instant::now(), dur: (450. + dist * 0.5).min(900.) }
    }

    /// The scroll offset now, on whole device pixels so the letters (which GPUI
    /// draws on whole pixels) and their glow move together; and whether it's done.
    pub fn now(&self, scale: f32) -> (f32, bool) {
        let k = (self.t0.elapsed().as_secs_f32() * 1000. / self.dur).min(1.);
        let y = self.from + (self.to - self.from) * (1. - (1. - k).powi(4));
        let s = scale.max(1.);
        ((y * s).round() / s, k >= 1.)
    }
}

/// Seconds over which a clock correction is eased in (see `ly_clock`).
const LY_SLEW: f64 = 0.5;

pub fn _assert(_: Related) {}
