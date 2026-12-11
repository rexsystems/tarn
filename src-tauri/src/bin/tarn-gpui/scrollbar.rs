//! Overlay scrollbar like the webview's thin hover-reveal one (`.main`,
//! `.side-pls`): 8px track, thumb rgba(255,255,255,.22), wider while dragged.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{canvas, div, point, prelude::*, px, quad, AnyElement, Bounds, Corners, ElementId, MouseButton, Pixels, ScrollHandle};

use crate::theme::Theme;

pub struct Scrollbar {
    id: ElementId,
    handle: ScrollHandle,
    reveal: bool,
}

#[derive(Default)]
struct Drag {
    from_y: Cell<Option<(f32, f32)>>,
}

thread_local! {
    static DRAGS: std::cell::RefCell<std::collections::HashMap<ElementId, Rc<Drag>>> = Default::default();
    static HOVER: std::cell::RefCell<std::collections::HashMap<ElementId, bool>> = Default::default();
}

impl Scrollbar {
    pub fn new(id: impl Into<ElementId>, handle: ScrollHandle) -> Self {
        Self { id: id.into(), handle, reveal: true }
    }

    /// Thumb shows only while the scroller is hovered (`.main:hover`).
    pub fn reveal(mut self, on: bool) -> Self {
        self.reveal = on;
        self
    }

    pub fn render(self, t: &Theme) -> AnyElement {
        let drag = DRAGS.with(|d| d.borrow_mut().entry(self.id.clone()).or_default().clone());
        let h = self.handle.clone();
        let h2 = self.handle.clone();
        let h3 = self.handle.clone();
        let thumb = t.scroll_thumb();
        let thumb_hi = crate::theme::with_alpha(thumb, (thumb.a * 1.8).min(0.5));
        let d1 = drag.clone();
        let d2 = drag.clone();
        let d3 = drag.clone();
        let id = self.id.clone();
        let reveal = self.reveal;
        let hov = HOVER.with(|m| m.borrow().get(&id).copied().unwrap_or(false));
        let id2 = id.clone();
        div()
            .id(self.id.clone())
            .absolute()
            .top_0()
            .bottom_0()
            .right_0()
            .w(px(6.))
            .on_hover(move |on, _, cx| {
                HOVER.with(|m| m.borrow_mut().insert(id2.clone(), *on));
                cx.refresh_windows();
            })
            .on_mouse_down(MouseButton::Left, move |e, _, cx| {
                cx.stop_propagation();
                let off = -f32::from(h2.offset().y);
                d1.from_y.set(Some((f32::from(e.position.y), off)));
                // Click on the track (not the thumb) jumps there.
                let b = h2.bounds();
                let max = f32::from(h2.max_offset().y);
                if max > 0. {
                    let vh = f32::from(b.size.height);
                    let th = (vh * vh / (vh + max)).max(32.);
                    let y = f32::from(e.position.y - b.origin.y);
                    let top = off / max * (vh - th);
                    if y < top || y > top + th {
                        let to = ((y - th / 2.) / (vh - th)).clamp(0., 1.) * max;
                        h2.set_offset(point(px(0.), px(-to)));
                        d1.from_y.set(Some((f32::from(e.position.y), to)));
                        cx.refresh_windows();
                    }
                }
            })
            .on_mouse_move(move |e, _, cx| {
                if let Some((y0, off0)) = d2.from_y.get() {
                    if !e.dragging() {
                        d2.from_y.set(None);
                        return;
                    }
                    let b = h3.bounds();
                    let max = f32::from(h3.max_offset().y);
                    let vh = f32::from(b.size.height);
                    if max <= 0. {
                        return;
                    }
                    let th = (vh * vh / (vh + max)).max(32.);
                    let dy = f32::from(e.position.y) - y0;
                    let to = (off0 + dy * max / (vh - th).max(1.)).clamp(0., max);
                    h3.set_offset(point(px(0.), px(-to)));
                    cx.refresh_windows();
                }
            })
            .on_mouse_up(MouseButton::Left, move |_, _, _| d3.from_y.set(None))
            .child(
                canvas(
                    |_, _, _| (),
                    move |b: Bounds<Pixels>, _, window, _| {
                        let max = f32::from(h.max_offset().y);
                        if max <= 0.5 {
                            return;
                        }
                        let vh = f32::from(b.size.height);
                        let off = (-f32::from(h.offset().y)).clamp(0., max);
                        let th = (vh * vh / (vh + max)).max(32.);
                        let top = off / max * (vh - th);
                        let dragging = drag.from_y.get().is_some();
                        if !reveal && !dragging {
                            return;
                        }
                        let w = 4.;
                        let r = Bounds::new(
                            point(b.origin.x + px(1.), b.origin.y + px(top + 1.)),
                            gpui::size(px(w), px(th - 2.)),
                        );
                        let c = if dragging || hov { thumb_hi } else { thumb };
                        window.paint_quad(quad(r, Corners::all(px(w / 2.)), c, gpui::Edges::default(), gpui::transparent_black(), Default::default()));
                    },
                )
                .size_full(),
            )
            .into_any_element()
    }
}
