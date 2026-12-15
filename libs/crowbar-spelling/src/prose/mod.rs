// SPDX-License-Identifier: MIT

use std::{borrow::Cow, ops::Range};

mod block;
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
pub struct Context {
    region: Region,
    list_indent: usize,
    quotes: usize,
    quoted_list: Option<(usize, usize)>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Region {
    #[default]
    Text,
    Paragraph,
    Fence(block::Fence),
    Inline(usize),
    Until {
        marker: &'static str,
        block: bool,
    },
    Destination {
        depth: usize,
        quote: Option<char>,
    },
    ReferenceLabel,
    Reference,
    PossibleTitle,
}

impl Prose {
    /// Return byte ranges in the original text. Exclusions are ranges occupied by
    /// structured input, such as a file reference known to the composer.
    pub fn words(self, text: &str, excluded: &[Range<usize>]) -> Vec<Range<usize>> {
        let mut visible = Cow::Borrowed(text);
        for range in excluded.iter().filter(|range| !range.is_empty()) {
            let start = tokens::word_start(text, text.floor_char_boundary(range.start));
            let end = tokens::word_end(text, text.ceil_char_boundary(range.end));
            let mask: String = text.as_bytes()[start..end]
                .iter()
                .map(|&b| {
                    if matches!(b, b'\n' | b'\r') {
                        char::from(b)
                    } else {
                        '\0'
                    }
                })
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
    pub fn scan_line(self, mut context: Context, line: &str, mut word: impl FnMut(Range<usize>)) -> Context {
        let line = line.trim_end_matches(['\r', '\n']);
        let markdown = self != Self::Plain;
        let Some(content) = block::line(self, &mut context, line) else {
            return context;
        };
        let mut region = context.region;

        let mut rest = content;
        let first = content.len();
        let mut may_close_tag = true;
        while !rest.is_empty() {
            let skip = match region {
                Region::Fence(_) | Region::Paragraph | Region::Reference | Region::PossibleTitle => break,
                Region::ReferenceLabel => {
                    let Some(end) = reference_end(rest) else { break };
                    region = Region::Text;
                    end + 1
                }
                Region::Inline(width) => {
                    let Some(end) = rest.find('`') else { break };
                    let run = rest[end..].len() - rest[end..].trim_start_matches('`').len();
                    if run == width {
                        region = Region::Text;
                    }
                    end + run
                }
                Region::Until { marker, .. } => {
                    let Some(end) = rest.find(marker) else { break };
                    region = Region::Text;
                    end + marker.len()
                }
                Region::Destination { depth, quote } => {
                    let (end, next) = destination(rest, depth, quote);
                    region = next;
                    end
                }
                Region::Text if rest.starts_with('`') => {
                    let width = rest.len() - rest.trim_start_matches('`').len();
                    region = Region::Inline(width);
                    width
                }
                Region::Text if markdown && rest.starts_with("<!--") => {
                    region = Region::Until {
                        marker: "-->",
                        block: first == rest.len(),
                    };
                    4
                }
                Region::Text if markdown && rest.starts_with("](") => {
                    region = Region::Destination { depth: 1, quote: None };
                    2
                }
                Region::Text if markdown && (rest.starts_with("[^") || rest.starts_with("][")) => {
                    region = Region::ReferenceLabel;
                    2
                }
                Region::Text
                    if markdown
                        && may_close_tag
                        && rest.starts_with('<')
                        && rest[1..].starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?')) =>
                {
                    match tag_boundary(&rest[1..]) {
                        Some(end) if rest.as_bytes()[end + 1] == b'>' => {
                            let tag = &rest[1..end + 1];
                            region = element(tag, first == rest.len());
                            end + 2
                        }
                        Some(_) => 1,
                        None => {
                            may_close_tag = false;
                            1
                        }
                    }
                }
                Region::Text if self == Self::Drawer && rest.starts_with("@\"") => 1 + tokens::quoted(&rest[1..]),
                Region::Text if rest.starts_with('"') && tokens::path(&rest[1..]) => tokens::quoted(rest),
                Region::Text => tokens::next(rest, markdown, |range| {
                    let offset = line.len() - rest.len();
                    word(offset + range.start..offset + range.end);
                }),
            };
            rest = &rest[skip..];
        }
        if self == Self::Markdown && region == Region::Text && !block::heading(content) {
            region = Region::Paragraph;
        }
        Context { region, ..context }
    }
}

fn reference_end(text: &str) -> Option<usize> {
    let mut chars = text.char_indices();
    while let Some((i, ch)) = chars.next() {
        match ch {
            ']' => return Some(i),
            '\\' => {
                chars.next();
            }
            _ => {}
        }
    }
    None
}

fn tag_boundary(text: &str) -> Option<usize> {
    let mut quote = None;
    let mut value = false;
    for (i, ch) in text.char_indices() {
        if let Some(end) = quote {
            if ch == end {
                quote = None;
            }
        } else if value && matches!(ch, '\'' | '"') {
            quote = Some(ch);
            value = false;
        } else if matches!(ch, '<' | '>' | '`') {
            return Some(i);
        } else if !ch.is_ascii_whitespace() {
            value = ch == '=';
        }
    }
    None
}

fn element(tag: &str, first: bool) -> Region {
    if tag.ends_with('/') {
        return Region::Text;
    }
    let marker = match tag.split_ascii_whitespace().next() {
        Some("code") => "</code>",
        Some("pre") => "</pre>",
        Some("script") => "</script>",
        Some("style") => "</style>",
        _ => return Region::Text,
    };
    Region::Until {
        marker,
        block: first && marker != "</code>",
    }
}

fn destination(text: &str, mut depth: usize, mut quote: Option<char>) -> (usize, Region) {
    let mut escaped = false;
    let mut boundary = true;
    for (i, ch) in text.char_indices() {
        if escaped {
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if let Some(end) = quote {
            if ch == end {
                quote = None;
            }
        } else {
            match ch {
                '<' if boundary => quote = Some('>'),
                '"' | '\'' if boundary => quote = Some(ch),
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        return (i + 1, Region::Text);
                    }
                }
                _ => {}
            }
        }
        boundary = ch.is_whitespace();
    }
    (text.len(), Region::Destination { depth, quote })
}
