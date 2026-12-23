// SPDX-License-Identifier: MIT
//! Text from outside, made safe to show.

/// Text someone else chose, such as a window's title or a network's name, as
/// a terminal may show it. A control character in it (a newline, or an escape
/// that would redraw the terminal) is written as an escape of Rust's instead.
pub fn printable(text: &str) -> String {
    text.chars()
        .map(|c| {
            // Also escape zero-width marks and bidi overrides that hide or reorder terminal text.
            if c.is_control()
                || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
            {
                c.escape_default().to_string()
            } else {
                c.to_string()
            }
        })
        .collect()
}
