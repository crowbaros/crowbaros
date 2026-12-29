// SPDX-License-Identifier: MIT

use super::super::{
    diff,
    pages::{PAGE, page},
};
use crowbar_protocol::{
    lever::{EMPTY_FILE_DIFF, TRUNCATED_DIFF},
    remote::lever::FileDiff,
};
use proptest::prelude::*;

fn read(stored: &str) -> (String, Vec<bool>) {
    let (mut whole, mut marks, mut offset) = (String::new(), Vec::new(), Some(0));
    while let Some(at) = offset {
        let Some(FileDiff::Text {
            text,
            next_offset,
            truncated,
        }) = diff(stored, at)
        else {
            panic!("no page at {at}")
        };
        assert!(text.len() <= PAGE);
        whole.push_str(&text);
        marks.push(truncated);
        offset = next_offset;
    }
    (whole, marks)
}

proptest! {
    #[test]
    fn pages_rebuild_the_text_in_whole_lines_where_a_line_fits(text in "[a日é\n]{0,80}", limit in 4usize..24) {
        let (mut whole, mut offset) = (String::new(), Some(0));
        while let Some(at) = offset {
            prop_assert_eq!(at as usize, whole.len());
            let (part, next) = page(&text, at, limit).unwrap();
            prop_assert!(part.len() <= limit);
            if next.is_some() {
                let left = &text[whole.len() + part.len()..];
                let following = if part.ends_with('\n') {
                    left.split_inclusive('\n').next()
                } else {
                    prop_assert!(!part.contains('\n'));
                    left.split_inclusive(|_| true).next()
                };
                prop_assert!(part.len() + following.unwrap().len() > limit);
            }
            whole.push_str(part);
            offset = next;
        }
        prop_assert_eq!(whole, text);
    }

    #[test]
    fn a_page_starts_only_on_a_character_of_the_text(text in "[a日é\n]{0,20}", offset in 0u32..70) {
        prop_assert_eq!(page(&text, offset, 8).is_some(), text.is_char_boundary(offset as usize));
    }

    #[test]
    fn a_diff_is_read_whole_without_the_words_lever_adds(
        lines in prop::collection::vec(("[-+ ]", "[a日é\"…]", 0usize..3000), 0..40),
        clipped in any::<bool>(),
    ) {
        let lines: Vec<_> = lines.into_iter().map(|(side, word, count)| side + &word.repeat(count)).collect();
        let patch = format!("@@ -1 +1 @@\n{}", lines.join("\n"));
        let stored = if clipped { format!("{patch}{TRUNCATED_DIFF}") } else { patch.clone() };
        let (whole, marks) = read(&stored);
        prop_assert_eq!(whole, patch);
        prop_assert!(marks.iter().all(|mark| *mark == clipped));
    }
}

#[test]
fn an_empty_file_has_an_empty_diff() {
    assert_eq!(read(EMPTY_FILE_DIFF), (String::new(), vec![false]));
}

#[test]
fn a_diff_lever_had_no_room_for_is_truncated_and_not_an_empty_file() {
    assert_eq!(read(TRUNCATED_DIFF), (String::new(), vec![true]));
}
