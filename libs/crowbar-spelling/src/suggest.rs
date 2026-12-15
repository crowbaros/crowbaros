// SPDX-License-Identifier: MIT

use std::cmp::Reverse;

use super::{Form, Source};

fn distance<T: Eq>(mut a: &[T], mut b: &[T], budget: usize) -> Option<usize> {
    if a.len().abs_diff(b.len()) > budget {
        return None;
    }
    if budget == 0 {
        return (a == b).then_some(0);
    }
    while !a.is_empty() && !b.is_empty() && a[0] == b[0] {
        a = &a[1..];
        b = &b[1..];
    }
    if a.is_empty() || b.is_empty() {
        return Some(a.len() + b.len());
    }
    let mut best = distance(&a[1..], &b[1..], budget - 1);
    if a.get(1) == b.first() && b.get(1) == a.first() {
        best = best.into_iter().chain(distance(&a[2..], &b[2..], budget - 1)).min();
    }
    if a.len() >= b.len() {
        best = best.into_iter().chain(distance(&a[1..], b, budget - 1)).min();
    }
    if a.len() <= b.len() {
        best = best.into_iter().chain(distance(a, &b[1..], budget - 1)).min();
    }
    best.map(|n| n + 1)
}

fn rank_edit<T: Eq>(a: &[T], b: &[T]) -> Option<(usize, u8, usize)> {
    let edits = distance(a, b, if a.len() < 5 { 1 } else { 2 })?;
    let offset = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let swap = a.len() == b.len() && offset + 1 < a.len() && a[offset] == b[offset + 1] && a[offset + 1] == b[offset];
    let longer = if a.len() > b.len() { a } else { b };
    let doubled = a.len() != b.len() && offset > 0 && longer[offset - 1] == longer[offset];
    let kind = if swap {
        0
    } else if doubled {
        1
    } else {
        2
    };
    Some((edits, kind, offset))
}

fn replacement(typed: &str, candidate: &str, preferred: bool) -> String {
    if preferred {
        return candidate.to_owned();
    }
    let result = if typed.contains('’') {
        candidate.replace('\'', "’")
    } else {
        candidate.to_owned()
    };
    if typed.starts_with(char::is_uppercase) {
        if !typed.contains(char::is_lowercase) {
            return result.to_uppercase();
        }
        let mut letters = result.chars();
        if let Some(initial) = letters.next() {
            return initial.to_uppercase().chain(letters).collect();
        }
    }
    result
}

pub(super) fn rank<'a>(typed: &str, word: &str, forms: impl Iterator<Item = (&'a Box<str>, &'a Form)>) -> Vec<String> {
    let letters = word.chars().collect::<Vec<_>>();
    let ascii = word.is_ascii();
    let mut choices = Vec::new();
    let mut candidate = Vec::new();
    for (key, form) in forms {
        if form.source == Source::Hidden {
            continue;
        }
        let score = if ascii && key.is_ascii() {
            rank_edit(word.as_bytes(), key.as_bytes())
        } else {
            candidate.clear();
            candidate.extend(key.chars());
            rank_edit(&letters, &candidate)
        };
        if let Some((edits, kind, offset)) = score {
            let preferred = form.preferred.as_deref().unwrap_or(key);
            choices.push((
                edits,
                kind,
                form.source,
                Reverse(offset),
                form.preferred.is_some(),
                preferred,
            ));
        }
    }
    choices.sort_unstable();
    choices
        .into_iter()
        .take(5)
        .map(|(.., preferred, candidate)| replacement(typed, candidate, preferred))
        .collect()
}
