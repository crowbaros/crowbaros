// SPDX-License-Identifier: MIT

use super::items::{Domain, LauncherItem};
use std::ops::Range;

#[derive(Debug, PartialEq)]
pub(super) struct Query<'a> {
    pub(super) domain: Option<Domain>,
    pub(super) text: &'a str,
}

impl<'a> Query<'a> {
    pub(super) fn parse(input: &'a str) -> Self {
        let input = input.trim();
        let domain = match input.as_bytes().first() {
            Some(b'>') => Some(Domain::Command),
            Some(b':') => Some(Domain::Setting),
            Some(b'@') => Some(Domain::Agent),
            Some(b'#') => Some(Domain::Window),
            _ => None,
        };
        Self {
            domain,
            text: if domain.is_some() {
                input[1..].trim_start()
            } else {
                input
            },
        }
    }
}

#[derive(Debug, PartialEq)]
pub(super) struct Hit {
    pub(super) index: usize,
    pub(super) spans: Vec<Range<usize>>,
}

pub(super) fn ranked(items: &[LauncherItem], query: &Query<'_>) -> Vec<Hit> {
    let text = query.text.to_lowercase();
    let terms: Vec<_> = text.split_whitespace().collect();
    let mut matches = Vec::new();
    let mut spans = Vec::new();
    for (index, item) in items.iter().enumerate() {
        if query.domain.is_some_and(|domain| domain != item.kind.domain()) {
            continue;
        }
        spans.clear();
        if let Some(score) = score(item, &text, &terms, &mut spans) {
            title_ranges(item, &mut spans);
            matches.push((
                score,
                &item.folded,
                &item.id,
                Hit {
                    index,
                    spans: std::mem::take(&mut spans),
                },
            ));
        }
    }
    matches.sort_unstable_by_key(|(score, name, id, _)| (std::cmp::Reverse(*score), *name, *id));
    matches.into_iter().map(|(_, _, _, hit)| hit).collect()
}

fn score(item: &LauncherItem, text: &str, terms: &[&str], spans: &mut Vec<Range<usize>>) -> Option<usize> {
    if text.is_empty() {
        return Some(0);
    }
    if item.folded.starts_with(text) {
        spans.push(0..text.len());
        return Some(if item.folded == text { 700 } else { 600 });
    }
    let mut weakest = 500;
    for &term in terms {
        let value = term_score(item, term, spans)?;
        weakest = weakest.min(value);
    }
    Some(weakest)
}

fn term_score(item: &LauncherItem, term: &str, spans: &mut Vec<Range<usize>>) -> Option<usize> {
    let name = &item.folded;
    if let Some(start) = name.find(term) {
        spans.push(start..start + term.len());
        let boundary = name[..start].chars().next_back().is_none_or(|c| !c.is_alphanumeric());
        return Some(if boundary { 500 } else { 440 });
    }
    let before = spans.len();
    let mut at = 0;
    for c in term.chars() {
        let Some(skip) = name[at..].find(c) else {
            spans.truncate(before);
            break;
        };
        at += skip;
        spans.push(at..at + c.len_utf8());
        at += c.len_utf8();
    }
    if spans.len() > before {
        let gaps = at - spans[before].start - term.len();
        return Some(400 - gaps.min(80));
    }
    if term.len() >= 5
        && term.is_ascii()
        && let Some(range) = transposed(name, term)
    {
        spans.push(range);
        return Some(310);
    }
    if item.aliases.contains(term) {
        return Some(if item.aliases.split_whitespace().any(|alias| alias == term) {
            300
        } else {
            200
        });
    }
    item.metadata.contains(term).then_some(100)
}

fn transposed(name: &str, term: &str) -> Option<Range<usize>> {
    for (start, _) in name.match_indices(term.chars().next()?) {
        let Some(word) = name.get(start..start + term.len()) else {
            continue;
        };
        let a = word.as_bytes();
        let b = term.as_bytes();
        if let Some(i) = a.iter().zip(b).position(|(a, b)| a != b)
            && i + 1 < a.len()
            && a[i] == b[i + 1]
            && a[i + 1] == b[i]
            && a[i + 2..] == b[i + 2..]
        {
            return Some(start..start + term.len());
        }
    }
    None
}

fn title_ranges(item: &LauncherItem, spans: &mut Vec<Range<usize>>) {
    spans.sort_unstable_by_key(|span| span.start);
    if !item.title.is_ascii() {
        let mut offsets = Vec::with_capacity(item.folded.len());
        for (start, c) in item.title.char_indices() {
            let len = c.to_lowercase().map(char::len_utf8).sum::<usize>();
            offsets.extend(std::iter::repeat_n(start..start + c.len_utf8(), len));
        }
        for span in spans.iter_mut() {
            *span = offsets[span.start].start..offsets[span.end - 1].end;
        }
    }
    spans.dedup_by(|next, prev| {
        if next.start <= prev.end {
            prev.end = prev.end.max(next.end);
            true
        } else {
            false
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::items::ItemKind;

    fn command(id: &str, title: &str, description: &str, aliases: &str) -> LauncherItem {
        LauncherItem::new(
            id.into(),
            title.into(),
            description.into(),
            aliases,
            ItemKind::Screenshot,
        )
    }

    #[test]
    fn title_quality_then_aliases_then_metadata_then_stable_id() {
        let mut items = [
            command("z", "Other", "studio settings", ""),
            command("a", "Other", "studio settings", ""),
            command("alias", "Preferences", "", "studio"),
            command("gaps", "Star audio", "", ""),
            command("word", "Recording Studio", "", ""),
            command("prefix", "Studio Settings", "", ""),
            command("exact", "Studio", "", ""),
        ];
        for _ in 0..items.len() {
            let order = |text| {
                ranked(&items, &Query::parse(text))
                    .into_iter()
                    .map(|hit| items[hit.index].id.as_str())
                    .collect::<Vec<_>>()
            };
            assert_eq!(order("studio"), ["exact", "prefix", "word", "gaps", "alias", "a", "z"]);
            assert_eq!(order("studio settings"), ["prefix", "a", "z"]);
            assert_eq!(order("settings Studio"), ["prefix", "a", "z"]);
            assert!(order("studio missing").is_empty());
            items.rotate_left(1);
        }
    }

    #[test]
    fn spans_cover_the_original_characters_once_in_title_order() {
        for (title, query, marked) in [
            ("Displays", "dsply", "Dsply"),
            ("Displays", "dispalys", "Displays"),
            ("Studio Settings", "stset", "StSet"),
            ("Réglages Studio", "réglages", "Réglages"),
            ("İstanbul", "stan İ st", "İstan"),
            ("📁 仕事場", "場 仕", "仕場"),
        ] {
            let items = [command("one", title, "", "")];
            let hits = ranked(&items, &Query::parse(query));
            let spans = &hits[0].spans;
            assert!(spans.windows(2).all(|pair| pair[0].end < pair[1].start));
            assert_eq!(
                spans.iter().map(|range| &title[range.clone()]).collect::<String>(),
                marked
            );
        }
    }

    #[test]
    fn only_an_initial_prefix_selects_a_domain() {
        for (prefix, domain) in [
            ('>', Domain::Command),
            (':', Domain::Setting),
            ('@', Domain::Agent),
            ('#', Domain::Window),
        ] {
            for suffix in ["", "name", "  name "] {
                let input = format!("  {prefix}{suffix}");
                assert_eq!(
                    Query::parse(&input),
                    Query {
                        domain: Some(domain),
                        text: suffix.trim()
                    }
                );
                let items = [command("one", "name", "", "")];
                assert_eq!(
                    ranked(&items, &Query::parse(&input)).len(),
                    usize::from(domain == Domain::Command)
                );
            }
            assert_eq!(Query::parse(&format!("a{prefix}b")).domain, None);
        }
    }
}
