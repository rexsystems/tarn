//! Modal dialogs (NewPlaylist, EditPlaylist, ImportPlaylist, Shortcuts, ...).

use gpui::Context;

use crate::app::Tarn;

#[derive(Clone, Debug)]
pub enum Dialog {
    /// NewPlaylist.svelte; `Some(videoId)` adds that track once created.
    NewPlaylist { add: Option<String> },
}

impl Tarn {
    pub fn open_new_playlist(&mut self, add: Option<String>, cx: &mut Context<Self>) {
        self.close_menu(cx);
        self.dialog = Some(Dialog::NewPlaylist { add });
        cx.notify();
    }

    pub fn open_mini(&mut self, cx: &mut Context<Self>) {
        crate::mini::open_mini(cx);
    }
}
