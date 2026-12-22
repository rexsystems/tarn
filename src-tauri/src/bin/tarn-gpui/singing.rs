//! Karaoke: the button with its popover (how much of the voice stays) and the
//! chip that turns it off again. The sound part is `karaoke.rs` in the library.

use gpui::{deferred, div, prelude::*, px, AnyElement, Context, Entity, MouseButton, Window};

use crate::app::Tarn;
use crate::i18n::{tr, trf};
use crate::slider::{Slider, SliderEvent, SliderLook};
use crate::theme::{hex, mix};
use crate::ui::{self, Btn, BtnStyle, IconBtn};
use crate::widgets;

pub struct SingUi {
    pub open: bool,
    voice: Entity<Slider>,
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
        SingUi { open: false, voice }
    }

    pub fn set_karaoke(&mut self, on: bool, cx: &mut Context<Self>) {
        self.set_s(cx, |s| s.karaoke = on);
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
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_sing(cx)))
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
            .child(if mono {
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
}
