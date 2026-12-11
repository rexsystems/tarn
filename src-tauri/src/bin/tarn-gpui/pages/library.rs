//! `view.id === 'library'` of App.svelte, plus the shared download / MP3
//! export toggles used by Library and the collection pages.

use std::rc::Rc;

use gpui::{div, prelude::*, px, AnyElement, Context, MouseButton, SharedString};
use serde_json::json;
use tarn_lib::models::Track;

use crate::app::{CollTarget, Tarn, ToastKind, View};
use crate::filter::{filter_named, filter_tracks};
use crate::i18n::{tr, trf};
use crate::menus::MenuEntry;
use crate::pages::shelf::Act;
use crate::pages::skeleton::{skeleton, Skel};
use crate::pages::tracktable::TableOpts;
use crate::ui::{self, BtnStyle, CoverOpts, IconBtn};

pub const LIKED_PREVIEW: usize = 10;

pub fn play_table(id: &str) -> TableOpts {
    TableOpts::new(
        id,
        Rc::new(|this: &mut Tarn, i, all: Vec<Track>, cx| this.play_tracks(&all, i, None, cx)),
        Rc::new(|this: &mut Tarn, pos, t, _, cx| this.context_track(pos, t, cx)),
    )
}

impl Tarn {
    pub fn source_info(&self, id: &str) -> Option<crate::app::OfflineSourceInfo> {
        self.off.status.as_ref()?.sources.iter().find(|s| s.id == id).cloned()
    }

    /// `toggleDownload` / `toggleLikedDownload`: start, cancel, or (second tap)
    /// remove an offline download.
    #[allow(clippy::too_many_arguments)]
    pub fn toggle_download(&mut self, id: String, kind: &str, name: &str, cover: Option<String>, subtitle: Option<String>, tracks: Vec<Track>, liked: bool, cx: &mut Context<Self>) {
        let done = |this: &mut Self, r: Result<serde_json::Value, String>, cx: &mut Context<Self>| match r {
            Ok(_) => this.refresh_offline(cx),
            Err(e) => this.fail(&e, "Couldn't change this download", cx),
        };
        if let Some(have) = self.source_info(&id) {
            if have.done < have.total {
                self.call("offline_cancel", json!({ "id": id }), cx, done);
                self.toast(tr("Download cancelled"), ToastKind::Info, 2200, cx);
            } else if self.confirm_rm.as_deref() == Some(id.as_str()) {
                self.confirm_rm = None;
                self.call("offline_remove", json!({ "id": id }), cx, done);
                self.toast(tr("Download removed"), ToastKind::Info, 2200, cx);
            } else {
                self.confirm_rm = Some(id.clone());
                let msg = if liked { tr("Tap again to remove downloaded liked songs") } else { tr("Tap again to remove this download") };
                self.toast(msg, ToastKind::Info, 2400, cx);
                self.after(3000, cx, move |this, _| {
                    if this.confirm_rm.as_deref() == Some(id.as_str()) {
                        this.confirm_rm = None;
                    }
                });
            }
            return;
        }
        let tracks: Vec<Track> = tracks.into_iter().filter(|t| !t.id.is_empty()).collect();
        if tracks.is_empty() {
            return;
        }
        let n = tracks.len().to_string();
        self.call("offline_download", json!({ "source": { "id": id, "kind": kind, "name": name, "cover": cover, "subtitle": subtitle }, "tracks": tracks }), cx, done);
        let msg = if liked { trf("Downloading {n} liked songs", &[("n", &n)]) } else { trf("Downloading {n} songs", &[("n", &n)]) };
        self.toast(msg, ToastKind::Info, 2600, cx);
    }

    /// Queue songs for MP3 export (they line up behind a running export).
    pub fn export_mp3(&mut self, tracks: Vec<Track>, folder: Option<String>, numbered: bool, cx: &mut Context<Self>) {
        let list: Vec<Track> = tracks.into_iter().filter(|t| !t.id.is_empty()).collect();
        if list.is_empty() {
            self.toast(tr("Nothing to export"), ToastKind::Info, 2200, cx);
            return;
        }
        let n = list.len() as u64;
        self.call::<String>("export_mp3", json!({ "tracks": list, "folder": folder, "numbered": numbered }), cx, move |this, r, cx| match r {
            Ok(dir) => {
                this.exp = Some(match this.exp.take() {
                    Some(mut e) if e.running => {
                        e.total += n;
                        e
                    }
                    _ => crate::app::ExportStatus { running: true, total: n, done: 0, skipped: 0, failed: 0, current: None, dir: Some(dir) },
                });
                this.toast(trf("Exporting {n} songs as MP3…", &[("n", &n.to_string())]), ToastKind::Info, 2600, cx);
            }
            Err(e) => this.fail(&e, "Couldn't start the MP3 export", cx),
        });
    }

    pub fn cancel_export(&mut self, cx: &mut Context<Self>) {
        self.call::<serde_json::Value>("export_cancel", json!({}), cx, |this, r, cx| match r {
            Ok(_) => {
                this.toast(tr("MP3 export cancelled"), ToastKind::Info, 2200, cx);
            }
            Err(e) => this.fail(&e, "Couldn't cancel the export", cx),
        });
    }

    pub fn export_running(&self) -> bool {
        self.exp.as_ref().map(|e| e.running).unwrap_or(false)
    }

    pub fn export_label(&self) -> String {
        match &self.exp {
            Some(e) if e.running => format!("{} · {}/{}", tr("Cancel"), e.done + e.skipped + e.failed, e.total),
            _ => tr("MP3"),
        }
    }

    pub fn render_library(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = ui::theme(cx);
        let q = self.filter_q.clone();
        let offline = self.off.offline;
        let lib = self.library.clone();
        let src_ids: std::collections::HashSet<String> = self.off.status.as_ref().map(|s| s.sources.iter().map(|x| x.id.clone()).collect()).unwrap_or_default();
        let (f_liked, f_pl, f_al, f_ar) = match &lib {
            Some(l) => {
                let liked: Vec<Track> = l.liked.iter().filter(|t| !offline || self.off.playable.contains(&t.id)).cloned().collect();
                let pls: Vec<_> = l.playlists.iter().filter(|p| !offline || src_ids.contains(&p.id)).cloned().collect();
                let als: Vec<_> = l.albums.iter().filter(|p| !offline || src_ids.contains(&p.id)).cloned().collect();
                (
                    filter_tracks(&liked, &q),
                    filter_named(&pls, &q, |p| p.name.clone()),
                    filter_named(&als, &q, |a| format!("{} {}", a.name, a.subtitle.clone().unwrap_or_default())),
                    if offline { vec![] } else { filter_named(&l.artists, &q, |a| a.name.clone()) },
                )
            }
            None => (vec![], vec![], vec![], vec![]),
        };

        // ---- .lib-head
        let mut title = div().flex().items_center().flex_none().child(ui::spaced(tr("Library"), 28., 36., 700., t.text, -0.025, cx));
        if self.auth.mock {
            title = title.child(
                div()
                    .ml(px(6. + 7.))
                    .px(px(5.))
                    .py(px(1.))
                    .rounded(px(4.))
                    .bg(t.accent_dim)
                    .child(ui::spaced(tr("Preview").to_uppercase(), 10., 14., 650., t.accent, 0.04, cx)),
            );
        }
        let mut head = div().flex().flex_wrap().items_center().gap_x(px(18.)).gap_y(px(14.)).mb(px(22.)).child(title);
        if self.auth.signed_in {
            let mut tools = div().flex().items_center().justify_end().gap(px(6.)).ml_auto().flex_grow(1.).flex_shrink(1.).flex_basis(px(220.)).min_w_0();
            let has = lib.as_ref().map(|l| !l.liked.is_empty() || !l.playlists.is_empty() || !l.albums.is_empty() || !l.artists.is_empty()).unwrap_or(false);
            if has {
                if let Some(fb) = self.lib_filter.clone() {
                    let count = format!("{} results", f_liked.len() + f_pl.len() + f_al.len() + f_ar.len());
                    fb.update(cx, |f, _| f.count = count);
                    tools = tools.child(div().flex_none().child(fb));
                }
            }
            tools = tools.child(
                IconBtn::new("lib-hist", "HistoryIcon", 18.)
                    .render(&t)
                    .tooltip(ui::tooltip(tr("History")))
                    .on_click(cx.listener(|this, _, _, cx| this.go(View::History, cx))),
            );
            if !offline {
                tools = tools.child(
                    IconBtn::new("lib-add", "Add01Icon", 18.)
                        .render(&t)
                        .tooltip(ui::tooltip(tr("New playlist")))
                        .child(ui::anchor("lib-add"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            let (x, y) = ui::anchor_rect("lib-add").map(|(l, _, _, b)| (l, b + 6.)).unwrap_or((0., 0.));
                            this.open_menu(
                                x,
                                y,
                                vec![
                                    MenuEntry::new(tr("New playlist"), |this, _, cx| this.open_new_playlist(None, cx)).icon("PlayListAddIcon"),
                                    MenuEntry::new(tr("Import playlist"), |this, _, cx| this.open_import(cx)).icon("Link01Icon"),
                                ],
                                cx,
                            );
                        })),
                );
            }
            head = head.child(tools);
        }
        let mut col = div().flex().flex_col().w_full().child(head);

        if !self.auth.signed_in {
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(14.))
                    .pt(px(48.))
                    .px(px(24.))
                    .pb(px(36.))
                    .child(gpui::img("logo.png").size(px(80.)).rounded(px(20.)))
                    .child(ui::txt(15., 22., 550., t.text_2).max_w(px(320.)).text_center().child(tr("Sign in to see your playlists, likes and albums")))
                    .child(ui::text_btn("lib-signin", tr("Sign in"), BtnStyle::Primary, false, &t).on_click(cx.listener(|this, _, _, cx| this.open_login(cx)))),
            );
            let recents = self.recents.clone();
            if !recents.is_empty() {
                col = col.child(div().mt(px(12.)).mb(px(12.)).child(ui::spaced(tr("Recently played"), 22., 28., 650., t.text, -0.02, cx)));
                col = col.child(self.render_tracks(&recents, play_table("lib-recents"), cx));
            }
            let likes = self.likes.clone();
            if !likes.is_empty() {
                col = col.child(div().mt(px(28.)).mb(px(12.)).child(ui::spaced(tr("Liked songs"), 22., 28., 650., t.text, -0.02, cx)));
                col = col.child(self.render_tracks(&likes, play_table("lib-likes"), cx));
            }
            return col.into_any_element();
        }

        if (self.lib_loading && lib.is_none()) || (self.lib_partial && lib.as_ref().map(|l| l.liked.is_empty()).unwrap_or(true)) {
            col = col.child(skeleton(Skel::Page, t.is_light()));
        }
        if !q.is_empty() && f_liked.is_empty() && f_pl.is_empty() && f_al.is_empty() && f_ar.is_empty() && lib.is_some() {
            col = col.child(div().py(px(28.)).px(px(4.)).text_color(t.text_2).text_size(px(14.)).child(format!("Nothing in your library matches “{q}”")));
        }
        if !f_pl.is_empty() {
            let mut cards = vec![];
            for (i, p) in f_pl.iter().enumerate() {
                let art = ui::playlist_cover(&p.id, &p.name, p.cover.as_deref(), &p.covers, 152., 8., cx);
                let (id1, c1, id2) = (p.id.clone(), p.cover.clone().or_else(|| p.covers.first().cloned()), p.id.clone());
                let play: Act = Rc::new(move |this, cx| this.play_playlist_id(&id1, c1.clone(), cx));
                let open: Act = Rc::new(move |this, cx| this.go(View::Playlist { playlist_id: id2.clone() }, cx));
                let sub = p.track_count.filter(|n| *n > 0).map(|n| n.to_string()).unwrap_or_default();
                let target = CollTarget { kind: "playlist".into(), id: p.id.clone(), title: p.name.clone(), cover: p.cover.clone(), subtitle: None };
                cards.push(
                    self.plain_card(format!("lpl{i}"), false, art, p.name.clone(), Some(sub), play, open, &t, cx)
                        .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| this.ctx_coll(e.position, target.clone(), cx)))
                        .into_any_element(),
                );
            }
            col = col.child(self.lib_shelf("lib-pl", tr("Playlists"), cards, cx));
        }
        if !f_al.is_empty() {
            let mut cards = vec![];
            for (i, a) in f_al.iter().enumerate() {
                let art = ui::cover(CoverOpts { src: a.cover.as_deref(), w: 152., h: 152., radius: 8., round: false, video_id: None }, cx);
                let (id1, c1, id2) = (a.id.clone(), a.cover.clone(), a.id.clone());
                let play: Act = Rc::new(move |this, cx| this.play_album_id(&id1, c1.clone(), cx));
                let open: Act = Rc::new(move |this, cx| this.go(View::Album { album_id: id2.clone() }, cx));
                let target = CollTarget { kind: "album".into(), id: a.id.clone(), title: a.name.clone(), cover: a.cover.clone(), subtitle: a.subtitle.clone() };
                cards.push(
                    self.plain_card(format!("lal{i}"), false, art, a.name.clone(), Some(a.subtitle.clone().unwrap_or_default()), play, open, &t, cx)
                        .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| this.ctx_coll(e.position, target.clone(), cx)))
                        .into_any_element(),
                );
            }
            col = col.child(self.lib_shelf("lib-al", tr("Albums"), cards, cx));
        }
        if !f_ar.is_empty() {
            let mut cards = vec![];
            for (i, a) in f_ar.iter().enumerate() {
                let art = ui::cover(CoverOpts { src: a.cover.as_deref(), w: 132., h: 132., radius: 66., round: true, video_id: None }, cx);
                let (id1, c1, id2) = (a.id.clone(), a.cover.clone(), a.id.clone());
                let play: Act = Rc::new(move |this, cx| this.play_artist_id(&id1, c1.clone(), cx));
                let open: Act = Rc::new(move |this, cx| this.go_artist(&id2, cx));
                let target = CollTarget { kind: "artist".into(), id: a.id.clone(), title: a.name.clone(), cover: a.cover.clone(), subtitle: None };
                cards.push(
                    self.plain_card(format!("lar{i}"), true, art, a.name.clone(), None, play, open, &t, cx)
                        .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| this.ctx_coll(e.position, target.clone(), cx)))
                        .into_any_element(),
                );
            }
            col = col.child(self.lib_shelf("lib-ar", tr("Artists"), cards, cx));
        }
        if !f_liked.is_empty() {
            let total = lib.as_ref().map(|l| l.liked.len()).unwrap_or(0);
            let mut h = tr("Liked");
            if !q.is_empty() {
                h = format!("{h} · {}", trf("{a} of {b}", &[("a", &f_liked.len().to_string()), ("b", &total.to_string())]));
            }
            let mut lh = div().flex().items_center().gap(px(14.)).mt(px(8.)).mb(px(12.)).child(ui::spaced(h, 22., 28., 650., t.text, -0.02, cx));
            let ls = self.source_info("liked");
            if !offline || ls.is_some() {
                let (ic, label) = match &ls {
                    None => ("Download04Icon", tr("Download")),
                    Some(s) if s.done >= s.total => ("CheckmarkCircle02Icon", tr("Downloaded")),
                    Some(s) => ("Cancel01Icon", format!("Cancel · {}/{}", s.done, s.total)),
                };
                let liked_all = lib.as_ref().map(|l| l.liked.clone()).unwrap_or_default();
                lh = lh.child(ui::text_btn_ex("liked-dl", Some(ic), label, BtnStyle::Ghost, true, &t).on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_download("liked".into(), "liked", "Liked songs", None, None, liked_all.clone(), true, cx)
                })));
                let running = self.export_running();
                let all = lib.as_ref().map(|l| l.liked.clone()).unwrap_or_default();
                let tip = if running { tr("Cancel MP3 export") } else { tr("Save every song as an MP3 file in your Music folder") };
                lh = lh.child(
                    ui::text_btn_ex("liked-mp3", Some(if running { "Cancel01Icon" } else { "MusicNote01Icon" }), self.export_label(), BtnStyle::Ghost, true, &t)
                        .tooltip(ui::tooltip(tip))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.export_running() {
                                this.cancel_export(cx)
                            } else {
                                this.export_mp3(all.clone(), Some("Liked songs".into()), false, cx)
                            }
                        })),
                );
            }
            col = col.child(lh);
            let shown: Vec<Track> = if self.liked_all { f_liked.clone() } else { f_liked.iter().take(LIKED_PREVIEW).cloned().collect() };
            let full = Rc::new(f_liked.clone());
            let mut o = play_table("lib-liked");
            o.on_play = Rc::new(move |this: &mut Tarn, i, _, cx| this.play_tracks(&full, i, None, cx));
            col = col.child(self.render_tracks(&shown, o, cx));
            if f_liked.len() > LIKED_PREVIEW {
                let label = if self.liked_all { tr("Show fewer") } else { trf("Show all {n} songs", &[("n", &f_liked.len().to_string())]) };
                col = col.child(
                    div().flex().mt(px(14.)).child(ui::text_btn("liked-more", label, BtnStyle::Ghost, false, &t).on_click(cx.listener(|this, _, _, cx| {
                        this.liked_all = !this.liked_all;
                        cx.notify();
                    }))),
                );
            }
        }
        col.into_any_element()
    }
}

#[allow(dead_code)]
fn _ids(_: SharedString) {}
