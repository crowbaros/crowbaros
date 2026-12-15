// SPDX-License-Identifier: MIT

use super::{Context, Lines, Prose};
use std::ops::Range;

#[derive(Default)]
struct Document {
    lines: Lines,
    words: Vec<Vec<Range<usize>>>,
}

impl Document {
    fn edit(&mut self, old: Range<usize>, added: usize, text: &[&str]) -> Range<usize> {
        self.words
            .splice(old.clone(), std::iter::repeat_with(Vec::new).take(added));
        let mut visited = Vec::new();
        let result = self.lines.replace(old, added, |row, before| {
            visited.push(row);
            self.words[row].clear();
            Prose::Markdown.scan_line(before, text[row], |r| self.words[row].push(r))
        });
        let range = result.unwrap();
        assert!(range.clone().eq(visited));
        range
    }

    fn check(&self, text: &[&str]) {
        let mut context = Context::default();
        assert_eq!(text.len(), self.words.len());
        for (row, line) in text.iter().enumerate() {
            assert_eq!(self.lines.before(row), context);
            let mut words = Vec::new();
            context = Prose::Markdown.scan_line(context, line, |r| words.push(r));
            assert_eq!(self.words[row], words);
        }
        assert_eq!(self.lines.before(text.len()), context);
    }
}

#[test]
fn edits_match_a_full_scan_and_stop_when_the_context_converges() {
    let mut text = vec!["one", "two", "three", "four", "five"];
    let mut document = Document::default();
    document.edit(0..0, text.len(), &text);
    for (old, paste, rescanned) in [
        (1..2, vec!["two 🦀 words"], 1..2),
        (1..1, vec!["before", "```rust", "code"], 1..8),
        (4..4, vec!["```"], 4..9),
        (3..4, vec!["more", "code"], 3..5),
        (2..6, vec![], 2..2),
        (0..1, vec!["[one](two"], 0..6),
        (1..2, vec![") visible"], 1..6),
    ] {
        text.splice(old.clone(), paste.iter().copied());
        assert_eq!(document.edit(old, paste.len(), &text), rescanned);
        document.check(&text);
    }
}

#[test]
fn inserts_and_deletions_at_every_boundary_keep_later_transitions_aligned() {
    let source = ["before", "```", "body", "```", "after", "~~~", "code", "~~~", "last"];
    for start in 0..=source.len() {
        for end in start..=source.len() {
            for paste in [
                vec![],
                vec!["new"],
                vec!["```", "code"],
                vec!["~~~", "first", "second", "~~~"],
            ] {
                let mut document = Document::default();
                document.edit(0..0, source.len(), &source);
                let mut text = source.to_vec();
                text.splice(start..end, paste.iter().copied());
                document.edit(start..end, paste.len(), &text);
                document.check(&text);
            }
        }
    }
}

#[test]
fn one_ordinary_edit_revisits_one_line_in_a_large_document() {
    let mut text = vec!["word"; 10_000];
    let mut document = Document::default();
    document.edit(0..0, text.len(), &text);
    text[42] = "words";
    assert_eq!(document.edit(42..43, 1, &text), 42..43);
    document.check(&text);
    assert_eq!(document.lines.replace(10_000..10_001, 0, |_, _| unreachable!()), None);
    document.check(&text);
}
