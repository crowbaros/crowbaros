// SPDX-License-Identifier: MIT
use crowbar_protocol::lever::SecretValue;
use crowbar_ui::TextBuffer;
use std::cell::RefCell;
use std::ops::Range;
use std::rc::{Rc, Weak};

pub(crate) struct PastePoint(Rc<RefCell<Position>>);

pub(crate) struct PastePreview {
    pub(crate) text: SecretValue,
    pub(crate) inserted: Range<usize>,
    replacing: bool,
}

impl PastePreview {
    pub(crate) fn private_offer(&self) -> Option<crate::agent::private_paste::PrivatePaste> {
        crate::agent::private_paste::PrivatePaste::across_boundary(
            self.text.as_str(),
            self.inserted.clone(),
            self.replacing,
        )
    }
}

impl PastePoint {
    pub(crate) fn include_edges(&self, before: &str, after: &str) {
        self.0.borrow_mut().edges = Some((before.to_owned(), after.to_owned()));
    }

    pub(super) fn preview(&self, state: &TextBuffer, words: &str) -> Option<PastePreview> {
        let point = self.0.borrow();
        let (range, _) = point.insertion(state.text(), state.selected_range(), state.marked_range())?;
        let start = range.start;
        let replacing = !range.is_empty();
        let mut result = TextBuffer::new_multiline("", state.max_len());
        result.set_text_selected(state.text(), range);
        point.replace(&mut result, words).then(|| PastePreview {
            inserted: start..result.cursor_offset(),
            text: SecretValue::new(result.take_text()),
            replacing,
        })
    }

    pub(super) fn exceeds_limit(&self, state: &TextBuffer, words: &str) -> bool {
        let point = self.0.borrow();
        let Some((range, _)) = point.insertion(state.text(), state.selected_range(), state.marked_range()) else {
            return false;
        };
        let remaining = state.text().len() - range.len();
        let bytes = words.len() - words.matches("\r\n").count();
        bytes > state.max_len().saturating_sub(remaining)
    }
}

#[derive(Default)]
pub(super) struct Pastes {
    pending: Vec<Weak<RefCell<Position>>>,
}

impl Pastes {
    pub(super) fn begin(&mut self, state: &TextBuffer) -> PastePoint {
        self.pending.retain(|point| point.strong_count() > 0);
        let point = Rc::new(RefCell::new(Position {
            text: state.text().to_owned(),
            selection: state.selected_range(),
            marked: state.marked_range(),
            edges: None,
        }));
        self.pending.push(Rc::downgrade(&point));
        PastePoint(point)
    }

    pub(super) fn insert(&mut self, point: PastePoint, state: &mut TextBuffer, words: &str) -> bool {
        let key = Rc::downgrade(&point.0);
        let Some(index) = self.pending.iter().position(|pending| pending.ptr_eq(&key)) else {
            return false;
        };
        self.pending.remove(index);
        let point = point.0.borrow();
        let Some((range, typed)) = point.insertion(state.text(), state.selected_range(), state.marked_range()) else {
            return false;
        };
        if point.edges.is_some() {
            state.unmark_text();
            state.move_to(range.start);
            state.select_to(range.end);
        } else if typed > 0 {
            state.move_to(range.start);
        }
        let inserted = point.replace(state, words);
        let end = state.cursor_offset();
        if typed > 0 {
            state.move_to(end + typed);
        }
        if inserted {
            let added = &state.text()[range.start..end];
            for later in self.pending[index..].iter().filter_map(Weak::upgrade) {
                later.borrow_mut().advance(&point, added);
            }
        }
        inserted
    }
}

struct Position {
    text: String,
    selection: Range<usize>,
    marked: Option<Range<usize>>,
    edges: Option<(String, String)>,
}

impl Position {
    fn replace(&self, state: &mut TextBuffer, words: &str) -> bool {
        if self.edges.is_some() && words.is_empty() {
            state.replace_text_in_range(None, "")
        } else {
            state.paste_text(words)
        }
    }

    fn insertion(
        &self,
        text: &str,
        selection: Range<usize>,
        marked: Option<Range<usize>>,
    ) -> Option<(Range<usize>, usize)> {
        let (range, typed) = self.original_insertion(text, selection, marked)?;
        let Some((before, after)) = &self.edges else {
            return Some((range, typed));
        };
        if !text[..range.start].ends_with(before) || !text[range.end..].starts_with(after) {
            return None;
        }
        Some((
            range.start - before.len()..range.end + after.len(),
            typed.saturating_sub(after.len()),
        ))
    }

    fn original_insertion(
        &self,
        text: &str,
        selection: Range<usize>,
        marked: Option<Range<usize>>,
    ) -> Option<(Range<usize>, usize)> {
        if text == self.text {
            return (selection == self.selection && marked == self.marked).then(|| (marked.unwrap_or(selection), 0));
        }
        let at = self.selection.start;
        if self.marked.is_some()
            || marked.is_some()
            || !selection.is_empty()
            || selection.start <= at
            || !text.starts_with(&self.text[..at])
            || text[selection.start..] != self.text[self.selection.end..]
        {
            return None;
        }
        Some((at..at, selection.start - at))
    }

    fn advance(&mut self, earlier: &Self, added: &str) {
        if let Some((range, typed)) = earlier.insertion(&self.text, self.selection.clone(), self.marked.clone()) {
            let next = range.start + added.len() + typed;
            self.text.replace_range(range, added);
            self.selection = next..next;
            self.marked = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn a_paste_can_complete_every_missing_part_of_a_key_without_replacing_the_rest_of_the_line() {
        for key in [
            format!("ghp_{}", "a".repeat(36)),
            format!("sk_test_{}{}", "a".repeat(24), "b".repeat(8)),
        ] {
            for start in 0..key.len() {
                for end in start + 1..=key.len() {
                    let left = format!("Café\nTOKEN={}", &key[..start]);
                    let right = format!("{}\nKeep", &key[end..]);
                    let mut field = TextBuffer::new_multiline("", 512);
                    field.set_text_selected(format!("{left}?{right}"), left.len()..left.len() + 1);
                    let mut pastes = Pastes::default();
                    let point = pastes.begin(&field);
                    let clipboard = &key[start..end];
                    let edge = point.preview(&field, clipboard).unwrap().private_offer();
                    if clipboard == key {
                        assert!(edge.is_none());
                        continue;
                    }
                    let offer = edge.unwrap();
                    assert!(offer.original() == clipboard && offer.single_value() == Some(key.as_str()));
                    let (before, after) = offer.edges().unwrap();
                    point.include_edges(before, after);
                    let (public, values) = offer.private(&[]).unwrap();
                    assert!(values["TOKEN"].as_str() == key);
                    assert!(pastes.insert(point, &mut field, &public));
                    assert_eq!(field.text(), "Café\nTOKEN=[private]\nKeep");
                    assert_eq!(field.cursor_offset(), "Café\nTOKEN=[private]".len());
                }
            }
        }
    }

    proptest! {
        #[test]
        fn three_overlapping_pastes_match_typing_in_every_completion_order(
            prefix in "[^\\p{Cc}]{0,8}",
            suffix in "[^\\p{Cc}]{0,8}",
            words in prop::array::uniform3("[^\\p{Cc}]{1,8}"),
            typing in prop::array::uniform3("[^\\p{Cc}]{0,8}"),
        ) {
            for order in [[0,1,2],[0,2,1],[1,0,2],[1,2,0],[2,0,1],[2,1,0]] {
                let mut field = TextBuffer::new_multiline("", 512);
                field.set_text_selected(format!("{prefix}{suffix}"), prefix.len()..prefix.len());
                let mut pastes = Pastes::default();
                let mut expected = prefix.clone();
                let mut points = [0,1,2].map(|index| {
                    let point = pastes.begin(&field);
                    field.paste_text(&typing[index]);
                    expected.push_str(&words[index]);
                    expected.push_str(&typing[index]);
                    Some(point)
                });
                for index in order {
                    let point = points[index].take().unwrap();
                    let public = point.preview(&field, &words[index]).unwrap();
                    prop_assert!(pastes.insert(point, &mut field, &words[index]));
                    prop_assert_eq!(field.text(), public.text.as_str());
                }
                prop_assert_eq!(field.selected_range(), expected.len()..expected.len());
                prop_assert_eq!(field.text(), format!("{expected}{suffix}"));
            }
        }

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
            let mut pastes = Pastes::default();
            let paste = pastes.begin(&field);
            prop_assert!(field.replace_text_in_range(None, &after));
            let changed = selected != after;
            prop_assert_eq!(pastes.insert(paste, &mut field, &words), changed);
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
        let mut pastes = Pastes::default();
        let paste = pastes.begin(&field);
        assert!(field.replace_and_mark_text_in_range(None, "きょう", None));
        let marked = field.marked_range();
        assert!(!pastes.insert(paste, &mut field, "あす"));
        assert_eq!(field.text(), "昨日きょう");
        assert_eq!(field.marked_range(), marked);

        field.set_text_selected("Late fee", 4..4);
        let paste = pastes.begin(&field);
        field.set_text("A new fee");
        assert!(!pastes.insert(paste, &mut field, " charge"));
        assert_eq!(field.text(), "A new fee");
    }

    #[test]
    fn a_full_field_keeps_the_typed_suffix_and_moves_only_by_the_bytes_that_fit() {
        for (max, changed, expected) in [(7, false, "A here"), (9, true, "Aé here")] {
            let mut field = TextBuffer::new_multiline("", max);
            field.set_text("A");
            let mut pastes = Pastes::default();
            let paste = pastes.begin(&field);
            assert!(field.paste_text(" here"));
            let preview = paste.preview(&field, "éé");
            assert_eq!(preview.as_ref().map(|p| p.text.as_str()), changed.then_some(expected));
            assert_eq!(pastes.insert(paste, &mut field, "éé"), changed);
            assert_eq!(field.text(), expected);
            assert_eq!(field.cursor_offset(), expected.len());
        }
    }
}
