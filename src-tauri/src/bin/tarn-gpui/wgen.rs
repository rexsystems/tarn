//! Whisper lyrics in the app: the button that makes them, its progress, and
//! the note on lyrics Whisper made. The work itself runs in the core
//! (`tarn_lib::whisper`); progress arrives as `whisper` events.

use gpui::{div, prelude::*, px, AnyElement, Context, Hsla};
use serde_json::json;
use tarn_lib::whisper::{Job, Status};

use crate::app::{Tarn, ToastKind};
use crate::i18n::{tr, trf};
use crate::theme::{with_alpha, Theme};
use crate::ui::{self, BtnStyle};

/// Model ids in the order the settings list them, with their names.
pub const MODELS: [(&str, &str); 4] = [("auto", "Automatic"), ("fast", "Fast"), ("balanced", "Balanced"), ("best", "Best")];

/// Translates a core error, keeping a trailing "(error N)" code out of the lookup.
fn tr_err(e: &str) -> String {
    match e.rsplit_once(" (error ") {
        Some((msg, code)) if code.ends_with(')') => {
            format!("{} {}", tr(msg), trf("(error {c})", &[("c", code.trim_end_matches(')'))]))
        }
        _ => tr(e),
    }
}

pub fn model_name(id: &str) -> &'static str {
    MODELS.iter().find(|(m, _)| *m == id).map(|(_, n)| *n).unwrap_or("Balanced")
}

/// Colours for the two places the block shows: the side panel (theme) and Now
/// playing (always light text on the dark backdrop).
#[derive(Clone, Copy)]
pub struct Look {
    pub text: Hsla,
    pub dim: Hsla,
    pub danger: Hsla,
    pub np: bool,
}

impl Look {
    pub fn panel(t: &Theme) -> Self {
        Self { text: t.text, dim: t.text_3, danger: t.danger, np: false }
    }
    pub fn np(t: &Theme) -> Self {
        Self { text: t.text, dim: with_alpha(t.text, 0.55), danger: t.danger, np: true }
    }
}

/// Lyrics still being made.
const LIVE: &str = "whisper-live";

impl Tarn {
    pub fn whisper_on(&self) -> bool {
        self.whisper.as_ref().is_some_and(|s| s.available)
    }

    /// The song playing can get Whisper lyrics now (or is getting them).
    pub fn ly_can_gen(&self) -> bool {
        self.whisper_on() && self.lyrics_ready && self.player.track.is_some() && !self.off.offline
    }

    /// The Lyrics tab and mic stay usable when Whisper can make lyrics.
    pub fn lyrics_dis(&self) -> bool {
        self.lyrics_ready && !self.lyrics_ok && !self.ly_can_gen()
    }

    /// The job, when it is for the song playing.
    pub fn ly_job(&self) -> Option<&Job> {
        let j = self.whisper.as_ref()?.job.as_ref()?;
        (!self.lyrics_for.is_empty() && j.id == self.lyrics_for).then_some(j)
    }

    fn whisper_busy_elsewhere(&self) -> bool {
        self.whisper.as_ref().and_then(|s| s.job.as_ref()).is_some_and(|j| j.running() && j.id != self.lyrics_for)
    }

    /// The model the settings pick, and whether it is on disk yet.
    pub fn whisper_model(&self) -> (String, u32, bool) {
        let id = match self.settings.lyrics_whisper_model.as_str() {
            "auto" | "" => self.whisper.as_ref().map(|s| s.auto.clone()).unwrap_or_default(),
            x => x.to_string(),
        };
        let m = self.whisper.as_ref().and_then(|s| s.models.iter().find(|m| m.id == id));
        (id, m.map(|m| m.mb).unwrap_or(0), m.is_some_and(|m| m.downloaded))
    }

    pub fn whisper_refresh(&mut self, cx: &mut Context<Self>) {
        self.call::<Status>("whisper_status", json!({}), cx, |this, r, _| {
            if let Ok(s) = r {
                this.whisper = Some(s);
            }
        });
    }

    pub fn whisper_generate(&mut self, cx: &mut Context<Self>) {
        let id = self.lyrics_for.clone();
        if id.is_empty() || !self.ly_can_gen() {
            return;
        }
        self.whisper_asked = self.player.track.clone().filter(|t| t.id == id);
        // Show the first step at once; events take over from here.
        let model = self.settings.lyrics_whisper_model.clone();
        if let Some(s) = self.whisper.as_mut() {
            s.job = Some(Job { id: id.clone(), model, phase: "audio".into(), ..Default::default() });
        }
        self.call::<()>("whisper_generate", json!({ "id": id }), cx, |this, r, cx| {
            if let Err(e) = r {
                this.toast(trf("Whisper couldn't make lyrics: {e}", &[("e", &tr_err(&e))]), ToastKind::Error, 5000, cx);
                this.whisper_refresh(cx);
            }
        });
        cx.notify();
    }

    pub fn whisper_cancel(&mut self, cx: &mut Context<Self>) {
        self.send("whisper_cancel", json!({}), cx);
    }

    /// Drop the Whisper lyrics of the song playing and show what's online again.
    pub fn whisper_forget(&mut self, cx: &mut Context<Self>) {
        let id = self.lyrics_for.clone();
        self.call::<()>("whisper_forget", json!({ "id": id }), cx, |this, _, cx| {
            this.lyrics_for.clear();
            this.panel_track_changed(cx);
            this.whisper_refresh(cx);
        });
    }

    /// A `whisper` event: new progress, or the job ended.
    pub fn on_whisper_event(&mut self, s: Status, cx: &mut Context<Self>) {
        let was = self.whisper.as_ref().and_then(|w| w.job.clone());
        let now = s.job.clone();
        self.whisper = Some(s);
        // Lines show up while the rest is still being heard.
        if let Some(j) = now.as_ref().filter(|j| j.running() && !j.lines.is_empty() && j.id == self.lyrics_for) {
            if self.lyrics.as_ref().is_none_or(|l| l.lines.is_empty() || l.generated.as_deref() == Some(LIVE)) {
                self.lyrics = Some(tarn_lib::models::Lyrics { lines: j.lines.clone(), synced: true, generated: Some(LIVE.into()), ..Default::default() });
                self.lyrics_ok = true;
            }
        }
        if let Some(j) = now.filter(|j| !j.running()) {
            let changed = was.as_ref().is_none_or(|w| w.phase != j.phase || w.id != j.id);
            if changed {
                let here = j.id == self.lyrics_for;
                if let Some(song) = self.whisper_asked.take_if(|t| t.id == j.id).filter(|_| j.phase == "done") {
                    self.ready(tr("The lyrics are ready"), song.title.clone(), (!here).then_some(song), here, cx);
                }
                match j.phase.as_str() {
                    "done" if here => {
                        // Load what Whisper made in place of the old lyrics.
                        self.lyrics_for.clear();
                        self.panel_track_changed(cx);
                    }
                    // What was heard so far was only a preview.
                    "error" | "cancelled" if here && self.lyrics.as_ref().is_some_and(|l| l.generated.as_deref() == Some(LIVE)) => {
                        self.lyrics = Some(Default::default());
                        self.lyrics_ok = false;
                    }
                    "error" if !here => {
                        let e = j.error.clone().unwrap_or_default();
                        self.toast(trf("Whisper couldn't make lyrics: {e}", &[("e", &tr_err(&e))]), ToastKind::Error, 5000, cx);
                    }
                    _ => {}
                }
            }
        }
        cx.notify();
    }

    /// After lyrics load: start Whisper by itself when the settings say so,
    /// the model is already here and nothing else is running.
    pub fn whisper_auto(&mut self, cx: &mut Context<Self>) {
        let synced = self.lyrics.as_ref().is_some_and(|l| l.synced);
        if synced || !self.settings.lyrics_whisper_auto || !self.ly_can_gen() {
            return;
        }
        let (_, _, have) = self.whisper_model();
        let running = self.whisper.as_ref().and_then(|s| s.job.as_ref()).is_some_and(|j| j.running());
        // Don't retry a song that just failed or was cancelled.
        let tried = self.ly_job().is_some();
        if have && !running && !tried {
            self.whisper_generate(cx);
            // Nobody waits for these.
            self.whisper_asked = None;
        }
    }

    /// The Whisper block for the lyrics view: a button when there's nothing
    /// synced, progress while it works, a note on lyrics it made.
    pub fn whisper_block(&mut self, lk: Look, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.whisper_on() || self.player.track.is_none() {
            return None;
        }
        let t = ui::theme(cx);
        let l = self.lyrics.clone().unwrap_or_default();
        let has = !l.lines.is_empty();
        let pre = if lk.np { "np-wh" } else { "pn-wh" };
        let mut col = div().flex().flex_col().gap(px(10.)).when(lk.np, |d| d.items_center());

        if let Some(j) = self.ly_job().filter(|j| j.running()).cloned() {
            let p = (j.progress.clamp(0., 1.) * 100.).round() as u32;
            let ps = p.to_string();
            let label = match j.phase.as_str() {
                "model" => trf("Downloading the Whisper model… {p}%", &[("p", &ps)]),
                "listen" if j.align => trf("Syncing the lyrics… {p}%", &[("p", &ps)]),
                "listen" => trf("Listening to the song… {p}%", &[("p", &ps)]),
                _ => tr("Getting the song…").to_string(),
            };
            let bar = j.phase != "audio";
            let mut row = div().flex().items_center().gap(px(10.)).child(ui::spinner(16., 2., lk.text)).child(ui::txt(14., 20., 500., lk.text).child(label));
            if lk.np {
                row = row.justify_center();
            }
            col = col.child(row);
            if bar {
                col = col.child(
                    div()
                        .w(px(240.))
                        .h(px(4.))
                        .rounded_full()
                        .bg(with_alpha(lk.text, 0.15))
                        .child(div().h_full().rounded_full().bg(lk.text).w(px(240. * p as f32 / 100.))),
                );
            }
            col = col.child(
                div().flex().when(lk.np, |d| d.justify_center()).child(
                    ui::text_btn(format!("{pre}-cancel"), tr("Cancel"), BtnStyle::Ghost, true, &t)
                        .on_click(cx.listener(|this, _, _, cx| this.whisper_cancel(cx))),
                ),
            );
            return Some(col.into_any_element());
        }

        let err = self.ly_job().filter(|j| j.phase == "error").and_then(|j| j.error.clone());
        if let Some(g) = l.generated.as_deref() {
            if lk.np {
                return None;
            }
            let note = if g == "whisper-sync" {
                tr("Timed by Whisper on this computer. Timings may be a little off.")
            } else {
                tr("Lyrics made by Whisper on this computer. They may have mistakes.")
            };
            let row = div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(ui::txt(12., 16., 400., lk.dim).flex_1().min_w_0().child(note))
                .child(
                    ui::text_btn(format!("{pre}-rm"), tr("Remove"), BtnStyle::Ghost, true, &t)
                        .on_click(cx.listener(|this, _, _, cx| this.whisper_forget(cx))),
                );
            return Some(col.child(row).into_any_element());
        }
        if l.synced {
            return None;
        }

        if self.spotify_song() {
            let note = tr("Spotify doesn't let apps show lyrics for its songs");
            return (!lk.np).then(|| col.child(ui::txt(14., 20., 500., lk.dim).child(note)).into_any_element());
        }
        let busy = self.whisper_busy_elsewhere();
        if !lk.np {
            let head = if has { None } else { Some(tr("No lyrics for this song")) };
            if let Some(h) = head {
                col = col.child(ui::txt(18., 26., 600., lk.text).child(h));
            }
            let (id, mb, have) = self.whisper_model();
            let note = if have {
                match self.whisper.as_ref().and_then(|s| s.gpu.clone()) {
                    Some(g) => trf("Whisper listens to the song on this computer ({gpu}) and writes the lyrics with timings.", &[("gpu", &g)]),
                    None => tr("Whisper listens to the song on this computer and writes the lyrics with timings."),
                }
            } else {
                trf(
                    "Whisper listens to the song on this computer and writes the lyrics with timings. The first time it downloads the {model} model ({mb} MB).",
                    &[("model", &tr(model_name(&id))), ("mb", &mb.to_string())],
                )
            };
            col = col.child(ui::txt(13., 18., 400., lk.dim).child(note));
        }
        if let Some(e) = err {
            col = col.child(ui::txt(13., 18., 500., lk.danger).child(trf("Whisper couldn't make lyrics: {e}", &[("e", &tr_err(&e))])));
        }
        if busy {
            col = col.child(ui::txt(13., 18., 400., lk.dim).child(tr("Whisper is working on another song")));
        }
        let label = if self.ly_job().is_some_and(|j| j.phase == "error") {
            tr("Try again")
        } else if has {
            tr("Sync with Whisper")
        } else {
            tr("Generate with Whisper")
        };
        let mut b = ui::text_btn_ex(format!("{pre}-go"), Some("MagicWand01Icon"), label, if lk.np { BtnStyle::Ghost } else { BtnStyle::Primary }, true, &t);
        if busy || !self.ly_can_gen() {
            b = b.opacity(0.5).cursor_default();
        } else {
            b = b.on_click(cx.listener(|this, _, _, cx| this.whisper_generate(cx)));
        }
        col = col.child(div().flex().when(lk.np, |d| d.justify_center()).child(b));
        Some(col.into_any_element())
    }
}
