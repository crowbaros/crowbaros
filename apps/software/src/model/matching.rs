// SPDX-License-Identifier: MIT

use std::cmp::Reverse;

/// A name and its line in lowercase, so that a search need not lower them
/// again for each letter typed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Lowered {
    pub(super) name: String,
    package: Option<String>,
    line: String,
    other_apps: Vec<String>,
}

impl Lowered {
    pub(super) fn of(name: &str, line: &str) -> Self {
        Self {
            name: name.to_lowercase(),
            line: line.to_lowercase(),
            ..Self::default()
        }
    }

    pub(super) fn of_a_package(package: &str, line: &str, app: Option<&str>, other_apps: &[String]) -> Self {
        Self {
            package: app.map(|_| package.to_lowercase()),
            other_apps: other_apps.iter().map(|name| name.to_lowercase()).collect(),
            ..Self::of(app.unwrap_or(package), line)
        }
    }

    fn has_name(&self, is_it: impl Fn(&str) -> bool) -> bool {
        is_it(&self.name) || self.package.as_deref().is_some_and(is_it)
    }
}

/// How well a name matches, the best first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Rank {
    WholeName,
    NameStart,
    WordStart,
    InName,
    SearchWord,
    InLine,
}

pub(super) struct Query {
    whole: String,
    parts: Vec<String>,
}

impl Query {
    pub(super) fn new(typed: &str) -> Self {
        let parts: Vec<String> = typed.split_whitespace().map(str::to_lowercase).collect();
        Self {
            whole: parts.join(" "),
            parts,
        }
    }

    /// Every word typed has to match, and the worst of them counts, below a
    /// name that begins with all of them in order. Nothing typed matches
    /// nothing.
    pub(super) fn rank(&self, there: &Lowered, words: &[String]) -> Option<Rank> {
        if self.parts.is_empty() {
            return None;
        }
        if there.has_name(|name| name == self.whole) || there.other_apps.contains(&self.whole) {
            return Some(Rank::WholeName);
        }
        if there.has_name(|name| name.starts_with(&self.whole)) {
            return Some(Rank::NameStart);
        }
        let ranks = self.parts.iter().map(|part| part_rank(part, there, words));
        let worst = ranks.collect::<Option<Vec<_>>>()?.into_iter().max()?;
        Some(worst.max(Rank::WordStart))
    }

    /// The other apps in a package, those that were typed first.
    pub(super) fn others_first<'a>(&self, names: &'a [String], there: &Lowered) -> Vec<&'a str> {
        let mut names: Vec<_> = names.iter().zip(&there.other_apps).collect();
        names.sort_by_key(|(_, name)| {
            let typed = self.parts.iter().filter(|part| name.contains(part.as_str()));
            (
                **name != self.whole,
                !name.contains(&self.whole),
                Reverse(typed.count()),
            )
        });
        names.into_iter().map(|(name, _)| name.as_str()).collect()
    }

    pub(super) fn is_the_package(&self, there: &Lowered) -> bool {
        *there.package.as_ref().unwrap_or(&there.name) == self.whole
    }
}

fn part_rank(part: &str, there: &Lowered, words: &[String]) -> Option<Rank> {
    let of_the_name = place(part, &there.name);
    let of_the_package = there.package.as_deref().and_then(|package| place(part, package));
    if let Some(rank) = of_the_name.into_iter().chain(of_the_package).min() {
        return Some(rank);
    }
    let starts_in = |word: &String| place(part, word).is_some_and(|at| at <= Rank::WordStart);
    if words.iter().any(starts_in) || there.other_apps.iter().any(|name| name.contains(part)) {
        return Some(Rank::SearchWord);
    }
    there.line.contains(part).then_some(Rank::InLine)
}

fn place(part: &str, name: &str) -> Option<Rank> {
    if name.starts_with(part) {
        return Some(Rank::NameStart);
    }
    let before_it = |at: usize| name[..at].chars().next_back();
    let mut places = name.match_indices(part).map(|(at, _)| before_it(at)).peekable();
    places.peek()?;
    let starts_a_word = places.any(|before| before.is_some_and(|c| !c.is_alphanumeric()));
    Some(if starts_a_word { Rank::WordStart } else { Rank::InName })
}
