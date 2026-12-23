//! Settings, Spotify: the two things to set up once, and the source.

use super::*;
use tarn_lib::spotify::soloist::{self, Status};

const DASHBOARD: &str = "https://developer.spotify.com/dashboard/create";
const KEYS: &str = "https://developer.spotify.com/dashboard/soloist";

pub struct SpotifyUi {
    pub client: Entity<TextInput>,
    pub key: Entity<TextInput>,
    /// Waiting for the browser.
    signing: bool,
    saving: bool,
    err: Option<String>,
    key_err: Option<String>,
    /// Asked to change the key.
    rekey: bool,
    copied: bool,
}

impl SpotifyUi {
    pub fn new(cx: &mut Context<Tarn>) -> Self {
        let mut field = |hint: String, masked: bool, submit: fn(&mut Tarn, &mut Context<Tarn>)| {
            let e = cx.new(|cx| {
                let mut i = TextInput::new(hint, cx);
                i.font_size = 13.;
                i.line_height = 22.;
                i.masked = masked;
                i
            });
            cx.subscribe(&e, move |this: &mut Tarn, _, ev: &InputEvent, cx| match ev {
                InputEvent::Submit => submit(this, cx),
                _ => cx.notify(),
            })
            .detach();
            e
        };
        let client = field("Client ID".into(), false, |s, cx| s.sp_sign_in(cx));
        let key = field(tr("Soloist key"), true, |s, cx| s.sp_save_key(cx));
        let known = tarn_lib::spotify::client_id();
        client.update(cx, |i, cx| i.set_value(&known, cx));
        Self { client, key, signing: false, saving: false, err: None, key_err: None, rekey: false, copied: false }
    }
}

impl Tarn {
    fn sp_sign_in(&mut self, cx: &mut Context<Self>) {
        let id = self.set.sp.client.read(cx).value().trim().to_string();
        if id.is_empty() || self.set.sp.signing {
            return;
        }
        self.set.sp.signing = true;
        self.set.sp.err = None;
        cx.notify();
        let (tx, rx) = futures::channel::oneshot::channel::<String>();
        cx.spawn(async move |_, cx| {
            if let Ok(url) = rx.await {
                cx.update(|cx| cx.open_url(&url));
            }
        })
        .detach();
        let bridge = cx.global::<Bridge>().clone();
        let done = bridge.run(async move {
            tarn_lib::spotify::login(&id, move |url| {
                let _ = tx.send(url);
            })
            .await
            .map_err(|e| e.to_string())
        });
        cx.spawn(async move |this, cx| {
            let r = done.await.unwrap_or_else(|| Err("cancelled".into()));
            let _ = this.update(cx, |this, cx| {
                this.set.sp.signing = false;
                match r {
                    Ok(_) => {
                        this.set_source(true, cx);
                        cx.activate(true);
                    }
                    Err(e) if e == "cancelled" => {}
                    Err(e) => this.set.sp.err = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn sp_save_key(&mut self, cx: &mut Context<Self>) {
        let key = self.set.sp.key.read(cx).value().trim().to_string();
        if key.is_empty() || self.set.sp.saving {
            return;
        }
        self.set.sp.saving = true;
        self.set.sp.key_err = None;
        cx.notify();
        let bridge = cx.global::<Bridge>().clone();
        let done = bridge.run(async move { soloist::set_key(&key).await.map_err(|e| e.to_string()) });
        cx.spawn(async move |this, cx| {
            let r = done.await.unwrap_or_else(|| Err("cancelled".into()));
            let _ = this.update(cx, |this, cx| {
                this.set.sp.saving = false;
                match r {
                    // Soloist has it now: nothing here keeps it.
                    Ok(()) => {
                        this.set.sp.rekey = false;
                        this.set.sp.key.update(cx, |i, cx| i.set_value("", cx))
                    }
                    Err(e) => this.set.sp.key_err = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn sp_line(&self, t: &Theme, text: impl Into<SharedString>) -> Div {
        div().text_size(px(13.)).line_height(px(19.)).text_color(t.text_2).child(text.into())
    }

    /// A step: number or check, title, what follows under it.
    fn sp_step(&self, n: &'static str, done: bool, title: String, t: &Theme) -> Div {
        let mark = div()
            .flex_none()
            .size(px(24.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(13.))
            .font_weight(fw(650.))
            .when(done, |d| d.bg(t.accent).text_color(t.accent_fg).child(icon("Tick02Icon", 15.)))
            .when(!done, |d| d.bg(t.bg_active).text_color(t.text).child(n));
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(mark)
            .child(div().min_w_0().text_size(px(15.)).line_height(px(20.)).font_weight(fw(550.)).text_color(t.text).child(title))
    }

    fn sp_input(&self, id: &'static str, e: &Entity<TextInput>, button: gpui::AnyElement, t: &Theme, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(div().flex_1().min_w(px(200.)).max_w(px(420.)).child(self.scr_input(id, e, false, t, cx)))
            .child(button)
    }

    pub(super) fn sec_spotify(&mut self, tiny: bool, t: &Theme, cx: &mut Context<Self>) -> Vec<It> {
        let status = soloist::status();
        if status == Status::Unsupported {
            let label = tr("Not on this computer");
            let meta = tr("Spotify has no player for Macs with Intel or Windows on ARM.");
            return vec![It { text: format!("spotify {label} {meta}"), el: self.row(tiny, lb(t, None, label, Some(meta)), div()), row: true }];
        }
        let body = |d: Div| div().flex().flex_col().gap(px(10.)).py(px(14.)).child(d);
        let under = || div().flex().flex_col().gap(px(8.)).when(!tiny, |d| d.pl(px(34.)));
        let mut v = vec![];

        // ---- the source, once there is one to choose
        let account = tarn_lib::spotify::account_info();
        if account.is_some() {
            v.push(self.dd_row(
                tiny,
                "music_source",
                Some("MusicNote01Icon"),
                tr("Music source"),
                Some(tr("Search, Home and your library come from here. The two never mix")),
                if self.on_spotify() { "spotify" } else { "youtube" },
                vec![("youtube".into(), "YouTube Music".into()), ("spotify".into(), "Spotify".into())],
                Rc::new(|this, v, cx| this.set_source(v == "spotify", cx)),
                t,
                cx,
            ));
        }

        // ---- 1: the account
        let mut one = under();
        if let Some(a) = &account {
            let out = self.btn("sp-out", tr("Sign out"), true, t).on_click(cx.listener(|this, _, _, cx| {
                this.set_source(false, cx);
                tarn_lib::spotify::sign_out();
                cx.notify();
            }));
            one = one.child(div().flex().flex_wrap().items_center().gap(px(10.)).child(self.sp_line(t, trf("Signed in as {name}", &[("name", &a.name)]))).child(out));
        } else {
            let copied = self.set.sp.copied;
            let hov = t.bg_active;
            let uri = div()
                .id("sp-uri")
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.))
                .px(px(10.))
                .py(px(5.))
                .rounded(px(8.))
                .bg(t.bg_hover)
                .cursor_pointer()
                .hover(move |s| s.bg(hov))
                .text_size(px(13.))
                .line_height(px(18.))
                .text_color(t.text)
                .child(tarn_lib::spotify::REDIRECT)
                .child(div().text_color(t.text_2).child(icon(if copied { "Tick02Icon" } else { "Copy01Icon" }, 15.)))
                .tooltip(ui::tooltip(tr("Copy")))
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(tarn_lib::spotify::REDIRECT.into()));
                    this.set.sp.copied = true;
                    cx.notify();
                }));
            let open = self.btn("sp-dash", tr("Open Spotify's page"), true, t).on_click(cx.listener(|_, _, _, cx| cx.open_url(DASHBOARD)));
            let go = if self.set.sp.signing {
                self.btn("sp-stop", tr("Cancel"), true, t).on_click(cx.listener(|_, _, _, _| tarn_lib::spotify::cancel_login())).into_any_element()
            } else {
                ui::text_btn("sp-in", tr("Sign in"), BtnStyle::Primary, true, t).on_click(cx.listener(|this, _, _, cx| this.sp_sign_in(cx))).into_any_element()
            };
            let e = self.set.sp.client.clone();
            one = one
                .child(self.sp_line(t, tr("Make an app on Spotify's page (any name and description), tick Web API, and paste this as the Redirect URI:")))
                .child(div().flex().flex_wrap().items_center().gap(px(8.)).child(uri).child(open))
                .child(self.sp_line(t, tr("Save it, then copy its Client ID here:")))
                .child(self.sp_input("sp-client", &e, go, t, cx));
            if self.set.sp.signing {
                one = one.child(self.sp_line(t, tr("Finish signing in to Spotify in your browser")));
            }
            if let Some(e) = &self.set.sp.err {
                one = one.child(self.sp_line(t, tr(e)).text_color(t.danger));
            }
        }
        let title = tr("Your library");
        v.push(It {
            text: format!("spotify client id web api library biblioteca {title}"),
            el: body(self.sp_step("1", account.is_some(), title, t)).child(one),
            row: true,
        });

        // ---- 2: the sound
        let ready = status == Status::Ready;
        let mut two = under();
        // Turned down, the field for another key comes back by itself.
        let ask = !soloist::has_key() || self.set.sp.rekey || status == Status::Refused;
        if soloist::has_key() || matches!(status, Status::Downloading(_)) {
            let line = match &status {
                Status::Downloading(p) => trf("Downloading Spotify's player… {p}%", &[("p", &p.to_string())]),
                Status::Starting => tr("Starting Spotify's player…"),
                Status::NeedsPairing => tr("Last step: open Spotify on your phone or computer, play anything, tap the devices icon and pick “Tarn”. Only this once, on the same Wi-Fi."),
                Status::Pairing => tr("Spotify found Tarn. Connecting…"),
                Status::Refused => tr("Spotify found Tarn but refused the Soloist key. Make a new one on Spotify's page, with your Premium account, and paste it here. It starts with spak_ and isn't the Client ID or the Client Secret."),
                Status::Ready => tr("Connected. Spotify songs play through Spotify's own player."),
                Status::Failed(e) => trf("Spotify's player isn't working: {error}", &[("error", &tr(e))]),
                _ => tr("Starts when Spotify is the music source."),
            };
            let line = self.sp_line(t, line);
            let line = match status {
                Status::NeedsPairing | Status::Pairing => line.text_color(t.text),
                Status::Failed(_) | Status::Refused => line.text_color(t.danger),
                _ => line,
            };
            two = two.child(line);
            if status == Status::NeedsPairing {
                two = two.child(self.sp_line(t, tr("The Spotify app on this computer works too, and gets past most network problems.")));
                #[cfg(windows)]
                if soloist::unseen() {
                    let fix = self.btn("sp-fw", tr("Allow it in Windows Firewall"), true, t).on_click(cx.listener(|_, _, _, _| {
                        std::thread::spawn(soloist::allow_in_firewall);
                    }));
                    two = two.child(self.sp_line(t, tr("If Tarn doesn't show up on the phone, or won't connect, Windows is probably blocking it:"))).child(div().flex().child(fix));
                }
            }
            if soloist::has_key() {
                let off = self.btn("sp-rm", tr("Remove"), true, t).on_click(cx.listener(|_, _, _, cx| {
                    let bridge = cx.global::<Bridge>().clone();
                    let gone = bridge.run(async { tokio_remove().await });
                    cx.spawn(async move |this, cx| {
                        gone.await;
                        let _ = this.update(cx, |_, cx| cx.notify());
                    })
                    .detach();
                }));
                let mut acts = div().flex().flex_wrap().gap(px(8.));
                if !ask {
                    acts = acts.child(self.btn("sp-rekey", tr("Change the key"), true, t).on_click(cx.listener(|this, _, _, cx| {
                        this.set.sp.rekey = true;
                        cx.notify();
                    })));
                }
                two = two.child(acts.child(off));
            }
        }
        if ask && !matches!(status, Status::Downloading(_)) {
            let open = self.btn("sp-keys", tr("Open Spotify's page"), true, t).on_click(cx.listener(|_, _, _, cx| cx.open_url(KEYS)));
            let label = if self.set.sp.saving { tr("Saving…") } else { tr("Save") };
            let go = ui::text_btn("sp-save", label, BtnStyle::Primary, true, t).on_click(cx.listener(|this, _, _, cx| this.sp_save_key(cx))).into_any_element();
            let e = self.set.sp.key.clone();
            two = two
                .children((status != Status::Refused).then(|| self.sp_line(t, tr("Make a Soloist key on Spotify's page (it starts with spak_) and paste it here. Tarn then downloads Soloist, Spotify's own player. Don't share the key."))))
                .child(div().flex().child(open))
                .child(self.sp_input("sp-key", &e, go, t, cx));
        }
        if let Some(e) = &self.set.sp.key_err {
            two = two.child(self.sp_line(t, tr(e)).text_color(t.danger));
        }
        let title = tr("The sound");
        v.push(It { text: format!("spotify soloist premium lossless {title}"), el: body(self.sp_step("2", ready, title, t)).child(two), row: true });

        let note = tr("Needs Spotify Premium. Crossfade, equalizer, karaoke, lyrics and downloads aren't available for Spotify songs: Spotify's rules for apps.");
        v.push(It { text: format!("spotify {note}"), el: body(self.sp_line(t, note)), row: true });
        v
    }
}

/// Removing waits for the process to end: not on the interface's thread.
async fn tokio_remove() {
    let (tx, rx) = futures::channel::oneshot::channel();
    std::thread::spawn(move || {
        soloist::remove();
        let _ = tx.send(());
    });
    let _ = rx.await;
}
