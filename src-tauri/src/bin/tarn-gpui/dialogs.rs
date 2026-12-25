//! Modal dialogs: NewPlaylist.svelte, EditPlaylist.svelte, ImportPlaylist.svelte.

use std::rc::Rc;
use std::time::Instant;

use gpui::{canvas, div, fill, point, prelude::*, px, size, AnyElement, Bounds, Context, Entity, FocusHandle, KeyDownEvent, MouseButton, SharedString, StyledText, TextRun, Window};
use serde_json::json;
use tarn_lib::models::{Library, PlaylistCard, Track};

use crate::app::{Tarn, View};
use crate::applelib;
use crate::i18n::{tr, trf};
use crate::input::{InputEvent, TextInput};
use crate::theme::{hex, rgba8, Theme};
use crate::ui::{self, icon, BtnStyle};

pub enum Dialog {
    /// NewPlaylist.svelte; `add` is a videoId to add once created.
    NewPlaylist(NewPl),
    ImportPlaylist(Imp),
    /// EditPlaylist.svelte.
    EditPlaylist(EditPl),
    /// `window.prompt()`: one text field, OK / Cancel.
    Prompt(PromptDlg),
    /// The alarm: set it, or it is ringing.
    Alarm,
    /// The voice of a song over the music of another.
    Mash,
    /// A piece of a song for the phone.
    Ring,
    /// Songs on the beat of one's steps.
    Run,
    /// Listening for a hummed song.
    Hum,
}

pub type PromptCb = Rc<dyn Fn(&mut Tarn, String, &mut Context<Tarn>)>;

pub struct PromptDlg {
    pub title: String,
    pub cb: PromptCb,
}

pub struct NewPl {
    pub add: Option<String>,
    pub privacy: String,
}

#[derive(Clone, Debug)]
pub struct EditPl {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub privacy: Option<String>,
    pub cover: Option<String>,
    pub covers: Vec<String>,
    pub vis: Option<String>,
    pub busy: bool,
    pub err: String,
    pub confirm_delete: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub enum ImpPhase {
    Form,
    Running,
    Done,
}

pub struct Imp {
    pub phase: ImpPhase,
    pub pid: String,
    pub done: usize,
    pub added: usize,
    pub total: usize,
    pub missing: Vec<String>,
    pub error: String,
    pub cancelled: bool,
    pub file: Option<String>,
    pub show_missing: bool,
    /// Playlists of an Apple Music .xml: name and "Artist - Title" lines.
    pub lists: Vec<(String, Vec<String>)>,
    pub list_at: usize,
}

/// Text fields the dialogs share, made once.
pub struct DialogUi {
    pub np_name: Entity<TextInput>,
    pub np_desc: Entity<TextInput>,
    pub ep_title: Entity<TextInput>,
    pub ep_desc: Entity<TextInput>,
    pub imp_name: Entity<TextInput>,
    pub imp_text: Entity<TextInput>,
    pub prompt: Entity<TextInput>,
    pub mash: Entity<TextInput>,
    /// The dialog box itself (keys when no field has focus).
    pub fh: FocusHandle,
    /// Field to focus on the next frame (`autofocus`).
    pub focus: Option<Entity<TextInput>>,
    pub focus_box: bool,
    /// `pendingPls`: optimistic playlists until the account lists them.
    pub pending: Vec<(PlaylistCard, Instant)>,
    pub pending_seq: u64,
}

const VIS: [(&str, &str, &str); 3] = [("PUBLIC", "Public", "Globe02Icon"), ("UNLISTED", "Unlisted", "Link01Icon"), ("PRIVATE", "Private", "SquareLock02Icon")];

// ---- playlistIo.ts parseImport ------------------------------------------------

pub struct ImportRow {
    pub title: String,
    pub artist: String,
    pub id: Option<String>,
}

fn split_rows(text: &str, delim: char) -> Vec<Vec<String>> {
    let mut rows = vec![];
    let mut row: Vec<String> = vec![];
    let mut cur = String::new();
    let mut quoted = false;
    let ch: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < ch.len() {
        let c = ch[i];
        if quoted {
            if c == '"' {
                if ch.get(i + 1) == Some(&'"') {
                    cur.push('"');
                    i += 1;
                } else {
                    quoted = false;
                }
            } else {
                cur.push(c);
            }
        } else if c == '"' && cur.trim().is_empty() {
            // Only at the start of a cell: `Blue (12" mix)` isn't quoted.
            quoted = true;
        } else if c == delim {
            row.push(std::mem::take(&mut cur));
        } else if c == '\n' || c == '\r' {
            if c == '\r' && ch.get(i + 1) == Some(&'\n') {
                i += 1;
            }
            row.push(std::mem::take(&mut cur));
            if row.iter().any(|x| !x.trim().is_empty()) {
                rows.push(std::mem::take(&mut row));
            }
            row.clear();
        } else {
            cur.push(c);
        }
        i += 1;
    }
    row.push(cur);
    if row.iter().any(|x| !x.trim().is_empty()) {
        rows.push(row);
    }
    rows
}

fn is_video_id(s: &str) -> bool {
    s.len() == 11 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

pub fn parse_import(text: &str) -> Vec<ImportRow> {
    let clean = text.trim_start_matches('\u{feff}').trim();
    if clean.is_empty() {
        return vec![];
    }
    let first = clean.split('\n').next().unwrap_or("").trim_end_matches('\r');
    let mut counts: Vec<(char, usize)> = [',', ';', '\t'].iter().map(|d| (*d, first.matches(*d).count())).collect();
    counts.sort_by(|a, b| b.1.cmp(&a.1));
    let delim = if counts[0].1 > 0 { counts[0].0 } else { ',' };
    let rows = split_rows(clean, delim);
    if rows.is_empty() {
        return vec![];
    }
    let header: Vec<String> = rows[0].iter().map(|h| h.trim().to_lowercase()).collect();
    let col = |names: &[&str]| -> Option<usize> {
        for n in names {
            if let Some(i) = header.iter().position(|h| h == n) {
                return Some(i);
            }
        }
        for n in names {
            if let Some(i) = header.iter().position(|h| h.starts_with(n) && !h.split(|c: char| !c.is_alphanumeric()).any(|w| w == "uri" || w == "url" || w == "id")) {
                return Some(i);
            }
        }
        None
    };
    let ti = col(&["title", "track name", "song", "name", "track", "nume", "titlu"]);
    // "nume"/"titlu"/"interpret": Apple's exports translate their headers.
    let ai = col(&["artist", "artist name(s)", "artist name", "artists", "interpret"]);
    let ii = col(&["video id", "videoid", "id"]);
    if let Some(ti) = ti.filter(|_| ai.is_some() || ii.is_some()) {
        let mut out = vec![];
        for r in rows.iter().skip(1) {
            let title = r.get(ti).map(|s| s.trim().to_string()).unwrap_or_default();
            let artist = ai.and_then(|a| r.get(a)).map(|s| s.split([';', ',']).next().unwrap_or("").trim().to_string()).unwrap_or_default();
            let raw = ii.and_then(|i| r.get(i)).map(|s| s.trim().to_string()).unwrap_or_default();
            if title.is_empty() && raw.is_empty() {
                continue;
            }
            out.push(ImportRow { title, artist, id: is_video_id(&raw).then_some(raw) });
        }
        return out;
    }
    clean
        .split('\n')
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .map(|l| {
            // /^(.+?)\s+[-–—]\s+(.+)$/
            let mut hit = None;
            for (i, c) in l.char_indices() {
                if (c == '-' || c == '–' || c == '—') && i > 0 {
                    let before = &l[..i];
                    let after = &l[i + c.len_utf8()..];
                    if before.ends_with(char::is_whitespace) && after.starts_with(char::is_whitespace) && !before.trim().is_empty() && !after.trim().is_empty() {
                        hit = Some((before.trim().to_string(), after.trim().to_string()));
                        break;
                    }
                }
            }
            match hit {
                Some((a, t)) => ImportRow { artist: a, title: t, id: None },
                None => ImportRow { artist: String::new(), title: l.to_string(), id: None },
            }
        })
        .collect()
}

// ---- pieces ------------------------------------------------------------------

/// `.np-in` / `.ep-in` / `.in` around a [`TextInput`]. `ring`: WebKit's
/// focus outline (2px rgb(47,110,186) outside the border).
#[allow(clippy::too_many_arguments)]
pub(crate) fn field(input: &Entity<TextInput>, focused: bool, py: f32, px_: f32, bg: gpui::Hsla, border: gpui::Hsla, focus_border: Option<gpui::Hsla>, grip: bool) -> gpui::Div {
    let ring = focused && focus_border.is_none();
    let bc = match focus_border {
        Some(f) if focused => f,
        _ => border,
    };
    let inner = div()
        .relative()
        .w_full()
        .flex()
        .py(px(py))
        .px(px(px_))
        .rounded(px(8.))
        .bg(bg)
        .border_1()
        .border_color(bc)
        .child(input.clone())
        .when(grip, |d| d.child(resize_grip()));
    div().w_full().relative().child(inner).when(ring, |d| {
        d.child(div().absolute().top(px(-2.)).left(px(-2.)).right(px(-2.)).bottom(px(-2.)).rounded(px(10.)).border_2().border_color(rgba8(47, 110, 186, 1.)))
    })
}

/// The textarea's `resize: vertical` grip (two diagonal hairlines).
fn resize_grip() -> AnyElement {
    canvas(
        |_, _, _| {},
        |b: Bounds<gpui::Pixels>, _, window: &mut Window, _| {
            let (r, btm) = (b.right() - px(4.), b.bottom() - px(4.));
            let light = rgba8(169, 169, 168, 1.);
            let dark = rgba8(16, 16, 15, 1.);
            let dot = |x: gpui::Pixels, y: gpui::Pixels, c, w: &mut Window| w.paint_quad(fill(Bounds::new(point(x, y), size(px(1.), px(1.))), c));
            for i in 0..7 {
                dot(r - px(i as f32), btm - px(6. - i as f32), light, window);
                dot(r - px(i as f32) + px(1.), btm - px(6. - i as f32), dark, window);
            }
            for i in 0..3 {
                dot(r - px(i as f32), btm - px(2. - i as f32), light, window);
                dot(r - px(i as f32) + px(1.), btm - px(2. - i as f32), dark, window);
            }
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

/// `.np-seg button` / `.ep-seg button`.
fn seg_btn(id: String, label: &str, ico: &str, on: bool, t: &Theme) -> gpui::Stateful<gpui::Div> {
    let b = div()
        .id(SharedString::from(id))
        .flex()
        .items_center()
        .gap(px(6.))
        .py(px(6.))
        .px(px(11.))
        .rounded_full()
        .border_1()
        .text_size(px(13.))
        .line_height(px(20.))
        .font_family(ui::fam(13.))
        .cursor_pointer()
        .child(icon(ico, 15.))
        .child(tr(label));
    if on {
        b.bg(t.text).text_color(t.bg).border_color(gpui::transparent_black())
    } else {
        b.border_color(hex(0x444444)).text_color(t.text)
    }
}

fn h(text: String, size: f32, t: &Theme) -> gpui::Div {
    div().text_size(px(size)).line_height(px(20.)).font_weight(ui::fw(700.)).font_family(ui::fam(size)).text_color(t.text).child(text)
}

impl Tarn {
    pub fn init_dialogs(cx: &mut Context<Self>) -> DialogUi {
        let mk = |ph: String, multi: bool, rows: usize, size: f32, cx: &mut Context<Self>| {
            let e = cx.new(|cx| {
                let mut i = TextInput::new(ph, cx);
                i.font_size = size;
                i.line_height = 20.;
                i.multiline = multi;
                i.rows = rows;
                i.placeholder_color = hex(0xa9a9a9);
                i
            });
            let e2 = e.clone();
            cx.subscribe(&e, move |this: &mut Self, _, ev: &InputEvent, cx| this.dialog_input(&e2, ev, cx)).detach();
            e
        };
        DialogUi {
            // NewPlaylist mounts outside `.app`: `line-height: normal` there.
            np_name: {
                let e = mk(tr("Playlist name"), false, 1, 14., cx);
                e.update(cx, |i, _| i.line_height = 17.);
                e
            },
            np_desc: mk(tr("Description (optional)"), true, 2, 14., cx),
            ep_title: mk(String::new(), false, 1, 14., cx),
            ep_desc: mk(tr("Add a description"), true, 3, 14., cx),
            imp_name: mk(tr("Playlist name"), false, 1, 13., cx),
            imp_text: mk("Imran Khan - Imaginary\nTussin - Uber".into(), true, 9, 13., cx),
            prompt: mk(String::new(), false, 1, 14., cx),
            mash: mk(tr("Search a song"), false, 1, 13., cx),
            fh: cx.focus_handle(),
            focus: None,
            focus_box: false,
            pending: vec![],
            pending_seq: 0,
        }
    }

    fn dialog_input(&mut self, src: &Entity<TextInput>, ev: &InputEvent, cx: &mut Context<Self>) {
        match ev {
            InputEvent::Escape => self.dialog_escape(cx),
            InputEvent::Submit => {
                if matches!(self.dialog, Some(Dialog::NewPlaylist(_))) && *src == self.dlg.np_name {
                    self.np_submit(cx);
                } else if matches!(self.dialog, Some(Dialog::Prompt(_))) {
                    self.prompt_ok(cx);
                }
            }
            InputEvent::CtrlSubmit => {
                if matches!(self.dialog, Some(Dialog::EditPlaylist(_))) {
                    self.ep_save(cx);
                }
            }
            InputEvent::Changed(q) if *src == self.dlg.mash => self.mash_typed(q.trim().to_string(), cx),
            _ => cx.notify(),
        }
    }

    fn dialog_escape(&mut self, cx: &mut Context<Self>) {
        if !matches!(&self.dialog, Some(Dialog::ImportPlaylist(i)) if i.phase == ImpPhase::Running) {
            self.close_dialog(cx);
        }
    }

    pub fn close_dialog(&mut self, cx: &mut Context<Self>) {
        match self.dialog {
            Some(Dialog::Alarm) => self.alarm_quiet(cx),
            Some(Dialog::Ring) => self.ring_closed(cx),
            Some(Dialog::Hum) => self.hum_closed(cx),
            _ => {}
        }
        if self.dialog.take().is_some() {
            cx.notify();
        }
    }

    pub fn open_prompt(&mut self, title: String, value: String, cb: impl Fn(&mut Tarn, String, &mut Context<Tarn>) + 'static, cx: &mut Context<Self>) {
        self.close_menu(cx);
        self.dlg.prompt.update(cx, |i, cx| i.set_value(&value, cx));
        self.dlg.focus = Some(self.dlg.prompt.clone());
        self.dialog = Some(Dialog::Prompt(PromptDlg { title, cb: Rc::new(cb) }));
        cx.notify();
    }

    fn prompt_ok(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::Prompt(p)) = self.dialog.take() else { return };
        let v = self.dlg.prompt.read(cx).value().to_string();
        cx.notify();
        if !v.is_empty() {
            (p.cb)(self, v, cx);
        }
    }

    fn render_prompt(&mut self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(Dialog::Prompt(p)) = &self.dialog else { return div().into_any_element() };
        let title = p.title.clone();
        let f = self.dlg.prompt.clone();
        let ff = f.read(cx).is_focused(window);
        self.dlg_box(360., 20., t, cx)
            .child(h(title, 16., t).mb(px(12.)))
            .child(field(&f, ff, 10., 12., t.bg_active, hex(0x444444), None, false))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .mt(px(14.))
                    .child(ui::text_btn("pr-cancel", tr("Cancel"), BtnStyle::Ghost, false, t).on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx))))
                    .child(ui::text_btn("pr-ok", tr("OK"), BtnStyle::Primary, false, t).on_click(cx.listener(|this, _, _, cx| this.prompt_ok(cx)))),
            )
            .into_any_element()
    }

    pub fn open_new_playlist(&mut self, add: Option<String>, cx: &mut Context<Self>) {
        self.close_menu(cx);
        for e in [self.dlg.np_name.clone(), self.dlg.np_desc.clone()] {
            e.update(cx, |i, cx| i.set_value("", cx));
        }
        self.dlg.focus = Some(self.dlg.np_name.clone());
        self.dialog = Some(Dialog::NewPlaylist(NewPl { add, privacy: "PRIVATE".into() }));
        cx.notify();
    }

    /// `importOpen = true` (ImportPlaylist dialog).
    pub fn open_import(&mut self, cx: &mut Context<Self>) {
        self.close_menu(cx);
        for e in [self.dlg.imp_name.clone(), self.dlg.imp_text.clone()] {
            e.update(cx, |i, cx| i.set_value("", cx));
        }
        self.dlg.focus_box = true;
        self.dialog = Some(Dialog::ImportPlaylist(Imp {
            phase: ImpPhase::Form,
            pid: String::new(),
            done: 0,
            added: 0,
            total: 0,
            missing: vec![],
            error: String::new(),
            cancelled: false,
            file: None,
            show_missing: false,
            lists: vec![],
            list_at: 0,
        }));
        cx.notify();
    }

    /// `openEditPlaylist`: only for playlists this account made.
    pub fn open_edit_playlist(&mut self, id: String, name: String, cover: Option<String>, start_delete: bool, cx: &mut Context<Self>) {
        let bare = crate::ctxmenu::bare_id(&id).to_string();
        if self.need_account("playlist", cx) {
            return;
        }
        let known = self.pl_privacy.as_ref().filter(|p| p.id == bare).map(|p| p.value.clone());
        let b_outer = bare.clone();
        let go = move |this: &mut Self, privacy: Option<String>, cx: &mut Context<Self>| {
            let Some(privacy) = privacy else {
                this.info(tr("You can only edit playlists you made"), 2600, cx);
                return;
            };
            let open = this
                .collection
                .clone()
                .filter(|c| crate::ctxmenu::bare_id(c.playlist_id.as_deref().filter(|s| !s.is_empty()).unwrap_or(&c.id)) == bare);
            let card = this.library.as_ref().and_then(|l| l.playlists.iter().find(|p| crate::ctxmenu::bare_id(&p.id) == bare).cloned());
            let open_desc = open.as_ref().map(|c| c.description.clone());
            let b3 = bare.clone();
            let finish = move |this: &mut Self, description: Option<String>, cx: &mut Context<Self>| {
                let ed = EditPl {
                    id: bare.clone(),
                    name: open.as_ref().map(|c| c.name.clone()).filter(|s| !s.is_empty()).unwrap_or(name.clone()),
                    description,
                    privacy: Some(privacy.clone()),
                    cover: cover.clone().or(card.as_ref().and_then(|c| c.cover.clone())).or(open.as_ref().and_then(|c| c.cover.clone())),
                    covers: card.as_ref().map(|c| c.covers.clone()).unwrap_or_default(),
                    vis: Some(privacy.clone()),
                    busy: false,
                    err: String::new(),
                    confirm_delete: start_delete,
                };
                this.close_menu(cx);
                let (n, d) = (ed.name.clone(), ed.description.clone().unwrap_or_default());
                this.dlg.ep_title.update(cx, |i, cx| i.set_value(&n, cx));
                this.dlg.ep_desc.update(cx, |i, cx| i.set_value(&d, cx));
                if start_delete {
                    this.dlg.focus_box = true;
                } else {
                    this.dlg.focus = Some(this.dlg.ep_title.clone());
                }
                this.dialog = Some(Dialog::EditPlaylist(ed));
                cx.notify();
            };
            if let Some(desc) = open_desc {
                finish(this, desc, cx);
            } else {
                this.call::<tarn_lib::models::Collection>("get_playlist_head", json!({ "id": b3 }), cx, move |this, r, cx| {
                    finish(this, r.ok().and_then(|c| c.description), cx)
                });
            }
        };
        match known {
            Some(v) => go(self, Some(v), cx),
            None => {
                self.call::<Option<String>>("playlist_privacy", json!({ "playlistId": b_outer }), cx, move |this, r, cx| match r {
                    Ok(p) => go(this, p, cx),
                    Err(e) => this.fail(&e, "Couldn't open this playlist for editing", cx),
                });
            }
        }
    }

    /// `api.openLogin()`: the backend opens the YouTube Music sign-in window.
    pub fn open_login(&mut self, cx: &mut Context<Self>) {
        self.send_or_fail("open_login", json!({}), "Couldn't open sign-in", cx);
    }

    pub fn open_mini(&mut self, cx: &mut Context<Self>) {
        crate::mini::open_mini(cx);
    }

    // ---- pending playlists (createPlaylist / withPending) ----

    pub fn with_pending(&mut self, mut lib: Library) -> Library {
        let bare = |s: &str| s.strip_prefix("VL").unwrap_or(s).to_string();
        self.dlg.pending.retain(|(c, at)| at.elapsed().as_secs() < 600 && !lib.playlists.iter().any(|q| bare(&q.id) == bare(&c.id)));
        if !self.dlg.pending.is_empty() {
            let mut pls: Vec<PlaylistCard> = self.dlg.pending.iter().map(|(c, _)| c.clone()).collect();
            pls.append(&mut lib.playlists);
            lib.playlists = pls;
        }
        lib
    }

    fn patch_playlists(&mut self, f: impl FnOnce(&mut Vec<PlaylistCard>)) {
        if let Some(l) = self.library.as_mut() {
            f(&mut l.playlists);
        }
    }

    /// `createPlaylist`: optimistic, the account catches up.
    pub fn create_playlist(&mut self, title: String, vid: Option<String>, opts: Option<(String, String)>, cx: &mut Context<Self>) {
        self.dlg.pending_seq += 1;
        let tmp = format!("pending:{}", self.dlg.pending_seq);
        let cover = vid.as_ref().and_then(|v| self.player.track.as_ref().filter(|t| &t.id == v).and_then(|t| t.cover.clone()));
        let who = self.auth.account.as_ref().map(|a| a.name.clone());
        let card = PlaylistCard {
            id: tmp.clone(),
            name: title.clone(),
            cover: cover.clone(),
            covers: cover.iter().cloned().collect(),
            track_count: Some(if vid.is_some() { 1 } else { 0 }),
            subtitle: who.clone(),
            author: who,
            from_ytm: Some(true),
            ..Default::default()
        };
        let c2 = card.clone();
        self.patch_playlists(|p| p.insert(0, c2));
        self.info(trf("Created “{name}”", &[("name", &title)]), 2200, cx);
        let (cmd, args) = match &opts {
            Some((d, p)) => ("playlist_create_with", json!({ "title": title, "description": if d.is_empty() { None } else { Some(d.clone()) }, "privacy": p })),
            None => ("playlist_create", json!({ "title": title })),
        };
        self.call::<String>(cmd, args, cx, move |this, r, cx| match r {
            Ok(id) => {
                let mut real = card.clone();
                real.id = id.clone();
                this.dlg.pending.push((real.clone(), Instant::now()));
                let t2 = tmp.clone();
                this.patch_playlists(|p| {
                    for c in p.iter_mut() {
                        if c.id == t2 {
                            *c = real.clone();
                        }
                    }
                });
                if this.view == (View::Playlist { playlist_id: tmp.clone() }) {
                    this.go(View::Playlist { playlist_id: id.clone() }, cx);
                }
                if let Some(v) = vid.clone() {
                    this.mark_added(&id, &v);
                    this.send_or_fail("playlist_add", json!({ "playlistId": id, "videoId": v }), "Couldn't add to playlist", cx);
                }
                this.load_library(Some(0), Some(4000), cx);
            }
            Err(e) => {
                let t2 = tmp.clone();
                this.patch_playlists(|p| p.retain(|c| c.id != t2));
                if this.view == (View::Playlist { playlist_id: tmp.clone() }) {
                    this.go(View::Library, cx);
                }
                this.dlg.pending.retain(|(c, _)| c.id != tmp);
                this.fail(&e, "Couldn't create this playlist", cx);
            }
        });
    }

    fn np_submit(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::NewPlaylist(np)) = &self.dialog else { return };
        let title = self.dlg.np_name.read(cx).value().trim().to_string();
        if title.is_empty() {
            return;
        }
        let desc = self.dlg.np_desc.read(cx).value().trim().to_string();
        let (add, privacy) = (np.add.clone(), np.privacy.clone());
        self.dialog = None;
        self.create_playlist(title, add, Some((desc, privacy)), cx);
        cx.notify();
    }

    // ---- EditPlaylist ----

    fn ep_save(&mut self, cx: &mut Context<Self>) {
        let title = self.dlg.ep_title.read(cx).value().trim().to_string();
        let desc = self.dlg.ep_desc.read(cx).value().trim().to_string();
        let Some(Dialog::EditPlaylist(ep)) = self.dialog.as_mut() else { return };
        if title.is_empty() || ep.busy || ep.confirm_delete {
            return;
        }
        let old_desc = ep.description.clone().unwrap_or_default().trim().to_string();
        let vis_changed = ep.vis.is_some() && ep.vis != ep.privacy;
        if title == ep.name && desc == old_desc && !vis_changed {
            self.close_dialog(cx);
            return;
        }
        ep.busy = true;
        ep.err.clear();
        let id = ep.id.clone();
        let mut steps: Vec<(&'static str, serde_json::Value)> = vec![];
        if title != ep.name {
            steps.push(("playlist_rename", json!({ "playlistId": id, "title": title })));
        }
        if desc != old_desc {
            steps.push(("playlist_set_description", json!({ "playlistId": id, "description": desc })));
        }
        if vis_changed {
            steps.push(("playlist_set_privacy", json!({ "playlistId": id, "privacy": ep.vis.clone() })));
        }
        let vis = ep.vis.clone();
        cx.notify();
        self.ep_run(Rc::new(steps), 0, id, title, desc, vis, cx);
    }

    /// One call per change: YouTube rejects the whole batch if one fails.
    #[allow(clippy::too_many_arguments)]
    fn ep_run(&mut self, steps: Rc<Vec<(&'static str, serde_json::Value)>>, i: usize, id: String, title: String, desc: String, vis: Option<String>, cx: &mut Context<Self>) {
        if i >= steps.len() {
            self.dialog = None;
            self.after_playlist_edit(&id, title, desc, vis, cx);
            return;
        }
        let (cmd, args) = steps[i].clone();
        self.call::<serde_json::Value>(cmd, args, cx, move |this, r, cx| match r {
            Ok(_) => this.ep_run(steps, i + 1, id, title, desc, vis, cx),
            Err(e) => {
                if let Some(Dialog::EditPlaylist(ep)) = this.dialog.as_mut() {
                    ep.busy = false;
                    ep.err = trf("Couldn't save: {e}", &[("e", &e)]);
                }
                cx.notify();
            }
        });
    }

    fn after_playlist_edit(&mut self, id: &str, name: String, desc: String, vis: Option<String>, cx: &mut Context<Self>) {
        if let Some(c) = self.collection.as_mut() {
            if crate::ctxmenu::bare_id(c.playlist_id.as_deref().filter(|s| !s.is_empty()).unwrap_or(&c.id)) == id {
                c.name = name;
                c.description = if desc.is_empty() { None } else { Some(desc) };
                let c2 = c.clone();
                crate::app::pl_remember(&c2.id, &c2);
            }
        }
        if let (Some(p), Some(v)) = (self.pl_privacy.as_mut(), vis) {
            if p.id == id {
                p.value = v;
            }
        }
        self.info(tr("Playlist updated"), 2000, cx);
        self.load_library(Some(0), None, cx);
    }

    fn ep_delete(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::EditPlaylist(ep)) = self.dialog.as_mut() else { return };
        if ep.busy {
            return;
        }
        ep.busy = true;
        ep.err.clear();
        let id = ep.id.clone();
        cx.notify();
        self.call::<serde_json::Value>("playlist_delete", json!({ "playlistId": id }), cx, move |this, r, cx| match r {
            Ok(_) => {
                crate::store::clear_custom_cover(&id);
                ui::bump_custom_covers(cx);
                this.dialog = None;
                crate::app::pl_forget(&id);
                this.info(tr("Playlist deleted"), 2200, cx);
                let open = this.collection.as_ref().is_some_and(|c| crate::ctxmenu::bare_id(c.playlist_id.as_deref().filter(|s| !s.is_empty()).unwrap_or(&c.id)) == id);
                if matches!(this.view, View::Playlist { .. }) && open {
                    this.go(View::Library, cx);
                }
                this.load_library(Some(0), None, cx);
            }
            Err(e) => {
                if let Some(Dialog::EditPlaylist(ep)) = this.dialog.as_mut() {
                    ep.busy = false;
                    ep.confirm_delete = false;
                    ep.err = trf("Couldn't delete: {e}", &[("e", &e)]);
                }
            }
        });
    }

    fn ep_choose_cover(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::EditPlaylist(ep)) = self.dialog.as_mut() else { return };
        ep.err.clear();
        let id = ep.id.clone();
        self.pick_cover_image(cx, move |this, res, cx| match res {
            Ok(bytes) => {
                crate::store::set_custom_cover(&id, &bytes);
                ui::bump_custom_covers(cx);
            }
            Err(e) => {
                if let Some(Dialog::EditPlaylist(ep)) = this.dialog.as_mut() {
                    ep.err = e;
                }
            }
        });
    }

    // ---- ImportPlaylist ----

    fn imp_pick_file(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let mut text = std::fs::read(&path).map(|b| applelib::decode(&b)).unwrap_or_default();
            let xml = applelib::is_plist(&text);
            let lists = if xml { applelib::playlists(&text) } else { vec![] };
            if xml {
                text.clear();
            }
            let fname = path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                this.dlg.imp_text.update(cx, |i, cx| i.set_value(&text, cx));
                if !xml && this.dlg.imp_name.read(cx).value().trim().is_empty() {
                    let stem = match fname.rfind('.') {
                        Some(i) if i > 0 => fname[..i].to_string(),
                        _ => fname.clone(),
                    };
                    this.dlg.imp_name.update(cx, |i, cx| i.set_value(&stem, cx));
                }
                if let Some(Dialog::ImportPlaylist(imp)) = this.dialog.as_mut() {
                    imp.file = Some(fname);
                    imp.error = if xml && lists.is_empty() { tr("No playlists found in this file") } else { String::new() };
                    imp.lists = lists;
                }
                this.imp_pick_list(0, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// One playlist of an Apple Music .xml goes into the text box.
    fn imp_pick_list(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(Dialog::ImportPlaylist(imp)) = self.dialog.as_mut() else { return };
        let Some((name, lines)) = imp.lists.get(i).cloned() else { return };
        // Keep a name the user typed; follow the list otherwise.
        let old = self.dlg.imp_name.read(cx).value().trim().to_string();
        let follow = old.is_empty() || imp.lists.get(imp.list_at).is_some_and(|l| l.0 == old);
        imp.list_at = i;
        self.dlg.imp_text.update(cx, |t, cx| t.set_value(&lines.join("\n"), cx));
        if follow {
            self.dlg.imp_name.update(cx, |t, cx| t.set_value(&name, cx));
        }
        cx.notify();
    }

    /// The same for a shared Apple Music link.
    fn imp_apple(&mut self, link: String, cx: &mut Context<Self>) {
        #[derive(serde::Deserialize)]
        struct Row {
            title: String,
            artist: String,
        }
        #[derive(serde::Deserialize)]
        struct Shared {
            name: String,
            rows: Vec<Row>,
            total: Option<u64>,
        }
        if self.off.offline {
            self.info(tr("You're offline. Only downloaded songs play."), 2600, cx);
            return;
        }
        self.info(tr("Opening…"), 2600, cx);
        self.call::<Shared>("apple_music_shared", json!({ "url": link.trim() }), cx, move |this, r, cx| {
            // The dialog may have been closed or edited in the meantime.
            if this.dlg.imp_text.read(cx).value() != link {
                return;
            }
            let Some(Dialog::ImportPlaylist(imp)) = this.dialog.as_mut() else { return };
            match r {
                Ok(s) => {
                    let n = s.rows.len();
                    let lines = s.rows.into_iter().map(|r| if r.artist.is_empty() { r.title } else { format!("{} - {}", r.artist, r.title) }).collect();
                    imp.error = match s.total {
                        Some(t) if t > n as u64 => {
                            trf("{n} of {total} songs found (Apple only shows part of long playlists)", &[("n", &n.to_string()), ("total", &t.to_string())])
                        }
                        _ => String::new(),
                    };
                    imp.lists = vec![(s.name, lines)];
                    this.imp_pick_list(0, cx);
                }
                Err(e) => imp.error = format!("Apple Music: {e}"),
            }
        });
    }

    /// A pasted Spotify link becomes its track list, to look over before importing.
    fn imp_spotify(&mut self, id: String, cx: &mut Context<Self>) {
        if self.off.offline {
            self.info(tr("You're offline. Only downloaded songs play."), 2600, cx);
            return;
        }
        let bridge = cx.global::<crate::bridge::Bridge>().clone();
        let fetch = bridge.run(tarn_lib::spotify::playlist(bridge.http.clone(), id));
        self.info(tr("Reading the Spotify playlist…"), 2600, cx);
        cx.spawn(async move |this, cx| {
            let result = fetch.await.unwrap_or_else(|| Err("cancelled".into()));
            let _ = this.update(cx, |this, cx| {
                // The dialog may have been closed or edited in the meantime.
                if tarn_lib::spotify::playlist_id(this.dlg.imp_text.read(cx).value()).is_none() {
                    return;
                }
                let Some(Dialog::ImportPlaylist(imp)) = this.dialog.as_mut() else { return };
                match result {
                    Ok((name, lines)) => {
                        imp.error.clear();
                        this.dlg.imp_text.update(cx, |i, cx| i.set_value(&lines.join("\n"), cx));
                        if this.dlg.imp_name.read(cx).value().trim().is_empty() {
                            this.dlg.imp_name.update(cx, |i, cx| i.set_value(&name, cx));
                        }
                    }
                    Err(e) => imp.error = format!("Spotify: {e}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn imp_start(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = tarn_lib::spotify::playlist_id(self.dlg.imp_text.read(cx).value()) {
            return self.imp_spotify(id, cx);
        }
        let text = self.dlg.imp_text.read(cx).value().to_string();
        if applelib::is_link(&text) {
            return self.imp_apple(text, cx);
        }
        let rows = parse_import(self.dlg.imp_text.read(cx).value());
        let title = self.dlg.imp_name.read(cx).value().trim().to_string();
        let Some(Dialog::ImportPlaylist(imp)) = self.dialog.as_mut() else { return };
        if title.is_empty() || rows.is_empty() {
            return;
        }
        imp.error.clear();
        imp.phase = ImpPhase::Running;
        imp.done = 0;
        imp.added = 0;
        imp.total = rows.len();
        imp.missing.clear();
        imp.cancelled = false;
        cx.notify();
        let rows = Rc::new(rows);
        self.call::<String>("playlist_create", json!({ "title": title }), cx, move |this, r, cx| match r {
            Ok(pid) => {
                if let Some(Dialog::ImportPlaylist(imp)) = this.dialog.as_mut() {
                    imp.pid = pid;
                }
                this.imp_step(rows, 0, title, cx)
            }
            Err(e) => {
                if let Some(Dialog::ImportPlaylist(imp)) = this.dialog.as_mut() {
                    imp.error = format!("Couldn't create the playlist: {e}");
                    imp.phase = ImpPhase::Form;
                }
            }
        });
    }

    fn imp_step(&mut self, rows: Rc<Vec<ImportRow>>, i: usize, title: String, cx: &mut Context<Self>) {
        let Some(Dialog::ImportPlaylist(imp)) = self.dialog.as_mut() else { return };
        if imp.cancelled || i >= rows.len() {
            imp.phase = ImpPhase::Done;
            let (a, t) = (imp.added, rows.len());
            let text = trf("Imported {a} of {t} songs into {name}", &[("a", &a.to_string()), ("t", &t.to_string()), ("name", &title)]);
            self.info(text.clone(), 3200, cx);
            self.ready(tr("The playlist is imported"), text, None, true, cx);
            self.load_library(None, None, cx);
            cx.notify();
            return;
        }
        let pid = imp.pid.clone();
        let (r_id, r_artist, r_title) = (rows[i].id.clone(), rows[i].artist.clone(), rows[i].title.clone());
        let label = if r_artist.is_empty() { r_title.clone() } else { format!("{r_artist} - {r_title}") };
        let rows2 = rows.clone();
        let next: Rc<dyn Fn(&mut Self, bool, &mut Context<Self>)> = Rc::new(move |this, ok, cx| {
            if let Some(Dialog::ImportPlaylist(imp)) = this.dialog.as_mut() {
                if ok {
                    imp.added += 1;
                } else {
                    imp.missing.push(label.clone());
                }
                imp.done += 1;
            }
            cx.notify();
            this.imp_step(rows2.clone(), i + 1, title.clone(), cx);
        });
        let add = {
            let next = next.clone();
            move |this: &mut Self, vid: String, cx: &mut Context<Self>| {
                let next = next.clone();
                this.call::<serde_json::Value>("playlist_add", json!({ "playlistId": pid, "videoId": vid }), cx, move |this, r, cx| next(this, r.is_ok(), cx));
            }
        };
        match r_id {
            Some(vid) => add(self, vid, cx),
            None => {
                let q = format!("{r_artist} {r_title}").trim().to_string();
                self.call::<Vec<Track>>("search_tracks", json!({ "query": q }), cx, move |this, res, cx| {
                    match res.ok().and_then(|h| h.into_iter().find(|t| !t.id.is_empty()).map(|t| t.id)) {
                        Some(vid) => add(this, vid, cx),
                        None => next(this, false, cx),
                    }
                });
            }
        }
    }

    // ---- render ----

    pub fn render_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.dialog.as_ref()?;
        if let Some(f) = self.dlg.focus.take() {
            let h = f.read(cx).handle();
            window.focus(&h, cx);
            // autofocus puts the caret at the end, not a selection
            f.update(cx, |i, cx| i.caret_end(cx));
        }
        if std::mem::take(&mut self.dlg.focus_box) {
            window.focus(&self.dlg.fh, cx);
        }
        let t = ui::theme(cx);
        let body = match self.dialog.as_ref()? {
            Dialog::NewPlaylist(_) => self.render_np(&t, window, cx),
            Dialog::EditPlaylist(_) => self.render_ep(&t, window, cx),
            Dialog::ImportPlaylist(_) => self.render_imp(&t, window, cx),
            Dialog::Prompt(_) => self.render_prompt(&t, window, cx),
            Dialog::Alarm => self.render_alarm(&t, cx),
            Dialog::Mash => self.render_mash(&t, window, cx),
            Dialog::Ring => self.render_ring(&t, cx),
            Dialog::Run => self.render_run(&t, cx),
            Dialog::Hum => self.render_hum(&t, cx),
        };
        let (a, close_on_down) = match self.dialog.as_ref()? {
            Dialog::NewPlaylist(_) => (0.5, false),
            Dialog::EditPlaylist(_) => (0.55, false),
            Dialog::ImportPlaylist(i) => (0.55, i.phase != ImpPhase::Running),
            Dialog::Prompt(_) | Dialog::Alarm | Dialog::Mash | Dialog::Ring | Dialog::Run | Dialog::Hum => (0.5, false),
        };
        let is_imp = matches!(self.dialog, Some(Dialog::ImportPlaylist(_)));
        let scrim = div()
            .id("dlg-scrim")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba8(0, 0, 0, a))
            .occlude()
            .child(crate::ui::overlay_mark("dialog"))
            .track_focus(&self.dlg.fh)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                let k = &e.keystroke;
                if k.key == "escape" {
                    this.dialog_escape(cx);
                } else if k.key == "enter" && (k.modifiers.control || k.modifiers.platform) && matches!(this.dialog, Some(Dialog::EditPlaylist(_))) {
                    this.ep_save(cx);
                }
            }))
            .when(is_imp, |d| {
                d.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        if close_on_down {
                            this.close_dialog(cx);
                        }
                    }),
                )
            })
            .when(!is_imp, |d| d.on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx))))
            .child(body);
        Some(scrim.into_any_element())
    }

    pub(crate) fn dlg_box(&self, w: f32, pad: f32, t: &Theme, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        div()
            .id("dlg-box")
            .w(px(w))
            .p(px(pad))
            .rounded(px(14.))
            .bg(t.bg_elev)
            .text_color(t.text)
            .text_size(px(14.))
            .line_height(px(20.))
            .font_family(ui::fam(14.))
            .shadow(vec![ui::shadow(0., 20., 60., rgba8(0, 0, 0, 0.5))])
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, w, cx| {
                    cx.stop_propagation();
                    // A click on the box (not a field) moves focus to the box.
                    let fields = [&this.dlg.np_name, &this.dlg.np_desc, &this.dlg.ep_title, &this.dlg.ep_desc, &this.dlg.imp_name, &this.dlg.imp_text, &this.dlg.prompt, &this.dlg.mash];
                    if !fields.iter().any(|f| f.read(cx).is_focused(w)) {
                        w.focus(&this.dlg.fh, cx);
                    }
                }),
            )
            .on_click(|_, _, cx| cx.stop_propagation())
    }

    fn render_np(&mut self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(Dialog::NewPlaylist(np)) = &self.dialog else { return div().into_any_element() };
        let privacy = np.privacy.clone();
        let field_bg = t.bg_active;
        let (n, d) = (self.dlg.np_name.clone(), self.dlg.np_desc.clone());
        let nf = n.read(cx).is_focused(window);
        let df = d.read(cx).is_focused(window);
        let mut seg = div().flex().flex_wrap().gap(px(6.)).mt(px(12.));
        for (v, label, ic) in VIS {
            seg = seg.child(seg_btn(format!("np-vis-{v}"), label, ic, privacy == v, t).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(Dialog::NewPlaylist(np)) = this.dialog.as_mut() {
                    np.privacy = v.to_string();
                }
                cx.notify();
            })));
        }
        self.dlg_box(420., 20., t, cx)
            .child(h(tr("New playlist"), 16., t).mb(px(12.)))
            .child(field(&n, nf, 10., 12., field_bg, hex(0x444444), None, false))
            .child(div().mt(px(10.)).child(field(&d, df, 10., 12., field_bg, hex(0x444444), None, true)))
            .child(seg)
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .mt(px(14.))
                    .child(ui::text_btn("np-cancel", tr("Cancel"), BtnStyle::Ghost, false, t).on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx))))
                    .child(ui::text_btn("np-create", tr("Create"), BtnStyle::Primary, false, t).on_click(cx.listener(|this, _, _, cx| this.np_submit(cx)))),
            )
            .into_any_element()
    }

    fn render_ep(&mut self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(Dialog::EditPlaylist(ep)) = self.dialog.clone_ep() else { return div().into_any_element() };
        let dim = hex(0xaaaaaa);
        let danger_text = hex(0xff8a80);
        if ep.confirm_delete {
            let busy = ep.busy;
            return self
                .dlg_box(560., 20., t, cx)
                .child(h(tr("Delete playlist?"), 16., t).mb(px(14.)))
                .child(ui::para(trf("“{name}” will be deleted from your YouTube account. This can’t be undone.", &[("name", &ep.name)]), 14., 20.3, 400., hex(0xbbbbbb)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(px(8.))
                        .mt(px(18.))
                        .child(ui::text_btn("ep-dcancel", tr("Cancel"), BtnStyle::Ghost, false, t).on_click(cx.listener(move |this, _, _, cx| {
                            if busy {
                                return;
                            }
                            if let Some(Dialog::EditPlaylist(ep)) = this.dialog.as_mut() {
                                ep.confirm_delete = false;
                            }
                            this.dlg.focus = Some(this.dlg.ep_title.clone());
                            cx.notify();
                        })))
                        .child(
                            ui::text_btn("ep-del", if busy { tr("Deleting…") } else { tr("Delete") }, BtnStyle::Primary, false, t)
                                .bg(hex(0xd93025))
                                .text_color(gpui::white())
                                .hover(|s| s.bg(hex(0xd93025)).text_color(gpui::white()))
                                .on_click(cx.listener(|this, _, _, cx| this.ep_delete(cx))),
                        ),
                )
                .into_any_element();
        }
        let (ti, de) = (self.dlg.ep_title.clone(), self.dlg.ep_desc.clone());
        let (tf, df) = (ti.read(cx).is_focused(window), de.read(cx).is_focused(window));
        let has_custom = crate::store::custom_cover(&ep.id).is_some();
        let r = if has_custom || ep.covers.len() >= 2 { 6. } else { 0. };
        let art = ui::playlist_cover(&ep.id, &ep.name, ep.cover.as_deref(), &ep.covers, 132., r, cx);
        let hov = t.bg_active;
        let mut cover_col = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.))
            .flex_none()
            .child(art)
            .child(
                div()
                    .id("ep-cover-btn")
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .py(px(6.))
                    .px(px(12.))
                    .rounded_full()
                    .border_1()
                    .border_color(hex(0x444444))
                    .text_size(px(13.))
                    .font_family(ui::fam(13.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hov))
                    .tooltip(ui::tooltip(tr("Choose an image (shown in Tarn on this device)")))
                    .child(icon("ImageAdd01Icon", 18.))
                    .child(tr("Change"))
                    .on_click(cx.listener(|this, _, _, cx| this.ep_choose_cover(cx))),
            );
        if has_custom {
            let id = ep.id.clone();
            cover_col = cover_col.child(
                div()
                    .id("ep-link")
                    .text_size(px(12.))
                    .font_family(ui::fam(12.))
                    .text_color(dim)
                    .underline()
                    .cursor_pointer()
                    .child(tr("Use YouTube cover"))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        crate::store::clear_custom_cover(&id);
                        ui::bump_custom_covers(cx);
                    })),
            );
        }
        let lbl = |s: String, top: f32| div().text_size(px(12.)).line_height(px(20.)).font_family(ui::fam(12.)).text_color(dim).mt(px(top)).mb(px(4.)).child(s);
        let mut fields = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(lbl(tr("Title"), 0.))
            .child(field(&ti, tf, 9., 11., t.bg_active, hex(0x444444), None, false))
            .child(lbl(tr("Description"), 10.))
            .child(field(&de, df, 9., 11., t.bg_active, hex(0x444444), None, true));
        if ep.privacy.is_some() {
            let mut seg = div().flex().flex_wrap().gap(px(6.));
            for (v, label, ic) in VIS {
                seg = seg.child(seg_btn(format!("ep-vis-{v}"), label, ic, ep.vis.as_deref() == Some(v), t).on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(Dialog::EditPlaylist(ep)) = this.dialog.as_mut() {
                        ep.vis = Some(v.to_string());
                    }
                    cx.notify();
                })));
            }
            fields = fields.child(lbl(tr("Visibility"), 10.)).child(seg);
        }
        let busy = ep.busy;
        let mut b = self.dlg_box(560., 20., t, cx).child(h(tr("Edit playlist"), 16., t).mb(px(14.))).child(div().flex().items_start().gap(px(18.)).child(cover_col).child(fields));
        if !ep.err.is_empty() {
            b = b.child(div().mt(px(12.)).text_color(danger_text).text_size(px(13.)).font_family(ui::fam(13.)).child(ep.err.clone()));
        }
        b.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .mt(px(18.))
                .child(
                    ui::text_btn_ex("ep-delete", Some("Delete02Icon"), tr("Delete"), BtnStyle::Ghost, false, t)
                        .text_color(danger_text)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if busy {
                                return;
                            }
                            if let Some(Dialog::EditPlaylist(ep)) = this.dialog.as_mut() {
                                ep.confirm_delete = true;
                            }
                            this.dlg.focus_box = true;
                            cx.notify();
                        })),
                )
                .child(div().flex_1())
                .child(ui::text_btn("ep-cancel", tr("Cancel"), BtnStyle::Ghost, false, t).on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx))))
                .child(ui::text_btn("ep-save", if busy { tr("Saving…") } else { tr("Save") }, BtnStyle::Primary, false, t).on_click(cx.listener(|this, _, _, cx| this.ep_save(cx)))),
        )
        .into_any_element()
    }

    fn render_imp(&mut self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(Dialog::ImportPlaylist(imp)) = &self.dialog else { return div().into_any_element() };
        let (phase, done, added, total, missing, error, file, show_missing) =
            (imp.phase, imp.done, imp.added, imp.total, imp.missing.clone(), imp.error.clone(), imp.file.clone(), imp.show_missing);
        let (lists, list_at) = (imp.lists.clone(), imp.list_at);
        let vh = f32::from(window.viewport_size().height);
        let hint = |s: String| ui::para(s, 13., 19.5, 400., t.text_2).mb(px(12.));
        let mut b = self.dlg_box(520., 22., t, cx).max_h(px(vh - 48.)).overflow_y_scroll().child(h(tr("Import playlist"), 18., t).mb(px(10.)));
        match phase {
            ImpPhase::Form => {
                // The hint mixes the UI font with a monospace <code>.
                let a = tr("Paste a list (one song per line,");
                let code = tr("Artist - Title");
                let rest = tr("), a CSV or the link of a public Spotify or Apple Music playlist, or pick a file. CSV exports from Tarn or Exportify (Spotify) and .txt or .xml playlists exported from Apple Music or iTunes work as they are. Songs are matched by searching YouTube Music.");
                let text = format!("{a} {code}{rest}");
                let base = gpui::Font { family: ui::fam(13.).into(), features: ui::features(), fallbacks: None, weight: gpui::FontWeight(400.), style: gpui::FontStyle::Normal };
                let mono = gpui::Font { family: "DejaVu Sans Mono".into(), features: Default::default(), fallbacks: None, weight: gpui::FontWeight(400.), style: gpui::FontStyle::Normal };
                let run = |len: usize, font: gpui::Font| TextRun { len, font, color: t.text_2, background_color: None, underline: None, strikethrough: None };
                let runs = vec![run(a.len() + 1, base.clone()), run(code.len(), mono), run(rest.len(), base)];
                b = b.child(div().mb(px(12.)).text_size(px(13.)).line_height(px(19.5)).child(StyledText::new(text).with_runs(runs)));
                let (n, x) = (self.dlg.imp_name.clone(), self.dlg.imp_text.clone());
                let (nf, xf) = (n.read(cx).is_focused(window), x.read(cx).is_focused(window));
                let ring = Some(gpui::Hsla { a: 0.6, ..t.accent });
                let link = applelib::is_link(x.read(cx).value()) || tarn_lib::spotify::playlist_id(x.read(cx).value()).is_some();
                let count = if link { 0 } else { parse_import(x.read(cx).value()).len() };
                let mut picks = div().id("imp-lists").flex().flex_wrap().gap(px(6.)).max_h(px(120.)).overflow_y_scroll().mb(px(10.));
                for (i, (name, lines)) in lists.iter().enumerate() {
                    let on = i == list_at;
                    picks = picks.child(
                        div()
                            .id(("imp-list", i))
                            .px(px(12.))
                            .py(px(5.))
                            .rounded(px(16.))
                            .bg(if on { t.accent } else { t.bg_hover })
                            .text_color(if on { t.accent_fg } else { t.text })
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .cursor_pointer()
                            .child(format!("{name} ({})", lines.len()))
                            .on_click(cx.listener(move |this, _, _, cx| this.imp_pick_list(i, cx))),
                    );
                }
                b = b
                    .child(div().mb(px(10.)).child(field(&n, nf, 9., 12., t.bg_hover, gpui::transparent_black(), ring, false)))
                    .when(lists.len() > 1, |d| d.child(picks))
                    .child(div().mb(px(10.)).child(field(&x, xf, 9., 12., t.bg_hover, gpui::transparent_black(), ring, true)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(12.))
                            // the textarea is inline-block: its line box adds a descent
                            .pt(px(5.)) // (block margins collapse, so padding)
                            .mb(px(14.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .text_size(px(12.))
                                    .font_family(ui::fam(12.))
                                    .text_color(t.text_2)
                                    .child(
                                        div()
                                            .id("imp-file")
                                            .px(px(7.))
                                            .h(px(24.))
                                            .flex()
                                            .items_center()
                                            .rounded(px(4.))
                                            .bg(rgba8(52, 52, 52, 1.))
                                            .border_1()
                                            .border_color(rgba8(67, 67, 67, 1.))
                                            .text_color(rgba8(240, 240, 240, 1.))
                                            .cursor_default()
                                            .child(tr("Choose File"))
                                            .on_click(cx.listener(|this, _, _, cx| this.imp_pick_file(cx))),
                                    )
                                    .child(file.unwrap_or_else(|| tr("no file selected"))),
                            )
                            .child(ui::txt(12., 16., 400., t.text_2).child(if count > 0 { trf("{n} songs found", &[("n", &count.to_string())]) } else { String::new() })),
                    );
                if !error.is_empty() {
                    b = b.child(div().mb(px(10.)).text_size(px(12.)).text_color(hex(0xff6b6b)).child(error));
                }
                let label = if tarn_lib::spotify::playlist_id(x.read(cx).value()).is_some() {
                    tr("Load from Spotify")
                } else if applelib::is_link(x.read(cx).value()) {
                    tr("Get the songs from Apple Music")
                } else if count > 0 {
                    trf("Import {n} songs", &[("n", &count.to_string())])
                } else {
                    tr("Import songs")
                };
                b = b.child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(8.))
                        .child(ui::text_btn("imp-cancel", tr("Cancel"), BtnStyle::Ghost, false, t).on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx))))
                        .child(ui::text_btn("imp-go", label, BtnStyle::Primary, false, t).on_click(cx.listener(|this, _, _, cx| this.imp_start(cx)))),
                );
            }
            ImpPhase::Running => {
                let pct = if total > 0 { done as f32 / total as f32 } else { 0. };
                b = b
                    .child(hint(trf("Adding songs… {a} / {b}", &[("a", &done.to_string()), ("b", &total.to_string())])))
                    .child(div().h(px(6.)).rounded(px(3.)).bg(t.bg_hover).overflow_hidden().mb(px(14.)).child(div().h_full().w(gpui::relative(pct)).bg(t.accent)))
                    .child(div().flex().justify_end().gap(px(8.)).child(ui::text_btn("imp-stop", tr("Stop"), BtnStyle::Ghost, false, t).on_click(cx.listener(|this, _, _, cx| {
                        if let Some(Dialog::ImportPlaylist(imp)) = this.dialog.as_mut() {
                            imp.cancelled = true;
                        }
                        cx.notify();
                    }))));
            }
            ImpPhase::Done => {
                let name = self.dlg.imp_name.read(cx).value().trim().to_string();
                b = b.child(hint(trf("Added {a} of {b} songs to “{name}”.", &[("a", &added.to_string()), ("b", &total.to_string()), ("name", &name)])));
                if !missing.is_empty() {
                    let mut det = div()
                        .mb(px(14.))
                        .text_size(px(13.))
                        .child(
                            div()
                                .id("imp-sum")
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .cursor_pointer()
                                .child(icon(if show_missing { "ArrowDown01Icon" } else { "ArrowRight01Icon" }, 12.))
                                .child(trf("{n} not found", &[("n", &missing.len().to_string())]))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(Dialog::ImportPlaylist(imp)) = this.dialog.as_mut() {
                                        imp.show_missing = !imp.show_missing;
                                    }
                                    cx.notify();
                                })),
                        );
                    if show_missing {
                        let mut ul = div().id("imp-miss").mt(px(8.)).pl(px(18.)).max_h(px(180.)).overflow_y_scroll().text_size(px(12.)).text_color(t.text_2);
                        for m in missing.iter().take(200) {
                            ul = ul.child(div().child(format!("• {m}")));
                        }
                        det = det.child(ul);
                    }
                    b = b.child(det);
                }
                b = b.child(div().flex().justify_end().gap(px(8.)).child(ui::text_btn("imp-done", tr("Done"), BtnStyle::Primary, false, t).on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx)))));
            }
        }
        b.into_any_element()
    }
}

trait CloneEp {
    fn clone_ep(&self) -> Option<Dialog>;
}

impl CloneEp for Option<Dialog> {
    fn clone_ep(&self) -> Option<Dialog> {
        match self {
            Some(Dialog::EditPlaylist(e)) => Some(Dialog::EditPlaylist(e.clone())),
            _ => None,
        }
    }
}

// ---- Toast.svelte ------------------------------------------------------------

impl Tarn {
    pub fn render_toasts(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.toasts.is_empty() {
            return None;
        }
        let t = ui::theme(cx);
        let vw = f32::from(window.viewport_size().width);
        let w = (vw - 32.).min(440.);
        let mut col = div().flex().flex_col_reverse().gap(px(8.)).w(px(w));
        for toast in self.toasts.clone() {
            let id = toast.id;
            let auth = toast.kind == crate::app::ToastKind::Auth;
            let err = toast.kind == crate::app::ToastKind::Error;
            let hov = t.bg_hover;
            let text_c = t.text;
            let song = self.render_ready(&toast, &t, cx);
            let mut row = div().flex().items_center().gap(px(12.));
            let (text, btns) = match song {
                Some((name, btns)) => (name, Some(div().pt(px(10.)).pr(px(8.)).child(btns))),
                None => {
                    let d = div().flex_1().min_w_0().text_size(px(14.)).line_height(px(18.)).font_weight(ui::fw(550.)).font_family(ui::fam(14.));
                    (d.child(toast.text.clone()).into_any_element(), None)
                }
            };
            row = row.child(text);
            let shell = div()
                .id(SharedString::from(format!("toast-{id}")))
                .occlude()
                .relative()
                .child(crate::ui::overlay_mark("toast"))
                .on_hover(cx.listener(move |this, on: &bool, _, _| this.toast_over = on.then_some(id)))
                .flex()
                .flex_col()
                .justify_center()
                .min_h(px(52.))
                .pt(px(10.))
                .pb(px(10.))
                .pr(px(8.))
                .pl(px(if btns.is_some() { 12. } else { 16. }))
                .bg(hex(0x1c1b19))
                .border_1()
                .border_color(if err { rgba8(220, 80, 80, 0.4) } else { t.line_2 })
                .rounded(px(14.))
                .shadow(vec![ui::shadow(0., 12., 40., rgba8(0, 0, 0, t.shadow_a))])
                .text_color(t.text);
            if auth {
                row = row.child(
                    ui::text_btn_ex(SharedString::from(format!("toast-in-{id}")), Some("Login03Icon"), tr("Sign in"), BtnStyle::Primary, false, &t)
                        .min_h(px(32.))
                        .h(px(32.))
                        .px(px(14.))
                        .text_size(px(13.))
                        .flex_none()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.dismiss_toast(id);
                            this.open_login(cx);
                            cx.notify();
                        })),
                );
            }
            row = row.child(
                div()
                    .id(SharedString::from(format!("toast-x-{id}")))
                    .size(px(32.))
                    .flex_none()
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(t.text_3)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hov).text_color(text_c))
                    .tooltip(ui::tooltip(tr("Dismiss")))
                    .child(icon("Cancel01Icon", 14.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.dismiss_toast(id);
                        cx.notify();
                    })),
            );
            col = col.child(shell.child(row).children(btns));
        }
        Some(div().absolute().left_0().right_0().bottom(px(104. + 18.)).flex().justify_center().child(col).into_any_element())
    }
}
