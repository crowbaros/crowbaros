// SPDX-License-Identifier: MIT
//! Where in a thread a quote came from: the thread, the message, and the
//! message's text on each side of the selection. The Agent is told this
//! place with the quote, and the drawer reads it back from a sent message to
//! show the quote between the words around it.

use std::{fmt::Write as _, ops::Range};

use crowbar_protocol::lever::{ForkMessage, ForkPoint, LinkTarget, THREAD_LINK_PREFIX, message_fragment, message_link};
use serde::{Deserialize, Serialize};

/// The most characters of a message's text kept on each side of a selection.
pub(crate) const AROUND_CHARS: usize = 32;

const MAX_TITLE_CHARS: usize = crowbar_protocol::quote::MAX_TITLE_CHARS;

/// Where in a thread a quote's words were selected.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct QuotePlace {
    pub(crate) thread: String,
    /// The message within the thread, when the words were in one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) point: Option<ForkPoint>,
    /// The thread's title when the words were quoted.
    #[serde(default)]
    pub(crate) title: String,
    /// Up to [`AROUND_CHARS`] characters of the message just before the words.
    pub(crate) before: String,
    /// Up to [`AROUND_CHARS`] characters of the message just after the words.
    pub(crate) after: String,
    /// Which of the places in the message with the same words and the same
    /// text around them this is, counting from one.
    #[serde(default = "one")]
    pub(crate) nth: u32,
    /// How many places in the message have the same words and the same text
    /// around them.
    #[serde(default = "one")]
    pub(crate) of: u32,
}

fn one() -> u32 {
    1
}

/// Where words selected in a message's text are, before their thread and
/// title are known.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Around {
    pub(crate) before: String,
    pub(crate) after: String,
    pub(crate) nth: u32,
    pub(crate) of: u32,
}

/// The text around `selected` in `text`, and which of the places with the
/// same words and the same text around them it is. `None` when `selected`
/// is empty, out of `text`, or splits a character.
pub(crate) fn around(text: &str, selected: Range<usize>) -> Option<Around> {
    if selected.start >= selected.end
        || selected.end > text.len()
        || !text.is_char_boundary(selected.start)
        || !text.is_char_boundary(selected.end)
    {
        return None;
    }
    let before_start = text[..selected.start]
        .char_indices()
        .rev()
        .take(AROUND_CHARS)
        .last()
        .map_or(selected.start, |(at, _)| at);
    let after_end = text[selected.end..]
        .char_indices()
        .nth(AROUND_CHARS)
        .map_or(text.len(), |(at, _)| selected.end + at);
    let before = &text[before_start..selected.start];
    let after = &text[selected.end..after_end];
    let words = &text[selected.clone()];
    let mut nth = 0;
    let mut of = 0;
    for start in places(text, before, words, after) {
        of += 1;
        if start <= selected.start {
            nth = of;
        }
    }
    Some(Around {
        before: before.to_string(),
        after: after.to_string(),
        nth: u32::try_from(nth).ok()?,
        of: u32::try_from(of).ok()?,
    })
}

/// The words a quote takes from `selected` in `text`. Prose keeps no space
/// at either end. Code keeps the indentation of its first line and drops
/// the blank lines before it and the space after it. `None` when nothing
/// but space is selected.
pub(crate) fn sent_words(text: &str, selected: Range<usize>, code: bool) -> Option<Range<usize>> {
    let part = text.get(selected.clone())?;
    let first = part.find(|c: char| !c.is_whitespace())?;
    let start = if code {
        part[..first].rfind('\n').map_or(0, |at| at + 1)
    } else {
        first
    };
    Some(selected.start + start..selected.start + part.trim_end().len())
}

/// Where `words` begin in `text` with `before` just ahead of them and
/// `after` just behind, in order.
pub(crate) fn places<'a>(
    text: &'a str,
    before: &'a str,
    words: &'a str,
    after: &'a str,
) -> impl Iterator<Item = usize> + 'a {
    let mut from = 0;
    std::iter::from_fn(move || {
        while from <= text.len() {
            let found = from + text[from..].find(words)?;
            from = found + text[found..].chars().next().map_or(1, char::len_utf8);
            let end = found + words.len();
            if text[..found].ends_with(before) && text[end..].starts_with(after) {
                return Some(found);
            }
        }
        None
    })
}

impl QuotePlace {
    /// The place of the words at `words` within `text`, the text of `point`
    /// in `thread` as the drawer shows it without what it adds.
    pub(crate) fn record(
        text: &str,
        words: Range<usize>,
        thread: &str,
        point: Option<ForkPoint>,
        title: &str,
    ) -> Option<Self> {
        if !local_thread(thread) {
            return None;
        }
        let Around { before, after, nth, of } = around(text, words)?;
        Some(Self {
            thread: thread.to_string(),
            point: point.filter(|point| message_fragment(*point).is_some()),
            title: clean_title(title),
            before,
            after,
            nth,
            of,
        })
    }

    pub(crate) fn quotes_person(&self) -> bool {
        self.point
            .is_some_and(|point| matches!(point.message, ForkMessage::Message | ForkMessage::Steer(_)))
    }

    pub(crate) fn marks_words(&self, text: &str, words: &str) -> bool {
        let Some(nth) = usize::try_from(self.nth).ok().and_then(|n| n.checked_sub(1)) else {
            return false;
        };
        places(text, &self.before, words, &self.after)
            .nth(nth)
            .and_then(|start| Self::record(text, start..start + words.len(), &self.thread, self.point, &self.title))
            .as_ref()
            == Some(self)
    }

    /// The address of the message, or of the thread when the words were not
    /// in a message. `None` for a thread that is not a local one.
    pub(crate) fn link(&self) -> Option<String> {
        if !local_thread(&self.thread) {
            return None;
        }
        match self.point {
            Some(point) => message_link(&self.thread, point),
            None => Some(format!("{THREAD_LINK_PREFIX}{}", self.thread)),
        }
    }

    /// The line a quote from a thread begins with in the message the Agent
    /// receives: the thread, the message, and the text around the words, set
    /// apart from the words themselves. `None` for a place that does not name
    /// a local thread and its message.
    pub(crate) fn header(&self) -> Option<String> {
        let link = self.link()?;
        let mut line = String::from("From ");
        if self.title.is_empty() {
            line.push_str("a thread");
        } else {
            line.push_str("thread ");
            push_literal(&mut line, &self.title);
        }
        let key = if self.point.is_some() { "message" } else { "thread" };
        let _ = write!(line, " ({key}: {link}, text before: ");
        push_literal(&mut line, &self.before);
        line.push_str(", text after: ");
        push_literal(&mut line, &self.after);
        if self.of > 1 {
            let _ = write!(line, ", occurrence: {} of {}", self.nth, self.of);
        }
        line.push_str("):");
        Some(line)
    }

    /// Reads back a line [`QuotePlace::header`] wrote, and only such a line:
    /// one that only looks like it is not a place.
    pub(crate) fn parse_header(line: &str) -> Option<Self> {
        let rest = line.strip_prefix("From ")?;
        let (title, rest) = if let Some(rest) = rest.strip_prefix("a thread (") {
            (String::new(), rest)
        } else {
            let (title, rest) = take_literal(rest.strip_prefix("thread ")?)?;
            (title, rest.strip_prefix(" (")?)
        };
        let (key, rest) = rest.split_once(": ")?;
        let (link, rest) = rest.split_once(", text before: ")?;
        let (before, rest) = take_literal(rest)?;
        let (after, rest) = take_literal(rest.strip_prefix(", text after: ")?)?;
        let (nth, of) = match rest.strip_prefix(", occurrence: ") {
            Some(counts) => {
                let (nth, of) = counts.strip_suffix("):")?.split_once(" of ")?;
                (nth.parse().ok()?, of.parse().ok()?)
            }
            None => (1, 1),
        };
        let (thread, point) = match (key, LinkTarget::parse(link)) {
            ("message", LinkTarget::Message(thread, point)) => (thread, Some(point)),
            ("thread", LinkTarget::Thread(thread)) => (thread, None),
            _ => return None,
        };
        let place = Self {
            thread: thread.to_string(),
            point,
            title,
            before,
            after,
            nth,
            of,
        };
        let bounded = place.before.chars().count() <= AROUND_CHARS
            && place.after.chars().count() <= AROUND_CHARS
            && place.title == clean_title(&place.title)
            && (1..=place.of).contains(&place.nth);
        (bounded && place.header().as_deref() == Some(line)).then_some(place)
    }

    /// The text before the words as a card shows it: on one line, and led by
    /// an ellipsis when the message goes on further back.
    pub(crate) fn shown_before(&self) -> String {
        let text = one_line(&self.before);
        if self.before.chars().count() >= AROUND_CHARS {
            format!("…{}", text.trim_start())
        } else {
            text
        }
    }

    /// The text after the words as a card shows it: on one line, and ended by
    /// an ellipsis when the message goes on further.
    pub(crate) fn shown_after(&self) -> String {
        let text = one_line(&self.after);
        if self.after.chars().count() >= AROUND_CHARS {
            format!("{}…", text.trim_end())
        } else {
            text
        }
    }

    /// The thread's title, or a name for it when it had none.
    pub(crate) fn name(&self) -> &str {
        if self.title.is_empty() { "A thread" } else { &self.title }
    }
}

/// What a link to a message calls it: the thread's title, and which message.
pub(crate) fn message_name(title: &str, point: Option<ForkPoint>) -> String {
    message_label(title, point, ' ')
}

pub(crate) fn message_label(title: &str, point: Option<ForkPoint>, space: char) -> String {
    match point {
        Some(ForkPoint { turn, message }) => match message {
            ForkMessage::Message => format!("{title} · turn{space}{turn}"),
            ForkMessage::Steer(index) => format!("{title} · turn{space}{turn}, follow-up{space}{}", index + 1),
            ForkMessage::Reply => format!("{title} · reply{space}{turn}"),
        },
        None => title.to_string(),
    }
}

fn local_thread(thread: &str) -> bool {
    LinkTarget::parse(&format!("{THREAD_LINK_PREFIX}{thread}")) == LinkTarget::Thread(thread)
}

fn clean_title(title: &str) -> String {
    let kept: String = title
        .chars()
        .filter(|c| c.is_whitespace() || !(c.is_control() || hidden(*c)))
        .collect();
    let line = kept.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= MAX_TITLE_CHARS {
        return line;
    }
    let mut cut: String = line.chars().take(MAX_TITLE_CHARS - 1).collect();
    cut.truncate(cut.trim_end().len());
    cut.push('…');
    cut
}

fn one_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for c in text.chars() {
        if c.is_whitespace() || c.is_control() || hidden(c) {
            space = true;
        } else {
            if space {
                out.push(' ');
            }
            space = false;
            out.push(c);
        }
    }
    if space {
        out.push(' ');
    }
    out
}

fn hidden(c: char) -> bool {
    matches!(
        c,
        '\u{00ad}'
            | '\u{061c}'
            | '\u{180e}'
            | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{2069}'
            | '\u{feff}'
            | '\u{e0000}'..='\u{e007f}'
    )
}

fn push_literal(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() || hidden(c) => {
                let _ = write!(out, "\\u{{{:x}}}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn take_literal(text: &str) -> Option<(String, &str)> {
    let mut chars = text.strip_prefix('"')?.char_indices();
    let mut out = String::new();
    while let Some((at, c)) = chars.next() {
        match c {
            '"' => return Some((out, &text[1 + at + 1..])),
            '\\' => match chars.next()?.1 {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                'u' => {
                    if chars.next()?.1 != '{' {
                        return None;
                    }
                    let mut hex = String::new();
                    loop {
                        match chars.next()?.1 {
                            '}' => break,
                            digit if digit.is_ascii_hexdigit() && hex.len() < 6 => hex.push(digit),
                            _ => return None,
                        }
                    }
                    out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
                }
                _ => return None,
            },
            c => out.push(c),
        }
    }
    None
}

#[cfg(test)]
#[path = "quote_place/tests.rs"]
mod tests;
