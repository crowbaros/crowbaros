// SPDX-License-Identifier: MIT AND Apache-2.0

use super::{TextInput, TextInputEvent};
use gpui::{Bounds, Context, EntityInputHandler, Pixels, UTF16Selection, Window, point};
use std::ops::Range;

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
