// SPDX-License-Identifier: MIT
//! The local pictures and videos an Agent's reply embeds. Lever and the shell both find them
//! here, so they agree on what is one.

use crate::viewer::is_video;
use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;

/// The longest path an embed can name, in bytes.
const MAX_PATH_BYTES: usize = 4096;

/// A local picture or video that a reply embeds with `![name](destination)`, alone on its
/// line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoEmbed {
    /// The embed in the reply, from its `!` to its closing `)`.
    pub range: Range<usize>,
    /// The file, absolute or relative to the thread's folder, with escapes
    /// read, and the percent signs of a `file:///` address.
    pub path: String,
    /// The alternative text between the brackets, with escapes read.
    pub alt: String,
}

impl VideoEmbed {
    /// Whether the destination names a picture.
    pub fn is_picture(&self) -> bool {
        is_picture(&self.path)
    }

    /// The file's name without its folder.
    pub fn file_name(&self) -> &str {
        file_name(&self.path)
    }
}

/// Whether the file names a picture in a format Lever can decode.
pub fn is_picture(path: &str) -> bool {
    Path::new(file_name(path))
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ["png", "jpg", "jpeg", "webp"]
                .iter()
                .any(|kind| ext.eq_ignore_ascii_case(kind))
        })
}

/// The local videos that `reply` embeds, in order.
pub fn video_embeds(reply: &str) -> Vec<VideoEmbed> {
    media_embeds(reply)
        .into_iter()
        .filter(|embed| !embed.is_picture())
        .collect()
}

/// The local pictures and videos that `reply` embeds, in order.
///
/// An embed counts when it is all there is on its line, outside code, quotes,
/// tables and headings, and names a picture or video by an
/// absolute path, a `file:///` address or a path relative to the thread's
/// folder, in `<...>` when it has spaces. An address with any other scheme or
/// with a host never counts. Blocks are read as the drawer reads them, so what
/// this finds is never within code there. Text that follows a finished
/// paragraph never changes what was found before it.
pub fn media_embeds(reply: &str) -> Vec<VideoEmbed> {
    let mut found = Vec::new();
    if !reply.contains("![") {
        return found;
    }
    let mut passage = Passage::default();
    let mut fenced: Option<&str> = None;
    let mut indented: Option<&str> = None;
    let mut item: Option<usize> = None;
    let mut from = 0;
    for raw in reply.split_inclusive('\n') {
        let start = from;
        from += raw.len();
        let indent = raw.len() - raw.trim_start().len();
        let line = raw.trim();
        let shallow = indent < 4 && raw[..indent].bytes().all(|b| b == b' ');
        let fence = fence(line);
        if let Some(mark) = fenced {
            if shallow && closes(fence, mark) {
                fenced = None;
            }
            continue;
        }
        if shallow && let Some((mark, _)) = fence {
            passage.finish(reply, &mut found);
            fenced = Some(mark);
            (indented, item) = (None, None);
            continue;
        }
        if line.is_empty() {
            passage.finish(reply, &mut found);
            item = None;
            continue;
        }
        if shallow {
            indented = None;
        }
        let within = indented.is_some();
        match indented {
            Some(mark) if closes(fence, mark) => indented = None,
            None => {
                indented = fence
                    .filter(|(mark, info)| !(mark.starts_with('`') && info.contains('`')))
                    .map(|(mark, _)| mark);
            }
            Some(_) => {}
        }
        let begins_item = list_item(&raw[indent..]);
        let continues = !begins_item && item.is_some_and(|marker| indent > marker);
        if begins_item || (item.is_some() && !continues) {
            passage.finish(reply, &mut found);
            item = begins_item.then_some(indent);
        }
        if !begins_item && !continues && apart(line) {
            passage.finish(reply, &mut found);
            continue;
        }
        let line = start + indent..start + indent + line.len();
        passage.lines.push((line, !within));
    }
    passage.finish(reply, &mut found);
    found
}

/// Lines read as one run of words, so a code span can go from one to another.
#[derive(Default)]
struct Passage {
    /// Each line without the space around it, and whether an embed can be there.
    lines: Vec<(Range<usize>, bool)>,
}

impl Passage {
    fn finish(&mut self, reply: &str, found: &mut Vec<VideoEmbed>) {
        let lines = std::mem::take(&mut self.lines);
        let (Some((first, _)), Some((last, _))) = (lines.first(), lines.last()) else {
            return;
        };
        if !lines.iter().any(|(line, _)| reply[line.clone()].starts_with("![")) {
            return;
        }
        let ticks = Ticks::read(reply, first.start..last.end);
        let bytes = reply.as_bytes();
        let mut at = first.start;
        for (line, open) in lines {
            if open
                && at <= line.start
                && let Some(embed) = embed_on(reply, line.clone(), &ticks)
            {
                found.push(embed);
                at = line.end;
                continue;
            }
            at = at.max(line.start);
            while at < line.end {
                at = match bytes[at] {
                    b'\\' => after_escape(bytes, at),
                    b'`' => ticks.after(bytes, at),
                    _ => at + 1,
                };
            }
        }
    }
}

/// Where each run of backticks starts in a passage, by its length.
struct Ticks(HashMap<usize, Vec<usize>>);

impl Ticks {
    fn read(reply: &str, passage: Range<usize>) -> Self {
        let bytes = &reply.as_bytes()[..passage.end];
        let mut runs: HashMap<usize, Vec<usize>> = HashMap::new();
        let mut at = passage.start;
        while at < bytes.len() {
            let len = run(bytes, at);
            if len > 0 {
                runs.entry(len).or_default().push(at);
            }
            at += len.max(1);
        }
        Self(runs)
    }

    /// Past the code span that opens at `at`, or past the backticks there when
    /// nothing closes them.
    fn after(&self, bytes: &[u8], at: usize) -> usize {
        let len = run(bytes, at);
        let opened = at + len;
        self.0
            .get(&len)
            .and_then(|starts| starts.get(starts.partition_point(|start| *start < opened)))
            .map_or(opened, |close| close + len)
    }
}

fn run(bytes: &[u8], at: usize) -> usize {
    bytes[at..].iter().take_while(|b| **b == b'`').count()
}

/// Past the backslash at `at` and the punctuation it escapes, if any.
fn after_escape(bytes: &[u8], at: usize) -> usize {
    match bytes.get(at + 1) {
        Some(next) if next.is_ascii_punctuation() => at + 2,
        _ => at + 1,
    }
}

/// The embed that is all of `line`.
fn embed_on(reply: &str, line: Range<usize>, ticks: &Ticks) -> Option<VideoEmbed> {
    let bytes = &reply.as_bytes()[..line.end];
    if !bytes[line.start..].starts_with(b"![") {
        return None;
    }
    let label = line.start + 2;
    let label_end = label_end(bytes, label, ticks)?;
    let destination = spaces(bytes, label_end + 2);
    let (destination, after) = if bytes.get(destination) == Some(&b'<') {
        let end = until(bytes, destination + 1, b'>', Some(b'<'))?;
        (destination + 1..end, end + 1)
    } else {
        let end = bare_end(bytes, destination);
        (destination..end, end)
    };
    let mut at = spaces(bytes, after);
    if at > after
        && let Some(quote @ (b'"' | b'\'' | b'(')) = bytes.get(at).copied()
    {
        let close = if quote == b'(' { b')' } else { quote };
        at = spaces(bytes, until(bytes, at + 1, close, None)? + 1);
    }
    if bytes.get(at) != Some(&b')') || at + 1 != line.end {
        return None;
    }
    Some(VideoEmbed {
        alt: unescape(&reply[label..label_end]),
        path: local_media(&unescape(&reply[destination]))?,
        range: line,
    })
}

/// The `]` that closes the label which starts at `at`, with a `(` after it.
fn label_end(bytes: &[u8], mut at: usize, ticks: &Ticks) -> Option<usize> {
    let mut depth = 0usize;
    while let Some(byte) = bytes.get(at) {
        at = match byte {
            b'\\' => after_escape(bytes, at),
            b'`' => ticks.after(bytes, at),
            b']' if depth == 0 => return (bytes.get(at + 1) == Some(&b'(')).then_some(at),
            b']' => {
                depth -= 1;
                at + 1
            }
            b'[' => {
                depth += 1;
                at + 1
            }
            _ => at + 1,
        };
    }
    None
}

fn spaces(bytes: &[u8], mut at: usize) -> usize {
    while matches!(bytes.get(at), Some(b' ' | b'\t')) {
        at += 1;
    }
    at
}

/// The next `close` from `at` on, or nothing when `never` comes first.
fn until(bytes: &[u8], mut at: usize, close: u8, never: Option<u8>) -> Option<usize> {
    while let Some(byte) = bytes.get(at) {
        at = match *byte {
            b'\\' => after_escape(bytes, at),
            byte if byte == close => return Some(at),
            byte if Some(byte) == never => return None,
            _ => at + 1,
        };
    }
    None
}

/// Where a destination outside `<...>` ends: at a space, or at a `)` that
/// closes nothing within it.
fn bare_end(bytes: &[u8], mut at: usize) -> usize {
    let mut depth = 0usize;
    while let Some(byte) = bytes.get(at) {
        at = match byte {
            b'\\' => after_escape(bytes, at),
            b'(' => {
                depth += 1;
                at + 1
            }
            b')' if depth == 0 => break,
            b')' => {
                depth -= 1;
                at + 1
            }
            byte if byte.is_ascii_whitespace() => break,
            _ => at + 1,
        };
    }
    at
}

fn unescape(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut chars = source.chars().peekable();
    while let Some(c) = chars.next() {
        let escaped = (c == '\\').then(|| chars.next_if(char::is_ascii_punctuation)).flatten();
        out.push(escaped.unwrap_or(c));
    }
    out
}

/// The local picture or video a destination names, or nothing for a remote address and
/// for any other file.
fn local_media(destination: &str) -> Option<String> {
    let path = match scheme(destination) {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("file") => {
            decode_percent(rest.strip_prefix("//").filter(|path| path.starts_with('/'))?)?
        }
        Some(_) => return None,
        None => destination.to_owned(),
    };
    let local = path.len() <= MAX_PATH_BYTES && !path.starts_with("//") && !path.chars().any(char::is_control);
    (local && (is_picture(&path) || is_video(Path::new(file_name(&path))))).then_some(path)
}

fn scheme(destination: &str) -> Option<(&str, &str)> {
    let (scheme, rest) = destination.split_once(':')?;
    (scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.')))
    .then_some((scheme, rest))
}

fn decode_percent(source: &str) -> Option<String> {
    let mut out = Vec::with_capacity(source.len());
    let mut bytes = source.bytes();
    while let Some(byte) = bytes.next() {
        if byte != b'%' {
            out.push(byte);
            continue;
        }
        let mut digit = || char::from(bytes.next()?).to_digit(16);
        out.push(u8::try_from(digit()? * 16 + digit()?).ok()?);
    }
    String::from_utf8(out).ok()
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The mark of the fence a line opens or closes, and what follows it.
fn fence(line: &str) -> Option<(&str, &str)> {
    let mark = line.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let run = line.len() - line.trim_start_matches(mark).len();
    (run >= 3).then(|| (&line[..run], line[run..].trim()))
}

fn closes(fence: Option<(&str, &str)>, mark: &str) -> bool {
    fence.is_some_and(|(close, info)| close.starts_with(mark) && info.is_empty())
}

fn list_item(line: &str) -> bool {
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    let numbered = (1..=9).contains(&digits) && [". ", ") "].iter().any(|mark| line[digits..].starts_with(mark));
    numbered || ["- ", "* ", "+ "].iter().any(|mark| line.starts_with(mark))
}

/// Whether a line that begins no list item is a heading, a quote or a table's
/// row.
fn apart(line: &str) -> bool {
    let level = line.bytes().take_while(|b| *b == b'#').count();
    let heading = (1..=6).contains(&level) && (line.len() == level || line[level..].starts_with(' '));
    heading || line.starts_with('>') || (line.starts_with('|') && line.len() > 1)
}

#[cfg(test)]
mod tests;
