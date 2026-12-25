// SPDX-License-Identifier: MIT AND Apache-2.0

use super::{Input, TextInput};
use crate::TextBuffer;
use gpui::{Bounds, Context, EntityInputHandler, Pixels, UTF16Selection, Window, point, px};
use std::ops::Range;

/// Returns the text of `state` in `range_utf16` and writes the resolved UTF-16
/// range to `actual_range`.
pub fn text_for_range(
    state: &TextBuffer,
    range_utf16: &Range<usize>,
    actual_range: &mut Option<Range<usize>>,
) -> Option<String> {
    let range = state.range_from_utf16(range_utf16);
    actual_range.replace(state.range_to_utf16(&range));
    Some(state.text()[range].to_string())
}

/// Returns the current selection of `state` in UTF-16 code units.
pub fn selected_text_range(state: &TextBuffer) -> Option<UTF16Selection> {
    Some(UTF16Selection {
        range: state.range_to_utf16(&state.selected_range()),
        reversed: state.selection_reversed(),
    })
}

/// Returns the active IME composition range of `state` in UTF-16 code units.
pub fn marked_text_range(state: &TextBuffer) -> Option<Range<usize>> {
    state.marked_range().as_ref().map(|r| state.range_to_utf16(r))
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
        text_for_range(&self.state, &range_utf16, actual_range)
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        selected_text_range(&self.state)
    }

    fn marked_text_range(&self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<Range<usize>> {
        marked_text_range(&self.state)
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.state.is_composing() {
            self.state.unmark_text();
            self.edited(Input::Finished, cx);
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
            self.edited(
                if new_text.chars().nth(1).is_some() {
                    Input::Finished
                } else {
                    Input::Typing
                },
                cx,
            );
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
            self.edited(Input::Typing, cx);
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
        let (start, end) = (
            last_layout.shown(disp_start, self.scroll),
            last_layout.shown(disp_end, self.scroll),
        );
        let (left, right) = if end.y > start.y {
            (px(0.), bounds.size.width)
        } else {
            (start.x, end.x)
        };
        Some(Bounds::from_corners(
            bounds.origin + point(left, start.y),
            bounds.origin + point(right, end.y + last_layout.height()),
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
        let disp_idx = last_layout.closest(point - bounds.origin + self.scroll);
        let utf8_index = self.state.display_to_content_offset(disp_idx);
        Some(self.state.offset_to_utf16(utf8_index))
    }
}
