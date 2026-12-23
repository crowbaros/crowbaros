// SPDX-License-Identifier: MIT
//! Characters that would show a person something other than what is there.
//!
//! A file from a system copy that holds one that [`misleads`] is refused. In
//! the words of any other act the root helper escapes it, and Fulcrum's card
//! escapes the same ones again. `crowbar-actions` escapes the [`unseen`] ones
//! in the text it shows from outside.

/// Whether `c` is a control character, reorders or breaks the text around it,
/// or draws nothing.
pub const fn unseen(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{AD}'
                | '\u{34F}'
                | '\u{61C}'
                | '\u{115F}'..='\u{1160}'
                | '\u{17B4}'..='\u{17B5}'
                | '\u{180B}'..='\u{180F}'
                | '\u{200B}'..='\u{200F}'
                | '\u{2028}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}'
                | '\u{3164}'
                | '\u{FEFF}'
                | '\u{FFA0}'
                | '\u{FFF0}'..='\u{FFF8}'
                | '\u{1BCA0}'..='\u{1BCA3}'
                | '\u{1D173}'..='\u{1D17A}'
                | '\u{E0000}'..='\u{E0FFF}'
        )
}

/// Whether `c` is [`unseen`], a space other than U+0020, a variation
/// selector, or one the ask's fonts draw as nothing: the blank braille
/// pattern and the annotation characters.
pub fn misleads(c: char) -> bool {
    unseen(c)
        || c != ' ' && c.is_whitespace()
        || matches!(c, '\u{2800}' | '\u{FE00}'..='\u{FE0F}' | '\u{FFF9}'..='\u{FFFC}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_misleads_is_all_that_draws_nothing_or_as_another_space() {
        for c in [
            '\u{7}',
            '\n',
            '\t',
            '\u{1b}',
            '\u{85}',
            '\u{a0}',
            '\u{ad}',
            '\u{61c}',
            '\u{1680}',
            '\u{180e}',
            '\u{2003}',
            '\u{200b}',
            '\u{200d}',
            '\u{200e}',
            '\u{2028}',
            '\u{2029}',
            '\u{202e}',
            '\u{202f}',
            '\u{205f}',
            '\u{2060}',
            '\u{2066}',
            '\u{2069}',
            '\u{2800}',
            '\u{3000}',
            '\u{3164}',
            '\u{fe0f}',
            '\u{feff}',
            '\u{fff9}',
            '\u{fffc}',
            '\u{e0041}',
            '\u{e0100}',
        ] {
            assert!(misleads(c), "{c:?}");
        }
        for c in (' '..='~').chain([
            '\u{e9}',
            '\u{5d0}',
            '\u{627}',
            '\u{65e5}',
            '\u{2014}',
            '\u{fffd}',
            '\u{1f600}',
        ]) {
            assert!(!misleads(c), "{c:?}");
        }
    }
}
