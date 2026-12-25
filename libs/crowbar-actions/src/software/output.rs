// SPDX-License-Identifier: MIT
//! How far an update of Void's packages is, read from what `xbps-install`
//! prints as it runs without a terminal.

#[cfg(test)]
mod tests;

use super::PendingPackage;
use super::preview::holds_the_rest_back;
use std::collections::{BTreeMap, BTreeSet};

const COLLECTING: &str = "[*] Collecting package files";

#[derive(Debug)]
pub(super) struct UpdateOutput {
    line: String,
    archives: BTreeMap<String, (u64, u64)>,
    changed: BTreeSet<String>,
    configured: BTreeSet<String>,
    transactions_to_fetch: usize,
    now: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Far {
    pub(super) done: u64,
    pub(super) total: u64,
}

impl UpdateOutput {
    pub(super) fn of(pending: &[PendingPackage]) -> Self {
        let ids = || {
            pending
                .iter()
                .filter_map(|package| Some((format!("{}-{}", package.name, package.to.as_ref()?), package.download)))
        };
        Self {
            line: String::new(),
            archives: ids().map(|(id, size)| (id, (0, size))).collect(),
            changed: ids().map(|(id, _)| id).collect(),
            configured: BTreeSet::new(),
            transactions_to_fetch: match pending {
                [] => 0,
                _ if holds_the_rest_back(pending) => 2,
                _ => 1,
            },
            now: None,
        }
    }

    pub(super) fn push(&mut self, text: &str) {
        for piece in text.split_inclusive('\n') {
            self.line.push_str(piece);
            if piece.ends_with('\n') {
                let line = std::mem::take(&mut self.line);
                self.read(line.trim_end());
            }
        }
    }

    fn read(&mut self, line: &str) {
        if line == COLLECTING {
            self.transactions_to_fetch = self.transactions_to_fetch.saturating_sub(1);
            if self.transactions_to_fetch == 0 {
                self.downloaded();
            }
            return;
        }
        let Some((subject, said)) = line.split_once(": ") else {
            return;
        };
        if let Some(id) = archive_of(subject) {
            if let (Some((done, size)), Some(percent)) = (self.archives.get_mut(id), percent_of(said)) {
                *done = (*done).max(size.saturating_mul(percent) / 100);
                self.now = Some(id.to_string());
            }
        } else if self.changed.contains(subject) {
            if said.starts_with("configuring ") {
                self.configured.insert(subject.to_string());
            }
            self.now = Some(subject.to_string());
        }
    }

    pub(super) fn downloaded(&mut self) {
        self.transactions_to_fetch = 0;
        for (done, size) in self.archives.values_mut() {
            *done = *size;
        }
    }

    pub(super) fn has_downloaded(&self) -> bool {
        self.transactions_to_fetch == 0
    }

    pub(super) fn download(&self) -> Far {
        Far {
            done: self
                .archives
                .values()
                .fold(0, |sum, (done, _)| sum.saturating_add(*done)),
            total: self
                .archives
                .values()
                .fold(0, |sum, (_, size)| sum.saturating_add(*size)),
        }
    }

    pub(super) fn packages(&self) -> Far {
        Far {
            done: self.configured.len() as u64,
            total: self.changed.len() as u64,
        }
    }

    pub(super) fn now(&self) -> Option<&str> {
        self.now.as_deref()?.rsplit_once('-').map(|(name, _)| name)
    }
}

fn archive_of(file: &str) -> Option<&str> {
    file.strip_suffix(".xbps")?.rsplit_once('.').map(|(id, _)| id)
}

fn percent_of(said: &str) -> Option<u64> {
    if said.contains("[avg rate: ") {
        return Some(100);
    }
    let (_, percent) = said.strip_prefix('[')?.split_once('%')?.0.rsplit_once(' ')?;
    percent.parse().ok().filter(|percent| *percent <= 100)
}
