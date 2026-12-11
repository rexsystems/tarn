//! Modal dialogs (NewPlaylist, EditPlaylist, ImportPlaylist, Shortcuts, ...).

use gpui::Context;

use crate::app::Tarn;

#[derive(Clone, Debug)]
pub enum Dialog {
    /// NewPlaylist.svelte; `Some(videoId)` adds that track once created.
    NewPlaylist { add: Option<String> },
    ImportPlaylist,
}

impl Tarn {
    pub fn open_new_playlist(&mut self, add: Option<String>, cx: &mut Context<Self>) {
        self.close_menu(cx);
        self.dialog = Some(Dialog::NewPlaylist { add });
        cx.notify();
    }

    /// `importOpen = true` (ImportPlaylist dialog).
    pub fn open_import(&mut self, cx: &mut Context<Self>) {
        self.close_menu(cx);
        self.dialog = Some(Dialog::ImportPlaylist);
        cx.notify();
    }

    /// `api.openLogin()`: the backend opens the YouTube Music sign-in window.
    pub fn open_login(&mut self, cx: &mut Context<Self>) {
        self.send_or_fail("open_login", serde_json::json!({}), "Couldn't open sign-in", cx);
    }

    pub fn open_mini(&mut self, cx: &mut Context<Self>) {
        crate::mini::open_mini(cx);
    }
}
