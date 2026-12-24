//! Settings, "Extras": things that aren't for everyone, each with a switch
//! that takes it out of the menus.

use super::*;

/// The DJ's voices, in the order the model has them. Names that read well in
/// any language: they aren't translated.
const DJS: [&str; tarn_lib::dj::voice::VOICES] = ["Mara", "Nora", "Lia", "Eva", "Clara", "Max", "Luca", "Leo", "Adam", "Victor"];

impl Tarn {
    pub(super) fn sec_extras(&mut self, tiny: bool, t: &Theme, cx: &mut Context<Self>) -> Vec<It> {
        let s = self.settings.clone();
        let mut v = vec![];
        let mut tog = |id: &'static str, label: &str, meta: String, on: bool, f: fn(&mut tarn_lib::models::Settings) -> &mut bool, cx: &mut Context<Self>| {
            v.push(self.tog_row(id, None, tr(label), Some(meta), on, false, move |this, v, cx| this.set_s(cx, |s| *f(s) = v), t, cx));
        };
        if self.voices.available {
            tog("x-mash", "Mashups", tr("The voice of one song over the music of another. Right-click a song"), s.mashups, |s| &mut s.mashups, cx);
        }
        tog("x-ring", "Ringtones", tr("Cut a piece of a song for your phone. Right-click a song"), s.ringtones, |s| &mut s.ringtones, cx);
        tog("x-clip", "Videos of the lyrics", tr("A few seconds of a song with its lyrics moving, for a story. Right-click the song that is playing"), s.lyric_clips, |s| &mut s.lyric_clips, cx);
        let known = tarn_lib::hum::known();
        let meta = if s.hum_search && known > 0 {
            trf("Hum it at the microphone in the search box. Tarn knows the tunes of {n} songs, and learns more as you listen", &[("n", &known.to_string())])
        } else {
            tr("Hum it at the microphone in the search box. Tarn learns the tunes of your songs as you listen")
        };
        tog("x-hum", "Find a song by humming", meta, s.hum_search, |s| &mut s.hum_search, cx);
        tog("x-run", "Running mode", tr("Songs on the beat of your steps. In the sleep timer's menu"), s.run_mode, |s| &mut s.run_mode, cx);
        if !s.run_mode && self.run.on {
            self.run_stop(cx);
        }

        // ---- the DJ
        let sp = self.speech.now.clone();
        let meta = match (&sp.downloading, &sp.error) {
            (Some(p), _) => trf("Downloading the voice… {n}%", &[("n", &((p * 100.) as u32).to_string())]),
            (_, Some(e)) if s.talking_dj => tr(e),
            _ if s.talking_dj || sp.have_model => tr("Between songs, a voice says what that was and what comes next"),
            _ => trf("Between songs, a voice says what that was and what comes next. Downloads a voice once ({n} MB)", &[("n", &sp.model_mb.to_string())]),
        };
        v.push(self.tog_row("x-dj", None, tr("DJ between songs"), Some(meta), s.talking_dj, false, |this, v, cx| this.set_dj(v, cx), t, cx));
        if s.talking_dj && sp.have_model {
            let label = tr("The DJ's voice");
            let opts: Vec<(String, String)> = DJS.iter().enumerate().map(|(i, n)| (i.to_string(), n.to_string())).collect();
            v.push(self.dd_row(tiny, "dj_voice", None, label, None, &s.dj_voice.to_string(), opts, Rc::new(|this, v, cx| {
                this.set_s(cx, |s| s.dj_voice = v.parse().unwrap_or(8));
                this.dj_sample(cx);
            }), t, cx));
            let every = |n: u32| match n {
                1 => tr("After every song"),
                n => trf("Every {n} songs", &[("n", &n.to_string())]),
            };
            let opts: Vec<(String, String)> = [1, 2, 3, 5].map(|n| (n.to_string(), every(n))).to_vec();
            v.push(self.dd_row(tiny, "dj_every", None, tr("Talks"), None, &s.dj_every.to_string(), opts, Rc::new(|this, v, cx| this.set_s(cx, |s| s.dj_every = v.parse().unwrap_or(2))), t, cx));
            let (label, busy) = (tr("Hear the DJ"), self.speech.busy);
            let b = self.btn("dj-say", if busy { tr("One moment…") } else { tr("Listen") }, true, t).on_click(cx.listener(|this, _, _, cx| this.dj_sample(cx)));
            v.push(It { text: label.clone(), el: self.row(tiny, lb(t, None, label, None::<String>), b), row: true });
        } else if sp.have_model {
            let (label, meta) = (tr("The DJ's voice"), format!("{} MB", sp.model_mb));
            let b = self.btn("dj-del", tr("Delete"), true, t).on_click(cx.listener(|this, _, _, cx| {
                tarn_lib::dj::voice::delete_model();
                this.speech.now = tarn_lib::dj::voice::status();
                cx.notify();
            }));
            v.push(It { text: format!("{label} {meta}"), el: self.row(tiny, lb(t, None, label, Some(meta)), b), row: true });
        }
        v
    }
}

/// The DJ's side of the app: its voice, and whether it is trying it out.
pub struct SpeechUi {
    pub now: tarn_lib::dj::voice::Status,
    pub busy: bool,
}

impl SpeechUi {
    pub fn load() -> Self {
        Self { now: tarn_lib::dj::voice::status(), busy: false }
    }
}

impl Tarn {
    pub fn set_dj(&mut self, on: bool, cx: &mut Context<Self>) {
        self.set_s(cx, |s| s.talking_dj = on);
        self.speech.now = tarn_lib::dj::voice::status();
        if !on {
            tarn_lib::dj::voice::cancel_download();
        } else if !self.speech.now.have_model {
            let f = cx.global::<crate::bridge::Bridge>().run(tarn_lib::dj::voice::download());
            cx.spawn(async move |this, cx| {
                let ok = matches!(f.await, Some(Ok(())));
                let _ = this.update(cx, |this, cx| {
                    if ok && this.settings.talking_dj {
                        this.dj_sample(cx);
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    fn dj_sample(&mut self, cx: &mut Context<Self>) {
        if self.speech.busy {
            return;
        }
        self.speech.busy = true;
        cx.notify();
        let voice = self.settings.dj_voice as usize;
        let f = cx.global::<crate::bridge::Bridge>().run(async move { tokio::task::spawn_blocking(move || tarn_lib::dj::sample(voice)).await.map_err(|e| e.to_string()).and_then(|r| r) });
        cx.spawn(async move |this, cx| {
            let r = f.await;
            let _ = this.update(cx, |this, cx| {
                this.speech.busy = false;
                if let Some(Err(e)) = r {
                    this.fail(&e, "The DJ lost its voice", cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}
