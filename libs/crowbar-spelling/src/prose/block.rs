// SPDX-License-Identifier: MIT

use super::{Context, Prose, Region};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Fence {
    marker: char,
    width: usize,
    quotes: usize,
    max_indent: usize,
}

fn unquote(mut line: &str, limit: usize) -> (usize, &str) {
    let mut quotes = 0;
    while quotes < limit
        && let Some(rest) = line.trim_start_matches(' ').strip_prefix('>')
    {
        line = rest.strip_prefix(' ').unwrap_or(rest);
        quotes += 1;
    }
    (quotes, line)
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

pub(super) fn line(format: Prose, context: &mut Context, text: &str) -> bool {
    let markdown = format != Prose::Plain;
    let Context { region, list_indent } = context;
    if let Region::Fence(fence) = *region {
        let (quotes, body) = unquote(text, fence.quotes);
        let start = body.trim_start_matches(' ');
        let spaces = body.len() - start.len();
        if quotes == fence.quotes && (body.trim().is_empty() || spaces >= *list_indent) {
            let tail = start.trim_start_matches(fence.marker);
            if spaces <= fence.max_indent && start.len() - tail.len() >= fence.width && tail.trim().is_empty() {
                *region = Region::Text;
            }
            return true;
        }
        *region = Region::Text;
        *list_indent = 0;
    }
    let (quotes, base) = if markdown { unquote(text, usize::MAX) } else { (0, text) };
    let mut start = base.trim_start_matches(' ');
    let spaces = base.len() - start.len();
    if base.trim().is_empty() {
        if format == Prose::Drawer || !matches!(region, Region::Until { block: true, .. }) {
            *region = Region::Text;
        }
        return true;
    }
    if spaces < *list_indent {
        *list_indent = 0;
    }
    if *region == Region::Reference {
        *region = reference_tail(start);
        return true;
    }
    if *region == Region::PossibleTitle {
        *region = Region::Text;
        if start.starts_with(['"', '\'', '(']) {
            return true;
        }
    }
    let continued = *region == Region::Paragraph;
    if continued {
        *region = Region::Text;
    }
    if *region != Region::Text {
        return false;
    }
    if format == Prose::Markdown && (spaces >= *list_indent + 4 || start.starts_with('\t')) {
        return !continued;
    }
    if markdown {
        while let Some(body) = list_body(start) {
            *list_indent = base.len() - body.len();
            start = body.trim_start_matches(' ');
        }
        if !start.starts_with("[^")
            && let Some((label, tail)) = start.strip_prefix('[').and_then(|s| s.split_once("]:"))
            && !label.is_empty()
            && !label.contains(['[', ']'])
        {
            *region = reference_tail(tail);
            return true;
        }
    }
    if let Some(marker @ ('`' | '~')) = start.chars().next() {
        let tail = start.trim_start_matches(marker);
        let width = start.len() - tail.len();
        if width >= 3 && (marker == '~' || !tail.contains(marker)) {
            let max_indent = (*list_indent + 3).max(base.len() - start.len());
            *region = Region::Fence(Fence {
                marker,
                width,
                quotes,
                max_indent,
            });
            return true;
        }
    }
    false
}
