use similar::{DiffOp, TextDiff};
use std::ops::Range;
use std::time::{Duration, Instant};

const MERGE_TIME: Duration = Duration::from_millis(500);

#[derive(PartialEq, Eq)]
struct Edit<'a> {
    replaces: Range<usize>,
    with: Vec<&'a str>,
}

/// The edits that turn one text into another. An edit that touches the one
/// before it is part of it.
fn edits<'a>(diff: &TextDiff<'a, 'a, 'a, str>) -> Vec<Edit<'a>> {
    let mut edits: Vec<Edit<'a>> = Vec::new();
    let (mut old, mut new) = (0, 0);
    for op in diff.ops() {
        let (from, start) = (old, new);
        old += op.old_range().len();
        new += op.new_range().len();
        if matches!(op, DiffOp::Equal { .. }) {
            continue;
        }
        let with = &diff.new_slices()[start..new];
        match edits.last_mut() {
            Some(last) if last.replaces.end == from => {
                last.replaces.end = old;
                last.with.extend(with);
            }
            _ => edits.push(Edit {
                replaces: from..old,
                with: with.to_vec(),
            }),
        }
    }
    edits
}

fn apply<'a>(lines: &[&str], edits: impl IntoIterator<Item = &'a Edit<'a>>) -> Option<String> {
    let mut text = String::new();
    let mut at = 0;
    for edit in edits {
        text.extend(lines.get(at..edit.replaces.start)?.iter().copied());
        text.extend(edit.with.iter().copied());
        at = edit.replaces.end;
    }
    text.extend(lines.get(at..)?.iter().copied());
    Some(text)
}

pub(super) struct Hunk {
    pub(super) bytes: Range<usize>,
    pub(super) line: u32,
    pub(super) replacement: String,
}

pub(super) fn split(base: &str, changed: &str) -> Option<Vec<Hunk>> {
    let diff = TextDiff::configure().timeout(MERGE_TIME).diff_lines(base, changed);
    let edits = edits(&diff);
    if apply(diff.old_slices(), &edits)? != changed {
        return None;
    }
    let mut offsets = vec![0];
    for line in diff.old_slices() {
        offsets.push(offsets.last()? + line.len());
    }
    edits
        .into_iter()
        .map(|edit| {
            Some(Hunk {
                bytes: *offsets.get(edit.replaces.start)?..*offsets.get(edit.replaces.end)?,
                line: edit.replaces.start as u32 + 1,
                replacement: edit.with.concat(),
            })
        })
        .collect()
}

/// Joins two edits of one text, or returns none when they meet: when they
/// change the same line or lines next to each other.
pub(super) fn merge(base: &str, one: &str, other: &str) -> Option<String> {
    let until = Instant::now() + MERGE_TIME;
    let diff = |text| TextDiff::configure().deadline(until).diff_lines(base, text);
    let (first, second) = (diff(one), diff(other));
    let lines = first.old_slices();
    let (ours, theirs) = (edits(&first), edits(&second));
    if apply(lines, &ours)? != one || apply(lines, &theirs)? != other {
        return None;
    }
    let mut theirs = theirs.iter().peekable();
    let mut joined = Vec::new();
    for edit in &ours {
        while let Some(before) = theirs.next_if(|their| their.replaces.end < edit.replaces.start) {
            joined.push(before);
        }
        if theirs.next_if(|their| *their == edit).is_none()
            && theirs
                .peek()
                .is_some_and(|their| their.replaces.start <= edit.replaces.end)
        {
            return None;
        }
        joined.push(edit);
    }
    joined.extend(theirs);
    apply(lines, joined)
}

#[cfg(test)]
mod tests {
    use super::merge;
    use proptest::prelude::*;

    fn text() -> impl Strategy<Value = String> {
        proptest::collection::vec("[abc]{0,2}(\n|\r\n)", 0..12).prop_map(|lines| lines.concat())
    }

    proptest! {
        #[test]
        fn an_edit_joined_with_no_edit_is_that_edit_in_either_order(base in text(), edited in text()) {
            prop_assert_eq!(merge(&base, &edited, &base), Some(edited.clone()));
            prop_assert_eq!(merge(&base, &base, &edited), Some(edited.clone()));
            prop_assert_eq!(merge(&base, &edited, &edited), Some(edited));
        }

        #[test]
        fn the_order_of_two_edits_does_not_matter(base in text(), one in text(), other in text()) {
            prop_assert_eq!(merge(&base, &one, &other), merge(&base, &other, &one));
        }

        #[test]
        fn edits_with_a_line_between_them_are_both_kept_and_edits_of_one_line_never_join(
            count in 3usize..20, first in 0usize..20, second in 0usize..20,
        ) {
            let (first, second) = (first % count, second % count);
            let base: Vec<_> = (0..count).map(|line| format!("line {line}\n")).collect();
            let with = |edits: &[(usize, &str)]| {
                let mut lines = base.clone();
                for (line, text) in edits {
                    lines[*line] = format!("{text}\n");
                }
                lines.concat()
            };
            let merged = merge(&base.concat(), &with(&[(first, "ours")]), &with(&[(second, "theirs")]));
            if first.abs_diff(second) > 1 {
                prop_assert_eq!(merged, Some(with(&[(first, "ours"), (second, "theirs")])));
            } else {
                prop_assert_eq!(merged, None);
            }
        }
    }
}
