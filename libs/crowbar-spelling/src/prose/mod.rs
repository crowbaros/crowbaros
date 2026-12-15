// SPDX-License-Identifier: MIT

use std::{borrow::Cow, ops::Range};

mod lines;
mod tokens;

pub use lines::Lines;

#[cfg(test)]
mod incremental_tests;

#[cfg(test)]
mod tests;

/// Choose a format only after the control has established that its text is editable prose.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Prose {
    Plain,
    Drawer,
    Markdown,
}

/// State entering a physical line. Matching states at an unchanged suffix end a rescan.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Context(Region);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Region {
    #[default]
    Text,
    Fence {
        marker: char,
        width: usize,
    },
    Inline(usize),
    Comment,
    Destination(usize),
}

impl Prose {
    /// Return byte ranges in the original text. Exclusions are ranges occupied by
    /// structured input, such as a file reference known to the composer.
    pub fn words(self, text: &str, excluded: &[Range<usize>]) -> Vec<Range<usize>> {
        let mut visible = Cow::Borrowed(text);
        for range in excluded.iter().filter(|range| !range.is_empty()) {
            let start = text.floor_char_boundary(range.start);
            let end = text.ceil_char_boundary(range.end);
            let mask: String = text.as_bytes()[start..end]
                .iter()
                .map(|b| if *b == b'\n' { '\n' } else { '#' })
                .collect();
            visible.to_mut().replace_range(start..end, &mask);
        }
        let mut context = Context::default();
        let mut words = Vec::new();
        let mut offset = 0;
        for line in visible.split_inclusive('\n') {
            context = self.scan_line(context, line, |range| {
                words.push(offset + range.start..offset + range.end);
            });
            offset += line.len();
        }
        words
    }

    /// Visit ranges relative to one line and return the next line's context.
    /// A trailing LF or CRLF is optional.
    pub fn scan_line(self, context: Context, line: &str, mut word: impl FnMut(Range<usize>)) -> Context {
        let line = line.trim_end_matches(['\r', '\n']);
        let markdown = self != Self::Plain;
        let mut region = context.0;
        let mut start = line.trim_start_matches(' ');
        if markdown {
            while let Some(quoted) = start.strip_prefix('>') {
                start = quoted.trim_start_matches(' ');
            }
        }
        if let Region::Fence { marker, width } = region {
            let tail = start.trim_start_matches(marker);
            if start.len() - tail.len() >= width && tail.trim().is_empty() {
                return Context::default();
            }
            return context;
        }
        if line.trim().is_empty() && !matches!(region, Region::Comment) {
            return Context::default();
        }
        if region == Region::Text {
            if self == Self::Markdown && (line.starts_with("    ") || line.starts_with('\t')) {
                return context;
            }
            if let Some(marker @ ('`' | '~')) = start.chars().next() {
                let tail = start.trim_start_matches(marker);
                let width = start.len() - tail.len();
                if width >= 3 && (marker == '~' || !tail.contains(marker)) {
                    return Context(Region::Fence { marker, width });
                }
            }
            if markdown && start.strip_prefix('[').is_some_and(|s| s.contains("]:")) {
                return context;
            }
        }

        let mut rest = line;
        let mut may_close_tag = true;
        while !rest.is_empty() {
            let skip = match region {
                Region::Fence { .. } => break,
                Region::Inline(width) => {
                    let Some(end) = rest.find('`') else { break };
                    let run = rest[end..].len() - rest[end..].trim_start_matches('`').len();
                    if run == width {
                        region = Region::Text;
                    }
                    end + run
                }
                Region::Comment => {
                    let Some(end) = rest.find("-->") else { break };
                    region = Region::Text;
                    end + 3
                }
                Region::Destination(depth) => {
                    let (end, depth) = destination(rest, depth);
                    region = if depth == 0 {
                        Region::Text
                    } else {
                        Region::Destination(depth)
                    };
                    end
                }
                Region::Text if rest.starts_with('`') => {
                    let width = rest.len() - rest.trim_start_matches('`').len();
                    region = Region::Inline(width);
                    width
                }
                Region::Text if markdown && rest.starts_with("<!--") => {
                    region = Region::Comment;
                    4
                }
                Region::Text if markdown && rest.starts_with("](") => {
                    region = Region::Destination(1);
                    2
                }
                Region::Text if markdown && rest.starts_with("][") => {
                    rest[2..].find(']').map_or(rest.len(), |end| end + 3)
                }
                Region::Text if markdown && may_close_tag && rest.starts_with('<') => {
                    if let Some(end) = rest.find('>') {
                        end + 1
                    } else {
                        may_close_tag = false;
                        1
                    }
                }
                Region::Text if self == Self::Drawer && rest.starts_with("@\"") => tokens::file_reference(rest),
                Region::Text => tokens::next(rest, markdown, |range| {
                    let offset = line.len() - rest.len();
                    word(offset + range.start..offset + range.end);
                }),
            };
            rest = &rest[skip..];
        }
        Context(region)
    }
}

fn destination(text: &str, mut depth: usize) -> (usize, usize) {
    let mut escaped = false;
    for (i, ch) in text.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return (i + 1, 0);
                }
            }
            _ => {}
        }
    }
    (text.len(), depth)
}
