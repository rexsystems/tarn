//! `view.id === 'search'` of App.svelte: tabs, top result, songs table and
//! card rows.

use std::rc::Rc;

use gpui::{div, prelude::*, px, AnyElement, Context, MouseButton, SharedString};
use tarn_lib::models::{PlaylistCard, Track};

use crate::actions::item_to_track;
use crate::app::{SearchTab, Tarn, View};
use crate::i18n::{tr, trf};
use crate::pages::shelf::{play_ov, Act};
use crate::pages::skeleton::{skeleton, Skel};
use crate::pages::tracktable::TableOpts;
use crate::theme::{hex, Theme};
use crate::ui::{self, icon, BtnStyle, CoverOpts};

const TABS: [(SearchTab, &str); 8] = [
    (SearchTab::Top, "Top"),
    (SearchTab::Songs, "Songs"),
    (SearchTab::Videos, "Videos"),
    (SearchTab::Albums, "Albums"),
    (SearchTab::Artists, "Artists"),
    (SearchTab::Playlists, "Playlists"),
    (SearchTab::Community, "Community"),
    (SearchTab::Podcasts, "Podcasts"),
];

pub fn song_table(id: &str) -> TableOpts {
    TableOpts::new(
        id,
        Rc::new(|this: &mut Tarn, i, all: Vec<Track>, cx| this.play_song(&all, i, cx)),
        Rc::new(|this: &mut Tarn, pos, t, _, cx| this.context_track(pos, t, cx)),
    )
}

impl Tarn {
    pub fn render_search(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = ui::theme(cx);
        let mut col = div().flex().flex_col().w_full();
        if !self.search_q.is_empty() {
            let q = self.search_q.clone();
            col = col.child(self.page_title(trf("Results for “{q}”", &[("q", &q)]), cx).mb(px(4.)));
        }
        let Some(res) = self.results.clone() else {
            if self.loading {
                return col.child(skeleton(Skel::Search, t.is_light())).into_any_element();
            }
            return col
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap(px(6.))
                        .pt(px(36.))
                        .px(px(8.))
                        .pb(px(16.))
                        .text_color(t.text_2)
                        .child(div().mb(px(8.)).text_color(t.text_3).child(icon("Search01Icon", 28.)))
                        .child(ui::spaced(tr("Find songs, artists, albums"), 18., 24., 650., t.text, -0.01, cx))
                        .child(ui::txt(13., 18., 400., t.text_3).child(tr("Type above, or press / from anywhere."))),
                )
                .into_any_element();
        };
        let tab = self.search_tab;
        // Spotify has no music videos, community playlists or podcasts here.
        let spotify = self.results.as_ref().is_some_and(|r| {
            r.songs.iter().map(|t| &t.id).chain(r.albums.iter().map(|a| &a.id)).chain(r.artists.iter().map(|a| &a.id)).any(|id| tarn_lib::spotify::is_spotify(id))
        });

        // ---- tabs
        let mut tabs = div().id("search-tabs").flex().gap(px(4.)).pt(px(8.)).pb(px(20.)).overflow_x_scroll().restrict_scroll_to_axis();
        for (id, label) in TABS {
            if spotify && matches!(id, SearchTab::Videos | SearchTab::Community | SearchTab::Podcasts) {
                continue;
            }
            let on = id == tab;
            let (hb, ht) = (t.bg_hover, t.text);
            let mut b = div()
                .id(SharedString::from(format!("stab-{label}")))
                .flex()
                .flex_none()
                .items_center()
                .h(px(40.))
                .px(px(16.))
                .rounded(px(20.))
                .text_size(px(14.))
                .font_family(ui::fam(14.))
                .line_height(px(20.))
                .font_weight(ui::fw(550.))
                .cursor_pointer()
                .child(tr(label))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.search_tab = id;
                    this.main_scroll.set_offset(gpui::point(px(0.), px(0.)));
                    cx.notify();
                }));
            b = if on { b.bg(t.bg_active).text_color(t.text) } else { b.text_color(t.text_2).hover(move |s| s.bg(hb).text_color(ht)) };
            tabs = tabs.child(b);
        }
        col = col.child(tabs);

        // ---- top result
        if tab == SearchTab::Top {
            if let Some(top) = res.top.clone() {
                col = col.child(self.top_card(top, &t, cx));
            }
        }
        // ---- songs / videos
        if matches!(tab, SearchTab::Top | SearchTab::Songs) {
            if tab == SearchTab::Top {
                col = col.child(div().mb(px(12.)).child(ui::spaced(tr("Songs"), 22., 28., 650., t.text, -0.02, cx)));
            }
            let o = song_table(&format!("search-songs-{}", self.search_q));
            col = col.child(self.render_tracks(&res.songs, o, cx));
        }
        if tab == SearchTab::Videos {
            let mut o = song_table(&format!("search-videos-{}", self.search_q));
            o.show_album = false;
            col = col.child(self.render_tracks(&res.videos, o, cx));
        }
        let head = |s: &str, cx: &mut Context<Self>| div().mt(px(28.)).mb(px(12.)).child(ui::spaced(tr(s), 22., 28., 650., t.text, -0.02, cx));
        // ---- albums
        if matches!(tab, SearchTab::Top | SearchTab::Albums) && !res.albums.is_empty() {
            if tab == SearchTab::Top {
                col = col.child(head("Albums", cx));
            }
            let mut cards = vec![];
            for (i, a) in res.albums.iter().enumerate() {
                let mut sub = a.subtitle.clone().filter(|s| !s.is_empty()).or_else(|| a.album_type.clone()).unwrap_or_default();
                if let Some(y) = a.year {
                    sub.push_str(&format!(" · {y}"));
                }
                let art = ui::cover(CoverOpts { src: a.cover.as_deref(), w: 152., h: 152., radius: 8., round: false, video_id: None }, cx);
                let (id1, c1, id2) = (a.id.clone(), a.cover.clone(), a.id.clone());
                let play: Act = Rc::new(move |this, cx| this.play_album_id(&id1, c1.clone(), cx));
                let open: Act = Rc::new(move |this, cx| this.go(View::Album { album_id: id2.clone() }, cx));
                cards.push(self.plain_card(format!("sal{i}"), false, art, a.name.clone(), Some(sub), play, open, &t, cx).into_any_element());
            }
            col = col.child(self.plain_row("search-albums", cards));
        }
        // ---- artists
        if matches!(tab, SearchTab::Top | SearchTab::Artists) && !res.artists.is_empty() {
            if tab == SearchTab::Top {
                col = col.child(head("Artists", cx));
            }
            let mut cards = vec![];
            for (i, a) in res.artists.iter().enumerate() {
                let art = ui::cover(CoverOpts { src: a.cover.as_deref(), w: 132., h: 132., radius: 66., round: true, video_id: None }, cx);
                let (id1, c1, id2) = (a.id.clone(), a.cover.clone(), a.id.clone());
                let play: Act = Rc::new(move |this, cx| this.play_artist_id(&id1, c1.clone(), cx));
                let open: Act = Rc::new(move |this, cx| this.go_artist(&id2, cx));
                cards.push(self.plain_card(format!("sar{i}"), true, art, a.name.clone(), None, play, open, &t, cx).into_any_element());
            }
            col = col.child(self.plain_row("search-artists", cards));
        }
        // ---- playlists / community
        if matches!(tab, SearchTab::Top | SearchTab::Playlists) && !res.playlists.is_empty() {
            if tab == SearchTab::Top {
                col = col.child(head("Playlists", cx));
            }
            let cards = self.playlist_cards("spl", &res.playlists, &t, cx);
            col = col.child(self.plain_row("search-playlists", cards));
        }
        if tab == SearchTab::Community {
            let cards = self.playlist_cards("scm", &res.community, &t, cx);
            col = col.child(self.plain_row("search-community", cards));
        }
        // ---- podcasts: only on their own tab, never mixed into music
        if tab == SearchTab::Podcasts {
            if res.podcasts.is_empty() && res.episodes.is_empty() {
                col = col.child(ui::txt(14., 20., 400., t.text_2).py(px(28.)).px(px(4.)).child(tr("No podcasts found")));
            }
            if !res.podcasts.is_empty() {
                col = col.child(div().mb(px(12.)).child(ui::spaced(tr("Shows"), 22., 28., 650., t.text, -0.02, cx)));
                let cards = self.playlist_cards("spod", &res.podcasts, &t, cx);
                col = col.child(self.plain_row("search-podcasts", cards));
            }
            if !res.episodes.is_empty() {
                col = col.child(head("Episodes", cx));
                let mut o = song_table(&format!("search-episodes-{}", self.search_q));
                // The album column would hold the release date: leave it out.
                o.show_album = false;
                // Play the episode (and the ones listed after it), with no
                // song radio queued behind.
                o.on_play = Rc::new(|this: &mut Tarn, i, list: Vec<Track>, cx| this.play_tracks(&list, i, None, cx));
                col = col.child(self.render_tracks(&res.episodes, o, cx));
            }
        }
        col.into_any_element()
    }

    pub fn playlist_cards(&mut self, key: &str, list: &[PlaylistCard], t: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut cards = vec![];
        for (i, p) in list.iter().enumerate() {
            let art = ui::playlist_cover(&p.id, &p.name, p.cover.as_deref(), &p.covers, 152., 8., cx);
            let (id1, c1, id2) = (p.id.clone(), p.cover.clone().or_else(|| p.covers.first().cloned()), p.id.clone());
            let play: Act = Rc::new(move |this, cx| this.play_playlist_id(&id1, c1.clone(), cx));
            let open: Act = Rc::new(move |this, cx| this.go(View::Playlist { playlist_id: id2.clone() }, cx));
            cards.push(self.plain_card(format!("{key}{i}"), false, art, p.name.clone(), Some(p.subtitle.clone().unwrap_or_default()), play, open, t, cx).into_any_element());
        }
        cards
    }

    fn top_card(&mut self, top: tarn_lib::models::ShelfItem, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let artist = top.kind == "artist";
        let is_track = top.kind == "track" || top.kind == "video";
        let r = if artist { 80. } else { 8. };
        let it = top.clone();
        let art = div()
            .id("top-art")
            .relative()
            .flex_none()
            .size(px(160.))
            .rounded(px(r))
            .overflow_hidden()
            .bg(t.bg_elev)
            .cursor_pointer()
            .tooltip(ui::tooltip(tr("Play")))
            .on_click(cx.listener(move |this, _, _, cx| {
                if it.kind == "track" || it.kind == "video" {
                    this.play_one(&item_to_track(&it), cx)
                } else {
                    this.play_collection(it.clone(), false, cx)
                }
            }))
            .child(ui::cover(CoverOpts { src: top.cover.as_deref(), w: 160., h: 160., radius: r, round: artist, video_id: if is_track { Some(&top.id) } else { None } }, cx))
            .child(play_ov(40., r, "top-card"));
        let sub = top.subtitle.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| top.artists.join(", "));
        let ttl: AnyElement = if top.title.chars().count() <= 22 {
            ui::spaced(top.title.clone(), 28., 34., 700., t.text, -0.025, cx).into_any_element()
        } else {
            ui::txt(28., 34., 700., t.text).group_hover("top-meta", |s| s.underline()).child(top.title.clone()).into_any_element()
        };
        let it2 = top.clone();
        let meta = div()
            .id("top-meta")
            .group("top-meta")
            .w_full()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.open_item(&it2, cx)))
            .child(div().mb(px(6.)).child(ui::spaced(top.kind.to_uppercase(), 12., 16., 600., t.text_3, 0.06, cx)))
            .child(ttl)
            .child(ui::txt(14., 20., 400., t.text_2).mt(px(6.)).child(sub));
        let mut acts = div().flex().flex_wrap().gap(px(8.)).mt(px(16.));
        if is_track {
            let (a, b, c) = (top.clone(), top.clone(), top.id.clone());
            acts = acts
                .child(ui::text_btn_ex("top-play", Some("PlayIcon"), tr("Play"), BtnStyle::Primary, false, t).on_click(cx.listener(move |this, _, _, cx| this.play_one(&item_to_track(&a), cx))))
                .child(ui::text_btn_ex("top-shuf", Some("ShuffleIcon"), tr("Shuffle"), BtnStyle::Ghost, false, t).on_click(cx.listener(move |this, _, _, cx| this.play_top_shuffled(&b, cx))))
                .child(ui::text_btn_ex("top-radio", Some("Radio02Icon"), tr("Radio"), BtnStyle::Ghost, false, t).on_click(cx.listener(move |this, _, _, cx| this.start_radio(Some(c.clone()), cx))));
        } else {
            let (a, b, c) = (top.clone(), top.clone(), top.clone());
            acts = acts
                .child(ui::text_btn_ex("top-play", Some("PlayIcon"), tr("Play"), BtnStyle::Primary, false, t).on_click(cx.listener(move |this, _, _, cx| this.play_collection(a.clone(), false, cx))))
                .child(ui::text_btn_ex("top-shuf", Some("ShuffleIcon"), tr("Shuffle"), BtnStyle::Ghost, false, t).on_click(cx.listener(move |this, _, _, cx| this.play_collection(b.clone(), true, cx))))
                .child(ui::text_btn("top-open", tr("Open"), BtnStyle::Ghost, false, t).on_click(cx.listener(move |this, _, _, cx| this.open_item(&c, cx))));
        }
        let it3 = top.clone();
        let hb = hex(0x1d1c1a);
        div()
            .id("top-card")
            .group("top-card")
            .flex()
            .items_center()
            .gap(px(20.))
            .p(px(16.))
            .bg(t.bg_elev)
            .hover(move |s| s.bg(hb))
            .rounded(px(14.))
            .mb(px(28.))
            .w_full()
            .max_w(px(640.))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| this.context_item(e.position, it3.clone(), cx)))
            .child(art)
            .child(div().flex_1().min_w_0().child(meta).child(acts))
            .into_any_element()
    }
}
