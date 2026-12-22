//! One module per `view.id` of App.svelte.

pub mod artist;
pub mod collection;
pub mod downloads;
pub mod home;
pub mod library;
pub mod local;
pub mod mixes;
pub mod shelf;
pub mod skeleton;
pub mod smart;
pub mod stats;
pub mod wrapped;
pub mod search_page;
pub mod settings;
pub mod tracktable;

use gpui::{div, prelude::*, px, AnyElement, Context, SharedString, Window};

use crate::app::{Tarn, View};
use crate::i18n::tr;
use crate::ui::{self, icon, BtnStyle};

impl Tarn {
    pub fn render_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.view != View::Settings {
            self.set_leave();
        }
        let t = ui::theme(cx);
        let mut page = div().relative().pt(px(28.)).px(px(32.)).pb(px(48.)).w_full().child(ui::anchor("page"));
        // Everything on the Local files page plays offline anyway.
        if self.off.offline && self.view != View::Local {
            let msg = if self.off.mode { tr("Offline mode is on. Only downloaded songs play.") } else { tr("You're offline. Only downloaded songs play.") };
            let mut b = div()
                .flex()
                .items_center()
                .gap(px(10.))
                .mb(px(18.))
                .px(px(14.))
                .py(px(10.))
                .rounded(px(12.))
                .bg(t.bg_elev)
                .text_color(t.text_2)
                .text_size(px(13.))
                .child(icon("WifiOff01Icon", 18.))
                .child(div().flex_1().child(msg));
            if self.off.mode {
                b = b.child(
                    ui::text_btn("go-online", tr("Go online"), BtnStyle::Ghost, true, &t)
                        .on_click(cx.listener(|this, _, _, cx| this.send("set_offline_mode", serde_json::json!({ "on": false }), cx))),
                );
            }
            page = page.child(b);
        }
        let body = match self.view.clone() {
            View::Home => self.render_home(window, cx),
            View::Explore => self.render_explore(cx),
            View::Charts | View::NewReleases => self.render_charts(cx),
            View::Genre { title, .. } => self.render_genre(title, cx),
            View::Search => self.render_search(cx),
            View::Library => self.render_library(cx),
            View::Downloads => self.render_downloads(cx),
            View::Local => self.render_local(cx),
            View::History => self.render_history(cx),
            View::Stats => self.render_stats(cx),
            View::Smart => self.render_smart(window, cx),
            View::Artist { .. } => self.render_artist(cx),
            View::Album { .. } | View::Playlist { .. } => self.render_collection(cx),
            View::Settings => self.render_settings(window, cx),
        };
        page.child(body).into_any_element()
    }

    /// `<h1 class="page-title">`.
    pub fn page_title(&self, s: impl Into<SharedString>, cx: &mut Context<Self>) -> gpui::Div {
        let t = ui::theme(cx);
        div().mb(px(20.)).min_w_0().overflow_hidden().child(ui::spaced(s.into(), 28., 36., 700., t.text, -0.025, cx))
    }
}
