// SPDX-License-Identifier: MIT
//! Text from outside, made safe to show.

use crowbar_ipc::root_helper::unseen;

/// The words of a text from outside on one line of at most `limit` characters, or
/// nothing if none of them can be seen. What [`unseen`] names counts as a space.
pub(crate) fn plain_line(text: &str, limit: usize) -> Option<String> {
    let shown: String = text.chars().map(|c| if unseen(c) { ' ' } else { c }).collect();
    let words = shown.split_whitespace().collect::<Vec<_>>().join(" ");
    let short: String = words.chars().take(limit).collect();
    let short = short.trim_end();
    (!short.is_empty()).then(|| short.to_owned())
}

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

/// A size as a person reads it: `504 MB`, `12 KB`, `310 bytes`.
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return format!("{bytes} bytes");
    }
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 999.5 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    if value < 9.95 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_size_is_shown_as_a_person_reads_it() {
        assert_eq!(size(310), "310 bytes");
        assert_eq!(size(12_400), "12 KB");
        assert_eq!(size(1_500), "1.5 KB");
        assert_eq!(size(504_000_000), "504 MB");
        assert_eq!(size(999_999), "1.0 MB");
        assert_eq!(size(2_300_000_000), "2.3 GB");
    }
}
