//! `view.id === 'album' || view.id === 'playlist'` in App.svelte.

use std::rc::Rc;

use gpui::{div, img, prelude::*, px, AnyElement, Context, MouseButton, ObjectFit};
use tarn_lib::models::{Collection, Track};

use crate::app::{CollTarget, Tarn, View};
use crate::ctxmenu::{is_account_list, vis_icon, vis_label};
use crate::filter::filter_tracks;
use crate::i18n::{tr, trf};
use crate::pages::artist::hero_shade;
use crate::pages::library::play_table;
use crate::pages::shelf::Act;
use crate::pages::skeleton::{skeleton, Skel};
use crate::theme::Theme;
use crate::ui::{self, icon, BtnStyle, CoverOpts};

/// "6 songs · 23 min" for the playlist header (`totalLength`).
pub fn total_length(tracks: &[Track]) -> String {
    let s: u64 = tracks.iter().map(|t| t.duration.unwrap_or(0) as u64).sum();
    if s == 0 {
        return String::new();
    }
    let h = s / 3600;
    let m = ((s % 3600) as f64 / 60.).round() as u64;
    if h > 0 {
        trf("{h} h {m} min", &[("h", &h.to_string()), ("m", &m.to_string())])
    } else {
        trf("{m} min", &[("m", &m.max(1).to_string())])
    }
}

/// `.hero-acts .btn.ghost.icon`: 40px round, one 19px icon.
fn icon_btn(id: impl Into<gpui::ElementId>, ico: &str, on: bool, tip: String, t: &Theme) -> gpui::Stateful<gpui::Div> {
    let a = t.bg_active;
    let b = div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(40.))
        .rounded_full()
        .cursor_pointer()
        .border_1()
        .tooltip(ui::tooltip(tip))
        .child(icon(ico, 19.));
    if on {
        b.bg(t.accent_dim).text_color(t.accent).border_color(gpui::transparent_black())
    } else {
        b.bg(t.bg_hover).text_color(t.text).border_color(t.line_2).hover(move |s| s.bg(a))
    }
}

/// `.hero-acts .btn.ghost.sm-pill`.
fn pill_btn(id: impl Into<gpui::ElementId>, ico: &str, label: String, tip: String, t: &Theme) -> gpui::Stateful<gpui::Div> {
    ui::text_btn_ex(id, Some(ico), label, BtnStyle::Ghost, true, t).tooltip(ui::tooltip(tip))
}

impl Tarn {
    pub fn render_collection(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = ui::theme(cx);
        let mut col = div().flex().flex_col().w_full();
        let Some(c) = self.collection.clone() else {
            if self.loading {
                col = col.child(skeleton(Skel::Page, t.is_light()));
            }
            return col.into_any_element();
        };
        col = col.child(self.collection_hero(&c, &t, cx));

        if c.tracks.is_empty() && !self.off.offline && tarn_lib::spotify::is_spotify(&c.id) {
            // Someone else's: the note under its name says how to play it.
            if c.description.as_deref() != Some(tarn_lib::spotify::HIDDEN) {
                col = col.child(ui::txt(14., 20., 400., t.text_2).py(px(28.)).px(px(4.)).child(tr("This playlist is empty")));
            }
            return col.into_any_element();
        }
        if c.tracks.is_empty() {
            let msg = if self.off.offline { tr("Nothing from this is downloaded yet.") } else { tr("This playlist has no songs yet (YouTube Music reports it as empty).") };
            col = col.child(ui::txt(14., 20., 400., t.text_2).py(px(28.)).px(px(4.)).child(msg));
        }
        let f = filter_tracks(&c.tracks, &self.filter_q);
        if c.tracks.len() > 6 {
            let what = if c.kind == "album" { "album" } else { "playlist" };
            let count = format!("{} of {}", f.len(), c.tracks.len());
            col = col.child(self.page_filter_el(format!("Find in this {what}  (Ctrl+F)"), count, cx));
        }
        if !self.filter_q.is_empty() && f.is_empty() {
            col = col.child(ui::txt(14., 20., 400., t.text_2).py(px(28.)).px(px(4.)).child(format!("No songs match “{}”", self.filter_q)));
        }
        let mut o = play_table(&format!("col-{}", c.id));
        // A podcast's episodes keep their release date there, not an album.
        o.show_album = c.kind == "playlist" && c.album_type.as_deref() != Some("Podcast");
        o.sortable = true;
        o.sort_id = c.id.clone();
        o.fallback_cover = c.cover.clone();
        let cover = c.cover.clone();
        o.on_play = Rc::new(move |this: &mut Tarn, i, list: Vec<Track>, cx| this.play_tracks(&list, i, cover.as_deref(), cx));
        col = col.child(self.render_tracks(&f, o, cx));

        if !c.related.is_empty() {
            col = col.child(div().mt(px(28.)).mb(px(12.)).child(ui::spaced(tr("Related"), 22., 28., 650., t.text, -0.02, cx)));
            let album = c.kind == "album";
            let mut cards = vec![];
            for (i, p) in c.related.iter().enumerate() {
                let art = ui::cover(CoverOpts { src: p.cover.as_deref(), w: 152., h: 152., radius: 8., round: false, video_id: None }, cx);
                let id = p.id.clone();
                let open: Act = Rc::new(move |this, cx| {
                    let v = if album { View::Album { album_id: id.clone() } } else { View::Playlist { playlist_id: id.clone() } };
                    this.go(v, cx)
                });
                let target = CollTarget { kind: if album { "album" } else { "playlist" }.into(), id: p.id.clone(), title: p.name.clone(), cover: p.cover.clone(), subtitle: None };
                cards.push(self.open_card(format!("crel{i}"), false, art, p.name.clone(), open, target, &t, cx).into_any_element());
            }
            col = col.child(self.plain_row("col-related", cards));
        }
        col.into_any_element()
    }

    fn collection_hero(&mut self, c: &Collection, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let online = !self.off.offline;
        let owned = self.col_owned();
        let pid = c.playlist_id.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| c.id.clone());
        let hero = div().relative().min_h(px(260.)).mt(px(-28.)).mx(px(-32.)).mb(px(28.)).flex().items_end().overflow_hidden().bg(t.bg_elev).child(hero_shade());

        // ---- cover (a custom one wins for playlists)
        let custom = (c.kind == "playlist").then(|| crate::store::custom_cover(&pid)).flatten();
        let art = match custom {
            Some(p) => div().size(px(200.)).rounded(px(10.)).overflow_hidden().child(img(p).size_full().object_fit(ObjectFit::Cover)).into_any_element(),
            None => ui::cover(CoverOpts { src: c.cover.as_deref(), w: 200., h: 200., radius: 10., round: false, video_id: None }, cx),
        };
        let cover = div()
            .flex_none()
            .size(px(200.))
            .rounded(px(10.))
            .bg(t.bg_elev)
            .shadow(vec![ui::shadow(0., 12., 40., if t.is_light() { crate::theme::black_a(0.16) } else { crate::theme::black_a(0.45) })])
            .child(art);

        // ---- meta
        let k = c.album_type.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| if c.kind == "album" { tr("Album") } else { tr("Playlist") });
        let mut meta = div().min_w_0().flex_1().pb(px(4.)).child(div().mb(px(8.)).child(ui::spaced(k.to_uppercase(), 12., 16., 600., t.text_2, 0.06, cx)));
        let title = ui::spaced(c.name.clone(), 48., 52., 750., t.text, -0.03, cx);
        if owned && online {
            let hov = t.bg_hover;
            let (i, n, cv) = (pid.clone(), c.name.clone(), c.cover.clone());
            meta = meta.child(
                div().flex().child(
                    div()
                        .id("hero-title")
                        .px(px(4.))
                        .mx(px(-4.))
                        .rounded(px(6.))
                        .cursor_text()
                        .hover(move |s| s.bg(hov))
                        .tooltip(ui::tooltip(tr("Click to rename")))
                        .on_click(cx.listener(move |this, _, _, cx| this.open_edit_playlist(i.clone(), n.clone(), cv.clone(), false, cx)))
                        .child(title),
                ),
            );
        } else {
            meta = meta.child(title);
        }
        let mut parts: Vec<String> = vec![];
        let by = c.author.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| ui::artists_line(&c.artists));
        parts.push(by);
        if let Some(y) = c.year.filter(|y| *y > 0) {
            parts.push(y.to_string());
        }
        if let Some(n) = c.track_count.filter(|n| *n > 0) {
            parts.push(trf("{n} songs", &[("n", &n.to_string())]));
        }
        if !c.tracks.is_empty() {
            parts.push(total_length(&c.tracks));
        }
        let line = parts.into_iter().filter(|s| !s.trim().is_empty()).collect::<Vec<_>>().join(" · ");
        let mut sub = div().flex().flex_wrap().items_center().mt(px(8.)).child(ui::txt(15., 22., 400., t.text_2).child(line));
        if let Some(p) = self.pl_privacy.clone().filter(|_| owned && online) {
            let (hb, ht) = (t.bg_hover, t.text);
            sub = sub.child(
                div()
                    .id("vis-badge")
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .ml(px(12.))
                    .px(px(10.))
                    .py(px(2.))
                    .rounded_full()
                    .border_1()
                    .border_color(t.line_2)
                    .text_color(t.text_2)
                    .text_size(px(12.))
                    .line_height(px(22.))
                    .font_family(ui::fam(12.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hb).text_color(ht))
                    .tooltip(ui::tooltip(tr("Who can see this playlist")))
                    .child(icon(vis_icon(&p.value), 14.))
                    .child(tr(vis_label(&p.value)))
                    .child(ui::anchor("vis-badge"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.pl_privacy.as_ref().is_some_and(|p| p.busy) {
                            return;
                        }
                        let (x, _, _, b) = ui::anchor_rect("vis-badge").unwrap_or((0., 0., 0., 0.));
                        let e = this.vis_entries();
                        this.open_menu(x, b + 6., e, cx);
                    })),
            );
        }
        meta = meta.child(sub);
        if c.kind == "playlist" {
            if let Some(d) = c.description.as_deref().filter(|s| !s.is_empty()) {
                // Tarn's own note, on a Spotify playlist of someone else.
                let d = if d == tarn_lib::spotify::HIDDEN { tr(d) } else { d.to_string() };
                meta = meta.child(
                    div()
                        .id("hero-desc")
                        .mt(px(8.))
                        .max_w(px(640.))
                        .tooltip(ui::tooltip(d.clone()))
                        .child(ui::clamp2(ui::txt(13., 18.85, 400., t.text_2)).child(d)),
                );
            }
        }

        // ---- actions
        let tracks = Rc::new(c.tracks.clone());
        let cov = c.cover.clone();
        let mut acts = div().flex().flex_wrap().items_center().gap(px(10.)).mt(px(20.));
        let hidden = Some(c.id.clone()).filter(|id| c.kind == "playlist" && c.tracks.is_empty() && !owned && tarn_lib::spotify::is_spotify(id));
        let (t1, c1, h1) = (tracks.clone(), cov.clone(), hidden.clone());
        acts = acts.child(
            ui::text_btn_ex("col-play", Some("PlayIcon"), tr("Play"), BtnStyle::Primary, false, t).on_click(cx.listener(move |this, _, _, cx| match &h1 {
                Some(id) => this.play_hidden(id, false, cx),
                None => this.play_tracks(&t1, 0, c1.as_deref(), cx),
            })),
        );
        let (t1, c1) = (tracks.clone(), cov.clone());
        acts = acts.child(ui::text_btn_ex("col-shuffle", Some("ShuffleIcon"), tr("Shuffle"), BtnStyle::Ghost, false, t).on_click(cx.listener(move |this, _, _, cx| {
            if let Some(id) = &hidden {
                return this.play_hidden(id, true, cx);
            }
            this.play_tracks(&t1, 0, c1.as_deref(), cx);
            this.send("set_shuffle", serde_json::json!({ "on": true }), cx);
        })));
        if self.auth.signed_in && online && !owned && !is_account_list(&pid) {
            let tip = if c.saved { tr("Remove from library") } else { tr("Save to library") };
            acts = acts.child(
                icon_btn("col-save", if c.saved { "PlayListSavedIcon" } else { "Bookmark02Icon" }, c.saved, tip, t).on_click(cx.listener(|this, _, _, cx| this.toggle_save_collection(cx))),
            );
        }
        let src_id = match &self.view {
            View::Playlist { playlist_id } => Some(playlist_id.clone()),
            View::Album { album_id } => Some(album_id.clone()),
            _ => None,
        };
        if let Some(sid) = src_id.filter(|id| !crate::mixes::is_mix(id) && !tarn_lib::spotify::is_spotify(id) && !c.tracks.iter().any(|t| tarn_lib::spotify::is_spotify(&t.id))) {
            let have = self.source_info(&sid);
            if online || have.is_some() {
                let (kind, name, cover, sub_line, all) = (c.kind.clone(), c.name.clone(), c.cover.clone(), c.author.clone().or_else(|| Some(ui::artists_line(&c.artists)).filter(|s| !s.is_empty())), c.tracks.clone());
                let click = cx.listener(move |this, _, _, cx| this.toggle_download(sid.clone(), &kind, &name, cover.clone(), sub_line.clone(), all.clone(), false, cx));
                let b = match &have {
                    Some(h) if h.done < h.total => pill_btn("col-dl", "Cancel01Icon", format!("{}/{}", h.done, h.total), tr("Cancel download"), t),
                    Some(_) => icon_btn("col-dl", "CheckmarkCircle02Icon", true, tr("Remove download"), t),
                    None => icon_btn("col-dl", "Download04Icon", false, tr("Download for offline listening"), t),
                };
                acts = acts.child(b.on_click(click));
            }
        }
        if owned && online {
            let (i, n, cv) = (pid.clone(), c.name.clone(), c.cover.clone());
            acts = acts.child(
                icon_btn("col-edit", "PencilEdit01Icon", false, tr("Edit playlist"), t).on_click(cx.listener(move |this, _, _, cx| this.open_edit_playlist(i.clone(), n.clone(), cv.clone(), false, cx))),
            );
        }
        if self.export_running() {
            let label = self.export_label();
            acts = acts.child(pill_btn("col-exp", "Cancel01Icon", label, tr("Cancel MP3 export"), t).on_click(cx.listener(|this, _, _, cx| this.cancel_export(cx))));
        }
        acts = acts.child(
            icon_btn("col-more", "MoreHorizontalIcon", false, tr("More"), t)
                .child(ui::anchor("col-more"))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, _, cx| {
                    let Some(c) = this.collection.clone() else { return };
                    let (x, _, _, b) = ui::anchor_rect("col-more").unwrap_or((0., 0., 0., 0.));
                    let e = this.hero_entries(&c);
                    this.open_menu(x, b + 6., e, cx);
                })),
        );
        meta = meta.child(acts);

        let inner = div().relative().w_full().p(px(32.)).flex().items_end().gap(px(24.)).child(cover).child(meta);
        hero.child(inner).into_any_element()
    }
}
