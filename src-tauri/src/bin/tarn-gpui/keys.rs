//! App.svelte's window `keydown` handler and shortcuts.ts.

use std::collections::BTreeMap;

use gpui::{Context, KeyDownEvent, Keystroke, Window};

use crate::app::{Tarn, View};

/// `APP_DEFAULTS`.
pub const APP_DEFAULTS: [(&str, &str); 11] = [
    ("play_pause", "Space"),
    ("next", "Ctrl+ArrowRight"),
    ("prev", "Ctrl+ArrowLeft"),
    ("seek_forward", "ArrowRight"),
    ("seek_back", "ArrowLeft"),
    ("volume_up", ""),
    ("volume_down", ""),
    ("like", ""),
    ("search", "/"),
    ("ab_loop", "B"),
    ("palette", if cfg!(target_os = "macos") { "Cmd+K" } else { "Ctrl+K" }),
];

/// `KeyboardEvent.key` for a GPUI keystroke.
fn dom_key(k: &Keystroke) -> String {
    let named = match k.key.as_str() {
        "space" => "Space",
        "left" => "ArrowLeft",
        "right" => "ArrowRight",
        "up" => "ArrowUp",
        "down" => "ArrowDown",
        "escape" => "Escape",
        "enter" => "Enter",
        "tab" => "Tab",
        "backspace" => "Backspace",
        "delete" => "Delete",
        "home" => "Home",
        "end" => "End",
        "pageup" => "PageUp",
        "pagedown" => "PageDown",
        "insert" => "Insert",
        _ => "",
    };
    if !named.is_empty() {
        return named.to_string();
    }
    let key = k.key.as_str();
    if key.len() > 1 && key.starts_with('f') && key[1..].parse::<u8>().is_ok() {
        return key.to_uppercase();
    }
    // Printable: the character the layout produced (Shift included).
    if let Some(c) = k.key_char.as_ref().filter(|c| c.chars().count() == 1) {
        return c.clone();
    }
    key.to_string()
}

/// `appCombo`.
pub fn app_combo(k: &Keystroke) -> Option<String> {
    let mut key = dom_key(k);
    if key.is_empty() {
        return None;
    }
    let printable = key.chars().count() == 1;
    let letter = printable && key.chars().all(|c| c.is_ascii_alphabetic());
    if letter {
        key = key.to_uppercase();
    }
    let m = &k.modifiers;
    let mut parts: Vec<String> = vec![];
    if m.control {
        parts.push("Ctrl".into());
    }
    if m.alt {
        parts.push("Alt".into());
    }
    if (!printable || letter) && m.shift {
        parts.push("Shift".into());
    }
    if m.platform {
        parts.push("Cmd".into());
    }
    parts.push(key);
    Some(parts.join("+"))
}

/// `appShortcuts`: defaults overlaid with the saved changes.
pub fn app_shortcuts(saved: &BTreeMap<String, String>) -> Vec<(String, String)> {
    APP_DEFAULTS
        .iter()
        .map(|(a, c)| (a.to_string(), saved.get(*a).cloned().unwrap_or_else(|| c.to_string())))
        .collect()
}

/// `actionFor`: exact match, then with Shift / Cmd ignored.
pub fn action_for(map: &[(String, String)], combo: &str) -> Option<String> {
    if let Some((a, _)) = map.iter().find(|(_, c)| !c.is_empty() && c == combo) {
        return Some(a.clone());
    }
    let parts: Vec<&str> = combo.split('+').collect();
    let n = parts.len();
    let loose: Vec<&str> = parts.iter().enumerate().filter(|(i, p)| *i == n - 1 || (**p != "Shift" && **p != "Cmd")).map(|(_, p)| *p).collect();
    let loose = loose.join("+");
    if loose == combo {
        return None;
    }
    map.iter().find(|(_, c)| !c.is_empty() && *c == loose).map(|(a, _)| a.clone())
}

impl Tarn {
    /// Window `keydown`: runs after menus, dialogs and fields had their turn.
    pub fn app_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        if self.set_rec_key(k, cx) || self.set_dd_key(k.key.as_str(), cx) {
            cx.stop_propagation();
            return;
        }
        let typing = window.context_stack().iter().any(|c| c.contains("TextInput"));
        let combo = app_combo(k);
        let map = app_shortcuts(&self.settings.shortcuts);
        let action = combo.as_deref().and_then(|c| action_for(&map, c));
        let m = &k.modifiers;
        if action.as_deref() == Some("palette") && self.dialog.is_none() && !self.card.open {
            self.toggle_palette(cx);
            cx.stop_propagation();
            return;
        }
        if self.card.open || self.sing.open || self.volpop.open || self.votes.open && !self.pal.open {
            if k.key == "escape" {
                if self.card.open {
                    self.close_card(cx);
                } else if self.sing.open {
                    self.close_sing(cx);
                } else if self.volpop.open {
                    self.close_volpop(cx);
                } else {
                    self.close_votes(cx);
                }
                cx.stop_propagation();
                return;
            }
            if self.card.open {
                return;
            }
        }
        if self.pal.open {
            if k.key == "escape" {
                self.close_palette(cx);
                cx.stop_propagation();
            }
            return;
        }
        if action.as_deref() == Some("search") && !typing {
            if let Some(s) = self.search.clone() {
                s.update(cx, |s, cx| s.focus(window, cx));
            }
            cx.stop_propagation();
            return;
        }
        if (m.control || m.platform) && !m.alt && k.key == "f" {
            if let Some(f) = self.page_filter_target(cx) {
                f.update(cx, |f, cx| {
                    f.focus(window, cx);
                    f.input.update(cx, |i, cx| i.select_all_text(cx));
                });
                cx.stop_propagation();
                return;
            }
        }
        // Smart playlists is keyboard-operable: Tab walks its controls, and a
        // focused one keeps Space and Enter.
        if self.view == View::Smart && self.dialog.is_none() {
            if k.key == "tab" {
                if m.shift {
                    window.focus_prev(cx);
                } else {
                    window.focus_next(cx);
                }
                cx.stop_propagation();
                return;
            }
            if matches!(k.key.as_str(), "space" | "enter") && window.focused(cx).is_some_and(|f| f != self.focus) {
                return;
            }
        }
        if typing || self.dialog.is_some() {
            return;
        }
        if m.alt && (k.key == "left" || k.key == "right") {
            if k.key == "left" {
                self.go_back(cx);
            } else {
                self.go_fwd(cx);
            }
            cx.stop_propagation();
            return;
        }
        let pos = self.player.position;
        match action.as_deref() {
            Some("play_pause") => self.toggle_play(cx),
            Some("next") => self.next(cx),
            Some("prev") => self.prev(cx),
            Some("seek_forward") => self.commit_seek(pos + 5., cx),
            Some("seek_back") => self.commit_seek((pos - 5.).max(0.), cx),
            Some(a @ ("volume_up" | "volume_down")) => {
                let v = self.player.volume + if a == "volume_up" { 0.05 } else { -0.05 };
                self.set_volume_precise(v, cx);
            }
            Some("like") => self.toggle_like(cx),
            Some("ab_loop") => self.cycle_ab(cx),
            _ => match k.key.as_str() {
                "f11" => window.toggle_fullscreen(),
                "escape" => {
                    if self.np.ll_open {
                        self.ll_close(cx);
                    } else if self.menu.is_some() || self.acct_menu.is_some() || self.pop.remote_open || self.pop.jam_open {
                        self.close_menu(cx);
                        self.acct_menu = None;
                        self.close_popovers(cx);
                    } else if self.expanded || self.np_layer {
                        self.close_expanded(cx);
                    } else if self.side_panel_on() {
                        self.close_panels(cx);
                    } else {
                        return;
                    }
                }
                _ => return,
            },
        }
        cx.notify();
        cx.stop_propagation();
    }

    /// `document.getElementById('filter-input')`: the page's find bar, if shown.
    fn page_filter_target(&self, _cx: &Context<Self>) -> Option<gpui::Entity<crate::widgets::FilterBar>> {
        match &self.view {
            View::Library => self.lib_filter.clone(),
            View::Downloads => self.page_filter.clone().filter(|_| !self.dl_tracks.is_empty()),
            View::Local => self.page_filter.clone().filter(|_| !self.local.tracks.is_empty()),
            View::History => self.page_filter.clone().filter(|_| self.history.as_ref().is_some_and(|h| !h.is_empty())),
            View::Album { .. } | View::Playlist { .. } => self.page_filter.clone().filter(|_| self.collection.as_ref().is_some_and(|c| c.tracks.len() > 6)),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loose_match() {
        let map = app_shortcuts(&BTreeMap::new());
        assert_eq!(action_for(&map, "Shift+ArrowRight").as_deref(), Some("seek_forward"));
        assert_eq!(action_for(&map, "Space").as_deref(), Some("play_pause"));
        assert_eq!(action_for(&map, "Ctrl+ArrowLeft").as_deref(), Some("prev"));
        assert_eq!(action_for(&map, "Q"), None);
        assert_eq!(action_for(&map, "K"), None);
        assert_eq!(action_for(&map, if cfg!(target_os = "macos") { "Cmd+K" } else { "Ctrl+K" }).as_deref(), Some("palette"));
    }
}
