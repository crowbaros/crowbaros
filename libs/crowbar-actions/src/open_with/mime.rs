// SPDX-License-Identifier: MIT

use super::{UNKNOWN_TYPE, text_of};
use crate::apps::{ADDED, DesktopEntry, REMOVED, associations};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

#[derive(Debug, Default)]
pub(super) struct MimeTypes {
    aliases: BTreeMap<String, String>,
    parents: BTreeMap<String, Vec<String>>,
}

impl MimeTypes {
    pub(super) fn read(data_dirs: &[PathBuf]) -> Self {
        let mut types = Self::default();
        for dir in data_dirs.iter().rev() {
            types.add(
                &text_of(&dir.join("mime/aliases")),
                &text_of(&dir.join("mime/subclasses")),
            );
        }
        types
    }

    pub(super) fn add(&mut self, aliases: &str, subclasses: &str) {
        let pairs = |text: &str| -> Vec<(String, String)> {
            text.lines()
                .filter(|line| !line.starts_with('#'))
                .filter_map(|line| line.split_once(char::is_whitespace))
                .map(|(from, to)| (from.to_owned(), to.trim().to_owned()))
                .collect()
        };
        self.aliases.extend(pairs(aliases));
        for (mime, parent) in pairs(subclasses) {
            self.parents.entry(mime).or_default().push(parent);
        }
    }

    pub(super) fn canonical<'a>(&'a self, mime: &'a str) -> &'a str {
        self.aliases.get(mime).map_or(mime, String::as_str)
    }

    pub(super) fn parents<'a>(&'a self, mime: &'a str) -> Vec<&'a str> {
        let mime = self.canonical(mime);
        let mut parents: Vec<_> = self
            .parents
            .get(mime)
            .into_iter()
            .flatten()
            .map(|parent| self.canonical(parent))
            .collect();
        if mime.starts_with("text/") {
            parents.push("text/plain");
        }
        if !mime.starts_with("inode/") {
            parents.push(UNKNOWN_TYPE);
        }
        parents
    }

    pub(super) fn kinds<'a>(&'a self, mime: &'a str) -> Vec<&'a str> {
        let mut kinds = vec![self.canonical(mime)];
        let mut next = 0;
        while let Some(&mime) = kinds.get(next) {
            for parent in self.parents(mime) {
                if !kinds.contains(&parent) {
                    kinds.push(parent);
                }
            }
            next += 1;
        }
        kinds
    }
}

type Pairs = BTreeSet<(String, String)>;

pub(super) struct Associations {
    lists: [(Pairs, Pairs); 2],
}

impl Associations {
    pub(super) fn read(personal: &str, system: &str, mimes: &MimeTypes) -> Self {
        let pairs = |list: &str, group: &str| {
            associations(list, group)
                .map(|(mime, id)| (mimes.canonical(mime).to_owned(), id.to_owned()))
                .collect()
        };
        Self {
            lists: [personal, system].map(|list| (pairs(list, ADDED), pairs(list, REMOVED))),
        }
    }

    pub(super) fn handles(&self, app: &DesktopEntry, kinds: &[&str], mimes: &MimeTypes) -> bool {
        kinds
            .iter()
            .find_map(|kind| {
                let pair = ((*kind).to_owned(), app.id.clone());
                self.lists
                    .iter()
                    .find_map(|(added, removed)| {
                        added
                            .contains(&pair)
                            .then_some(true)
                            .or_else(|| removed.contains(&pair).then_some(false))
                    })
                    .or_else(|| {
                        app.mime_types
                            .iter()
                            .any(|mime| mimes.canonical(mime) == *kind)
                            .then_some(true)
                    })
            })
            .unwrap_or(false)
    }
}

pub(super) fn apps_on_lines<'a>(list: &'a str, mime: &'a str) -> impl Iterator<Item = &'a str> {
    list.lines()
        .filter_map(move |line| line.strip_prefix(mime)?.strip_prefix('='))
        .flat_map(|ids| ids.split(';'))
        .map(str::trim)
        .filter(|id| !id.is_empty())
}
