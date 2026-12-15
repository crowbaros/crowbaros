// SPDX-License-Identifier: MIT

use std::ops::Range;

use unicode_properties::{GeneralCategoryGroup, UnicodeEmoji, UnicodeGeneralCategory};

pub(super) fn path(text: &str) -> bool {
    text.starts_with('/')
        || text.starts_with("~/")
        || text.starts_with("./")
        || text.starts_with("../")
        || text.as_bytes().get(1..3) == Some(b":\\")
}

pub(super) fn quoted(text: &str) -> usize {
    let mut escaped = false;
    for (index, ch) in text[1..].char_indices() {
        if escaped {
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '"' {
            return index + 2;
        }
    }
    text.len()
}

fn mark(ch: char) -> bool {
    !ch.is_ascii() && ch.general_category_group() == GeneralCategoryGroup::Mark
}

fn emoji(ch: char) -> bool {
    !ch.is_ascii() && ch.is_emoji_char_or_emoji_component()
}

fn part(ch: char) -> bool {
    !emoji(ch) && (ch.is_alphabetic() || mark(ch) || matches!(ch, '\'' | '’'))
}

pub(super) fn word_start(text: &str, offset: usize) -> usize {
    if text[offset..].starts_with(part) {
        text[..offset].trim_end_matches(part).len()
    } else {
        offset
    }
}

pub(super) fn word_end(text: &str, offset: usize) -> usize {
    if text[..offset].ends_with(part) {
        text.len() - text[offset..].trim_start_matches(part).len()
    } else {
        offset
    }
}

fn escape(text: &str) -> bool {
    text.starts_with('\\') && text.as_bytes().get(1).is_some_and(u8::is_ascii_punctuation)
}

fn in_token(ch: char, rest: &str) -> bool {
    if emoji(ch) || matches!(ch, '0'..='9' | '#') && rest[1..].starts_with(['\u{fe0f}', '\u{20e3}']) {
        return false;
    }
    ch.is_alphanumeric()
        || mark(ch)
        || matches!(
            ch,
            '\'' | '’' | '.' | '-' | '_' | '/' | '\\' | '$' | '@' | '+' | '=' | '#' | '%' | ':'
        )
}

fn prose_word(token: &str) -> bool {
    let mut lower = false;
    let mut capitals = 0;
    let mut letter = false;
    let mut apostrophe = false;
    for ch in token.chars() {
        if mark(ch) && letter && !apostrophe {
            continue;
        }
        if matches!(ch, '\'' | '’') && letter && !apostrophe {
            apostrophe = true;
            continue;
        }
        if !ch.is_alphabetic() || mark(ch) || (lower && ch.is_uppercase()) {
            return false;
        }
        letter = true;
        capitals += usize::from(ch.is_uppercase());
        lower |= ch.is_lowercase();
        if lower && capitals > 1 {
            return false;
        }
        apostrophe = false;
    }
    letter && !apostrophe
}

pub(super) fn next(rest: &str, markdown: bool, word: impl FnOnce(Range<usize>)) -> usize {
    if rest.starts_with(mark) {
        return rest.len() - rest.trim_start_matches(mark).len();
    }
    if markdown && let Some(entity) = rest.strip_prefix('&') {
        let name = entity.trim_start_matches(|ch: char| ch.is_ascii_alphanumeric() || ch == '#');
        if name.starts_with(';') {
            return rest.len() - name.len() + 1;
        }
    }
    if markdown && escape(rest) {
        return 2;
    }
    let end = rest
        .char_indices()
        .find(|&(offset, ch)| !in_token(ch, &rest[offset..]) || (markdown && ch == '\\' && escape(&rest[offset..])))
        .map_or(rest.len(), |(offset, _)| offset);
    if end == 0 {
        return rest.chars().next().map_or(0, char::len_utf8);
    }
    let raw = &rest[..end];
    if raw.contains("://") || raw.starts_with("www.") {
        return rest
            .find(|ch: char| ch.is_whitespace() || matches!(ch, ']' | '>' | '`'))
            .unwrap_or(rest.len());
    }
    let edge = |ch| matches!(ch, '\'' | '’') || (markdown && ch == '_');
    let inner = raw.trim_start_matches(edge);
    let token = inner.trim_end_matches(|ch| edge(ch) || matches!(ch, '.' | ':'));
    if prose_word(token) {
        let start = raw.len() - inner.len();
        word(start..start + token.len());
    }
    end
}
