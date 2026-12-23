//! Player-bar popovers: phone remote (RemoteQuick.svelte) and listen
//! together (JamQuick.svelte + jam.svelte.ts).

use std::time::Duration;

use gpui::{deferred, div, prelude::*, px, AnyElement, ClipboardItem, Context, Entity, MouseButton, SharedString, Window};
use serde::Deserialize;
use serde_json::json;

use crate::app::{JamInfo, Tarn};
use crate::i18n::{tr, trf};
use crate::input::{InputEvent, TextInput};
use crate::theme::{hex, mix, rgba8, Theme};
use crate::ui::{self, icon, Btn, IconBtn};
use crate::{store, widgets};

pub const PUBLIC_JAM_SERVER: &str = "https://jam.694206767.xyz";

#[derive(Clone, Debug, Default, Deserialize)]
pub struct RemoteInfo {
    #[serde(default)]
    pub running: bool,
    pub url: Option<String>,
    pub qr_svg: Option<String>,
    pub error: Option<String>,
}

pub struct JamPrefs {
    pub use_public: bool,
    pub server: String,
    pub password: String,
    pub name: String,
    pub account_name: String,
}

impl JamPrefs {
    pub fn load() -> Self {
        let g = |k: &str| store::get::<String>(k).unwrap_or_default();
        Self { use_public: g("jam.public") != "0", server: g("jam.server"), password: g("jam.password"), name: g("jam.name"), account_name: String::new() }
    }
    pub fn save(&self) {
        store::set("jam.public", &if self.use_public { "1" } else { "0" }.to_string());
        store::set("jam.server", &self.server.trim().to_string());
        store::set("jam.password", &self.password);
        store::set("jam.name", &self.name.trim().to_string());
    }
    pub fn display_name(&self) -> String {
        let n = self.name.trim();
        if !n.is_empty() {
            return n.to_string();
        }
        let a = self.account_name.trim();
        if !a.is_empty() {
            return a.to_string();
        }
        "Guest".into()
    }
    pub fn target(&self) -> String {
        let s = self.server.trim();
        if !s.is_empty() {
            s.to_string()
        } else if self.use_public {
            PUBLIC_JAM_SERVER.into()
        } else {
            String::new()
        }
    }
    pub fn expand_code(&self, input: &str) -> String {
        let t = input.trim();
        let digits: String = t.chars().filter(|c| !c.is_whitespace() && *c != '-').collect();
        if digits.len() == 6 && digits.chars().all(|c| c.is_ascii_digit()) {
            let server = if self.server.trim().is_empty() { PUBLIC_JAM_SERVER } else { self.server.trim() };
            let server = server.trim_end_matches('/');
            if !server.is_empty() {
                let pre = if server.starts_with("http://") || server.starts_with("https://") { "" } else { "https://" };
                return format!("{pre}{server}/r/{digits}");
            }
        }
        t.to_string()
    }
}

pub fn fmt_short(c: &str) -> String {
    if c.len() == 6 {
        format!("{} {}", &c[..3], &c[3..])
    } else {
        c.to_string()
    }
}

pub struct PopUi {
    pub remote_open: bool,
    pub remote: RemoteInfo,
    pub remote_busy: bool,
    pub remote_copied: bool,
    pub jam_open: bool,
    pub jam_busy: bool,
    pub jam_copied: bool,
    pub jam_copied_code: bool,
    pub jam_invite: bool,
    pub jam_announced: String,
    pub prefs: JamPrefs,
    pub code_in: Entity<TextInput>,
    pub name_in: Entity<TextInput>,
}

fn jam_off() -> JamInfo {
    JamInfo { mode: "off".into(), ..Default::default() }
}

impl Tarn {
    pub fn init_popovers(cx: &mut Context<Self>) -> PopUi {
        let prefs = JamPrefs::load();
        let code_in = cx.new(|cx| {
            let mut i = TextInput::new(tr("Code or invite link"), cx);
            i.font_size = 13.;
            i
        });
        let name_in = cx.new(|cx| {
            let mut i = TextInput::new(format!("{}: Guest", tr("Your name")), cx);
            i.font_size = 13.;
            i
        });
        name_in.update(cx, |i, cx| i.set_value(&prefs.name, cx));
        cx.subscribe(&code_in, |this: &mut Self, _, ev: &InputEvent, cx| match ev {
            InputEvent::Submit => {
                if !this.pop.code_in.read(cx).value().trim().is_empty() {
                    this.jam_join(cx);
                }
            }
            InputEvent::Escape => this.close_popovers(cx),
            _ => cx.notify(),
        })
        .detach();
        cx.subscribe(&name_in, |this: &mut Self, _, ev: &InputEvent, cx| match ev {
            InputEvent::Changed(v) => {
                this.pop.prefs.name = v.chars().take(24).collect();
                this.pop.prefs.save();
            }
            InputEvent::Escape => this.close_popovers(cx),
            _ => {}
        })
        .detach();
        PopUi {
            remote_open: false,
            remote: RemoteInfo::default(),
            remote_busy: false,
            remote_copied: false,
            jam_open: false,
            jam_busy: false,
            jam_copied: false,
            jam_copied_code: false,
            jam_invite: false,
            jam_announced: String::new(),
            prefs,
            code_in,
            name_in,
        }
    }

    /// Startup: remote status, jam status + invite, 2s jam poll while active.
    pub fn start_popovers(&mut self, cx: &mut Context<Self>) {
        self.call::<RemoteInfo>("remote_status", json!({}), cx, |this, r, cx| {
            if let Ok(i) = r {
                this.pop.remote = i;
                cx.notify();
            }
        });
        self.refresh_jam(cx);
        self.take_jam_invite(cx);
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let ok = this
                .update(cx, |this, cx| {
                    if this.jam.as_ref().map(|j| j.mode != "off").unwrap_or(false) {
                        this.refresh_jam(cx);
                    }
                })
                .is_ok();
            if !ok {
                break;
            }
        })
        .detach();
    }

    pub fn refresh_jam(&mut self, cx: &mut Context<Self>) {
        self.call::<JamInfo>("jam_status", json!({}), cx, |this, r, cx| {
            if let Ok(i) = r {
                this.set_jam(i, cx);
            }
        });
    }

    fn set_jam(&mut self, i: JamInfo, cx: &mut Context<Self>) {
        // "You are listening together with <host>", once.
        if i.mode == "joined" {
            if let Some(h) = i.host_name.clone() {
                if h != self.pop.jam_announced {
                    self.pop.jam_announced = h.clone();
                    self.info(trf("You are listening together with {name}", &[("name", &h)]), 4200, cx);
                }
            }
        } else {
            self.pop.jam_announced.clear();
        }
        self.jam = Some(i);
        cx.notify();
    }

    pub fn take_jam_invite(&mut self, cx: &mut Context<Self>) {
        self.call::<Option<String>>("jam_take_invite", json!({}), cx, |this, r, cx| {
            let Ok(Some(c)) = r else { return };
            this.pop.code_in.update(cx, |i, cx| i.set_value(&c, cx));
            if this.jam.as_ref().map(|j| j.mode == "hosting").unwrap_or(false) {
                this.pop.jam_invite = true;
                this.pop.jam_open = true;
                cx.notify();
                return;
            }
            this.jam_join(cx);
        });
    }

    pub fn close_popovers(&mut self, cx: &mut Context<Self>) {
        if self.pop.remote_open || self.pop.jam_open {
            self.pop.remote_open = false;
            self.pop.jam_open = false;
            cx.notify();
        }
    }

    // ---- phone remote ----------------------------------------------------------

    pub(crate) fn remote_set(&mut self, on: bool, cx: &mut Context<Self>) {
        self.pop.remote_busy = true;
        cx.notify();
        if on {
            self.call::<Option<RemoteInfo>>("remote_start", json!({}), cx, |this, r, cx| {
                this.pop.remote_busy = false;
                this.pop.remote = match r {
                    Ok(Some(i)) => i,
                    Ok(None) => RemoteInfo::default(),
                    Err(e) => RemoteInfo { error: Some(e), ..Default::default() },
                };
                cx.notify();
            });
        } else {
            self.call::<serde_json::Value>("remote_stop", json!({}), cx, |this, r, cx| {
                this.pop.remote_busy = false;
                this.pop.remote = match r {
                    Ok(_) => RemoteInfo::default(),
                    Err(e) => RemoteInfo { error: Some(e), ..Default::default() },
                };
                cx.notify();
            });
        }
    }

    /// Replaces the remote's link; the old one stops working.
    pub(crate) fn remote_new_link(&mut self, cx: &mut Context<Self>) {
        self.pop.remote_busy = true;
        cx.notify();
        self.call::<RemoteInfo>("remote_new_link", json!({}), cx, |this, r, cx| {
            this.pop.remote_busy = false;
            this.pop.remote = match r {
                Ok(i) => i,
                Err(e) => RemoteInfo { error: Some(e), ..Default::default() },
            };
            cx.notify();
        });
    }

    /// First click starts the remote and shows the QR; later clicks toggle.
    pub fn open_remote(&mut self, toggle: bool, cx: &mut Context<Self>) {
        if self.pop.remote_busy {
            return;
        }
        self.pop.jam_open = false;
        if !self.pop.remote.running {
            self.pop.remote_open = true;
            self.remote_set(true, cx);
            return;
        }
        self.pop.remote_open = if toggle { !self.pop.remote_open } else { true };
        if self.pop.remote_open {
            self.call::<RemoteInfo>("remote_status", json!({}), cx, |this, r, cx| {
                if let Ok(i) = r {
                    this.pop.remote = i;
                    cx.notify();
                }
            });
        }
        cx.notify();
    }

    pub fn render_remote_btn(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = ui::theme(cx);
        let open = self.pop.remote_open;
        let live = self.pop.remote.running && !open;
        let mut b = div().relative().flex_none().child(ui::anchor("rq")).child(
            IconBtn::new("rq-btn", "SmartPhone01Icon", 22.)
                .btn(Btn::Lg)
                .round()
                .on(open)
                .disabled(self.pop.remote_busy)
                .render(&t)
                .tooltip(ui::tooltip(tr("Phone remote")))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, _, cx| this.open_remote(true, cx))),
        );
        if live {
            b = b.child(dot(&t));
        }
        b.into_any_element()
    }

    // ---- listen together -------------------------------------------------------

    pub(crate) fn jam_start(&mut self, cx: &mut Context<Self>) {
        self.pop.jam_busy = true;
        self.pop.prefs.save();
        let server = self.pop.prefs.target();
        let pw = if self.pop.prefs.server.trim().is_empty() { String::new() } else { self.pop.prefs.password.clone() };
        let name = self.pop.prefs.display_name();
        self.call::<JamInfo>(
            "jam_host",
            json!({ "server": if server.is_empty() { None } else { Some(server) }, "password": if pw.is_empty() { None } else { Some(pw) }, "name": name }),
            cx,
            |this, r, cx| {
                this.pop.jam_busy = false;
                match r {
                    Ok(i) => this.set_jam(i, cx),
                    Err(e) => this.toast(e, crate::app::ToastKind::Error, 3000, cx).pipe(|_| ()),
                }
                cx.notify();
            },
        );
    }

    pub fn jam_join(&mut self, cx: &mut Context<Self>) {
        self.pop.jam_busy = true;
        self.pop.prefs.save();
        let code = self.pop.prefs.expand_code(self.pop.code_in.read(cx).value());
        let name = self.pop.prefs.display_name();
        self.call::<JamInfo>("jam_join", json!({ "code": code, "name": name }), cx, |this, r, cx| {
            this.pop.jam_busy = false;
            match r {
                Ok(i) => {
                    if i.mode == "joined" {
                        this.pop.jam_invite = false;
                        this.pop.code_in.update(cx, |i, cx| i.set_value("", cx));
                    }
                    this.set_jam(i, cx);
                }
                Err(e) => {
                    this.toast(e, crate::app::ToastKind::Error, 3000, cx);
                }
            }
            cx.notify();
        });
    }

    pub(crate) fn jam_leave(&mut self, cx: &mut Context<Self>) {
        self.call::<serde_json::Value>("jam_leave", json!({}), cx, |this, _, cx| this.refresh_jam(cx));
    }

    pub(crate) fn copy_flag(&mut self, which: u8, cx: &mut Context<Self>) {
        match which {
            0 => self.pop.remote_copied = true,
            1 => self.pop.jam_copied = true,
            _ => self.pop.jam_copied_code = true,
        }
        cx.notify();
        self.after(1600, cx, move |this, cx| {
            match which {
                0 => this.pop.remote_copied = false,
                1 => this.pop.jam_copied = false,
                _ => this.pop.jam_copied_code = false,
            }
            cx.notify();
        });
    }

    pub fn render_jam_btn(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = ui::theme(cx);
        let open = self.pop.jam_open;
        let live = self.jam.as_ref().map(|j| j.mode != "off").unwrap_or(false) && !open;
        let mut b = div().relative().flex_none().child(ui::anchor("jq")).child(
            IconBtn::new("jq-btn", "UserGroupIcon", 22.)
                .btn(Btn::Lg)
                .round()
                .render(&t)
                .tooltip(ui::tooltip(tr("Listen with other people")))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.pop.remote_open = false;
                    this.pop.jam_open = !this.pop.jam_open;
                    cx.notify();
                })),
        );
        if live {
            b = b.child(dot(&t));
        }
        b.into_any_element()
    }

    /// Both popovers, drawn above everything (portal).
    pub fn render_popovers(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.pop.remote_open && !self.pop.jam_open {
            return None;
        }
        let t = ui::theme(cx);
        let vp = window.viewport_size();
        let (vw, vh) = (f32::from(vp.width), f32::from(vp.height));
        let key = if self.pop.remote_open { "rq" } else { "jq" };
        let (_, top, right, _) = ui::anchor_rect(key).unwrap_or((vw - 60., vh - 60., vw - 16., vh - 16.));
        let bottom = (vh - top + 10.).max(8.);
        let r = (vw - right).max(8.);
        let body = if self.pop.remote_open { self.remote_pop(&t, cx) } else { self.jam_pop(&t, window, cx) };
        let pop = div()
            .id("pop")
            .absolute()
            .bottom(px(bottom))
            .right(px(r))
            .w(px(380f32.min(vw - 24.)))
            .p(px(14.))
            .rounded(px(16.))
            .border_1()
            .border_color(t.line_2)
            .bg(mix(t.bg_elev, hex(0x0c0b0a), 0.96))
            .shadow(vec![ui::shadow(0., 12., 40., t.shadow_color())])
            .font_family(ui::FONT).font_features(ui::features())
            .text_color(t.text)
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_popovers(cx)))
            .child(body)
            .child(ui::overlay_mark("popover"));
        Some(deferred(div().absolute().inset_0().child(pop)).with_priority(40).into_any_element())
    }

    fn pop_head(&self, title: String, sub: String, t: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let (h, tx) = (t.bg_hover, t.text);
        div()
            .flex()
            .items_start()
            .gap(px(10.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_size(px(15.)).font_family(crate::ui::fam(15.)).font_weight(ui::fw(650.)).child(title))
                    .child(div().mt(px(4.)).text_size(px(12.)).line_height(px(16.)).text_color(t.text_2).child(sub)),
            )
            .child(
                div()
                    .id("pop-x")
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(28.))
                    .rounded(px(8.))
                    .text_color(t.text_3)
                    .cursor_pointer()
                    .hover(move |s| s.bg(h).text_color(tx))
                    .on_click(cx.listener(|this, _, _, cx| this.close_popovers(cx)))
                    .child(icon("Cancel01Icon", 18.)),
            )
    }

    fn remote_pop(&mut self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let info = self.pop.remote.clone();
        let busy = self.pop.remote_busy;
        let mut col = div().flex().flex_col().child(
            self.pop_head(
                tr("Phone remote"),
                tr("Control Tarn from your phone's browser on the same Wi-Fi. Stays on until you turn it off"),
                t,
                cx,
            )
            .mb(px(12.)),
        );
        col = col.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .min_h(px(40.))
                .text_size(px(14.))
                .font_weight(ui::fw(550.))
                .child(tr("Phone remote"))
                .child(widgets::toggle("rq-tog", info.running, busy, cx).on_click(cx.listener(move |this, _, _, cx| {
                    if !busy {
                        let on = !this.pop.remote.running;
                        this.remote_set(on, cx);
                    }
                }))),
        );
        // The other thing to do with a device.
        let hov = t.bg_hover;
        let tv = div()
            .id("rq-tv")
            .flex()
            .items_center()
            .gap(px(10.))
            .mt(px(12.))
            .px(px(10.))
            .h(px(40.))
            .rounded(px(10.))
            .bg(t.bg)
            .text_size(px(13.5))
            .font_weight(ui::fw(550.))
            .cursor_pointer()
            .hover(move |s| s.bg(hov))
            .on_click(cx.listener(|this, _, _, cx| this.open_tv_here(cx)))
            .child(icon("CastIcon", 18.))
            .child(div().flex_1().child(match &self.tv.now.name {
                Some(n) if self.tv_on() => trf("Playing on {name}", &[("name", n)]),
                _ => tr("Play on a TV or speaker"),
            }))
            .child(icon("ArrowRight01Icon", 16.));
        if let Some(e) = &info.error {
            col = col.child(div().mt(px(8.)).text_size(px(12.)).text_color(t.danger).child(e.clone()));
        }
        if let (true, Some(svg)) = (info.running, info.qr_svg.as_ref()) {
            let path = crate::assets::put_dynamic(&format!("qr-{}.svg", hash(svg)), svg.clone().into_bytes());
            let url = info.url.clone().unwrap_or_default();
            let (tc, bc) = (t.text, rgba8(t.accent_rgb[0], t.accent_rgb[1], t.accent_rgb[2], 0.4));
            col = col.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(14.))
                    .mt(px(12.))
                    .child(
                        div()
                            .flex_none()
                            .size(px(128.))
                            .rounded(px(14.))
                            .overflow_hidden()
                            .bg(gpui::white())
                            .child(gpui::img(path).size(px(128.))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .min_w_0()
                            .flex_1()
                            .child(div().text_size(px(14.)).font_weight(ui::fw(700.)).child(tr("Scan with your phone camera")))
                            .child(meta(t, tr("Search songs, control playback, queue and lyrics. Same Wi-Fi only.")))
                            .child(
                                div()
                                    .id("rq-url")
                                    .px(px(10.))
                                    .py(px(8.))
                                    .rounded(px(10.))
                                    .bg(t.bg)
                                    .border_1()
                                    .border_color(t.line)
                                    .text_size(px(11.))
                                    .text_color(t.text_2)
                                    .cursor_pointer()
                                    .hover(move |s| s.text_color(tc).border_color(bc))
                                    .tooltip(ui::tooltip(tr("Copy link")))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(u) = this.pop.remote.url.clone() {
                                            cx.write_to_clipboard(ClipboardItem::new_string(u));
                                            this.copy_flag(0, cx);
                                        }
                                    }))
                                    .child(url),
                            )
                            .child(meta(
                                t,
                                if self.pop.remote_copied {
                                    tr("Copied")
                                } else {
                                    tr("Anyone with this link on your network can control playback. The link stays the same when Tarn restarts.")
                                },
                            )),
                    ),
            );
        }
        col.child(tv).into_any_element()
    }

    fn jam_pop(&mut self, t: &Theme, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let j = self.jam.clone().unwrap_or_else(jam_off);
        let sub = match j.mode.as_str() {
            "hosting" => {
                if j.guests == 1 {
                    tr("1 person is listening with you")
                } else {
                    trf("{n} people are listening with you", &[("n", &j.guests.to_string())])
                }
            }
            "joined" => j.error.clone().unwrap_or_else(|| match &j.host_name {
                Some(h) => trf("You are listening together with {name}", &[("name", h)]),
                None => tr("Following the host"),
            }),
            _ => tr("Same music, in sync. Friends follow your playback and can add songs to your queue"),
        };
        let mut col = div().flex().flex_col().gap(px(12.)).child(self.pop_head(tr("Listen with other people"), sub, t, cx));
        let [ar, ag, ab] = t.accent_rgb;
        let acc_border = rgba8(ar, ag, ab, 0.4);
        if j.mode == "hosting" && j.code.is_some() {
            let code = j.code.clone().unwrap_or_default();
            if let Some(short) = j.short.clone() {
                col = col.child(
                    div()
                        .id("jq-code")
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(2.))
                        .px(px(12.))
                        .py(px(10.))
                        .rounded(px(12.))
                        .bg(t.bg)
                        .border_1()
                        .border_color(t.line)
                        .cursor_pointer()
                        .hover(move |s| s.border_color(acc_border))
                        .tooltip(ui::tooltip(tr("Copy code")))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(short.clone()));
                            this.copy_flag(2, cx);
                        }))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(t.text_3)
                                .child((if self.pop.jam_copied_code { tr("Copied") } else { tr("Code") }).to_uppercase()),
                        )
                        .child(
                            div()
                                .text_size(px(30.))
                                .line_height(px(34.5))
                                .font_weight(ui::fw(700.))
                                .font_family("monospace")
                                .text_color(t.text)
                                .child(fmt_short(j.short.as_deref().unwrap_or(""))),
                        ),
                );
            } else {
                let c2 = code.clone();
                col = col.child(link_box("jq-link", code.clone(), t).on_click(cx.listener(move |this, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(c2.clone()));
                    this.copy_flag(1, cx);
                })));
            }
            let c3 = code.clone();
            col = col.child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(big_btn("jq-copy", if self.pop.jam_copied { tr("Copied") } else { tr("Copy invite link") }, false, t).on_click(
                        cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(c3.clone()));
                            this.copy_flag(1, cx);
                        }),
                    ))
                    .child(sec_btn("jq-stop", tr("Stop"), false, t).on_click(cx.listener(|this, _, _, cx| this.jam_leave(cx)))),
            );
            if !j.people.is_empty() {
                col = col.child(chips(&j.people, None, t));
            }
            if code.starts_with("https://") {
                let on = self.settings.jam_discord_button;
                col = col.child(row_toggle(
                    tr("Show a Join button on Discord"),
                    tr("Everyone who sees your Discord status can join. Turn it off to invite people yourself"),
                    widgets::toggle("jq-discord", on, false, cx).on_click(cx.listener(|this, _, _, cx| {
                        this.settings.jam_discord_button = !this.settings.jam_discord_button;
                        this.save_settings(cx);
                    })),
                    t,
                ));
            } else {
                col = col.child(meta2(t, tr("This link only works on your Wi-Fi. Turn on the public server to invite people anywhere")));
            }
            if let Some(e) = &j.error {
                col = col.child(div().text_size(px(12.)).text_color(t.danger).child(e.clone()));
            }
        } else if j.mode == "joined" {
            if let Some(f) = &j.following {
                let rtt = j.rtt_ms.map(|r| format!(" · {r} ms")).unwrap_or_default();
                col = col.child(meta2(t, format!("{}: {f}{rtt}", tr("Now playing"))));
            }
            if j.host_name.is_some() || !j.people.is_empty() {
                col = col.child(chips(&j.people, j.host_name.as_deref(), t));
            }
            col = col
                .child(meta2(t, tr("The host picks the songs. You can add songs to their queue from the menu")))
                .child(div().flex().gap(px(8.)).child(sec_btn("jq-leave", tr("Leave"), false, t).on_click(cx.listener(|this, _, _, cx| this.jam_leave(cx)))));
        } else {
            let busy = self.pop.jam_busy;
            if self.pop.jam_invite {
                col = col.child(meta2(t, tr("You were invited to a listening session. Join it?")));
            } else {
                col = col.child(div().flex().child(big_btn("jq-start", tr("Start listening together"), busy, t).on_click(cx.listener(move |this, _, _, cx| {
                    if !busy {
                        this.jam_start(cx)
                    }
                }))));
            }
            let code_empty = self.pop.code_in.read(cx).value().trim().is_empty();
            let acct = self.auth.account.as_ref().map(|a| a.name.clone()).unwrap_or_default();
            self.pop.prefs.account_name = acct.clone();
            let ph = format!("{}: {}", tr("Your name"), if acct.is_empty() { "Guest".to_string() } else { acct });
            self.pop.name_in.update(cx, |i, _| i.set_placeholder(ph));
            for inp in [&self.pop.code_in, &self.pop.name_in] {
                inp.update(cx, |i, _| {
                    i.color = t.text;
                    i.placeholder_color = t.text_3;
                    i.cursor_color = t.text;
                });
            }
            col = col
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(field(self.pop.code_in.clone(), t))
                        .child(sec_btn("jq-join", tr("Join"), busy || code_empty, t).on_click(cx.listener(move |this, _, _, cx| {
                            if !this.pop.jam_busy && !this.pop.code_in.read(cx).value().trim().is_empty() {
                                this.jam_join(cx)
                            }
                        }))),
                )
                .child(field(self.pop.name_in.clone(), t));
            if !PUBLIC_JAM_SERVER.is_empty() {
                col = col.child(row_toggle(
                    tr("Use the public server"),
                    tr("Lets friends join from anywhere. Off keeps it on your network; the server sees your IP and what is playing"),
                    widgets::toggle("jq-public", self.pop.prefs.use_public, false, cx).on_click(cx.listener(|this, _, _, cx| {
                        this.pop.prefs.use_public = !this.pop.prefs.use_public;
                        this.pop.prefs.save();
                        cx.notify();
                    })),
                    t,
                ));
            }
            if let Some(e) = &j.error {
                col = col.child(div().text_size(px(12.)).text_color(t.danger).child(e.clone()));
            }
            // In the same room it's the other thing: one speaker, many phones.
            col = col.child(div().h(px(1.)).bg(t.line)).child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(div().flex_1().min_w_0().child(ui::txt(13.5, 18., 550., t.text).child(tr("Party"))).child(meta2(t, tr("Everyone in the room asks for songs and votes from their phone"))))
                    .child(sec_btn("jq-party", tr("Start"), false, t).on_click(cx.listener(|this, _, _, cx| this.open_votes(cx)))),
            );
        }
        col.into_any_element()
    }
}

trait Pipe: Sized {
    fn pipe<R>(self, f: impl FnOnce(Self) -> R) -> R {
        f(self)
    }
}
impl<T> Pipe for T {}

pub(crate) fn hash(s: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

fn dot(t: &Theme) -> gpui::Div {
    div()
        .absolute()
        .top(px(8.))
        .right(px(8.))
        .size(px(6.))
        .rounded_full()
        .bg(t.accent)
        .shadow(vec![gpui::BoxShadow {
            color: t.bg_player,
            offset: gpui::point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(2.),
            inset: false,
        }])
}

fn meta(t: &Theme, s: impl Into<SharedString>) -> gpui::Div {
    div().text_size(px(11.)).line_height(px(15.)).text_color(t.text_3).child(s.into())
}

fn meta2(t: &Theme, s: impl Into<SharedString>) -> gpui::Div {
    div().text_size(px(12.)).line_height(px(16.)).text_color(t.text_2).child(s.into())
}

fn link_box(id: &'static str, s: String, t: &Theme) -> gpui::Stateful<gpui::Div> {
    let (tc, bc) = (t.text, rgba8(t.accent_rgb[0], t.accent_rgb[1], t.accent_rgb[2], 0.4));
    div()
        .id(id)
        .px(px(10.))
        .py(px(8.))
        .rounded(px(10.))
        .bg(t.bg)
        .border_1()
        .border_color(t.line)
        .text_size(px(11.))
        .text_color(t.text_2)
        .cursor_pointer()
        .hover(move |s| s.text_color(tc).border_color(bc))
        .child(s)
}

fn big_btn(id: &'static str, s: String, disabled: bool, t: &Theme) -> gpui::Stateful<gpui::Div> {
    let mut b = div()
        .id(id)
        .flex_1()
        .flex()
        .justify_center()
        .px(px(14.))
        .py(px(12.))
        .rounded(px(12.))
        .bg(t.accent)
        .text_color(hex(0x1a1209))
        .text_size(px(14.))
        .font_weight(ui::fw(650.))
        .child(s);
    if disabled {
        b = b.opacity(0.5);
    } else {
        b = b.cursor_pointer().hover(|s| s.opacity(0.94));
    }
    b
}

fn sec_btn(id: &'static str, s: String, disabled: bool, t: &Theme) -> gpui::Stateful<gpui::Div> {
    let h = t.bg_hover;
    let mut b = div()
        .id(id)
        .flex_none()
        .px(px(14.))
        .py(px(12.))
        .rounded(px(12.))
        .border_1()
        .border_color(t.line_2)
        .text_size(px(13.))
        .font_weight(ui::fw(600.))
        .child(s);
    if disabled {
        b = b.opacity(0.5);
    } else {
        b = b.cursor_pointer().hover(move |s| s.bg(h));
    }
    b
}

fn field(inp: Entity<TextInput>, t: &Theme) -> gpui::Div {
    div()
        .flex_1()
        .min_w_0()
        .px(px(12.))
        .py(px(10.))
        .rounded(px(10.))
        .border_1()
        .border_color(t.line_2)
        .cursor_text()
        .child(inp)
}

fn chips(people: &[String], host: Option<&str>, t: &Theme) -> gpui::Div {
    let mut d = div().flex().flex_wrap().gap(px(6.));
    let [ar, ag, ab] = t.accent_rgb;
    if let Some(h) = host {
        d = d.child(
            div()
                .text_size(px(12.))
                .px(px(10.))
                .py(px(4.))
                .rounded_full()
                .bg(t.bg)
                .border_1()
                .border_color(rgba8(ar, ag, ab, 0.5))
                .text_color(t.text)
                .child(h.to_string()),
        );
    }
    for n in people {
        d = d.child(
            div()
                .text_size(px(12.))
                .px(px(10.))
                .py(px(4.))
                .rounded_full()
                .bg(t.bg)
                .border_1()
                .border_color(t.line)
                .text_color(t.text_2)
                .child(n.clone()),
        );
    }
    d
}

fn row_toggle(label: String, small: String, tog: impl IntoElement, t: &Theme) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .text_size(px(13.5))
        .font_weight(ui::fw(550.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(label)
                .child(div().mt(px(3.)).text_size(px(11.)).line_height(px(15.)).font_weight(ui::fw(400.)).text_color(t.text_3).child(small)),
        )
        .child(tog)
}
