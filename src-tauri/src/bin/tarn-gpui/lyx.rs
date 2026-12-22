//! LyricsStage.svelte: the full-stage lyric styles of the fullscreen player
//! (spotlight, fisheye, lens, poster, bounce, terminal, subtitles), with
//! fitText.ts's "largest size that still fits the box" done by measuring words.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use gpui::{canvas, div, point, prelude::*, px, AnyElement, Bounds, Context, Font, Hsla, Pixels, SharedString, TextRun, Window};
use tarn_lib::models::{LyricLine, Track};

use crate::app::Tarn;
use crate::np::{ease, lerp};
use crate::theme::{black_a, hex, mix, rgba8, white_a, with_alpha, Theme};
use crate::ui::{self, fw};

/// What the stage keeps between frames.
#[derive(Default)]
pub struct LyxUi {
    /// Box the big line is fitted into (`node.parentElement`), last frame.
    boxb: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// `{#key slotKey}` entrance.
    slot: (String, Option<Instant>),
    prev_i: (i64, Option<Instant>),
    next_i: (i64, Option<Instant>),
    /// Poster: when each word lit up.
    word_on: Vec<Option<Instant>>,
    /// Lens roll (`root.animate`).
    lens_key: String,
    lens_t0: Option<Instant>,
    /// Terminal: history row tops and the body box of the last frame (top fade).
    tm_rows: Rc<RefCell<HashMap<usize, f32>>>,
    tm_body: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Word widths at 100px, by text + font.
    meas: HashMap<String, (Vec<f32>, f32)>,
    /// Letter widths at 100px.
    chars: HashMap<(char, SharedString, u32), f32>,
    /// Fitted sizes, by layout key.
    fit: HashMap<String, f32>,
}

const REF: f32 = 100.;

fn font(family: &SharedString, weight: f32) -> Font {
    Font { weight: fw(weight), ..gpui::font(family.clone()) }
}

fn run(len: usize, f: Font) -> TextRun {
    TextRun { len, font: f, color: gpui::white(), background_color: None, underline: None, strikethrough: None }
}

impl LyxUi {
    /// Widths at 100px of each word, and of a space.
    fn words(&mut self, window: &mut Window, words: &[String], family: &SharedString, weight: f32) -> (Vec<f32>, f32) {
        let key = format!("{}|{}|{}", words.join(" "), family, weight as u32);
        if let Some(m) = self.meas.get(&key) {
            return m.clone();
        }
        let f = font(family, weight);
        let ts = window.text_system();
        let width = |s: &str| -> f32 {
            let s: SharedString = s.to_string().into();
            f32::from(ts.shape_line(s.clone(), px(REF), &[run(s.len(), f.clone())], None).width)
        };
        let ws: Vec<f32> = words.iter().map(|w| width(w)).collect();
        let sp = (width("a a") - 2. * width("a")).max(10.);
        if self.meas.len() > 400 {
            self.meas.clear();
        }
        self.meas.insert(key, (ws.clone(), sp));
        (ws, sp)
    }

    fn ch(&mut self, window: &mut Window, c: char, family: &SharedString, weight: f32) -> f32 {
        let k = (c, family.clone(), weight as u32);
        if let Some(w) = self.chars.get(&k) {
            return *w;
        }
        let w = if c == ' ' {
            self.words(window, &["a".into()], family, weight).1
        } else {
            let s: SharedString = c.to_string().into();
            f32::from(window.text_system().shape_line(s.clone(), px(REF), &[run(s.len(), font(family, weight))], None).width)
        };
        if self.chars.len() > 4000 {
            self.chars.clear();
        }
        self.chars.insert(k, w);
        w
    }
}

/// Greedy word wrap: the number of lines, or None when one word alone is too wide.
fn wrap_count(ws: &[f32], sp: f32, max_w: f32) -> Option<usize> {
    let mut lines = 1;
    let mut x = 0.;
    for w in ws {
        if *w > max_w + 1. {
            return None;
        }
        if x > 0. && x + sp + w > max_w + 1. {
            lines += 1;
            x = *w;
        } else if x > 0. {
            x += sp + w;
        } else {
            x = *w;
        }
    }
    Some(lines)
}

/// fitText: the largest size in [min, max] that `fits`.
fn fit_size(min: f32, max: f32, fits: impl Fn(f32) -> bool) -> f32 {
    let hi = max.max(min);
    if fits(hi) {
        return hi;
    }
    if !fits(min) {
        return min;
    }
    let (mut lo, mut hi) = (min, hi);
    for _ in 0..10 {
        let mid = (lo + hi) / 2.;
        if fits(mid) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo.floor().max(min)
}

fn has(lines: &[LyricLine], i: i64) -> bool {
    i >= 0 && (i as usize) < lines.len() && !lines[i as usize].text.trim().is_empty()
}

/// What every style draws from.
struct Ctx {
    lines: Vec<LyricLine>,
    cur: i64,
    gap: i64,
    active: i64,
    gap_p: f32,
    head: f32,
    karaoke: bool,
    /// Words of the current line: text, letters, first letter's offset.
    words: Vec<(String, Vec<char>, usize)>,
    n_chars: usize,
    upper: bool,
    left: bool,
    hl: Hsla,
    on: Hsla,
    off: Hsla,
    ink: Hsla,
    glow: Option<Hsla>,
    custom: bool,
    family: SharedString,
    /// letter-spacing of the style, in em.
    ls: f32,
    scale: f32,
    vw: f32,
    vh: f32,
    /// Translation / reading of the current line; None = turned off.
    sub: Option<crate::lytr::Sub>,
    /// Rows kept free for it, so the big line doesn't jump between lines.
    sub_rows: usize,
}

impl Ctx {
    fn wp(&self, off: usize, len: usize) -> f32 {
        ((self.head - off as f32) / len.max(1) as f32).clamp(0., 1.)
    }
    fn prev_idx(&self) -> i64 {
        let from = if self.cur >= 0 {
            self.cur - 1
        } else if self.gap >= 0 {
            self.gap - 1
        } else {
            self.active
        };
        (0..=from).rev().find(|i| has(&self.lines, *i)).unwrap_or(-1)
    }
    fn next_idx(&self) -> i64 {
        let from = if self.cur >= 0 {
            self.cur + 1
        } else if self.gap >= 0 {
            self.gap
        } else {
            self.active + 1
        };
        (from.max(0)..self.lines.len() as i64).find(|i| has(&self.lines, *i)).unwrap_or(-1)
    }
    fn text(&self, i: i64) -> String {
        let t = self.lines[i as usize].text.trim();
        if self.upper {
            t.to_uppercase()
        } else {
            t.to_string()
        }
    }
    fn seek_ms(&self, i: i64) -> Option<u32> {
        self.lines.get(i as usize).and_then(|l| l.start_ms)
    }
}

/// `.lx-sub`: the reading and the translation of the current line.
fn sub_row(c: &Ctx) -> Option<gpui::Div> {
    let s = c.sub.clone()?;
    let size = (0.017 * c.vw).clamp(15., 26.) * c.scale;
    let lh = (size * 1.35).round();
    let row = |text: String, a: f32, w: f32| {
        div()
            .relative()
            .w_full()
            .font_weight(fw(w))
            .child(div().absolute().top(px(1.)).w_full().text_color(black_a(0.4)).child(text.clone()))
            .child(div().relative().w_full().text_color(white_a(a)).child(text))
    };
    Some(
        div()
            .flex_none()
            .w_full()
            .min_h(px(lh * c.sub_rows as f32))
            .py(px(4.))
            .text_size(px(size))
            .line_height(px(lh))
            .children(s.roman.map(|r| row(r, 0.6, 500.)))
            .children(s.text.map(|x| row(x, 0.85, 600.))),
    )
}

/// Text with `text-shadow: 0 0 .32em glow`, as offset faint copies under it.
fn glowed(mk: impl Fn(Hsla) -> AnyElement, on: Hsla, glow: Option<Hsla>, r: f32) -> AnyElement {
    let Some(g) = glow else { return mk(on) };
    // `r` is .05em: spread copies out to ~.3em, faint, so they read as a halo.
    let mut d = div().relative();
    for (k, a) in [(1.4, 0.07), (3., 0.045), (4.8, 0.03), (6.6, 0.018)] {
        for n in 0..8 {
            let ang = n as f32 * std::f32::consts::FRAC_PI_4 + k * 0.3;
            let (dx, dy) = (ang.cos() * r * k, ang.sin() * r * k);
            d = d.child(div().absolute().left(px(dx)).top(px(dy)).child(mk(with_alpha(g, g.a * a))));
        }
    }
    d.child(div().relative().child(mk(on))).into_any_element()
}

/// `text-shadow: 0 2px 8px rgba(0,0,0,.85), 0 0 2px rgba(0,0,0,.9)` under a subtitle word.
fn sub_shadow(mk: impl Fn(Hsla) -> AnyElement) -> AnyElement {
    let mut d = div().absolute().inset_0();
    for (dx, dy, a) in [(0., 2., 0.35), (-2., 3., 0.16), (2., 3., 0.16), (0., 5., 0.14), (0., 0., 0.32)] {
        d = d.child(div().absolute().left(px(dx)).top(px(dy)).child(mk(black_a(a))));
    }
    d.into_any_element()
}

/// `cubic-bezier(0.34, 1.56, 0.64, 1)`
fn back_out(x: f32) -> f32 {
    crate::np::bezier(0.34, 1.56, 0.64, 1., x)
}

impl Tarn {
    pub fn render_lyx(&mut self, track: &Track, t: &Theme, w: f32, h: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(lyr) = self.lyrics.clone() else { return div().into_any_element() };
        self.ly_tr_tick(cx);
        let st = self.ly_now();
        let s = &self.settings;
        let style = if s.lyrics_style == "classic" { "spotlight".to_string() } else { s.lyrics_style.clone() };
        if self.player.playing || st.gap_now.is_some() || style == "terminal" {
            window.request_animation_frame();
        }
        let custom_c = s.lyrics_color.as_deref().and_then(crate::theme::parse_hex);
        let hl = custom_c.map(|c| rgba8(c[0], c[1], c[2], 1.)).unwrap_or(t.accent);
        let custom = custom_c.is_some();
        // inkOn(): readable text on the hero box.
        let ink = match custom_c {
            Some(c) => {
                let lum = (0.2126 * c[0] as f32 + 0.7152 * c[1] as f32 + 0.0722 * c[2] as f32) / 255.;
                if lum > 0.55 {
                    hex(0x111111)
                } else {
                    gpui::white()
                }
            }
            None => t.accent_fg,
        };
        let family = crate::np::ly_family(if style == "terminal" { "mono" } else { &s.lyrics_font }, window);
        let s = &self.settings;
        let left = if style == "poster" || style == "subtitles" {
            false
        } else if s.lyrics_align.is_empty() || s.lyrics_align == "auto" {
            style == "terminal"
        } else {
            s.lyrics_align == "left"
        };
        let active = st.active.map(|a| a as i64).unwrap_or(-1);
        let gap = st.gap_now.map(|g| g as i64).unwrap_or(-1);
        let cur = if active >= 0 && gap < 0 { active } else { -1 };
        let upper = s.lyrics_upper;
        let mut cur_text = if cur >= 0 { lyr.lines.get(cur as usize).map(|l| l.text.trim().to_string()).unwrap_or_default() } else { String::new() };
        if upper {
            cur_text = cur_text.to_uppercase();
        }
        let mut words = vec![];
        let mut off = 0;
        for wd in cur_text.split_whitespace() {
            let chars: Vec<char> = wd.chars().collect();
            let n = chars.len();
            words.push((wd.to_string(), chars, off));
            off += n + 1;
        }
        let n_chars = words.last().map(|w| w.2 + w.1.len()).unwrap_or(1).max(1);
        let head = if s.lyrics_karaoke { st.progress as f32 * n_chars as f32 } else { n_chars as f32 + 1. };
        let c = Ctx {
            lines: lyr.lines.clone(),
            cur,
            gap,
            active,
            gap_p: st.gap_p as f32,
            head,
            karaoke: s.lyrics_karaoke,
            words,
            n_chars,
            upper,
            left,
            hl,
            on: if custom { hl } else { gpui::white() },
            off: white_a(0.3),
            ink,
            glow: s.lyrics_glow.then(|| with_alpha(hl, 0.6)),
            custom,
            family,
            ls: match style.as_str() {
                "spotlight" | "classic" => -0.02,
                "fisheye" | "lens" | "bounce" => -0.01,
                "poster" => -0.03,
                _ => 0.,
            },
            scale: (s.lyrics_size / 100.) as f32,
            vw: w,
            vh: h,
            sub: self.ly_subs_on().then(|| if cur >= 0 { self.ly_sub(cur as usize) } else { Default::default() }),
            sub_rows: self.settings.lyrics_translate as usize + self.settings.lyrics_romanize as usize,
        };

        // Entrances keyed like the Svelte `{#key}` blocks.
        let slot_key = if cur >= 0 {
            format!("l{cur}")
        } else if gap >= 0 {
            format!("g{gap}")
        } else {
            "idle".into()
        };
        if self.np.lyx.slot.0 != slot_key {
            let first = self.np.lyx.slot.0.is_empty();
            self.np.lyx.slot = (slot_key, (!first).then(Instant::now));
            self.np.lyx.word_on = vec![None; c.words.len()];
        }
        let (pi, ni) = (c.prev_idx(), c.next_idx());
        if self.np.lyx.prev_i.0 != pi {
            self.np.lyx.prev_i = (pi, Some(Instant::now()));
        }
        if self.np.lyx.next_i.0 != ni {
            self.np.lyx.next_i = (ni, Some(Instant::now()));
        }
        let in_k = self.np.lyx.slot.1.map(|t0| ease((t0.elapsed().as_secs_f32() / 0.5).min(1.))).unwrap_or(1.);
        let fade = |t0: Option<Instant>| t0.map(|t0| crate::np::ease_css((t0.elapsed().as_secs_f32() / 0.45).min(1.))).unwrap_or(1.);
        let (prev_k, next_k) = (fade(self.np.lyx.prev_i.1), fade(self.np.lyx.next_i.1));
        if in_k < 1. || prev_k < 1. || next_k < 1. {
            window.request_animation_frame();
        }

        let (bw, bh) = self.np.lyx.boxb.get().map(|b| (f32::from(b.size.width), f32::from(b.size.height))).unwrap_or((0., 0.));
        if bw <= 0. {
            // First frame: lay out, then fit.
            window.request_animation_frame();
        }

        let stage = match style.as_str() {
            "fisheye" => self.lyx_fisheye(&c, bw, bh, in_k, window, cx),
            "lens" => self.lyx_lens(&c, bw, bh, window),
            "poster" => self.lyx_poster(&c, bw, bh, in_k, window),
            "bounce" => self.lyx_bounce(&c, bw, bh, in_k, next_k, window, cx),
            "terminal" => self.lyx_terminal(&c, track, cx),
            "subtitles" => self.lyx_subtitles(&c, bw, bh, in_k, next_k, window),
            _ => self.lyx_spotlight(&c, bw, bh, in_k, prev_k, next_k, window, cx),
        };
        div()
            .id("lyx")
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .w_full()
            .flex()
            .flex_col()
            .text_color(c.on)
            .font_family(c.family.clone())
            .when(!c.left, |d| d.text_center())
            .child(stage)
            // The others put it between the line and the next one themselves.
            .when(matches!(style.as_str(), "fisheye" | "lens" | "poster" | "terminal"), |d| d.children(sub_row(&c)))
            .into_any_element()
    }

    /// Records the box the big line is fitted into.
    fn fit_box(&self) -> impl IntoElement {
        let b = self.np.lyx.boxb.clone();
        canvas(move |bb, _, _| b.set(Some(bb)), |_, _, _, _| {}).absolute().inset_0()
    }

    /// A neighbour line: click seeks to it.
    fn line_btn(&self, id: SharedString, c: &Ctx, i: i64, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let ms = c.seek_ms(i);
        div().id(id).cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
            if let Some(ms) = ms {
                let s = ms as f64 / 1000.;
                this.commit_seek(s, cx);
                this.ly_clock(s, this.player.playing);
                cx.notify();
            }
        }))
    }

    /// A dim one-line neighbour (`.sp-line`, `.bo-next`).
    fn side_line(&self, c: &Ctx, i: i64, k: f32, size: f32, lh: f32, id: &str, cx: &mut Context<Self>) -> gpui::Div {
        let mut row = div().flex_none().h(px(lh)).text_size(px(size)).line_height(px(lh)).font_weight(fw(600.)).overflow_hidden();
        if i >= 0 {
            let (dim, hi) = (white_a(0.38), white_a(0.7));
            row = row.child(
                self.line_btn(SharedString::from(format!("{id}{i}")), c, i, cx)
                    .w_full()
                    .truncate()
                    .text_color(dim)
                    .hover(move |s| s.text_color(hi))
                    .opacity(k)
                    .child(c.text(i)),
            );
        }
        row
    }

    /// `{@render sung()}`: words that fill left to right as they are sung.
    fn sung(&self, c: &Ctx, ww: &(Vec<f32>, f32), size: f32, lh: f32, weight: f32, off: Hsla, shadow: bool) -> AnyElement {
        let mut row = div()
            .w_full()
            .flex()
            .flex_wrap()
            .when(!c.left, |d| d.justify_center())
            .gap_x(px(ww.1 * size / REF + c.ls * size))
            .text_size(px(size))
            .line_height(px(lh))
            .font_weight(fw(weight));
        for (wi, (text, chars, o)) in c.words.iter().enumerate() {
            let p = c.wp(*o, chars.len());
            let wpx = ww.0.get(wi).map(|w| w * size / REF + c.ls * size * chars.len() as f32);
            let tx = SharedString::from(text.clone());
            let mk = {
                let (tx, fam, ls) = (tx.clone(), c.family.clone(), c.ls);
                move |col: Hsla| ui::spaced_in(tx.clone(), fam.clone(), size, lh, weight, col, ls).into_any_element()
            };
            let mut wd = div().relative().flex_none();
            if shadow {
                wd = wd.child(sub_shadow(mk.clone()));
            }
            wd = wd.child(div().relative().child(mk(off)));
            if p > 0. {
                let fill = glowed(mk.clone(), c.on, c.glow, size * 0.05);
                // Clip at the sung edge only; leave room around for the glow.
                let pad = 0.4 * size;
                let clip = div().absolute().top(px(-pad)).left(px(-pad)).h(px(lh + 2. * pad)).overflow_hidden();
                let clip = match (p >= 1., wpx) {
                    (true, _) => clip.right(px(-pad)),
                    (false, Some(w)) => clip.w(px(pad + p * w)),
                    (false, None) => clip.w(gpui::relative(p)),
                };
                wd = wd.child(clip.child(div().absolute().top(px(pad)).left(px(pad)).child(fill)));
            }
            row = row.child(wd);
        }
        row.into_any_element()
    }

    fn dots(&self, c: &Ctx) -> AnyElement {
        let gp = if c.gap >= 0 { c.gap_p } else { 0. };
        let mut d = div().flex().when(!c.left, |d| d.justify_center()).gap(px(12. * c.scale)).py(px(4.));
        for k in 0..3 {
            let a = 0.22 + 0.78 * (gp * 3. - k as f32).clamp(0., 1.);
            d = d.child(div().size(px(14. * c.scale)).rounded_full().bg(c.on).opacity(a));
        }
        d.into_any_element()
    }

    /// `{@render bigSlot()}`
    fn big_slot(&self, c: &Ctx, ww: &(Vec<f32>, f32), size: f32, lh: f32, weight: f32, off: Hsla, shadow: bool) -> AnyElement {
        if c.cur >= 0 && !c.words.is_empty() {
            self.sung(c, ww, size, lh, weight, off, shadow)
        } else if c.cur >= 0 {
            div().text_size(px(size)).line_height(px(lh)).text_color(c.off).child("♪").into_any_element()
        } else {
            self.dots(c)
        }
    }

    /// The size the current line gets in a `bw`×`bh` box (fitText on words).
    #[allow(clippy::too_many_arguments)]
    fn fit_words(&mut self, c: &Ctx, key: &str, bw: f32, bh: f32, max: f32, min: f32, lh: f32, weight: f32, window: &mut Window) -> f32 {
        if bw < 20. || bh < 10. {
            return max.max(min);
        }
        let k = format!("{key}|{}|{}|{}|{}|{:.0}|{:.0}|{:.2}", c.cur, c.upper, c.family, weight as u32, bw, bh, max);
        if let Some(s) = self.np.lyx.fit.get(&k) {
            return *s;
        }
        let texts: Vec<String> = c.words.iter().map(|w| w.0.clone()).collect();
        let (ws, sp) = self.np.lyx.words(window, &texts, &c.family, weight);
        let ls = c.ls;
        let lens: Vec<f32> = c.words.iter().map(|w| w.1.len() as f32).collect();
        let s = fit_size(min, max, |s| {
            let k = s / REF;
            let wsz: Vec<f32> = ws.iter().zip(&lens).map(|(w, n)| w * k + ls * s * n).collect();
            wrap_count(&wsz, sp * k + ls * s, bw).is_some_and(|n| n as f32 * lh * s <= bh + 1.)
        });
        if self.np.lyx.fit.len() > 300 {
            self.np.lyx.fit.clear();
        }
        self.np.lyx.fit.insert(k, s);
        s
    }

    /// Widths at 100px of the current line's words.
    fn word_ws(&mut self, c: &Ctx, weight: f32, window: &mut Window) -> (Vec<f32>, f32) {
        let texts: Vec<String> = c.words.iter().map(|w| w.0.clone()).collect();
        self.np.lyx.words(window, &texts, &c.family, weight)
    }

    /// The middle box (`.sp-box` etc): flex-1, centred, fitted.
    fn mid_box(&self, el: AnyElement, pad: f32, end: bool) -> gpui::Div {
        div().flex_1().min_h_0().flex().flex_col().justify_center().py(px(pad)).child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .when(end, |d| d.justify_end())
                .when(!end, |d| d.justify_center())
                .child(self.fit_box())
                .child(el),
        )
    }

    // ---- spotlight --------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    fn lyx_spotlight(&mut self, c: &Ctx, bw: f32, bh: f32, in_k: f32, prev_k: f32, next_k: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let rs = (0.019 * c.vw).clamp(16., 26.) * c.scale;
        let size = if c.cur >= 0 && !c.words.is_empty() {
            let max = (bh * 0.46).min(bw * 0.1).min(132.) * c.scale;
            self.fit_words(c, "sp", bw, bh, max, 18., 1.12, 750., window)
        } else {
            40.
        };
        let ww = self.word_ws(c, 750., window);
        let big = div()
            .flex_none()
            .w_full()
            .relative()
            .top(px((1. - in_k) * 0.3 * size))
            .opacity(in_k)
            .child(self.big_slot(c, &ww, size, size * 1.12, 750., c.off, false))
            .into_any_element();
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .child(self.side_line(c, c.prev_idx(), prev_k, rs, rs * 1.5, "sp-p", cx).mb(px(4.)))
            .child(self.mid_box(big, 0.4 * 16., false))
            .children(sub_row(c))
            .child(self.side_line(c, c.next_idx(), next_k, rs, rs * 1.5, "sp-n", cx))
            .into_any_element()
    }

    // ---- fisheye ----------------------------------------------------------------------

    fn lyx_fisheye(&mut self, c: &Ctx, bw: f32, bh: f32, in_k: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let fs = (0.018 * c.vw).clamp(15., 26.) * c.scale;
        let around = |dir: i64| -> Vec<i64> {
            let mut out = vec![];
            let base = if c.cur >= 0 {
                c.cur
            } else if c.gap >= 0 {
                if dir < 0 {
                    c.gap
                } else {
                    c.gap - 1
                }
            } else {
                c.active
            };
            let mut i = base + dir;
            while i >= 0 && (i as usize) < c.lines.len() && out.len() < 2 {
                if has(&c.lines, i) {
                    out.push(i);
                }
                i += dir;
            }
            out
        };
        let mut above = around(-1);
        above.reverse();
        let below = around(1);
        let rows = fe_rows(c);
        let size = if c.cur >= 0 && !c.words.is_empty() && bw > 20. {
            let max = (bh * 0.3).min(bw * 0.09).min(110.) * c.scale;
            let key = format!("fe|{}|{}|{}|{:.0}|{:.0}|{:.2}", c.cur, c.upper, c.family, bw, bh, max);
            if let Some(s) = self.np.lyx.fit.get(&key) {
                *s
            } else {
                let mut cw: Vec<Vec<f32>> = vec![];
                for row in &rows {
                    let mut wsum = 0.;
                    for (wchars, bs, _) in row {
                        for (ch, b) in wchars.iter().zip(bs) {
                            wsum += (self.np.lyx.ch(window, *ch, &c.family, 800.) + c.ls * REF) * b;
                        }
                    }
                    cw.push(vec![wsum, row.len() as f32]);
                }
                let sp = self.np.lyx.ch(window, ' ', &c.family, 800.);
                let bmax: Vec<f32> = rows.iter().map(|r| r.iter().flat_map(|w| w.1.iter().copied()).fold(0f32, f32::max).max(0.5)).collect();
                let s = fit_size(14., max, |s| {
                    let k = s / REF;
                    let mut hgt = 0.;
                    for (ri, r) in cw.iter().enumerate() {
                        if (r[0] + sp * (r[1] - 1.).max(0.)) * k > bw + 1. {
                            return false;
                        }
                        hgt += 1.12 * s * bmax[ri];
                    }
                    hgt <= bh + 1.
                });
                self.np.lyx.fit.insert(key, s);
                s
            }
        } else {
            40.
        };
        let mut fe = div().flex_none().w_full().relative().top(px((1. - in_k) * 0.3 * size)).opacity(in_k);
        if c.cur >= 0 && !c.words.is_empty() {
            for row in &rows {
                let mut r = div().flex().items_baseline().when(!c.left, |d| d.justify_center()).font_weight(fw(800.));
                for (wi, (wchars, bs, woff)) in row.iter().enumerate() {
                    let mut wd = div().flex().items_baseline().flex_none();
                    for (ci, ch) in wchars.iter().enumerate() {
                        let on = c.head > (*woff + ci) as f32;
                        let sz = crate::np::qsize(size * bs[ci]);
                        let ch = SharedString::from(ch.to_string());
                        let mk = move |cc: Hsla| div().text_size(px(sz)).line_height(px(sz * 1.12)).text_color(cc).child(ch.clone()).into_any_element();
                        wd = wd.child(div().mr(px(c.ls * sz)).child(if on { glowed(mk, c.on, c.glow, sz * 0.05) } else { mk(c.off) }));
                    }
                    r = r.child(wd);
                    if wi + 1 < row.len() {
                        r = r.child(div().flex_none().w(px(size * 0.27)));
                    }
                }
                fe = fe.child(r);
            }
        } else {
            fe = fe.child(self.big_slot(c, &(vec![], 27.), size, size * 1.12, 800., c.off, false));
        }
        let side = |this: &Self, i: i64, d: f32, top: bool, cx: &mut Context<Self>| {
            let sc = 1. - d * 0.1;
            let (col, hi) = (white_a(0.5 - d * 0.15), white_a(0.75));
            div().h(px(fs * 1.45)).flex().flex_col().when(top, |x| x.justify_end()).overflow_hidden().child(
                this.line_btn(SharedString::from(format!("fe{i}")), c, i, cx)
                    .w_full()
                    .truncate()
                    .text_size(px(crate::np::qsize(fs * sc)))
                    .line_height(px(fs * 1.45))
                    .font_weight(fw(700.))
                    .text_color(col)
                    .hover(move |s| s.text_color(hi))
                    .child(c.text(i)),
            )
        };
        let nab = above.len();
        let mut top = div().flex_none().flex().flex_col();
        for (k, i) in above.iter().enumerate() {
            top = top.child(side(self, *i, (nab - k) as f32, true, cx));
        }
        let mut bot = div().flex_none().flex().flex_col();
        for (k, i) in below.iter().enumerate() {
            bot = bot.child(side(self, *i, (k + 1) as f32, false, cx));
        }
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .child(top)
            .child(self.mid_box(fe.into_any_element(), 0.3 * 16., false))
            .child(bot)
            .into_any_element()
    }

    // ---- lens -------------------------------------------------------------------------

    fn lyx_lens(&mut self, c: &Ctx, bw: f32, bh: f32, window: &mut Window) -> AnyElement {
        let mid = if c.cur >= 0 {
            c.cur
        } else if c.gap >= 0 {
            c.gap
        } else {
            c.active.max(0)
        };
        let mut lines: Vec<i64> = vec![];
        let (mut i, mut n) = (mid - 1, 0);
        while i >= 0 && n < 2 {
            if has(&c.lines, i) {
                lines.insert(0, i);
                n += 1;
            }
            i -= 1;
        }
        if c.cur >= 0 && has(&c.lines, c.cur) {
            lines.push(c.cur);
        }
        let (mut i, mut n) = (if c.cur >= 0 { c.cur + 1 } else { mid }, 0);
        while (i as usize) < c.lines.len() && n < 2 {
            if has(&c.lines, i) {
                lines.push(i);
                n += 1;
            }
            i += 1;
        }
        // During a gap the dots sit where the next line will be.
        let gap_line = if c.gap >= 0 { c.gap } else { c.active + 1 };
        let dots_at: Option<usize> = (c.cur < 0).then(|| lines.iter().position(|i| *i >= gap_line).unwrap_or(lines.len()));
        let key = format!("{:?}|{}|{:?}", lines, c.cur, dots_at);
        if key != self.np.lyx.lens_key {
            let first = self.np.lyx.lens_key.is_empty();
            self.np.lyx.lens_key = key;
            self.np.lyx.lens_t0 = (!first).then(Instant::now);
        }
        let roll = self.np.lyx.lens_t0.map(|t0| ease((t0.elapsed().as_secs_f32() / 0.52).min(1.))).unwrap_or(1.);
        if roll < 1. {
            window.request_animation_frame();
        }

        // Items: Some(line) or None for the dots.
        let mut items: Vec<Option<i64>> = vec![];
        for (n, li) in lines.iter().enumerate() {
            if dots_at == Some(n) {
                items.push(None);
            }
            items.push(Some(*li));
        }
        if dots_at == Some(lines.len()) {
            items.push(None);
        }
        // Letters of each item, as words: (char, width@100, index in line).
        let mut glyphs: Vec<Vec<Vec<(char, f32, usize)>>> = vec![];
        for it in &items {
            let mut ws = vec![];
            if let Some(li) = it {
                let mut k = 0;
                for w in c.text(*li).split_whitespace() {
                    let mut wv = vec![];
                    for ch in w.chars() {
                        wv.push((ch, self.np.lyx.ch(window, ch, &c.family, 750.) + c.ls * REF, k));
                        k += 1;
                    }
                    k += 1;
                    ws.push(wv);
                }
            }
            glyphs.push(ws);
        }
        let sp = self.np.lyx.ch(window, ' ', &c.family, 750.);
        // Flat layout before the barrel map: per item, letter centres (x, y, word, letter).
        let lay = |s: f32, w: f32| -> (Vec<Vec<(f32, f32, usize, usize)>>, f32, bool) {
            let mut out = vec![];
            let mut y = 0.;
            let mut ok = true;
            for (ii, it) in items.iter().enumerate() {
                let fsz = if *it == Some(c.cur) && c.cur >= 0 { s } else { s * 0.6 };
                let lh = fsz * 1.15;
                let k = fsz / REF;
                if it.is_none() {
                    out.push(vec![(w / 2., y + lh / 2., usize::MAX, 0)]);
                    y += lh + 0.12 * s;
                    continue;
                }
                let mut rows: Vec<Vec<usize>> = vec![vec![]];
                let mut x = 0.;
                for (wi, wv) in glyphs[ii].iter().enumerate() {
                    let ww: f32 = wv.iter().map(|g| g.1 * k).sum();
                    if ww > w + 1. {
                        ok = false;
                    }
                    if x > 0. && x + sp * k + ww > w + 1. {
                        rows.push(vec![]);
                        x = 0.;
                    }
                    x += if x > 0. { sp * k + ww } else { ww };
                    rows.last_mut().unwrap().push(wi);
                }
                let mut pos = vec![];
                for row in rows {
                    let rw: f32 = row.iter().map(|wi| glyphs[ii][*wi].iter().map(|g| g.1 * k).sum::<f32>()).sum::<f32>() + sp * k * row.len().saturating_sub(1) as f32;
                    let mut x = if c.left { 0. } else { (w - rw) / 2. };
                    for (n, wi) in row.iter().enumerate() {
                        if n > 0 {
                            x += sp * k;
                        }
                        for (gi, g) in glyphs[ii][*wi].iter().enumerate() {
                            let gw = g.1 * k;
                            pos.push((x + gw / 2., y + lh / 2., *wi, gi));
                            x += gw;
                        }
                    }
                    y += lh;
                }
                out.push(pos);
                y += 0.12 * s;
            }
            (out, (y - 0.12 * s).max(0.), ok)
        };
        let max = (bh * 0.15).min(bw * 0.06).min(84.) * c.scale;
        let s = if bw > 20. && bh > 10. {
            fit_size(12., max, |s| {
                let (_, hh, ok) = lay(s, bw);
                ok && hh <= bh + 1.
            })
        } else {
            max.max(12.)
        };
        let (pos, total_h, _) = lay(s, bw.max(1.));

        // Barrel-map every letter around the box centre (LENS_KY / LENS_KX).
        const KY: f32 = 0.85;
        const KX: f32 = 0.6;
        let lf = |u: f32, k: f32| ((1. + k) * u) / (1. + k * u);
        let lfd = |u: f32, k: f32| (1. + k) / ((1. + k * u) * (1. + k * u));
        let (cxm, cym) = (bw / 2., bh / 2.);
        let y0 = (bh - total_h) / 2.;
        let map = |gx: f32, gy: f32| -> (f32, f32, f32) {
            let ux = ((gx - cxm) / cxm.max(1.)).clamp(-1., 1.);
            let uy = ((gy - cym) / cym.max(1.)).clamp(-1., 1.);
            let tx = cxm + ux.signum() * lf(ux.abs(), KX) * cxm;
            let ty = cym + uy.signum() * lf(uy.abs(), KY) * cym;
            (tx, ty, (lfd(ux.abs(), KX) * lfd(uy.abs(), KY)).sqrt())
        };
        let past_to = if c.cur >= 0 {
            c.cur
        } else if c.gap >= 0 {
            c.gap
        } else {
            c.active + 1
        };
        let mut layer = div().absolute().inset_0().font_weight(fw(750.));
        for (ii, it) in items.iter().enumerate() {
            match it {
                None => {
                    let (_, ty, sc) = map(cxm, y0 + pos[ii][0].1);
                    let gp = if c.gap >= 0 { c.gap_p } else { 0. };
                    let ds = 14. * c.scale * sc.max(0.4);
                    let mut row = div().absolute().left_0().right_0().top(px(ty - ds / 2.)).flex().when(!c.left, |d| d.justify_center()).gap(px(12. * c.scale * sc));
                    for k in 0..3 {
                        row = row.child(div().size(px(ds)).rounded_full().bg(c.on).opacity(0.22 + 0.78 * (gp * 3. - k as f32).clamp(0., 1.)));
                    }
                    layer = layer.child(row);
                }
                Some(li) => {
                    let is_cur = *li == c.cur;
                    let fsz = if is_cur { s } else { s * 0.6 };
                    let base = if is_cur {
                        c.off
                    } else if *li < past_to {
                        white_a(0.26)
                    } else {
                        white_a(0.34)
                    };
                    for (x, y, wi, gi) in &pos[ii] {
                        let g = glyphs[ii][*wi][*gi];
                        let (tx, ty, sc) = map(*x, y0 + *y);
                        let sz = crate::np::qsize(fsz * sc.max(0.2));
                        let on = is_cur && c.head > g.2 as f32;
                        let gw = g.1 * sz / REF;
                        let ch = SharedString::from(g.0.to_string());
                        let mk = move |cc: Hsla| div().text_size(px(sz)).line_height(px(sz * 1.15)).text_color(cc).child(ch.clone()).into_any_element();
                        layer = layer.child(
                            div()
                                .absolute()
                                .left(px(tx - gw / 2.))
                                .top(px(ty - sz * 1.15 / 2.))
                                .child(if on { glowed(mk, c.on, c.glow, sz * 0.05) } else { mk(base) }),
                        );
                    }
                }
            }
        }
        // Roll in: translateY(9%) scale(.97), opacity .35 → none.
        let layer = div().absolute().inset_0().top(px((1. - roll) * 0.09 * bh)).opacity(lerp(0.35, 1., roll)).child(layer);
        let ball = (0.96 * bw).min(1.5 * c.vh);
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(self.fit_box())
            .child(canvas(|_, _, _| {}, move |b, _, window, _| paint_ball(window, b, ball)).absolute().inset_0())
            .child(layer)
            .into_any_element()
    }

    // ---- poster -----------------------------------------------------------------------

    fn lyx_poster(&mut self, c: &Ctx, bw: f32, bh: f32, in_k: f32, window: &mut Window) -> AnyElement {
        let pw = poster_words(&c.words);
        if self.np.lyx.word_on.len() != pw.len() {
            self.np.lyx.word_on = vec![None; pw.len()];
        }
        let mut anim = false;
        for (i, w) in pw.iter().enumerate() {
            let on = c.wp(w.off, w.len) > 0.;
            if on && self.np.lyx.word_on[i].is_none() {
                self.np.lyx.word_on[i] = Some(Instant::now());
            } else if !on {
                self.np.lyx.word_on[i] = None;
            }
            if self.np.lyx.word_on[i].is_some_and(|t| t.elapsed().as_secs_f32() < 0.45) {
                anim = true;
            }
        }
        if anim {
            window.request_animation_frame();
        }
        let size = if c.cur >= 0 && !c.words.is_empty() && bw > 20. {
            let max = (bh * 0.34).min(bw * 0.15).min(150.) * c.scale;
            let key = format!("po|{}|{}|{}|{:.0}|{:.0}|{:.2}", c.cur, c.upper, c.family, bw, bh, max);
            if let Some(s) = self.np.lyx.fit.get(&key) {
                *s
            } else {
                let texts: Vec<String> = pw.iter().map(|w| w.text.clone()).collect();
                let (ws, _) = self.np.lyx.words(window, &texts, &c.family, 850.);
                let s = fit_size(16., max, |s| {
                    // flex-wrap, column gap .24em, row gap .1em, line-height .98
                    let k = s / REF;
                    let mut rows: Vec<f32> = vec![];
                    let (mut x, mut rmax) = (0., 0f32);
                    for (i, w) in pw.iter().enumerate() {
                        let ww = (ws[i] * k + c.ls * s * w.len as f32) * w.w + if w.hero { 0.28 * s * w.w - 64. } else { 0. };
                        if ww > bw + 1. {
                            return false;
                        }
                        if x > 0. && x + 0.24 * s + ww > bw + 1. {
                            rows.push(rmax);
                            x = 0.;
                            rmax = 0.;
                        }
                        x += if x > 0. { 0.24 * s + ww } else { ww };
                        rmax = rmax.max(if w.hero { (s * w.w * 1.08).max(280.) } else { s * w.w * 0.98 });
                    }
                    rows.push(rmax);
                    rows.iter().sum::<f32>() + 0.1 * s * (rows.len() - 1) as f32 + 0.2 * s <= bh + 1.
                });
                self.np.lyx.fit.insert(key, s);
                s
            }
        } else {
            40.
        };
        let mut po = div()
            .flex_none()
            .w_full()
            .relative()
            .top(px((1. - in_k) * 0.3 * size))
            .opacity(in_k);
        if c.cur >= 0 && !c.words.is_empty() {
            let mut wrap = div()
                .w_full()
                .flex()
                .flex_wrap()
                .justify_center()
                .items_baseline()
                .gap_x(px(0.24 * size))
                .gap_y(px(0.1 * size))
                .py(px(0.1 * size))
                .font_weight(fw(850.));
            for (i, w) in pw.iter().enumerate() {
                let el = self.np.lyx.word_on[i].map(|t| t.elapsed().as_secs_f32());
                let ok = el.map(|e| (e / 0.18).min(1.)).unwrap_or(0.);
                let tk = el.map(|e| back_out((e / 0.42).min(1.))).unwrap_or(0.);
                let fsz = size * w.w;
                let col = if w.hero {
                    c.ink
                } else if i % 3 == 1 {
                    c.hl
                } else {
                    gpui::white()
                };
                let tsz = fsz * lerp(0.92, 1., tk);
                let mut wd = div()
                    .relative()
                    .top(px((1. - tk) * 0.14 * fsz))
                    .opacity(lerp(0.13, 1., ok))
                    .child({
                        let (tx, fam, ls) = (w.text.clone(), c.family.clone(), c.ls);
                        let mk = move |cc: Hsla| ui::spaced_in(tx.clone(), fam.clone(), tsz, 0.98 * fsz, 850., cc, ls).into_any_element();
                        if !w.hero && ok > 0. { glowed(mk, col, c.glow.map(|g| with_alpha(g, g.a * 0.9)), fsz * 0.05) } else { mk(col) }
                    });
                if w.hero {
                    // The app's global `.hero` rule (the artist banner) also lands on
                    // this word: min-height 280px, text at the bottom, margins -28/-32/28.
                    wd = wd
                        .bg(c.hl)
                        .pt(px(0.02 * fsz))
                        .pb(px(0.08 * fsz))
                        .px(px(0.14 * fsz))
                        .rounded(px(0.1 * fsz))
                        .min_h(px(280.))
                        .flex()
                        .items_end()
                        .overflow_hidden()
                        .mt(px(-28.))
                        .mx(px(-32.))
                        .mb(px(28.));
                    if let (Some(g), true) = (c.glow, ok > 0.) {
                        wd = wd.shadow(vec![ui::shadow(0., 0., 0.5 * fsz, g)]);
                    }
                }
                wrap = wrap.child(wd);
            }
            po = po.child(wrap);
        } else {
            po = po.child(self.big_slot(c, &(vec![], 27.), size, size * 0.98, 850., c.off, false));
        }
        self.mid_box(po.into_any_element(), 0., false).into_any_element()
    }

    // ---- bounce -----------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    fn lyx_bounce(&mut self, c: &Ctx, bw: f32, bh: f32, in_k: f32, next_k: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let size = if c.cur >= 0 && !c.words.is_empty() {
            let max = (bh * 0.4).min(bw * 0.11).min(140.) * c.scale;
            self.fit_words(c, "bo", bw, (bh - 0.2 * max).max(10.), max, 18., 1.42, 800., window)
        } else {
            40.
        };
        let on_col = if c.custom { c.hl } else { mix(c.hl, gpui::white(), 0.35) };
        let mut bo = div()
            .flex_none()
            .w_full()
            .pt(px(0.2 * size))
            .font_weight(fw(800.))
            .relative()
            .top(px((1. - in_k) * 0.3 * size))
            .opacity(in_k);
        if c.cur >= 0 && !c.words.is_empty() {
            let mut row = div().w_full().flex().flex_wrap().when(!c.left, |d| d.justify_center()).gap_x(px(size * 0.27));
            for (_, chars, off) in &c.words {
                let mut wd = div().flex().flex_none().items_baseline();
                for (ci, ch) in chars.iter().enumerate() {
                    let k = (*off + ci) as f32;
                    let hop = if c.karaoke { (1. - (c.head - k - 0.5).abs() / 1.6).max(0.) } else { 0. };
                    let on = c.head > k;
                    let sz = crate::np::qsize(size * (1. + hop * 0.06));
                    let ch = SharedString::from(ch.to_string());
                    let mk = move |cc: Hsla| div().text_size(px(sz)).line_height(px(size * 1.42)).text_color(cc).child(ch.clone()).into_any_element();
                    let el = if on { glowed(mk, on_col, c.glow, size * 0.05) } else { mk(c.off) };
                    wd = wd.child(div().relative().top(px(-hop * 0.16 * size)).mr(px(c.ls * size)).child(el));
                }
                row = row.child(wd);
            }
            bo = bo.child(row);
        } else {
            bo = bo.child(self.big_slot(c, &(vec![], 27.), size, size * 1.42, 800., c.off, false));
        }
        let ns = (0.018 * c.vw).clamp(16., 24.) * c.scale;
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .child(self.mid_box(bo.into_any_element(), 0., false))
            .children(sub_row(c))
            .child(self.side_line(c, c.next_idx(), next_k, ns, ns * 1.5, "bo-n", cx).mt(px(10.)))
            .into_any_element()
    }

    // ---- terminal ---------------------------------------------------------------------

    fn lyx_terminal(&mut self, c: &Ctx, track: &Track, cx: &mut Context<Self>) -> AnyElement {
        let fs = (0.027 * c.vw).clamp(20., 46.) * c.scale;
        let from = if c.cur >= 0 {
            c.cur - 1
        } else if c.gap >= 0 {
            c.gap - 1
        } else {
            c.active
        };
        let mut history = vec![];
        let mut i = from;
        while i >= 0 && history.len() < 10 {
            if has(&c.lines, i) {
                history.insert(0, i);
            }
            i -= 1;
        }
        let artists = track.artists.join(", ");
        let title = if artists.is_empty() { track.title.clone() } else { format!("{} — {}", track.title, artists) };
        let bar = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(38.))
            .px(px(14.))
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(white_a(0.45))
            .font_family(ui::FONT)
            .children((0..3).map(|_| div().size(px(11.)).rounded_full().bg(white_a(0.16)).flex_none()))
            .child(div().ml(px(8.)).min_w_0().truncate().child(title));
        // Top 30% of the body fades out (mask-image).
        let rows = self.np.lyx.tm_rows.clone();
        let body_b = self.np.lyx.tm_body.get();
        let prev_rows = rows.borrow().clone();
        rows.borrow_mut().clear();
        let mask = |n: usize| -> f32 {
            match (body_b, prev_rows.get(&n)) {
                (Some(b), Some(y)) => ((y - f32::from(b.top())) / (0.3 * f32::from(b.size.height)).max(1.)).clamp(0., 1.),
                _ => 1.,
            }
        };
        let blink = (ui::epoch_secs() % 1.) < 0.5;
        let tb = self.np.lyx.tm_body.clone();
        let mut body = div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .justify_end()
            .gap(px(0.2 * fs))
            .pt(px(0.6 * fs))
            .px(px(0.9 * fs))
            .pb(px(0.8 * fs))
            .overflow_hidden()
            .text_size(px(fs))
            .line_height(px((fs * 1.35).floor()))
            .child(canvas(move |b, _, _| tb.set(Some(b)), |_, _, _, _| {}).absolute().inset_0());
        let ps = fs * 0.66;
        for (n, i) in history.iter().enumerate() {
            let (dim, hi) = (white_a(0.38), white_a(0.7));
            let rr = rows.clone();
            body = body.child(
                self.line_btn(SharedString::from(format!("tm{i}")), c, *i, cx)
                    .relative()
                    .flex_none()
                    .w_full()
                    .flex()
                    .text_size(px(ps))
                    .line_height(px((ps * 1.35).floor()))
                    .text_color(dim)
                    .hover(move |s| s.text_color(hi))
                    .opacity(mask(n))
                    .child(div().flex_none().mr(px(0.6 * ps)).font_weight(fw(700.)).text_color(c.hl).child("›"))
                    .child(div().flex_1().min_w_0().child(c.text(*i)))
                    .child(
                        canvas(
                            move |b, _, _| {
                                rr.borrow_mut().insert(n, f32::from(b.top()));
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    ),
            );
        }
        let mut cur = div().flex().flex_wrap().items_center().flex_none().w_full().font_weight(fw(600.)).text_color(c.on);
        cur = cur.child(div().flex_none().mr(px(0.6 * fs)).font_weight(fw(700.)).text_color(c.hl).child("›"));
        if c.cur >= 0 {
            let all: String = c.words.iter().map(|w| w.0.clone()).collect::<Vec<_>>().join(" ");
            let typed: String = if c.karaoke { all.chars().take(c.head.ceil().max(0.) as usize).collect() } else { all };
            if !typed.is_empty() {
                let tx = SharedString::from(typed);
                let mk = move |cc: Hsla| div().whitespace_nowrap().text_color(cc).child(tx.clone()).into_any_element();
                cur = cur.child(glowed(mk, c.on, c.glow, fs * 0.05));
            }
        } else if c.gap >= 0 {
            let n = 1 + (c.gap_p * 3.).floor().max(0.) as usize;
            cur = cur.child(div().text_color(white_a(0.4)).child("·".repeat(n)));
        }
        cur = cur.child(div().flex_none().ml(px(0.08 * fs)).w(px(0.55 * fs)).h(px(1.05 * fs)).bg(c.hl).opacity(if blink { 1. } else { 0. }));
        body = body.child(cur);
        let tm = div()
            .relative()
            .flex_none()
            .flex()
            .flex_col()
            .w(px(c.vw.min(1100.)))
            .max_w_full()
            .when(!c.left, |d| d.mx_auto())
            .min_h(gpui::relative(0.52))
            .max_h_full()
            .rounded(px(16.))
            .overflow_hidden()
            .bg(rgba8(10, 10, 12, 0.62))
            .border_1()
            .border_color(white_a(0.08))
            .shadow(vec![gpui::BoxShadow { color: black_a(0.6), offset: point(px(0.), px(24.)), blur_radius: px(64.), spread_radius: px(-20.), inset: false }])
            .text_left()
            .child(div().flex_none().border_b_1().border_color(white_a(0.06)).child(bar))
            .child(body);
        div().flex().flex_col().justify_end().size_full().min_h_0().child(tm).into_any_element()
    }

    // ---- subtitles --------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    fn lyx_subtitles(&mut self, c: &Ctx, bw: f32, bh: f32, in_k: f32, next_k: f32, window: &mut Window) -> AnyElement {
        let size = if c.cur >= 0 && !c.words.is_empty() {
            let max = (bh * 0.5).min(bw * 0.06).min(72.) * c.scale;
            self.fit_words(c, "sb", bw, bh, max, 16., 1.2, 700., window)
        } else {
            40.
        };
        let ww = self.word_ws(c, 700., window);
        let sb = div()
            .flex_none()
            .w_full()
            .relative()
            .top(px((1. - in_k) * 0.3 * size))
            .opacity(in_k)
            .child(self.big_slot(c, &ww, size, size * 1.2, 700., white_a(0.55), true));
        let ns = (0.016 * c.vw).clamp(15., 22.) * c.scale;
        let ni = c.next_idx();
        let mut next = div().flex_none().h(px(ns * 1.6)).mt(px(6.)).text_size(px(ns)).line_height(px(ns * 1.6)).font_weight(fw(600.)).overflow_hidden();
        if ni >= 0 {
            let tx = c.text(ni);
            next = next.child(
                div()
                    .relative()
                    .w_full()
                    .opacity(next_k)
                    .child(div().absolute().top(px(1.)).w_full().truncate().text_color(black_a(0.45)).child(tx.clone()))
                    .child(div().relative().w_full().truncate().text_color(white_a(0.5)).child(tx)),
            );
        }
        let boxx = div()
            .flex_grow(0.)
            .flex_shrink(1.)
            .flex_basis(gpui::relative(0.38))
            .min_h_0()
            .flex()
            .flex_col()
            .w(px(c.vw.min(1200.)))
            .max_w_full()
            .mx_auto()
            .child(div().relative().flex_1().min_h_0().flex().flex_col().justify_end().child(self.fit_box()).child(sb));
        div().flex().flex_col().justify_end().size_full().min_h_0().child(boxx).children(sub_row(c)).child(next).into_any_element()
    }
}

/// The faint glass ball behind the lens lines: `radial-gradient(circle at 36% 30%,
/// white .1, transparent 42%)` over `radial-gradient(circle, transparent 58%, black .22)`,
/// both sized to the farthest corner, clipped to the circle.
fn paint_ball(window: &mut Window, b: Bounds<Pixels>, d: f32) {
    let c = b.center();
    let r = d / 2.;
    let steps = 24;
    // Vignette: clear to .58·r√2, black .22 at r√2, so only the rim darkens.
    let (r0, r1) = (0.58 * r * 2f32.sqrt(), r * 2f32.sqrt());
    let w = (r - r0) / steps as f32;
    for i in 0..steps {
        let mid = r0 + w * (i as f32 + 0.5);
        let a = 0.22 * (mid - r0) / (r1 - r0);
        let rr = r0 + w * (i as f32 + 1.);
        let bb = Bounds::new(point(c.x - px(rr), c.y - px(rr)), gpui::size(px(2. * rr), px(2. * rr)));
        window.paint_quad(gpui::quad(bb, px(rr), gpui::transparent_black(), px(w + 0.5), black_a(a), gpui::BorderStyle::Solid));
    }
    // Highlight: white .1 at (36%, 30%) fading linearly to nothing at 42% of the corner distance.
    let hc = point(c.x - px(r) + px(0.72 * r), c.y - px(r) + px(0.6 * r));
    let hr = 0.42 * (0.64f32.hypot(0.70)) * d;
    for i in 0..steps {
        let rr = (hr * (1. - i as f32 / steps as f32)).min(hr);
        let bb = Bounds::new(point(hc.x - px(rr), hc.y - px(rr)), gpui::size(px(2. * rr), px(2. * rr)));
        window.paint_quad(gpui::fill(bb, white_a(0.1 / steps as f32)).corner_radii(px(rr)));
    }
}

/// posterWords(): relative sizes and one hero word.
struct PWord {
    text: String,
    w: f32,
    hero: bool,
    off: usize,
    len: usize,
}

fn poster_words(words: &[(String, Vec<char>, usize)]) -> Vec<PWord> {
    const SMALL: &str = "a an the and or but so of to in on at by for from with as is am are was were be been i im i'm me my you your u ya we us our he him his she her it its they them their this that these those just do dont don't can cant can't will wont won't oh ooh ah yeah si e și sa să la de pe cu in în nu mi ma mă te tu eu el ea ce un o";
    let small: std::collections::HashSet<&str> = SMALL.split(' ').collect();
    let mut out: Vec<(PWord, bool)> = words
        .iter()
        .map(|(t, chars, off)| {
            let key: String = t.to_lowercase().chars().filter(|c| c.is_alphabetic() || *c == '\'').collect();
            let sm = small.contains(key.as_str());
            let len = chars.len();
            let w = if sm {
                0.62
            } else if len <= 3 {
                1.1
            } else if len <= 7 {
                1.
            } else {
                0.86
            };
            (PWord { text: t.clone(), w, hero: false, off: *off, len }, sm)
        })
        .collect();
    let mut best: Option<usize> = None;
    for (i, (w, sm)) in out.iter().enumerate() {
        if !*sm && best.is_none_or(|b| w.len >= out[b].0.len) {
            best = Some(i);
        }
    }
    if let (Some(b), true) = (best, out.len() > 1) {
        let w = &mut out[b].0;
        w.hero = true;
        w.w = w.w.max(1.18);
    }
    out.into_iter().map(|(w, _)| w).collect()
}

/// Fisheye: 1–3 balanced rows of (letters, bulge per letter, first letter offset).
fn fe_rows(c: &Ctx) -> Vec<Vec<(Vec<char>, Vec<f32>, usize)>> {
    if c.words.is_empty() {
        return vec![];
    }
    let n = 3.min(((c.n_chars as f32 / 30.).ceil() as usize).max(1)).min(c.words.len());
    let target = c.n_chars as f32 / n as f32;
    let mut rows: Vec<Vec<&(String, Vec<char>, usize)>> = vec![vec![]];
    let mut len = 0.;
    for w in &c.words {
        let nr = rows.len();
        if !rows[nr - 1].is_empty() && nr < n && len + w.1.len() as f32 / 2. > target * nr as f32 {
            rows.push(vec![]);
        }
        rows.last_mut().unwrap().push(w);
        len += w.1.len() as f32 + 1.;
    }
    let nr = rows.len();
    rows.iter()
        .enumerate()
        .map(|(r, ws)| {
            let a = ws[0].2;
            let last = ws[ws.len() - 1];
            let z = (last.2 + last.1.len() - a) as f32;
            let rs = if nr == 3 {
                if r == 1 {
                    1.1
                } else {
                    0.9
                }
            } else {
                1.
            };
            ws.iter()
                .map(|w| {
                    let bs = (0..w.1.len())
                        .map(|ci| {
                            let x = ((w.2 + ci - a) as f32 + 0.5) / z.max(1.);
                            rs * (0.7 + 0.6 * (std::f32::consts::PI * x.clamp(0., 1.)).sin())
                        })
                        .collect();
                    (w.1.clone(), bs, w.2)
                })
                .collect()
        })
        .collect()
}
