//! Modal dialogs (NewPlaylist, EditPlaylist, ImportPlaylist, Shortcuts, ...).

use gpui::Context;

use crate::app::Tarn;

#[derive(Clone, Debug)]
pub enum Dialog {
    /// NewPlaylist.svelte; `Some(videoId)` adds that track once created.
    NewPlaylist { add: Option<String> },
    ImportPlaylist,
    /// EditPlaylist.svelte.
    EditPlaylist(EditPl),
}

#[derive(Clone, Debug)]
pub struct EditPl {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub privacy: Option<String>,
    pub cover: Option<String>,
    pub covers: Vec<String>,
    pub start_delete: bool,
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
                this.info(crate::i18n::tr("You can only edit playlists you made"), 2600, cx);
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
                    start_delete,
                };
                this.close_menu(cx);
                this.dialog = Some(Dialog::EditPlaylist(ed));
                cx.notify();
            };
            if let Some(desc) = open_desc {
                finish(this, desc, cx);
            } else {
                this.call::<tarn_lib::models::Collection>("get_playlist_head", serde_json::json!({ "id": b3 }), cx, move |this, r, cx| {
                    finish(this, r.ok().and_then(|c| c.description), cx)
                });
            }
        };
        match known {
            Some(v) => go(self, Some(v), cx),
            None => {
                self.call::<Option<String>>("playlist_privacy", serde_json::json!({ "playlistId": b_outer }), cx, move |this, r, cx| match r {
                    Ok(p) => go(this, p, cx),
                    Err(e) => this.fail(&e, "Couldn't open this playlist for editing", cx),
                });
            }
        }
    }

    /// `api.openLogin()`: the backend opens the YouTube Music sign-in window.
    pub fn open_login(&mut self, cx: &mut Context<Self>) {
        self.send_or_fail("open_login", serde_json::json!({}), "Couldn't open sign-in", cx);
    }

    pub fn open_mini(&mut self, cx: &mut Context<Self>) {
        crate::mini::open_mini(cx);
    }
}
