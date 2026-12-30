mod command;

use super::super::{bare_key_end, reference_end, starts_assignment, variable_end};
use command::{Content, content, continued, form_option, list_form};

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
    Object(usize),
    List(usize),
    Parentheses(usize),
    Substitution(usize),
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

fn mapping_start(text: &str, table: bool) -> bool {
    bare_key_end(text).is_some_and(|tail| {
        let tail = tail.trim_start();
        tail.starts_with(':') || (table && tail.starts_with('='))
    })
}

fn next_field(rest: &str, frame: Frame) -> bool {
    rest.strip_prefix(',').is_some_and(|next| {
        let next = next.trim_start();
        !next.is_empty()
            && (matches!(frame, Frame::List(_))
                || Quote::at(next).is_some()
                || mapping_start(next, true)
                || next.starts_with("//")
                || next.starts_with("/*")
                || variable_end(next.strip_prefix("...").unwrap_or(next))
                    .is_some_and(|tail| tail.trim_start().starts_with([',', '}'])))
    })
}

fn method_arguments(rest: &str) -> Option<&str> {
    variable_end(rest.strip_prefix('.')?)?.strip_prefix('(')
}

fn expression_end(rest: &str) -> bool {
    rest.strip_prefix([':', ',']).is_some_and(word_end) || method_arguments(rest).is_some()
}

fn after_comment<'a>(rest: &'a str, marker: &str) -> &'a str {
    if rest.trim_start_matches([' ', '\t']).starts_with(marker)
        && let Some(at) = rest.find(['\n', '\r'])
    {
        return &rest[at..];
    }
    rest
}

fn after_argument_comment<'a>(before: &str, tail: &'a str) -> &'a str {
    if before.trim_end().ends_with(':') && tail.starts_with(char::is_whitespace) {
        let line = tail.trim_start_matches([' ', '\t']);
        let line = line
            .strip_prefix("\r\n")
            .or_else(|| line.strip_prefix(['\n', '\r']))
            .unwrap_or(line);
        let comment = line.trim_start_matches([' ', '\t']);
        if (comment.starts_with("//") || comment.starts_with('#'))
            && let Some(at) = comment.find(['\n', '\r'])
        {
            return &comment[at..];
        }
    }
    after_comment(tail, "#")
}

fn opens_collection(before: &str, after: &str, outer: Frame, opener: char) -> bool {
    if before.ends_with('/') {
        return false;
    }
    let inner = after.trim_start();
    if let Some(mark) = Quote::at(inner) {
        return !matches!(outer, Frame::Quoted(active, _) if active == mark);
    }
    let before = before.trim_end();
    let table = before.ends_with('=') || (matches!(outer, Frame::List(_)) && before.ends_with(['[', ',']));
    inner.starts_with(['{', '['])
        || (opener == '[' && inner.starts_with("--"))
        || (opener == '{' && mapping_start(inner, table))
}

fn list_option(prefix: &str) -> bool {
    prefix.strip_prefix("--").is_some_and(|flag| {
        flag.trim_end_matches('=')
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

fn usage_continues(rest: &str) -> bool {
    if rest.starts_with("--") || rest.starts_with('|') {
        return true;
    }
    let tail = if rest.starts_with('<') {
        reference_end(rest)
    } else {
        rest.strip_prefix('-')
            .and_then(|flag| flag.strip_prefix(|c: char| c.is_ascii_alphanumeric()))
    };
    tail.is_some_and(|tail| tail.starts_with([']', '|']) || tail.starts_with(char::is_whitespace))
}

fn member(before: &str, frame: Frame) -> bool {
    let before = before.trim_end();
    if matches!(frame, Frame::List(_)) {
        return before.rsplit_once(['[', ',']).is_some_and(|(_, prefix)| {
            let prefix = prefix.trim();
            prefix.is_empty() || list_option(prefix)
        });
    }
    before
        .strip_suffix([':', '='])
        .and_then(|key| key.rsplit_once(['{', ',']))
        .is_some_and(|(_, key)| {
            let key = key.trim();
            Quote::at(key).is_some_and(|mark| key.ends_with(mark.mark()))
                || bare_key_end(key).is_some_and(str::is_empty)
        })
}

fn call(before: &str, at: usize) -> bool {
    before[..at - 1].ends_with(|c: char| c.is_alphanumeric() || c == '_')
}

fn separates_arguments(before: &str, at: usize, next: &str, structured: bool) -> bool {
    let prefix = before[at..].rsplit(',').next().unwrap_or_default().trim();
    let Some(name) = prefix.strip_suffix(['=', ':']) else {
        return structured || prefix.is_empty();
    };
    let separator = &prefix[name.len()..];
    variable_end(name.trim_end()).is_some_and(str::is_empty)
        && (next.starts_with(')')
            || variable_end(next).is_some_and(|tail| tail.trim_start().starts_with(separator))
            || next
                .strip_prefix("**")
                .and_then(variable_end)
                .is_some_and(|tail| tail.trim_start().starts_with([',', ')'])))
}

fn paragraph_break(text: &str) -> bool {
    text.match_indices(['\n', '\r']).any(|(at, mark)| {
        let rest = &text[at + 1..];
        let rest = if mark == "\r" {
            rest.strip_prefix('\n').unwrap_or(rest)
        } else {
            rest
        };
        let line = rest.trim_start_matches([' ', '\t']);
        line.strip_prefix("\r\n")
            .or_else(|| line.strip_prefix(['\n', '\r']))
            .is_some_and(|next| !next.starts_with([' ', '\t', '\r', '\n', ')', '}', ']']))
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
            .take_while(|frame| {
                matches!(frame, Frame::Object(_) | Frame::List(_) | Frame::Quoted(..))
                    || (matches!(mark, Quote::Code | Quote::Single)
                        && matches!(frame, Frame::Parentheses(_) | Frame::Substitution(_)))
            })
            .position(|frame| matches!(frame, Frame::Quoted(found, _) if *found == mark))
        else {
            return false;
        };
        for _ in 0..=depth {
            self.pop();
        }
        true
    }

    fn finish_line(&mut self, before: &str) {
        let blank = before
            .rsplit(['\n', '\r'])
            .next()
            .is_none_or(|line| line.trim().is_empty());
        let mut discard = 0;
        for (depth, frame) in self.frames.iter().enumerate() {
            let continues = discard == 0
                && !blank
                && !self.frames[depth + 1..]
                    .iter()
                    .any(|frame| matches!(frame, Frame::Quoted(Quote::Code | Quote::Single, _)));
            match frame {
                Frame::Root => break,
                Frame::Substitution(_) if continues => break,
                Frame::Parentheses(at) if continues && before.trim_end().ends_with(['(', ',']) && call(before, *at) => {
                    break;
                }
                Frame::List(_) | Frame::Object(_) if depth == 0 => break,
                Frame::List(_) | Frame::Object(_) => (),
                Frame::Quoted(..) | Frame::Overflow | Frame::Parentheses(_) | Frame::Substitution(_) => {
                    discard = depth + 1;
                }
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
                if !continued(before) && !(ch == '\n' && before.ends_with('\r')) {
                    self.finish_line(before);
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
                    self.push(Frame::Substitution(before.len() + 2));
                    part = rest;
                    continue;
                }
                match ch {
                    '[' | '{'
                        if !before.ends_with('$')
                            && opens_collection(before, &self.text[before.len() + 1..], top, ch) =>
                    {
                        self.push(if ch == '[' {
                            Frame::List(before.len())
                        } else {
                            Frame::Object(before.len())
                        });
                    }
                    ']' if matches!(top, Frame::List(_)) => self.pop(),
                    '}' if matches!(top, Frame::Object(_)) => self.pop(),
                    '(' if !matches!(top, Frame::Quoted(Quote::Single | Quote::Double | Quote::Escaped, _)) => {
                        self.push(Frame::Parentheses(before.len() + 1));
                    }
                    ')' if matches!(top, Frame::Parentheses(_) | Frame::Substitution(_)) => self.pop(),
                    _ => (),
                }
            }
            part = &part[ch.len_utf8()..];
        }
        self
    }

    pub(super) fn form(&self, source: &str, field: &str) -> bool {
        let start = self.text.len() - source.len();
        let attached = ["--data=", "--data-raw="]
            .into_iter()
            .find(|flag| source.starts_with(flag))
            .or_else(|| {
                source
                    .strip_prefix("-d")
                    .filter(|rest| Quote::at(rest).is_some() || source.starts_with(field))
                    .map(|_| "-d")
            })
            .map_or(0, str::len);
        self.form_before(start + attached, &self.frames)
            || matches!(self.frames[0], Frame::Quoted(_, at) if self.form_before(at, &self.frames[1..]))
    }

    fn form_before(&self, end: usize, frames: &[Frame]) -> bool {
        let start = match frames[0] {
            Frame::Parentheses(at) | Frame::Substitution(at) => at,
            Frame::List(at) => return list_form(self.text, at, end, frames[1]),
            Frame::Quoted(quote, at) => {
                let field = matches!(frames[1], Frame::Object(_)) && self.text[..at].trim_end().ends_with(':');
                if quote != Quote::Code && !field && !matches!(content(self.text, at, &frames[1..]), Content::Command) {
                    return false;
                }
                at + quote.mark().len()
            }
            Frame::Overflow => return false,
            _ => 0,
        };
        form_option(&self.text[start..end])
    }

    fn end_of_arguments<'s>(&self, mut rest: &'s str) -> Option<&'s str> {
        let arguments = rest;
        let mut nested = Self::new(self.text);
        while let Some((part, tail)) = rest.split_once(')') {
            if paragraph_break(&rest[..=part.len()]) {
                return None;
            }
            nested = nested.through(rest, part.len());
            let closer = &rest[part.len()..];
            if nested.frames[0] == Frame::Root {
                let before = &self.text[..self.text.len() - tail.len()];
                let line = before.rsplit(['\n', '\r']).next()?.trim_start_matches([' ', '\t', '>']);
                let number_with_comment = tail.trim_start_matches([' ', '\t']).starts_with('#')
                    && arguments[..arguments.len() - tail.len()].trim_start() == line;
                return (!super::list_marker(line, tail) || number_with_comment).then_some(closer);
            }
            nested = nested.through(closer, 1);
            rest = tail;
        }
        None
    }

    fn call_end<'s>(&self, mut rest: &'s str, at: usize, start: usize, structured: bool) -> Option<&'s str> {
        if structured {
            while let Some(arguments) = method_arguments(rest) {
                rest = self.end_of_arguments(arguments)?.strip_prefix(')')?;
            }
        }
        let end = rest.trim_start();
        if let Some(tail) = end.strip_prefix(',') {
            let tail = after_argument_comment(&self.text[at..start], tail);
            if !separates_arguments(&self.text[..start], at, tail.trim_start(), structured) {
                return None;
            }
            return self.end_of_arguments(tail);
        }
        end.starts_with(')').then_some(end)
    }

    pub(super) fn ends(&self, source: &str, mut rest: &str, mut closed: Option<Quote>) -> bool {
        let mut start = self.text.len() - source.len();
        let mut structured = false;
        for (index, &frame) in self.frames.iter().enumerate() {
            match frame {
                Frame::Overflow => return false,
                Frame::Root => break,
                Frame::Parentheses(_) | Frame::Substitution(_) => {
                    if let Frame::Parentheses(at) = frame
                        && call(self.text, at)
                    {
                        let Some(closer) = self.call_end(rest, at, start, structured) else {
                            return false;
                        };
                        rest = closer;
                        start = at - 1;
                    }
                    if let Some(tail) = rest.trim_start().strip_prefix(')') {
                        rest = tail;
                        structured = true;
                        continue;
                    }
                    break;
                }
                Frame::List(at) | Frame::Object(at) => {
                    if !structured && !member(&self.text[..start], frame) {
                        break;
                    }
                    let closer = if matches!(frame, Frame::List(_)) { ']' } else { '}' };
                    if matches!(frame, Frame::Object(_)) && (closed.is_some() || structured) {
                        rest = after_comment(rest, "//");
                    }
                    let trimmed = rest.trim_start();
                    if matches!(frame, Frame::List(_))
                        && trimmed.len() < rest.len()
                        && usage_continues(trimmed)
                        && self.text[..start]
                            .rsplit_once('[')
                            .is_some_and(|(_, prefix)| list_option(prefix.trim()))
                    {
                        return true;
                    }
                    rest = trimmed;
                    if let Some(tail) = rest.strip_prefix(',')
                        && tail.trim_start().starts_with(closer)
                    {
                        rest = tail.trim_start();
                    } else if next_field(rest, frame) {
                        return true;
                    }
                    let Some(tail) = rest.strip_prefix(closer) else {
                        return false;
                    };
                    rest = tail;
                    start = at;
                    structured = true;
                }
                Frame::Quoted(mark, at) => {
                    if let Some(tail) = rest.strip_prefix(mark.mark()) {
                        closed = Some(mark);
                        rest = tail;
                        start = at;
                        continue;
                    }
                    if mark == Quote::Code {
                        break;
                    }
                    return match content(self.text, at, &self.frames[index + 1..]) {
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
            _ if structured && expression_end(rest) => true,
            Some(Quote::Code) => word_end(rest.trim_start_matches(['.', ';', '!', '?', ')', ','])),
            _ if closed.is_none() || structured => {
                prose_continues(rest) || word_end(rest.trim_start_matches(['.', ';', '?', ')']))
            }
            _ => argument_end(rest),
        }
    }
}
