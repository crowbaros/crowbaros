mod command;

use super::super::{starts_assignment, variable_end};
use command::{Content, content, continued, form_option};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Quote {
    Single,
    Double,
    Escaped,
    Code,
}

impl Quote {
    pub(super) fn at(text: &str) -> Option<Self> {
        match text.as_bytes() {
            [b'\'', ..] => Some(Self::Single),
            [b'"', ..] => Some(Self::Double),
            [b'\\', b'"', ..] => Some(Self::Escaped),
            [b'`', ..] => Some(Self::Code),
            _ => None,
        }
    }

    pub(super) fn mark(self) -> &'static str {
        match self {
            Self::Single => "'",
            Self::Double => "\"",
            Self::Escaped => r#"\""#,
            Self::Code => "`",
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Frame {
    #[default]
    Root,
    Quoted(Quote, usize),
    Object,
    List,
    Parentheses,
    Substitution,
    Overflow,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Context<'a> {
    text: &'a str,
    frames: [Frame; 12],
}

fn word_end(rest: &str) -> bool {
    rest.is_empty() || rest.starts_with(char::is_whitespace)
}

fn argument_end(rest: &str) -> bool {
    word_end(rest.strip_prefix(';').unwrap_or(rest))
}

fn prose_continues(rest: &str) -> bool {
    rest.strip_prefix(',')
        .and_then(|next| next.strip_prefix([' ', '\t']))
        .is_some_and(|next| next.trim_start_matches([' ', '\t']).starts_with(char::is_alphabetic))
}

fn mapping_start(text: &str) -> bool {
    variable_end(text).is_some_and(|tail| tail.trim_start().starts_with([':', '=']))
}

fn next_field(rest: &str, frame: Frame) -> bool {
    rest.strip_prefix(',').is_some_and(|next| {
        word_end(next) || next.starts_with(['"', '\'', '{', '[']) || (frame == Frame::Object && mapping_start(next))
    })
}

fn opens_collection(before: &str, after: &str, outer: Frame, opener: char) -> bool {
    if before.ends_with('/') {
        return false;
    }
    let inner = after.trim_start();
    if let Some(mark) = Quote::at(inner) {
        return !matches!(outer, Frame::Quoted(active, _) if active == mark);
    }
    inner.starts_with(['{', '['])
        || (opener == '[' && inner.starts_with("--"))
        || (opener == '{' && mapping_start(inner))
}

fn member(before: &str, frame: Frame) -> bool {
    let before = before.trim_end();
    if frame == Frame::List {
        return before.rsplit_once(['[', ',']).is_some_and(|(_, prefix)| {
            let prefix = prefix.trim();
            prefix.is_empty()
                || prefix.strip_prefix("--").is_some_and(|flag| {
                    flag.trim_end_matches('=')
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                })
        });
    }
    before
        .strip_suffix([':', '='])
        .and_then(|key| key.rsplit_once(['{', ',']))
        .is_some_and(|(_, key)| {
            let key = key.trim();
            Quote::at(key).is_some_and(|mark| key.ends_with(mark.mark()))
                || variable_end(key).is_some_and(str::is_empty)
        })
}

impl<'a> Context<'a> {
    pub(super) fn new(text: &'a str) -> Self {
        Self {
            text,
            ..Self::default()
        }
    }

    fn push(&mut self, frame: Frame) {
        if self.frames.last() != Some(&Frame::Root) {
            self.frames[0] = Frame::Overflow;
            return;
        }
        self.frames.rotate_right(1);
        self.frames[0] = frame;
    }

    fn pop(&mut self) {
        self.frames[0] = Frame::Root;
        self.frames.rotate_left(1);
    }

    fn close_quote(&mut self, mark: Quote) -> bool {
        let Some(depth) = self
            .frames
            .iter()
            .take_while(|frame| matches!(frame, Frame::Object | Frame::List | Frame::Quoted(..)))
            .position(|frame| matches!(frame, Frame::Quoted(found, _) if *found == mark))
        else {
            return false;
        };
        for _ in 0..=depth {
            self.pop();
        }
        true
    }

    fn finish_line(&mut self) {
        let mut discard = 0;
        for (depth, frame) in self.frames.iter().enumerate() {
            match frame {
                Frame::Root | Frame::Substitution => break,
                Frame::List | Frame::Object if depth == 0 => break,
                Frame::List | Frame::Object => (),
                Frame::Quoted(..) | Frame::Overflow | Frame::Parentheses => discard = depth + 1,
            }
        }
        for _ in 0..discard {
            self.pop();
        }
    }

    pub(super) fn through(mut self, source: &str, bytes: usize) -> Self {
        let mut part = &source[..bytes];
        let end = self.text.len() - source.len() + bytes;
        while let Some(ch) = part.chars().next() {
            let before = &self.text[..end - part.len()];
            let top = self.frames[0];
            if matches!(ch, '\n' | '\r') {
                if !continued(before) {
                    self.finish_line();
                }
            } else if top != Frame::Overflow {
                if let Some(mark) = Quote::at(part) {
                    let possessive =
                        mark == Quote::Single && before.ends_with('`') && part[1..].starts_with(char::is_alphabetic);
                    if !possessive
                        && !self.close_quote(mark)
                        && (mark == Quote::Code || !before.ends_with(char::is_alphanumeric) || before.ends_with("-d"))
                    {
                        self.push(Frame::Quoted(mark, before.len()));
                    }
                    part = &part[mark.mark().len()..];
                    continue;
                }
                if let Some(rest) = part.strip_prefix("$(") {
                    self.push(Frame::Substitution);
                    part = rest;
                    continue;
                }
                match ch {
                    '[' | '{'
                        if !before.ends_with('$')
                            && opens_collection(before, &self.text[before.len() + 1..], top, ch) =>
                    {
                        self.push(if ch == '[' { Frame::List } else { Frame::Object });
                    }
                    ']' if top == Frame::List => self.pop(),
                    '}' if top == Frame::Object => self.pop(),
                    '(' if !matches!(top, Frame::Quoted(..)) => self.push(Frame::Parentheses),
                    ')' if matches!(top, Frame::Parentheses | Frame::Substitution) => self.pop(),
                    _ => (),
                }
            }
            part = &part[ch.len_utf8()..];
        }
        self
    }

    pub(super) fn form(&self, source: &str, field: &str) -> bool {
        let start = self.text.len() - source.len();
        let attached = ["--data=", "--data-raw=", "-d"]
            .into_iter()
            .find(|flag| source.starts_with(flag))
            .map_or(0, str::len);
        form_option(&self.text[..start + attached], field)
            || matches!(self.frames[0], Frame::Quoted(_, at) if form_option(&self.text[..at], field))
    }

    pub(super) fn ends(&self, source: &str, mut rest: &str, mut closed: Option<Quote>) -> bool {
        let mut start = self.text.len() - source.len();
        let mut structured = false;
        for (index, &frame) in self.frames.iter().enumerate() {
            match frame {
                Frame::Overflow => return false,
                Frame::Root => break,
                Frame::Parentheses | Frame::Substitution => return rest.starts_with(')') || argument_end(rest),
                Frame::List | Frame::Object => {
                    if !structured && !member(&self.text[..start], frame) {
                        break;
                    }
                    let closer = if frame == Frame::List { ']' } else { '}' };
                    if let Some(tail) = rest.strip_prefix(',')
                        && tail.starts_with(closer)
                    {
                        rest = tail;
                    } else if next_field(rest, frame) {
                        return true;
                    }
                    let Some(tail) = rest.strip_prefix(closer) else {
                        break;
                    };
                    rest = tail;
                    structured = true;
                }
                Frame::Quoted(mark, at) => {
                    if let Some(tail) = rest.strip_prefix(mark.mark()) {
                        closed = Some(mark);
                        rest = tail;
                        start = at;
                        continue;
                    }
                    if structured || mark == Quote::Code {
                        break;
                    }
                    let outer = self.frames.get(index + 1).copied().unwrap_or_default();
                    return match content(&self.text[..at], outer) {
                        Content::Command => argument_end(rest),
                        Content::Connection => {
                            rest.starts_with(char::is_whitespace) && starts_assignment(rest.trim_start())
                        }
                        Content::Value => false,
                    };
                }
            }
        }
        match closed {
            Some(Quote::Code) => word_end(rest.trim_start_matches(['.', ';', '!', '?', ')', ','])),
            _ if closed.is_none() || structured => {
                prose_continues(rest) || word_end(rest.trim_start_matches(['.', ';', '?', ')']))
            }
            _ => argument_end(rest),
        }
    }
}
