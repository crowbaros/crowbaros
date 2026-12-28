//! Reads an answer as the Markdown a Model writes: paragraphs, headings,
//! lists, quotes, fenced code, tables, and, within a line, strong and
//! emphasised words, struck words, inline code, and links.
//!
//! It reads what Models write, and is no whole CommonMark: what it does not
//! know stays as it was typed. An answer is read again as each piece of it
//! arrives, so a mark that has not been closed yet, as a fence still being
//! written, reads as what it will be.

pub(crate) mod file;

use crowbar_protocol::lever::LinkTarget;
use std::ops::Range;

/// A part of an answer that stands apart from the parts beside it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Block {
    Paragraph(Line),
    UnavailablePicture(Line),
    Heading {
        level: u8,
        line: Line,
    },
    /// Fenced code, as it was written, and the language its fence named.
    Code {
        language: Option<String>,
        text: String,
    },
    List(Vec<Item>),
    Quote {
        line: Line,
        lead_in: Option<String>,
    },
    /// A table's rows, each as it was written.
    Table(Vec<String>),
    Rule,
    /// A video in place of its embed.
    Video {
        /// Which of the videos given to [`answer_with_videos`].
        index: usize,
        /// The embed as it was written.
        embed: String,
    },
}

/// One item of a list: how deep it is, what marks it, and what it says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Item {
    pub(crate) depth: usize,
    pub(crate) marker: String,
    pub(crate) line: Line,
}

/// Text with its marks taken out, and how each part of it is to look.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Line {
    pub(crate) text: String,
    /// The parts that are not plain, in order, none over another.
    pub(crate) spans: Vec<Span>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Span {
    pub(crate) range: Range<usize>,
    pub(crate) look: Look,
}

/// How a part of a line looks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Look {
    pub(crate) strong: bool,
    pub(crate) emphasis: bool,
    pub(crate) strike: bool,
    pub(crate) code: bool,
    /// Where a link goes.
    pub(crate) link: Option<String>,
    pub(crate) thread_label: Option<String>,
}

impl Look {
    fn plain(&self) -> bool {
        *self == Look::default()
    }
}

impl Line {
    fn push(&mut self, text: &str, look: &Look) {
        if text.is_empty() {
            return;
        }
        let start = self.text.len();
        self.text.push_str(text);
        if look.plain() {
            return;
        }
        match self.spans.last_mut() {
            Some(last) if last.range.end == start && last.look == *look => last.range.end = self.text.len(),
            _ => self.spans.push(Span {
                range: start..self.text.len(),
                look: look.clone(),
            }),
        }
    }
}

/// Returns a valid bare `crowbar-thread://...` address starting at byte offset `at`
/// in `source`, when it sits on a whitespace or start-of-line boundary.
pub(crate) fn bare_thread_link_at(source: &str, at: usize, start_boundary: bool) -> Option<&str> {
    let rest = source.get(at..)?;
    if !rest.starts_with(crowbar_protocol::lever::THREAD_LINK_PREFIX) {
        return None;
    }
    let on_boundary = match source[..at].chars().next_back() {
        Some(ch) => ch.is_whitespace(),
        None => start_boundary,
    };
    if !on_boundary {
        return None;
    }
    let end = rest
        .find(|c: char| c.is_whitespace() || c == '<' || c == '>')
        .unwrap_or(rest.len());
    let address = rest[..end].trim_end_matches(['.', ',', ';', ':', '!', '?', ')', '\'', '"']);
    matches!(
        LinkTarget::parse(address),
        LinkTarget::Thread(_) | LinkTarget::Message(_, _) | LinkTarget::Goal(..)
    )
    .then_some(address)
}

fn push_plain_with_thread_links(text: &mut String, spans: &mut Vec<Span>, source: &str, start_boundary: bool) {
    let mut at = 0;
    let mut plain_from = 0;
    while at < source.len() {
        if let Some(address) = bare_thread_link_at(source, at, start_boundary) {
            text.push_str(&source[plain_from..at]);
            let start = text.len();
            text.push_str(address);
            spans.push(Span {
                range: start..text.len(),
                look: Look {
                    link: Some(address.to_string()),
                    ..Default::default()
                },
            });
            at += address.len();
            plain_from = at;
            continue;
        }
        at += source[at..].chars().next().map_or(1, char::len_utf8);
    }
    text.push_str(&source[plain_from..]);
}

/// A line of what the person typed, with what they put between backticks
/// as code and bare local thread links preserved as links. Nothing else
/// they typed is taken for markup.
pub(crate) fn code_spans(source: &str) -> Line {
    let mut out = Line::default();
    message_inline(source, &mut out);
    out
}

fn message_inline(source: &str, out: &mut Line) {
    let Line { text, spans } = out;
    let mut rest = source;
    let mut start_boundary = true;
    while let Some(open) = rest.find('`') {
        let after = &rest[open + 1..];
        match after.find('`') {
            None => break,
            Some(0) => {
                push_plain_with_thread_links(text, spans, &rest[..open + 2], start_boundary);
                rest = &after[1..];
                start_boundary = false;
            }
            Some(close) => {
                push_plain_with_thread_links(text, spans, &rest[..open], start_boundary);
                let start = text.len();
                text.push_str(&after[..close]);
                spans.push(Span {
                    range: start..text.len(),
                    look: Look {
                        code: true,
                        ..Default::default()
                    },
                });
                rest = &after[close + 1..];
                start_boundary = false;
            }
        }
    }
    push_plain_with_thread_links(text, spans, rest, start_boundary);
}

/// Reads one line's worth of words: `**strong**`, `*emphasis*`, `~~struck~~`,
/// `` `code` ``, `[a link](where)`, and a bare `https://` address.
pub(crate) fn line(source: &str) -> Line {
    let mut out = Line::default();
    inline(source, &Look::default(), &mut out);
    out
}

pub(crate) fn unavailable_picture(label: &str, path: &str) -> Block {
    let mut line = Line::default();
    line.push(
        label,
        &Look {
            link: Some(crowbar_fs::percent_encode_path(path.as_ref())),
            ..Look::default()
        },
    );
    Block::UnavailablePicture(line)
}

fn label_end(source: &str) -> Option<usize> {
    let mut code = 0;
    let mut bytes = source.bytes().enumerate().skip(1).peekable();
    while let Some((index, ch)) = bytes.next() {
        match ch {
            b'\\' if code == 0 => {
                if bytes.peek().is_some_and(|&(_, ch)| ch == b'\n') {
                    return None;
                }
                bytes.next_if(|&(_, ch)| ch.is_ascii_punctuation());
            }
            b'`' => {
                let mut run = 1;
                while bytes.next_if(|&(_, ch)| ch == b'`').is_some() {
                    run += 1;
                }
                if code == 0 {
                    code = run;
                } else if code == run {
                    code = 0;
                }
            }
            b'[' => return None,
            b']' => return (code == 0 && source[index..].starts_with("](")).then_some(index),
            _ => {}
        }
    }
    None
}

fn link_destination(source: &str) -> Option<(&str, usize)> {
    let start = source.len() - source.trim_start().len();
    if let Some(inside) = source[start..].strip_prefix('<')
        && let Some((path, after)) = inside.split_once('>')
        && !path.contains(['<', '\n'])
    {
        return finish_destination(source, source.len() - after.len());
    }
    let mut open = 0usize;
    for (at, c) in source.char_indices().skip_while(|(at, _)| *at < start) {
        match c {
            '(' => open += 1,
            ')' if open == 0 => return Some((&source[..at], at)),
            ')' => open -= 1,
            c if c.is_whitespace() => {
                return if open == 0 {
                    finish_destination(source, at)
                } else {
                    None
                };
            }
            _ => {}
        }
    }
    None
}

fn finish_destination(source: &str, end: usize) -> Option<(&str, usize)> {
    let tail = &source[end..];
    let title = tail.trim_start();
    if title.starts_with(')') {
        let close = source.len() - title.len();
        return Some((&source[..close], close));
    }
    if title.len() == tail.len() || LinkTarget::parse(&source[..end]) != LinkTarget::Other {
        return None;
    }
    let close = match title.as_bytes().first()? {
        b'"' => '"',
        b'\'' => '\'',
        b'(' => ')',
        _ => return None,
    };
    let mut chars = title[1..].chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            chars.next()?;
        } else if close == ')' && c == '(' {
            return None;
        } else if c == close {
            let rest = chars.as_str().trim_start();
            return rest
                .starts_with(')')
                .then(|| (&source[..end], source.len() - rest.len()));
        }
    }
    None
}

pub(crate) fn destination_needs_brackets(target: &str) -> bool {
    target.contains(char::is_whitespace)
        || (target.contains(['(', ')'])
            && link_destination(&format!("{target})")).map(|(_, end)| end) != Some(target.len()))
}

fn without_angle_brackets(destination: &str) -> &str {
    destination
        .strip_prefix('<')
        .and_then(|rest| rest.strip_suffix('>'))
        .filter(|inner| !inner.contains(['<', '>']) && LinkTarget::parse(inner) == LinkTarget::Other)
        .unwrap_or(destination)
}

fn bare_address(source: &str) -> &str {
    let count = |mark: char| source.matches(mark).count();
    let mut extra_round = count(')').saturating_sub(count('('));
    let mut extra_square = count(']').saturating_sub(count('['));
    let mut address = source;
    while let Some(last) = address.chars().next_back() {
        match last {
            ')' if extra_round > 0 => extra_round -= 1,
            ']' if extra_square > 0 => extra_square -= 1,
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '"' | '\u{2019}' | '\u{201d}' => {}
            _ => break,
        }
        address = &address[..address.len() - last.len_utf8()];
    }
    address
}

fn inline(source: &str, look: &Look, out: &mut Line) {
    let bytes = source.as_bytes();
    let mut at = 0;
    let mut plain_from = 0;
    macro_rules! flush {
        ($upto:expr) => {
            out.push(&source[plain_from..$upto], look);
        };
    }
    while at < bytes.len() {
        let rest = &source[at..];
        let before = source[..at].chars().next_back();
        match bytes[at] {
            b'\\' if rest[1..].chars().next().is_some_and(|c| c.is_ascii_punctuation()) => {
                flush!(at);
                plain_from = at + 1;
                at += 2;
            }
            b'`' => {
                let ticks = rest.bytes().take_while(|b| *b == b'`').count();
                let fence = &rest[..ticks];
                // CommonMark: close only on an exact-length run of backticks.
                let close = rest[ticks..].match_indices(fence).map(|(i, _)| i).find(|i| {
                    let after = ticks + i + ticks;
                    !rest[after..].starts_with('`') && !rest[..ticks + i].ends_with('`')
                });
                match close {
                    Some(close) => {
                        flush!(at);
                        let mut code = &rest[ticks..ticks + close];
                        if code.len() > 2 && code.starts_with(' ') && code.ends_with(' ') {
                            code = &code[1..code.len() - 1];
                        }
                        let mut inner = look.clone();
                        inner.code = true;
                        out.push(code, &inner);
                        at += ticks + close + ticks;
                        plain_from = at;
                    }
                    None => at += ticks,
                }
            }
            b'*' | b'_' | b'~' => {
                let mark = bytes[at];
                let run = rest.bytes().take_while(|b| *b == mark).count();
                let width = match (mark, run) {
                    (b'~', 2..) => 2,
                    (b'~', _) => 0,
                    (_, 3..) => 3,
                    (_, 2) => 2,
                    _ => 1,
                };
                // An underscore inside a word, as in `a_name`, is a letter.
                let in_word = mark == b'_' && before.is_some_and(char::is_alphanumeric);
                let opens = width > 0 && !in_word && rest[width..].chars().next().is_some_and(|c| !c.is_whitespace());
                let close = opens
                    .then(|| closing(&rest[width..], &rest[..width], mark == b'_'))
                    .flatten();
                match close {
                    Some(close) => {
                        flush!(at);
                        let mut inner = look.clone();
                        match (mark, width) {
                            (b'~', _) => inner.strike = true,
                            (_, 3) => (inner.strong, inner.emphasis) = (true, true),
                            (_, 2) => inner.strong = true,
                            _ => inner.emphasis = true,
                        }
                        inline(&rest[width..width + close], &inner, out);
                        at += width + close + width;
                        plain_from = at;
                    }
                    None => at += run.max(1),
                }
            }
            b'[' | b'!' if rest.starts_with('[') || rest.starts_with("![") => {
                let image = rest.starts_with('!');
                let rest = &rest[usize::from(image)..];
                let link = label_end(rest).and_then(|mid| {
                    let label = &rest[1..mid];
                    let source = &rest[mid + 2..];
                    let (destination, end) = link_destination(source)?;
                    let thread = LinkTarget::parse(destination) != LinkTarget::Other;
                    let target = if thread {
                        destination
                    } else {
                        without_angle_brackets(destination.trim())
                    };
                    let web_image = image && crowbar_protocol::launcher::web_url_host(target).is_some();
                    let label = if web_image && label.trim().is_empty() {
                        target
                    } else {
                        label
                    };
                    ((!image || web_image)
                        && !label.is_empty()
                        && (!thread || (before != Some('!') && !label.trim().is_empty()))
                        && !target.trim().is_empty()
                        && !source[..end].contains('\n')
                        && (!target.trim().contains(' ')
                            || target != destination.trim() && file::local_destination(target)))
                    .then_some((label, target, thread, mid + 2 + end + 1))
                });
                match link {
                    Some((label, target, thread, len)) => {
                        flush!(at);
                        let mut inner = look.clone();
                        inner.link = Some(target.to_string());
                        if thread {
                            inner.thread_label = Some(label.to_owned());
                            let start = out.text.len();
                            out.text.push_str(&line(label).text);
                            out.spans.push(Span {
                                range: start..out.text.len(),
                                look: inner,
                            });
                        } else if image {
                            out.push(&line(label).text, &inner);
                        } else {
                            inline(label, &inner, out);
                        }
                        at += len + usize::from(image);
                        plain_from = at;
                    }
                    None => at += 1,
                }
            }
            b'c' if look.link.is_none()
                && let Some(address) = bare_thread_link_at(source, at, true) =>
            {
                flush!(at);
                let mut inner = look.clone();
                inner.link = Some(address.to_string());
                out.push(address, &inner);
                at += address.len();
                plain_from = at;
            }
            b'h' if (rest.starts_with("https://") || rest.starts_with("http://"))
                && !before.is_some_and(char::is_alphanumeric)
                && look.link.is_none() =>
            {
                let end = rest
                    .find(|c: char| c.is_whitespace() || c == '<' || c == '>')
                    .unwrap_or(rest.len());
                let address = bare_address(&rest[..end]);
                if address.len() > "https://".len() {
                    flush!(at);
                    let mut inner = look.clone();
                    inner.link = Some(address.to_string());
                    out.push(address, &inner);
                    at += address.len();
                    plain_from = at;
                } else {
                    at += 1;
                }
            }
            _ => at += rest.chars().next().map_or(1, char::len_utf8),
        }
    }
    flush!(bytes.len());
}

/// Where `mark` closes what it opened, in the text after the opening: at a
/// mark with words before it, and, for an underscore, no word after it.
fn closing(after: &str, mark: &str, whole_words: bool) -> Option<usize> {
    let mut from = 0;
    while let Some(found) = after[from..].find(mark) {
        let at = from + found;
        let before = after[..at].chars().next_back();
        let next = after[at + mark.len()..].chars().next();
        let escaped = before == Some('\\');
        let closes = at > 0
            && before.is_some_and(|c| !c.is_whitespace())
            && !escaped
            // `**` is not the end of a single `*`.
            && !(mark.len() == 1 && (next.is_some_and(|c| mark.starts_with(c)) || after[..at].ends_with(mark)))
            && !(whole_words && next.is_some_and(char::is_alphanumeric));
        if closes {
            return Some(at);
        }
        from = at + mark.len();
    }
    None
}

/// The fence a line opens or closes: its mark, and what follows it.
fn fence(line: &str) -> Option<(&str, &str)> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    let trimmed = &line[indent..];
    let mark = trimmed.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let run = trimmed.chars().take_while(|c| *c == mark).count();
    (indent < 4 && run >= 3).then(|| (&trimmed[..run], trimmed[run..].trim()))
}

fn closes_fence(line: &str, mark: &str) -> bool {
    fence(line).is_some_and(|(close, rest)| close.starts_with(mark) && rest.is_empty())
}

/// A list item's line: how far in it is, its marker, and what it says.
fn list_item(line: &str) -> Option<(usize, String, &str)> {
    let indent = line.len() - line.trim_start().len();
    let trimmed = &line[indent..];
    let (marker, rest) = if let Some(rest) = ["- ", "* ", "+ "].iter().find_map(|m| trimmed.strip_prefix(m)) {
        ("•".to_string(), rest)
    } else {
        let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
        let after = &trimmed[digits..];
        if digits == 0 || digits > 9 || !(after.starts_with(". ") || after.starts_with(") ")) {
            return None;
        }
        (format!("{}.", &trimmed[..digits]), &after[2..])
    };
    Some((indent, marker, rest.trim()))
}

fn rule(line: &str) -> bool {
    let marks: Vec<char> = line.chars().filter(|c| !c.is_whitespace()).collect();
    marks.len() >= 3 && matches!(marks[0], '-' | '*' | '_') && marks.iter().all(|c| *c == marks[0])
}

fn heading(line: &str) -> Option<(u8, &str)> {
    let level = line.bytes().take_while(|b| *b == b'#').count();
    let rest = &line[level..];
    ((1..=6).contains(&level) && (rest.is_empty() || rest.starts_with(' ')))
        .then(|| (level as u8, rest.trim().trim_end_matches('#').trim_end()))
}

/// A table's rows as cells, and whether the first is its head. The row of
/// dashes under a head is left out.
pub(crate) fn table_cells(rows: &[impl AsRef<str>]) -> (bool, Vec<Vec<String>>) {
    let is_rule = |row: &str| {
        let row = row.trim();
        row.contains('-') && row.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '))
    };
    let headed = rows.get(1).is_some_and(|row| is_rule(row.as_ref()));
    let cells = rows
        .iter()
        .enumerate()
        .filter(|(at, _)| !(headed && *at == 1))
        .map(|(_, row)| {
            let row = row.as_ref().trim();
            let row = row.strip_prefix('|').unwrap_or(row);
            let row = match row.strip_suffix('|') {
                Some(rest) if !rest.ends_with('\\') => rest,
                _ => row,
            };
            split_cells(row)
        })
        .collect();
    (headed, cells)
}

/// A table row's cells. A pipe after a backslash is part of its cell, and
/// stays escaped for the line's own reading to undo.
fn split_cells(row: &str) -> Vec<String> {
    let mut cells = vec![String::new()];
    let mut escaped = false;
    for c in row.chars() {
        if c == '|' && !escaped {
            cells.push(String::new());
        } else if let Some(cell) = cells.last_mut() {
            cell.push(c);
        }
        escaped = c == '\\' && !escaped;
    }
    cells.into_iter().map(|cell| cell.trim().to_string()).collect()
}

fn selected_table(rows: &[&str], out: &mut String) {
    let (_, rows) = table_cells(rows);
    for (index, cells) in rows.into_iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        for (column, cell) in cells.into_iter().filter(|cell| !cell.is_empty()).enumerate() {
            if column > 0 {
                out.push('\t');
            }
            out.push_str(&cell);
        }
    }
}

pub(crate) fn quoted_line(source: &str, before: &str, from_message: bool) -> Line {
    let mut out = Line::default();
    let mut prose = String::with_capacity(source.len());
    let mut continuation = None;
    let rows: Vec<_> = source.split('\n').collect();
    let table_row = |row: &str| row.starts_with("| ") && row.ends_with(" |");
    let mut at = 0;
    while let Some(&row) = rows.get(at) {
        let mid_line = at == 0 && !before.is_empty() && !before.ends_with('\n');
        if at > 0 {
            prose.push('\n');
        }
        let indent = continuation.take();
        at += 1;
        if !mid_line && let Some(body) = row.strip_prefix("> ") {
            prose.push_str(body);
        } else if let Some((mark, info)) = fence(row)
            && mark.starts_with('`')
            && !info.contains('`')
            && let Some(end) = rows[at..].iter().position(|line| *line == mark)
        {
            inline(&prose, &Look::default(), &mut out);
            prose.clear();
            out.push(
                &rows[at..at + end].join("\n"),
                &Look {
                    code: true,
                    ..Look::default()
                },
            );
            at += end + 1;
        } else if !from_message && table_row(row) {
            let first = at - 1;
            while rows.get(at).is_some_and(|next| table_row(next)) {
                at += 1;
            }
            selected_table(&rows[first..at], &mut prose);
        } else if from_message {
            inline(&prose, &Look::default(), &mut out);
            prose.clear();
            message_inline(row, &mut out);
        } else if mid_line {
            prose.push_str(row);
        } else if let Some((level, _)) = heading(row)
            && let Some(body) = row.get(usize::from(level) + 1..)
        {
            prose.push_str(body);
        } else if let Some((_, _, body)) = list_item(row) {
            continuation = Some(row.len() - body.len());
            prose.push_str(body);
        } else if let Some(width) = indent
            && row.len() - row.trim_start_matches(' ').len() >= width
        {
            prose.push_str(&row[width..]);
            continuation = Some(width);
        } else {
            prose.push_str(row);
        }
    }
    inline(&prose, &Look::default(), &mut out);
    out
}

/// Reads an answer into its blocks.
pub(crate) fn answer_part(source: &str, continuation: &mut Option<String>) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    let mut paragraph: Vec<&str> = Vec::new();
    let opening = continuation.take();
    let mut lines = opening.as_deref().into_iter().chain(source.lines()).peekable();

    fn end_paragraph(paragraph: &mut Vec<&str>, out: &mut Vec<Block>) {
        if !paragraph.is_empty() {
            out.push(Block::Paragraph(line(&paragraph.join("\n"))));
            paragraph.clear();
        }
    }

    while let Some(raw) = lines.next() {
        let trimmed = raw.trim();
        if let Some((mark, info)) = fence(raw) {
            end_paragraph(&mut paragraph, &mut out);
            let mut text = String::new();
            let mut closed = false;
            for inner in lines.by_ref() {
                if closes_fence(inner, mark) {
                    closed = true;
                    break;
                }
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(inner);
            }
            if !closed {
                *continuation = Some(raw.to_owned());
            }
            if !text.is_empty() || (closed && opening.is_none()) {
                let language = info.split_whitespace().next().map(str::to_string);
                out.push(Block::Code { language, text });
            }
        } else if trimmed.is_empty() {
            end_paragraph(&mut paragraph, &mut out);
        } else if let Some((level, text)) = heading(trimmed) {
            end_paragraph(&mut paragraph, &mut out);
            out.push(Block::Heading {
                level,
                line: line(text),
            });
        } else if rule(trimmed) && paragraph.is_empty() {
            out.push(Block::Rule);
        } else if let Some((indent, marker, text)) = list_item(raw) {
            end_paragraph(&mut paragraph, &mut out);
            let mut said = text.to_string();
            while let Some(next) = lines.peek() {
                if next.trim().is_empty()
                    || next.len() - next.trim_start().len() <= indent
                    || list_item(next).is_some()
                    || fence(next).is_some()
                {
                    break;
                }
                said.push('\n');
                said.push_str(next.trim());
                lines.next();
            }
            let item = Item {
                depth: indent / 2,
                marker,
                line: line(&said),
            };
            match out.last_mut() {
                Some(Block::List(items)) => items.push(item),
                _ => out.push(Block::List(vec![item])),
            }
        } else if let Some(quoted) = trimmed.strip_prefix('>') {
            let lead_in = paragraph.last().map(|line| (*line).to_owned());
            end_paragraph(&mut paragraph, &mut out);
            let mut said = quoted.trim().to_string();
            while let Some(next) = lines.peek().and_then(|l| l.trim().strip_prefix('>')) {
                said.push('\n');
                said.push_str(next.trim());
                lines.next();
            }
            out.push(Block::Quote {
                line: line(said.trim()),
                lead_in,
            });
        } else if trimmed.starts_with('|') && trimmed.len() > 1 {
            end_paragraph(&mut paragraph, &mut out);
            let mut rows = vec![trimmed.to_string()];
            while let Some(next) = lines.peek().map(|l| l.trim()).filter(|l| l.starts_with('|')) {
                rows.push(next.to_string());
                lines.next();
            }
            out.push(Block::Table(rows));
        } else {
            paragraph.push(trimmed);
        }
    }
    end_paragraph(&mut paragraph, &mut out);
    out
}

/// Reads an answer into its blocks, with a [`Block::Video`] in place of each
/// of `videos`, the embeds in `source` that have one, in order. An embed that
/// falls within a fence here stays with its code.
pub(crate) fn answer_with_videos(
    source: &str,
    continuation: &mut Option<String>,
    videos: &[Range<usize>],
) -> Vec<Block> {
    let mut out = Vec::new();
    let mut from = 0;
    for (index, embed) in videos.iter().enumerate() {
        let mut fence = continuation.clone();
        let before = answer_part(&source[from..embed.start], &mut fence);
        if fence.is_some() {
            continue;
        }
        out.extend(before);
        out.push(Block::Video {
            index,
            embed: source[embed.clone()].to_owned(),
        });
        *continuation = None;
        from = embed.end;
    }
    out.extend(answer_part(&source[from..], continuation));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocks(source: &str) -> Vec<Block> {
        answer_part(source, &mut None)
    }

    /// A line as its text and, for each part that is not plain, the part and
    /// its looks: `s`trong, `e`mphasis, struc`k`, `c`ode, and `l`ink.
    fn read(source: &str) -> (String, Vec<(String, String)>) {
        let line = line(source);
        let spans = line
            .spans
            .iter()
            .map(|span| {
                let look = &span.look;
                let mut marks = String::new();
                for (on, mark) in [
                    (look.strong, 's'),
                    (look.emphasis, 'e'),
                    (look.strike, 'k'),
                    (look.code, 'c'),
                    (look.link.is_some(), 'l'),
                ] {
                    if on {
                        marks.push(mark);
                    }
                }
                (line.text[span.range.clone()].to_string(), marks)
            })
            .collect();
        (line.text, spans)
    }

    fn spans(source: &str) -> Vec<(String, String)> {
        read(source).1
    }

    fn pair(text: &str, marks: &str) -> (String, String) {
        (text.to_string(), marks.to_string())
    }

    fn plain_lines(block: Block) -> Vec<Line> {
        match block {
            Block::Paragraph(line)
            | Block::UnavailablePicture(line)
            | Block::Heading { line, .. }
            | Block::Quote { line, .. } => vec![line],
            Block::List(items) => items.into_iter().map(|item| item.line).collect(),
            Block::Table(rows) => rows.iter().map(|row| line(row)).collect(),
            Block::Code { .. } | Block::Rule | Block::Video { .. } => Vec::new(),
        }
    }

    proptest::proptest! {
        #[test]
        fn a_video_embed_is_never_within_what_the_drawer_shows_as_code(
            pieces in proptest::collection::vec(
                proptest::prop_oneof![
                    3 => proptest::strategy::Just("![a](/v.mp4)\n"),
                    3 => proptest::sample::select(vec!["`", "a ` b\n", "```\n", "    ```\n", "\n"]),
                    2 => proptest::sample::select(vec![
                        "![a](/v.mp4)", "``", "````", "~~~\n", "\\", "word", " ", "  ", "    ", "\t", "- ", "* ", "2. ",
                        "> ", "# ", "|", "é", "\r\n", "[", "](",
                    ]),
                ],
                0..24,
            ),
        ) {
            const PLACE: &str = "PLACE";
            let source = pieces.concat();
            let embeds = crowbar_protocol::video_embed::video_embeds(&source);
            let mut marked = source.clone();
            for embed in embeds.iter().rev() {
                marked.replace_range(embed.range.clone(), PLACE);
            }
            let plain: usize = blocks(&marked)
                .into_iter()
                .flat_map(plain_lines)
                .map(|line| {
                    line.text
                        .match_indices(PLACE)
                        .filter(|(at, _)| !line.spans.iter().any(|span| span.look.code && span.range.contains(at)))
                        .count()
                })
                .sum();
            proptest::prop_assert_eq!(plain, embeds.len(), "{:?}", source);
        }
    }

    fn embedding_text() -> impl proptest::strategy::Strategy<Value = String> {
        use proptest::prelude::*;
        proptest::collection::vec(
            prop_oneof![
                3 => Just("![a](/v.mp4)\n"),
                2 => Just("  ![a](</a b.webm>)\n"),
                4 => proptest::sample::select(vec![
                    "words\n", "\n", "- item\n", "  more\n", "```\n", "`", "> said\n", "# Head\n", "| a | b |\n", "é",
                    "[a](/v.mp4)\n", "---\n", "1. one\n",
                ]),
            ],
            0..16,
        )
        .prop_map(|pieces| pieces.concat())
    }

    /// Blocks with the lists beside each other as one.
    fn joined(blocks: Vec<Block>) -> Vec<Block> {
        blocks.into_iter().fold(Vec::new(), |mut out, block| {
            match (out.last_mut(), block) {
                (Some(Block::List(items)), Block::List(more)) => items.extend(more),
                (_, block) => out.push(block),
            }
            out
        })
    }

    proptest::proptest! {
        #[test]
        fn a_video_takes_the_place_of_its_embed_and_changes_nothing_else(source in embedding_text()) {
            let embeds: Vec<_> = crowbar_protocol::video_embed::video_embeds(&source)
                .into_iter()
                .map(|embed| embed.range)
                .collect();
            let mut without = source.clone();
            for embed in embeds.iter().rev() {
                without.replace_range(embed.clone(), "\n");
            }
            let (mut fence, mut other) = (None, None);
            let read = answer_with_videos(&source, &mut fence, &embeds);
            let (videos, rest): (Vec<_>, Vec<_>) =
                read.into_iter().partition(|block| matches!(block, Block::Video { .. }));
            let expected: Vec<_> = embeds
                .iter()
                .enumerate()
                .map(|(index, embed)| Block::Video { index, embed: source[embed.clone()].to_owned() })
                .collect();
            proptest::prop_assert_eq!(videos, expected);
            proptest::prop_assert_eq!(joined(rest), joined(answer_part(&without, &mut other)));
            proptest::prop_assert_eq!(fence, other);
        }
    }

    #[test]
    fn a_video_stands_between_what_comes_before_and_after_it() {
        let source = "Here:\n![a](/v.mp4)\nand after.\n\n1. One\n   ![b](/w.mp4)\n2. Two";
        let embeds: Vec<_> = crowbar_protocol::video_embed::video_embeds(source)
            .into_iter()
            .map(|embed| embed.range)
            .collect();
        let read = answer_with_videos(source, &mut None, &embeds);
        assert!(
            matches!(&read[..], [
                Block::Paragraph(before), Block::Video { index: 0, .. }, Block::Paragraph(after),
                Block::List(first), Block::Video { index: 1, embed }, Block::List(second),
            ] if before.text == "Here:" && after.text == "and after." && first[0].marker == "1."
                && second[0].marker == "2." && embed == "![b](/w.mp4)"),
            "{read:?}"
        );
    }

    #[test]
    fn an_embed_within_a_fence_an_earlier_part_opened_stays_with_its_code() {
        let source = "one\n![a](/v.mp4)\ntwo";
        let mut fence = Some("```sh".to_owned());
        let read = answer_with_videos(source, &mut fence, std::slice::from_ref(&(4..16)));
        assert!(
            matches!(&read[..], [Block::Code { text, .. }] if text == source),
            "{read:?}"
        );
        assert_eq!(fence.as_deref(), Some("```sh"));
    }

    #[test]
    fn words_keep_their_marks_out_of_the_text_and_in_their_looks() {
        assert_eq!(read("plain words"), ("plain words".into(), vec![]));
        assert_eq!(
            read("a **strong** and *soft* word"),
            (
                "a strong and soft word".into(),
                vec![pair("strong", "s"), pair("soft", "e")]
            )
        );
        assert_eq!(spans("__strong__ and _soft_"), [pair("strong", "s"), pair("soft", "e")]);
        assert_eq!(spans("~~gone~~"), [pair("gone", "k")]);
        assert_eq!(
            spans("**a *b* c**"),
            [pair("a ", "s"), pair("b", "se"), pair(" c", "s")]
        );
        assert_eq!(spans("***both***"), [pair("both", "se")]);
    }

    #[test]
    fn code_holds_what_is_in_it_as_it_is() {
        assert_eq!(
            read("run `ls -la` now"),
            ("run ls -la now".into(), vec![pair("ls -la", "c")])
        );
        assert_eq!(spans("`a **b** _c_`"), [pair("a **b** _c_", "c")]);
        assert_eq!(spans("`` a`b ``"), [pair("a`b", "c")]);
        assert_eq!(spans("**`bold code`**"), [pair("bold code", "sc")]);
    }

    fn parenthesised_path() -> impl proptest::strategy::Strategy<Value = String> {
        use proptest::prelude::*;
        "[a-z_.]{0,4}".prop_recursive(4, 24, 3, |inner| {
            proptest::collection::vec(inner, 1..4)
                .prop_map(|parts| parts.iter().map(|part| format!("a({part})")).collect::<String>())
        })
    }

    proptest::proptest! {
        #[test]
        fn an_address_keeps_the_parentheses_it_opens_and_leaves_the_ones_around_it(
            path in parenthesised_path(),
            around in proptest::sample::select(vec![("", ""), ("(", ")"), ("(", ")."), ("((", ")),"), ("", ").")]),
            space in proptest::sample::select(vec!["", " "]),
        ) {
            let address = format!("https://example.org/wiki/{path}z()");
            let (before, after) = around;
            for (source, words) in [
                (format!("{before}[Guide]({space}{address}{space}){after} (more)"), "Guide"),
                (format!("{before}{address}{after} (more)"), address.as_str()),
            ] {
                let read = line(&source);
                proptest::prop_assert_eq!(&read.text, &format!("{before}{words}{after} (more)"));
                proptest::prop_assert_eq!(read.spans.len(), 1);
                proptest::prop_assert_eq!(&read.text[read.spans[0].range.clone()], words);
                proptest::prop_assert_eq!(read.spans[0].look.link.as_deref(), Some(address.as_str()));
            }
        }
    }

    #[test]
    fn a_link_whose_address_never_closes_stays_as_typed_around_the_address() {
        for source in [
            "[Guide](https://example.org/a_(b)",
            "[Guide](https://example.org/a_(b) and more",
        ] {
            let read = line(source);
            assert_eq!(read.text, source);
            let links = read.spans.iter().filter_map(|span| span.look.link.as_deref());
            assert_eq!(links.collect::<Vec<_>>(), ["https://example.org/a_(b)"]);
        }
    }

    #[test]
    fn an_address_leaves_the_brackets_and_quotes_around_it() {
        for (source, address) in [
            ("[https://example.org/a]", "https://example.org/a"),
            ("([https://example.org/a].)", "https://example.org/a"),
            ("https://example.org/a[1]", "https://example.org/a[1]"),
            ("[https://example.org/a[(1)]]", "https://example.org/a[(1)]"),
            ("http://[::1]", "http://[::1]"),
            ("\u{201c}https://example.org/a\u{201d}", "https://example.org/a"),
            ("\u{2018}https://example.org/a.\u{2019}", "https://example.org/a"),
            ("[Guide](<https://example.org/a>)", "https://example.org/a"),
            ("[Guide]( <https://example.org/a_(b)> )", "https://example.org/a_(b)"),
            ("[Guide](<<https://example.org/a>>)", "<<https://example.org/a>>"),
            ("[Guide](<crowbar-thread://t-abc>)", "<crowbar-thread://t-abc>"),
        ] {
            let read = line(source);
            let links = read.spans.iter().filter_map(|span| span.look.link.as_deref());
            assert_eq!(links.collect::<Vec<_>>(), [address], "{source}");
        }
    }

    #[test]
    fn an_unfinished_file_link_leaves_the_next_link_alone() {
        for address in ["https://example.org/b", "notes.md"] {
            let read = line(&format!("(See [draft](docs/plan.md and [Guide]({address}))"));
            assert_eq!(read.text, "(See [draft](docs/plan.md and Guide)");
            let links = read.spans.iter().filter_map(|span| span.look.link.as_deref());
            assert_eq!(links.collect::<Vec<_>>(), [address]);
        }
    }

    #[test]
    fn a_sentence_or_a_function_call_cannot_turn_into_a_file_link() {
        for source in [
            "handlers[name](event, ctx.data)",
            "The word [sic](i.e. as written) stays",
            "See [1](Smith et al. 2020)",
            "array[key](a / b)",
        ] {
            let read = line(source);
            assert_eq!(read.text, source);
            assert!(read.spans.iter().all(|span| span.look.link.is_none()));
        }
    }

    #[test]
    fn the_title_is_not_part_of_a_link_destination() {
        for (source, target) in [
            (r#"[Plan](docs/plan.md "The plan")"#, "docs/plan.md"),
            (r#"[Plan](docs/plan.md "The \"big\" plan")"#, "docs/plan.md"),
            (r#"[Plan](docs/plan.md 'Author\'s plan')"#, "docs/plan.md"),
            (r#"[Plan](docs/plan.md (The \(big\) plan))"#, "docs/plan.md"),
            ("[Plan](docs/plan.md 'The plan')", "docs/plan.md"),
            (r#"[Plan](<docs/The plan.md> "Plan")"#, "docs/The plan.md"),
            ("[Plan](docs/plan.md (The plan))", "docs/plan.md"),
        ] {
            let read = line(source);
            assert_eq!(read.text, "Plan", "{source}");
            assert_eq!(read.spans.len(), 1, "{source}");
            assert_eq!(read.spans[0].look.link.as_deref(), Some(target), "{source}");
        }
    }

    #[test]
    fn local_link_destinations_keep_spaces_and_parentheses_and_only_consume_their_own_text() {
        for (source, path) in [
            ("<docs/Reading list.md:42>", "docs/Reading list.md:42"),
            ("<notes/Chapter #3.md>", "notes/Chapter #3.md"),
            ("<What now?.md>", "What now?.md"),
            ("<file:///work/First draft (2).md>", "file:///work/First draft (2).md"),
            ("<a name with ) in it>", "a name with ) in it"),
            ("<file:First draft>", "file:First draft"),
            ("<./notes (old)/résumé.txt>", "./notes (old)/résumé.txt"),
            (" /tmp/Paper%20one.pdf ", "/tmp/Paper%20one.pdf"),
        ] {
            let read = line(&format!("See [Guide]({source}), then [Web](https://example.org)."));
            assert_eq!(read.text, "See Guide, then Web.", "{source}");
            let links = read.spans.iter().filter_map(|span| span.look.link.as_deref());
            assert_eq!(links.collect::<Vec<_>>(), [path, "https://example.org"], "{source}");
        }
        for source in [
            "[File](a b)",
            "[File](notes/two words.md)",
            "[File](guide.md \"two\nlines\")",
            "[File](docs/two\nlines.md)",
            "[File](<docs/two lines.md)",
        ] {
            let read = line(source);
            assert_eq!(read.text, source);
            assert!(read.spans.is_empty());
        }
    }

    #[test]
    fn a_blank_bracketed_address_stays_literal() {
        for source in ["[Blank](< >)", "[Blank](<   >)", "[Blank](<\t>)"] {
            let read = line(source);
            assert_eq!(read.text, source);
            assert!(read.spans.is_empty());
        }
    }

    #[test]
    fn a_web_picture_is_a_link_even_with_no_description() {
        let url = "https://example.org/images/chart.png";
        for (alt, expected) in [
            ("Trend", "Trend"),
            ("", url),
            ("   ", url),
            (r"**Q1** \& Q2", "Q1 & Q2"),
        ] {
            let read = line(&format!("![{alt}]({url})"));
            assert_eq!(read.text, expected);
            assert_eq!(read.spans[0].look.link.as_deref(), Some(url));
        }
    }

    #[test]
    fn an_unreadable_picture_explains_the_link_and_keeps_its_literal_filename() {
        let path = r" captures/a<b>\10%20#1?.png";
        let Block::UnavailablePicture(line) = unavailable_picture("Growth", path) else {
            panic!()
        };
        assert_eq!(line.text, "Growth");
        let target = line.spans[0].look.link.as_deref().unwrap();
        assert_eq!(file::resolve(target, Some("/work")), Some(format!("/work/{path}")));
    }

    #[test]
    fn links_keep_their_words_and_where_they_go() {
        assert_eq!(
            line("[Guide](\thttps://example.org/a\t)"),
            line("[Guide](https://example.org/a)")
        );
        let read = line("see [the guide](https://example.org/a) or https://example.org/b.");
        assert_eq!(read.text, "see the guide or https://example.org/b.");
        let links: Vec<(&str, &str)> = read
            .spans
            .iter()
            .map(|span| (&read.text[span.range.clone()], span.look.link.as_deref().unwrap()))
            .collect();
        assert_eq!(
            links,
            [
                ("the guide", "https://example.org/a"),
                ("https://example.org/b", "https://example.org/b")
            ]
        );
        assert_eq!(super::line("an [aside] and a[0](x y)").spans, []);
    }

    #[test]
    fn a_mark_that_is_not_one_stays_as_it_was_typed() {
        for plain in [
            "2 * 3 * 4",
            "a_file_name.rs",
            "snake_case and more_snake",
            "an unclosed **strong",
            "an unclosed `tick",
            "a lone ~ and * and _",
            "5 ~ 6",
        ] {
            assert_eq!(read(plain), (plain.to_string(), vec![]), "{plain}");
        }
        assert_eq!(read(r"\*not soft\* and \`not code\`").0, "*not soft* and `not code`");
        assert_eq!(
            read("**unclosed and *closed*"),
            ("**unclosed and closed".into(), vec![pair("closed", "e")])
        );
    }

    #[test]
    fn an_answer_reads_as_its_blocks() {
        let read = blocks(
            "# Title\n\nFirst line\nof one paragraph.\n\n## Next ##\n- one\n- two\n  more of two\n  - inner\n1. first\n2) second\n\n> quoted\n> again\n\n---\n\n| a | b |\n|---|---|\n| 1 | 2 |\nlast",
        );
        let kinds: Vec<String> = read
            .iter()
            .map(|block| match block {
                Block::Paragraph(l) | Block::UnavailablePicture(l) => format!("p:{}", l.text),
                Block::Heading { level, line } => format!("h{level}:{}", line.text),
                Block::Code { language, text } => format!("code:{language:?}:{text}"),
                Block::List(items) => format!(
                    "list:{}",
                    items
                        .iter()
                        .map(|i| format!("{}{} {}", "  ".repeat(i.depth), i.marker, i.line.text))
                        .collect::<Vec<_>>()
                        .join("/")
                ),
                Block::Quote { line, .. } => format!("q:{}", line.text),
                Block::Table(rows) => format!("table:{}", rows.len()),
                Block::Rule => "rule".into(),
                Block::Video { index, .. } => format!("video {index}"),
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "h1:Title",
                "p:First line\nof one paragraph.",
                "h2:Next",
                "list:• one/• two\nmore of two/  • inner/1. first/2. second",
                "q:quoted\nagain",
                "rule",
                "table:3",
                "p:last",
            ]
        );
    }

    #[test]
    fn a_list_continuation_is_indented_past_its_marker() {
        for spaces in 0..=32 {
            let indent = " ".repeat(spaces);
            for after in [spaces, spaces.saturating_sub(1)] {
                let less = " ".repeat(after);
                let source = format!("{indent}- nested\n{indent}  continued\n{less}back at the margin");
                let parsed = blocks(&source);
                let [Block::List(items), Block::Paragraph(end)] = &parsed[..] else {
                    panic!("expected a list and a paragraph with {spaces} and {after} spaces");
                };
                assert_eq!(items[0].line.text, "nested\ncontinued");
                assert_eq!(end.text, "back at the margin");
            }
        }
    }

    #[test]
    fn a_wrapped_link_label_keeps_its_line_break_and_destination() {
        for destination in ["https://example.org", "guide.md", "crowbar-thread://t-abc"] {
            let source = format!("[the setup\nguide]({destination})");
            let [Block::Paragraph(parsed)] = &blocks(&source)[..] else {
                panic!("expected one paragraph");
            };
            assert_eq!(parsed.text, "the setup\nguide");
            assert_eq!(parsed.spans.len(), 1);
            assert_eq!(parsed.spans[0].look.link.as_deref(), Some(destination));
            assert_eq!(parsed.spans[0].range, 0..parsed.text.len());
        }
    }

    #[test]
    fn a_backslash_cannot_extend_a_link_label_over_a_line_break() {
        let source = "[one\\\ntwo](guide.md)";
        let [Block::Paragraph(parsed)] = &blocks(source)[..] else {
            panic!("expected one paragraph");
        };
        assert_eq!(parsed.text, source);
        assert!(parsed.spans.iter().all(|span| span.look.link.is_none()));
    }

    #[test]
    fn breaks_survive_inline_styles_and_incomplete_links_as_text_arrives() {
        let text = "**Café**\r\n`東京`\r\n[unfinished](https://example.org/\r\nnext)";
        let [Block::Paragraph(parsed)] = &blocks(text)[..] else {
            panic!("expected one paragraph");
        };
        assert_eq!(parsed.text, "Café\n東京\n[unfinished](https://example.org/\nnext)");
        assert_eq!(&parsed.text[parsed.spans[0].range.clone()], "Café");
        assert_eq!(&parsed.text[parsed.spans[1].range.clone()], "東京");
        assert!(parsed.spans[0].look.strong && parsed.spans[1].look.code);
    }

    #[test]
    fn fenced_code_is_kept_as_written_and_reads_as_code_before_it_is_closed() {
        let read = blocks("Run this:\n```sh\nls -la\n\n  **not strong**\n```\nDone.");
        assert_eq!(
            read,
            [
                Block::Paragraph(line("Run this:")),
                Block::Code {
                    language: Some("sh".into()),
                    text: "ls -la\n\n  **not strong**".into()
                },
                Block::Paragraph(line("Done.")),
            ]
        );
        assert_eq!(
            blocks("```\nfn main() {"),
            [Block::Code {
                language: None,
                text: "fn main() {".into()
            }]
        );
        assert_eq!(
            blocks("````md\n```\ninner\n```\n````\n~~~\ntilde\n~~~"),
            [
                Block::Code {
                    language: Some("md".into()),
                    text: "```\ninner\n```".into()
                },
                Block::Code {
                    language: None,
                    text: "tilde".into()
                },
            ]
        );
    }

    #[test]
    fn an_inline_code_or_escaped_bracket_cannot_finish_a_thread_link() {
        for raw in [
            "See [note: `foo](crowbar-thread://t-abc)`",
            r"[Title\](crowbar-thread://t-abc)",
        ] {
            assert!(line(raw).spans.iter().all(|span| span.look.link.is_none()), "{raw}");
        }
        let parsed = line("[`Code`](crowbar-thread://t-abc)");
        assert_eq!(parsed.text, "Code");
        assert_eq!(parsed.spans[0].look.link.as_deref(), Some("crowbar-thread://t-abc"));
    }

    #[test]
    fn bare_thread_and_message_links_parse_only_when_standalone_and_valid() {
        let parsed = line("See crowbar-thread://t-abc#turn-3, and crowbar-thread://t-def.");
        let links: Vec<(&str, &str)> = parsed
            .spans
            .iter()
            .filter_map(|span| Some((&parsed.text[span.range.clone()], span.look.link.as_deref()?)))
            .collect();
        assert_eq!(
            links,
            vec![
                ("crowbar-thread://t-abc#turn-3", "crowbar-thread://t-abc#turn-3"),
                ("crowbar-thread://t-def", "crowbar-thread://t-def"),
            ]
        );
        for literal in [
            "crowbar-thread://t-abc#turn",
            "crowbar-thread://t-abc#turn-0",
            "![Image](crowbar-thread://t-abc)",
            r"\[Literal](crowbar-thread://t-abc)",
            "`crowbar-thread://t-abc#turn-1`",
        ] {
            assert!(
                line(literal).spans.iter().all(|span| span.look.link.is_none()),
                "{literal}"
            );
        }
    }

    #[test]
    fn brackets_before_a_link_stay_plain_text() {
        let parsed = line("See [1] in [the guide](https://example.org) now.");
        assert_eq!(parsed.text, "See [1] in the guide now.");
        let links: Vec<_> = parsed
            .spans
            .iter()
            .filter_map(|s| s.look.link.as_deref().map(|u| (&parsed.text[s.range.clone()], u)))
            .collect();
        assert_eq!(links, vec![("the guide", "https://example.org")]);
    }

    #[test]
    fn what_looks_like_a_block_and_is_not_one_is_a_paragraph() {
        assert_eq!(blocks("#hashtag"), [Block::Paragraph(line("#hashtag"))]);
        assert_eq!(blocks("-not a list"), [Block::Paragraph(line("-not a list"))]);
        assert_eq!(blocks("1.5 is a number"), [Block::Paragraph(line("1.5 is a number"))]);
        assert_eq!(blocks("a line\n---"), [Block::Paragraph(line("a line\n---"))]);
        assert_eq!(blocks(""), []);
        assert_eq!(blocks("\n\n  \n"), []);
    }
}
