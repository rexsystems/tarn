//! Player bar (`footer.player` in App.svelte) with the seek / volume sliders,
//! like / dislike / save / radio, transport and the right-hand controls
//! (AutoMix, queue, sleep timer, phone remote, jam, volume, mini player).

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use gpui::{
    div, linear_color_stop, linear_gradient, prelude::*, px, AnyElement, Context, Entity, MouseButton, SharedString,
    TextRun, Window,
};
use serde_json::json;

use crate::app::{Tarn, ToastKind};
use crate::bridge::Bridge;
use tarn_lib::local_files::is_local;
use tarn_lib::HapticsStatus;
use crate::i18n::{tr, trf};
use crate::menus::MenuEntry;
use crate::shell::PLAYER;
use crate::slider::{fmt_pct, fmt_time, Slider, SliderEvent, SliderLook};
use crate::theme::{fade, rgba8};
use crate::ui::{self, cover, Btn, CoverOpts, IconBtn};

/// Sleep timer: after N minutes, or when this track ends.
#[derive(Clone, Debug)]
pub enum SleepMode {
    Time { at: Instant },
    Track { id: String },
}

const HAPTICS_KEY: &str = "tarn.haptics_max";
pub const HAPTICS_MAX: u32 = 50;

/// Saved strength limit of the bass haptics, percent.
pub fn haptics_max() -> u32 {
    crate::store::get(HAPTICS_KEY).unwrap_or(HAPTICS_MAX)
}

/// State the player bar keeps beside `PlayerState`.
pub struct PlayerUi {
    pub seek: Entity<Slider>,
    pub vol: Entity<Slider>,
    /// Playlists holding the current song (`savedIn`).
    pub saved_vid: String,
    pub saved_ids: HashSet<String>,
    /// Playlists we added songs to this session, by video id.
    pub added_here: HashMap<String, HashSet<String>>,
    saved_gen: u64,
    pub sleep: Option<SleepMode>,
    sleep_gen: u64,
    pub sleep_btn: (f32, f32),
    pub save_btn: (f32, f32),
    pub marquee_epoch: Instant,
    pub marquee_for: String,
}

pub fn pl_key(id: &str) -> String {
    id.strip_prefix("VL").unwrap_or(id).to_string()
}

const FX: [(&str, f64, bool, f64); 3] = [("normal", 1., false, 0.), ("nightcore", 1.25, false, 0.), ("slowed", 0.85, false, 0.35)];

impl Tarn {
    pub fn init_player_ui(cx: &mut Context<Self>) -> PlayerUi {
        let seek = cx.new(|_| {
            let mut s = Slider::new(SliderLook::Seek);
            s.show_tip = true;
            s.format = fmt_time;
            s
        });
        let vol = cx.new(|_| {
            let mut s = Slider::new(SliderLook::Plain);
            s.max = 1.;
            s.step = 0.01;
            s.live = true;
            s.wheel = true;
            s.show_tip = true;
            s.scrub_tip = false;
            s.format = fmt_pct;
            s
        });
        cx.subscribe(&seek, |this: &mut Self, _, ev: &SliderEvent, cx| {
            if let SliderEvent::Change(v) = ev {
                this.commit_seek(*v as f64, cx);
            }
        })
        .detach();
        cx.subscribe(&vol, |this: &mut Self, _, ev: &SliderEvent, cx| {
            if let SliderEvent::Input(v) = ev {
                this.set_volume_precise(*v, cx);
            }
        })
        .detach();
        PlayerUi {
            seek,
            vol,
            saved_vid: String::new(),
            saved_ids: HashSet::new(),
            added_here: HashMap::new(),
            saved_gen: 0,
            sleep: None,
            sleep_gen: 0,
            sleep_btn: (0., 0.),
            save_btn: (0., 0.),
            marquee_epoch: Instant::now(),
            marquee_for: String::new(),
        }
    }

    // ---- saved-in-playlist lookup (curSaved) ------------------------------------

    pub fn cur_saved(&self) -> bool {
        let Some(t) = &self.player.track else { return false };
        if self.pui.saved_vid != t.id {
            return false;
        }
        let pls = self.library.as_ref().map(|l| &l.playlists);
        self.pui.saved_ids.iter().any(|id| pls.map(|p| p.iter().any(|x| pl_key(&x.id) == *id)).unwrap_or(false))
    }

    /// Called when the current track changes.
    pub fn saved_track_changed(&mut self, cx: &mut Context<Self>) {
        let vid = self.player.track.as_ref().map(|t| t.id.clone()).unwrap_or_default();
        if vid.is_empty() || vid == self.pui.saved_vid || !self.auth.signed_in || self.off.offline || is_local(&vid) {
            return;
        }
        let local = self.pui.added_here.get(&vid).cloned().unwrap_or_default();
        self.pui.saved_vid = vid.clone();
        self.pui.saved_ids = local;
        self.pui.saved_gen += 1;
        let gen = self.pui.saved_gen;
        // Skip songs that are only passing by.
        self.after(700, cx, move |this, cx| {
            if this.pui.saved_gen != gen {
                return;
            }
            let v2 = vid.clone();
            this.call::<Vec<String>>("playlists_containing", json!({ "videoId": vid }), cx, move |this, r, cx| {
                if this.player.track.as_ref().map(|t| t.id.as_str()) != Some(v2.as_str()) {
                    return;
                }
                if let Ok(ids) = r {
                    let mut set: HashSet<String> = ids.iter().map(|i| pl_key(i)).collect();
                    if let Some(h) = this.pui.added_here.get(&v2) {
                        set.extend(h.iter().cloned());
                    }
                    this.pui.saved_ids = set;
                    cx.notify();
                }
            });
        });
    }

    pub fn mark_added(&mut self, pid: &str, vid: &str) {
        let k = pl_key(pid);
        self.pui.added_here.entry(vid.to_string()).or_default().insert(k.clone());
        if self.pui.saved_vid == vid {
            self.pui.saved_ids.insert(k);
        }
    }

    pub fn add_to_playlist(&mut self, pid: &str, vid: &str, cx: &mut Context<Self>) {
        if vid.is_empty() || self.local_only(vid, cx) || self.need_account("playlist", cx) {
            return;
        }
        if pid.is_empty() {
            self.open_new_playlist(Some(vid.to_string()), cx);
            return;
        }
        if pid.starts_with("pending:") {
            self.info(tr("Still creating this playlist…"), 2000, cx);
            return;
        }
        let name = self.library.as_ref().and_then(|l| l.playlists.iter().find(|p| p.id == pid)).map(|p| p.name.clone());
        let msg = match &name {
            Some(n) => trf("Added to {name}", &[("name", n)]),
            None => tr("Added to playlist"),
        };
        self.info(msg, 2000, cx);
        self.mark_added(pid, vid);
        let (p2, v2) = (pid.to_string(), vid.to_string());
        self.call::<serde_json::Value>("playlist_add", json!({ "playlistId": pid, "videoId": vid }), cx, move |this, r, cx| {
            if let Err(e) = r {
                if let Some(s) = this.pui.added_here.get_mut(&v2) {
                    s.remove(&pl_key(&p2));
                }
                if this.pui.saved_vid == v2 {
                    this.pui.saved_ids.remove(&pl_key(&p2));
                }
                this.fail(&e, "Couldn't add to this playlist", cx);
            }
        });
    }

    pub fn open_save_menu(&mut self, cx: &mut Context<Self>) {
        let Some(vid) = self.player.track.as_ref().map(|t| t.id.clone()) else { return };
        if self.local_only(&vid, cx) || self.need_account("playlist", cx) {
            return;
        }
        let pls: Vec<_> = self
            .library
            .as_ref()
            .map(|l| l.playlists.iter().filter(|p| p.id != "LM" && p.id != "SE").cloned().collect())
            .unwrap_or_default();
        let n = pls.len() as f32;
        let (bx, by) = self.pui.save_btn;
        let h = (12. + 9. + 40. * (n + 1.)).min(self.win_h - 16.);
        let x = (bx - 114.).max(8.);
        let y = (by - h - 6.).max(8.);
        let mut entries = vec![{
            let v = vid.clone();
            MenuEntry::new(tr("New playlist…"), move |this, _, cx| this.add_to_playlist("", &v, cx)).icon("PlayListAddIcon")
        }];
        if !pls.is_empty() {
            entries.push(MenuEntry::Sep);
        }
        for p in pls {
            let has = self.pui.saved_vid == vid && self.pui.saved_ids.contains(&pl_key(&p.id));
            let (pid, name, v) = (p.id.clone(), p.name.clone(), vid.clone());
            entries.push(
                MenuEntry::new(p.name.clone(), move |this, _, cx| {
                    if has {
                        this.info(trf("Already in {name}", &[("name", &name)]), 2000, cx);
                    } else {
                        this.add_to_playlist(&pid, &v, cx);
                    }
                })
                .icon(if has { "Tick02Icon" } else { "Playlist01Icon" }),
            );
        }
        self.open_menu(x, y, entries, cx);
    }

    // ---- sleep timer (SleepTimer.svelte) ---------------------------------------

    pub fn sleep_left(&self) -> String {
        match &self.pui.sleep {
            None => String::new(),
            Some(SleepMode::Track { .. }) => "end".into(),
            Some(SleepMode::Time { at }) => {
                let s = at.saturating_duration_since(Instant::now()).as_secs_f32().ceil();
                let m = (s / 60.).ceil() as u32;
                if m >= 60 {
                    format!("{}h{:02}", m / 60, m % 60)
                } else {
                    format!("{m}m")
                }
            }
        }
    }

    fn sleep_fire(&mut self, cx: &mut Context<Self>) {
        self.pui.sleep = None;
        self.pui.sleep_gen += 1;
        self.send("pause", json!({}), cx);
        self.info(tr("Sleep timer: paused"), 2600, cx);
    }

    pub fn set_sleep(&mut self, m: Option<SleepMode>, cx: &mut Context<Self>) {
        self.pui.sleep = m;
        self.pui.sleep_gen += 1;
        let gen = self.pui.sleep_gen;
        if matches!(self.pui.sleep, Some(SleepMode::Time { .. })) {
            cx.spawn(async move |this, cx| loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let go = this
                    .update(cx, |this, cx| {
                        if this.pui.sleep_gen != gen {
                            return false;
                        }
                        if let Some(SleepMode::Time { at }) = &this.pui.sleep {
                            if Instant::now() >= *at {
                                this.sleep_fire(cx);
                                return false;
                            }
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !go {
                    break;
                }
            })
            .detach();
        }
        cx.notify();
    }

    /// End-of-track mode: called on every player update.
    pub fn sleep_check(&mut self, cx: &mut Context<Self>) {
        self.run_tick(cx);
        if let Some(SleepMode::Track { id }) = &self.pui.sleep {
            let cur = self.player.track.as_ref().map(|t| t.id.as_str()).unwrap_or("");
            if cur != id || (self.player.duration > 0. && self.player.position >= self.player.duration - 0.6) {
                self.sleep_fire(cx);
            }
        }
    }

    pub fn open_sleep_menu(&mut self, cx: &mut Context<Self>) {
        if self.menu.is_some() && self.menu_kind == Some("sleep") {
            self.close_menu(cx);
            return;
        }
        let (bx, by) = self.pui.sleep_btn;
        let x = (bx - 228.).min(self.win_w - 236.).max(8.);
        let y = (by - 280.).max(8.);
        let mut entries = vec![];
        for m in [15u32, 30, 45, 60, 90] {
            let label = if m >= 60 && m % 60 == 0 {
                tr(if m > 60 { "2 hours" } else { "1 hour" })
            } else {
                trf("{n} minutes", &[("n", &m.to_string())])
            };
            entries.push(MenuEntry::new(label, move |this, _, cx| {
                this.set_sleep(Some(SleepMode::Time { at: Instant::now() + Duration::from_secs(m as u64 * 60) }), cx)
            }));
        }
        let tid = self.player.track.as_ref().map(|t| t.id.clone());
        let has = tid.is_some();
        entries.push(
            MenuEntry::new(tr("End of this track"), move |this, _, cx| {
                if let Some(id) = tid.clone() {
                    this.set_sleep(Some(SleepMode::Track { id }), cx);
                }
            })
            .disabled(!has),
        );
        if self.pui.sleep.is_some() {
            entries.push(MenuEntry::Sep);
            entries.push(MenuEntry::new(tr("Turn off sleep timer"), |this, _, cx| this.set_sleep(None, cx)).danger());
        }
        entries.push(MenuEntry::Sep);
        let a = &self.alarm.set;
        let label = if a.on { trf("Alarm: {time}", &[("time", &a.time())]) } else { tr("Alarm…") };
        entries.push(MenuEntry::new(label, |this, _, cx| this.open_alarm(cx)).icon("AlarmClockIcon"));
        if self.settings.run_mode {
            let label = if self.run.on { trf("Running: {n} steps a minute", &[("n", &self.run.steps().to_string())]) } else { tr("Running…") };
            entries.push(MenuEntry::new(label, |this, _, cx| this.open_run(cx)).icon("RunningShoesIcon"));
        }
        self.open_menu(x, y - if self.settings.run_mode { 90. } else { 50. }, entries, cx);
        self.menu_kind = Some("sleep");
    }

    // ---- speed chip ------------------------------------------------------------

    pub fn fx_preset(&self) -> &'static str {
        let s = &self.settings;
        for (name, sp, k, r) in FX {
            if (sp - s.speed).abs() < 0.001 && k == s.speed_keep_pitch && (r - s.reverb).abs() < 0.001 {
                return name;
            }
        }
        "custom"
    }

    pub fn apply_fx_preset(&mut self, name: &str, cx: &mut Context<Self>) {
        if let Some((_, sp, k, r)) = FX.iter().find(|p| p.0 == name) {
            self.settings.speed = *sp;
            self.settings.speed_keep_pitch = *k;
            self.settings.reverb = *r;
        } else if self.fx_preset() == "normal" {
            self.settings.speed = 1.1;
            self.settings.speed_keep_pitch = true;
            self.settings.reverb = 0.;
        }
        self.save_settings(cx);
    }

    /// Wheel over the cover / title nudges the volume.
    pub fn nudge_volume(&mut self, dy: f32, shift: bool, cx: &mut Context<Self>) {
        if self.player.track.is_none() || dy == 0. {
            return;
        }
        let step = if shift { 0.05 } else { 0.01 };
        let v = self.player.volume + if dy < 0. { -step } else { step };
        self.set_volume_precise(v, cx);
    }

    pub fn haptics_status(&self, cx: &Context<Self>) -> HapticsStatus {
        cx.global::<Bridge>().be.as_ref().map(|b| b.haptics_status()).unwrap_or_default()
    }

    pub fn set_haptics_max(&mut self, percent: u32, cx: &mut Context<Self>) {
        crate::store::set(HAPTICS_KEY, &percent);
        if let Some(be) = &cx.global::<Bridge>().be {
            be.set_haptics_max(percent);
        }
        cx.notify();
    }

    pub fn set_haptics(&mut self, on: bool, cx: &mut Context<Self>) {
        let Some(be) = cx.global::<Bridge>().be.clone() else { return };
        be.set_haptics_max(haptics_max());
        be.set_haptics(on);
        if on {
            self.watch_haptics(cx);
        }
        cx.notify();
    }

    /// The connection changes on its own, so repaint until it ends.
    fn watch_haptics(&mut self, cx: &mut Context<Self>) {
        self.after(500, cx, |this, cx| {
            match this.haptics_status(cx) {
                HapticsStatus::Off => {}
                HapticsStatus::Failed(e) => {
                    eprintln!("haptics: {e}");
                    this.toast(tr("Couldn't reach Intiface Central. Open it and start its server"), ToastKind::Error, 4200, cx);
                }
                _ => this.watch_haptics(cx),
            }
            cx.notify();
        });
    }

    /// Mark A, then B, then clear.
    pub fn cycle_ab(&mut self, cx: &mut Context<Self>) {
        self.send("ab_loop", json!({}), cx);
    }

    /// Seek-bar marks of the current A-B loop.
    pub fn ab_marks(&self) -> (Option<f32>, Option<f32>) {
        (self.player.loop_a.map(|v| v as f32), self.player.loop_b.map(|v| v as f32))
    }

    // ---- render ----------------------------------------------------------------

    pub fn render_player(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = ui::theme(cx);
        let vp = window.viewport_size();
        self.win_w = f32::from(vp.width);
        self.win_h = f32::from(vp.height);
        let pw = self.player_w(window, cx);
        let float = self.float_on(cx);
        let narrow = pw <= 680.;
        let ctrl_gap = if narrow { 2. } else { 6. };
        let ctrls_w = 44. * 4. + 56. + ctrl_gap * 4.;
        let (pad_x, gap) = if narrow { (10., 8.) } else { (14., 10.) };
        let side_w = ((pw - pad_x * 2. - gap * 2. - ctrls_w) / 2.).max(0.);

        // Keep the sliders in step with the player.
        let p = &self.player;
        let has_track = p.track.is_some();
        let (pos, dur, buf, vol) = (p.position as f32, p.duration as f32, p.buffered as f32, p.volume);
        let wave = if self.settings.seek_waveform { self.wave.clone() } else { None };
        let has_wave = wave.as_ref().map(|w| !w.is_empty()).unwrap_or(false);
        let marks = self.ab_marks();
        self.pui.seek.update(cx, |s, _| {
            s.marks = marks;
            s.value = pos;
            s.max = dur.max(0.);
            s.buffered = buf;
            s.wave = wave;
            s.disabled = !has_track || !(dur > 0.);
        });
        self.pui.vol.update(cx, |s, _| s.value = vol);

        let mut seek = div()
            .relative()
            .flex()
            .items_start()
            .w_full()
            .flex_none()
            .h(px(if has_wave { 22. } else { 12. }))
            // the 16px rounded shell clips the bar's ends in floating mode
            .when(float, |d| d.px(px(7.)))
            .child(self.pui.seek.clone());
        let speed = self.settings.speed;
        let fx_on = (speed - 1.).abs() > 1e-9 || self.settings.reverb > 0.;
        let mut chips = div().absolute().right(px(10.)).top(px(14.)).flex().gap(px(6.));
        if matches!(self.haptics_status(cx), HapticsStatus::Connecting | HapticsStatus::Ready(_)) {
            let tc = t.text;
            chips = chips.child(
                div()
                    .id("haptics-chip")
                    .px(px(7.))
                    .py(px(1.))
                    .border_1()
                    .border_color(t.accent)
                    .rounded_full()
                    .bg(t.bg_player)
                    .text_color(t.text_2)
                    .text_size(px(10.5))
                    .line_height(px(14.))
                    .cursor_pointer()
                    .hover(move |s| s.text_color(tc))
                    .tooltip(ui::tooltip(tr("Stop the haptics")))
                    .on_click(cx.listener(|this, _, _, cx| this.set_haptics(false, cx)))
                    .child(SharedString::from(tr("Haptics: stop"))),
            );
        }
        if let Some(a) = self.player.loop_a {
            let (label, tip) = match self.player.loop_b {
                Some(b) => (format!("A-B {}–{}", fmt_time(a as f32), fmt_time(b as f32)), tr("Stop looping")),
                None => (format!("A {}", fmt_time(a as f32)), tr("Set loop end (B)")),
            };
            let tc = t.text;
            chips = chips.child(
                div()
                    .id("ab-chip")
                    .px(px(7.))
                    .py(px(1.))
                    .border_1()
                    .border_color(t.accent)
                    .rounded_full()
                    .bg(t.bg_player)
                    .text_color(t.text_2)
                    .text_size(px(10.5))
                    .line_height(px(14.))
                    .cursor_pointer()
                    .hover(move |s| s.text_color(tc))
                    .tooltip(ui::tooltip(tip))
                    .on_click(cx.listener(|this, _, _, cx| this.cycle_ab(cx)))
                    .child(SharedString::from(label)),
            );
        }
        let mut extra: Vec<(&'static str, String, String, fn(&mut Tarn, &mut Context<Tarn>))> = vec![];
        if self.votes.info.running {
            let label = format!("{} · {}", tr("Party"), crate::votes_ui::guests_label(self.votes.info.guests));
            extra.push(("party-chip", label, tr("Show the party"), |this, cx| this.open_votes(cx)));
        }
        if self.settings.karaoke && !self.spotify_song() {
            extra.push(("sing-chip", tr("Karaoke"), tr("Bring the voice back"), |this, cx| this.set_karaoke(false, cx)));
        }
        for (id, label, tip, run) in extra {
            let tc = t.text;
            chips = chips.child(
                div()
                    .id(id)
                    .px(px(7.))
                    .py(px(1.))
                    .border_1()
                    .border_color(t.accent)
                    .rounded_full()
                    .bg(t.bg_player)
                    .text_color(t.text_2)
                    .text_size(px(10.5))
                    .line_height(px(14.))
                    .cursor_pointer()
                    .hover(move |s| s.text_color(tc))
                    .tooltip(ui::tooltip(tip))
                    .on_click(cx.listener(move |this, _, _, cx| run(this, cx)))
                    .child(SharedString::from(label)),
            );
        }
        if self.run.on {
            chips = chips.child(self.run_chip("run-chip", &t, cx));
        } else if fx_on {
            let fx = self.fx_preset();
            let label: SharedString = match fx {
                "slowed" => "slowed".into(),
                "nightcore" => "nightcore".into(),
                _ => format!("{}×", (speed * 100.).round() / 100.).into(),
            };
            let (tc, bc) = (t.text, crate::theme::white_a(0.4));
            chips = chips.child(
                div()
                    .id("speed-chip")
                    .px(px(7.))
                    .py(px(1.))
                    .border_1()
                    .border_color(crate::theme::white_a(0.18))
                    .rounded_full()
                    .bg(t.bg_player)
                    .text_color(t.text_2)
                    .text_size(px(10.5))
                    .line_height(px(14.))
                    .cursor_pointer()
                    .hover(move |s| s.text_color(tc).border_color(bc))
                    .tooltip(ui::tooltip("Back to normal speed"))
                    .on_click(cx.listener(|this, _, _, cx| this.apply_fx_preset("normal", cx)))
                    .child(label),
            );
        }

        seek = seek.child(chips);

        let now = self.render_now(side_w, window, cx);
        let ctrls = self.render_ctrls(ctrl_gap, cx);
        let right = self.render_right(side_w, cx);

        div()
            .id("player")
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .h(px(PLAYER))
            .w_full()
            .bg(t.glass_surface(t.bg_player, false))
            .when(!float, |d| d.border_t_1())
            .when(float, |d| d.border_1().rounded(px(16.)).overflow_hidden())
            .border_color(if float && t.glass > 0 { t.glass_edge() } else { t.line })
            .when(float && t.glass > 0, |d| d.shadow(vec![ui::shadow(0., 10., 32., crate::theme::rgba8(0, 0, 0, 0.28))]))
            .child(seek)
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_1()
                    .min_h_0()
                    .pt(px(2.))
                    .pb(px(if narrow { 6. } else { 8. }))
                    .px(px(pad_x))
                    .gap(px(gap))
                    .child(div().flex_1().min_w_0().flex().child(now))
                    .child(ctrls)
                    .child(div().flex_1().min_w_0().flex().justify_end().child(right)),
            )
            .into_any_element()
    }

    fn render_now(&mut self, w: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = ui::theme(cx);
        let Some(track) = self.player.track.clone() else {
            return div().into_any_element();
        };
        let narrow = self.player_w(window, cx) <= 680.;
        let cov = if narrow { 48. } else { 56. };
        let liked = self.player.liked;
        let disliked = self.player.disliked;
        let saved = self.cur_saved();
        // Container queries on `.now`.
        let n_likes = if w < 190. {
            0
        } else if w < 250. {
            1
        } else if w < 330. {
            2
        } else {
            4
        };
        let show_meta = w >= 100.;
        let likes_w = if n_likes == 0 { 0. } else { n_likes as f32 * 40. + (n_likes - 1) as f32 * 2. };
        let meta_w = (w - 4. - cov - 12. - if n_likes > 0 { likes_w + 12. } else { 0. }).clamp(0., 260.);

        // Crossfade morph from the outgoing track.
        let morph = self.player.xfade.filter(|_| self.player.xfade_from.is_some()).map(|p| p as f32);
        let from = self.player.xfade_from.clone();
        let now_cover = self.now_cover();

        let mut cov_el = div()
            .id("now-cov")
            .relative()
            .flex_none()
            .size(px(cov))
            .rounded(px(8.))
            .overflow_hidden()
            .bg(t.bg_elev)
            .cursor_pointer()
            .tooltip(ui::tooltip(tr("Now playing")))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_expanded(cx)));
        let mut layer_in = div().absolute().inset_0().child(cover(
            CoverOpts { src: now_cover.as_deref(), w: cov, h: cov, radius: 8., round: false, video_id: Some(&track.id) },
            cx,
        ));
        if let (Some(mp), Some(f)) = (morph, from.as_ref()) {
            let fc = f
                .cover
                .clone()
                .or_else(|| self.player.queue.iter().find(|x| x.id == f.id && x.cover.is_some()).and_then(|x| x.cover.clone()));
            cov_el = cov_el.child(div().absolute().inset_0().opacity(1. - mp).child(cover(
                CoverOpts { src: fc.as_deref(), w: cov, h: cov, radius: 8., round: false, video_id: Some(&f.id) },
                cx,
            )));
            layer_in = layer_in.opacity(mp);
        }
        cov_el = cov_el.child(layer_in);
        if let Some(v) = self.vol_hud {
            cov_el = cov_el.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgba8(12, 11, 10, 0.62))
                    .text_color(t.text)
                    .text_size(px(13.))
                    .font_weight(ui::fw(700.))
                    .child(format!("{v}%")),
            );
        }

        let mut row = div()
            .id("now")
            .flex()
            .items_center()
            .gap(px(12.))
            .min_w_0()
            .max_w_full()
            .pr(px(4.))
            .on_scroll(cx.listener(|this, e: &gpui::ScrollEvent, window, cx| {
                let dy = f32::from(e.delta.pixel_delta(window.line_height()).y);
                this.nudge_volume(dy, e.modifiers.shift, cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, e: &gpui::MouseDownEvent, _, cx| {
                    if let Some(t) = this.player.track.clone() {
                        this.context_track(e.position, t, cx);
                    }
                }),
            )
            .child(cov_el);

        if show_meta {
            // Title marquee when it does not fit.
            let title: SharedString = track.title.clone().into();
            let run = TextRun {
                len: title.len(),
                font: gpui::Font { weight: ui::fw(650.), ..gpui::font(ui::FONT) },
                color: t.text,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let tw = f32::from(window.text_system().shape_line(title.clone(), px(14.), &[run], None).width);
            let overflow = tw > meta_w + 1.;
            if self.pui.marquee_for != track.id {
                self.pui.marquee_for = track.id.clone();
                self.pui.marquee_epoch = Instant::now();
            }
            let shift = if overflow { meta_w - tw } else { 0. };
            let title_el = div()
                .text_size(px(14.))
                .line_height(px(18.))
                .font_weight(ui::fw(650.))
                .whitespace_nowrap()
                .text_color(t.text)
                .child(title.clone());
            let clip = if overflow {
                let epoch = self.pui.marquee_epoch;
                let bgp = t.bg_player;
                // 10s ease-in-out: hold 0..14%, slide until 86%, hold.
                let ph = (epoch.elapsed().as_secs_f32() % 10.) / 10.;
                let k = if ph < 0.14 {
                    0.
                } else if ph > 0.86 {
                    1.
                } else {
                    let x = (ph - 0.14) / 0.72;
                    if x < 0.5 {
                        2. * x * x
                    } else {
                        1. - (-2. * x + 2.).powi(2) / 2.
                    }
                };
                if (0.14..0.86).contains(&ph) {
                    window.request_animation_frame();
                } else {
                    // Wake for the next slide.
                    let wait = if ph < 0.14 { (0.14 - ph) * 10. } else { (1. - ph) * 10. };
                    let gen = self.pui.marquee_for.clone();
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(Duration::from_secs_f32(wait.max(0.02))).await;
                        let _ = this.update(cx, |this, cx| {
                            if this.pui.marquee_for == gen {
                                cx.notify();
                            }
                        });
                    })
                    .detach();
                }
                div()
                    .relative()
                    .w(px(meta_w))
                    .h(px(18.))
                    .overflow_hidden()
                    .child(div().absolute().top_0().left(px(k * shift)).child(title_el))
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .right_0()
                            .w(px(18.))
                            .h_full()
                            .bg(linear_gradient(90., linear_color_stop(fade(bgp, 0.), 0.), linear_color_stop(bgp, 1.))),
                    )
                    .into_any_element()
            } else {
                div().max_w(px(meta_w)).overflow_hidden().child(title_el).into_any_element()
            };
            let mut artists = div()
                .flex()
                .mt(px(2.))
                .max_w(px(meta_w))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_size(px(13.))
                .line_height(px(18.))
                .text_color(t.text_2);
            if tarn_lib::spotify::is_spotify(&track.id) {
                let lossless = tarn_lib::spotify::soloist::quality().as_deref() == Some("lossless");
                let tip = if lossless { format!("Spotify · {}", tr("Lossless")) } else { "Spotify".into() };
                artists = artists.items_center().child(
                    div()
                        .id("lk-spotify")
                        .flex_none()
                        .mr(px(6.))
                        .text_color(crate::theme::rgba8(30, 215, 96, 1.))
                        .child(crate::ui::icon("SpotifyIcon", 15.))
                        .tooltip(crate::ui::tooltip(tip)),
                );
            }
            for (k, a) in track.artists.iter().enumerate() {
                if k > 0 {
                    artists = artists.child(", ");
                }
                let aid = track.artist_ids.get(k).cloned().unwrap_or_default();
                let name = a.clone();
                let tc = t.text;
                artists = artists.child(
                    div()
                        .id(("now-art", k))
                        .flex_none()
                        .cursor_pointer()
                        .hover(move |s| s.text_color(tc).underline())
                        .on_click(cx.listener(move |this, _, _, cx| this.open_now_artist(&aid, &name, cx)))
                        .child(a.clone()),
                );
            }
            let mut meta = div().relative().flex().flex_col().min_w_0().min_h(px(36.)).max_w(px(meta_w)).flex_shrink(1.);
            let mut layer = div().flex().flex_col().min_w_0().child(clip).child(artists);
            if let (Some(mp), Some(f)) = (morph, from.as_ref()) {
                meta = meta.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .w_full()
                        .opacity(1. - mp)
                        .flex()
                        .flex_col()
                        .child(
                            ui::one_line(div().text_size(px(14.)).line_height(px(18.)).font_weight(ui::fw(650.)).text_color(t.text))
                                .child(f.title.clone()),
                        )
                        .child(
                            ui::one_line(div().mt(px(2.)).text_size(px(13.)).line_height(px(18.)).text_color(t.text_2))
                                .child(f.artists.join(", ")),
                        ),
                );
                layer = layer.opacity(mp);
            }
            row = row.child(meta.child(layer));
        }

        if n_likes > 0 {
            let mut likes = div().flex().flex_none().gap(px(2.));
            let local = self.cur_is_local();
            likes = likes.child(
                IconBtn::new("lk-like", "FavouriteIcon", 22.)
                    .alt("FavouriteFilledIcon", liked)
                    .on(liked)
                    .disabled(local)
                    .render(&t)
                    .tooltip(ui::tooltip(tr("Like")))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_like(cx))),
            );
            // Spotify has no dislike.
            if n_likes > 1 && !self.spotify_song() {
                likes = likes.child(
                    IconBtn::new("lk-dis", "ThumbsDownIcon", 22.)
                        .on(disliked)
                        .danger()
                        .disabled(local)
                        .render(&t)
                        .tooltip(ui::tooltip(tr("Dislike")))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_dislike(cx))),
                );
            }
            if n_likes > 2 {
                let off = self.off.offline || local;
                likes = likes
                    .child(
                        IconBtn::new("lk-save", "PlayListAddIcon", 22.)
                            .alt("PlayListSavedIcon", saved)
                            .on(saved)
                            .disabled(off)
                            .render(&t)
                            .tooltip(ui::tooltip(if saved { tr("Saved in a playlist") } else { tr("Save to playlist") }))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, e: &gpui::MouseDownEvent, _, _| {
                                    this.pui.save_btn = (f32::from(e.position.x), f32::from(e.position.y) - 20.);
                                }),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !off {
                                    this.open_save_menu(cx)
                                }
                            })),
                    )
                    .child(
                        IconBtn::new("lk-radio", "Radio02Icon", 22.)
                            .disabled(local)
                            .render(&t)
                            .tooltip(ui::tooltip(tr("Radio")))
                            .on_click(cx.listener(|this, _, _, cx| this.start_radio(None, cx))),
                    );
            }
            row = row.child(likes);
        }
        row.into_any_element()
    }

    fn render_ctrls(&mut self, gap: f32, cx: &mut Context<Self>) -> AnyElement {
        let t = ui::theme(cx);
        let p = &self.player;
        let playing_shown = p.playing && !p.buffering;
        let spinning = p.buffering || (p.loading && !p.playing);
        let title = if p.buffering {
            "Buffering".to_string()
        } else if p.playing {
            tr("Pause")
        } else {
            tr("Play")
        };
        let disabled = p.track.is_none() && !p.loading;
        let repeat = p.repeat.clone();
        let shuffle = p.shuffle;
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(px(gap))
            .child(
                IconBtn::new("c-shuf", "ShuffleIcon", 22.)
                    .btn(Btn::Lg)
                    .on(shuffle)
                    .render(&t)
                    .tooltip(ui::tooltip(tr("Shuffle")))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_shuffle(cx))),
            )
            .child(
                IconBtn::new("c-prev", "PreviousIcon", 26.)
                    .btn(Btn::Lg)
                    .render(&t)
                    .tooltip(ui::tooltip(tr("Previous")))
                    .on_click(cx.listener(|this, _, _, cx| this.prev(cx))),
            )
            .child(
                IconBtn::new("c-play", "PlayIcon", 28.)
                    .alt("PauseIcon", playing_shown)
                    .btn(Btn::Xl)
                    .spinning(spinning)
                    .disabled(disabled)
                    .render(&t)
                    .tooltip(ui::tooltip(title))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_play(cx))),
            )
            .child(
                IconBtn::new("c-next", "NextIcon", 26.)
                    .btn(Btn::Lg)
                    .render(&t)
                    .tooltip(ui::tooltip(tr("Next")))
                    .on_click(cx.listener(|this, _, _, cx| this.next(cx))),
            )
            .child(
                IconBtn::new("c-rep", "RepeatIcon", 22.)
                    .alt("RepeatOne01Icon", repeat == "one")
                    .on(repeat != "off")
                    .btn(Btn::Lg)
                    .render(&t)
                    .tooltip(ui::tooltip(tr("Repeat")))
                    .on_click(cx.listener(|this, _, _, cx| this.cycle_repeat_ui(cx))),
            )
            .into_any_element()
    }

    fn render_right(&mut self, w: f32, cx: &mut Context<Self>) -> AnyElement {
        let t = ui::theme(cx);
        let (err, loading, playing, volume) =
            (self.player.error.clone(), self.player.loading, self.player.playing, self.player.volume);
        let mut row = div().flex().items_center().justify_end().gap(px(2.)).min_w_0().overflow_hidden();
        // Where there is no room for a word of it, it would only say "..".
        if let Some(e) = err.as_ref().filter(|_| w >= 420.) {
            row = row.child(
                ui::one_line(div().flex_shrink(1.).max_w(px(160.)).text_size(px(12.)).text_color(t.danger))
                    .child(crate::app::friendly_error(e, "Can't play this track")),
            );
        }
        if loading && !playing {
            row = row.child(div().mx(px(6.)).child(ui::spinner(18., 2., t.text_2)));
        }
        // A button and its gap take 46 px, the volume slider at least 130. What
        // doesn't fit stays out, and the slider folds into a button first.
        let w = if loading && !playing { w - 32. } else { w };
        // Karaoke was asked for in the settings: it goes before the rest.
        let sing = self.settings.karaoke_show && w >= 182. && !self.spotify_song();
        let x = if sing { 46. } else { 0. };
        let slider = w >= 312. + x;
        if slider {
            self.close_volpop(cx);
        }
        let mixing = self.settings.automix && self.player.xfade.is_some() && self.player.xfade_from.is_some();
        if w >= 136. {
            row = row.child(
                IconBtn::new("rc-automix", "AutoMixIcon", 22.)
                    .btn(Btn::Lg)
                    .round()
                    .on(self.settings.automix)
                    .render(&t)
                    .tooltip(ui::tooltip(if mixing { tr("AutoMix: mixing…") } else { tr("AutoMix") }))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_automix(cx))),
            );
        }
        row = row.child(
            IconBtn::new("rc-queue", "Queue02Icon", 22.)
                .btn(Btn::Lg)
                .round()
                .on(self.queue_on)
                .render(&t)
                .tooltip(ui::tooltip(tr("Queue")))
                .on_click(cx.listener(|this, _, _, cx| this.open_panel("queue", cx))),
        );
        if w >= 182. + x {
            let left = self.sleep_left();
            let on = self.pui.sleep.is_some() || (self.menu_kind == Some("sleep") && self.menu.is_some());
            let mut st = div().relative().flex().items_center().child(
                IconBtn::new("rc-sleep", "MoonSleepIcon", 22.)
                    .btn(Btn::Lg)
                    .round()
                    .on(on)
                    .render(&t)
                    .tooltip(ui::tooltip(if left.is_empty() { "Sleep timer".to_string() } else { format!("Sleep timer: {left}") }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, e: &gpui::MouseDownEvent, _, cx| {
                            this.pui.sleep_btn = (f32::from(e.position.x) + 22., f32::from(e.position.y) - 22.);
                            cx.stop_propagation();
                        }),
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.open_sleep_menu(cx))),
            );
            if !left.is_empty() {
                st = st.child(
                    div()
                        .absolute()
                        .right(px(-2.))
                        .bottom(px(-2.))
                        .px(px(3.))
                        .py(px(2.))
                        .rounded(px(6.))
                        .bg(t.accent)
                        .text_color(t.accent_fg)
                        .text_size(px(9.))
                        .line_height(px(9.))
                        .font_weight(ui::fw(700.))
                        .child(left),
                );
            }
            row = row.child(st);
        }
        if w >= 358. + x {
            row = row.child(self.render_remote_btn(cx));
        }
        if w >= 404. + x {
            row = row.child(self.render_jam_btn(cx));
        }
        if sing {
            row = row.child(self.render_sing_btn(cx));
        }
        if slider {
            let muted = volume < 0.01;
            row = row.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .w(px(140.))
                    .min_w(px(124.))
                    .flex_shrink(1.)
                    .ml(px(4.))
                    .child(
                        self.vol_btn("rc-vol", muted, &t, cx)
                            .child(ui::anchor("vol"))
                            .tooltip(ui::tooltip(self.vol_tip(muted))),
                    )
                    .child(div().flex_1().min_w(px(72.)).flex().items_center().child(self.pui.vol.clone())),
            );
        } else if w >= 90. {
            row = row.child(self.render_vol_btn(cx));
        }
        if w >= 228. + x {
            row = row.child(
                IconBtn::new("rc-mini", "MiniPlayerIcon", 22.)
                    .btn(Btn::Lg)
                    .round()
                    .render(&t)
                    .tooltip(ui::tooltip(tr("Mini player")))
                    .on_click(cx.listener(|this, _, _, cx| this.open_mini(cx))),
            );
        }
        row.into_any_element()
    }
}
