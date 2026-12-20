// SPDX-License-Identifier: MIT
use crowbar_ui::TextBuffer;
use std::ops::Range;

pub(crate) struct PastePoint {
    text: String,
    selection: Range<usize>,
    marked: Option<Range<usize>>,
}

impl PastePoint {
    pub(super) fn new(state: &TextBuffer) -> Self {
        Self {
            text: state.text().to_owned(),
            selection: state.selected_range(),
            marked: state.marked_range(),
        }
    }

    pub(super) fn insert(self, state: &mut TextBuffer, words: &str) -> bool {
        let selection = state.selected_range();
        if state.text() == self.text {
            return selection == self.selection && state.marked_range() == self.marked && state.paste_text(words);
        }
        let at = self.selection.start;
        if self.marked.is_some()
            || state.is_composing()
            || !selection.is_empty()
            || selection.start <= at
            || !state.text().starts_with(&self.text[..at])
            || state.text()[selection.start..] != self.text[self.selection.end..]
        {
            return false;
        }
        let typed = selection.start - at;
        state.move_to(at);
        let inserted = state.paste_text(words);
        state.move_to(state.cursor_offset() + typed);
        inserted
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn typing_past_a_paste_preserves_text_order_and_the_caret(
            prefix in "[^\\p{Cc}]{0,16}",
            suffix in "[^\\p{Cc}]{0,16}",
            selected in "[^\\p{Cc}]{0,12}",
            after in "[^\\p{Cc}]{1,16}",
            words in "[^\\p{Cc}]{1,16}",
        ) {
            let mut field = TextBuffer::new_multiline("", 512);
            field.set_text_selected(format!("{prefix}{selected}{suffix}"), prefix.len()..prefix.len() + selected.len());
            let paste = PastePoint::new(&field);
            prop_assert!(field.replace_text_in_range(None, &after));
            let changed = selected != after;
            prop_assert_eq!(paste.insert(&mut field, &words), changed);
            let inserted = if changed { words.as_str() } else { "" };
            let cursor = prefix.len() + inserted.len() + after.len();
            prop_assert_eq!(field.text(), format!("{prefix}{inserted}{after}{suffix}"));
            prop_assert_eq!(field.selected_range(), cursor..cursor);
        }
    }

    #[test]
    fn a_paste_cannot_replace_new_composition_or_intervening_edits() {
        let mut field = TextBuffer::new_multiline("", 64);
        field.set_text("昨日");
        let paste = PastePoint::new(&field);
        assert!(field.replace_and_mark_text_in_range(None, "きょう", None));
        let marked = field.marked_range();
        assert!(!paste.insert(&mut field, "あす"));
        assert_eq!(field.text(), "昨日きょう");
        assert_eq!(field.marked_range(), marked);

        field.set_text_selected("Late fee", 4..4);
        let paste = PastePoint::new(&field);
        field.set_text("A new fee");
        assert!(!paste.insert(&mut field, " charge"));
        assert_eq!(field.text(), "A new fee");
    }

    #[test]
    fn a_full_field_keeps_the_typed_suffix_and_moves_only_by_the_bytes_that_fit() {
        for (max, changed, expected) in [(7, false, "A here"), (9, true, "Aé here")] {
            let mut field = TextBuffer::new_multiline("", max);
            field.set_text("A");
            let paste = PastePoint::new(&field);
            assert!(field.paste_text(" here"));
            assert_eq!(paste.insert(&mut field, "éé"), changed);
            assert_eq!(field.text(), expected);
            assert_eq!(field.cursor_offset(), expected.len());
        }
    }
}
