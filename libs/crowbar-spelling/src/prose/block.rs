// SPDX-License-Identifier: MIT

use super::{Prose, Region};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Fence {
    marker: char,
    width: usize,
    indent: usize,
    quotes: usize,
}

fn unquote(mut line: &str) -> (usize, &str) {
    let mut quotes = 0;
    while let Some(rest) = line.trim_start_matches(' ').strip_prefix('>') {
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

pub(super) fn line(format: Prose, region: &mut Region, text: &str) -> bool {
    let markdown = format != Prose::Plain;
    let (quotes, base) = if markdown { unquote(text) } else { (0, text) };
    let mut start = base.trim_start_matches(' ');
    let spaces = base.len() - start.len();
    if let Region::Fence(fence) = *region {
        if quotes >= fence.quotes && (text.trim().is_empty() || spaces >= fence.indent) {
            let tail = start.trim_start_matches(fence.marker);
            if quotes == fence.quotes
                && spaces <= fence.indent + 3
                && start.len() - tail.len() >= fence.width
                && tail.trim().is_empty()
            {
                *region = Region::Text;
            }
            return true;
        }
        *region = Region::Text;
    }
    if text.trim().is_empty() {
        if format == Prose::Drawer || !matches!(region, Region::Until(_)) {
            *region = Region::Text;
        }
        return true;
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
    if format == Prose::Markdown && !continued && (spaces >= 4 || start.starts_with('\t')) {
        return true;
    }
    let mut indent = 0;
    if markdown {
        while let Some(body) = list_body(start) {
            indent = base.len() - body.len();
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
            *region = Region::Fence(Fence {
                marker,
                width,
                indent,
                quotes,
            });
            return true;
        }
    }
    false
}
