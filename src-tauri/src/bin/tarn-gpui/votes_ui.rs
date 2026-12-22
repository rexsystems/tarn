//! Party: the screen to put up on a TV or laptop. A QR code friends scan, the
//! song that is playing and the list they vote on. The party itself runs in
//! `votes.rs` in the library and goes on when this screen is closed.

use std::time::Duration;

use gpui::{deferred, div, prelude::*, px, AnyElement, ClipboardItem, Context, MouseButton, Window};
use serde::Deserialize;
use serde_json::json;
use tarn_lib::models::Track;

use crate::app::Tarn;
use crate::covers::{CoverState, Covers};
use crate::i18n::{tr, trf};
use crate::theme::{black_a, hex, white_a};
use crate::ui::{self, icon, CoverOpts};

#[derive(Clone, Debug, Default, Deserialize)]
pub struct PartyInfo {
    #[serde(default)]
    pub running: bool,
    pub url: Option<String>,
    pub qr_svg: Option<String>,
    #[serde(default)]
    pub guests: usize,
    #[serde(default)]
    pub requests: Vec<Asked>,
    pub now_by: Option<String>,
    #[serde(default)]
    pub played: usize,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Asked {
    pub key: u64,
    pub track: Track,
    #[serde(default)]
    pub by: String,
    #[serde(default)]
    pub votes: usize,
}

#[derive(Default)]
pub struct VoteUi {
    pub open: bool,
    pub info: PartyInfo,
    busy: bool,
    copied: bool,
    /// One polling loop at a time.
    run: u64,
}

pub fn guests_label(n: usize) -> String {
    if n == 1 {
        tr("1 guest")
    } else {
        trf("{n} guests", &[("n", &n.to_string())])
    }
}

impl Tarn {
    /// Opens the party screen, starting the party if there is none.
    pub fn open_votes(&mut self, cx: &mut Context<Self>) {
        self.close_popovers(cx);
        self.votes.open = true;
        cx.notify();
        if self.votes.info.running || self.votes.busy {
            return;
        }
        self.votes.busy = true;
        self.call::<PartyInfo>("party_start", json!({}), cx, |this, r, cx| {
            this.votes.busy = false;
            this.votes.info = r.unwrap_or_else(|e| PartyInfo { error: Some(e), ..Default::default() });
            if this.votes.info.running {
                this.votes_poll(cx);
            }
            cx.notify();
        });
    }

    fn votes_poll(&mut self, cx: &mut Context<Self>) {
        self.votes.run += 1;
        let run = self.votes.run;
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let go = this
                .update(cx, |this, cx| {
                    let go = this.votes.run == run && this.votes.info.running;
                    if go {
                        this.call::<PartyInfo>("party_status", json!({}), cx, move |this, r, cx| {
                            if let (Ok(i), true) = (r, this.votes.run == run) {
                                this.votes.info = i;
                                cx.notify();
                            }
                        });
                    }
                    go
                })
                .unwrap_or(false);
            if !go {
                break;
            }
        })
        .detach();
    }

    pub fn close_votes(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.votes.open) {
            cx.notify();
        }
    }

    fn end_votes(&mut self, cx: &mut Context<Self>) {
        self.votes.run += 1;
        let played = self.votes.info.played;
        self.votes.info = PartyInfo::default();
        self.votes.open = false;
        self.send("party_stop", json!({}), cx);
        if played > 0 {
            self.info(trf("Party over. {n} requests played", &[("n", &played.to_string())]), 3000, cx);
        }
        cx.notify();
    }

    pub fn render_votes(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.votes.open {
            return None;
        }
        let t = ui::theme(cx);
        let vp = window.viewport_size();
        let (vw, vh) = (f32::from(vp.width), f32::from(vp.height) - crate::shell::TITLEBAR);
        let info = self.votes.info.clone();
        // Everything grows with the screen: this is read from across a room.
        let k = (vw / 1280.).min(vh / 780.).clamp(0.7, 1.9);
        let narrow = vw < 760.;

        let mut root = div()
            .id("votes")
            .absolute()
            .top(px(crate::shell::TITLEBAR))
            .left_0()
            .w(px(vw))
            .h(px(vh))
            .overflow_hidden()
            .bg(hex(0x0c0b0a))
            .text_color(gpui::white())
            .font_family(ui::FONT)
            .font_features(ui::features())
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(ui::overlay_mark("votes"));
        let now = self.player.track.clone();
        let art = self.now_cover();
        if let Some(src) = &art {
            let covers = cx.global::<Covers>().clone();
            if let CoverState::Ready(p) = covers.blurred_ex(src, 360., 26., 1.4, 0.4, cx) {
                let sz = vw.max(vh) * 1.5;
                root = root.child(div().absolute().left(px((vw - sz) / 2.)).top(px((vh - sz) / 2.)).size(px(sz)).child(gpui::img(p.to_path_buf()).size_full()));
            }
        }

        // ---- left: how to join
        let qr = (if narrow { 170. } else { 300. }) * k;
        let mut join = div().flex_none().flex().flex_col().items_center().justify_center().gap(px(14. * k)).w(px(if narrow { vw - 48. } else { qr + 60. * k }));
        if let (true, Some(svg)) = (info.running, info.qr_svg.as_ref()) {
            let path = crate::assets::put_dynamic(&format!("qr-{}.svg", crate::popovers::hash(svg)), svg.clone().into_bytes());
            join = join
                .child(div().p(px(10. * k)).rounded(px(24. * k)).bg(gpui::white()).child(gpui::img(path).size(px(qr))))
                .child(ui::txt(24. * k, 30. * k, 750., gpui::white()).text_center().child(tr("Scan, ask, vote")))
                .child(
                    ui::txt(15. * k, 21. * k, 400., white_a(0.75))
                        .text_center()
                        .child(tr("Point your phone camera at the code. Same Wi-Fi, no app needed")),
                );
            if let Some(url) = info.url.clone() {
                let label = if self.votes.copied { tr("Copied") } else { tr("Copy link") };
                join = join.child(ghost("votes-copy", label, k).on_click(cx.listener(move |this, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                    this.votes.copied = true;
                    cx.notify();
                    this.after(1600, cx, |this, cx| {
                        this.votes.copied = false;
                        cx.notify();
                    });
                })));
            }
        } else if let Some(e) = &info.error {
            join = join.child(ui::txt(16., 22., 550., t.danger).text_center().child(tr(e))).child(
                ghost("votes-retry", tr("Try again"), k).on_click(cx.listener(|this, _, _, cx| this.open_votes(cx))),
            );
        } else {
            join = join.child(ui::spinner(34., 3., gpui::white()));
        }

        // ---- right: what plays, what is next
        let row_h = 66. * k;
        let mut right = div().flex_1().min_w_0().min_h_0().h_full().flex().flex_col().gap(px(18. * k));
        let mut top = div().flex().items_center().gap(px(20. * k));
        match &now {
            Some(s) => {
                let c = 112. * k;
                let by = info.now_by.clone().filter(|b| !b.is_empty());
                let head = by.map(|b| trf("Asked for by {name}", &[("name", &b)])).unwrap_or_else(|| tr("Now playing"));
                top = top
                    .child(ui::cover(CoverOpts { src: art.as_deref(), w: c, h: c, radius: 14. * k, round: false, video_id: Some(&s.id) }, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(ui::one_line(ui::txt(14. * k, 20. * k, 650., t.accent)).child(head))
                            .child(ui::one_line(ui::txt(30. * k, 38. * k, 800., gpui::white())).child(s.title.clone()))
                            .child(ui::one_line(ui::txt(17. * k, 24. * k, 400., white_a(0.75))).child(ui::artists_line(&s.artists))),
                    );
            }
            None => top = top.child(ui::txt(24. * k, 32. * k, 700., white_a(0.8)).child(tr("The first request starts the music"))),
        }
        right = right.child(top).child(
            div()
                .flex()
                .justify_between()
                .child(ui::txt(15. * k, 20. * k, 650., white_a(0.8)).child(tr("Next, by votes")))
                .child(ui::txt(15. * k, 20. * k, 400., white_a(0.6)).child(guests_label(info.guests))),
        );
        let mut list = div().id("votes-list").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap(px(8. * k));
        if info.requests.is_empty() {
            list = list.child(
                ui::txt(17. * k, 24. * k, 400., white_a(0.6)).py(px(26. * k)).child(tr("Nobody has asked for a song yet. When they run out, your own queue goes on")),
            );
        }
        for (i, r) in info.requests.iter().enumerate() {
            let c = 50. * k;
            let key = r.key;
            let by = if r.by.is_empty() { ui::artists_line(&r.track.artists) } else { format!("{} · {}", ui::artists_line(&r.track.artists), r.by) };
            list = list.child(
                div()
                    .id(("vote-row", key as usize))
                    .group("vote-row")
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(14. * k))
                    .h(px(row_h))
                    .px(px(14. * k))
                    .rounded(px(14. * k))
                    .bg(white_a(if i == 0 { 0.16 } else { 0.08 }))
                    .child(ui::txt(18. * k, 22. * k, 800., if i == 0 { t.accent } else { white_a(0.55) }).w(px(24. * k)).flex_none().text_center().child((i + 1).to_string()))
                    .child(ui::cover(CoverOpts { src: r.track.cover.as_deref(), w: c, h: c, radius: 8. * k, round: false, video_id: Some(&r.track.id) }, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(ui::one_line(ui::txt(17. * k, 22. * k, 650., gpui::white())).child(r.track.title.clone()))
                            .child(ui::one_line(ui::txt(13. * k, 18. * k, 400., white_a(0.65))).child(by)),
                    )
                    .child(
                        div()
                            .id(("vote-x", key as usize))
                            .flex_none()
                            .size(px(32.))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(white_a(0.6))
                            .opacity(0.)
                            .group_hover("vote-row", |s| s.opacity(1.))
                            .hover(|s| s.bg(white_a(0.15)).text_color(gpui::white()))
                            .cursor_pointer()
                            .tooltip(ui::tooltip(tr("Take off the list")))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.votes.info.requests.retain(|r| r.key != key);
                                this.send("party_remove", json!({ "key": key }), cx);
                                cx.notify();
                            }))
                            .child(icon("Cancel01Icon", 18.)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(6. * k))
                            .px(px(14. * k))
                            .h(px(36. * k))
                            .rounded_full()
                            .bg(if i == 0 { t.accent } else { white_a(0.14) })
                            .text_color(if i == 0 { t.accent_fg } else { gpui::white() })
                            .child(icon("ArrowUp01Icon", 16. * k))
                            .child(div().text_size(px(17. * k)).line_height(px(22. * k)).font_weight(ui::fw(750.)).child(r.votes.to_string())),
                    ),
            );
        }
        right = right.child(list);

        // ---- bottom: what the host can do
        let bar = div()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(14.))
            .child(ghost("votes-end", tr("End party"), 1.).on_click(cx.listener(|this, _, _, cx| this.end_votes(cx))))
            .child(self.np_transport(&t, cx))
            .child(ghost("votes-sing", tr("Karaoke"), 1.).on_click(cx.listener(|this, _, _, cx| {
                this.close_votes(cx);
                this.sing_fullscreen(cx);
            })));
        let close = div()
            .id("votes-x")
            .absolute()
            .top(px(16.))
            .right(px(18.))
            .size(px(40.))
            .rounded_full()
            .bg(black_a(0.35))
            .border_1()
            .border_color(white_a(0.18))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.bg(white_a(0.2)))
            .tooltip(ui::tooltip(tr("Close. The party goes on")))
            .on_click(cx.listener(|this, _, _, cx| this.close_votes(cx)))
            .child(icon("ArrowDown01Icon", 20.));
        let body = div()
            .flex_1()
            .min_h_0()
            .flex()
            .when(narrow, |d| d.flex_col())
            .gap(px(if narrow { 20. } else { 48. * k }))
            .child(join)
            .child(right);
        root = root.child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .flex_col()
                .gap(px(18.))
                .pt(px(if narrow { 24. } else { 64. }))
                .pb(px(20.))
                .px(px(if narrow { 24. } else { 56. * k }))
                .child(body)
                .child(bar),
        );
        Some(deferred(div().absolute().inset_0().child(root.child(close))).with_priority(30).into_any_element())
    }
}

/// A see-through pill button for the full-screen pages.
pub fn ghost(id: &'static str, label: String, k: f32) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_none()
        .px(px(18. * k))
        .h(px(40. * k))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(white_a(0.14))
        .text_color(gpui::white())
        .text_size(px(14. * k))
        .line_height(px(20. * k))
        .font_weight(ui::fw(650.))
        .cursor_pointer()
        .hover(|s| s.bg(white_a(0.24)))
        .child(label)
}
