//! Keeps pictures written as base64 out of stored diffs without losing a line.

use super::{IMAGE_BASE64_MAGICS, MIN_BASE64_IMAGE_RUN, base64_scan_step, find_next_image_magic, has_any_image_magic};
use std::borrow::Cow;

#[cfg(test)]
mod tests;

const MIN_WRAPPED_LINE: usize = 20;
/// The signature of a PNG and the first byte after it, which is always zero.
const PNG_START: &str = "iVBORw0KGgoA";

struct Line<'a> {
    marker: &'a str,
    content: &'a str,
    ending: &'a str,
}

fn lines(patch: &str) -> Vec<Line<'_>> {
    let mut lines = Vec::new();
    let mut rest = patch;
    while !rest.is_empty() {
        let end = rest.find(['\r', '\n']).unwrap_or(rest.len());
        let (line, after) = rest.split_at(end);
        let ending = if after.starts_with("\r\n") {
            2
        } else {
            after.len().min(1)
        };
        let marker = usize::from(line.starts_with(['+', '-', ' ']));
        lines.push(Line {
            marker: &line[..marker],
            content: &line[marker..],
            ending: &after[..ending],
        });
        rest = &after[ending..];
    }
    lines
}

/// Where base64 that starts at `start` ends, and its characters. At most two
/// `=` close it.
fn picture_run(content: &str, start: usize) -> (usize, usize) {
    let bytes = content.as_bytes();
    let (mut end, mut count, mut padding) = (start, 0, 0);
    while end < bytes.len() {
        if bytes[end] == b'=' {
            padding += 1;
        } else if padding > 0 {
            break;
        }
        if padding > 2 {
            break;
        }
        let Some((step, added)) = base64_scan_step(bytes, end) else {
            break;
        };
        end += step;
        count += added;
    }
    (end, count)
}

fn mixed(run: &str) -> bool {
    run.contains(|c: char| c.is_ascii_uppercase())
        && run.contains(|c: char| c.is_ascii_lowercase())
        && run.contains(|c: char| c.is_ascii_digit())
}

/// How far a line goes on with a picture from the line before, and its base64
/// characters. Escaped line feeds are no part of a wrapped picture. A run with
/// `-` or `_` is one only when it mixes both cases and digits, unlike a name.
fn opening_run(content: &str) -> (usize, usize) {
    let (end, count) = picture_run(content, 0);
    let run = &content[..end];
    if run.contains(|c: char| c.is_ascii_alphanumeric() || c == '/')
        && (!run.contains(['-', '_']) || mixed(run))
        && !run.replace("\\/", "").contains('\\')
        && !IMAGE_BASE64_MAGICS.iter().any(|(magic, ..)| run.starts_with(magic))
    {
        (end, count)
    } else {
        (0, 0)
    }
}

struct Wrapped {
    /// The lines that go on with the picture, and how much of each is its own.
    lines: Vec<(usize, usize)>,
    total: usize,
    /// Base64 characters that open the line after those.
    tail: usize,
}

/// Follows a picture from the line before `next` through one version of the
/// file, the one without the lines marked `other`.
fn follow(lines: &[Line<'_>], next: usize, count: usize, other: &str) -> Wrapped {
    let mut wrapped = Wrapped {
        lines: Vec::new(),
        total: count,
        tail: 0,
    };
    let mut width = count.max(MIN_WRAPPED_LINE);
    for (at, line) in lines.iter().enumerate().skip(next) {
        if line.marker == other || line.marker.is_empty() && line.content.starts_with('\\') {
            continue;
        }
        if line.marker.is_empty() {
            break;
        }
        let (end, length) = opening_run(line.content);
        let rest = &line.content[end..];
        let closed = (wrapped.total + length).is_multiple_of(4)
            && (rest.starts_with(['"', '\'', '`', ')', '<']) || rest.starts_with("\\\""));
        if !(rest.is_empty() || closed) {
            break;
        }
        if length < width {
            wrapped.tail = length;
            break;
        }
        wrapped.lines.push((at, end));
        wrapped.total += length;
        width = length;
        if closed || line.content.ends_with('=') {
            break;
        }
    }
    wrapped
}

/// Replaces each picture that a unified diff holds as base64 with a short
/// placeholder. Every line stays, with its marker and its line ending, and the
/// diff never gets longer.
///
/// The lines that go on with a wrapped picture each become the placeholder.
/// Such a line comes next in the old or the new version of the file, is base64
/// up to its end or a closing quote, bracket or tag where base64 can end, and is
/// at least as long as the picture's lines before it. A shorter last line stays as written, because
/// it looks the same as an ordinary short line.
pub(crate) fn strip_base64_images_from_patch(patch: &str) -> Cow<'_, str> {
    if !has_any_image_magic(patch) {
        return Cow::Borrowed(patch);
    }
    let lines = lines(patch);
    let mut goes_on = vec![None; lines.len()];
    let mut out = String::with_capacity(patch.len());
    let mut replaced = false;
    for (at, line) in lines.iter().enumerate() {
        out.push_str(line.marker);
        let content = line.content;
        let mut cursor = 0;
        if let Some((end, placeholder)) = goes_on[at] {
            out.push_str(placeholder);
            cursor = end;
        }
        while let Some((rel, _, prefix, placeholder)) = find_next_image_magic(&content[cursor..]) {
            let start = cursor + rel;
            let (end, count) = picture_run(content, start);
            let before = &content[cursor..start];
            let address = before.to_ascii_lowercase();
            let named = address.ends_with(prefix);
            let plain =
                count >= MIN_WRAPPED_LINE || address.ends_with(";base64,") || content[start..].starts_with(PNG_START);
            let enough = count >= MIN_BASE64_IMAGE_RUN;
            let mut picture = enough;
            if end == content.len() && !content.ends_with('=') && !line.marker.is_empty() {
                for other in ["-", "+"].into_iter().filter(|other| *other != line.marker) {
                    let wrapped = follow(&lines, at + 1, count, other);
                    let whole = wrapped.total + if plain { wrapped.tail } else { 0 };
                    if enough || whole >= MIN_BASE64_IMAGE_RUN && (plain || wrapped.lines.len() > 1) {
                        picture = true;
                        for (at, end) in wrapped.lines {
                            goes_on[at] = Some((end, placeholder));
                            replaced = true;
                        }
                    }
                }
            }
            let from = start - if named { prefix.len() } else { 0 };
            if picture && end - from >= placeholder.len() {
                out.push_str(&content[cursor..from]);
                out.push_str(placeholder);
                replaced = true;
                cursor = end;
            } else {
                out.push_str(&content[cursor..end]);
                cursor = end;
            }
        }
        out.push_str(&content[cursor..]);
        out.push_str(line.ending);
    }
    if replaced {
        Cow::Owned(out)
    } else {
        Cow::Borrowed(patch)
    }
}
