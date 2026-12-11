//! Small stateful widgets shared by several screens: `FilterBar.svelte`,
//! `Toggle.svelte`, `Checkbox.svelte`.

use gpui::{div, prelude::*, px, Context, Entity, EventEmitter, MouseButton, SharedString, Window};

use crate::i18n::tr;
use crate::input::{InputEvent, TextInput};
use crate::theme::rgba8;
use crate::ui::{self, icon, theme};

pub enum FilterEvent {
    Changed(String),
}

/// `<FilterBar>`: search icon, text field, "n of m" hint and a clear button.
pub struct FilterBar {
    pub input: Entity<TextInput>,
    pub compact: bool,
    pub count: String,
    /// Library header: the input keeps its intrinsic width (the `.lib-tools
    /// .fb` override in app.css is a dead `:global()` rule), so the bar is
    /// content sized.
    pub lib: bool,
    value: String,
    /// Escape asked to drop focus; done on the next render, which has the
    /// window (a window-bound subscription would die with a hidden window).
    blur: bool,
    _sub: gpui::Subscription,
}

impl EventEmitter<FilterEvent> for FilterBar {}

impl FilterBar {
    pub fn new(placeholder: impl Into<SharedString>, compact: bool, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            let mut i = TextInput::new(placeholder, cx);
            i.font_size = if compact { 12.5 } else { 14. };
            i.line_height = if compact { 16. } else { 18. };
            i
        });
        let sub = cx.subscribe(&input, |this: &mut Self, _, ev: &InputEvent, cx| match ev {
            InputEvent::Changed(s) => {
                this.value = s.clone();
                cx.emit(FilterEvent::Changed(s.clone()));
                cx.notify();
            }
            InputEvent::Escape => {
                this.clear(cx);
                this.blur = true;
                cx.notify();
            }
            _ => {}
        });
        Self { input, compact, lib: false, count: String::new(), value: String::new(), blur: false, _sub: sub }
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    pub fn set_value(&mut self, v: &str, cx: &mut Context<Self>) {
        if self.value == v {
            return;
        }
        self.value = v.to_string();
        self.input.update(cx, |i, cx| i.set_value(v, cx));
        cx.emit(FilterEvent::Changed(v.to_string()));
        cx.notify();
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.set_value("", cx);
    }

    pub fn focus(&self, window: &mut Window, cx: &mut gpui::App) {
        let h = self.input.read(cx).handle();
        window.focus(&h, cx);
    }
}

impl Render for FilterBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.blur) {
            window.blur(cx);
        }
        let t = theme(cx);
        let focused = self.input.read(cx).is_focused(window);
        let [r, g, b] = t.accent_rgb;
        self.input.update(cx, |i, _| {
            i.color = t.text;
            i.placeholder_color = t.text_3;
            i.cursor_color = t.text;
            i.selection_color = rgba8(r, g, b, 0.35);
        });
        let compact = self.compact;
        let mut root = div()
            .id("fb")
            .flex()
            .items_center()
            .text_color(if focused { t.text } else { t.text_2 })
            .cursor_text();
        if compact {
            root = root
                .h(px(28.))
                .mx(px(4.))
                .mb(px(6.))
                .pl(px(9.))
                .pr(px(8.))
                .gap(px(6.))
                .rounded(px(7.));
            root = if focused {
                root.bg(t.bg_elev).shadow(vec![gpui::BoxShadow {
                    color: rgba8(r, g, b, 0.35),
                    offset: gpui::point(px(0.), px(0.)),
                    blur_radius: px(0.),
                    spread_radius: px(1.),
                    inset: true,
                }])
            } else {
                let ha = t.bg_active;
                root.bg(t.bg_hover).hover(move |s| s.bg(ha))
            };
        } else {
            root = root
                .h(px(38.))
                .max_w(px(380.))
                .pl(px(12.))
                .pr(px(10.))
                .gap(px(8.))
                .rounded(px(10.))
                .border_1();
            root = if focused {
                root.bg(t.bg_hover).border_color(rgba8(r, g, b, 0.55))
            } else {
                root.bg(t.bg_elev).border_color(t.line)
            };
        }
        let inp = self.input.clone();
        root = root
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                let h = inp.read(cx).handle();
                window.focus(&h, cx);
            })
            .child(div().flex().flex_none().child(icon("Search01Icon", if compact { 15. } else { 17. })))
            .child(if self.lib { div().flex_none().w(px(185.)) } else { div().flex_1().min_w_0() }.child(self.input.clone()));
        if !self.value.is_empty() {
            if !self.count.is_empty() {
                root = root.child(ui::txt(12., 16., 400., t.text_2).whitespace_nowrap().child(self.count.clone()));
            }
            let (ha, tx) = (t.bg_active, t.text);
            root = root.child(
                div()
                    .id("fb-x")
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(22.))
                    .rounded_full()
                    .text_color(t.text_2)
                    .cursor_pointer()
                    .hover(move |s| s.bg(ha).text_color(tx))
                    .tooltip(ui::tooltip(tr("Clear")))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.clear(cx);
                        this.focus(window, cx);
                    }))
                    .child(icon("Cancel01Icon", 14.)),
            );
        }
        root
    }
}

/// `<Toggle>` switch (`.tog`): 51x31 pill, 27px white knob.
pub fn toggle(id: impl Into<gpui::ElementId>, on: bool, disabled: bool, cx: &gpui::App) -> gpui::Stateful<gpui::Div> {
    let t = theme(cx);
    let light = t.mode == crate::theme::Mode::Light;
    let track = if on {
        t.accent
    } else if light {
        crate::theme::black_a(0.2)
    } else {
        crate::theme::hex(0x3a3936)
    };
    let mut d = div()
        .id(id)
        .flex_none()
        .relative()
        .w(px(51.))
        .h(px(31.))
        .rounded_full()
        .bg(track)
        .child(
            div()
                .absolute()
                .top(px(2.))
                .left(px(if on { 22. } else { 2. }))
                .size(px(27.))
                .rounded_full()
                .bg(gpui::white())
                .shadow(vec![ui::shadow(0., 1., 3., crate::theme::black_a(if light { 0.25 } else { 0.35 }))]),
        );
    if disabled {
        d = d.opacity(0.45);
    } else {
        d = d.cursor_pointer();
    }
    d
}
