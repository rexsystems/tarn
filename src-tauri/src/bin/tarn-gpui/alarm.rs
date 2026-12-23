//! Alarm clock, next to the sleep timer: at a set time Tarn plays a playlist
//! and brings the volume up over a minute. Tarn has to be running (in the tray
//! is enough) and the computer awake.

use std::time::{Duration, Instant};

use chrono::{DateTime, Datelike, Local, Timelike};
use gpui::{div, prelude::*, px, AnyElement, Context, MouseButton};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tarn_lib::models::Track;

use crate::app::Tarn;
use crate::bridge::Bridge;
use crate::dialogs::Dialog;
use crate::i18n::{tr, trf};
use crate::menus::MenuEntry;
use crate::theme::Theme;
use crate::ui::{self, BtnStyle};
use crate::{store, widgets};

const KEY: &str = "tarn.alarm";
/// A computer that wakes up a little late still rings.
const LATE: u16 = 10;
const RISE: u32 = 60;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Alarm {
    pub on: bool,
    /// Minutes after midnight.
    pub at: u16,
    /// Bit 0 is Monday. None: only the next time.
    pub days: u8,
    /// Playlist, or empty for what is in the queue.
    pub play: String,
    pub name: String,
    /// When it was last changed or rang (unix): only times after it count.
    pub since: i64,
}

impl Default for Alarm {
    fn default() -> Self {
        Self { on: false, at: 7 * 60 + 30, days: 0, play: String::new(), name: String::new(), since: 0 }
    }
}

impl Alarm {
    pub fn time(&self) -> String {
        format!("{:02}:{:02}", self.at / 60, self.at % 60)
    }

    fn due(&self, now: DateTime<Local>) -> bool {
        let min = (now.hour() * 60 + now.minute()) as u16;
        let past = (min + 1440 - self.at) % 1440;
        if !self.on || past >= LATE {
            return false;
        }
        // Past midnight, it is still yesterday's alarm.
        let day = (now.weekday().num_days_from_monday() + if min < self.at { 6 } else { 0 }) % 7;
        let start = now.timestamp() - past as i64 * 60 - now.second() as i64;
        (self.days == 0 || self.days & (1 << day) != 0) && start > self.since
    }
}

pub struct AlarmUi {
    pub set: Alarm,
    /// Counts rings, so a stopped one's timers end.
    ring: u64,
    ringing: bool,
    snooze: Option<Instant>,
}

impl AlarmUi {
    pub fn load() -> Self {
        Self { set: store::get(KEY).unwrap_or_default(), ring: 0, ringing: false, snooze: None }
    }
}

impl Tarn {
    pub fn start_alarm(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(4)).await;
            let on = this.update(cx, |this, cx| {
                let again = this.alarm.snooze.is_some_and(|t| Instant::now() >= t);
                if again || this.alarm.set.due(Local::now()) {
                    this.alarm_ring(cx);
                }
            });
            if on.is_err() {
                break;
            }
        })
        .detach();
    }

    fn alarm_save(&mut self, cx: &mut Context<Self>) {
        self.alarm.set.since = Local::now().timestamp();
        self.alarm.snooze = None;
        store::set(KEY, &self.alarm.set);
        cx.notify();
    }

    fn alarm_ring(&mut self, cx: &mut Context<Self>) {
        self.alarm_save(cx);
        if self.alarm.set.days == 0 {
            self.alarm.set.on = false;
            store::set(KEY, &self.alarm.set);
        }
        self.alarm.ring += 1;
        self.alarm.ringing = true;
        self.set_sleep(None, cx);
        // One turned all the way down wakes nobody.
        if self.player.volume < 0.25 {
            self.set_volume(0.5, cx);
        }
        if !self.player.playing {
            self.alarm_trim(0.05, cx);
            let (id, name) = (self.alarm.set.play.clone(), self.alarm.set.name.clone());
            if !id.is_empty() {
                let _ = name;
                self.play_playlist_id(&id, None, cx);
            } else if self.player.track.is_some() {
                self.send("resume", json!({}), cx);
            } else {
                self.play_playlist_id("LM", None, cx);
            }
        }
        self.dialog = Some(Dialog::Alarm);
        cx.defer(crate::desktop::show_main);
        cx.notify();
        let ring = self.alarm.ring;
        cx.spawn(async move |this, cx| {
            for s in 1..=RISE {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let go = this.update(cx, |this, cx| {
                    if this.alarm.ring != ring || !this.alarm.ringing {
                        return false;
                    }
                    if s == 25 && !this.player.playing {
                        this.alarm_fallback(cx);
                    }
                    let k = s as f32 / RISE as f32;
                    this.alarm_trim(0.05 + 0.95 * k * k, cx);
                    true
                });
                if !go.unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();
    }

    /// Nothing plays yet, as without internet: whatever is on this computer.
    fn alarm_fallback(&mut self, cx: &mut Context<Self>) {
        self.call::<Vec<Track>>("offline_tracks", json!({}), cx, |this, r, cx| {
            if let Some(list) = r.ok().filter(|l| !l.is_empty() && !this.player.playing) {
                this.play_tracks(&list, 0, None, cx);
            }
        });
    }

    fn alarm_trim(&self, k: f32, cx: &mut Context<Self>) {
        if let Some(be) = &cx.global::<Bridge>().be {
            be.set_trim(k);
        }
    }

    fn alarm_stop(&mut self, snooze: bool, cx: &mut Context<Self>) {
        self.alarm.ringing = false;
        self.alarm.snooze = snooze.then(|| Instant::now() + Duration::from_secs(600));
        self.send("pause", json!({}), cx);
        self.alarm_quiet(cx);
        self.close_dialog(cx);
    }

    /// The dialog closed: the music goes on, at its own volume.
    pub fn alarm_quiet(&mut self, cx: &mut Context<Self>) {
        self.alarm.ringing = false;
        self.after(400, cx, |this, cx| {
            if !this.alarm.ringing {
                this.alarm_trim(1., cx);
            }
        });
    }

    pub fn open_alarm(&mut self, cx: &mut Context<Self>) {
        self.close_menu(cx);
        self.alarm.ringing = false;
        self.dialog = Some(Dialog::Alarm);
        cx.notify();
    }

    fn alarm_change(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Alarm)) {
        f(&mut self.alarm.set);
        // Whoever sets a time wants it to ring.
        self.alarm.set.on = true;
        self.alarm_save(cx);
    }

    fn alarm_step(&mut self, minutes: i32, cx: &mut Context<Self>) {
        self.alarm_change(cx, |a| {
            let mut at = a.at as i32 + minutes;
            if minutes.abs() == 5 {
                at = at.div_euclid(5) * 5;
            }
            a.at = at.rem_euclid(1440) as u16;
        });
    }

    fn alarm_pick(&mut self, cx: &mut Context<Self>) {
        let (l, _, _, b) = ui::anchor_rect("al-play").unwrap_or((200., 200., 300., 240.));
        let pick = |id: String, name: String, icon: &'static str| {
            MenuEntry::new(name.clone(), move |this, _, cx| {
                let (id, name) = (id.clone(), name.clone());
                this.alarm_change(cx, |a| (a.play, a.name) = (id, name))
            })
            .icon(icon)
        };
        let mut out = vec![pick(String::new(), tr("The current queue"), "Queue02Icon")];
        if let Some(lib) = &self.library {
            for p in lib.playlists.iter().take(12) {
                out.push(pick(p.id.clone(), p.name.clone(), "Playlist01Icon"));
            }
        }
        self.open_menu(l, b + 6., out, cx);
    }

    pub fn render_alarm(&mut self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let a = self.alarm.set.clone();
        if self.alarm.ringing {
            let now = Local::now().format("%H:%M").to_string();
            let song = self.player.track.as_ref().map(|t| format!("{} · {}", t.title, ui::artists_line(&t.artists))).unwrap_or_default();
            return self
                .dlg_box(320., 24., t, cx)
                .flex()
                .flex_col()
                .items_center()
                .gap(px(6.))
                .child(ui::icon_c("AlarmClockIcon", 28., t.accent))
                .child(ui::txt(52., 58., 700., t.text).font_family(ui::fam(52.)).child(now))
                .child(ui::one_line(ui::txt(13., 18., 500., t.text_2).max_w_full()).child(song))
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .mt(px(14.))
                        .child(ui::text_btn("al-more", tr("10 more minutes"), BtnStyle::Ghost, false, t).on_click(cx.listener(|this, _, _, cx| this.alarm_stop(true, cx))))
                        .child(ui::text_btn("al-stop", tr("Stop"), BtnStyle::Primary, false, t).on_click(cx.listener(|this, _, _, cx| this.alarm_stop(false, cx)))),
                )
                .into_any_element();
        }
        let dim = if a.on { t.text } else { t.text_3 };
        // Hours and minutes: arrows, or the wheel for single minutes.
        let part = |id: &'static str, text: String, step: i32, fine: i32, cx: &mut Context<Self>| {
            let arrow = |id: &'static str, icon: &'static str, by: i32, cx: &mut Context<Self>| {
                let (h, c) = (t.bg_hover, t.text);
                div()
                    .id(id)
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(56.))
                    .h(px(26.))
                    .rounded(px(8.))
                    .text_color(t.text_3)
                    .cursor_pointer()
                    .hover(move |s| s.bg(h).text_color(c))
                    .on_click(cx.listener(move |this, _, _, cx| this.alarm_step(by, cx)))
                    .child(ui::icon(icon, 18.))
            };
            let (up, down) = if step == 60 { ("al-h-up", "al-h-dn") } else { ("al-m-up", "al-m-dn") };
            div()
                .id(id)
                .flex()
                .flex_col()
                .items_center()
                .on_scroll(cx.listener(move |this, e: &gpui::ScrollEvent, window, cx| {
                    let dy = f32::from(e.delta.pixel_delta(window.line_height()).y);
                    if dy.abs() > 1. {
                        this.alarm_step(if dy > 0. { fine } else { -fine }, cx);
                    }
                    cx.stop_propagation();
                }))
                .child(arrow(up, "ArrowUp01Icon", step, cx))
                .child(ui::txt(52., 58., 700., dim).font_family(ui::fam(52.)).child(text))
                .child(arrow(down, "ArrowDown01Icon", -step, cx))
        };
        let clock = div()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(6.))
            .my(px(10.))
            .child(part("al-h", format!("{:02}", a.at / 60), 60, 60, cx))
            .child(ui::txt(44., 58., 700., dim).font_family(ui::fam(52.)).child(":"))
            .child(part("al-m", format!("{:02}", a.at % 60), 5, 1, cx));
        let names = [tr("Mon"), tr("Tue"), tr("Wed"), tr("Thu"), tr("Fri"), tr("Sat"), tr("Sun")];
        let mut days = div().flex().justify_between().gap(px(4.));
        for (i, n) in names.into_iter().enumerate() {
            let on = a.days & (1 << i) != 0;
            let hov = t.bg_hover;
            days = days.child(
                div()
                    .id(("al-day", i))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(38.))
                    .rounded_full()
                    .text_size(px(12.))
                    .font_weight(ui::fw(600.))
                    .cursor_pointer()
                    .map(|d| if on { d.bg(t.accent).text_color(t.accent_fg) } else { d.bg(t.bg_active).text_color(t.text_2).hover(move |s| s.bg(hov)) })
                    .on_click(cx.listener(move |this, _, _, cx| this.alarm_change(cx, |a| a.days ^= 1 << i)))
                    .child(n),
            );
        }
        let when = match a.days {
            0 => trf("Once, at {time}", &[("time", &a.time())]),
            0b111_1111 => tr("Every day"),
            _ => tr("Every week, on these days"),
        };
        let play = if a.play.is_empty() { tr("The current queue") } else { a.name.clone() };
        let hov = t.bg_hover;
        self.dlg_box(360., 20., t, cx)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_size(px(17.)).line_height(px(24.)).font_family(ui::fam(17.)).font_weight(ui::fw(650.)).child(tr("Alarm")))
                    .child(widgets::toggle("al-on", a.on, false, cx).on_click(cx.listener(|this, _, _, cx| {
                        this.alarm.set.on = !this.alarm.set.on;
                        this.alarm_save(cx);
                    }))),
            )
            .child(clock)
            .child(days)
            .child(ui::txt(12., 16., 400., t.text_3).mt(px(8.)).child(when))
            .child(
                div()
                    .id("al-play")
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .mt(px(14.))
                    .px(px(12.))
                    .h(px(42.))
                    .rounded(px(10.))
                    .bg(t.bg_active)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hov))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.alarm_pick(cx)
                    }))
                    .child(ui::anchor("al-play"))
                    .child(ui::icon("PlayIcon", 18.))
                    .child(ui::one_line(div().flex_1().min_w_0()).child(play))
                    .child(ui::icon("ArrowDown01Icon", 16.)),
            )
            .child(ui::txt(12., 17., 400., t.text_3).mt(px(12.)).child(tr("The volume rises over a minute. Keep Tarn open (in the tray is fine) and the computer awake.")))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn rings_once_at_its_time_on_its_days() {
        // 23 Dec 2026 is a Wednesday.
        let at = |d: u32, h: u32, m: u32| Local.with_ymd_and_hms(2026, 12, d, h, m, 20).unwrap();
        let mut a = Alarm { on: true, at: 450, since: at(22, 20, 0).timestamp(), ..Default::default() };
        assert!(!a.due(at(23, 7, 29)));
        assert!(a.due(at(23, 7, 30)) && a.due(at(23, 7, 38)));
        assert!(!a.due(at(23, 7, 41)));
        a.days = 0b11; // Monday and Tuesday
        assert!(!a.due(at(23, 7, 30)) && a.due(at(28, 7, 30)));
        a.days = 0;
        // Rang, or was set a moment after the time it is set to.
        a.since = at(23, 7, 31).timestamp();
        assert!(!a.due(at(23, 7, 33)) && a.due(at(24, 7, 30)));
        // Set in the same minute: that one is over.
        a.since = at(24, 7, 30).timestamp();
        assert!(!a.due(at(24, 7, 30)));
        a.on = false;
        assert!(!a.due(at(25, 7, 30)));
    }

    #[test]
    fn just_before_midnight_belongs_to_the_day_before() {
        let at = |d: u32, h: u32, m: u32| Local.with_ymd_and_hms(2026, 12, d, h, m, 0).unwrap();
        let a = Alarm { on: true, at: 1438, days: 0b100, since: 0, ..Default::default() };
        assert!(a.due(at(23, 23, 58)) && a.due(at(24, 0, 3)));
        assert!(!a.due(at(23, 0, 3)));
    }
}
