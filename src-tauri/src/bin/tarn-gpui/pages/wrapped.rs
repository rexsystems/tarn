//! `Wrapped.svelte`: story-style recap of the local listen history, one big
//! fact per slide, auto-advancing, then a summary card.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui::{deferred, div, prelude::*, px, AnyElement, Context, Hsla, KeyDownEvent, MouseButton, SharedString, Window};
use tarn_lib::models::Track;

use crate::app::Tarn;
use crate::covers::{CoverState, Covers};
use crate::i18n::{tr, trf};
use crate::pages::stats::{fmt_listen, group, Summary};
use crate::theme::{hex, mix, white_a};
use crate::ui::{self, CoverOpts};

const SLIDE_MS: f32 = 7000.;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Slide {
    Intro,
    Minutes,
    Artist,
    Songs,
    Album,
    Clock,
    Streak,
    Outro,
}

pub struct WrappedState {
    pub idx: usize,
    pub elapsed: f32,
    pub tick: Option<Instant>,
    pub held: bool,
    pub slide_at: Instant,
    pub open_at: Instant,
    /// Tone transition: colours at the moment the slide changed.
    pub tone_from: Option<Tone>,
    pub tone_at: Instant,
    /// Background art that is fading in, and when it appeared.
    pub art: Option<(String, Instant)>,
}

impl Default for WrappedState {
    fn default() -> Self {
        let now = Instant::now();
        Self { idx: 0, elapsed: 0., tick: None, held: false, slide_at: now, open_at: now, tone_from: None, tone_at: now, art: None }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tone {
    pub bg: Hsla,
    pub c: [Hsla; 3],
}

fn tone(name: &str, accent: Hsla) -> Tone {
    let base = Tone { bg: hex(0x0d0b10), c: [accent, hex(0x7a3cff), hex(0xff4d6d)] };
    let t = |bg: u32, a: u32, b: u32, c: u32| Tone { bg: hex(bg), c: [hex(a), hex(b), hex(c)] };
    match name {
        "minutes" => t(0x06120f, 0x18c29c, 0x0f6bff, 0xb8ff5a),
        "artist" => t(0x140a0a, 0xff7a45, 0xff2e7e, 0xffd166),
        "songs" => t(0x0e0816, 0x8b5cf6, 0xec4899, 0x22d3ee),
        "album" => t(0x120d06, 0xf59e0b, 0xef4444, 0xa3e635),
        "dawn" => t(0x1a1010, 0xfbbf24, 0xfb7185, 0x60a5fa),
        "day" => t(0x07131a, 0x38bdf8, 0xfacc15, 0x34d399),
        "dusk" => t(0x140a14, 0xf97316, 0xa855f7, 0xec4899),
        "night" => t(0x05060f, 0x6366f1, 0x0ea5e9, 0xc084fc),
        "streak" => t(0x140606, 0xef4444, 0xf97316, 0xfacc15),
        "outro" => Tone { c: [base.c[0], base.c[1], hex(0x22d3ee)], ..base },
        _ => base,
    }
}

/// `cubic-bezier(0.22, 1, 0.36, 1)` (--ease).
pub fn ease(t: f32) -> f32 {
    bezier(0.22, 1., 0.36, 1., t)
}

pub fn bezier(x1: f32, y1: f32, x2: f32, y2: f32, t: f32) -> f32 {
    if t <= 0. {
        return 0.;
    }
    if t >= 1. {
        return 1.;
    }
    let f = |a: f32, b: f32, s: f32| 3. * a * s * (1. - s) * (1. - s) + 3. * b * s * s * (1. - s) + s * s * s;
    let (mut lo, mut hi) = (0f32, 1f32);
    for _ in 0..30 {
        let mid = (lo + hi) / 2.;
        if f(x1, x2, mid) < t {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    f(y1, y2, (lo + hi) / 2.)
}

fn ease_in_out(t: f32) -> f32 {
    bezier(0.42, 0., 0.58, 1., t)
}

fn lerp_c(a: Hsla, b: Hsla, p: f32) -> Hsla {
    mix(b, a, p)
}

/// A circle of radius `r` under `filter: blur(sigma)`, as a radial gradient.
fn blob_svg(color: Hsla, r: f32, sigma: f32, alpha: f32) -> Arc<gpui::Image> {
    thread_local!(static C: std::cell::RefCell<HashMap<String, Arc<gpui::Image>>> = std::cell::RefCell::new(HashMap::new()));
    let c: gpui::Rgba = color.into();
    let col = format!("rgb({},{},{})", (c.r * 255.).round(), (c.g * 255.).round(), (c.b * 255.).round());
    let outer = r + 3. * sigma;
    // Blurred disc profile ~ 0.5 * erfc((d - r) / (sigma * sqrt 2)).
    let erfc = |x: f32| {
        let z = x.abs();
        let t = 1. / (1. + 0.5 * z);
        let y = t * (-z * z - 1.26551223 + t * (1.00002368 + t * (0.37409196 + t * (0.09678418 + t * (-0.18628806 + t * (0.27886807 + t * (-1.13520398 + t * (1.48851587 + t * (-0.82215223 + t * 0.17087277))))))))).exp();
        if x >= 0. {
            y
        } else {
            2. - y
        }
    };
    let mut stops = String::new();
    for i in 0..=24 {
        let d = outer * i as f32 / 24.;
        let a = 0.5 * erfc((d - r) / (sigma * std::f32::consts::SQRT_2)) * alpha;
        stops.push_str(&format!(r#"<stop offset="{}" stop-color="{col}" stop-opacity="{:.4}"/>"#, i as f32 / 24., a.clamp(0., 1.)));
    }
    let s = (outer * 2.).round();
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{s}" height="{s}" viewBox="0 0 {s} {s}"><defs><radialGradient id="g" cx="0.5" cy="0.5" r="0.5">{stops}</radialGradient></defs><rect width="{s}" height="{s}" fill="url(#g)"/></svg>"#
    );
    C.with(|m| m.borrow_mut().entry(svg.clone()).or_insert_with(|| Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Svg, svg.into_bytes()))).clone())
}

pub struct Facts {
    pub slides: Vec<Slide>,
    pub minutes: i64,
    pub minutes_line: String,
    pub artist_share: i64,
    pub peak_hour: usize,
    pub peak_day: &'static str,
    pub persona: (String, String, &'static str),
}

const DAY_NAMES: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];

fn first_max(v: &[f64]) -> usize {
    let m = v.iter().cloned().fold(f64::MIN, f64::max);
    v.iter().position(|x| *x == m).unwrap_or(0)
}

pub fn facts(s: &Summary) -> Facts {
    let top_artist = s.top_artists.first();
    let mut slides = vec![Slide::Intro, Slide::Minutes];
    if top_artist.is_some() {
        slides.push(Slide::Artist);
    }
    if !s.top_tracks.is_empty() {
        slides.push(Slide::Songs);
    }
    if s.top_albums.first().map(|a| a.plays > 1).unwrap_or(false) {
        slides.push(Slide::Album);
    }
    slides.push(Slide::Clock);
    if s.longest_streak > 1 || s.busiest_day.is_some() {
        slides.push(Slide::Streak);
    }
    slides.push(Slide::Outro);
    let minutes = (s.secs / 60.).round() as i64;
    let days = s.secs / 86400.;
    let minutes_line = if days >= 1. {
        let n = format!("{days:.1}");
        let n = n.strip_suffix(".0").unwrap_or(&n).to_string();
        trf("That's {n} full days of music.", &[("n", &n)])
    } else {
        let albums = ((minutes as f64 / 45.).round() as i64).max(1);
        if albums > 1 {
            trf("That's about {n} albums back to back.", &[("n", &albums.to_string())])
        } else {
            tr("A good start. Keep the music going.")
        }
    };
    let artist_share = top_artist.filter(|_| s.secs > 0.).map(|a| (a.secs / s.secs * 100.).round() as i64).unwrap_or(0);
    let peak_hour = first_max(&s.by_hour);
    let peak_day = DAY_NAMES[first_max(&s.by_day)];
    let h = peak_hour;
    let persona = if (5..11).contains(&h) {
        (tr("Early bird"), tr("Your music starts with the day."), "dawn")
    } else if (11..17).contains(&h) {
        (tr("Daytime groover"), tr("Music keeps your day moving."), "day")
    } else if (17..22).contains(&h) {
        (tr("Evening unwinder"), tr("Evenings are when you press play."), "dusk")
    } else {
        (tr("Night owl"), tr("Your best listening happens after dark."), "night")
    };
    Facts { slides, minutes, minutes_line, artist_share, peak_hour, peak_day, persona }
}

/// `toLocaleTimeString(undefined, { hour: 'numeric' })` in en-US.
fn hour_label(h: usize) -> String {
    let (n, ap) = match h {
        0 => (12, "AM"),
        1..=11 => (h, "AM"),
        12 => (12, "PM"),
        _ => (h - 12, "PM"),
    };
    format!("{n} {ap}")
}

impl Tarn {
    pub fn open_wrapped(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stats.wrapped_open = true;
        self.wr = WrappedState::default();
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub fn close_wrapped(&mut self, cx: &mut Context<Self>) {
        self.stats.wrapped_open = false;
        cx.notify();
    }

    fn wr_tone_now(&self, f: &Facts, accent: Hsla) -> Tone {
        let cur = f.slides[self.wr.idx.min(f.slides.len() - 1)];
        let target = tone(self.wr_tone_name(cur, f), accent);
        match self.wr.tone_from {
            Some(from) => {
                let p = ease((self.wr.tone_at.elapsed().as_secs_f32() * 1000. / 700.).min(1.));
                Tone { bg: lerp_c(from.bg, target.bg, p), c: [0, 1, 2].map(|i| lerp_c(from.c[i], target.c[i], p)) }
            }
            None => target,
        }
    }

    fn wr_tone_name(&self, cur: Slide, f: &Facts) -> &'static str {
        match cur {
            Slide::Intro => "intro",
            Slide::Minutes => "minutes",
            Slide::Artist => "artist",
            Slide::Songs => "songs",
            Slide::Album => "album",
            Slide::Clock => f.persona.2,
            Slide::Streak => "streak",
            Slide::Outro => "outro",
        }
    }

    pub fn wr_go(&mut self, n: isize, cx: &mut Context<Self>) {
        let Some(s) = self.stats.summary.clone() else { return };
        let f = facts(&s);
        let n = n.max(0) as usize;
        if n > f.slides.len() - 1 {
            return;
        }
        if n != self.wr.idx {
            self.wr.tone_from = Some(self.wr_tone_now(&f, ui::theme(cx).accent));
            self.wr.tone_at = Instant::now();
        }
        self.wr.idx = n;
        self.wr.elapsed = 0.;
        self.wr.slide_at = Instant::now();
        cx.notify();
    }

    /// Capture-phase keys while Wrapped is open (owns the keyboard).
    pub fn wrapped_key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        if !self.stats.wrapped_open || self.card.open {
            return false;
        }
        match e.keystroke.key.as_str() {
            "escape" => self.close_wrapped(cx),
            "right" | "space" | "enter" => self.wr_go(self.wr.idx as isize + 1, cx),
            "left" => self.wr_go(self.wr.idx as isize - 1, cx),
            _ => {}
        }
        true
    }

    pub fn render_wrapped(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.stats.wrapped_open || !matches!(self.view, crate::app::View::Stats) {
            return None;
        }
        let s = self.stats.summary.clone().filter(|s| s.plays > 0)?;
        let f = facts(&s);
        let last = self.wr.idx >= f.slides.len() - 1;
        // rAF tick
        let now = Instant::now();
        if let Some(t0) = self.wr.tick {
            let dt = (now - t0).as_secs_f32() * 1000.;
            if !self.wr.held && !last && !self.card.open {
                self.wr.elapsed += dt;
                if self.wr.elapsed >= SLIDE_MS {
                    self.wr_go(self.wr.idx as isize + 1, cx);
                }
            }
        }
        self.wr.tick = Some(now);
        window.request_animation_frame();

        let vp = window.viewport_size();
        let (vw, vh) = (f32::from(vp.width), f32::from(vp.height));
        let top = crate::shell::TITLEBAR;
        let (w, h) = (vw, vh - top);
        let vmax = vw.max(vh);
        let cur = f.slides[self.wr.idx.min(f.slides.len() - 1)];
        let tn = self.wr_tone_now(&f, ui::theme(cx).accent);
        let title = self.wrapped_title();
        let subtitle = tr(self.stats.range.label());
        let top_artist = s.top_artists.first().cloned();
        let artist_art = top_artist.as_ref().and_then(|a| self.stats.artist_cover_of(&a.item));
        let bg_art = match cur {
            Slide::Artist | Slide::Outro => artist_art.clone(),
            Slide::Album => s.top_albums.first().and_then(|a| a.item.cover.clone()),
            Slide::Songs => s.top_tracks.first().and_then(|t| t.item.cover.clone()),
            _ => None,
        };
        match (&bg_art, &self.wr.art) {
            (Some(a), Some((b, _))) if a == b => {}
            (Some(a), _) => self.wr.art = Some((a.clone(), now)),
            (None, _) => self.wr.art = None,
        }

        let mut root = div()
            .id("wr")
            .absolute()
            .top(px(top))
            .left_0()
            .w(px(w))
            .h(px(h))
            .overflow_hidden()
            .bg(tn.bg)
            .text_color(gpui::white())
            .font_family(ui::FONT)
            .font_features(ui::features())
            .occlude()
            .child(ui::overlay_mark("wrapped"))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation());
        let open_p = (self.wr.open_at.elapsed().as_secs_f32() * 1000. / 380.).min(1.);
        root = root.opacity(ease(open_p));

        // .wr-art: inset -60px, blur(60px) saturate(1.4) brightness(.55)
        if let Some((src, at)) = self.wr.art.clone() {
            const B: f32 = 360.;
            let (aw, ah) = (w + 120., h + 120.);
            let sz = aw.max(ah);
            let sig = 60. * B / sz;
            let covers = cx.global::<Covers>().clone();
            if let CoverState::Ready(p) = covers.blurred_ex(&src, B, sig, 1.4, 0.55, cx) {
                let k = sz / B;
                let full = (B + 6. * sig) * k;
                let fade = (at.elapsed().as_secs_f32() * 1000. / 900.).min(1.);
                root = root.child(
                    div()
                        .absolute()
                        .left(px(-60. + (aw - sz) / 2. - 3. * sig * k))
                        .top(px(-60. + (ah - sz) / 2. - 3. * sig * k))
                        .size(px(full))
                        .opacity(fade)
                        .child(gpui::img(p.to_path_buf()).size_full()),
                );
            }
        }

        // .wr-blobs: blur(70px), opacity .75
        let t = self.wr.open_at.elapsed().as_secs_f32();
        let drift = |dur: f32| {
            let c = (t / dur) % 2.;
            ease_in_out(if c > 1. { 2. - c } else { c })
        };
        let blob = |color: Hsla, d: f32, alpha: f32, x: f32, y: f32, dur: f32| {
            let p = drift(dur);
            let sc = 1. + 0.12 * p;
            // One raster per blob (scale the element, not the SVG), so the
            // drift never waits on a fresh image.
            let r = (d / 2.).round();
            let (cx_, cy_) = (x + d / 2. + 6. * vmax / 100. * p, y + d / 2. + 4. * vmax / 100. * p);
            let outer = (r + 3. * 70.) * sc;
            gpui::img(blob_svg(color, r, 70., alpha * 0.75))
                .absolute()
                .left(px(cx_ - outer))
                .top(px(cy_ - outer))
                .size(px(outer * 2.))
        };
        let d1 = 0.46 * vmax;
        let d3 = 0.26 * vmax;
        // Colour changes fade like the CSS background transition (900ms):
        // cross-fade the old and new blobs.
        let blob_p = self.wr.tone_from.map(|_| ease((self.wr.tone_at.elapsed().as_secs_f32() * 1000. / 900.).min(1.))).unwrap_or(1.);
        let accent = ui::theme(cx).accent;
        let target = tone(self.wr_tone_name(cur, &f), accent);
        let from = self.wr.tone_from.unwrap_or(target);
        let mut blobs = div().absolute().inset_0();
        for (tn_, a) in [(from, 1. - blob_p), (target, blob_p)] {
            if a <= 0.001 {
                continue;
            }
            blobs = blobs.child(
                div()
                    .absolute()
                    .inset_0()
                    .opacity(a)
                    .child(blob(tn_.c[0], d1, 0.55, -0.14 * vmax, -0.16 * vmax, 18.))
                    .child(blob(tn_.c[1], d1, 0.5, w + 0.16 * vmax - d1, h + 0.18 * vmax - d1, 22.))
                    .child(blob(tn_.c[2], d3, 0.28, 0.38 * w, 0.46 * h, 14.)),
            );
        }
        root = root.child(blobs);

        // .wr-top
        let mut bars = div().flex_1().flex().gap(px(5.));
        for i in 0..f.slides.len() {
            let pct = if i < self.wr.idx {
                1.
            } else if i == self.wr.idx {
                if last {
                    1.
                } else {
                    (self.wr.elapsed / SLIDE_MS).min(1.)
                }
            } else {
                0.
            };
            bars = bars.child(
                div().flex_1().h(px(3.)).rounded(px(3.)).bg(white_a(0.25)).overflow_hidden().child(div().h_full().w(gpui::relative(pct)).bg(gpui::white())),
            );
        }
        let xb = div()
            .id("wr-x")
            .flex_none()
            .size(px(40.))
            .rounded_full()
            .border_1()
            .border_color(white_a(0.18))
            .bg(crate::theme::black_a(0.35))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.bg(white_a(0.2)))
            .tooltip(ui::tooltip(format!("{} (Esc)", tr("Close"))))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.close_wrapped(cx);
            }))
            .child(ui::icon_sw("Cancel01Icon", 20., 2.).text_color(gpui::white()));
        let topbar = div().absolute().top_0().left_0().right_0().flex().items_center().gap(px(14.)).py(px(18.)).px(px(22.)).child(bars).child(xb);

        // .wr-stage
        let slide = self.wr_slide(cur, &s, &f, &title, &subtitle, artist_art.as_deref(), w, cx);
        let stage = div()
            .id("wr-stage")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .pt(px(70.))
            .px(px(28.))
            .pb(px(40.))
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.wr.held = true;
                    cx.stop_propagation();
                }),
            )
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.wr.held = false))
            .on_hover(cx.listener(|this, h: &bool, _, _| {
                if !*h {
                    this.wr.held = false;
                }
            }))
            .on_click(cx.listener(move |this, e: &gpui::ClickEvent, _, cx| {
                let x = f32::from(e.position().x);
                if x < w / 3. {
                    this.wr_go(this.wr.idx as isize - 1, cx);
                } else {
                    this.wr_go(this.wr.idx as isize + 1, cx);
                }
            }))
            .child(slide);
        root = root.child(stage).child(topbar);
        Some(deferred(div().absolute().inset_0().child(root)).with_priority(60).into_any_element())
    }

    /// `wr-up` entrance for the n-th child of `.wr-slide`.
    fn wr_up(&self, el: impl IntoElement, delay_ms: f32, dur_ms: f32) -> gpui::Div {
        let t = self.wr.slide_at.elapsed().as_secs_f32() * 1000. - delay_ms;
        let p = ease((t / dur_ms).clamp(0., 1.));
        div().flex().flex_col().items_center().relative().top(px(22. * (1. - p))).opacity(p).child(el)
    }

    #[allow(clippy::too_many_arguments)]
    fn wr_slide(&mut self, cur: Slide, s: &Rc<Summary>, f: &Facts, title: &str, subtitle: &str, artist_art: Option<&str>, w: f32, cx: &mut Context<Self>) -> AnyElement {
        let vw = w;
        let sw = (w - 56.).min(720.).max(0.);
        let mut kids: Vec<AnyElement> = vec![];
        let kicker = |text: &str, cx: &mut Context<Self>| ui::spaced(text.to_uppercase(), 13., 20., 600., white_a(0.72), 0.14, cx);
        let sub = |text: String| ui::para(text, 18., 26.1, 400., white_a(0.85)).centered().w_full().mt(px(10.));
        let small = |text: String| ui::para(text, 14., 20., 400., white_a(0.65)).centered().w_full().mt(px(14.));
        let big_size = (0.055 * vw).clamp(34., 64.);
        let big = |text: String| ui::para(text, big_size, big_size * 1.02, 800., gpui::white()).ls_em(-0.02).centered().w_full().mt(px(8.));
        let num_size = (0.15 * vw).clamp(72., 180.);
        let tone = self.wr_tone_now(f, ui::theme(cx).accent);
        let num = |text: String, cx: &mut Context<Self>| ui::spaced(text, num_size, num_size * 0.9, 800., gpui::white(), -0.04, cx).gradient(120., gpui::white(), 0.2, tone.c[2], 1.);
        let unit = |text: String| ui::txt(22., 20., 700., gpui::white()).child(text);
        match cur {
            Slide::Intro => {
                let hs = (0.08 * vw).clamp(44., 96.);
                kids.push(kicker(subtitle, cx).into_any_element());
                kids.push(ui::para(title.to_string(), hs, hs * 0.95, 800., gpui::white()).ls_em(-0.03).centered().w_full().my(px(6.)).into_any_element());
                kids.push(sub(tr("Let's look back at what you listened to.")).into_any_element());
                let pulse = {
                    let c = (self.wr.open_at.elapsed().as_secs_f32() / 2.) % 1.;
                    let e = ease_in_out(if c < 0.5 { c * 2. } else { 2. - c * 2. });
                    1. - 0.65 * e
                };
                kids.push(div().mt(px(34.)).opacity(pulse).child(ui::txt(13., 20., 400., white_a(0.5)).child(tr("Tap to continue"))).into_any_element());
            }
            Slide::Minutes => {
                let p = (self.wr.slide_at.elapsed().as_secs_f32() * 1000. / 1600.).min(1.);
                let shown = (f.minutes as f32 * (1. - (1. - p).powi(3))).round() as u64;
                kids.push(kicker(&tr("You listened for"), cx).into_any_element());
                kids.push(num(group(shown), cx).into_any_element());
                kids.push(unit(tr("minutes")).into_any_element());
                kids.push(sub(f.minutes_line.clone()).into_any_element());
                kids.push(
                    small(trf(
                        "{plays} plays · {tracks} different songs · {artists} artists",
                        &[("plays", &group(s.plays)), ("tracks", &group(s.tracks as u64)), ("artists", &group(s.artists as u64))],
                    ))
                    .into_any_element(),
                );
            }
            Slide::Artist => {
                let a = s.top_artists[0].clone();
                kids.push(kicker(&tr("Your top artist"), cx).into_any_element());
                let id = a.item.id.clone();
                let mut portrait = div()
                    .id("wr-portrait")
                    .mt(px(14.))
                    .mb(px(6.))
                    .size(px(220.))
                    .rounded_full()
                    .shadow(vec![ui::shadow(0., 24., 70., crate::theme::black_a(0.5)), gpui::BoxShadow { color: white_a(0.08), offset: gpui::point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(6.), inset: false }])
                    .child(ui::cover(CoverOpts { src: artist_art, w: 220., h: 220., radius: 110., round: true, video_id: None }, cx));
                if let Some(id) = id {
                    portrait = portrait.cursor_pointer().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.stats.wrapped_open = false;
                        this.go_artist(&id, cx);
                    }));
                } else {
                    portrait = portrait.cursor_default();
                }
                kids.push(portrait.into_any_element());
                kids.push(big(a.item.name.clone()).into_any_element());
                let line1 = format!("{} · {}", trf("{n} plays", &[("n", &a.plays.to_string())]), fmt_listen(a.secs));
                let mut c = div().flex().flex_col().items_center().w_full().mt(px(10.)).child(ui::para(line1, 18., 26.1, 400., white_a(0.85)).centered().w_full());
                if f.artist_share >= 5 {
                    c = c.child(ui::para(trf("{p}% of everything you played", &[("p", &f.artist_share.to_string())]), 18., 26.1, 400., white_a(0.85)).centered().w_full());
                }
                kids.push(c.into_any_element());
            }
            Slide::Songs => {
                kids.push(kicker(&tr("Your top songs"), cx).into_any_element());
                let all: Rc<Vec<Track>> = Rc::new(s.top_tracks.iter().map(|x| x.item.clone()).collect());
                let mut list = div().mt(px(14.)).w(px(sw.min(560.))).flex().flex_col().gap(px(8.));
                for (i, r) in s.top_tracks.iter().take(5).enumerate() {
                    let first = i == 0;
                    let cs = if first { 72. } else { 52. };
                    let all = all.clone();
                    let row = div()
                        .id(SharedString::from(format!("wr-s{i}")))
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(14.))
                        .when(first, |d| d.pt(px(12.)).pb(px(12.)).pl(px(12.)).pr(px(16.)).bg(white_a(0.16)))
                        .when(!first, |d| d.pt(px(8.)).pb(px(8.)).pl(px(10.)).pr(px(14.)).bg(white_a(0.08)))
                        .rounded(px(14.))
                        .cursor_pointer()
                        .hover(|st| st.bg(white_a(0.16)))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.play_tracks(&all, i, None, cx);
                        }))
                        .child(div().w(px(22.)).flex_none().flex().justify_center().child(ui::txt(18., 20., 800., white_a(0.6)).child((i + 1).to_string())))
                        .child(div().flex_none().child(ui::cover(CoverOpts { src: r.item.cover.as_deref(), w: cs, h: cs, radius: 8., round: false, video_id: Some(&r.item.id) }, cx)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(ui::one_line(ui::txt(if first { 20. } else { 16. }, 20., 700., gpui::white())).child(r.item.title.clone()))
                                .child(ui::one_line(ui::txt(13., 20., 400., white_a(0.65))).child(r.item.artists.join(", "))),
                        )
                        .child(div().flex_none().child(ui::txt(14., 20., 700., white_a(0.75)).child(format!("{}×", r.plays))));
                    // li: wr-up 600ms, delay 200 + i*110 (inside the list's own 120ms entrance)
                    list = list.child(self.wr_up(row, 200. + i as f32 * 110., 600.).items_stretch());
                }
                kids.push(list.into_any_element());
            }
            Slide::Album => {
                let a = s.top_albums[0].clone();
                kids.push(kicker(&tr("The album you kept coming back to"), cx).into_any_element());
                kids.push(
                    div()
                        .mt(px(14.))
                        .mb(px(6.))
                        .size(px(240.))
                        .rounded(px(14.))
                        .shadow(vec![ui::shadow(0., 24., 70., crate::theme::black_a(0.5)), gpui::BoxShadow { color: white_a(0.08), offset: gpui::point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(6.), inset: false }])
                        .child(ui::cover(CoverOpts { src: a.item.cover.as_deref(), w: 240., h: 240., radius: 14., round: false, video_id: None }, cx))
                        .into_any_element(),
                );
                kids.push(big(a.item.name.clone()).into_any_element());
                kids.push(sub(format!("{} · {}", a.item.artist, trf("{n} plays", &[("n", &a.plays.to_string())]))).into_any_element());
            }
            Slide::Clock => {
                kids.push(kicker(&tr("Your listening personality"), cx).into_any_element());
                kids.push(big(f.persona.0.clone()).into_any_element());
                kids.push(sub(f.persona.1.clone()).into_any_element());
                let hmax = s.by_hour.iter().cloned().fold(1f64, f64::max);
                let t_ms = self.wr.slide_at.elapsed().as_secs_f32() * 1000.;
                let mut clock = div().mt(px(26.)).mb(px(4.)).w(px(sw.min(520.))).h(px(120.)).flex().items_end().gap(px(4.));
                for (hr, v) in s.by_hour.iter().enumerate() {
                    let peak = hr == f.peak_hour;
                    let gp = ease(((t_ms - 300. - hr as f32 * 25.) / 700.).clamp(0., 1.));
                    let hh = (0.06 + (*v / hmax) as f32 * 0.94) * 120. * gp;
                    let mut bar = div().flex_1().h(px(hh)).rounded_tl(px(4.)).rounded_tr(px(4.)).rounded_bl(px(2.)).rounded_br(px(2.));
                    bar = if peak { bar.bg(gpui::white()).shadow(vec![ui::shadow(0., 0., 18., tone.c[2])]) } else { bar.bg(white_a(0.28)) };
                    clock = clock.child(bar);
                }
                kids.push(clock.into_any_element());
                kids.push(small(trf("Peak hour: {h} · Favourite day: {d}", &[("h", &hour_label(f.peak_hour)), ("d", &tr(f.peak_day))])).into_any_element());
            }
            Slide::Streak => {
                if s.longest_streak > 1 {
                    kids.push(kicker(&tr("Your longest streak"), cx).into_any_element());
                    kids.push(num(s.longest_streak.to_string(), cx).into_any_element());
                    kids.push(unit(tr("days in a row")).into_any_element());
                    if s.current_streak > 1 {
                        kids.push(sub(trf("And you're on a {n}-day run right now.", &[("n", &s.current_streak.to_string())])).into_any_element());
                    }
                }
                if let Some((d, secs)) = s.busiest_day {
                    kids.push(small(format!("{}: {} · {}", tr("Biggest day"), d.format("%A, %B %-d"), fmt_listen(secs))).into_any_element());
                }
            }
            Slide::Outro => {
                let cw = sw.min(620.);
                let mut head = div().flex().items_center().gap(px(18.)).mb(px(22.));
                if let Some(a) = artist_art {
                    head = head.child(
                        div()
                            .flex_none()
                            .size(px(84.))
                            .rounded_full()
                            .shadow(vec![gpui::BoxShadow { color: white_a(0.2), offset: gpui::point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(3.), inset: false }])
                            .child(ui::cover(CoverOpts { src: Some(a), w: 84., h: 84., radius: 42., round: true, video_id: None }, cx)),
                    );
                }
                head = head.child(
                    div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(kicker(subtitle, cx))
                        .child(div().mt(px(4.)).child(ui::spaced(title.to_string(), 28., 20., 800., gpui::white(), -0.02, cx))),
                );
                let col = |h: String, items: Vec<String>, cx: &mut Context<Self>| {
                    let mut ol = div().flex().flex_col().gap(px(5.));
                    // The webview clips the ::marker numbers (li has overflow: hidden), so none show.
                    for it in items {
                        ol = ol.child(div().pl(px(20.)).min_w_0().child(ui::one_line(ui::txt(15., 20., 600., gpui::white())).child(it)));
                    }
                    div()
                        .flex_basis(px(0.))
                        .flex_grow(1.)
                        .min_w_0()
                        .child(div().mb(px(8.)).child(ui::spaced(h.to_uppercase(), 12., 20., 700., white_a(0.6), 0.12, cx)))
                        .child(ol)
                };
                let cols = div()
                    .flex()
                    .gap(px(22.))
                    .child(col(tr("Top artists"), s.top_artists.iter().take(5).map(|a| a.item.name.clone()).collect(), cx))
                    .child(col(tr("Top songs"), s.top_tracks.iter().take(5).map(|t| t.item.title.clone()).collect(), cx));
                let kpi = |b: String, l: String| {
                    div()
                        .flex_basis(px(0.))
                        .flex_grow(1.)
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(ui::one_line(ui::txt(20., 20., 800., gpui::white())).child(b))
                        .child(ui::txt(12., 20., 400., white_a(0.6)).child(l))
                };
                let kpis = div()
                    .flex()
                    .gap(px(12.))
                    .mt(px(22.))
                    .pt(px(18.))
                    .border_t_1()
                    .border_color(white_a(0.15))
                    .child(kpi(group(f.minutes.max(0) as u64), tr("minutes")))
                    .child(kpi(group(s.tracks as u64), tr("songs")))
                    .child(kpi(f.persona.0.clone(), tr("personality")));
                let card = div()
                    .id("wr-card")
                    .w(px(cw))
                    .pt(px(26.))
                    .pb(px(26.))
                    .px(px(28.))
                    .rounded(px(22.))
                    .bg(gpui::linear_gradient(140., gpui::linear_color_stop(white_a(0.16), 0.), gpui::linear_color_stop(white_a(0.05), 1.)))
                    .border_1()
                    .border_color(white_a(0.18))
                    .shadow(vec![ui::shadow(0., 30., 80., crate::theme::black_a(0.45))])
                    .cursor_default()
                    .child(head)
                    .child(cols)
                    .child(kpis);
                kids.push(card.into_any_element());
                let btn = |id: &'static str, label: String, primary: bool| {
                    let (bg, fg, hov) = if primary { (gpui::white(), hex(0x111111), hex(0xf1f1f1)) } else { (white_a(0.14), gpui::white(), white_a(0.24)) };
                    div()
                        .id(id)
                        .px(px(20.))
                        .py(px(11.))
                        .rounded_full()
                        .bg(bg)
                        .cursor_pointer()
                        .hover(move |s| s.bg(hov).mt(px(-1.)).mb(px(1.)))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(ui::txt(14., 20., 700., fg).child(label))
                };
                let mut actions = div().flex().flex_wrap().justify_center().gap(px(10.)).mt(px(18.));
                if !s.top_tracks.is_empty() {
                    let all: Rc<Vec<Track>> = Rc::new(s.top_tracks.iter().map(|x| x.item.clone()).collect());
                    actions = actions.child(btn("wr-play", tr("Play your top songs"), true).on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.play_tracks(&all, 0, None, cx);
                        this.close_wrapped(cx);
                    })));
                }
                let recap = crate::card::Recap {
                    title: title.to_string(),
                    minutes: group(f.minutes.max(0) as u64),
                    minutes_label: tr("minutes"),
                    artists_label: tr("Top artists"),
                    artists: s.top_artists.iter().take(5).map(|a| a.item.name.clone()).collect(),
                    songs_label: tr("Top songs"),
                    songs: s.top_tracks.iter().take(5).map(|t| t.item.title.clone()).collect(),
                    persona: f.persona.0.clone(),
                    cover: None,
                };
                let recap = std::cell::Cell::new(Some(recap));
                let art = artist_art.map(str::to_string).or_else(|| s.top_tracks.first().and_then(|t| t.item.cover.clone()));
                actions = actions.child(btn("wr-share", tr("Share as picture"), false).on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if let Some(r) = recap.take() {
                        this.open_recap_card(r, art.clone(), cx);
                    }
                })));
                actions = actions.child(btn("wr-again", tr("Watch again"), false).on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.wr_go(0, cx);
                })));
                kids.push(actions.into_any_element());
            }
        }
        const DELAYS: [f32; 5] = [0., 120., 260., 420., 560.];
        let mut col = div().w(px(sw)).flex().flex_col().items_center().gap(px(10.));
        for (i, k) in kids.into_iter().enumerate() {
            col = col.child(self.wr_up(k, DELAYS[i.min(4)], 700.).w_full());
        }
        col.into_any_element()
    }
}
