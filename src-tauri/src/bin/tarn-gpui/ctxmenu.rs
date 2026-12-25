//! The entries of App.svelte's context menus: `buildMenu` (songs and
//! playlist / album / artist cards), `heroMenuEntries` (the "⋯" on a
//! playlist or album page), `playlistManageEntries` and `visEntries`, plus the
//! small library actions they run.

use gpui::{ClipboardItem, Context};
use serde_json::json;
use tarn_lib::local_files::is_local;
use tarn_lib::models::{Collection, Track};

use crate::actions::item_to_track;
use crate::app::{CollTarget, CtxTarget, Tarn, ToastKind, View};
use crate::i18n::{tr, trf};
use crate::menus::MenuEntry;
use crate::mixes::is_mix;
use crate::store;

pub fn bare_id(id: &str) -> &str {
    id.strip_prefix("VL").unwrap_or(id)
}

/// Lists that can't be saved, copied or shared: Liked music, Episodes, and the
/// daily mixes, which only exist in Tarn.
pub fn is_account_list(id: &str) -> bool {
    matches!(bare_id(id), "LM" | "SE") || is_mix(id)
}

/// Auto-made lists you can't edit: Liked, Episodes, mixes, Recaps.
pub fn is_system_playlist(id: &str) -> bool {
    let b = bare_id(id);
    b == "LM" || b == "SE" || b.starts_with("RD") || b.starts_with("LRYR") || is_mix(b)
}

/// format.ts `shareUrl`.
pub fn share_url(kind: &str, id: &str) -> String {
    if let Some(u) = tarn_lib::spotify::web_url(id) {
        return u;
    }
    match kind {
        "video" => format!("https://music.youtube.com/watch?v={id}"),
        "album" => format!("https://music.youtube.com/browse/{id}"),
        "playlist" => format!("https://music.youtube.com/playlist?list={}", bare_id(id)),
        _ => format!("https://music.youtube.com/channel/{id}"),
    }
}

/// playlistIo.ts `tracksToCsv`.
pub fn tracks_to_csv(tracks: &[Track]) -> String {
    let cell = |v: &str| {
        if v.contains(['"', ',', '\n', '\r', ';']) {
            format!("\"{}\"", v.replace('"', "\"\""))
        } else {
            v.to_string()
        }
    };
    let mut out = String::from("Title,Artist,Album,Duration,Video ID\r\n");
    for t in tracks {
        let row = [
            t.title.clone(),
            t.artists.join("; "),
            t.album.clone().unwrap_or_default(),
            t.duration.filter(|d| *d > 0).map(|d| d.to_string()).unwrap_or_default(),
            t.id.clone(),
        ];
        out.push_str(&row.iter().map(|c| cell(c)).collect::<Vec<_>>().join(","));
        out.push_str("\r\n");
    }
    out
}

fn sep(out: &mut Vec<MenuEntry>) {
    if out.last().is_some_and(|e| !matches!(e, MenuEntry::Sep)) {
        out.push(MenuEntry::Sep);
    }
}

pub fn vis_label(v: &str) -> &'static str {
    match v {
        "PUBLIC" => "Public",
        "UNLISTED" => "Unlisted",
        _ => "Private",
    }
}

pub fn vis_icon(v: &str) -> &'static str {
    match v {
        "PUBLIC" => "Globe02Icon",
        "UNLISTED" => "Link01Icon",
        _ => "SquareLock02Icon",
    }
}

/// Visibility of the open playlist (only set when this account owns it).
#[derive(Clone, Debug)]
pub struct PlPrivacy {
    pub id: String,
    pub value: String,
    pub busy: bool,
}

impl Tarn {
    /// The open playlist is this account's own (editable).
    pub fn col_owned(&self) -> bool {
        let Some(c) = self.collection.as_ref() else { return false };
        let pid = c.playlist_id.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| c.id.clone());
        c.kind == "playlist" && !is_system_playlist(&pid) && (c.owned || self.pl_privacy.as_ref().is_some_and(|p| bare_id(&pid) == p.id))
    }

    pub fn load_privacy_real(&mut self, id: &str, seq: u64, cx: &mut Context<Self>) {
        self.pl_privacy = None;
        let b = bare_id(id).to_string();
        if !self.auth.signed_in || self.off.offline || b == "LM" || b == "SE" || b.starts_with("RD") || is_mix(&b) {
            return;
        }
        self.call::<Option<String>>("playlist_privacy", json!({ "playlistId": b }), cx, move |this, r, cx| {
            if let Ok(Some(v)) = r {
                if seq == this.playlist_seq {
                    this.pl_privacy = Some(PlPrivacy { id: b, value: v, busy: false });
                    cx.notify();
                }
            }
        });
    }

    pub fn set_playlist_privacy(&mut self, v: &'static str, cx: &mut Context<Self>) {
        let Some(p) = self.pl_privacy.clone().filter(|p| !p.busy) else { return };
        let was = p.value.clone();
        self.pl_privacy = Some(PlPrivacy { value: v.into(), busy: true, ..p.clone() });
        cx.notify();
        let id = p.id.clone();
        self.call::<serde_json::Value>("playlist_set_privacy", json!({ "playlistId": p.id, "privacy": v }), cx, move |this, r, cx| {
            match r {
                Ok(_) => {
                    let label = tr(vis_label(v)).to_lowercase();
                    this.info(trf("Playlist is now {v}", &[("v", &label)]), 2400, cx);
                }
                Err(e) => {
                    if let Some(pp) = this.pl_privacy.as_mut().filter(|pp| pp.id == id) {
                        pp.value = was;
                    }
                    this.fail(&e, "Couldn't change who can see this playlist", cx);
                }
            }
            if let Some(pp) = this.pl_privacy.as_mut().filter(|pp| pp.id == id) {
                pp.busy = false;
            }
            cx.notify();
        });
    }

    pub fn copy_link(&mut self, kind: &str, id: &str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(share_url(kind, id)));
        self.info(tr("Link copied"), 1800, cx);
    }

    pub fn queue_add_msg(&mut self, tracks: Vec<Track>, next: bool, msg: String, cx: &mut Context<Self>) {
        // Spotify's songs and the others don't go in one queue. Tarn says so itself.
        let refused = self.player.track.as_ref().is_some_and(|c| tracks.iter().all(|t| tarn_lib::spotify::mixes(&c.id, &t.id)));
        self.call::<serde_json::Value>("queue_add", json!({ "tracks": tracks, "next": next }), cx, move |this, r, cx| match r {
            Ok(_) if refused => {}
            Ok(_) => this.info(msg, 2200, cx),
            Err(e) => this.fail(&e, "Couldn't add this to the queue", cx),
        });
    }

    /// `collTracks`: an artist's top songs, or an album / playlist.
    fn coll_tracks(&mut self, c: &CollTarget, cx: &mut Context<Self>, f: impl FnOnce(&mut Self, Result<Vec<Track>, String>, &mut Context<Self>) + 'static) {
        if c.kind == "artist" {
            self.call::<tarn_lib::models::ArtistPage>("get_artist", json!({ "id": c.id }), cx, move |this, r, cx| f(this, r.map(|a| a.tracks), cx));
        } else {
            self.open_collection(if c.kind == "album" { "album" } else { "playlist" }, c.id.clone(), cx, move |this, r, cx| f(this, r.map(|c| c.tracks), cx));
        }
    }

    fn queue_coll(&mut self, c: CollTarget, next: bool, cx: &mut Context<Self>) {
        self.coll_tracks(&c, cx, move |this, r, cx| match r {
            Ok(ts) => {
                let ts: Vec<Track> = ts.into_iter().filter(|t| !t.id.is_empty()).collect();
                if ts.is_empty() {
                    this.info(tr("Nothing to add"), 2200, cx);
                    return;
                }
                let n = ts.len().to_string();
                let msg = if next { trf("Playing {n} songs next", &[("n", &n)]) } else { trf("Added {n} songs to the queue", &[("n", &n)]) };
                this.call::<serde_json::Value>("queue_add", json!({ "tracks": ts, "next": next }), cx, move |this, r, cx| match r {
                    Ok(_) => {
                        this.toast(msg, ToastKind::Info, 2400, cx);
                    }
                    Err(e) => this.fail(&e, "Couldn't add this to the queue", cx),
                });
            }
            Err(e) => this.fail(&e, "Couldn't add this to the queue", cx),
        });
    }

    fn radio_coll(&mut self, c: CollTarget, cx: &mut Context<Self>) {
        self.coll_tracks(&c, cx, move |this, r, cx| match r {
            Ok(ts) => match ts.into_iter().find(|t| !t.id.is_empty()) {
                Some(t) => this.start_radio(Some(t.id), cx),
                None => this.info(tr("Nothing to start a radio from"), 2200, cx),
            },
            Err(e) => this.fail(&e, "Couldn't start the radio", cx),
        });
    }

    fn download_coll(&mut self, c: CollTarget, cx: &mut Context<Self>) {
        if c.kind == "artist" {
            return;
        }
        if let Some(have) = self.source_info(&c.id) {
            let cancel = have.done < have.total;
            let cmd = if cancel { "offline_cancel" } else { "offline_remove" };
            self.call::<serde_json::Value>(cmd, json!({ "id": c.id }), cx, move |this, r, cx| match r {
                Ok(_) => {
                    this.info(if cancel { tr("Download cancelled") } else { tr("Download removed") }, 2200, cx);
                    this.refresh_offline(cx);
                }
                Err(e) => this.fail(&e, "Couldn't change this download", cx),
            });
            return;
        }
        let kind = if c.kind == "album" { "album" } else { "playlist" };
        self.open_collection(kind, c.id.clone(), cx, move |this, r, cx| match r {
            Ok(col) => {
                let tracks: Vec<Track> = col.tracks.iter().filter(|t| !t.id.is_empty()).cloned().collect();
                if tracks.is_empty() {
                    this.info(tr("Nothing to download"), 2200, cx);
                    return;
                }
                let n = tracks.len().to_string();
                let name = if col.name.is_empty() { c.title.clone() } else { col.name.clone() };
                let sub = col.author.clone().filter(|s| !s.is_empty()).or_else(|| Some(col.artists.join(", ")).filter(|s| !s.is_empty()));
                let src = json!({ "id": c.id, "kind": c.kind, "name": name, "cover": col.cover.clone().or(c.cover.clone()), "subtitle": sub });
                this.call::<serde_json::Value>("offline_download", json!({ "source": src, "tracks": tracks }), cx, move |this, r, cx| match r {
                    Ok(_) => {
                        this.toast(trf("Downloading {n} songs", &[("n", &n)]), ToastKind::Info, 2600, cx);
                        this.refresh_offline(cx);
                    }
                    Err(e) => this.fail(&e, "Couldn't change this download", cx),
                });
            }
            Err(e) => this.fail(&e, "Couldn't change this download", cx),
        });
    }

    fn in_library(&self, c: &CollTarget) -> bool {
        let Some(l) = self.library.as_ref() else { return false };
        match c.kind.as_str() {
            "playlist" => l.playlists.iter().any(|p| bare_id(&p.id) == bare_id(&c.id)),
            "album" => l.albums.iter().any(|a| a.id == c.id),
            _ => l.artists.iter().any(|a| a.id == c.id),
        }
    }

    fn patch_open_playlist(&mut self, pid: &str, f: impl FnOnce(Vec<Track>) -> Vec<Track>) {
        let Some(c) = self.collection.as_mut() else { return };
        let cid = c.playlist_id.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| c.id.clone());
        if bare_id(&cid) != bare_id(pid) {
            return;
        }
        let tracks = f(std::mem::take(&mut c.tracks));
        c.track_count = Some(tracks.len() as u64);
        c.tracks = tracks;
        let (id, snap) = (c.id.clone(), c.clone());
        crate::app::pl_remember(&id, &snap);
    }

    pub fn remove_from_playlist(&mut self, pid: String, t: Track, cx: &mut Context<Self>) {
        let before = self.collection.as_ref().map(|c| c.tracks.clone()).unwrap_or_default();
        let vid = t.id.clone();
        self.patch_open_playlist(&pid, |ts| ts.into_iter().filter(|x| x.id != vid).collect());
        cx.notify();
        let b = bare_id(&pid).to_string();
        self.call::<serde_json::Value>("playlist_remove_videos", json!({ "playlistId": b, "videoIds": [t.id] }), cx, move |this, r, cx| match r {
            Ok(_) => {
                this.info(trf("Removed “{name}” from the playlist", &[("name", &t.title)]), 2200, cx);
                this.load_library(Some(0), Some(2500), cx);
            }
            Err(e) => {
                this.patch_open_playlist(&pid, |_| before);
                this.fail(&e, "Couldn't remove this song", cx);
            }
        });
    }

    fn move_in_playlist(&mut self, pid: String, t: Track, to_top: bool, cx: &mut Context<Self>) {
        let before = self.collection.as_ref().map(|c| c.tracks.clone()).unwrap_or_default();
        let vid = t.id.clone();
        self.patch_open_playlist(&pid, |mut ts| {
            if let Some(i) = ts.iter().position(|x| x.id == vid) {
                let x = ts.remove(i);
                if to_top {
                    ts.insert(0, x);
                } else {
                    ts.push(x);
                }
            }
            ts
        });
        cx.notify();
        let b = bare_id(&pid).to_string();
        self.call::<serde_json::Value>("playlist_move", json!({ "playlistId": b, "videoId": t.id, "toTop": to_top }), cx, move |this, r, cx| match r {
            Ok(_) => this.info(if to_top { tr("Moved to the top") } else { tr("Moved to the bottom") }, 1800, cx),
            Err(e) => {
                this.patch_open_playlist(&pid, |_| before);
                this.fail(&e, "Couldn't move this song", cx);
            }
        });
    }

    fn remove_duplicates(&mut self, pid: String, cx: &mut Context<Self>) {
        let b = bare_id(&pid).to_string();
        self.call::<u64>("playlist_remove_duplicates", json!({ "playlistId": b }), cx, move |this, r, cx| match r {
            Ok(0) => this.info(tr("No duplicates in this playlist"), 2000, cx),
            Ok(n) => {
                this.patch_open_playlist(&pid, |ts| {
                    let mut seen = std::collections::HashSet::new();
                    ts.into_iter().filter(|x| x.id.is_empty() || seen.insert(x.id.clone())).collect()
                });
                this.toast(trf("Removed {n} duplicates", &[("n", &n.to_string())]), ToastKind::Info, 2400, cx);
                this.load_library(Some(0), Some(2500), cx);
            }
            Err(e) => this.fail(&e, "Couldn't remove duplicates", cx),
        });
    }

    pub fn toggle_save_collection(&mut self, cx: &mut Context<Self>) {
        if self.need_account("save", cx) {
            return;
        }
        let Some(c0) = self.collection.clone() else { return };
        let s = !c0.saved;
        if let Some(c) = self.collection.as_mut() {
            c.saved = s;
        }
        cx.notify();
        let id = c0.playlist_id.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| c0.id.clone());
        self.call::<serde_json::Value>("library_save", json!({ "id": id, "save": s }), cx, move |this, r, cx| match r {
            Ok(_) => {
                this.info(if s { tr("Saved to library") } else { tr("Removed from library") }, 1800, cx);
                this.load_library(Some(0), None, cx);
            }
            Err(e) => {
                if let Some(c) = this.collection.as_mut().filter(|c| c.id == c0.id) {
                    c.saved = !s;
                }
                this.fail(&e, "Couldn't save this", cx);
            }
        });
    }

    fn copy_playlist(&mut self, id: String, name: String, cx: &mut Context<Self>) {
        if self.need_account("playlist", cx) {
            return;
        }
        let title = trf("{name} (copy)", &[("name", &name)]);
        self.call::<String>("playlist_copy", json!({ "source": bare_id(&id), "title": title }), cx, |this, r, cx| match r {
            Ok(_) => {
                this.info(tr("Copied to a new private playlist"), 2400, cx);
                this.load_library(Some(0), None, cx);
            }
            Err(e) => this.fail(&e, "Couldn't copy this playlist", cx),
        });
    }

    fn add_all_to_playlist(&mut self, target_id: String, target_name: String, source: String, cx: &mut Context<Self>) {
        if self.need_account("playlist", cx) {
            return;
        }
        self.call::<serde_json::Value>("playlist_add_all", json!({ "target": bare_id(&target_id), "source": bare_id(&source) }), cx, move |this, r, cx| match r {
            Ok(_) => {
                this.info(trf("Added the songs to {name}", &[("name", &target_name)]), 2400, cx);
                crate::app::pl_forget(&target_id);
                this.load_library(Some(0), None, cx);
            }
            Err(e) => this.fail(&e, "Couldn't add these songs", cx),
        });
    }

    /// `changePlaylistCover`: pick an image, centre-crop it to 400×400 JPEG.
    pub fn change_playlist_cover(&mut self, id: String, cx: &mut Context<Self>) {
        self.pick_cover_image(cx, move |this, res, cx| match res {
            Ok(bytes) => {
                store::set_custom_cover(&id, &bytes);
                crate::ui::bump_custom_covers(cx);
                this.info(tr("Cover changed (on this device)"), 2400, cx);
            }
            Err(e) => this.fail(&e, "Couldn't use this image", cx),
        });
    }

    /// File picker + centre-crop to a 400×400 JPEG (`fileToCover`).
    pub fn pick_cover_image(&mut self, cx: &mut Context<Self>, done: impl FnOnce(&mut Self, Result<Vec<u8>, String>, &mut Context<Self>) + 'static) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let res = (|| -> Result<Vec<u8>, String> {
                let img = image::ImageReader::open(&path).map_err(|e| e.to_string())?.with_guessed_format().map_err(|e| e.to_string())?.decode().map_err(|_| "Not an image Tarn can read".to_string())?;
                let s = img.width().min(img.height());
                if s == 0 {
                    return Err("Empty image".into());
                }
                let sq = img.crop_imm((img.width() - s) / 2, (img.height() - s) / 2, s, s).resize_exact(400, 400, image::imageops::FilterType::Lanczos3).to_rgb8();
                let mut out = Vec::new();
                image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 86).encode_image(&sq).map_err(|e| e.to_string())?;
                Ok(out)
            })();
            let _ = this.update(cx, |this, cx| done(this, res, cx));
        })
        .detach();
    }

    /// Playlist-only entries shared by the right-click menu and the hero "⋯".
    pub fn playlist_manage_entries(&self, id: &str, name: &str, cover: Option<String>, owned: Option<bool>) -> Vec<MenuEntry> {
        let mut out = vec![];
        let online = !self.off.offline;
        let system = is_system_playlist(id);
        if online && self.auth.signed_in {
            if !system && owned != Some(false) {
                let (i, n, c) = (id.to_string(), name.to_string(), cover.clone());
                out.push(MenuEntry::new(tr("Edit playlist"), move |this, _, cx| this.open_edit_playlist(i.clone(), n.clone(), c.clone(), false, cx)).icon("PencilEdit01Icon"));
            }
            let targets: Vec<(String, String)> = self
                .library
                .as_ref()
                .map(|l| l.playlists.iter().filter(|p| !is_system_playlist(&p.id) && bare_id(&p.id) != bare_id(id)).map(|p| (p.id.clone(), p.name.clone())).collect())
                .unwrap_or_default();
            if !targets.is_empty() {
                let kids = targets
                    .into_iter()
                    .map(|(tid, tname)| {
                        let src = id.to_string();
                        MenuEntry::new(tname.clone(), move |this, _, cx| this.add_all_to_playlist(tid.clone(), tname.clone(), src.clone(), cx))
                    })
                    .collect();
                out.push(MenuEntry::parent(tr("Add songs to playlist"), "PlayListAddIcon", kids));
            }
            if !is_account_list(id) {
                let (i, n) = (id.to_string(), name.to_string());
                out.push(MenuEntry::new(tr("Make a copy"), move |this, _, cx| this.copy_playlist(i.clone(), n.clone(), cx)).icon("Copy01Icon"));
            }
        }
        let i = id.to_string();
        out.push(
            MenuEntry::new(if store::is_pinned(id) { tr("Unpin from sidebar") } else { tr("Pin to top of sidebar") }, move |this, _, cx| {
                let on = store::toggle_pinned(&i);
                this.info(if on { tr("Pinned to the top") } else { tr("Unpinned") }, 1600, cx);
            })
            .icon("Bookmark02Icon"),
        );
        if !is_account_list(id) {
            let i = bare_id(id).to_string();
            out.push(MenuEntry::new(tr("Change cover"), move |this, _, cx| this.change_playlist_cover(i.clone(), cx)).icon("ImageAdd01Icon"));
            if store::custom_cover(id).is_some() {
                let i = id.to_string();
                out.push(
                    MenuEntry::new(tr("Use YouTube cover"), move |_, _, cx| {
                        store::clear_custom_cover(&i);
                        crate::ui::bump_custom_covers(cx);
                    })
                    .icon("Cancel01Icon"),
                );
            }
        }
        if online && self.auth.signed_in && !system && owned != Some(false) {
            let (i, n, c) = (id.to_string(), name.to_string(), cover);
            out.push(MenuEntry::new(tr("Delete playlist"), move |this, _, cx| this.open_edit_playlist(i.clone(), n.clone(), c.clone(), true, cx)).icon("Delete02Icon").danger());
        }
        out
    }

    /// `buildMenu` for a song.
    pub fn track_entries(&self, c: &CtxTarget) -> Vec<MenuEntry> {
        let mut out = vec![];
        let Some(t) = c.track.clone() else { return out };
        // YouTube actions are left out for local files, as they are offline.
        let local = is_local(&t.id);
        let online = !self.off.offline && !local;
        let t1 = t.clone();
        out.push(MenuEntry::new(tr("Play"), move |this, _, cx| this.play_one(&t1, cx)).icon("PlayIcon"));
        let t1 = t.clone();
        out.push(MenuEntry::new(tr("Play next"), move |this, _, cx| this.queue_add_msg(vec![t1.clone()], true, tr("Playing next"), cx)).icon("PlayListAddIcon"));
        let t1 = t.clone();
        out.push(MenuEntry::new(tr("Add to queue"), move |this, _, cx| this.queue_add_msg(vec![t1.clone()], false, tr("Added to queue"), cx)).icon("Queue02Icon"));
        if online {
            let id = t.id.clone();
            out.push(MenuEntry::new(tr("Start radio"), move |this, _, cx| this.start_radio(Some(id.clone()), cx)).icon("Radio02Icon"));
        }
        if self.player.track.as_ref().is_some_and(|p| p.id == t.id) {
            let label = match (self.player.loop_a, self.player.loop_b) {
                (None, _) => tr("Set loop start (A)"),
                (Some(_), None) => tr("Set loop end (B)"),
                _ => tr("Stop looping"),
            };
            out.push(MenuEntry::new(label, |this, _, cx| this.cycle_ab(cx)).icon("RepeatOne01Icon"));
        }
        if !local && self.jam.as_ref().is_some_and(|j| j.mode == "joined") {
            let t1 = t.clone();
            out.push(
                MenuEntry::new("Add to host's queue", move |this, _, cx| {
                    this.call::<serde_json::Value>("jam_add", json!({ "track": t1 }), cx, |this, r, cx| match r {
                        Ok(_) => this.info("Added to the host's queue", 1800, cx),
                        Err(e) => {
                            this.toast(e, ToastKind::Error, 2600, cx);
                        }
                    });
                })
                .icon("Queue02Icon"),
            );
        }
        if online {
            sep(&mut out);
            let t1 = t.clone();
            if self.track_is_liked(&t) {
                out.push(MenuEntry::new(tr("Liked"), move |this, _, cx| this.like_track(t1.clone(), "removelike", cx)).icon("FavouriteFilledIcon"));
            } else {
                out.push(MenuEntry::new(tr("Like"), move |this, _, cx| this.like_track(t1.clone(), "like", cx)).icon("FavouriteIcon"));
            }
            let t1 = t.clone();
            if tarn_lib::spotify::is_spotify(&t.id) {
                // Spotify has no dislike.
            } else if self.is_disliked(&t.id) {
                out.push(MenuEntry::new(tr("Remove dislike"), move |this, _, cx| this.like_track(t1.clone(), "removelike", cx)).icon("ThumbsDownIcon"));
            } else {
                out.push(MenuEntry::new(tr("Dislike"), move |this, _, cx| this.like_track(t1.clone(), "dislike", cx)).icon("ThumbsDownIcon"));
            }
            if self.auth.signed_in {
                let mut kids: Vec<MenuEntry> = self
                    .library
                    .as_ref()
                    .map(|l| {
                        l.playlists
                            .iter()
                            .filter(|p| p.id != "LM" && p.id != "SE")
                            .map(|p| {
                                let (pid, vid) = (p.id.clone(), t.id.clone());
                                MenuEntry::new(p.name.clone(), move |this, _, cx| this.add_to_playlist(&pid, &vid, cx))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                kids.push(MenuEntry::Sep);
                let vid = t.id.clone();
                kids.push(MenuEntry::new(tr("New playlist…"), move |this, _, cx| this.add_to_playlist("", &vid, cx)));
                out.push(MenuEntry::parent(tr("Add to playlist"), "Add01Icon", kids));
                if self.col_owned() && matches!(self.view, View::Playlist { .. }) {
                    if let Some(col) = self.collection.as_ref().filter(|col| col.tracks.iter().any(|x| x.id == t.id)) {
                        let pid = col.playlist_id.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| col.id.clone());
                        if !tarn_lib::spotify::is_spotify(&pid) {
                            let (p1, t1) = (pid.clone(), t.clone());
                            out.push(MenuEntry::new(tr("Move to top"), move |this, _, cx| this.move_in_playlist(p1.clone(), t1.clone(), true, cx)).icon("ArrowUp01Icon"));
                            let (p1, t1) = (pid.clone(), t.clone());
                            out.push(MenuEntry::new(tr("Move to bottom"), move |this, _, cx| this.move_in_playlist(p1.clone(), t1.clone(), false, cx)).icon("ArrowDown01Icon"));
                        }
                        let (p1, t1) = (pid, t.clone());
                        out.push(MenuEntry::new(tr("Remove from playlist"), move |this, _, cx| this.remove_from_playlist(p1.clone(), t1.clone(), cx)).icon("Delete02Icon").danger());
                    }
                }
            }
        }
        sep(&mut out);
        let artist_id = c.artist_id.clone().or_else(|| t.artist_ids.first().cloned()).unwrap_or_default();
        let artist_name = t.artists.first().cloned().unwrap_or_default();
        if online && (!artist_id.is_empty() || !artist_name.is_empty()) {
            out.push(
                MenuEntry::new(tr("Go to artist"), move |this, _, cx| {
                    if !artist_id.is_empty() {
                        this.go_artist(&artist_id, cx);
                    } else {
                        this.set_search_q(&artist_name, cx);
                        this.run_search(Some(artist_name.clone()), false, cx);
                    }
                })
                .icon("UserIcon"),
            );
        }
        if let Some(album_id) = c.album_id.clone().or_else(|| t.album_id.clone()).filter(|s| !s.is_empty()) {
            out.push(MenuEntry::new(tr("Go to album"), move |this, _, cx| this.go(View::Album { album_id: album_id.clone() }, cx)).icon("Album02Icon"));
        }
        if online {
            let id = t.id.clone();
            out.push(MenuEntry::new(tr("Copy link"), move |this, _, cx| this.copy_link("video", &id, cx)).icon("Link01Icon"));
        }
        if (online || self.off.playable.contains(&t.id)) && !tarn_lib::spotify::is_spotify(&t.id) {
            let t1 = t.clone();
            out.push(MenuEntry::new(tr("Export as MP3"), move |this, _, cx| this.export_mp3(vec![t1.clone()], None, false, cx)).icon("MusicNote01Icon"));
        }
        if online || local || self.off.playable.contains(&t.id) {
            let mut make = vec![];
            if self.can_mash(&t) {
                let t1 = t.clone();
                make.push(MenuEntry::new(tr("Mashup…"), move |this, _, cx| this.open_mash(t1.clone(), cx)).icon("BlendIcon"));
            }
            if self.can_ring(&t) {
                let t1 = t.clone();
                make.push(MenuEntry::new(tr("Ringtone…"), move |this, _, cx| this.open_ring(t1.clone(), cx)).icon("SmartPhone01Icon"));
            }
            // The lyrics at hand are those of the song playing.
            if self.settings.lyric_clips && self.lyrics_ok && self.player.track.as_ref().is_some_and(|p| p.id == t.id) && self.lyrics.as_ref().is_some_and(|l| l.synced) && !tarn_lib::spotify::is_spotify(&t.id) {
                make.push(MenuEntry::new(tr("Video of the lyrics…"), |this, _, cx| this.open_lyric_film(cx)).icon("FilmRoll01Icon"));
            }
            match make.len() {
                0 => {}
                1 => out.extend(make),
                _ => out.push(MenuEntry::parent(tr("Make something of it"), "MagicWand01Icon", make)),
            }
        }
        if matches!(out.last(), Some(MenuEntry::Sep)) {
            out.pop();
        }
        out
    }

    /// `buildMenu` for a playlist / album / artist card.
    pub fn coll_entries(&self, k: &CollTarget) -> Vec<MenuEntry> {
        let mut out = vec![];
        let online = !self.off.offline;
        let item = |k: &CollTarget| crate::actions::mk_item_full(&k.kind, &k.id, k.title.clone(), k.cover.clone(), k.subtitle.clone());
        let it = item(k);
        out.push(MenuEntry::new(tr("Play"), move |this, _, cx| this.play_collection(it.clone(), false, cx)).icon("PlayIcon"));
        let it = item(k);
        out.push(MenuEntry::new(tr("Shuffle"), move |this, _, cx| this.play_collection(it.clone(), true, cx)).icon("ShuffleIcon"));
        let k1 = k.clone();
        out.push(MenuEntry::new(tr("Play next"), move |this, _, cx| this.queue_coll(k1.clone(), true, cx)).icon("PlayListAddIcon"));
        let k1 = k.clone();
        out.push(MenuEntry::new(tr("Add to queue"), move |this, _, cx| this.queue_coll(k1.clone(), false, cx)).icon("Queue02Icon"));
        if online {
            let k1 = k.clone();
            out.push(MenuEntry::new(tr("Start radio"), move |this, _, cx| this.radio_coll(k1.clone(), cx)).icon("Radio02Icon"));
        }
        sep(&mut out);
        if is_mix(&k.id) {
            out.extend(self.mix_entries(&k.id, true));
            return out;
        }
        let have = self.source_info(&k.id);
        let spotify = tarn_lib::spotify::is_spotify(&k.id) || k.id == "LM" && self.on_spotify();
        if k.kind != "artist" && !spotify && (online || have.is_some()) {
            let (label, ic) = match &have {
                None => (tr("Download"), "Download04Icon"),
                Some(h) if h.done < h.total => (tr("Cancel download"), "Cancel01Icon"),
                Some(_) => (tr("Remove download"), "Delete02Icon"),
            };
            let k1 = k.clone();
            out.push(MenuEntry::new(label, move |this, _, cx| this.download_coll(k1.clone(), cx)).icon(ic));
            let running = self.export_running();
            let k1 = k.clone();
            out.push(
                MenuEntry::new(if running { tr("Cancel MP3 export") } else { tr("Export as MP3") }, move |this, _, cx| {
                    if this.export_running() {
                        this.cancel_export(cx);
                        return;
                    }
                    let k2 = k1.clone();
                    let kind = if k1.kind == "album" { "album" } else { "playlist" };
                    this.open_collection(kind, k1.id.clone(), cx, move |this, r, cx| match r {
                        Ok(col) => {
                            let name = if col.name.is_empty() { k2.title.clone() } else { col.name.clone() };
                            this.export_mp3(col.tracks, Some(name), k2.kind == "album", cx);
                        }
                        Err(e) => this.fail(&e, "Couldn't start the MP3 export", cx),
                    });
                })
                .icon("MusicNote01Icon"),
            );
        }
        if online && self.auth.signed_in && !(k.kind == "playlist" && is_account_list(&k.id)) {
            let saved = self.in_library(k);
            if saved {
                out.push(MenuEntry::new(if k.kind == "artist" { tr("Already subscribed") } else { tr("Already saved") }, |_, _, _| {}).icon("CheckmarkCircle02Icon").disabled(true));
            }
            let k1 = k.clone();
            let label = if saved {
                tr("Remove from library")
            } else if k.kind == "artist" {
                tr("Subscribe")
            } else {
                tr("Save to library")
            };
            out.push(
                MenuEntry::new(label, move |this, _, cx| {
                    let artist = k1.kind == "artist";
                    let (cmd, args) = if artist { ("subscribe_artist", json!({ "id": k1.id, "on": !saved })) } else { ("library_save", json!({ "id": k1.id, "save": !saved })) };
                    this.call::<serde_json::Value>(cmd, args, cx, move |this, r, cx| match r {
                        Ok(_) => {
                            let msg = if saved {
                                tr("Removed from library")
                            } else if artist {
                                tr("Subscribed")
                            } else {
                                tr("Saved to library")
                            };
                            this.info(msg, 2000, cx);
                            this.load_library(Some(0), None, cx);
                        }
                        Err(e) => this.fail(&e, "Couldn't update your library", cx),
                    });
                })
                .icon("Bookmark02Icon"),
            );
        }
        if k.kind == "playlist" {
            let extra = self.playlist_manage_entries(&k.id, &k.title, k.cover.clone(), None);
            if !extra.is_empty() {
                sep(&mut out);
                out.extend(extra);
            }
        }
        sep(&mut out);
        let k1 = k.clone();
        out.push(
            MenuEntry::new(tr("Open"), move |this, _, cx| {
                let v = match k1.kind.as_str() {
                    "artist" => View::Artist { artist_id: k1.id.clone() },
                    "album" => View::Album { album_id: k1.id.clone() },
                    _ => View::Playlist { playlist_id: k1.id.clone() },
                };
                this.go(v, cx)
            })
            .icon("ArrowRight01Icon"),
        );
        if online && !(k.kind == "playlist" && is_account_list(&k.id)) {
            let k1 = k.clone();
            out.push(MenuEntry::new(tr("Copy link"), move |this, _, cx| this.copy_link(&k1.kind, &k1.id, cx)).icon("Link01Icon"));
        }
        out
    }

    /// `heroMenuEntries`: the "⋯" on a playlist / album page.
    pub fn hero_entries(&self, c: &Collection) -> Vec<MenuEntry> {
        let mut out = vec![];
        let online = !self.off.offline;
        let tracks: Vec<Track> = c.tracks.iter().filter(|t| !t.id.is_empty()).cloned().collect();
        if online && !tracks.is_empty() {
            let id = tracks[0].id.clone();
            out.push(MenuEntry::new(tr("Start radio"), move |this, _, cx| this.start_radio(Some(id.clone()), cx)).icon("Radio02Icon"));
        }
        if !tracks.is_empty() {
            let n = tracks.len().to_string();
            let (t1, n1) = (tracks.clone(), n.clone());
            out.push(MenuEntry::new(tr("Play next"), move |this, _, cx| this.queue_add_msg(t1.clone(), true, trf("Playing {n} songs next", &[("n", &n1)]), cx)).icon("PlayListAddIcon"));
            let t1 = tracks.clone();
            out.push(MenuEntry::new(tr("Add to queue"), move |this, _, cx| this.queue_add_msg(t1.clone(), false, trf("Added {n} songs to the queue", &[("n", &n)]), cx)).icon("Queue02Icon"));
        }
        sep(&mut out);
        if !tracks.is_empty() {
            let all = c.tracks.clone();
            out.push(
                MenuEntry::new(tr("Export CSV"), move |this, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(tracks_to_csv(&all)));
                    this.toast(trf("Copied {n} songs as CSV", &[("n", &all.len().to_string())]), ToastKind::Info, 2800, cx);
                })
                .icon("Link01Icon"),
            );
        }
        let exp = self.exp.clone();
        if !tracks.is_empty() && !exp.as_ref().is_some_and(|e| e.running) {
            let (all, name, album) = (c.tracks.clone(), c.name.clone(), c.kind == "album");
            out.push(MenuEntry::new(tr("Export as MP3"), move |this, _, cx| this.export_mp3(all.clone(), Some(name.clone()), album, cx)).icon("MusicNote01Icon"));
        }
        if let Some(e) = exp.filter(|e| e.dir.is_some() && !e.running && e.done + e.skipped > 0) {
            let dir = e.dir.clone();
            out.push(
                MenuEntry::new(tr("Open MP3 folder"), move |this, _, cx| {
                    this.call::<serde_json::Value>("export_reveal", json!({ "dir": dir }), cx, |this, r, cx| {
                        if let Err(e) = r {
                            this.fail(&e, "Couldn't open the folder", cx);
                        }
                    })
                })
                .icon("ArrowRight01Icon"),
            );
        }
        let owned = self.col_owned();
        if c.kind == "playlist" {
            let pid = c.playlist_id.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| c.id.clone());
            sep(&mut out);
            if let Some(p) = self.pl_privacy.as_ref().filter(|p| owned && online && bare_id(&pid) == p.id) {
                let cur = p.value.clone();
                let opt = |v: &'static str| {
                    let mut e = MenuEntry::new(tr(vis_label(v)), move |this, _, cx| this.set_playlist_privacy(v, cx));
                    if cur == v {
                        e = e.icon("Tick02Icon");
                    }
                    e
                };
                let kids = vec![opt("PUBLIC"), opt("UNLISTED"), opt("PRIVATE")];
                out.push(MenuEntry::parent(trf("Visibility: {v}", &[("v", &tr(vis_label(&cur)))]), vis_icon(&cur), kids));
            }
            if owned && online {
                let ids: Vec<&str> = c.tracks.iter().map(|t| t.id.as_str()).filter(|s| !s.is_empty()).collect();
                let uniq: std::collections::HashSet<&str> = ids.iter().copied().collect();
                if uniq.len() < ids.len() && !tarn_lib::spotify::is_spotify(&pid) {
                    let p1 = pid.clone();
                    out.push(
                        MenuEntry::new(trf("Remove duplicates ({n})", &[("n", &(ids.len() - uniq.len()).to_string())]), move |this, _, cx| this.remove_duplicates(p1.clone(), cx))
                            .icon("Delete02Icon"),
                    );
                }
            }
            if is_mix(&pid) {
                out.extend(self.mix_entries(&pid, false));
            } else {
                out.extend(self.playlist_manage_entries(&pid, &c.name, c.cover.clone(), Some(owned)));
            }
        }
        sep(&mut out);
        let pid = c.playlist_id.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| c.id.clone());
        if online && !(c.kind == "playlist" && is_account_list(&pid)) {
            let kind = if c.kind == "album" { "album" } else { "playlist" };
            out.push(MenuEntry::new(tr("Copy link"), move |this, _, cx| this.copy_link(kind, &pid, cx)).icon("Link01Icon"));
        }
        if matches!(out.last(), Some(MenuEntry::Sep)) {
            out.pop();
        }
        out
    }

    /// `visEntries`: the picker under the badge next to the playlist title.
    pub fn vis_entries(&self) -> Vec<MenuEntry> {
        let cur = self.pl_privacy.as_ref().map(|p| p.value.clone()).unwrap_or_default();
        [("PUBLIC", "Anyone can search for and see it"), ("UNLISTED", "Only people with the link can see it"), ("PRIVATE", "Only you can see it")]
            .into_iter()
            .map(|(v, hint)| {
                let label = format!("{}{} · {}", tr(vis_label(v)), if cur == v { "  ✓" } else { "" }, tr(hint));
                MenuEntry::new(label, move |this, _, cx| this.set_playlist_privacy(v, cx)).icon(vis_icon(v))
            })
            .collect()
    }

    /// Open the right-click menu for a song / card target.
    pub fn open_ctx(&mut self, c: CtxTarget, cx: &mut Context<Self>) {
        let entries = if c.track.is_some() {
            self.track_entries(&c)
        } else if let Some(item) = c.item.clone() {
            let t = item_to_track(&item);
            let mut c2 = c.clone();
            c2.track = Some(t);
            self.track_entries(&c2)
        } else {
            vec![]
        };
        self.open_menu(c.x, c.y, entries, cx);
    }
}
