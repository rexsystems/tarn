//! `view.id === 'artist'` in App.svelte: hero, top songs, albums, singles,
//! videos, featured playlists and similar artists.

use std::rc::Rc;

use gpui::{div, img, prelude::*, px, AnyElement, Context, MouseButton, ObjectFit, SharedString};
use serde_json::json;
use tarn_lib::models::{ArtistPage, PlaylistCard};

use crate::app::{CollTarget, Tarn, View};
use crate::covers::{CoverState, Covers};
use crate::i18n::{tr, trf};
use crate::pages::library::play_table;
use crate::pages::shelf::Act;
use crate::pages::skeleton::{skeleton, Skel};
use crate::theme::Theme;
use crate::ui::{self, BtnStyle, CoverOpts};

/// format.ts `fmtCount`.
pub fn fmt_count(n: u64) -> String {
    let f = |v: f64, s: &str| {
        let t = format!("{v:.1}");
        format!("{}{s}", t.strip_suffix(".0").unwrap_or(&t))
    };
    if n >= 1_000_000_000 {
        f(n as f64 / 1e9, "B")
    } else if n >= 1_000_000 {
        f(n as f64 / 1e6, "M")
    } else if n >= 1_000 {
        f(n as f64 / 1e3, "K")
    } else {
        n.to_string()
    }
}

/// `.hero` backdrop: `<Cover class="hero-bg">` stretched over the header
/// with object-fit: cover.
pub fn hero_bg(src: &str, w: f32, h: f32, cx: &mut gpui::App) -> AnyElement {
    let t = ui::theme(cx);
    let covers = cx.global::<Covers>().clone();
    match covers.get(src, w, h, None, cx) {
        CoverState::Ready(p) => img(p.to_path_buf()).absolute().inset_0().size_full().object_fit(ObjectFit::Cover).into_any_element(),
        CoverState::Loading => ui::shimmer(0., t.is_light()).absolute().inset_0().size_full().into_any_element(),
        CoverState::Failed => div().absolute().inset_0().bg(t.bg_elev).into_any_element(),
    }
}

/// `.hero-shade`: linear-gradient(to top, .94 0%, .45 45%, .2 100%), as two
/// stacked two-stop bands (GPUI gradients take two stops).
pub fn hero_shade() -> gpui::Div {
    let c = |a: f32| crate::theme::rgba8(12, 11, 10, a);
    let band = |a0: f32, a1: f32| div().w_full().bg(gpui::linear_gradient(0., gpui::linear_color_stop(c(a0), 0.), gpui::linear_color_stop(c(a1), 1.)));
    div()
        .absolute()
        .inset_0()
        .flex()
        .flex_col()
        .child(band(0.45, 0.2).h(gpui::relative(0.55)))
        .child(band(0.94, 0.45).h(gpui::relative(0.45)))
}

impl Tarn {
    pub fn render_artist(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = ui::theme(cx);
        let mut col = div().flex().flex_col().w_full();
        let Some(a) = self.artist.clone() else {
            if self.loading {
                col = col.child(skeleton(Skel::Artist, t.is_light()));
            }
            return col.into_any_element();
        };
        col = col.child(self.artist_hero(&a, &t, cx));

        let head = |s: &str, top: f32, cx: &mut Context<Self>| div().mt(px(top)).mb(px(12.)).child(ui::spaced(tr(s), 22., 28., 650., t.text, -0.02, cx));
        if !a.tracks.is_empty() {
            col = col.child(head("Top songs", 0., cx));
            let all = Rc::new(a.tracks.clone());
            let mut o = play_table(&format!("artist-top-{}", a.id));
            o.on_play = Rc::new(move |this: &mut Tarn, i, _, cx| this.play_tracks(&all, i, None, cx));
            col = col.child(self.render_tracks(&a.tracks, o, cx));
        }
        if !a.albums.is_empty() {
            col = col.child(head("Albums", 28., cx));
            let cards = self.album_cards("ara", &a.albums, &t, cx);
            col = col.child(self.plain_row("artist-albums", cards));
        }
        if !a.singles.is_empty() {
            col = col.child(head("Singles", 28., cx));
            let cards = self.album_cards("ars", &a.singles, &t, cx);
            col = col.child(self.plain_row("artist-singles", cards));
        }
        if !a.videos.is_empty() {
            col = col.child(head("Videos", 28., cx));
            let all = Rc::new(a.videos.clone());
            let mut o = play_table(&format!("artist-videos-{}", a.id));
            o.show_album = false;
            o.on_play = Rc::new(move |this: &mut Tarn, i, _, cx| this.play_tracks(&all, i, None, cx));
            col = col.child(self.render_tracks(&a.videos, o, cx));
        }
        if !a.playlists.is_empty() {
            col = col.child(head("Featured", 28., cx));
            let mut cards = vec![];
            for (i, p) in a.playlists.iter().enumerate() {
                let art = ui::playlist_cover(&p.id, &p.name, p.cover.as_deref(), &p.covers, 152., 8., cx);
                let id = p.id.clone();
                let open: Act = Rc::new(move |this, cx| this.go(View::Playlist { playlist_id: id.clone() }, cx));
                let target = CollTarget { kind: "playlist".into(), id: p.id.clone(), title: p.name.clone(), cover: p.cover.clone(), subtitle: None };
                cards.push(self.open_card(format!("arp{i}"), false, art, p.name.clone(), open, target, &t, cx).into_any_element());
            }
            col = col.child(self.plain_row("artist-playlists", cards));
        }
        if !a.similar.is_empty() {
            col = col.child(head("Similar artists", 28., cx));
            let mut cards = vec![];
            for (i, s) in a.similar.iter().enumerate() {
                let art = ui::cover(CoverOpts { src: s.cover.as_deref(), w: 132., h: 132., radius: 66., round: true, video_id: None }, cx);
                let id = s.id.clone();
                let open: Act = Rc::new(move |this, cx| this.go(View::Artist { artist_id: id.clone() }, cx));
                let target = CollTarget { kind: "artist".into(), id: s.id.clone(), title: s.name.clone(), cover: s.cover.clone(), subtitle: None };
                cards.push(self.open_card(format!("arsim{i}"), true, art, s.name.clone(), open, target, &t, cx).into_any_element());
            }
            col = col.child(self.plain_row("artist-similar", cards));
        }
        col.into_any_element()
    }

    fn artist_hero(&mut self, a: &ArtistPage, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut hero = div().relative().min_h(px(320.)).mt(px(-28.)).mx(px(-32.)).mb(px(28.)).flex().items_end().overflow_hidden();
        if let Some(src) = a.header.as_deref().or(a.cover.as_deref()).filter(|s| !s.is_empty()) {
            hero = hero.child(hero_bg(src, 1240., 320., cx));
        }
        hero = hero.child(hero_shade());

        let cover = div()
            .flex_none()
            .size(px(200.))
            .rounded(px(100.))
            .bg(t.bg_elev)
            .shadow(vec![ui::shadow(0., 12., 40., if t.is_light() { crate::theme::black_a(0.16) } else { crate::theme::black_a(0.45) })])
            .child(ui::cover(CoverOpts { src: a.cover.as_deref(), w: 200., h: 200., radius: 100., round: true, video_id: None }, cx));

        let mut meta = div()
            .min_w_0()
            .pb(px(4.))
            .child(div().mb(px(8.)).child(ui::spaced(tr("Artist").to_uppercase(), 12., 16., 600., t.text_2, 0.06, cx)))
            .child(ui::spaced(a.name.clone(), 48., 52., 750., t.text, -0.03, cx));
        if let Some(n) = a.subscribers.filter(|n| *n > 0) {
            meta = meta.child(ui::txt(15., 22., 400., t.text_2).mt(px(8.)).child(trf("{n} subscribers", &[("n", &fmt_count(n))])));
        }

        let tracks = Rc::new(a.tracks.clone());
        let mut acts = div().flex().flex_wrap().items_center().gap(px(10.)).mt(px(20.));
        let tr1 = tracks.clone();
        acts = acts.child(
            ui::text_btn_ex("ar-play", Some("PlayIcon"), tr("Play"), BtnStyle::Primary, false, t)
                .on_click(cx.listener(move |this, _, _, cx| this.play_tracks(&tr1, 0, None, cx))),
        );
        let tr2 = tracks.clone();
        acts = acts.child(
            ui::text_btn_ex("ar-shuffle", Some("ShuffleIcon"), tr("Shuffle"), BtnStyle::Ghost, false, t).on_click(cx.listener(move |this, _, _, cx| {
                this.play_tracks(&tr2, 0, None, cx);
                this.send("set_shuffle", json!({ "on": true }), cx);
            })),
        );
        if let Some(rid) = a.radio_id.clone() {
            acts = acts.child(
                ui::text_btn_ex("ar-radio", Some("Radio02Icon"), tr("Radio"), BtnStyle::Ghost, false, t)
                    .on_click(cx.listener(move |this, _, _, cx| this.send_or_fail("start_artist_radio", json!({ "radioId": rid }), "Couldn't start radio", cx))),
            );
        }
        if self.auth.signed_in {
            let on = a.subscribed;
            let id = a.id.clone();
            acts = acts.child(
                ui::text_btn("ar-sub", if on { tr("Subscribed") } else { tr("Subscribe") }, if on { BtnStyle::GhostOn } else { BtnStyle::Ghost }, false, t)
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_subscribe(id.clone(), cx))),
            );
        }
        meta = meta.child(acts);

        let inner = div().relative().w_full().p(px(32.)).flex().items_end().gap(px(24.)).child(cover).child(meta);
        hero.child(inner).into_any_element()
    }

    fn toggle_subscribe(&mut self, id: String, cx: &mut Context<Self>) {
        if self.need_account("subscribe", cx) {
            return;
        }
        let Some(a) = self.artist.as_mut().filter(|a| a.id == id) else { return };
        let on = !a.subscribed;
        a.subscribed = on;
        cx.notify();
        self.call::<serde_json::Value>("subscribe_artist", json!({ "id": id, "on": on }), cx, move |this, r, cx| {
            if let Err(e) = r {
                if let Some(a) = this.artist.as_mut().filter(|a| a.id == id) {
                    a.subscribed = !on;
                }
                this.fail(&e, "Couldn't subscribe", cx);
            }
        });
    }

    /// Album / single cards: the art plays the album, the caption opens it.
    fn album_cards(&mut self, key: &str, list: &[PlaylistCard], t: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut cards = vec![];
        for (i, a) in list.iter().enumerate() {
            let sub = a.year.map(|y| y.to_string()).filter(|s| !s.is_empty() && s != "0").or_else(|| a.album_type.clone()).unwrap_or_default();
            let art = ui::cover(CoverOpts { src: a.cover.as_deref(), w: 152., h: 152., radius: 8., round: false, video_id: None }, cx);
            let (id1, c1, id2) = (a.id.clone(), a.cover.clone(), a.id.clone());
            let play: Act = Rc::new(move |this, cx| this.play_album_id(&id1, c1.clone(), cx));
            let open: Act = Rc::new(move |this, cx| this.go(View::Album { album_id: id2.clone() }, cx));
            let target = CollTarget { kind: "album".into(), id: a.id.clone(), title: a.name.clone(), cover: a.cover.clone(), subtitle: a.subtitle.clone() };
            let card = self
                .plain_card(format!("{key}{i}"), false, art, a.name.clone(), Some(sub), play, open, t, cx)
                .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| this.ctx_coll(e.position, target.clone(), cx)));
            cards.push(card.into_any_element());
        }
        cards
    }

    /// `<button class="card">`: the whole card opens; no play overlay.
    #[allow(clippy::too_many_arguments)]
    pub fn open_card(&mut self, id: String, artist: bool, art: AnyElement, title: String, on_open: Act, target: CollTarget, t: &Theme, _cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let (cw, aw) = if artist { (148., 132.) } else { (168., 152.) };
        let r = if artist { aw / 2. } else { 8. };
        let hov = t.bg_hover;
        let tc = t.text;
        let ca = div()
            .id(SharedString::from(format!("{id}-t")))
            .group("ca")
            .w_full()
            .min_w_0()
            .mt(px(10.))
            .child(ui::clamp2(ui::txt(13., 18., 600., tc)).group_hover("ca", |s| s.underline()).child(title));
        div()
            .id(SharedString::from(id))
            .flex_none()
            .w(px(cw))
            .overflow_hidden()
            .p(px(8.))
            .rounded(px(12.))
            .cursor_pointer()
            .hover(move |s| s.bg(hov))
            .on_click(_cx.listener(move |this, _, _, cx| on_open(this, cx)))
            .on_mouse_down(MouseButton::Right, _cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| this.ctx_coll(e.position, target.clone(), cx)))
            .child(div().relative().flex_none().size(px(aw)).rounded(px(r)).overflow_hidden().bg(t.bg_elev).child(art))
            .child(ca)
    }
}
