//! Where the sound goes: this computer, or a TV or speaker of the network.
//! There is no button for it. The menu opens with a right click on the volume,
//! from the phone remote, the palette and Settings; while something else plays,
//! the volume button becomes the way back.

use std::time::Instant;

use gpui::Context;
use serde::Deserialize;
use tarn_lib::tv::Target;

use crate::app::Tarn;
use crate::bridge::Bridge;
use crate::i18n::{tr, trf};
use crate::menus::MenuEntry;

/// `tv` events of the library.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Now {
    pub name: Option<String>,
    pub connected: bool,
    pub lag: u64,
}

#[derive(Default)]
pub struct TvUi {
    pub now: Now,
    list: Vec<Target>,
    looked: Option<Instant>,
    looking: bool,
    /// Right and bottom edge of the menu.
    at: (f32, f32),
}

impl Tarn {
    /// The sound is on another device.
    pub fn tv_on(&self) -> bool {
        self.tv.now.connected
    }

    /// Seconds the device is behind, so the lyrics match what is heard.
    pub fn tv_lag(&self) -> f64 {
        if self.tv.now.connected {
            self.tv.now.lag as f64 / 1000.
        } else {
            0.
        }
    }

    /// Above the volume, wherever that is right now.
    pub fn open_tv_here(&mut self, cx: &mut Context<Self>) {
        let (r, b) = crate::ui::anchor_rect("vol").or_else(|| crate::ui::anchor_rect("vp")).map(|(_, t, r, _)| (r, t - 8.)).unwrap_or((self.win_w - 24., self.win_h - 110.));
        self.open_tv(r, b, cx);
    }

    /// The menu, with its lower right corner at `right`, `bottom`.
    pub fn open_tv(&mut self, right: f32, bottom: f32, cx: &mut Context<Self>) {
        self.close_popovers(cx);
        self.tv.at = (right, bottom);
        if !self.tv.looking && self.tv.looked.is_none_or(|t| t.elapsed().as_secs() > 20) {
            self.tv_look(cx);
        }
        self.tv_menu(cx);
    }

    fn tv_look(&mut self, cx: &mut Context<Self>) {
        let bridge = cx.global::<Bridge>();
        let Some(be) = bridge.be.clone() else { return };
        self.tv.looking = true;
        let found = bridge.run(async move { be.tv_find().await });
        cx.spawn(async move |this, cx| {
            let list = found.await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                this.tv.looking = false;
                this.tv.looked = Some(Instant::now());
                this.tv.list = list;
                if this.menu.is_some() && this.menu_kind == Some("tv") {
                    this.tv_menu(cx);
                }
            });
        })
        .detach();
    }

    fn tv_menu(&mut self, cx: &mut Context<Self>) {
        let cur = self.tv.now.name.clone();
        let tick = |on: bool, other: &'static str| if on { "Tick02Icon" } else { other };
        let mut out = vec![MenuEntry::new(tr("This computer"), |this, _, cx| this.tv_stop(cx)).icon(tick(cur.is_none(), "VolumeHighIcon"))];
        for t in &self.tv.list {
            let me = t.clone();
            out.push(MenuEntry::new(t.name.clone(), move |this, _, cx| this.tv_start(me.clone(), cx)).icon(tick(cur.as_deref() == Some(&t.name), "CastIcon")));
        }
        if self.tv.looking {
            out.push(MenuEntry::new(tr("Looking for TVs and speakers…"), |_, _, _| {}).disabled(true));
        } else if self.tv.list.is_empty() {
            out.push(MenuEntry::new(tr("No TV or speaker found on this Wi-Fi"), |_, _, _| {}).disabled(true));
            out.push(
                MenuEntry::new(tr("Look again"), |this, _, cx| {
                    this.tv.looked = None;
                    let (r, b) = this.tv.at;
                    let me = cx.entity();
                    cx.defer(move |cx| me.update(cx, |this, cx| this.open_tv(r, b, cx)));
                })
                .icon("Search01Icon"),
            );
        }
        let (r, b) = self.tv.at;
        let (w, h) = (236., out.len() as f32 * 40. + 14.);
        self.open_menu((r - w).max(8.), (b - h).max(8.), out, cx);
        self.menu_kind = Some("tv");
    }

    pub fn tv_stop(&mut self, _cx: &mut Context<Self>) {
        tarn_lib::tv::stop();
    }

    fn tv_start(&mut self, target: Target, cx: &mut Context<Self>) {
        if self.spotify_song() {
            self.info(tr("Spotify plays on other devices by itself: pick one in the Spotify app"), 5000, cx);
            return;
        }
        let bridge = cx.global::<Bridge>();
        let Some(be) = bridge.be.clone() else { return };
        let name = target.name.clone();
        let done = bridge.run(async move { be.tv_start(target).await });
        self.info(trf("Connecting to {name}…", &[("name", &name)]), 3000, cx);
        cx.spawn(async move |this, cx| {
            let r = done.await.unwrap_or(Ok(()));
            let _ = this.update(cx, |this, cx| match r {
                Ok(()) => this.info(trf("Playing on {name}", &[("name", &name)]), 2600, cx),
                Err(_) => {
                    this.toast(trf("Couldn't connect to {name}", &[("name", &name)]), crate::app::ToastKind::Error, 5000, cx);
                }
            });
        })
        .detach();
    }

    pub fn on_tv(&mut self, now: Now, cx: &mut Context<Self>) {
        self.tv.now = now;
        cx.notify();
    }
}
