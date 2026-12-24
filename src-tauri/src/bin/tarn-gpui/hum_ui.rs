//! "What song is this?": the dialog that listens while one hums, then shows
//! what it could be. The listening and finding is `tarn_lib::hum`.

use gpui::{canvas, div, point, prelude::*, px, AnyElement, Bounds, Context, Pixels, SharedString};
use serde_json::json;
use tarn_lib::hum::{Phase, Status};
use tarn_lib::models::Track;

use crate::app::Tarn;
use crate::dialogs::Dialog;
use crate::i18n::{tr, trf};
use crate::pages::stats::Listen;
use crate::theme::{hex, with_alpha, Theme};
use crate::ui::{self, BtnStyle};

#[derive(Default)]
pub struct HumUi {
    pub now: Status,
    /// Songs YouTube has for the words that were sung.
    online: Vec<Track>,
    known: usize,
    /// Music was playing: it goes on when this closes without a pick.
    resume: bool,
}

impl Tarn {
    /// Hand over the songs worth learning, now and then.
    pub fn hum_learn(&mut self, cx: &mut Context<Self>) {
        if !self.settings.hum_search {
            return;
        }
        let since = chrono::Local::now().timestamp() - 365 * 86400;
        self.call::<Vec<Listen>>("get_listens", json!({ "since": since }), cx, |this, r, _| {
            let mut songs = this.own_songs(&r.unwrap_or_default());
            songs.extend(tarn_lib::local_files::tracks().iter().cloned());
            tarn_lib::hum::learn(songs);
        });
    }

    pub fn open_hum(&mut self, cx: &mut Context<Self>) {
        self.close_menu(cx);
        self.dialog = Some(Dialog::Hum);
        self.hum.resume = self.player.playing;
        self.hum_start(cx);
    }

    fn hum_start(&mut self, cx: &mut Context<Self>) {
        // Nothing may sing along.
        if self.player.playing {
            self.send("pause", json!({}), cx);
        }
        self.hum.now = Status { phase: Phase::Listening, ..Default::default() };
        self.hum.online.clear();
        self.hum.known = tarn_lib::hum::known();
        tarn_lib::hum::start(self.settings.karaoke_mic_device.clone());
        cx.notify();
    }

    /// The dialog was closed, by a pick or not.
    pub fn hum_closed(&mut self, cx: &mut Context<Self>) {
        tarn_lib::hum::cancel();
        self.hum.now = Status::default();
        if std::mem::take(&mut self.hum.resume) {
            self.send("resume", json!({}), cx);
        }
    }

    pub fn on_hum(&mut self, s: Status, cx: &mut Context<Self>) {
        if !matches!(self.dialog, Some(Dialog::Hum)) {
            return;
        }
        let words = (s.phase == Phase::Done).then(|| s.words.clone()).flatten();
        self.hum.now = s;
        cx.notify();
        if let Some(q) = words {
            self.call::<Vec<Track>>("search_tracks", json!({ "query": q }), cx, |this, r, cx| {
                this.hum.online = r.unwrap_or_default().into_iter().filter(|t| !t.id.is_empty()).take(4).collect();
                cx.notify();
            });
        }
    }

    fn hum_play(&mut self, t: Track, at: Option<f32>, cx: &mut Context<Self>) {
        self.hum.resume = false;
        let id = t.id.clone();
        self.play_tracks(&[t], 0, None, cx);
        self.close_dialog(cx);
        // Where it was hummed, with a little before it.
        if let Some(at) = at.filter(|a| *a > 12.) {
            self.seek_when_playing(id, (at - 3.) as f64, cx);
        }
    }

    /// Jumps once the song just asked for has started.
    fn seek_when_playing(&mut self, id: String, secs: f64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            for _ in 0..40 {
                cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
                let done = this.update(cx, |this, cx| {
                    let p = &this.player;
                    if p.track.as_ref().is_some_and(|t| t.id == id) && p.playing && p.position > 0.05 {
                        this.send("seek", json!({ "seconds": secs }), cx);
                        return true;
                    }
                    false
                });
                if done.unwrap_or(true) {
                    return;
                }
            }
        })
        .detach();
    }

    pub fn render_hum(&mut self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let s = self.hum.now.clone();
        let body = match s.phase {
            Phase::Done => self.hum_found(&s, t, cx),
            _ => self.hum_listening(&s, t, cx),
        };
        self.dlg_box(400., 22., t, cx)
            .flex()
            .flex_col()
            .child(ui::txt(18., 24., 700., t.text).child(tr("What song is this?")))
            .child(body)
            .into_any_element()
    }

    fn hum_listening(&mut self, s: &Status, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let thinking = s.phase == Phase::Thinking;
        let ring = 76. + 44. * s.level;
        let ball = div()
            .flex()
            .items_center()
            .justify_center()
            .h(px(130.))
            .child(
                div()
                    .size(px(if thinking { 76. } else { ring }))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(with_alpha(t.accent, 0.18))
                    .child(
                        div()
                            .size(px(68.))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(t.accent)
                            .text_color(t.accent_fg)
                            .child(if thinking { ui::spinner(24., 3., t.accent_fg).into_any_element() } else { ui::icon("Mic01Icon", 28.).into_any_element() }),
                    ),
            );
        let text = if thinking {
            tr("Looking for it…")
        } else if s.secs < 1.5 || s.notes.iter().flatten().count() < 6 {
            tr("Hum it, whistle it or sing it, for about ten seconds")
        } else {
            tr("I hear you, go on…")
        };
        let (notes, col) = (s.notes.clone(), t.accent);
        div()
            .flex()
            .flex_col()
            .items_center()
            .mt(px(10.))
            .child(ball)
            .child(div().w_full().h(px(54.)).child(canvas(|_, _, _| {}, move |b, _, window, _| paint_notes(window, b, &notes, col)).size_full()))
            .child(ui::txt(13.5, 19., 550., t.text_2).mt(px(8.)).child(text))
            .child(ui::txt(12., 17., 450., t.text_3).mt(px(4.)).text_center().child(self.hum_known()))
            .child(
                div()
                    .flex()
                    .justify_center()
                    .gap(px(8.))
                    .mt(px(16.))
                    .child(ui::text_btn("hum-no", tr("Cancel"), BtnStyle::Ghost, false, t).on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx))))
                    .when(!thinking, |d| {
                        d.child(
                            ui::text_btn("hum-ok", tr("That's it"), BtnStyle::Primary, false, t)
                                .when(s.secs < 4., |d| d.opacity(0.4))
                                .on_click(cx.listener(|this, _, _, _| if this.hum.now.secs >= 4. { tarn_lib::hum::enough() })),
                        )
                    }),
            )
            .into_any_element()
    }

    fn hum_known(&self) -> String {
        match self.hum.known {
            0 => tr("Tarn learns the tunes of your songs as you listen. It knows none yet"),
            1 => tr("Tarn knows the tune of one song of yours so far"),
            n => trf("Tarn knows the tunes of {n} songs of yours", &[("n", &n.to_string())]),
        }
    }

    fn hum_found(&mut self, s: &Status, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut out = div().flex().flex_col().mt(px(12.));
        let head = |text: String| ui::txt(12., 17., 600., t.text_3).mt(px(8.)).mb(px(4.)).px(px(8.)).child(text);
        if let Some(e) = &s.error {
            out = out.child(ui::txt(13., 19., 500., hex(0xe5716a)).child(tr(e)));
        } else if s.found.is_empty() && self.hum.online.is_empty() && s.words.is_none() {
            out = out.child(ui::txt(13., 19., 500., t.text_2).child(tr("Nothing I know sounds like that"))).child(ui::txt(12., 17., 450., t.text_3).mt(px(4.)).child(self.hum_known()));
        }
        if let Some(w) = &s.words {
            out = out.child(head(trf("With the words “{words}”", &[("words", w)])));
            for (i, x) in self.hum.online.clone().into_iter().enumerate() {
                out = out.child(self.hum_row(("hum-w", i), x, None, false, t, cx));
            }
        }
        if !s.found.is_empty() {
            out = out.child(head(if s.sure { tr("This one, I think") } else { tr("Not sure, one of these?") }));
            for (i, f) in s.found.iter().enumerate() {
                if s.sure && i == 1 {
                    out = out.child(head(tr("Or maybe")));
                }
                out = out.child(self.hum_row(("hum-f", i), f.track.clone(), Some(f.at), s.sure && i == 0, t, cx));
            }
        }
        out.child(
            div()
                .flex()
                .justify_end()
                .gap(px(8.))
                .mt(px(16.))
                .child(ui::text_btn("hum-x", tr("Close"), BtnStyle::Ghost, false, t).on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx))))
                .child(ui::text_btn_ex("hum-again", Some("Mic01Icon"), tr("Once more"), BtnStyle::Primary, false, t).on_click(cx.listener(|this, _, _, cx| this.hum_start(cx)))),
        )
        .into_any_element()
    }

    fn hum_row(&self, id: (&'static str, usize), x: Track, at: Option<f32>, big: bool, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (h, song) = (t.bg_hover, x.clone());
        let art = if big { 56. } else { 38. };
        div()
            .id(id)
            .flex()
            .items_center()
            .gap(px(11.))
            .p(px(8.))
            .rounded(px(10.))
            .cursor_pointer()
            .when(big, |d| d.bg(with_alpha(t.accent, 0.1)))
            .hover(move |s| s.bg(h))
            .on_click(cx.listener(move |this, _, _, cx| this.hum_play(song.clone(), at, cx)))
            .child(ui::cover_box(x.cover.as_deref(), art, art, 6., cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(ui::one_line(ui::txt(if big { 15. } else { 13. }, 19., 650., t.text)).child(x.title.clone()))
                    .child(ui::one_line(ui::txt(12.5, 17., 450., t.text_2)).child(ui::artists_line(&x.artists))),
            )
            .children(at.filter(|a| *a > 12.).map(|a| {
                let when: SharedString = format!("{}:{:02}", a as u32 / 60, a as u32 % 60).into();
                ui::txt(12., 16., 550., t.text_3).flex_none().child(when)
            }))
            .into_any_element()
    }
}

/// The notes as they come, higher ones higher, sliding to the left.
fn paint_notes(window: &mut gpui::Window, b: Bounds<Pixels>, notes: &[Option<f32>], col: gpui::Hsla) {
    let n: Vec<f32> = notes.iter().flatten().copied().collect();
    if n.is_empty() {
        return;
    }
    let mut s = n.clone();
    s.sort_by(f32::total_cmp);
    let mid = s[s.len() / 2];
    let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
    let step = w / 90.;
    let from = 90 - notes.len().min(90);
    for (i, v) in notes.iter().enumerate() {
        let Some(v) = v else { continue };
        // An octave each way fits.
        let y = h / 2. - ((v - mid).clamp(-12., 12.) / 12.) * (h / 2. - 4.);
        let x = (from + i) as f32 * step;
        let age = 0.25 + 0.75 * (from + i) as f32 / 90.;
        let r = Bounds { origin: b.origin + point(px(x), px(y - 2.)), size: gpui::size(px(step + 0.6), px(4.)) };
        window.paint_quad(gpui::fill(r, with_alpha(col, age)).corner_radii(px(2.)));
    }
}
