// SPDX-License-Identifier: MIT AND Apache-2.0
//! Shared single-line GPUI 0.2.2 text input with clipboard, IME composition,
//! grapheme-cluster navigation, optional masking, and best-effort secret zeroization.
//!
//! Adapted from GPUI 0.2.2 `examples/input.rs` (Copyright Zed Industries, Apache-2.0).
//!
//! # Security & Wayland IME notes
//! - Zeroization is best-effort: `TextInputState` wipes its owned buffer on edit,
//!   clear, and drop, and `TextInput` drops cached `ShapedLine` layouts when
//!   cleared/taken/remasked, while callers receive a plain `String` from
//!   `take_text`.
//! - Sensitive inputs block copy/cut even while temporarily revealed, redact
//!   `Debug` output, and return `None` from `EntityInputHandler::text_for_range`.
//! - GPUI 0.2.2's Wayland client requires `zwp_text_input_manager_v3` and sends
//!   `ContentPurpose::Normal`. App-side IME composition callbacks are implemented
//!   here; end-to-end IME on CrowbarOS/Fulcrum requires compositor
//!   `zwp_text_input_manager_v3` support (tracked separately).

use std::ops::Range;

use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, Element, ElementId, ElementInputHandler,
    Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable, GlobalElementId, Hsla,
    IntoElement, KeyBinding, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PaintQuad, Pixels, Point, Render, ShapedLine, SharedString, Style, TextRun, UTF16Selection,
    UnderlineStyle, Window, actions, div, fill, point, prelude::*, px, relative, rgb, rgba, size,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::{FONT_MONO, TEXT_LABEL, UiPalette};

const MASK_CHAR: char = '•';
const MASK_CHAR_BYTES: usize = MASK_CHAR.len_utf8();

actions!(
    crowbar_text_input,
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
        Paste,
        Cut,
        Copy,
        Submit,
        Cancel,
    ]
);

/// Events emitted by [`TextInput`] to its owning view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextInputEvent {
    Changed,
    Submit,
    Cancel,
}

fn zeroize_string(s: &mut String) {
    let mut bytes = std::mem::take(s).into_bytes();
    bytes.fill(0);
    std::hint::black_box(&bytes);
}

/// Pure editing, selection, IME, and masking state machine for [`TextInput`].
///
/// Kept independent of GPUI window state so editing, UTF-16/UTF-8 conversion,
/// grapheme boundaries, paste sanitization, and masked coordinate mapping can
/// be unit-tested headlessly.
pub struct TextInputState {
    content: String,
    placeholder: String,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    max_len: usize,
    masked: bool,
    sensitive: bool,
}

impl std::fmt::Debug for TextInputState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let content_view: &dyn std::fmt::Debug = if self.sensitive || self.masked {
            &"<redacted>"
        } else {
            &self.content
        };
        f.debug_struct("TextInputState")
            .field("content", content_view)
            .field("placeholder", &self.placeholder)
            .field("selected_range", &self.selected_range)
            .field("selection_reversed", &self.selection_reversed)
            .field("marked_range", &self.marked_range)
            .field("max_len", &self.max_len)
            .field("masked", &self.masked)
            .field("sensitive", &self.sensitive)
            .finish()
    }
}

impl Drop for TextInputState {
    fn drop(&mut self) {
        if self.sensitive || self.masked {
            zeroize_string(&mut self.content);
        }
    }
}

impl TextInputState {
    pub fn new(placeholder: impl Into<String>, max_len: usize) -> Self {
        Self {
            content: String::new(),
            placeholder: placeholder.into(),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            max_len,
            masked: false,
            sensitive: false,
        }
    }

    pub fn new_masked(placeholder: impl Into<String>, max_len: usize) -> Self {
        let mut state = Self::new(placeholder, max_len);
        state.masked = true;
        state.sensitive = true;
        state
    }

    pub fn text(&self) -> &str {
        &self.content
    }

    pub fn is_empty(&self) -> bool {
        self.content.is_empty()
    }

    pub fn placeholder(&self) -> &str {
        &self.placeholder
    }

    pub fn set_placeholder(&mut self, placeholder: impl Into<String>) {
        self.placeholder = placeholder.into();
    }

    pub fn is_masked(&self) -> bool {
        self.masked
    }

    pub fn is_sensitive(&self) -> bool {
        self.sensitive
    }

    pub fn set_masked(&mut self, masked: bool) {
        self.masked = masked;
        if masked {
            self.sensitive = true;
        }
    }

    pub fn is_composing(&self) -> bool {
        self.marked_range.is_some()
    }

    pub fn selected_range(&self) -> Range<usize> {
        self.selected_range.clone()
    }

    pub fn selection_reversed(&self) -> bool {
        self.selection_reversed
    }

    pub fn marked_range(&self) -> Option<Range<usize>> {
        self.marked_range.clone()
    }

    pub fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    pub fn clear(&mut self) {
        if self.sensitive || self.masked {
            zeroize_string(&mut self.content);
        } else {
            self.content.clear();
        }
        self.selected_range = 0..0;
        self.selection_reversed = false;
        self.marked_range = None;
    }

    /// Takes the current text out of the input and resets selection/IME state.
    pub fn take_text(&mut self) -> String {
        let taken = std::mem::take(&mut self.content);
        self.selected_range = 0..0;
        self.selection_reversed = false;
        self.marked_range = None;
        taken
    }

    pub fn set_text(&mut self, text: impl Into<String>) {
        let mut raw = text.into();
        let mut next: String = raw.chars().filter(|c| !c.is_control()).collect();
        if self.sensitive || self.masked {
            zeroize_string(&mut raw);
        }
        if next.len() > self.max_len {
            let mut end = self.max_len;
            while end > 0 && !next.is_char_boundary(end) {
                end -= 1;
            }
            next.truncate(end);
        }
        if self.sensitive || self.masked {
            zeroize_string(&mut self.content);
        }
        let len = next.len();
        self.content = next;
        self.selected_range = len..len;
        self.selection_reversed = false;
        self.marked_range = None;
    }

    pub fn display_text(&self) -> String {
        if self.masked {
            MASK_CHAR.to_string().repeat(self.content.chars().count())
        } else {
            self.content.clone()
        }
    }

    pub fn content_to_display_offset(&self, offset: usize) -> usize {
        let clamped = self.clamp_char_boundary(offset);
        if self.masked {
            self.content[..clamped].chars().count() * MASK_CHAR_BYTES
        } else {
            clamped
        }
    }

    pub fn display_to_content_offset(&self, display_offset: usize) -> usize {
        if !self.masked {
            return self.clamp_char_boundary(display_offset);
        }
        let target_chars = display_offset / MASK_CHAR_BYTES;
        self.content
            .char_indices()
            .nth(target_chars)
            .map(|(idx, _)| idx)
            .unwrap_or(self.content.len())
    }

    pub fn selected_display_range(&self) -> Range<usize> {
        self.content_to_display_offset(self.selected_range.start)
            ..self.content_to_display_offset(self.selected_range.end)
    }

    pub fn marked_display_range(&self) -> Option<Range<usize>> {
        self.marked_range.as_ref().map(|r| {
            self.content_to_display_offset(r.start)..self.content_to_display_offset(r.end)
        })
    }

    pub fn cursor_display_offset(&self) -> usize {
        self.content_to_display_offset(self.cursor_offset())
    }

    pub fn move_to(&mut self, offset: usize) {
        let clamped = self.clamp_char_boundary(offset);
        self.selected_range = clamped..clamped;
        self.selection_reversed = false;
        self.marked_range = None;
    }

    pub fn select_to(&mut self, offset: usize) {
        let clamped = self.clamp_char_boundary(offset);
        if self.selection_reversed {
            self.selected_range.start = clamped;
        } else {
            self.selected_range.end = clamped;
        }
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        self.marked_range = None;
    }

    pub fn left(&mut self) {
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor_offset()));
        } else {
            self.move_to(self.selected_range.start);
        }
    }

    pub fn right(&mut self) {
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end));
        } else {
            self.move_to(self.selected_range.end);
        }
    }

    pub fn select_left(&mut self) {
        self.select_to(self.previous_boundary(self.cursor_offset()));
    }

    pub fn select_right(&mut self) {
        self.select_to(self.next_boundary(self.cursor_offset()));
    }

    pub fn select_all(&mut self) {
        self.selected_range = 0..self.content.len();
        self.selection_reversed = false;
        self.marked_range = None;
    }

    pub fn home(&mut self) {
        self.move_to(0);
    }

    pub fn end(&mut self) {
        self.move_to(self.content.len());
    }

    pub fn backspace(&mut self) -> bool {
        if self.selected_range.is_empty() {
            let prev = self.previous_boundary(self.cursor_offset());
            if prev == self.cursor_offset() {
                return false;
            }
            self.select_to(prev);
        }
        self.replace_text_in_range(None, "")
    }

    pub fn delete(&mut self) -> bool {
        if self.selected_range.is_empty() {
            let next = self.next_boundary(self.cursor_offset());
            if next == self.cursor_offset() {
                return false;
            }
            self.select_to(next);
        }
        self.replace_text_in_range(None, "")
    }

    /// Returns selected text for clipboard copy, or `None` when selection is
    /// empty or the field holds sensitive/masked text.
    pub fn copy_selection(&self) -> Option<String> {
        if self.sensitive || self.masked || self.selected_range.is_empty() {
            return None;
        }
        Some(self.content[self.selected_range.clone()].to_string())
    }

    /// Cuts the selection when not sensitive/masked, returning the removed text.
    pub fn cut_selection(&mut self) -> Option<String> {
        let copied = self.copy_selection()?;
        self.replace_text_in_range(None, "");
        Some(copied)
    }

    /// Inserts pasted clipboard text after single-line sanitization.
    /// Sensitive/masked inputs strip line breaks; regular inputs turn them into spaces.
    pub fn paste_text(&mut self, raw: &str) -> bool {
        let sanitized = if self.sensitive || self.masked {
            raw.replace(['\r', '\n'], "")
        } else {
            raw.replace("\r\n", " ").replace(['\r', '\n'], " ")
        };
        if sanitized.is_empty() {
            return false;
        }
        self.replace_text_in_range(None, &sanitized)
    }

    pub fn unmark_text(&mut self) {
        self.marked_range = None;
    }

    fn splice_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        raw_text: &str,
    ) -> Option<(usize, String)> {
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selected_range.clone());

        let clean: String = raw_text.chars().filter(|c| !c.is_control()).collect();
        if clean.is_empty() && !raw_text.is_empty() {
            return None;
        }
        if self.content.len().saturating_sub(range.len()) + clean.len() > self.max_len {
            return None;
        }

        let mut next = String::with_capacity(self.content.len() - range.len() + clean.len());
        next.push_str(&self.content[..range.start]);
        next.push_str(&clean);
        next.push_str(&self.content[range.end..]);
        if self.sensitive || self.masked {
            zeroize_string(&mut self.content);
        }
        self.content = next;
        Some((range.start, clean))
    }

    pub fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
    ) -> bool {
        let Some((start, clean)) = self.splice_range(range_utf16, new_text) else {
            // If an IME commit was rejected (e.g. exceeded max_len) while composing,
            // discard the uncommitted marked span rather than silently promoting it
            // or leaving the field stuck in composition mode.
            if let Some(marked) = self.marked_range.take() {
                let mut next = String::with_capacity(self.content.len().saturating_sub(marked.len()));
                next.push_str(&self.content[..marked.start]);
                next.push_str(&self.content[marked.end..]);
                if self.sensitive || self.masked {
                    zeroize_string(&mut self.content);
                }
                self.content = next;
                self.selected_range = marked.start..marked.start;
                self.selection_reversed = false;
                return true;
            }
            return false;
        };
        let cursor = start + clean.len();
        self.selected_range = cursor..cursor;
        self.selection_reversed = false;
        self.marked_range = None;
        true
    }

    pub fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
    ) -> bool {
        let Some((start, clean)) = self.splice_range(range_utf16, new_text) else {
            return false;
        };
        if !clean.is_empty() {
            self.marked_range = Some(start..start + clean.len());
        } else {
            self.marked_range = None;
        }
        self.selected_range = new_selected_range_utf16
            .as_ref()
            .map(|r| Self::range_from_utf16_in(&clean, r))
            .map(|r| start + r.start..start + r.end)
            .unwrap_or_else(|| start + clean.len()..start + clean.len());
        self.selection_reversed = false;
        true
    }

    pub fn offset_from_utf16(&self, offset: usize) -> usize {
        Self::offset_from_utf16_in(&self.content, offset)
    }

    pub fn offset_to_utf16(&self, offset: usize) -> usize {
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

    pub fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    pub fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        let start = self.offset_from_utf16(range_utf16.start);
        let end = self.offset_from_utf16(range_utf16.end).max(start);
        start..end
    }

    fn offset_from_utf16_in(text: &str, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;
        for ch in text.chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }
        utf8_offset
    }

    fn range_from_utf16_in(text: &str, range_utf16: &Range<usize>) -> Range<usize> {
        let start = Self::offset_from_utf16_in(text, range_utf16.start);
        let end = Self::offset_from_utf16_in(text, range_utf16.end).max(start);
        start..end
    }

    fn clamp_char_boundary(&self, offset: usize) -> usize {
        let mut idx = offset.min(self.content.len());
        while idx > 0 && !self.content.is_char_boundary(idx) {
            idx -= 1;
        }
        idx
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
}

/// Single-line GPUI 0.2.2 text input supporting IME composition, clipboard
/// paste, cursor/selection movement, and masked password entry.
pub struct TextInput {
    pub palette: UiPalette,
    focus_handle: FocusHandle,
    state: TextInputState,
    last_layout: Option<ShapedLine>,
    last_bounds: Option<Bounds<Pixels>>,
    is_selecting: bool,
    scroll_x: Pixels,
    disabled: bool,
    monospace: bool,
}

impl EventEmitter<TextInputEvent> for TextInput {}

impl TextInput {
    pub fn new(
        placeholder: impl Into<String>,
        max_len: usize,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            palette: UiPalette::default(),
            focus_handle: cx.focus_handle().tab_stop(true),
            state: TextInputState::new(placeholder, max_len),
            last_layout: None,
            last_bounds: None,
            is_selecting: false,
            scroll_x: px(0.),
            disabled: false,
            monospace: false,
        }
    }

    pub fn new_masked(
        placeholder: impl Into<String>,
        max_len: usize,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            palette: UiPalette::default(),
            focus_handle: cx.focus_handle().tab_stop(true),
            state: TextInputState::new_masked(placeholder, max_len),
            last_layout: None,
            last_bounds: None,
            is_selecting: false,
            scroll_x: px(0.),
            disabled: false,
            monospace: true,
        }
    }

    pub fn set_palette(&mut self, palette: UiPalette) {
        self.palette = palette;
    }

    pub fn set_disabled(&mut self, disabled: bool) {
        self.disabled = disabled;
    }

    pub fn set_monospace(&mut self, monospace: bool) {
        self.monospace = monospace;
    }

    pub fn text(&self) -> &str {
        self.state.text()
    }

    pub fn is_empty(&self) -> bool {
        self.state.is_empty()
    }

    pub fn is_masked(&self) -> bool {
        self.state.is_masked()
    }

    pub fn is_composing(&self) -> bool {
        self.state.is_composing()
    }

    fn drop_cached_layout(&mut self) {
        self.last_layout = None;
        self.last_bounds = None;
    }

    pub fn set_masked(&mut self, masked: bool, cx: &mut Context<Self>) {
        self.state.set_masked(masked);
        self.drop_cached_layout();
        self.scroll_x = px(0.);
        cx.notify();
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        let was_empty = self.state.is_empty();
        self.state.clear();
        self.drop_cached_layout();
        self.scroll_x = px(0.);
        if !was_empty {
            cx.emit(TextInputEvent::Changed);
        }
        cx.notify();
    }

    pub fn take_text(&mut self, cx: &mut Context<Self>) -> String {
        let taken = self.state.take_text();
        self.drop_cached_layout();
        self.scroll_x = px(0.);
        cx.emit(TextInputEvent::Changed);
        cx.notify();
        taken
    }

    pub fn set_text(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.state.set_text(text);
        self.drop_cached_layout();
        self.scroll_x = px(0.);
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        self.state.left();
        cx.notify();
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        self.state.right();
        cx.notify();
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.state.select_left();
        cx.notify();
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.state.select_right();
        cx.notify();
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.state.select_all();
        cx.notify();
    }

    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        self.state.home();
        cx.notify();
    }

    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        self.state.end();
        cx.notify();
    }

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        if self.disabled {
            return;
        }
        if self.state.backspace() {
            cx.emit(TextInputEvent::Changed);
            cx.notify();
        }
    }

    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        if self.disabled {
            return;
        }
        if self.state.delete() {
            cx.emit(TextInputEvent::Changed);
            cx.notify();
        }
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if self.disabled {
            return;
        }
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text())
            && self.state.paste_text(&text)
        {
            cx.emit(TextInputEvent::Changed);
            cx.notify();
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.state.copy_selection() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        if self.disabled {
            return;
        }
        if let Some(text) = self.state.cut_selection() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            cx.emit(TextInputEvent::Changed);
            cx.notify();
        }
    }

    fn submit(&mut self, _: &Submit, _: &mut Window, cx: &mut Context<Self>) {
        if self.disabled || self.state.is_composing() {
            return;
        }
        cx.emit(TextInputEvent::Submit);
    }

    fn cancel(&mut self, _: &Cancel, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(TextInputEvent::Cancel);
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.disabled {
            return;
        }
        window.focus(&self.focus_handle);
        self.is_selecting = true;
        let offset = self.index_for_mouse_position(event.position);
        if event.modifiers.shift {
            self.state.select_to(offset);
        } else {
            self.state.move_to(offset);
        }
        cx.notify();
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.disabled {
            return;
        }
        if self.is_selecting {
            let offset = self.index_for_mouse_position(event.position);
            self.state.select_to(offset);
            cx.notify();
        }
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        if self.state.is_empty() {
            return 0;
        }
        let (Some(bounds), Some(line)) = (self.last_bounds.as_ref(), self.last_layout.as_ref())
        else {
            return 0;
        };
        if position.y < bounds.top() {
            return 0;
        }
        if position.y > bounds.bottom() {
            return self.state.text().len();
        }
        let display_idx = line.closest_index_for_x(position.x - bounds.left() + self.scroll_x);
        self.state.display_to_content_offset(display_idx)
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
        if self.state.is_sensitive() || self.state.is_masked() {
            return None;
        }
        let range = self.state.range_from_utf16(&range_utf16);
        actual_range.replace(self.state.range_to_utf16(&range));
        Some(self.state.text()[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.state.range_to_utf16(&self.state.selected_range()),
            reversed: self.state.selection_reversed(),
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.state
            .marked_range()
            .as_ref()
            .map(|r| self.state.range_to_utf16(r))
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.state.is_composing() {
            self.state.unmark_text();
            cx.emit(TextInputEvent::Changed);
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.disabled {
            return;
        }
        if self.state.replace_text_in_range(range_utf16, new_text) {
            cx.emit(TextInputEvent::Changed);
            cx.notify();
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.disabled {
            return;
        }
        if self
            .state
            .replace_and_mark_text_in_range(range_utf16, new_text, new_selected_range_utf16)
        {
            cx.emit(TextInputEvent::Changed);
            cx.notify();
        }
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let last_layout = self.last_layout.as_ref()?;
        let range = self.state.range_from_utf16(&range_utf16);
        let disp_start = self.state.content_to_display_offset(range.start);
        let disp_end = self.state.content_to_display_offset(range.end);
        Some(Bounds::from_corners(
            point(
                bounds.left() - self.scroll_x + last_layout.x_for_index(disp_start),
                bounds.top(),
            ),
            point(
                bounds.left() - self.scroll_x + last_layout.x_for_index(disp_end),
                bounds.bottom(),
            ),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: gpui::Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let bounds = self.last_bounds?;
        bounds.localize(&point)?;
        let last_layout = self.last_layout.as_ref()?;
        let disp_idx = last_layout.closest_index_for_x(point.x - bounds.left() + self.scroll_x);
        let utf8_index = self.state.display_to_content_offset(disp_idx);
        Some(self.state.offset_to_utf16(utf8_index))
    }
}

struct TextElement {
    input: Entity<TextInput>,
}

struct PrepaintState {
    line: Option<ShapedLine>,
    scroll_x: Pixels,
    cursor: Option<PaintQuad>,
    selection: Option<PaintQuad>,
}

impl IntoElement for TextElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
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
        style.size.height = window.line_height().into();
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
        let is_empty = input.state.is_empty();
        let selected_display = input.state.selected_display_range();
        let cursor_display = input.state.cursor_display_offset();
        let style = window.text_style();

        let (display_text, text_color): (SharedString, Hsla) = if is_empty {
            (
                input.state.placeholder().to_string().into(),
                rgb(input.palette.muted).into(),
            )
        } else {
            (input.state.display_text().into(), style.color)
        };

        let run = TextRun {
            len: display_text.len(),
            font: style.font(),
            color: text_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = if !is_empty
            && let Some(marked_range) = input.state.marked_display_range()
        {
            vec![
                TextRun {
                    len: marked_range.start,
                    ..run.clone()
                },
                TextRun {
                    len: marked_range.end.saturating_sub(marked_range.start),
                    underline: Some(UnderlineStyle {
                        color: Some(run.color),
                        thickness: px(1.0),
                        wavy: false,
                    }),
                    ..run.clone()
                },
                TextRun {
                    len: display_text.len().saturating_sub(marked_range.end),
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

        let cursor_pos = if is_empty {
            px(0.)
        } else {
            line.x_for_index(cursor_display)
        };
        let available = (bounds.size.width - px(4.)).max(px(1.));
        let max_scroll = if is_empty {
            px(0.)
        } else {
            (line.x_for_index(line.text.len()) - available).max(px(0.))
        };
        let scroll_x = input
            .scroll_x
            .max(cursor_pos - available)
            .min(cursor_pos)
            .max(px(0.))
            .min(max_scroll);

        let (selection, cursor) = if selected_display.is_empty() || is_empty {
            (
                None,
                Some(fill(
                    Bounds::new(
                        point(bounds.left() - scroll_x + cursor_pos, bounds.top()),
                        size(px(2.), bounds.bottom() - bounds.top()),
                    ),
                    rgb(input.palette.focus),
                )),
            )
        } else {
            (
                Some(fill(
                    Bounds::from_corners(
                        point(
                            bounds.left() - scroll_x + line.x_for_index(selected_display.start),
                            bounds.top(),
                        ),
                        point(
                            bounds.left() - scroll_x + line.x_for_index(selected_display.end),
                            bounds.bottom(),
                        ),
                    ),
                    rgba(input.palette.selection_bg()),
                )),
                None,
            )
        };
        PrepaintState {
            line: Some(line),
            scroll_x,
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
        if let Some(selection) = prepaint.selection.take() {
            window.paint_quad(selection);
        }
        let line = prepaint.line.take().unwrap();
        line.paint(
            point(bounds.left() - prepaint.scroll_x, bounds.top()),
            window.line_height(),
            window,
            cx,
        )
        .unwrap();

        if focus_handle.is_focused(window)
            && let Some(cursor) = prepaint.cursor.take()
        {
            window.paint_quad(cursor);
        }

        self.input.update(cx, |input, _cx| {
            input.scroll_x = prepaint.scroll_x;
            input.last_layout = Some(line);
            input.last_bounds = Some(bounds);
        });
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let focused = self.focus_handle.is_focused(window);
        div()
            .flex()
            .flex_1()
            .items_center()
            .h(px(38.))
            .px_3()
            .rounded(px(8.))
            .bg(rgb(p.surface))
            .border_2()
            .border_color(rgb(if focused { p.focus } else { p.line }))
            .when(focused, |d| d.border_dashed())
            .when(self.disabled, |d| d.opacity(0.6))
            .key_context("CrowbarTextInput")
            .track_focus(&self.focus_handle)
            .cursor(CursorStyle::IBeam)
            .when(self.monospace, |d| d.font_family(FONT_MONO))
            .text_size(px(TEXT_LABEL))
            .line_height(px(20.))
            .text_color(rgb(p.text))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::submit))
            .on_action(cx.listener(Self::cancel))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .child(div().w_full().overflow_hidden().child(TextElement {
                input: cx.entity(),
            }))
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// Bind standard editing, clipboard, submit, and cancel keys for [`TextInput`].
pub fn bind_text_input_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, Some("CrowbarTextInput")),
        KeyBinding::new("delete", Delete, Some("CrowbarTextInput")),
        KeyBinding::new("left", Left, Some("CrowbarTextInput")),
        KeyBinding::new("right", Right, Some("CrowbarTextInput")),
        KeyBinding::new("shift-left", SelectLeft, Some("CrowbarTextInput")),
        KeyBinding::new("shift-right", SelectRight, Some("CrowbarTextInput")),
        KeyBinding::new("ctrl-a", SelectAll, Some("CrowbarTextInput")),
        KeyBinding::new("home", Home, Some("CrowbarTextInput")),
        KeyBinding::new("end", End, Some("CrowbarTextInput")),
        KeyBinding::new("ctrl-v", Paste, Some("CrowbarTextInput")),
        KeyBinding::new("ctrl-c", Copy, Some("CrowbarTextInput")),
        KeyBinding::new("ctrl-x", Cut, Some("CrowbarTextInput")),
        KeyBinding::new("enter", Submit, Some("CrowbarTextInput")),
        KeyBinding::new("escape", Cancel, Some("CrowbarTextInput")),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masked_input_maps_display_offsets_across_multibyte_utf8() {
        let mut input = TextInputState::new_masked("Passphrase", 63);
        assert!(input.replace_text_in_range(None, "aé🙂z"));
        assert_eq!(input.text(), "aé🙂z");
        assert_eq!(input.display_text(), "••••");

        // Each character maps to 3 bytes of '•' in display space.
        assert_eq!(input.content_to_display_offset(0), 0);
        assert_eq!(input.content_to_display_offset(1), 3); // after 'a'
        assert_eq!(input.content_to_display_offset(3), 6); // after 'é' (2 bytes)
        assert_eq!(input.content_to_display_offset(7), 9); // after '🙂' (4 bytes)
        assert_eq!(input.content_to_display_offset(8), 12); // after 'z'

        // Reverse mapping from display byte offsets returns exact content byte boundaries.
        assert_eq!(input.display_to_content_offset(0), 0);
        assert_eq!(input.display_to_content_offset(3), 1);
        assert_eq!(input.display_to_content_offset(6), 3);
        assert_eq!(input.display_to_content_offset(9), 7);
        assert_eq!(input.display_to_content_offset(12), 8);

        // Reveal switches to unmasked identity mapping without losing text.
        input.set_masked(false);
        assert_eq!(input.display_text(), "aé🙂z");
        assert_eq!(input.content_to_display_offset(7), 7);
        assert_eq!(input.display_to_content_offset(7), 7);
    }

    #[test]
    fn masked_input_supports_paste_selection_and_blocks_copy_while_masked() {
        let mut input = TextInputState::new_masked("Type passphrase…", 63);
        assert!(input.paste_text("hunter2\r\n"));
        assert_eq!(input.text(), "hunter2");

        input.select_all();
        assert_eq!(input.copy_selection(), None, "copy must be suppressed while masked");
        assert_eq!(input.cut_selection(), None, "cut must be suppressed while masked");

        // Replacing selection via paste works even while masked.
        assert!(input.paste_text("secret-pass"));
        assert_eq!(input.text(), "secret-pass");

        // Cursor navigation and deletion work cleanly.
        input.home();
        input.right();
        input.select_right();
        assert!(input.backspace());
        assert_eq!(input.text(), "scret-pass");

        // Revealing keeps copy/cut blocked on sensitive inputs, and keeps newline stripping on paste.
        input.set_masked(false);
        input.select_all();
        assert_eq!(
            input.copy_selection(),
            None,
            "sensitive input must still block copy while revealed"
        );
        assert_eq!(
            input.cut_selection(),
            None,
            "sensitive input must still block cut while revealed"
        );
        assert!(input.paste_text("new\nkey"));
        assert_eq!(input.text(), "newkey");

        // Regular (non-sensitive) input allows copy/cut normally.
        let mut plain = TextInputState::new("Search", 64);
        assert!(plain.paste_text("hello\nworld"));
        assert_eq!(plain.text(), "hello world");
        plain.select_all();
        assert_eq!(plain.copy_selection().as_deref(), Some("hello world"));
        assert_eq!(plain.cut_selection().as_deref(), Some("hello world"));
        assert!(plain.is_empty());
    }

    #[test]
    fn enforces_max_len_and_ime_marked_composition() {
        let mut input = TextInputState::new_masked("Passphrase", 8);
        assert!(input.replace_and_mark_text_in_range(None, "abc", None));
        assert!(input.is_composing());
        assert_eq!(input.marked_display_range(), Some(0..9));

        // Commit IME composition replaces the marked range.
        assert!(input.replace_text_in_range(None, "1234"));
        assert!(!input.is_composing());
        assert_eq!(input.text(), "1234");

        // Exceeding max_len is rejected without mutating existing content.
        assert!(!input.paste_text("56789"));
        assert_eq!(input.text(), "1234");

        // Exact max_len fits.
        assert!(input.paste_text("5678"));
        assert_eq!(input.text(), "12345678");

        // Rejected IME commit that exceeds max_len rolls back the uncommitted marked span
        // and reports a change so the view repaints and clears composition mode.
        let mut ime = TextInputState::new_masked("Passphrase", 6);
        assert!(ime.replace_text_in_range(None, "abcd"));
        assert!(ime.replace_and_mark_text_in_range(None, "ef", None));
        assert!(ime.is_composing());
        assert!(ime.replace_text_in_range(None, "efgh"));
        assert!(
            !ime.is_composing(),
            "rejected IME commit must clear marked_range"
        );
        assert_eq!(
            ime.text(),
            "abcd",
            "rejected IME commit must roll back uncommitted preedit text"
        );
        assert_eq!(ime.selected_range(), 4..4);

        // Explicit cursor/selection movement clears active marked_range.
        assert!(ime.replace_and_mark_text_in_range(Some(2..4), "xy", None));
        assert!(ime.is_composing());
        ime.move_to(0);
        assert!(!ime.is_composing());

        let taken = input.take_text();
        assert_eq!(taken, "12345678");
        assert!(input.is_empty());
    }

    #[test]
    fn filters_control_characters_and_preserves_selection_on_noop_input() {
        let mut input = TextInputState::new_masked("Passphrase", 63);
        assert!(!input.replace_text_in_range(None, "\x00\x1b\t\n"));
        assert!(input.is_empty());

        assert!(input.replace_text_in_range(None, "ab\tcd\x07"));
        assert_eq!(input.text(), "abcd");

        // Control-char-only input or newline-only paste must NOT delete an active selection.
        input.select_all();
        assert!(!input.replace_text_in_range(None, "\t\r\n\x1b"));
        assert_eq!(input.text(), "abcd");
        assert!(!input.paste_text("\r\n\n"));
        assert_eq!(input.text(), "abcd");

        input.end();
        assert!(input.replace_and_mark_text_in_range(None, "e\nf", None));
        assert_eq!(input.text(), "abcdef");

        // set_text also filters control characters and Debug redacts sensitive content.
        input.set_text("top\nsecret\x07");
        assert_eq!(input.text(), "topsecret");
        let dbg = format!("{input:?}");
        assert!(!dbg.contains("topsecret"), "Debug must redact sensitive content: {dbg}");
        assert!(dbg.contains("<redacted>"));
    }
}
