//! Text from a caller, written so that the ask shows it as it is.

use crowbar_ipc::root_helper::misleads;
use std::fmt::Write as _;

/// Quotes one word of a command for the ask so the person sees exactly where
/// each argument begins and ends: a word of only plain characters stands as
/// it is, and any other is put in single quotes. A word holding a character that
/// [`misleads`] or a backslash is written `$'...'`, with each of them escaped,
/// so no argument can break a line of the ask, hide in white space, reorder
/// what the person reads, or pose as another field of it, on the card or at a
/// terminal.
pub(super) fn quote_word(word: &str) -> String {
    quote(word, misleads)
}

/// Quotes a path or a line of a file as [`quote_word`] does, and escapes each
/// character that [`misorders`] text too, so what is drawn stands in the
/// file's order.
pub(super) fn quote_in_order(word: &str) -> String {
    quote(word, misorders)
}

fn quote(word: &str, escaped: fn(char) -> bool) -> String {
    let plain = !word.is_empty()
        && word
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_@%+=:,./-".contains(&b));
    if plain {
        return word.to_string();
    }
    if !word.chars().any(|c| escaped(c) || c == '\\') {
        return format!("'{}'", word.replace('\'', "'\\''"));
    }
    let mut out = String::from("$'");
    for c in word.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if escaped(c) => {
                let _ = write!(out, "\\u{{{:04X}}}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

/// Whether a character [`misleads`], or belongs to a script written from right
/// to left. Such a letter needs no control character to draw the words, numbers
/// and signs around it in another order. It is plain text all the same, so a
/// file that holds one can be changed, and only a tab of those that mislead
/// gets this far in a file.
pub(super) fn misorders(c: char) -> bool {
    misleads(c)
        || matches!(
            c,
            '\u{0590}'..='\u{08FF}'
                | '\u{FB1D}'..='\u{FDFF}'
                | '\u{FE70}'..='\u{FEFF}'
                | '\u{10800}'..='\u{10FFF}'
                | '\u{1E800}'..='\u{1EFFF}'
        )
}
