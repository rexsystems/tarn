//! Volume on a narrow player bar: one button, with the slider standing up
//! above it when clicked.

use gpui::{canvas, deferred, div, prelude::*, px, AnyElement, Context, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Window};

use crate::app::Tarn;
use crate::i18n::tr;
use crate::theme::{hex, mix, with_alpha};
use crate::ui::{self, Btn, IconBtn};

const TALL: f32 = 128.;

#[derive(Default)]
pub struct VolPop {
    pub open: bool,
    drag: bool,
    /// Top and height of the track, for the pointer.
    span: (f32, f32),
}

impl Tarn {
    pub fn close_volpop(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.volpop).open {
            cx.notify();
        }
    }

    pub fn render_vol_btn(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = ui::theme(cx);
        div()
            .relative()
            .flex_none()
            .child(ui::anchor("vp"))
            .on_scroll(cx.listener(|this, e: &gpui::ScrollEvent, window, cx| {
                let dy = f32::from(e.delta.pixel_delta(window.line_height()).y);
                this.nudge_volume(dy, e.modifiers.shift, cx);
                cx.stop_propagation();
            }))
            .child(
                IconBtn::new("vp-btn", "VolumeHighIcon", 20.)
                    .alt("VolumeMute01Icon", self.player.volume < 0.01)
                    .btn(Btn::Lg)
                    .round()
                    .render(&t)
                    .tooltip(ui::tooltip(tr("Volume")))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.volpop.open = !this.volpop.open;
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    fn volpop_at(&mut self, y: f32, cx: &mut Context<Self>) {
        let (top, h) = self.volpop.span;
        if h > 0. {
            let v = 1. - ((y - top) / h).clamp(0., 1.);
            self.set_volume((v * 100.).round() / 100., cx);
        }
    }

    pub fn render_volpop(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.volpop.open {
            return None;
        }
        let t = ui::theme(cx);
        let vp = window.viewport_size();
        let (vw, vh) = (f32::from(vp.width), f32::from(vp.height));
        let (l, top, r, _) = ui::anchor_rect("vp")?;
        let v = self.player.volume.clamp(0., 1.);
        let muted = v < 0.01;
        let w = 52.;
        let me = cx.entity().downgrade();
        let track = div()
            .id("vp-track")
            .relative()
            .w(px(36.))
            .h(px(TALL))
            .flex()
            .justify_center()
            .cursor_pointer()
            .child(
                canvas(
                    |_, _, _| {},
                    move |b, _, window, cx| {
                        let span = (f32::from(b.top()), f32::from(b.size.height));
                        let _ = me.update(cx, |s, _| s.volpop.span = span);
                        // Followed on the whole window, so a drag may leave
                        // the track.
                        let m = me.clone();
                        window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                            if phase == gpui::DispatchPhase::Bubble {
                                let _ = m.update(cx, |s, cx| {
                                    if s.volpop.drag && e.pressed_button == Some(MouseButton::Left) {
                                        s.volpop_at(f32::from(e.position.y), cx);
                                    } else {
                                        s.volpop.drag = false;
                                    }
                                });
                            }
                        });
                        let m = me.clone();
                        window.on_mouse_event(move |_: &MouseUpEvent, _, _, cx| {
                            let _ = m.update(cx, |s, _| s.volpop.drag = false);
                        });
                    },
                )
                .absolute()
                .inset_0(),
            )
            .child(
                div().relative().w(px(6.)).h_full().rounded_full().bg(with_alpha(t.text, 0.16)).child(
                    div().absolute().bottom_0().left_0().w_full().h(gpui::relative(v)).rounded_full().bg(t.accent),
                ),
            )
            .child(div().absolute().left(px(11.)).bottom(px(v * (TALL - 14.))).size(px(14.)).rounded_full().bg(t.text))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, _, cx| {
                    this.volpop.drag = true;
                    this.volpop_at(f32::from(e.position.y), cx);
                    cx.stop_propagation();
                }),
            );
        let pop = div()
            .id("volpop")
            .absolute()
            .bottom(px((vh - top + 8.).max(8.)))
            .left(px(((l + r - w) / 2.).clamp(8., (vw - w - 8.).max(8.))))
            .w(px(w))
            .pt(px(12.))
            .pb(px(4.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(10.))
            .rounded(px(16.))
            .border_1()
            .border_color(t.line_2)
            .bg(mix(t.bg_elev, hex(0x0c0b0a), 0.96))
            .shadow(vec![ui::shadow(0., 12., 40., t.shadow_color())])
            .font_family(ui::FONT)
            .font_features(ui::features())
            .occlude()
            .on_scroll(cx.listener(|this, e: &gpui::ScrollEvent, window, cx| {
                let dy = f32::from(e.delta.pixel_delta(window.line_height()).y);
                this.nudge_volume(dy, e.modifiers.shift, cx);
                cx.stop_propagation();
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this, e: &MouseDownEvent, _, cx| {
                // Its own button closes it by itself.
                if !ui::over_anchor("vp", e.position) {
                    this.close_volpop(cx);
                }
            }))
            .child(ui::txt(12., 16., 600., t.text_2).child(format!("{}", (v * 100.).round())))
            .child(track)
            .child(
                IconBtn::new("vp-mute", "VolumeHighIcon", 20.)
                    .alt("VolumeMute01Icon", muted)
                    .round()
                    .render(&t)
                    .tooltip(ui::tooltip(if muted { tr("Unmute") } else { tr("Mute") }))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_mute(cx))),
            )
            .child(ui::overlay_mark("volume"));
        Some(deferred(div().absolute().inset_0().child(pop)).with_priority(40).into_any_element())
    }
}
