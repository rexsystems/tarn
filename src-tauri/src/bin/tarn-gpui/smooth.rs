//! Smooth wheel scrolling, like the webview's: a mouse-wheel notch eases the list to
//! its new place over a short moment instead of jumping there. Touchpads already send
//! fine-grained pixel deltas, so those are left as GPUI applies them.
//!
//! GPUI's own scroll handler on an `overflow_*_scroll` element runs before the
//! element's `on_scroll` listeners, so the listener added here sees the offset that
//! the notch produced, puts the list back where it was, and animates towards it.

use std::cell::RefCell;
use std::time::Instant;

use gpui::{px, App, Div, EntityId, InteractiveElement, ScrollEvent, ScrollHandle, Stateful, Window};

/// Time constant of the ease-out, in seconds (≈ 150 ms to settle, as in Chromium).
const TAU: f32 = 0.045;

struct Anim {
    key: &'static str,
    sh: ScrollHandle,
    /// The offset last written by this animation (y, GPUI sign: down = negative).
    y: f32,
    target: f32,
    last: Instant,
    view: EntityId,
}

thread_local! {
    static ANIMS: RefCell<Vec<Anim>> = const { RefCell::new(Vec::new()) };
    static TICKING: RefCell<bool> = const { RefCell::new(false) };
}

pub trait SmoothScroll {
    /// Ease mouse-wheel scrolling of this element (which tracks `sh`). `key` names
    /// the list, so a second notch during the ease adds to the same target; `view` is
    /// the entity that renders it (re-rendered as it moves).
    fn smooth_scroll(self, key: &'static str, sh: &ScrollHandle, view: EntityId) -> Self;
}

impl SmoothScroll for Stateful<Div> {
    fn smooth_scroll(self, key: &'static str, sh: &ScrollHandle, view: EntityId) -> Self {
        let sh = sh.clone();
        self.on_scroll(move |ev, window, cx| wheel(key, &sh, view, ev, window, cx))
    }
}

/// Cancel an ease on `key` (for code that moves the list itself).
pub fn stop(key: &'static str) {
    ANIMS.with(|a| a.borrow_mut().retain(|x| x.key != key));
}

fn wheel(key: &'static str, sh: &ScrollHandle, view: EntityId, ev: &ScrollEvent, window: &mut Window, cx: &mut App) {
    if ev.delta.precise() {
        // touchpad / precise deltas: GPUI already moved it; drop any ease in flight
        stop(key);
        return;
    }
    let dy = f32::from(ev.delta.pixel_delta(window.line_height()).y);
    if dy == 0. {
        return;
    }
    let max = f32::from(sh.max_offset().y).max(0.);
    if max <= 0. {
        return;
    }
    let now = f32::from(sh.offset().y);
    let before = now - dy;
    let mut start = false;
    ANIMS.with(|a| {
        let mut a = a.borrow_mut();
        let i = a.iter().position(|x| x.key == key);
        // the list as shown (before this notch) and where the ease was going
        let (shown, target) = match i.map(|i| &a[i]) {
            Some(x) if (x.y - before).abs() < 0.5 => (x.y, x.target),
            _ => (before, before),
        };
        let target = (target + dy).clamp(-max, 0.);
        sh.set_offset(gpui::point(sh.offset().x, px(shown)));
        let an = Anim { key, sh: sh.clone(), y: shown, target, last: Instant::now(), view };
        match i {
            Some(i) => a[i] = an,
            None => a.push(an),
        }
        start = TICKING.with(|t| !std::mem::replace(&mut *t.borrow_mut(), true));
    });
    if start {
        window.on_next_frame(tick);
    }
    cx.notify(view);
}

fn tick(window: &mut Window, cx: &mut App) {
    let mut views = vec![];
    let more = ANIMS.with(|a| {
        let mut a = a.borrow_mut();
        a.retain_mut(|x| {
            let cur = f32::from(x.sh.offset().y);
            if (cur - x.y).abs() > 0.5 {
                // something else moved the list (a jump, scroll-to-item): let it be
                return false;
            }
            let dt = x.last.elapsed().as_secs_f32().min(0.1);
            x.last = Instant::now();
            let k = 1. - (-dt / TAU).exp();
            let max = f32::from(x.sh.max_offset().y).max(0.);
            x.target = x.target.clamp(-max, 0.);
            x.y += (x.target - x.y) * k;
            let done = (x.target - x.y).abs() < 0.5;
            if done {
                x.y = x.target;
            }
            x.sh.set_offset(gpui::point(x.sh.offset().x, px(x.y)));
            views.push(x.view);
            !done
        });
        !a.is_empty()
    });
    for v in views {
        cx.notify(v);
    }
    if more {
        window.on_next_frame(tick);
    } else {
        TICKING.with(|t| *t.borrow_mut() = false);
    }
}
