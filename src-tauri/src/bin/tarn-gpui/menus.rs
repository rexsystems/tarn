//! Context menus, account menu, toasts (ContextMenu.svelte, AccountMenu.svelte, Toast.svelte).

use std::rc::Rc;

use gpui::{deferred, div, prelude::*, px, AnyElement, Context, MouseButton, Pixels, Point, SharedString, Window};
use tarn_lib::models::ShelfItem;

use crate::actions::item_to_track;
use crate::app::{CollTarget, CtxTarget, Tarn};

impl Tarn {
    pub fn context_item(&mut self, pos: Point<Pixels>, item: ShelfItem, cx: &mut Context<Self>) {
        let (x, y) = (f32::from(pos.x), f32::from(pos.y));
        if matches!(item.kind.as_str(), "playlist" | "album" | "artist") {
            let id = if item.kind == "artist" && item.id.is_empty() { item.browse_id.clone().unwrap_or_default() } else { item.id.clone() };
            self.ctx_coll(pos, CollTarget { kind: item.kind.clone(), id, title: item.title.clone(), cover: item.cover.clone(), subtitle: item.subtitle.clone() }, cx);
            return;
        }
        let track = (item.kind == "track" || item.kind == "video").then(|| item_to_track(&item));
        self.open_ctx(CtxTarget {
            x,
            y,
            track,
            album_id: item.album_id.clone(),
            artist_id: item.artist_ids.first().cloned(),
            item: Some(item),
        }, cx);
    }

    pub fn context_track(&mut self, pos: Point<Pixels>, t: tarn_lib::models::Track, cx: &mut Context<Self>) {
        self.open_ctx(CtxTarget {
            x: f32::from(pos.x),
            y: f32::from(pos.y),
            album_id: t.album_id.clone(),
            artist_id: t.artist_ids.first().cloned(),
            track: Some(t),
            item: None,
        }, cx);
    }

    pub fn ctx_coll(&mut self, pos: Point<Pixels>, target: CollTarget, cx: &mut Context<Self>) {
        let entries = self.coll_entries(&target);
        self.open_menu(f32::from(pos.x), f32::from(pos.y), entries, cx);
    }

    pub fn render_overlays(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        self.palette_focus(window, cx);
        let mut out = vec![];
        out.extend(self.render_votes(window, cx));
        out.extend(self.render_quiz(window, cx));
        out.extend(self.render_volpop(window, cx));
        out.extend(self.render_sing(window, cx));
        out.extend(self.render_sang(cx));
        if let Some(p) = self.render_popovers(window, cx) {
            out.push(p);
        }
        if let Some(p) = self.render_llook(window, cx) {
            out.push(p);
        }
        if let Some(d) = self.render_set_dd(window, cx) {
            out.push(d);
        }
        if let Some(d) = self.render_set_picker(window, cx) {
            out.push(d);
        }
        if let Some(t) = self.render_toasts(window, cx) {
            out.push(t);
        }
        if let Some(d) = self.render_dialog(window, cx) {
            out.push(d);
        }
        if let Some(p) = self.render_palette(window, cx) {
            out.push(p);
        }
        if let Some(d) = self.render_update(window, cx) {
            out.push(d);
        }
        if let Some(m) = self.render_menu(window, cx) {
            out.push(m);
        }
        if let Some(m) = self.render_acct_menu(window, cx) {
            out.push(m);
        }
        if let Some(m) = self.render_wrapped(window, cx) {
            out.push(m);
        }
        out.extend(self.render_share(window, cx));
        if let Some(p) = self.render_party(window, cx) {
            out.push(p);
        }
        out
    }

    /// Open the shared `<ContextMenu>` at a window point.
    pub fn open_menu(&mut self, x: f32, y: f32, entries: Vec<MenuEntry>, cx: &mut Context<Self>) {
        self.menu = Some(Menu { x, y, entries, open: None });
        self.menu_kind = None;
        cx.notify();
    }

    pub fn close_menu(&mut self, cx: &mut Context<Self>) {
        self.menu_kind = None;
        if self.menu.take().is_some() {
            cx.notify();
        }
    }

    fn render_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let m = self.menu.as_ref()?;
        let t = crate::ui::theme(cx);
        let light = t.mode == crate::theme::Mode::Light;
        // Height estimate for keeping it on screen (ContextMenu.svelte clamps the
        // same way with its measured size).
        let mut h = 14.;
        for (i, e) in m.entries.iter().enumerate() {
            h += match e {
                MenuEntry::Sep => 9.,
                MenuEntry::Item(it) => {
                    let mut v = 40.;
                    if m.open == Some(i) {
                        let n: f32 = it.children.iter().map(|c| if matches!(c, MenuEntry::Sep) { 9. } else { 34. }).sum();
                        v += n.min(220.) + 6.;
                    }
                    v
                }
            };
        }
        let vp = window.viewport_size();
        let (vw, vh) = (f32::from(vp.width), f32::from(vp.height));
        let w = 240.;
        let left = (m.x.min(vw - w - 8.)).max(8.);
        let top = (m.y.min(vh - h - 8.)).max(8.);
        let mut list = div()
            .id("ctx")
            .min_w(px(228.))
            .max_h(px(vh - 16.))
            .overflow_y_scroll()
            .p(px(6.))
            .rounded(px(12.))
            .border_1()
            .border_color(t.line_2)
            .bg(if light { gpui::white() } else { crate::theme::hex(0x1c1b19) })
            .shadow(vec![crate::ui::shadow(0., 12., 40., t.shadow_color())])
            .font_family(crate::ui::FONT).font_features(crate::ui::features())
            .flex()
            .flex_col()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_menu(cx)));
        let open = m.open;
        for (i, e) in m.entries.iter().enumerate() {
            match e {
                MenuEntry::Sep => {
                    list = list.child(div().h(px(1.)).mx(px(8.)).my(px(4.)).bg(t.line));
                }
                MenuEntry::Item(it) => {
                    let has_kids = !it.children.is_empty();
                    let row = menu_row(("ctx-row", i), it, &t, false);
                    let row = if has_kids {
                        row.child(
                            div()
                                .flex()
                                .text_color(t.text_2)
                                .child(crate::ui::icon("ArrowRight01Icon", 14.).rotate(if open == Some(i) { 0.25 } else { 0. })),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(m) = this.menu.as_mut() {
                                m.open = if m.open == Some(i) { None } else { Some(i) };
                            }
                            cx.notify();
                        }))
                    } else {
                        let act = it.action.clone();
                        let dis = it.disabled;
                        row.on_click(cx.listener(move |this, _, window, cx| {
                            if dis {
                                return;
                            }
                            this.close_menu(cx);
                            if let Some(a) = act.clone() {
                                a(this, window, cx);
                            }
                        }))
                    };
                    list = list.child(row);
                    if has_kids && open == Some(i) {
                        let mut sub = div()
                            .id(("ctx-sub", i))
                            .flex()
                            .flex_col()
                            .max_h(px(220.))
                            .overflow_y_scroll()
                            .mt(px(2.))
                            .mb(px(4.))
                            .ml(px(10.))
                            .pl(px(8.))
                            .border_l_1()
                            .border_color(t.line);
                        for (j, c) in it.children.iter().enumerate() {
                            match c {
                                MenuEntry::Sep => sub = sub.child(div().h(px(1.)).mx(px(8.)).my(px(4.)).bg(t.line)),
                                MenuEntry::Item(ci) => {
                                    let act = ci.action.clone();
                                    let dis = ci.disabled;
                                    sub = sub.child(menu_row(("ctx-sub-row", i * 1000 + j), ci, &t, true).on_click(cx.listener(
                                        move |this, _, window, cx| {
                                            if dis {
                                                return;
                                            }
                                            this.close_menu(cx);
                                            if let Some(a) = act.clone() {
                                                a(this, window, cx);
                                            }
                                        },
                                    )));
                                }
                            }
                        }
                        list = list.child(sub);
                    }
                }
            }
        }
        let panel = div()
            .absolute()
            .left(px(left))
            .top(px(top))
            .child(list)
            .child(crate::ui::overlay_mark("ctx-menu"));
        Some(deferred(div().absolute().inset_0().child(panel)).with_priority(50).into_any_element())
    }
}

pub type MenuAction = Rc<dyn Fn(&mut Tarn, &mut Window, &mut Context<Tarn>)>;

pub struct MenuItem {
    pub label: SharedString,
    pub icon: Option<&'static str>,
    pub action: Option<MenuAction>,
    pub children: Vec<MenuEntry>,
    pub danger: bool,
    pub disabled: bool,
}

pub enum MenuEntry {
    Sep,
    Item(MenuItem),
}

impl MenuEntry {
    pub fn new(label: impl Into<SharedString>, f: impl Fn(&mut Tarn, &mut Window, &mut Context<Tarn>) + 'static) -> Self {
        MenuEntry::Item(MenuItem {
            label: label.into(),
            icon: None,
            action: Some(Rc::new(f)),
            children: vec![],
            danger: false,
            disabled: false,
        })
    }
    pub fn parent(label: impl Into<SharedString>, icon: &'static str, children: Vec<MenuEntry>) -> Self {
        MenuEntry::Item(MenuItem { label: label.into(), icon: Some(icon), action: None, children, danger: false, disabled: false })
    }
    pub fn icon(mut self, i: &'static str) -> Self {
        if let MenuEntry::Item(it) = &mut self {
            it.icon = Some(i);
        }
        self
    }
    pub fn danger(mut self) -> Self {
        if let MenuEntry::Item(it) = &mut self {
            it.danger = true;
        }
        self
    }
    pub fn disabled(mut self, d: bool) -> Self {
        if let MenuEntry::Item(it) = &mut self {
            it.disabled = d;
        }
        self
    }
}

pub struct Menu {
    pub x: f32,
    pub y: f32,
    pub entries: Vec<MenuEntry>,
    pub open: Option<usize>,
}

fn menu_row(id: impl Into<gpui::ElementId>, it: &MenuItem, t: &crate::theme::Theme, sub: bool) -> gpui::Stateful<gpui::Div> {
    let hov = t.bg_hover;
    let mut row = div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(12.))
        .w_full()
        .min_h(px(if sub { 34. } else { 40. }))
        .pl(px(10.))
        .pr(px(10.))
        .rounded(px(8.))
        .text_size(px(14.))
        .line_height(px(20.))
        .font_weight(crate::ui::fw(500.))
        .text_color(if it.danger { crate::theme::hex(0xff7a6b) } else { t.text })
        .cursor_pointer()
        .hover(move |s| s.bg(hov));
    if it.disabled {
        row = row.opacity(0.4).cursor_default();
    }
    if !sub {
        let mut ic = div().size(px(18.)).flex_none().flex().text_color(t.text_2);
        if let Some(i) = it.icon {
            ic = ic.child(crate::ui::icon(i, 18.));
        }
        row = row.child(ic);
    }
    row.child(
        div()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .child(it.label.clone()),
    )
}

// ---- AccountMenu.svelte ---------------------------------------------------------------

impl Tarn {
    fn acct_pick(&mut self, id: &'static str, cx: &mut Context<Self>) {
        self.acct_menu = None;
        match id {
            "stats" => self.go(crate::app::View::Stats, cx),
            "history" => self.go(crate::app::View::History, cx),
            "downloads" => self.go(crate::app::View::Downloads, cx),
            "settings" => self.go(crate::app::View::Settings, cx),
            "party" => self.open_votes(cx),
            "quiz" => self.open_quiz(cx),
            "library" => self.go(crate::app::View::Library, cx),
            "liked" => self.go(crate::app::View::Playlist { playlist_id: "LM".into() }, cx),
            "signin" => self.open_login(cx),
            "signout" => self.sign_out_now(cx),
            _ => {}
        }
        cx.notify();
    }

    fn render_acct_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (_, _, top) = self.acct_menu?;
        let t = crate::ui::theme(cx);
        let vp = window.viewport_size();
        let (vw, vh) = (f32::from(vp.width), f32::from(vp.height));
        const W: f32 = 280.;
        let key = if top { "acct-top" } else { "acct-side" };
        let (al, at, ar, ab) = crate::ui::anchor_rect(key).unwrap_or((vw - 40., 4., vw - 8., 36.));
        let down = at < vh / 2.;
        let left = if down { (ar - W).min(vw - W - 8.).max(8.) } else { al.min(vw - W - 8.).max(8.) };
        let signed = self.auth.signed_in;
        let acct = self.auth.account.clone();
        let photo = acct.as_ref().and_then(|a| a.photo.clone()).filter(|_| signed);
        let av: AnyElement = match photo {
            Some(p) => crate::ui::cover(crate::ui::CoverOpts { src: Some(&p), w: 44., h: 44., radius: 22., round: true, video_id: None }, cx),
            None => div()
                .flex_none()
                .size(px(44.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(t.bg_active)
                .text_color(t.text_2)
                .child(crate::ui::icon("UserCircle02Icon", 26.))
                .into_any_element(),
        };
        let name = if signed { acct.as_ref().map(|a| a.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| crate::i18n::tr("Signed in")) } else { crate::i18n::tr("Not signed in") };
        let handle = if signed { acct.as_ref().and_then(|a| a.handle.clone()).filter(|h| !h.is_empty()) } else { Some(crate::i18n::tr("Sign in to sync your likes and playlists")) };
        let mut id_col = div().min_w_0().flex().flex_col().child(crate::ui::one_line(crate::ui::txt(15., 20., 650., t.text)).child(name));
        if let Some(h) = handle {
            id_col = id_col.child(crate::ui::one_line(crate::ui::txt(12., 16., 400., t.text_3)).child(h));
        }
        let head = div().flex().items_center().gap(px(12.)).pt(px(10.)).px(px(10.)).pb(px(12.)).child(av).child(id_col);
        let sep = || div().h(px(1.)).mx(px(6.)).my(px(4.)).bg(t.line);
        let act = t.bg_active;
        let focus_first = self.am_focus && signed;
        let first_id = if signed { "stats" } else { "signin" };
        let item = |id: &'static str, ic: &'static str, label: &str, cx: &mut Context<Self>| {
            div()
                .when(focus_first && id == first_id, |d| d.bg(act))
                .id(SharedString::from(format!("am-{id}")))
                .on_hover(cx.listener(|this, h: &bool, _, cx| {
                    if *h && this.am_focus {
                        this.am_focus = false;
                        cx.notify();
                    }
                }))
                .flex()
                .items_center()
                .gap(px(14.))
                .w_full()
                .min_h(px(38.))
                .px(px(12.))
                .rounded(px(8.))
                .cursor_pointer()
                .hover(move |s| s.bg(act))
                .child(div().flex_none().text_color(t.text_2).child(crate::ui::icon(ic, 19.)))
                .child(crate::ui::txt(13., 20., 500., t.text).child(crate::i18n::tr(label)))
                .on_click(cx.listener(move |this, _, _, cx| this.acct_pick(id, cx)))
        };
        let spotify = self.on_spotify();
        let mut m = div().flex().flex_col().child(head);
        if !signed {
            let (bg, fg) = (t.text, t.bg);
            let hov = crate::theme::mix(t.text, t.bg, 0.88);
            m = m.child(
                div()
                    .id("am-signin")
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(14.))
                    .min_h(px(38.))
                    .px(px(12.))
                    .mt(px(2.))
                    .mb(px(4.))
                    .rounded_full()
                    .bg(bg)
                    .text_color(fg)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hov))
                    .child(crate::ui::icon("Login03Icon", 19.))
                    .child(crate::ui::txt(13., 20., 600., fg).child(crate::i18n::tr("Sign in with Google")))
                    .on_click(cx.listener(|this, _, _, cx| this.acct_pick("signin", cx))),
            );
        }
        m = m.child(sep()).child(item("stats", "ChartColumnIcon", "Your stats", cx)).child(item("history", "HistoryIcon", "History", cx));
        if signed {
            m = m.child(item("liked", "FavouriteIcon", if spotify { "Liked Songs" } else { "Liked Music" }, cx)).child(item("library", "LibraryIcon", "Library", cx));
        }
        m = m.child(item("downloads", "Download04Icon", "Downloads", cx));
        m = m.child(sep()).child(item("party", "PartyPopperIcon", "Party", cx)).child(item("quiz", "GameController02Icon", "Guess the song", cx));
        m = m.child(sep()).child(item("settings", "Settings02Icon", "Settings", cx));
        if signed {
            m = m.child(item("signout", "Logout03Icon", "Sign out", cx));
        }
        let border = if t.mode == crate::theme::Mode::Light { crate::theme::black_a(0.1) } else { gpui::Hsla { h: 0., s: 0., l: 1., a: 0.08 } };
        let mut pop = div()
            .id("am")
            .absolute()
            .left(px(left))
            .w(px(W))
            .p(px(6.))
            .rounded(px(14.))
            .bg(if t.glass > 0 { crate::theme::mix(t.bg_elev, gpui::transparent_black(), 0.9) } else { crate::theme::mix(t.bg_elev, gpui::black(), 0.97) })
            .border_1()
            .border_color(border)
            .shadow(vec![crate::ui::shadow(0., 10., 28., crate::theme::black_a(0.42)), crate::ui::shadow(0., 28., 64., crate::theme::black_a(0.36))])
            .font_family(crate::ui::FONT)
            .font_features(crate::ui::features())
            .text_color(t.text)
            .occlude()
            .child(crate::ui::overlay_mark("acct-menu"))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.acct_menu = None;
                cx.notify();
            }))
            .child(m);
        pop = if down { pop.top(px(ab + 8.)) } else { pop.bottom(px((vh - at + 8.).max(8.))) };
        use gpui::AnimationExt as _;
        let dy = if down { -6. } else { 6. };
        let pop = pop.with_animation("am-in", gpui::Animation::new(std::time::Duration::from_millis(150)), move |d, p| d.opacity(p).mt(px(dy * (1. - p))));
        Some(deferred(div().absolute().inset_0().child(pop)).with_priority(45).into_any_element())
    }
}
