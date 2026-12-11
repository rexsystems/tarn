//! `<Slider>` (Slider.svelte): seek / volume bar with buffered range,
//! optional waveform, hover thumb and value tip.

use std::time::{Duration, Instant};

use gpui::{
    canvas, div, fill, point, prelude::*, px, size, App, Bounds, Context, EventEmitter, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathBuilder, Pixels, ScrollWheelEvent, Window,
};

use crate::theme::{black_a, hex, rgba8, white_a, Mode};
use crate::ui::theme;

#[derive(Clone, Copy, PartialEq)]
pub enum SliderLook {
    /// `.sbar`: 16px hit area, 4px track.
    Plain,
    /// `.seek .sbar`: the player's thin top-edge bar.
    Seek,
    /// `.np-seek .sbar` (now playing).
    NpSeek,
}

pub enum SliderEvent {
    /// Live value while dragging / wheel (only with `live`).
    Input(f32),
    /// Committed value.
    Change(f32),
    Preview(Option<f32>),
}

pub struct Slider {
    pub value: f32,
    pub max: f32,
    pub buffered: f32,
    pub wave: Option<Vec<f32>>,
    pub disabled: bool,
    pub live: bool,
    pub wheel: bool,
    pub show_tip: bool,
    pub scrub_tip: bool,
    pub step: f32,
    pub look: SliderLook,
    pub format: fn(f32) -> String,
    dragging: bool,
    hovering: bool,
    preview: Option<f32>,
    hover_pct: f32,
    tip_hold_until: Option<Instant>,
    bounds: Bounds<Pixels>,
}

impl EventEmitter<SliderEvent> for Slider {}

pub fn fmt_time(s: f32) -> String {
    if !s.is_finite() || s < 0. {
        return "0:00".into();
    }
    let s = s.floor() as u64;
    let (h, m, sec) = (s / 3600, (s % 3600) / 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{sec:02}")
    } else {
        format!("{m}:{sec:02}")
    }
}

pub fn fmt_pct(v: f32) -> String {
    format!("{}%", (v * 100.).round() as i32)
}

impl Slider {
    pub fn new(look: SliderLook) -> Self {
        Self {
            value: 0.,
            max: 1.,
            buffered: 0.,
            wave: None,
            disabled: false,
            live: false,
            wheel: false,
            show_tip: false,
            scrub_tip: true,
            step: 0.,
            look,
            format: |v| format!("{v}"),
            dragging: false,
            hovering: false,
            preview: None,
            hover_pct: 0.,
            tip_hold_until: None,
            bounds: Bounds::default(),
        }
    }

    pub fn is_dragging(&self) -> bool {
        self.dragging
    }

    fn m(&self) -> f32 {
        if self.max > 0. && self.max.is_finite() {
            self.max
        } else {
            1.
        }
    }

    fn at_x(&self, x: Pixels) -> f32 {
        let w = f32::from(self.bounds.size.width);
        let t = if w > 0. { f32::from(x - self.bounds.origin.x) / w } else { 0. };
        t.clamp(0., 1.) * self.m()
    }

    fn apply(&mut self, v: f32, fire_live: bool, cx: &mut Context<Self>) {
        self.preview = Some(v);
        cx.emit(SliderEvent::Preview(Some(v)));
        if fire_live {
            cx.emit(SliderEvent::Input(v));
        }
        cx.notify();
    }

    fn fill_pct(&self) -> f32 {
        if self.max <= 0. || !self.max.is_finite() {
            return 0.;
        }
        (self.preview.unwrap_or(self.value) / self.max * 100.).clamp(0., 100.)
    }

    fn tip_hold(&self) -> bool {
        self.tip_hold_until.map(|t| Instant::now() < t).unwrap_or(false)
    }

    fn on_down(&mut self, e: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>) {
        if self.disabled {
            return;
        }
        cx.stop_propagation();
        self.dragging = true;
        let v = self.at_x(e.position.x);
        self.apply(v, self.live, cx);
    }

    fn on_move(&mut self, e: &MouseMoveEvent, _w: &mut Window, cx: &mut Context<Self>) {
        let inside = self.bounds.contains(&e.position) && !self.disabled;
        if self.dragging {
            if e.pressed_button != Some(MouseButton::Left) {
                // Released outside the window.
                self.finish(self.preview.unwrap_or(self.value), cx);
                return;
            }
            let v = self.at_x(e.position.x);
            self.apply(v, self.live, cx);
            return;
        }
        if inside != self.hovering {
            self.hovering = inside;
            if !inside {
                self.preview = None;
                cx.emit(SliderEvent::Preview(None));
            }
            cx.notify();
        }
        if inside && !self.disabled && self.max > 0. {
            self.hover_pct = self.at_x(e.position.x) / self.m() * 100.;
            cx.notify();
        }
    }

    fn finish(&mut self, v: f32, cx: &mut Context<Self>) {
        self.dragging = false;
        self.hover_pct = if self.max > 0. { v / self.max * 100. } else { 0. };
        if self.live {
            cx.emit(SliderEvent::Input(v));
        }
        cx.emit(SliderEvent::Change(v));
        self.preview = None;
        cx.emit(SliderEvent::Preview(None));
        cx.notify();
    }

    fn on_up(&mut self, e: &MouseUpEvent, _w: &mut Window, cx: &mut Context<Self>) {
        if !self.dragging {
            return;
        }
        let v = self.at_x(e.position.x);
        self.finish(v, cx);
    }

    fn on_wheel(&mut self, e: &ScrollWheelEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.wheel || self.disabled {
            return;
        }
        cx.stop_propagation();
        let dy = f32::from(e.delta.pixel_delta(window.line_height()).y);
        if dy == 0. {
            return;
        }
        let s = if self.step > 0. { self.step } else { self.m() * 0.05 };
        let base = self.preview.unwrap_or(self.value);
        // Wheel up (positive delta in GPUI) raises the value, as in the webview.
        let next = (base + if dy < 0. { -s } else { s }).clamp(0., self.m());
        self.preview = Some(next);
        self.hover_pct = next / self.m() * 100.;
        self.tip_hold_until = Some(Instant::now() + Duration::from_millis(900));
        cx.emit(SliderEvent::Input(next));
        cx.emit(SliderEvent::Change(next));
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(920)).await;
            let _ = this.update(cx, |s, cx| {
                if !s.tip_hold() && !s.dragging && !s.hovering {
                    s.preview = None;
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for Slider {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let light = t.mode == Mode::Light;
        let fill_pct = self.fill_pct();
        let shown = self.preview.unwrap_or(self.value);
        let hold = self.tip_hold();
        let tip_pct = if !self.scrub_tip || self.dragging || self.preview.is_some() || hold { fill_pct } else { self.hover_pct };
        let tip_val = if !self.scrub_tip {
            shown
        } else if let Some(p) = self.preview {
            p
        } else if hold {
            shown
        } else if self.hovering && self.max > 0. {
            self.hover_pct / 100. * self.max
        } else {
            shown
        };
        let tip_visible = self.show_tip && self.max > 0. && (self.hovering || self.dragging || hold);
        let buf_pct = if self.max > 0. && self.max.is_finite() && self.buffered > 0. {
            (self.buffered / self.max * 100.).clamp(0., 100.)
        } else {
            0.
        };
        let wave = self.wave.clone().filter(|w| !w.is_empty());
        let has_wave = wave.is_some();
        let active = self.hovering || self.dragging;
        let look = self.look;
        let h = match (look, has_wave) {
            (_, true) => 22.,
            (SliderLook::Seek, false) => 12.,
            (SliderLook::NpSeek, false) => 18.,
            _ => 16.,
        };
        let track_h = match look {
            SliderLook::Seek if !has_wave => {
                if active {
                    4.
                } else {
                    2.
                }
            }
            _ => 4.,
        };
        // html[data-float='1'] .seek: soft translucent track and fill.
        let float_seek = look == SliderLook::Seek && t.floating;
        let (track_bg, buf_bg) = if float_seek {
            if t.glass > 0 {
                (crate::theme::mix(t.glass_edge(), gpui::transparent_black(), 0.55), white_a(0.16))
            } else {
                (white_a(0.08), white_a(0.16))
            }
        } else if light {
            (black_a(0.14), black_a(0.24))
        } else if look == SliderLook::Seek {
            (white_a(0.12), white_a(0.38))
        } else if look == SliderLook::NpSeek {
            (white_a(0.16), white_a(0.38))
        } else {
            (white_a(0.18), white_a(0.38))
        };
        let [ar, ag, ab] = t.accent_rgb;
        let accent = rgba8(ar, ag, ab, if float_seek { 0.78 } else { 1. });
        let track_r = match look {
            SliderLook::Seek => 0.,
            SliderLook::NpSeek => 2.,
            _ => 2.,
        };
        let dragging = self.dragging;
        let disabled = self.disabled;
        let ent = cx.entity().downgrade();
        let ent2 = ent.clone();

        let painter = canvas(
            move |b, _, cx| {
                if let Some(e) = ent.upgrade() {
                    e.update(cx, |s, _| s.bounds = b);
                }
            },
            move |b: Bounds<Pixels>, _, window, _cx| {
                // Window-wide pointer tracking: hover in/out and drags that
                // leave the bar (pointer capture in the webview).
                let e1 = ent2.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                    if phase != gpui::DispatchPhase::Bubble {
                        return;
                    }
                    if let Some(s) = e1.upgrade() {
                        s.update(cx, |s, cx| s.on_move(e, window, cx));
                    }
                });
                let e2 = ent2.clone();
                window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                    if phase != gpui::DispatchPhase::Bubble || e.button != MouseButton::Left {
                        return;
                    }
                    if let Some(s) = e2.upgrade() {
                        s.update(cx, |s, cx| s.on_up(e, window, cx));
                    }
                });
                let w = f32::from(b.size.width);
                let hh = f32::from(b.size.height);
                if let Some(wave) = &wave {
                    // Mirrored bars in a 0..n x 0..20 box, inset 1px top/bottom.
                    let n = wave.len() as f32;
                    let sx = w / n;
                    let top = f32::from(b.origin.y) + (hh - 20.) / 2.;
                    let paint_bars = |window: &mut Window, from: f32, to: f32, color: gpui::Hsla| {
                        let mut pb = PathBuilder::fill();
                        let mut any = false;
                        for (i, v) in wave.iter().enumerate() {
                            let hgt = (v / 255. * 9.).max(0.8);
                            let x0 = (i as f32 + 0.15) * sx;
                            let x1 = x0 + 0.7 * sx;
                            let (cx0, cx1) = (x0.max(from), x1.min(to));
                            if cx1 <= cx0 {
                                continue;
                            }
                            let y0 = top + 10. - hgt;
                            let y1 = top + 10. + hgt;
                            let ox = f32::from(b.origin.x);
                            pb.move_to(point(px(ox + cx0), px(y0)));
                            pb.line_to(point(px(ox + cx1), px(y0)));
                            pb.line_to(point(px(ox + cx1), px(y1)));
                            pb.line_to(point(px(ox + cx0), px(y1)));
                            pb.close();
                            any = true;
                        }
                        if any {
                            if let Ok(p) = pb.build() {
                                window.paint_path(p, color);
                            }
                        }
                    };
                    let fx = w * fill_pct / 100.;
                    let (rest, bufc) = if float_seek {
                        (white_a(0.14), white_a(0.24))
                    } else if light {
                        (black_a(0.2), black_a(0.32))
                    } else {
                        (white_a(0.2), white_a(0.32))
                    };
                    paint_bars(window, fx, w, rest);
                    if buf_pct > fill_pct {
                        paint_bars(window, fx, w * buf_pct / 100., bufc);
                    }
                    paint_bars(window, 0., fx, accent);
                    return;
                }
                // Track: centred, or at the top edge for the player's seek bar.
                let ty = if look == SliderLook::Seek {
                    b.origin.y
                } else {
                    b.origin.y + px((hh - track_h) / 2.)
                };
                let tb = Bounds::new(point(b.origin.x, ty), size(b.size.width, px(track_h)));
                window.paint_quad(fill(tb, track_bg).corner_radii(px(track_r)));
                if buf_pct > 0. {
                    let bb = Bounds::new(tb.origin, size(px(w * buf_pct / 100.), px(track_h)));
                    window.paint_quad(fill(bb, buf_bg).corner_radii(px(track_r)));
                }
                if fill_pct > 0. {
                    let fb = Bounds::new(tb.origin, size(px(w * fill_pct / 100.), px(track_h)));
                    if float_seek {
                        // box-shadow: 0 0 10px accent 28%
                        for (i, a) in [(1., 0.06), (3., 0.04), (6., 0.02)] {
                            let g = Bounds::new(point(fb.origin.x - px(i), fb.origin.y - px(i)), size(fb.size.width + px(i * 2.), fb.size.height + px(i * 2.)));
                            window.paint_quad(fill(g, rgba8(ar, ag, ab, a)).corner_radii(px(i + 1.)));
                        }
                    }
                    window.paint_quad(fill(fb, accent).corner_radii(px(track_r)));
                }
            },
        )
        .absolute()
        .inset_0();

        let mut root = div()
            .id("sbar")
            .relative()
            .flex_1()
            .min_w(px(if look == SliderLook::Plain { 64. } else { 0. }))
            .h(px(h))
            .child(painter);
        if !disabled {
            root = root.cursor_pointer();
        } else {
            root = root.opacity(0.45);
        }
        // Thumb.
        if active && !disabled {
            let (tw, th, round) = if has_wave {
                (3., if dragging { 22. } else { 20. }, 2.)
            } else if dragging {
                (14., 14., 7.)
            } else {
                (12., 12., 6.)
            };
            let cy = if has_wave {
                h / 2.
            } else if look == SliderLook::Seek {
                2.
            } else {
                h / 2.
            };
            root = root.child(
                div()
                    .absolute()
                    .left(gpui::relative(fill_pct / 100.))
                    .top(px(cy - th / 2.))
                    .ml(px(-tw / 2.))
                    .w(px(tw))
                    .h(px(th))
                    .rounded(px(round))
                    .bg(gpui::white())
                    .shadow(vec![crate::ui::shadow(0., 1., 4., black_a(0.45))]),
            );
        }
        if tip_visible {
            let p = tip_pct.clamp(8., 92.) / 100.;
            let label = (self.format)(tip_val);
            root = root.child(
                div()
                    .absolute()
                    .left(gpui::relative(p))
                    .when(!float_seek, |d| d.bottom(gpui::relative(1.)).mb(px(6.)))
                    .when(float_seek, |d| d.top(px(14.)))
                    .child(
                        div()
                            .relative()
                            .left(px(-(label.len() as f32 * 6.5 + 14.) / 2.))
                            .px(px(7.))
                            .py(px(3.))
                            .rounded(px(4.))
                            .bg(hex(0x1c1b19))
                            .text_color(gpui::white())
                            .text_size(px(11.))
                            .line_height(px(14.))
                            .font_weight(crate::ui::fw(550.))
                            .whitespace_nowrap()
                            .shadow(vec![crate::ui::shadow(0., 2., 8., black_a(0.4))])
                            .child(label),
                    ),
            );
        }
        root.on_mouse_down(MouseButton::Left, cx.listener(Self::on_down))
            .on_scroll_wheel(cx.listener(Self::on_wheel))
    }
}

/// Keep a slider entity in step with app state (call during render).
pub fn sync(s: &gpui::Entity<Slider>, cx: &mut App, f: impl FnOnce(&mut Slider)) {
    s.update(cx, |s, _| f(s));
}
