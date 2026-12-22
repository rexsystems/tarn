//! `Stats.svelte` + `lib/stats.ts`: the "Your stats" page, computed on the
//! device from the local listen log.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use chrono::{Datelike, Local, TimeZone, Timelike};
use gpui::{div, prelude::*, px, relative, Animation, AnimationExt, AnyElement, Context, SharedString};
use serde::Deserialize;
use serde_json::json;
use tarn_lib::models::{Library, SearchResults, Track};

use crate::app::{Tarn, View};
use crate::covers::{CoverState, Covers};
use crate::i18n::{tr, trf};
use crate::theme::{mix, Theme};
use crate::ui::{self, icon, BtnStyle, CoverOpts};

#[derive(Clone, Debug, Deserialize)]
pub struct Listen {
    pub at: i64,
    pub secs: f64,
    pub track: Track,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StatsRange {
    Week,
    Month,
    Year,
    All,
}

impl StatsRange {
    pub const ALL: [StatsRange; 4] = [StatsRange::Week, StatsRange::Month, StatsRange::Year, StatsRange::All];
    pub fn label(self) -> &'static str {
        match self {
            StatsRange::Week => "Last 7 days",
            StatsRange::Month => "Last 30 days",
            StatsRange::Year => "This year",
            StatsRange::All => "All time",
        }
    }
    /// `rangeStart`: unix seconds where the range starts.
    pub fn start(self) -> i64 {
        let now = Local::now();
        let t = now.timestamp();
        match self {
            StatsRange::Week => t - 7 * 86400,
            StatsRange::Month => t - 30 * 86400,
            StatsRange::Year => Local.with_ymd_and_hms(now.year(), 1, 1, 0, 0, 0).earliest().map(|d| d.timestamp()).unwrap_or(0),
            StatsRange::All => 0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Ranked<T> {
    pub item: T,
    pub plays: u64,
    pub secs: f64,
}

#[derive(Clone, Debug)]
pub struct StatArtist {
    pub name: String,
    pub id: Option<String>,
    pub cover: Option<String>,
}

#[derive(Clone, Debug)]
pub struct StatAlbum {
    pub name: String,
    pub id: Option<String>,
    pub cover: Option<String>,
    pub artist: String,
}

#[derive(Clone, Debug, Default)]
pub struct Summary {
    pub plays: u64,
    pub secs: f64,
    pub tracks: usize,
    pub artists: usize,
    pub top_tracks: Vec<Ranked<Track>>,
    pub top_artists: Vec<Ranked<StatArtist>>,
    pub top_albums: Vec<Ranked<StatAlbum>>,
    pub by_hour: [f64; 24],
    pub by_day: [f64; 7],
    pub longest_streak: u32,
    pub current_streak: u32,
    pub busiest_day: Option<(chrono::NaiveDate, f64)>,
}

/// Insertion-ordered map like JS `Map`.
struct OMap<T> {
    idx: HashMap<String, usize>,
    v: Vec<Ranked<T>>,
}

impl<T> OMap<T> {
    fn new() -> Self {
        Self { idx: HashMap::new(), v: vec![] }
    }
    fn entry(&mut self, k: String, init: impl FnOnce() -> T) -> &mut Ranked<T> {
        let i = *self.idx.entry(k).or_insert_with(|| {
            self.v.push(Ranked { item: init(), plays: 0, secs: 0. });
            self.v.len() - 1
        });
        &mut self.v[i]
    }
    fn rank(self, n: usize) -> Vec<Ranked<T>> {
        let mut v = self.v;
        // stable, like Array.prototype.sort
        v.sort_by(|a, b| b.plays.cmp(&a.plays).then(b.secs.partial_cmp(&a.secs).unwrap_or(std::cmp::Ordering::Equal)));
        v.truncate(n);
        v
    }
}

fn nz(s: Option<&String>) -> Option<String> {
    s.filter(|x| !x.is_empty()).cloned()
}

pub fn summarize(listens: &[Listen]) -> Summary {
    let mut tracks: OMap<Track> = OMap::new();
    let mut artists: OMap<StatArtist> = OMap::new();
    let mut albums: OMap<StatAlbum> = OMap::new();
    let mut by_hour = [0f64; 24];
    let mut by_day = [0f64; 7];
    let mut days: std::collections::BTreeMap<chrono::NaiveDate, f64> = Default::default();
    let mut day_order: Vec<chrono::NaiveDate> = vec![];
    let mut secs = 0.;
    for l in listens {
        let t = &l.track;
        secs += l.secs;
        let d = Local.timestamp_opt(l.at, 0).single().unwrap_or_else(Local::now);
        by_hour[d.hour() as usize] += l.secs;
        by_day[d.weekday().num_days_from_monday() as usize] += l.secs;
        let k = d.date_naive();
        if !days.contains_key(&k) {
            day_order.push(k);
        }
        *days.entry(k).or_default() += l.secs;
        let tr_ = tracks.entry(t.id.clone(), || t.clone());
        tr_.plays += 1;
        tr_.secs += l.secs;
        tr_.item = t.clone();
        for (i, name) in t.artists.iter().enumerate() {
            if name.is_empty() {
                continue;
            }
            let aid = nz(t.artist_ids.get(i));
            let a = artists.entry(name.to_lowercase(), || StatArtist { name: name.clone(), id: aid.clone(), cover: None });
            a.plays += 1;
            a.secs += l.secs;
            if a.item.id.is_none() && aid.is_some() {
                a.item.id = aid.clone();
            }
            if a.item.cover.is_none() {
                a.item.cover = t.cover.clone();
            }
        }
        if let Some(album) = t.album.as_ref().filter(|a| !a.is_empty()) {
            let first = t.artists.first().cloned().unwrap_or_default();
            let key = t.album_id.clone().unwrap_or_else(|| format!("{album}\u{0}{first}"));
            let a = albums.entry(key, || StatAlbum { name: album.clone(), id: t.album_id.clone(), cover: t.cover.clone(), artist: first.clone() });
            a.plays += 1;
            a.secs += l.secs;
            if a.item.cover.is_none() {
                a.item.cover = t.cover.clone();
            }
        }
    }
    // Streaks over local calendar days.
    let (mut longest, mut run) = (0u32, 0u32);
    let mut prev: Option<chrono::NaiveDate> = None;
    for k in days.keys() {
        run = match prev {
            Some(p) if (*k - p).num_days() == 1 => run + 1,
            _ => 1,
        };
        longest = longest.max(run);
        prev = Some(*k);
    }
    let mut current = 0;
    let mut cur = Local::now().date_naive();
    if !days.contains_key(&cur) {
        cur = cur.pred_opt().unwrap_or(cur);
    }
    while days.contains_key(&cur) {
        current += 1;
        cur = match cur.pred_opt() {
            Some(c) => c,
            None => break,
        };
    }
    // First day (in insertion order) with the most seconds wins ties.
    let mut busiest: Option<(chrono::NaiveDate, f64)> = None;
    for k in day_order {
        let s = days[&k];
        if busiest.map(|b| s > b.1).unwrap_or(true) {
            busiest = Some((k, s));
        }
    }
    let n_tracks = tracks.v.len();
    let n_artists = artists.v.len();
    Summary {
        plays: listens.len() as u64,
        secs,
        tracks: n_tracks,
        artists: n_artists,
        top_tracks: tracks.rank(10),
        top_artists: artists.rank(10),
        top_albums: albums.rank(6),
        by_hour,
        by_day,
        longest_streak: longest,
        current_streak: current,
        busiest_day: busiest,
    }
}

/// `fmtListen`: "3 h 12 min", "45 min".
pub fn fmt_listen(secs: f64) -> String {
    let m = (secs / 60.).round() as i64;
    if m < 60 {
        return format!("{m} min");
    }
    let h = m / 60;
    if m % 60 != 0 {
        format!("{h} h {} min", m % 60)
    } else {
        format!("{h} h")
    }
}

/// `toLocaleString()` for counts (en-US grouping).
pub fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn streak_label(longest: u32, current: u32) -> String {
    if current > 1 {
        format!("{longest} · {current} now")
    } else {
        longest.to_string()
    }
}

pub const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

pub struct StatsState {
    pub range: StatsRange,
    pub listens: Option<Vec<Listen>>,
    pub summary: Option<Rc<Summary>>,
    pub error: String,
    pub confirm_clear: bool,
    pub wrapped_open: bool,
    pub feat_hover: bool,
    /// Real artist portraits keyed by channel id (`tarn.artistCovers.v1`).
    pub artist_covers: HashMap<String, String>,
    pub cover_gen: u64,
    pub load_gen: u64,
}

const COVER_CACHE_KEY: &str = "artistCovers.v1";

impl Default for StatsState {
    fn default() -> Self {
        Self {
            range: StatsRange::Month,
            listens: None,
            summary: None,
            error: String::new(),
            confirm_clear: false,
            wrapped_open: false,
            feat_hover: false,
            artist_covers: crate::store::get(COVER_CACHE_KEY).unwrap_or_default(),
            cover_gen: 0,
            load_gen: 0,
        }
    }
}

impl StatsState {
    pub fn artist_cover_of(&self, a: &StatArtist) -> Option<String> {
        if let Some(c) = a.id.as_ref().and_then(|id| self.artist_covers.get(id)) {
            return Some(c.clone());
        }
        a.cover.clone()
    }
    fn save_covers(&self) {
        let mut v: Vec<(&String, &String)> = self.artist_covers.iter().collect();
        if v.len() > 200 {
            v.truncate(200);
        }
        let m: HashMap<&String, &String> = v.into_iter().collect();
        crate::store::set(COVER_CACHE_KEY, &m);
    }
}

/// SVG radial gradient overlay (GPUI only draws linear gradients). `w`/`h`
/// are the ellipse radii as fractions of the box, `(cx, cy)` its centre.
fn radial_svg(rgb: [u8; 3], cx: f32, cy: f32, rw: f32, rh: f32, stops: &[(f32, f32)]) -> Arc<gpui::Image> {
    thread_local!(static C: std::cell::RefCell<HashMap<String, Arc<gpui::Image>>> = std::cell::RefCell::new(HashMap::new()));
    let col = format!("rgb({},{},{})", rgb[0], rgb[1], rgb[2]);
    let st: String = stops.iter().map(|(o, a)| format!(r#"<stop offset="{o}" stop-color="{col}" stop-opacity="{a}"/>"#)).collect();
    let (x, y) = (cx * 400., cy * 120.);
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="120" viewBox="0 0 400 120" preserveAspectRatio="none"><defs><radialGradient id="g" gradientUnits="userSpaceOnUse" cx="0" cy="0" r="1" gradientTransform="translate({x} {y}) scale({} {})">{st}</radialGradient></defs><rect width="400" height="120" fill="url(#g)"/></svg>"#,
        rw * 400.,
        rh * 120.
    );
    C.with(|c| c.borrow_mut().entry(svg.clone()).or_insert_with(|| Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Svg, svg.into_bytes()))).clone())
}

/// CSS radial-gradient ellipse size for `farthest-corner`-less explicit
/// `W% H%` radii is just those percentages.
fn transparent_of(c: gpui::Hsla) -> gpui::Hsla {
    gpui::Hsla { a: 0., ..c }
}

impl Tarn {
    /// Mounting `<Stats>`: fresh component state, then `load()`.
    pub fn open_stats(&mut self, cx: &mut Context<Self>) {
        let covers = std::mem::take(&mut self.stats.artist_covers);
        self.stats = StatsState { artist_covers: covers, ..Default::default() };
        self.load_stats(cx);
    }

    pub fn load_stats(&mut self, cx: &mut Context<Self>) {
        self.stats.error.clear();
        self.stats.load_gen += 1;
        let gen = self.stats.load_gen;
        let since = self.stats.range.start().max(0);
        self.call::<Vec<Listen>>("get_listens", json!({ "since": since }), cx, move |this, r, cx| {
            if this.stats.load_gen != gen {
                return;
            }
            let l = match r {
                Ok(l) => l,
                Err(e) => {
                    this.stats.error = e;
                    vec![]
                }
            };
            let s = Rc::new(summarize(&l));
            this.stats.listens = Some(l);
            this.stats.summary = Some(s.clone());
            if s.plays > 0 {
                this.enrich_artist_covers(s, cx);
            }
            cx.notify();
        });
    }

    /// Prefer channel portraits over the first track's album / video thumb.
    fn enrich_artist_covers(&mut self, s: Rc<Summary>, cx: &mut Context<Self>) {
        self.stats.cover_gen += 1;
        let gen = self.stats.cover_gen;
        let need: Vec<StatArtist> = s.top_artists.iter().map(|a| a.item.clone()).filter(|a| a.id.as_ref().map(|id| !self.stats.artist_covers.contains_key(id)).unwrap_or(false)).collect();
        if need.is_empty() {
            return;
        }
        let need2 = need.clone();
        self.call::<Option<Library>>("get_library_cached", json!({}), cx, move |this, r, cx| {
            let then = move |this: &mut Tarn, lib: Option<Library>, cx: &mut Context<Tarn>| {
                if this.stats.cover_gen != gen {
                    return;
                }
                if let Some(lib) = lib {
                    let mut hit = false;
                    for a in &need2 {
                        let id = a.id.clone().unwrap_or_default();
                        if let Some(c) = lib.artists.iter().find(|x| x.id == id && x.cover.is_some()).and_then(|x| x.cover.clone()) {
                            this.stats.artist_covers.insert(id, c);
                            hit = true;
                        }
                    }
                    if hit {
                        this.stats.save_covers();
                        cx.notify();
                    }
                }
                let still: Vec<StatArtist> = need2.iter().filter(|a| a.id.as_ref().map(|id| !this.stats.artist_covers.contains_key(id)).unwrap_or(false)).cloned().collect();
                for a in still {
                    let id = a.id.clone().unwrap_or_default();
                    let name = a.name.clone();
                    this.call::<Option<String>>("get_artist_cover", json!({ "id": id }), cx, move |this, r, cx| {
                        let cover = r.ok().flatten();
                        let done = move |this: &mut Tarn, cover: Option<String>, cx: &mut Context<Tarn>| {
                            if this.stats.cover_gen != gen {
                                return;
                            }
                            if let Some(c) = cover {
                                this.stats.artist_covers.insert(id.clone(), c);
                                this.stats.save_covers();
                                cx.notify();
                            }
                        };
                        if cover.is_some() || name.is_empty() {
                            done(this, cover, cx);
                        } else {
                            let lname = name.to_lowercase();
                            this.call::<SearchResults>("search_all", json!({ "query": name }), cx, move |this, r, cx| {
                                let c = r.ok().and_then(|res| {
                                    res.artists
                                        .iter()
                                        .find(|x| x.cover.is_some() && x.name.to_lowercase() == lname)
                                        .or_else(|| res.artists.iter().find(|x| x.cover.is_some()))
                                        .and_then(|x| x.cover.clone())
                                });
                                done(this, c, cx);
                            });
                        }
                    });
                }
            };
            match r {
                Ok(Some(l)) => then(this, Some(l), cx),
                _ => {
                    // `libraryCached() ?? libraryLite()`
                    this.call::<Option<Library>>("get_library_lite", json!({}), cx, move |this, r, cx| then(this, r.ok().flatten(), cx));
                }
            }
        });
    }

    fn clear_listens(&mut self, cx: &mut Context<Self>) {
        if !self.stats.confirm_clear {
            self.stats.confirm_clear = true;
            self.after(3000, cx, |this, cx| {
                this.stats.confirm_clear = false;
                cx.notify();
            });
            cx.notify();
            return;
        }
        self.stats.confirm_clear = false;
        self.call::<serde_json::Value>("clear_listens", json!({}), cx, |this, _, cx| this.load_stats(cx));
    }

    pub fn wrapped_title(&self) -> String {
        if self.stats.range == StatsRange::Year {
            trf("Your {year} Wrapped", &[("year", &Local::now().year().to_string())])
        } else {
            tr("Your Wrapped")
        }
    }

    pub fn main_w(&self) -> f32 {
        // The side panel takes its share (358 with the floating look).
        self.win_w - crate::shell::SIDE - if self.pnl.vis { 360. } else { 0. }
    }

    pub fn render_stats(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = ui::theme(cx);
        let s = self.stats.summary.clone();
        let enabled = self.settings.listening_stats;

        // ---- .st-head
        let mut ranges = div().flex().gap(px(2.)).p(px(3.)).rounded_full().bg(t.bg_elev).border_1().border_color(t.line);
        for r in StatsRange::ALL {
            let on = self.stats.range == r;
            let (tx, ac, afg) = (t.text, t.accent, t.accent_fg);
            let mut b = div()
                .id(SharedString::from(format!("st-r-{r:?}")))
                .px(px(13.))
                .py(px(7.))
                .rounded_full()
                .child(ui::txt(12.5, 20., 500., if on { afg } else { t.text_2 }).child(tr(r.label())))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.stats.range != r {
                        this.stats.range = r;
                        this.load_stats(cx);
                    }
                }));
            b = if on { b.bg(ac) } else { b.hover(move |st| st.text_color(tx)) };
            let _ = tx;
            ranges = ranges.child(b);
        }
        let mut head_r = div().flex().flex_wrap().items_center().gap(px(10.)).child(ranges);
        if s.as_ref().map(|s| s.plays > 0).unwrap_or(false) {
            head_r = head_r.child(
                ui::text_btn_ex("st-wrapped", Some("PlayIcon"), self.wrapped_title(), BtnStyle::Ghost, true, &t).on_click(cx.listener(|this, _, window, cx| this.open_wrapped(window, cx))),
            );
        }
        let head = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(16.))
            .child(div().min_w_0().child(ui::spaced(tr("Your stats"), 28., 36., 700., t.text, -0.025, cx)))
            .child(head_r);
        let mut col = div().flex().flex_col().gap(px(36.)).pb(px(40.)).w_full().child(head);

        let empty_box = |t: &Theme| {
            div().flex().flex_wrap().items_center().justify_between().gap(px(14.)).p(px(28.)).rounded(px(14.)).bg(t.bg_elev).border_1().border_color(t.line)
        };
        if !enabled {
            col = col.child(
                empty_box(&t)
                    .child(ui::para(tr("Listening stats are off, so nothing new is recorded."), 14., 20., 400., t.text_2))
                    .child(ui::text_btn("st-on", tr("Turn on"), BtnStyle::Primary, false, &t).on_click(cx.listener(|this, _, _, cx| {
                        this.settings.listening_stats = true;
                        this.save_settings(cx);
                        cx.notify();
                    }))),
            );
        }

        if !self.stats.error.is_empty() {
            col = col.child(empty_box(&t).child(ui::para(format!("Couldn't read your history: {}", self.stats.error), 14., 20., 400., t.text_2)));
        } else if let Some(s) = s.clone() {
            if s.plays == 0 {
                col = col.child(empty_box(&t).child(ui::para(tr("No listens in this period yet. Songs count after 30 seconds (or half of a short song)."), 14., 20., 400., t.text_2)));
            } else {
                col = col.child(self.st_hero(&s, &t, cx));
                col = col.child(self.st_lists(&s, &t, cx));
                if !s.top_albums.is_empty() {
                    col = col.child(self.st_albums(&s, &t, cx));
                }
                col = col.child(self.st_charts(&s, &t, cx));
            }
        }

        let label = if self.stats.confirm_clear { tr("Click again to delete all history") } else { tr("Clear history") };
        let ac = t.accent;
        col = col.child(
            div()
                .flex()
                .items_center()
                .child(ui::txt(12., 20., 400., t.text_3).child(tr("Stored only on this device.")))
                .child(
                    div()
                        .id("st-clear")
                        .ml(px(8. + 6.))
                        .cursor_pointer()
                        .child(ui::txt(12., 20., 400., ac).child(label))
                        .on_click(cx.listener(|this, _, _, cx| this.clear_listens(cx))),
                ),
        );
        col.into_any_element()
    }

    fn st_hero(&mut self, s: &Summary, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let top = s.top_artists.first().cloned();
        let top_cover = top.as_ref().and_then(|a| self.stats.artist_cover_of(&a.item));
        let mw = self.main_w();
        let w_out = (mw - 64.).max(0.);
        let wp = (w_out - 2.).max(0.);
        let mut hero = div()
            .relative()
            .overflow_hidden()
            .rounded(px(20.))
            .pt(px(28.))
            .px(px(30.))
            .pb(px(22.))
            .bg(t.bg_elev)
            .border_1()
            .border_color(t.line)
            .flex()
            .flex_col()
            .gap(px(26.));
        let elev = t.bg_elev;
        let rgb = {
            let c: gpui::Rgba = elev.into();
            [(c.r * 255.).round() as u8, (c.g * 255.).round() as u8, (c.b * 255.).round() as u8]
        };
        if let Some(src) = top_cover.as_deref() {
            // .st-hero-art: inset -8% -4% auto auto; width min(52%, 420px);
            // translate(8%, -12%); blur(48px) saturate(1.25); opacity .42
            let size = (0.52 * wp).min(420.);
            let left = wp - size + 0.04 * wp + 0.08 * size;
            let covers = cx.global::<Covers>().clone();
            if let CoverState::Ready(p) = covers.blurred(src, size, 48., 1.25, cx) {
                let pad = 3. * 48.;
                hero = hero.child(
                    div()
                        .absolute()
                        .left(px(left - pad))
                        .top(relative(-0.08))
                        .mt(px(-0.12 * size - pad))
                        .size(px(size + 2. * pad))
                        .opacity(0.42)
                        .child(gpui::img(p.to_path_buf()).size_full()),
                );
            }
            // .st-hero.has-art .st-hero-shade
            hero = hero.child(div().absolute().inset_0().bg(gpui::linear_gradient(
                100.,
                gpui::linear_color_stop(mix(elev, transparent_of(elev), 0.92), 0.32),
                gpui::linear_color_stop(transparent_of(elev), 0.72),
            )));
            hero = hero.child(gpui::img(radial_svg(rgb, 1., 0., 0.8, 1., &[(0.2, 0.), (0.78, 1.)])).absolute().inset_0().size_full().object_fit(gpui::ObjectFit::Fill));
        } else {
            hero = hero.child(div().absolute().inset_0().bg(gpui::linear_gradient(105., gpui::linear_color_stop(elev, 0.38), gpui::linear_color_stop(transparent_of(elev), 0.78))));
            hero = hero.child(gpui::img(radial_svg(t.accent_rgb, 0., 0., 0.9, 1.2, &[(0., 0.22), (0.55, 0.)])).absolute().inset_0().size_full().object_fit(gpui::ObjectFit::Fill));
        }

        // .st-hero-main
        let vw = self.win_w;
        // Smaller next to an open side panel, or it runs into the artist.
        let n_size = (0.058 * vw).min(0.07 * w_out).clamp(32., 64.);
        let big = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .min_w_0()
            .child(ui::spaced(fmt_listen(s.secs), n_size, n_size, 800., t.text, -0.04, cx))
            .child(ui::txt(15., 20., 500., t.text_2).mt(px(4.)).child(tr("listened")));
        let mut right = div().flex().justify_end().min_w_0().flex_basis(px(0.)).flex_grow(1.);
        if let Some(a) = top.clone() {
            let id = a.item.id.clone();
            let ring = mix(t.text, transparent_of(t.text), 0.12);
            let ph = mix(t.bg, t.bg_elev, 0.7);
            let art = div()
                .id("st-feat-art")
                .flex_none()
                .size(px(132.))
                .rounded_full()
                .border_2()
                .border_color(ring)
                .shadow(vec![ui::shadow(0., 18., 48., crate::theme::black_a(0.45))])
                .child(div().size(px(128.)).rounded_full().bg(ph).child(ui::cover(CoverOpts { src: top_cover.as_deref(), w: 128., h: 128., radius: 64., round: true, video_id: None }, cx)));
            let id2 = id.clone();
            let art = if let Some(id) = id.clone() { art.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| this.go_artist(&id, cx))) } else { art };
            let fsize = (0.03 * vw).clamp(22., 30.);
            let ac = t.accent;
            let hov = self.stats.feat_hover && id.is_some();
            let mut name = div()
                .id("st-feat-name")
                .min_w_0()
                .on_hover(cx.listener(|this, h: &bool, _, cx| {
                    this.stats.feat_hover = *h;
                    cx.notify();
                }))
                .child(ui::spaced(a.item.name.clone(), fsize, fsize * 1.15, 750., if hov { ac } else { t.text }, -0.03, cx));
            if let Some(id) = id2 {
                name = name.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| this.go_artist(&id, cx)));
            }
            let meta = format!("{} · {}", trf("{n} plays", &[("n", &a.plays.to_string())]), fmt_listen(a.secs));
            right = right.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(18.))
                    .min_w_0()
                    .child(art)
                    .child(div().flex().flex_col().gap(px(4.)).min_w_0().child(name).child(ui::txt(13., 20., 400., t.text_2).child(meta))),
            );
        }
        let main = div()
            .relative()
            .flex()
            .items_end()
            .gap(px(36.))
            .child(div().min_w_0().flex_basis(px(0.)).flex_grow(1.1).child(big))
            .child(right);
        hero = hero.child(main);

        // .st-kpis
        let kpi = |b: String, l: String, cx: &mut Context<Self>| {
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .min_w_0()
                .flex_basis(px(0.))
                .flex_grow(1.)
                .child(ui::spaced(b, 22., 25.3, 700., t.text, -0.02, cx))
                .child(ui::txt(12., 20., 400., t.text_3).child(l))
        };
        let kpis = div()
            .relative()
            .flex()
            .gap(px(18.))
            .pt(px(16.))
            .border_t_1()
            .border_color(t.line)
            .child(kpi(group(s.plays), tr("plays"), cx))
            .child(kpi(group(s.tracks as u64), tr("songs"), cx))
            .child(kpi(group(s.artists as u64), tr("artists"), cx))
            .child(kpi(streak_label(s.longest_streak, s.current_streak), tr("day streak"), cx));
        hero = hero.child(kpis);
        if top_cover.is_some() {
            // GPUI clips overflow to a rectangle: mask the rounded corners the
            // art bleeds into and draw the border above it (CSS clips to the
            // padding box, under the border).
            let bg = {
                let c: gpui::Rgba = t.bg.into();
                format!("rgb({},{},{})", (c.r * 255.).round(), (c.g * 255.).round(), (c.b * 255.).round())
            };
            let corner = |rot: u32| {
                let svg = format!(
                    r#"<svg xmlns="http://www.w3.org/2000/svg" width="21" height="21" viewBox="0 0 21 21"><g transform="rotate({rot} 10.5 10.5)"><path d="M0 0H21V21H20.5A20.5 20.5 0 0 0 0 0.5Z" fill="{bg}"/></g></svg>"#
                );
                gpui::img(Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Svg, svg.into_bytes()))).size(px(21.)).absolute()
            };
            hero = hero
                .child(corner(0).top(px(-1.)).right(px(-1.)))
                .child(corner(90).bottom(px(-1.)).right(px(-1.)))
                .child(div().absolute().top(px(-1.)).left(px(-1.)).right(px(-1.)).bottom(px(-1.)).rounded(px(20.)).border_1().border_color(t.line));
        }
        let gen = self.stats.load_gen;
        hero.with_animation(SharedString::from(format!("st-in-{gen}")), Animation::new(Duration::from_millis(420)).with_easing(gpui::ease_out_quint()), |d, p| {
            d.opacity(p).top(px(8. * (1. - p)))
        })
        .into_any_element()
    }

    /// `.st-cols`: 2 columns when both fit at 300px (auto-fit), else 1.
    fn st_cols(&self, a: AnyElement, b: AnyElement) -> AnyElement {
        let w = self.main_w() - 64.;
        if w >= 300. * 2. + 40. {
            div().flex().gap(px(40.)).child(div().flex_basis(px(0.)).flex_grow(1.).min_w_0().child(a)).child(div().flex_basis(px(0.)).flex_grow(1.).min_w_0().child(b)).into_any_element()
        } else {
            div().flex().flex_col().gap(px(32.)).child(a).child(b).into_any_element()
        }
    }

    fn st_row(&self, id: String, top: bool, rank: usize, cover: AnyElement, title: String, meta: Option<String>, cnt: String, t: &Theme) -> gpui::Stateful<gpui::Div> {
        let hov = t.bg_hover;
        let mut txt = div().flex().flex_col().gap(px(2.)).min_w_0().flex_1().child(ui::one_line(ui::txt(14., 20., 550., t.text)).child(title));
        if let Some(m) = meta {
            txt = txt.child(ui::one_line(ui::txt(12., 16., 400., t.text_3)).child(m));
        }
        div()
            .id(SharedString::from(id))
            .flex()
            .items_center()
            .gap(px(12.))
            .w_full()
            .py(px(8.))
            .px(px(10.))
            .ml(px(-10.))
            .rounded(px(10.))
            .hover(move |s| s.bg(hov))
            .child(div().w(px(28.)).flex_none().flex().justify_end().child(ui::txt(13., 20., 600., if top { t.accent } else { t.text_3 }).child(rank.to_string())))
            .child(cover)
            .child(txt)
            .child(div().flex_none().pl(px(8.)).child(ui::txt(12.5, 20., 550., t.text_2).child(cnt)))
    }

    fn st_lists(&mut self, s: &Summary, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let title = |s: String, cx: &mut Context<Self>| div().mb(px(14.)).child(ui::spaced(s, 22., 28., 650., t.text, -0.02, cx));
        let all: Rc<Vec<Track>> = Rc::new(s.top_tracks.iter().map(|x| x.item.clone()).collect());
        let mut songs = div().flex().flex_col();
        for (i, r) in s.top_tracks.iter().enumerate() {
            let cov = ui::cover(CoverOpts { src: r.item.cover.as_deref(), w: 44., h: 44., radius: 0., round: false, video_id: Some(&r.item.id) }, cx);
            let all = all.clone();
            songs = songs.child(
                self.st_row(format!("st-s{i}"), i == 0, i + 1, cov, r.item.title.clone(), Some(r.item.artists.join(", ")), format!("{}×", r.plays), t)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.play_tracks(&all, i, None, cx))),
            );
        }
        let a = div().child(title(tr("Top songs"), cx)).child(songs).into_any_element();
        let mut arts = div().flex().flex_col();
        let ph = mix(t.bg, t.bg_elev, 0.7);
        for (i, r) in s.top_artists.iter().enumerate() {
            let src = self.stats.artist_cover_of(&r.item);
            let cov = div().flex_none().size(px(44.)).rounded_full().bg(ph).child(ui::cover(CoverOpts { src: src.as_deref(), w: 44., h: 44., radius: 22., round: true, video_id: None }, cx)).into_any_element();
            let mut row = self.st_row(format!("st-a{i}"), i == 0, i + 1, cov, r.item.name.clone(), None, fmt_listen(r.secs), t);
            if let Some(id) = r.item.id.clone() {
                row = row.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| this.go_artist(&id, cx)));
            }
            arts = arts.child(row);
        }
        let b = div().child(title(tr("Top artists"), cx)).child(arts).into_any_element();
        self.st_cols(a, b)
    }

    fn st_albums(&mut self, s: &Summary, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let w = self.main_w() - 64.;
        let n = (((w + 16.) / (132. + 16.)).floor() as usize).max(1);
        let cw = (w - 16. * (n as f32 - 1.)) / n as f32;
        let mut grid = div().flex().flex_wrap().gap_x(px(16.)).gap_y(px(18.));
        for (i, r) in s.top_albums.iter().enumerate() {
            let ac = t.accent;
            let mut cell = div()
                .id(SharedString::from(format!("st-al{i}")))
                .group("st-album")
                .flex()
                .flex_col()
                .gap(px(8.))
                .w(px(cw))
                .min_w_0()
                .child(
                    div()
                        .size(px(140.))
                        .rounded(px(10.))
                        .overflow_hidden()
                        .shadow(vec![ui::shadow(0., 10., 28., crate::theme::black_a(0.35))])
                        .child(ui::cover(CoverOpts { src: r.item.cover.as_deref(), w: 140., h: 140., radius: 10., round: false, video_id: None }, cx)),
                )
                .child(ui::one_line(ui::txt(13., 20., 550., t.text)).group_hover("st-album", move |s| s.text_color(ac)).child(r.item.name.clone()))
                .child(ui::one_line(ui::txt(12., 16., 400., t.text_3)).child(format!("{} · {}", r.item.artist, trf("{n} plays", &[("n", &r.plays.to_string())]))));
            if let Some(id) = r.item.id.clone() {
                cell = cell.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| this.go(View::Album { album_id: id.clone() }, cx)));
            } else {
                cell = cell.group("");
            }
            grid = grid.child(cell);
        }
        div().child(div().mb(px(16.)).child(ui::spaced(tr("Top albums"), 22., 28., 650., t.text, -0.02, cx))).child(grid).into_any_element()
    }

    fn st_charts(&mut self, s: &Summary, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let bar_c = mix(t.accent, t.text_3, 0.55);
        let box_bg = mix(t.bg_elev, transparent_of(t.bg_elev), 0.8);
        let hour_max = s.by_hour.iter().cloned().fold(1f64, f64::max);
        let day_max = s.by_day.iter().cloned().fold(1f64, f64::max);
        let frame = |h: f32, gap: f32, pb: f32| {
            div().flex().items_end().gap(px(gap)).h(px(h)).pt(px(12.)).px(px(10.)).pb(px(pb)).rounded(px(14.)).bg(box_bg).border_1().border_color(t.line)
        };
        // hours: content 128 - 2 - 12 = 114
        let mut hours = frame(128., 3., 0.);
        for (h, v) in s.by_hour.iter().enumerate() {
            let peak = *v == hour_max && *v > 0.;
            let ih = ((*v / hour_max) as f32 * 114.).max(2.);
            hours = hours.child(
                div()
                    .id(SharedString::from(format!("st-h{h}")))
                    .flex_basis(px(0.))
                    .flex_grow(1.)
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .justify_end()
                    .tooltip(ui::tooltip(format!("{h}:00 · {}", fmt_listen(*v))))
                    .child(div().w_full().h(px(ih)).rounded_tl(px(4.)).rounded_tr(px(4.)).rounded_bl(px(1.)).rounded_br(px(1.)).bg(if peak { t.accent } else { bar_c })),
            );
        }
        let axis = div().flex().justify_between().mt(px(8.)).px(px(4.)).children(["0", "6", "12", "18", "23"].map(|x| ui::txt(11., 20., 400., t.text_3).child(x)));
        let a = div()
            .child(div().mb(px(16.)).child(ui::spaced(tr("When you listen"), 22., 28., 650., t.text, -0.02, cx)))
            .child(hours)
            .child(axis)
            .into_any_element();
        // days: content 148 - 2 - 12 - 10 = 124, label 20 + gap 6 => bar <= 98
        let mut days = frame(148., 8., 10.);
        for (d, v) in s.by_day.iter().enumerate() {
            let peak = *v == day_max && *v > 0.;
            let ih = ((*v / day_max) as f32 * 124.).clamp(2., 98.);
            days = days.child(
                div()
                    .id(SharedString::from(format!("st-d{d}")))
                    .flex_basis(px(0.))
                    .flex_grow(1.)
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .justify_end()
                    .items_center()
                    .gap(px(6.))
                    .tooltip(ui::tooltip(format!("{} · {}", DAYS[d], fmt_listen(*v))))
                    .child(div().w_full().h(px(ih)).rounded_tl(px(4.)).rounded_tr(px(4.)).rounded_bl(px(1.)).rounded_br(px(1.)).bg(if peak { t.accent } else { bar_c }))
                    .child(ui::txt(11., 20., 500., t.text_3).child(DAYS[d])),
            );
        }
        let mut b = div().child(div().mb(px(16.)).child(ui::spaced(tr("By weekday"), 22., 28., 650., t.text, -0.02, cx))).child(days);
        if let Some((date, secs)) = s.busiest_day {
            b = b.child(ui::txt(12.5, 20., 400., t.text_2).mt(px(12.)).child(format!("{}: {} · {}", tr("Biggest day"), date.format("%A, %B %-d"), fmt_listen(secs))));
        }
        let _ = icon;
        self.st_cols(a, b.into_any_element())
    }
}
