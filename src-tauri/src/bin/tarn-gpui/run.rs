//! Running: every song goes at the pace of one's steps, in its own key. Pick
//! the steps a minute (or tap them), and Tarn picks songs that are close to
//! that already, out of those played, or keeps the queue as it is.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use gpui::{div, prelude::*, px, AnyElement, Context};
use rand::seq::SliceRandom;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tarn_lib::models::Track;

use crate::app::Tarn;
use crate::bridge::Bridge;
use crate::dialogs::Dialog;
use crate::i18n::{tr, trf};
use crate::pages::stats::Listen;
use crate::store;
use crate::theme::{with_alpha, Theme};
use crate::ui::{self, BtnStyle};

const KEY: &str = "tarn.run.v1";
const STEPS: std::ops::RangeInclusive<u32> = 90..=210;
const PACES: [(&str, u32); 5] = [("Walk", 115), ("Fast walk", 130), ("Jog", 155), ("Run", 170), ("Sprint", 185)];
/// Songs are never bent more than this.
const SLOWEST: f64 = 0.84;
const FASTEST: f64 = 1.2;

#[derive(Clone, Copy, Serialize, Deserialize)]
struct Saved {
    steps: u32,
    /// Keep the queue, only change the speed.
    keep: bool,
}

pub struct RunUi {
    pub on: bool,
    set: Saved,
    taps: Vec<Instant>,
    /// Songs with a known tempo, for the count and the picking.
    pool: Vec<(Track, f64)>,
    looking: bool,
    /// The song the pace was last worked out for, and whether that worked.
    song: String,
    known: bool,
}

impl RunUi {
    pub fn load() -> Self {
        let set = store::get::<Saved>(KEY).filter(|s| STEPS.contains(&s.steps)).unwrap_or(Saved { steps: 165, keep: false });
        Self { on: false, set, taps: vec![], pool: vec![], looking: false, song: String::new(), known: false }
    }

    pub fn steps(&self) -> u32 {
        self.set.steps
    }
}

/// How fast a song has to go for its beat (or half of it, or two beats) to
/// fall on every step. None when it would be bent too much.
fn speed(bpm: f64, steps: u32) -> Option<f64> {
    [0.5, 1.0, 2.0].map(|k| steps as f64 / (bpm * k)).into_iter().min_by(|a, b| a.ln().abs().total_cmp(&b.ln().abs())).filter(|s| (SLOWEST..=FASTEST).contains(s))
}

/// Songs for a run: those closest to the pace, in no order, no artist twice in
/// a row when it can be helped.
fn pick(pool: &[(Track, f64)], steps: u32, rng: &mut impl rand::Rng) -> Vec<Track> {
    let off = |b: f64| speed(b, steps).map_or(9.0, |s| s.ln().abs());
    let mut v: Vec<&Track> = vec![];
    for limit in [0.05, 0.08, 0.12, 0.17, 0.2] {
        v = pool.iter().filter(|(_, b)| off(*b) <= limit).map(|(t, _)| t).collect();
        if v.len() >= 20 {
            break;
        }
    }
    v.shuffle(rng);
    v.truncate(60);
    let mut out: Vec<Track> = vec![];
    while !v.is_empty() {
        let last = out.last().and_then(|t| t.artists.first().cloned());
        let i = v.iter().position(|t| t.artists.first() != last.as_ref()).unwrap_or(0);
        out.push(v.remove(i).clone());
    }
    out
}

/// Steps a minute out of a few taps, leaving out one that came late.
fn tapped(t: &[Instant]) -> Option<u32> {
    let mut gaps: Vec<f64> = t.windows(2).map(|w| (w[1] - w[0]).as_secs_f64()).collect();
    if gaps.len() < 3 {
        return None;
    }
    gaps.sort_by(f64::total_cmp);
    let mid = gaps[gaps.len() / 2];
    let near: Vec<f64> = gaps.into_iter().filter(|g| (g / mid - 1.0).abs() < 0.25).collect();
    Some((60.0 * near.len() as f64 / near.iter().sum::<f64>()).round() as u32)
}

impl Tarn {
    /// Songs that count as his: played this year, in the queue, liked.
    pub fn own_songs(&self, listens: &[Listen]) -> Vec<Track> {
        let mut seen = HashSet::new();
        let liked = self.library.as_ref().map(|l| l.liked.as_slice()).unwrap_or_default();
        listens
            .iter()
            .rev()
            .map(|l| &l.track)
            .chain(&self.player.queue)
            .chain(liked)
            .chain(&self.likes)
            .filter(|t| !t.id.is_empty() && !t.is_episode && !tarn_lib::spotify::is_spotify(&t.id) && seen.insert(t.id.clone()))
            .cloned()
            .collect()
    }

    pub fn open_run(&mut self, cx: &mut Context<Self>) {
        self.close_menu(cx);
        self.dialog = Some(Dialog::Run);
        self.run.taps.clear();
        self.run.looking = true;
        cx.notify();
        let since = chrono::Local::now().timestamp() - 365 * 86400;
        self.call::<Vec<Listen>>("get_listens", json!({ "since": since }), cx, |this, r, cx| {
            let songs = this.own_songs(&r.unwrap_or_default());
            let Some(be) = &cx.global::<Bridge>().be else { return };
            let ids: Vec<String> = songs.iter().map(|t| t.id.clone()).collect();
            let tempos: HashMap<String, f64> = be.tempos(&ids);
            this.run.pool = songs.into_iter().filter_map(|t| tempos.get(&t.id).map(|b| (t, *b))).collect();
            this.run.looking = false;
            cx.notify();
        });
    }

    fn run_set(&mut self, steps: u32, cx: &mut Context<Self>) {
        self.run.set.steps = steps.clamp(*STEPS.start(), *STEPS.end());
        store::set(KEY, &self.run.set);
        if self.run.on {
            self.run.song.clear();
            self.run_tick(cx);
        }
        cx.notify();
    }

    fn run_tap(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        // A pause starts over.
        if self.run.taps.last().is_some_and(|t| now.duration_since(*t).as_secs_f64() > 1.5) {
            self.run.taps.clear();
        }
        self.run.taps.push(now);
        let n = self.run.taps.len();
        if n > 12 {
            self.run.taps.remove(0);
        }
        if let Some(s) = tapped(&self.run.taps) {
            self.run_set(s, cx);
        }
        cx.notify();
    }

    fn run_start(&mut self, cx: &mut Context<Self>) {
        let keep = self.run.set.keep && !self.player.queue.is_empty();
        if !keep {
            let songs = pick(&self.run.pool, self.run.set.steps, &mut rand::thread_rng());
            if songs.is_empty() {
                return;
            }
            self.play_tracks(&songs, 0, None, cx);
        } else if !self.player.playing {
            self.send("resume", json!({}), cx);
        }
        self.run.on = true;
        self.run.song.clear();
        self.close_dialog(cx);
        self.info(trf("Running at {n} steps a minute", &[("n", &self.run.set.steps.to_string())]), 3000, cx);
        self.run_tick(cx);
    }

    pub fn run_stop(&mut self, cx: &mut Context<Self>) {
        self.run.on = false;
        self.run.song.clear();
        if let Some(be) = &cx.global::<Bridge>().be {
            be.set_pace(None);
        }
        cx.notify();
    }

    /// Called on every player update: a new song needs a speed of its own.
    pub fn run_tick(&mut self, cx: &mut Context<Self>) {
        if !self.run.on {
            return;
        }
        let Some(id) = self.player.track.as_ref().map(|t| t.id.clone()) else { return };
        if self.run.song == id && self.run.known {
            return;
        }
        let Some(be) = &cx.global::<Bridge>().be else { return };
        let bpm = be.tempos(std::slice::from_ref(&id)).get(&id).copied();
        // Until it is measured it goes at its own speed.
        if self.run.song != id || bpm.is_some() {
            be.set_pace(Some(bpm.and_then(|b| speed(b, self.run.set.steps)).unwrap_or(1.0)));
        }
        if self.run.song != id && bpm.is_none() {
            be.measure(&id);
        }
        // Have the next one measured in time.
        if self.run.song != id {
            if let Some(n) = self.player.queue.get(self.player.index + 1) {
                be.measure(&n.id);
            }
        }
        self.run.known = bpm.is_some();
        self.run.song = id;
    }

    /// Beside the seek bar while running: what pace, and the way back to the dialog.
    pub fn run_chip(&self, id: &'static str, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id(id)
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(7.))
            .py(px(1.))
            .border_1()
            .border_color(with_alpha(t.accent, 0.5))
            .rounded_full()
            .bg(t.bg_player)
            .text_color(t.accent)
            .text_size(px(10.5))
            .line_height(px(14.))
            .cursor_pointer()
            .hover(|s| s.opacity(0.8))
            .tooltip(ui::tooltip(tr("Running mode")))
            .on_click(cx.listener(|this, _, _, cx| this.open_run(cx)))
            .child(ui::icon("RunningShoesIcon", 11.))
            .child(self.run.set.steps.to_string())
            .into_any_element()
    }

    pub fn render_run(&mut self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let steps = self.run.set.steps;
        let round = |id: &'static str, icon: &'static str, by: i32, cx: &mut Context<Self>| {
            let (h, c) = (t.bg_hover, t.text);
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(40.))
                .rounded_full()
                .border_1()
                .border_color(t.line_2)
                .text_color(t.text_2)
                .cursor_pointer()
                .hover(move |s| s.bg(h).text_color(c))
                .on_click(cx.listener(move |this, _, _, cx| this.run_set((this.run.set.steps as i32 + by) as u32, cx)))
                .child(ui::icon(icon, 18.))
        };
        let number = div()
            .id("run-n")
            .flex()
            .items_center()
            .justify_center()
            .gap(px(22.))
            .mt(px(14.))
            .on_scroll(cx.listener(|this, e: &gpui::ScrollEvent, window, cx| {
                let dy = f32::from(e.delta.pixel_delta(window.line_height()).y);
                if dy.abs() > 1. {
                    this.run_set(this.run.set.steps.saturating_add_signed(if dy > 0. { 1 } else { -1 }), cx);
                }
                cx.stop_propagation();
            }))
            .child(round("run-less", "MinusSignIcon", -1, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .w(px(130.))
                    .child(ui::txt(56., 60., 700., t.text).font_family(ui::fam(52.)).child(steps.to_string()))
                    .child(ui::txt(12., 16., 500., t.text_3).child(tr("steps a minute"))),
            )
            .child(round("run-more", "PlusSignIcon", 1, cx));
        let mut paces = div().flex().flex_wrap().justify_center().gap(px(6.)).mt(px(16.));
        for (i, (name, n)) in PACES.into_iter().enumerate() {
            let on = n == steps;
            let hov = t.bg_hover;
            paces = paces.child(
                div()
                    .id(("run-p", i))
                    .px(px(12.))
                    .py(px(6.))
                    .rounded_full()
                    .text_size(px(12.5))
                    .line_height(px(17.))
                    .font_weight(ui::fw(600.))
                    .cursor_pointer()
                    .map(|d| if on { d.bg(t.accent).text_color(t.accent_fg) } else { d.bg(t.bg_active).text_color(t.text_2).hover(move |s| s.bg(hov)) })
                    .on_click(cx.listener(move |this, _, _, cx| this.run_set(n, cx)))
                    .child(tr(name)),
            );
        }
        let tapping = !self.run.taps.is_empty();
        let hov = t.bg_hover;
        let tap = div()
            .id("run-tap")
            .mt(px(14.))
            .py(px(13.))
            .flex()
            .justify_center()
            .rounded(px(12.))
            .border_1()
            .border_dashed()
            .border_color(if tapping { t.accent } else { t.line_2 })
            .when(tapping, |d| d.bg(with_alpha(t.accent, 0.08)))
            .text_size(px(13.))
            .font_weight(ui::fw(550.))
            .text_color(t.text_2)
            .cursor_pointer()
            .hover(move |s| s.bg(hov))
            // On the way down: that is when a step lands.
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| this.run_tap(cx)))
            .child(if tapping && self.run.taps.len() < 4 { tr("Keep going…") } else { tr("Or tap here at your own pace") });

        let has_queue = !self.player.queue.is_empty();
        let keep = self.run.set.keep && has_queue;
        let mut from = div().flex().gap(px(8.)).mt(px(14.));
        for (id, label, k) in [("run-pick", "Songs picked by Tarn", false), ("run-keep", "My queue", true)] {
            if k && !has_queue {
                continue;
            }
            from = from.child(ui::text_btn(id, tr(label), if k == keep { BtnStyle::GhostOn } else { BtnStyle::Ghost }, true, t).on_click(cx.listener(move |this, _, _, cx| {
                this.run.set.keep = k;
                store::set(KEY, &this.run.set);
                cx.notify();
            })));
        }
        let fit = self.run.pool.iter().filter(|(_, b)| speed(*b, steps).is_some()).count();
        let note = match (keep, self.run.looking, fit) {
            (true, ..) => tr("Songs too far from your pace play at their own speed"),
            (_, true, _) => tr("Counting your songs…"),
            (_, _, 0) => tr("No song you've played goes at this pace yet. Tarn learns their tempo as you listen"),
            (_, _, 1) => tr("One song you've played goes at this pace"),
            (_, _, n) => trf("{n} songs you've played go at this pace", &[("n", &n.to_string())]),
        };
        let ready = keep || fit > 0;
        self.dlg_box(440., 22., t, cx)
            .flex()
            .flex_col()
            .child(ui::txt(18., 24., 700., t.text).child(tr("Running mode")))
            .child(ui::txt(13., 18., 450., t.text_2).mt(px(2.)).child(tr("Every song on the beat of your steps, in its own key")))
            .child(number)
            .child(paces)
            .child(tap)
            .child(from)
            .child(ui::txt(12., 17., 450., t.text_3).mt(px(9.)).child(note))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .mt(px(16.))
                    .child(div().flex_1())
                    .when(self.run.on, |d| {
                        d.child(ui::text_btn("run-stop", tr("Stop"), BtnStyle::Ghost, false, t).on_click(cx.listener(|this, _, _, cx| {
                            this.run_stop(cx);
                            this.close_dialog(cx);
                        })))
                    })
                    .when(!self.run.on, |d| d.child(ui::text_btn("run-no", tr("Cancel"), BtnStyle::Ghost, false, t).on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx)))))
                    .child(ui::text_btn("run-go", tr("Start"), BtnStyle::Primary, false, t).when(!ready, |d| d.opacity(0.4)).on_click(cx.listener(|this, _, _, cx| this.run_start(cx)))),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use rand::SeedableRng;

    use super::*;

    #[test]
    fn steps_on_the_beat() {
        let near = |a: Option<f64>, b: f64| assert!((a.unwrap() - b).abs() < 1e-3, "{a:?} {b}");
        near(speed(170., 170), 1.0);
        near(speed(85., 170), 1.0);
        near(speed(90., 170), 0.9444);
        near(speed(160., 85), 1.0625);
        assert!(speed(120., 170).is_none());
    }

    #[test]
    fn picks_the_close_ones() {
        let song = |i: usize, bpm: f64| (Track { id: i.to_string(), artists: vec![format!("A{}", i % 4)], ..Default::default() }, bpm);
        let mut pool: Vec<_> = (0..30).map(|i| song(i, 168. + (i % 5) as f64)).collect();
        pool.extend((30..60).map(|i| song(i, 120.)));
        pool.extend((60..70).map(|i| song(i, 150.)));
        let v = pick(&pool, 170, &mut rand::rngs::StdRng::seed_from_u64(1));
        assert_eq!(v.len(), 30);
        assert!(v.iter().all(|t| t.id.parse::<usize>().unwrap() < 30));
        assert!(v.windows(2).filter(|w| w[0].artists == w[1].artists).count() <= 3);
        // Few close ones: further ones too.
        assert_eq!(pick(&pool[60..], 170, &mut rand::rngs::StdRng::seed_from_u64(1)).len(), 10);
    }

    #[test]
    fn tapping() {
        let a = Instant::now();
        let at = |ms: &[u64]| ms.iter().map(|m| a + Duration::from_millis(*m)).collect::<Vec<_>>();
        assert_eq!(tapped(&at(&[0, 350, 710])), None);
        assert_eq!(tapped(&at(&[0, 350, 710, 1060, 1400])), Some(171));
        // One missed.
        assert_eq!(tapped(&at(&[0, 350, 700, 1400, 1750, 2100])), Some(171));
    }
}
