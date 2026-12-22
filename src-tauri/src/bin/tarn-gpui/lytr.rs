//! Translation and Latin-script reading under each lyric line. Off by default:
//! the lines go to Google Translate (see `translate.rs` in the library).

use gpui::Context;
use serde::Deserialize;
use serde_json::json;

use crate::app::Tarn;
use crate::i18n::{self, tr};

#[derive(Clone, Debug, Default, Deserialize)]
struct Line {
    text: Option<String>,
    roman: Option<String>,
}

#[derive(Deserialize)]
struct Reply {
    lines: Vec<Line>,
}

#[derive(Default)]
pub struct LyTr {
    lines: Vec<Line>,
    /// (song, language, lines, source) they belong to.
    key: Option<(String, String, usize, Option<String>)>,
    failed: bool,
}

/// What to show under one line.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sub {
    pub roman: Option<String>,
    pub text: Option<String>,
}

pub const LANGS: [(&str, &str); 18] = [
    ("ro", "Română"),
    ("en", "English"),
    ("es", "Español"),
    ("fr", "Français"),
    ("de", "Deutsch"),
    ("it", "Italiano"),
    ("pt", "Português"),
    ("nl", "Nederlands"),
    ("pl", "Polski"),
    ("hu", "Magyar"),
    ("tr", "Türkçe"),
    ("el", "Ελληνικά"),
    ("ru", "Русский"),
    ("uk", "Українська"),
    ("ar", "العربية"),
    ("ja", "日本語"),
    ("ko", "한국어"),
    ("zh-CN", "中文"),
];

impl Tarn {
    pub fn ly_subs_on(&self) -> bool {
        self.settings.lyrics_translate || self.settings.lyrics_romanize
    }

    fn ly_tr_to(&self) -> &str {
        match (self.settings.lyrics_translate_to.as_str(), i18n::locale()) {
            ("", i18n::Locale::Ro) => "ro",
            ("", _) => "en",
            (l, _) => l,
        }
    }

    /// Called while lyrics are being drawn, so only lyrics somebody looks at
    /// are ever sent.
    pub fn ly_tr_tick(&mut self, cx: &mut Context<Self>) {
        let Some(l) = self.lyrics.as_ref().filter(|l| !l.lines.is_empty()) else { return };
        if !self.ly_subs_on() || self.off.offline {
            return;
        }
        let to = self.ly_tr_to();
        let same = |k: &(String, String, usize, Option<String>)| k.0 == self.lyrics_for && k.1 == to && k.2 == l.lines.len() && k.3 == l.source;
        if self.ly_tr.key.as_ref().is_some_and(same) {
            return;
        }
        let key = (self.lyrics_for.clone(), to.to_string(), l.lines.len(), l.source.clone());
        let lines: Vec<String> = l.lines.iter().map(|x| x.text.clone()).collect();
        let args = json!({ "lines": lines, "to": to });
        self.ly_tr.key = Some(key.clone());
        self.ly_tr.lines.clear();
        self.call::<Reply>("translate_lyrics", args, cx, move |this, r, cx| {
            if this.ly_tr.key.as_ref() != Some(&key) {
                return;
            }
            match r {
                Ok(r) => {
                    this.ly_tr.lines = r.lines;
                    this.ly_tr.failed = false;
                }
                // Said once, not for every song while the service is down.
                Err(_) => {
                    if !std::mem::replace(&mut this.ly_tr.failed, true) {
                        this.info(tr("Couldn't translate the lyrics right now"), 3000, cx);
                    }
                }
            }
        });
    }

    pub fn ly_sub(&self, i: usize) -> Sub {
        let current = self.ly_tr.key.as_ref().is_some_and(|k| k.0 == self.lyrics_for);
        let Some(l) = self.ly_tr.lines.get(i).filter(|_| current && self.ly_subs_on()) else { return Sub::default() };
        let pick = |on: bool, s: &Option<String>| s.clone().filter(|s| on && !s.trim().is_empty());
        Sub { roman: pick(self.settings.lyrics_romanize, &l.roman), text: pick(self.settings.lyrics_translate, &l.text) }
    }
}
