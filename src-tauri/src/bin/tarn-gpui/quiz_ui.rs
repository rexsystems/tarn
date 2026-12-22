//! "Guess the song": ten rounds from your own music. A clip starts somewhere
//! in the middle of a song, four answers, the faster the more points.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use gpui::{deferred, div, prelude::*, px, AnyElement, Context, KeyDownEvent, MouseButton, Window};
use rand::seq::SliceRandom;
use rand::Rng;
use serde_json::json;
use tarn_lib::models::Track;

use crate::app::Tarn;
use crate::i18n::{tr, trf};
use crate::mixes::{artist_of, song_of};
use crate::pages::stats::Listen;
use crate::store;
use crate::theme::{hex, white_a};
use crate::ui::{self, icon, CoverOpts};
use crate::votes_ui::ghost;

const BEST_KEY: &str = "tarn.quiz.best";
pub const ROUNDS: usize = 10;
/// Seconds to answer.
const TIME: f32 = 15.;
/// Rounds kept ready in case a song won't load.
const SPARE: usize = 5;
/// Fewer songs than this makes a dull game.
const MIN_SONGS: usize = 12;

#[derive(Clone, Debug)]
pub struct Round {
    pub options: Vec<Track>,
    pub right: usize,
    /// Where in the song the clip starts, seconds.
    pub at: f64,
}

impl Round {
    fn song(&self) -> &Track {
        &self.options[self.right]
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Phase {
    /// Getting the songs together, or loading the next clip.
    Loading,
    Playing,
    Answer,
    Done,
    Failed,
}

pub struct QuizUi {
    pub open: bool,
    phase: Phase,
    rounds: Vec<Round>,
    at: usize,
    since: Instant,
    /// Answer given: which option (None = time ran out).
    picked: Option<usize>,
    score: u32,
    gained: u32,
    streak: u32,
    top_streak: u32,
    /// Rounds played: song, and whether it was guessed.
    log: Vec<(Track, bool)>,
    best: u32,
    new_best: bool,
    was_playing: bool,
    gen: u64,
}

impl Default for QuizUi {
    fn default() -> Self {
        Self {
            open: false,
            phase: Phase::Loading,
            rounds: vec![],
            at: 0,
            since: Instant::now(),
            picked: None,
            score: 0,
            gained: 0,
            streak: 0,
            top_streak: 0,
            log: vec![],
            best: 0,
            new_best: false,
            was_playing: false,
            gen: 0,
        }
    }
}

/// Rounds from (song, how well it is known), or nothing if there are too few.
pub fn make_rounds(pool: &[(Track, f64)], n: usize, rng: &mut impl Rng) -> Vec<Round> {
    let mut seen = HashSet::new();
    let pool: Vec<&(Track, f64)> = pool
        .iter()
        .filter(|(t, _)| !t.id.is_empty() && !t.title.is_empty() && !t.is_episode && t.duration.is_some_and(|d| (60..=900).contains(&d)))
        .filter(|(t, _)| seen.insert(song_of(t)))
        .collect();
    if pool.len() < MIN_SONGS {
        return vec![];
    }
    let mut keyed: Vec<(f64, &Track)> = pool.iter().map(|(t, w)| (rng.gen::<f64>().max(1e-9).powf(1. / w.max(0.05)), t)).collect();
    keyed.sort_by(|a, b| b.0.total_cmp(&a.0));
    keyed
        .iter()
        .take(n)
        .map(|(_, song)| {
            // One wrong answer by the same artist when there is one, so the
            // voice alone doesn't give it away.
            let mut others: Vec<&Track> = pool.iter().map(|p| &p.0).filter(|t| t.id != song.id && t.title != song.title).collect();
            others.shuffle(rng);
            let who = artist_of(song);
            others.sort_by_key(|t| artist_of(t) != who);
            let same = others.iter().take_while(|t| artist_of(t) == who).count();
            let mut options: Vec<Track> = others[..same.min(1)].iter().chain(&others[same..]).take(3).map(|t| (*t).clone()).collect();
            if options.len() < 3 {
                options.extend(others[same.min(1)..same].iter().take(3 - options.len()).map(|t| (*t).clone()));
            }
            let right = rng.gen_range(0..=options.len());
            options.insert(right, (*song).clone());
            let len = song.duration.unwrap_or(180) as f64;
            Round { options, right, at: (len * rng.gen_range(0.2..0.65)).min(len - 25.).max(0.) }
        })
        .collect()
}

/// Half for being right, up to as much again for being quick, and a little
/// more for every right answer in a row.
pub fn points(secs: f32, streak: u32) -> u32 {
    let quick = 1. - (secs / TIME).clamp(0., 1.);
    500 + (500. * quick).round() as u32 + 50 * streak.min(5)
}

impl Tarn {
    pub fn open_quiz(&mut self, cx: &mut Context<Self>) {
        self.close_popovers(cx);
        let was_playing = self.player.playing || (self.quiz.open && self.quiz.was_playing);
        if self.player.playing {
            self.send("pause", json!({}), cx);
        }
        let gen = self.quiz.gen + 1;
        self.quiz = QuizUi { open: true, gen, was_playing, best: store::get(BEST_KEY).unwrap_or(0), ..Default::default() };
        cx.notify();
        let since = chrono::Local::now().timestamp() - 365 * 86400;
        self.call::<Vec<Track>>("offline_tracks", json!({}), cx, move |this, r, cx| {
            let saved = r.unwrap_or_default();
            this.call::<Vec<Listen>>("get_listens", json!({ "since": since }), cx, move |this, r, cx| {
                if this.quiz.gen != gen {
                    return;
                }
                let mut pool: HashMap<String, (Track, f64)> = HashMap::new();
                let mut add = |t: &Track, w: f64| pool.entry(t.id.clone()).or_insert_with(|| (t.clone(), 0.)).1 += w;
                let here: HashSet<&str> = saved.iter().map(|t| t.id.as_str()).collect();
                let offline = this.off.offline;
                let ok = |t: &Track| !offline || t.id.starts_with("local:") || here.contains(t.id.as_str());
                for l in r.unwrap_or_default().iter().filter(|l| ok(&l.track)) {
                    add(&l.track, 1.);
                }
                let liked = this.library.as_ref().map(|l| l.liked.as_slice()).unwrap_or_default();
                for t in liked.iter().chain(&this.likes).filter(|t| ok(t)) {
                    add(t, 1.);
                }
                saved.iter().for_each(|t| add(t, 1.));
                // Songs played a hundred times shouldn't be every game.
                let mut pool: Vec<(Track, f64)> = pool.into_values().map(|(t, w)| (t, w.min(9.).sqrt())).collect();
                pool.sort_by(|a, b| a.0.id.cmp(&b.0.id));
                this.quiz.rounds = make_rounds(&pool, ROUNDS + SPARE, &mut rand::thread_rng());
                if this.quiz.rounds.is_empty() {
                    this.quiz.phase = Phase::Failed;
                } else {
                    this.quiz_round(cx);
                }
            });
        });
    }

    pub fn close_quiz(&mut self, cx: &mut Context<Self>) {
        if !self.quiz.open {
            return;
        }
        self.quiz.gen += 1;
        self.quiz.open = false;
        self.send("quiz_stop", json!({}), cx);
        if std::mem::take(&mut self.quiz.was_playing) && !self.player.playing {
            self.send("resume", json!({}), cx);
        }
        cx.notify();
    }

    fn quiz_round(&mut self, cx: &mut Context<Self>) {
        self.quiz.phase = Phase::Loading;
        self.quiz.picked = None;
        self.quiz.gained = 0;
        cx.notify();
        let Some(r) = self.quiz.rounds.get(self.quiz.at) else {
            return self.quiz_end(cx);
        };
        let (gen, at) = (self.quiz.gen, self.quiz.at);
        self.call::<serde_json::Value>("quiz_play", json!({ "id": r.song().id, "at": r.at, "secs": 24 }), cx, move |this, r, cx| {
            if this.quiz.gen != gen || this.quiz.at != at {
                return;
            }
            if r.is_err() {
                // This one won't load: on to a spare.
                this.quiz.rounds.remove(at);
                return this.quiz_round(cx);
            }
            this.quiz.phase = Phase::Playing;
            this.quiz.since = Instant::now();
            cx.notify();
            this.after((TIME * 1000.) as u64, cx, move |this, cx| {
                if this.quiz.gen == gen && this.quiz.at == at && this.quiz.phase == Phase::Playing {
                    this.quiz_answer(None, cx);
                }
            });
            // The next song loads while this one plays.
            if let Some(n) = this.quiz.rounds.get(at + 1).filter(|_| this.quiz.log.len() + 1 < ROUNDS) {
                this.send("quiz_prepare", json!({ "id": n.song().id }), cx);
            }
        });
    }

    fn quiz_answer(&mut self, pick: Option<usize>, cx: &mut Context<Self>) {
        let q = &mut self.quiz;
        if q.phase != Phase::Playing {
            return;
        }
        let Some(r) = q.rounds.get(q.at) else { return };
        let right = pick == Some(r.right);
        q.log.push((r.song().clone(), right));
        q.picked = pick;
        q.phase = Phase::Answer;
        if right {
            q.gained = points(q.since.elapsed().as_secs_f32(), q.streak);
            q.score += q.gained;
            q.streak += 1;
            q.top_streak = q.top_streak.max(q.streak);
        } else {
            q.streak = 0;
        }
        let (gen, at) = (q.gen, q.at);
        cx.notify();
        self.after(4200, cx, move |this, cx| {
            if this.quiz.gen == gen && this.quiz.at == at && this.quiz.phase == Phase::Answer {
                this.quiz_next(cx);
            }
        });
    }

    fn quiz_next(&mut self, cx: &mut Context<Self>) {
        if self.quiz.phase != Phase::Answer {
            return;
        }
        self.quiz.at += 1;
        if self.quiz.log.len() >= ROUNDS {
            self.quiz_end(cx);
        } else {
            self.quiz_round(cx);
        }
    }

    fn quiz_end(&mut self, cx: &mut Context<Self>) {
        self.send("quiz_stop", json!({}), cx);
        let q = &mut self.quiz;
        q.phase = if q.log.is_empty() { Phase::Failed } else { Phase::Done };
        if q.score > q.best {
            q.new_best = q.best > 0;
            q.best = q.score;
            store::set(BEST_KEY, &q.best);
        }
        cx.notify();
    }

    /// 1-4 answer, Enter goes on, Esc leaves. Owns the keyboard while open.
    pub fn quiz_key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        if !self.quiz.open {
            return false;
        }
        match e.keystroke.key.as_str() {
            "escape" => self.close_quiz(cx),
            k @ ("1" | "2" | "3" | "4") => {
                let i = k.as_bytes()[0] as usize - b'1' as usize;
                if self.quiz.rounds.get(self.quiz.at).is_some_and(|r| i < r.options.len()) {
                    self.quiz_answer(Some(i), cx);
                }
            }
            "enter" | "space" if self.quiz.phase == Phase::Answer => self.quiz_next(cx),
            "enter" if matches!(self.quiz.phase, Phase::Done | Phase::Failed) => self.open_quiz(cx),
            _ => {}
        }
        true
    }

    pub fn render_quiz(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.quiz.open {
            return None;
        }
        let t = ui::theme(cx);
        let vp = window.viewport_size();
        let (vw, vh) = (f32::from(vp.width), f32::from(vp.height) - crate::shell::TITLEBAR);
        let q = &self.quiz;
        let dim = white_a(0.7);
        let title = |s: String| ui::txt(30., 36., 800., gpui::white()).text_center().child(s);
        let text = |s: String| ui::txt(16., 23., 400., dim).text_center().max_w(px(460.)).child(s);
        let mut col = div().flex().flex_col().items_center().gap(px(18.)).w(px((vw - 48.).min(680.)));
        let top = div()
            .w_full()
            .flex()
            .justify_between()
            .child(ui::txt(15., 20., 650., dim).child(trf("Song {n} of {total}", &[("n", &(q.log.len() + usize::from(q.phase != Phase::Answer)).min(ROUNDS).to_string()), ("total", &ROUNDS.to_string())])))
            .child(
                div()
                    .flex()
                    .gap(px(14.))
                    .when(q.streak > 1, |d| d.child(ui::txt(15., 20., 650., t.accent).child(trf("{n} in a row", &[("n", &q.streak.to_string())]))))
                    .child(ui::txt(15., 20., 750., gpui::white()).child(trf("{n} points", &[("n", &q.score.to_string())]))),
            );
        match q.phase {
            Phase::Failed => {
                col = col
                    .child(icon("GameController02Icon", 54.).text_color(t.accent))
                    .child(title(tr("Not enough songs yet")))
                    .child(text(tr("The game is made from songs you played, liked or downloaded. Listen a little more, or like a few songs, then try again")))
                    .child(ghost("quiz-close", tr("Close"), 1.).on_click(cx.listener(|this, _, _, cx| this.close_quiz(cx))));
            }
            Phase::Loading | Phase::Playing | Phase::Answer => {
                let round = q.rounds.get(q.at).cloned();
                let left = match q.phase {
                    Phase::Playing => (1. - q.since.elapsed().as_secs_f32() / TIME).clamp(0., 1.),
                    Phase::Loading => 1.,
                    _ => 0.,
                };
                if q.phase == Phase::Playing {
                    window.request_animation_frame();
                }
                let shown = q.phase == Phase::Answer;
                let (picked, gained) = (q.picked, q.gained);
                // The cover is the answer, so it only shows afterwards.
                let size = (vh * 0.26).clamp(120., 220.);
                let art = match (&round, shown) {
                    (Some(r), true) => {
                        let s = r.song();
                        ui::cover(CoverOpts { src: s.cover.as_deref(), w: size, h: size, radius: 20., round: false, video_id: Some(&s.id) }, cx)
                    }
                    _ => {
                        let beat = if q.phase == Phase::Playing { (q.since.elapsed().as_secs_f32() * 5.).sin().abs() } else { 0. };
                        div()
                            .size(px(size))
                            .rounded(px(20.))
                            .bg(white_a(0.08 + 0.05 * beat))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(if q.phase == Phase::Loading { ui::spinner(34., 3., gpui::white()) } else { icon("AudioWave01Icon", size * (0.34 + 0.04 * beat)).text_color(t.accent).into_any_element() })
                            .into_any_element()
                    }
                };
                let head = match (q.phase, picked, &round) {
                    (Phase::Loading, ..) => tr("Get ready…"),
                    (Phase::Answer, Some(p), Some(r)) if p == r.right => trf("Right! +{n}", &[("n", &gained.to_string())]),
                    (Phase::Answer, None, _) => tr("Time's up"),
                    (Phase::Answer, ..) => tr("Not this one"),
                    _ => tr("Which song is this?"),
                };
                col = col
                    .child(top)
                    .child(
                        div()
                            .w_full()
                            .h(px(6.))
                            .rounded_full()
                            .bg(white_a(0.14))
                            .child(div().h_full().rounded_full().w(gpui::relative(left)).bg(if left < 0.25 { t.danger } else { t.accent })),
                    )
                    .child(art)
                    .child(title(head));
                if let Some(r) = round.filter(|_| q.phase != Phase::Loading) {
                    let mut grid = div().w_full().flex().flex_col().gap(px(10.));
                    for (i, o) in r.options.iter().enumerate() {
                        let (bg, edge) = match (shown, i == r.right, picked == Some(i)) {
                            (true, true, _) => (hex(0x1f7a4d), hex(0x46c98a)),
                            (true, _, true) => (hex(0x7a2a2a), hex(0xe07a6e)),
                            _ => (white_a(0.09), white_a(0.16)),
                        };
                        grid = grid.child(
                            div()
                                .id(("quiz-o", i))
                                .w_full()
                                .flex()
                                .items_center()
                                .gap(px(14.))
                                .px(px(18.))
                                .h(px(60.))
                                .rounded(px(16.))
                                .border_1()
                                .border_color(edge)
                                .bg(bg)
                                .when(shown && i != r.right && picked != Some(i), |d| d.opacity(0.45))
                                .when(!shown, |d| d.cursor_pointer().hover(|s| s.bg(white_a(0.17))).on_click(cx.listener(move |this, _, _, cx| this.quiz_answer(Some(i), cx))))
                                .child(ui::txt(15., 20., 750., white_a(0.55)).w(px(16.)).flex_none().child((i + 1).to_string()))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .child(ui::one_line(ui::txt(17., 22., 650., gpui::white())).child(o.title.clone()))
                                        .child(ui::one_line(ui::txt(13., 18., 400., white_a(0.72))).child(ui::artists_line(&o.artists))),
                                ),
                        );
                    }
                    col = col.child(grid);
                    if shown {
                        col = col.child(ghost("quiz-next", tr("Next"), 1.).on_click(cx.listener(|this, _, _, cx| this.quiz_next(cx))));
                    }
                }
            }
            Phase::Done => {
                let right = q.log.iter().filter(|l| l.1).count();
                let words = match right {
                    ROUNDS => tr("Perfect. Nothing gets past you"),
                    7.. => tr("You really know your music"),
                    4.. => tr("Not bad at all"),
                    _ => tr("Your own songs surprised you"),
                };
                col = col
                    .child(icon("ChampionIcon", 50.).text_color(t.accent))
                    .child(ui::txt(56., 60., 850., gpui::white()).child(q.score.to_string()))
                    .child(title(words))
                    .child(text(format!(
                        "{} · {}",
                        trf("{n} of {total} right", &[("n", &right.to_string()), ("total", &q.log.len().to_string())]),
                        if q.new_best { tr("New best score!") } else { trf("Best score: {n}", &[("n", &q.best.to_string())]) }
                    )));
                let mut list = div().id("quiz-log").w_full().max_h(px((vh - 460.).max(120.))).overflow_y_scroll().flex().flex_col().gap(px(6.));
                for (i, (s, ok)) in q.log.iter().enumerate() {
                    list = list.child(
                        div()
                            .id(("quiz-l", i))
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .px(px(12.))
                            .h(px(48.))
                            .rounded(px(12.))
                            .bg(white_a(0.07))
                            .cursor_pointer()
                            .hover(|s| s.bg(white_a(0.14)))
                            .tooltip(ui::tooltip(tr("Play")))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let songs: Vec<Track> = this.quiz.log.iter().map(|l| l.0.clone()).collect();
                                this.quiz.was_playing = false;
                                this.close_quiz(cx);
                                this.play_tracks(&songs, i, None, cx);
                            }))
                            .child(ui::cover(CoverOpts { src: s.cover.as_deref(), w: 34., h: 34., radius: 6., round: false, video_id: Some(&s.id) }, cx))
                            .child(ui::one_line(ui::txt(14., 20., 550., gpui::white())).flex_1().min_w_0().child(format!("{} · {}", s.title, ui::artists_line(&s.artists))))
                            .child(icon(if *ok { "Tick02Icon" } else { "Cancel01Icon" }, 20.).text_color(if *ok { hex(0x46c98a) } else { hex(0xe07a6e) })),
                    );
                }
                col = col.child(list).child(
                    div()
                        .flex()
                        .gap(px(10.))
                        .child(ghost("quiz-again", tr("Play again"), 1.).bg(t.accent).text_color(t.accent_fg).hover(|s| s.opacity(0.92)).on_click(cx.listener(|this, _, _, cx| this.open_quiz(cx))))
                        .child(ghost("quiz-close", tr("Close"), 1.).on_click(cx.listener(|this, _, _, cx| this.close_quiz(cx)))),
                );
            }
        }
        let close = div()
            .id("quiz-x")
            .absolute()
            .top(px(16.))
            .right(px(18.))
            .size(px(40.))
            .rounded_full()
            .border_1()
            .border_color(white_a(0.18))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.bg(white_a(0.2)))
            .tooltip(ui::tooltip(format!("{} (Esc)", tr("Close"))))
            .on_click(cx.listener(|this, _, _, cx| this.close_quiz(cx)))
            .child(icon("Cancel01Icon", 20.));
        let root = div()
            .id("quiz")
            .absolute()
            .top(px(crate::shell::TITLEBAR))
            .left_0()
            .w(px(vw))
            .h(px(vh))
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .bg(gpui::linear_gradient(160., gpui::linear_color_stop(hex(0x2a1838), 0.), gpui::linear_color_stop(hex(0x0c0b0a), 0.75)))
            .text_color(gpui::white())
            .font_family(ui::FONT)
            .font_features(ui::features())
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(ui::overlay_mark("quiz"))
            .child(col)
            .child(close);
        Some(deferred(div().absolute().inset_0().child(root)).with_priority(30).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::SeedableRng;

    fn song(i: usize, artist: usize) -> (Track, f64) {
        (Track { id: format!("s{i}"), title: format!("Song {i}"), artists: vec![format!("A{artist}")], duration: Some(200), ..Default::default() }, 1.)
    }

    #[test]
    fn rounds_are_fair() {
        let pool: Vec<_> = (0..40).map(|i| song(i, i % 8)).collect();
        let mut rng = rand::rngs::StdRng::seed_from_u64(7);
        let rounds = make_rounds(&pool, 15, &mut rng);
        assert_eq!(rounds.len(), 15);
        let asked: HashSet<&str> = rounds.iter().map(|r| r.song().id.as_str()).collect();
        assert_eq!(asked.len(), 15);
        for r in &rounds {
            let ids: HashSet<&str> = r.options.iter().map(|o| o.id.as_str()).collect();
            assert_eq!((r.options.len(), ids.len()), (4, 4));
            assert!(r.at >= 0. && r.at <= 175.);
            let who = &r.song().artists[0];
            assert_eq!(r.options.iter().filter(|o| &o.artists[0] == who).count(), 2);
        }
        // The right answer isn't always in the same place.
        assert!((0..4).all(|i| rounds.iter().any(|r| r.right == i)));
    }

    #[test]
    fn small_libraries() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(1);
        assert!(make_rounds(&(0..11).map(|i| song(i, i)).collect::<Vec<_>>(), 15, &mut rng).is_empty());
        // One artist only: still four different answers.
        let one: Vec<_> = (0..12).map(|i| song(i, 0)).collect();
        assert!(make_rounds(&one, 15, &mut rng).iter().all(|r| r.options.len() == 4));
    }

    #[test]
    fn quicker_is_worth_more() {
        assert_eq!(points(0., 0), 1000);
        assert_eq!(points(TIME, 0), 500);
        assert!(points(3., 0) > points(6., 0));
        assert_eq!(points(TIME, 99), 750);
    }
}
