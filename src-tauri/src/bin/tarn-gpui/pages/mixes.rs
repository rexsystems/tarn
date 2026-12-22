//! "Made for you today" on Home and the mix pages (MixShelf.svelte).

use chrono::Timelike;
use gpui::{div, prelude::*, px, AnyElement, Context, MouseButton};
use serde_json::json;
use tarn_lib::models::{Collection, Track};

use crate::app::{CollTarget, Tarn, ToastKind, View};
use crate::i18n::{tr, trf};
use crate::menus::MenuEntry;
use crate::mixes::{self, Mix, Skip};
use crate::pages::shelf::Act;
use crate::pages::stats::Listen;
use crate::store;
use crate::theme::{hex, mix, with_alpha};
use crate::ui;

const KEY: &str = "tarn.mixes.v1";

#[derive(Default)]
pub struct MixState {
    list: Vec<Mix>,
    loading: bool,
    /// Pages waiting for the mixes.
    waiting: Vec<Box<dyn FnOnce(&mut Tarn, &mut Context<Tarn>)>>,
    /// (day, turned on, how many liked songs were known) of the last run.
    made: Option<(String, bool, bool)>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Saved {
    day: String,
    mixes: Vec<Mix>,
}

impl Tarn {
    /// Mixes as shown now: nothing disliked since they were made.
    pub fn shown_mixes(&self) -> Vec<Mix> {
        if !self.settings.daily_mixes {
            return vec![];
        }
        let mut v = self.mixes.list.clone();
        for m in &mut v {
            m.tracks.retain(|t| !self.disliked_ids.contains(&t.id));
        }
        v.retain(|m| !m.tracks.is_empty());
        mixes::order(&mut v, chrono::Local::now().hour());
        v
    }

    /// Makes today's mixes when they are missing: on Home, when the day turns,
    /// and once the liked songs have arrived.
    pub fn mixes_tick(&mut self, cx: &mut Context<Self>) {
        let on = self.settings.daily_mixes;
        let liked = !self.auth.signed_in || self.library.as_ref().is_some_and(|l| !l.liked.is_empty());
        let now = (chrono::Local::now().date_naive().to_string(), on, liked);
        if self.mixes.made.as_ref() != Some(&now) && !self.mixes.loading {
            self.mixes.made = Some(now.clone());
            if on {
                self.load_mixes(now.0, liked, cx);
            }
        }
    }

    fn load_mixes(&mut self, day: String, liked_known: bool, cx: &mut Context<Self>) {
        self.mixes.loading = true;
        let since = chrono::Local::now().timestamp() - mixes::DAYS * 86400;
        self.call::<Vec<Listen>>("get_listens", json!({ "since": since }), cx, move |this, r, cx| {
            let listens = r.unwrap_or_default();
            this.call::<Vec<Skip>>("get_skips", json!({ "since": since }), cx, move |this, r, cx| {
                let skips = r.unwrap_or_default();
                let saved = store::get::<Saved>(KEY).filter(|s| s.day == day && !s.mixes.is_empty());
                if listens.is_empty() {
                    // History turned off or cleared: no traces of it here either.
                    store::remove(KEY);
                    this.mixes.list.clear();
                } else if let Some(s) = saved {
                    this.mixes.list = s.mixes;
                } else {
                    let library = this.library.as_ref().map(|l| l.liked.as_slice()).unwrap_or_default();
                    let liked = if library.is_empty() { &this.likes } else { library };
                    let input = mixes::Input { listens: &listens, skips: &skips, liked, disliked: &this.disliked_ids };
                    this.mixes.list = mixes::daily(&input, chrono::Local::now());
                    // Before the likes are in, the mixes may still change.
                    if liked_known && !this.mixes.list.is_empty() {
                        store::set(KEY, &Saved { day, mixes: this.mixes.list.clone() });
                    }
                }
                this.mixes.loading = false;
                for f in std::mem::take(&mut this.mixes.waiting) {
                    f(this, cx);
                }
            });
        });
    }

    /// `open_collection` for "mix:..." ids.
    pub fn open_mix(&mut self, id: String, cx: &mut Context<Self>, f: impl FnOnce(&mut Self, Result<Collection, String>, &mut Context<Self>) + 'static) {
        self.mixes_tick(cx);
        let done = move |this: &mut Self, cx: &mut Context<Self>| {
            let found = this.shown_mixes().into_iter().find(|m| m.pid() == id).map(|m| {
                let (name, hint, _) = m.about();
                Collection {
                    kind: "playlist".into(),
                    playlist_id: Some(id.clone()),
                    id,
                    name: tr(name),
                    cover: m.tracks[0].cover.clone(),
                    author: Some(tr("Made by Tarn for you")),
                    description: Some(tr(hint)),
                    track_count: Some(m.tracks.len() as u64),
                    tracks: m.tracks,
                    ..Default::default()
                }
            });
            f(this, found.ok_or_else(|| "This mix is gone, a new one is made every day".into()), cx);
        };
        if self.mixes.loading {
            self.mixes.waiting.push(Box::new(done));
        } else {
            done(self, cx);
        }
    }

    pub fn play_mix(&mut self, id: &str, cx: &mut Context<Self>) {
        self.play_playlist_id(id, None, cx);
    }

    /// Keep today's mix as a real playlist in the account.
    fn save_mix(&mut self, id: String, cx: &mut Context<Self>) {
        if self.need_account("playlist", cx) {
            return;
        }
        self.open_mix(id, cx, |this, r, cx| {
            let Ok(c) = r else { return };
            let ids: Vec<String> = c.tracks.iter().map(|t: &Track| t.id.clone()).filter(|id| id.len() == 11).collect();
            let title = format!("{} · {}", c.name, chrono::Local::now().format("%d.%m"));
            this.toast(trf("Saving {n} songs…", &[("n", &ids.len().to_string())]), ToastKind::Info, 2000, cx);
            this.call::<String>("playlist_create_with", json!({ "title": title, "description": null, "privacy": "PRIVATE" }), cx, move |this, r, cx| match r {
                Ok(pid) => this.save_queue_step(pid, title, ids, 0, cx),
                Err(e) => this.fail(&e, "Couldn't create this playlist", cx),
            });
        });
    }

    /// What a mix offers next to playing and queueing it.
    pub fn mix_entries(&self, id: &str, open: bool) -> Vec<MenuEntry> {
        let mut out = vec![];
        if !self.off.offline {
            let i = id.to_string();
            out.push(MenuEntry::new(tr("Save as playlist"), move |this, _, cx| this.save_mix(i.clone(), cx)).icon("Bookmark02Icon"));
        }
        if open {
            let i = id.to_string();
            out.push(MenuEntry::new(tr("Open"), move |this, _, cx| this.go(View::Playlist { playlist_id: i.clone() }, cx)).icon("ArrowRight01Icon"));
        }
        out
    }

    pub fn render_mix_shelf(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.mixes_tick(cx);
        let list = self.shown_mixes();
        if list.is_empty() || self.chip.is_some() {
            return None;
        }
        let t = ui::theme(cx);
        let mut cards = vec![];
        for m in &list {
            let (name, hint, tint) = m.about();
            let pid = m.pid();
            let covers: Vec<String> = m.tracks.iter().filter_map(|t| t.cover.clone()).take(12).collect();
            let shade = mix(hex(tint), gpui::black(), 0.45);
            let art = div()
                .relative()
                .size(px(152.))
                .child(ui::playlist_cover(&pid, "", covers.first().map(String::as_str), &covers, 152., 8., cx))
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .pt(px(34.))
                        .px(px(12.))
                        .pb(px(10.))
                        .bg(gpui::linear_gradient(180., gpui::linear_color_stop(with_alpha(shade, 0.), 0.), gpui::linear_color_stop(shade, 0.78)))
                        .child(ui::one_line(ui::txt(17., 20., 750., gpui::white())).child(tr(name))),
                )
                .into_any_element();
            let (play, open): (Act, Act) = {
                let (a, b) = (pid.clone(), pid.clone());
                (
                    std::rc::Rc::new(move |this, cx| this.play_mix(&a, cx)),
                    std::rc::Rc::new(move |this, cx| this.go(View::Playlist { playlist_id: b.clone() }, cx)),
                )
            };
            let target = CollTarget { kind: "playlist".into(), id: pid.clone(), title: tr(name), cover: covers.first().cloned(), subtitle: None };
            let card = self
                .plain_card(pid, false, art, tr(name), None, play, open, &t, cx)
                .child(ui::txt(12., 16., 400., t.text_2).mt(px(2.)).child(tr(hint)))
                .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| this.ctx_coll(e.position, target.clone(), cx)));
            cards.push(card.into_any_element());
        }
        // The game is made of the same songs.
        let art = div()
            .size(px(152.))
            .rounded(px(8.))
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::linear_gradient(150., gpui::linear_color_stop(hex(0x6a3fb5), 0.), gpui::linear_color_stop(hex(0x2a1838), 1.)))
            .text_color(gpui::white())
            .child(ui::icon("GameController02Icon", 58.))
            .into_any_element();
        let go: Act = std::rc::Rc::new(|this, cx| this.open_quiz(cx));
        let card = self
            .plain_card("quiz".into(), false, art, tr("Guess the song"), None, go.clone(), go, &t, cx)
            .child(ui::txt(12., 16., 400., t.text_2).mt(px(2.)).child(tr("Ten songs of yours, fifteen seconds each")));
        cards.push(card.into_any_element());
        Some(self.lib_shelf("mixes", tr("Made for you today"), cards, cx))
    }
}
