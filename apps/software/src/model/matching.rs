// SPDX-License-Identifier: MIT

/// A name and its line in lowercase, so that a search need not lower them
/// again for each letter typed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Lowered {
    pub(super) name: String,
    line: String,
}

impl Lowered {
    pub(super) fn of(name: &str, line: &str) -> Self {
        Self {
            name: name.to_lowercase(),
            line: line.to_lowercase(),
        }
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
        if there.name == self.whole {
            return Some(Rank::WholeName);
        }
        if there.name.starts_with(&self.whole) {
            return Some(Rank::NameStart);
        }
        let ranks = self.parts.iter().map(|part| part_rank(part, there, words));
        let worst = ranks.collect::<Option<Vec<_>>>()?.into_iter().max()?;
        Some(worst.max(Rank::WordStart))
    }
}

fn part_rank(part: &str, there: &Lowered, words: &[String]) -> Option<Rank> {
    let name = there.name.as_str();
    if name.starts_with(part) {
        return Some(Rank::NameStart);
    }
    let before_it = |at: usize| name[..at].chars().next_back();
    let mut places = name.match_indices(part).map(|(at, _)| before_it(at)).peekable();
    if places.peek().is_some() {
        let starts_a_word = places.any(|before| before.is_some_and(|c| !c.is_alphanumeric()));
        return Some(if starts_a_word { Rank::WordStart } else { Rank::InName });
    }
    if words.iter().any(|word| word.starts_with(part)) {
        return Some(Rank::SearchWord);
    }
    there.line.contains(part).then_some(Rank::InLine)
}
