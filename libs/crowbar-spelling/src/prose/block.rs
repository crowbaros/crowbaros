// SPDX-License-Identifier: MIT

use super::{Context, Prose, Region};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Fence {
    marker: char,
    width: usize,
    max_indent: usize,
}

fn unquote(mut line: &str, limit: usize) -> (usize, &str) {
    let mut quotes = 0;
    while quotes < limit
        && !line.starts_with("    ")
        && let Some(rest) = line.trim_start_matches(' ').strip_prefix('>')
    {
        line = rest.strip_prefix(' ').unwrap_or(rest);
        quotes += 1;
    }
    (quotes, line)
}

pub(super) fn heading(line: &str) -> bool {
    let start = line.trim_start();
    let body = start.trim_start_matches('#');
    (1..=6).contains(&(start.len() - body.len())) && (body.is_empty() || body.starts_with(char::is_whitespace))
}

fn divider(start: &str) -> bool {
    let Some(marker @ ('-' | '*' | '_' | '=')) = start.chars().next() else {
        return false;
    };
    start.chars().all(|ch| ch == marker || ch.is_ascii_whitespace()) && start.matches(marker).count() >= 3
}

fn list_body(text: &str) -> Option<&str> {
    let numbered = text.trim_start_matches(|ch: char| ch.is_ascii_digit());
    let rest = match text.len() - numbered.len() {
        0 => text.strip_prefix(['-', '*', '+'])?,
        1..=9 => numbered.strip_prefix(['.', ')'])?,
        _ => return None,
    };
    rest.strip_prefix([' ', '\t'])
}

fn reference_tail(body: &str) -> Region {
    if body.trim().is_empty() {
        Region::Reference
    } else if body.trim().starts_with('<') && body.trim().ends_with('>') || !body.trim().contains(char::is_whitespace) {
        Region::PossibleTitle
    } else {
        Region::Text
    }
}

fn columns(text: &str) -> usize {
    text.bytes()
        .fold(0, |n, b| if b == b'\t' { n + 4 - n % 4 } else { n + 1 })
}

fn margin(base: &str, body: &str) -> usize {
    columns(&base[..base.len() - body.len()])
}

pub(super) fn line<'a>(format: Prose, context: &mut Context, text: &'a str) -> Option<&'a str> {
    let markdown = format != Prose::Plain;
    let Context {
        region,
        list_indent,
        quotes,
    } = context;
    if let Region::Fence(fence) = *region {
        let (level, body) = unquote(text, *quotes);
        let start = body.trim_start_matches([' ', '\t']);
        let spaces = margin(body, start);
        if level == *quotes && (body.trim().is_empty() || spaces >= *list_indent) {
            let tail = start.trim_start_matches(fence.marker);
            if spaces <= fence.max_indent && start.len() - tail.len() >= fence.width && tail.trim().is_empty() {
                *region = Region::Text;
            }
            return None;
        }
        *region = Region::Text;
        *list_indent = 0;
    }
    let (level, base) = if markdown { unquote(text, usize::MAX) } else { (0, text) };
    if level != *quotes {
        *list_indent = 0;
        *quotes = level;
        *region = Region::Text;
    }
    let mut start = base.trim_start_matches([' ', '\t']);
    let spaces = margin(base, start);
    if base.trim().is_empty() {
        if format == Prose::Drawer || !matches!(region, Region::Until { block: true, .. }) {
            *region = Region::Text;
        }
        return None;
    }
    if spaces < *list_indent {
        *list_indent = 0;
    }
    if *region == Region::Reference {
        *region = reference_tail(start);
        return None;
    }
    if *region == Region::PossibleTitle {
        *region = Region::Text;
        if start.starts_with(['"', '\'', '(']) {
            return None;
        }
    }
    let continued = *region == Region::Paragraph;
    if continued {
        *region = Region::Text;
    }
    if *region != Region::Text {
        return Some(start);
    }
    if format == Prose::Markdown && spaces >= *list_indent + 4 {
        return continued.then_some(start);
    }
    if markdown {
        if divider(start) {
            return None;
        }
        let mut last = None;
        while let Some(body) = list_body(start) {
            last = Some(body);
            start = body.trim_start_matches([' ', '\t']);
        }
        if let Some(body) = last {
            *list_indent = margin(base, body);
        }
        if !start.starts_with("[^")
            && let Some((label, tail)) = start.strip_prefix('[').and_then(|s| s.split_once("]:"))
            && !label.is_empty()
            && !label.contains(['[', ']'])
        {
            *region = reference_tail(tail);
            return None;
        }
    }
    if let Some(marker @ ('`' | '~')) = start.chars().next() {
        let tail = start.trim_start_matches(marker);
        let width = start.len() - tail.len();
        if width >= 3 && (marker == '~' || !tail.contains(marker)) {
            let max_indent = (*list_indent + 3).max(margin(base, start));
            *region = Region::Fence(Fence {
                marker,
                width,
                max_indent,
            });
            return None;
        }
    }
    Some(start)
}
