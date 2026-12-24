//! Home (`view.id === 'home'`), HomeBuilding.svelte, and the shelf pages that
//! share its layout (explore, charts, new releases).

use std::time::Instant;

use gpui::{div, point, prelude::*, px, AnyElement, BoxShadow, Context, Window};

use crate::app::{HomeAnim, Tarn};
use crate::i18n::tr;
use crate::pages::shelf::{cubic_bezier, ease};
use crate::theme::{rgba8, white_a};
use crate::ui::{self, txt};

static EPOCH: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);

fn ease_in_out(t: f32) -> f32 {
    cubic_bezier(0.42, 0., 0.58, 1., t)
}

/// 0..1..0 over `period` seconds with `delay`, CSS `infinite` keyframes.
fn cycle(period: f32, delay: f32) -> f32 {
    let t = EPOCH.elapsed().as_secs_f32() - delay;
    if t < 0. {
        return 0.;
    }
    (t % period) / period
}

impl Tarn {
    pub fn render_home(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // .home-feed: out = fade to .28 and drop 4px (0.22s), in = rise from .2 / 8px (0.52s).
        let k = self.home_anim_at.elapsed().as_secs_f32();
        let (op, dy) = match self.home_anim {
            HomeAnim::Out => {
                let e = ease((k / 0.22).min(1.));
                (1. - 0.72 * e, 4. * e)
            }
            HomeAnim::In => {
                let e = ease((k / 0.52).min(1.));
                (0.2 + 0.8 * e, 8. * (1. - e))
            }
            HomeAnim::Idle => (1., 0.),
        };
        if (self.home_anim == HomeAnim::Out && k < 0.22) || (self.home_anim == HomeAnim::In && k < 0.52) {
            window.request_animation_frame();
        }
        let mut feed = div().relative().top(px(dy)).opacity(op);
        let home = self.home.clone();
        if let Some(h) = &home {
            if !h.chips.is_empty() {
                feed = feed.child(self.render_chips(&h.chips, cx));
            }
        }
        if home.is_none() && (self.loading || self.home_boot) {
            feed = feed.child(self.home_building(window, cx));
        }
        if home.is_some() {
            feed = feed.children(self.render_mix_shelf(cx));
            feed = feed.children(self.render_fresh(cx));
        }
        if let Some(h) = &home {
            for (i, s) in h.shelves.iter().enumerate() {
                let key = format!("h:{}", s.id.clone().unwrap_or_else(|| format!("{i}:{}", s.title)));
                feed = feed.child(self.render_shelf(&key, s, cx));
            }
        }
        feed.into_any_element()
    }

    fn home_building(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        window.request_animation_frame();
        let t = ui::theme(cx);
        let [ar, ag, ab] = t.accent_rgb;
        let vh = self.win_h;
        let since = self.home_anim_at.elapsed().as_secs_f32();
        let drift = |period: f32, rev: bool| {
            let mut p = cycle(period, 0.);
            if rev {
                p = 1. - p;
            }
            let s = ease_in_out(if p < 0.5 { p * 2. } else { 2. - p * 2. });
            (12. * s, -10. * s)
        };
        let orb = |size: f32, c: gpui::Hsla, dx: f32, dy: f32| {
            div()
                .absolute()
                .left(px(210. - size / 2. + dx))
                .top(px(110. - size / 2. + dy))
                .size(px(size))
                .rounded_full()
                .opacity(0.45)
                .shadow(vec![BoxShadow { color: c, offset: point(px(0.), px(0.)), blur_radius: px(28.), spread_radius: px(-6.), inset: false }])
                .bg(gpui::Hsla { a: c.a * 0.6, ..c })
        };
        let (ax, ay) = drift(5.5, false);
        let (bx, by) = drift(7., true);
        let breathe = {
            let p = cycle(2.4, 0.);
            let e = ease(if p < 0.5 { p * 2. } else { 2. - p * 2. });
            e
        };
        let mark = div()
            .absolute()
            .left(px(210. - 44.))
            .top(px(110. - 44.))
            .size(px(88.))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .absolute()
                    .inset(px(-6. - 6. * breathe))
                    .rounded_full()
                    .border(px(1.5))
                    .border_color(rgba8(ar, ag, ab, 0.45))
                    .opacity(0.7 - 0.45 * breathe),
            )
            .child(gpui::img("logo.png").size(px(72. * (1. + 0.04 * breathe))));
        let mut shelves = div().absolute().left_0().right_0().bottom(px(8.)).flex().flex_col().gap(px(10.)).opacity(0.85);
        for i in 0..3 {
            let rise = ease(((since - (i as f32 * 0.16 + 0.12)) / 1.8).clamp(0., 1.));
            let mut row = div().relative().top(px(14. * (1. - rise))).opacity(rise).flex().gap(px(8.)).justify_center();
            for j in 0..5 {
                let p = cycle(2.2, i as f32 * 0.12 + j as f32 * 0.07);
                let o = if p < 0.4 {
                    0.35 + 0.6 * ease(p / 0.4)
                } else if p < 0.7 {
                    0.95 - 0.4 * ease((p - 0.4) / 0.3)
                } else {
                    0.55 - 0.2 * ease((p - 0.7) / 0.3)
                };
                row = row.child(div().size(px(52.)).rounded(px(10.)).bg(white_a(0.065)).border_1().border_color(white_a(0.06)).opacity(o));
            }
            shelves = shelves.child(row);
        }
        let fade = |d: f32| ease(((since - d) / 0.7).clamp(0., 1.));
        div()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .min_h(px((vh * 0.62).min(560.)))
            .pt(px(48.))
            .px(px(24.))
            .pb(px(64.))
            .gap(px(12.))
            .child(
                div()
                    .relative()
                    .w(px(420.))
                    .h(px(220.))
                    .mb(px(12.))
                    .child(orb(160., rgba8(ar, ag, ab, 0.35), ax, ay))
                    .child(orb(120., white_a(0.08), 48. + bx, 28. + by))
                    .child(shelves)
                    .child(mark),
            )
            .child(txt(28., 32.2, 700., t.text).opacity(fade(0.)).relative().top(px(8. * (1. - fade(0.)))).child(tr("Please wait")))
            .child(
                txt(15., 21.75, 400., t.text_2)
                    .max_w(px(544.))
                    .text_center()
                    .opacity(fade(0.12))
                    .relative()
                    .top(px(8. * (1. - fade(0.12))))
                    .child(tr("Tarn is building your awesome experience. This might take a bit of time, so be patient.")),
            )
            .into_any_element()
    }
}

impl Tarn {
    pub fn render_explore(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = ui::theme(cx);
        let mut d = div().child(self.page_title(tr("Explore"), cx));
        let (hov, elev) = (t.bg_active, t.bg_elev);
        let link = |id: &'static str, ic: &'static str, label: String| {
            div()
                .id(id)
                .flex_grow(1.)
                .flex_basis(px(180.))
                .min_w(px(0.))
                .flex()
                .items_center()
                .gap(px(14.))
                .h(px(64.))
                .px(px(20.))
                .rounded(px(12.))
                .bg(elev)
                .text_color(t.text)
                .text_size(px(16.))
                .font_family(ui::fam(16.))
                .line_height(px(20.))
                .font_weight(ui::fw(650.))
                .cursor_pointer()
                .hover(move |s| s.bg(hov))
                .child(ui::icon(ic, 24.))
                // Wraps like the webview's text does when the tile is narrow.
                .child(div().min_w(px(0.)).child(label))
        };
        d = d.child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(12.))
                .mb(px(28.))
                .child(link("ex-new", "Album02Icon", tr("New releases")).on_click(cx.listener(|this, _, _, cx| this.go(crate::app::View::NewReleases, cx))))
                .child(link("ex-charts", "MusicNote01Icon", tr("Charts")).on_click(cx.listener(|this, _, _, cx| this.go(crate::app::View::Charts, cx))))
                .child(link("ex-moods", "Compass01Icon", tr("Moods & genres")).on_click(cx.listener(|this, _, _, cx| this.scroll_to_anchor("moods", cx)))),
        );
        let ex = self.explore.clone();
        if self.loading && ex.is_none() {
            d = d.child(crate::pages::skeleton::skeleton(crate::pages::skeleton::Skel::Explore, t.is_light()));
        }
        if let Some(ex) = ex {
            for (i, s) in ex.shelves.iter().enumerate() {
                if s.kind == "moods" || s.title.to_lowercase().contains("mood") {
                    continue;
                }
                d = d.child(self.render_shelf(&format!("ex:{i}:{}", s.title), s, cx));
            }
            if !ex.moods.is_empty() {
                let head = self.shelf_head("ex-moods", None, tr("Moods & genres"), None, cx);
                let grid = self.render_mood_grid("exm", ex.moods.iter().map(|m| (m.title.clone(), m.color.clone(), Some(m.clone()))).collect(), cx);
                d = d.child(div().relative().mb(px(32.)).child(ui::anchor("moods")).child(head).child(grid));
            }
        }
        d.into_any_element()
    }

    /// `scrollIntoView({behavior: 'smooth'})` for an element marked with `ui::anchor`.
    pub fn scroll_to_anchor(&mut self, key: &'static str, cx: &mut Context<Self>) {
        let (Some((_, top, _, _)), Some((_, ptop, _, _))) = (ui::anchor_rect(key), ui::anchor_rect("page")) else { return };
        let h = self.main_scroll.clone();
        let max = f32::from(h.max_offset().y);
        let from = f32::from(h.offset().y);
        let to = (-(top - ptop)).clamp(-max, 0.);
        cx.spawn(async move |this, cx| {
            let start = Instant::now();
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(8)).await;
                let k = (start.elapsed().as_secs_f32() / 0.45).min(1.);
                let y = from + (to - from) * cubic_bezier(0.25, 0.1, 0.25, 1., k);
                h.set_offset(point(px(0.), px(y)));
                if this.update(cx, |_, cx| cx.notify()).is_err() || k >= 1. {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn render_charts(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = ui::theme(cx);
        let charts = self.view == crate::app::View::Charts;
        let mut d = div().child(self.page_title(if charts { tr("Charts") } else { tr("New releases") }, cx));
        let data = if charts { self.charts.clone() } else { self.releases.clone() };
        if self.loading && data.is_none() {
            d = d.child(crate::pages::skeleton::skeleton(crate::pages::skeleton::Skel::Home, t.is_light()));
        }
        for (i, s) in data.map(|h| h.shelves).unwrap_or_default().iter().enumerate() {
            d = d.child(self.render_shelf_ex(&format!("ch{}:{i}:{}", charts as u8, s.title), s, charts, cx));
        }
        d.into_any_element()
    }

    pub fn render_genre(&mut self, title: Option<String>, cx: &mut Context<Self>) -> AnyElement {
        let t = ui::theme(cx);
        let mut d = div();
        let g = self.genre.clone();
        if self.loading && g.is_none() {
            d = d.child(crate::pages::skeleton::skeleton(crate::pages::skeleton::Skel::Page, t.is_light()));
        }
        let name = g.as_ref().map(|g| g.name.clone()).filter(|n| !n.is_empty()).or(title).unwrap_or_default();
        d = d.child(self.page_title(name, cx));
        for (i, s) in g.map(|g| g.sections).unwrap_or_default().iter().enumerate() {
            d = d.child(self.render_shelf(&format!("g:{i}:{}", s.title), s, cx));
        }
        d.into_any_element()
    }
}
