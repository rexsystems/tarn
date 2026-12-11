//! `view.id === 'downloads'` and `view.id === 'history'` of App.svelte.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{div, prelude::*, px, AnyElement, Context, MouseButton, SharedString};
use serde_json::json;
use tarn_lib::models::Track;

use crate::app::{CollTarget, Tarn, ToastKind, View};
use crate::filter::filter_tracks;
use crate::i18n::tr;
use crate::pages::library::play_table;
use crate::pages::shelf::play_ov;
use crate::ui::{self, icon, BtnStyle, CoverOpts};

/// `fmtBytes`.
pub fn fmt_bytes(n: u64) -> String {
    let n = n as f64;
    if n < 1024. * 1024. {
        return format!("{} KB", (n / 1024.).round().max(1.));
    }
    if n < 1024. * 1024. * 1024. {
        let mb = n / 1024. / 1024.;
        return if mb < 100. { format!("{mb:.1} MB") } else { format!("{mb:.0} MB") };
    }
    format!("{:.2} GB", n / 1024. / 1024. / 1024.)
}

/// `.dl-empty-ico`'s radial gradient + inset ring (GPUI has no radial
/// gradients, so it is an SVG rasterised once per accent).
fn empty_ico_bg(rgb: [u8; 3]) -> Arc<gpui::Image> {
    thread_local!(static C: std::cell::RefCell<Option<([u8; 3], Arc<gpui::Image>)>> = const { std::cell::RefCell::new(None) });
    C.with(|c| {
        if let Some((k, i)) = &*c.borrow() {
            if *k == rgb {
                return i.clone();
            }
        }
        let col = format!("rgb({},{},{})", rgb[0], rgb[1], rgb[2]);
        // circle at 50% 35%, farthest-corner: sqrt(38² + 49.4²) = 62.33.
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="76" height="76" viewBox="0 0 76 76"><defs><radialGradient id="g" cx="38" cy="26.6" r="62.33" gradientUnits="userSpaceOnUse"><stop offset="0" stop-color="{col}" stop-opacity="0.22"/><stop offset="0.7" stop-color="{col}" stop-opacity="0.07"/></radialGradient></defs><circle cx="38" cy="38" r="38" fill="url(#g)"/><circle cx="38" cy="38" r="37.5" fill="none" stroke="{col}" stroke-opacity="0.22" stroke-width="1"/></svg>"#
        );
        let img = Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Svg, svg.into_bytes()));
        *c.borrow_mut() = Some((rgb, img.clone()));
        img
    })
}

impl Tarn {
    /// `<div class="lib-filter"><FilterBar …/></div>`.
    pub(crate) fn page_filter_el(&mut self, placeholder: String, count: String, cx: &mut Context<Self>) -> AnyElement {
        let Some(fb) = self.page_filter.clone() else { return div().into_any_element() };
        fb.update(cx, |f, cx| {
            f.count = count;
            f.input.update(cx, |i, _| i.set_placeholder(placeholder));
        });
        div().mb(px(18.)).child(fb).into_any_element()
    }

    pub fn render_downloads(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = ui::theme(cx);
        let st = self.off.status.clone().unwrap_or_default();
        let busy = st.queued + st.active.len() as u64 > 0;
        let done: u64 = st.sources.iter().map(|s| s.done).sum();
        let total: u64 = st.sources.iter().map(|s| s.total).sum();
        let mut col = div().flex().flex_col().w_full().child(self.page_title(tr("Downloads"), cx));
        if !st.sources.is_empty() {
            col = col.child(
                ui::txt(14., 20., 400., t.text_2)
                    .mt(px(-6.))
                    .mb(px(18.))
                    .child(format!("{done} of {total} songs on this device · {}", fmt_bytes(st.bytes))),
            );
        }

        // ---- .dl-card
        if busy || st.failed > 0 {
            let head = if busy {
                let what = if st.paused {
                    "Paused".to_string()
                } else if self.off.offline {
                    tr("Waiting for a connection")
                } else {
                    tr("Downloading")
                };
                format!("{what} · {} left", st.queued + st.active.len() as u64)
            } else {
                format!("{} couldn't be downloaded", st.failed)
            };
            let mut acts = div().flex().gap(px(8.));
            if busy {
                let paused = st.paused;
                acts = acts.child(
                    ui::text_btn("dl-pause", if paused { tr("Resume") } else { tr("Pause") }, BtnStyle::Ghost, true, &t)
                        .on_click(cx.listener(move |this, _, _, cx| this.offline_cmd("offline_pause", json!({ "on": !paused }), cx))),
                );
                acts = acts.child(ui::text_btn("dl-cancel", tr("Cancel all"), BtnStyle::Ghost, true, &t).on_click(cx.listener(|this, _, _, cx| {
                    this.offline_cmd("offline_cancel", json!({ "id": null }), cx);
                    this.toast(tr("Downloads cancelled"), ToastKind::Info, 2200, cx);
                })));
            }
            if st.failed > 0 {
                acts = acts.child(
                    ui::text_btn("dl-retry", tr("Retry failed"), BtnStyle::Ghost, true, &t)
                        .on_click(cx.listener(|this, _, _, cx| this.offline_cmd("offline_retry", json!({}), cx))),
                );
            }
            let mut card = div()
                .flex()
                .flex_col()
                .max_w(px(640.))
                .px(px(16.))
                .py(px(14.))
                .rounded(px(14.))
                .bg(t.bg_elev)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.))
                        .child(ui::txt(14., 20., 600., t.text).min_w_0().child(head))
                        .child(acts),
                );
            if !st.active.is_empty() {
                let now: Vec<&str> = st.active.iter().map(|a| a.title.as_str()).filter(|s| !s.is_empty()).collect();
                card = card.child(ui::one_line(ui::txt(12., 20., 400., t.text_2)).mt(px(4.)).child(now.join(" · ")));
            }
            let pct = if total > 0 { ((done as f32 / total as f32) * 100.).round() / 100. } else { 0. };
            card = card.child(
                div()
                    .mt(px(10.))
                    .h(px(4.))
                    .rounded(px(4.))
                    .bg(t.bg_active)
                    .overflow_hidden()
                    .child(div().h_full().w(gpui::relative(pct)).bg(t.accent)),
            );
            col = col.child(card);
        }

        // ---- Collections
        if !st.sources.is_empty() {
            col = col.child(div().mt(px(20.)).mb(px(12.)).child(ui::spaced(tr("Collections"), 22., 28., 650., t.text, -0.02, cx)));
            let mut cards: Vec<AnyElement> = vec![];
            for (i, s) in st.sources.iter().enumerate() {
                cards.push(self.dl_card(i, s.clone(), &t, cx));
            }
            col = col.child(self.plain_row("dl-src", cards));
        }

        if !self.dl_tracks.is_empty() {
            let mut h = div().flex().items_center().gap(px(14.)).mt(px(28.)).mb(px(12.)).child(ui::spaced(tr("Songs"), 22., 28., 650., t.text, -0.02, cx));
            let running = self.export_running();
            let tip = if running { tr("Cancel MP3 export") } else { tr("Save every song as an MP3 file in your Music folder") };
            let all = self.dl_tracks.clone();
            h = h.child(
                ui::text_btn_ex("dl-mp3", Some(if running { "Cancel01Icon" } else { "MusicNote01Icon" }), self.export_label(), BtnStyle::Ghost, true, &t)
                    .tooltip(ui::tooltip(tip))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.export_running() {
                            this.cancel_export(cx)
                        } else {
                            this.export_mp3(all.clone(), Some("Downloads".into()), false, cx)
                        }
                    })),
            );
            if let Some(dir) = self.exp.as_ref().filter(|e| !e.running).and_then(|e| e.dir.clone()) {
                h = h.child(ui::text_btn("dl-reveal", tr("Open MP3 folder"), BtnStyle::Ghost, true, &t).on_click(cx.listener(move |this, _, _, cx| {
                    this.call::<serde_json::Value>("export_reveal", json!({ "dir": dir }), cx, |this, r, cx| {
                        if let Err(e) = r {
                            this.fail(&e, "Couldn't open the folder", cx);
                        }
                    });
                })));
            }
            col = col.child(h);
            let q = self.filter_q.clone();
            let f = filter_tracks(&self.dl_tracks, &q);
            let count = format!("{} of {}", f.len(), self.dl_tracks.len());
            col = col.child(self.page_filter_el(tr("Search downloads  (Ctrl+F)"), count, cx));
            if !q.is_empty() && f.is_empty() {
                col = col.child(div().py(px(28.)).px(px(4.)).text_color(t.text_2).text_size(px(14.)).child(format!("No downloaded songs match “{q}”")));
            }
            col = col.child(self.render_tracks(&f, play_table("dl-songs"), cx));
        } else if st.sources.is_empty() {
            col = col.child(self.dl_empty(&t, cx));
        }
        col.into_any_element()
    }

    fn offline_cmd(&mut self, cmd: &'static str, args: serde_json::Value, cx: &mut Context<Self>) {
        self.call::<serde_json::Value>(cmd, args, cx, |this, r, cx| match r {
            Ok(_) => this.refresh_offline(cx),
            Err(e) => this.fail(&e, "Couldn't change this download", cx),
        });
    }

    fn dl_card(&mut self, i: usize, s: crate::app::OfflineSourceInfo, t: &crate::theme::Theme, cx: &mut Context<Self>) -> AnyElement {
        let art = if s.kind == "liked" {
            ui::playlist_cover("LM", &s.name, None, &[], 152., 8., cx)
        } else {
            ui::cover(CoverOpts { src: s.cover.as_deref(), w: 152., h: 152., radius: 8., round: false, video_id: None }, cx)
        };
        // .dl-chip
        let chip_base = |d: gpui::Div| d.absolute().left(px(8.)).bottom(px(8.)).flex().items_center().gap(px(4.)).rounded_full();
        let chip = if s.done < s.total {
            // `.card .art { line-height: 0 }` is inherited, so the text
            // chip's box is only its 4px of padding with the label
            // overflowing it (same in the webview).
            chip_base(div())
                .px(px(8.))
                .h(px(4.))
                .bg(if s.failed > 0 { gpui::rgba(0xa03228cc).into() } else { crate::theme::black_a(0.62) })
                .child(ui::txt(11., 15., 650., gpui::white()).flex_none().whitespace_nowrap().child(format!("{}/{}", s.done, s.total)))
        } else {
            chip_base(div()).px(px(6.)).py(px(3.)).bg(crate::theme::black_a(0.62)).text_color(t.accent).child(icon("CheckmarkCircle02Icon", 14.))
        };
        let sid = s.id.clone();
        let artbox = div()
            .id(SharedString::from(format!("dls{i}-a")))
            .relative()
            .flex_none()
            .size(px(152.))
            .rounded(px(8.))
            .overflow_hidden()
            .bg(t.bg_elev)
            .cursor_pointer()
            .tooltip(ui::tooltip(tr("Play")))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.call::<Option<tarn_lib::models::Collection>>("offline_collection", json!({ "id": sid }), cx, |this, r, cx| {
                    if let Some(c) = r.ok().flatten() {
                        if !c.tracks.is_empty() {
                            this.play_tracks(&c.tracks, 0, c.cover.as_deref(), cx);
                        }
                    }
                });
            }))
            .child(art)
            .child(play_ov(36., 8., "card"))
            .child(chip);

        let kind_s = match s.kind.as_str() {
            "liked" => "Liked songs".to_string(),
            "album" => tr("Album"),
            _ => tr("Playlist"),
        };
        let (kind, id) = (s.kind.clone(), s.id.clone());
        let tc = t.text;
        let open = div()
            .id(SharedString::from(format!("dls{i}-o")))
            .group("ca")
            .w_full()
            .min_w_0()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                let v = match kind.as_str() {
                    "album" => View::Album { album_id: id.clone() },
                    "liked" => View::Library,
                    _ => View::Playlist { playlist_id: id.clone() },
                };
                this.go(v, cx)
            }))
            .child(ui::clamp2(ui::txt(13., 18., 600., tc)).group_hover("ca", |s| s.underline()).child(s.name.clone()))
            .child(ui::one_line(ui::txt(12., 16., 400., t.text_2)).mt(px(2.)).child(format!("{kind_s} · {}", s.total)));

        // .dl-rm buttons
        let rm_btn = |id: String, show: bool, armed: bool, t: &crate::theme::Theme| {
            let (ha, tx) = (t.bg_active, t.text);
            let mut b = div()
                .id(SharedString::from(id))
                .flex()
                .flex_none()
                .items_center()
                .mt(px(6.))
                .px(px(8.))
                .py(px(4.))
                .rounded_full()
                .text_size(px(12.))
                .line_height(px(16.))
                .font_weight(ui::fw(600.))
                .text_color(if armed { crate::theme::hex(0xff7a6b) } else { t.text_2 })
                .cursor_pointer()
                .hover(move |s| s.bg(ha).text_color(if armed { crate::theme::hex(0xff7a6b) } else { tx }));
            if !show && !armed {
                b = b.opacity(0.).group_hover("card", |s| s.opacity(1.));
            }
            b
        };
        // `.card .c-a { display: block }` beats `.c-a { display: flex }`:
        // the caption takes the full width and the buttons sit on the line
        // below, separated by the template's whitespace.
        let mut btns = div().flex().items_start().gap(px(4.));
        if s.done < s.total {
            let id = s.id.clone();
            btns = btns.child(
                rm_btn(format!("dls{i}-c"), true, false, t)
                    .tooltip(ui::tooltip(tr("Cancel download")))
                    .on_click(cx.listener(move |this, _, _, cx| this.offline_cmd("offline_cancel", json!({ "id": id }), cx)))
                    .child(tr("Cancel")),
            );
        }
        let armed = self.confirm_rm.as_deref() == Some(s.id.as_str());
        let id = s.id.clone();
        let rm = rm_btn(format!("dls{i}-r"), false, armed, t)
            .tooltip(ui::tooltip(tr("Remove download")))
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.confirm_rm.as_deref() == Some(id.as_str()) {
                    this.confirm_rm = None;
                    this.offline_cmd("offline_remove", json!({ "id": id }), cx);
                } else {
                    this.confirm_rm = Some(id.clone());
                    // onblur: any later click elsewhere disarms it.
                    let id2 = id.clone();
                    this.after(4000, cx, move |this, cx| {
                        if this.confirm_rm.as_deref() == Some(id2.as_str()) {
                            this.confirm_rm = None;
                            cx.notify();
                        }
                    });
                }
                cx.notify();
            }));
        btns = btns.child(if armed { rm.child("Remove?") } else { rm.child(icon("Delete02Icon", 16.)) });
        let ca = div().flex().flex_col().w_full().min_w_0().mt(px(10.)).child(open).child(btns);

        let hov = t.bg_hover;
        let mut card = div()
            .id(SharedString::from(format!("dls{i}")))
            .group("card")
            .flex_none()
            .w(px(168.))
            .overflow_hidden()
            .p(px(8.))
            .rounded(px(12.))
            .hover(move |s| s.bg(hov))
            .child(artbox)
            .child(ca);
        if s.kind != "liked" {
            let target = CollTarget {
                kind: if s.kind == "album" { "album".into() } else { "playlist".into() },
                id: s.id.clone(),
                title: s.name.clone(),
                cover: s.cover.clone(),
                subtitle: None,
            };
            card = card.on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| this.ctx_coll(e.position, target.clone(), cx)));
        }
        card.into_any_element()
    }

    fn dl_empty(&mut self, t: &crate::theme::Theme, cx: &mut Context<Self>) -> AnyElement {
        let vh = self.win_h;
        let mut acts = div().flex().flex_wrap().justify_center().gap(px(10.)).mt(px(12.));
        if self.auth.signed_in && !self.off.offline {
            acts = acts.child(
                ui::text_btn_ex("dl-liked", Some("FavouriteIcon"), tr("Open Liked Music"), BtnStyle::Primary, false, t)
                    .on_click(cx.listener(|this, _, _, cx| this.go(View::Playlist { playlist_id: "LM".into() }, cx))),
            );
        }
        acts = acts.child(
            ui::text_btn_ex("dl-lib", Some("LibraryIcon"), tr("Browse your library"), BtnStyle::Ghost, false, t)
                .on_click(cx.listener(|this, _, _, cx| this.go(View::Library, cx))),
        );
        div()
            .flex()
            .justify_center()
            .w_full()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(10.))
                    // collapses with the page title's 20px bottom margin
                    .mt(px(((vh * 0.12).min(110.) - 20.).max(0.)))
                    .mb(px(40.))
                    .w_full()
                    .max_w(px(440.))
                    .px(px(16.))
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(76.))
                            .mb(px(6.))
                            .text_color(t.accent)
                            .child(gpui::img(empty_ico_bg(t.accent_rgb)).absolute().inset_0().size(px(76.)))
                            .child(icon("Download04Icon", 34.)),
                    )
                    .child(ui::spaced(tr("No downloads yet"), 20., 26., 700., t.text, -0.01, cx))
                    .child(
                        ui::para(tr("Press the download button on any playlist or album and it will play here without a connection."), 14., 20., 400., t.text_2)
                            .centered()
                            .w_full(),
                    )
                    .child(acts),
            )
            .into_any_element()
    }

    pub fn render_history(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let mut col = div().flex().flex_col().w_full().child(self.page_title(tr("History"), cx));
        let Some(h) = self.history.clone().filter(|h| !h.is_empty()) else { return col.into_any_element() };
        let f: Vec<Track> = filter_tracks(&h, &self.filter_q);
        let count = format!("{} of {}", f.len(), h.len());
        col = col.child(self.page_filter_el(tr("Search history  (Ctrl+F)"), count, cx));
        let full = Rc::new(f.clone());
        let mut o = play_table("history");
        o.on_play = Rc::new(move |this: &mut Tarn, i, _, cx| this.play_tracks(&full, i, None, cx));
        col = col.child(self.render_tracks(&f, o, cx));
        col.into_any_element()
    }
}
