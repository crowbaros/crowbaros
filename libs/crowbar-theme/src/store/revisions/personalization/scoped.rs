// SPDX-License-Identifier: MIT

use super::{LIMIT, LockSource, valid};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};

pub(super) const LOCKED: &str = "locked";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub(super) struct Scoped<T>(BTreeMap<String, T>);

impl<T: Copy + Eq + Default> Scoped<T> {
    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn in_bounds(&self) -> bool {
        self.0.len() <= LIMIT + usize::from(self.0.contains_key(LOCKED))
    }

    pub(super) fn valid(&self) -> bool {
        self.in_bounds()
            && self
                .0
                .iter()
                .all(|(key, pair)| (key == LOCKED || valid(key)) && *pair != T::default())
    }

    pub(super) fn get(&self, scope: &str) -> T {
        self.0.get(scope).copied().unwrap_or_default()
    }

    pub(super) fn set(&mut self, scope: String, value: T) {
        if value == T::default() {
            self.0.remove(&scope);
        } else {
            self.0.insert(scope, value);
        }
    }

    pub(super) fn changes<F: PartialEq>(&self, to: &Self, field: impl Fn(T) -> Option<F>) -> Edits<F> {
        Edits(
            self.0
                .keys()
                .chain(to.0.keys())
                .filter_map(|scope| {
                    let after = field(to.get(scope));
                    (field(self.get(scope)) != after).then(|| (scope.clone(), after))
                })
                .collect(),
        )
    }

    pub(super) fn apply<F: Copy>(&mut self, edits: &Edits<F>, set: impl Fn(&mut T, Option<F>)) {
        for (scope, &value) in &edits.0 {
            let mut pair = self.get(scope);
            set(&mut pair, value);
            self.set(scope.clone(), pair);
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub(super) struct Edits<F>(BTreeMap<String, Option<F>>);

impl<F: Copy> Edits<F> {
    pub(super) fn valid(&self) -> bool {
        self.0.len() <= LIMIT * 2 + 1 && self.0.keys().all(|key| key == LOCKED || valid(key))
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn capture(
        &mut self,
        scope: &str,
        edited: bool,
        value: Option<F>,
        lock: Option<bool>,
        locked: Option<F>,
    ) {
        if edited {
            self.0.insert(scope.to_owned(), value);
        }
        if lock.is_some() {
            self.0.insert(LOCKED.to_owned(), locked);
        }
    }

    pub(super) fn check_source(&mut self, source: &LockSource, value: impl Fn(&str) -> Option<F>) {
        if let Some(scope) = source.scope() {
            self.0.insert(scope.to_owned(), value(scope));
        }
    }

    pub(super) fn extend(&mut self, changes: Self) {
        self.0.extend(changes.0);
    }

    pub(super) fn retain_shared(&mut self, other: &Self) {
        self.0.retain(|key, _| other.0.contains_key(key));
    }

    pub(super) fn exclude_overlaps(&mut self, other: &Self) -> bool {
        let before = self.0.len();
        self.0.retain(|key, _| !other.0.contains_key(key));
        self.0.len() != before
    }

    pub(super) fn conflicts(&self, other: &Self, role: &str, selected: &str, labels: &mut Vec<String>)
    where
        F: fmt::Display,
    {
        for (scope, &value) in &self.0 {
            let Some(&saved) = other.0.get(scope) else { continue };
            let locked = scope == LOCKED;
            let subject = if locked {
                format!("{role} lock")
            } else {
                format!("{role} for {}", scope.replace(':', " "))
            };
            let message = format!(
                "{subject} · Saved {} · Draft {}",
                label(saved, locked),
                label(value, locked)
            );
            if scope == selected || locked {
                labels.insert(0, message);
            } else {
                labels.push(message);
            }
        }
    }
}

pub(super) fn label<T: fmt::Display>(value: Option<T>, locked: bool) -> String {
    let empty = if locked { "unlocked" } else { "inherited" };
    value.map_or_else(|| empty.to_owned(), |value| value.to_string())
}

/// Fields unchanged by this operation are absent from both pairs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "scope", rename_all = "lowercase")]
pub enum PairChange<T> {
    Lock {
        before: T,
        after: T,
    },
    Theme {
        theme_id: String,
        personal_theme: bool,
        before: T,
        after: T,
    },
}

pub(super) fn describe<T: Copy + Default + Eq, A: Copy, B: Copy>(
    from: &Scoped<T>,
    first: &Edits<A>,
    second: &Edits<B>,
    split: impl Fn(T) -> (Option<A>, Option<B>),
    pair: impl Fn(Option<A>, Option<B>) -> T,
) -> Vec<PairChange<T>> {
    let scopes = first.0.keys().chain(second.0.keys()).collect::<BTreeSet<_>>();
    scopes
        .into_iter()
        .filter_map(|scope| {
            let (a, b) = split(from.get(scope));
            let left = first.0.get(scope);
            let right = second.0.get(scope);
            let before = pair(left.and(a), right.and(b));
            let after = pair(left.copied().flatten(), right.copied().flatten());
            if scope == LOCKED {
                return Some(PairChange::Lock { before, after });
            }
            let (origin, id) = scope.split_once(':')?;
            Some(PairChange::Theme {
                theme_id: id.to_owned(),
                personal_theme: origin == "personal",
                before,
                after,
            })
        })
        .collect()
}
