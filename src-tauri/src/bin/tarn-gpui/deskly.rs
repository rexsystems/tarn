//! Lyrics on the desktop: the line being sung, and the next one, floating over
//! other windows with nothing behind them. Pointing at them shows a faint
//! panel to drag, resize and close.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui::{
    canvas, div, point, prelude::*, px, size, AnyElement, AnyWindowHandle, App, Bounds, Context, Entity, Hsla, MouseButton, Pixels, SharedString, Subscription, TextRun, Window,
    WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowKind, WindowOptions,
};

use crate::app::{Tarn, ToastKind};
use crate::desktop::Desktop;
use crate::i18n::tr;
use crate::store;
use crate::theme::rgba8;
use crate::ui;

const W: f32 = 920.;
const H: f32 = 132.;
const KEY_ON: &str = "tarn.deskly";
const KEY_AT: &str = "tarn.deskly.at";
const KEY_SIZE: &str = "tarn.deskly.size";

pub struct DeskLy {
    tarn: Entity<Tarn>,
    size: f32,
    over: bool,
    _subs: Vec<Subscription>,
}

static OPEN: AtomicBool = AtomicBool::new(false);

pub fn is_open() -> bool {
    OPEN.load(Ordering::Relaxed)
}

/// Left open last time.
pub fn restore(cx: &mut App) {
    if store::get::<bool>(KEY_ON).unwrap_or(false) && !is_open() {
        toggle(cx);
    }
}

pub fn toggle(cx: &mut App) {
    let Some(d) = cx.try_global::<Desktop>() else { return };
    if let Some(h) = d.deskly {
        cx.global_mut::<Desktop>().deskly = None;
        store::set(KEY_ON, &false);
        let _ = h.update(cx, |_, window, _| window.remove_window());
        changed(cx);
        return;
    }
    let root = d.root.clone();
    let area = cx.primary_display().map(|d| d.bounds());
    let spot = store::get::<(f32, f32)>(KEY_AT).filter(|(x, y)| {
        // Still on a screen, with something left to grab.
        cx.displays().iter().any(|d| d.bounds().contains(&point(px(x + W / 2.), px(y + H / 2.))))
    });
    let origin = match (spot, area) {
        (Some((x, y)), _) => point(px(x), px(y)),
        // Low and in the middle, clear of a taskbar.
        (None, Some(b)) => point(b.origin.x + (b.size.width - px(W)) / 2., b.origin.y + b.size.height - px(H + 88.)),
        _ => point(px(200.), px(700.)),
    };
    let opts = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin, size: size(px(W), px(H)) })),
        titlebar: None,
        focus: false,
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
        crate::mini::hide_traffic_lights(window);
        cx.new(|cx| DeskLy::new(r, window, cx))
    });
    cx.spawn(async move |cx| match task.await {
        Ok(h) => cx.update(|cx| {
            let h: AnyWindowHandle = h.into();
            cx.global_mut::<Desktop>().deskly = Some(h);
            store::set(KEY_ON, &true);
            changed(cx);
        }),
        Err(e) => {
            eprintln!("desktop lyrics: {e:#}");
            cx.update(|cx| root.update(cx, |t, cx| t.toast(tr("Couldn't open the lyrics window"), ToastKind::Error, 5000, cx)));
        }
    })
    .detach();
}

/// The button in the lyrics panel shows whether it is open.
fn changed(cx: &mut App) {
    let d = cx.global::<Desktop>();
    OPEN.store(d.deskly.is_some(), Ordering::Relaxed);
    let root = d.root.clone();
    root.update(cx, |_, cx| cx.notify());
}

impl DeskLy {
    fn new(tarn: Entity<Tarn>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subs = vec![
            cx.observe(&tarn, |_, _, cx| cx.notify()),
            cx.observe_window_bounds(window, |_, window, _| {
                let b = window.bounds();
                store::set(KEY_AT, &(f32::from(b.origin.x), f32::from(b.origin.y)));
            }),
        ];
        let size = store::get::<f32>(KEY_SIZE).unwrap_or(34.).clamp(20., 52.);
        Self { tarn, size, over: false, _subs: subs }
    }

    fn resize(&mut self, by: f32, cx: &mut Context<Self>) {
        self.size = (self.size + by).clamp(20., 52.);
        store::set(KEY_SIZE, &self.size);
        cx.notify();
    }
}

fn run(len: usize, weight: f32, size: f32, color: Hsla) -> TextRun {
    TextRun { len, font: gpui::Font { weight: ui::fw(weight), ..gpui::font(ui::fam(size)) }, color, background_color: None, underline: None, strikethrough: None }
}

/// One line that reads on any wallpaper: letters with a dark edge, the sung
/// part in full white. `done` is 0..1 of its letters.
fn line(text: &str, mut size: f32, weight: f32, color: Hsla, done: Option<f64>, window: &mut Window) -> AnyElement {
    let room = W - 48.;
    let text: SharedString = text.trim().replace('\n', " ").into();
    let ts = window.text_system().clone();
    let wide = |s: f32| f32::from(ts.shape_line(text.clone(), px(s), &[run(text.len(), weight, s, color)], None).width);
    let full = wide(size);
    if full > room {
        size = (size * room / full).max(15.);
    }
    let shaped = ts.shape_line(text.clone(), px(size), &[run(text.len(), weight, size, color)], None);
    let w = f32::from(shaped.width).ceil() + 1.;
    let lh = (size * 1.35).round();
    // Where the voice is, between two letters.
    let sung = done.map(|p| {
        let marks: Vec<usize> = text.char_indices().map(|(i, _)| i).chain([text.len()]).collect();
        let at = p.clamp(0., 1.) * (marks.len() - 1) as f64;
        let (i, k) = (at.floor() as usize, at.fract() as f32);
        let x = |i: usize| f32::from(shaped.x_for_index(marks[i.min(marks.len() - 1)]));
        x(i) + (x(i + 1) - x(i)) * k
    });
    let layer = |c: Hsla| {
        div()
            .absolute()
            .top_0()
            .left_0()
            .w(px(w))
            .h(px(lh))
            .whitespace_nowrap()
            .text_size(px(size))
            .line_height(px(lh))
            .font_family(ui::fam(size))
            .font_weight(ui::fw(weight))
            .text_color(c)
            .child(text.clone())
    };
    let mut d = div().relative().flex_none().w(px(w)).h(px(lh));
    let e = (size / 22.).max(1.);
    for (dx, dy, a) in [(e, 0., 0.5), (-e, 0., 0.5), (0., e, 0.6), (0., -e, 0.5), (e, e, 0.4), (-e, e, 0.4), (e, -e, 0.3), (-e, -e, 0.3), (0., e * 2.4, 0.3)] {
        d = d.child(layer(rgba8(0, 0, 0, a).into()).left(px(dx)).top(px(dy)));
    }
    d = d.child(layer(color));
    if let Some(x) = sung {
        d = d.child(div().absolute().top_0().left_0().h(px(lh)).w(px(x.max(0.))).overflow_hidden().child(layer(gpui::white())));
    }
    d.into_any_element()
}

impl Render for DeskLy {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tarn = self.tarn.read(cx);
        let playing = tarn.player.playing;
        let st = tarn.ly_now();
        let ly = tarn.lyrics.as_ref().filter(|l| l.synced && !l.lines.is_empty());
        let words = |i: usize| ly.and_then(|l| l.lines.get(i)).map(|l| l.text.trim().to_string()).filter(|t| !t.is_empty());
        let (cur, next) = match (ly, st.active) {
            (Some(_), Some(a)) => (words(a).filter(|_| st.gap_now.is_none()), words(a + 1)),
            (Some(_), None) => (None, words(0)),
            _ => (None, None),
        };
        // Without timed lyrics, the song's name.
        let name = (ly.is_none()).then(|| tarn.player.track.as_ref().map(|t| format!("{} · {}", t.title, ui::artists_line(&t.artists)))).flatten();
        let karaoke = tarn.settings.lyrics_karaoke;
        let timed = ly.is_some();
        if playing && timed {
            window.request_animation_frame();
        }
        // Solid: the dark edge under a see-through letter would grey it.
        let soft: Hsla = gpui::rgb(0xa9b0b8).into();
        let s = self.size;
        let mut col = div().size_full().flex().flex_col().items_center().justify_center().gap(px(4.));
        if let Some(c) = cur {
            col = col.child(line(&c, s, 700., if karaoke { soft } else { gpui::white() }, karaoke.then_some(st.progress), window));
        }
        if let Some(n) = next.or(name) {
            col = col.child(line(&n, (s * 0.62).max(14.), 600., gpui::rgb(0xdfe3e8).into(), None, window));
        }

        let me = cx.entity().downgrade();
        let btn = |id: &'static str, icon: &'static str, label: &'static str, tip: String| {
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .size(px(28.))
                .rounded_full()
                .cursor_pointer()
                .text_color(gpui::white())
                .text_size(px(14.))
                .font_weight(ui::fw(700.))
                .hover(|s| s.bg(rgba8(255, 255, 255, 0.18)))
                .tooltip(ui::tooltip(tip))
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .map(|d| if icon.is_empty() { d.child(label) } else { d.child(ui::icon(icon, 16.)) })
        };
        let bar = self.over.then(|| {
            div()
                .absolute()
                .top(px(6.))
                .right(px(8.))
                .flex()
                .gap(px(2.))
                .child(btn("dl-less", "", "A−", tr("Smaller")).on_click(cx.listener(|this, _, _, cx| this.resize(-4., cx))))
                .child(btn("dl-more", "", "A+", tr("Bigger")).on_click(cx.listener(|this, _, _, cx| this.resize(4., cx))))
                .child(btn("dl-x", "Cancel01Icon", "", tr("Close")).on_click(|_, _, cx| cx.defer(toggle)))
        });
        div()
            .id("deskly")
            .relative()
            .size_full()
            .font_family(ui::FONT)
            .rounded(px(16.))
            .overflow_hidden()
            .when(self.over, |d| d.bg(rgba8(0, 0, 0, 0.45)))
            .window_control_area(gpui::WindowControlArea::Drag)
            .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                this.over = *over;
                cx.notify();
            }))
            // A window under the pointer that loses it without a last move.
            .child(
                canvas(|_, _, _| {}, move |_: Bounds<Pixels>, _, window, cx| {
                    if !window.is_window_hovered() {
                        let _ = me.update(cx, |this, cx| {
                            if this.over {
                                cx.spawn(async move |this, cx| {
                                    cx.background_executor().timer(Duration::from_millis(200)).await;
                                    let _ = this.update(cx, |this: &mut DeskLy, cx| {
                                        this.over = false;
                                        cx.notify();
                                    });
                                })
                                .detach();
                            }
                        });
                    }
                })
                .absolute()
                .size_0(),
            )
            .child(col)
            .children(bar)
    }
}
