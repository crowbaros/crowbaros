// SPDX-License-Identifier: MIT AND Apache-2.0
//! Pure-Rust text editing engine: UTF-8/UTF-16 offset conversion, grapheme-cluster navigation,
//! selection, IME marked-range composition, bounded edits, optional masking, and best-effort
//! secret zeroization.
//!
//! Zero GPUI dependencies — 100% unit-testable in-process and shared by both single-line
//! [`crate::TextInput`] and multiline editors such as the Shell's Agent drawer composer.

use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

pub(crate) const MASK_CHAR: char = '•';
pub(crate) const MASK_CHAR_BYTES: usize = MASK_CHAR.len_utf8();

/// Line-handling policy for [`TextBuffer`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextBufferMode {
    /// Single-line input: strips control characters (`\n`, `\r`, `\t`, etc.); paste turns line
    /// breaks into spaces (or removes them when sensitive/masked).
    SingleLine,
    /// Multiline input: normalizes `\r\n` and `\r` to `\n` and preserves `\n` and `\t` while
    /// stripping other control characters.
    MultiLine,
}

/// Behavior when an insertion or paste would exceed `max_len` bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverflowPolicy {
    /// Reject the entire edit without modifying the buffer (and roll back an active IME preedit).
    Reject,
    /// Truncate the incoming text at a UTF-8 character boundary so the resulting buffer fits
    /// within `max_len` bytes.
    Truncate,
}

fn zeroize_string(s: &mut String) {
    let mut bytes = std::mem::take(s).into_bytes();
    bytes.fill(0);
    std::hint::black_box(&bytes);
}

/// Pure editing, selection, IME, and masking state machine.
pub struct TextBuffer {
    content: String,
    placeholder: String,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    max_len: usize,
    mode: TextBufferMode,
    overflow: OverflowPolicy,
    masked: bool,
    sensitive: bool,
}

impl std::fmt::Debug for TextBuffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let content_view: &dyn std::fmt::Debug = if self.sensitive || self.masked {
            &"<redacted>"
        } else {
            &self.content
        };
        f.debug_struct("TextBuffer")
            .field("content", content_view)
            .field("placeholder", &self.placeholder)
            .field("selected_range", &self.selected_range)
            .field("selection_reversed", &self.selection_reversed)
            .field("marked_range", &self.marked_range)
            .field("max_len", &self.max_len)
            .field("mode", &self.mode)
            .field("overflow", &self.overflow)
            .field("masked", &self.masked)
            .field("sensitive", &self.sensitive)
            .finish()
    }
}

impl Drop for TextBuffer {
    fn drop(&mut self) {
        if self.sensitive || self.masked {
            zeroize_string(&mut self.content);
        }
    }
}

impl TextBuffer {
    /// Create a single-line text buffer that rejects edits exceeding `max_len` bytes.
    pub fn new(placeholder: impl Into<String>, max_len: usize) -> Self {
        Self {
            content: String::new(),
            placeholder: placeholder.into(),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            max_len,
            mode: TextBufferMode::SingleLine,
            overflow: OverflowPolicy::Reject,
            masked: false,
            sensitive: false,
        }
    }

    /// Create a masked, sensitive single-line text buffer (passphrases, passwords).
    pub fn new_masked(placeholder: impl Into<String>, max_len: usize) -> Self {
        let mut state = Self::new(placeholder, max_len);
        state.masked = true;
        state.sensitive = true;
        state
    }

    /// Create a multiline text buffer (preserving `\n`) with truncating `max_len` enforcement.
    pub fn new_multiline(placeholder: impl Into<String>, max_len: usize) -> Self {
        Self {
            content: String::new(),
            placeholder: placeholder.into(),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            max_len,
            mode: TextBufferMode::MultiLine,
            overflow: OverflowPolicy::Truncate,
            masked: false,
            sensitive: false,
        }
    }

    pub fn mode(&self) -> TextBufferMode {
        self.mode
    }

    pub fn overflow_policy(&self) -> OverflowPolicy {
        self.overflow
    }

    pub fn max_len(&self) -> usize {
        self.max_len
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

    /// Takes the current text out of the buffer and resets selection/IME state.
    pub fn take_text(&mut self) -> String {
        let taken = std::mem::take(&mut self.content);
        self.selected_range = 0..0;
        self.selection_reversed = false;
        self.marked_range = None;
        taken
    }

    fn sanitize(&self, raw: &str) -> String {
        match self.mode {
            TextBufferMode::SingleLine => raw.chars().filter(|c| !c.is_control()).collect(),
            TextBufferMode::MultiLine => {
                let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
                normalized
                    .chars()
                    .filter(|&c| c == '\n' || c == '\t' || !c.is_control())
                    .collect()
            }
        }
    }

    fn truncate_to_bytes(s: &mut String, limit: usize) {
        if s.len() > limit {
            let mut end = limit;
            while end > 0 && !s.is_char_boundary(end) {
                end -= 1;
            }
            s.truncate(end);
        }
    }

    /// Replace the buffer contents and place the caret at the end.
    pub fn set_text(&mut self, text: impl Into<String>) {
        let mut raw = text.into();
        let mut next = self.sanitize(&raw);
        if self.sensitive || self.masked {
            zeroize_string(&mut raw);
        }
        Self::truncate_to_bytes(&mut next, self.max_len);
        if self.sensitive || self.masked {
            zeroize_string(&mut self.content);
        }
        let len = next.len();
        self.content = next;
        self.selected_range = len..len;
        self.selection_reversed = false;
        self.marked_range = None;
    }

    /// Replace the buffer contents and select `range` (clamped to valid UTF-8 boundaries).
    pub fn set_text_selected(&mut self, text: impl Into<String>, range: Range<usize>) {
        self.set_text(text);
        let start = self.clamp_char_boundary(range.start);
        let end = self.clamp_char_boundary(range.end).max(start);
        self.selected_range = start..end;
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
        self.marked_range
            .as_ref()
            .map(|r| self.content_to_display_offset(r.start)..self.content_to_display_offset(r.end))
    }

    pub fn cursor_display_offset(&self) -> usize {
        self.content_to_display_offset(self.cursor_offset())
    }

    pub fn move_to(&mut self, offset: usize) {
        let clamped = self.clamp_char_boundary(offset);
        self.selected_range = clamped..clamped;
        self.selection_reversed = false;
        if self.mode == TextBufferMode::SingleLine {
            self.marked_range = None;
        }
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
        if self.mode == TextBufferMode::SingleLine {
            self.marked_range = None;
        }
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
        if self.mode == TextBufferMode::SingleLine {
            self.marked_range = None;
        }
    }

    pub fn home(&mut self) {
        self.move_to(0);
    }

    pub fn end(&mut self) {
        self.move_to(self.content.len());
    }

    pub fn backspace(&mut self) -> bool {
        if self.selected_range.is_empty() && self.marked_range.is_none() {
            let prev = self.previous_boundary(self.cursor_offset());
            if prev == self.cursor_offset() {
                return false;
            }
            self.select_to(prev);
        }
        self.replace_text_in_range(None, "")
    }

    pub fn delete(&mut self) -> bool {
        if self.selected_range.is_empty() && self.marked_range.is_none() {
            let next = self.next_boundary(self.cursor_offset());
            if next == self.cursor_offset() {
                return false;
            }
            self.select_to(next);
        }
        self.replace_text_in_range(None, "")
    }

    /// Insert a literal newline in [`TextBufferMode::MultiLine`] mode. Returns `false` in
    /// single-line mode or when `max_len` prevents insertion.
    pub fn insert_newline(&mut self) -> bool {
        if self.mode != TextBufferMode::MultiLine {
            return false;
        }
        self.replace_text_in_range(None, "\n")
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

    /// Inserts pasted clipboard text after mode-appropriate sanitization.
    /// - Single-line sensitive/masked: strips `\r` and `\n`.
    /// - Single-line regular: replaces line breaks with spaces.
    /// - Multiline: normalizes `\r\n` and `\r` to `\n`.
    pub fn paste_text(&mut self, raw: &str) -> bool {
        let sanitized = match self.mode {
            TextBufferMode::MultiLine => raw.replace("\r\n", "\n").replace('\r', "\n"),
            TextBufferMode::SingleLine if self.sensitive || self.masked => raw.replace(['\r', '\n'], ""),
            TextBufferMode::SingleLine => raw.replace("\r\n", " ").replace(['\r', '\n'], " "),
        };
        if sanitized.is_empty() {
            return false;
        }
        self.replace_text_in_range(None, &sanitized)
    }

    pub fn unmark_text(&mut self) {
        self.marked_range = None;
    }

    fn splice_range(&mut self, range_utf16: Option<Range<usize>>, raw_text: &str) -> Option<(usize, String)> {
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selected_range.clone());

        let mut clean = self.sanitize(raw_text);
        if clean.is_empty() && !raw_text.is_empty() {
            return None;
        }

        let remaining = self.content.len().saturating_sub(range.len());
        let room = self.max_len.saturating_sub(remaining);
        if clean.len() > room {
            match self.overflow {
                OverflowPolicy::Reject => return None,
                OverflowPolicy::Truncate => {
                    Self::truncate_to_bytes(&mut clean, room);
                    if clean.is_empty() {
                        return None;
                    }
                }
            }
        }

        let mut next = String::with_capacity(remaining + clean.len());
        next.push_str(&self.content[..range.start]);
        next.push_str(&clean);
        next.push_str(&self.content[range.end..]);
        if self.sensitive || self.masked {
            zeroize_string(&mut self.content);
        }
        self.content = next;
        Some((range.start, clean))
    }

    pub fn replace_text_in_range(&mut self, range_utf16: Option<Range<usize>>, new_text: &str) -> bool {
        let Some((start, clean)) = self.splice_range(range_utf16, new_text) else {
            // For Reject-policy single-line fields, discard an uncommitted marked span when
            // an IME commit exceeds max_len rather than silently promoting it or leaving the
            // field stuck in composition mode. Truncate-policy multiline buffers keep their
            // existing text and marked range untouched when nothing fits.
            if self.overflow == OverflowPolicy::Reject
                && let Some(marked) = self.marked_range.take()
            {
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

    pub fn clamp_char_boundary(&self, offset: usize) -> usize {
        let mut idx = offset.min(self.content.len());
        while idx > 0 && !self.content.is_char_boundary(idx) {
            idx -= 1;
        }
        idx
    }

    pub fn previous_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .rev()
            .find_map(|(idx, _)| (idx < offset).then_some(idx))
            .unwrap_or(0)
    }

    pub fn next_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .find_map(|(idx, _)| (idx > offset).then_some(idx))
            .unwrap_or(self.content.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masked_input_maps_display_offsets_across_multibyte_utf8() {
        let mut input = TextBuffer::new_masked("Passphrase", 63);
        assert!(input.replace_text_in_range(None, "aé🙂z"));
        assert_eq!(input.text(), "aé🙂z");
        assert_eq!(input.display_text(), "••••");

        assert_eq!(input.content_to_display_offset(0), 0);
        assert_eq!(input.content_to_display_offset(1), 3);
        assert_eq!(input.content_to_display_offset(3), 6);
        assert_eq!(input.content_to_display_offset(7), 9);
        assert_eq!(input.content_to_display_offset(8), 12);

        assert_eq!(input.display_to_content_offset(0), 0);
        assert_eq!(input.display_to_content_offset(3), 1);
        assert_eq!(input.display_to_content_offset(6), 3);
        assert_eq!(input.display_to_content_offset(9), 7);
        assert_eq!(input.display_to_content_offset(12), 8);

        input.set_masked(false);
        assert_eq!(input.display_text(), "aé🙂z");
        assert_eq!(input.content_to_display_offset(7), 7);
        assert_eq!(input.display_to_content_offset(7), 7);
    }

    #[test]
    fn masked_input_supports_paste_selection_and_blocks_copy_while_masked() {
        let mut input = TextBuffer::new_masked("Type passphrase…", 63);
        assert!(input.paste_text("hunter2\r\n"));
        assert_eq!(input.text(), "hunter2");

        input.select_all();
        assert_eq!(input.copy_selection(), None);
        assert_eq!(input.cut_selection(), None);

        assert!(input.paste_text("secret-pass"));
        assert_eq!(input.text(), "secret-pass");

        input.home();
        input.right();
        input.select_right();
        assert!(input.backspace());
        assert_eq!(input.text(), "scret-pass");

        input.set_masked(false);
        input.select_all();
        assert_eq!(input.copy_selection(), None);
        assert_eq!(input.cut_selection(), None);
        assert!(input.paste_text("new\nkey"));
        assert_eq!(input.text(), "newkey");

        let mut plain = TextBuffer::new("Search", 64);
        assert!(plain.paste_text("hello\nworld"));
        assert_eq!(plain.text(), "hello world");
        plain.select_all();
        assert_eq!(plain.copy_selection().as_deref(), Some("hello world"));
        assert_eq!(plain.cut_selection().as_deref(), Some("hello world"));
        assert!(plain.is_empty());
    }

    #[test]
    fn enforces_max_len_and_ime_marked_composition() {
        let mut input = TextBuffer::new_masked("Passphrase", 8);
        assert!(input.replace_and_mark_text_in_range(None, "abc", None));
        assert!(input.is_composing());
        assert_eq!(input.marked_display_range(), Some(0..9));

        assert!(input.replace_text_in_range(None, "1234"));
        assert!(!input.is_composing());
        assert_eq!(input.text(), "1234");

        assert!(!input.paste_text("56789"));
        assert_eq!(input.text(), "1234");
        assert!(input.paste_text("5678"));
        assert_eq!(input.text(), "12345678");

        let mut ime = TextBuffer::new_masked("Passphrase", 6);
        assert!(ime.replace_text_in_range(None, "abcd"));
        assert!(ime.replace_and_mark_text_in_range(None, "ef", None));
        assert!(ime.is_composing());
        assert!(ime.replace_text_in_range(None, "efgh"));
        assert!(!ime.is_composing());
        assert_eq!(ime.text(), "abcd");
        assert_eq!(ime.selected_range(), 4..4);

        assert!(ime.replace_and_mark_text_in_range(Some(2..4), "xy", None));
        assert!(ime.is_composing());
        ime.move_to(0);
        assert!(!ime.is_composing());

        assert_eq!(input.take_text(), "12345678");
        assert!(input.is_empty());
    }

    #[test]
    fn filters_control_characters_and_preserves_selection_on_noop_input() {
        let mut input = TextBuffer::new_masked("Passphrase", 63);
        assert!(!input.replace_text_in_range(None, "\x00\x1b\t\n"));
        assert!(input.is_empty());

        assert!(input.replace_text_in_range(None, "ab\tcd\x07"));
        assert_eq!(input.text(), "abcd");

        input.select_all();
        assert!(!input.replace_text_in_range(None, "\t\r\n\x1b"));
        assert_eq!(input.text(), "abcd");
        assert!(!input.paste_text("\r\n\n"));
        assert_eq!(input.text(), "abcd");

        input.end();
        assert!(input.replace_and_mark_text_in_range(None, "e\nf", None));
        assert_eq!(input.text(), "abcdef");

        input.set_text("top\nsecret\x07");
        assert_eq!(input.text(), "topsecret");
        let dbg = format!("{input:?}");
        assert!(!dbg.contains("topsecret"));
        assert!(dbg.contains("<redacted>"));
    }

    #[test]
    fn multiline_buffer_preserves_newlines_and_truncates_at_utf8_boundaries() {
        let mut buf = TextBuffer::new_multiline("Message", 10);
        assert!(buf.paste_text("ab\r\ncd"));
        assert_eq!(buf.text(), "ab\ncd");
        assert!(buf.insert_newline());
        assert_eq!(buf.text(), "ab\ncd\n");

        // Remaining room is 4 bytes; "ééé" (6 bytes) truncates cleanly to "éé" (4 bytes).
        assert!(buf.paste_text("ééé"));
        assert_eq!(buf.text(), "ab\ncd\néé");
        assert_eq!(buf.text().len(), 10);

        // Once full, additional inserts with empty selection are a no-op.
        assert!(!buf.replace_text_in_range(None, "x"));
        assert_eq!(buf.text(), "ab\ncd\néé");

        // UTF-16 round-trip across emoji surrogate pairs.
        let mut emoji = TextBuffer::new_multiline("Msg", 64);
        emoji.set_text("a🌱b");
        assert_eq!(emoji.offset_to_utf16(1), 1);
        assert_eq!(emoji.offset_to_utf16(5), 3);
        assert_eq!(emoji.offset_from_utf16(3), 5);
    }

    #[test]
    fn multiline_preserves_tabs_selection_on_zero_fit_and_ime_mark_across_navigation() {
        // Tabs survive paste and set_text in multiline mode (while other control chars strip).
        let mut tabs = TextBuffer::new_multiline("Message", 64);
        assert!(tabs.paste_text("fn main() {\r\n\tprintln!(\"hi\");\x07\n}"));
        assert_eq!(tabs.text(), "fn main() {\n\tprintln!(\"hi\");\n}");
        tabs.set_text("\tindented\tline");
        assert_eq!(tabs.text(), "\tindented\tline");

        // Replacing a 1-byte ASCII selection in a full buffer with a 2-byte UTF-8 char
        // truncates to 0 bytes and must leave the selection intact instead of deleting it.
        let mut bounded = TextBuffer::new_multiline("Message", 4);
        bounded.set_text_selected("abcd", 3..4);
        assert!(!bounded.replace_text_in_range(None, "é"));
        assert_eq!(bounded.text(), "abcd");
        assert_eq!(bounded.selected_range(), 3..4);

        // Moving the caret or selecting all during multiline IME composition preserves
        // marked_range so a subsequent IME commit replaces the preedit rather than stranding it
        // or wiping the full selection.
        let mut ime = TextBuffer::new_multiline("Message", 64);
        ime.set_text("hi ");
        assert!(ime.replace_and_mark_text_in_range(None, "nihon", None));
        assert_eq!(ime.marked_range(), Some(3..8));
        ime.move_to(0);
        assert_eq!(ime.marked_range(), Some(3..8));
        ime.select_to(2);
        assert_eq!(ime.marked_range(), Some(3..8));
        ime.select_all();
        assert_eq!(ime.marked_range(), Some(3..8));
        assert!(ime.replace_text_in_range(None, "日本"));
        assert_eq!(ime.text(), "hi 日本");
        assert!(!ime.is_composing());

        // When a multiline IME commit cannot fit even one character in a full buffer, keep
        // the existing text and marked_range intact instead of deleting the preedit.
        let mut full_ime = TextBuffer::new_multiline("Message", 4);
        full_ime.set_text("abc");
        assert!(full_ime.replace_and_mark_text_in_range(None, "d", None));
        assert_eq!(full_ime.marked_range(), Some(3..4));
        assert!(!full_ime.replace_text_in_range(None, "é"));
        assert_eq!(full_ime.text(), "abcd");
        assert_eq!(full_ime.marked_range(), Some(3..4));

        // Backspace at start or Delete at end clears an active marked span.
        let mut del_ime = TextBuffer::new_multiline("Message", 64);
        del_ime.set_text("hi ");
        assert!(del_ime.replace_and_mark_text_in_range(None, "pre", None));
        assert!(del_ime.delete());
        assert_eq!(del_ime.text(), "hi ");
        assert!(!del_ime.is_composing());

        assert!(del_ime.replace_and_mark_text_in_range(None, "pre", None));
        del_ime.move_to(0);
        assert!(del_ime.backspace());
        assert_eq!(del_ime.text(), "hi ");
        assert!(!del_ime.is_composing());
    }

    #[test]
    fn set_text_selected_clamps_ranges_to_char_boundaries() {
        let mut buf = TextBuffer::new("Rename", 128);
        buf.set_text_selected("café.txt", 0..4);
        // Byte 4 is inside 'é' (bytes 3..5); clamps down to 3.
        assert_eq!(buf.selected_range(), 0..3);
        buf.set_text_selected("report.pdf", 0..6);
        assert_eq!(buf.selected_range(), 0..6);
        assert_eq!(buf.copy_selection().as_deref(), Some("report"));
    }
}
