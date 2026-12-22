//! "Share as picture": pick lines of the lyrics, see the picture, save or copy
//! it. The drawing is in `card.rs`.

use std::sync::Arc;

use gpui::{deferred, div, prelude::*, px, AnyElement, ClipboardItem, Context, Image, ImageFormat, MouseButton, Window};

use crate::app::Tarn;
use crate::card;
use crate::covers::{CoverState, Covers};
use crate::i18n::{tr, trf};
use crate::theme::rgba8;
use crate::ui::{self, icon, BtnStyle};

#[derive(Default)]
pub struct CardUi {
    pub open: bool,
    /// Lines to choose from; empty for Wrapped, where there is no choice.
    lines: Vec<String>,
    title: String,
    artists: String,
    cover: Option<String>,
    video_id: String,
    recap: Option<card::Recap>,
    /// Chosen lines, a run: first..=last.
    from: usize,
    to: usize,
    square: bool,
    image: Option<Arc<Image>>,
    busy: bool,
    gen: u64,
}

impl Tarn {
    /// `line` is the one to start from (the one being sung otherwise).
    pub fn open_lyric_card(&mut self, line: Option<usize>, cx: &mut Context<Self>) {
        let Some(l) = self.lyrics.as_ref().filter(|l| !l.lines.is_empty()) else {
            return self.info(tr("This song has no lyrics"), 2400, cx);
        };
        let Some(t) = self.player.track.clone() else { return };
        let pick = line.or(self.ly_now().active);
        // Blank lines are pauses; the choice is made among the sung ones.
        let mut at = 0;
        let mut lines = vec![];
        for (i, x) in l.lines.iter().enumerate() {
            let s = x.text.trim();
            if s.is_empty() || s == "♪" {
                continue;
            }
            if pick.is_some_and(|p| i <= p) {
                at = lines.len();
            }
            lines.push(s.to_string());
        }
        if lines.is_empty() {
            return;
        }
        let to = (at + 1).min(lines.len() - 1);
        self.close_menu(cx);
        self.card = CardUi {
            open: true,
            lines,
            title: t.title.clone(),
            artists: ui::artists_line(&t.artists),
            cover: self.now_cover().or(t.cover.clone()),
            video_id: t.id.clone(),
            from: at,
            to,
            square: self.card.square,
            gen: self.card.gen + 1,
            ..Default::default()
        };
        self.card_draw(cx);
    }

    pub fn open_recap_card(&mut self, recap: card::Recap, cover: Option<String>, cx: &mut Context<Self>) {
        self.card = CardUi { open: true, title: recap.title.clone(), recap: Some(recap), cover, gen: self.card.gen + 1, ..Default::default() };
        self.card_draw(cx);
    }

    pub fn close_card(&mut self, cx: &mut Context<Self>) {
        if self.card.open {
            self.card = CardUi { square: self.card.square, gen: self.card.gen + 1, ..Default::default() };
            cx.notify();
        }
    }

    /// Shift the run of chosen lines so it includes `i`, or shrink it.
    fn card_pick(&mut self, i: usize, cx: &mut Context<Self>) {
        let (a, b) = pick_run(self.card.from, self.card.to, i);
        (self.card.from, self.card.to) = (a, b);
        self.card_draw(cx);
    }

    fn card_draw(&mut self, cx: &mut Context<Self>) {
        self.card.gen += 1;
        self.card.busy = true;
        cx.notify();
        let gen = self.card.gen;
        // Clicks in a row draw once.
        self.after(60, cx, move |this, cx| this.card_make(gen, 0, cx));
    }

    fn card_make(&mut self, gen: u64, tries: u32, cx: &mut Context<Self>) {
        if self.card.gen != gen {
            return;
        }
        let mut file = None;
        if let Some(src) = &self.card.cover {
            let covers = cx.global::<Covers>().clone();
            let vid = Some(self.card.video_id.as_str()).filter(|v| !v.is_empty());
            match covers.get(src, 300., 300., vid, cx) {
                // Give the cover a few seconds; a picture without one beats none.
                CoverState::Loading if tries < 40 => {
                    return self.after(100, cx, move |this, cx| this.card_make(gen, tries + 1, cx));
                }
                CoverState::Ready(p) => file = Some(p.to_path_buf()),
                _ => {}
            }
        }
        let size = if self.card.square { card::SQUARE } else { card::STORY };
        let lines: Vec<String> = self.card.lines.get(self.card.from..=self.card.to).map(<[_]>::to_vec).unwrap_or_default();
        let (title, artists) = (self.card.title.clone(), self.card.artists.clone());
        let recap = self.card.recap.as_ref().map(|r| card::Recap {
            title: r.title.clone(),
            minutes: r.minutes.clone(),
            minutes_label: r.minutes_label.clone(),
            artists_label: r.artists_label.clone(),
            artists: r.artists.clone(),
            songs_label: r.songs_label.clone(),
            songs: r.songs.clone(),
            persona: r.persona.clone(),
            cover: None,
        });
        let task = cx.background_executor().spawn(async move {
            let cover = file.and_then(|f| std::fs::read(f).ok());
            match recap {
                Some(r) => card::recap(&card::Recap { cover, ..r }),
                None => card::lyrics(&card::Song { title, artists, cover }, &lines, size),
            }
        });
        cx.spawn(async move |this, cx| {
            let png = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.card.gen == gen {
                    this.card.busy = false;
                    this.card.image = png.map(|b| Arc::new(Image::from_bytes(ImageFormat::Png, b)));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn card_copy(&mut self, cx: &mut Context<Self>) {
        if let Some(i) = &self.card.image {
            cx.write_to_clipboard(ClipboardItem::new_image(i));
            self.info(tr("Picture copied"), 2200, cx);
        }
    }

    fn card_save(&mut self, cx: &mut Context<Self>) {
        let Some(img) = self.card.image.clone() else { return };
        let name = if self.card.artists.is_empty() { self.card.title.clone() } else { format!("{} - {}", self.card.artists, self.card.title) };
        let dir = dirs::picture_dir().or_else(dirs::home_dir).unwrap_or_default();
        let rx = cx.prompt_for_new_path(&dir, Some(&card::file_name(&name)));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = rx.await else { return };
            let done = std::fs::write(&path, img.bytes());
            let _ = this.update(cx, |this, cx| match done {
                Ok(()) => {
                    this.info(tr("Picture saved"), 2400, cx);
                    this.close_card(cx);
                }
                Err(e) => this.fail(&e.to_string(), "Couldn't save the picture", cx),
            });
        })
        .detach();
    }

    pub fn render_share(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.card.open {
            return None;
        }
        let t = ui::theme(cx);
        let vp = window.viewport_size();
        let (vw, vh) = (f32::from(vp.width), f32::from(vp.height));
        let square = self.card.square && self.card.recap.is_none();
        let choose = !self.card.lines.is_empty();
        let box_h = (vh - 80.).min(680.);
        // The preview keeps the picture's shape.
        let (pw, ph) = {
            let h = box_h - 40.;
            let w = if choose { (vw - 32. - 330.).min(400.) } else { 400. };
            if square {
                (w.min(h), w.min(h))
            } else {
                let w = w.min(h * 9. / 16.);
                (w, w * 16. / 9.)
            }
        };
        let mut preview = div().relative().flex_none().w(px(pw)).h(px(ph)).rounded(px(16.)).overflow_hidden().bg(t.bg_hover).flex().items_center().justify_center();
        if let Some(i) = &self.card.image {
            preview = preview.child(gpui::img(i.clone()).w(px(pw)).h(px(ph)).rounded(px(16.)).opacity(if self.card.busy { 0.6 } else { 1. }));
        } else if self.card.busy {
            preview = preview.child(ui::spinner(28., 3., t.text_2));
        } else {
            preview = preview.child(ui::txt(13., 18., 500., t.text_3).child(tr("Couldn't make the picture")));
        }
        let ready = self.card.image.is_some() && !self.card.busy;
        let head = div()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .child(ui::txt(18., 24., 700., t.text).child(tr("Share as picture")))
            .child(
                div()
                    .id("card-x")
                    .size(px(32.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(t.text_3)
                    .cursor_pointer()
                    .hover(|s| s.bg(t.bg_hover).text_color(t.text))
                    .on_click(cx.listener(|this, _, _, cx| this.close_card(cx)))
                    .child(icon("Cancel01Icon", 18.)),
            );
        let mut side = div().flex_1().min_w_0().h_full().flex().flex_col().gap(px(12.)).child(head);
        if choose {
            let mut shapes = div().flex_none().flex().gap(px(8.));
            for (id, label, sq) in [("card-story", "Story", false), ("card-square", "Square", true)] {
                let style = if sq == square { BtnStyle::GhostOn } else { BtnStyle::Ghost };
                shapes = shapes.child(ui::text_btn(id, tr(label), style, true, &t).on_click(cx.listener(move |this, _, _, cx| {
                    this.card.square = sq;
                    this.card_draw(cx);
                })));
            }
            side = side.child(shapes).child(
                ui::txt(12., 16., 400., t.text_3).flex_none().child(trf("Click the lines you want, up to {n} in a row", &[("n", &card::MAX_LINES.to_string())])),
            );
            let mut list = div().id("card-lines").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap(px(2.));
            for (i, l) in self.card.lines.iter().enumerate() {
                let on = (self.card.from..=self.card.to).contains(&i);
                list = list.child(
                    div()
                        .id(("card-l", i))
                        .flex_none()
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(10.))
                        .text_size(px(14.))
                        .line_height(px(20.))
                        .font_weight(ui::fw(if on { 650. } else { 450. }))
                        .text_color(if on { t.text } else { t.text_2 })
                        .when(on, |d| d.bg(t.accent_dim))
                        .when(!on, |d| d.hover(|s| s.bg(t.bg_hover)))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| this.card_pick(i, cx)))
                        .child(l.clone()),
                );
            }
            side = side.child(list);
        } else {
            side = side.child(ui::txt(13., 19., 400., t.text_2).child(tr("Sized for a story, with your top songs and artists on it"))).child(div().flex_1());
        }
        side = side.child(
            div()
                .flex_none()
                .flex()
                .when(!choose, |d| d.flex_col())
                .gap(px(8.))
                .opacity(if ready { 1. } else { 0.5 })
                .child(ui::text_btn_ex("card-save", Some("Download04Icon"), tr("Save"), BtnStyle::Primary, false, &t).justify_center().on_click(cx.listener(move |this, _, _, cx| {
                    if ready {
                        this.card_save(cx)
                    }
                })))
                .child(ui::text_btn_ex("card-copy", Some("Copy01Icon"), tr("Copy"), BtnStyle::Ghost, false, &t).justify_center().on_click(cx.listener(move |this, _, _, cx| {
                    if ready {
                        this.card_copy(cx)
                    }
                }))),
        );
        let boxed = div()
            .id("card-box")
            .w(px(if choose { (pw + 20. * 3. + 340.).min(vw - 32.) } else { (pw + 20. * 3. + 230.).min(vw - 32.) }))
            .h(px((ph + 40.).max(if choose { 460f32.min(vh - 80.) } else { 0. })))
            .p(px(20.))
            .flex()
            .gap(px(20.))
            .rounded(px(18.))
            .border_1()
            .border_color(t.line_2)
            .bg(t.bg_elev)
            .shadow(vec![ui::shadow(0., 30., 90., rgba8(0, 0, 0, 0.55))])
            .font_family(ui::FONT)
            .font_features(ui::features())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(preview)
            .child(side);
        Some(
            deferred(
                div()
                    .id("card-scrim")
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgba8(0, 0, 0, 0.6))
                    .occlude()
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close_card(cx)))
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .child(ui::overlay_mark("card"))
                    .child(boxed),
            )
            // Above Wrapped, which can open it.
            .with_priority(61)
            .into_any_element(),
        )
    }
}

/// The new run after a click on line `i`: next to it grows, an end drops off,
/// anywhere else starts over. Never longer than fits.
fn pick_run(from: usize, to: usize, i: usize) -> (usize, usize) {
    let full = to - from + 1 >= card::MAX_LINES;
    match i {
        _ if from == to && i == from => (from, to),
        _ if i == from => (from + 1, to),
        _ if i == to => (from, to - 1),
        _ if i > from && i < to => (from, i),
        _ if i == to + 1 => (from + usize::from(full), i),
        _ if i + 1 == from => (i, to - usize::from(full)),
        _ => (i, i),
    }
}

#[cfg(test)]
mod tests {
    use super::pick_run;

    #[test]
    fn choosing_lines() {
        assert_eq!(pick_run(3, 3, 4), (3, 4));
        assert_eq!(pick_run(3, 4, 2), (2, 4));
        assert_eq!(pick_run(2, 4, 4), (2, 3));
        assert_eq!(pick_run(2, 4, 2), (3, 4));
        assert_eq!(pick_run(2, 6, 4), (2, 4));
        assert_eq!(pick_run(3, 3, 3), (3, 3));
        assert_eq!(pick_run(3, 4, 9), (9, 9));
        // Six is the most: the far end lets go.
        assert_eq!(pick_run(0, 5, 6), (1, 6));
        assert_eq!(pick_run(4, 9, 3), (3, 8));
    }
}
