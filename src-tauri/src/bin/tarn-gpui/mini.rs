//! Mini player window (Mini.svelte): a small always-on-top player with the
//! cover, title, artists, previous / play / next and a progress line.

use std::time::{Duration, Instant};

use gpui::{
    div, linear_color_stop, linear_gradient, point, prelude::*, px, rgb, size, AnyWindowHandle, App, Bounds,
    Context, Entity, MouseButton, SharedString, Subscription, TextRun, Window, WindowBackgroundAppearance,
    WindowBounds, WindowDecorations, WindowKind, WindowOptions,
};

use crate::app::Tarn;
use crate::desktop::Desktop;
use crate::i18n::tr;
use crate::theme::{fade, rgba8};
use crate::ui::{self, cover, theme, CoverOpts};

const W: f32 = 360.;
const H: f32 = 110.;

pub struct Mini {
    tarn: Entity<Tarn>,
    seen_focus: bool,
    marquee_for: String,
    marquee_epoch: Instant,
    _subs: Vec<Subscription>,
}

/// The in-app mini player button: open it, or bring it forward.
pub fn open_mini(cx: &mut App) {
    toggle_mini(None, cx);
}

/// `at` is set when the tray asks (cursor in physical px, negative when
/// unknown): the window is then a popup, and a second ask closes it.
pub fn toggle_mini(at: Option<(f64, f64)>, cx: &mut App) {
    let Some(d) = cx.try_global::<Desktop>() else { return };
    if let Some((h, popup)) = d.mini {
        let alive = if at.is_some() {
            h.update(cx, |_, window, _| window.remove_window()).is_ok()
        } else {
            h.update(cx, |_, window, _| window.activate_window()).is_ok()
        };
        cx.global_mut::<Desktop>().mini = if alive && at.is_none() { Some((h, popup)) } else { None };
        if alive {
            return;
        }
    }
    let root = cx.global::<Desktop>().root.clone();
    let scale = cx.global::<Desktop>().scale.max(1.);
    let popup = at.is_some();
    let bounds = match at.filter(|(x, _)| *x >= 0.) {
        Some((x, y)) => {
            // Next to the cursor (physical px -> logical px), above it when
            // the tray sits at the bottom.
            let (px_, py_) = (x as f32 / scale, y as f32 / scale);
            let (sw, sh) = cx
                .primary_display()
                .map(|d| {
                    let b = d.bounds();
                    (f32::from(b.size.width), f32::from(b.size.height))
                })
                .unwrap_or((1920., 1080.));
            let x = (px_ - W / 2.).min(sw - W - 8.).max(8.);
            let y = if py_ > sh / 2. { py_ - H - 14. } else { py_ + 14. };
            Bounds { origin: point(px(x.round()), px(y.max(8.).round())), size: size(px(W), px(H)) }
        }
        None => Bounds::centered(None, size(px(W), px(H)), cx),
    };
    let opts = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        kind: WindowKind::PopUp,
        is_resizable: false,
        is_minimizable: false,
        window_decorations: Some(WindowDecorations::Client),
        window_background: WindowBackgroundAppearance::Transparent,
        app_id: Some("tarn".into()),
        app_owns_titlebar_drag: true,
        ..Default::default()
    };
    let r = root.clone();
    let task = cx.open_window(opts, move |window, cx| {
        #[cfg(target_os = "macos")]
        hide_traffic_lights(window);
        cx.new(|cx| Mini::new(r, popup, window, cx))
    });
    cx.spawn(async move |cx| match task.await {
        Ok(h) => cx.update(|cx| {
            let h: AnyWindowHandle = h.into();
            cx.global_mut::<Desktop>().mini = Some((h, popup));
        }),
        Err(e) => {
            eprintln!("mini player: {e:#}");
            cx.update(|cx| {
                root.update(cx, |t, cx| {
                    t.toast(tr("Couldn't open the mini player"), crate::app::ToastKind::Error, 5000, cx)
                })
            });
        }
    })
    .detach();
}

impl Mini {
    fn new(tarn: Entity<Tarn>, popup: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut subs = vec![cx.observe(&tarn, |_, _, cx| cx.notify())];
        if popup {
            subs.push(cx.observe_window_activation(window, |this: &mut Self, window, cx| {
                if window.is_window_active() {
                    this.seen_focus = true;
                } else if this.seen_focus {
                    // The blur that can come before the first focus is ignored.
                    close(window, cx);
                }
            }));
        }
        Self { tarn, seen_focus: false, marquee_for: String::new(), marquee_epoch: Instant::now(), _subs: subs }
    }
}

fn close(window: &mut Window, cx: &mut App) {
    if cx.has_global::<Desktop>() {
        cx.global_mut::<Desktop>().mini = None;
    }
    window.remove_window();
}

fn stop(_: &gpui::MouseDownEvent, _: &mut Window, cx: &mut App) {
    cx.stop_propagation();
}

impl Render for Mini {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let tarn = self.tarn.read(cx);
        let p = &tarn.player;
        let track = p.track.clone();
        let playing = p.playing;
        let pct = if p.duration > 0. { (p.position / p.duration * 100.).min(100.) as f32 } else { 0. };
        let morph = p.xfade.filter(|_| p.xfade_from.is_some()).map(|v| v as f32);
        let from = p.xfade_from.clone();
        let now_cover = tarn.now_cover();

        // Cover, with the crossfade from the outgoing song.
        let cv = 72.;
        let mut cov = div().relative().flex_none().size(px(cv)).rounded(px(8.)).overflow_hidden().bg(t.bg_active);
        let vid = track.as_ref().map(|t| t.id.clone());
        let mut layer_in = div().absolute().inset_0().child(cover(
            CoverOpts { src: now_cover.as_deref(), w: cv, h: cv, radius: 8., round: false, video_id: vid.as_deref() },
            cx,
        ));
        if let (Some(mp), Some(f)) = (morph, from.as_ref()) {
            cov = cov.child(div().absolute().inset_0().opacity(1. - mp).child(cover(
                CoverOpts { src: f.cover.as_deref(), w: cv, h: cv, radius: 8., round: false, video_id: Some(&f.id) },
                cx,
            )));
            layer_in = layer_in.opacity(mp);
        }
        cov = cov.child(layer_in);

        // Title, sliding when it does not fit (10s, holding 14% at each end).
        let title: SharedString =
            track.as_ref().map(|t| t.title.clone()).unwrap_or_else(|| tr("Nothing playing")).into();
        let clip_w = W - 2. - 12. - 14. - cv - 12. - 18.;
        let run = TextRun {
            len: title.len(),
            font: gpui::Font { weight: ui::fw(600.), ..gpui::font(ui::FONT) },
            color: t.text,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let tw = f32::from(window.text_system().shape_line(title.clone(), px(14.), &[run], None).width);
        let key = track.as_ref().map(|t| t.id.clone()).unwrap_or_default();
        if self.marquee_for != key {
            self.marquee_for = key;
            self.marquee_epoch = Instant::now();
        }
        let title_el = div()
            .text_size(px(14.))
            .line_height(px(18.))
            .font_weight(ui::fw(600.))
            .whitespace_nowrap()
            .child(title.clone());
        let clip = if tw > clip_w + 1. {
            let ph = (self.marquee_epoch.elapsed().as_secs_f32() % 10.) / 10.;
            let k = if ph < 0.14 {
                0.
            } else if ph > 0.86 {
                1.
            } else {
                let x = (ph - 0.14) / 0.72;
                if x < 0.5 {
                    2. * x * x
                } else {
                    1. - (-2. * x + 2.).powi(2) / 2.
                }
            };
            if (0.14..0.86).contains(&ph) {
                window.request_animation_frame();
            } else {
                let wait = if ph < 0.14 { (0.14 - ph) * 10. } else { (1. - ph) * 10. };
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Duration::from_secs_f32(wait.max(0.02))).await;
                    let _ = this.update(cx, |_, cx| cx.notify());
                })
                .detach();
            }
            let bg = t.bg_elev;
            div()
                .relative()
                .w(px(clip_w))
                .h(px(18.))
                .overflow_hidden()
                .child(div().absolute().top_0().left(px(k * (clip_w - tw))).child(title_el))
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .right_0()
                        .w(px(18.))
                        .h_full()
                        .bg(linear_gradient(90., linear_color_stop(fade(bg, 0.), 0.), linear_color_stop(bg, 1.))),
                )
                .into_any_element()
        } else {
            div().w(px(clip_w)).overflow_hidden().child(title_el).into_any_element()
        };
        let artists = track.as_ref().map(|t| ui::artists_line(&t.artists)).unwrap_or_default();

        let hover = t.bg_active;
        let btn = |id: &'static str, icon: &'static str, tip: String| {
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .size(px(32.))
                .rounded_full()
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .tooltip(ui::tooltip(tip))
                .occlude().on_mouse_down(MouseButton::Left, stop)
                .child(ui::icon(icon, 20.))
        };
        let (te1, te2, te3) = (self.tarn.clone(), self.tarn.clone(), self.tarn.clone());
        let ctl = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .mt(px(6.))
            .child(btn("m-prev", "PreviousIcon", tr("Previous")).on_click(move |_, _, cx| te1.update(cx, |t, cx| t.prev(cx))))
            .child(
                div()
                    .id("m-pp")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(32.))
                    .rounded_full()
                    .cursor_pointer()
                    .bg(t.text)
                    .text_color(rgb(0x0c0b0a))
                    .tooltip(ui::tooltip(if playing { tr("Pause") } else { tr("Play") }))
                    .occlude().on_mouse_down(MouseButton::Left, stop)
                    .on_click(move |_, _, cx| te2.update(cx, |t, cx| t.toggle_play(cx)))
                    .child(ui::icon(if playing { "PauseIcon" } else { "PlayIcon" }, 20.)),
            )
            .child(btn("m-next", "NextIcon", tr("Next")).on_click(move |_, _, cx| te3.update(cx, |t, cx| t.next(cx))));

        let mid = div()
            .flex_1()
            .min_w_0()
            .pr(px(18.))
            .child(clip)
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(t.text_2)
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(artists),
            )
            .child(ctl);

        let [ar, ag, ab] = t.accent_rgb;
        let accent = rgb(((ar as u32) << 16) | ((ag as u32) << 8) | ab as u32);
        div()
            .id("mini")
            .relative()
            .size_full()
            .flex()
            .items_center()
            .gap(px(12.))
            .pt(px(12.))
            .pr(px(14.))
            .pb(px(14.))
            .pl(px(12.))
            .bg(t.bg_elev)
            .text_color(t.text)
            .font_family(ui::FONT)
            .border_1()
            .border_color(t.line_2)
            .rounded(px(12.))
            .overflow_hidden()
            // Windows moves windows by hit test (start_window_move is a no-op there).
            .window_control_area(gpui::WindowControlArea::Drag)
            .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
            .child(cov)
            .child(mid)
            .child(
                div()
                    .id("m-x")
                    .absolute()
                    .top(px(6.))
                    .right(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(24.))
                    .rounded_full()
                    .cursor_pointer()
                    .opacity(0.6)
                    .hover(move |s| s.bg(hover).opacity(1.))
                    .tooltip(ui::tooltip(tr("Close")))
                    .occlude().on_mouse_down(MouseButton::Left, stop)
                    .on_click(|_, window, cx| close(window, cx))
                    .child(ui::icon("Cancel01Icon", 16.)),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(3.))
                    .bg(rgba8(255, 255, 255, 0.08))
                    .child(div().h_full().w(gpui::relative(pct / 100.)).bg(accent)),
            )
    }
}

/// The mini player is undecorated (`decorations: false`); an untitled AppKit
/// window would still show its (disabled) traffic lights, so hide them.
#[cfg(target_os = "macos")]
pub fn hide_traffic_lights(window: &Window) {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let Ok(h) = HasWindowHandle::window_handle(window) else { return };
    let RawWindowHandle::AppKit(h) = h.as_raw() else { return };
    let view = h.ns_view.as_ptr() as *mut AnyObject;
    unsafe {
        let win: *mut AnyObject = msg_send![view, window];
        if win.is_null() {
            return;
        }
        // NSWindowCloseButton, NSWindowMiniaturizeButton, NSWindowZoomButton
        for kind in 0usize..3 {
            let button: *mut AnyObject = msg_send![win, standardWindowButton: kind];
            if !button.is_null() {
                let _: () = msg_send![button, setHidden: true];
            }
        }
    }
}
