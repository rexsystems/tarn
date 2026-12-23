//! Volume on a narrow player bar: one button, with the slider standing up
//! above it, bare, while the pointer is over either. A click mutes.

use gpui::{canvas, deferred, div, prelude::*, px, AnyElement, Context, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Window};

use std::time::Duration;

use crate::app::Tarn;
use crate::i18n::{tr, trf};
use crate::theme::{hex, mix, Theme};
use crate::ui::{self, Btn, IconBtn};

const TALL: f32 = 128.;

#[derive(Default)]
pub struct VolPop {
    pub open: bool,
    drag: bool,
    /// The pointer is over the button or the slider.
    over: bool,
    /// Counts enters and leaves, so only the last one's timer acts.
    turn: u64,
    /// Top and height of the track, for the pointer.
    span: (f32, f32),
}

impl Tarn {
    pub fn close_volpop(&mut self, cx: &mut Context<Self>) {
        let turn = self.volpop.turn + 1;
        let was = std::mem::replace(&mut self.volpop, VolPop { turn, ..Default::default() });
        if was.open {
            cx.notify();
        }
    }

    /// The pointer came or went. Opening waits a moment so passing by doesn't
    /// flash it, closing waits so the way up to the slider may be sloppy.
    fn volpop_over(&mut self, over: bool, cx: &mut Context<Self>) {
        if self.volpop.over == over {
            return;
        }
        self.volpop.over = over;
        self.volpop.turn += 1;
        if self.volpop.open == over {
            return;
        }
        let turn = self.volpop.turn;
        let wait = Duration::from_millis(if over { 90 } else { 260 });
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |s, cx| {
                if s.volpop.turn != turn {
                    return;
                }
                if over {
                    s.volpop.open = true;
                    cx.notify();
                } else {
                    s.close_volpop(cx);
                }
            });
        })
        .detach();
    }

    /// The volume's button: a click mutes, a right click says where the sound
    /// goes. While that is a TV it says so, and a click brings it back.
    pub fn vol_btn(&self, id: &'static str, muted: bool, t: &Theme, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let tv = self.tv_on();
        IconBtn::new(id, if tv { "CastIcon" } else { "VolumeHighIcon" }, 20.)
            .alt("VolumeMute01Icon", muted && !tv)
            .btn(Btn::Lg)
            .round()
            .on(tv)
            .render(t)
            .on_mouse_down(MouseButton::Right, cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.close_volpop(cx);
                this.open_tv_here(cx)
            }))
            .on_click(cx.listener(move |this, _, _, cx| if tv { this.open_tv_here(cx) } else { this.toggle_mute(cx) }))
    }

    pub fn vol_tip(&self, muted: bool) -> String {
        match &self.tv.now.name {
            Some(n) if self.tv_on() => trf("Playing on {name}", &[("name", n)]),
            _ if muted => tr("Unmute"),
            _ => tr("Mute. Right click: play on a TV or speaker"),
        }
    }

    pub fn render_vol_btn(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = ui::theme(cx);
        let muted = self.player.volume < 0.01;
        div()
            .id("vp-box")
            .relative()
            .flex_none()
            .child(ui::anchor("vp"))
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                // Once open, the slider watches the pointer itself.
                if *over || !this.volpop.open {
                    this.volpop_over(*over, cx);
                }
            }))
            .on_scroll(cx.listener(|this, e: &gpui::ScrollEvent, window, cx| {
                let dy = f32::from(e.delta.pixel_delta(window.line_height()).y);
                this.nudge_volume(dy, e.modifiers.shift, cx);
                cx.stop_propagation();
            }))
            .child(
                self.vol_btn("vp-btn", muted, &t, cx),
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
        let w = 36.;
        let box_l = ((l + r - w) / 2.).clamp(8., (vw - w - 8.).max(8.));
        let me = cx.entity().downgrade();
        let track = div()
            .id("vp-track")
            .relative()
            .w(px(w))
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
                        // the track. The gap down to the button counts as over.
                        let m = me.clone();
                        window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                            if phase == gpui::DispatchPhase::Capture {
                                let (x, y) = (f32::from(e.position.x), f32::from(e.position.y));
                                let over = ui::over_anchor("vp", e.position)
                                    || x >= box_l && x <= box_l + w && y >= span.0 - 12. && y <= top + 4.;
                                let _ = m.update(cx, |s, cx| {
                                    let over = over || s.volpop.drag;
                                    s.volpop_over(over, cx)
                                });
                            }
                        });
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
                div().relative().w(px(6.)).h_full().rounded_full().bg(mix(t.bg_elev, t.text, 0.72)).shadow(vec![ui::shadow(0., 1., 6., hex(0x000000).alpha(0.45))]).child(
                    div().absolute().bottom_0().left_0().w_full().h(gpui::relative(v)).rounded_full().bg(t.accent),
                ),
            )
            .child(div().absolute().left(px(11.)).bottom(px(v * (TALL - 14.))).size(px(14.)).rounded_full().bg(t.text).shadow(vec![ui::shadow(0., 1., 4., hex(0x000000).alpha(0.45))]))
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
            .left(px(box_l))
            .w(px(w))
            .flex()
            .justify_center()
            .occlude()
            .on_scroll(cx.listener(|this, e: &gpui::ScrollEvent, window, cx| {
                let dy = f32::from(e.delta.pixel_delta(window.line_height()).y);
                this.nudge_volume(dy, e.modifiers.shift, cx);
                cx.stop_propagation();
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this, e: &MouseDownEvent, _, cx| {
                // Its own button mutes, and the slider shows it.
                if !ui::over_anchor("vp", e.position) {
                    this.close_volpop(cx);
                }
            }))
            .child(track)
            .child(ui::overlay_mark("volume"));
        Some(deferred(div().absolute().inset_0().child(pop)).with_priority(40).into_any_element())
    }
}
