//! Keeps pictures written as base64 out of stored diffs without losing a line.

use super::{MIN_BASE64_IMAGE_RUN, base64_scan_step, find_next_image_magic, has_any_image_magic};
use std::borrow::Cow;

#[cfg(test)]
mod tests;

const MIN_WRAPPED_LINE: usize = 20;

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

fn picture_run(content: &str, start: usize) -> (usize, usize) {
    let bytes = content.as_bytes();
    let (mut end, mut count) = (start, 0);
    while end < bytes.len() {
        let padding = bytes[end] == b'=';
        if !padding && count >= MIN_BASE64_IMAGE_RUN && bytes[end - 1] == b'=' {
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

fn wrapped_length(content: &str) -> Option<usize> {
    let body = content.trim_end_matches('=');
    if content.len() - body.len() > 2
        || body.contains('=')
        || !body.contains(|c: char| c.is_ascii_alphanumeric() || c == '/')
        || find_next_image_magic(body).is_some_and(|(at, ..)| at == 0)
    {
        return None;
    }
    let (mut at, mut count) = (0, content.len() - body.len());
    while at < body.len() {
        let (step, added) = base64_scan_step(body.as_bytes(), at)?;
        at += step;
        count += added;
    }
    Some(count)
}

fn continued(first: &Line<'_>, count: usize, following: &[Line<'_>]) -> (usize, usize) {
    let (mut taken, mut total, mut width) = (0, count, count.max(MIN_WRAPPED_LINE));
    let mut previous = first;
    for line in following {
        if previous.content.ends_with('=') || line.marker != first.marker {
            break;
        }
        let Some(length) = wrapped_length(line.content).filter(|length| *length >= width) else {
            break;
        };
        width = length;
        total += length;
        taken += 1;
        previous = line;
    }
    (taken, total)
}

/// Replaces each picture that a unified diff holds as base64 with a short
/// placeholder. Every line stays, with its marker and its line ending.
///
/// The lines that go on with a wrapped picture each become the placeholder.
/// Such a line follows directly, has the same marker, is base64 throughout and
/// is at least as long as the picture's lines before it. A shorter last line
/// stays as written, because it looks the same as an ordinary short line.
pub(crate) fn strip_base64_images_from_patch(patch: &str) -> Cow<'_, str> {
    if !has_any_image_magic(patch) {
        return Cow::Borrowed(patch);
    }
    let lines = lines(patch);
    let mut out = String::with_capacity(patch.len());
    let mut replaced = false;
    let mut next = 0;
    while let Some(line) = lines.get(next) {
        next += 1;
        out.push_str(line.marker);
        let content = line.content;
        let mut cursor = 0;
        let mut continuation = None;
        while let Some((rel, magic, prefix, placeholder)) = find_next_image_magic(&content[cursor..]) {
            let start = cursor + rel;
            let (end, count) = picture_run(content, start);
            let (taken, total) = if end == content.len() {
                continued(line, count, &lines[next..])
            } else {
                (0, count)
            };
            if total < MIN_BASE64_IMAGE_RUN {
                let past = start + magic.len();
                out.push_str(&content[cursor..past]);
                cursor = past;
                continue;
            }
            let before = &content[cursor..start];
            let named = before.to_ascii_lowercase().ends_with(prefix);
            let address = if named { prefix.len() } else { 0 };
            out.push_str(&before[..before.len() - address]);
            out.push_str(placeholder);
            replaced = true;
            cursor = end;
            continuation = Some((taken, placeholder));
        }
        out.push_str(&content[cursor..]);
        out.push_str(line.ending);
        if let Some((taken, placeholder)) = continuation {
            for line in &lines[next..next + taken] {
                out.push_str(line.marker);
                out.push_str(placeholder);
                out.push_str(line.ending);
            }
            next += taken;
        }
    }
    if replaced {
        Cow::Owned(out)
    } else {
        Cow::Borrowed(patch)
    }
}
