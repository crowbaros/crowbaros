use super::super::starts_assignment;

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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Content {
    Value,
    Command,
    Connection,
    Form,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Frame {
    #[default]
    Root,
    Quoted(Quote, Content),
    Object,
    List,
    Substitution,
    Overflow,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Context {
    frames: [Frame; 12],
}

fn previous_arguments(before: &str) -> impl Iterator<Item = &str> {
    before
        .rsplit(|c: char| c.is_whitespace() || matches!(c, '`' | '"' | '\'' | '(' | ',' | '[' | ':'))
        .filter(|s| !s.is_empty())
}

fn form_option(before: &str) -> bool {
    let mut args = previous_arguments(before);
    args.next()
        .is_some_and(|arg| matches!(arg.trim_end_matches('='), "-d" | "--data" | "--data-raw"))
        && args
            .take_while(|arg| !arg.contains(['|', ';']))
            .any(|arg| arg.rsplit('/').next() == Some("curl"))
}

fn content(before: &str, outer: Frame) -> Content {
    if outer == Frame::Object
        && let Some(key) = before.trim_end().strip_suffix(':')
        && key.trim_end().ends_with(r#""command""#)
    {
        return Content::Command;
    }
    let mut args = previous_arguments(before);
    let first = args.next().unwrap_or_default();
    let second = args.next().unwrap_or_default().rsplit('/').next().unwrap_or_default();
    if (first.starts_with('-') && first.ends_with('c') && matches!(second, "sh" | "bash" | "dash" | "zsh" | "ksh"))
        || (second == "alias" && first.ends_with('='))
        || second == "ssh"
    {
        return Content::Command;
    }
    if first == "psql" || (first == "-d" && second == "psql") {
        return Content::Connection;
    }
    if form_option(before) {
        return Content::Form;
    }
    Content::Value
}

fn word_end(rest: &str) -> bool {
    rest.is_empty() || rest.starts_with(char::is_whitespace)
}

fn argument_end(rest: &str) -> bool {
    word_end(rest.strip_prefix(';').unwrap_or(rest))
}

fn next_field(rest: &str, frame: Frame) -> bool {
    rest.strip_prefix(',').is_some_and(|next| {
        word_end(next) || next.starts_with(['"', '\'', '{', '[']) || (frame == Frame::Object && starts_assignment(next))
    })
}

impl Context {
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

    pub(super) fn through(mut self, text: &str, source: &str, bytes: usize) -> Self {
        let mut part = &source[..bytes];
        let end = text.len() - source.len() + bytes;
        while let Some(ch) = part.chars().next() {
            let before = &text[..end - part.len()];
            let top = self.frames[0];
            if matches!(ch, '\n' | '\r') {
                while !matches!(self.frames[0], Frame::Root | Frame::Object | Frame::List) {
                    self.pop();
                }
            } else if top != Frame::Overflow {
                if let Some(mark) = Quote::at(part) {
                    let possessive =
                        mark == Quote::Single && before.ends_with('`') && part[1..].starts_with(char::is_alphabetic);
                    if !possessive && matches!(top, Frame::Quoted(found, _) if found == mark) {
                        self.pop();
                    } else if !possessive && (mark == Quote::Code || !before.ends_with(char::is_alphanumeric)) {
                        self.push(Frame::Quoted(mark, content(before, top)));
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
                    '[' => self.push(Frame::List),
                    '{' if !before.ends_with(['$', '{']) => self.push(Frame::Object),
                    ']' if top == Frame::List => self.pop(),
                    '}' if top == Frame::Object => self.pop(),
                    ')' if top == Frame::Substitution => self.pop(),
                    _ => (),
                }
            }
            part = &part[ch.len_utf8()..];
        }
        self
    }

    pub(super) fn form(self, before: &str) -> bool {
        matches!(self.frames[0], Frame::Quoted(_, Content::Form)) || form_option(before)
    }

    pub(super) fn ends(self, mut rest: &str, mut closed: Option<Quote>) -> bool {
        let mut structured = false;
        for frame in self.frames {
            match frame {
                Frame::Overflow => return false,
                Frame::Root => break,
                Frame::Substitution => return rest.starts_with(')') || argument_end(rest),
                Frame::List | Frame::Object => {
                    let closer = if frame == Frame::List { ']' } else { '}' };
                    if next_field(rest, frame) {
                        return true;
                    }
                    let Some(tail) = rest.strip_prefix(closer) else {
                        break;
                    };
                    rest = tail;
                    structured = true;
                }
                Frame::Quoted(mark, kind) => {
                    if let Some(tail) = rest.strip_prefix(mark.mark()) {
                        closed = Some(mark);
                        rest = tail;
                        continue;
                    }
                    if closed.is_some() || structured || mark == Quote::Code {
                        break;
                    }
                    return match kind {
                        Content::Command => argument_end(rest),
                        Content::Connection => {
                            rest.starts_with(char::is_whitespace) && starts_assignment(rest.trim_start())
                        }
                        Content::Value | Content::Form => false,
                    };
                }
            }
        }
        match closed {
            Some(Quote::Code) => word_end(rest.trim_start_matches(['.', ';', '!', '?', ')', ','])),
            _ if closed.is_none() || structured => word_end(rest.trim_start_matches(['.', ';', '?', ')'])),
            _ => argument_end(rest),
        }
    }
}
