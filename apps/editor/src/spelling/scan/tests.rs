// SPDX-License-Identifier: MIT

use super::*;

fn edit(scan: &mut Scan, text: &mut Rope, range: Range<usize>, new: &str) {
    let mut edit = InputEdit {
        start_byte: range.start,
        old_end_byte: range.end,
        new_end_byte: range.start + new.len(),
        start_position: text.offset_to_point(range.start),
        old_end_position: text.offset_to_point(range.end),
        new_end_position: text.offset_to_point(range.start),
    };
    text.replace(range, new);
    edit.new_end_position = text.offset_to_point(edit.new_end_byte);
    scan.edited(edit).unwrap();
}

fn run(scan: &mut Scan, text: &Rope, view: Range<usize>, need_page: bool) -> Batch {
    let checker = Checker::for_tests(&["notes", "the", "installation"])
        .unwrap()
        .with_personal(["Northwind"]);
    let ignored = IgnoredWords::default();
    ignored.ignore("L'été");
    let batch = scan.batch(
        Document {
            text,
            checker: &checker,
            ignored: &ignored,
        },
        view,
        need_page,
    );
    assert!(batch.budget.rows <= BATCH_ROWS && batch.budget.bytes <= BATCH_BYTES);
    batch
}

#[test]
fn a_full_size_document_checks_the_viewport_first_and_revisits_only_an_edited_line() {
    let row = format!("notes{}\n", " ".repeat(1018));
    let mut text = Rope::from(row.repeat(32768).as_str());
    assert_eq!(text.len(), 32 * 1024 * 1024);
    let view = 0..12;
    let mut scan = Scan::new(Prose::Markdown, text.lines_len());
    let first = run(&mut scan, &text, view.clone(), true);
    assert_eq!(first.page, Some(Vec::new()));
    assert_eq!(first.budget.rows, 12);
    assert!(first.more);
    let mut visited = first.budget.rows;
    loop {
        let chunk = run(&mut scan, &text, view.clone(), false);
        assert!(chunk.budget.rows > 0);
        visited += chunk.budget.rows;
        if !chunk.more {
            break;
        }
    }
    assert_eq!(visited, text.lines_len());
    let mid = 16384;
    let visible = mid..mid + 10;
    let scroll = run(&mut scan, &text, visible.clone(), true);
    assert_eq!(scroll.budget.rows, 10);
    let start = text.line_start_offset(mid + 3);
    edit(&mut scan, &mut text, start + 3..start + 3, "x");
    let update = run(&mut scan, &text, visible, true);
    assert_eq!(update.budget.rows, 1);
    assert_eq!(update.budget.bytes, 1024);
    assert!(!update.more);
    assert_eq!(
        update.page.unwrap(),
        [Finding {
            range: start..start + 6,
            learned: false
        }]
    );
}

#[test]
fn a_paste_sets_context_before_checking_visible_words_and_defers_the_hidden_vocabulary() {
    let mut text = Rope::from("the\nnotes");
    let mut scan = Scan::new(Prose::Markdown, text.lines_len());
    assert!(!run(&mut scan, &text, 0..2, true).more);
    let paste = format!(
        "{}~~~\nhidden\n~~~\nNorthwind L’été 🦀instalation\n",
        "preface\n".repeat(600)
    );
    edit(&mut scan, &mut text, 4..4, &paste);
    let view = 602..605;
    for _ in 0..2 {
        let b = run(&mut scan, &text, view.clone(), true);
        assert!(b.more && b.page.is_none());
    }
    let page = run(&mut scan, &text, view.clone(), true).page.unwrap();
    let words: Vec<_> = page
        .iter()
        .map(|f| (text.slice(f.range.clone()).to_string(), f.learned))
        .collect();
    assert_eq!(
        words,
        [("Northwind".to_string(), true), ("instalation".to_string(), false)]
    );
    assert!(!scan.vocabulary.checked.contains_key("preface"));
    while run(&mut scan, &text, view.clone(), false).more {}
    assert!(scan.vocabulary.checked.contains_key("preface"));
    assert!(!scan.vocabulary.checked.contains_key("hidden"));
    let start = text.line_start_offset(601);
    edit(&mut scan, &mut text, start..start + 3, "");
    let page = run(&mut scan, &text, view, true).page.unwrap();
    assert_eq!(page.len(), 1);
    assert_eq!(text.slice(page[0].range.clone()).to_string(), "hidden");
}

#[test]
fn a_giant_line_is_bounded_and_cannot_end_a_fence() {
    let mut text = Rope::from(format!("~~~\n{}\nsecret\n~~~\nvisble", "x".repeat(32 * 1024 * 1024)).as_str());
    let mut scan = Scan::new(Prose::Markdown, text.lines_len());
    for _ in 0..2 {
        let b = run(&mut scan, &text, 0..5, true);
        assert!(b.page.is_none() && b.more);
    }
    let b = run(&mut scan, &text, 0..5, true);
    assert_eq!(b.page.unwrap()[0].range, text.len() - 6..text.len());
    edit(&mut scan, &mut text, 8..8, "é");
    let b = run(&mut scan, &text, 0..5, true);
    assert_eq!(b.budget.rows, 1);
    assert!(!b.more);
}

#[test]
fn an_oversized_opening_fence_keeps_the_following_code_out_of_prose() {
    let text = Rope::from(format!("~~~{}\nhidden\n~~~\nvisble", "x".repeat(BATCH_BYTES)).as_str());
    let mut scan = Scan::new(Prose::Markdown, text.lines_len());
    assert!(run(&mut scan, &text, 0..4, true).more);
    let page = run(&mut scan, &text, 0..4, true).page.unwrap();
    assert_eq!(page.len(), 1);
    assert_eq!(text.slice(page[0].range.clone()).to_string(), "visble");
}

#[test]
fn the_line_budget_preserves_complete_words_at_a_utf8_boundary() {
    let prefix = "instalation ";
    let line = format!("{prefix}{}in📚stalled", " ".repeat(BATCH_BYTES - prefix.len() - 3));
    let text = Rope::from(line.as_str());
    let mut scan = Scan::new(Prose::Plain, text.lines_len());
    let result = run(&mut scan, &text, 0..1, true);
    assert_eq!(result.budget.bytes, BATCH_BYTES);
    assert_eq!(
        result.page.unwrap(),
        [Finding {
            range: 0..11,
            learned: false
        }]
    );
    let line = format!("~~~\n~~~{}more\nhidden\n~~~\nvisble", " ".repeat(BATCH_BYTES));
    let text = Rope::from(line.as_str());
    let mut scan = Scan::new(Prose::Markdown, text.lines_len());
    for _ in 0..2 {
        assert!(run(&mut scan, &text, 0..5, true).more);
    }
    let page = run(&mut scan, &text, 0..5, true).page.unwrap();
    assert_eq!(page.len(), 1);
    assert_eq!(text.slice(page[0].range.clone()).to_string(), "visble");
}
