//! Small building blocks shared by every screen: icons, covers, buttons,
//! shimmer, spinner, text helpers. Each mirrors a Svelte component or a CSS
//! class of `src/app.css` (named in the comments).

use std::time::{Duration, Instant};

use gpui::{
    AnimationExt, canvas, div, img, linear_color_stop, linear_gradient, point, prelude::*, px, quad, svg,
    AnyElement, App, Bounds, Corners, Div, ElementId, FontWeight, Hsla, ObjectFit, Pixels, Point,
    SharedString, Stateful, Transformation,
};

use crate::assets;
use crate::covers::{CoverState, Covers};
use crate::theme::{hex, Theme};

pub const FONT: &str = "Tarn Inter";

pub fn fw(w: f32) -> FontWeight {
    FontWeight(w)
}

pub fn theme(cx: &App) -> Theme {
    cx.global::<Theme>().clone()
}

/// `<Hi icon size>`: a Hugeicons stroke icon tinted by the text color.
pub fn icon(name: &str, size: f32) -> Icon {
    Icon { path: assets::icon_path(name, size), size, color: None, rot: None }
}

pub fn icon_sw(name: &str, size: f32, stroke: f32) -> Icon {
    Icon { path: assets::icon_path_stroke(name, size, stroke), size, color: None, rot: None }
}

pub fn svg_icon(path: impl Into<SharedString>, size: f32) -> Icon {
    Icon { path: path.into(), size, color: None, rot: None }
}

pub fn icon_c(name: &str, size: f32, color: Hsla) -> Icon {
    icon(name, size).text_color(color)
}

/// An SVG icon that, like CSS `currentColor`, takes the parent's text color
/// unless one is set.
#[derive(IntoElement)]
pub struct Icon {
    path: SharedString,
    size: f32,
    color: Option<Hsla>,
    rot: Option<f32>,
}

impl Icon {
    pub fn text_color(mut self, c: Hsla) -> Self {
        self.color = Some(c);
        self
    }
    /// Rotation in turns (0..1).
    pub fn rotate(mut self, turns: f32) -> Self {
        self.rot = Some(turns);
        self
    }
}

impl RenderOnce for Icon {
    fn render(self, window: &mut gpui::Window, _cx: &mut App) -> impl IntoElement {
        let c = self.color.unwrap_or_else(|| window.text_style().color);
        let mut s = svg().path(self.path).size(px(self.size)).flex_none().text_color(c);
        if let Some(r) = self.rot {
            s = s.with_transformation(Transformation::rotate(gpui::percentage(r)));
        }
        s
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Btn {
    Md,
    Lg,
    Xl,
}

/// `.ibtn` (IconBtn.svelte). `round` = the player's circle hover.
pub struct IconBtn {
    pub id: ElementId,
    pub icon: &'static str,
    pub alt: Option<&'static str>,
    pub show_alt: bool,
    pub size: f32,
    pub btn: Btn,
    pub on: bool,
    pub danger: bool,
    pub disabled: bool,
    pub spinning: bool,
    pub round: bool,
}

impl IconBtn {
    pub fn new(id: impl Into<ElementId>, icon: &'static str, size: f32) -> Self {
        Self {
            id: id.into(),
            icon,
            alt: None,
            show_alt: false,
            size,
            btn: Btn::Md,
            on: false,
            danger: false,
            disabled: false,
            spinning: false,
            round: false,
        }
    }
    pub fn alt(mut self, alt: &'static str, show: bool) -> Self {
        self.alt = Some(alt);
        self.show_alt = show;
        self
    }
    pub fn btn(mut self, b: Btn) -> Self {
        self.btn = b;
        self
    }
    pub fn on(mut self, on: bool) -> Self {
        self.on = on;
        self
    }
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
    pub fn disabled(mut self, d: bool) -> Self {
        self.disabled = d;
        self
    }
    pub fn spinning(mut self, s: bool) -> Self {
        self.spinning = s;
        self
    }
    pub fn round(mut self) -> Self {
        self.round = true;
        self
    }

    pub fn render(self, t: &Theme) -> Stateful<Div> {
        let d = match self.btn {
            Btn::Md => 40.,
            Btn::Lg => 44.,
            Btn::Xl => 56.,
        };
        let xl = self.btn == Btn::Xl;
        let color = if xl {
            hex(0x141312)
        } else if self.on && self.danger {
            t.danger
        } else if self.on {
            t.accent
        } else {
            t.text_2
        };
        let name = if self.show_alt { self.alt.unwrap_or(self.icon) } else { self.icon };
        let radius = if xl || self.round { d / 2. } else { 10. };
        let mut el = div()
            .id(self.id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(d))
            .rounded(px(radius))
            .text_color(color)
            .cursor_pointer();
        if xl {
            el = el.bg(t.text).hover(|s| s.bg(gpui::white()));
        } else if !self.disabled {
            let (h, a, hc) = (t.bg_hover, t.bg_active, if self.on { color } else { t.text });
            el = el.hover(move |s| s.bg(h).text_color(hc)).active(move |s| s.bg(a));
        }
        if self.disabled {
            el = el.opacity(0.35).cursor_default();
        }
        if self.spinning {
            el.child(if xl { spinner(22., 3., color) } else { spinner(18., 2.5, color) })
        } else {
            el.child(icon(name, self.size))
        }
    }
}

/// `.ibtn-spin` / `.spin`: a ring with one bright quarter, 0.7s per turn.
pub fn spinner(size: f32, stroke: f32, color: Hsla) -> AnyElement {
    let ring = div()
        .absolute()
        .inset_0()
        .rounded_full()
        .border(px(stroke))
        .border_color(crate::theme::with_alpha(color, 0.28));
    let arc = svg()
        .path(SharedString::from(format!("svg/arc/{size}/{stroke}")))
        .size(px(size))
        .text_color(color)
        .with_animation(
            "spin",
            gpui::Animation::new(Duration::from_millis(700)).repeat(),
            |s, d| s.with_transformation(Transformation::rotate(gpui::percentage(d))),
        );
    div().relative().size(px(size)).flex_none().child(ring).child(arc).into_any_element()
}

/// `.shimmer`: 1200px gradient band sweeping 1.5s, per element.
pub fn shimmer(radius: f32, light: bool) -> gpui::Canvas<()> {
    let (base, hi) = if light { (hex(0xe9e5df), hex(0xf6f3ee)) } else { (hex(0x181715), hex(0x2a2926)) };
    let start = *SHIMMER_EPOCH;
    canvas(
        |_, _, _| (),
        move |b: Bounds<Pixels>, _, window, _| {
            let r = Corners::all(px(radius));
            window.paint_quad(quad(b, r, base, gpui::Edges::default(), gpui::transparent_black(), Default::default()));
            let t = start.elapsed().as_secs_f32() % 1.5 / 1.5;
            let p = -600. + 1200. * t;
            window.with_content_mask(Some(gpui::ContentMask { bounds: b }), |window| {
                for k in -1..=1 {
                    let peak = b.origin.x + px(p + 540. + 1200. * k as f32);
                    // 20% .. 45% .. 70% of 1200px: 300px ramps either side.
                    let left = Bounds::new(point(peak - px(300.), b.origin.y), gpui::size(px(300.), b.size.height));
                    let right = Bounds::new(point(peak, b.origin.y), gpui::size(px(300.), b.size.height));
                    if left.right() < b.left() || left.left() > b.right() {
                    } else {
                        window.paint_quad(quad(
                            left,
                            Corners::default(),
                            linear_gradient(90., linear_color_stop(base, 0.), linear_color_stop(hi, 1.)),
                            gpui::Edges::default(),
                            gpui::transparent_black(),
                            Default::default(),
                        ));
                    }
                    if !(right.right() < b.left() || right.left() > b.right()) {
                        window.paint_quad(quad(
                            right,
                            Corners::default(),
                            linear_gradient(90., linear_color_stop(hi, 0.), linear_color_stop(base, 1.)),
                            gpui::Edges::default(),
                            gpui::transparent_black(),
                            Default::default(),
                        ));
                    }
                }
            });
            window.request_animation_frame();
        },
    )
}

static SHIMMER_EPOCH: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);

/// Seconds since start (shared clock for looping animations).
pub fn epoch_secs() -> f64 {
    SHIMMER_EPOCH.elapsed().as_secs_f64()
}

/// `<Cover>`: picture, shimmer while loading, "?" when there's none.
pub struct CoverOpts<'a> {
    pub src: Option<&'a str>,
    pub w: f32,
    pub h: f32,
    pub radius: f32,
    pub round: bool,
    pub video_id: Option<&'a str>,
}

pub fn cover_box(src: Option<&str>, w: f32, h: f32, radius: f32, cx: &mut App) -> AnyElement {
    cover(CoverOpts { src, w, h, radius, round: false, video_id: None }, cx)
}

pub fn cover(o: CoverOpts, cx: &mut App) -> AnyElement {
    let t = theme(cx);
    let radius = if o.round { o.w.max(o.h) / 2. } else { o.radius };
    let state = match o.src.filter(|s| !s.is_empty()) {
        Some(s) => {
            let covers = cx.global::<Covers>().clone();
            covers.get(s, o.w, o.h, o.video_id, cx)
        }
        None => match o.video_id {
            Some(v) if crate::covers::is_video_id(v) => {
                let covers = cx.global::<Covers>().clone();
                covers.get(&crate::covers::yt_thumb(v), o.w, o.h, None, cx)
            }
            _ => CoverState::Failed,
        },
    };
    let base = div().relative().flex_none().w(px(o.w)).h(px(o.h)).rounded(px(radius)).overflow_hidden();
    match state {
        CoverState::Ready(p) => base
            .child(
                img(p.to_path_buf())
                    .size_full()
                    .rounded(px(radius))
                    .object_fit(ObjectFit::Cover)
                    .with_fallback(move || div().size_full().into_any_element()),
            )
            .into_any_element(),
        CoverState::Loading => base.child(shimmer(radius, t.is_light()).size_full()).into_any_element(),
        CoverState::Failed => base
            .bg(t.bg_elev)
            .flex()
            .items_center()
            .justify_center()
            .text_color(t.text_3)
            .font_weight(fw(600.))
            // `clamp(12px, 40%, 28px)`: the 40% is of the parent's font size (14px), so 12px.
            .text_size(px(12.))
            .line_height(px(12.))
            .child("?")
            .into_any_element(),
    }
}

/// Custom covers changed on disk: repaint everything that shows one.
pub fn bump_custom_covers(cx: &mut App) {
    cx.refresh_windows();
}

/// Text block helpers (`.t-1` .. `.t-meta`).
pub fn txt(size: f32, line: f32, weight: f32, color: Hsla) -> Div {
    div().text_size(px(size)).font_family(fam(size)).line_height(px(line)).font_weight(fw(weight)).text_color(color)
}

/// One-line clamp with ellipsis.
pub fn one_line(d: Div) -> Div {
    d.min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis()
}

pub fn clamp2(d: Div) -> Div {
    d.min_w_0().overflow_hidden().line_clamp(2)
}

pub fn fmt_time(secs: f64) -> String {
    if !secs.is_finite() || secs < 0. {
        return "0:00".into();
    }
    let s = secs.floor() as u64;
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

pub fn artists_line(a: &[String]) -> String {
    a.join(", ")
}

/// A ring spinner with its own track color and speed (`.gs-spin`, `.spin`).
pub fn spinner_plain(size: f32, stroke: f32, color: Hsla, track: Hsla, ms: u64) -> AnyElement {
    let ring = div().absolute().inset_0().rounded_full().border(px(stroke)).border_color(track);
    let arc = svg()
        .path(SharedString::from(format!("svg/arc/{size}/{stroke}")))
        .size(px(size))
        .text_color(color)
        .with_animation(
            "spin",
            gpui::Animation::new(Duration::from_millis(ms)).repeat(),
            |s, d| s.with_transformation(Transformation::rotate(gpui::percentage(d))),
        );
    div().relative().size(px(size)).flex_none().child(ring).child(arc).into_any_element()
}

/// CSS `box-shadow: x y blur color`.
pub fn shadow(x: f32, y: f32, blur: f32, color: Hsla) -> gpui::BoxShadow {
    gpui::BoxShadow { color, offset: point(px(x), px(y)), blur_radius: px(blur), spread_radius: px(0.), inset: false }
}

fn cover_key(u: &str) -> String {
    if let Some(vi) = u.split("/vi/").nth(1) {
        let id = vi.split('/').next().unwrap_or("");
        if id.len() == 11 {
            return id.into();
        }
    }
    let base = u.split('?').next().unwrap_or(u);
    if let Some(eq) = base.rfind('=') {
        if eq > 0 && (base.contains("googleusercontent") || base.contains("ggpht") || base.contains("yt3.")) {
            return base[..eq].into();
        }
    }
    base.into()
}

/// PlaylistCover.svelte: Liked / Episodes tiles, custom cover, 2x2 mosaic, or the cover.
pub fn playlist_cover(id: &str, name: &str, src: Option<&str>, covers: &[String], size: f32, radius: f32, cx: &mut App) -> AnyElement {
    let t = theme(cx);
    let pid = id.strip_prefix("VL").unwrap_or(id);
    let n = name.to_lowercase();
    let icon_size = (size * 0.42).round().max(14.);
    let special = |icon_name: &'static str, a: u32, b: u32| {
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(size))
            .rounded(px(radius))
            .bg(linear_gradient(135., linear_color_stop(hex(a), 0.), linear_color_stop(hex(b), 1.)))
            .text_color(gpui::white())
            .child(icon(icon_name, icon_size))
            .into_any_element()
    };
    if pid == "LM" || n == "liked music" || n == "liked songs" {
        // #4a148c -> #c2185b -> #ec407a (two stops: the ends carry the look)
        return special("ThumbsUpIcon", 0x4a148c, 0xe03070);
    }
    if pid == "SE" || n.contains("episodes for later") {
        return special("Bookmark02Icon", 0x0d47a1, 0x00838f);
    }
    if let Some(p) = crate::store::custom_cover(id) {
        return div()
            .flex_none()
            .size(px(size))
            .rounded(px(radius))
            .overflow_hidden()
            .child(img(p).size_full().object_fit(ObjectFit::Cover))
            .into_any_element();
    }
    let mut tiles: Vec<String> = vec![];
    let mut seen = std::collections::HashSet::new();
    for u in covers {
        if u.is_empty() || u.contains("/mixart") || u.contains("music.youtube.com/image/") || u.contains("playlist-empty-state") {
            continue;
        }
        if !seen.insert(cover_key(u)) {
            continue;
        }
        tiles.push(u.clone());
        if tiles.len() == 4 {
            break;
        }
    }
    if tiles.len() >= 2 {
        let cell = (size - 1.) / 2.;
        let mut grid = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .gap(px(1.))
            .size(px(size))
            .rounded(px(radius))
            .overflow_hidden()
            .bg(t.bg_elev);
        for i in 0..4 {
            grid = grid.child(match tiles.get(i) {
                Some(u) => cover_box(Some(u), cell, cell, 0., cx),
                None => div().w(px(cell)).h(px(cell)).bg(t.bg_elev).into_any_element(),
            });
        }
        return grid.into_any_element();
    }
    let s = src.filter(|c| !c.contains("playlist-empty-state")).map(String::from).or(tiles.first().cloned());
    cover_box(s.as_deref(), size, size, radius, cx)
}


/// Tooltip colours: a raised chip that stands out on every surface (the player bar,
/// glass, the light theme), with full-strength text.
pub fn tip_colors(t: &crate::theme::Theme) -> (Hsla, Hsla, Hsla) {
    if t.mode == crate::theme::Mode::Light {
        (crate::theme::hex(0x24221f), crate::theme::white_a(0.08), crate::theme::hex(0xffffff))
    } else {
        (crate::theme::hex(0x2e2c29), crate::theme::white_a(0.16), crate::theme::hex(0xf5f3f0))
    }
}

/// The tooltip chip (also the slider's value tip).
pub fn tip_chip(text: SharedString, t: &crate::theme::Theme) -> Div {
    let (bg, edge, fg) = tip_colors(t);
    div()
        .px(px(TIP_PAD_X))
        .py(px(TIP_PAD_Y))
        .rounded(px(6.))
        .bg(bg)
        .border_1()
        .border_color(edge)
        .shadow(vec![shadow(0., 4., 16., crate::theme::black_a(0.45))])
        .text_size(px(TIP_SIZE))
        .line_height(px(TIP_LH))
        .font_family(FONT)
        .font_features(features())
        .font_weight(fw(500.))
        .text_color(fg)
        .whitespace_nowrap()
        .child(text)
}

pub const TIP_SIZE: f32 = 12.5;
pub const TIP_LH: f32 = 16.;
pub const TIP_PAD_X: f32 = 8.;
pub const TIP_PAD_Y: f32 = 4.;

/// Native-looking tooltip for `title="…"`.
pub struct Tip {
    text: SharedString,
    /// Built for something under the menus and popovers, not inside one.
    below_overlays: bool,
}

impl Render for Tip {
    fn render(&mut self, w: &mut gpui::Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        // Once a tooltip is showing, GPUI keeps it while the pointer stays in
        // its element's rectangle, even after a menu opened on top of it.
        if self.below_overlays && overlay_at(w).is_some() {
            return div();
        }
        let t = theme(cx);
        // GPUI puts a tooltip 1px from the pointer's hotspot, under the cursor
        // arrow. The gap on top clears the arrow like a native tooltip; when the
        // tooltip flips above the pointer (near the bottom edge) the chip still
        // sits right above it.
        div().pt(px(20.)).pl(px(2.)).child(tip_chip(self.text.clone(), &t))
    }
}

pub fn tooltip(text: impl Into<SharedString>) -> impl Fn(&mut gpui::Window, &mut App) -> gpui::AnyView + 'static {
    let text: SharedString = text.into();
    move |w, cx| {
        // GPUI shows a tooltip 500ms after the pointer settles on its element.
        // An overlay under the pointer that is younger than that opened after
        // the hover began, so the element is beneath it.
        let below_overlays = overlay_at(w).is_none_or(|age| age < Duration::from_millis(500));
        cx.new(|_| Tip { text: text.clone(), below_overlays }).into()
    }
}

#[derive(Default)]
struct Overlays {
    rects: Vec<(gpui::WindowId, &'static str, Bounds<Pixels>)>,
    opened: std::collections::HashMap<&'static str, Instant>,
}

thread_local! {
    static OVERLAYS: std::cell::RefCell<Overlays> = Default::default();
}

/// Call once per frame before the overlays are laid out. An overlay missing
/// from the last frame counts as closed, so it is new again when it reopens.
pub fn overlays_frame_start(window: &gpui::Window) {
    let id = window.window_handle().window_id();
    OVERLAYS.with(|o| {
        let mut o = o.borrow_mut();
        let live: std::collections::HashSet<&'static str> = o.rects.iter().map(|r| r.1).collect();
        o.opened.retain(|k, _| live.contains(k));
        o.rects.retain(|r| r.0 != id);
    });
}

/// An invisible layer for a menu, dropdown or popover panel: tooltips of what
/// lies under it stay hidden while the pointer is over it.
pub fn overlay_mark(key: &'static str) -> gpui::Canvas<()> {
    canvas(
        move |b, window, _| {
            let id = window.window_handle().window_id();
            OVERLAYS.with(|o| {
                let mut o = o.borrow_mut();
                o.opened.entry(key).or_insert_with(Instant::now);
                o.rects.push((id, key, b));
            })
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

/// How long the overlay under the pointer has been open, if there is one.
fn overlay_at(window: &gpui::Window) -> Option<Duration> {
    let id = window.window_handle().window_id();
    let at = window.mouse_position();
    OVERLAYS.with(|o| {
        let o = o.borrow();
        o.rects
            .iter()
            .filter(|r| r.0 == id && r.2.contains(&at))
            .filter_map(|r| o.opened.get(r.1).map(|t| t.elapsed()))
            .min()
    })
}

/// Width of a tooltip chip for `text` (for centring it over something).
pub fn tip_width(text: &SharedString, window: &gpui::Window) -> f32 {
    let font = gpui::Font { family: FONT.into(), features: features(), weight: fw(500.), ..Default::default() };
    let run = gpui::TextRun { len: text.len(), font, color: crate::theme::hex(0xffffff), background_color: None, underline: None, strikethrough: None };
    let w = window.text_system().shape_line(text.clone(), px(TIP_SIZE), &[run], None).width;
    f32::from(w) + 2. * TIP_PAD_X + 2.
}

thread_local! {
    static ANCHORS: std::cell::RefCell<std::collections::HashMap<&'static str, Bounds<Pixels>>> = Default::default();
}

/// An invisible layer that remembers its parent's window bounds under `key`
/// (`getBoundingClientRect()` for anchoring menus and popovers).
pub fn anchor(key: &'static str) -> gpui::Canvas<()> {
    canvas(
        move |b, _, _| {
            ANCHORS.with(|a| {
                a.borrow_mut().insert(key, b);
            })
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

/// Last bounds recorded by [`anchor`]: (left, top, right, bottom).
pub fn anchor_rect(key: &'static str) -> Option<(f32, f32, f32, f32)> {
    ANCHORS.with(|a| {
        a.borrow().get(key).map(|b| {
            (f32::from(b.left()), f32::from(b.top()), f32::from(b.right()), f32::from(b.bottom()))
        })
    })
}

/// Whether a point is over what [`anchor`] marked.
pub fn over_anchor(key: &'static str, p: Point<Pixels>) -> bool {
    anchor_rect(key).is_some_and(|(l, t, r, b)| {
        let (x, y) = (f32::from(p.x), f32::from(p.y));
        x >= l && x <= r && y >= t && y <= b
    })
}

/// `.btn` (pill text button): primary / ghost / ghost.on, normal or `.sm`.
#[derive(Clone, Copy, PartialEq)]
pub enum BtnStyle {
    Primary,
    Ghost,
    GhostOn,
}

pub fn text_btn(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>, style: BtnStyle, sm: bool, t: &Theme) -> gpui::Stateful<Div> {
    text_btn_ex(id, None, label, style, sm, t)
}

/// `.btn` with a leading `<Hi size=18>` icon.
pub fn text_btn_ex(id: impl Into<gpui::ElementId>, ico: Option<&str>, label: impl Into<SharedString>, style: BtnStyle, sm: bool, t: &Theme) -> gpui::Stateful<Div> {
    let light = t.is_light();
    let mut b = div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .px(px(if sm { 14. } else { 18. }))
        .rounded(px(20.))
        .text_size(px(if sm { 13. } else { 14. }))
        .line_height(px(20.))
        .font_weight(fw(600.))
        .font_family(fam(if sm { 13. } else { 14. }))
        .whitespace_nowrap()
        .cursor_pointer();
    if let Some(i) = ico {
        b = b.child(icon(i, if sm { 16. } else { 18. }));
    }
    b = b.child(label.into());
    // `.btn.sm { height: 32px }` loses to `.btn { min-height: 40px }`.
    b = b.min_h(px(40.));
    match style {
        BtnStyle::Primary => {
            let (fg, hbg, hfg) = if light { (crate::theme::hex(0xf7f5f2), crate::theme::hex(0x000000), gpui::white()) } else { (crate::theme::hex(0x141312), gpui::white(), crate::theme::hex(0x141312)) };
            b.bg(t.text).text_color(fg).hover(move |s| s.bg(hbg).text_color(hfg))
        }
        BtnStyle::Ghost => {
            let a = t.bg_active;
            b.bg(t.bg_hover).text_color(t.text).border_1().border_color(t.line_2).hover(move |s| s.bg(a))
        }
        BtnStyle::GhostOn => b.bg(t.accent_dim).text_color(t.accent).border_1().border_color(gpui::transparent_black()),
    }
}

/// The body's `font-feature-settings: 'cv11', 'ss01', 'tnum'`.
pub fn features() -> gpui::FontFeatures {
    thread_local!(static F: gpui::FontFeatures = gpui::FontFeatures(std::sync::Arc::new(vec![("cv11".into(), 1), ("ss01".into(), 1), ("tnum".into(), 1)])));
    F.with(|f| f.clone())
}

/// One line of text with CSS `letter-spacing` (GPUI has none): shaped for
/// kerning, then each glyph shifted by `ls` per preceding character. Its
/// width is the shaped width plus `ls` after every character, like WebKit.
pub fn spaced(text: impl Into<SharedString>, size: f32, line_h: f32, weight: f32, color: Hsla, ls_em: f32, _cx: &App) -> Spaced {
    Spaced {
        text: text.into(),
        size,
        line_h,
        font: gpui::Font { weight: fw(weight), features: features(), ..gpui::font(fam(size)) },
        color,
        ls: ls_em * size,
        underline: false,
        grad: None,
        style: gpui::StyleRefinement::default(),
    }
}

/// `spaced` in a given family (lyrics fonts).
pub fn spaced_in(text: impl Into<SharedString>, family: SharedString, size: f32, line_h: f32, weight: f32, color: Hsla, ls_em: f32) -> Spaced {
    Spaced {
        text: text.into(),
        size,
        line_h,
        font: gpui::Font { weight: fw(weight), features: features(), ..gpui::font(family) },
        color,
        ls: ls_em * size,
        underline: false,
        grad: None,
        style: gpui::StyleRefinement::default(),
    }
}

pub struct Spaced {
    text: SharedString,
    size: f32,
    line_h: f32,
    font: gpui::Font,
    color: Hsla,
    ls: f32,
    underline: bool,
    /// `background: linear-gradient(angle, c0 s0, c1 s1); background-clip: text`,
    /// approximated per glyph (colour at each glyph's centre).
    grad: Option<(f32, Hsla, f32, Hsla, f32)>,
    style: gpui::StyleRefinement,
}

impl Spaced {
    pub fn gradient(mut self, angle: f32, c0: Hsla, s0: f32, c1: Hsla, s1: f32) -> Self {
        self.grad = Some((angle, c0, s0, c1, s1));
        self
    }
    fn shape(&self, window: &mut gpui::Window) -> gpui::ShapedLine {
        let run = gpui::TextRun { len: self.text.len(), font: self.font.clone(), color: self.color, background_color: None, underline: None, strikethrough: None };
        window.text_system().shape_line(self.text.clone(), px(self.size), &[run], None)
    }
}

impl gpui::Styled for Spaced {
    fn style(&mut self) -> &mut gpui::StyleRefinement {
        &mut self.style
    }
}

impl gpui::Element for Spaced {
    type RequestLayoutState = gpui::Style;
    type PrepaintState = ();
    fn id(&self) -> Option<gpui::ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }
    fn request_layout(&mut self, _: Option<&gpui::GlobalElementId>, _: Option<&gpui::InspectorElementId>, window: &mut gpui::Window, cx: &mut App) -> (gpui::LayoutId, gpui::Style) {
        use gpui::Refineable as _;
        let line = self.shape(window);
        let n = self.text.chars().count() as f32;
        let w = (f32::from(line.width) + self.ls * n).max(0.);
        let mut style = gpui::Style::default();
        style.refine(&self.style);
        style.size.width = px(w.ceil()).into();
        style.size.height = px(self.line_h).into();
        style.flex_shrink = 0.;
        let id = window.request_layout(style.clone(), [], cx);
        (id, style)
    }
    fn prepaint(&mut self, _: Option<&gpui::GlobalElementId>, _: Option<&gpui::InspectorElementId>, _: gpui::Bounds<gpui::Pixels>, _: &mut gpui::Style, _: &mut gpui::Window, _: &mut App) {}
    fn paint(&mut self, _: Option<&gpui::GlobalElementId>, _: Option<&gpui::InspectorElementId>, b: gpui::Bounds<gpui::Pixels>, _: &mut gpui::Style, _: &mut (), window: &mut gpui::Window, _: &mut App) {
        let line = self.shape(window);
        let base = b.origin.y + (px(self.line_h) - (line.ascent + line.descent)) / 2. + line.ascent;
        let size = px(self.size);
        let xs: Vec<f32> = line.runs.iter().flat_map(|r| r.glyphs.iter().map(|g| f32::from(g.position.x))).collect();
        let mut gi = 0usize;
        for r in line.runs.iter() {
            for g in r.glyphs.iter() {
                let k = self.text[..g.index.min(self.text.len())].chars().count() as f32;
                let o = gpui::point(b.origin.x + g.position.x + px(self.ls * k), base);
                let color = match self.grad {
                    None => self.color,
                    Some((ang, c0, s0, c1, s1)) => {
                        let x1 = xs.get(gi + 1).copied().unwrap_or(f32::from(line.width));
                        let cxp = f32::from(g.position.x) + self.ls * k + (x1 - f32::from(g.position.x)) / 2. - f32::from(b.size.width) / 2.;
                        let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
                        let a = ang.to_radians();
                        let (dx, dy) = (a.sin(), -a.cos());
                        let len = (w * dx).abs() + (h * dy).abs();
                        let t = (cxp * dx) / len.max(1.) + 0.5;
                        let p = ((t - s0) / (s1 - s0).max(0.0001)).clamp(0., 1.);
                        crate::theme::mix(c1, c0, p)
                    }
                };
                let _ = window.paint_glyph(o, r.font_id, g.id, size, color);
                gi += 1;
            }
        }
        if self.underline {
            let th = px((self.size / 14.).max(1.).round());
            window.paint_quad(gpui::fill(gpui::Bounds::new(gpui::point(b.origin.x, base + px(3.)), gpui::size(b.size.width, th)), self.color));
        }
    }
}

/// Family for `size` px: InterVariable's opsz axis follows the font size
/// (14..32) in WebView2 / WKWebView, so larger text gets narrower display
/// instances there. WebKitGTK (Linux) always renders the opsz 14 default.
pub fn fam(size: f32) -> &'static str {
    const L: [(f32, &str); 9] = [
        (14., FONT),
        (15., "Tarn Inter 15"),
        (16., "Tarn Inter 16"),
        (18., "Tarn Inter 18"),
        (20., "Tarn Inter 20"),
        (22., "Tarn Inter 22"),
        (24., "Tarn Inter 24"),
        (28., "Tarn Inter 28"),
        (32., "Tarn Inter 32"),
    ];
    if cfg!(target_os = "linux") {
        return FONT;
    }
    let s = size.clamp(14., 32.);
    let mut best = L[0];
    for e in L {
        if (e.0 - s).abs() <= (best.0 - s).abs() {
            best = e;
        }
    }
    best.1
}

/// Wrapped body text with CSS `letter-spacing` (the body's -0.01em): GPUI's
/// own text has no tracking, which makes paragraphs wrap earlier than in
/// WebKit. Shaped once as one line, then broken greedily at spaces.
pub struct Para {
    text: SharedString,
    size: f32,
    line_h: f32,
    font: gpui::Font,
    color: Hsla,
    ls: f32,
    center: bool,
    style: gpui::StyleRefinement,
}

/// `para(text, 14, 20, 400, color)`: body text (letter-spacing -0.01em).
pub fn para(text: impl Into<SharedString>, size: f32, line_h: f32, weight: f32, color: Hsla) -> Para {
    Para {
        text: text.into(),
        size,
        line_h,
        font: gpui::Font { weight: fw(weight), features: features(), ..gpui::font(fam(size)) },
        color,
        ls: -0.01 * size,
        center: false,
        style: gpui::StyleRefinement::default(),
    }
}

impl Para {
    pub fn ls_em(mut self, em: f32) -> Self {
        self.ls = em * self.size;
        self
    }
    pub fn centered(mut self) -> Self {
        self.center = true;
        self
    }
}

/// Glyph x per byte index (letter spacing applied) and the line breaks for
/// `avail`: each line is (start byte, end byte, width).
fn para_lines(text: &str, line: &gpui::ShapedLine, ls: f32, avail: Option<f32>) -> Vec<(usize, usize, f32)> {
    // x(i): left edge of the char starting at byte i.
    let n = text.len();
    let mut xs = vec![f32::NAN; n + 1];
    for r in line.runs.iter() {
        for g in r.glyphs.iter() {
            if g.index < n && xs[g.index].is_nan() {
                xs[g.index] = f32::from(g.position.x);
            }
        }
    }
    xs[n] = f32::from(line.width);
    let mut k = 0usize;
    for (i, _) in text.char_indices() {
        if xs[i].is_nan() {
            xs[i] = if i == 0 { 0. } else { xs[..i].iter().rev().find(|v| !v.is_nan()).copied().unwrap_or(0.) };
        }
        xs[i] += ls * k as f32;
        k += 1;
    }
    xs[n] += ls * k as f32;
    let x = |i: usize| xs[i];
    // word boundaries: (word start, word end)
    let mut words = vec![];
    let mut start = None;
    for (i, c) in text.char_indices() {
        if c == ' ' {
            if let Some(s) = start.take() {
                words.push((s, i));
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    if let Some(s) = start {
        words.push((s, n));
    }
    let mut out = vec![];
    let mut i = 0;
    while i < words.len() {
        let a = words[i].0;
        let mut j = i;
        while j + 1 < words.len() {
            let w = x(words[j + 1].1) - x(a);
            if avail.map(|m| w > m + 0.01).unwrap_or(false) {
                break;
            }
            j += 1;
        }
        let b = words[j].1;
        out.push((a, b, x(b) - x(a)));
        i = j + 1;
    }
    out
}

impl gpui::Styled for Para {
    fn style(&mut self) -> &mut gpui::StyleRefinement {
        &mut self.style
    }
}

impl gpui::Element for Para {
    type RequestLayoutState = ();
    type PrepaintState = ();
    fn id(&self) -> Option<gpui::ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }
    fn request_layout(&mut self, _: Option<&gpui::GlobalElementId>, _: Option<&gpui::InspectorElementId>, window: &mut gpui::Window, _cx: &mut App) -> (gpui::LayoutId, ()) {
        use gpui::Refineable as _;
        let mut style = gpui::Style::default();
        style.refine(&self.style);
        let (text, font, size, ls, lh, color) = (self.text.clone(), self.font.clone(), self.size, self.ls, self.line_h, self.color);
        let id = window.request_measured_layout(style, move |known, avail, window, _| {
            let run = gpui::TextRun { len: text.len(), font: font.clone(), color, background_color: None, underline: None, strikethrough: None };
            let line = window.text_system().shape_line(text.clone(), px(size), &[run], None);
            let lim = match (known.width, avail.width) {
                (Some(w), _) => Some(f32::from(w)),
                (None, gpui::AvailableSpace::Definite(w)) => Some(f32::from(w)),
                (None, gpui::AvailableSpace::MinContent) => Some(0.),
                (None, gpui::AvailableSpace::MaxContent) => None,
            };
            let lines = para_lines(&text, &line, ls, lim);
            let w = lines.iter().map(|l| l.2).fold(0f32, f32::max);
            gpui::size(known.width.unwrap_or(px(w.ceil())), px(lh * lines.len().max(1) as f32))
        });
        (id, ())
    }
    fn prepaint(&mut self, _: Option<&gpui::GlobalElementId>, _: Option<&gpui::InspectorElementId>, _: gpui::Bounds<gpui::Pixels>, _: &mut (), _: &mut gpui::Window, _: &mut App) {}
    fn paint(&mut self, _: Option<&gpui::GlobalElementId>, _: Option<&gpui::InspectorElementId>, b: gpui::Bounds<gpui::Pixels>, _: &mut (), _: &mut (), window: &mut gpui::Window, _: &mut App) {
        let run = gpui::TextRun { len: self.text.len(), font: self.font.clone(), color: self.color, background_color: None, underline: None, strikethrough: None };
        let line = window.text_system().shape_line(self.text.clone(), px(self.size), &[run], None);
        let lines = para_lines(&self.text, &line, self.ls, Some(f32::from(b.size.width)));
        let size = px(self.size);
        let asc = line.ascent;
        let pad = (px(self.line_h) - (line.ascent + line.descent)) / 2.;
        // byte -> line index / x offset of that line's start
        let mut starts: Vec<(usize, usize, f32, f32)> = vec![]; // (a, b, glyph x of a, dx)
        for (a, e, w) in &lines {
            let ga = line
                .runs
                .iter()
                .flat_map(|r| r.glyphs.iter())
                .find(|g| g.index >= *a)
                .map(|g| f32::from(g.position.x))
                .unwrap_or(0.);
            let dx = if self.center { (f32::from(b.size.width) - w) / 2. } else { 0. };
            starts.push((*a, *e, ga, dx));
        }
        for r in line.runs.iter() {
            for g in r.glyphs.iter() {
                let Some((li, (a, _, ga, dx))) = starts.iter().enumerate().find(|(_, s)| g.index >= s.0 && g.index < s.1) else { continue };
                let k = self.text[*a..g.index.min(self.text.len())].chars().count() as f32;
                let x = b.origin.x + px(dx + f32::from(g.position.x) - ga + self.ls * k);
                let y = b.origin.y + pad + asc + px(self.line_h * li as f32);
                let _ = window.paint_glyph(gpui::point(x, y), r.font_id, g.id, size, self.color);
            }
        }
    }
}
