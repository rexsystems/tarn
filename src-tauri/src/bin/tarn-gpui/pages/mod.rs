//! One module per `view.id` of App.svelte.

use gpui::{div, prelude::*, px, AnyElement, Context, SharedString, Window};

use crate::app::{Tarn, View};
use crate::i18n::tr;
use crate::ui::{self, txt};

impl Tarn {
    pub fn render_page(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = ui::theme(cx);
        let title = match &self.view {
            View::Home => tr("Home"),
            v => tr(v.id()),
        };
        div()
            .pt(px(28.))
            .px(px(32.))
            .pb(px(48.))
            .w_full()
            .child(txt(28., 36., 700., t.text).mb(px(20.)).child(SharedString::from(title)))
            .into_any_element()
    }
}
