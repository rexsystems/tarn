//! App frame: title bar (TitleBar.svelte), sidebar, main scroller and the
//! grid from `.app` in app.css.

use gpui::{
    AnimationExt, div, prelude::*, px, AnyElement, Context, FocusHandle, MouseButton, SharedString, Window,
};
use tarn_lib::models::PlaylistCard;

use crate::app::{Tarn, View};
use crate::i18n::tr;
use crate::store;
use crate::theme::{hex, rgba8, with_alpha, Theme};
use crate::ui::{self, cover, fw, icon, one_line, txt, CoverOpts};

pub const TITLEBAR: f32 = 36.;
pub const SIDE: f32 = 240.;
pub const PLAYER: f32 = 104.;

impl Tarn {
    pub fn nav_on(&self, id: &str) -> bool {
        self.view.id() == id
    }

    pub fn side_playlists(&self) -> Vec<PlaylistCard> {
        let all = self.library.as_ref().map(|l| l.playlists.clone()).unwrap_or_default();
        let f = crate::filter::filter_named(&all, &self.side_q, |p: &PlaylistCard| p.name.clone());
        let f: Vec<PlaylistCard> = if self.off.offline {
            let ids = self.off_src_ids();
            f.into_iter().filter(|p| ids.contains(&p.id)).collect()
        } else {
            f
        };
        store::with_pinned_first(&f, |p| p.id.clone())
    }

    pub fn off_src_ids(&self) -> std::collections::HashSet<String> {
        self.off.status.as_ref().map(|s| s.sources.iter().map(|x| x.id.clone()).collect()).unwrap_or_default()
    }

    pub fn dl_busy(&self) -> bool {
        self.off.status.as_ref().is_some_and(|s| s.queued + s.active.len() as u64 > 0)
    }

    // ---- title bar ---------------------------------------------------------------------

    fn render_titlebar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = ui::theme(cx);
        let can_back = !self.back_stack.is_empty();
        let can_fwd = !self.fwd_stack.is_empty();
        let nav_btn = |id: &'static str, ic: &'static str, enabled: bool, t: &Theme| {
            let (h, tx) = (t.bg_hover, t.text);
            div()
                .id(id)
                .size(px(28.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .justify_center()
                .text_color(t.text_2)
                .when(enabled, |d| d.cursor_pointer().hover(move |s| s.bg(h).text_color(tx)))
                .when(!enabled, |d| d.opacity(0.28))
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(icon(ic, 16.))
        };
        let mac = cfg!(target_os = "macos");
        // The bordered title bar centres in 35px: WebKit snaps the half pixel
        // down (field and buttons start 2px / 4px from the top), GPUI up.
        let snap = !self.np_layer && !self.float_on(cx);
        let nav = div()
            .flex()
            .flex_none()
            .when(snap, |d| d.pt(px(1.)))
            .items_center()
            .gap(px(2.))
            .pl(px(8.))
            .pr(px(4.))
            .child(nav_btn("tb-back", "ArrowLeft01Icon", can_back, &t).on_click(cx.listener(|this, _, _, cx| this.go_back(cx))))
            .child(nav_btn("tb-fwd", "ArrowRight01Icon", can_fwd, &t).on_click(cx.listener(|this, _, _, cx| this.go_fwd(cx))));

        let float = self.float_on(cx);
        let glass = t.glass > 0;
        let edge = if glass { t.glass_edge() } else { t.line };
        // inside the floating chip's 1px border
        let vw = if float { self.player_w(window, cx) - 2. } else { f32::from(window.viewport_size().width) };
        let center_w = if float { (vw - 220.).min(420.).max(180.) } else { (vw - 320.).min(460.).max(180.) };
        let center = div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(px((vw - center_w) / 2.))
            .w(px(center_w))
            .when(snap, |d| d.pt(px(1.)))
            .flex()
            .items_center()
            .justify_center()
            .when_some(self.search.clone(), |d, s| d.child(div().w_full().flex().justify_center().occlude().child(s)));

        let mut actions = div().flex().flex_none().items_center().gap(px(4.)).ml_auto().mr(px(if mac { 10. } else { 2. })).when(snap, |d| d.pt(px(1.)));
        // Music source switch, left of the search field's space on the right.
        if tarn_lib::spotify::available() && vw - center_w > 2. * 250. {
            actions = actions.child(self.render_source_switch(&t, cx));
        }
        if store::acct_top() {
            let on = self.acct_menu.is_some();
            let av: AnyElement = match self.auth.account.as_ref().and_then(|a| a.photo.clone()).filter(|_| self.auth.signed_in) {
                Some(p) => cover(CoverOpts { src: Some(&p), w: 26., h: 26., radius: 13., round: true, video_id: None }, cx),
                None => div()
                    .size(px(26.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(t.bg_active)
                    .text_color(t.text_2)
                    .child(icon("UserCircle02Icon", 18.))
                    .into_any_element(),
            };
            let hov = t.bg_hover;
            let ring = with_alpha(t.text, 0.3);
            actions = actions.child(
                div()
                    .id("tb-acct")
                    .relative()
                    .child(crate::ui::anchor("acct-top"))
                    .size(px(32.))
                    .ml(px(2.))
                    .mr(px(6.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .occlude()
                    .hover(move |s| s.bg(hov))
                    .when(on, |d| d.shadow(vec![gpui::BoxShadow { color: ring, offset: gpui::point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(2.), inset: false }]))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, e: &gpui::ClickEvent, _, cx| {
                        let p = e.position();
                        this.toggle_acct_menu(f32::from(p.x), f32::from(p.y), true, cx);
                    }))
                    .child(av),
            );
        }

        let maximized = window.is_maximized();
        let tb_btn = |id: &'static str, path: &'static str, close: bool, area: gpui::WindowControlArea, t: &Theme| {
            let (h, tx) = if close { (hex(0xe81123), gpui::white()) } else { (t.bg_hover, t.text) };
            div()
                .id(id)
                .w(px(if close { 52. } else { 46. }))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(if close { t.text } else { t.text_2 })
                .hover(move |s| s.bg(h).text_color(tx))
                .occlude()
                // Windows: real caption buttons (hover, snap layouts).
                .window_control_area(area)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(crate::ui::svg_icon(path, 12.))
        };
        let btns = div()
            .flex()
            .flex_none()
            .h_full()
            .when(float, |d| d.rounded_r(px(13.)).overflow_hidden())
            .child(tb_btn("tb-min", "svg/tb-min", false, gpui::WindowControlArea::Min, &t).on_click(|_, window, _| window.minimize_window()))
            .child(
                tb_btn("tb-max", if maximized { "svg/tb-restore" } else { "svg/tb-max" }, false, gpui::WindowControlArea::Max, &t)
                    .on_click(|_, window, _| window.zoom_window()),
            )
            .child(tb_btn("tb-close", "svg/tb-close", true, gpui::WindowControlArea::Close, &t).on_click(cx.listener(|this, _, window, cx| this.close_window(window, cx))));

        div()
            .id("titlebar")
            .relative()
            .flex_none()
            .h(px(TITLEBAR))
            .w_full()
            .flex()
            .items_center()
            .when(!self.np_layer && !float, |d| d.bg(if glass { t.glass_surface(t.bg_player, false) } else { t.bg_side }).border_b_1().border_color(t.line))
            // html[data-float] .tb-fade: a rounded chip above main.
            .when(float, |d| d.rounded(px(14.)).border_1().border_color(edge).bg(t.glass_surface(t.bg_player, false)).when(glass, |d| d.shadow(vec![ui::shadow(0., 10., 32., rgba8(0, 0, 0, 0.28))])))
            .when(self.np_layer, |d| d.absolute().top_0().left_0().opacity(self.np_titlebar_alpha()))
            // Windows moves the window by hit test (start_window_move is a no-op there).
            .window_control_area(gpui::WindowControlArea::Drag)
            .on_mouse_down(MouseButton::Left, |e, window, _| {
                if e.click_count == 2 {
                    window.zoom_window();
                } else {
                    window.start_window_move();
                }
            })
            // .titlebar.mac: 4px padding, the traffic lights' 78px, an 8px gap.
            .when(mac, |d| d.child(div().flex_none().w(px(4. + 78. + 8.))))
            .child(nav)
            .child(center)
            .child(actions)
            .when(!mac, |d| d.child(btns))
            .into_any_element()
    }

    /// YouTube Music / Spotify switch in the title bar. Picking Spotify
    /// without a Spotify login opens its sign-in.
    fn render_source_switch(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let spotify = self.settings.music_source == "spotify";
        let seg = |id: &'static str, label: &'static str, on: bool, t: &Theme| {
            let hov = t.bg_hover;
            div()
                .id(id)
                .h(px(22.))
                .px(px(10.))
                .rounded(px(11.))
                .flex()
                .items_center()
                .text_size(px(12.))
                .font_weight(fw(if on { 600. } else { 500. }))
                .when(on, |d| d.bg(t.accent).text_color(t.accent_fg))
                .when(!on, |d| d.text_color(t.text_2).cursor_pointer().hover(move |s| s.bg(hov)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(label)
        };
        div()
            .id("tb-source")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.))
            .p(px(2.))
            .mr(px(4.))
            .rounded(px(13.))
            .bg(t.bg_active)
            .occlude()
            .child(seg("tb-src-yt", "YouTube Music", !spotify, t).on_click(cx.listener(|this, _, _, cx| this.set_source("youtube", cx))))
            .child(seg("tb-src-sp", "Spotify", spotify, t).on_click(cx.listener(|this, _, _, cx| this.set_source("spotify", cx))))
            .into_any_element()
    }

    pub fn set_source(&mut self, source: &str, cx: &mut Context<Self>) {
        if self.settings.music_source == source {
            return;
        }
        let spotify = source == "spotify";
        self.settings.music_source = source.to_string();
        // Sign-in follows the saved source, so it waits for the save.
        let s = self.settings.clone();
        self.call::<serde_json::Value>("set_settings", serde_json::json!({ "settings": s }), cx, move |this, _, cx| {
            if spotify && !tarn_lib::spotify::signed_in() {
                this.open_login(cx);
            }
        });
        cx.notify();
    }

    pub fn close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.send("save_session_now", serde_json::json!({}), cx);
        self.close_main(window, cx);
    }

    pub fn toggle_acct_menu(&mut self, x: f32, y: f32, top: bool, cx: &mut Context<Self>) {
        self.acct_menu = if self.acct_menu.is_some() { None } else { Some((x, y, top)) };
        self.am_focus = true;
        cx.notify();
    }

    // ---- sidebar -----------------------------------------------------------------------

    fn nav_item(&self, id: &'static str, ic: &'static str, label: &str, on: bool, compact: bool, t: &Theme) -> gpui::Stateful<gpui::Div> {
        let (h, tx) = (t.bg_hover, t.text);
        let hgt = if compact { 34. } else { 38. };
        div()
            .id(id)
            .flex()
            .items_center()
            .gap(px(12.))
            .h(px(hgt))
            .px(px(10.))
            .w_full()
            .rounded(px(9.))
            .text_size(px(13.5))
            .line_height(px(18.))
            .font_weight(fw(550.))
            .cursor_pointer()
            .when(on, |d| d.bg(t.accent_dim).text_color(t.accent))
            .when(!on, |d| d.text_color(t.text_2).hover(move |s| s.bg(h).text_color(tx)))
            .child(div().w(px(22.)).flex_none().flex().items_center().justify_center().child(icon(ic, 20.)))
            .child(SharedString::from(tr(label)))
    }

    fn render_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = ui::theme(cx);
        let float = self.float_on(cx);
        let vh = f32::from(window.viewport_size().height);
        let compact = vh <= 740.;
        let v = self.view.clone();
        let explore_on = matches!(v, View::Explore | View::Charts | View::NewReleases | View::Genre { .. });
        let brand = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .when(compact, |d| d.pt(px(10.)).pb(px(6.)).px(px(14.)))
            .when(!compact, |d| d.pt(px(14.)).pb(px(10.)).px(px(16.)))
            .child(gpui::img("logo.png").size(px(if compact { 30. } else { 36. })).flex_none())
            .child(
                div()
                    .text_size(px(if compact { 18. } else { 20. }))
                    .line_height(px(if compact { 22. } else { 24. }))
                    .font_weight(fw(700.))
                    .text_color(t.text)
                    .child("Tarn"),
            );
        let dl_busy = self.dl_busy();
        let accent = t.accent;
        let nav = div()
            .flex()
            .flex_col()
            .flex_none()
            .pt(px(2.))
            .px(px(10.))
            .pb(px(6.))
            .gap(px(1.))
            .child(
                self.nav_item("nav-home", "Home01Icon", "Home", self.nav_on("home"), compact, &t)
                    .on_click(cx.listener(|this, _, _, cx| this.go_home(cx))),
            )
            .child(
                self.nav_item("nav-explore", "Compass01Icon", "Explore", explore_on, compact, &t)
                    .on_click(cx.listener(|this, _, _, cx| this.go(View::Explore, cx))),
            )
            .child(
                self.nav_item("nav-lib", "LibraryIcon", "Library", self.nav_on("library") || self.nav_on("history"), compact, &t)
                    .on_click(cx.listener(|this, _, _, cx| this.go(View::Library, cx))),
            )
            .child(
                self.nav_item("nav-smart", "SlidersHorizontalIcon", "Smart playlists", self.nav_on("smart"), compact, &t)
                    .on_click(cx.listener(|this, _, _, cx| this.go(View::Smart, cx))),
            )
            .child(
                self.nav_item("nav-dl", "Download04Icon", "Downloads", self.nav_on("downloads"), compact, &t)
                    .on_click(cx.listener(|this, _, _, cx| this.go(View::Downloads, cx)))
                    .when(dl_busy, |d| {
                        d.child(div().ml_auto().size(px(7.)).rounded_full().bg(accent).with_animation(
                            "dl-dot",
                            gpui::Animation::new(std::time::Duration::from_millis(1400)).repeat(),
                            |s, p| s.opacity(0.45 + 0.55 * (1. - (p * 2. - 1.).abs())),
                        ))
                    }),
            )
            .child(
                self.nav_item("nav-local", "FolderMusicIcon", "Local files", self.nav_on("local"), compact, &t)
                    .on_click(cx.listener(|this, _, _, cx| this.go(View::Local, cx))),
            );

        let mut scroll = div().flex().flex_col().flex_1().min_h_0().overflow_hidden().pt(px(6.)).pr(px(6.)).pb(px(8.)).pl(px(10.));
        let label_w = crate::ui::spaced(tr("Playlists").to_uppercase(), 10., 14., 650., t.text_3, 0.08, cx);
        let label = move || div().flex_none().pr(px(4.)).child(div().px(px(10.)).pt(px(10.)).pb(px(6.)).child(label_w));
        let lib_pls = self.library.as_ref().map(|l| l.playlists.len()).unwrap_or(0);
        if self.auth.signed_in && !self.off.offline && lib_pls == 0 && self.lib_loading && !self.lib_partial {
            let mut list = div().flex().flex_col();
            for (i, w) in [0.70, 0.55, 0.80, 0.62, 0.48, 0.74, 0.58].iter().enumerate() {
                list = list.child(
                    div()
                        .id(("side-sk", i))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .px(px(8.))
                        .py(px(4.))
                        .min_h(px(44.))
                        .child(ui::shimmer(6., t.is_light()).size(px(32.)).flex_none())
                        .child(div().flex_1().child(div().w(gpui::relative(*w)).h(px(12.)).child(ui::shimmer(6., t.is_light()).size_full()))),
                );
            }
            scroll = scroll.child(label()).child(list);
        } else {
            let pls = self.side_playlists();
            if self.auth.signed_in && (!pls.is_empty() || !self.side_q.is_empty() || (!self.off.offline && lib_pls > 0)) {
                let mut head = div().flex().flex_col().child(label());
                if lib_pls > 7 {
                    if let Some(f) = self.side_filter.clone() {
                        head = head.child(f);
                    }
                }
                let mut list = div()
                    .id("side-pls")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .pr(px(2.))
                    .overflow_y_scroll()
                    .track_scroll(&self.side_scroll);
                let cur_pl = match &self.view {
                    View::Playlist { playlist_id } => Some(playlist_id.clone()),
                    _ => None,
                };
                for (i, p) in pls.iter().enumerate() {
                    let id = p.id.clone();
                    let (h, tx) = (t.bg_hover, t.text);
                    let _ = &cur_pl;
                    let p2 = p.clone();
                    let delay = (i.min(12) as u64) * 28;
                    list = list.child(
                        div()
                            .id(SharedString::from(format!("side-pl-{}", p.id)))
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(10.))
                            .min_h(px(if compact { 36. } else { 40. }))
                            .px(px(8.))
                            .py(px(4.))
                            .rounded(px(9.))
                            .w_full()
                            .text_color(t.text_2)
                            .text_size(px(13.))
                            .line_height(px(18.))
                            .font_weight(fw(500.))
                            .cursor_pointer()
                            .hover(move |s| s.bg(h).text_color(tx))
                            .on_click(cx.listener(move |this, _, _, cx| this.go(View::Playlist { playlist_id: id.clone() }, cx)))
                            .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                                this.ctx_coll(
                                    e.position,
                                    crate::app::CollTarget {
                                        kind: "playlist".into(),
                                        id: p2.id.clone(),
                                        title: p2.name.clone(),
                                        cover: p2.cover.clone(),
                                        subtitle: None,
                                    },
                                    cx,
                                )
                            }))
                            .child(ui::playlist_cover(&p.id, &p.name, p.cover.as_deref(), &p.covers, 32., 6., cx))
                            .child(one_line(div().flex_1()).child(SharedString::from(p.name.clone())))
                            .with_animation(
                                SharedString::from(format!("pl-in-{}", p.id)),
                                gpui::Animation::new(std::time::Duration::from_millis(320 + delay)),
                                move |s, d| {
                                    let total = 320. + delay as f32;
                                    let k = ((d * total - delay as f32) / 320.).clamp(0., 1.);
                                    let e = 1. - (1f32 - k).powi(3);
                                    s.opacity(e).mt(px(4. * (1. - e))).mb(px(-4. * (1. - e)))
                                },
                            ),
                    );
                }
                scroll = scroll.child(head).child(list);
            }
        }

        let mut side = div()
            .id("sidebar")
            .flex()
            .flex_col()
            .flex_none()
            .w(px(SIDE))
            .h_full()
            .min_h_0()
            .overflow_hidden()
            .bg(t.glass_surface(t.bg_side, false))
            .when(!float, |d| d.border_r_1().border_color(t.line))
            .when(float, |d| d.border_1().rounded(px(16.)).border_color(if t.glass > 0 { t.glass_edge() } else { t.line }))
            .when(float && t.glass > 0, |d| d.shadow(vec![ui::shadow(0., 10., 32., rgba8(0, 0, 0, 0.28))]))
            .child(brand)
            .child(nav)
            .child(scroll);

        if !store::acct_top() {
            side = side.child(self.render_side_foot(&t, cx));
        }
        side.into_any_element()
    }

    fn render_side_foot(&mut self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let on = self.acct_menu.is_some();
        let (h, a) = (t.bg_hover, t.bg_active);
        let av_box = |c: AnyElement| c;
        let content: AnyElement = if self.auth.signed_in {
            let acc = self.auth.account.clone();
            let av = match acc.as_ref().and_then(|a| a.photo.clone()) {
                Some(p) => av_box(cover(CoverOpts { src: Some(&p), w: 32., h: 32., radius: 16., round: true, video_id: None }, cx)),
                None => div()
                    .size(px(32.))
                    .rounded_full()
                    .bg(t.bg_elev)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(t.text_2)
                    .child(icon("UserCircle02Icon", 20.))
                    .into_any_element(),
            };
            let name = acc.as_ref().map(|a| a.name.clone()).unwrap_or_else(|| tr("Signed in"));
            let handle = acc.as_ref().and_then(|a| a.handle.clone());
            let mut nm = one_line(txt(13., 16., 600., t.text).flex().items_center()).child(SharedString::from(name));
            if self.auth.mock {
                nm = nm.child(badge(&tr("Preview"), t));
            }
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .min_w_0()
                .child(av)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(nm)
                        .when_some(handle, |d, hd| d.child(txt(11., 14., 400., t.text_3).child(SharedString::from(hd)))),
                )
                .into_any_element()
        } else {
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(
                    div()
                        .size(px(32.))
                        .rounded_full()
                        .bg(t.bg_elev)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(t.text_2)
                        .child(icon("Login03Icon", 20.)),
                )
                .child(txt(13., 16., 600., t.text).child(SharedString::from(tr("Sign in"))))
                .into_any_element()
        };
        let set_on = self.nav_on("settings");
        let (sh, stx) = (t.bg_hover, t.text);
        div()
            .flex()
            .flex_col()
            .flex_none()
            .border_t_1()
            .border_color(t.line)
            .pt(px(8.))
            .px(px(10.))
            .pb(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .min_w_0()
                    .child(
                        div()
                            .id("acct")
                            .relative()
                            .child(crate::ui::anchor("acct-side"))
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .min_h(px(44.))
                            .px(px(8.))
                            .py(px(4.))
                            .rounded(px(10.))
                            .cursor_pointer()
                            .when(on, |d| d.bg(a))
                            .hover(move |s| s.bg(if on { a } else { h }))
                            .on_click(cx.listener(|this, e: &gpui::ClickEvent, _, cx| {
                                let p = e.position();
                                this.toggle_acct_menu(f32::from(p.x), f32::from(p.y), false, cx);
                            }))
                            .child(content),
                    )
                    .child(
                        div()
                            .id("acct-set")
                            .flex_none()
                            .size(px(36.))
                            .rounded(px(9.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .when(set_on, |d| d.text_color(t.text).bg(a))
                            .when(!set_on, |d| d.text_color(t.text_3).hover(move |s| s.bg(sh).text_color(stx)))
                            .on_click(cx.listener(|this, _, _, cx| this.go(View::Settings, cx)))
                            .child(icon("Settings02Icon", 18.)),
                    ),
            )
            .into_any_element()
    }

    // ---- main --------------------------------------------------------------------------

    fn render_main(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let page = self.render_page(window, cx);
        let scroll = div()
            .id("main")
            .size_full()
            .overflow_y_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&self.main_scroll)
            .child(page);
        let t = ui::theme(cx);
        let float = self.float_on(cx);
        let main = div()
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .when(float, |d| d.rounded(px(16.)).border_1().border_color(if t.glass > 0 { t.glass_edge() } else { t.line }).bg(t.glass_surface(t.bg, true)).overflow_hidden())
            .when(float && t.glass > 0, |d| d.shadow(vec![ui::shadow(0., 10., 32., rgba8(0, 0, 0, 0.28))]))
            .when(!float && t.glass > 0, |d| d.bg(t.glass_surface(t.bg, true)))
            .id("main-wrap")
            .on_hover(cx.listener(|this, on: &bool, _, cx| {
                this.main_hover = *on;
                cx.notify();
            }))
            .child(scroll)
            .child(crate::scrollbar::Scrollbar::new("main-sb", self.main_scroll.clone()).reveal(self.main_hover).render(&ui::theme(cx)));
        self.with_side_panel(main, window, cx)
    }

    pub fn render_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = ui::theme(cx);
        let np = self.np_layer;
        let opaque = self.np_opaque();
        let titlebar = (!np || self.np_titlebar_alpha() > 0.001).then(|| self.render_titlebar(window, cx));
        let side = (!np).then(|| self.render_sidebar(window, cx));
        let main = (!opaque).then(|| self.render_main(window, cx));
        let player = (!np).then(|| self.render_player(window, cx));
        let np_el = np.then(|| self.render_np_view(window, cx));
        let (mut tb_top, tb_over) = if np { (None, titlebar) } else { (titlebar, None) };
        let float = self.float_on(cx);
        // theme.ts applyTransparency: the native window effect follows glass.
        let want = t.glass > 0;
        if self.win_glass != Some(want) {
            self.win_glass = Some(want);
            window.set_background_appearance(if !want {
                gpui::WindowBackgroundAppearance::Opaque
            } else if cfg!(target_os = "windows") {
                gpui::WindowBackgroundAppearance::MicaBackdrop
            } else {
                gpui::WindowBackgroundAppearance::Blurred
            });
        }
        let focus: FocusHandle = self.focus.clone();
        // A blurred field leaves nothing focused; the window's keys still
        // belong to the app (document.body in the webview).
        if window.focused(cx).is_none() {
            window.focus(&focus, cx);
        }
        div()
            .id("app")
            .key_context("Tarn")
            .track_focus(&focus)
            .capture_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, _, cx| {
                if this.wrapped_key(e, cx) {
                    cx.stop_propagation();
                }
            }))
            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, window, cx| this.app_key(e, window, cx)))
            // mouse back / forward buttons
            .on_mouse_up(gpui::MouseButton::Navigate(gpui::NavigationDirection::Back), cx.listener(|this, _, _, cx| this.go_back(cx)))
            .on_mouse_up(gpui::MouseButton::Navigate(gpui::NavigationDirection::Forward), cx.listener(|this, _, _, cx| this.go_fwd(cx)))
            .relative()
            .when_some(self.party_shake(cx), |d, (x, y)| d.left(px(x)).top(px(y)))
            .size_full()
            .flex()
            .flex_col()
            .bg(if t.glass > 0 && !np {
                gpui::transparent_black()
            } else if float {
                crate::theme::mix(t.bg, hex(0x808080), 0.88)
            } else {
                t.bg
            })
            .when(float, |d| d.p(px(FLOAT_PAD)))
            .text_color(t.text)
            .font_family(ui::FONT).font_features(ui::features())
            .text_size(px(14.))
            .line_height(px(20.))
            .when(np, |d| d.child(div().flex_none().h(px(TITLEBAR))))
            .when(!float, |d| d.children(tb_top.take()))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .when(float, |d| d.gap(px(FLOAT_PAD)))
                    .children(side)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .when(float, |d| d.gap(px(FLOAT_PAD)))
                            .children(tb_top)
                            .children(main)
                            .children(player),
                    ),
            )
            .children(np_el)
            .children(tb_over)
            .children(self.render_overlays(window, cx))
            .children(crate::desktop::resize_handles(window))
            .children(crate::splash::overlay(self.splash, &t))
            .into_any_element()
    }
}

/// `html[data-float='1'] .app` padding and gap.
pub const FLOAT_PAD: f32 = 10.;

impl Tarn {
    /// Floating UI is on and the shell shows (the fullscreen player drops it).
    pub fn float_on(&self, cx: &gpui::App) -> bool {
        ui::theme(cx).floating && !self.np_layer
    }

    /// Width of the column right of the sidebar (player, title chip).
    pub fn player_w(&self, window: &Window, cx: &gpui::App) -> f32 {
        let vw = f32::from(window.viewport_size().width);
        if self.float_on(cx) {
            vw - SIDE - FLOAT_PAD * 3.
        } else {
            vw - SIDE
        }
    }
}

pub fn badge(text: &str, t: &Theme) -> gpui::Div {
    div()
        .ml(px(6.))
        .px(px(5.))
        .py(px(1.))
        .rounded(px(4.))
        .bg(t.accent_dim)
        .text_color(t.accent)
        .text_size(px(10.))
        .line_height(px(14.))
        .font_weight(fw(650.))
        .child(SharedString::from(text.to_uppercase()))
}

impl gpui::Render for Tarn {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::ui::overlays_frame_start(window);
        self.render_frame(window, cx)
    }
}
