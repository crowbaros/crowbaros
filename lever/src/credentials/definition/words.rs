mod context;

use super::{reference, reference_end};
use context::{Context, Quote};

#[derive(Clone, Copy)]
pub(super) struct Word<'a> {
    pub(super) raw: &'a str,
    pub(super) source: &'a str,
    context: Context,
    document: &'a str,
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
    let mut context = Context::default();
    text.split_inclusive(separator).filter_map(move |piece| {
        let source = rest;
        let before = context;
        context = context.through(text, source, piece.len());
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
        (!raw.is_empty() && !prefix && !fence).then_some(Word {
            raw,
            source,
            context: before,
            document: text,
        })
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
            context: Context::default(),
            document: value,
        }
    }

    pub(super) fn after(self, bytes: usize) -> Self {
        Self {
            raw: &self.raw[bytes..],
            source: &self.source[bytes..],
            context: self.context.through(self.document, self.source, bytes),
            document: self.document,
        }
    }

    pub(super) fn form(self) -> bool {
        self.context
            .form(&self.document[..self.document.len() - self.source.len()])
    }

    pub(super) fn starts_quoted(self) -> bool {
        Quote::at(self.raw).is_some()
    }

    pub(super) fn quoted(self) -> Option<&'a str> {
        let quote = Quote::at(self.raw)?;
        let mark = quote.mark();
        let (value, rest) = self.source[mark.len()..].split_once(mark)?;
        (!value.contains(['\r', '\n']) && self.context.ends(rest, Some(quote))).then_some(value)
    }

    pub(super) fn literal(self) -> bool {
        if self.starts_quoted() {
            return self.quoted().is_none_or(|value| !value.is_empty() && !reference(value));
        }
        if let Some(rest) = reference_end(self.source) {
            return !self.context.ends(rest, None);
        }
        !self.raw.is_empty() && (!emphasized(self.raw) || !self.context.ends(&self.source[self.raw.len()..], None))
    }
}
