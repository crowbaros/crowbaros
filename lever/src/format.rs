//! Text formatting every harness adapter shares: a change as a line diff, a
//! detail kept to a bounded length, and harness IDs redacted.

/// The longest a request's detail grows: a change to a long file is shown in
/// part, and says how much was left out.
const MAX_DETAIL_LINES: usize = 400;
/// Lines of a file shown around a change, as a diff has them.
const DIFF_CONTEXT: usize = 3;

pub(crate) fn escape_prompt_json(json: &str) -> String {
    json.replace('$', "\\u0024")
        .replace('@', "\\u0040")
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
}

/// The change from `old` to `new` as lines that begin `-` and `+`, with a few
/// unchanged lines around it that begin with a space.
pub(crate) fn line_diff(old: Option<&str>, new: &str) -> String {
    let old_lines: Vec<&str> = old.map_or_default(|o| o.lines().collect());
    let new_lines: Vec<&str> = new.lines().collect();
    let prefix = old_lines.iter().zip(&new_lines).take_while(|(a, b)| a == b).count();
    let suffix = old_lines[prefix..]
        .iter()
        .rev()
        .zip(new_lines[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let before = &old_lines[prefix.saturating_sub(DIFF_CONTEXT)..prefix];
    let removed = &old_lines[prefix..old_lines.len() - suffix];
    let added = &new_lines[prefix..new_lines.len() - suffix];
    let after = &new_lines[new_lines.len() - suffix..(new_lines.len() - suffix + DIFF_CONTEXT).min(new_lines.len())];

    let budget = MAX_DETAIL_LINES.saturating_sub(before.len() + after.len());
    let (keep_removed, keep_added) = if removed.len() + added.len() <= budget {
        (removed.len(), added.len())
    } else {
        let half = budget / 2;
        let keep_removed = removed.len().min(half.max(budget.saturating_sub(added.len())));
        (keep_removed, added.len().min(budget - keep_removed))
    };
    let mut out: Vec<String> = Vec::new();
    out.extend(before.iter().map(|l| format!(" {l}")));
    out.extend(removed[..keep_removed].iter().map(|l| format!("-{l}")));
    if keep_removed < removed.len() {
        out.push(format!("… {} more lines taken out", removed.len() - keep_removed));
    }
    out.extend(added[..keep_added].iter().map(|l| format!("+{l}")));
    if keep_added < added.len() {
        out.push(format!("… {} more lines put in", added.len() - keep_added));
    }
    out.extend(after.iter().map(|l| format!(" {l}")));
    out.join("\n")
}

pub(crate) fn truncate_detail_lines(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= MAX_DETAIL_LINES {
        return text.to_string();
    }
    let keep = MAX_DETAIL_LINES.saturating_sub(1);
    let mut out: Vec<String> = lines[..keep].iter().map(|l| (*l).to_string()).collect();
    out.push(format!("… {} more lines", lines.len() - keep));
    out.join("\n")
}

pub(crate) fn truncate_output_lines(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= MAX_DETAIL_LINES {
        return text.to_string();
    }
    let start = MAX_DETAIL_LINES / 4;
    let end = lines.len() - (MAX_DETAIL_LINES - start - 1);
    let left_out = format!("… {} lines left out", end - start);
    [&lines[..start], &[left_out.as_str()], &lines[end..]]
        .concat()
        .join("\n")
}

/// Puts `[redacted]` where `input` has one of `ids` as a whole word.
pub(crate) fn redact_ids(input: &str, mut ids: Vec<&str>) -> String {
    ids.retain(|id| !id.is_empty());
    ids.sort_by(|a, b| b.len().cmp(&a.len()).then(a.cmp(b)));
    ids.dedup();
    let mut out = input.to_string();
    for id in ids {
        let mut redacted = String::with_capacity(out.len());
        let mut from = 0;
        while let Some(found) = out[from..].find(id) {
            // Index `out` directly so back-to-back matches still inspect the true preceding char.
            let (at, end) = (from + found, from + found + id.len());
            let before = out[..at].chars().next_back();
            let after = out[end..].chars().next();
            let whole = !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric);
            redacted.push_str(&out[from..at]);
            redacted.push_str(if whole { "[redacted]" } else { id });
            from = end;
        }
        redacted.push_str(&out[from..]);
        out = redacted;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{line_diff, redact_ids, truncate_output_lines};

    const MAX_DETAIL_LINES: usize = 400;

    #[test]
    fn an_id_is_redacted_as_a_whole_word_and_the_longest_first() {
        assert_eq!(
            redact_ids("failed on call-10 after call-1", vec!["call-1", "call-10"]),
            "failed on [redacted] after [redacted]"
        );
        assert_eq!(redact_ids("vec1 failed in c1", vec!["c1"]), "vec1 failed in [redacted]");
        assert_eq!(
            redact_ids("failed after 10 seconds", vec!["1"]),
            "failed after 10 seconds"
        );
        assert_eq!(
            redact_ids("session s-9: s-9.", vec!["s-9", ""]),
            "session [redacted]: [redacted]."
        );
        assert_eq!(redact_ids("c1c1 and ac1c1", vec!["c1"]), "c1c1 and ac1c1");
        assert_eq!(redact_ids("c1 c1", vec!["c1"]), "[redacted] [redacted]");
    }

    #[test]
    fn long_output_keeps_its_first_and_last_lines_around_what_was_left_out() {
        let output = |lines: usize| (1..=lines).map(|n| n.to_string()).collect::<Vec<_>>().join("\n");
        assert_eq!(truncate_output_lines(&output(400)), output(400));
        let shown = truncate_output_lines(&output(1000));
        let lines: Vec<&str> = shown.lines().collect();
        assert_eq!(lines.len(), MAX_DETAIL_LINES);
        assert_eq!(lines[99..102], ["100", "… 601 lines left out", "702"]);
        assert_eq!((lines[0], lines[399]), ("1", "1000"));
    }

    #[test]
    fn a_change_shows_as_the_lines_it_removes_and_adds_with_a_few_around_it() {
        assert_eq!(
            line_diff(Some("alpha line\n"), "beta line\n"),
            "-alpha line\n+beta line"
        );
        assert_eq!(line_diff(None, "hello\nworld\n"), "+hello\n+world");
        let old = "1\n2\n3\n4\n5\n6\n7\n8\n9\n";
        let new = "1\n2\n3\n4\nfive\n6\n7\n8\n9\n";
        assert_eq!(line_diff(Some(old), new), " 2\n 3\n 4\n-5\n+five\n 6\n 7\n 8");
        let long: String = (0..1000).map(|n| format!("{n}\n")).collect();
        let shown = line_diff(None, &long);
        assert_eq!(shown.lines().count(), MAX_DETAIL_LINES + 1);
        assert!(shown.ends_with("… 600 more lines put in"));

        let old: String = (0..450).map(|n| format!("old {n}\n")).collect();
        let new: String = (0..450).map(|n| format!("new {n}\n")).collect();
        let shown = line_diff(Some(&old), &new);
        let lines: Vec<&str> = shown.lines().collect();
        assert_eq!(lines.len(), MAX_DETAIL_LINES + 2);
        assert_eq!(lines[0], "-old 0");
        assert!(lines.contains(&"… 250 more lines taken out"), "{shown}");
        assert!(lines.contains(&"+new 0"), "{shown}");
        assert_eq!(lines.last(), Some(&"… 250 more lines put in"));
    }
}
