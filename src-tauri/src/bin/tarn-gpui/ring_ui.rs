//! Ringtone: pick a piece of a song on its waveform, hear it, save it, and take
//! it to the phone with a QR code. The code box is shared with clips.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{canvas, div, point, prelude::*, px, AnyElement, Bounds, Context, MouseButton, Pixels};
use serde_json::json;
use tarn_lib::models::Track;
use tarn_lib::send::{Offer, Page};
use tarn_lib::snip::{Song, RING_MAX, RING_MIN};

use crate::app::Tarn;
use crate::bridge::Bridge;
use crate::dialogs::Dialog;
use crate::i18n::{tr, trf};
use crate::theme::{hex, with_alpha, Theme};
use crate::ui::{self, BtnStyle};

const BARS: usize = 150;
/// Length offered first: what a call lasts before voicemail.
const FIRST: f64 = 25.0;

#[derive(Clone, Copy, PartialEq)]
enum Grab {
    Start,
    End,
    /// The whole piece, held this far from its start.
    All(f64),
}

#[derive(Default)]
pub struct RingUi {
    track: Option<Track>,
    song: Option<Arc<Song>>,
    wave: Vec<f32>,
    from: f64,
    to: f64,
    /// Hard cuts instead of fades.
    hard: bool,
    error: Option<String>,
    saved: Option<PathBuf>,
    offer: Option<Offer>,
    /// The preview that plays, and whether music was paused for it.
    preview: Option<u64>,
    resume: bool,
    grab: Option<Grab>,
    area: Bounds<Pixels>,
    busy: bool,
    gen: u64,
}

fn clock(s: f64) -> String {
    let t = (s * 10.0).round() as u64;
    format!("{}:{:02}.{}", t / 600, t / 10 % 60, t % 10)
}

/// The piece after one end or all of it was moved to `at`.
fn moved(g: Grab, at: f64, from: f64, to: f64, len: f64) -> (f64, f64) {
    match g {
        Grab::Start => (at.clamp((to - RING_MAX).max(0.0), to - RING_MIN), to),
        Grab::End => (from, at.clamp(from + RING_MIN, (from + RING_MAX).min(len))),
        Grab::All(off) => {
            let l = to - from;
            let a = (at - off).clamp(0.0, (len - l).max(0.0));
            (a, a + l)
        }
    }
}

impl Tarn {
    pub fn can_ring(&self, t: &Track) -> bool {
        self.settings.ringtones && !t.is_episode && !tarn_lib::spotify::is_spotify(&t.id)
    }

    pub fn open_ring(&mut self, t: Track, cx: &mut Context<Self>) {
        self.close_menu(cx);
        let gen = self.ring.gen + 1;
        self.ring = RingUi { track: Some(t.clone()), gen, ..Default::default() };
        self.dialog = Some(Dialog::Ring);
        cx.notify();
        let bridge = cx.global::<Bridge>();
        let Some(be) = bridge.be.clone() else { return };
        let got = bridge.run(async move { be.snip_open(t).await });
        cx.spawn(async move |this, cx| {
            let r = got.await;
            let _ = this.update(cx, |this, cx| {
                if this.ring.gen != gen {
                    return;
                }
                match r {
                    Some(Ok(s)) => {
                        this.ring.wave = s.wave(BARS);
                        this.ring.from = s.best_start(FIRST);
                        this.ring.to = (this.ring.from + FIRST).min(s.secs());
                        this.ring.song = Some(s);
                    }
                    Some(Err(e)) => this.ring.error = Some(e),
                    None => this.ring.error = Some("Couldn't get the song's audio".into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The dialog closed: nothing of it goes on playing or being offered.
    pub fn ring_closed(&mut self, cx: &mut Context<Self>) {
        self.ring_hush(cx);
        tarn_lib::send::stop();
        self.ring = RingUi { gen: self.ring.gen + 1, ..Default::default() };
    }

    fn ring_hush(&mut self, cx: &mut Context<Self>) {
        if self.ring.preview.take().is_some() {
            tarn_lib::over::stop();
        }
        if std::mem::take(&mut self.ring.resume) {
            self.send("resume", json!({}), cx);
        }
    }

    fn ring_play(&mut self, cx: &mut Context<Self>) {
        if self.ring.preview.is_some() {
            self.ring_hush(cx);
            cx.notify();
            return;
        }
        let Some(s) = self.ring.song.clone() else { return };
        if self.player.playing {
            self.ring.resume = true;
            self.send("pause", json!({}), cx);
        }
        let (fi, fo) = if self.ring.hard { (0.004, 0.02) } else { (0.25, 1.5) };
        let pcm = Arc::new(s.cut(self.ring.from, self.ring.to, fi, fo));
        let id = tarn_lib::over::play(tarn_lib::over::Sound { rate: s.rate, pcm, music: 0.0, with_music: false });
        self.ring.preview = Some(id);
        cx.notify();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_millis(50)).await;
            let go = this.update(cx, |this, cx| {
                cx.notify();
                if this.ring.preview != Some(id) {
                    return false;
                }
                if tarn_lib::over::playing().is_none_or(|p| p.0 != id) {
                    this.ring_hush(cx);
                    return false;
                }
                true
            });
            if !go.unwrap_or(false) {
                return;
            }
        })
        .detach();
    }

    fn ring_move(&mut self, g: Grab, at: f64, cx: &mut Context<Self>) {
        let Some(len) = self.ring.song.as_ref().map(|s| s.secs()) else { return };
        let (a, b) = moved(g, at, self.ring.from, self.ring.to, len);
        if (a, b) != (self.ring.from, self.ring.to) {
            (self.ring.from, self.ring.to) = (a, b);
            self.ring_hush(cx);
            self.ring_unsave();
            cx.notify();
        }
    }

    /// It changed: what was saved is another one.
    fn ring_unsave(&mut self) {
        if self.ring.saved.take().is_some() {
            self.ring.offer = None;
            tarn_lib::send::stop();
        }
    }

    fn ring_at(&self, x: Pixels) -> f64 {
        let k = f32::from(x - self.ring.area.origin.x) / f32::from(self.ring.area.size.width).max(1.);
        k.clamp(0., 1.) as f64 * self.ring.song.as_ref().map_or(0., |s| s.secs())
    }

    fn ring_down(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let at = self.ring_at(x);
        let near = 7. / f32::from(self.ring.area.size.width).max(1.) as f64 * self.ring.song.as_ref().map_or(0., |s| s.secs());
        let (a, b) = (self.ring.from, self.ring.to);
        let g = if (at - a).abs() < near {
            Grab::Start
        } else if (at - b).abs() < near {
            Grab::End
        } else if at > a && at < b {
            Grab::All(at - a)
        } else {
            Grab::All((b - a) / 2.)
        };
        self.ring.grab = Some(g);
        self.ring_move(g, at, cx);
    }

    fn ring_save(&mut self, cx: &mut Context<Self>) {
        let (Some(s), Some(t)) = (self.ring.song.clone(), self.ring.track.clone()) else { return };
        if self.ring.busy {
            return;
        }
        self.ring_hush(cx);
        self.ring.busy = true;
        cx.notify();
        let (from, to, fades, gen) = (self.ring.from, self.ring.to, !self.ring.hard, self.ring.gen);
        let page = Page {
            title: t.title.clone(),
            save: tr("Save the ringtone"),
            hint: tr("iPhone (iOS 26 or newer): open it in Files, tap Share, then Use as Ringtone. Android: Settings, Sound, Ringtone."),
        };
        let bridge = cx.global::<Bridge>();
        let Some(be) = bridge.be.clone() else { return };
        let got = bridge.run(async move { be.save_ringtone(s, from, to, fades, page).await });
        cx.spawn(async move |this, cx| {
            let r = got.await;
            let _ = this.update(cx, |this, cx| {
                if this.ring.gen != gen {
                    return;
                }
                this.ring.busy = false;
                match r {
                    Some(Ok((path, offer))) => (this.ring.saved, this.ring.offer) = (Some(path), offer),
                    Some(Err(e)) => this.ring.error = Some(e),
                    None => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The QR code of a file that was just made, and where it is.
    pub fn send_box(&self, offer: Option<&Offer>, path: &Path, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let dir = path.parent().map(|p| p.to_string_lossy().to_string());
        let mut d = div().flex().items_center().gap(px(14.));
        if let Some(o) = offer {
            let img = crate::assets::put_dynamic(&format!("qr-{}.svg", crate::popovers::hash(&o.qr_svg)), o.qr_svg.clone().into_bytes());
            d = d.child(div().flex_none().p(px(6.)).rounded(px(12.)).bg(gpui::white()).child(gpui::img(img).size(px(112.))));
        }
        d.child(
            div()
                .flex_1()
                .min_w_0()
                .child(ui::txt(14., 20., 650., t.text).child(tr("Saved")))
                .child(ui::txt(12.5, 18., 450., t.text_2).mt(px(3.)).child(if offer.is_some() {
                    tr("Scan the code with the phone's camera to get it there. Both on the same Wi-Fi, for the next 15 minutes")
                } else {
                    path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
                }))
                .child(
                    div().flex().mt(px(9.)).child(
                        ui::text_btn("send-dir", tr("Open the folder"), BtnStyle::Ghost, true, t)
                            .on_click(cx.listener(move |this, _, _, cx| this.call::<serde_json::Value>("export_reveal", json!({ "dir": dir }), cx, |_, _, _| {}))),
                    ),
                ),
        )
        .into_any_element()
    }

    pub fn render_ring(&mut self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let name = self.ring.track.as_ref().map(|x| format!("{} · {}", x.title, ui::artists_line(&x.artists))).unwrap_or_default();
        let ready = self.ring.song.is_some();
        let body = match (&self.ring.song, &self.ring.error) {
            (Some(s), _) => self.ring_wave(s.secs(), t, cx),
            (None, Some(e)) => ui::txt(13., 19., 500., hex(0xe5716a)).my(px(26.)).child(tr(e)).into_any_element(),
            (None, None) => div().h(px(86.)).flex().items_center().justify_center().child(ui::spinner(22., 3., t.text_2)).into_any_element(),
        };
        let step = |id: &'static str, icon: &'static str, g: Grab, by: f64, cx: &mut Context<Self>| {
            let (h, c) = (t.bg_hover, t.text);
            div()
                .id(id)
                .size(px(26.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .text_color(t.text_3)
                .cursor_pointer()
                .hover(move |s| s.bg(h).text_color(c))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let at = if g == Grab::End { this.ring.to } else { this.ring.from };
                    this.ring_move(g, at + by, cx);
                }))
                .child(ui::icon(icon, 14.))
        };
        let part = |label: String, value: String, g: Grab, ids: [&'static str; 2], cx: &mut Context<Self>| {
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(ui::txt(12.5, 18., 450., t.text_2).mr(px(4.)).child(label))
                .child(step(ids[0], "MinusSignIcon", g, -0.1, cx))
                .child(ui::txt(13., 18., 650., t.text).min_w(px(46.)).text_center().child(value))
                .child(step(ids[1], "PlusSignIcon", g, 0.1, cx))
        };
        let (from, len) = (self.ring.from, self.ring.to - self.ring.from);
        let times = div()
            .flex()
            .justify_between()
            .mt(px(10.))
            .child(part(tr("Starts at"), clock(from), Grab::Start, ["ring-a-", "ring-a+"], cx))
            .child(part(tr("Lasts"), trf("{n} s", &[("n", &format!("{len:.1}"))]), Grab::End, ["ring-b-", "ring-b+"], cx));
        let playing = self.ring.preview.is_some();
        let hard = self.ring.hard;
        let saved = self.ring.saved.clone();
        self.dlg_box(480., 22., t, cx)
            .flex()
            .flex_col()
            .child(ui::txt(18., 24., 700., t.text).child(tr("Ringtone")))
            .child(ui::one_line(ui::txt(13., 18., 450., t.text_2).mt(px(2.))).child(name))
            .child(body)
            .when(ready, |d| d.child(times))
            .when_some(saved.as_ref(), |d, p| {
                let b = self.send_box(self.ring.offer.as_ref(), p, t, cx);
                d.child(div().mt(px(16.)).p(px(12.)).rounded(px(14.)).bg(t.bg_active).child(b))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .mt(px(18.))
                    .when(ready, |d| {
                        d.child(ui::text_btn_ex("ring-play", Some(if playing { "PauseIcon" } else { "PlayIcon" }), tr(if playing { "Stop" } else { "Listen" }), BtnStyle::Ghost, false, t).on_click(cx.listener(|this, _, _, cx| this.ring_play(cx))))
                            .child(
                                ui::text_btn("ring-fade", tr("Fade in and out"), if hard { BtnStyle::Ghost } else { BtnStyle::GhostOn }, false, t).on_click(cx.listener(|this, _, _, cx| {
                                    this.ring.hard = !this.ring.hard;
                                    this.ring_hush(cx);
                                    this.ring_unsave();
                                    cx.notify();
                                })),
                            )
                    })
                    .child(div().flex_1())
                    .child(ui::text_btn("ring-no", tr("Close"), BtnStyle::Ghost, false, t).on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx))))
                    .when(ready && saved.is_none(), |d| {
                        d.child(ui::text_btn("ring-save", tr("Save"), BtnStyle::Primary, false, t).when(self.ring.busy, |d| d.opacity(0.5)).on_click(cx.listener(|this, _, _, cx| this.ring_save(cx))))
                    }),
            )
            .into_any_element()
    }

    fn ring_wave(&mut self, len: f64, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (wave, a, b) = (self.ring.wave.clone(), (self.ring.from / len) as f32, (self.ring.to / len) as f32);
        let head = self.ring.preview.and_then(|id| tarn_lib::over::playing().filter(|p| p.0 == id)).map(|p| ((self.ring.from + p.1) / len) as f32);
        let (acc, dim, line) = (t.accent, with_alpha(t.text, 0.22), t.text);
        let me = cx.entity().downgrade();
        let paint = canvas(
            move |b, _, cx| {
                if let Some(e) = me.upgrade() {
                    e.update(cx, |this, _| this.ring.area = b);
                }
            },
            move |r, _, window, _| {
                let (w, h) = (f32::from(r.size.width), f32::from(r.size.height));
                let at = |x: f32, y: f32, ww: f32, hh: f32| Bounds { origin: r.origin + point(px(x), px(y)), size: gpui::size(px(ww), px(hh)) };
                window.paint_quad(gpui::fill(at(a * w, 0., (b - a) * w, h), with_alpha(acc, 0.13)).corner_radii(px(6.)));
                let n = wave.len().max(1) as f32;
                for (i, v) in wave.iter().enumerate() {
                    let x = (i as f32 + 0.2) / n * w;
                    let hh = (v * (h - 14.)).max(2.);
                    let k = (i as f32 + 0.5) / n;
                    let c = if k >= a && k <= b { acc } else { dim };
                    window.paint_quad(gpui::fill(at(x, (h - hh) / 2., w / n * 0.6, hh), c).corner_radii(px(1.)));
                }
                for x in [a, b] {
                    window.paint_quad(gpui::fill(at(x * w - 1.5, 0., 3., h), acc).corner_radii(px(1.5)));
                    window.paint_quad(gpui::fill(at(x * w - 4., h / 2. - 9., 8., 18.), acc).corner_radii(px(4.)));
                }
                if let Some(p) = head {
                    window.paint_quad(gpui::fill(at(p * w - 0.75, 0., 1.5, h), line));
                }
            },
        );
        div()
            .id("ring-wave")
            .mt(px(16.))
            .h(px(86.))
            .w_full()
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &gpui::MouseDownEvent, _, cx| this.ring_down(e.position.x, cx)))
            .on_mouse_move(cx.listener(|this, e: &gpui::MouseMoveEvent, _, cx| {
                if e.pressed_button != Some(MouseButton::Left) {
                    this.ring.grab = None;
                } else if let Some(g) = this.ring.grab {
                    let at = this.ring_at(e.position.x);
                    this.ring_move(g, at, cx);
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.ring.grab = None))
            .on_scroll(cx.listener(|this, e: &gpui::ScrollEvent, window, cx| {
                let dy = f32::from(e.delta.pixel_delta(window.line_height()).y);
                if dy.abs() > 1. {
                    let at = this.ring.from + if dy > 0. { -0.2 } else { 0.2 };
                    this.ring_move(Grab::All(0.), at, cx);
                }
                cx.stop_propagation();
            }))
            .child(paint.size_full())
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_the_piece() {
        let near = |a: (f64, f64), b: (f64, f64)| assert!((a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9, "{a:?} {b:?}");
        near(moved(Grab::Start, 45., 40., 60., 200.), (45., 60.));
        // Never longer than phones take, nor too short.
        near(moved(Grab::Start, 10., 40., 60., 200.), (60. - RING_MAX, 60.));
        near(moved(Grab::Start, 59.9, 40., 60., 200.), (60. - RING_MIN, 60.));
        near(moved(Grab::End, 199., 40., 60., 200.), (40., 40. + RING_MAX));
        near(moved(Grab::End, 250., 180., 190., 200.), (180., 200.));
        near(moved(Grab::All(5.), 199., 40., 60., 200.), (180., 200.));
        near(moved(Grab::All(5.), 1., 40., 60., 200.), (0., 20.));
        assert_eq!(clock(83.26), "1:23.3");
    }
}
