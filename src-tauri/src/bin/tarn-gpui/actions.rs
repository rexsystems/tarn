//! Playback, ratings and collection actions (App.svelte's playTracks,
//! playCollection, openItem, likeTrack, …).

use gpui::Context;
use serde_json::json;
use tarn_lib::models::{LikeState, ShelfItem, Track};

use crate::app::{Tarn, View};
use crate::i18n::tr;
use crate::store;

pub fn item_to_track(it: &ShelfItem) -> Track {
    Track {
        id: it.id.clone(),
        title: it.title.clone(),
        artists: it.artists.clone(),
        artist_ids: it.artist_ids.clone(),
        album: it.album.clone(),
        album_id: it.album_id.clone(),
        duration: it.duration,
        cover: it.cover.clone(),
        is_video: it.is_video || it.kind == "video",
        is_episode: it.is_episode,
        ..Default::default()
    }
}

pub fn mk_item(kind: &str, id: &str, cover: Option<String>) -> ShelfItem {
    ShelfItem {
        kind: kind.into(),
        id: id.into(),
        cover,
        browse_id: if kind == "playlist" { None } else { Some(id.into()) },
        playlist_id: if kind == "playlist" { Some(id.into()) } else { None },
        ..Default::default()
    }
}

/// App.svelte `mkItem(CollTarget)`.
pub fn mk_item_full(kind: &str, id: &str, title: String, cover: Option<String>, subtitle: Option<String>) -> ShelfItem {
    ShelfItem { title, subtitle, ..mk_item(kind, id, cover) }
}

fn with_cover_fallback(tracks: &[Track], fallback: Option<&str>) -> Vec<Track> {
    match fallback {
        None => tracks.to_vec(),
        Some(f) => tracks
            .iter()
            .map(|t| {
                let mut t = t.clone();
                if t.cover.is_none() {
                    t.cover = Some(f.to_string());
                }
                t
            })
            .collect(),
    }
}

pub fn dedupe_tracks(list: &[Track]) -> Vec<Track> {
    let mut seen = std::collections::HashSet::new();
    list.iter().filter(|t| seen.insert(t.id.clone())).cloned().collect()
}

impl Tarn {
    pub fn play_tracks(&mut self, tracks: &[Track], index: usize, fallback_cover: Option<&str>, cx: &mut Context<Self>) {
        if tracks.is_empty() {
            return;
        }
        let list = with_cover_fallback(tracks, fallback_cover);
        let i = index.min(list.len() - 1);
        let t = list[i].clone();
        self.recents = store::record_recent(&t);
        self.send_or_fail("play", json!({ "track": t, "queue": list, "index": i }), "Can't play this track", cx);
    }

    pub fn play_one(&mut self, t: &Track, cx: &mut Context<Self>) {
        self.play_tracks(std::slice::from_ref(t), 0, None, cx);
    }

    pub fn play_song(&mut self, tracks: &[Track], index: usize, cx: &mut Context<Self>) {
        let Some(t) = tracks.get(index).or(tracks.first()).cloned() else { return };
        self.recents = store::record_recent(&t);
        self.send_or_fail("play_song_radio", json!({ "track": t }), "Can't play this track", cx);
    }

    pub fn start_radio(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        let Some(vid) = id.or_else(|| self.player.track.as_ref().map(|t| t.id.clone())) else { return };
        if self.local_only(&vid, cx) {
            return;
        }
        self.send_or_fail("start_radio", json!({ "id": vid }), "Couldn't start radio", cx);
    }

    pub fn play_top_shuffled(&mut self, top: &ShelfItem, cx: &mut Context<Self>) {
        let songs = match self.results.as_ref().filter(|r| !r.songs.is_empty()) {
            Some(r) => r.songs.clone(),
            None => vec![item_to_track(top)],
        };
        self.play_tracks(&songs, 0, None, cx);
        self.send("set_shuffle", json!({ "on": true }), cx);
    }

    /// A Spotify playlist whose songs Spotify doesn't tell apps: its player
    /// plays it, and says what comes next.
    pub fn play_hidden(&mut self, id: &str, shuffle: bool, cx: &mut Context<Self>) {
        self.info(tr("Starting the playlist on Spotify…"), 2600, cx);
        self.send("set_shuffle", json!({ "on": false }), cx);
        self.send_or_fail("play_context", json!({ "id": id, "shuffle": shuffle }), "Can't play this", cx);
    }

    pub fn play_collection(&mut self, item: ShelfItem, shuffle: bool, cx: &mut Context<Self>) {
        let id = if item.id.is_empty() { item.browse_id.clone().unwrap_or_default() } else { item.id.clone() };
        let done = move |this: &mut Self, tracks: Vec<Track>, cover: Option<String>, item: ShelfItem, cx: &mut Context<Self>| {
            if tracks.is_empty() && item.kind == "playlist" && tarn_lib::spotify::is_spotify(&item.id) {
                return this.play_hidden(&item.id, shuffle, cx);
            }
            if tracks.is_empty() {
                this.info(tr("This playlist is empty"), 2600, cx);
                this.open_item(&item, cx);
                return;
            }
            this.play_tracks(&tracks, 0, cover.as_deref(), cx);
            this.send("set_shuffle", json!({ "on": shuffle }), cx);
        };
        match item.kind.as_str() {
            "artist" => {
                self.call::<tarn_lib::models::ArtistPage>("get_artist", json!({ "id": id }), cx, move |this, r, cx| match r {
                    Ok(a) => {
                        let cover = a.cover.clone().or(item.cover.clone());
                        done(this, a.tracks, cover, item, cx)
                    }
                    Err(e) => this.fail(&e, "Can't play this", cx),
                });
            }
            "album" | "playlist" => {
                let kind = if item.kind == "album" { "album" } else { "playlist" };
                self.open_collection(kind, id, cx, move |this, r, cx| match r {
                    Ok(c) => {
                        let cover = c.cover.clone().or(item.cover.clone());
                        done(this, c.tracks, cover, item, cx)
                    }
                    Err(e) => this.fail(&e, "Can't play this", cx),
                });
            }
            "track" | "video" => {
                let t = item_to_track(&item);
                done(self, vec![t], item.cover.clone(), item, cx);
            }
            _ => done(self, vec![], None, item, cx),
        }
    }

    pub fn play_album_id(&mut self, id: &str, cover: Option<String>, cx: &mut Context<Self>) {
        self.play_collection(mk_item("album", id, cover), false, cx);
    }
    pub fn play_playlist_id(&mut self, id: &str, cover: Option<String>, cx: &mut Context<Self>) {
        self.play_collection(mk_item("playlist", id, cover), false, cx);
    }
    pub fn play_artist_id(&mut self, id: &str, cover: Option<String>, cx: &mut Context<Self>) {
        self.play_collection(mk_item("artist", id, cover), false, cx);
    }

    pub fn open_item(&mut self, item: &ShelfItem, cx: &mut Context<Self>) {
        let bid = item.browse_id.clone().unwrap_or_default();
        let pid = if item.id.is_empty() { bid.clone() } else { item.id.clone() };
        match item.kind.as_str() {
            "artist" => self.go(View::Artist { artist_id: pid }, cx),
            "album" => self.go(View::Album { album_id: pid }, cx),
            "playlist" => self.go(View::Playlist { playlist_id: item.id.clone() }, cx),
            "mood" => {
                let id = item.params.clone().filter(|p| !p.is_empty()).unwrap_or_else(|| item.id.clone());
                if bid == "FEmusic_moods_and_genres_category" || (id.len() > 8 && !id.starts_with("FE")) {
                    self.go(View::Genre { genre_id: id, title: Some(item.title.clone()) }, cx);
                } else if bid == "FEmusic_home" || item.params.is_some() {
                    self.go(View::Home, cx);
                    self.chip = Some(item.title.clone());
                    self.load_home(item.params.clone(), cx);
                } else {
                    self.go(View::Genre { genre_id: id, title: Some(item.title.clone()) }, cx);
                }
            }
            "track" | "video" => {
                let t = item_to_track(item);
                self.play_one(&t, cx);
            }
            _ => {}
        }
    }

    pub fn open_chip(&mut self, title: &str, params: Option<String>, browse_id: Option<String>, cx: &mut Context<Self>) {
        self.chip = Some(title.to_string());
        if browse_id.as_deref() == Some("FEmusic_moods_and_genres_category") {
            if let Some(p) = params.clone() {
                self.go(View::Genre { genre_id: p, title: Some(title.to_string()) }, cx);
                return;
            }
        }
        self.load_home(params, cx);
        self.go(View::Home, cx);
    }

    /// Artist name under the song playing: their page, or a search for the
    /// name. A local song's artist has neither.
    pub fn open_now_artist(&mut self, id: &str, name: &str, cx: &mut Context<Self>) {
        if self.cur_is_local() {
            return;
        }
        if !id.is_empty() {
            self.go_artist(id, cx);
        } else {
            self.set_search_q(name, cx);
            self.run_search(Some(name.to_string()), false, cx);
        }
    }

    pub fn go_artist(&mut self, id: &str, cx: &mut Context<Self>) {
        if id.is_empty() {
            return;
        }
        self.go(View::Artist { artist_id: id.to_string() }, cx);
    }

    // ---- ratings ---------------------------------------------------------------------

    fn sync_liked_views(&mut self, track: &Track, liked: bool) {
        if let Some(l) = self.library.as_mut() {
            l.liked.retain(|t| t.id != track.id);
            if liked {
                l.liked.insert(0, track.clone());
            }
        }
        if let Some(c) = self.collection.as_mut() {
            if c.id == "LM" || c.playlist_id.as_deref() == Some("LM") || c.id == "VLLM" {
                c.tracks.retain(|t| t.id != track.id);
                if liked {
                    c.tracks.insert(0, track.clone());
                }
                c.track_count = Some(c.tracks.len() as u64);
            }
        }
    }

    fn apply_local_like(&mut self, track: &Track, liked: bool) {
        self.likes = store::set_local_liked(track, liked);
        if self.player.track.as_ref().is_some_and(|t| t.id == track.id) {
            self.player.liked = liked;
            if liked {
                self.player.disliked = false;
            }
        }
    }

    fn refresh_home_after_dislike(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(h) = self.home.as_mut() {
            for s in &mut h.shelves {
                s.items.retain(|it| !(it.kind == "track" && it.id == id));
            }
        }
        store::remove_prefix("tarn.home.");
        self.after(2500, cx, |this, cx| {
            if !this.off.offline && this.auth.signed_in {
                this.load_home(None, cx);
            }
        });
    }

    pub fn like_track(&mut self, track: Track, action: &'static str, cx: &mut Context<Self>) {
        if track.id.is_empty() || self.local_only(&track.id, cx) {
            return;
        }
        if !self.auth.signed_in {
            self.apply_local_like(&track, action == "like");
            self.auth_prompt(if action == "dislike" { "dislike" } else { "like" }, cx);
            return;
        }
        let id = track.id.clone();
        let (want_l, want_d) = match action {
            "like" => (true, false),
            "dislike" => (false, true),
            _ => (false, false),
        };
        let current = self.player.track.as_ref().is_some_and(|t| t.id == id);
        let was_l = self.track_is_liked(&track);
        let was_d = if current { self.player.disliked } else { self.is_disliked(&id) };
        self.set_disliked(&id, want_d);
        if action == "dislike" {
            self.info(tr("Disliked"), 2200, cx);
        }
        self.like_seq += 1;
        let seq = self.like_seq;
        self.like_seqs.insert(id.clone(), seq);
        self.pending_rating = Some((id.clone(), want_l, want_d));
        if current {
            self.player.liked = want_l;
            self.player.disliked = want_d;
        }
        self.likes = store::set_local_liked(&track, want_l);
        self.sync_liked_views(&track, want_l);
        if action == "dislike" {
            let idx = self.player.index;
            let mut ahead: Vec<usize> =
                self.player.queue.iter().enumerate().filter(|(i, t)| t.id == id && *i > idx).map(|(i, _)| i).collect();
            ahead.reverse();
            if !self.jam_joined() {
                for i in ahead {
                    self.send("queue_remove", json!({ "index": i }), cx);
                }
                if current {
                    self.send("next", json!({}), cx);
                }
            }
        }
        self.call::<LikeState>("like_track", json!({ "id": id, "action": action, "track": track }), cx, move |this, r, cx| {
            let latest = this.like_seqs.get(&id) == Some(&seq);
            match r {
                Ok(st) => {
                    if latest {
                        if this.player.track.as_ref().is_some_and(|t| t.id == id) {
                            this.player.liked = st.liked;
                            this.player.disliked = st.disliked;
                        }
                        if action == "dislike" {
                            this.refresh_home_after_dislike(&id, cx);
                        }
                        if st.liked != want_l {
                            this.likes = store::set_local_liked(&track, st.liked);
                            this.sync_liked_views(&track, st.liked);
                        }
                    }
                }
                Err(e) => {
                    if latest {
                        if this.player.track.as_ref().is_some_and(|t| t.id == id) {
                            this.player.liked = was_l;
                            this.player.disliked = was_d;
                        }
                        this.set_disliked(&id, was_d);
                        this.likes = store::set_local_liked(&track, was_l);
                        this.sync_liked_views(&track, was_l);
                    }
                    if crate::app::is_auth_error(&e) {
                        this.auth_prompt(if action == "dislike" { "dislike" } else { "like" }, cx);
                    } else {
                        this.fail(&e, "Couldn't update this", cx);
                    }
                }
            }
            if latest && this.pending_rating.as_ref().is_some_and(|p| p.0 == id) {
                this.pending_rating = None;
            }
        });
        cx.notify();
    }

    pub fn toggle_like(&mut self, cx: &mut Context<Self>) {
        let Some(t) = self.player.track.clone() else { return };
        let a = if self.track_is_liked(&t) { "removelike" } else { "like" };
        self.like_track(t, a, cx);
    }

    pub fn toggle_dislike(&mut self, cx: &mut Context<Self>) {
        let Some(t) = self.player.track.clone() else { return };
        let a = if self.player.disliked { "removelike" } else { "dislike" };
        self.like_track(t, a, cx);
    }

    // ---- transport ------------------------------------------------------------------

    pub fn toggle_play(&mut self, cx: &mut Context<Self>) {
        self.player.playing = !self.player.playing;
        self.send("toggle", json!({}), cx);
        cx.notify();
    }

    pub fn next(&mut self, cx: &mut Context<Self>) {
        self.send("next", json!({}), cx);
    }

    pub fn prev(&mut self, cx: &mut Context<Self>) {
        self.send("prev", json!({}), cx);
    }

    pub fn commit_seek(&mut self, seconds: f64, cx: &mut Context<Self>) {
        self.player.position = seconds;
        self.send("seek", json!({ "seconds": seconds }), cx);
        cx.notify();
    }

    pub fn toggle_shuffle(&mut self, cx: &mut Context<Self>) {
        let on = !self.player.shuffle;
        self.player.shuffle = on;
        self.send("set_shuffle", json!({ "on": on }), cx);
        cx.notify();
    }

    pub fn cycle_repeat_ui(&mut self, cx: &mut Context<Self>) {
        let next = match self.player.repeat.as_str() {
            "off" => "all",
            "all" => "one",
            _ => "off",
        };
        self.player.repeat = next.into();
        self.send("set_repeat", json!({ "mode": next }), cx);
        cx.notify();
    }

    pub fn set_volume(&mut self, v: f32, cx: &mut Context<Self>) {
        let v = v.clamp(0., 1.);
        self.player.volume = v;
        self.send("set_volume", json!({ "volume": v }), cx);
        cx.notify();
    }

    pub fn set_volume_precise(&mut self, v: f32, cx: &mut Context<Self>) {
        let v = (v.clamp(0., 1.) * 100.).round() / 100.;
        self.set_volume(v, cx);
        self.show_vol_hud(v, cx);
    }

    pub fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        if self.player.volume > 0. {
            self.vol_before_mute = self.player.volume;
            self.set_volume(0., cx);
        } else {
            let v = if self.vol_before_mute > 0. { self.vol_before_mute } else { 0.85 };
            self.set_volume(v, cx);
        }
    }

    pub fn toggle_automix(&mut self, cx: &mut Context<Self>) {
        self.settings.automix = !self.settings.automix;
        self.save_settings(cx);
        let m = if self.settings.automix {
            if self.settings.automix_mode == "dj" {
                tr("AutoMix DJ on: club-style mixes")
            } else {
                tr("AutoMix on: songs blend like a DJ set")
            }
        } else {
            tr("AutoMix off")
        };
        self.info(m, 2200, cx);
    }

    pub fn save_settings(&mut self, cx: &mut Context<Self>) {
        let s = self.settings.clone();
        self.send("set_settings", json!({ "settings": s }), cx);
        cx.notify();
    }

    pub fn jam_joined(&self) -> bool {
        self.jam.as_ref().is_some_and(|j| j.mode == "joined")
    }

    /// Track the player bar / now playing shows art for.
    pub fn now_cover(&self) -> Option<String> {
        let t = self.player.track.as_ref()?;
        if t.cover.is_some() {
            return crate::covers::cover_for(&t.id, t.cover.as_deref());
        }
        if let Some(q) = self.player.queue.iter().find(|x| x.id == t.id && x.cover.is_some()) {
            return crate::covers::cover_for(&q.id, q.cover.as_deref());
        }
        if let Some(c) = self.collection.as_ref() {
            if c.cover.is_some() && c.tracks.iter().any(|x| x.id == t.id) {
                return crate::covers::cover_for(&t.id, c.cover.as_deref());
            }
        }
        crate::covers::cover_for(&t.id, None)
    }
}
