//! Ctrl+K (CommandPalette.svelte, palette.ts): one field for songs, playlists,
//! pages, settings and actions.

use std::rc::Rc;

use gpui::{div, prelude::*, px, AnyElement, Context, Entity, MouseButton, ScrollHandle, Window};
use serde_json::json;
use tarn_lib::models::{Settings, Track};

use crate::app::{Tarn, View};
use crate::ctxmenu::bare_id;
use crate::filter::norm;
use crate::i18n::{tr, trf};
use crate::input::{InputEvent, TextInput};
use crate::store;
use crate::theme::rgba8;
use crate::ui::{self, icon, CoverOpts};

const RECENT_KEY: &str = "tarn.palette.recent";

type Run = Rc<dyn Fn(&mut Tarn, &mut Context<Tarn>)>;

#[derive(Clone)]
struct Cmd {
    id: String,
    label: String,
    /// Small text on the right ("Settings", "On").
    hint: String,
    icon: &'static str,
    /// Extra words that find it, never shown.
    keywords: String,
    /// Only offered once something is typed (playlists, albums...).
    on_type: bool,
    run: Run,
}

#[derive(Clone)]
enum Row {
    Cmd(Cmd),
    Song(usize),
    /// Search for the typed text on YouTube Music.
    All,
}

pub struct PaletteUi {
    pub open: bool,
    /// Put the keyboard back on the app after closing.
    refocus: bool,
    focus: bool,
    /// A dialog was up on the last frame.
    had_dialog: bool,
    input: Entity<TextInput>,
    cmds: Vec<Cmd>,
    rows: Vec<Row>,
    songs: Vec<Track>,
    active: usize,
    busy: bool,
    gen: u64,
    scroll: ScrollHandle,
}

/// 0 = no match; higher is better. Every typed word has to be found.
fn score(query: &str, label: &str, keywords: &str) -> f32 {
    let (q, l) = (norm(query), norm(label));
    if q.is_empty() || l == q {
        return 100.;
    }
    let long = (l.chars().count() as f32 / 10.).min(10.);
    if l.starts_with(&q) {
        return 80. - long;
    }
    let kw = norm(keywords);
    let (words, mut total) = (q.split(' ').count() as f32, 0.);
    for w in q.split(' ') {
        total += if l.split(' ').any(|x| x.starts_with(w)) {
            60.
        } else if l.contains(w) {
            40.
        } else if kw.split(' ').any(|x| x.starts_with(w)) {
            30.
        } else {
            return 0.;
        };
    }
    total / words - long
}

fn find(query: &str, cmds: &[Cmd], max: usize) -> Vec<Cmd> {
    let mut hits: Vec<(f32, &Cmd)> = cmds.iter().map(|c| (score(query, &c.label, &c.keywords), c)).filter(|x| x.0 > 0.).collect();
    hits.sort_by(|a, b| b.0.total_cmp(&a.0));
    hits.into_iter().take(max).map(|x| x.1.clone()).collect()
}

impl Tarn {
    pub fn init_palette(cx: &mut Context<Self>) -> PaletteUi {
        let input = cx.new(|cx| {
            let mut i = TextInput::new("", cx);
            i.font_size = 16.;
            i.line_height = 22.;
            i
        });
        cx.subscribe(&input, |this: &mut Self, _, ev: &InputEvent, cx| match ev {
            InputEvent::Changed(_) => this.pal_typed(cx),
            InputEvent::Submit | InputEvent::CtrlSubmit => this.pal_run(this.pal.active, cx),
            InputEvent::Escape => this.close_palette(cx),
            InputEvent::Up => this.pal_move(false, cx),
            InputEvent::Down => this.pal_move(true, cx),
            _ => {}
        })
        .detach();
        PaletteUi {
            open: false,
            refocus: false,
            focus: false,
            had_dialog: false,
            input,
            cmds: vec![],
            rows: vec![],
            songs: vec![],
            active: 0,
            busy: false,
            gen: 0,
            scroll: ScrollHandle::new(),
        }
    }

    pub fn toggle_palette(&mut self, cx: &mut Context<Self>) {
        if self.pal.open {
            return self.close_palette(cx);
        }
        self.close_menu(cx);
        self.acct_menu = None;
        self.close_popovers(cx);
        self.ll_close(cx);
        let t = ui::theme(cx);
        self.pal.input.update(cx, |i, cx| {
            i.set_placeholder(tr("Search songs, playlists, settings…"));
            i.color = t.text;
            i.cursor_color = t.text;
            i.placeholder_color = t.text_3;
            i.set_value("", cx);
        });
        self.pal.open = true;
        self.pal.focus = true;
        self.pal.cmds = self.pal_commands();
        self.pal_typed(cx);
    }

    pub fn close_palette(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.pal.open) {
            self.pal.gen += 1;
            self.pal.refocus = true;
            self.pal.cmds.clear();
            self.pal.rows.clear();
            cx.notify();
        }
    }

    fn pal_query(&self, cx: &Context<Self>) -> String {
        self.pal.input.read(cx).value().trim().to_string()
    }

    fn pal_move(&mut self, down: bool, cx: &mut Context<Self>) {
        let n = self.pal.rows.len();
        if n > 0 {
            self.pal.active = (self.pal.active + if down { 1 } else { n - 1 }) % n;
            self.pal.scroll.scroll_to_item(self.pal.active);
            cx.notify();
        }
    }

    fn pal_typed(&mut self, cx: &mut Context<Self>) {
        let q = self.pal_query(cx);
        self.pal.gen += 1;
        self.pal.active = 0;
        self.pal.scroll.scroll_to_item(0);
        let ask = !q.is_empty() && !self.off.offline;
        self.pal.busy = ask;
        if !ask {
            self.pal.songs.clear();
        }
        self.pal_rows(&q);
        cx.notify();
        if !ask {
            return;
        }
        let my = self.pal.gen;
        self.after(200, cx, move |this, cx| {
            if this.pal.gen != my {
                return;
            }
            this.call::<Vec<Track>>("search_tracks", json!({ "query": q }), cx, move |this, r, _| {
                if this.pal.gen != my {
                    return;
                }
                this.pal.busy = false;
                this.pal.songs = r.unwrap_or_default().into_iter().filter(|t| !t.id.is_empty()).take(5).collect();
                this.pal_rows(&q);
                this.pal.active = this.pal.active.min(this.pal.rows.len().saturating_sub(1));
            });
        });
    }

    fn pal_rows(&mut self, q: &str) {
        let cmds = &self.pal.cmds;
        let shown = if q.is_empty() {
            // Nothing typed: what you used last, then the usual suspects.
            let recent: Vec<String> = store::get(RECENT_KEY).unwrap_or_default();
            let mut v: Vec<Cmd> = recent.iter().filter_map(|id| cmds.iter().find(|c| c.id == *id)).take(4).cloned().collect();
            for c in cmds.iter().filter(|c| !c.on_type) {
                if !v.iter().any(|x| x.id == c.id) {
                    v.push(c.clone());
                }
            }
            v.truncate(12);
            v
        } else {
            find(q, cmds, 7)
        };
        let mut rows: Vec<Row> = shown.into_iter().map(Row::Cmd).collect();
        rows.extend((0..self.pal.songs.len()).map(Row::Song));
        if !q.is_empty() && !self.off.offline {
            rows.push(Row::All);
        }
        self.pal.rows = rows;
    }

    fn pal_run(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(row) = self.pal.rows.get(i).cloned() else { return };
        let q = self.pal_query(cx);
        self.close_palette(cx);
        match row {
            Row::Cmd(c) => {
                let mut recent: Vec<String> = store::get(RECENT_KEY).unwrap_or_default();
                recent.retain(|x| *x != c.id);
                recent.insert(0, c.id.clone());
                recent.truncate(8);
                store::set(RECENT_KEY, &recent);
                (c.run)(self, cx);
            }
            Row::Song(i) => {
                let songs = self.pal.songs.clone();
                self.play_song(&songs, i, cx);
            }
            Row::All => {
                self.note_search(&q);
                self.set_search_q(&q, cx);
                self.run_search(Some(q), false, cx);
            }
        }
        cx.notify();
    }

    fn pal_commands(&self) -> Vec<Cmd> {
        let mut out: Vec<Cmd> = vec![];
        let online = !self.off.offline;
        let on_off = |on: bool| if on { tr("On") } else { tr("Off") };
        let mut add = |id: &str, label: String, hint: String, icon: &'static str, keywords: &str, on_type: bool, run: Run| {
            out.push(Cmd { id: id.into(), label, hint, icon, keywords: keywords.into(), on_type, run });
        };
        macro_rules! act {
            (|$t:ident, $c:ident| $e:expr) => {
                Rc::new(move |$t: &mut Tarn, $c: &mut Context<Tarn>| {
                    $e;
                })
            };
        }
        let none = String::new;

        if let Some(t) = &self.player.track {
            let playing = self.player.playing;
            add("play", if playing { tr("Pause") } else { tr("Play") }, none(), if playing { "PauseIcon" } else { "PlayIcon" }, "play pause pauza reda", false, act!(|s, cx| s.toggle_play(cx)));
            add("next", tr("Next track"), none(), "NextIcon", "next skip urmatoarea sari", false, act!(|s, cx| s.next(cx)));
            add("prev", tr("Previous track"), none(), "PreviousIcon", "previous back anterioara", true, act!(|s, cx| s.prev(cx)));
            if online {
                let liked = self.track_is_liked(t);
                add("like", if liked { tr("Remove like") } else { tr("Like") }, none(), if liked { "FavouriteFilledIcon" } else { "FavouriteIcon" }, "like heart love apreciaza inima", false, act!(|s, cx| s.toggle_like(cx)));
                add("radio", tr("Start radio"), none(), "Radio02Icon", "radio similar", false, act!(|s, cx| s.start_radio(None, cx)));
            }
            if self.lyrics_ok {
                add("lyrics", tr("Lyrics"), none(), "SubtitleIcon", "lyrics versuri text karaoke", false, act!(|s, cx| if !s.lyrics_on { s.open_panel("lyrics", cx) }));
            }
            add("queue", tr("Up next"), none(), "Queue02Icon", "queue coada", true, act!(|s, cx| if !s.queue_on { s.open_panel("queue", cx) }));
            add("full", tr("Fullscreen player"), none(), "PlayCircleIcon", "fullscreen expand ecran complet", true, act!(|s, cx| s.toggle_expanded(cx)));
        }
        add("shuffle", tr("Shuffle"), on_off(self.player.shuffle), "ShuffleIcon", "shuffle amesteca aleatoriu", false, act!(|s, cx| s.toggle_shuffle(cx)));
        add("repeat", tr("Repeat"), none(), "RepeatIcon", "repeat repeta loop", true, act!(|s, cx| s.cycle_repeat_ui(cx)));
        add("automix", "AutoMix".into(), on_off(self.settings.automix), "AutoMixIcon", "dj mix blend crossfade", false, act!(|s, cx| s.toggle_automix(cx)));
        add("mute", if self.player.volume < 0.01 { tr("Unmute") } else { tr("Mute") }, none(), "VolumeMute01Icon", "mute volume sunet volum", true, act!(|s, cx| s.toggle_mute(cx)));

        let sings = self.settings.karaoke_show;
        if sings {
            let singing = self.settings.karaoke;
            add("karaoke", tr("Karaoke"), on_off(singing), "Mic01Icon", "karaoke sing voice vocals voce canta", false, act!(|s, cx| s.set_karaoke(!singing, cx)));
        }
        if let Some(t) = self.player.track.clone().filter(|t| self.can_mash(t)) {
            add("mashup", tr("Mashup"), t.title.clone(), "BlendIcon", "mashup mash up mix voice combina voce remix", true, act!(|s, cx| s.open_mash(t.clone(), cx)));
        }
        if self.settings.hum_search {
            add("hum", tr("Hum a song to find it"), none(), "Mic01Icon", "hum whistle shazam what song fredoneaza canta fluiera ce piesa microfon", true, act!(|s, cx| s.open_hum(cx)));
        }
        if self.settings.run_mode {
            add("run", tr("Running mode"), none(), "RunningShoesIcon", "run steps bpm cadence jog alergat alergare pasi ritm fuga sport", true, act!(|s, cx| s.open_run(cx)));
        }
        if let Some(t) = self.player.track.clone().filter(|t| self.can_ring(t)) {
            add("ring", tr("Ringtone"), t.title.clone(), "SmartPhone01Icon", "ringtone ton de apel sonerie telefon taie", true, act!(|s, cx| s.open_ring(t.clone(), cx)));
        }
        if self.settings.lyric_clips && self.lyrics_ok && self.lyrics.as_ref().is_some_and(|l| l.synced) {
            add("film", tr("Video of the lyrics"), none(), "FilmRoll01Icon", "clip video story lyrics share versuri instagram tiktok", true, act!(|s, cx| s.open_lyric_film(cx)));
        }
        let dj = self.settings.talking_dj;
        add("dj", tr("DJ between songs"), tr(if dj { "On" } else { "Off" }), "Mic01Icon", "dj radio voice talk voce vorbeste intre piese", true, act!(|s, cx| s.set_dj(!dj, cx)));
        if self.player.track.is_some() && self.lyrics_ok {
            if sings {
                add("sing", tr("Sing in fullscreen"), tr("Karaoke"), "Mic01Icon", "karaoke sing canta ecran", true, act!(|s, cx| s.sing_fullscreen(cx)));
            }
            add("card", tr("Share lyrics as picture"), none(), "Image01Icon", "share image picture story instagram poza versuri", false, act!(|s, cx| s.open_lyric_card(None, cx)));
        }
        let desk = crate::deskly::is_open();
        add("deskly", tr("Lyrics on the desktop"), on_off(desk), "SubtitleIcon", "desktop lyrics overlay floating versuri plutitoare ecran", false, act!(|_s, cx| cx.defer(crate::deskly::toggle)));
        let on_tv = self.tv.now.name.clone();
        add("tv", tr("Play on a TV or speaker"), on_tv.unwrap_or_default(), "CastIcon", "cast chromecast dlna tv speaker boxa televizor trimite", false, act!(|s, cx| s.open_tv_here(cx)));
        add("alarm", tr("Alarm"), if self.alarm.set.on { self.alarm.set.time() } else { String::new() }, "AlarmClockIcon", "alarm clock wake morning alarma trezire desteptator", false, act!(|s, cx| s.open_alarm(cx)));
        add("party", tr("Party"), none(), "PartyPopperIcon", "party vote guests qr petrecere voturi invitati", false, act!(|s, cx| s.open_votes(cx)));
        add("quiz", tr("Guess the song"), none(), "GameController02Icon", "quiz game guess joc ghiceste melodia", false, act!(|s, cx| s.open_quiz(cx)));

        for m in self.shown_mixes() {
            let (id, name) = (m.pid(), tr(m.about().0));
            add(&id.clone(), name, tr("Mix"), "PlayIcon", "mix daily zilnic", false, act!(|s, cx| s.play_mix(&id, cx)));
        }

        add("go:home", tr("Home"), none(), "Home01Icon", "home acasa", true, act!(|s, cx| s.go_home(cx)));
        let pages = [
            ("explore", "Explore", "Compass01Icon", "explore exploreaza", true, true, View::Explore),
            ("charts", "Charts", "MusicNote01Icon", "top charts topuri", true, true, View::Charts),
            ("new", "New releases", "Album02Icon", "new noutati lansari", true, true, View::NewReleases),
            ("library", "Library", "LibraryIcon", "library biblioteca", false, false, View::Library),
            ("liked", "Liked Music", "FavouriteFilledIcon", "liked apreciate favorite", false, true, View::Playlist { playlist_id: "LM".into() }),
            ("downloads", "Downloads", "Download04Icon", "downloads offline descarcari", false, true, View::Downloads),
            ("local", "Local files", "FolderMusicIcon", "local files folder fisiere mp3", false, true, View::Local),
            ("history", "History", "HistoryIcon", "history istoric recent", false, true, View::History),
            ("smart", "Smart playlists", "MagicWand01Icon", "smart playlist reguli inteligente", false, true, View::Smart),
            ("stats", "Stats", "ChartColumnIcon", "stats statistici wrapped recap", false, true, View::Stats),
            ("settings", "Settings", "Settings02Icon", "settings setari preferences", false, false, View::Settings),
        ];
        let spotify = self.on_spotify();
        for (id, label, ic, kw, needs_net, on_type, view) in pages {
            if spotify && matches!(id, "explore" | "charts" | "new") {
                continue;
            }
            if online || !needs_net {
                add(&format!("go:{id}"), tr(label), none(), ic, kw, on_type, act!(|s, cx| s.go(view.clone(), cx)));
            }
        }
        for (sid, label) in crate::pages::settings::SET_SECS {
            add(&format!("sec:{sid}"), tr(label), tr("Settings"), "Settings02Icon", &format!("{label} settings setari"), true, act!(|s, cx| s.open_set_sec(sid, cx)));
        }

        if tarn_lib::spotify::signed_in() {
            let to = !spotify;
            let label = if to { "Spotify" } else { "YouTube Music" };
            add("source", trf("Switch to {name}", &[("name", label)]), none(), "MusicNote01Icon", "spotify youtube source sursa schimba", true, act!(|s, cx| s.set_source(to, cx)));
        }
        if online && self.auth.signed_in {
            add("new", tr("New playlist"), none(), "Add01Icon", "create new playlist creeaza", true, act!(|s, cx| s.open_new_playlist(None, cx)));
            add("import", tr("Import playlist"), none(), "Link01Icon", "import apple music spotify csv", true, act!(|s, cx| s.open_import(cx)));
        }
        for (v, label) in [("dark", "Dark"), ("light", "Light"), ("oled", "OLED black"), ("system", "System")] {
            add(&format!("theme:{v}"), tr(label), tr("Theme"), "PaintBoardIcon", "theme tema color dark light intunecat luminos", true, act!(|s, cx| {
                s.set_s(cx, |s| s.theme = v.into());
                s.apply_theme(cx)
            }));
        }
        type Flag = fn(&mut Settings) -> &mut bool;
        let flags: [(&str, &str, &str, Flag); 9] = [
            ("crossfade", "Crossfade", "fade tranzitie", |s| &mut s.crossfade),
            ("normalize", "Normalize volume", "loudness volum", |s| &mut s.normalize),
            ("autoplay", "Autoplay", "similar redare automata", |s| &mut s.autoplay),
            ("eq", "Equalizer", "eq egalizator bass", |s| &mut s.eq_enabled),
            ("translate", "Translate lyrics", "lyrics versuri traducere", |s| &mut s.lyrics_translate),
            ("romanize", "Show how it reads", "lyrics versuri romanize pronunie", |s| &mut s.lyrics_romanize),
            ("mixes", "Daily mixes", "mix zilnic home", |s| &mut s.daily_mixes),
            ("fresh", "New from your artists", "noutati lansari album artisti notificare release", |s| &mut s.new_from_artists),
            ("analytics", "Anonymous statistics", "analytics privacy statistici anonime", |s| &mut s.analytics),
        ];
        let mut now = self.settings.clone();
        for (id, label, kw, flag) in flags {
            let on = *flag(&mut now);
            add(&format!("set:{id}"), tr(label), on_off(on), "SlidersHorizontalIcon", &format!("{kw} setare setting"), true, act!(|s, cx| s.set_s(cx, |s| *flag(s) = !on)));
        }
        let mode = self.off.mode;
        add("set:offline", tr("Offline mode"), on_off(mode), "WifiOff01Icon", "internet setare setting", true, act!(|s, cx| s.send("set_offline_mode", json!({ "on": !mode }), cx)));

        if let Some(l) = &self.library {
            for p in l.playlists.iter().filter(|p| bare_id(&p.id) != "LM") {
                let id = p.id.clone();
                add(&format!("pl:{id}"), p.name.clone(), tr("Playlist"), "Playlist01Icon", "", true, act!(|s, cx| s.go(View::Playlist { playlist_id: id.clone() }, cx)));
            }
            for a in &l.albums {
                let id = a.id.clone();
                add(&format!("al:{id}"), a.name.clone(), tr("Album"), "Album02Icon", a.subtitle.as_deref().unwrap_or(""), true, act!(|s, cx| s.go(View::Album { album_id: id.clone() }, cx)));
            }
            for a in l.artists.iter().filter(|_| online) {
                let id = a.id.clone();
                add(&format!("ar:{id}"), a.name.clone(), tr("Artist"), "UserIcon", "", true, act!(|s, cx| s.go_artist(&id, cx)));
            }
        }
        out
    }

    /// Keyboard focus follows the palette opening and closing. A closed dialog
    /// gives it back too: its field is gone, but would still hold the keys.
    pub fn palette_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = self.dialog.is_some();
        self.pal.refocus |= std::mem::replace(&mut self.pal.had_dialog, dialog) && !dialog;
        if std::mem::take(&mut self.pal.refocus) && !self.pal.open {
            let f = self.focus.clone();
            window.focus(&f, cx);
        }
        if std::mem::take(&mut self.pal.focus) {
            self.pal.input.read(cx).handle().focus(window, cx);
        }
    }

    pub fn render_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.pal.open {
            return None;
        }
        let t = ui::theme(cx);
        let vp = window.viewport_size();
        let (vw, vh) = (f32::from(vp.width), f32::from(vp.height));
        let q = self.pal_query(cx);
        let mut list = div().id("pal-list").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.pal.scroll).p(px(8.));
        let mut first_song = true;
        for (i, r) in self.pal.rows.clone().into_iter().enumerate() {
            let on = i == self.pal.active;
            let ico = |name: &str| div().w(px(34.)).flex_none().flex().justify_center().text_color(t.text_2).child(icon(name, 19.)).into_any_element();
            let title = |s: String| ui::one_line(ui::txt(14., 20., 500., t.text)).child(s);
            let (left, mid, hint) = match &r {
                Row::Cmd(c) => (ico(c.icon), title(c.label.clone()), c.hint.clone()),
                Row::All => (ico("Search01Icon"), title(trf(if self.on_spotify() { "Search “{q}” on Spotify" } else { "Search “{q}” on YouTube Music" }, &[("q", &q)])), String::new()),
                Row::Song(n) => {
                    let s = &self.pal.songs[*n];
                    let art = ui::cover(CoverOpts { src: s.cover.as_deref(), w: 34., h: 34., radius: 5., round: false, video_id: Some(&s.id) }, cx);
                    let by = ui::one_line(ui::txt(12., 16., 400., t.text_2)).child(ui::artists_line(&s.artists));
                    (art, div().child(title(s.title.clone())).child(by), String::new())
                }
            };
            let row = div()
                .id(("pal-row", i))
                .flex()
                .items_center()
                .gap(px(12.))
                .w_full()
                .min_h(px(44.))
                .px(px(12.))
                .py(px(4.))
                .rounded(px(10.))
                .cursor_pointer()
                .when(on, |d| d.bg(t.bg_hover))
                // The field keeps the keyboard while the mouse is used.
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_mouse_move(cx.listener(move |this, _, _, cx| {
                    if this.pal.active != i {
                        this.pal.active = i;
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(move |this, _, _, cx| this.pal_run(i, cx)))
                .child(left)
                .child(mid.flex_1().min_w_0())
                .when(!hint.is_empty(), |d| d.child(ui::txt(12., 16., 400., t.text_3).flex_none().child(hint)));
            let head = matches!(r, Row::Song(_)) && std::mem::take(&mut first_song);
            list = list.child(
                div()
                    .when(head, |d| d.child(ui::txt(12., 16., 600., t.text_3).px(px(10.)).pt(px(10.)).pb(px(4.)).child(tr("Songs"))))
                    .child(row),
            );
        }
        if self.pal.rows.is_empty() {
            list = list.child(ui::txt(14., 20., 400., t.text_3).p(px(24.)).text_center().child(tr("Nothing found")));
        }
        let field = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(12.))
            .h(px(56.))
            .px(px(18.))
            .border_b_1()
            .border_color(t.line)
            .text_color(t.text_2)
            .child(icon("Search01Icon", 20.))
            .child(div().flex_1().min_w_0().child(self.pal.input.clone()))
            .when(self.pal.busy, |d| d.child(ui::spinner(16., 2., t.text_2)));
        let pal = div()
            .id("pal")
            .w(px((vw - 32.).min(620.)))
            .max_h(px((vh * 0.74).min(560.)))
            .flex()
            .flex_col()
            .rounded(px(16.))
            .border_1()
            .border_color(t.line_2)
            .bg(t.bg_elev)
            .overflow_hidden()
            .shadow(vec![ui::shadow(0., 30., 90., rgba8(0, 0, 0, 0.55))])
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(field)
            .child(list);
        Some(
            div()
                .id("pal-scrim")
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .items_start()
                .pt(px((vh * 0.16).min(130.)))
                .bg(rgba8(0, 0, 0, 0.5))
                .occlude()
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close_palette(cx)))
                .child(ui::overlay_mark("palette"))
                .child(pal)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn best_match_first() {
        let cmd = |label: &str, kw: &str| Cmd { id: label.into(), label: label.into(), hint: String::new(), icon: "", keywords: kw.into(), on_type: true, run: Rc::new(|_, _| {}) };
        let list = [cmd("Setări", "settings"), cmd("Manele de șoc", ""), cmd("Mixul zilei", "mix daily"), cmd("Traduce versurile", "lyrics")];
        let top = |q: &str| find(q, &list, 5).first().map(|c| c.label.clone()).unwrap_or_default();
        assert_eq!(top("setari"), "Setări");
        assert_eq!(top("soc"), "Manele de șoc");
        assert_eq!(top("mix"), "Mixul zilei");
        assert_eq!(top("lyrics trad"), "Traduce versurile");
        assert_eq!(top("manele zzz"), "");
        assert_eq!(top("set"), "Setări");
    }
}
