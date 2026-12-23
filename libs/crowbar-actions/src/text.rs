// SPDX-License-Identifier: MIT
//! Text from outside, made safe to show.

use crowbar_ipc::root_helper::unseen;

/// Text someone else chose, such as a window's title or a network's name, as
/// a terminal may show it. A control character in it (a newline, or an escape
/// that would redraw the terminal) or one that hides or reorders text is
/// written as an escape of Rust's instead.
pub fn printable(text: &str) -> String {
    text.chars()
        .map(|c| {
            if unseen(c) {
                c.escape_default().to_string()
            } else {
                c.to_string()
            }
        })
        .collect()
}
