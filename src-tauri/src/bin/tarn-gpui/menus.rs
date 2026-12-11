//! Context menus, account menu, toasts (ContextMenu.svelte, AccountMenu.svelte, Toast.svelte).

use std::rc::Rc;

use gpui::{deferred, div, prelude::*, px, AnyElement, Context, MouseButton, Pixels, Point, SharedString, Window};
use tarn_lib::models::ShelfItem;

use crate::actions::item_to_track;
use crate::app::{CollMenu, CollTarget, CtxTarget, Tarn};

impl Tarn {
    pub fn context_item(&mut self, pos: Point<Pixels>, item: ShelfItem, cx: &mut Context<Self>) {
        let (x, y) = (f32::from(pos.x), f32::from(pos.y));
        if matches!(item.kind.as_str(), "playlist" | "album" | "artist") {
            let id = if item.kind == "artist" && item.id.is_empty() { item.browse_id.clone().unwrap_or_default() } else { item.id.clone() };
            self.ctx_coll(pos, CollTarget { kind: item.kind.clone(), id, title: item.title.clone(), cover: item.cover.clone(), subtitle: item.subtitle.clone() }, cx);
            return;
        }
        let track = (item.kind == "track" || item.kind == "video").then(|| item_to_track(&item));
        self.ctx = Some(CtxTarget {
            x,
            y,
            track,
            album_id: item.album_id.clone(),
            artist_id: item.artist_ids.first().cloned(),
            playlist_id: None,
            item: Some(item),
            pl_index: None,
            queue_index: None,
        });
        cx.notify();
    }

    pub fn context_track(&mut self, pos: Point<Pixels>, t: tarn_lib::models::Track, cx: &mut Context<Self>) {
        self.ctx = Some(CtxTarget {
            x: f32::from(pos.x),
            y: f32::from(pos.y),
            album_id: t.album_id.clone(),
            artist_id: t.artist_ids.first().cloned(),
            track: Some(t),
            item: None,
            playlist_id: None,
            pl_index: None,
            queue_index: None,
        });
        cx.notify();
    }

    pub fn ctx_coll(&mut self, pos: Point<Pixels>, target: CollTarget, cx: &mut Context<Self>) {
        self.coll_menu = Some(CollMenu { x: f32::from(pos.x), y: f32::from(pos.y), target });
        cx.notify();
    }

    pub fn render_overlays(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = vec![];
        if let Some(p) = self.render_popovers(window, cx) {
            out.push(p);
        }
        if let Some(m) = self.render_menu(window, cx) {
            out.push(m);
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
            .absolute()
            .left(px(left))
            .top(px(top))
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
        Some(deferred(div().absolute().inset_0().child(list)).with_priority(50).into_any_element())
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
