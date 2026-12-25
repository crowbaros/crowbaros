// SPDX-License-Identifier: MIT AND Apache-2.0
//! Shared GPUI text input for one line of text, which can wrap to several rows, backed by [`TextBuffer`], with clipboard,
//! IME composition, grapheme-cluster navigation, optional masking, best-effort secret
//! zeroization, and configurable [`TextInputStyle`] (bordered form field or bare inline input).
//!
//! Adapted from GPUI 0.2.2 `examples/input.rs` (Copyright Zed Industries, Apache-2.0).

mod element;
pub mod ime;
mod rows;
#[cfg(test)]
mod tests;

use std::ops::Range;

use crowbar_spelling::{IgnoredWords, prose::Prose};
use gpui::{
    App, Bounds, ClipboardItem, Context, Deferred, Entity, FocusHandle, Focusable, KeyBinding, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, Window, actions, point,
};

use rows::Rows;

use crate::{
    TextBuffer, UiPalette,
    spelling::{EditAction, EditMenu, Input, MenuHost, WordAt, Writing, WritingField},
};

actions!(
    crowbar_text_input,
    [
        Backspace,
        Delete,
        Left,
        Right,
        SelectLeft,
        SelectRight,
        Up,
        Down,
        SelectUp,
        SelectDown,
        SelectAll,
        Home,
        End,
        Paste,
        Cut,
        Copy,
        Submit,
        Cancel,
        OpenEditing,
        UndoCorrection,
        RedoCorrection,
    ]
);

/// Events emitted by [`TextInput`] to its owning view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextInputEvent {
    Changed,
    Submit,
    Cancel,
}

/// Visual chrome mode for [`TextInput`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextInputStyle {
    /// Standard 38px CrowbarOS form field (`rounded(8px)`, `surface` fill, `border_2` with
    /// dashed focus ring, 13px label text).
    #[default]
    Field,
    /// Borderless inline text input that inherits container chrome (used inside search bars,
    /// header path prompts, inline rename bars, and the Shell launcher/picker).
    Bare,
}

/// Single-line GPUI text input supporting IME composition, clipboard
/// paste, cursor/selection movement, masked password entry, and Field/Bare chrome.
pub struct TextInput {
    pub palette: UiPalette,
    pub(super) focus_handle: FocusHandle,
    pub(super) state: TextBuffer,
    writing: Option<Box<Writing>>,
    rows: Option<usize>,
    last_layout: Option<Rows>,
    pub(super) last_bounds: Option<Bounds<Pixels>>,
    pub(super) is_selecting: bool,
    pub(super) scroll: Point<Pixels>,
    pub(super) disabled: bool,
    pub(super) monospace: bool,
    pub(super) style: TextInputStyle,
    pub(super) text_size_px: Option<f32>,
    pub(super) line_height_px: Option<f32>,
    pub(super) inner_height_px: Option<f32>,
    pub(super) inner_padding_px: Option<f32>,
    pub(super) emit_submit_cancel: bool,
    pub(super) aria_label: Option<SharedString>,
}

impl gpui::EventEmitter<TextInputEvent> for TextInput {}

impl TextInput {
    pub fn new(placeholder: impl Into<String>, max_len: usize, cx: &mut Context<Self>) -> Self {
        Self {
            palette: UiPalette::default(),
            focus_handle: cx.focus_handle().tab_stop(true),
            state: TextBuffer::new(placeholder, max_len),
            writing: None,
            rows: None,
            last_layout: None,
            last_bounds: None,
            is_selecting: false,
            scroll: Point::default(),
            disabled: false,
            monospace: false,
            style: TextInputStyle::Field,
            text_size_px: None,
            line_height_px: None,
            inner_height_px: None,
            inner_padding_px: None,
            emit_submit_cancel: true,
            aria_label: None,
        }
    }

    pub fn new_masked(placeholder: impl Into<String>, max_len: usize, cx: &mut Context<Self>) -> Self {
        Self {
            palette: UiPalette::default(),
            focus_handle: cx.focus_handle().tab_stop(true),
            state: TextBuffer::new_masked(placeholder, max_len),
            writing: None,
            rows: None,
            last_layout: None,
            last_bounds: None,
            is_selecting: false,
            scroll: Point::default(),
            disabled: false,
            monospace: true,
            style: TextInputStyle::Field,
            text_size_px: None,
            line_height_px: None,
            inner_height_px: None,
            inner_padding_px: None,
            emit_submit_cancel: true,
            aria_label: None,
        }
    }

    pub fn with_style(mut self, style: TextInputStyle) -> Self {
        self.style = style;
        self
    }

    pub fn with_text_size(mut self, size_px: f32) -> Self {
        self.text_size_px = Some(size_px);
        self
    }

    pub fn with_line_height(mut self, height_px: f32) -> Self {
        self.line_height_px = Some(height_px);
        self
    }

    /// Wrap the text instead of scrolling it sideways. The field grows up to this many rows and then
    /// scrolls. Line breaks still become spaces.
    pub fn with_wrapping(mut self, rows: usize) -> Self {
        self.rows = Some(rows.max(1));
        self
    }

    pub fn with_inner_height(mut self, height_px: f32) -> Self {
        self.inner_height_px = Some(height_px);
        self
    }

    pub fn with_inner_padding(mut self, pad_px: f32) -> Self {
        self.inner_padding_px = Some(pad_px);
        self
    }

    pub fn with_tab_stop(mut self, tab_stop: bool) -> Self {
        self.focus_handle = self.focus_handle.tab_stop(tab_stop);
        self
    }

    /// Control whether `enter`/`escape` are captured by this input as [`TextInputEvent::Submit`]
    /// and [`TextInputEvent::Cancel`] (default `true`). Disable when a parent key context owns
    /// `enter` and `escape` (e.g. a launcher or popup list).
    pub fn with_submit_cancel_keys(mut self, enabled: bool) -> Self {
        self.emit_submit_cancel = enabled;
        self
    }

    pub fn set_palette(&mut self, palette: UiPalette) {
        self.palette = palette;
    }

    pub fn set_disabled(&mut self, disabled: bool) {
        self.disabled = disabled;
        if disabled {
            self.writing = None;
        }
    }

    pub fn set_monospace(&mut self, monospace: bool) {
        self.monospace = monospace;
    }

    /// Sets the accessible label reported to assistive technology (and Fulcrum's tree).
    pub fn with_aria_label(mut self, label: impl Into<SharedString>) -> Self {
        self.aria_label = Some(label.into());
        self
    }

    /// Names the field again when what it searches or edits changes.
    pub fn set_aria_label(&mut self, label: impl Into<SharedString>) {
        self.aria_label = Some(label.into());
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

    pub fn set_placeholder(&mut self, placeholder: impl Into<String>, cx: &mut Context<Self>) {
        self.state.set_placeholder(placeholder);
        self.drop_cached_layout();
        cx.notify();
    }

    pub fn set_masked(&mut self, masked: bool, cx: &mut Context<Self>) {
        self.state.set_masked(masked);
        if masked {
            self.writing = None;
        }
        self.drop_cached_layout();
        self.scroll = Point::default();
        cx.notify();
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        let was_empty = self.state.is_empty();
        self.state.clear();
        self.recheck(Input::Finished, cx);
        self.is_selecting = false;
        self.drop_cached_layout();
        self.scroll = Point::default();
        if !was_empty {
            cx.emit(TextInputEvent::Changed);
        }
        cx.notify();
    }

    pub fn take_text(&mut self, cx: &mut Context<Self>) -> String {
        let taken = self.state.take_text();
        self.drop_cached_layout();
        self.scroll = Point::default();
        self.edited(Input::Finished, cx);
        taken
    }

    pub fn set_text(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.state.set_text(text);
        self.drop_cached_layout();
        self.scroll = Point::default();
        self.edited(Input::Finished, cx);
    }

    pub fn set_text_selected(&mut self, text: impl Into<String>, select_range: Range<usize>, cx: &mut Context<Self>) {
        self.state.set_text_selected(text, select_range);
        self.drop_cached_layout();
        self.scroll = Point::default();
        self.edited(Input::Finished, cx);
    }

    pub(super) fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        self.state.left();
        self.moved(cx);
    }

    pub(super) fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        self.state.right();
        self.moved(cx);
    }

    pub(super) fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.state.select_left();
        self.moved(cx);
    }

    pub(super) fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.state.select_right();
        self.moved(cx);
    }

    fn beside(&self, down: bool) -> Option<usize> {
        let caret = self.state.cursor_display_offset();
        let next = self.last_layout.as_ref()?.beside(caret, down);
        Some(self.state.display_to_content_offset(next))
    }

    pub(super) fn step(&mut self, down: bool, select: bool, cx: &mut Context<Self>) {
        if let Some(next) = self.beside(down) {
            if select {
                self.state.select_to(next);
            } else {
                self.state.move_to(next);
            }
            self.moved(cx);
        }
    }

    pub(super) fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.state.select_all();
        self.moved(cx);
    }

    pub(super) fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        self.state.home();
        self.moved(cx);
    }

    pub(super) fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        self.state.end();
        self.moved(cx);
    }

    pub(super) fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        if self.disabled {
            return;
        }
        if self.state.backspace() {
            self.edited(Input::Typing, cx);
        }
    }

    pub(super) fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        if self.disabled {
            return;
        }
        if self.state.delete() {
            self.edited(Input::Typing, cx);
        }
    }

    pub(super) fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if self.has_edit_menu() {
            self.moved(cx);
        }
        if self.disabled {
            return;
        }
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text())
            && self.state.paste_text(&text)
        {
            self.edited(Input::Finished, cx);
        }
    }

    pub(super) fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if self.has_edit_menu() {
            self.moved(cx);
        }
        if let Some(text) = self.state.copy_selection() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    pub(super) fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        if self.has_edit_menu() {
            self.moved(cx);
        }
        if self.disabled {
            return;
        }
        if let Some(text) = self.state.cut_selection() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.edited(Input::Typing, cx);
        }
    }

    pub(super) fn submit(&mut self, _: &Submit, _: &mut Window, cx: &mut Context<Self>) {
        if self.disabled || self.state.is_composing() {
            return;
        }
        cx.emit(TextInputEvent::Submit);
    }

    pub(super) fn cancel(&mut self, _: &Cancel, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(TextInputEvent::Cancel);
    }

    pub(super) fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.disabled {
            return;
        }
        window.focus(&self.focus_handle, cx);
        self.is_selecting = true;
        let offset = self.index_for_mouse_position(event.position);
        if event.modifiers.shift {
            self.state.select_to(offset);
        } else {
            self.state.move_to(offset);
        }
        self.moved(cx);
    }

    pub(super) fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    pub(super) fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.disabled {
            return;
        }
        if self.is_selecting {
            let offset = self.index_for_mouse_position(event.position);
            self.state.select_to(offset);
            self.moved(cx);
        }
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        if self.state.is_empty() {
            return 0;
        }
        let (Some(bounds), Some(line)) = (self.last_bounds.as_ref(), self.last_layout.as_ref()) else {
            return 0;
        };
        if position.y < bounds.top() {
            return 0;
        }
        if position.y > bounds.bottom() {
            return self.state.text().len();
        }
        let display_idx = line.closest(position - bounds.origin + self.scroll);
        self.state.display_to_content_offset(display_idx)
    }

    /// Opt in to plain prose for one edit. A new edit has its own history and exceptions.
    pub fn begin_writing(&mut self, cx: &mut Context<Self>) {
        if self.disabled || self.state.is_sensitive() {
            return;
        }
        self.writing
            .get_or_insert_default()
            .enable(&self.state, |_| Some(Prose::Plain), IgnoredWords::default(), cx);
    }

    /// Dismiss choices and release this edit's temporary exceptions and subscriptions.
    pub fn end_writing(&mut self, cx: &mut Context<Self>) {
        if self.writing.take().is_some() {
            cx.notify();
        }
    }

    pub fn has_edit_menu(&self) -> bool {
        self.writing.as_ref().is_some_and(|writing| writing.menu.is_some())
    }

    /// Attach this overlay to the window root while this input is visible.
    pub fn editing_overlay(entity: &Entity<Self>, window: &Window, cx: &App) -> Option<Deferred> {
        let input = entity.read(cx);
        let menu = input.writing.as_ref()?.menu.as_ref()?;
        Some(menu.overlay(entity, input.palette, window))
    }

    fn recheck(&mut self, kind: Input, cx: &mut Context<Self>) {
        if let Some(writing) = &mut self.writing {
            writing.changed(&self.state, kind, cx);
        }
    }

    fn edited(&mut self, kind: Input, cx: &mut Context<Self>) {
        self.recheck(kind, cx);
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    fn moved(&mut self, cx: &mut Context<Self>) {
        if let Some(writing) = &mut self.writing {
            writing.moved();
        }
        cx.notify();
    }

    fn history(&mut self, redo: bool, cx: &mut Context<Self>) {
        if let Some(writing) = &mut self.writing
            && writing.undo(&mut self.state, redo, cx)
        {
            cx.emit(TextInputEvent::Changed);
            cx.notify();
        } else {
            cx.propagate();
        }
    }

    fn on_right_click(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        window.focus(&self.focus_handle, cx);
        let offset = self
            .last_bounds
            .and_then(|bounds| bounds.localize(&event.position))
            .and_then(|local| self.last_layout.as_ref()?.under(local + self.scroll));
        self.open_at(offset.map(WordAt::Character), event.position, cx);
    }

    fn open_editing(&mut self, _: &OpenEditing, _: &mut Window, cx: &mut Context<Self>) {
        let (Some(bounds), Some(line)) = (self.last_bounds, &self.last_layout) else {
            return;
        };
        let caret = self.state.cursor_offset();
        let at = bounds.origin + line.shown(caret, self.scroll);
        let below = if self.rows.is_some() {
            at.y + line.height()
        } else {
            bounds.bottom()
        };
        self.open_at(Some(WordAt::Caret(caret)), point(at.x, below), cx);
    }

    fn open_at(&mut self, at: Option<WordAt>, position: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some(writing) = &mut self.writing {
            let paste = crate::spelling::Editing::can_paste_text(cx);
            writing.open(&self.state, at, position, paste, cx);
        }
    }
}

impl WritingField for TextInput {
    fn writing(&mut self) -> Option<(&mut Writing, &mut TextBuffer)> {
        Some((self.writing.as_deref_mut()?, &mut self.state))
    }
}

impl MenuHost for TextInput {
    fn edit_menu(&mut self) -> Option<&mut EditMenu> {
        self.writing.as_mut()?.menu.as_mut()
    }

    fn dismiss_edit_menu(&mut self) {
        if let Some(writing) = &mut self.writing {
            writing.menu = None;
        }
    }

    fn apply_edit(&mut self, action: EditAction, window: &mut Window, cx: &mut Context<Self>) {
        let Some(writing) = &mut self.writing else { return };
        match action {
            EditAction::Replace(word, text) => {
                if writing.correct(&mut self.state, word, text, cx) {
                    cx.emit(TextInputEvent::Changed);
                    cx.notify();
                }
            }
            EditAction::Ignore => writing.refresh(&self.state, cx),
            EditAction::Cut => self.cut(&Cut, window, cx),
            EditAction::Copy => self.copy(&Copy, window, cx),
            EditAction::Paste => self.paste(&Paste, window, cx),
            EditAction::SelectAll => self.select_all(&SelectAll, window, cx),
        }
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
        KeyBinding::new("shift-f10", OpenEditing, Some("WritingInput")),
        KeyBinding::new("menu", OpenEditing, Some("WritingInput")),
        KeyBinding::new("ctrl-z", UndoCorrection, Some("WritingInput")),
        KeyBinding::new("ctrl-shift-z", RedoCorrection, Some("WritingInput")),
        KeyBinding::new("backspace", Backspace, Some("CrowbarTextInput")),
        KeyBinding::new("delete", Delete, Some("CrowbarTextInput")),
        KeyBinding::new("left", Left, Some("CrowbarTextInput")),
        KeyBinding::new("right", Right, Some("CrowbarTextInput")),
        KeyBinding::new("shift-left", SelectLeft, Some("CrowbarTextInput")),
        KeyBinding::new("shift-right", SelectRight, Some("CrowbarTextInput")),
        KeyBinding::new("up", Up, Some("CrowbarTextRows")),
        KeyBinding::new("down", Down, Some("CrowbarTextRows")),
        KeyBinding::new("shift-up", SelectUp, Some("CrowbarTextRows")),
        KeyBinding::new("shift-down", SelectDown, Some("CrowbarTextRows")),
        KeyBinding::new("ctrl-a", SelectAll, Some("CrowbarTextInput")),
        KeyBinding::new("home", Home, Some("CrowbarTextInput")),
        KeyBinding::new("end", End, Some("CrowbarTextInput")),
        KeyBinding::new("ctrl-v", Paste, Some("CrowbarTextInput")),
        KeyBinding::new("ctrl-c", Copy, Some("CrowbarTextInput")),
        KeyBinding::new("ctrl-x", Cut, Some("CrowbarTextInput")),
        KeyBinding::new("enter", Submit, Some("CrowbarTextInputSubmit")),
        KeyBinding::new("escape", Cancel, Some("CrowbarTextInputSubmit")),
    ]);
}
