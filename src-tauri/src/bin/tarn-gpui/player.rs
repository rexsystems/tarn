//! Player bar (`footer.player` in App.svelte).

use gpui::{div, prelude::*, px, AnyElement, Context, Window};

use crate::app::Tarn;
use crate::shell::PLAYER;
use crate::ui;

impl Tarn {
    pub fn render_player(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = ui::theme(cx);
        div().flex_none().h(px(PLAYER)).w_full().bg(t.bg_player).border_t_1().border_color(t.line).into_any_element()
    }
}
