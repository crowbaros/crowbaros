// SPDX-License-Identifier: MIT

use super::items::{Domain, ItemKind, LauncherItem, Status};
use crowbar_protocol::launcher::{LauncherUsage, usage_token};
use icu_normalizer::DecomposingNormalizerBorrowed;
use std::{cmp::Reverse, collections::HashMap, ops::Range};

const EXACT: usize = 700;
const PREFIX: usize = 600;
const WORD: usize = 500;
const SUBSTRING: usize = 440;
const SUBSEQUENCE: usize = 400;
const TRANSPOSITION: usize = 310;
const ALIAS: usize = 300;
const ALIAS_PREFIX: usize = 200;
const SCATTERED: usize = 150;
const METADATA: usize = 100;
const CHOSEN_BEFORE: usize = ALIAS_PREFIX - SCATTERED;
const OFFERS: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Fit {
    Weak,
    Letters,
    Part,
    Word,
}

impl Fit {
    fn of(term_score: usize) -> Self {
        match term_score {
            WORD.. => Self::Word,
            SUBSTRING | ALIAS | ALIAS_PREFIX => Self::Part,
            SCATTERED | METADATA => Self::Weak,
            _ => Self::Letters,
        }
    }
}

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

pub(super) fn ranked(items: &[LauncherItem], query: &Query<'_>, usage: &LauncherUsage, now: u64) -> Vec<Hit> {
    let token = usage_token(query.text);
    let mut boosts = HashMap::new();
    for entry in usage.entries() {
        let weight = entry.weight(now);
        let boost = if entry.query.is_none() {
            (weight * 5.).min(24.)
        } else if entry.query == token {
            (weight * 80.).min(560.)
        } else {
            continue;
        };
        *boosts.entry(entry.id.as_str()).or_insert(0usize) += boost.round() as usize;
    }
    let text = query.text.to_lowercase();
    let terms: Vec<_> = text.split_whitespace().collect();
    let agent_search = query.domain == Some(Domain::Agent);
    let numbered = agent_search
        && terms.iter().any(|term| {
            term.strip_prefix('#')
                .is_some_and(|number| number.bytes().all(|b| b.is_ascii_digit()))
        });
    let normalized = (terms.len() > 1).then(|| terms.join(" "));
    let phrase = normalized.as_deref().unwrap_or(&text);
    let activity = if agent_search {
        Status::from_search(phrase)
    } else {
        None
    };
    let mut waiting = Vec::new();
    let mut active = Vec::new();
    let mut matches = Vec::new();
    let mut offers = Vec::new();
    let offered = Offered::new(phrase, &terms).filter(|_| query.domain.is_none());
    let names_an_app = query.domain.is_none() && items.iter().any(|item| item.app().is_some() && item.folded == phrase);
    let mut best = None;
    let mut ask = None;
    let mut spans = Vec::new();
    for (index, item) in items.iter().enumerate() {
        if query.domain.is_some_and(|domain| domain != item.kind.domain()) {
            continue;
        }
        if matches!(item.kind, ItemKind::Ask { .. }) {
            if !text.is_empty() && !numbered && activity.is_none() {
                ask = Some(index);
            }
            continue;
        }
        if matches!(item.kind, ItemKind::MoreApps) {
            continue;
        }
        if matches!(item.kind, ItemKind::Offer(_)) {
            if let Some((rank, spans)) = offered.as_ref().and_then(|wanted| wanted.matched(item)) {
                offers.push((rank, &item.folded, &item.id, Hit { index, spans }));
            }
            continue;
        }
        if agent_search && let ItemKind::Thread { status, .. } = item.kind {
            if (text.is_empty() || activity == Some(Status::Waiting)) && item.kind.waiting() {
                waiting.push(index);
                continue;
            }
            if activity == Some(status) || (text.is_empty() && status == Status::Working) {
                active.push(index);
                continue;
            }
        }
        spans.clear();
        if let Some((score, fit)) = score(item, &item.folded, phrase, &terms, agent_search, &mut spans) {
            let (score, fit) = match &item.kind {
                ItemKind::Command(command) if command.matches_intent(phrase) => (EXACT, Fit::Word),
                ItemKind::Setting(page) if super::settings::matches_intent(page, phrase) => (EXACT, Fit::Word),
                _ => (score, fit),
            };
            let boost = boosts.get(item.id.as_str()).copied().unwrap_or_default();
            let fit = if boost >= CHOSEN_BEFORE {
                fit.max(Fit::Part)
            } else {
                fit
            };
            best = best.max(Some(fit));
            let gives_way = names_an_app && !item.is_titled(phrase);
            let score = if score == EXACT && !gives_way {
                EXACT + boost
            } else {
                (score + boost).min(EXACT - 1)
            };
            title_ranges(item, &mut spans);
            let thread_order = matches!(item.kind, ItemKind::Thread { .. }).then_some(index);
            matches.push((
                fit,
                score,
                &item.folded,
                (thread_order, &item.id),
                Hit {
                    index,
                    spans: std::mem::take(&mut spans),
                },
            ));
        }
    }
    offers.sort_unstable_by_key(|(rank, name, id, _)| (Reverse(*rank), *name, *id));
    offers.truncate(OFFERS);
    let gives_way_to = offers.first().map_or(Fit::Weak, |(rank, ..)| rank.0);
    let is_typed = gives_way_to >= Fit::Part || best < Some(gives_way_to);
    let real = if is_typed { gives_way_to } else { Fit::Weak };
    matches.sort_unstable_by_key(|(fit, score, name, tie, _)| (*fit < real, Reverse(*score), *name, *tie));
    let is_answered = matches.first().is_some_and(|(_, score, ..)| *score >= ALIAS_PREFIX);
    let fallback = ask.filter(|_| !is_answered && gives_way_to == Fit::Weak);
    let below = matches.split_off(matches.partition_point(|(fit, ..)| *fit >= real));
    waiting
        .into_iter()
        .chain(active)
        .chain(fallback)
        .map(|index| Hit {
            index,
            spans: Vec::new(),
        })
        .chain(matches.into_iter().map(|(.., hit)| hit))
        .chain(offers.into_iter().map(|(.., hit)| hit))
        .chain(below.into_iter().map(|(.., hit)| hit))
        .collect()
}

type Rank = (Fit, usize);

struct Offered<'a> {
    phrase: &'a str,
    terms: &'a [&'a str],
}

impl<'a> Offered<'a> {
    fn new(phrase: &'a str, terms: &'a [&'a str]) -> Option<Self> {
        let wanted = match (terms, phrase.split_once(' ')) {
            (["install", terms @ ..], Some((_, phrase))) => Self { phrase, terms },
            _ => Self { phrase, terms },
        };
        wanted.phrase.chars().nth(1).map(|_| wanted)
    }

    fn matched(&self, item: &LauncherItem) -> Option<(Rank, Vec<Range<usize>>)> {
        let before = item.before_name();
        let name = &item.folded[before..];
        let mut spans = Vec::new();
        let (score, fit) = score(item, name, self.phrase, self.terms, false, &mut spans)?;
        for span in &mut spans {
            *span = span.start + before..span.end + before;
        }
        title_ranges(item, &mut spans);
        let is_a_word = |term: &&str| name.split(|c: char| !c.is_alphanumeric()).any(|word| word == *term);
        let gives_way_to = if name == self.phrase {
            Fit::Word
        } else if self.terms.iter().all(is_a_word) {
            Fit::Part
        } else if fit == Fit::Word {
            Fit::Letters
        } else {
            Fit::Weak
        };
        (score >= ALIAS_PREFIX).then_some(((gives_way_to, score), spans))
    }
}

pub(super) fn apps(items: &[LauncherItem], text: &str, usage: &LauncherUsage, now: u64) -> Vec<Hit> {
    let query = Query {
        text,
        domain: Some(Domain::App),
    };
    let mut hits = ranked(items, &query, usage, now);
    hits.retain(|hit| items[hit.index].app().is_some());
    if text.is_empty() {
        hits.sort_by_cached_key(|hit| {
            let item = &items[hit.index];
            (without_accents(&item.folded), &item.folded, &item.id)
        });
        let more = items.iter().position(|item| matches!(item.kind, ItemKind::MoreApps));
        hits.extend(more.map(|index| Hit {
            index,
            spans: Vec::new(),
        }));
    }
    hits
}

fn without_accents(name: &str) -> String {
    DecomposingNormalizerBorrowed::new_nfd()
        .normalize_iter(name.chars())
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .collect()
}

fn score(
    item: &LauncherItem,
    name: &str,
    text: &str,
    terms: &[&str],
    agent_search: bool,
    spans: &mut Vec<Range<usize>>,
) -> Option<(usize, Fit)> {
    if text.is_empty() {
        return Some((0, Fit::Weak));
    }
    let named = match item.kind {
        ItemKind::Applications => matches!(text, "apps" | "applications" | "all apps"),
        ItemKind::Themes => matches!(text, "theme" | "themes" | "palette" | "color scheme"),
        _ => false,
    };
    if named {
        if name.starts_with(text) {
            spans.push(0..text.len());
        }
        return Some((EXACT, Fit::Word));
    }
    if name.starts_with(text) {
        spans.push(0..text.len());
        return Some((if name == text { EXACT } else { PREFIX }, Fit::Word));
    }
    let mut weakest = (WORD, Fit::Word);
    for &term in terms {
        let value = term_score(item, name, term, agent_search, spans)?;
        weakest = (weakest.0.min(value), weakest.1.min(Fit::of(value)));
    }
    Some(weakest)
}

fn term_score(
    item: &LauncherItem,
    name: &str,
    term: &str,
    agent_search: bool,
    spans: &mut Vec<Range<usize>>,
) -> Option<usize> {
    let mut occurrences = name.match_indices(term).map(|(i, _)| i);
    if let Some(first) = occurrences.next() {
        let boundary = std::iter::once(first)
            .chain(occurrences)
            .find(|&i| name[..i].chars().next_back().is_none_or(|c| !c.is_alphanumeric()));
        let start = boundary.unwrap_or(first);
        spans.push(start..start + term.len());
        return Some(if boundary.is_some() { WORD } else { SUBSTRING });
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
    let matched = spans.len() - before;
    if matched > 0 {
        let gaps = name[spans[before].start..at].chars().count() - matched;
        if gaps <= 4 * matched {
            return Some(SUBSEQUENCE - gaps.min(80));
        }
    }
    if term.len() >= 5
        && term.is_ascii()
        && let Some(range) = transposed(name, term)
    {
        spans.truncate(before);
        spans.push(range);
        return Some(TRANSPOSITION);
    }
    let mut partial = false;
    for alias in item.aliases.split_whitespace() {
        if alias == term {
            spans.truncate(before);
            return Some(ALIAS);
        }
        partial |= (agent_search || term.len() > 1) && alias.starts_with(term);
    }
    if partial {
        spans.truncate(before);
        return Some(ALIAS_PREFIX);
    }
    if matched > 0 {
        return Some(SCATTERED);
    }
    item.metadata.contains(term).then_some(METADATA)
}

fn transposed(name: &str, term: &str) -> Option<Range<usize>> {
    for (start, _) in name
        .char_indices()
        .filter(|(i, _)| name[..*i].chars().next_back().is_none_or(|c| !c.is_alphanumeric()))
    {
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
    if !spans.is_empty() && !item.title.is_ascii() {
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

    fn command(id: &str, title: &str, description: &str, aliases: &str) -> LauncherItem {
        LauncherItem::new(
            id.into(),
            title.into(),
            description.into(),
            aliases,
            ItemKind::Command(crate::launcher::Command::Screenshot),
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
                ranked(&items, &Query::parse(text), &LauncherUsage::default(), 0)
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
    fn long_scattered_title_matches_leave_questions_first_and_keep_local_results_reachable() {
        let ask = || {
            LauncherItem::new(
                "ask".into(),
                "Ask Agent".into(),
                String::new(),
                "",
                ItemKind::Ask { send: true },
            )
        };
        let first_two = |title: &str, query: &str, aliases: &str| {
            let candidate = LauncherItem::new(
                "window".into(),
                title.into(),
                String::new(),
                aliases,
                ItemKind::Window {
                    address: "1".into(),
                    app: None,
                },
            );
            ranked(&[candidate, ask()], &Query::parse(query), &LauncherUsage::default(), 0)
                .into_iter()
                .map(|hit| hit.index)
                .collect::<Vec<_>>()
        };
        let window = "Windows release highlights — Memory analysis for Linux applications and output devices";
        assert_eq!(first_two(window, "why is my fan loud", ""), [1, 0]);
        assert_eq!(first_two(window, "#why is my fan loud", ""), [0]);
        assert_eq!(first_two(window, "windows memory", ""), [0]);
        for filler in ["x", "目", "📄"] {
            for count in 0..=64 {
                let gap = filler.repeat(count);
                let title = format!("w{gap}h{gap}y");
                let order = first_two(&title, "why", "");
                if count <= 6 {
                    assert_eq!(order, [0], "{title}");
                } else {
                    assert_eq!(order, [1, 0], "{title}");
                }
                assert_eq!(first_two(&title, "why", "why"), [0]);
            }
        }
    }

    #[test]
    fn alias_matches_highlight_only_the_terms_that_won_in_the_title() {
        let item = command("book", "Book · Writing several Chapters in early May", "", "why");
        for query in ["book wh", "why book"] {
            let hits = ranked(
                std::slice::from_ref(&item),
                &Query::parse(query),
                &LauncherUsage::default(),
                0,
            );
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].spans.len(), 1);
            assert_eq!(hits[0].spans[0], 0..4);
        }
    }

    #[test]
    fn a_later_word_start_outranks_an_earlier_substring() {
        let items = [
            command("embedded", "AudioStudio", "", ""),
            command("word", "MyStudio · Studio", "", ""),
        ];
        let hits = ranked(&items, &Query::parse("studio"), &LauncherUsage::default(), 0);
        assert_eq!(hits[0].index, 1);
        assert_eq!(&items[1].title[hits[0].spans[0].clone()], "Studio");
        assert_eq!(hits[0].spans[0].end, items[1].title.len());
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
            let hits = ranked(&items, &Query::parse(query), &LauncherUsage::default(), 0);
            let spans = &hits[0].spans;
            assert!(spans.windows(2).all(|pair| pair[0].end < pair[1].start));
            assert_eq!(
                spans.iter().map(|range| &title[range.clone()]).collect::<String>(),
                marked
            );
        }
    }

    #[test]
    fn every_nonempty_subsequence_has_ordered_character_aligned_highlights() {
        for title in ["Éditeur", "İstanbul", "文書📄閲覧", "Displays", "FİLES"] {
            let items = [command("one", title, "", "")];
            for mask in 1..(1usize << title.chars().count()) {
                let query: String = title
                    .chars()
                    .enumerate()
                    .filter(|(i, _)| mask & (1 << i) != 0)
                    .map(|(_, c)| c)
                    .collect();
                let hits = ranked(&items, &Query::parse(&query), &LauncherUsage::default(), 0);
                let spans = &hits[0].spans;
                assert!(spans.windows(2).all(|pair| pair[0].end < pair[1].start));
                let marked: String = spans.iter().map(|range| &title[range.clone()]).collect();
                assert_eq!(marked.to_lowercase(), query.to_lowercase());
            }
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
                    ranked(&items, &Query::parse(&input), &LauncherUsage::default(), 0).len(),
                    usize::from(domain == Domain::Command)
                );
            }
            assert_eq!(Query::parse(&format!("a{prefix}b")).domain, None);
        }
    }

    #[test]
    fn whitespace_between_words_preserves_a_whole_title_match() {
        let items = [
            command("partial", "My Studio Settings", "", ""),
            command("whole", "Studio Settings", "", ""),
            command("prefix", "Studio Settings Extra", "", ""),
        ];
        let rank = |query| ranked(&items, &Query::parse(query), &LauncherUsage::default(), 0);
        for query in ["studio   settings", "studio\tsettings", "studio\u{2002}settings"] {
            assert_eq!(rank(query), rank("studio settings"));
            assert_eq!(rank(query)[0].index, 1);
        }
    }

    #[test]
    fn repeated_partial_aliases_and_keywords_beat_a_prefix_only_for_the_learned_term() {
        let foot = super::super::tests::app_entry("foot.desktop", "Foot");
        let mut other = super::super::tests::app_entry("other.desktop", "Other");
        other.keywords = "terminal".into();
        for app in [foot, other] {
            let id = app.id.clone();
            let items = [command("one", "Terminal", "", ""), LauncherItem::desktop(app)];
            let mut history = LauncherUsage::default();
            for _ in 0..8 {
                history.record(&id, Some("term"), 100).unwrap();
            }
            for (query, expected) in [("term", 1), ("ter", 0), ("terminal", 0)] {
                let order = ranked(&items, &Query::parse(query), &history, 100);
                assert_eq!(order[0].index, expected, "{id} with {query}");
            }
        }
    }

    proptest::proptest! {
        #[test]
        fn all_highlights_are_stable_disjoint_utf8_ranges(title in ".{1,72}", query in ".{0,40}") {
            let items = [command("one", &title, "", "")];
            for input in [query.as_str(), title.as_str()] {
                let q = Query::parse(input);
                let rank = || ranked(&items,&q,&LauncherUsage::default(),0);
                let hits = rank();
                proptest::prop_assert_eq!(&hits, &rank());
                for hit in hits {
                    proptest::prop_assert!(hit.spans.windows(2).all(|p| p[0].end < p[1].start));
                    proptest::prop_assert!(hit.spans.into_iter().all(|r| !r.is_empty() && title.get(r).is_some()));
                }
            }
        }
    }

    #[test]
    fn repeated_choices_promote_only_matching_items_and_never_displace_an_exact_title() {
        let items = [
            command("one", "Terminal", "", ""),
            command("two", "Foot", "", "term terminal"),
            command("three", "Unrelated", "", ""),
        ];
        let mut usage = LauncherUsage::default();
        for _ in 0..6 {
            for id in ["two", "three"] {
                for query in ["term", "terminal"] {
                    usage.record(id, Some(query), 100).unwrap();
                }
            }
        }
        let order = |text, now| {
            ranked(&items, &Query::parse(text), &usage, now)
                .into_iter()
                .map(|hit| hit.index)
                .collect::<Vec<_>>()
        };
        assert_eq!(order("term", 100), [1, 0]);
        assert_eq!(order("> TERM", 100), [1, 0]);
        assert_eq!(order("terminal", 100), [0, 1]);
        assert_eq!(order("ter", 100), [0, 1]);
        assert_eq!(order("term", 100 + 365 * 86400), [0, 1]);
    }

    #[test]
    #[ignore = "Run in release mode to measure ranking without a CI timing threshold"]
    fn measure_ranked() {
        use std::{hint::black_box, time::Instant};
        let names = [
            "Studio Settings",
            "Chromium",
            "Editor",
            "Files",
            "Terminal",
            "Calculator",
            "Video Player",
            "Task Manager",
            "Photo Album",
            "Music",
            "LibreOffice Writer",
            "Displays",
            "Document Viewer",
            "Archive Manager",
            "Réglages",
            "Project Atlas",
        ];
        let mut usage = LauncherUsage::default();
        let items: Vec<_> = (0..512)
            .map(|i| {
                let id = format!("app-{i}.desktop");
                if i < 48 {
                    usage.record(&id, Some("term"), i).unwrap();
                }
                command(
                    &id,
                    &format!("{} {i}", names[i as usize % names.len()]),
                    "Browse, create and edit files and documents",
                    "preferences configuration",
                )
            })
            .collect();
        let queries = [
            "s",
            "stset",
            "term",
            "dsply",
            "album",
            "réglages",
            "edit files",
            "dispalys",
            "absent",
            "preferences",
        ];
        let mut samples = Vec::new();
        for _ in 0..100 {
            for text in queries {
                let start = Instant::now();
                black_box(ranked(black_box(&items), &Query::parse(black_box(text)), &usage, 48));
                samples.push(start.elapsed());
            }
        }
        samples.sort();
        println!(
            "{} items, {} searches, median {:?}, p95 {:?}",
            items.len(),
            samples.len(),
            samples[samples.len() / 2],
            samples[samples.len() * 95 / 100]
        );
    }
}
