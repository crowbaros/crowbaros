// SPDX-License-Identifier: MIT AND Apache-2.0
//! Shared single-line GPUI text input backed by [`TextBuffer`], with clipboard,
//! IME composition, grapheme-cluster navigation, optional masking, best-effort secret
//! zeroization, and configurable [`TextInputStyle`] (bordered form field or bare inline input).
//!
//! Adapted from GPUI 0.2.2 `examples/input.rs` (Copyright Zed Industries, Apache-2.0).

use std::ops::Range;

use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, Element, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, GlobalElementId, Hsla, IntoElement, KeyBinding, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point, Render, Role, ShapedLine,
    SharedString, Style, TextRun, UTF16Selection, UnderlineStyle, Window, actions, div, fill, point, prelude::*, px,
    relative, rgb, rgba, size,
};

use crate::{FONT_MONO, TEXT_LABEL, TextBuffer, UiPalette};

/// Backwards-compatible alias for single-line [`TextBuffer`] state.
pub type TextInputState = TextBuffer;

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
    focus_handle: FocusHandle,
    state: TextBuffer,
    last_layout: Option<ShapedLine>,
    last_bounds: Option<Bounds<Pixels>>,
    is_selecting: bool,
    scroll_x: Pixels,
    disabled: bool,
    monospace: bool,
    style: TextInputStyle,
    text_size_px: Option<f32>,
    line_height_px: Option<f32>,
    inner_height_px: Option<f32>,
    inner_padding_px: Option<f32>,
    emit_submit_cancel: bool,
    aria_label: Option<SharedString>,
}

impl EventEmitter<TextInputEvent> for TextInput {}

impl TextInput {
    pub fn new(placeholder: impl Into<String>, max_len: usize, cx: &mut Context<Self>) -> Self {
        Self {
            palette: UiPalette::default(),
            focus_handle: cx.focus_handle().tab_stop(true),
            state: TextBuffer::new(placeholder, max_len),
            last_layout: None,
            last_bounds: None,
            is_selecting: false,
            scroll_x: px(0.),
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
            last_layout: None,
            last_bounds: None,
            is_selecting: false,
            scroll_x: px(0.),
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

    pub fn set_style(&mut self, style: TextInputStyle) {
        self.style = style;
    }

    pub fn with_text_size(mut self, size_px: f32) -> Self {
        self.text_size_px = Some(size_px);
        self
    }

    pub fn with_line_height(mut self, height_px: f32) -> Self {
        self.line_height_px = Some(height_px);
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
    }

    pub fn set_monospace(&mut self, monospace: bool) {
        self.monospace = monospace;
    }

    /// Sets the accessible label reported to assistive technology (and Fulcrum's tree).
    pub fn with_aria_label(mut self, label: impl Into<SharedString>) -> Self {
        self.aria_label = Some(label.into());
        self
    }

    /// Updates the accessible label reported to assistive technology.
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

    pub fn set_text_selected(&mut self, text: impl Into<String>, select_range: Range<usize>, cx: &mut Context<Self>) {
        self.state.set_text_selected(text, select_range);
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
        window.focus(&self.focus_handle, cx);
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
        let (Some(bounds), Some(line)) = (self.last_bounds.as_ref(), self.last_layout.as_ref()) else {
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

    fn marked_text_range(&self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<Range<usize>> {
        self.state.marked_range().as_ref().map(|r| self.state.range_to_utf16(r))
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
        let runs = if !is_empty && let Some(marked_range) = input.state.marked_display_range() {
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
        let line = window.text_system().shape_line(display_text, font_size, &runs, None);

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
        window.handle_input(&focus_handle, ElementInputHandler::new(bounds, self.input.clone()), cx);
        if let Some(selection) = prepaint.selection.take() {
            window.paint_quad(selection);
        }
        let line = prepaint.line.take().unwrap();
        line.paint(
            point(bounds.left() - prepaint.scroll_x, bounds.top()),
            window.line_height(),
            gpui::TextAlign::Left,
            None,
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
        let key_ctx = if self.emit_submit_cancel {
            "CrowbarTextInput CrowbarTextInputSubmit"
        } else {
            "CrowbarTextInput"
        };

        let masked = self.is_masked();
        let placeholder = self.state.placeholder().to_string();
        let accessible_name: SharedString =
            self.aria_label
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| {
                    let fallback = placeholder.trim().trim_end_matches(['…', '.']).trim();
                    if !fallback.is_empty() {
                        fallback.to_string().into()
                    } else if masked {
                        "Password".into()
                    } else {
                        "Text input".into()
                    }
                });
        let exposed_text = (!masked).then(|| self.state.text().to_string());

        let mut root = div()
            .id(("crowbar-text-input", cx.entity_id()))
            .role(if masked { Role::PasswordInput } else { Role::TextInput })
            .aria_label(accessible_name)
            .aria_disabled(self.disabled)
            .when(!placeholder.is_empty(), |d| d.aria_placeholder(placeholder))
            .when_some(exposed_text, |d, text| {
                let run_text = text.clone();
                d.aria_value(text).a11y_synthetic_children(move |builder| {
                    let run_id = builder.synthetic_node_id("text-run");
                    let mut run = gpui::accesskit::Node::new(Role::TextRun);
                    let char_lengths: Vec<u8> = run_text.chars().map(|c| c.len_utf8() as u8).collect();
                    run.set_value(run_text);
                    run.set_character_lengths(char_lengths);
                    builder.push_child(run_id, run);
                })
            })
            .flex()
            .flex_1();
        match self.style {
            TextInputStyle::Field => {
                root = root
                    .items_center()
                    .h(px(38.))
                    .px_3()
                    .rounded(px(8.))
                    .bg(rgb(p.surface))
                    .border_2()
                    .border_color(rgb(if focused { p.focus } else { p.line }))
                    .when(focused, |d| d.border_dashed())
                    .text_size(px(self.text_size_px.unwrap_or(TEXT_LABEL)))
                    .line_height(px(self.line_height_px.unwrap_or(20.)));
            }
            TextInputStyle::Bare => {
                root = root
                    .items_center()
                    .when_some(self.text_size_px, |d, s| d.text_size(px(s)))
                    .when_some(self.line_height_px, |d, h| d.line_height(px(h)));
            }
        }

        let inner = div()
            .w_full()
            .when_some(self.inner_height_px, |d, h| d.h(px(h)))
            .when_some(self.inner_padding_px, |d, pad| d.p(px(pad)))
            .overflow_hidden()
            .child(TextElement { input: cx.entity() });

        root.when(self.disabled, |d| d.opacity(0.6))
            .key_context(key_ctx)
            .track_focus(&self.focus_handle)
            .cursor(CursorStyle::IBeam)
            .when(self.monospace, |d| d.font_family(FONT_MONO))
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
            .when(self.emit_submit_cancel, |d| {
                d.on_action(cx.listener(Self::submit))
                    .on_action(cx.listener(Self::cancel))
            })
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .child(inner)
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
        KeyBinding::new("enter", Submit, Some("CrowbarTextInputSubmit")),
        KeyBinding::new("escape", Cancel, Some("CrowbarTextInputSubmit")),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext};
    use std::{cell::RefCell, rc::Rc};

    actions!(text_input_test_parent, [ParentEnter, ParentEscape]);

    struct Host {
        input: Entity<TextInput>,
        parent_enters: Rc<RefCell<usize>>,
        parent_escapes: Rc<RefCell<usize>>,
        _sub: gpui::Subscription,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let enters = self.parent_enters.clone();
            let escapes = self.parent_escapes.clone();
            div()
                .key_context("TestParent")
                .on_action(move |_: &ParentEnter, _, _| *enters.borrow_mut() += 1)
                .on_action(move |_: &ParentEscape, _, _| *escapes.borrow_mut() += 1)
                .child(self.input.clone())
        }
    }

    #[gpui::test]
    fn text_input_emits_submit_and_cancel_and_honors_parent_key_delegation(cx: &mut TestAppContext) {
        cx.update(|cx| {
            bind_text_input_keys(cx);
            cx.bind_keys([
                KeyBinding::new("enter", ParentEnter, Some("TestParent")),
                KeyBinding::new("escape", ParentEscape, Some("TestParent")),
            ]);
        });

        let events = Rc::new(RefCell::new(Vec::new()));
        let parent_enters = Rc::new(RefCell::new(0usize));
        let parent_escapes = Rc::new(RefCell::new(0usize));

        let enters_ref = parent_enters.clone();
        let escapes_ref = parent_escapes.clone();
        let ev = events.clone();
        let (view, cx): (Entity<Host>, &mut VisualTestContext) = cx.add_window_view(|_, cx| {
            let input = cx.new(|cx| TextInput::new("Search…", 64, cx));
            let _sub = cx.subscribe(&input, move |_, _, event: &TextInputEvent, _| {
                ev.borrow_mut().push(*event);
            });
            Host {
                input,
                parent_enters: enters_ref,
                parent_escapes: escapes_ref,
                _sub,
            }
        });

        cx.update(|window, cx| {
            let handle = view.read(cx).input.focus_handle(cx);
            window.focus(&handle, cx);
        });
        cx.run_until_parked();

        // Standard Field mode captures enter/escape and emits Submit/Cancel.
        cx.simulate_keystrokes("enter escape");
        cx.run_until_parked();
        assert_eq!(*events.borrow(), vec![TextInputEvent::Submit, TextInputEvent::Cancel]);
        assert_eq!(*parent_enters.borrow(), 0);
        assert_eq!(*parent_escapes.borrow(), 0);
    }

    #[gpui::test]
    fn bare_text_input_without_submit_cancel_lets_parent_handle_enter_and_escape(cx: &mut TestAppContext) {
        cx.update(|cx| {
            bind_text_input_keys(cx);
            cx.bind_keys([
                KeyBinding::new("enter", ParentEnter, Some("TestParent")),
                KeyBinding::new("escape", ParentEscape, Some("TestParent")),
            ]);
        });

        let events = Rc::new(RefCell::new(Vec::new()));
        let parent_enters = Rc::new(RefCell::new(0usize));
        let parent_escapes = Rc::new(RefCell::new(0usize));

        let enters_ref = parent_enters.clone();
        let escapes_ref = parent_escapes.clone();
        let ev = events.clone();
        let (view, cx): (Entity<Host>, &mut VisualTestContext) = cx.add_window_view(|_, cx| {
            let input = cx.new(|cx| {
                TextInput::new("Search…", 64, cx)
                    .with_style(TextInputStyle::Bare)
                    .with_submit_cancel_keys(false)
            });
            let _sub = cx.subscribe(&input, move |_, _, event: &TextInputEvent, _| {
                ev.borrow_mut().push(*event);
            });
            Host {
                input,
                parent_enters: enters_ref,
                parent_escapes: escapes_ref,
                _sub,
            }
        });

        cx.update(|window, cx| {
            let input = view.read(cx).input.clone();
            input.update(cx, |i, cx| {
                i.set_placeholder("Filter…", cx);
                i.set_text_selected("report.pdf", 0..6, cx);
            });
            let handle = input.focus_handle(cx);
            window.focus(&handle, cx);
        });
        cx.run_until_parked();

        // Backspace deletes selected stem ("report"), leaving ".pdf".
        cx.simulate_keystrokes("backspace enter escape");
        cx.run_until_parked();

        let text = cx.read(|cx| view.read(cx).input.read(cx).text().to_string());
        assert_eq!(text, ".pdf");
        assert_eq!(*parent_enters.borrow(), 1);
        assert_eq!(*parent_escapes.borrow(), 1);
        assert!(
            !events
                .borrow()
                .iter()
                .any(|e| matches!(e, TextInputEvent::Submit | TextInputEvent::Cancel))
        );
    }
}
