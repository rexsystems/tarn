//! Context menus, account menu, toasts (ContextMenu.svelte, AccountMenu.svelte, Toast.svelte).

use gpui::{div, prelude::*, px, AnyElement, Context, Pixels, Point, Window};
use tarn_lib::models::ShelfItem;

use crate::actions::item_to_track;
use crate::app::{CollMenu, CollTarget, CtxTarget, Tarn};

impl Tarn {
    pub fn context_item(&mut self, pos: Point<Pixels>, item: ShelfItem, cx: &mut Context<Self>) {
        let (x, y) = (f32::from(pos.x), f32::from(pos.y));
        if matches!(item.kind.as_str(), "playlist" | "album" | "artist") {
            let id = if item.kind == "artist" && item.id.is_empty() { item.browse_id.clone().unwrap_or_default() } else { item.id.clone() };
            self.ctx_coll(pos, CollTarget { kind: item.kind.clone(), id, title: item.title.clone(), cover: item.cover.clone(), subtitle: item.subtitle.clone() }, cx);
            return;
        }
        let track = (item.kind == "track" || item.kind == "video").then(|| item_to_track(&item));
        self.ctx = Some(CtxTarget {
            x,
            y,
            track,
            album_id: item.album_id.clone(),
            artist_id: item.artist_ids.first().cloned(),
            playlist_id: None,
            item: Some(item),
            pl_index: None,
            queue_index: None,
        });
        cx.notify();
    }

    pub fn context_track(&mut self, pos: Point<Pixels>, t: tarn_lib::models::Track, cx: &mut Context<Self>) {
        self.ctx = Some(CtxTarget {
            x: f32::from(pos.x),
            y: f32::from(pos.y),
            album_id: t.album_id.clone(),
            artist_id: t.artist_ids.first().cloned(),
            track: Some(t),
            item: None,
            playlist_id: None,
            pl_index: None,
            queue_index: None,
        });
        cx.notify();
    }

    pub fn ctx_coll(&mut self, pos: Point<Pixels>, target: CollTarget, cx: &mut Context<Self>) {
        self.coll_menu = Some(CollMenu { x: f32::from(pos.x), y: f32::from(pos.y), target });
        cx.notify();
    }

    pub fn render_overlays(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> Vec<AnyElement> {
        let _ = px(0.);
        vec![div().into_any_element()]
    }
}
