//! Skeleton.svelte.

use gpui::{div, prelude::*, px, relative, AnyElement, Div};

use crate::ui::shimmer;

#[derive(Clone, Copy, PartialEq)]
pub enum Skel {
    Home,
    Explore,
    Search,
    Artist,
    Page,
}

fn sh(w: Option<f32>, h: f32, r: f32, light: bool) -> Div {
    let d = div().h(px(h)).flex_none().child(shimmer(r, light).size_full());
    match w {
        Some(w) => d.w(px(w)),
        None => d.w_full(),
    }
}

pub fn track(light: bool) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .min_h(px(52.))
        .child(sh(Some(40.), 40., 6., light))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .max_w(px(320.))
                .child(sh(None, 13., 8., light).mt(px(6.)))
                .child(div().w(relative(0.62)).child(sh(None, 13., 8., light).mt(px(6.)))),
        )
}

pub fn skeleton(kind: Skel, light: bool) -> AnyElement {
    let mut d = div().pt(px(8.)).pb(px(32.));
    match kind {
        Skel::Home | Skel::Explore => {
            if kind == Skel::Home {
                let mut chips = div().flex().gap(px(10.)).mb(px(28.)).overflow_hidden();
                for _ in 0..8 {
                    chips = chips.child(sh(Some(92.), 36., 18., light));
                }
                d = d.child(chips);
            } else {
                d = d.child(div().w(relative(0.7)).max_w(px(420.)).mb(px(16.)).child(sh(None, 36., 10., light)));
            }
            for _ in 0..2 {
                d = d.child(sh(Some(220.), 22., 8., light).mt(px(8.)).mb(px(16.)));
                let mut row = div().flex().gap(px(16.)).overflow_hidden().mb(px(36.));
                for _ in 0..6 {
                    row = row.child(
                        div()
                            .flex_none()
                            .w(px(152.))
                            .child(sh(Some(152.), 152., 10., light).mb(px(10.)))
                            .child(sh(None, 13., 8., light).mt(px(6.)))
                            .child(div().w(relative(0.62)).child(sh(None, 13., 8., light).mt(px(6.)))),
                    );
                }
                d = d.child(row);
            }
        }
        Skel::Search => {
            d = d.child(div().max_w(px(560.)).mt(px(8.)).mb(px(20.)).child(sh(None, 44., 22., light)));
            let mut tabs = div().flex().gap(px(10.)).mb(px(28.)).overflow_hidden();
            for _ in 0..6 {
                tabs = tabs.child(sh(Some(92.), 36., 18., light));
            }
            d = d.child(tabs);
            for _ in 0..8 {
                d = d.child(track(light));
            }
        }
        Skel::Artist | Skel::Page => {
            let art = if kind == Skel::Artist { sh(Some(200.), 200., 100., light) } else { sh(Some(200.), 200., 10., light) };
            d = d.child(
                div()
                    .flex()
                    .items_end()
                    .gap(px(24.))
                    .mt(px(16.))
                    .mb(px(32.))
                    .child(art)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .pb(px(8.))
                            .child(div().w(relative(0.7)).max_w(px(420.)).mb(px(16.)).child(sh(None, 36., 10., light)))
                            .child(sh(None, 13., 8., light).mt(px(6.)))
                            .child(div().flex().gap(px(10.)).mt(px(18.)).child(sh(Some(108.), 40., 20., light)).child(sh(Some(108.), 40., 20., light))),
                    ),
            );
            for _ in 0..(if kind == Skel::Artist { 6 } else { 8 }) {
                d = d.child(track(light));
            }
        }
    }
    d.into_any_element()
}
