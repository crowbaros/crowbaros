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
        (2..6, vec![], 2..3),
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

#[test]
fn a_new_list_opener_changes_the_meaning_of_the_old_closer() {
    let mut doc = Document::default();
    let mut text = ["- entry", "  code", "  ~~~", "After"];
    doc.edit(0..0, text.len(), &text);
    text[0] = "- ~~~rust";
    assert_eq!(doc.edit(0..1, 1, &text), 0..4);
    assert!(doc.words[1].is_empty());
    assert_eq!(doc.words[3][0], 0..5);
    doc.check(&text);
}

#[test]
fn removing_a_blank_line_can_turn_code_into_a_paragraph_continuation() {
    let mut doc = Document::default();
    let mut text = vec!["Introduction", "", "    words", "Next", "End"];
    doc.edit(0..0, text.len(), &text);
    assert!(doc.words[2].is_empty());
    text.remove(1);
    doc.edit(1..2, 0, &text);
    assert_eq!(doc.words[1][0], 4..9);
    doc.check(&text);
}

#[test]
fn changing_a_list_margin_rechecks_the_fence_continuation() {
    let mut doc = Document::default();
    let mut text = [
        "- item",
        "    ~~~",
        "    > output",
        "    hidden",
        "    ~~~",
        "",
        "Visible",
    ];
    doc.edit(0..0, text.len(), &text);
    for first in ["Title", "1. item", "- item"] {
        text[0] = first;
        doc.edit(0..1, 1, &text);
        doc.check(&text);
    }
    assert!(doc.words[2].is_empty() && doc.words[3].is_empty());
    assert_eq!(doc.words[6][0], 0..7);
}

#[test]
fn edits_to_quotes_and_reference_identifiers_recheck_the_suffix() {
    let mut doc = Document::default();
    let mut text = [
        "- > ~~~",
        "  > hidden",
        "  > ~~~",
        "[label][ref",
        "key] visible",
        "After",
    ];
    doc.edit(0..0, text.len(), &text);
    assert!(doc.words[1].is_empty());
    assert_eq!(doc.words[4], vec![5..12]);
    for (row, replacement) in [(0, "- > item"), (0, "- > ~~~"), (3, "label"), (3, "[label][ref")] {
        text[row] = replacement;
        doc.edit(row..row + 1, 1, &text);
        doc.check(&text);
    }
    assert_eq!(doc.words[4], vec![5..12]);
}

#[test]
fn edits_can_interrupt_a_batched_scan_without_restarting_unaffected_lines() {
    let mut lines = Lines::default();
    lines.invalidate(0..0, 100_000).unwrap();
    lines.scan_pending(|row, context| (row < 50_000).then(|| Prose::Plain.scan_line(context, "hello", |_| {})));
    assert_eq!(lines.pending(), Some(50_000));
    lines.invalidate(10..11, 1).unwrap();
    let mut visited = Vec::new();
    lines.scan_pending(|row, context| {
        if visited.len() == 3 {
            return None;
        }
        visited.push(row);
        Some(Prose::Plain.scan_line(context, "words", |_| {}))
    });
    assert_eq!(visited, [10, 50_000, 50_001]);
    assert_eq!(lines.pending(), Some(50_002));
}

#[test]
fn overlapping_edits_and_partial_batches_match_a_fresh_scan() {
    let choices = [
        "words",
        "~~~",
        "> ~~~",
        "quoted",
        "> end",
        "",
        "- list",
        "    code",
        "`",
        "<pre>",
        "</pre>",
        "[link](url",
        ") more",
    ];
    let mut seed = 208;
    let mut pick = |n: usize| {
        seed = (seed * 48271u64) % 2147483647;
        seed as usize % n
    };
    let mut text = Vec::new();
    let mut lines = Lines::default();
    let mut words = Vec::new();
    for round in 0..2000 {
        let start = pick(text.len() + 1);
        let end = start + pick((text.len() - start).min(6) + 1);
        let count = pick(7);
        text.splice(start..end, (0..count).map(|_| choices[pick(choices.len())]));
        words.splice(start..end, std::iter::repeat_n(Vec::new(), count));
        lines.invalidate(start..end, count).unwrap();
        let mut budget = if round % 19 == 0 { usize::MAX } else { pick(9) };
        lines.scan_pending(|row, context| {
            budget = budget.checked_sub(1)?;
            words[row].clear();
            Some(Prose::Markdown.scan_line(context, text[row], |r| words[row].push(r)))
        });
        let mut fresh = Context::default();
        for row in 0..lines.pending().unwrap_or(text.len()) {
            assert_eq!(lines.before(row), fresh, "round {round}, row {row}");
            let mut expected = Vec::new();
            fresh = Prose::Markdown.scan_line(fresh, text[row], |r| expected.push(r));
            assert_eq!(words[row], expected, "round {round}, row {row}");
        }
        assert_eq!(lines.before(lines.pending().unwrap_or(text.len())), fresh);
    }
}
