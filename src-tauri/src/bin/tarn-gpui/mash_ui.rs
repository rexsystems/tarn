//! Mashup: pick the song that gives the voice and the one that gives the music;
//! `tarn_lib::mashup` does the rest. Opened from a song's menu or the palette.

use gpui::{div, prelude::*, px, relative, AnyElement, Context, ScrollHandle, Window};
use serde_json::json;
use tarn_lib::mashup::{Phase, Status};
use tarn_lib::models::Track;

use crate::app::{Tarn, ToastKind};
use crate::bridge::Bridge;
use crate::dialogs::{field, Dialog};
use crate::i18n::{tr, trf};
use crate::pages::stats::Listen;
use crate::theme::{hex, with_alpha, Theme};
use crate::ui::{self, BtnStyle};

#[derive(Default)]
pub struct MashUi {
    pub now: Status,
    /// It ended while the dialog was closed.
    unseen: bool,
    /// [voice, music]
    songs: [Option<Track>; 2],
    /// The half the next picked song goes to.
    slot: usize,
    /// What goes with the other song, with 0..=1 each.
    pairs: Vec<(f32, Track)>,
    looking: bool,
    /// Songs found for what was typed.
    found: Option<Vec<Track>>,
    query: String,
    gen: u64,
    scroll: ScrollHandle,
}

impl Tarn {
    pub fn can_mash(&self, t: &Track) -> bool {
        self.settings.mashups && self.voices.available && !t.is_episode && !tarn_lib::spotify::is_spotify(&t.id)
    }

    pub fn open_mash(&mut self, song: Track, cx: &mut Context<Self>) {
        self.close_menu(cx);
        self.dialog = Some(Dialog::Mash);
        cx.notify();
        // One at a time: the running one, or what came of it, is shown first.
        if self.mash.now.running() || std::mem::take(&mut self.mash.unseen) {
            return;
        }
        self.mash.now = Status::default();
        self.mash.songs = [Some(song), None];
        self.mash.slot = 1;
        self.dlg.focus = Some(self.dlg.mash.clone());
        self.mash_look(cx);
    }

    /// Empty the search and look for songs that fit the other half.
    fn mash_look(&mut self, cx: &mut Context<Self>) {
        self.dlg.mash.update(cx, |i, cx| i.set_value("", cx));
        let m = &mut self.mash;
        m.gen += 1;
        m.query.clear();
        m.found = None;
        m.pairs.clear();
        m.scroll.scroll_to_item(0);
        let (gen, slot) = (m.gen, m.slot);
        let Some(song) = m.songs[1 - slot].clone() else {
            m.looking = false;
            return;
        };
        m.looking = true;
        let since = chrono::Local::now().timestamp() - 365 * 86400;
        self.call::<Vec<Listen>>("get_listens", json!({ "since": since }), cx, move |this, r, cx| {
            let pool: Vec<Track> = this.own_songs(&r.unwrap_or_default());
            let bridge = cx.global::<Bridge>();
            let Some(be) = bridge.be.clone() else { return };
            let found = bridge.run(async move { be.mash_pairs(song, slot == 1, pool).await });
            cx.spawn(async move |this, cx| {
                let pairs = found.await.unwrap_or_default();
                let _ = this.update(cx, |this, cx| {
                    if this.mash.gen == gen {
                        (this.mash.pairs, this.mash.looking) = (pairs, false);
                        cx.notify();
                    }
                });
            })
            .detach();
        });
    }

    pub fn mash_typed(&mut self, q: String, cx: &mut Context<Self>) {
        cx.notify();
        if self.mash.query == q {
            return;
        }
        self.mash.query = q.clone();
        if q.is_empty() {
            self.mash.found = None;
            return;
        }
        self.after(250, cx, move |this, cx| {
            if this.mash.query != q {
                return;
            }
            this.call::<Vec<Track>>("search_tracks", json!({ "query": q }), cx, move |this, r, cx| {
                if this.mash.query == q {
                    // Files on this computer too, first.
                    let low = q.to_lowercase();
                    let fits = |t: &&Track| {
                        let text = format!("{} {}", t.title, t.artists.join(" ")).to_lowercase();
                        low.split_whitespace().all(|w| text.contains(w))
                    };
                    let files = tarn_lib::local_files::tracks();
                    let here = files.iter().filter(fits).take(4).cloned();
                    let list = here.chain(r.unwrap_or_default()).filter(|t| !t.id.is_empty() && this.can_mash(t));
                    this.mash.found = Some(list.take(14).collect());
                    this.mash.scroll.scroll_to_item(0);
                    cx.notify();
                }
            });
        });
    }

    fn mash_pick(&mut self, t: Track, cx: &mut Context<Self>) {
        self.mash.now = Status::default();
        let slot = self.mash.slot;
        if self.mash.songs[1 - slot].as_ref().is_some_and(|o| o.id == t.id) {
            return;
        }
        self.mash.songs[slot] = Some(t);
        cx.notify();
    }

    fn mash_slot(&mut self, slot: usize, cx: &mut Context<Self>) {
        if !self.mash.now.running() {
            self.mash.now = Status::default();
            let same = self.mash.slot == slot;
            self.mash.slot = slot;
            self.dlg.focus = Some(self.dlg.mash.clone());
            if !same {
                self.mash_look(cx);
            }
            cx.notify();
        }
    }

    fn mash_swap(&mut self, cx: &mut Context<Self>) {
        if !self.mash.now.running() {
            self.mash.now = Status::default();
            self.mash.songs.swap(0, 1);
            self.mash.slot = 1 - self.mash.slot;
            cx.notify();
        }
    }

    fn mash_go(&mut self, nth: usize, cx: &mut Context<Self>) {
        let [Some(v), Some(m)] = self.mash.songs.clone() else { return };
        if let Some(be) = &cx.global::<Bridge>().be {
            be.mash_start(v, m, nth);
        }
    }

    pub fn on_mash(&mut self, s: Status, cx: &mut Context<Self>) {
        let ended = self.mash.now.running() && !s.running();
        self.mash.now = s;
        cx.notify();
        if !ended {
            return;
        }
        let shown = matches!(self.dialog, Some(Dialog::Mash));
        if let Some(m) = self.mash.now.made.clone() {
            self.mash.unseen = !shown;
            let name = m.track.as_ref().map(|t| t.title.clone()).unwrap_or_default();
            self.ready(tr("The mashup is ready"), name, m.track, shown, cx);
        } else if let Some(e) = self.mash.now.error.clone() {
            self.mash.unseen = !shown;
            self.ready(tr("The mashup didn't work out"), tr(&e), None, true, cx);
            if !shown {
                self.toast(tr("The mashup didn't work out"), ToastKind::Error, 4000, cx);
            }
        }
    }

    /// Something was done with the mashup `id`: no need to show it again.
    pub fn mash_seen(&mut self, id: &str) {
        if self.mash.now.made.as_ref().and_then(|m| m.track.as_ref()).is_some_and(|t| t.id == id) {
            self.mash.unseen = false;
        }
    }

    pub fn render_mash(&mut self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let running = self.mash.now.running();
        if (running || self.mash.now.made.is_some()) && self.dlg.mash.read(cx).is_focused(window) {
            // The search box is gone: the keys go to the dialog.
            window.focus(&self.dlg.fh.clone(), cx);
        }
        let slots = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .mt(px(16.))
            .child(self.mash_half(0, t, cx))
            .child({
                let (h, c) = (t.bg_hover, t.text);
                div()
                    .id("mash-swap")
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(32.))
                    .rounded_full()
                    .text_color(t.text_2)
                    .when(running, |d| d.opacity(0.35))
                    .when(!running, |d| d.cursor_pointer().hover(move |s| s.bg(h).text_color(c)).on_click(cx.listener(|this, _, _, cx| this.mash_swap(cx))))
                    .tooltip(ui::tooltip(tr("Swap them")))
                    .child(ui::icon("ArrowLeftRightIcon", 17.))
            })
            .child(self.mash_half(1, t, cx));
        let body = if running {
            self.mash_running(t, cx)
        } else if self.mash.now.made.is_some() {
            self.mash_made(t, cx)
        } else {
            self.mash_picking(t, window, cx)
        };
        self.dlg_box(500., 22., t, cx)
            .flex()
            .flex_col()
            .child(ui::txt(18., 24., 700., t.text).child(tr("Mashup")))
            .child(ui::txt(13., 18., 450., t.text_2).mt(px(2.)).child(tr("The voice of one song over the music of another")))
            .child(slots)
            .child(body)
            .into_any_element()
    }

    fn mash_half(&mut self, i: usize, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let song = self.mash.songs[i].clone();
        let free = !self.mash.now.running();
        let on = free && self.mash.now.made.is_none() && self.mash.slot == i;
        let art = match &song {
            Some(s) => ui::cover_box(s.cover.as_deref(), 44., 44., 6., cx),
            None => div()
                .size(px(44.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .justify_center()
                .bg(t.bg_active)
                .text_color(t.text_3)
                .child(ui::icon(if i == 0 { "Mic01Icon" } else { "MusicNote01Icon" }, 19.))
                .into_any_element(),
        };
        let (title, by) = match &song {
            Some(s) => (s.title.clone(), ui::artists_line(&s.artists)),
            None => (tr("Pick a song"), String::new()),
        };
        let hover = t.bg_hover;
        div()
            .id(("mash-half", i))
            .flex_1()
            .min_w_0()
            .h(px(69.))
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(9.))
            .rounded(px(11.))
            .border_1()
            .border_color(if on { t.accent } else { t.line_2 })
            .when(on, |d| d.bg(with_alpha(t.accent, 0.08)))
            .when(free, |d| d.cursor_pointer().when(!on, |d| d.hover(move |s| s.bg(hover))).on_click(cx.listener(move |this, _, _, cx| this.mash_slot(i, cx))))
            .child(art)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(ui::txt(11., 15., 600., if on { t.accent } else { t.text_3 }).child(tr(if i == 0 { "Voice" } else { "Music" })))
                    .child(ui::one_line(ui::txt(13., 18., 600., if song.is_some() { t.text } else { t.text_2 })).child(title))
                    .when(!by.is_empty(), |d| d.child(ui::one_line(ui::txt(12., 16., 450., t.text_2)).child(by))),
            )
            .into_any_element()
    }

    fn mash_picking(&mut self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let f = self.dlg.mash.clone();
        let focused = f.read(cx).is_focused(window);
        let searching = !self.mash.query.is_empty();
        let rows: Vec<(Option<f32>, Track)> = match &self.mash.found {
            Some(v) if searching => v.iter().map(|t| (None, t.clone())).collect(),
            _ if searching => vec![],
            _ => self.mash.pairs.iter().map(|(k, t)| (Some(*k), t.clone())).collect(),
        };
        let busy = if searching { self.mash.found.is_none() } else { self.mash.looking };
        let head = match (searching, busy, rows.is_empty()) {
            (false, true, _) => tr("Looking for songs that fit…"),
            (false, false, false) => tr("They fit, from the songs you've played"),
            (false, false, true) => tr("Search for the other song. Those you've played that fit show up here"),
            (true, false, true) => tr("Nothing found"),
            _ => String::new(),
        };
        let picked: Vec<String> = self.mash.songs.iter().flatten().map(|t| t.id.clone()).collect();
        let mut list = div().id("mash-list").flex().flex_col().max_h(px(236.)).overflow_y_scroll().track_scroll(&self.mash.scroll);
        for (i, (fit, s)) in rows.into_iter().enumerate() {
            let on = picked.contains(&s.id);
            let (h, song) = (t.bg_hover, s.clone());
            list = list.child(
                div()
                    .id(("mash-row", i))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(10.))
                    .p(px(6.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .when(on, |d| d.bg(t.bg_active))
                    .hover(move |s| s.bg(h))
                    .on_click(cx.listener(move |this, _, _, cx| this.mash_pick(song.clone(), cx)))
                    .child(ui::cover_box(s.cover.as_deref(), 34., 34., 5., cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(ui::one_line(ui::txt(13., 17., 600., t.text)).child(s.title.clone()))
                            .child(ui::one_line(ui::txt(12., 16., 450., t.text_2)).child(ui::artists_line(&s.artists))),
                    )
                    .children(fit.map(|k| ui::txt(12., 16., 600., if k > 0.8 { t.accent } else { t.text_3 }).flex_none().child(format!("{:.0}%", k * 100.)))),
            );
        }
        let ready = self.mash.songs.iter().all(Option::is_some);
        let note = match &self.mash.now.error {
            Some(e) => (tr(e), hex(0xe5716a)),
            None if !self.voices.have_model => (tr("The first one downloads the voice model (67 MB)"), t.text_3),
            None => (String::new(), t.text_3),
        };
        div()
            .flex()
            .flex_col()
            .mt(px(14.))
            .child(field(&f, focused, 8., 11., t.bg_active, t.line_2, Some(t.accent), false))
            .when(!head.is_empty(), |d| d.child(ui::txt(12., 17., 500., t.text_3).mt(px(10.)).mb(px(4.)).px(px(6.)).child(head)))
            .child(list.when(searching, |d| d.mt(px(6.))))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .mt(px(14.))
                    .child(ui::txt(12., 16., 450., note.1).flex_1().min_w_0().child(note.0))
                    .child(ui::text_btn("mash-close", tr("Cancel"), BtnStyle::Ghost, false, t).on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx))))
                    .child(
                        ui::text_btn("mash-go", tr("Make it"), BtnStyle::Primary, false, t)
                            .when(!ready, |d| d.opacity(0.4))
                            .on_click(cx.listener(|this, _, _, cx| this.mash_go(0, cx))),
                    ),
            )
            .into_any_element()
    }

    fn mash_running(&mut self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.mash.now;
        let what = match s.phase {
            Phase::Model => tr("Downloading the voice model…"),
            Phase::Audio | Phase::Idle => tr("Getting the songs…"),
            Phase::Voices => tr("Taking the voices out of the music…"),
            Phase::Mix => tr("Putting them on the same beat…"),
        };
        let share = s.share.clamp(0., 1.);
        div()
            .flex()
            .flex_col()
            .mt(px(20.))
            .child(
                div()
                    .flex()
                    .child(ui::txt(13., 18., 550., t.text).flex_1().child(what))
                    .child(ui::txt(13., 18., 550., t.text_2).child(format!("{:.0}%", share * 100.))),
            )
            .child(
                div()
                    .mt(px(9.))
                    .h(px(5.))
                    .rounded_full()
                    .bg(t.bg_active)
                    .child(div().h_full().rounded_full().bg(t.accent).w(relative(share.max(0.02)))),
            )
            .child(ui::txt(12., 17., 450., t.text_3).mt(px(10.)).child(tr("It takes a few minutes. You can close this and listen on")))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .mt(px(14.))
                    .child(ui::text_btn("mash-stop", tr("Stop"), BtnStyle::Ghost, false, t).on_click(cx.listener(|_, _, _, _| tarn_lib::mashup::cancel())))
                    .child(ui::text_btn("mash-hide", tr("Close"), BtnStyle::Primary, false, t).on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx)))),
            )
            .into_any_element()
    }

    fn mash_made(&mut self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(m) = self.mash.now.made.clone() else { return div().into_any_element() };
        let mut how = vec![];
        let p = ((m.speed - 1.) * 100.).round() as i32;
        if p != 0 {
            how.push(trf(if p > 0 { "{n}% faster" } else { "{n}% slower" }, &[("n", &p.abs().to_string())]));
        }
        match m.shift {
            0 => {}
            1 => how.push(tr("a semitone higher")),
            -1 => how.push(tr("a semitone lower")),
            n => how.push(trf(if n > 0 { "{n} semitones higher" } else { "{n} semitones lower" }, &[("n", &n.abs().to_string())])),
        }
        let how = if how.is_empty() { tr("The voice fit as it was") } else { trf("The voice went {how}", &[("how", &how.join(", "))]) };
        let title = m.track.as_ref().map(|t| t.title.clone()).unwrap_or_else(|| tr("The mashup is saved"));
        let next = m.nth + 1;
        let dir = std::path::Path::new(&m.path).parent().map(|p| p.to_string_lossy().to_string());
        let mut btns = div().flex().flex_wrap().gap(px(8.)).mt(px(16.));
        if let Some(song) = m.track.clone() {
            btns = btns.child(ui::text_btn_ex("mash-play", Some("PlayIcon"), tr("Play"), BtnStyle::Primary, false, t).on_click(cx.listener(move |this, _, _, cx| {
                this.play_tracks(&[song.clone()], 0, None, cx);
                this.close_dialog(cx);
            })));
        }
        for (key, icon, label, next) in [("mash-next", "PlayListAddIcon", "Play next", true), ("mash-queue", "Queue02Icon", "Add to queue", false)] {
            let Some(song) = m.track.clone() else { break };
            btns = btns.child(ui::text_btn_ex(key, Some(icon), tr(label), BtnStyle::Ghost, false, t).on_click(cx.listener(move |this, _, _, cx| {
                this.close_dialog(cx);
                this.ready_queue(song.clone(), next, cx);
            })));
        }
        if m.ways > 1 {
            btns = btns.child(
                ui::text_btn("mash-again", tr("Try it another way"), BtnStyle::Ghost, false, t)
                    .tooltip(ui::tooltip(tr("The voice comes in at another place")))
                    .on_click(cx.listener(move |this, _, _, cx| this.mash_go(next, cx))),
            );
        }
        btns = btns.child(
            ui::text_btn("mash-dir", tr("Open the folder"), BtnStyle::Ghost, false, t)
                .on_click(cx.listener(move |this, _, _, cx| this.call::<serde_json::Value>("export_reveal", json!({ "dir": dir }), cx, |_, _, _| {}))),
        );
        div()
            .flex()
            .flex_col()
            .mt(px(18.))
            .child(ui::clamp2(ui::txt(15., 21., 650., t.text)).child(title))
            .child(ui::txt(13., 18., 450., t.text_2).mt(px(3.)).child(how))
            .child(btns)
            .into_any_element()
    }
}
