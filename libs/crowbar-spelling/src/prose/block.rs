// SPDX-License-Identifier: MIT

use super::{Context, Prose, Region};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Fence {
    marker: char,
    width: usize,
    max_indent: usize,
}

fn unquote(mut line: &str, limit: usize, quoted_list: Option<(usize, usize)>) -> (usize, &str) {
    let mut depth = 0;
    while depth < limit {
        let start = line.trim_start_matches([' ', '\t']);
        let Some(rest) = start.strip_prefix('>') else { break };
        let indent = quoted_list
            .filter(|(level, _)| *level == depth)
            .map_or(0, |(_, width)| width);
        if !(indent..=indent + 3).contains(&margin(line, start)) {
            break;
        }
        line = rest.strip_prefix(' ').unwrap_or(rest);
        depth += 1;
    }
    (depth, line)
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

fn title(text: &str) -> bool {
    let text = text.trim();
    text.len() > 1
        && matches!(
            (text.chars().next(), text.chars().next_back()),
            (Some('"'), Some('"')) | (Some('\''), Some('\'')) | (Some('('), Some(')'))
        )
}

fn reference_tail(body: &str) -> Option<Region> {
    let body = body.trim();
    if body.is_empty() {
        return Some(Region::Reference);
    }
    let tail = if let Some(angle) = body.strip_prefix('<') {
        angle.split_once('>')?.1
    } else {
        body.split_once(char::is_whitespace).map_or("", |(_, rest)| rest)
    };
    if tail.is_empty() {
        Some(Region::PossibleTitle)
    } else {
        title(tail).then_some(Region::Text)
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
        quoted_list,
    } = context;
    if let Region::Fence(fence) = *region {
        let (level, body) = unquote(text, *quotes, *quoted_list);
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
    let limit = match region {
        Region::Until { .. } | Region::Inline(_) | Region::Destination { .. } | Region::ReferenceLabel => *quotes,
        _ => usize::MAX,
    };
    let (level, mut base) = if markdown {
        unquote(text, limit, *quoted_list)
    } else {
        (0, text)
    };
    if level != *quotes {
        if quoted_list.is_some_and(|(depth, _)| level <= depth) {
            *context = Context::default();
            return line(format, context, text);
        }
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
    if *region == Region::ReferenceLabel && heading(start) {
        *region = Region::Text;
    }
    if *region == Region::Reference {
        if let Some(next) = reference_tail(start) {
            *region = next;
            return None;
        }
        *region = Region::Text;
    }
    if *region == Region::PossibleTitle {
        *region = Region::Text;
        if title(start) {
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
            let (nested, inner) = unquote(body, usize::MAX, None);
            if nested == 0 {
                last = Some(body);
            } else {
                *quoted_list = Some((*quotes, margin(base, body)));
                *quotes += nested;
                *list_indent = 0;
                base = inner;
                last = None;
            }
            start = inner.trim_start_matches([' ', '\t']);
        }
        if let Some(body) = last {
            *list_indent = margin(base, body);
        }
        if !start.starts_with("[^")
            && let Some((label, tail)) = start.strip_prefix('[').and_then(|s| s.split_once("]:"))
            && !label.is_empty()
            && !label.contains(['[', ']'])
            && let Some(next) = reference_tail(tail)
        {
            *region = next;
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
