//! LyricsStage.svelte: the immersive lyric styles (spotlight, fisheye, lens,
//! poster, bounce, terminal, subtitles).

use gpui::{prelude::*, AnyElement, Context, Window};
use tarn_lib::models::Track;

use crate::app::Tarn;
use crate::theme::Theme;

impl Tarn {
    pub fn render_lyx(&mut self, _track: &Track, _t: &Theme, _w: f32, _h: f32, _window: &mut Window, _cx: &mut Context<Self>) -> AnyElement {
        gpui::div().into_any_element()
    }
}
