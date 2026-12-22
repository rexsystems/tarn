//! Karaoke: the button with its popover (how much of the voice stays) and the
//! chip that turns it off again, the switch to the neural network, and the
//! score: the tune running past, what the microphone hears on it, points, and
//! a card at the end. The sound part is `karaoke.rs`, `separate.rs` and
//! `sing.rs` in the library.

use gpui::{canvas, deferred, div, fill, point, prelude::*, px, size, AnyElement, Bounds, Context, Entity, MouseButton, Window};
use serde_json::json;
use tarn_lib::sing::Finished;

use crate::app::{Tarn, ToastKind};
use crate::i18n::{tr, trf};
use crate::slider::{Slider, SliderEvent, SliderLook};
use crate::theme::{hex, mix, rgba8, with_alpha, Theme};
use crate::ui::{self, Btn, BtnStyle, IconBtn};
use crate::widgets;

pub struct SingUi {
    pub open: bool,
    voice: Entity<Slider>,
    /// The card with the points of the song just sung.
    done: Option<(Finished, String, std::time::Instant)>,
}

impl Tarn {
    pub fn init_sing(cx: &mut Context<Self>) -> SingUi {
        let voice = cx.new(|_| {
            let mut s = Slider::new(SliderLook::Plain);
            s.max = 80.;
            s.live = true;
            s
        });
        cx.subscribe(&voice, |this: &mut Self, _, ev: &SliderEvent, cx| {
            let (SliderEvent::Input(v) | SliderEvent::Change(v)) = ev;
            this.set_s(cx, |s| {
                s.karaoke = true;
                s.karaoke_voice = v.round() as f64 / 100.;
            });
        })
        .detach();
        SingUi { open: false, voice, done: None }
    }

    pub fn set_karaoke(&mut self, on: bool, cx: &mut Context<Self>) {
        self.set_s(cx, |s| s.karaoke = on);
    }

    /// Karaoke in the app at all. Taking it away also gives the voice back.
    pub fn set_karaoke_show(&mut self, on: bool, cx: &mut Context<Self>) {
        self.close_sing(cx);
        self.set_s(cx, |s| {
            s.karaoke_show = on;
            s.karaoke &= on;
        });
    }

    pub fn voices_refresh(&mut self, cx: &mut Context<Self>) {
        self.call::<tarn_lib::separate::Status>("voices_status", json!({}), cx, |this, r, _| {
            if let Ok(s) = r {
                this.voices = s;
            }
        });
    }

    /// Clean voice removal on or off; the first time it gets the model.
    pub fn set_karaoke_ai(&mut self, on: bool, cx: &mut Context<Self>) {
        self.set_s(cx, |s| {
            s.karaoke_ai = on;
            s.karaoke |= on;
        });
        if !on {
            self.send("voices_cancel", json!({}), cx);
        } else if !self.voices.have_model {
            self.call::<()>("voices_download", json!({}), cx, |this, r, cx| {
                if let Err(e) = r {
                    if e != "cancelled" {
                        this.toast(trf("Couldn't get the karaoke model: {e}", &[("e", &tr_mic(&e))]), ToastKind::Error, 6000, cx);
                    }
                    this.set_s(cx, |s| s.karaoke_ai = false);
                }
            });
        }
    }

    fn pick_mic(&mut self, at: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        self.call::<Vec<String>>("microphones", json!({}), cx, move |this, r, cx| {
            let cur = this.settings.karaoke_mic_device.clone();
            let mut out = vec![];
            for name in std::iter::once(None).chain(r.unwrap_or_default().into_iter().map(Some)) {
                let label = name.clone().unwrap_or_else(|| tr("Default microphone"));
                let on = name == cur;
                let mut m = crate::menus::MenuEntry::new(label, move |this, _, cx| {
                    let n = name.clone();
                    this.set_s(cx, |s| s.karaoke_mic_device = n);
                });
                if on {
                    m = m.icon("Tick02Icon");
                }
                out.push(m);
            }
            this.open_menu(f32::from(at.x), f32::from(at.y), out, cx);
        });
    }

    pub fn on_sang(&mut self, f: Finished, cx: &mut Context<Self>) {
        let title = self.player.queue.iter().find(|t| t.id == f.id).map(|t| t.title.clone()).unwrap_or_default();
        self.sing.done = Some((f, title, std::time::Instant::now()));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_secs(9)).await;
            let _ = this.update(cx, |this, cx| {
                if this.sing.done.as_ref().is_some_and(|d| d.2.elapsed().as_secs() >= 8) {
                    this.sing.done = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub fn close_sing(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.sing.open) {
            cx.notify();
        }
    }

    /// Big lyrics with the voice turned down.
    pub fn sing_fullscreen(&mut self, cx: &mut Context<Self>) {
        self.close_sing(cx);
        self.set_karaoke(true, cx);
        if !self.expanded {
            self.toggle_expanded(cx);
        }
        if !self.lyrics_on && !self.lyrics_dis() {
            self.open_panel("lyrics", cx);
        }
    }

    /// The first click turns karaoke on and shows its settings.
    pub fn render_sing_btn(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = ui::theme(cx);
        let on = self.settings.karaoke;
        div()
            .relative()
            .flex_none()
            .child(ui::anchor("kq"))
            .child(
                IconBtn::new("kq-btn", "Mic01Icon", 22.)
                    .btn(Btn::Lg)
                    .round()
                    .on(on)
                    .render(&t)
                    .tooltip(ui::tooltip(tr("Karaoke")))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.sing.open = !this.sing.open;
                        if this.sing.open {
                            this.set_karaoke(true, cx);
                        }
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    pub fn render_sing(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.sing.open {
            return None;
        }
        let t = ui::theme(cx);
        let vp = window.viewport_size();
        let (vw, vh) = (f32::from(vp.width), f32::from(vp.height));
        let (_, top, right, _) = ui::anchor_rect("kq").unwrap_or((vw - 60., vh - 60., vw - 16., vh - 16.));
        let w = 330f32.min(vw - 24.);
        let r = (vw - right).min(vw - w - 12.).max(8.);
        let on = self.settings.karaoke;
        let left = (self.settings.karaoke_voice * 100.).round();
        self.sing.voice.update(cx, |s, _| {
            if !s.is_dragging() {
                s.value = left as f32;
            }
        });
        let small = |s: String| ui::txt(12., 16., 400., t.text_2).child(s);
        let ai = self.settings.karaoke_ai && self.voices.have_model;
        let mono = on && self.player.playing && tarn_lib::karaoke::mono();
        let pop = div()
            .id("sing-pop")
            .absolute()
            .bottom(px((vh - top + 10.).max(8.)))
            .right(px(r))
            .w(px(w))
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .rounded(px(16.))
            .border_1()
            .border_color(t.line_2)
            .bg(mix(t.bg_elev, hex(0x0c0b0a), 0.96))
            .shadow(vec![ui::shadow(0., 12., 40., t.shadow_color())])
            .font_family(ui::FONT)
            .font_features(ui::features())
            .text_color(t.text)
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this, e: &gpui::MouseDownEvent, _, cx| {
                if !ui::over_anchor("kq", e.position) {
                    this.close_sing(cx)
                }
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(ui::txt(15., 20., 650., t.text).child(tr("Karaoke")))
                    .child(widgets::toggle("sing-on", on, false, cx).on_click(cx.listener(move |this, _, _, cx| this.set_karaoke(!on, cx)))),
            )
            .child(small(tr("Turns the singer down so you can sing")))
            .child(
                div()
                    .opacity(if on { 1. } else { 0.5 })
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .mb(px(6.))
                            .child(ui::txt(13., 18., 550., t.text).child(tr("Voice")))
                            .child(ui::txt(13., 18., 400., t.text_2).child(if left < 1. { tr("Gone") } else { trf("{n}% left", &[("n", &left.to_string())]) })),
                    )
                    .child(self.sing.voice.clone()),
            )
            .children(self.voices.available.then(|| self.ai_rows(&t, cx)))
            .child(if ai {
                small(tr("Runs on this computer. The start of a song may use the simple version for a moment"))
            } else if mono {
                ui::txt(12., 16., 550., t.danger).child(tr("This recording is mono, so the voice can't be told apart. It plays as it is"))
            } else {
                small(tr("Works best on studio recordings. Backing vocals and echo can stay"))
            })
            // Nothing left to open when the lyrics already fill the screen.
            .children((!(self.expanded && self.lyrics_on)).then(|| {
                ui::text_btn("sing-full", tr("Sing in fullscreen"), BtnStyle::Primary, false, &t)
                    .justify_center()
                    .on_click(cx.listener(|this, _, _, cx| this.sing_fullscreen(cx)))
            }))
            .child(ui::overlay_mark("karaoke"));
        Some(deferred(div().absolute().inset_0().child(pop)).with_priority(40).into_any_element())
    }

    /// The neural network and the score, in the popover.
    fn ai_rows(&mut self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let ai = self.settings.karaoke_ai;
        let v = self.voices.clone();
        let here = self.player.track.as_ref().is_some_and(|x| x.id == v.id);
        let note = if let Some(p) = v.downloading {
            trf("Downloading… {p}%", &[("p", &((p * 100.).round() as u32).to_string())])
        } else if !v.have_model {
            trf("A neural network takes the voice out. Downloads {mb} MB once", &[("mb", &v.model_mb.to_string())])
        } else if let Some(e) = v.error.as_ref().filter(|_| ai && here) {
            tr(e)
        } else if ai && here && v.share < 1. {
            trf("Taking the voice out… {p}%", &[("p", &((v.share * 100.).round() as u32).to_string())])
        } else if ai && here {
            tr("The voice is out of this song")
        } else {
            tr("A neural network takes the voice out")
        };
        let bar = v.downloading.or((ai && here && v.share < 1. && v.have_model).then_some(v.share));
        let line = |title: String, note: String, sw: AnyElement| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(div().flex_1().min_w_0().child(ui::txt(13., 18., 550., t.text).child(title)).child(ui::txt(12., 16., 400., t.text_2).child(note)))
                .child(sw)
        };
        let sw = widgets::toggle("sing-ai", ai, false, cx).on_click(cx.listener(move |this, _, _, cx| this.set_karaoke_ai(!ai, cx)));
        let mut col = div().pt(px(12.)).border_t_1().border_color(t.line).flex().flex_col().gap(px(12.)).child(line(tr("Clean, with AI"), note, sw.into_any_element()));
        if let Some(p) = bar {
            col = col.child(div().w_full().h(px(4.)).rounded_full().bg(with_alpha(t.text, 0.15)).child(div().h_full().rounded_full().bg(t.accent).w(gpui::relative(p.clamp(0., 1.)))));
        }
        if ai && v.have_model {
            let mic = self.settings.karaoke_mic;
            let sw = widgets::toggle("sing-mic", mic, false, cx).on_click(cx.listener(move |this, _, _, cx| this.set_s(cx, |s| s.karaoke_mic = !mic)));
            col = col.child(line(tr("Score my singing"), tr("Compares the tune with the microphone. Best with headphones, nothing is recorded"), sw.into_any_element()));
            if mic {
                let name = self.settings.karaoke_mic_device.clone().unwrap_or_else(|| tr("Default microphone"));
                let live = tarn_lib::sing::live();
                col = col.child(
                    div()
                        .id("sing-dev")
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(10.))
                        .py(px(7.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(t.line_2)
                        .cursor_pointer()
                        .hover(|s| s.border_color(t.accent))
                        .child(ui::icon("Mic01Icon", 16.))
                        .child(ui::one_line(div().flex_1().min_w_0().text_size(px(13.))).child(name))
                        .on_click(cx.listener(|this, e: &gpui::ClickEvent, _, cx| {
                            let at = e.position();
                            this.pick_mic(at, cx)
                        })),
                );
                if let Some(e) = live.error {
                    col = col.child(ui::txt(12., 16., 550., t.danger).child(tr_mic(&e)));
                }
            }
        }
        col.into_any_element()
    }

    /// Room the tune takes at the bottom of the player.
    pub fn lane_h(&self) -> f32 {
        if self.lane_on() { 104. } else { 0. }
    }

    fn lane_on(&self) -> bool {
        self.settings.karaoke && self.settings.karaoke_ai && self.settings.karaoke_mic && tarn_lib::sing::live().on
    }

    /// The tune with what is sung on it, over the bottom of the player.
    pub fn render_lane(&mut self, w: f32, dock: f32, t: &Theme) -> Option<AnyElement> {
        if !self.lane_on() {
            return None;
        }
        let l = tarn_lib::sing::live();
        let wide = (w - 80.).clamp(240., 860.);
        let stars = tarn_lib::sing::stars(l.points);
        let accent = t.accent;
        let (tune, sung) = (l.tune.clone(), l.sung.clone());
        let msg = match &l.error {
            Some(e) => Some(tr_mic(e)),
            None if l.waiting => Some(tr("Getting the tune ready…")),
            None if tune.is_empty() && sung.is_empty() => Some("♪".into()),
            None => None,
        };
        let lane = canvas(
            |_, _, _| {},
            move |b, _, window, _| {
                const BACK: f32 = 2.;
                const AHEAD: f32 = 5.;
                let (bw, bh) = (f32::from(b.size.width), f32::from(b.size.height));
                let x = |s: f32| b.origin.x + px((s + BACK) / (BACK + AHEAD) * bw);
                // The notes in view fill the height, at least an octave of it.
                let (lo, hi) = tune.iter().fold((f32::MAX, f32::MIN), |a, n| (a.0.min(n.1), a.1.max(n.1)));
                let (mid, half) = if lo > hi { (60., 7.) } else { ((lo + hi) / 2., ((hi - lo) / 2. + 1.5).max(7.)) };
                let y = |n: f32| b.origin.y + px((0.5 - (n - mid) / half * 0.5).clamp(0.02, 0.94) * bh);
                // Neighbouring moments on one note become one bar.
                let mut k = 0;
                while k < tune.len() {
                    let (s0, mut sum, mut e) = (tune[k].0, tune[k].1, k + 1);
                    while e < tune.len() && tune[e].0 - tune[e - 1].0 < 0.06 && (tune[e].1 - sum / (e - k) as f32).abs() < 0.8 {
                        sum += tune[e].1;
                        e += 1;
                    }
                    let (s1, n) = (tune[e - 1].0 + 0.02, sum / (e - k) as f32);
                    if s1 - s0 >= 0.06 {
                        let c = if s1 < 0. { rgba8(245, 243, 240, 0.22) } else { rgba8(245, 243, 240, 0.42) };
                        let r = Bounds::new(point(x(s0), y(n)), size(x(s1) - x(s0), px(7.)));
                        window.paint_quad(fill(r, c).corner_radii(px(3.5)));
                    }
                    k = e;
                }
                for (s, n, ok) in &sung {
                    if *s < -BACK || *s > AHEAD {
                        continue;
                    }
                    let c = if *ok { accent } else { rgba8(245, 243, 240, 0.8) };
                    window.paint_quad(fill(Bounds::new(point(x(*s), y(*n) + px(1.)), size(px(4.), px(5.))), c).corner_radii(px(2.)));
                }
                window.paint_quad(fill(Bounds::new(point(x(0.), b.origin.y), size(px(2.), b.size.height)), with_alpha(accent, 0.7)));
            },
        )
        .size_full();
        let el = div()
            .absolute()
            .bottom(px(dock + 10.))
            .left(px((w - wide) / 2.))
            .w(px(wide))
            .h(px(92.))
            .px(px(16.))
            .py(px(10.))
            .flex()
            .items_center()
            .gap(px(16.))
            .rounded(px(18.))
            .bg(rgba8(38, 35, 31, 0.72))
            .child(
                div()
                    .flex_none()
                    .w(px(92.))
                    .child(ui::txt(26., 30., 750., t.text).child(l.points.to_string()))
                    .child(star_row(stars, 14., t))
                    .child(div().mt(px(6.)).w(px(76.)).h(px(4.)).rounded_full().bg(rgba8(245, 243, 240, 0.15)).child(div().h_full().rounded_full().bg(accent).w(gpui::relative(l.level.clamp(0., 1.))))),
            )
            .child(div().relative().flex_1().h_full().overflow_hidden().child(lane).children(msg.map(|m| {
                div().absolute().inset_0().flex().items_center().justify_center().child(ui::txt(13., 18., 500., rgba8(245, 243, 240, 0.7)).child(m))
            })));
        Some(el.into_any_element())
    }

    /// How the song went.
    pub fn render_sang(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (f, title, at) = self.sing.done.clone()?;
        let t = ui::theme(cx);
        let words = match f.stars {
            5 => tr("Star of the night!"),
            4 => tr("That was great"),
            3 => tr("Well sung"),
            2 => tr("Getting there"),
            _ => tr("Warm up and try again"),
        };
        let k = (at.elapsed().as_secs_f32() / 0.35).min(1.);
        let k = 1. - (1. - k).powi(3);
        let card = div()
            .id("sang")
            .w(px(360.))
            .p(px(24.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.))
            .rounded(px(20.))
            .border_1()
            .border_color(t.line_2)
            .bg(t.bg_elev)
            .shadow(vec![ui::shadow(0., 16., 48., t.shadow_color())])
            .font_family(ui::FONT)
            .occlude()
            .opacity(k)
            .mb(px(40. * k))
            .child(star_row(f.stars, 34., &t))
            .child(ui::txt(44., 52., 750., t.text).child(f.points.to_string()))
            .child(ui::txt(16., 22., 600., t.text).child(words))
            .child(ui::one_line(ui::txt(13., 18., 400., t.text_2).max_w_full()).child(title))
            .child(ui::txt(13., 18., 550., if f.record { t.accent } else { t.text_2 }).child(if f.record { tr("Your best on this song") } else { trf("Best score: {n}", &[("n", &f.best.to_string())]) }))
            .on_click(cx.listener(|this, _, _, cx| {
                this.sing.done = None;
                cx.notify();
            }));
        Some(deferred(div().absolute().inset_0().flex().items_end().justify_center().pb(px(150.)).child(card)).with_priority(45).into_any_element())
    }
}

/// Core errors keep a "(detail)" tail out of the translation.
fn tr_mic(e: &str) -> String {
    match e.split_once(" (") {
        Some((m, d)) => format!("{} ({d}", tr(m)),
        None => tr(e),
    }
}

fn star_row(n: u32, s: f32, t: &Theme) -> gpui::Div {
    div().flex().gap(px(s * 0.12)).children((0..5).map(|i| ui::icon("StarIcon", s).text_color(if i < n { t.accent } else { with_alpha(t.text, 0.2) })))
}
