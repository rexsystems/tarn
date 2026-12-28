//! The Settings view of App.svelte (`view.id === 'settings'`): search,
//! section nav with scroll-spy, and every row, plus Dropdown.svelte,
//! Scrobbling.svelte, PhoneRemote.svelte, ListenTogether.svelte and
//! Shortcuts.svelte.

mod integrations;

pub mod extras;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    canvas, deferred, div, prelude::*, px, AnyElement, Bounds, ClipboardItem, Context, Div, Entity, Hsla, Keystroke, MouseButton, MouseDownEvent,
    Pixels, ScrollHandle, SharedString, Window,
};
use serde::Deserialize;
use serde_json::json;

use crate::player::{haptics_max, HAPTICS_MAX};
use tarn_lib::HapticsStatus;
use crate::app::{Tarn, ToastKind, View};
use crate::i18n::{tr, trf};
use crate::input::{InputEvent, TextInput};
use crate::slider::{self, Slider, SliderEvent, SliderLook};
use crate::theme::{hex, mix, rgba8, Theme};
use crate::ui::{self, fw, icon, BtnStyle};
use crate::{bridge::Bridge, scrobble, store, widgets};

#[path = "settings/spotify.rs"]
mod spotify;

pub const SET_SECS: [(&str, &str); 12] = [
    ("general", "General"),
    ("playback", "Playback"),
    ("transitions", "Transitions"),
    ("sound", "Sound"),
    ("extras", "Extras"),
    ("lyrics", "Lyrics & visuals"),
    ("storage", "Storage"),
    ("data", "Data & stats"),
    ("spotify", "Spotify"),
    ("connect", "Connections"),
    ("system", "System"),
    ("about", "About"),
];

pub const EQ_LABELS: [&str; 5] = ["60", "230", "910", "3.6k", "14k"];
pub const EQ_PRESETS: [(&str, &str, [f32; 5]); 9] = [
    ("flat", "Flat", [0., 0., 0., 0., 0.]),
    ("bass", "Bass Boost", [7.5, 4.5, 0., -1., 0.]),
    ("bass-cut", "Bass Cut", [-6., -3.5, 0., 1.5, 2.]),
    ("treble", "Treble Boost", [-1., 0., 1., 4.5, 7.]),
    ("vocal", "Vocal", [-3., -1., 4., 3.5, 1.]),
    ("rock", "Rock", [5., 2., -1.5, 2.5, 4.]),
    ("electronic", "Electronic", [6., 3., -2., 2.5, 5.]),
    ("hiphop", "Hip-Hop", [7., 3.5, 0., 1.5, 3.]),
    ("night", "Late Night", [3., 1., 0., -2., -4.]),
];
pub const ACCENTS: [&str; 8] = ["#e0a45a", "#e86a5c", "#e45c9a", "#a77bf3", "#5b8def", "#3fb5c9", "#4cbf7a", "#c9c24a"];
const XF_CURVES: [(&str, &str); 5] =
    [("equal_power", "Equal power"), ("linear", "Linear"), ("s_curve", "S-curve"), ("logarithmic", "Logarithmic"), ("exponential", "Exponential")];
const LANGS: [(&str, &str); 10] = [
    ("en", "English"),
    ("ro", "Română"),
    ("de", "Deutsch"),
    ("fr", "Français"),
    ("es", "Español"),
    ("pt", "Português"),
    ("it", "Italiano"),
    ("ja", "日本語"),
    ("ko", "한국어"),
    ("zh-CN", "中文"),
];
const REGIONS: [&str; 17] = ["US", "RO", "GB", "DE", "FR", "ES", "IT", "CA", "AU", "BR", "JP", "KR", "IN", "MX", "NL", "SE", "PL"];
const CACHE_UNITS: [(&str, u64); 5] = [("MB", 1), ("GB", 1024), ("TB", 1024 * 1024), ("PB", 1024 * 1024 * 1024), ("EB", 1024 * 1024 * 1024 * 1024)];
const ACTION_LABELS: [(&str, &str); 12] = [
    ("play_pause", "Play / pause"),
    ("next", "Next track"),
    ("prev", "Previous track"),
    ("seek_forward", "Seek forward 5s"),
    ("seek_back", "Seek back 5s"),
    ("volume_up", "Volume up"),
    ("volume_down", "Volume down"),
    ("like", "Like current track"),
    ("search", "Search"),
    ("ab_loop", "Loop a section (A-B)"),
    ("palette", "Command palette"),
    ("show_window", "Show / hide Tarn"),
];
const GLOBAL_ACTIONS: [&str; 9] = ["play_pause", "next", "prev", "seek_forward", "seek_back", "volume_up", "volume_down", "like", "show_window"];

fn cache_presets() -> Vec<(String, String)> {
    let mut v = vec![("0".to_string(), tr("Off"))];
    for (mb, l) in [
        (256u64, "256 MB"),
        (512, "512 MB"),
        (1024, "1 GB"),
        (2048, "2 GB"),
        (4096, "4 GB"),
        (5120, "5 GB"),
        (10240, "10 GB"),
        (15360, "15 GB"),
        (20480, "20 GB"),
        (25600, "25 GB"),
        (1024u64.pow(2), "1 TB"),
        (1024u64.pow(3), "1 PB"),
        (1024u64.pow(4), "1 EB"),
    ] {
        v.push((mb.to_string(), l.to_string()));
    }
    v.push(("custom".into(), tr("Custom…")));
    v
}

/// `fmtCache`.
pub fn fmt_cache(n: u64) -> String {
    let f = n as f64;
    let k = 1024f64;
    if f < k {
        format!("{n} B")
    } else if f < k.powi(2) {
        format!("{:.0} KB", f / k)
    } else if f < k.powi(3) {
        if f >= 10. * k.powi(2) { format!("{:.0} MB", f / k.powi(2)) } else { format!("{:.1} MB", f / k.powi(2)) }
    } else if f < k.powi(4) {
        if f >= 10. * k.powi(3) { format!("{:.0} GB", f / k.powi(3)) } else { format!("{:.1} GB", f / k.powi(3)) }
    } else if f < k.powi(5) {
        format!("{:.1} TB", f / k.powi(4))
    } else if f < k.powi(6) {
        format!("{:.1} PB", f / k.powi(5))
    } else {
        format!("{:.1} EB", f / k.powi(6))
    }
}

/// `fmtSpeed`.
pub fn fmt_speed(v: f64) -> String {
    let r = (v * 100.).round() / 100.;
    format!("{}×", trim_num(r))
}

fn trim_num(v: f64) -> String {
    let s = format!("{v}");
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s }
}

/// `fxPreset` derived from speed / keep pitch / reverb.
pub fn fx_preset(s: &tarn_lib::models::Settings) -> &'static str {
    for (name, sp, kp, rv) in [("normal", 1., false, 0.), ("nightcore", 1.25, false, 0.), ("slowed", 0.85, false, 0.35)] {
        if (s.speed - sp).abs() < 0.001 && s.speed_keep_pitch == kp && (s.reverb - rv).abs() < 0.001 {
            return name;
        }
    }
    "custom"
}

/// `prettyCombo`.
pub fn pretty_combo(combo: &str, mac: bool) -> String {
    if combo.is_empty() {
        return tr("Not set");
    }
    combo
        .split('+')
        .map(|p| {
            if p == "Cmd" {
                return if mac { "⌘".into() } else { "Super".into() };
            }
            if p == "Alt" && mac {
                return "⌥".into();
            }
            let nice = match p {
                "ArrowRight" => "→",
                "ArrowLeft" => "←",
                "ArrowUp" => "↑",
                "ArrowDown" => "↓",
                "Space" => "Space",
                "Comma" => ",",
                "Period" => ".",
                "Slash" => "/",
                "Backslash" => "\\",
                "Minus" => "-",
                "Equal" => "=",
                "BracketLeft" => "[",
                "BracketRight" => "]",
                "Semicolon" => ";",
                "Quote" => "'",
                "Backquote" => "`",
                _ => "",
            };
            if !nice.is_empty() {
                return nice.to_string();
            }
            for pre in ["Key", "Digit", "Numpad"] {
                if let Some(r) = p.strip_prefix(pre) {
                    if r.len() == 1 && r.chars().all(|c| c.is_ascii_alphanumeric()) && (pre == "Key") == r.chars().all(|c| c.is_ascii_uppercase()) {
                        return r.to_string();
                    }
                }
            }
            p.to_string()
        })
        .collect::<Vec<_>>()
        .join(" + ")
}

/// `globalCombo`: modifiers + the physical key (`KeyboardEvent.code`).
pub fn global_combo(k: &Keystroke) -> Option<String> {
    let key = k.key.as_str();
    let code: String = match key {
        "space" => "Space".into(),
        "left" => "ArrowLeft".into(),
        "right" => "ArrowRight".into(),
        "up" => "ArrowUp".into(),
        "down" => "ArrowDown".into(),
        "enter" => "Enter".into(),
        "tab" => "Tab".into(),
        "backspace" => "Backspace".into(),
        "delete" => "Delete".into(),
        "home" => "Home".into(),
        "end" => "End".into(),
        "pageup" => "PageUp".into(),
        "pagedown" => "PageDown".into(),
        "insert" => "Insert".into(),
        "escape" => "Escape".into(),
        "," | "<" => "Comma".into(),
        "." | ">" => "Period".into(),
        "/" | "?" => "Slash".into(),
        "\\" | "|" => "Backslash".into(),
        "-" | "_" => "Minus".into(),
        "=" | "+" => "Equal".into(),
        "[" | "{" => "BracketLeft".into(),
        "]" | "}" => "BracketRight".into(),
        ";" | ":" => "Semicolon".into(),
        "'" | "\"" => "Quote".into(),
        "`" | "~" => "Backquote".into(),
        k if k.len() == 1 && k.chars().all(|c| c.is_ascii_alphabetic()) => format!("Key{}", k.to_uppercase()),
        k if k.len() == 1 && k.chars().all(|c| c.is_ascii_digit()) => format!("Digit{k}"),
        k if k.len() > 1 && k.starts_with('f') && k[1..].parse::<u8>().is_ok() => k.to_uppercase(),
        "" => return None,
        k => k.to_string(),
    };
    let m = &k.modifiers;
    let mut parts: Vec<String> = vec![];
    if m.control {
        parts.push("Ctrl".into());
    }
    if m.alt {
        parts.push("Alt".into());
    }
    if m.shift {
        parts.push("Shift".into());
    }
    if m.platform {
        parts.push("Cmd".into());
    }
    parts.push(code);
    Some(parts.join("+"))
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Outputs {
    #[serde(default)]
    pub devices: Vec<String>,
    pub default: Option<String>,
    pub current: Option<String>,
}

type OnPick = Rc<dyn Fn(&mut Tarn, String, &mut Context<Tarn>)>;

/// An open `<Dropdown>` menu.
pub struct Dd {
    pub id: String,
    pub opts: Vec<(String, String)>,
    pub value: String,
    pub active: usize,
    pub on_pick: OnPick,
    pub opened: Instant,
    pub scroll: ScrollHandle,
}

/// Layout measured during paint, in window coordinates.
#[derive(Default)]
pub struct Geo {
    pub secs: HashMap<&'static str, Bounds<Pixels>>,
    pub dd: HashMap<String, Bounds<Pixels>>,
    pub nav_slot: Option<Bounds<Pixels>>,
    pub swatch: HashMap<u8, Bounds<Pixels>>,
    pub picker: Option<Bounds<Pixels>>,
    /// `main_scroll` offset when `secs` / `nav_slot` were measured.
    pub at: f32,
}

impl Geo {
    /// How far the page scrolled (down = negative) since the measurement.
    fn drift(&self, sh: &ScrollHandle) -> f32 {
        // A wheel or touchpad delta is added to the offset before layout clamps it,
        // so at render time it can run past the ends; the page won't move that far.
        let max = f32::from(sh.max_offset().y).max(0.);
        f32::from(sh.offset().y).clamp(-max, 0.) - self.at
    }
}

pub struct ScrUi {
    pub cfg: scrobble::ScrobbleConfig,
    pub api: Entity<TextInput>,
    pub secret: Entity<TextInput>,
    pub user: Entity<TextInput>,
    pub pass: Entity<TextInput>,
    pub token: Entity<TextInput>,
    pub busy: &'static str,
    pub msg: String,
    pub err: String,
}

pub struct SetUi {
    pub q: Entity<TextInput>,
    pub sp: spotify::SpotifyUi,
    pub query: String,
    pub sec: &'static str,
    pub dd: Option<Dd>,
    pub sl: HashMap<&'static str, Entity<Slider>>,
    pub geo: Rc<RefCell<Geo>>,
    pub spy: Vec<&'static str>,
    pub anim: Option<(f32, f32, Instant, f32)>,
    pub active: bool,
    pub epoch: u64,
    pub cache_used: u64,
    pub cache_max: u64,
    pub cache_custom: bool,
    pub cache_amt: Entity<TextInput>,
    pub cache_unit: &'static str,
    pub analysis: u64,
    pub video_cache: u64,
    pub outputs: Outputs,
    pub rec: Option<String>,
    pub scr: ScrUi,
    pub jam_code: Entity<TextInput>,
    pub jam_server: Entity<TextInput>,
    pub jam_pw: Entity<TextInput>,
    pub copied: bool,
    pub picker: Option<u8>,
    pub mono: SharedString,
    pub scr_focus: [bool; 5],
    pub intg: integrations::IntgUi,
    pub net: tarn_lib::netstats::Usage,
    pub listens: ListenSum,
    pub net_armed: bool,
}

/// The listening part of "Data & stats", from the local listen log.
#[derive(Clone, Debug, Default)]
pub struct ListenSum {
    pub loaded: bool,
    pub n: usize,
    pub secs: f64,
    /// Most played artist and its plays.
    pub top: Option<(String, usize)>,
}

fn field(ph: impl Into<SharedString>, size: f32, cx: &mut Context<Tarn>) -> Entity<TextInput> {
    cx.new(|cx| {
        let mut i = TextInput::new(ph, cx);
        i.font_size = size;
        i.line_height = (size * 1.25).round();
        i
    })
}

impl SetUi {
    pub fn new(cx: &mut Context<Tarn>) -> Self {
        let q = field(tr("Search settings"), 15., cx);
        cx.subscribe(&q, |this: &mut Tarn, _, ev: &InputEvent, cx| match ev {
            InputEvent::Changed(v) => {
                this.set.query = v.clone();
                cx.notify();
            }
            InputEvent::Escape => {
                this.set.q.update(cx, |i, cx| i.set_value("", cx));
                this.set.query.clear();
                cx.notify();
            }
            _ => cx.notify(),
        })
        .detach();
        let cache_amt = field("", 14., cx);
        cx.subscribe(&cache_amt, |this: &mut Tarn, _, ev: &InputEvent, cx| match ev {
            InputEvent::Submit | InputEvent::Blur => this.apply_cache_custom(cx),
            _ => cx.notify(),
        })
        .detach();
        let cfg = scrobble::load_config();
        let api = field(tr("API key (last.fm/api/account/create)"), 13., cx);
        // `.scr input` keeps the page's 1.5 line height (40px boxes).
        let secret = field(tr("Shared secret"), 13., cx);
        let user = field(tr("Username"), 13., cx);
        let pass = field(tr("Password (used once, not stored)"), 13., cx);
        pass.update(cx, |i, _| i.masked = true);
        let token = field(tr("User token (listenbrainz.org/settings)"), 13., cx);
        api.update(cx, |i, cx| i.set_value(&cfg.lastfm.api_key, cx));
        secret.update(cx, |i, cx| i.set_value(&cfg.lastfm.secret, cx));
        user.update(cx, |i, cx| i.set_value(&cfg.lastfm.user, cx));
        token.update(cx, |i, cx| i.set_value(&cfg.listenbrainz.token, cx));
        for e in [&api, &secret, &user, &pass, &token] {
            e.update(cx, |i, _| i.line_height = 22.);
        }
        for e in [&api, &secret, &user, &pass, &token] {
            cx.subscribe(e, |this: &mut Tarn, _, ev: &InputEvent, cx| match ev {
                InputEvent::Changed(_) => {
                    let s = &mut this.set.scr;
                    s.cfg.lastfm.api_key = s.api.read(cx).value().to_string();
                    s.cfg.lastfm.secret = s.secret.read(cx).value().to_string();
                    s.cfg.listenbrainz.token = s.token.read(cx).value().to_string();
                    cx.notify();
                }
                _ => cx.notify(),
            })
            .detach();
        }
        let sp = spotify::SpotifyUi::new(cx);
        let jam_code = field("Code (e.g. 482 913) or invite link", 13., cx);
        cx.subscribe(&jam_code, |this: &mut Tarn, _, ev: &InputEvent, cx| match ev {
            InputEvent::Submit => {
                if !this.set.jam_code.read(cx).value().trim().is_empty() {
                    this.set_jam_join(cx);
                }
            }
            _ => cx.notify(),
        })
        .detach();
        let jam_server = field("https://jam.example.com", 13., cx);
        let jam_pw = field("Server password", 13., cx);
        jam_pw.update(cx, |i, _| i.masked = true);
        cx.subscribe(&jam_server, |this: &mut Tarn, _, ev: &InputEvent, cx| {
            if let InputEvent::Changed(v) = ev {
                this.pop.prefs.server = v.clone();
            }
            cx.notify();
        })
        .detach();
        cx.subscribe(&jam_pw, |this: &mut Tarn, _, ev: &InputEvent, cx| {
            if let InputEvent::Changed(v) = ev {
                this.pop.prefs.password = v.clone();
            }
            cx.notify();
        })
        .detach();
        Self {
            q,
            sp,
            query: String::new(),
            sec: "general",
            dd: None,
            sl: HashMap::new(),
            geo: Rc::new(RefCell::new(Geo::default())),
            spy: vec![],
            anim: None,
            active: false,
            epoch: 0,
            cache_used: 0,
            cache_max: 0,
            cache_custom: false,
            cache_amt,
            cache_unit: "GB",
            analysis: 0,
            video_cache: 0,
            outputs: Outputs::default(),
            rec: None,
            scr: ScrUi { cfg, api, secret, user, pass, token, busy: "", msg: String::new(), err: String::new() },
            jam_code,
            jam_server,
            jam_pw,
            copied: false,
            picker: None,
            mono: SharedString::from(crate::ui::FONT),
            scr_focus: [false; 5],
            intg: integrations::IntgUi::new(cx),
            net: Default::default(),
            listens: ListenSum::default(),
            net_armed: false,
        }
    }
}

/// One child of a `.set-card`: its text (for the search filter) and element.
struct It {
    text: String,
    el: Div,
    row: bool,
}

/// Slider config: max, step, tip format.
fn sl_cfg(id: &str) -> (f32, f32, fn(f32) -> String) {
    match id {
        "glass" => (100., 0., |v| format!("{}%", v.round() as i32)),
        "xf_secs" => (20., 0., |v| format!("{v:.1}s")),
        "xf_out" | "xf_in" => (90., 0., |v| format!("{}%", (v + 10.).round() as i32)),
        "bpm_max" => (16., 0., |v| format!("±{:.1}%", v.max(0.5))),
        "bpm_ret" => (30., 0., |v| format!("{}s", v.round().max(1.) as i32)),
        "norm" => (15., 0., |v| format!("{} LUFS", (v - 23.).round() as i32)),
        "speed" => (150., 5., |v| fmt_speed(0.5 + v.round() as f64 / 100.)),
        "reverb" | "bgv_dim" => (if id == "reverb" { 100. } else { 80. }, 0., |v| format!("{}%", v.round() as i32)),
        "ly_size" => (80., 0., |v| format!("{}%", v.round() as i32 + 70)),
        _ => (24., 0.5, |v| {
            let g = v - 12.;
            format!("{}{:.1} dB", if g > 0. { "+" } else { "" }, g)
        }),
    }
}

fn round1(v: f64) -> f64 {
    (v * 10.).round() / 10.
}

fn bands_match(a: &[f32; 5], b: &[f32; 5]) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.05)
}

impl Tarn {
    // ---- state helpers -----------------------------------------------------------

    /// Change settings, re-theme and save (`api.setSettings(settings)`).
    pub fn set_s(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut tarn_lib::models::Settings)) {
        f(&mut self.settings);
        self.apply_theme(cx);
        self.save_settings(cx);
    }

    fn slider_for(&mut self, id: &'static str, value: f32, cx: &mut Context<Self>) -> Entity<Slider> {
        if let Some(e) = self.set.sl.get(id) {
            let e = e.clone();
            slider::sync(&e, cx, |s| s.value = value);
            return e;
        }
        let (max, step, format) = sl_cfg(id);
        let e = cx.new(|_| {
            let mut s = Slider::new(SliderLook::Plain);
            s.max = max;
            s.step = step;
            s.live = true;
            s.show_tip = true;
            s.format = format;
            s.value = value;
            s
        });
        cx.subscribe(&e, move |this: &mut Self, _, ev: &SliderEvent, cx| match ev {
            SliderEvent::Input(v) => this.slide(id, *v, false, cx),
            SliderEvent::Change(v) => this.slide(id, *v, true, cx),
        })
        .detach();
        self.set.sl.insert(id, e.clone());
        e
    }

    fn slide(&mut self, id: &'static str, v: f32, commit: bool, cx: &mut Context<Self>) {
        let v64 = v as f64;
        let s = &mut self.settings;
        let mut always = false;
        match id {
            "glass" => {
                s.transparency = v.round().clamp(0., 100.) as u8;
                self.apply_theme(cx);
            }
            "xf_secs" => s.crossfade_seconds = round1(v64),
            "xf_out" => s.crossfade_out_len = (v64 + 10.).round(),
            "xf_in" => s.crossfade_in_len = (v64 + 10.).round(),
            "bpm_max" => s.bpm_max_change = ((v64 * 2.).round() / 2.).max(0.5),
            "bpm_ret" => s.bpm_return_seconds = v64.round().max(1.),
            "norm" => s.normalize_target = (v - 23.).round(),
            "speed" => {
                s.speed = 0.5 + v64.round() / 100.;
                always = true;
            }
            "reverb" => {
                s.reverb = v64.round() / 100.;
                always = true;
            }
            "ly_size" => s.lyrics_size = v64.round() + 70.,
            "bgv_dim" => s.bg_video_dim = v64.round(),
            id => {
                let i = id.trim_start_matches("eq").parse::<usize>().unwrap_or(0).min(4);
                let g = v - 12.;
                if commit {
                    s.eq_bands[i] = ((g.clamp(-12., 12.)) * 10.).round() / 10.;
                    s.eq_enabled = true;
                } else {
                    s.eq_bands[i] = (g * 10.).round() / 10.;
                }
            }
        }
        if commit || always {
            self.save_settings(cx);
        } else {
            cx.notify();
        }
    }

    /// Entering the page: the `$effect`s keyed on `view.id === 'settings'`.
    fn set_enter(&mut self, cx: &mut Context<Self>) {
        self.set.active = true;
        self.set.epoch += 1;
        self.refresh_cache_stats(cx);
        self.refresh_analysis(cx);
        if self.settings.bg_video {
            self.call::<u64>("bg_video_cache_size", json!({}), cx, |this, r, _| {
                if let Ok(n) = r {
                    this.set.video_cache = n;
                }
            });
        }
        self.sync_cache_custom(cx);
        self.call::<crate::popovers::RemoteInfo>("remote_status", json!({}), cx, |this, r, _| {
            if let Ok(i) = r {
                this.pop.remote = i;
            }
        });
        self.refresh_jam(cx);
        let srv = self.pop.prefs.server.clone();
        let pw = self.pop.prefs.password.clone();
        self.set.jam_server.update(cx, |i, cx| i.set_value(&srv, cx));
        self.set.jam_pw.update(cx, |i, cx| i.set_value(&pw, cx));
        self.refresh_listen_sum(cx);
        // Output devices every 5 s, data used every 3 s while the page is open.
        let ep = self.set.epoch;
        self.poll_outputs(ep, cx);
        self.poll_net(ep, cx);
    }

    fn poll_net(&mut self, ep: u64, cx: &mut Context<Self>) {
        if !self.set.active || self.set.epoch != ep {
            return;
        }
        self.call::<tarn_lib::netstats::Usage>("net_usage", json!({}), cx, |this, r, _| {
            if let Ok(u) = r {
                this.set.net = u;
            }
        });
        self.after(3000, cx, move |this, cx| this.poll_net(ep, cx));
    }

    fn refresh_listen_sum(&mut self, cx: &mut Context<Self>) {
        self.call::<Vec<crate::pages::stats::Listen>>("get_listens", json!({ "since": 0 }), cx, |this, r, _| {
            let Ok(ls) = r else { return };
            let mut by: HashMap<String, (String, usize)> = HashMap::new();
            let mut secs = 0.;
            for l in &ls {
                secs += l.secs.max(0.);
                if let Some(a) = l.track.artists.first().filter(|a| !a.trim().is_empty()) {
                    by.entry(a.to_lowercase()).or_insert_with(|| (a.clone(), 0)).1 += 1;
                }
            }
            let top = by.into_values().max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0)));
            this.set.listens = ListenSum { loaded: true, n: ls.len(), secs, top };
        });
    }

    fn reset_net(&mut self, cx: &mut Context<Self>) {
        if !self.set.net_armed {
            self.set.net_armed = true;
            self.after(3000, cx, |this, _| this.set.net_armed = false);
            cx.notify();
            return;
        }
        self.set.net_armed = false;
        self.call::<serde_json::Value>("reset_net_usage", json!({}), cx, |this, r, cx| {
            if r.is_ok() {
                this.set.net = tarn_lib::netstats::Usage::default();
                let ep = this.set.epoch;
                this.call::<tarn_lib::netstats::Usage>("net_usage", json!({}), cx, move |this, r, _| {
                    if let (Ok(u), true) = (r, this.set.epoch == ep) {
                        this.set.net = u;
                    }
                });
            }
        });
    }

    fn poll_outputs(&mut self, ep: u64, cx: &mut Context<Self>) {
        if !self.set.active || self.set.epoch != ep {
            return;
        }
        self.refresh_outputs(cx);
        self.after(5000, cx, move |this, cx| this.poll_outputs(ep, cx));
    }

    fn refresh_outputs(&mut self, cx: &mut Context<Self>) {
        self.call::<Outputs>("output_devices", json!({}), cx, |this, r, _| {
            if let Ok(o) = r {
                this.set.outputs = o;
            }
        });
    }

    /// Leaving the page.
    pub fn set_leave(&mut self) {
        if self.set.active {
            self.set.active = false;
            self.set.dd = None;
            self.set.rec = None;
            self.set.anim = None;
            if self.set.picker.take().is_some() {
                self.np.ll_pick = None;
            }
        }
    }

    fn refresh_cache_stats(&mut self, cx: &mut Context<Self>) {
        self.call::<(u64, u64)>("cache_stats", json!({}), cx, |this, r, _| {
            if let Ok((u, m)) = r {
                this.set.cache_used = u;
                this.set.cache_max = m;
            }
        });
    }

    fn refresh_analysis(&mut self, cx: &mut Context<Self>) {
        self.call::<u64>("analysis_count", json!({}), cx, |this, r, _| {
            if let Ok(n) = r {
                this.set.analysis = n;
            }
        });
    }

    /// `syncCacheCustomFromSettings`.
    fn sync_cache_custom(&mut self, cx: &mut Context<Self>) {
        let mb = self.settings.cache_max_mb;
        let preset = cache_presets().iter().any(|(v, _)| v != "custom" && v.parse::<u64>().ok() == Some(mb));
        self.set.cache_custom = !preset;
        if preset {
            return;
        }
        let mut amt = mb.to_string();
        let mut unit = "MB";
        for (u, f) in CACHE_UNITS.iter().rev() {
            if mb >= *f && mb % f == 0 {
                amt = (mb / f).to_string();
                unit = u;
                break;
            }
        }
        self.set.cache_unit = unit;
        self.set.cache_amt.update(cx, |i, cx| i.set_value(&amt, cx));
    }

    fn apply_cache_preset(&mut self, v: String, cx: &mut Context<Self>) {
        if v == "custom" {
            self.set.cache_custom = true;
            if self.set.cache_amt.read(cx).value().is_empty() {
                self.set.cache_amt.update(cx, |i, cx| i.set_value("8", cx));
                self.set.cache_unit = "GB";
            }
            self.apply_cache_custom(cx);
            return;
        }
        self.set.cache_custom = false;
        let mb = v.parse::<u64>().unwrap_or(0);
        self.settings.cache_max_mb = mb;
        self.save_settings(cx);
        self.after(150, cx, |this, cx| this.refresh_cache_stats(cx));
    }

    fn apply_cache_custom(&mut self, cx: &mut Context<Self>) {
        let raw = self.set.cache_amt.read(cx).value().replace(',', ".");
        let Ok(n) = raw.trim().parse::<f64>() else { return };
        if !n.is_finite() || n < 0. {
            return;
        }
        let f = CACHE_UNITS.iter().find(|(u, _)| *u == self.set.cache_unit).map(|(_, f)| *f).unwrap_or(1);
        let mb = (n * f as f64).round().min(9007199254740991.) as u64;
        self.set.cache_custom = true;
        self.settings.cache_max_mb = mb;
        self.save_settings(cx);
        self.after(150, cx, |this, cx| this.refresh_cache_stats(cx));
    }

    fn reset_crossfade(&mut self, cx: &mut Context<Self>) {
        self.set_s(cx, |s| {
            s.crossfade_seconds = 4.;
            s.album_continuity = true;
            s.crossfade_curve_out = "equal_power".into();
            s.crossfade_curve_in = "equal_power".into();
            s.crossfade_out_len = 100.;
            s.crossfade_in_len = 100.;
            s.crossfade_manual = true;
            s.crossfade_smart = false;
            s.crossfade_filter = "off".into();
            s.bpm_match = false;
            s.bpm_max_change = 6.;
            s.bpm_beat_align = true;
            s.bpm_return_seconds = 8.;
            s.bpm_keylock = false;
        });
    }

    fn copy_diagnostics(&mut self, cx: &mut Context<Self>) {
        self.call::<String>("diagnostics", json!({}), cx, |this, r, cx| match r {
            Ok(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                this.info(tr("Diagnostics copied"), 2500, cx);
            }
            Err(e) => this.fail(&e, "Couldn't read diagnostics", cx),
        });
    }

    /// `saveShortcuts`.
    fn save_shortcuts(&mut self, sc: std::collections::BTreeMap<String, String>, gh: std::collections::BTreeMap<String, String>, cx: &mut Context<Self>) {
        let changed = gh != self.settings.global_hotkeys;
        self.settings.shortcuts = sc;
        self.settings.global_hotkeys = gh;
        self.save_settings(cx);
        if changed {
            self.after(400, cx, |this, cx| {
                this.call::<Vec<String>>("hotkey_errors", json!({}), cx, |this, r, cx| {
                    if let Ok(errs) = r {
                        if !errs.is_empty() {
                            let keys = errs.iter().map(|c| pretty_combo(c, cfg!(target_os = "macos"))).collect::<Vec<_>>().join(", ");
                            this.toast(trf("Couldn't register {keys}. Try another combo", &[("keys", &keys)]), ToastKind::Error, 4000, cx);
                        }
                    }
                });
            });
        }
    }

    /// The shortcut recorder's window `keydown` (capture). True when handled.
    pub fn set_rec_key(&mut self, k: &Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(rec) = self.set.rec.clone() else { return false };
        let (kind, action) = rec.split_once(':').unwrap_or(("app", ""));
        if k.key == "escape" {
            self.set.rec = None;
            cx.notify();
            return true;
        }
        let m = &k.modifiers;
        let clear = (k.key == "backspace" || k.key == "delete") && !m.control && !m.alt && !m.platform;
        let combo = if clear {
            Some(String::new())
        } else if kind == "app" {
            crate::keys::app_combo(k)
        } else {
            global_combo(k)
        };
        let Some(combo) = combo else { return true };
        if kind == "app" {
            let mut next = self.settings.shortcuts.clone();
            if !combo.is_empty() {
                for (a, c) in crate::keys::app_shortcuts(&self.settings.shortcuts) {
                    if c == combo && a != action {
                        next.insert(a, String::new());
                    }
                }
            }
            next.insert(action.to_string(), combo);
            let defs: HashMap<&str, &str> = crate::keys::APP_DEFAULTS.iter().copied().collect();
            next.retain(|a, c| defs.get(a.as_str()).copied().unwrap_or("") != c.as_str());
            let gh = self.settings.global_hotkeys.clone();
            self.save_shortcuts(next, gh, cx);
        } else {
            let mut next = self.settings.global_hotkeys.clone();
            if !combo.is_empty() {
                next.retain(|a, c| !(c == &combo && a != action));
                next.insert(action.to_string(), combo);
            } else {
                next.remove(action);
            }
            let sc = self.settings.shortcuts.clone();
            self.save_shortcuts(sc, next, cx);
        }
        self.set.rec = None;
        cx.notify();
        true
    }

    // ---- scrobbling ----------------------------------------------------------------

    fn scr_persist(&mut self) {
        scrobble::save_config(&self.set.scr.cfg);
        self.scrob.reload();
    }

    fn connect_lastfm(&mut self, cx: &mut Context<Self>) {
        let s = &mut self.set.scr;
        s.err.clear();
        s.msg.clear();
        let api = s.api.read(cx).value().trim().to_string();
        let secret = s.secret.read(cx).value().trim().to_string();
        let user = s.user.read(cx).value().trim().to_string();
        let pass = s.pass.read(cx).value().to_string();
        if api.is_empty() || secret.is_empty() || user.is_empty() || pass.is_empty() {
            s.err = "Fill in API key, shared secret, username and password.".into();
            cx.notify();
            return;
        }
        s.busy = "lfm";
        cx.notify();
        let b = cx.global::<Bridge>().clone();
        let fut = b.run(scrobble::lastfm_login(b.http.clone(), api.clone(), secret.clone(), user, pass));
        cx.spawn(async move |this, cx| {
            let r = fut.await.unwrap_or_else(|| Err("cancelled".into()));
            let _ = this.update(cx, |this, cx| {
                this.set.scr.busy = "";
                match r {
                    Ok((session, user)) => {
                        let s = &mut this.set.scr;
                        s.cfg.lastfm.api_key = api;
                        s.cfg.lastfm.secret = secret;
                        s.cfg.lastfm.session = session;
                        s.cfg.lastfm.user = user.clone();
                        s.pass.update(cx, |i, cx| i.set_value("", cx));
                        s.msg = format!("Connected to Last.fm as {user}.");
                        this.scr_persist();
                    }
                    Err(e) => this.set.scr.err = format!("Last.fm: {e}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn connect_lb(&mut self, cx: &mut Context<Self>) {
        let s = &mut self.set.scr;
        s.err.clear();
        s.msg.clear();
        let token = s.token.read(cx).value().trim().to_string();
        if token.is_empty() {
            return;
        }
        s.busy = "lb";
        cx.notify();
        let b = cx.global::<Bridge>().clone();
        let fut = b.run(scrobble::listenbrainz_check(b.http.clone(), token.clone()));
        cx.spawn(async move |this, cx| {
            let r = fut.await.unwrap_or_else(|| Err("cancelled".into()));
            let _ = this.update(cx, |this, cx| {
                this.set.scr.busy = "";
                match r {
                    Ok(user) => {
                        this.set.scr.cfg.listenbrainz.token = token;
                        this.set.scr.msg = if user.is_empty() { "ListenBrainz token OK.".into() } else { format!("ListenBrainz token OK ({user}).") };
                        this.scr_persist();
                    }
                    Err(e) => this.set.scr.err = format!("ListenBrainz: {e}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ---- listen together (settings row) ----------------------------------------------

    fn set_jam_host(&mut self, cx: &mut Context<Self>) {
        self.jam_start(cx);
    }

    fn set_jam_join(&mut self, cx: &mut Context<Self>) {
        let code = self.set.jam_code.read(cx).value().to_string();
        self.pop.code_in.update(cx, |i, cx| i.set_value(&code, cx));
        self.jam_join(cx);
        self.set.jam_code.update(cx, |i, cx| i.set_value("", cx));
    }

    // ---- navigation ------------------------------------------------------------------

    /// Settings, scrolled to one section.
    pub fn open_set_sec(&mut self, id: &'static str, cx: &mut Context<Self>) {
        self.set.q.update(cx, |i, cx| i.set_value("", cx));
        self.set.query.clear();
        self.go(View::Settings, cx);
        // Where the sections are is known once the page has been drawn.
        self.after(150, cx, move |this, cx| {
            if this.view == View::Settings {
                this.jump_set_sec(id, cx);
            }
        });
    }

    fn jump_set_sec(&mut self, id: &'static str, cx: &mut Context<Self>) {
        self.set.sec = id;
        let g = self.set.geo.borrow();
        if let Some(b) = g.secs.get(id) {
            let vb = self.main_scroll.bounds();
            let off = -f32::from(self.main_scroll.offset().y);
            let max = f32::from(self.main_scroll.max_offset().y);
            let to = (f32::from(b.top()) + g.drift(&self.main_scroll) - f32::from(vb.top()) + off - 16.).clamp(0., max.max(0.));
            let dist = (to - off).abs();
            if dist >= 1. {
                self.set.anim = Some((off, to, Instant::now(), (300. + dist * 0.35).min(700.)));
            }
        }
        drop(g);
        cx.notify();
    }

    /// Smooth scroll, sticky nav offset and scroll-spy. Runs every render.
    fn set_scroll_tick(&mut self, window: &mut Window) {
        if let Some((from, to, t0, dur)) = self.set.anim {
            let k = (t0.elapsed().as_secs_f32() * 1000. / dur).min(1.);
            let e = if k < 0.5 { 4. * k * k * k } else { 1. - (-2. * k + 2.).powi(3) / 2. };
            let y = from + (to - from) * e;
            self.main_scroll.set_offset(gpui::point(px(0.), px(-y)));
            if k >= 1. {
                self.set.anim = None;
            }
            window.request_animation_frame();
        }
        // IntersectionObserver with rootMargin '-12% 0px -70% 0px': the
        // section that most recently entered the band becomes current.
        let vb = self.main_scroll.bounds();
        let (top, h) = (f32::from(vb.top()), f32::from(vb.size.height));
        if h <= 0. {
            return;
        }
        let (b0, b1) = (top + h * 0.12, top + h * 0.30);
        let g = self.set.geo.borrow();
        let d = g.drift(&self.main_scroll);
        let mut now: Vec<(&'static str, f32)> = vec![];
        for (id, _) in SET_SECS {
            if let Some(b) = g.secs.get(id) {
                let (y0, y1) = (f32::from(b.top()) + d, f32::from(b.bottom()) + d);
                if y1 > b0 && y0 < b1 {
                    now.push((id, y0));
                }
            }
        }
        drop(g);
        let mut fresh: Vec<&(&'static str, f32)> = now.iter().filter(|(id, _)| !self.set.spy.contains(id)).collect();
        fresh.sort_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((id, _)) = fresh.first() {
            self.set.sec = id;
        }
        self.set.spy = now.into_iter().map(|(id, _)| id).collect();
    }

    // ---- small builders --------------------------------------------------------------

    /// `<Dropdown>` button; the menu is drawn by [`Tarn::render_set_dd`].
    fn dd(&mut self, id: impl Into<String>, value: &str, opts: Vec<(String, String)>, full: bool, min_w: f32, on_pick: OnPick, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let id: String = id.into();
        let label = opts.iter().find(|(v, _)| v == value).map(|(_, l)| l.clone()).unwrap_or_else(|| value.to_string());
        let open = self.set.dd.as_ref().is_some_and(|d| d.id == id);
        let light = t.is_light();
        let hb = rgba8(t.accent_rgb[0], t.accent_rgb[1], t.accent_rgb[2], 0.5);
        let geo = self.set.geo.clone();
        let gid = id.clone();
        let val = value.to_string();
        let id2 = id.clone();
        let mut b = div()
            .id(SharedString::from(format!("dd-{id}")))
            .relative()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.))
            .h(px(40.))
            .min_w(px(min_w))
            .px(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(if open { hb } else { t.line_2 })
            .bg(if light { t.bg } else { hex(0x1c1b19) })
            .text_color(t.text)
            .text_size(px(14.))
            .line_height(px(20.))
            .font_weight(fw(500.))
            .cursor_pointer()
            .hover(move |s| s.border_color(hb))
            .child(canvas(move |b, _, _| geo.borrow_mut().dd.insert(gid.clone(), b), |_, _, _, _| {}).absolute().inset_0())
            .child(ui::one_line(div().min_w_0()).child(label))
            .child(
                div()
                    .flex_none()
                    .text_color(t.text_3)
                    .child(ui::svg_icon(dd_caret(), 14.).text_color(t.text_3).rotate(if open { 0.5 } else { 0. })),
            )
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.set.dd.as_ref().is_some_and(|d| d.id == id2) {
                    this.set.dd = None;
                } else {
                    let active = opts.iter().position(|(v, _)| *v == val).unwrap_or(0);
                    let scroll = ScrollHandle::new();
                    scroll.scroll_to_item(active);
                    this.set.dd = Some(Dd { id: id2.clone(), opts: opts.clone(), value: val.clone(), active, on_pick: on_pick.clone(), opened: Instant::now(), scroll });
                }
                cx.notify();
            }));
        if full {
            b = b.w_full();
        }
        b.into_any_element()
    }

    /// Open dropdown keys (Dropdown.svelte `onKey`). True when handled.
    pub fn set_dd_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.set.dd.as_mut() else { return false };
        let n = d.opts.len().max(1);
        match key {
            "escape" => self.set.dd = None,
            "down" => d.active = (d.active + 1) % n,
            "up" => d.active = (d.active + n - 1) % n,
            "home" => d.active = 0,
            "end" => d.active = n - 1,
            "enter" | "space" => {
                let v = d.opts.get(d.active).map(|(v, _)| v.clone());
                let f = d.on_pick.clone();
                self.set.dd = None;
                if let Some(v) = v {
                    f(self, v, cx);
                }
            }
            _ => return false,
        }
        if let Some(d) = self.set.dd.as_ref() {
            d.scroll.scroll_to_item(d.active);
        }
        cx.notify();
        true
    }

    /// The floating `.dd-menu` (portaled to `<body>` in the webview).
    pub fn render_set_dd(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.view != View::Settings || self.np_layer {
            return None;
        }
        let (id, n) = self.set.dd.as_ref().map(|d| (d.id.clone(), d.opts.len()))?;
        let r = self.set.geo.borrow().dd.get(&id).copied()?;
        let vp = window.viewport_size();
        let (vw, vh) = (f32::from(vp.width), f32::from(vp.height));
        let (rt, rb, rr, rw) = (f32::from(r.top()), f32::from(r.bottom()), f32::from(r.right()), f32::from(r.size.width));
        if rb < 0. || rt > vh {
            self.set.dd = None;
            return None;
        }
        let t = ui::theme(cx);
        let light = t.is_light();
        let (gap, margin) = (6., 8.);
        let want = (n as f32 * 36. + 14.).min(280.);
        let below = vh - rb - gap - margin;
        let above = rt - gap - margin;
        let up = below < want.min(160.) && above > below;
        let max_h = (if up { above } else { below }).min(280.).max(96.);
        let top = if up { rt - gap - want.min(max_h) } else { rb + gap };
        let right = (vw - rr).max(margin);
        let d = self.set.dd.as_ref()?;
        let k = (d.opened.elapsed().as_secs_f32() * 1000. / 140.).min(1.);
        if k < 1. {
            window.request_animation_frame();
        }
        let e = crate::np::ease(k);
        let dy = if up { 6. * (1. - e) } else { -6. * (1. - e) };
        let mut list = div()
            .id("dd-menu")
            .track_scroll(&d.scroll)
            .overflow_y_scroll()
            .max_h(px(max_h))
            .p(px(6.))
            .flex()
            .flex_col();
        for (i, (v, l)) in d.opts.iter().enumerate() {
            let sel = *v == d.value;
            let act = i == d.active;
            let v = v.clone();
            let h = t.bg_hover;
            list = list.child(
                div()
                    .id(("dd-opt", i))
                    .flex_none()
                    .flex()
                    .items_center()
                    .min_h(px(36.))
                    .px(px(10.))
                    .rounded(px(7.))
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .font_weight(fw(500.))
                    .whitespace_nowrap()
                    .text_color(if sel { t.accent } else { t.text })
                    .when(act, |d| d.bg(h))
                    .cursor_pointer()
                    .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                        if *on {
                            if let Some(d) = this.set.dd.as_mut() {
                                if d.active != i {
                                    d.active = i;
                                    cx.notify();
                                }
                            }
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let f = this.set.dd.take().map(|d| d.on_pick);
                        if let Some(f) = f {
                            f(this, v.clone(), cx);
                        }
                        cx.notify();
                    }))
                    .child(l.clone()),
            );
        }
        let menu = div()
            .id("dd-float")
            .occlude()
            .absolute()
            .top(px(top + dy))
            .right(px(right))
            .min_w(px(rw))
            .max_w(px((vw - 16.).min(360.)))
            .opacity(e)
            .rounded(px(10.))
            .border_1()
            .border_color(t.line_2)
            .bg(if light { gpui::white() } else { hex(0x1c1b19) })
            .shadow(vec![ui::shadow(0., 12., 32., crate::theme::black_a(t.shadow_a))])
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(list);
        let ent = cx.entity().downgrade();
        let catcher = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let ent = ent.clone();
                window.on_mouse_event(move |e: &MouseDownEvent, ph, _, cx| {
                    if ph != gpui::DispatchPhase::Capture {
                        return;
                    }
                    if let Some(s) = ent.upgrade() {
                        s.update(cx, |s, cx| {
                            let inside_btn = r.contains(&e.position);
                            if !inside_btn && s.set.dd.is_some() {
                                // Clicks inside the menu stop at the menu itself;
                                // its own handler runs before this closes it.
                                let menu_hit = s.set.geo.borrow().picker.is_some_and(|_| false);
                                if !menu_hit {
                                    s.set_dd_maybe_close(e.position, cx);
                                }
                            }
                        });
                    }
                });
            },
        )
        .absolute()
        .size_0();
        let geo = self.set.geo.clone();
        let menu = menu
            .child(canvas(move |b, _, _| geo.borrow_mut().picker = Some(b), |_, _, _, _| {}).absolute().inset_0())
            .child(ui::overlay_mark("settings-dropdown"));
        Some(deferred(div().absolute().inset_0().child(catcher).child(menu)).with_priority(20).into_any_element())
    }

    fn set_dd_maybe_close(&mut self, pos: gpui::Point<Pixels>, cx: &mut Context<Self>) {
        let inside = self.set.geo.borrow().picker.is_some_and(|b| b.contains(&pos));
        if !inside {
            self.set.dd = None;
            cx.notify();
        }
    }

    fn btn(&self, id: impl Into<gpui::ElementId>, label: impl Into<SharedString>, sm: bool, t: &Theme) -> gpui::Stateful<Div> {
        ui::text_btn(id, label, BtnStyle::Ghost, sm, t)
    }

    /// `.accent-pick` swatches: auto, the palette, custom.
    fn swatches(&mut self, which: u8, cur: Option<String>, palette: &[&'static str], tiny: bool, t: &Theme, cx: &mut Context<Self>) -> Div {
        let mut row = div().flex().flex_wrap().items_center().gap(px(8.)).max_w(px(330.));
        row = if tiny { row.justify_start() } else { row.justify_end() };
        let ring = |on: bool, id: SharedString, t: &Theme| {
            div()
                .id(id)
                .relative()
                .flex_none()
                .size(px(22.))
                .rounded_full()
                .overflow_hidden()
                .cursor_pointer()
                .border_2()
                .border_color(if on { t.text } else { gpui::transparent_black() })
        };
        let inset = |t: &Theme| div().absolute().inset_0().rounded_full().border_1().border_color(t.line_2);
        let set_c = move |this: &mut Tarn, c: Option<String>, cx: &mut Context<Tarn>| {
            this.set_s(cx, |s| if which == 1 { s.accent_color = c } else { s.lyrics_color = c });
        };
        let stops = [hex(0xe0a45a), hex(0xe45c9a), hex(0x5b8def), hex(0x4cbf7a), hex(0xe0a45a)];
        let auto = ring(cur.is_none(), SharedString::from(format!("sw{which}-auto")), t)
            .child(canvas(|_, _, _| {}, move |b, _, w, _| crate::llook::paint_conic(w, b, &stops, 0.)).absolute().inset_0())
            .child(inset(t))
            .tooltip(ui::tooltip(tr("From cover art")))
            .on_click(cx.listener(move |this, _, _, cx| set_c(this, None, cx)));
        row = row.child(auto);
        for c in palette {
            let c: &'static str = c;
            let rgb = crate::theme::parse_hex(c).unwrap_or([0, 0, 0]);
            row = row.child(
                ring(cur.as_deref() == Some(c), SharedString::from(format!("sw{which}-{c}")), t)
                    .bg(rgba8(rgb[0], rgb[1], rgb[2], 1.))
                    .child(inset(t))
                    .tooltip(ui::tooltip(c))
                    .on_click(cx.listener(move |this, _, _, cx| set_c(this, Some(c.to_string()), cx))),
            );
        }
        let custom = cur.as_deref().filter(|c| !palette.contains(c)).and_then(crate::theme::parse_hex);
        let geo = self.set.geo.clone();
        let mut sw = ring(custom.is_some(), SharedString::from(format!("sw{which}-custom")), t)
            .bg(t.bg_active)
            .child(canvas(move |b, _, _| geo.borrow_mut().swatch.insert(which, b), |_, _, _, _| {}).absolute().inset_0())
            .child(inset(t))
            .tooltip(ui::tooltip(tr("Custom colour")))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.set.picker == Some(which) {
                    this.set.picker = None;
                    this.np.ll_pick = None;
                } else {
                    let fallback = if which == 1 { [0xe0, 0xa4, 0x5a] } else { [0xff, 0x4f, 0xa3] };
                    let cur = if which == 1 { this.settings.accent_color.clone() } else { this.settings.lyrics_color.clone() };
                    let c = cur.as_deref().and_then(crate::theme::parse_hex).unwrap_or(fallback);
                    let (h, s, v) = crate::llook::rgb_hsv(c);
                    this.set.picker = Some(which);
                    this.np.ll_pick = Some(crate::llook::Pick { h, s, v, drag: 0, which: if which == 1 { 1 } else { 0 } });
                }
                cx.notify();
            }));
        if let Some(c) = custom {
            sw = sw.bg(rgba8(c[0], c[1], c[2], 1.));
        } else {
            sw = sw.child(div().absolute().inset_0().flex().items_center().justify_center().text_size(px(14.)).line_height(px(14.)).text_color(t.text_2).child("+"));
        }
        row.child(sw)
    }

    /// The colour picker standing in for `<input type=color>`, under its swatch.
    pub fn render_set_picker(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.view != View::Settings || self.np_layer {
            return None;
        }
        let which = self.set.picker?;
        let p = self.np.ll_pick?;
        let r = self.set.geo.borrow().swatch.get(&which).copied()?;
        let t = ui::theme(cx);
        let mono = self.set.mono.clone();
        let body = self.ll_picker(p, mono, &t, cx);
        let w = 240.;
        let left = (f32::from(r.right()) - w).max(8.);
        let top = f32::from(r.bottom()) + 8.;
        let ent = cx.entity().downgrade();
        let geo = self.set.geo.clone();
        let catcher = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let ent = ent.clone();
                let geo = geo.clone();
                window.on_mouse_event(move |e: &MouseDownEvent, ph, _, cx| {
                    if ph != gpui::DispatchPhase::Capture {
                        return;
                    }
                    let g = geo.borrow();
                    let inside = g.picker.is_some_and(|b| b.contains(&e.position)) || g.swatch.get(&which).is_some_and(|b| b.contains(&e.position));
                    drop(g);
                    if !inside {
                        if let Some(s) = ent.upgrade() {
                            s.update(cx, |s, cx| {
                                s.set.picker = None;
                                s.np.ll_pick = None;
                                cx.notify();
                            });
                        }
                    }
                });
            },
        )
        .absolute()
        .size_0();
        let geo2 = self.set.geo.clone();
        let boxed = div()
            .id("set-picker")
            .occlude()
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(w))
            .rounded(px(14.))
            .bg(t.bg_elev)
            .border_1()
            .border_color(t.line_2)
            .shadow(vec![ui::shadow(0., 12., 32., crate::theme::black_a(t.shadow_a))])
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(canvas(move |b, _, _| geo2.borrow_mut().picker = Some(b), |_, _, _, _| {}).absolute().inset_0())
            .child(ui::overlay_mark("settings-picker"))
            .child(div().mt(px(-10.)).child(body));
        Some(deferred(div().absolute().inset_0().child(catcher).child(boxed)).with_priority(20).into_any_element())
    }

    // ---- the page ----------------------------------------------------------------------

    pub fn render_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if !self.set.active {
            self.set_enter(cx);
        }
        self.set_scroll_tick(window);
        let t = ui::theme(cx);
        let vb = self.main_scroll.bounds();
        let cw = (f32::from(vb.size.width) - 64.).max(320.);
        let narrow = cw <= 820.;
        let tiny = cw <= 600.;
        // "noutati" finds "Noutăți" too.
        let q = crate::filter::norm(&self.set.query);

        // ---- .set-head
        let tx_hover = t.text;
        let clear = (!self.set.query.is_empty()).then(|| {
            div()
                .id("set-clear")
                .px(px(4.))
                .text_size(px(20.))
                .line_height(px(20.))
                .text_color(t.text_3)
                .cursor_pointer()
                .hover(move |s| s.text_color(tx_hover))
                .child("×")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set.q.update(cx, |i, cx| i.set_value("", cx));
                    this.set.query.clear();
                    cx.notify();
                }))
        });
        let focused = self.set.q.read(cx).is_focused(window);
        self.set.mono = crate::np::ly_family("mono", window);
        self.set.scr_focus = [
            self.set.scr.api.read(cx).is_focused(window),
            self.set.scr.secret.read(cx).is_focused(window),
            self.set.scr.user.read(cx).is_focused(window),
            self.set.scr.pass.read(cx).is_focused(window),
            self.set.scr.token.read(cx).is_focused(window),
        ];
        let (txt, ph) = (t.text, t.text_3);
        self.set.q.update(cx, |i, _| {
            i.color = txt;
            i.cursor_color = txt;
            i.placeholder_color = ph;
            i.font_size = 15.;
            i.line_height = 20.;
        });
        let qin = self.set.q.clone();
        let search = div()
            .id("set-search")
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(44.))
            .px(px(14.))
            .mb(px(4.))
            .rounded(px(12.))
            .bg(t.bg_elev)
            .border_1()
            .border_color(if focused { t.accent } else { t.line_2 })
            .text_color(if focused { t.text_2 } else { t.text_3 })
            .cursor_text()
            .on_click(move |_, window, cx| qin.update(cx, |i, cx| i.focus(window, cx)))
            .child(icon("Search01Icon", 18.))
            .child(div().flex_1().min_w_0().child(self.set.q.clone()))
            .children(clear);
        let mut head = div().min_w_0().child(self.page_title(tr("Settings"), cx)).child(search);

        // ---- sections
        let secs: Vec<(&'static str, String, String, Vec<It>)> = vec![
            ("general", tr("General"), tr("Language, region and sound quality"), self.sec_general(narrow, tiny, cw, &t, cx)),
            ("playback", tr("Playback"), tr("What happens when songs start and end"), self.sec_playback(&t, cx)),
            ("transitions", tr("Transitions"), tr("Crossfade, tempo matching and Auto-DJ"), self.sec_transitions(tiny, cw, &t, cx)),
            ("sound", tr("Sound"), tr("Loudness and equalizer"), self.sec_sound(tiny, cw, &t, cx)),
            ("extras", tr("Extras"), tr("Not for everyone. What is off disappears from the menus"), self.sec_extras(tiny, &t, cx)),
            ("lyrics", tr("Lyrics & visuals"), tr("Synced lyrics and the fullscreen player"), self.sec_lyrics(tiny, cw, &t, cx)),
            ("storage", tr("Offline & storage"), tr("Downloads and cache on this device"), self.sec_storage(tiny, &t, cx)),
            ("data", tr("Data & stats"), tr("What Tarn has downloaded and how much you've listened"), self.sec_data(tiny, &t, cx)),
            ("spotify", "Spotify".into(), tr("Play your Spotify library in Tarn (Premium)"), self.sec_spotify(tiny, &t, cx)),
            ("connect", tr("Connections & privacy"), tr("Discord, scrobbling and your history"), self.sec_connect(&t, cx)),
            ("system", tr("Shortcuts & system"), tr("Keyboard and tray"), self.sec_system(&t, cx)),
            ("about", tr("About"), tr("Updates, diagnostics and account"), self.sec_about(&t, cx)),
        ];
        let mut body = div().flex().flex_col().min_w_0();
        let mut any = false;
        for (id, title, sub, items) in secs {
            let title_hit = !q.is_empty() && crate::filter::norm(&format!("{title} {sub}")).contains(&q);
            let last_row = items.last().is_some_and(|i| i.row);
            let n = items.len();
            let mut card = div().flex().flex_col().bg(t.glass_surface(t.bg_elev, false)).border_1().border_color(t.line_2).rounded(px(16.)).px(px(18.)).py(px(4.)).overflow_hidden();
            let mut shown = 0;
            for (k, it) in items.into_iter().enumerate() {
                let hit = q.is_empty() || title_hit || crate::filter::norm(&it.text).contains(&q);
                if !hit {
                    continue;
                }
                shown += 1;
                let el = if it.row && !(k == n - 1 && last_row) { it.el.border_b_1().border_color(t.line) } else { it.el };
                card = card.child(el);
            }
            if shown == 0 {
                continue;
            }
            any = true;
            let geo = self.set.geo.clone();
            let sec = div()
                .relative()
                .mb(px(36.))
                .child({
                    let sh = self.main_scroll.clone();
                    canvas(
                        move |b, _, _| {
                            let mut g = geo.borrow_mut();
                            g.at = f32::from(sh.offset().y);
                            g.secs.insert(id, b)
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0()
                })
                .child(
                    div()
                        .px(px(4.))
                        .pb(px(12.))
                        .child(ui::spaced(title, 18., 24., 650., t.text, -0.01, cx))
                        .child(ui::txt(13., 18., 400., t.text_2).mt(px(4.)).child(sub)),
                )
                .child(card);
            body = body.child(sec);
        }
        if !q.is_empty() && !any {
            head = head.child(
                div().px(px(4.)).py(px(24.)).text_size(px(14.)).line_height(px(20.)).text_color(t.text_3).child(trf("No settings match “{q}”.", &[("q", &self.set.query)])),
            );
        }

        // ---- .set-nav (sticky)
        let nav_on = q.is_empty();
        let sticky_top = if narrow { 0. } else { 8. };
        let (slot, drift) = {
            let g = self.set.geo.borrow();
            (g.nav_slot, g.drift(&self.main_scroll))
        };
        let shift = slot
            .map(|b| (f32::from(vb.top()) + sticky_top - f32::from(b.top()) - drift).max(0.))
            .unwrap_or(0.);
        let mut nav = div().flex();
        nav = if narrow { nav.flex_row().gap(px(8.)).pt(px(10.)).pb(px(12.)) } else { nav.flex_col().gap(px(2.)).pt(px(4.)).pb(px(8.)) };
        for (sid, sl) in SET_SECS {
            let on = self.set.sec == sid;
            let acc_bg = mix(t.accent, if narrow { t.bg_elev } else { gpui::transparent_black() }, 0.18);
            let (hv, tx) = (t.bg_hover, t.text);
            let mut chip = div()
                .id(SharedString::from(format!("chip-{sid}")))
                .flex()
                .flex_none()
                .items_center()
                .min_h(px(36.))
                .rounded(px(if narrow { 999. } else { 10. }))
                .text_size(px(13.))
                .font_weight(fw(550.))
                .whitespace_nowrap()
                .cursor_pointer()
                .text_color(if on { t.text } else { t.text_2 })
                .child(tr(sl))
                .on_click(cx.listener(move |this, _, _, cx| this.jump_set_sec(sid, cx)));
            if narrow {
                chip = chip.px(px(14.)).border_1().border_color(if on { mix(t.accent, t.line, 0.45) } else { t.line }).bg(if on { acc_bg } else { t.bg_elev });
            } else {
                chip = chip.w_full().px(px(12.)).when(on, |d| d.bg(acc_bg));
            }
            if !on {
                chip = chip.hover(move |s| s.bg(hv).text_color(tx));
            }
            nav = nav.child(chip);
        }
        let geo = self.set.geo.clone();
        let sh = self.main_scroll.clone();
        let slot_probe = canvas(
            move |b, _, _| {
                let mut g = geo.borrow_mut();
                g.at = f32::from(sh.offset().y);
                g.nav_slot = Some(b)
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();

        let grid = if narrow {
            let mut wrap = div().relative().mt(px(12.)).flex().flex_col();
            if nav_on {
                let bg = t.bg;
                let glass = t.glass > 0;
                wrap = wrap
                    .child(div().relative().h(px(58.)).mb(px(25.)).child(slot_probe))
                    .child(body)
                    .child(
                        div()
                            .absolute()
                            .top(px(shift))
                            .left_0()
                            .right_0()
                            .when(!glass, |d| {
                                d.bg(bg).shadow(vec![gpui::BoxShadow { color: bg, offset: gpui::point(px(0.), px(12.)), blur_radius: px(16.), spread_radius: px(-12.), inset: false }])
                            })
                            .child(div().id("set-nav-x").overflow_x_scroll().child(nav)),
                    );
            } else {
                wrap = wrap.child(body);
            }
            wrap
        } else {
            let mut wrap = div().relative().mt(px(12.)).child(div().ml(px(252.)).child(body));
            if nav_on {
                wrap = wrap.child(div().absolute().top_0().left_0().w(px(220.)).h(px(1.)).child(slot_probe)).child(
                    div().absolute().top(px(shift)).left_0().w(px(220.)).child(nav),
                );
            }
            wrap
        };
        if shift > 0. || self.set.anim.is_some() {
            // keep the sticky nav glued while the page scrolls
        }
        // Sticky nav and scroll-spy follow the scroll position: re-render
        // when the page scrolled since this frame was laid out.
        let sh = self.main_scroll.clone();
        let seen = self.main_scroll.offset().y;
        let watch = canvas(|_, _, _| {}, move |_, _, window, _| {
            if sh.offset().y != seen {
                window.refresh();
            }
        })
        .absolute()
        .size_0();
        div().relative().w_full().pb(px(48.)).child(watch).child(head).child(grid).into_any_element()
    }

    // ---- rows ----------------------------------------------------------------------

    fn row(&self, tiny: bool, label: Div, ctl: impl IntoElement) -> Div {
        let r = div().flex().min_h(px(56.)).py(px(14.)).gap(px(20.));
        let r = if tiny { r.flex_col().items_start().gap(px(10.)) } else { r.flex_row().items_center() };
        r.child(label.flex_1().min_w_0().when(tiny, |d| d.w_full())).child(div().flex_none().when(tiny, |d| d.w_full()).flex().justify_end().child(ctl))
    }

    fn tog(&self, id: &'static str, on: bool, disabled: bool, f: impl Fn(&mut Tarn, bool, &mut Context<Tarn>) + 'static, cx: &mut Context<Self>) -> AnyElement {
        widgets::toggle(id, on, disabled, cx)
            .on_click(cx.listener(move |this, _, _, cx| {
                if !disabled {
                    f(this, !on, cx);
                }
            }))
            .into_any_element()
    }

    /// A row with a toggle: label, optional icon / meta, setter.
    #[allow(clippy::too_many_arguments)]
    fn tog_row(
        &self,
        id: &'static str,
        ico: Option<&'static str>,
        label: String,
        meta: Option<String>,
        on: bool,
        disabled: bool,
        f: impl Fn(&mut Tarn, bool, &mut Context<Tarn>) + 'static,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> It {
        let text = format!("{label} {}", meta.clone().unwrap_or_default());
        let el = self.row(false, lb(t, ico, label, meta), self.tog(id, on, disabled, f, cx));
        It { text, el, row: true }
    }

    fn slider_row(&mut self, tiny: bool, w: f32, id: &'static str, label: String, meta: String, value: f32, t: &Theme, cx: &mut Context<Self>) -> It {
        let s = self.slider_for(id, value, cx);
        let wl: gpui::Length = if tiny { gpui::relative(1.).into() } else { px(w).into() };
        let ctl = div().flex().items_center().w(wl).child(s);
        It { text: format!("{label} {meta}"), el: self.row(tiny, lb(t, None, label, Some(meta)), ctl), row: true }
    }

    fn dd_row(&mut self, tiny: bool, id: &str, ico: Option<&'static str>, label: String, meta: Option<String>, value: &str, opts: Vec<(String, String)>, f: OnPick, t: &Theme, cx: &mut Context<Self>) -> It {
        let cur = opts.iter().find(|(v, _)| v == value).map(|(_, l)| l.clone()).unwrap_or_default();
        let text = format!("{label} {} {cur}", meta.clone().unwrap_or_default());
        let d = self.dd(id, value, opts, tiny, 180., f, t, cx);
        It { text, el: self.row(tiny, lb(t, ico, label, meta), d), row: true }
    }

    fn sec_general(&mut self, _narrow: bool, tiny: bool, cw: f32, t: &Theme, cx: &mut Context<Self>) -> Vec<It> {
        let s = self.settings.clone();
        let mut v = vec![];
        let ui_opts = vec![("system".to_string(), tr("System default")), ("en".into(), "English".into()), ("ro".into(), "Română".into())];
        v.push(self.dd_row(
            tiny,
            "ui_language",
            Some("LanguageCircleIcon"),
            tr("Interface language"),
            Some(tr("Menus and buttons in Tarn (song info stays in the YouTube Music language)")),
            if s.ui_language.is_empty() { "system" } else { &s.ui_language },
            ui_opts,
            Rc::new(|this, v, cx| {
                crate::i18n::set_locale(crate::i18n::resolve(&v));
                this.set_s(cx, |s| s.ui_language = v);
                cx.refresh_windows();
            }),
            t,
            cx,
        ));
        v.push(self.dd_row(
            tiny,
            "language",
            Some("LanguageCircleIcon"),
            tr("Content language"),
            None,
            &s.language,
            LANGS.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(),
            Rc::new(|this, v, cx| this.set_s(cx, |s| s.language = v)),
            t,
            cx,
        ));
        v.push(self.dd_row(
            tiny,
            "region",
            Some("Globe02Icon"),
            tr("Region"),
            None,
            &s.region,
            REGIONS.iter().map(|r| (r.to_string(), r.to_string())).collect(),
            Rc::new(|this, v, cx| {
                this.set_s(cx, |s| s.region = v);
                this.home = None;
                if this.view == View::Home {
                    this.load_home(None, cx);
                }
            }),
            t,
            cx,
        ));
        v.push(self.dd_row(
            tiny,
            "quality",
            Some("MusicNote01Icon"),
            tr("Audio quality"),
            None,
            &s.quality,
            vec![("high".into(), tr("High")), ("medium".into(), tr("Medium")), ("low".into(), tr("Low"))],
            Rc::new(|this, v, cx| this.set_s(cx, |s| s.quality = v)),
            t,
            cx,
        ));
        v.push(self.dd_row(
            tiny,
            "theme",
            Some("PaintBoardIcon"),
            tr("Theme"),
            None,
            if s.theme.is_empty() { "dark" } else { &s.theme },
            vec![("dark".into(), tr("Dark")), ("light".into(), tr("Light")), ("oled".into(), tr("OLED black")), ("system".into(), tr("Match system"))],
            Rc::new(|this, v, cx| this.set_s(cx, |s| s.theme = v)),
            t,
            cx,
        ));
        // Transparency (glass-ctl).
        {
            let w = (0.48 * cw).min(280.);
            let sl = self.slider_for("glass", s.transparency as f32, cx);
            let label = tr("Transparency");
            let meta = tr("Frosted glass strength. 0 = off. Works best on Windows 11");
            let ctl = div()
                .flex()
                .items_center()
                .gap(px(12.))
                .w({
                    let l: gpui::Length = if tiny { gpui::relative(1.).into() } else { px(w).into() };
                    l
                })
                .child(div().flex_1().min_w_0().flex().child(sl))
                .child(div().flex_none().w(px(40.)).flex().justify_end().text_size(px(12.)).text_color(t.text_3).child(format!("{}%", s.transparency)));
            v.push(It { text: format!("{label} {meta} {}%", s.transparency), el: self.row(tiny, lb(t, Some("PaintBoardIcon"), label, Some(meta)), ctl), row: true });
        }
        v.push(self.tog_row(
            "floating",
            Some("PaintBoardIcon"),
            tr("Floating UI"),
            Some(tr("Inset sidebar, player and title bar with rounded corners")),
            s.floating_ui,
            false,
            |this, v, cx| this.set_s(cx, |s| s.floating_ui = v),
            t,
            cx,
        ));
        {
            let label = tr("Accent colour");
            let meta = if s.accent_color.is_some() { tr("Fixed colour") } else { tr("From the cover of the song playing") };
            let sw = self.swatches(1, s.accent_color.clone(), &ACCENTS, tiny, t, cx);
            v.push(It { text: format!("{label} {meta}"), el: self.row(tiny, lb(t, Some("PaintBoardIcon"), label, Some(meta)), sw), row: true });
        }
        v.push(self.tog_row(
            "acct-top",
            Some("UserCircle02Icon"),
            tr("Account in the title bar"),
            Some(tr("Experimental: show your avatar at the top right, like YouTube Music")),
            store::acct_top(),
            false,
            |this, v, cx| {
                store::set_acct_top(v);
                this.acct_menu = None;
                cx.notify();
            },
            t,
            cx,
        ));
        v.push(self.tog_row("notif", Some("Notification01Icon"), tr("Notifications"), None, s.notifications, false, |this, v, cx| this.set_s(cx, |s| s.notifications = v), t, cx));
        v.push(self.tog_row(
            "tell-ready",
            Some("CheckmarkCircle02Icon"),
            tr("When something is ready"),
            Some(tr("A notification for mashups, videos, exports and lyrics that are done while you're in another window")),
            s.tell_ready,
            false,
            |this, v, cx| this.set_s(cx, |s| s.tell_ready = v),
            t,
            cx,
        ));
        v
    }

    fn sec_playback(&mut self, t: &Theme, cx: &mut Context<Self>) -> Vec<It> {
        let s = self.settings.clone();
        vec![
            self.tog_row("autoplay", Some("Radio02Icon"), tr("Autoplay"), Some(tr("Continue with similar music when the queue ends")), s.autoplay, false, |this, v, cx| this.set_s(cx, |s| s.autoplay = v), t, cx),
            self.tog_row(
                "sponsorblock",
                Some("Forward01Icon"),
                tr("Skip non-music sections"),
                Some(tr("Jump over skits, talking and credits using SponsorBlock community data")),
                s.sponsorblock,
                false,
                |this, v, cx| this.set_s(cx, |s| s.sponsorblock = v),
                t,
                cx,
            ),
            self.tog_row("resume", Some("PlayIcon"), tr("Resume on start"), Some(tr("Start playing the last session when Tarn opens")), s.resume_on_start, false, |this, v, cx| this.set_s(cx, |s| s.resume_on_start = v), t, cx),
            self.tog_row(
                "wave",
                Some("AudioWave01Icon"),
                tr("Waveform seek bar"),
                Some(tr("Show the shape of the song in the seek bar (analysed once on this device)")),
                s.seek_waveform,
                false,
                |this, v, cx| {
                    this.set_s(cx, |s| s.seek_waveform = v);
                    this.refresh_wave(cx);
                },
                t,
                cx,
            ),
        ]
    }

    fn sec_transitions(&mut self, tiny: bool, cw: f32, t: &Theme, cx: &mut Context<Self>) -> Vec<It> {
        let s = self.settings.clone();
        let w = (0.42 * cw).min(200.);
        let mut v = vec![];
        v.push(self.tog_row(
            "automix",
            Some("AutoMixIcon"),
            tr("AutoMix"),
            Some(tr("Blends songs like a DJ: picks the moment (outro, bar lines) and length for every song, matches tempo without changing the key, lines up the beats and swaps the bass. Overrides the crossfade settings below while on")),
            s.automix,
            false,
            |this, v, cx| this.set_s(cx, |s| s.automix = v),
            t,
            cx,
        ));
        if s.automix {
            let meta = if s.automix_mode == "dj" {
                tr("Like a club DJ: picks a move for every song. Builds up and drops straight into the next song's hook, blends on the beat with a bass swap, or echoes out right on the phrase")
            } else {
                tr("Smooth blends timed to every song")
            };
            v.push(self.dd_row(
                tiny,
                "automix_mode",
                None,
                tr("AutoMix style"),
                Some(meta),
                &s.automix_mode,
                vec![("normal".into(), tr("Normal")), ("dj".into(), tr("DJ"))],
                Rc::new(|this, v, cx| this.set_s(cx, |s| s.automix_mode = v)),
                t,
                cx,
            ));
        }
        v.push(self.tog_row("crossfade", Some("MusicNote01Icon"), tr("Crossfade"), None, s.crossfade, false, |this, v, cx| this.set_s(cx, |s| s.crossfade = v), t, cx));
        if s.crossfade {
            v.push(self.slider_row(tiny, w, "xf_secs", tr("Crossfade duration"), format!("{:.1}s", s.crossfade_seconds), s.crossfade_seconds as f32, t, cx));
            let curves: Vec<(String, String)> = XF_CURVES.iter().map(|(a, b)| (a.to_string(), tr(b))).collect();
            v.push(self.dd_row(tiny, "xf_curve_out", None, tr("Fade-out curve"), Some(tr("How the ending track fades away")), &s.crossfade_curve_out, curves.clone(), Rc::new(|this, v, cx| this.set_s(cx, |s| s.crossfade_curve_out = v)), t, cx));
            v.push(self.dd_row(tiny, "xf_curve_in", None, tr("Fade-in curve"), Some(tr("How the next track comes in")), &s.crossfade_curve_in, curves, Rc::new(|this, v, cx| this.set_s(cx, |s| s.crossfade_curve_in = v)), t, cx));
            v.push(self.slider_row(tiny, w, "xf_out", tr("Fade-out length"), format!("{}% of the crossfade, at the end", s.crossfade_out_len.round()), (s.crossfade_out_len - 10.) as f32, t, cx));
            v.push(self.slider_row(tiny, w, "xf_in", tr("Fade-in length"), format!("{}% of the crossfade, from the start", s.crossfade_in_len.round()), (s.crossfade_in_len - 10.) as f32, t, cx));
            v.push(self.dd_row(
                tiny,
                "xf_filter",
                None,
                tr("Filter sweep"),
                Some(tr("DJ-style EQ movement during the blend")),
                &s.crossfade_filter,
                vec![("off".into(), tr("Off")), ("lowpass".into(), tr("Low-pass out")), ("highpass".into(), tr("High-pass in")), ("sweep".into(), tr("Bass swap (both)"))],
                Rc::new(|this, v, cx| this.set_s(cx, |s| s.crossfade_filter = v)),
                t,
                cx,
            ));
            v.push(self.tog_row("xf_smart", None, tr("Smart start"), Some(tr("Skip silence at the end and start of tracks")), s.crossfade_smart, false, |this, v, cx| this.set_s(cx, |s| s.crossfade_smart = v), t, cx));
            v.push(self.tog_row("xf_manual", None, tr("Also on skip"), Some(tr("Same fade when you skip or pick another song")), s.crossfade_manual, !s.crossfade, |this, v, cx| this.set_s(cx, |s| s.crossfade_manual = v), t, cx));
            v.push(self.tog_row("album_cont", None, tr("Album continuity"), Some(tr("No crossfade between tracks on the same album")), s.album_continuity, false, |this, v, cx| this.set_s(cx, |s| s.album_continuity = v), t, cx));
            v.push(self.tog_row("bpm", None, tr("BPM matching"), Some(tr("Detect tempo and match the next track to the current one")), s.bpm_match, false, |this, v, cx| this.set_s(cx, |s| s.bpm_match = v), t, cx));
            if s.bpm_match {
                v.push(self.slider_row(tiny, w, "bpm_max", tr("Max tempo change"), format!("±{:.1}%. Larger gaps blend without matching", s.bpm_max_change), s.bpm_max_change as f32, t, cx));
                v.push(self.tog_row("bpm_align", None, tr("Beat-aligned start"), Some(tr("Start the blend on a beat so kicks line up")), s.bpm_beat_align, false, |this, v, cx| this.set_s(cx, |s| s.bpm_beat_align = v), t, cx));
                v.push(self.tog_row("bpm_key", None, tr("Keep pitch"), Some(tr("Time-stretch instead of speeding up, so vocals don't change key")), s.bpm_keylock, false, |this, v, cx| this.set_s(cx, |s| s.bpm_keylock = v), t, cx));
                let meta = trf("Glide back to the track's own tempo over {s}s", &[("s", &format!("{:.0}", s.bpm_return_seconds))]);
                v.push(self.slider_row(tiny, w, "bpm_ret", tr("Tempo return"), meta, s.bpm_return_seconds as f32, t, cx));
            }
            let label = tr("Crossfade defaults");
            let meta = tr("Restore every crossfade option above");
            let b = self.btn("xf-reset", tr("Reset"), false, t).on_click(cx.listener(|this, _, _, cx| this.reset_crossfade(cx)));
            v.push(It { text: format!("{label} {meta} {}", tr("Reset")), el: self.row(tiny, lb(t, None, label, Some(meta)), b), row: true });
        }
        let meta = if self.player.shuffle {
            tr("Reorder upcoming songs by tempo so transitions flow (paused while shuffle is on). Works best with BPM matching")
        } else {
            tr("Reorder upcoming songs by tempo so transitions flow. Works best with BPM matching")
        };
        v.push(self.tog_row(
            "auto_dj",
            None,
            tr("Auto-DJ"),
            Some(meta),
            s.auto_dj,
            false,
            |this, v, cx| {
                this.set_s(cx, |s| s.auto_dj = v);
                this.after(300, cx, |this, cx| this.refresh_analysis(cx));
            },
            t,
            cx,
        ));
        if s.auto_dj {
            v.push(self.tog_row(
                "harmonic",
                None,
                "Harmonic mixing".into(),
                Some("Also detect each song's key and prefer ones that blend in key (Camelot wheel)".into()),
                s.harmonic_mix,
                false,
                |this, v, cx| this.set_s(cx, |s| s.harmonic_mix = v),
                t,
                cx,
            ));
        }
        if s.normalize || s.bpm_match || s.auto_dj {
            let n = self.set.analysis;
            let meta = if n == 1 { tr("Loudness and tempo saved for 1 track") } else { trf("Loudness and tempo saved for {n} tracks", &[("n", &n.to_string())]) };
            let label = tr("Track analysis");
            let b = self.btn("analysis-clear", tr("Clear"), false, t).on_click(cx.listener(move |this, _, _, cx| {
                if n > 0 {
                    this.call::<serde_json::Value>("clear_analysis", json!({}), cx, |this, _, cx| this.refresh_analysis(cx));
                }
            }));
            v.push(It { text: format!("{label} {meta} {}", tr("Clear")), el: self.row(tiny, lb(t, None, label, Some(meta)), b), row: true });
        }
        v
    }

    fn sec_sound(&mut self, tiny: bool, cw: f32, t: &Theme, cx: &mut Context<Self>) -> Vec<It> {
        let s = self.settings.clone();
        let w = (0.42 * cw).min(200.);
        let mut v = vec![];
        {
            let o = self.set.outputs.clone();
            let meta = if let Some(c) = &o.current {
                format!("Playing through {c}")
            } else if let Some(d) = &o.default {
                format!("Following system default · {d}")
            } else {
                "Following system default".into()
            };
            let mut opts = vec![(String::new(), "System default".to_string())];
            let mut seen: Vec<String> = vec![];
            for d in o.devices.iter().cloned().chain(s.output_device.clone()) {
                if !seen.contains(&d) {
                    seen.push(d.clone());
                    let l = if o.devices.contains(&d) { d.clone() } else { format!("{d} (not connected)") };
                    opts.push((d, l));
                }
            }
            v.push(self.dd_row(
                tiny,
                "output",
                None,
                "Output device".into(),
                Some(meta),
                s.output_device.as_deref().unwrap_or(""),
                opts,
                Rc::new(|this, v, cx| {
                    this.set_s(cx, |s| s.output_device = if v.is_empty() { None } else { Some(v) });
                    this.after(600, cx, |this, cx| this.refresh_outputs(cx));
                }),
                t,
                cx,
            ));
            let label = tr("TVs and speakers on this Wi-Fi");
            let meta = tr("Chromecast and DLNA. Everything Tarn plays is sent there, a few seconds behind");
            let b = self.btn("tv-pick", if self.tv_on() { self.tv.now.name.clone().unwrap_or_default() } else { tr("Choose") }, false, t).on_click(cx.listener(|this, e: &gpui::ClickEvent, _, cx| {
                let p = e.position();
                this.open_tv(f32::from(p.x) + 40., f32::from(p.y) + 300., cx)
            }));
            v.push(It { text: format!("{label} {meta} chromecast dlna cast tv"), el: self.row(tiny, lb(t, None, label, Some(meta)), b), row: true });
            v.push(self.tog_row(
                "out_auto",
                None,
                "Switch automatically".into(),
                Some("Move to headphones or Bluetooth when they connect, and back when they come back".into()),
                s.output_auto_switch,
                false,
                |this, v, cx| this.set_s(cx, |s| s.output_auto_switch = v),
                t,
                cx,
            ));
        }
        v.push(self.tog_row(
            "normalize",
            None,
            tr("Volume normalization"),
            Some(tr("Measure each track and play them all at about the same loudness")),
            s.normalize,
            false,
            |this, v, cx| {
                this.set_s(cx, |s| s.normalize = v);
                this.after(300, cx, |this, cx| this.refresh_analysis(cx));
            },
            t,
            cx,
        ));
        if s.normalize {
            v.push(self.slider_row(tiny, w, "norm", tr("Target loudness"), format!("{} LUFS. Lower is quieter with more headroom", s.normalize_target), s.normalize_target + 23., t, cx));
        }
        let fx = fx_preset(&s);
        v.push(self.dd_row(
            tiny,
            "fx",
            None,
            "Speed & effects".into(),
            Some("Nightcore, slowed + reverb, or your own mix".into()),
            fx,
            vec![("normal".into(), "Normal".into()), ("nightcore".into(), "Nightcore".into()), ("slowed".into(), "Slowed + reverb".into()), ("custom".into(), "Custom".into())],
            Rc::new(|this, v, cx| this.apply_fx_preset(&v, cx)),
            t,
            cx,
        ));
        if fx != "normal" {
            v.push(self.slider_row(tiny, w, "speed", "Speed".into(), fmt_speed(s.speed), ((s.speed - 0.5) * 100.).round() as f32, t, cx));
            v.push(self.tog_row(
                "keep_pitch",
                None,
                "Keep pitch".into(),
                Some("Off: pitch follows the speed, like a record (nightcore / slowed)".into()),
                s.speed_keep_pitch,
                false,
                |this, v, cx| this.set_s(cx, |s| s.speed_keep_pitch = v),
                t,
                cx,
            ));
            v.push(self.slider_row(tiny, w, "reverb", "Reverb".into(), format!("{}%", (s.reverb * 100.).round()), (s.reverb * 100.).round() as f32, t, cx));
        }
        v.push(self.tog_row(
            "karaoke",
            None,
            tr("Karaoke"),
            Some(tr("Adds a microphone button to the player: takes the voice out so you can sing, and can score you")),
            s.karaoke_show,
            false,
            |this, v, cx| this.set_karaoke_show(v, cx),
            t,
            cx,
        ));
        if self.voices.have_model {
            let label = tr("Karaoke model and voices");
            let meta = format!("{} MB", tarn_lib::separate::disk() / 1_000_000);
            let b = self.btn("vox-del", tr("Delete"), true, t).on_click(cx.listener(|this, _, _, cx| {
                this.set_s(cx, |s| s.karaoke_ai = false);
                this.call::<()>("voices_delete", json!({}), cx, |this, _, cx| this.voices_refresh(cx));
            }));
            v.push(It { text: format!("{label} {meta} {}", tr("Delete")), el: self.row(tiny, lb(t, None, label, Some(meta)), b), row: true });
        }
        // ---- equalizer
        {
            let label = tr("Equalizer");
            let meta = tr("Five bands, −12 to +12 dB");
            let head = div()
                .flex()
                .items_center()
                .gap(px(20.))
                .child(lb(t, Some("SlidersHorizontalIcon"), label.clone(), Some(meta.clone())).flex_1().min_w_0())
                .child(self.tog("eq", s.eq_enabled, false, |this, v, cx| this.set_s(cx, |s| s.eq_enabled = v), cx));
            let cur = EQ_PRESETS.iter().find(|p| bands_match(&s.eq_bands, &p.2)).map(|p| p.0);
            let mut presets = div().flex().flex_wrap().gap(px(8.));
            for (pid, pl, bands) in EQ_PRESETS {
                let on = cur == Some(pid);
                let (ba, tx) = (t.bg_active, t.text);
                let mut b = div()
                    .id(SharedString::from(format!("eqp-{pid}")))
                    .flex()
                    .flex_none()
                    .items_center()
                    .min_h(px(32.))
                    .px(px(12.))
                    .rounded(px(10.))
                    .text_size(px(13.))
                    .line_height(px(18.))
                    .font_weight(fw(550.))
                    .whitespace_nowrap()
                    .border_1()
                    .cursor_pointer()
                    .child(pl)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_s(cx, |s| {
                            s.eq_bands = bands;
                            s.eq_enabled = true;
                        })
                    }));
                b = if on {
                    b.bg(t.accent).text_color(t.accent_fg).border_color(gpui::transparent_black())
                } else {
                    b.bg(t.bg_elev).text_color(t.text_2).border_color(t.line).hover(move |s| s.bg(ba).text_color(tx))
                };
                presets = presets.child(b);
            }
            let mut bands = div().flex().gap(px(16.)).w_full().opacity(if s.eq_enabled { 1. } else { 0.45 });
            for i in 0..5 {
                let g = s.eq_bands[i];
                let id: &'static str = ["eq0", "eq1", "eq2", "eq3", "eq4"][i];
                let sl = self.slider_for(id, g + 12., cx);
                bands = bands.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(ui::txt(12., 16., 550., t.text_3).child(format!("{}{:.1}", if g > 0. { "+" } else { "" }, g)))
                        .child(div().w_full().flex().child(sl))
                        .child(ui::txt(12., 16., 550., t.text_2).child(EQ_LABELS[i])),
                );
            }
            let el = div().flex().flex_col().gap(px(14.)).pt(px(16.)).pb(px(18.)).child(head).child(presets).child(bands);
            let names: Vec<&str> = EQ_PRESETS.iter().map(|p| p.1).collect();
            v.push(It { text: format!("{label} {meta} {} {}", names.join(" "), EQ_LABELS.join(" ")), el, row: true });
        }
        let status = self.haptics_status(cx);
        let meta = match status {
            HapticsStatus::Off => tr("Vibrates a toy connected in Intiface Central to the bass. Off each time Tarn starts"),
            HapticsStatus::Connecting => tr("Connecting to Intiface Central…"),
            HapticsStatus::Ready(0) => tr("Connected. No vibrating device yet, pair one in Intiface Central"),
            HapticsStatus::Ready(n) => trf("Connected. Vibrating devices: {n}", &[("n", &n.to_string())]),
            HapticsStatus::Failed(_) => tr("Couldn't reach Intiface Central. Open it and start its server"),
        };
        let on = matches!(status, HapticsStatus::Connecting | HapticsStatus::Ready(_));
        v.push(self.tog_row("haptics", None, tr("Bass haptics"), Some(meta), on, false, |this, on, cx| this.set_haptics(on, cx), t, cx));
        let opts = [25u32, 50, 75, 100].map(|p| (p.to_string(), format!("{p}%"))).to_vec();
        v.push(self.dd_row(
            tiny,
            "haptics_max",
            None,
            tr("Haptics strength limit"),
            None,
            &haptics_max().to_string(),
            opts,
            Rc::new(|this, v, cx| this.set_haptics_max(v.parse().unwrap_or(HAPTICS_MAX), cx)),
            t,
            cx,
        ));
        v
    }

    fn sec_lyrics(&mut self, tiny: bool, cw: f32, t: &Theme, cx: &mut Context<Self>) -> Vec<It> {
        let s = self.settings.clone();
        let w = (0.42 * cw).min(200.);
        let mut v = vec![
            self.tog_row("ly_karaoke", None, tr("Letter-by-letter fill"), Some(tr("Shows where in the line the singer is")), s.lyrics_karaoke, false, |this, v, cx| this.set_s(cx, |s| s.lyrics_karaoke = v), t, cx),
            self.tog_row(
                "ly_lrclib",
                None,
                tr("Synced lyrics from LRCLIB"),
                Some(tr("When YouTube Music has no timed lyrics, look the song up on lrclib.net")),
                s.lyrics_lrclib,
                false,
                |this, v, cx| this.set_s(cx, |s| s.lyrics_lrclib = v),
                t,
                cx,
            ),
            self.tog_row(
                "ly_translate",
                None,
                tr("Translate lyrics"),
                Some(tr("Shows a translation under each line. Sends the lyrics of songs you open to Google Translate")),
                s.lyrics_translate,
                false,
                |this, v, cx| this.set_s(cx, |s| s.lyrics_translate = v),
                t,
                cx,
            ),
            self.tog_row(
                "ly_romanize",
                None,
                tr("Show how it reads"),
                Some(tr("Korean, Japanese and other scripts in Latin letters under each line. Also uses Google Translate")),
                s.lyrics_romanize,
                false,
                |this, v, cx| this.set_s(cx, |s| s.lyrics_romanize = v),
                t,
                cx,
            ),
            self.tog_row("ly_glow", None, tr("Glow"), Some(tr("Soft light on the letters being sung")), s.lyrics_glow, false, |this, v, cx| this.set_s(cx, |s| s.lyrics_glow = v), t, cx),
            self.tog_row("ly_blur", None, tr("Blur distant lines"), Some(tr("Fullscreen only: lines fade out of focus the further they are")), s.lyrics_blur, false, |this, v, cx| this.set_s(cx, |s| s.lyrics_blur = v), t, cx),
            self.tog_row("ly_dots", None, tr("Instrumental dots"), Some(tr("Three dots fill up during long gaps between lines")), s.lyrics_dots, false, |this, v, cx| this.set_s(cx, |s| s.lyrics_dots = v), t, cx),
        ];
        if s.lyrics_translate {
            let mut langs = vec![(String::new(), tr("Same as the interface"))];
            langs.extend(crate::lytr::LANGS.iter().map(|(v, l)| (v.to_string(), l.to_string())));
            let pick: OnPick = Rc::new(|this, v, cx| this.set_s(cx, |s| s.lyrics_translate_to = v));
            v.insert(3, self.dd_row(tiny, "ly_translate_to", None, tr("Translate to"), None, &s.lyrics_translate_to, langs, pick, t, cx));
        }
        if self.whisper_on() {
            let wh = self.whisper_rows(tiny, t, cx);
            v.splice(2..2, wh);
        }
        v.push(self.dd_row(
            tiny,
            "viz",
            None,
            tr("Visualizer"),
            Some(tr("Fullscreen only: the music's spectrum, live, in the cover's colour")),
            if s.visualizer.is_empty() { "off" } else { &s.visualizer },
            vec![("off".into(), tr("Off")), ("bars".into(), tr("Bars")), ("wave".into(), tr("Wave"))],
            Rc::new(|this, v, cx| this.set_s(cx, |s| s.visualizer = v)),
            t,
            cx,
        ));
        v.push(self.slider_row(tiny, w, "ly_size", tr("Text size"), format!("{}%", s.lyrics_size.round()), (s.lyrics_size - 70.) as f32, t, cx));
        let style = if s.lyrics_style.is_empty() { "classic" } else { s.lyrics_style.as_str() };
        let hint = crate::llook::STYLES.iter().find(|x| x.0 == style).map(|x| tr(x.2)).unwrap_or_default();
        v.push(self.dd_row(
            tiny,
            "ly_style",
            None,
            tr("Fullscreen lyrics style"),
            Some(hint),
            style,
            crate::llook::STYLES.iter().map(|x| (x.0.to_string(), tr(x.1))).collect(),
            Rc::new(|this, v, cx| this.set_s(cx, |s| s.lyrics_style = v)),
            t,
            cx,
        ));
        v.push(self.dd_row(
            tiny,
            "ly_font",
            None,
            tr("Lyrics font"),
            Some(tr("Fullscreen only. Terminal always uses a monospace font")),
            if s.lyrics_font.is_empty() { "sans" } else { &s.lyrics_font },
            crate::llook::FONTS.iter().map(|x| (x.0.to_string(), tr(x.1))).collect(),
            Rc::new(|this, v, cx| this.set_s(cx, |s| s.lyrics_font = v)),
            t,
            cx,
        ));
        v.push(self.dd_row(
            tiny,
            "ly_align",
            None,
            tr("Alignment"),
            Some(tr("Auto uses what suits each style")),
            if s.lyrics_align.is_empty() { "auto" } else { &s.lyrics_align },
            vec![("auto".into(), tr("Auto")), ("left".into(), tr("Left")), ("center".into(), tr("Center"))],
            Rc::new(|this, v, cx| this.set_s(cx, |s| s.lyrics_align = v)),
            t,
            cx,
        ));
        v.push(self.tog_row("ly_upper", None, tr("Uppercase"), Some(tr("Fullscreen lyrics in capital letters")), s.lyrics_upper, false, |this, v, cx| this.set_s(cx, |s| s.lyrics_upper = v), t, cx));
        {
            let label = tr("Lyrics colour");
            let meta = if s.lyrics_color.is_some() { tr("Fixed colour") } else { tr("From the cover of the song playing") };
            let sw = self.swatches(0, s.lyrics_color.clone(), &crate::llook::COLORS, tiny, t, cx);
            v.push(It { text: format!("{label} {meta}"), el: self.row(tiny, lb(t, None, label, Some(meta)), sw), row: true });
        }
        v.push(self.tog_row(
            "bgv",
            None,
            tr("Music video in the background"),
            Some(tr("Fullscreen only: plays the song's music video behind the player, not blurred, when it has one. Downloads the video (no sound)")),
            s.bg_video,
            false,
            |this, v, cx| {
                this.set_s(cx, |s| s.bg_video = v);
                if v {
                    this.call::<u64>("bg_video_cache_size", json!({}), cx, |this, r, _| {
                        if let Ok(n) = r {
                            this.set.video_cache = n;
                        }
                    });
                }
            },
            t,
            cx,
        ));
        if s.bg_video {
            v.push(self.slider_row(tiny, w, "bgv_dim", tr("Darken video"), format!("{}%", s.bg_video_dim.round()), s.bg_video_dim as f32, t, cx));
            let label = tr("Video cache");
            let meta = crate::pages::downloads::fmt_bytes(self.set.video_cache);
            let b = self.btn("vcache-clear", tr("Clear"), true, t).on_click(cx.listener(|this, _, _, cx| {
                this.call::<serde_json::Value>("bg_video_cache_clear", json!({}), cx, |this, _, _| this.set.video_cache = 0);
            }));
            v.push(It { text: format!("{label} {meta} {}", tr("Clear")), el: self.row(tiny, lb(t, None, label, Some(meta)), b), row: true });
        }
        v
    }

    /// Whisper lyrics: which model, auto mode, what's on disk.
    fn whisper_rows(&mut self, tiny: bool, t: &Theme, cx: &mut Context<Self>) -> Vec<It> {
        let s = self.settings.clone();
        let st = self.whisper.clone().unwrap_or_default();
        let mut v = vec![];
        let opts = crate::wgen::MODELS
            .iter()
            .map(|(id, name)| {
                let real = if *id == "auto" { st.auto.as_str() } else { *id };
                let mb = st.models.iter().find(|m| m.id == real).map(|m| m.mb).unwrap_or(0);
                (id.to_string(), trf("{name} ({mb} MB)", &[("name", &tr(name)), ("mb", &mb.to_string())]))
            })
            .collect();
        let cur = if s.lyrics_whisper_model.is_empty() { "auto" } else { s.lyrics_whisper_model.as_str() };
        v.push(self.dd_row(
            tiny,
            "ly_whisper_model",
            None,
            tr("Whisper lyrics"),
            Some(match &st.gpu {
                Some(g) => trf("Makes synced lyrics on this computer for songs that have none, on the graphics card ({gpu})", &[("gpu", g)]),
                None => tr("Makes synced lyrics on this computer for songs that have none. Bigger models are slower and more accurate"),
            }),
            cur,
            opts,
            Rc::new(|this, v, cx| this.set_s(cx, |s| s.lyrics_whisper_model = v)),
            t,
            cx,
        ));
        v.push(self.tog_row(
            "ly_whisper_auto",
            None,
            tr("Generate lyrics automatically"),
            Some(tr("When a song has no synced lyrics and the model is already downloaded")),
            s.lyrics_whisper_auto,
            false,
            |this, v, cx| this.set_s(cx, |s| s.lyrics_whisper_auto = v),
            t,
            cx,
        ));
        let busy = st.job.as_ref().is_some_and(|j| j.running());
        for m in st.models.iter().filter(|m| m.downloaded) {
            let label = trf("Whisper model: {name}", &[("name", &tr(crate::wgen::model_name(&m.id)))]);
            let meta = format!("{} MB", m.mb);
            let id = m.id.clone();
            let mut b = self.btn(SharedString::from(format!("wh-del-{}", m.id)), tr("Delete"), true, t);
            if busy {
                b = b.opacity(0.5).cursor_default();
            } else {
                b = b.on_click(cx.listener(move |this, _, _, cx| {
                    this.call::<()>("whisper_delete_model", json!({ "model": id }), cx, |this, _, cx| this.whisper_refresh(cx));
                }));
            }
            v.push(It { text: format!("{label} {meta} {}", tr("Delete")), el: self.row(tiny, lb(t, None, label, Some(meta)), b), row: true });
        }
        if st.cached > 0 {
            let label = tr("Songs with Whisper lyrics");
            let meta = st.cached.to_string();
            let b = self.btn("wh-clear", tr("Clear"), true, t).on_click(cx.listener(|this, _, _, cx| {
                this.call::<()>("whisper_clear", json!({}), cx, |this, _, cx| {
                    this.whisper_refresh(cx);
                    if this.lyrics.as_ref().is_some_and(|l| l.generated.is_some()) {
                        this.lyrics_for.clear();
                        this.panel_track_changed(cx);
                    }
                });
            }));
            v.push(It { text: format!("{label} {meta} {}", tr("Clear")), el: self.row(tiny, lb(t, None, label, Some(meta)), b), row: true });
        }
        v
    }

    fn sec_storage(&mut self, tiny: bool, t: &Theme, cx: &mut Context<Self>) -> Vec<It> {
        let mut v = vec![];
        let meta = if self.off.net_down && !self.off.mode {
            tr("Play only downloaded songs and never touch the network (no connection detected right now)")
        } else {
            tr("Play only downloaded songs and never touch the network")
        };
        v.push(self.tog_row("offline", Some("WifiOff01Icon"), tr("Offline mode"), Some(meta), self.off.mode, false, |this, v, cx| this.send("set_offline_mode", json!({ "on": v }), cx), t, cx));
        {
            let n = self.off.status.as_ref().map(|s| s.sources.len()).unwrap_or(0);
            let bytes = self.off.status.as_ref().map(|s| s.bytes).unwrap_or(0);
            let label = tr("Downloads");
            let meta = trf("{n} collections · {size} on this device", &[("n", &n.to_string()), ("size", &crate::pages::downloads::fmt_bytes(bytes))]);
            let mut acts = div().flex().flex_wrap().justify_end().gap(px(8.)).child(self.btn("dl-manage", tr("Manage"), true, t).on_click(cx.listener(|this, _, _, cx| this.go(View::Downloads, cx))));
            let mut text = format!("{label} {meta} {}", tr("Manage"));
            if n > 0 {
                let armed = self.confirm_rm.as_deref() == Some("all");
                let l = if armed { tr("Really remove all?") } else { tr("Remove all") };
                text.push(' ');
                text.push_str(&l);
                let style = if armed { BtnStyle::GhostOn } else { BtnStyle::Ghost };
                acts = acts.child(ui::text_btn("dl-rmall", l, style, true, t).on_click(cx.listener(move |this, _, _, cx| {
                    if this.confirm_rm.as_deref() == Some("all") {
                        this.send("offline_remove_all", json!({}), cx);
                        this.confirm_rm = None;
                    } else {
                        this.confirm_rm = Some("all".into());
                        this.after(3000, cx, |this, _| {
                            if this.confirm_rm.as_deref() == Some("all") {
                                this.confirm_rm = None;
                            }
                        });
                    }
                    cx.notify();
                })));
            }
            v.push(It { text, el: self.row(tiny, lb(t, Some("Download04Icon"), label, Some(meta)), acts), row: true });
        }
        {
            let label = tr("Offline cache");
            let meta = format!("{} of {}", fmt_cache(self.set.cache_used), fmt_cache(self.set.cache_max));
            let presets = cache_presets();
            let mb = self.settings.cache_max_mb;
            let sel = if presets.iter().any(|(v, _)| v != "custom" && v.parse::<u64>().ok() == Some(mb)) { mb.to_string() } else { "custom".to_string() };
            let shown = if self.set.cache_custom { "custom".to_string() } else { sel.clone() };
            let d = self.dd("cache", &shown, presets.clone(), tiny, 180., Rc::new(|this, v, cx| this.apply_cache_preset(v, cx)), t, cx);
            let mut ctl = div().flex().flex_col().items_end().gap(px(8.)).min_w_0().child(d);
            if self.set.cache_custom || sel == "custom" {
                let light = t.is_light();
                let (tx, ph) = (t.text, t.text_3);
                self.set.cache_amt.update(cx, |i, _| {
                    i.color = tx;
                    i.cursor_color = tx;
                    i.placeholder_color = ph;
                    i.font_size = 14.;
                    i.line_height = 20.;
                });
                let amt = self.set.cache_amt.clone();
                let units: Vec<(String, String)> = CACHE_UNITS.iter().map(|(u, _)| (u.to_string(), tr(u))).collect();
                let unit_dd = self.dd(
                    "cache_unit",
                    self.set.cache_unit,
                    units,
                    false,
                    88.,
                    Rc::new(|this, v, cx| {
                        this.set.cache_unit = CACHE_UNITS.iter().find(|(u, _)| *u == v).map(|(u, _)| *u).unwrap_or("GB");
                        this.apply_cache_custom(cx);
                    }),
                    t,
                    cx,
                );
                ctl = ctl.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .id("cache-amt")
                                .w(px(96.))
                                .h(px(40.))
                                .flex()
                                .items_center()
                                .px(px(12.))
                                .rounded(px(8.))
                                .border_1()
                                .border_color(t.line_2)
                                .bg(if light { t.bg } else { hex(0x1c1b19) })
                                .cursor_text()
                                .on_click(move |_, w, cx| amt.update(cx, |i, cx| i.focus(w, cx)))
                                .child(self.set.cache_amt.clone()),
                        )
                        .child(unit_dd),
                );
            }
            let label_el = lb(t, Some("Bookmark02Icon"), label.clone(), Some(meta.clone())).pt(px(2.));
            let r = div().flex().min_h(px(56.)).py(px(14.)).gap(px(20.));
            let r = if tiny { r.flex_col().items_start().gap(px(10.)) } else { r.flex_row().items_start() };
            let el = r.child(label_el.flex_1().min_w_0()).child(ctl.flex_none().when(tiny, |d| d.w_full()));
            v.push(It { text: format!("{label} {meta}"), el, row: true });
        }
        {
            let label = tr("Home feed cache");
            let meta = tr("Cached shelves shown instantly on launch while Tarn refreshes from YouTube Music");
            let b = self.btn("home-cache", tr("Clear home cache"), true, t).on_click(cx.listener(|this, _, _, cx| this.clear_home_feed_cache(cx)));
            v.push(It { text: format!("{label} {meta} {}", tr("Clear home cache")), el: self.row(tiny, lb(t, Some("Delete02Icon"), label, Some(meta)), b), row: true });
        }
        v
    }

    fn sec_data(&mut self, tiny: bool, t: &Theme, cx: &mut Context<Self>) -> Vec<It> {
        let u = self.set.net.clone();
        let mut v = vec![];
        let big = |s: String, t: &Theme| ui::txt(20., 24., 650., t.text).whitespace_nowrap().child(s);
        {
            let label = tr("Data downloaded");
            let since = fmt_day(u.since);
            let meta = trf("{size} this session · counting since {date}", &[("size", &fmt_data(u.session.down())), ("date", &since)]);
            let total = fmt_data(u.total.down());
            v.push(It { text: format!("{label} {meta}"), el: self.row(tiny, lb(t, Some("Download04Icon"), label, Some(meta)), big(total, t)), row: true });
        }
        {
            // A stacked bar and one tile per kind, in shades of the accent.
            let kinds: [(String, u64, u64, f32); 4] = [
                (tr("Music"), u.total.audio, u.session.audio, 1.),
                (tr("Music videos"), u.total.video, u.session.video, 0.7),
                (tr("Covers & images"), u.total.images, u.session.images, 0.5),
                (tr("Pages & other"), u.total.other, u.session.other, 0.34),
            ];
            let sum = u.total.down().max(1) as f32;
            let mut bar = div().flex().w_full().h(px(8.)).rounded(px(4.)).overflow_hidden().bg(t.line).gap(px(2.));
            for (_, tot, _, shade) in &kinds {
                if *tot > 0 {
                    bar = bar.child(div().h_full().w(gpui::relative(*tot as f32 / sum)).min_w(px(3.)).bg(mix(t.accent, t.bg_elev, *shade)));
                }
            }
            let mut grid = div().grid().grid_cols(if tiny { 2 } else { 4 }).gap_x(px(16.)).gap_y(px(14.)).w_full();
            let mut text = String::new();
            for (name, tot, ses, shade) in &kinds {
                text.push_str(name);
                text.push(' ');
                grid = grid.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(div().flex_none().size(px(8.)).rounded(px(2.)).bg(mix(t.accent, t.bg_elev, *shade)))
                                .child(ui::txt(12., 16., 500., t.text_2).truncate().child(name.clone())),
                        )
                        .child(ui::txt(15., 20., 600., t.text).pl(px(16.)).whitespace_nowrap().child(fmt_data(*tot)))
                        .child(ui::txt(12., 16., 450., t.text_3).pl(px(16.)).whitespace_nowrap().child(trf("{size} this session", &[("size", &fmt_data(*ses))]))),
                );
            }
            let note = tr("Counted as Tarn receives it, without connection overhead. Page data arrives compressed, so it uses a little less on the network.");
            text.push_str(&note);
            let el = div().flex().flex_col().gap(px(14.)).py(px(16.)).child(bar).child(grid).child(meta_el(t, note, false).mt(px(0.)));
            v.push(It { text, el, row: true });
        }
        {
            let label = tr("Data sent");
            let meta = tr("Searches, scrobbles and listen-together updates");
            let val = ui::txt(15., 20., 600., t.text).whitespace_nowrap().child(fmt_data(u.total.up));
            v.push(It { text: format!("{label} {meta}"), el: self.row(tiny, lb(t, Some("Upload04Icon"), label, Some(meta)), val), row: true });
        }
        {
            let label = tr("Listening activity");
            let l = self.set.listens.clone();
            let meta = if !self.settings.listening_stats {
                tr("Listening history is off, so new plays aren't counted")
            } else if !l.loaded {
                String::new()
            } else {
                let mut m = trf("{n} songs played · {time} listened", &[("n", &l.n.to_string()), ("time", &crate::pages::stats::fmt_listen(l.secs))]);
                if let Some((a, n)) = &l.top {
                    m.push_str(" · ");
                    m.push_str(&trf("most played: {artist} ({n})", &[("artist", a), ("n", &n.to_string())]));
                }
                m
            };
            let b = self.btn("data-stats", tr("Open your stats"), true, t).on_click(cx.listener(|this, _, _, cx| this.go(View::Stats, cx)));
            let meta = (!meta.is_empty()).then_some(meta);
            let text = format!("{label} {} {}", meta.clone().unwrap_or_default(), tr("Open your stats"));
            v.push(It { text, el: self.row(tiny, lb(t, Some("ChartColumnIcon"), label, meta), b), row: true });
        }
        {
            let label = tr("Reset data counter");
            let meta = tr("Start counting data from zero. Your listening history stays.");
            let armed = self.set.net_armed;
            let bl = if armed { tr("Really reset?") } else { tr("Reset") };
            let style = if armed { BtnStyle::GhostOn } else { BtnStyle::Ghost };
            let b = ui::text_btn("data-reset", bl.clone(), style, true, t).on_click(cx.listener(|this, _, _, cx| this.reset_net(cx)));
            v.push(It { text: format!("{label} {meta} {bl}"), el: self.row(tiny, lb(t, Some("Delete02Icon"), label, Some(meta)), b), row: true });
        }
        v
    }

    fn sec_connect(&mut self, t: &Theme, cx: &mut Context<Self>) -> Vec<It> {
        let s = self.settings.clone();
        let mut v = vec![self.tog_row(
            "discord",
            Some("DiscordIcon"),
            tr("Discord presence"),
            Some(tr("Show the track and cover on your Discord profile")),
            s.discord_presence,
            false,
            |this, v, cx| this.set_s(cx, |s| s.discord_presence = v),
            t,
            cx,
        )];
        v.push(self.scrobbling_row(t, cx));
        v.push(self.tog_row(
            "stats",
            None,
            tr("Listening stats"),
            Some(tr("Keep a private history on this device for the Stats page")),
            s.listening_stats,
            false,
            |this, v, cx| this.set_s(cx, |s| s.listening_stats = v),
            t,
            cx,
        ));
        v.push(self.tog_row(
            "mixes",
            None,
            tr("Daily mixes"),
            Some(tr("Playlists on Home made from what you listen to. Made on this device, needs Listening stats")),
            s.daily_mixes,
            false,
            |this, v, cx| this.set_s(cx, |s| s.daily_mixes = v),
            t,
            cx,
        ));
        if !self.on_spotify() {
            v.push(self.tog_row(
                "fresh",
                None,
                tr("New from your artists"),
                Some(tr("A notification and a shelf on Home when an artist you follow or play a lot puts something out")),
                s.new_from_artists,
                false,
                |this, v, cx| this.set_s(cx, |s| s.new_from_artists = v),
                t,
                cx,
            ));
        }
        if self.auth.signed_in && !self.on_spotify() {
            v.push(self.tog_row(
                "yt_history",
                None,
                tr("Add to YouTube history"),
                Some(tr("Songs you hear for half a minute count on your YouTube account too, and its recommendations learn from them")),
                s.youtube_history,
                false,
                |this, v, cx| this.set_s(cx, |s| s.youtube_history = v),
                t,
                cx,
            ));
        }
        v.push(self.tog_row(
            "analytics",
            None,
            tr("Anonymous statistics"),
            Some(tr("Which screens are used, on which system and version. No songs, searches or account. Helps decide what to improve. A daily anonymous count of how many people use Tarn stays on.")),
            s.analytics,
            false,
            |this, v, cx| this.set_s(cx, |s| s.analytics = v),
            t,
            cx,
        ));
        v.extend(self.phone_remote_rows(t, cx));
        v.extend(self.jam_rows(t, cx));
        v.extend(self.integration_rows(t, cx));
        v
    }

    fn style_field(&self, e: &Entity<TextInput>, t: &Theme, cx: &mut Context<Self>) {
        let (tx, ph) = (t.text, t.text_3);
        e.update(cx, |i, _| {
            i.color = tx;
            i.cursor_color = tx;
            i.placeholder_color = ph;
        });
    }

    /// `.scr input`: 8px 12px padding, bg-hover, accent border on focus.
    fn scr_input(&self, id: &'static str, e: &Entity<TextInput>, window_focus: bool, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        self.style_field(e, t, cx);
        let ee = e.clone();
        div()
            .id(id)
            .w_full()
            .px(px(12.))
            .py(px(8.))
            .rounded(px(8.))
            .bg(t.bg_hover)
            .border_1()
            .border_color(if window_focus { rgba8(t.accent_rgb[0], t.accent_rgb[1], t.accent_rgb[2], 0.6) } else { gpui::transparent_black() })
            .cursor_text()
            .on_click(move |_, w, cx| ee.update(cx, |i, cx| i.focus(w, cx)))
            .child(e.clone())
            .into_any_element()
    }

    fn scrobbling_row(&mut self, t: &Theme, cx: &mut Context<Self>) -> It {
        let label = tr("Scrobbling");
        let meta = tr("Send what you play to Last.fm and/or ListenBrainz (after half the song, or 4 minutes).");
        let sc = &self.set.scr;
        let cfg = sc.cfg.clone();
        let busy = sc.busy;
        let (msg, err) = (sc.msg.clone(), sc.err.clone());
        let ents = [sc.api.clone(), sc.secret.clone(), sc.user.clone(), sc.pass.clone(), sc.token.clone()];
        let line = |t: &Theme| div().flex().items_center().gap(px(10.)).text_size(px(13.)).text_color(t.text_2);
        let mut lfm = div().flex().flex_col().gap(px(6.)).child(div().text_size(px(15.)).line_height(px(20.)).font_weight(fw(700.)).child(tr("Last.fm")));
        if !cfg.lastfm.session.is_empty() {
            lfm = lfm.child(line(t).child(trf("Connected as {user}", &[("user", &cfg.lastfm.user)])).child(self.btn("lfm-off", tr("Disconnect"), false, t).on_click(cx.listener(|this, _, _, cx| {
                let s = &mut this.set.scr;
                s.cfg.lastfm.session.clear();
                s.cfg.lastfm.user.clear();
                s.msg = "Disconnected from Last.fm.".into();
                this.scr_persist();
                cx.notify();
            }))));
        } else {
            for (i, e) in ents[..4].iter().enumerate() {
                let f = self.set.scr_focus[i];
                lfm = lfm.child(self.scr_input(["lfm-k", "lfm-s", "lfm-u", "lfm-p"][i], e, f, t, cx));
            }
            let l = if busy == "lfm" { tr("Connecting…") } else { tr("Connect") };
            lfm = lfm.child(line(t).child(self.btn("lfm-go", l, false, t).on_click(cx.listener(move |this, _, _, cx| {
                if busy != "lfm" {
                    this.connect_lastfm(cx)
                }
            }))));
        }
        let mut lb_ = div().flex().flex_col().gap(px(6.)).child(div().text_size(px(15.)).line_height(px(20.)).font_weight(fw(700.)).child(tr("ListenBrainz")));
        if !cfg.listenbrainz.token.is_empty() && !self.set.scr_focus[4] && self.set.scr.busy != "lb" && self.lb_saved() {
            lb_ = lb_.child(line(t).child(tr("Token saved")).child(self.btn("lb-off", tr("Disconnect"), false, t).on_click(cx.listener(|this, _, _, cx| {
                this.set.scr.cfg.listenbrainz.token.clear();
                this.set.scr.token.update(cx, |i, cx| i.set_value("", cx));
                this.set.scr.msg = "Disconnected from ListenBrainz.".into();
                this.scr_persist();
                cx.notify();
            }))));
        } else {
            let f = self.set.scr_focus[4];
            lb_ = lb_.child(self.scr_input("lb-t", &ents[4], f, t, cx));
            let l = if busy == "lb" { tr("Checking…") } else { tr("Connect") };
            let empty = cfg.listenbrainz.token.trim().is_empty();
            lb_ = lb_.child(line(t).child(self.btn("lb-go", l, false, t).on_click(cx.listener(move |this, _, _, cx| {
                if busy != "lb" && !empty {
                    this.connect_lb(cx)
                }
            }))));
        }
        let mut el = div().flex().flex_col().gap(px(10.)).min_h(px(56.)).py(px(14.)).child(lb(t, None, label.clone(), Some(meta.clone()))).child(lfm).child(lb_);
        if !msg.is_empty() {
            el = el.child(div().text_size(px(12.)).text_color(t.text_2).child(msg));
        }
        if !err.is_empty() {
            el = el.child(div().text_size(px(12.)).text_color(hex(0xff6b6b)).child(err));
        }
        It { text: format!("{label} {meta} Last.fm ListenBrainz"), el, row: true }
    }

    /// The token counts as saved once it went through `connectLb` (it's
    /// bound to the field, so typing alone also fills `cfg` in the webview;
    /// the saved store decides which view shows).
    fn lb_saved(&self) -> bool {
        !scrobble::load_config().listenbrainz.token.is_empty()
    }

    fn phone_remote_rows(&mut self, t: &Theme, cx: &mut Context<Self>) -> Vec<It> {
        let info = self.pop.remote.clone();
        let busy = self.pop.remote_busy;
        let label = tr("Phone remote");
        let meta = tr("Control Tarn from your phone's browser on the same Wi-Fi. Stays on until you turn it off");
        let tog = self.tog(
            "remote",
            info.running,
            busy,
            |this, v, cx| this.remote_set(v, cx),
            cx,
        );
        let mut v = vec![It { text: format!("{label} {meta}"), el: self.row(false, lb(t, None, label, Some(meta)), tog), row: true }];
        if let Some(e) = &info.error {
            v.push(It { text: e.clone(), el: div().pb(px(10.)).text_size(px(12.)).line_height(px(16.)).font_weight(fw(450.)).text_color(t.danger).child(e.clone()), row: false });
        }
        if let (true, Some(svg)) = (info.running, info.qr_svg.as_ref()) {
            let path = crate::assets::put_dynamic(&format!("qr-{}.svg", crate::popovers::hash(svg)), svg.clone().into_bytes());
            let url = info.url.clone().unwrap_or_default();
            let copied = self.set.copied;
            let ab = rgba8(t.accent_rgb[0], t.accent_rgb[1], t.accent_rgb[2], 0.4);
            let tx = t.text;
            let u2 = url.clone();
            let el = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(20.))
                .pt(px(10.))
                .pb(px(18.))
                .child(
                    div()
                        .flex_none()
                        .size(px(200.))
                        .rounded(px(16.))
                        .overflow_hidden()
                        .bg(gpui::white())
                        .shadow(vec![ui::shadow(0., 10., 28., crate::theme::black_a(0.28))])
                        .child(gpui::img(path).size(px(200.))),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .min_w_0()
                        .flex_1()
                        .child(div().text_size(px(16.)).font_weight(fw(700.)).child(tr("Scan with your phone camera")))
                        .child(ui::txt(12., 16., 450., t.text_3).child(tr("Search songs, control playback, queue and lyrics. Same Wi-Fi only.")))
                        .child(
                            div()
                                .id("pr-url")
                                .px(px(12.))
                                .py(px(10.))
                                .rounded(px(10.))
                                .bg(t.bg_elev)
                                .border_1()
                                .border_color(t.line_2)
                                .text_size(px(12.))
                                .text_color(t.text_2)
                                .cursor_pointer()
                                .hover(move |s| s.text_color(tx).border_color(ab))
                                .tooltip(ui::tooltip(tr("Copy link")))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(u2.clone()));
                                    this.set.copied = true;
                                    this.after(1600, cx, |this, _| this.set.copied = false);
                                    cx.notify();
                                }))
                                .child(url.clone()),
                        )
                        .child(ui::txt(12., 16., 450., t.text_3).child(if copied {
                            tr("Copied")
                        } else {
                            tr("Anyone with this link on your network can control playback. The link stays the same when Tarn restarts.")
                        })),
                );
            v.push(It { text: format!("{} {url}", tr("Scan with your phone camera")), el, row: false });
            let label = tr("Replace the link");
            let meta = tr("The old link stops working, on your phone and in apps like Islet.");
            let b = self.btn("remote-new-link", tr("New link"), false, t).on_click(cx.listener(|this, _, _, cx| this.remote_new_link(cx)));
            v.push(It { text: format!("{label} {meta} {}", tr("New link")), el: self.row(false, lb(t, None, label, Some(meta)), b), row: true });
        }
        v
    }

    fn jam_rows(&mut self, t: &Theme, cx: &mut Context<Self>) -> Vec<It> {
        let j = self.jam.clone().unwrap_or_default();
        let mode = if j.mode.is_empty() { "off".to_string() } else { j.mode.clone() };
        let label = tr("Listen together");
        let meta = match mode.as_str() {
            "hosting" => {
                if j.guests == 1 {
                    tr("Hosting · 1 guest listening. Guests follow your playback and can add songs to your queue")
                } else {
                    trf("Hosting · {n} guests listening. Guests follow your playback and can add songs to your queue", &[("n", &j.guests.to_string())])
                }
            }
            "joined" => {
                if let Some(e) = &j.error {
                    e.clone()
                } else {
                    let mut s = tr("Following the host");
                    if let Some(f) = &j.following {
                        s.push_str(&format!(" · {f}"));
                    }
                    if let Some(r) = j.rtt_ms {
                        s.push_str(&format!(" · {r} ms"));
                    }
                    s
                }
            }
            _ => tr("Play the same music in sync with other Tarn apps on this network"),
        };
        let busy = self.pop.jam_busy;
        let btn = if mode == "off" {
            self.btn("jam-host", "Host", true, t).on_click(cx.listener(move |this, _, _, cx| {
                if !busy {
                    this.set_jam_host(cx)
                }
            }))
        } else {
            self.btn("jam-leave", if mode == "hosting" { "Stop" } else { "Leave" }, true, t).on_click(cx.listener(|this, _, _, cx| this.jam_leave(cx)))
        };
        let beta = div()
            .flex_none()
            .ml(px(6.))
            .px(px(6.))
            .py(px(2.))
            .rounded_full()
            .bg(t.accent_dim)
            .text_color(t.accent)
            .text_size(px(10.5))
            .line_height(px(13.))
            .font_weight(fw(700.))
            .child("BETA");
        let lbl = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(10.))
            .gap_y(px(2.))
            .min_w_0()
            .child(div().flex().items_center().text_size(px(15.)).line_height(px(20.)).font_weight(fw(550.)).text_color(t.text).child(label.clone()).child(beta))
            .child(meta_el(t, meta.clone(), false));
        let mut v = vec![It { text: format!("{label} Beta {meta}"), el: self.row(false, lbl, btn), row: true }];
        let tmeta = |s: String, t: &Theme| ui::txt(12., 16., 450., t.text_3).child(s);
        if mode == "hosting" && j.code.is_some() {
            let code = j.code.clone().unwrap_or_default();
            let target = !self.pop.prefs.target().is_empty();
            let mut el = div().flex().flex_col().gap(px(8.)).pb(px(14.)).child(tmeta(
                if target { "Share this join code with anyone:".into() } else { "Share this join code with people on the same Wi-Fi:".into() },
                t,
            ));
            if let Some(sh) = &j.short {
                el = el.child(div().flex().child(ui::spaced(crate::popovers::fmt_short(sh), 22., 28., 700., t.text, 0.12, cx)));
            }
            let c2 = code.clone();
            el = el.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().text_size(px(12.)).font_family(self.set.mono.clone()).child(code.clone()))
                    .child(self.btn("jam-copy", "Copy", true, t).on_click(cx.listener(move |this, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(c2.clone()));
                        this.info("Join code copied", 1800, cx);
                    }))),
            );
            if let Some(e) = &j.error {
                el = el.child(ui::txt(12., 16., 450., t.danger).child(e.clone()));
            }
            v.push(It { text: code, el, row: false });
        } else if mode == "off" {
            for e in [self.set.jam_code.clone(), self.set.jam_server.clone(), self.set.jam_pw.clone()] {
                self.style_field(&e, t, cx);
            }
            let inp = |id: &'static str, e: Entity<TextInput>, t: &Theme| {
                let ee = e.clone();
                div()
                    .id(id)
                    .flex_1()
                    .min_w(px(160.))
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(t.line_2)
                    .cursor_text()
                    .on_click(move |_, w, cx| ee.update(cx, |i, cx| i.focus(w, cx)))
                    .child(e)
            };
            let code_empty = self.set.jam_code.read(cx).value().trim().is_empty();
            let mut el = div().flex().flex_col().gap(px(8.)).pb(px(14.)).child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(inp("jt-code", self.set.jam_code.clone(), t))
                    .child(self.btn("jam-join", "Join", true, t).on_click(cx.listener(move |this, _, _, cx| {
                        if !busy && !code_empty {
                            this.set_jam_join(cx)
                        }
                    }))),
            );
            let public = self.pop.prefs.use_public;
            el = el.child(
                div()
                    .id("jt-public")
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.pop.prefs.use_public = !this.pop.prefs.use_public;
                        this.pop.prefs.save();
                        cx.notify();
                    }))
                    .child(checkbox(public, t))
                    .child(tmeta("Use the public server so friends anywhere can join. Off keeps it on this network only; the server sees your IP and what's playing.".into(), t)),
            );
            el = el.child(tmeta("Or use your own jam server (optional, overrides the above):".into(), t)).child(
                div().flex().flex_wrap().items_center().gap(px(8.)).child(inp("jt-srv", self.set.jam_server.clone(), t)).child(inp("jt-pw", self.set.jam_pw.clone(), t)),
            );
            if let Some(e) = &j.error {
                el = el.child(ui::txt(12., 16., 450., t.danger).child(e.clone()));
            }
            v.push(It { text: "Code Join public server jam server".into(), el, row: false });
        }
        v
    }

    fn sec_system(&mut self, t: &Theme, cx: &mut Context<Self>) -> Vec<It> {
        let s = self.settings.clone();
        let mac = cfg!(target_os = "macos");
        let mut v = vec![];
        {
            let label = tr("Keyboard shortcuts");
            let meta = tr("Click a shortcut, then press the keys. Backspace clears it, Esc cancels.");
            let map = crate::keys::app_shortcuts(&s.shortcuts);
            let mut el = div().flex().flex_col().gap(px(10.)).min_h(px(56.)).py(px(14.)).child(lb(t, None, label.clone(), Some(meta.clone())));
            let mut text = format!("{label} {meta}");
            let grid = |rows: Vec<(String, String, bool, String)>, this: &mut Tarn, cx: &mut Context<Tarn>, t: &Theme| {
                let mut g = div().flex().flex_col().gap(px(6.));
                for (name, shown, unset, rid) in rows {
                    let rec = this.set.rec.as_deref() == Some(rid.as_str());
                    let r2 = rid.clone();
                    g = g.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(16.))
                            .child(div().flex_1().min_w_0().text_size(px(13.)).child(name))
                            .child(
                                div()
                                    .id(SharedString::from(format!("sc-{rid}")))
                                    .flex_none()
                                    .min_w(px(140.))
                                    .px(px(10.))
                                    .py(px(5.))
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(if rec { t.accent } else { t.line })
                                    .text_color(if rec { t.accent } else { t.text })
                                    .text_size(px(12.5))
                                    .flex()
                                    .justify_center()
                                    .cursor_pointer()
                                    .when(unset && !rec, |d| d.opacity(0.55))
                                    .child(if rec { tr("Press keys…") } else { shown })
                                    .on_click(cx.listener(move |this, _, w, cx| {
                                        this.set.rec = if this.set.rec.as_deref() == Some(r2.as_str()) { None } else { Some(r2.clone()) };
                                        w.blur(cx);
                                        cx.notify();
                                    })),
                            ),
                    );
                }
                g
            };
            let app_rows: Vec<(String, String, bool, String)> = map
                .iter()
                .map(|(a, c)| {
                    let name = tr(ACTION_LABELS.iter().find(|x| x.0 == a).map(|x| x.1).unwrap_or(a));
                    (name, pretty_combo(c, mac), c.is_empty(), format!("app:{a}"))
                })
                .collect();
            for r in &app_rows {
                text.push_str(&format!(" {} {}", r.0, r.1));
            }
            el = el.child(grid(app_rows, self, cx, t));
            let none = s.shortcuts.is_empty();
            el = el.child(div().flex().child(self.btn("sc-reset", tr("Reset to defaults"), true, t).on_click(cx.listener(move |this, _, _, cx| {
                if !none {
                    let gh = this.settings.global_hotkeys.clone();
                    this.save_shortcuts(Default::default(), gh, cx);
                }
            }))));
            let gl = tr("Global hotkeys");
            let gm = tr("Work even when Tarn is in the background. Pick combos other apps don't use.");
            el = el.child(lb(t, None, gl.clone(), Some(gm.clone())).mt(px(8.)));
            let g_rows: Vec<(String, String, bool, String)> = GLOBAL_ACTIONS
                .iter()
                .map(|a| {
                    let c = s.global_hotkeys.get(*a).cloned().unwrap_or_default();
                    let name = tr(ACTION_LABELS.iter().find(|x| x.0 == *a).map(|x| x.1).unwrap_or(a));
                    (name, pretty_combo(&c, mac), c.is_empty(), format!("global:{a}"))
                })
                .collect();
            text.push_str(&format!(" {gl} {gm}"));
            el = el.child(grid(g_rows, self, cx, t));
            let none = s.global_hotkeys.is_empty();
            el = el.child(div().flex().child(self.btn("gh-clear", tr("Clear all"), true, t).on_click(cx.listener(move |this, _, _, cx| {
                if !none {
                    let sc = this.settings.shortcuts.clone();
                    this.save_shortcuts(sc, Default::default(), cx);
                }
            }))));
            v.push(It { text, el, row: true });
        }
        let where_ = if mac { "menu bar" } else { "system tray" };
        v.push(self.tog_row(
            "tray",
            None,
            tr("Tray icon"),
            Some(format!("Play/pause, next, previous and like from the {where_}")),
            s.tray_icon,
            false,
            |this, v, cx| {
                this.set_s(cx, |s| {
                    s.tray_icon = v;
                    if !v {
                        s.close_to_tray = false;
                    }
                })
            },
            t,
            cx,
        ));
        if s.tray_icon {
            v.push(self.tog_row(
                "close_tray",
                None,
                tr("Close to tray"),
                Some(tr("Closing the window keeps the music playing; quit from the tray menu")),
                s.close_to_tray,
                false,
                |this, v, cx| this.set_s(cx, |s| s.close_to_tray = v),
                t,
                cx,
            ));
        }
        v
    }

    fn sec_about(&mut self, t: &Theme, cx: &mut Context<Self>) -> Vec<It> {
        let mut v = vec![];
        {
            let label = tr("Updates");
            let meta = format!("Tarn {}", env!("CARGO_PKG_VERSION"));
            let b = div()
                .id("upd-check")
                .flex()
                .items_center()
                .min_h(px(36.))
                .px(px(16.))
                .rounded(px(18.))
                .bg(t.accent)
                .text_color(t.accent_fg)
                .text_size(px(13.))
                .font_weight(fw(600.))
                .cursor_pointer()
                .child(tr("Check for updates"))
                .on_click(cx.listener(|this, _, _, cx| this.check_updates(true, cx)));
            v.push(It { text: format!("{label} {meta} {}", tr("Check for updates")), el: self.row(false, lb(t, None, label, Some(meta)), b), row: true });
        }
        {
            let label = tr("Diagnostics");
            let meta = tr("Auth, library, and recent logs. No cookie values.");
            let b = self.btn("diag", tr("Copy diagnostics"), false, t).on_click(cx.listener(|this, _, _, cx| this.copy_diagnostics(cx)));
            v.push(It { text: format!("{label} {meta} {}", tr("Copy diagnostics")), el: self.row(false, lb(t, None, label, Some(meta)), b), row: true });
        }
        if self.auth.signed_in {
            let name = self.auth.account.as_ref().map(|a| a.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| "Account".into());
            let b = self.btn("signout", tr("Sign out"), false, t).on_click(cx.listener(|this, _, _, cx| this.sign_out_now(cx)));
            v.push(It { text: format!("{name} {}", tr("Sign out")), el: self.row(false, lb(t, Some("Logout03Icon"), name, None::<String>), b), row: true });
        }
        v
    }
}

/// A byte count for "Data & stats" (0 reads as "0 MB").
fn fmt_data(n: u64) -> String {
    if n == 0 {
        return "0 MB".into();
    }
    crate::pages::downloads::fmt_bytes(n)
}

/// A unix day as the user's language writes it.
fn fmt_day(secs: u64) -> String {
    use chrono::TimeZone;
    let Some(d) = chrono::Local.timestamp_opt(secs as i64, 0).single() else { return String::new() };
    match crate::i18n::locale() {
        crate::i18n::Locale::Ro => d.format("%-d.%m.%Y").to_string(),
        crate::i18n::Locale::En => d.format("%b %-d, %Y").to_string(),
    }
}

/// Dropdown.svelte's caret: `M6 9l6 6 6-6`.
fn dd_caret() -> SharedString {
    crate::assets::put_dynamic(
        "dd-caret.svg",
        br##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path d="M6 9l6 6 6-6" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round"/></svg>"##.to_vec(),
    )
}

/// `.lb` with its icon and `.set-meta`.
fn lb(t: &Theme, ico: Option<&'static str>, label: impl Into<SharedString>, meta: Option<impl Into<SharedString>>) -> Div {
    let mut d = div().flex().flex_wrap().items_center().gap_x(px(10.)).gap_y(px(2.)).min_w_0();
    if let Some(i) = ico {
        d = d.child(div().flex_none().text_color(t.text_2).child(icon(i, 20.)));
    }
    d = d.child(div().min_w_0().text_size(px(15.)).line_height(px(20.)).font_weight(fw(550.)).text_color(t.text).child(label.into()));
    if let Some(m) = meta {
        d = d.child(meta_el(t, m.into(), ico.is_some()));
    }
    d
}

fn meta_el(t: &Theme, m: impl Into<SharedString>, indent: bool) -> Div {
    div()
        .w_full()
        .mt(px(2.))
        .pl(px(if indent { 30. } else { 0. }))
        .text_size(px(12.))
        .line_height(px(16.))
        .font_weight(fw(450.))
        .text_color(t.text_2)
        .child(m.into())
}

/// A native-looking checkbox (WebKitGTK draws a 13px box).
fn checkbox(on: bool, t: &Theme) -> Div {
    let b = div().flex_none().size(px(14.)).rounded(px(3.)).flex().items_center().justify_center();
    if on {
        b.bg(t.accent).child(crate::ui::icon_c("Tick02Icon", 12., t.accent_fg))
    } else {
        b.border_1().border_color(t.text_3)
    }
}

#[allow(dead_code)]
fn _unused(_: Hsla) {}
