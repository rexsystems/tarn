//! Fullscreen now playing (App.svelte `{#if expanded}` `.np`): the blurred
//! cover backdrop, cover + title, the synced lyrics column, the Up next rail,
//! its own transport dock, the spectrum visualizer and the idle fade.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    canvas, div, img, point, prelude::*, px, size, AnyElement, Bounds, ContentMask, Context, Entity, Hsla, MouseButton,
    MouseMoveEvent, ObjectFit, PathBuilder, Pixels, ScrollHandle, SharedString, Window,
};
use serde_json::json;
use tarn_lib::models::Track;

use crate::app::Tarn;
use crate::covers::{CoverState, Covers};
use crate::i18n::tr;
use crate::panel::{gap_dots, QVariant};
use crate::slider::{fmt_pct, fmt_time, Slider, SliderEvent, SliderLook};
use crate::theme::{black_a, mix, rgba8, white_a, with_alpha, Theme};
use crate::ui::{self, fw, Btn, IconBtn};

/// `npReveal` (open / close fade).
pub const REVEAL_MS: f32 = 460.;
/// Chrome hides after the mouse has been still this long.
const HIDE_MS: u64 = 2500;
/// `--titlebar`
const TB: f32 = 36.;
/// `--np-dock`
const DOCK: f32 = 128.;

/// `cubic-bezier(0.22, 1, 0.36, 1)` (`--ease`).
pub fn ease(x: f32) -> f32 {
    bezier(0.22, 1., 0.36, 1., x)
}

/// CSS `ease` (`cubic-bezier(0.25, 0.1, 0.25, 1)`).
pub fn ease_css(x: f32) -> f32 {
    bezier(0.25, 0.1, 0.25, 1., x)
}

pub fn bezier(x1: f32, y1: f32, x2: f32, y2: f32, x: f32) -> f32 {
    let x = x.clamp(0., 1.);
    if x <= 0. || x >= 1. {
        return x;
    }
    let bx = |t: f32| 3. * (1. - t) * (1. - t) * t * x1 + 3. * (1. - t) * t * t * x2 + t * t * t;
    let by = |t: f32| 3. * (1. - t) * (1. - t) * t * y1 + 3. * (1. - t) * t * t * y2 + t * t * t;
    let (mut lo, mut hi) = (0f32, 1f32);
    let mut t = x;
    for _ in 0..28 {
        t = (lo + hi) / 2.;
        if bx(t) < x {
            lo = t;
        } else {
            hi = t;
        }
    }
    by(t)
}

pub fn cubic_out(p: f32) -> f32 {
    1. - (1. - p.clamp(0., 1.)).powi(3)
}

/// A font size on a 1/4 px grid. Animated text sizes go through this: each distinct
/// size is shaped and rasterized anew (and kept in the glyph atlas), so a size that
/// changes every frame costs a full re-render of those glyphs every frame.
pub fn qsize(px: f32) -> f32 {
    (px * 4.).round() / 4.
}

pub fn lerp(a: f32, b: f32, k: f32) -> f32 {
    a + (b - a) * k
}

/// A CSS transition between two states (0 = off, 1 = on).
#[derive(Clone, Copy)]
pub struct Tw {
    pub on: bool,
    pub t0: Option<Instant>,
    /// Value when the current transition started.
    pub from: f32,
}

impl Tw {
    pub fn new(on: bool) -> Self {
        Tw { on, t0: None, from: if on { 1. } else { 0. } }
    }
    pub fn k_by(&self, ms: f32, f: fn(f32) -> f32) -> f32 {
        let to = if self.on { 1. } else { 0. };
        match self.t0 {
            None => to,
            Some(t0) => lerp(self.from, to, f((t0.elapsed().as_secs_f32() * 1000. / ms).min(1.))),
        }
    }
    /// Eased with `--ease` over `ms`.
    pub fn k(&self, ms: f32) -> f32 {
        self.k_by(ms, ease)
    }
    pub fn running(&self, ms: f32) -> bool {
        self.t0.is_some_and(|t| t.elapsed().as_secs_f32() * 1000. < ms)
    }
    pub fn set(&mut self, on: bool, ms: f32) {
        if on == self.on {
            return;
        }
        self.from = self.k(ms);
        self.on = on;
        self.t0 = Some(Instant::now());
    }
}

/// A value that eases to each new target (`transition: x <ms> <ease>`).
#[derive(Clone, Copy)]
struct Anim {
    from: f32,
    to: f32,
    t0: Option<Instant>,
}

impl Anim {
    fn new(v: f32) -> Self {
        Anim { from: v, to: v, t0: None }
    }
    fn get(&self, ms: f32, f: fn(f32) -> f32) -> f32 {
        match self.t0 {
            None => self.to,
            Some(t0) => lerp(self.from, self.to, f((t0.elapsed().as_secs_f32() * 1000. / ms).min(1.))),
        }
    }
    fn running(&self, ms: f32) -> bool {
        self.t0.is_some_and(|t| t.elapsed().as_secs_f32() * 1000. < ms)
    }
    fn go(&mut self, to: f32, ms: f32, f: fn(f32) -> f32) {
        if (to - self.to).abs() < 0.01 {
            return;
        }
        self.from = self.get(ms, f);
        self.to = to;
        self.t0 = Some(Instant::now());
    }
    fn jump(&mut self, to: f32) {
        *self = Anim::new(to);
    }
}

pub struct NpUi {
    pub seek: Entity<Slider>,
    pub vol: Entity<Slider>,
    pub ll_size: Entity<Slider>,
    pub ll_dim: Entity<Slider>,
    /// Open / close fade (`npReveal`).
    pub reveal: Tw,
    /// First-open choreography (`.np.entering`, ~620ms).
    enter_t0: Option<Instant>,
    /// Chrome hidden (`.app.np-idle`).
    pub idle: Tw,
    hide_gen: u64,
    last_mouse: (f32, f32),
    was_active: bool,
    /// Skip slide (`np-slide-next/prev`).
    slide: Option<(f32, Instant)>,
    prev_id: String,
    prev_index: usize,
    // lyrics column
    pub ly_scroll: ScrollHandle,
    ly_key: Option<(bool, usize)>,
    ly_center: bool,
    ly_focus: Rc<Cell<Option<Bounds<Pixels>>>>,
    ly_anim: Option<crate::panel::LyAnim>,
    ly_col: (f32, f32),
    ly_hover: bool,
    /// Line rows (index → top, height in window coordinates) of the last frame.
    ly_rows: Rc<RefCell<HashMap<usize, (f32, f32)>>>,
    /// The active line as last laid out, and when it changed (for the 0.6/0.7s transitions).
    ly_act: (Option<usize>, Option<usize>, Instant),
    // queue rail
    pub q_scroll: ScrollHandle,
    q_hover: bool,
    q_last: Option<(usize, usize)>,
    q_glide: Option<(f32, f32, Instant, f32)>,
    q_rows: Rc<RefCell<Vec<(usize, f32, f32)>>>,
    list_top: Rc<Cell<f32>>,
    pill_y: Anim,
    pill_h: Anim,
    pill_on: bool,
    // visualizer
    viz: Rc<RefCell<Vec<f32>>>,
    viz_busy: bool,
    viz_last: Instant,
    viz_on: bool,
    /// Lyrics look popover open.
    pub ll_open: bool,
    pub ll_pick: Option<crate::llook::Pick>,
    /// Lyrics rail shown (for the `.np-queue` slide-in).
    q_tw: Tw,
    /// Full-stage lyric styles.
    pub lyx: crate::lyx::LyxUi,
    pub bgv: crate::bgv::BgvUi,
}

impl Tarn {
    pub fn init_np(cx: &mut Context<Self>) -> NpUi {
        let seek = cx.new(|_| {
            let mut s = Slider::new(SliderLook::NpSeek);
            s.show_tip = true;
            s.format = fmt_time;
            s
        });
        let vol = cx.new(|_| {
            let mut s = Slider::new(SliderLook::Plain);
            s.max = 1.;
            s.step = 0.01;
            s.live = true;
            s.wheel = true;
            s.show_tip = true;
            s.scrub_tip = false;
            s.format = fmt_pct;
            s
        });
        let ll_size = cx.new(|_| {
            let mut s = Slider::new(SliderLook::Plain);
            s.max = 80.;
            s.live = true;
            s
        });
        let ll_dim = cx.new(|_| {
            let mut s = Slider::new(SliderLook::Plain);
            s.max = 80.;
            s.live = true;
            s
        });
        cx.subscribe(&seek, |this: &mut Self, _, ev: &SliderEvent, cx| {
            if let SliderEvent::Change(v) = ev {
                this.commit_seek(*v as f64, cx);
            }
        })
        .detach();
        cx.subscribe(&vol, |this: &mut Self, _, ev: &SliderEvent, cx| {
            if let SliderEvent::Input(v) = ev {
                this.set_volume_precise(*v, cx);
            }
        })
        .detach();
        cx.subscribe(&ll_size, |this: &mut Self, _, ev: &SliderEvent, cx| match ev {
            SliderEvent::Input(v) => {
                this.settings.lyrics_size = (v.round() + 70.) as f64;
                cx.notify();
            }
            SliderEvent::Change(v) => {
                this.settings.lyrics_size = (v.round() + 70.) as f64;
                this.save_settings(cx);
            }
            #[allow(unreachable_patterns)]
            _ => {}
        })
        .detach();
        cx.subscribe(&ll_dim, |this: &mut Self, _, ev: &SliderEvent, cx| match ev {
            SliderEvent::Input(v) => {
                this.settings.bg_video_dim = v.round() as f64;
                cx.notify();
            }
            SliderEvent::Change(v) => {
                this.settings.bg_video_dim = v.round() as f64;
                this.save_settings(cx);
            }
            #[allow(unreachable_patterns)]
            _ => {}
        })
        .detach();
        NpUi {
            seek,
            vol,
            ll_size,
            ll_dim,
            reveal: Tw::new(false),
            enter_t0: None,
            idle: Tw::new(false),
            hide_gen: 0,
            last_mouse: (f32::NAN, f32::NAN),
            was_active: true,
            slide: None,
            prev_id: String::new(),
            prev_index: 0,
            ly_scroll: ScrollHandle::new(),
            ly_key: None,
            ly_center: false,
            ly_focus: Rc::new(Cell::new(None)),
            ly_anim: None,
            ly_col: (-1., -1.),
            ly_hover: false,
            ly_rows: Rc::new(RefCell::new(HashMap::new())),
            ly_act: (None, None, Instant::now() - Duration::from_secs(5)),
            q_scroll: ScrollHandle::new(),
            q_hover: false,
            q_last: None,
            q_glide: None,
            q_rows: Rc::new(RefCell::new(vec![])),
            list_top: Rc::new(Cell::new(0.)),
            pill_y: Anim::new(0.),
            pill_h: Anim::new(0.),
            pill_on: false,
            viz: Rc::new(RefCell::new(vec![0.; 64])),
            viz_busy: false,
            viz_last: Instant::now(),
            viz_on: false,
            ll_open: false,
            ll_pick: None,
            q_tw: Tw::new(false),
            lyx: Default::default(),
            bgv: Default::default(),
        }
    }

    // ---- open / close / idle ------------------------------------------------------------

    pub fn np_opened(&mut self, cx: &mut Context<Self>) {
        self.np.reveal.set(true, REVEAL_MS);
        self.np.enter_t0 = Some(Instant::now());
        self.np.idle = Tw::new(false);
        self.np_show = true;
        self.np.ly_key = None;
        self.np.ly_col = (-1., -1.);
        self.np.ly_anim = None;
        self.np.q_last = None;
        self.np.q_glide = None;
        self.np.pill_on = false;
        self.np.slide = None;
        self.np.q_tw = Tw::new(self.queue_on);
        self.np.prev_id = self.player.track.as_ref().map(|t| t.id.clone()).unwrap_or_default();
        self.np.prev_index = self.player.index;
        self.np.last_mouse = (f32::NAN, f32::NAN);
        self.np_arm_hide(cx);
    }

    pub fn np_closed(&mut self, cx: &mut Context<Self>) {
        self.np.reveal.set(false, REVEAL_MS);
        self.np.ll_open = false;
        self.np.hide_gen += 1;
        // The layer stays through the fade-out (onoutroend), with a safety timer.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(REVEAL_MS as u64 + 30)).await;
            let _ = this.update(cx, |this, cx| {
                if !this.expanded && this.np_layer {
                    this.np_layer = false;
                    this.np_show = true;
                    this.np.idle = Tw::new(false);
                    this.np_viz_set(false, cx);
                    this.bgv_sync(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn np_set_show(&mut self, show: bool) {
        self.np_show = show;
        self.np.idle.set(!show, 600.);
    }

    /// `armNpHide`: show the chrome, hide it again after 2.5s of stillness.
    fn np_arm_hide(&mut self, cx: &mut Context<Self>) {
        self.np.hide_gen += 1;
        if !self.np.was_active {
            self.np_set_show(false);
            return;
        }
        self.np_set_show(true);
        if !self.expanded {
            return;
        }
        let g = self.np.hide_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(HIDE_MS)).await;
            let _ = this.update(cx, |this, cx| {
                if this.np.hide_gen == g && this.expanded {
                    this.np_set_show(false);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn np_mouse_move(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        let (lx, ly) = self.np.last_mouse;
        let moved = !((x - lx).abs() < 3. && (y - ly).abs() < 3.);
        self.np.last_mouse = (x, y);
        if moved && self.expanded && self.np.was_active {
            self.np_arm_hide(cx);
            cx.notify();
        }
    }

    fn np_viz_set(&mut self, on: bool, cx: &mut Context<Self>) {
        if on != self.np.viz_on {
            self.np.viz_on = on;
            self.send("set_visualizer", json!({ "on": on }), cx);
            if !on {
                self.np.viz.borrow_mut().iter_mut().for_each(|x| *x = 0.);
            }
        }
    }

    fn np_viz_tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.request_animation_frame();
        if self.np.viz_last.elapsed() < Duration::from_millis(28) {
            return;
        }
        self.np.viz_last = Instant::now();
        if !self.player.playing {
            for x in self.np.viz.borrow_mut().iter_mut() {
                *x *= 0.88;
            }
            return;
        }
        if self.np.viz_busy {
            return;
        }
        self.np.viz_busy = true;
        self.call::<Option<Vec<f32>>>("viz_frame", json!({ "bands": 64 }), cx, |this, r, _| {
            this.np.viz_busy = false;
            if let Ok(Some(b)) = r {
                if b.len() == 64 {
                    let mut v = this.np.viz.borrow_mut();
                    for (i, x) in v.iter_mut().enumerate() {
                        let n = b[i];
                        *x = if n > *x { *x * 0.35 + n * 0.65 } else { *x * 0.86 + n * 0.14 };
                    }
                }
            }
        });
    }

    /// Titlebar fade while the fullscreen player is up (`.tb-fade`).
    pub fn np_titlebar_alpha(&self) -> f32 {
        1. - self.np.idle.k(550.)
    }

    /// The fullscreen layer covers the window completely (main need not paint).
    pub fn np_opaque(&self) -> bool {
        self.np_layer && self.expanded && !self.np.reveal.running(REVEAL_MS)
    }

    // ---- render -------------------------------------------------------------------------

    pub fn render_np_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = ui::theme(cx).np();
        let vp = window.viewport_size();
        let (w, h) = (f32::from(vp.width), f32::from(vp.height));
        self.win_w = w;
        self.win_h = h;
        let vmin = w.min(h);

        // An unfocused window keeps the chrome hidden.
        // (TARN_FORCE_ACTIVE: headless test displays have no window manager to focus us.)
        let active = window.is_window_active() || force_active();
        if active != self.np.was_active {
            self.np.was_active = active;
            if self.expanded {
                if active {
                    self.np.last_mouse = (f32::NAN, f32::NAN);
                    self.np_arm_hide(cx);
                } else {
                    self.np.hide_gen += 1;
                    self.np_set_show(false);
                }
            }
        }

        // Skip slide (keyed stage).
        let id = self.player.track.as_ref().map(|t| t.id.clone()).unwrap_or_default();
        if !id.is_empty() && !self.np.prev_id.is_empty() && id != self.np.prev_id {
            let dir = if self.player.index < self.np.prev_index { -1. } else { 1. };
            let morphing = self.player.xfade.is_some() && self.player.xfade_from.is_some();
            self.np.slide = if morphing || self.settings.crossfade || self.settings.automix { None } else { Some((dir, Instant::now())) };
        }
        if !id.is_empty() {
            self.np.prev_id = id;
        }
        self.np.prev_index = self.player.index;

        let reveal = self.np.reveal.k_by(REVEAL_MS, cubic_out);
        let ik = self.np.idle.k(600.);
        let ik55 = self.np.idle.k(550.);
        let ik45 = self.np.idle.k(450.);
        let mut animating = self.np.reveal.running(REVEAL_MS) || self.np.idle.running(600.);
        let enter = self.np.enter_t0.map(|t0| t0.elapsed().as_secs_f32() * 1000.);
        if enter.is_some_and(|e| e > 660.) {
            self.np.enter_t0 = None;
        } else if enter.is_some() {
            animating = true;
        }
        let ent = |delay: f32, dur: f32| -> f32 { enter.map(|e| ease(((e - delay) / dur).clamp(0., 1.))).unwrap_or(1.) };

        let lyrics_mode = self.lyrics_on;
        let ly_ok = self.lyrics.as_ref().is_some_and(|l| l.synced && !l.lines.is_empty());
        let ly_on = lyrics_mode && self.lyrics_ok && ly_ok;
        let immersive = ly_on && self.settings.lyrics_style != "classic";
        let q_on = self.queue_on;
        self.np.q_tw.set(q_on, 420.);
        let viz_mode = self.settings.visualizer.clone();
        let viz_wanted = self.np_layer && self.player.track.is_some() && (viz_mode == "bars" || viz_mode == "wave");
        self.np_viz_set(viz_wanted, cx);

        // ---- layout (app.css .np-in / .np-art / ...) at the visible and idle ends ----
        // The karaoke score takes the bottom of the stage.
        let sh = h - self.lane_h();
        let l = np_layout(w, sh, w.min(sh), ly_on, q_on, (self.settings.lyrics_size / 100.) as f32, ik);

        let mut root = div()
            .id("np")
            .absolute()
            .inset_0()
            .overflow_hidden()
            .bg(t.bg)
            .text_color(t.text)
            .opacity(reveal)
            .on_scroll(cx.listener(|this, e: &gpui::ScrollEvent, window, cx| {
                if this.np.ly_hover || this.np.q_hover {
                    return;
                }
                let dy = f32::from(e.delta.pixel_delta(window.line_height()).y);
                this.nudge_volume(dy, e.modifiers.shift, cx);
            }));

        // Real pointer movement anywhere brings the chrome back.
        let ent_w = cx.entity().downgrade();
        root = root.child(
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let e = ent_w.clone();
                    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                        if phase == gpui::DispatchPhase::Bubble {
                            if let Some(s) = e.upgrade() {
                                s.update(cx, |s, cx| s.np_mouse_move(f32::from(ev.position.x), f32::from(ev.position.y), cx));
                            }
                        }
                    });
                },
            )
            .absolute()
            .size_0(),
        );

        self.bgv_sync(cx);
        // Video showing: the backdrop and the veil step aside (.7s ease).
        let vk = self.np.bgv.fade.k_by(700., ease_css);
        if let Some(track) = self.player.track.clone() {
            // ---- blurred backdrop (.np-bg: 144% box, blur 56px, saturate 1.08, opacity .48) ----
            if let Some(src) = self.now_cover() {
                let s = ((1.44 * w.max(h)) / 128.).ceil() * 128.;
                let covers = cx.global::<Covers>().clone();
                if let CoverState::Ready(p) = covers.blurred_ex(&src, s, 56., 1.08, 1., cx) {
                    let full = s + 6. * 56.;
                    root = root.child(
                        div()
                            .absolute()
                            .left(px(w / 2. - full / 2.))
                            .top(px(h / 2. - full / 2.))
                            .size(px(full))
                            .opacity(0.48 * (1. - vk))
                            .child(img(p.to_path_buf()).size_full().object_fit(ObjectFit::Fill)),
                    );
                }
            }
            // ---- music video (BgVideo) ----
            if let Some(v) = self.render_bgv(h, window) {
                root = root.child(v);
            }
            // ---- shade ----
            root = root.child(div().absolute().inset_0().bg(rgba8(12, 11, 10, 0.46)).opacity(ent(0., 500.) * (1. - vk)));
            // ---- visualizer ----
            if viz_wanted {
                self.np_viz_tick(window, cx);
                let (vh, vo, bottom) = if ly_on || q_on {
                    let hv = (0.16 * h).min(160.);
                    (hv, 0.16, lerp(DOCK, 0., ik55))
                } else {
                    (lerp((0.22 * h).min(220.), (0.28 * h).min(280.), ik55), lerp(0.55, 0.7, ik45), lerp(DOCK, 0., ik55))
                };
                let e = ent(40., 550.);
                let levels = self.np.viz.clone();
                let wave = viz_mode == "wave";
                let rgb = t.accent_rgb;
                let alpha = vo * e;
                root = root.child(
                    canvas(|_, _, _| {}, move |b, _, window, _| paint_viz(window, b, &levels.borrow(), wave, rgb, alpha))
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom(px(bottom - (1. - e) * 0.18 * vh))
                        .h(px(vh)),
                );
            }

            // ---- stage ----
            let mut dx = 0.;
            let mut op = 1.;
            if let Some((dir, t0)) = self.np.slide {
                let p = t0.elapsed().as_secs_f32() * 1000. / 480.;
                if p >= 1. {
                    self.np.slide = None;
                } else {
                    let e = ease(p);
                    dx = dir * 56. * (1. - e);
                    op = e;
                    animating = true;
                }
            }
            let mut inner = div()
                .absolute()
                .top_0()
                .h(px(sh))
                .left(px(dx))
                .w(px(w))
                .opacity(op)
                .pt(px(l.pad.0))
                .pb(px(l.pad.1))
                .pl(px(l.pad.2))
                .pr(px(l.pad.3))
                .flex()
                .flex_row()
                .justify_center()
                .gap(px(l.gap));
            if immersive {
                // `.np.has-lyrics.lyx-on .np-in`: a column, header over the stage.
                let side = (0.05 * w).clamp(24., 80.);
                let right = if q_on { (0.36 * w).min(340.) } else { side };
                let (pt, pb) = (lerp(TB + 14., 28., ik), lerp(DOCK + 8., 32., ik));
                let head_k = 1. - ik;
                let trk = track.clone();
                let cover = self.now_cover();
                let head = div()
                    .id("lyx-head")
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .min_w_0()
                    .max_w(px((w - side - right - 72.).max(0.)))
                    .h(px(52. * head_k))
                    .overflow_hidden()
                    .opacity(head_k)
                    .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                        this.context_track(e.position, trk.clone(), cx);
                    }))
                    .child(
                        div()
                            .flex_none()
                            .size(px(52.))
                            .rounded(px(10.))
                            .overflow_hidden()
                            .bg(t.bg_elev)
                            .shadow(vec![ui::shadow(0., 8., 24., black_a(0.4))])
                            .child(np_cover(cover.as_deref(), &track.id, 52., 10., cx)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(div().truncate().text_size(px(15.)).line_height(px(20.)).font_weight(fw(700.)).text_color(gpui::white()).child(track.title.clone()))
                            .child(div().truncate().text_size(px(13.)).line_height(px(18.)).text_color(white_a(0.62)).child(track.artists.join(", "))),
                    );
                inner = div()
                    .absolute()
                    .top_0()
                    .h(px(sh))
                    .left(px(dx))
                    .w(px(w))
                    .opacity(op)
                    .pt(px(pt))
                    .pb(px(pb))
                    .pl(px(side))
                    .pr(px(right))
                    .flex()
                    .flex_col()
                    .items_stretch()
                    .justify_start()
                    .gap(px((0.016 * h).clamp(10., 18.)))
                    .child(head)
                    .child(self.render_lyx(&track, &t, w, sh, window, cx));
                if self.np.idle.running(600.) {
                    animating = true;
                }
            } else {
                // Video showing, no lyrics, wide window: the cover shrinks and
                // slides left so the video is not hidden behind it.
                let aside = !ly_on && w > 820. && self.np.bgv.shown();
                self.np.bgv.aside.set(aside, 600.);
                let mk = self.np.bgv.aside.k(600.);
                if self.np.bgv.aside.running(600.) {
                    animating = true;
                }
                let mut l2 = l.clone();
                if !ly_on && w > 820. {
                    l2.art = lerp(l.art, (0.28 * vmin).min(240.), mk);
                    l2.art_r = lerp(l.art_r, 18., mk);
                    if aside {
                        // max-width: none -> min(280px, 30vw) does not interpolate.
                        l2.meta_maxw = l.meta_maxw.min((0.3 * w).min(280.));
                    }
                }
                let main = self.np_main(&track, &l2, ik, ent(0., 580.), ent(50., 580.), ly_on, lyrics_mode, &t, window, cx);
                let main = div().relative().left(px(-0.27 * w * mk)).child(main);
                if ly_on {
                    inner = inner.items_stretch().child(div().flex().flex_none().items_center().child(main));
                    inner = inner.child(self.np_lyrics(&l, sh, &t, window, cx));
                } else {
                    inner = inner.items_center().child(main);
                }
            }
            root = root.child(inner);
        }

        // ---- close button ----
        let close_right = if q_on { 20. + (0.34 * w).min(320.) + 12. } else { 16. };
        let (hov, c2, c1) = (t.bg_hover, t.text_2, t.text);
        root = root.child(
            div()
                .id("np-close")
                .absolute()
                .top(px(TB + 10.))
                .right(px(close_right))
                .size(px(48.))
                .rounded(px(12.))
                .flex()
                .items_center()
                .justify_center()
                .text_color(c2)
                .opacity(1. - ik55)
                .when(ik55 < 0.5, |d| {
                    d.cursor_pointer()
                        .hover(move |s| s.bg(hov).text_color(c1))
                        .tooltip(ui::tooltip(tr("Close")))
                        .on_click(cx.listener(|this, _, _, cx| this.close_expanded(cx)))
                })
                .child(ui::icon("Cancel01Icon", 26.)),
        );

        // ---- karaoke score ----
        if let Some(lane) = self.render_lane(w, lerp(DOCK, 14., ik55), &t) {
            animating = true;
            root = root.child(lane);
        }

        // ---- queue rail ----
        let qk = self.np.q_tw.k_by(420., cubic_out);
        if q_on || qk > 0.001 {
            if self.np.q_tw.running(420.) {
                animating = true;
            }
            root = root.child(self.np_queue(w, qk, ik45, ik55, &t, window, cx));
        }

        // ---- dock ----
        if ik55 < 0.999 {
            root = root.child(self.np_dock(w, ik55, &t, window, cx));
        }

        if animating {
            window.request_animation_frame();
        }
        root.into_any_element()
    }

    // ---- cover + title ------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    fn np_main(
        &mut self,
        track: &Track,
        l: &NpLayout,
        ik: f32,
        art_in: f32,
        meta_in: f32,
        ly_on: bool,
        lyrics_mode: bool,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let _ = window;
        let morph = self.player.xfade.filter(|_| self.player.xfade_from.is_some()).map(|p| p as f32);
        let from = self.player.xfade_from.clone();
        let now_cover = self.now_cover();

        // Art: fixed box, the image scaled inside for the entering pop (.94 → 1).
        let a = l.art;
        let s = lerp(0.94, 1., art_in);
        let shadow = ui::shadow(0., 28., lerp(72., 80., ik), black_a(lerp(0.48, 0.55, ik)));
        let mut art = div()
            .relative()
            .flex_none()
            .size(px(a))
            .rounded(px(l.art_r))
            .bg(t.bg_elev)
            .shadow(vec![shadow])
            .opacity(art_in)
            .top(px((1. - art_in) * 22.));
        let r = l.art_r;
        let layer = |src: Option<&str>, vid: &str, op: f32, cx: &mut Context<Self>| {
            div()
                .absolute()
                .left(px(a * (1. - s) / 2.))
                .top(px(a * (1. - s) / 2.))
                .size(px(a * s))
                .opacity(op)
                .child(np_cover(src, vid, a * s, r, cx))
        };
        if let (Some(mp), Some(f)) = (morph, from.as_ref()) {
            let fc = f
                .cover
                .clone()
                .or_else(|| self.player.queue.iter().find(|x| x.id == f.id && x.cover.is_some()).and_then(|x| x.cover.clone()));
            let fc = crate::covers::cover_for(&f.id, fc.as_deref());
            art = art.child(layer(fc.as_deref(), &f.id, 1. - mp, cx));
            art = art.child(layer(now_cover.as_deref(), &track.id, if mp < 0.03 { 0. } else { mp }, cx));
        } else {
            art = art.child(layer(now_cover.as_deref(), &track.id, 1., cx));
        }
        if let Some(v) = self.vol_hud {
            art = art.child(
                div()
                    .absolute()
                    .inset_0()
                    // 12px, clipped by the art's own corners (overflow: hidden).
                    .rounded(px(l.art_r.max(12.)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgba8(12, 11, 10, 0.62))
                    .text_color(t.text)
                    .child(ui::spaced(format!("{v}%"), 42., 51., 700., t.text, -0.04, cx)),
            );
        }

        // Meta.
        let maxw = l.meta_maxw;
        let h1 = l.h1;
        let meta_el = |title: &str, artists: Vec<AnyElement>, miss: Option<AnyElement>| {
            let mut m = div()
                .flex()
                .flex_col()
                .items_center()
                .w_full()
                .child(ui::para(title.to_string(), h1, (h1 * 1.15).round(), 750., t.text).ls_em(-0.03).centered())
                .child(div().mt(px(8.)).flex().flex_wrap().justify_center().text_size(px(18.)).line_height(px(24.)).text_color(t.text_2).children(artists));
            if let Some(mi) = miss {
                m = m.child(mi);
            }
            m
        };
        let mut arts: Vec<AnyElement> = vec![];
        for (k, a) in track.artists.iter().enumerate() {
            if k > 0 {
                arts.push(div().child(", ").into_any_element());
            }
            let aid = track.artist_ids.get(k).cloned().unwrap_or_default();
            let name = a.clone();
            arts.push(
                div()
                    .id(("np-art", k))
                    .cursor_pointer()
                    .hover(|s| s.underline())
                    .on_click(cx.listener(move |this, _, _, cx| this.open_now_artist(&aid, &name, cx)))
                    .child(a.clone())
                    .into_any_element(),
            );
        }
        let miss = if lyrics_mode && self.lyrics_ready && !ly_on {
            let wh = self.whisper_block(crate::wgen::Look::np(t), cx);
            let job = self.ly_job().is_some_and(|j| j.running());
            let mut m = div().mt(px(14.)).flex().flex_col().items_center().gap(px(12.));
            if !job {
                m = m.child(ui::txt(14., 18., 500., rgba8(245, 243, 240, 0.42)).child(tr("No synced lyrics for this track")));
            }
            Some(m.children(wh).into_any_element())
        } else {
            None
        };
        let in_layer = meta_el(&track.title, arts, miss);
        let mut stack = div().relative().w_full().max_w(px(maxw)).min_w_0();
        if let (Some(mp), Some(f)) = (morph, from.as_ref()) {
            let out_arts = vec![div().child(f.artists.join(", ")).into_any_element()];
            stack = stack
                .min_h(px(4.6 * h1))
                .child(div().absolute().top_0().left_0().w_full().opacity(1. - mp).child(meta_el(&f.title, out_arts, None)))
                .child(in_layer.opacity(if mp < 0.03 { 0. } else { mp }));
        } else {
            stack = stack.child(in_layer);
        }
        let meta = div()
            .relative()
            .w_full()
            .flex()
            .justify_center()
            .opacity(meta_in)
            .top(px((1. - meta_in) * 16. + ik * 6.))
            .child(stack);

        div()
            .id("np-main")
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(l.main_gap))
            .min_w_0()
            .when(ly_on, |d| d.max_w(px(l.main_maxw)))
            .when(!ly_on, |d| d.w(px(l.meta_maxw.max(a))))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, e: &gpui::MouseDownEvent, _, cx| {
                    if let Some(t) = this.player.track.clone() {
                        this.context_track(e.position, t, cx);
                    }
                }),
            )
            .child(art)
            .child(meta)
            .into_any_element()
    }

    // ---- lyrics column ------------------------------------------------------------------

    fn np_lyrics(&mut self, l: &NpLayout, h: f32, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(lyr) = self.lyrics.clone() else { return div().into_any_element() };
        self.ly_tr_tick(cx);
        let st = self.ly_now();
        if self.player.playing {
            window.request_animation_frame();
        }
        let s = &self.settings;
        let (blur, upper, center, glow, karaoke) = (s.lyrics_blur, s.lyrics_upper, s.lyrics_align == "center", s.lyrics_glow, s.lyrics_karaoke);
        let custom = s.lyrics_color.as_deref().and_then(crate::theme::parse_hex).map(|c| rgba8(c[0], c[1], c[2], 1.));
        let family = ly_family(&s.lyrics_font, window);
        let size_ = l.ly_font;
        let lh = (size_ * 1.4).floor();

        // Follow: centre the focus element when it changes; pin on resize.
        let key = if let Some(g) = st.gap_now { Some((true, g)) } else { st.active.map(|a| (false, a)) };
        if key.is_some() && key != self.np.ly_key {
            self.np.ly_key = key;
            self.np.ly_center = true;
            self.np.ly_focus.set(None);
        }
        let cb = self.np.ly_scroll.bounds().size;
        let col = (f32::from(cb.width), f32::from(cb.height));
        let resized = col.1 > 0. && ((col.0 - self.np.ly_col.0).abs() > 0.5 || (col.1 - self.np.ly_col.1).abs() > 0.5);
        if resized {
            self.np.ly_col = col;
            // The lines rewrap: measure again next frame before pinning.
            window.request_animation_frame();
        }
        self.np_ly_follow(resized, window);

        // Line transitions (colour .6s, transform/filter .7s).
        let active = if st.gap_now.is_some() { None } else { st.active };
        if active != self.np.ly_act.1 {
            self.np.ly_act = (self.np.ly_act.1, active, Instant::now());
        }
        let (prev_a, _, t0) = self.np.ly_act;
        let el = t0.elapsed().as_secs_f32() * 1000.;
        let k6 = ease((el / 600.).min(1.));
        let k7 = ease((el / 700.).min(1.));
        if el < 700. {
            window.request_animation_frame();
        }
        let act_any = st.active;
        let dval = |i: usize, a: Option<usize>| -> f32 {
            match a {
                None => 3.,
                Some(a) => (i as i64 - a as i64).unsigned_abs().min(4) as f32,
            }
        };

        let vb = self.np.ly_scroll.bounds();
        let (ctop, ch) = (f32::from(vb.top()), f32::from(vb.size.height));
        let rows = self.np.ly_rows.clone();
        let prev_rows = rows.borrow().clone();
        rows.borrow_mut().clear();
        let focus = self.np.ly_focus.clone();
        let pad = 0.42 * h;
        let mut col = div().w_full().flex().flex_col().pt(px(pad)).pb(px(pad)).pl(px(4.)).pr(px(8.));
        let base_c = rgba8(245, 243, 240, 0.28);
        let past_c = rgba8(245, 243, 240, 0.42);
        let on_c = custom.unwrap_or(t.text);
        for (i, ln) in lyr.lines.iter().enumerate() {
            if self.settings.lyrics_dots && st.gaps.get(i).copied().flatten().is_some() {
                let on = st.gap_now == Some(i);
                let mut g = gap_dots(on, if on { st.gap_p } else { 0. }, t.text);
                if on {
                    let f = focus.clone();
                    g = g.child(canvas(move |b, _, _| f.set(Some(b)), |_, _, _, _| {}).absolute().inset_0());
                }
                col = col.child(g);
            }
            let on = active == Some(i);
            let was_on = prev_a == Some(i);
            let past = act_any.is_some_and(|a| i < a || (i == a && st.gap_now.is_some()));
            let stat = ln.start_ms.is_none();
            // depth of field: --d with a 0.7s transition
            let d_now = if on { 0. } else if past && act_any == Some(i) { 1. } else { dval(i, act_any).max(if past { 1. } else { 0. }) };
            let d_prev = if was_on { 0. } else { dval(i, prev_a.or(act_any)) };
            let d = lerp(d_prev, d_now, k7);
            let sc = lerp(if was_on { 1. } else { 0. }, if on { 1. } else { 0. }, k7);
            let col_now = if on { on_c } else if past { past_c } else { base_c };
            let col_prev = if was_on { on_c } else { col_now };
            let color = mix(col_now, col_prev, k6);
            let weight = if on { 700. } else { 550. };
            // mask-image: fade near the column's top and bottom 10%.
            let mask = prev_rows.get(&i).map(|(top, hh)| {
                if ch <= 0. {
                    return 1.;
                }
                let f = (top + hh / 2. - ctop) / ch;
                (f / 0.1).min((1. - f) / 0.1).clamp(0., 1.)
            });
            let mut alpha = if blur { 1. - d * 0.12 } else { 1. };
            if !blur {
                alpha = 1. - d * 0.12;
            }
            alpha *= mask.unwrap_or(1.);
            let text = if upper { ln.text.to_uppercase() } else { ln.text.clone() };
            let text = if text.is_empty() { " ".to_string() } else { text };
            let kara = on && karaoke;
            let body = |sz: f32, lh: f32, c: Hsla| -> AnyElement {
                let base = div()
                    .w_full()
                    .text_size(px(sz))
                    .line_height(px(lh))
                    .font_family(family.clone())
                    .font_weight(fw(weight))
                    .text_color(c)
                    .when(center, |d| d.text_center());
                if kara {
                    base.child(karaoke_np(&text, st.progress, c, t, glow, center, sz, lh)).into_any_element()
                } else {
                    base.child(text.clone()).into_any_element()
                }
            };
            let lw = 0.9;
            let mut line = div()
                .id(SharedString::from(format!("nly{i}")))
                .relative()
                .w(gpui::relative(lw))
                .when(center, |d| d.mx_auto())
                .mb(px(14.))
                .opacity(alpha);
            // `transform: scale(1 → 1.1)` from the left (or centre) edge. The size is
            // kept on a 1/4 px grid: every new size is a new set of glyphs to shape
            // and rasterize, and a continuous size did that every frame.
            let scale = qsize(size_ * (1. + 0.1 * sc)) / size_;
            let shift = 4. * sc;
            let blur_r = if blur { d * 0.55 } else { 0. };
            // filter: blur() — a soft halo from offset copies (see below).
            let halo = blur_r > 0.05;
            // Lines well outside the column only need their box: drawing them (five
            // copies each with the blur) was most of the cost of a frame.
            let seen = prev_rows.get(&i).is_none_or(|(top, hh)| ch <= 0. || (top + hh >= ctop - ch * 0.5 && *top <= ctop + ch * 1.5));
            let copies = |sz: f32, lh: f32| -> Vec<AnyElement> {
                let r = blur_r * 1.3;
                [(-r, 0.), (r, 0.), (0., -r), (0., r)]
                    .into_iter()
                    .map(|(ox, oy)| div().absolute().top(px(oy)).left(px(ox)).w_full().opacity(0.26).child(body(sz, lh, color)).into_any_element())
                    .collect()
            };
            if !seen {
                line = line.child(div().invisible().child(body(size_, lh, color)));
            } else if scale <= 1.0001 {
                // Not scaled: the text itself keeps the box (no hidden layout copy).
                if halo {
                    line = line.children(copies(size_, lh)).child(div().opacity(0.62).child(body(size_, lh, color)));
                } else {
                    line = line.child(body(size_, lh, color));
                }
            } else {
                // Layout copy (invisible) keeps the box; the visible text is drawn on
                // top, scaled from its left (or centre) edge.
                line = line.child(div().invisible().child(body(size_, lh, color)));
                let (sz, slh) = (size_ * scale, lh * scale);
                let mut ov = div().absolute().left_0().w(gpui::relative(scale)).top(px(-(lh * (scale - 1.)) / 2.));
                if center {
                    ov = ov.left(gpui::relative(-(scale - 1.) / 2.));
                } else {
                    ov = ov.left(px(shift));
                }
                if halo {
                    ov = ov.child(div().relative().w_full().children(copies(sz, slh)).child(div().opacity(0.62).child(body(sz, slh, color))));
                } else {
                    ov = ov.child(body(sz, slh, color));
                }
                line = line.child(ov);
            }
            if let Some(sub) = crate::panel::sub_lines(self.ly_sub(i), (size_ * 0.56).round(), color) {
                line = line.child(sub.mt(px(4.)).when(center, |d| d.text_center()));
            }
            if !stat {
                let s = ln.start_ms.unwrap_or(0) as f64 / 1000.;
                line = line.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                    this.commit_seek(s, cx);
                    this.ly_clock(s, this.player.playing);
                }));
            }
            let rr = rows.clone();
            let f = focus.clone();
            line = line.child(
                canvas(
                    move |b, _, _| {
                        rr.borrow_mut().insert(i, (f32::from(b.top()), f32::from(b.size.height)));
                        if on {
                            f.set(Some(b));
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            );
            col = col.child(line);
        }

        div()
            .id("np-lyrics")
            .flex_basis(px(l.ly_basis))
            .flex_shrink(1.)
            .flex_grow(0.)
            .min_w_0()
            .max_w(px(l.ly_basis))
            .h_full()
            .overflow_y_scroll()
            .track_scroll(&self.np.ly_scroll)
            .on_hover(cx.listener(|this, on: &bool, _, _| this.np.ly_hover = *on))
            .on_scroll(cx.listener(|this, _, _, _| this.np.ly_anim = None))
            .child(col)
            .into_any_element()
    }

    fn np_ly_follow(&mut self, pin: bool, window: &mut Window) {
        let sc = self.np.ly_scroll.clone();
        let vb = sc.bounds();
        let target = |b: Bounds<Pixels>| {
            let off = -f32::from(sc.offset().y);
            let max = f32::from(sc.max_offset().y);
            let y = f32::from(b.top()) - f32::from(vb.top()) + off;
            ((y - f32::from(vb.size.height) / 2. + f32::from(b.size.height) / 2.).clamp(0., max.max(0.)), off)
        };
        if pin {
            // ResizeObserver: keep the focus line centred without chasing it.
            if let Some(b) = self.np.ly_focus.get() {
                let (to, _) = target(b);
                self.np.ly_anim = None;
                self.np.ly_center = false;
                sc.set_offset(point(px(0.), px(-to)));
            } else {
                window.request_animation_frame();
            }
        }
        if self.np.ly_center {
            if let Some(b) = self.np.ly_focus.get() {
                self.np.ly_center = false;
                let (to, off) = target(b);
                let dist = (to - off).abs();
                if dist >= 1. {
                    self.np.ly_anim = Some(crate::panel::LyAnim::start(off, to));
                }
            } else {
                window.request_animation_frame();
            }
        }
        if let Some(a) = self.np.ly_anim.as_ref() {
            let (y, done) = a.now(window.scale_factor());
            sc.set_offset(point(px(0.), px(-y)));
            if done {
                self.np.ly_anim = None;
            } else {
                window.request_animation_frame();
            }
        }
    }

    // ---- queue rail ---------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    fn np_queue(&mut self, w: f32, qk: f32, ik45: f32, ik55: f32, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let index = self.player.index;
        let first = (index / 10 * 10).saturating_sub(10);
        let sc = self.np.q_scroll.clone();
        // Rows of this list only (the side panel's queue keeps its own).
        let prev_rows: Vec<(usize, f32, f32)> = self.np.q_rows.borrow().clone();
        let list_top = self.np.list_top.get();
        let cur = prev_rows.iter().find(|r| r.0 == index).copied();

        // Pill under the current row.
        if let Some((_, top, hh)) = cur {
            let y = top - list_top;
            if !self.np.pill_on {
                self.np.pill_y.jump(y);
                self.np.pill_h.jump(hh);
                self.np.pill_on = true;
            } else {
                self.np.pill_y.go(y, 550., ease);
                self.np.pill_h.go(hh, 300., ease_css);
            }
        } else {
            self.np.pill_on = false;
        }
        if self.np.pill_y.running(550.) || self.np.pill_h.running(300.) {
            window.request_animation_frame();
        }

        // Glide the current song to the top when it changes.
        let laid_out = f32::from(sc.bounds().size.height) > 0.;
        if self.np.q_last != Some((index, first)) {
            if let Some((_, top, _)) = cur.filter(|_| laid_out) {
                let vb = sc.bounds();
                let off = -f32::from(sc.offset().y);
                let max = f32::from(sc.max_offset().y).max(0.);
                let to = (top - f32::from(vb.top()) + off - 4.).clamp(0., max);
                let smooth = self.np.q_last.is_some_and(|(li, lf)| lf == first && (li as i64 - index as i64).abs() == 1);
                self.np.q_last = Some((index, first));
                if smooth && (to - off).abs() >= 1. {
                    self.np.q_glide = Some((off, to, Instant::now(), 550.));
                } else {
                    self.np.q_glide = None;
                    sc.set_offset(point(px(0.), px(-to)));
                }
            } else {
                window.request_animation_frame();
            }
        }
        if let Some((from, to, t0, dur)) = self.np.q_glide {
            let p = (t0.elapsed().as_secs_f32() * 1000. / dur).min(1.);
            sc.set_offset(point(px(0.), px(-(from + (to - from) * cubic_out(p)))));
            if p >= 1. {
                self.np.q_glide = None;
            } else {
                window.request_animation_frame();
            }
        }

        std::mem::swap(&mut self.pnl.rows, &mut self.np.q_rows);
        let list = self.queue_list(QVariant::Np, sc.clone(), t, window, cx);
        std::mem::swap(&mut self.pnl.rows, &mut self.np.q_rows);
        let lt = self.np.list_top.clone();
        let mut wrap = div().relative().w_full().child(canvas(move |b, _, _| lt.set(f32::from(b.top())), |_, _, _, _| {}).absolute().inset_0());
        if self.np.pill_on {
            let (py, ph) = (self.np.pill_y.get(550., ease), self.np.pill_h.get(300., ease_css));
            wrap = wrap.child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(py))
                    .h(px(ph))
                    .rounded(px(18.))
                    .bg(gpui::linear_gradient(180., gpui::linear_color_stop(rgba8(245, 243, 240, 0.16), 0.), gpui::linear_color_stop(rgba8(245, 243, 240, 0.08), 1.)))
                    .shadow(vec![
                        gpui::BoxShadow { color: crate::theme::white_a(0.16), offset: point(px(0.), px(1.)), blur_radius: px(0.), spread_radius: px(0.), inset: true },
                        gpui::BoxShadow { color: black_a(0.14), offset: point(px(0.), px(-10.)), blur_radius: px(18.), spread_radius: px(0.), inset: true },
                    ]),
            );
        }
        wrap = wrap.child(list);
        if self.player.queue.len().saturating_sub(self.player.index) <= 1 {
            wrap = wrap.child(ui::txt(13., 20., 400., rgba8(245, 243, 240, 0.45)).py(px(16.)).px(px(8.)).child(tr("Nothing else in the queue")));
        }

        let bottom = lerp(DOCK + 16., 24., ik55);
        let rw = (0.32 * w).min(300.);
        // sideReveal: x 32 → 0, fade; `.dim`: opacity .42, x +6.
        let dim_op = lerp(1., 0.42, ik45);
        let dx = (1. - qk) * 32. + ik45 * 6.;
        div()
            .id("np-queue")
            .absolute()
            .top(px(TB + 20.))
            .right(px(20. - dx))
            .bottom(px(bottom))
            .w(px(rw))
            .opacity(qk * dim_op)
            .flex()
            .flex_col()
            .gap(px(10.))
            .pt(px(16.))
            .px(px(10.))
            .pb(px(10.))
            .rounded(px(20.))
            .overflow_hidden()
            .bg(gpui::linear_gradient(165., gpui::linear_color_stop(rgba8(36, 32, 29, 0.72), 0.), gpui::linear_color_stop(rgba8(20, 18, 16, 0.62), 1.)))
            .border_1()
            .border_color(crate::theme::white_a(0.06))
            .shadow(vec![
                gpui::BoxShadow { color: black_a(0.55), offset: point(px(0.), px(18.)), blur_radius: px(48.), spread_radius: px(-14.), inset: false },
                gpui::BoxShadow { color: crate::theme::white_a(0.07), offset: point(px(0.), px(1.)), blur_radius: px(0.), spread_radius: px(0.), inset: true },
            ])
            .on_hover(cx.listener(|this, on: &bool, _, _| this.np.q_hover = *on))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, _| this.np.q_glide = None))
            .on_scroll(cx.listener(|this, _, _, _| this.np.q_glide = None))
            .child(
                div()
                    .px(px(22.))
                    .pb(px(6.))
                    .child(ui::spaced(tr("Up next").to_uppercase(), 12., 16., 650., rgba8(245, 243, 240, 0.55), 0.04, cx)),
            )
            .child(
                div()
                    .id("np-queue-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&sc)
                    .pt(px(4.))
                    .px(px(6.))
                    .pb(px(14.))
                    .child(wrap),
            )
            .into_any_element()
    }

    // ---- dock ---------------------------------------------------------------------------

    fn np_dock(&mut self, w: f32, ik55: f32, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let _ = window;
        let p = &self.player;
        let has_track = p.track.is_some();
        let (pos, dur, buf, vol) = (p.position as f32, p.duration as f32, p.buffered as f32, p.volume);
        let wave = if self.settings.seek_waveform { self.wave.clone() } else { None };
        let marks = self.ab_marks();
        self.np.seek.update(cx, |s, _| {
            s.marks = marks;
            s.value = pos;
            s.max = dur.max(0.);
            s.buffered = buf;
            s.wave = wave;
            s.disabled = !has_track || !(dur > 0.);
        });
        self.np.vol.update(cx, |s, _| s.value = vol);

        let tcol = rgba8(245, 243, 240, 0.62);
        let time = |v: f32| ui::txt(12., 16., 400., tcol).w(px(44.)).flex_none().text_center().child(fmt_time(v));
        let mut seek = div()
            .relative()
            .w(px((w - 56.).min(720.)))
            .mx_auto()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(time(pos))
            .child(div().flex_1().min_w_0().flex().items_center().child(self.np.seek.clone()))
            .child(time(dur.max(0.)));
        let speed = self.settings.speed;
        if (speed - 1.).abs() > 1e-9 || self.settings.reverb > 0. {
            let fx = self.fx_preset();
            let label: SharedString = match fx {
                "slowed" => "slowed".into(),
                "nightcore" => "nightcore".into(),
                _ => format!("{}×", (speed * 100.).round() / 100.).into(),
            };
            let (tc, bc) = (t.text, crate::theme::white_a(0.4));
            seek = seek.child(
                div()
                    .id("np-speed")
                    .absolute()
                    .right(px(52.))
                    .top(px(-18.))
                    .px(px(7.))
                    .py(px(1.))
                    .border_1()
                    .border_color(crate::theme::white_a(0.18))
                    .rounded_full()
                    .bg(rgba8(20, 18, 16, 0.85))
                    .text_color(t.text_2)
                    .text_size(px(10.5))
                    .line_height(px(14.))
                    .cursor_pointer()
                    .hover(move |s| s.text_color(tc).border_color(bc))
                    .tooltip(ui::tooltip("Back to normal speed"))
                    .on_click(cx.listener(|this, _, _, cx| this.apply_fx_preset("normal", cx)))
                    .child(label),
            );
        }

        // Equal sides around the transport (container queries per side).
        let inner = (w - 56.).min(1240.);
        let tw = 44. * 4. + 56. + 8. * 4.;
        let side = ((inner - tw - 32.) / 2.).max(0.);
        let left = self.np_left(side, t, cx);
        let right = self.np_right(side, t, cx);
        let ctrls = div()
            .w(px(inner))
            .mx_auto()
            .flex()
            .items_center()
            .gap(px(16.))
            .child(div().w(px(side)).flex_none().overflow_hidden().child(left))
            .child(self.np_transport(t, cx))
            .child(div().w(px(side)).flex_none().overflow_hidden().flex().justify_end().child(right));

        div()
            .id("np-dock")
            .absolute()
            .left_0()
            .right_0()
            .bottom(px(-ik55 * 0.28 * 112.))
            .opacity(1. - ik55)
            .flex()
            .flex_col()
            .gap(px(6.))
            .pt(px(10.))
            .px(px(28.))
            .pb(px(18.))
            .bg(gpui::linear_gradient(
                0.,
                gpui::linear_color_stop(rgba8(12, 11, 10, 0.88), 0.),
                gpui::linear_color_stop(rgba8(12, 11, 10, 0.), 1.),
            ))
            .child(
                // the 55% stop of the gradient
                div()
                    .absolute()
                    .inset_0()
                    .bg(gpui::linear_gradient(
                        0.,
                        gpui::linear_color_stop(rgba8(12, 11, 10, 0.), 0.),
                        gpui::linear_color_stop(rgba8(12, 11, 10, 0.), 1.),
                    )),
            )
            .on_scroll(cx.listener(|this, e: &gpui::ScrollEvent, window, cx| {
                let dy = f32::from(e.delta.pixel_delta(window.line_height()).y);
                this.nudge_volume(dy, e.modifiers.shift, cx);
                cx.stop_propagation();
            }))
            .child(seek)
            .child(ctrls)
            .into_any_element()
    }

    fn np_left(&mut self, side: f32, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.player;
        let (liked, disliked, has) = (p.liked, p.disliked, p.track.is_some());
        let saved = self.cur_saved();
        let off = self.off.offline;
        let local = self.cur_is_local();
        let mixing = self.settings.automix && self.player.xfade.is_some() && self.player.xfade_from.is_some();
        let mut row = div().flex().items_center().gap(px(2.)).min_w_0();
        row = row.child(
            IconBtn::new("np-like", "FavouriteIcon", 22.)
                .alt("FavouriteFilledIcon", liked)
                .on(liked)
                .disabled(local)
                .btn(Btn::Lg)
                .round()
                .render(t)
                .tooltip(ui::tooltip(tr("Like")))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_like(cx))),
        );
        if side > 367. && !self.spotify_song() {
            row = row.child(
                IconBtn::new("np-dislike", "ThumbsDownIcon", 22.)
                    .on(disliked)
                    .danger()
                    .disabled(local)
                    .btn(Btn::Lg)
                    .round()
                    .render(t)
                    .tooltip(ui::tooltip(tr("Dislike")))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_dislike(cx))),
            );
        }
        if side > 321. {
            let dis = !has || off || local;
            row = row.child(
                IconBtn::new("np-save", "PlayListAddIcon", 22.)
                    .alt("PlayListSavedIcon", saved)
                    .on(saved)
                    .disabled(dis)
                    .btn(Btn::Lg)
                    .round()
                    .render(t)
                    .tooltip(ui::tooltip(if saved { tr("Saved in a playlist") } else { tr("Save to playlist") }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, e: &gpui::MouseDownEvent, _, _| {
                            this.pui.save_btn = (f32::from(e.position.x), f32::from(e.position.y) - 20.);
                        }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !dis {
                            this.open_save_menu(cx)
                        }
                    })),
            );
        }
        if side > 275. {
            row = row.child(
                IconBtn::new("np-radio", "Radio02Icon", 22.)
                    .disabled(!has || local)
                    .btn(Btn::Lg)
                    .round()
                    .render(t)
                    .tooltip(ui::tooltip(tr("Radio")))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if has {
                            this.start_radio(None, cx)
                        }
                    })),
            );
        }
        row = row.child(
            IconBtn::new("np-automix", "AutoMixIcon", 22.)
                .on(self.settings.automix)
                .btn(Btn::Lg)
                .round()
                .render(t)
                .tooltip(ui::tooltip(if mixing { tr("AutoMix: mixing…") } else { tr("AutoMix") }))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_automix(cx))),
        );
        if side > 137. {
            row = row.child(
                div().relative().flex_none().child(ui::anchor("np-ll")).child(
                    IconBtn::new("np-look", "SubtitleIcon", 22.)
                        .on(self.np.ll_open)
                        .btn(Btn::Lg)
                        .round()
                        .render(t)
                        .tooltip(ui::tooltip(tr("Lyrics look")))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.np.ll_open = !this.np.ll_open;
                            cx.notify();
                        })),
                ),
            );
        }
        if side > 183. && self.settings.karaoke_show && !self.spotify_song() {
            row = row.child(self.render_sing_btn(cx));
        }
        if side > 229. {
            let left = self.sleep_left();
            let on = self.pui.sleep.is_some() || (self.menu_kind == Some("sleep") && self.menu.is_some());
            let mut st = div().relative().flex().items_center().child(
                IconBtn::new("np-sleep", "MoonSleepIcon", 22.)
                    .on(on)
                    .btn(Btn::Lg)
                    .round()
                    .render(t)
                    .tooltip(ui::tooltip(if left.is_empty() { "Sleep timer".to_string() } else { format!("Sleep timer: {left}") }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, e: &gpui::MouseDownEvent, _, cx| {
                            this.pui.sleep_btn = (f32::from(e.position.x) + 22., f32::from(e.position.y) - 22.);
                            cx.stop_propagation();
                        }),
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.open_sleep_menu(cx))),
            );
            if !left.is_empty() {
                st = st.child(
                    div()
                        .absolute()
                        .right(px(-2.))
                        .bottom(px(-2.))
                        .px(px(3.))
                        .py(px(2.))
                        .rounded(px(6.))
                        .bg(t.accent)
                        .text_color(t.accent_fg)
                        .text_size(px(9.))
                        .line_height(px(9.))
                        .font_weight(fw(700.))
                        .child(left),
                );
            }
            row = row.child(st);
        }
        row.into_any_element()
    }

    pub(crate) fn np_transport(&mut self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.player;
        let playing_shown = p.playing && !p.buffering;
        let spinning = p.buffering || (p.loading && !p.playing);
        let title = if p.buffering {
            "Buffering".to_string()
        } else if p.playing {
            tr("Pause")
        } else {
            tr("Play")
        };
        let disabled = p.track.is_none() && !p.loading;
        let repeat = p.repeat.clone();
        let shuffle = p.shuffle;
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .child(
                IconBtn::new("np-shuf", "ShuffleIcon", 22.)
                    .btn(Btn::Lg)
                    .round()
                    .on(shuffle)
                    .render(t)
                    .tooltip(ui::tooltip(tr("Shuffle")))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_shuffle(cx))),
            )
            .child(
                IconBtn::new("np-prev", "PreviousIcon", 28.)
                    .btn(Btn::Lg)
                    .round()
                    .render(t)
                    .tooltip(ui::tooltip(tr("Previous")))
                    .on_click(cx.listener(|this, _, _, cx| this.prev(cx))),
            )
            .child(
                IconBtn::new("np-play", "PlayIcon", 30.)
                    .alt("PauseIcon", playing_shown)
                    .btn(Btn::Xl)
                    .spinning(spinning)
                    .disabled(disabled)
                    .render(t)
                    .tooltip(ui::tooltip(title))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_play(cx))),
            )
            .child(
                IconBtn::new("np-next", "NextIcon", 28.)
                    .btn(Btn::Lg)
                    .round()
                    .render(t)
                    .tooltip(ui::tooltip(tr("Next")))
                    .on_click(cx.listener(|this, _, _, cx| this.next(cx))),
            )
            .child(
                IconBtn::new("np-rep", "RepeatIcon", 22.)
                    .alt("RepeatOne01Icon", repeat == "one")
                    .on(repeat != "off")
                    .btn(Btn::Lg)
                    .round()
                    .render(t)
                    .tooltip(ui::tooltip(tr("Repeat")))
                    .on_click(cx.listener(|this, _, _, cx| this.cycle_repeat_ui(cx))),
            )
            .into_any_element()
    }

    fn np_right(&mut self, side: f32, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let err = self.player.error.clone();
        let volume = self.player.volume;
        let mut row = div().flex().items_center().justify_end().gap(px(2.)).min_w_0();
        if let Some(e) = &err {
            row = row.child(
                ui::one_line(div().flex_shrink(1.).min_w_0().max_w(px(180.)).text_size(px(12.)).text_color(t.danger))
                    .child(crate::app::friendly_error(e, "Can't play this track")),
            );
        }
        let ly_dis = self.lyrics_dis();
        row = row
            .child(
                IconBtn::new("np-mic", "MicVocalIcon", 22.)
                    .on(self.lyrics_on)
                    .disabled(ly_dis)
                    .btn(Btn::Lg)
                    .round()
                    .render(t)
                    .tooltip(ui::tooltip(tr("Lyrics")))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !ly_dis {
                            this.open_panel("lyrics", cx)
                        }
                    })),
            )
            .child(
                IconBtn::new("np-queue-btn", "Queue02Icon", 22.)
                    .on(self.queue_on)
                    .btn(Btn::Lg)
                    .round()
                    .render(t)
                    .tooltip(ui::tooltip(tr("Queue")))
                    .on_click(cx.listener(|this, _, _, cx| this.open_panel("queue", cx))),
            );
        if side > 319. {
            row = row.child(self.render_remote_btn(cx));
        }
        if side > 365. {
            row = row.child(self.render_jam_btn(cx));
        }
        if side > 245. {
            self.close_volpop(cx);
            let muted = volume < 0.01;
            row = row.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .w(px(132.))
                    .flex_shrink(1.)
                    .min_w_0()
                    .ml(px(4.))
                    .on_scroll(cx.listener(|this, e: &gpui::ScrollEvent, window, cx| {
                        let dy = f32::from(e.delta.pixel_delta(window.line_height()).y);
                        this.nudge_volume(dy, e.modifiers.shift, cx);
                        cx.stop_propagation();
                    }))
                    .child(
                        IconBtn::new("np-vol", "VolumeHighIcon", 20.)
                            .alt("VolumeMute01Icon", muted)
                            .btn(Btn::Lg)
                            .round()
                            .render(t)
                            .tooltip(ui::tooltip(if muted { tr("Unmute") } else { tr("Mute") }))
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_mute(cx))),
                    )
                    .child(div().flex_1().min_w(px(48.)).flex().items_center().child(self.np.vol.clone())),
            );
        } else if side > 183. {
            row = row.child(self.render_vol_btn(cx));
        }
        if side > 137. {
            row = row.child(
                IconBtn::new("np-mini", "MiniPlayerIcon", 22.)
                    .btn(Btn::Lg)
                    .round()
                    .render(t)
                    .tooltip(ui::tooltip(tr("Mini player")))
                    .on_click(cx.listener(|this, _, _, cx| this.open_mini(cx))),
            );
        }
        row.into_any_element()
    }
}

/// Numbers for one `.np-in` state, eased between the visible and idle ends.
#[derive(Clone)]
pub struct NpLayout {
    /// top, bottom, left, right
    pub pad: (f32, f32, f32, f32),
    pub gap: f32,
    pub art: f32,
    pub art_r: f32,
    pub main_gap: f32,
    pub main_maxw: f32,
    pub meta_maxw: f32,
    pub h1: f32,
    pub ly_basis: f32,
    pub ly_font: f32,
}

fn np_layout(w: f32, h: f32, vmin: f32, ly_on: bool, q_on: bool, scale: f32, ik: f32) -> NpLayout {
    let _ = h;
    let cl = |a: f32, v: f32, b: f32| v.clamp(a, b);
    let qpad = (0.36 * w).min(340.);
    let at = |idle: bool| -> ((f32, f32, f32, f32), f32, f32) {
        if ly_on && q_on {
            (
                if idle { (28., 28., 40., qpad) } else { (TB + 28., DOCK + 12., cl(24., 0.03 * w, 48.), qpad) },
                if idle { (0.26 * vmin).min(220.) } else { (0.32 * vmin).min(300.) },
                if idle { 28. } else { 18. },
            )
        } else if ly_on {
            let p = cl(24., 0.035 * w, 56.);
            (
                if idle { (28., 28., 40., 40.) } else { (TB + 28., DOCK + 12., p, p) },
                if idle { (0.26 * vmin).min(220.) } else { (0.28 * vmin).min(240.) },
                if idle { 28. } else { 18. },
            )
        } else if q_on {
            let pl = cl(36., 0.05 * w, 72.);
            (
                if idle { (40., 40., pl, qpad) } else { (TB + 28., DOCK + 12., pl, qpad) },
                if idle { (0.54 * vmin).min(480.) } else { (0.52 * vmin).min(460.) },
                if idle { 28. } else { 24. },
            )
        } else {
            (
                if idle { (40., 40., 48., 48.) } else { (TB + 28., DOCK + 12., 48., 48.) },
                if idle { (0.58 * vmin).min(520.) } else { (0.44 * vmin).min(380.) },
                if idle { 28. } else { 24. },
            )
        }
    };
    let (a, b) = (at(false), at(true));
    let pad = (lerp(a.0 .0, b.0 .0, ik), lerp(a.0 .1, b.0 .1, ik), lerp(a.0 .2, b.0 .2, ik), lerp(a.0 .3, b.0 .3, ik));
    let (gap, main_gap, main_maxw, meta_maxw, h1, ly_basis, ly_font) = if ly_on && q_on {
        (cl(24., 0.03 * w, 52.), 16., (0.26 * w).min(320.), (0.26 * w).min(320.), cl(22., 0.024 * w, 30.), (0.44 * w).min(620.), cl(28., 0.033 * w, 42.) * scale)
    } else if ly_on {
        (cl(28., 0.04 * w, 64.), 16., (0.3 * w).min(280.), (0.3 * w).min(280.), cl(20., 0.024 * w, 26.), (0.52 * w).min(680.), cl(24., 0.03 * w, 36.) * scale)
    } else if q_on {
        (cl(24., 0.032 * w, 44.), cl(18., 0.024 * w, 28.), w, (0.4 * w).min(460.), cl(28., 0.034 * w, 36.), 0., 0.)
    } else {
        (cl(28., 0.04 * w, 56.), cl(18., 0.024 * w, 28.), w, (0.7 * w).min(520.), cl(28., 0.034 * w, 36.), 0., 0.)
    };
    NpLayout {
        pad,
        gap,
        art: lerp(a.1, b.1, ik),
        art_r: lerp(a.2, b.2, ik),
        main_gap,
        main_maxw,
        meta_maxw,
        h1,
        ly_basis,
        ly_font,
    }
}

/// The cover at a fixed fetch size, drawn at `disp` (the art box animates).
pub fn np_cover(src: Option<&str>, vid: &str, disp: f32, radius: f32, cx: &mut gpui::App) -> AnyElement {
    let t = ui::theme(cx);
    let covers = cx.global::<Covers>().clone();
    let state = match src.filter(|s| !s.is_empty()) {
        Some(s) => covers.get(s, 560., 560., Some(vid), cx),
        None if crate::covers::is_video_id(vid) => covers.get(&crate::covers::yt_thumb(vid), 560., 560., None, cx),
        None => CoverState::Failed,
    };
    let base = div().relative().size(px(disp)).rounded(px(radius)).overflow_hidden();
    match state {
        CoverState::Ready(p) => base
            .child(img(p.to_path_buf()).size_full().rounded(px(radius)).object_fit(ObjectFit::Cover))
            .into_any_element(),
        CoverState::Loading => base.child(ui::shimmer(radius, false).size_full()).into_any_element(),
        CoverState::Failed => base
            .bg(t.bg_elev)
            .flex()
            .items_center()
            .justify_center()
            .text_color(t.text_3)
            .font_weight(fw(600.))
            .text_size(px(28.))
            .child("?")
            .into_any_element(),
    }
}

/// `.np-lyrics .kc`: letters fill (white) and lift as the line is sung.
#[allow(clippy::too_many_arguments)]
pub fn karaoke_np(text: &str, p: f64, on: Hsla, t: &Theme, glow: bool, center: bool, size: f32, lh: f32) -> AnyElement {
    let text = text.trim();
    let words: Vec<Vec<char>> = text.split_whitespace().map(|w| w.chars().collect()).collect();
    let n = (words.iter().map(|w| w.len() + 1).sum::<usize>()).saturating_sub(1).max(1) as f64;
    let dim = rgba8(245, 243, 240, 0.38);
    let mut wrap = div().flex().flex_wrap().w_full().when(center, |d| d.justify_center());
    let mut off = 0usize;
    for (wi, w) in words.iter().enumerate() {
        let mut word = div().flex().flex_none();
        for (ci, ch) in w.iter().enumerate() {
            let i = (off + ci) as f64;
            let c = ((p * (n + 5.) - i) / 5.).clamp(0., 1.) as f32;
            let b = c * (1. - c);
            // text-shadow: 0 0 calc(c*(1-c)*88px) rgba(accent, 0.95); scale(1 + c*(1-c)*0.4)
            let g = glow.then(|| (b * 88., t.accent_a(0.95 * crate::panel::GLOW_INK)));
            // while the shadow's blur is small it is a near-sharp accent copy under the
            // see-through letter (at c = 0 it is exactly that)
            let ua = 0.95 * (1. - b * 88. / 10.).max(0.);
            // (a sung letter is opaque: nothing under it shows)
            let under = (glow && ua > 0.02 && !(c >= 1. && on.a >= 0.999)).then(|| t.accent_a(ua));
            word = word.child(crate::panel::kchar(*ch, c, mix(on, dim, c), size, lh, 3., g, 1. + b * 0.4, under));
        }
        if wi + 1 < words.len() {
            word = word.child(div().child("\u{a0}"));
        }
        off += w.len() + 1;
        wrap = wrap.child(word);
    }
    wrap.into_any_element()
}

/// The lyrics font (`data-font`): the first family of the CSS list that is installed.
pub fn ly_family(font: &str, window: &mut Window) -> SharedString {
    thread_local!(static NAMES: RefCell<Option<Vec<String>>> = const { RefCell::new(None) });
    let list: &[&str] = match font {
        "serif" => &["Iowan Old Style", "Palatino Linotype", "Palatino", "Book Antiqua", "Georgia", "Times New Roman", "Liberation Serif", "DejaVu Serif", "FreeSerif"],
        "mono" => &["Cascadia Code", "JetBrains Mono", "SF Mono", "Menlo", "Consolas", "DejaVu Sans Mono", "Liberation Mono", "FreeMono"],
        "condensed" => &["Bahnschrift", "Arial Narrow", "Roboto Condensed", "Helvetica Neue", "DejaVu Sans Condensed", "Liberation Sans Narrow"],
        "rounded" => &["SF Pro Rounded", "Nunito", "Varela Round", "Arial Rounded MT Bold"],
        _ => &[],
    };
    if list.is_empty() {
        return ui::FONT.into();
    }
    let names = NAMES.with(|n| {
        let mut n = n.borrow_mut();
        if n.is_none() {
            *n = Some(window.text_system().all_font_names());
        }
        n.clone().unwrap_or_default()
    });
    for f in list {
        if names.iter().any(|n| n == f) {
            return SharedString::from(f.to_string());
        }
    }
    ui::FONT.into()
}

/// Visualizer.svelte: 64 bars (or a smooth curve), accent at the bottom to
/// faint white at the top, under the `.viz` mask (0 → 1 at 22–48% → 0).
pub fn paint_viz(window: &mut Window, b: Bounds<Pixels>, levels: &[f32], wave: bool, rgb: [u8; 3], alpha: f32) {
    let (x0, y0) = (f32::from(b.origin.x), f32::from(b.origin.y));
    let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
    if w <= 0. || h <= 0. || alpha <= 0.001 {
        return;
    }
    let mask = |f: f32| -> f32 {
        // f: 0 at the bottom, 1 at the top
        if f < 0.22 {
            f / 0.22
        } else if f <= 0.48 {
            1.
        } else {
            ((1. - f) / 0.52).max(0.)
        }
    };
    let color = |f: f32| -> Hsla {
        let a = rgba8(rgb[0], rgb[1], rgb[2], 0.9);
        let wc = rgba8(255, 255, 255, 0.32);
        let c = mix(wc, a, f);
        with_alpha(c, c.a * mask(f) * alpha)
    };
    let n = levels.len();
    let bands = 40;
    let bh = h / bands as f32;
    let sf = window.scale_factor();
    // Whole device pixels so neighbouring bands neither overlap nor leave a gap.
    let snap = |y: f32| (y * sf).round() / sf;
    for k in 0..bands {
        let top = snap(y0 + h - (k + 1) as f32 * bh);
        let bot = snap(y0 + h - k as f32 * bh);
        let f = (k as f32 + 0.5) / bands as f32;
        let c = color(f);
        if c.a <= 0.002 {
            continue;
        }
        let band = Bounds::new(point(px(x0), px(top)), size(px(w), px(bot - top)));
        window.with_content_mask(Some(ContentMask { bounds: band }), |window| {
            if wave {
                let step = w / (n as f32 - 1.);
                let mut pb = PathBuilder::fill();
                pb.move_to(point(px(x0), px(y0 + h)));
                for i in 0..n {
                    let x = x0 + i as f32 * step;
                    let y = y0 + h - levels[i] * h;
                    if i == 0 {
                        pb.line_to(point(px(x), px(y)));
                    } else {
                        let ppx = x0 + (i - 1) as f32 * step;
                        let ppy = y0 + h - levels[i - 1] * h;
                        pb.curve_to(point(px((ppx + x) / 2.), px((ppy + y) / 2.)), point(px(ppx), px(ppy)));
                    }
                }
                pb.line_to(point(px(x0 + w), px(y0 + h)));
                pb.close();
                if let Ok(p) = pb.build() {
                    window.paint_path(p, c);
                }
            } else {
                let gap = (w / n as f32 * 0.28).max(2.);
                let bw = (w - gap * (n as f32 - 1.)) / n as f32;
                let r = (bw / 2.).min(3.);
                for (i, v) in levels.iter().enumerate() {
                    let hh = (v * h).max(2.);
                    let x = x0 + i as f32 * (bw + gap);
                    if y0 + h - hh > bot {
                        continue;
                    }
                    let rb = Bounds::new(point(px(x), px(y0 + h - hh)), size(px(bw), px(hh)));
                    window.paint_quad(
                        gpui::fill(rb, c).corner_radii(gpui::Corners { top_left: px(r), top_right: px(r), bottom_left: px(0.), bottom_right: px(0.) }),
                    );
                }
            }
        });
    }
}

fn force_active() -> bool {
    thread_local!(static F: bool = std::env::var("TARN_FORCE_ACTIVE").is_ok());
    F.with(|f| *f)
}
