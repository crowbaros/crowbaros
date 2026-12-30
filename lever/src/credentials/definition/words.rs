use super::{reference, reference_end, variable_name};

#[derive(Clone, Copy)]
pub(super) enum Boundary {
    Argument,
    Field,
}

fn quote(text: &str) -> Option<&'static str> {
    [r#"\""#, "\"", "'", "`"]
        .into_iter()
        .find(|mark| text.starts_with(mark))
}

#[derive(Clone, Copy, Default)]
struct Wrapping {
    quotes: [&'static str; 4],
}

impl Wrapping {
    fn through(mut self, mut text: &str) -> Self {
        let mut opening = true;
        while let Some(ch) = text.chars().next() {
            if let Some(mark) = quote(text) {
                if self.quotes[0] == mark {
                    self.quotes.rotate_left(1);
                    self.quotes[3] = "";
                } else if (opening || mark == "`") && !self.quotes.contains(&mark) {
                    self.quotes.rotate_right(1);
                    self.quotes[0] = mark;
                }
                text = &text[mark.len()..];
            } else {
                if matches!(ch, '\n' | '\r') {
                    self = Self::default();
                }
                text = &text[ch.len_utf8()..];
            }
            opening = !ch.is_alphanumeric();
        }
        self
    }
}

#[derive(Clone, Copy)]
pub(super) struct Word<'a> {
    pub(super) raw: &'a str,
    pub(super) source: &'a str,
    wrapping: Wrapping,
}

fn separator(c: char) -> bool {
    c.is_whitespace() || matches!(c, ',' | '[' | ']')
}

fn list_marker(raw: &str, after: &str) -> bool {
    let marker = matches!(raw, "*" | "-" | "+")
        || raw
            .strip_suffix(['.', ')'])
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    marker
        && after.starts_with([' ', '\t'])
        && after
            .trim_start_matches([' ', '\t'])
            .chars()
            .next()
            .is_some_and(|c| !c.is_whitespace())
}

pub(super) fn words(text: &str) -> impl Iterator<Item = Word<'_>> + Clone {
    let mut rest = text;
    let mut start = true;
    let mut context = Wrapping::default();
    text.split_inclusive(separator).filter_map(move |piece| {
        let source = rest;
        let wrapping = context;
        context = context.through(piece);
        rest = &rest[piece.len()..];
        let raw = piece.trim_end_matches(separator);
        let prefix = start && (raw.trim_matches('>').is_empty() || list_marker(raw, &source[raw.len()..]));
        let fence = start
            && raw
                .strip_prefix("```")
                .or_else(|| raw.strip_prefix("~~~"))
                .is_some_and(|language| {
                    language
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'+'))
                });
        start = piece.ends_with(['\n', '\r']) || prefix;
        (!raw.is_empty() && !prefix && !fence).then_some(Word { raw, source, wrapping })
    })
}

pub(super) fn unwrapped(word: &str) -> &str {
    let word = word.strip_prefix(r#"\""#).unwrap_or(word);
    let outer = word.trim_end_matches(['\'', '`', '*', '_', '~', ',', '.', ';', '!', '?', ')']);
    let end = outer.trim_end_matches('}');
    let word = if end.ends_with('"') { end } else { word };
    word.trim_matches([
        '"', '\'', '`', '*', '_', '~', ',', '.', ';', '!', '?', '(', ')', '[', ']',
    ])
}

fn word_end(rest: &str) -> bool {
    rest.is_empty() || rest.starts_with(char::is_whitespace)
}

fn field_separator(rest: &str) -> bool {
    rest.strip_prefix(',').is_some_and(|next| {
        word_end(next)
            || next.starts_with(['"', '\'', '{', '['])
            || next.split_once('=').is_some_and(|(key, _)| variable_name(key))
    })
}

fn emphasized(raw: &str) -> bool {
    let outer = raw.trim_end_matches(['.', ';', '!', '?', ')']);
    ["**", "*", "__", "_", "~~"].iter().any(|marker| {
        outer
            .strip_prefix(marker)
            .and_then(|s| s.strip_suffix(marker))
            .is_some_and(reference)
    })
}

impl<'a> Word<'a> {
    pub(super) fn parameter(value: &'a str) -> Self {
        Self {
            raw: value,
            source: value,
            wrapping: Wrapping::default(),
        }
    }

    pub(super) fn after(self, bytes: usize) -> Self {
        Self {
            raw: &self.raw[bytes..],
            source: &self.source[bytes..],
            wrapping: self.wrapping.through(&self.raw[..bytes]),
        }
    }

    fn ends(self, mut rest: &str, end: Boundary, mut closed: Option<&str>) -> bool {
        let mut field = closed.is_some() && matches!(end, Boundary::Field);
        for outer in self.wrapping.quotes {
            if outer.is_empty() {
                break;
            }
            if field {
                rest = rest.trim_start_matches(['}', ']']);
            }
            let Some(tail) = rest.strip_prefix(outer) else {
                if closed.is_none() && outer != "`" {
                    return false;
                }
                break;
            };
            closed = Some(outer);
            rest = tail;
            field = outer == "\"";
        }
        if field {
            let tail = rest.trim_start_matches(['}', ']']);
            if field_separator(tail) {
                return true;
            }
            if tail.len() < rest.len() {
                return word_end(tail.trim_start_matches(['.', ';', '!', '?', ')']));
            }
        }
        match closed {
            None => word_end(rest.trim_start_matches(['.', ';', '?', ')', '}', ']', ','])),
            Some("`") => word_end(rest.trim_start_matches(['.', ';', '!', '?', ')', ','])),
            Some(_) => {
                let tail = rest.trim_start_matches(')');
                word_end(tail.strip_prefix(';').unwrap_or(tail))
            }
        }
    }

    pub(super) fn starts_quoted(self) -> bool {
        quote(self.raw).is_some()
    }

    pub(super) fn quoted(self, end: Boundary) -> Option<&'a str> {
        let mark = quote(self.raw)?;
        let (value, rest) = self.source[mark.len()..].split_once(mark)?;
        (!value.contains(['\r', '\n']) && self.ends(rest, end, Some(mark))).then_some(value)
    }

    pub(super) fn literal(self, end: Boundary) -> bool {
        if self.starts_quoted() {
            return self
                .quoted(end)
                .is_none_or(|value| !value.is_empty() && !reference(value));
        }
        if let Some(rest) = reference_end(self.source) {
            if let Some(next) = rest.strip_prefix('&')
                && next.split_once('=').is_some_and(|(key, _)| variable_name(key))
            {
                return false;
            }
            return !self.ends(rest, end, None);
        }
        !self.raw.is_empty()
            && (!(reference(self.raw) || emphasized(self.raw)) || !self.ends(&self.source[self.raw.len()..], end, None))
    }
}
