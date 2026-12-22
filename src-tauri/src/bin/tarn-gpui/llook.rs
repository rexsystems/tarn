//! LyricsLook.svelte: the "Lyrics look" popover of the fullscreen player
//! (style, font, alignment, colour, uppercase, size, background video), plus
//! a small colour picker standing in for the webview's `<input type=color>`.

use gpui::{
    canvas, deferred, div, point, prelude::*, px, AnyElement, Bounds, Context, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PathBuilder, Pixels, SharedString, Window,
};

use crate::app::Tarn;
use crate::i18n::tr;
use crate::theme::{hex, mix, rgba8, white_a, Theme};
use crate::ui::{self, fw};
use crate::widgets;

pub const STYLES: [(&str, &str, &str); 8] = [
    ("classic", "Classic", "Scrolling column next to the cover"),
    ("spotlight", "Spotlight", "One big line, neighbours above and below"),
    ("fisheye", "Fisheye", "Lines bulge out like through a lens"),
    ("lens", "Lens", "Seen through a glass sphere, lines roll over it"),
    ("poster", "Poster", "Words stacked like a gig poster"),
    ("bounce", "Bounce", "Every letter hops as it is sung"),
    ("terminal", "Terminal", "Typed out line by line"),
    ("subtitles", "Subtitles", "Low on screen, made for video"),
];
pub const FONTS: [(&str, &str); 5] = [("sans", "Sans"), ("serif", "Serif"), ("mono", "Mono"), ("condensed", "Condensed"), ("rounded", "Rounded")];
pub const COLORS: [&str; 7] = ["#ffffff", "#ff4fa3", "#ffd23f", "#5cf2a6", "#4fc3ff", "#b28dff", "#ff7a45"];

/// Colour picker state: hue 0..360, saturation and value 0..1.
#[derive(Clone, Copy, Default)]
pub struct Pick {
    pub h: f32,
    pub s: f32,
    pub v: f32,
    /// 1 = dragging the square, 2 = dragging the hue strip.
    pub drag: u8,
    /// 0 = lyrics colour, 1 = accent colour (settings page).
    pub which: u8,
}

pub fn hsv_rgb(h: f32, s: f32, v: f32) -> [u8; 3] {
    let c = v * s;
    let hp = (h.rem_euclid(360.)) / 60.;
    let x = c * (1. - (hp % 2. - 1.).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.),
        1 => (x, c, 0.),
        2 => (0., c, x),
        3 => (0., x, c),
        4 => (x, 0., c),
        _ => (c, 0., x),
    };
    let m = v - c;
    [((r + m) * 255.).round() as u8, ((g + m) * 255.).round() as u8, ((b + m) * 255.).round() as u8]
}

pub fn rgb_hsv(c: [u8; 3]) -> (f32, f32, f32) {
    let (r, g, b) = (c[0] as f32 / 255., c[1] as f32 / 255., c[2] as f32 / 255.);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d == 0. {
        0.
    } else if max == r {
        60. * ((g - b) / d).rem_euclid(6.)
    } else if max == g {
        60. * ((b - r) / d + 2.)
    } else {
        60. * ((r - g) / d + 4.)
    };
    (h, if max == 0. { 0. } else { d / max }, max)
}

pub fn to_hex(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

/// A circle filled with a conic gradient (stops evenly spaced, from `from_deg`).
pub fn paint_conic(window: &mut Window, b: Bounds<Pixels>, stops: &[Hsla], from_deg: f32) {
    let cx = f32::from(b.center().x);
    let cy = f32::from(b.center().y);
    let r = f32::from(b.size.width).min(f32::from(b.size.height)) / 2.;
    let n = 96;
    for i in 0..n {
        let a0 = (from_deg + i as f32 * 360. / n as f32 - 90.).to_radians();
        let a1 = (from_deg + (i + 1) as f32 * 360. / n as f32 - 90.).to_radians() + 0.01;
        let f = (i as f32 + 0.5) / n as f32 * (stops.len() - 1) as f32;
        let k = f.floor() as usize;
        let c = mix(stops[(k + 1).min(stops.len() - 1)], stops[k], f - k as f32);
        let mut pb = PathBuilder::fill();
        pb.move_to(point(px(cx), px(cy)));
        pb.line_to(point(px(cx + r * a0.cos()), px(cy + r * a0.sin())));
        pb.line_to(point(px(cx + r * a1.cos()), px(cy + r * a1.sin())));
        pb.close();
        if let Ok(p) = pb.build() {
            window.paint_path(p, c);
        }
    }
}

impl Tarn {
    fn ll_set(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut tarn_lib::models::Settings)) {
        f(&mut self.settings);
        self.save_settings(cx);
        cx.notify();
    }

    pub fn ll_close(&mut self, cx: &mut Context<Self>) {
        if self.np.ll_open {
            self.np.ll_open = false;
            self.np.ll_pick = None;
            cx.notify();
        }
    }

    /// The popover, anchored above the dock button (`placement="up"`).
    pub fn render_llook(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.np.ll_open || !self.np_layer {
            return None;
        }
        let t = ui::theme(cx);
        let vp = window.viewport_size();
        let (vw, vh) = (f32::from(vp.width), f32::from(vp.height));
        let (_, top, right, _) = ui::anchor_rect("np-ll").unwrap_or((vw - 60., vh - 80., vw - 16., vh - 36.));
        let bottom = (vh - top + 10.).max(8.);
        // Lined up with the button's right edge, as far as the window allows.
        let w = 360f32.min(vw - 24.);
        let r = (vw - right).min(vw - w - 12.).max(8.);
        let max_h = (top - 22.).max(200.);
        let size = self.settings.lyrics_size as f32;
        let dim = self.settings.bg_video_dim as f32;
        self.np.ll_size.update(cx, |s, _| {
            if !s.is_dragging() {
                s.value = size - 70.
            }
        });
        self.np.ll_dim.update(cx, |s, _| {
            if !s.is_dragging() {
                s.value = dim
            }
        });
        let body = self.ll_body(&t, window, cx);
        let pop = div()
            .id("ll-pop")
            .w(px(w))
            .max_h(px(max_h))
            .overflow_y_scroll()
            .p(px(14.))
            .rounded(px(16.))
            .border_1()
            .border_color(t.line_2)
            .bg(mix(t.bg_elev, hex(0x0c0b0a), 0.96))
            .shadow(vec![ui::shadow(0., 12., 40., t.shadow_color())])
            .font_family(ui::FONT)
            .font_features(ui::features())
            .text_color(t.text)
            .text_size(px(14.))
            .line_height(px(20.))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.ll_close(cx)))
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(body);
        let pop = div()
            .absolute()
            .bottom(px(bottom))
            .right(px(r))
            .child(pop)
            .child(ui::overlay_mark("lyrics-look"));
        Some(deferred(div().absolute().inset_0().child(pop)).with_priority(40).into_any_element())
    }

    fn ll_body(&mut self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.settings;
        let style = if s.lyrics_style.is_empty() { "classic".to_string() } else { s.lyrics_style.clone() };
        let font = if s.lyrics_font.is_empty() { "sans".to_string() } else { s.lyrics_font.clone() };
        let align = if s.lyrics_align.is_empty() { "auto".to_string() } else { s.lyrics_align.clone() };
        let color = s.lyrics_color.clone();
        let upper = s.lyrics_upper;
        let bg_video = s.bg_video;
        let (h3, tx, hov) = (t.text_3, t.text, t.bg_hover);
        let lab = |text: &str| {
            div()
                .mt(px(12.))
                .mb(px(6.))
                .child(ui::spaced(tr(text).to_uppercase(), 11., 20., 650., t.text_3, 0.06, cx))
        };

        let head = div()
            .flex()
            .items_center()
            .justify_between()
            .child(div().text_size(px(15.)).font_family(ui::fam(15.)).font_weight(fw(650.)).child(tr("Lyrics look")))
            .child(
                div()
                    .id("ll-x")
                    .size(px(28.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(h3)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hov).text_color(tx))
                    .on_click(cx.listener(|this, _, _, cx| this.ll_close(cx)))
                    .child(ui::icon("Cancel01Icon", 18.)),
            );

        // Styles: 3 columns of preview tiles.
        let mut grid = div().flex().flex_wrap().gap(px(6.));
        let accent = t.accent;
        let mono = crate::np::ly_family("mono", window);
        for (id, name, hint) in STYLES {
            let on = style == id;
            let (line, line2) = (t.line, t.line_2);
            let ring = t.accent_a(0.85);
            let tile = div()
                .id(SharedString::from(format!("ll-st-{id}")))
                .w(px((360. - 28. - 2. - 12.) / 3.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .p(px(6.))
                .rounded(px(12.))
                .border_1()
                .border_color(if on { ring } else { line })
                .bg(t.bg)
                .text_color(if on { t.text } else { t.text_2 })
                .when(on, |d| d.shadow(vec![gpui::BoxShadow { color: t.accent_a(0.5), offset: point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(1.), inset: true }]))
                .when(!on, move |d| d.hover(move |s| s.border_color(line2).text_color(tx)))
                .cursor_pointer()
                .tooltip(ui::tooltip(tr(hint)))
                .on_click(cx.listener(move |this, _, _, cx| this.ll_set(cx, |s| s.lyrics_style = id.to_string())))
                .child(style_preview(id, accent, mono.clone()))
                .child(ui::one_line(div().text_size(px(12.)).line_height(px(20.)).font_weight(fw(600.)).text_center()).child(tr(name)));
            grid = grid.child(tile);
        }

        let chip = |id: SharedString, label: String, on: bool, disabled: bool, family: Option<SharedString>| {
            let (l2, tx) = (t.line_2, t.text);
            div()
                .id(id)
                .px(px(10.))
                .py(px(6.))
                .rounded_full()
                .border_1()
                .text_size(px(13.))
                .line_height(px(20.))
                .when_some(family, |d, f| d.font_family(f))
                .when(on, |d| d.bg(t.accent).text_color(t.accent_fg).border_color(gpui::transparent_black()))
                .when(!on, |d| d.border_color(t.line).text_color(t.text_2))
                .when(disabled, |d| d.opacity(0.4))
                .when(!disabled && !on, move |d| d.cursor_pointer().hover(move |s| s.text_color(tx).border_color(l2)))
                .when(!disabled && on, |d| d.cursor_pointer())
                .child(label)
        };
        let mut fonts = div().flex().flex_wrap().gap(px(6.));
        for (id, name) in FONTS {
            let dis = style == "terminal";
            let fam = crate::np::ly_family(id, window);
            fonts = fonts.child(
                chip(SharedString::from(format!("ll-f-{id}")), tr(name), font == id, dis, Some(fam)).on_click(cx.listener(move |this, _, _, cx| {
                    if !dis {
                        this.ll_set(cx, |s| s.lyrics_font = id.to_string())
                    }
                })),
            );
        }
        let mut aligns = div().flex().flex_wrap().gap(px(6.));
        for (id, name) in [("auto", "Auto"), ("left", "Left"), ("center", "Center")] {
            let dis = style == "poster" || style == "subtitles";
            aligns = aligns.child(
                chip(SharedString::from(format!("ll-a-{id}")), tr(name), align == id, dis, None).on_click(cx.listener(move |this, _, _, cx| {
                    if !dis {
                        this.ll_set(cx, |s| s.lyrics_align = id.to_string())
                    }
                })),
            );
        }

        // Colours.
        let ring = |on: bool, d: gpui::Stateful<gpui::Div>| {
            if on {
                d.shadow(vec![
                    gpui::BoxShadow { color: t.bg_elev, offset: point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(2.), inset: false },
                    gpui::BoxShadow { color: t.text, offset: point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(4.), inset: false },
                ])
            } else {
                d
            }
        };
        let sw = |id: SharedString| div().id(id).relative().size(px(26.)).rounded_full().border_1().border_color(white_a(0.18)).overflow_hidden().cursor_pointer();
        let mut colors = div().flex().flex_wrap().gap(px(8.)).p(px(4.)).m(px(-4.));
        let acc = t.accent;
        colors = colors.child(
            ring(color.is_none(), sw("ll-sw-auto".into()))
                .tooltip(ui::tooltip(tr("From cover art")))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.np.ll_pick = None;
                    this.ll_set(cx, |s| s.lyrics_color = None)
                }))
                .child(canvas(|_, _, _| {}, move |b, _, w, _| paint_conic(w, b, &[acc, gpui::white(), acc], 200.)).size_full()),
        );
        for c in COLORS {
            let rgb = crate::theme::parse_hex(c).unwrap_or([255, 255, 255]);
            colors = colors.child(
                ring(color.as_deref() == Some(c), sw(SharedString::from(format!("ll-sw-{c}"))))
                    .bg(rgba8(rgb[0], rgb[1], rgb[2], 1.))
                    .tooltip(ui::tooltip(c))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.np.ll_pick = None;
                        this.ll_set(cx, |s| s.lyrics_color = Some(c.to_string()))
                    })),
            );
        }
        let custom = color.as_deref().filter(|c| !COLORS.contains(c)).and_then(crate::theme::parse_hex);
        let mut csw = ring(custom.is_some(), sw("ll-sw-custom".into()))
            .tooltip(ui::tooltip(tr("Custom colour")))
            .on_click(cx.listener(|this, _, _, cx| {
                if this.np.ll_pick.is_some() {
                    this.np.ll_pick = None;
                } else {
                    let cur = this.settings.lyrics_color.as_deref().and_then(crate::theme::parse_hex).unwrap_or([0xff, 0x4f, 0xa3]);
                    let (h, s, v) = rgb_hsv(cur);
                    this.np.ll_pick = Some(Pick { h, s, v, drag: 0, which: 0 });
                }
                cx.notify();
            }));
        if let Some(c) = custom {
            csw = csw.bg(rgba8(c[0], c[1], c[2], 1.));
        } else {
            let rainbow = [hex(0xff0000), hex(0xffff00), hex(0x00ff00), hex(0x00ffff), hex(0x0000ff), hex(0xff00ff), hex(0xff0000)];
            csw = csw.child(canvas(|_, _, _| {}, move |b, _, w, _| paint_conic(w, b, &rainbow, 0.)).size_full());
        }
        colors = colors.child(csw);

        let row = |label: AnyElement, ctl: AnyElement| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .min_h(px(42.))
                .mt(px(8.))
                .text_size(px(14.))
                .font_weight(fw(550.))
                .child(label)
                .child(ctl)
        };
        let em = |v: String| div().ml(px(4.)).text_size(px(14.)).text_color(t.text_3).font_weight(fw(500.)).child(v);

        let (translate, romanize) = (self.settings.lyrics_translate, self.settings.lyrics_romanize);
        let note = |label: String, about: String| {
            let about = div().mt(px(2.)).text_size(px(11.)).line_height(px(15.)).text_color(t.text_3).font_weight(fw(500.)).child(about);
            div().flex().flex_col().min_w_0().child(label).child(about).into_any_element()
        };

        let mut col = div()
            .flex()
            .flex_col()
            .child(head)
            .child(lab("Style"))
            .child(grid)
            .child(lab("Font"))
            .child(fonts)
            .child(lab("Alignment"))
            .child(aligns)
            .child(lab("Colour"))
            .child(colors);
        if let Some(p) = self.np.ll_pick {
            col = col.child(self.ll_picker(p, mono.clone(), t, cx));
        }
        col = col
            .child(row(
                div().child(tr("Uppercase")).into_any_element(),
                widgets::toggle("ll-upper", upper, false, cx)
                    .on_click(cx.listener(move |this, _, _, cx| this.ll_set(cx, |s| s.lyrics_upper = !upper)))
                    .into_any_element(),
            ))
            .child(row(
                div().flex().flex_col().child(tr("Text size")).child(em(format!("{}%", self.settings.lyrics_size.round()))).into_any_element(),
                div().w(px(140.)).flex_none().child(self.np.ll_size.clone()).into_any_element(),
            ))
            .child(div().h(px(1.)).bg(t.line).mt(px(12.)).mb(px(4.)))
            .child(row(
                note(tr("Translate lyrics"), tr("Sends the lyrics to Google Translate")),
                widgets::toggle("ll-translate", translate, false, cx)
                    .on_click(cx.listener(move |this, _, _, cx| this.ll_set(cx, |s| s.lyrics_translate = !translate)))
                    .into_any_element(),
            ))
            .child(row(
                note(tr("Show how it reads"), tr("Korean, Japanese and other scripts in Latin letters")),
                widgets::toggle("ll-romanize", romanize, false, cx)
                    .on_click(cx.listener(move |this, _, _, cx| this.ll_set(cx, |s| s.lyrics_romanize = !romanize)))
                    .into_any_element(),
            ))
            .child(div().h(px(1.)).bg(t.line).mt(px(12.)).mb(px(4.)))
            .child(row(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(tr("Music video in the background"))
                    .child(
                        div()
                            .mt(px(2.))
                            .text_size(px(11.))
                            .line_height(px(15.))
                            .text_color(t.text_3)
                            .font_weight(fw(500.))
                            .child(tr("When the song has one. Downloads the video (no sound)")),
                    )
                    .into_any_element(),
                widgets::toggle("ll-bgv", bg_video, false, cx)
                    .on_click(cx.listener(move |this, _, _, cx| this.ll_set(cx, |s| s.bg_video = !bg_video)))
                    .into_any_element(),
            ));
        if bg_video {
            col = col.child(row(
                div().flex().flex_col().child(tr("Darken video")).child(em(format!("{}%", self.settings.bg_video_dim.round()))).into_any_element(),
                div().w(px(140.)).flex_none().child(self.np.ll_dim.clone()).into_any_element(),
            ));
        }
        col.into_any_element()
    }

    /// Saturation/value square + hue strip; the colour is saved on release.
    pub(crate) fn ll_picker(&mut self, p: Pick, mono: SharedString, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let cur = hsv_rgb(p.h, p.s, p.v);
        let hue = hsv_rgb(p.h, 1., 1.);
        let hue_c = rgba8(hue[0], hue[1], hue[2], 1.);
        let ent = cx.entity().downgrade();
        let sq_h = 120.;
        let square = div()
            .id("ll-sv")
            .relative()
            .w_full()
            .h(px(sq_h))
            .rounded(px(8.))
            .overflow_hidden()
            .cursor_crosshair()
            .bg(gpui::linear_gradient(90., gpui::linear_color_stop(gpui::white(), 0.), gpui::linear_color_stop(hue_c, 1.)))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .bg(gpui::linear_gradient(180., gpui::linear_color_stop(rgba8(0, 0, 0, 0.), 0.), gpui::linear_color_stop(rgba8(0, 0, 0, 1.), 1.))),
            )
            .child({
                let e = ent.clone();
                canvas(
                    move |b, _, _| b,
                    move |b, _, window, _| {
                        let e2 = e.clone();
                        window.on_mouse_event(move |ev: &MouseDownEvent, ph, _, cx| {
                            if ph == gpui::DispatchPhase::Bubble && ev.button == MouseButton::Left && b.contains(&ev.position) {
                                if let Some(s) = e2.upgrade() {
                                    s.update(cx, |s, cx| s.ll_pick_at(1, b, ev.position, cx));
                                }
                            }
                        });
                        let e3 = e.clone();
                        window.on_mouse_event(move |ev: &MouseMoveEvent, ph, _, cx| {
                            if ph == gpui::DispatchPhase::Bubble && ev.pressed_button == Some(MouseButton::Left) {
                                if let Some(s) = e3.upgrade() {
                                    s.update(cx, |s, cx| {
                                        if s.np.ll_pick.is_some_and(|p| p.drag == 1) {
                                            s.ll_pick_at(1, b, ev.position, cx)
                                        }
                                    });
                                }
                            }
                        });
                    },
                )
                .absolute()
                .inset_0()
            })
            .child(
                div()
                    .absolute()
                    .left(gpui::relative(p.s))
                    .top(gpui::relative(1. - p.v))
                    .ml(px(-7.))
                    .mt(px(-7.))
                    .size(px(14.))
                    .rounded_full()
                    .border_2()
                    .border_color(gpui::white())
                    .bg(rgba8(cur[0], cur[1], cur[2], 1.))
                    .shadow(vec![ui::shadow(0., 1., 3., crate::theme::black_a(0.5))]),
            );
        let stops: Vec<Hsla> = (0..=6).map(|i| {
            let c = hsv_rgb(i as f32 * 60., 1., 1.);
            rgba8(c[0], c[1], c[2], 1.)
        }).collect();
        let strip = div()
            .id("ll-hue")
            .relative()
            .w_full()
            .h(px(14.))
            .mt(px(10.))
            .rounded_full()
            .cursor_pointer()
            .child({
                let stops = stops.clone();
                canvas(
                    move |b, _, _| b,
                    move |b, _, window, _| {
                        let w = f32::from(b.size.width);
                        let n = 6;
                        window.paint_quad(gpui::fill(b, stops[0]).corner_radii(px(7.)));
                        window.with_content_mask(Some(gpui::ContentMask { bounds: b }), |window| {
                            for i in 0..n {
                                let x0 = f32::from(b.origin.x) + w * i as f32 / n as f32;
                                let seg = Bounds::new(point(px(x0), b.origin.y), gpui::size(px(w / n as f32 + 0.5), b.size.height));
                                let r = if i == 0 { (7., 0.) } else if i == n - 1 { (0., 7.) } else { (0., 0.) };
                                window.paint_quad(
                                    gpui::fill(seg, gpui::linear_gradient(90., gpui::linear_color_stop(stops[i], 0.), gpui::linear_color_stop(stops[i + 1], 1.)))
                                        .corner_radii(gpui::Corners { top_left: px(r.0), bottom_left: px(r.0), top_right: px(r.1), bottom_right: px(r.1) }),
                                );
                            }
                        });
                        let e2 = ent.clone();
                        window.on_mouse_event(move |ev: &MouseDownEvent, ph, _, cx| {
                            if ph == gpui::DispatchPhase::Bubble && ev.button == MouseButton::Left && b.contains(&ev.position) {
                                if let Some(s) = e2.upgrade() {
                                    s.update(cx, |s, cx| s.ll_pick_at(2, b, ev.position, cx));
                                }
                            }
                        });
                        let e3 = ent.clone();
                        window.on_mouse_event(move |ev: &MouseMoveEvent, ph, _, cx| {
                            if ph == gpui::DispatchPhase::Bubble && ev.pressed_button == Some(MouseButton::Left) {
                                if let Some(s) = e3.upgrade() {
                                    s.update(cx, |s, cx| {
                                        if s.np.ll_pick.is_some_and(|p| p.drag == 2) {
                                            s.ll_pick_at(2, b, ev.position, cx)
                                        }
                                    });
                                }
                            }
                        });
                        let e4 = ent.clone();
                        window.on_mouse_event(move |_: &MouseUpEvent, ph, _, cx| {
                            if ph == gpui::DispatchPhase::Bubble {
                                if let Some(s) = e4.upgrade() {
                                    s.update(cx, |s, cx| s.ll_pick_release(cx));
                                }
                            }
                        });
                    },
                )
                .size_full()
            })
            .child(
                div()
                    .absolute()
                    .top(px(-2.))
                    .left(gpui::relative(p.h / 360.))
                    .ml(px(-9.))
                    .size(px(18.))
                    .rounded_full()
                    .border_2()
                    .border_color(gpui::white())
                    .bg(hue_c)
                    .shadow(vec![ui::shadow(0., 1., 3., crate::theme::black_a(0.5))]),
            );
        div()
            .mt(px(10.))
            .p(px(10.))
            .rounded(px(12.))
            .border_1()
            .border_color(t.line)
            .bg(t.bg)
            .child(square)
            .child(strip)
            .child(
                div()
                    .mt(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().size(px(18.)).rounded(px(5.)).bg(rgba8(cur[0], cur[1], cur[2], 1.)).border_1().border_color(white_a(0.18)))
                    .child(div().text_size(px(13.)).text_color(t.text_2).font_family(mono).child(to_hex(cur))),
            )
            .into_any_element()
    }

    pub(crate) fn ll_pick_at(&mut self, part: u8, b: Bounds<Pixels>, pos: gpui::Point<Pixels>, cx: &mut Context<Self>) {
        let Some(mut p) = self.np.ll_pick else { return };
        let fx = ((f32::from(pos.x) - f32::from(b.origin.x)) / f32::from(b.size.width)).clamp(0., 1.);
        let fy = ((f32::from(pos.y) - f32::from(b.origin.y)) / f32::from(b.size.height)).clamp(0., 1.);
        if part == 1 {
            p.s = fx;
            p.v = 1. - fy;
        } else {
            p.h = fx * 360.;
        }
        p.drag = part;
        self.np.ll_pick = Some(p);
        // live preview, saved on release (`onchange`)
        let c = Some(to_hex(hsv_rgb(p.h, p.s, p.v)));
        if p.which == 1 {
            self.settings.accent_color = c;
            self.apply_theme(cx);
        } else {
            self.settings.lyrics_color = c;
        }
        cx.notify();
    }

    pub(crate) fn ll_pick_release(&mut self, cx: &mut Context<Self>) {
        if let Some(mut p) = self.np.ll_pick {
            if p.drag != 0 {
                p.drag = 0;
                self.np.ll_pick = Some(p);
                self.save_settings(cx);
                cx.notify();
            }
        }
    }
}

/// The 46px preview in each style tile (`.ll-prev`).
fn style_preview(id: &str, accent: Hsla, mono: SharedString) -> AnyElement {
    let base = div()
        .relative()
        .h(px(46.))
        .rounded(px(8.))
        .overflow_hidden()
        .bg(gpui::linear_gradient(160., gpui::linear_color_stop(hex(0x2b2622), 0.), gpui::linear_color_stop(hex(0x151311), 1.)))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(3.))
        .text_color(gpui::white());
    let bar = |w: f32, h: f32| div().w(gpui::relative(w)).h(px(h)).rounded(px(2.)).bg(white_a(0.25));
    let b = |s: f32, text: &'static str| div().text_size(px(s)).line_height(px(s)).font_weight(fw(800.)).child(text);
    match id {
        "classic" => base.items_start().pl(px(10.)).child(bar(0.46, 3.)).child(b(13., "Aa")).child(bar(0.46, 3.)),
        "spotlight" => base.child(bar(0.46, 3.)).child(b(20., "Aa")).child(bar(0.46, 3.)),
        "fisheye" => base
            .child(bar(0.34, 2.))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .font_weight(fw(800.))
                    .child(div().text_size(px(13.)).line_height(px(22.)).child("a"))
                    .child(div().text_size(px(22.)).line_height(px(22.)).child("A"))
                    .child(div().text_size(px(13.)).line_height(px(22.)).child("a")),
            )
            .child(bar(0.34, 2.)),
        "lens" => base.child(
            div()
                .size(px(40.))
                .rounded_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(2.))
                .bg(gpui::linear_gradient(150., gpui::linear_color_stop(white_a(0.22), 0.), gpui::linear_color_stop(white_a(0.04), 0.7)))
                .child(bar(0.6, 2.))
                .child(b(16., "Aa"))
                .child(bar(0.6, 2.)),
        ),
        "poster" => base.flex_row().gap(px(4.)).child(b(17., "Aa")).child(
            div()
                .px(px(3.))
                .py(px(1.))
                .rounded(px(3.))
                .bg(accent)
                .text_color(hex(0x111111))
                .text_size(px(12.))
                .line_height(px(13.))
                .font_weight(fw(900.))
                .child("BB"),
        ),
        "bounce" => base
            .flex_row()
            .gap(px(1.))
            .child(b(17., "A"))
            .child(div().relative().top(px(-5.)).text_color(accent).child(b(17., "a")))
            .child(b(17., "a")),
        "terminal" => base
            .items_start()
            .pl(px(8.))
            .font_family(mono)
            .child(div().text_color(accent).child(b(14., "›_"))),
        _ => base.justify_end().pb(px(6.)).child(b(12., "Aa")),
    }
    .into_any_element()
}
