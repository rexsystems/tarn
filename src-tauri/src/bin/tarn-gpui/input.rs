//! Single-line text field, adapted from GPUI's `examples/input.rs`.
#![allow(dead_code)]

use std::ops::Range;

use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, FocusHandle, Focusable, GlobalElementId, KeyBinding, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point,
    ShapedLine, SharedString, Style, TextRun, UTF16Selection, UnderlineStyle, Window, actions, div, fill, point, prelude::*, px, relative, size, EventEmitter, Hsla,
    FontWeight,
};
use unicode_segmentation::*;

actions!(
    text_input,
    [
        Backspace,
        Delete,
        Left,
        Right,
        SelectLeft,
        SelectRight,
        SelectAll,
        Home,
        End,
        ShowCharacterPalette,
        Paste,
        Cut,
        Copy,
        Enter,
        Escape,
        Up,
        Down,
        WordLeft,
        WordRight,
        SelectWordLeft,
        SelectWordRight,
        DeleteWordLeft,
        CtrlEnter,
    ]
);

pub struct TextInput {
    focus_handle: FocusHandle,
    content: SharedString,
    placeholder: SharedString,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    last_layout: Option<ShapedLine>,
    last_bounds: Option<Bounds<Pixels>>,
    is_selecting: bool,
    pub placeholder_color: Hsla,
    pub color: Hsla,
    pub cursor_color: Hsla,
    pub selection_color: Hsla,
    pub font_size: f32,
    pub line_height: f32,
    pub weight: f32,
    pub family: SharedString,
    scroll_x: Pixels,
    /// `<textarea>`: Enter inserts a line break, Ctrl+Enter submits, text
    /// wraps and scrolls vertically inside `rows` lines.
    pub multiline: bool,
    pub rows: usize,
    /// `type=password`: shown as bullets, no copy / cut.
    pub masked: bool,
    scroll_y: Pixels,
    /// (start byte, laid-out hard line, top y in content coordinates)
    last_wrapped: Option<Vec<(usize, gpui::WrappedLine, Pixels)>>,
}

#[derive(Clone, Debug)]
pub enum InputEvent {
    Changed(String),
    Submit,
    /// Ctrl/Cmd+Enter.
    CtrlSubmit,
    Escape,
    Up,
    Down,
    Focus,
    Blur,
}

impl EventEmitter<InputEvent> for TextInput {}

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, Some("TextInput")),
        KeyBinding::new("delete", Delete, Some("TextInput")),
        KeyBinding::new("left", Left, Some("TextInput")),
        KeyBinding::new("right", Right, Some("TextInput")),
        KeyBinding::new("shift-left", SelectLeft, Some("TextInput")),
        KeyBinding::new("shift-right", SelectRight, Some("TextInput")),
        KeyBinding::new("ctrl-left", WordLeft, Some("TextInput")),
        KeyBinding::new("ctrl-right", WordRight, Some("TextInput")),
        KeyBinding::new("ctrl-shift-left", SelectWordLeft, Some("TextInput")),
        KeyBinding::new("ctrl-shift-right", SelectWordRight, Some("TextInput")),
        KeyBinding::new("ctrl-backspace", DeleteWordLeft, Some("TextInput")),
        KeyBinding::new("ctrl-a", SelectAll, Some("TextInput")),
        KeyBinding::new("cmd-a", SelectAll, Some("TextInput")),
        KeyBinding::new("ctrl-v", Paste, Some("TextInput")),
        KeyBinding::new("cmd-v", Paste, Some("TextInput")),
        KeyBinding::new("ctrl-c", Copy, Some("TextInput")),
        KeyBinding::new("cmd-c", Copy, Some("TextInput")),
        KeyBinding::new("ctrl-x", Cut, Some("TextInput")),
        KeyBinding::new("cmd-x", Cut, Some("TextInput")),
        KeyBinding::new("home", Home, Some("TextInput")),
        KeyBinding::new("end", End, Some("TextInput")),
        KeyBinding::new("enter", Enter, Some("TextInput")),
        KeyBinding::new("ctrl-enter", CtrlEnter, Some("TextInput")),
        KeyBinding::new("cmd-enter", CtrlEnter, Some("TextInput")),
        KeyBinding::new("escape", Escape, Some("TextInput")),
        KeyBinding::new("up", Up, Some("TextInput")),
        KeyBinding::new("down", Down, Some("TextInput")),
        KeyBinding::new("ctrl-cmd-space", ShowCharacterPalette, Some("TextInput")),
    ]);
}

impl TextInput {
    pub fn new(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            content: "".into(),
            placeholder: placeholder.into(),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            last_layout: None,
            last_bounds: None,
            is_selecting: false,
            placeholder_color: gpui::hsla(0., 0., 1., 0.4),
            color: gpui::white(),
            cursor_color: gpui::white(),
            selection_color: gpui::hsla(0.1, 0.6, 0.6, 0.35),
            font_size: 13.,
            line_height: 18.,
            weight: 400.,
            family: crate::ui::FONT.into(),
            scroll_x: px(0.),
            multiline: false,
            rows: 2,
            masked: false,
            scroll_y: px(0.),
            last_wrapped: None,
        }
    }

    /// Content byte index -> index in the shaped text (bullets when masked).
    fn disp_ix(&self, ix: usize) -> usize {
        if self.masked {
            self.content[..ix.min(self.content.len())].chars().count() * '•'.len_utf8()
        } else {
            ix
        }
    }

    /// Shaped-text index -> content byte index.
    fn content_ix(&self, ix: usize) -> usize {
        if self.masked {
            let n = ix / '•'.len_utf8();
            self.content.char_indices().nth(n).map(|(i, _)| i).unwrap_or(self.content.len())
        } else {
            ix
        }
    }

    /// Byte index -> (x, y) inside the multiline layout (content coordinates).
    fn area_pos(&self, ix: usize) -> Option<Point<Pixels>> {
        let lines = self.last_wrapped.as_ref()?;
        let lh = px(self.line_height);
        for (start, l, y) in lines.iter() {
            if ix >= *start && ix <= start + l.len() {
                let p = l.position_for_index(ix - start, lh).unwrap_or(point(l.width(), px(0.)));
                return Some(point(p.x, *y + p.y));
            }
        }
        None
    }

    /// Content point -> byte index in the multiline layout.
    fn area_index(&self, p: Point<Pixels>) -> usize {
        let Some(lines) = self.last_wrapped.as_ref() else { return 0 };
        let lh = px(self.line_height);
        if p.y < px(0.) {
            return 0;
        }
        for (start, l, y) in lines.iter() {
            let h = l.size(lh).height.max(lh);
            if p.y < *y + h {
                let local = point(p.x.max(px(0.)), (p.y - *y).max(px(0.)));
                let i = match l.closest_index_for_position(local, lh) {
                    Ok(i) | Err(i) => i,
                };
                return start + i.min(l.len());
            }
        }
        self.content.len()
    }

    fn vertical(&mut self, dir: f32, window: &mut Window, cx: &mut Context<Self>) {
        let lh = px(self.line_height);
        let Some(p) = self.area_pos(self.cursor_offset()) else { return };
        let target = point(p.x, p.y + lh * dir + lh / 2.);
        let i = if target.y < px(0.) { 0 } else { self.area_index(target) };
        self.move_to(i, window, cx);
    }

    pub fn value(&self) -> &str {
        &self.content
    }

    pub fn set_value(&mut self, v: &str, cx: &mut Context<Self>) {
        if self.content.as_ref() == v {
            return;
        }
        self.content = v.to_string().into();
        let n = self.content.len();
        self.selected_range = n..n;
        self.selection_reversed = false;
        self.marked_range = None;
        self.scroll_x = px(0.);
        cx.notify();
    }

    pub fn set_placeholder(&mut self, p: impl Into<SharedString>) {
        self.placeholder = p.into();
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus_handle.is_focused(window)
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus_handle, cx);
    }

    pub fn handle(&self) -> FocusHandle {
        self.focus_handle.clone()
    }

    /// Caret at the end, no selection (`autofocus`).
    pub fn caret_end(&mut self, cx: &mut Context<Self>) {
        let n = self.content.len();
        self.selected_range = n..n;
        self.selection_reversed = false;
        cx.notify();
    }

    pub fn select_all_text(&mut self, cx: &mut Context<Self>) {
        self.selected_range = 0..self.content.len();
        self.selection_reversed = false;
        cx.notify();
    }

    fn enter(&mut self, _: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        if self.multiline {
            self.replace_text_in_range(None, "\n", window, cx);
        } else {
            cx.emit(InputEvent::Submit);
        }
    }
    fn ctrl_enter(&mut self, _: &CtrlEnter, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(InputEvent::CtrlSubmit);
    }
    fn escape(&mut self, _: &Escape, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(InputEvent::Escape);
    }
    fn up(&mut self, _: &Up, window: &mut Window, cx: &mut Context<Self>) {
        if self.multiline {
            return self.vertical(-1., window, cx);
        }
        cx.emit(InputEvent::Up);
    }
    fn down(&mut self, _: &Down, window: &mut Window, cx: &mut Context<Self>) {
        if self.multiline {
            return self.vertical(1., window, cx);
        }
        cx.emit(InputEvent::Down);
    }

    fn prev_word(&self, offset: usize) -> usize {
        let s = &self.content[..offset];
        let t = s.trim_end();
        match t.rfind(|c: char| c.is_whitespace()) {
            Some(i) => i + t[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1),
            None => 0,
        }
    }
    fn next_word(&self, offset: usize) -> usize {
        let s = &self.content[offset..];
        let lead = s.len() - s.trim_start().len();
        let rest = &s[lead..];
        match rest.find(|c: char| c.is_whitespace()) {
            Some(i) => offset + lead + i,
            None => self.content.len(),
        }
    }
    fn word_left(&mut self, _: &WordLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.prev_word(self.cursor_offset()), window, cx);
    }
    fn word_right(&mut self, _: &WordRight, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.next_word(self.cursor_offset()), window, cx);
    }
    fn select_word_left(&mut self, _: &SelectWordLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.prev_word(self.cursor_offset()), window, cx);
    }
    fn select_word_right(&mut self, _: &SelectWordRight, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_word(self.cursor_offset()), window, cx);
    }
    fn delete_word_left(&mut self, _: &DeleteWordLeft, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(self.prev_word(self.cursor_offset()), window, cx);
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor_offset()), window, cx);
        } else {
            self.move_to(self.selected_range.start, window, cx)
        }
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end), window, cx);
        } else {
            self.move_to(self.selected_range.end, window, cx)
        }
    }

    fn select_left(&mut self, _: &SelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_boundary(self.cursor_offset()), window, cx);
    }

    fn select_right(&mut self, _: &SelectRight, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.cursor_offset()), window, cx);
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, window, cx);
        self.select_to(self.content.len(), window, cx)
    }

    fn home(&mut self, _: &Home, window: &mut Window, cx: &mut Context<Self>) {
        let i = if self.multiline { self.content[..self.cursor_offset()].rfind('\n').map(|i| i + 1).unwrap_or(0) } else { 0 };
        self.move_to(i, window, cx);
    }

    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<Self>) {
        let c = self.cursor_offset();
        let i = if self.multiline { self.content[c..].find('\n').map(|i| c + i).unwrap_or(self.content.len()) } else { self.content.len() };
        self.move_to(i, window, cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let prev = self.previous_boundary(self.cursor_offset());
            if self.cursor_offset() == prev {
                window.play_system_bell();
                return;
            }
            self.select_to(prev, window, cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let next = self.next_boundary(self.cursor_offset());
            if self.cursor_offset() == next {
                window.play_system_bell();
                return;
            }
            self.select_to(next, window, cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.is_selecting = true;
        window.request_virtual_keyboard();

        if event.modifiers.shift {
            self.select_to(self.index_for_mouse_position(event.position), window, cx);
        } else {
            self.move_to(self.index_for_mouse_position(event.position), window, cx)
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _window: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_selecting {
            self.select_to(self.index_for_mouse_position(event.position), window, cx);
        }
    }

    fn show_character_palette(
        &mut self,
        _: &ShowCharacterPalette,
        window: &mut Window,
        _: &mut Context<Self>,
    ) {
        window.show_character_palette();
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let t = if self.multiline { text.replace("\r\n", "\n") } else { text.replace("\n", " ") };
            self.replace_text_in_range(None, &t, window, cx);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() && !self.masked {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
        }
    }
    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() && !self.masked {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
            self.replace_text_in_range(None, "", window, cx)
        }
    }

    fn move_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify()
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        if self.content.is_empty() {
            return 0;
        }
        if self.multiline {
            let Some(b) = self.last_bounds.as_ref() else { return 0 };
            return self.area_index(point(position.x - b.left(), position.y - b.top() + self.scroll_y));
        }

        let (Some(bounds), Some(line)) = (self.last_bounds.as_ref(), self.last_layout.as_ref())
        else {
            return 0;
        };
        if position.y < bounds.top() {
            return 0;
        }
        if position.y > bounds.bottom() {
            return self.content.len();
        }
        self.content_ix(line.closest_index_for_x(position.x - bounds.left() + self.scroll_x))
    }

    fn select_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        if self.selection_reversed {
            self.selected_range.start = offset
        } else {
            self.selected_range.end = offset
        };
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify()
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;

        for ch in self.content.chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }

        utf8_offset
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;

        for ch in self.content.chars() {
            if utf8_count >= offset {
                break;
            }
            utf8_count += ch.len_utf8();
            utf16_offset += ch.len_utf16();
        }

        utf16_offset
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range_utf16.start)..self.offset_from_utf16(range_utf16.end)
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .rev()
            .find_map(|(idx, _)| (idx < offset).then_some(idx))
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .find_map(|(idx, _)| (idx > offset).then_some(idx))
            .unwrap_or(self.content.len())
    }

    pub fn reset(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.content = "".into();
        self.selected_range = 0..0;
        self.selection_reversed = false;
        self.marked_range = None;
        self.last_layout = None;
        self.last_bounds = None;
        self.last_wrapped = None;
        self.scroll_y = px(0.);
        self.is_selecting = false;
        window.notify_text_input_changed(&self.focus_handle);
        cx.emit(InputEvent::Changed(String::new()));
        cx.notify();
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_range = self.range_from_utf16(&range_utf16);
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn text_length_utf16(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.content.encode_utf16().count())
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());

        self.content =
            (self.content[0..range.start].to_owned() + new_text + &self.content[range.end..])
                .into();
        self.selected_range = range.start + new_text.len()..range.start + new_text.len();
        self.selection_reversed = false;
        self.marked_range.take();
        window.notify_text_input_changed(&self.focus_handle);
        cx.emit(InputEvent::Changed(self.content.to_string()));
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());

        self.content =
            (self.content[0..range.start].to_owned() + new_text + &self.content[range.end..])
                .into();
        if !new_text.is_empty() {
            self.marked_range = Some(range.start..range.start + new_text.len());
        } else {
            self.marked_range = None;
        }
        let insertion_start_utf16 = self.offset_to_utf16(range.start);
        let inserted_length_utf16 = new_text.encode_utf16().count();
        self.selected_range = new_selected_range_utf16
            .map(|selected| {
                self.range_from_utf16(
                    &(insertion_start_utf16 + selected.start.min(inserted_length_utf16)
                        ..insertion_start_utf16 + selected.end.min(inserted_length_utf16)),
                )
            })
            .unwrap_or_else(|| range.start + new_text.len()..range.start + new_text.len());
        self.selection_reversed = false;

        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        if self.multiline {
            let range = self.range_from_utf16(&range_utf16);
            let a = self.area_pos(range.start)?;
            let b = self.area_pos(range.end)?;
            let lh = px(self.line_height);
            let o = point(bounds.left(), bounds.top() - self.scroll_y);
            return Some(Bounds::from_corners(point(o.x + a.x, o.y + a.y), point(o.x + b.x.max(a.x + px(1.)), o.y + b.y + lh)));
        }
        let last_layout = self.last_layout.as_ref()?;
        if last_layout.text != self.content {
            return None;
        }
        let range = self.range_from_utf16(&range_utf16);
        Some(Bounds::from_corners(
            point(
                bounds.left() + last_layout.x_for_index(range.start),
                bounds.top(),
            ),
            point(
                bounds.left() + last_layout.x_for_index(range.end),
                bounds.bottom(),
            ),
        ))
    }

    fn selection_bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(range_utf16, bounds, window, cx)
            .into_iter()
            .collect()
    }

    fn character_index_for_point(
        &mut self,
        point: gpui::Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        if self.multiline {
            let b = self.last_bounds?;
            let i = self.area_index(gpui::point(point.x - b.left(), point.y - b.top() + self.scroll_y));
            return Some(self.offset_to_utf16(i));
        }
        let line_point = self.last_bounds?.localize(&point)?;
        let last_layout = self.last_layout.as_ref()?;

        if last_layout.text != self.content {
            return None;
        }
        let utf8_index = last_layout.closest_index_for_x(line_point.x);
        Some(self.offset_to_utf16(utf8_index))
    }
}

struct TextElement {
    input: Entity<TextInput>,
}

struct PrepaintState {
    line: Option<ShapedLine>,
    cursor: Option<PaintQuad>,
    selection: Option<PaintQuad>,
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = px(self.input.read(cx).line_height).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let content = input.content.clone();
        let selected_range = input.disp_ix(input.selected_range.start)..input.disp_ix(input.selected_range.end);
        let cursor = input.disp_ix(input.cursor_offset());
        let masked = input.masked;
        let mut style = window.text_style();
        style.font_family = input.family.clone();
        style.font_weight = FontWeight(input.weight);
        style.font_size = px(input.font_size).into();
        let (cursor_color, selection_color) = (input.cursor_color, input.selection_color);
        let mut scroll_x = input.scroll_x;

        let (display_text, text_color) = if content.is_empty() {
            (input.placeholder.clone(), input.placeholder_color)
        } else if masked {
            (SharedString::from("•".repeat(content.chars().count())), input.color)
        } else {
            (content.clone(), input.color)
        };

        let run = TextRun {
            len: display_text.len(),
            font: style.font(),
            color: text_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = if let Some(marked_range) = input.marked_range.as_ref().filter(|_| !masked) {
            vec![
                TextRun {
                    len: marked_range.start,
                    ..run.clone()
                },
                TextRun {
                    len: marked_range.end - marked_range.start,
                    underline: Some(UnderlineStyle {
                        color: Some(run.color),
                        thickness: px(1.0),
                        wavy: false,
                    }),
                    ..run.clone()
                },
                TextRun {
                    len: display_text.len() - marked_range.end,
                    ..run
                },
            ]
            .into_iter()
            .filter(|run| run.len > 0)
            .collect()
        } else {
            vec![run]
        };

        let font_size = style.font_size.to_pixels(window.rem_size());
        let line = window
            .text_system()
            .shape_line(display_text, font_size, &runs, None);

        let cursor_pos = if content.is_empty() { px(0.) } else { line.x_for_index(cursor) };
        let width = bounds.size.width;
        if cursor_pos - scroll_x > width - px(2.) {
            scroll_x = cursor_pos - width + px(2.);
        } else if cursor_pos < scroll_x {
            scroll_x = cursor_pos;
        }
        if line.width <= width {
            scroll_x = px(0.);
        }
        let bounds = Bounds::new(point(bounds.left() - scroll_x, bounds.top()), bounds.size);
        self.input.update(cx, |i, _| i.scroll_x = scroll_x);
        let (selection, cursor) = if selected_range.is_empty() {
            (
                None,
                Some(fill(
                    Bounds::new(
                        point(bounds.left() + cursor_pos, bounds.top() + px(1.)),
                        size(px(1.), bounds.bottom() - bounds.top() - px(2.)),
                    ),
                    cursor_color,
                )),
            )
        } else {
            (
                Some(fill(
                    Bounds::from_corners(
                        point(
                            bounds.left() + line.x_for_index(selected_range.start),
                            bounds.top(),
                        ),
                        point(
                            bounds.left() + line.x_for_index(selected_range.end),
                            bounds.bottom(),
                        ),
                    ),
                    selection_color,
                )),
                None,
            )
        };
        PrepaintState {
            line: Some(line),
            cursor,
            selection,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.input.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );
        let scroll_x = self.input.read(cx).scroll_x;
        let lh = px(self.input.read(cx).line_height);
        let mask = gpui::ContentMask { bounds };
        let line = prepaint.line.take().unwrap();
        window.with_content_mask(Some(mask), |window| {
        if let Some(selection) = prepaint.selection.take() {
            window.paint_quad(selection)
        }
        line.paint(
            point(bounds.origin.x - scroll_x, bounds.origin.y),
            lh,
            gpui::TextAlign::Left,
            None,
            window,
            cx,
        )
        .unwrap();

        if focus_handle.is_focused(window) {
            if let Some(cursor) = prepaint.cursor.take() {
                window.paint_quad(cursor);
            }
        }
        });

        self.input.update(cx, |input, _cx| {
            input.last_layout = Some(line);
            input.last_bounds = Some(bounds);
        });
    }
}

impl Render for TextInput {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_1()
            .min_w(px(0.))
            .key_context("TextInput")
            .track_focus(&self.focus_handle(cx))
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::show_character_palette))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::enter))
            .on_action(cx.listener(Self::ctrl_enter))
            .on_action(cx.listener(Self::escape))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::word_left))
            .on_action(cx.listener(Self::word_right))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::delete_word_left))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .line_height(px(self.line_height))
            .text_size(px(self.font_size))
            .when(self.multiline, |d| d.h(px(self.line_height * self.rows as f32)).items_start())
            .map(|d| if self.multiline { d.child(AreaElement { input: cx.entity() }).into_any_element() } else { d.child(TextElement { input: cx.entity() }).into_any_element() })
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// The `<textarea>` element: wrapped lines, vertical scroll, multi-row
/// selection.
struct AreaElement {
    input: Entity<TextInput>,
}

struct AreaPrepaint {
    lines: Vec<(usize, gpui::WrappedLine, Pixels)>,
    quads: Vec<PaintQuad>,
    cursor: Option<PaintQuad>,
}

impl Element for AreaElement {
    type RequestLayoutState = ();
    type PrepaintState = AreaPrepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _id: Option<&GlobalElementId>, _i: Option<&gpui::InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let input = self.input.read(cx);
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = px(input.line_height * input.rows as f32).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(&mut self, _id: Option<&GlobalElementId>, _i: Option<&gpui::InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) -> AreaPrepaint {
        let input = self.input.read(cx);
        let content = input.content.clone();
        let lh = px(input.line_height);
        let mut style = window.text_style();
        style.font_family = input.family.clone();
        style.font_weight = FontWeight(input.weight);
        style.font_features = crate::ui::features();
        let font_size = px(input.font_size);
        let (text, color) = if content.is_empty() { (input.placeholder.clone(), input.placeholder_color) } else { (content.clone(), input.color) };
        let run = TextRun { len: text.len(), font: style.font(), color, background_color: None, underline: None, strikethrough: None };
        let shaped = window.text_system().shape_text(text.clone(), font_size, &[run], Some(bounds.size.width), None).unwrap_or_default();
        let mut lines = vec![];
        let (mut start, mut y) = (0usize, px(0.));
        for l in shaped {
            let h = l.size(lh).height.max(lh);
            let n = l.len();
            lines.push((start, l, y));
            start += n + 1;
            y += h;
        }
        let total = y;
        let (sel, cursor_ix, cursor_color, sel_color) = (input.selected_range.clone(), input.cursor_offset(), input.cursor_color, input.selection_color);
        let mut scroll_y = input.scroll_y;
        // Positions come from the layout we just built.
        let pos = |ix: usize| -> Point<Pixels> {
            for (s, l, y) in lines.iter() {
                if ix >= *s && ix <= s + l.len() {
                    let p = l.position_for_index(ix - s, lh).unwrap_or(point(l.width(), px(0.)));
                    return point(p.x, *y + p.y);
                }
            }
            point(px(0.), px(0.))
        };
        let cp = if content.is_empty() { point(px(0.), px(0.)) } else { pos(cursor_ix) };
        if cp.y < scroll_y {
            scroll_y = cp.y;
        } else if cp.y + lh > scroll_y + bounds.size.height {
            scroll_y = cp.y + lh - bounds.size.height;
        }
        scroll_y = scroll_y.min((total - bounds.size.height).max(px(0.))).max(px(0.));
        let o = point(bounds.left(), bounds.top() - scroll_y);
        let mut quads = vec![];
        if !sel.is_empty() && !content.is_empty() {
            let (a, b) = (pos(sel.start), pos(sel.end));
            let w = bounds.size.width;
            if a.y == b.y {
                quads.push(fill(Bounds::from_corners(point(o.x + a.x, o.y + a.y), point(o.x + b.x, o.y + a.y + lh)), sel_color));
            } else {
                quads.push(fill(Bounds::from_corners(point(o.x + a.x, o.y + a.y), point(o.x + w, o.y + a.y + lh)), sel_color));
                if b.y > a.y + lh {
                    quads.push(fill(Bounds::from_corners(point(o.x, o.y + a.y + lh), point(o.x + w, o.y + b.y)), sel_color));
                }
                quads.push(fill(Bounds::from_corners(point(o.x, o.y + b.y), point(o.x + b.x, o.y + b.y + lh)), sel_color));
            }
        }
        let cursor = sel.is_empty().then(|| fill(Bounds::new(point(o.x + cp.x, o.y + cp.y + px(1.)), size(px(1.), lh - px(2.))), cursor_color));
        self.input.update(cx, |i, _| i.scroll_y = scroll_y);
        AreaPrepaint { lines, quads, cursor }
    }

    fn paint(&mut self, _id: Option<&GlobalElementId>, _i: Option<&gpui::InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), pp: &mut AreaPrepaint, window: &mut Window, cx: &mut App) {
        let focus_handle = self.input.read(cx).focus_handle.clone();
        window.handle_input(&focus_handle, ElementInputHandler::new(bounds, self.input.clone()), cx);
        let (lh, scroll_y) = { let i = self.input.read(cx); (px(i.line_height), i.scroll_y) };
        window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
            for q in pp.quads.drain(..) {
                window.paint_quad(q);
            }
            for (_, l, y) in pp.lines.iter() {
                let _ = l.paint(point(bounds.left(), bounds.top() - scroll_y + *y), lh, gpui::TextAlign::Left, Some(bounds), window, cx);
            }
            if focus_handle.is_focused(window) {
                if let Some(c) = pp.cursor.take() {
                    window.paint_quad(c);
                }
            }
        });
        let lines = std::mem::take(&mut pp.lines);
        self.input.update(cx, |input, _| {
            input.last_wrapped = Some(lines);
            input.last_bounds = Some(bounds);
        });
    }
}
