//! Something that took a while is ready: said in the app, and with a
//! notification of the system when another window is being used. A song comes
//! with buttons to queue it, in both places.

use gpui::{div, prelude::*, px, AnyElement, Context, SharedString};
use serde_json::Value;
use tarn_lib::models::Track;

use crate::app::{Tarn, Toast, ToastKind};
use crate::bridge::Bridge;
use crate::i18n::tr;
use crate::theme::Theme;
use crate::ui::{self, BtnStyle};

/// How long the message with the buttons stays, in ms of Tarn being in front.
const STAYS: i64 = 15_000;

impl Tarn {
    /// `shown`: the result is already on the screen, if anyone looks at it.
    pub fn ready(&mut self, title: String, body: String, song: Option<Track>, shown: bool, cx: &mut Context<Self>) {
        if self.settings.tell_ready && !crate::desktop::in_front(cx) {
            if let Some(be) = &cx.global::<Bridge>().be {
                let buttons = match song {
                    Some(_) => vec![("next".into(), tr("Play next")), ("queue".into(), tr("Add to queue"))],
                    None => vec![],
                };
                be.notify_ready(title.clone(), body.clone(), buttons, song.clone());
            }
        }
        if shown {
            return;
        }
        if song.is_none() {
            let text = if body.is_empty() { title } else { format!("{title}: {body}") };
            return self.info(text, 6000, cx);
        }
        let id = self.toast(title, ToastKind::Info, 0, cx);
        if let Some(t) = self.toasts.last_mut() {
            t.song = song;
        }
        self.toast_lapse(id, cx);
    }

    /// Take it away once it could be seen for long enough.
    fn toast_lapse(&self, id: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let mut left = STAYS;
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(500)).await;
                let go = this.update(cx, |this, cx| {
                    if !this.toasts.iter().any(|t| t.id == id) {
                        return false;
                    }
                    if this.toast_over != Some(id) && crate::desktop::in_front(cx) {
                        left -= 500;
                    }
                    if left <= 0 {
                        this.dismiss_toast(id);
                        cx.notify();
                    }
                    left > 0
                });
                if !go.unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();
    }

    /// What was clicked in the notification.
    pub fn on_notice(&mut self, payload: Value, cx: &mut Context<Self>) {
        let song = serde_json::from_value::<Option<Track>>(payload["track"].clone()).unwrap_or_default();
        match (payload["action"].as_str(), song) {
            (Some("next"), Some(t)) => self.ready_queue(t, true, cx),
            (Some("queue"), Some(t)) => self.ready_queue(t, false, cx),
            _ => cx.defer(crate::desktop::show_main),
        }
    }

    pub fn ready_queue(&mut self, song: Track, next: bool, cx: &mut Context<Self>) {
        self.toasts.retain(|t| t.song.as_ref().is_none_or(|s| s.id != song.id));
        self.mash_seen(&song.id);
        self.queue_add_msg(vec![song], next, tr(if next { "Playing next" } else { "Added to queue" }), cx);
    }

    /// The song in its message, and the row of buttons under it.
    pub fn render_ready(&mut self, toast: &Toast, t: &Theme, cx: &mut Context<Self>) -> Option<(AnyElement, AnyElement)> {
        let song = toast.song.clone()?;
        let id = toast.id;
        let name = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(ui::cover_box(song.cover.as_deref(), 40., 40., 6., cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(ui::one_line(ui::txt(14., 18., 600., t.text)).child(toast.text.clone()))
                    .child(ui::one_line(ui::txt(13., 17., 450., t.text_2)).child(song.title.clone())),
            );
        let btn = |what: &str, icon: &'static str, label: String, style: BtnStyle, next: bool, cx: &mut Context<Self>| {
            let song = song.clone();
            ui::text_btn_ex(SharedString::from(format!("toast-{what}-{id}")), Some(icon), label, style, false, t)
                .flex_1()
                .justify_center()
                .h(px(34.))
                .min_h(px(34.))
                .text_size(px(13.))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.ready_queue(song.clone(), next, cx);
                    cx.notify();
                }))
        };
        let btns = div()
            .flex()
            .gap(px(8.))
            .child(btn("next", "PlayListAddIcon", tr("Play next"), BtnStyle::Primary, true, cx))
            .child(btn("queue", "Queue02Icon", tr("Add to queue"), BtnStyle::Ghost, false, cx));
        Some((name.into_any_element(), btns.into_any_element()))
    }
}
