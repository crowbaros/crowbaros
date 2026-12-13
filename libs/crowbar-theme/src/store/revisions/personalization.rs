// SPDX-License-Identifier: MIT

use super::{AppearanceLock, SavedAppearance, invalid};
use crate::{
    Theme,
    personalization::{Accent, Accents, Resolved},
    validate_slug,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, io};

const LIMIT: usize = 128;

fn key(id: &str, personal: bool) -> String {
    let origin = if personal { "personal" } else { "installed" };
    format!("{origin}:{id}")
}

fn valid(key: &str) -> bool {
    matches!(key.split_once(':'), Some(("personal" | "installed", id)) if validate_slug(id).is_ok())
}

/// The person's choices, independent of the palette and files supplied by the author.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Personalization {
    pub locked_accent: Option<Accent>,
    accents: BTreeMap<String, Accent>,
}

/// A draft follows other writers on untouched fields and keeps the reviewed values of edited fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PersonalizationDraft {
    reviewed: Personalization,
    pub values: Personalization,
}

impl PersonalizationDraft {
    pub fn changed(&self) -> bool {
        self.reviewed != self.values
    }

    /// Show both choices when the next save would conflict with another writer.
    pub fn conflict(&self, latest: &Personalization) -> Option<String> {
        let edits = AccentChanges::between(&self.reviewed, &self.values);
        let updates = AccentChanges::between(&self.reviewed, latest);
        let describe = |name: &str, saved: Option<Accent>, draft: Option<Accent>, empty: &str| {
            let color = |value: Option<Accent>| value.map_or_else(|| empty.to_owned(), |v| v.to_string());
            format!("{name} · Saved {} · Draft {}", color(saved), color(draft))
        };
        if let (Some(edited), Some(saved)) = (edits.lock, updates.lock) {
            return Some(describe("Accent lock", saved.accent, edited.accent, "unlocked"));
        }
        edits.themes.iter().find_map(|(key, edited)| {
            let saved = updates.themes.get(key)?;
            let (origin, id) = key.split_once(':')?;
            let scope = if origin == "personal" {
                "Personal accent"
            } else {
                "Accent"
            };
            Some(describe(&format!("{scope} for {id}"), *saved, *edited, "inherited"))
        })
    }

    pub fn follow(&mut self, latest: &Personalization) {
        let edits = AccentChanges::between(&self.reviewed, &self.values);
        let mut updates = AccentChanges::between(&self.reviewed, latest);
        updates.exclude_overlaps(&edits);
        updates.apply(&mut self.reviewed);
        updates.apply(&mut self.values);
    }
}

impl Personalization {
    pub fn draft(&self) -> PersonalizationDraft {
        PersonalizationDraft {
            reviewed: self.clone(),
            values: self.clone(),
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.locked_accent.is_none() && self.accents.is_empty()
    }

    pub(super) fn check_capacity(&self) -> io::Result<()> {
        if self.accents.len() > LIMIT {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Clear an adjustment before customizing another theme.",
            ));
        }
        Ok(())
    }

    pub(super) fn validate(&self) -> io::Result<()> {
        if self.accents.len() > LIMIT || !self.accents.keys().all(|name| valid(name)) {
            return Err(invalid("Invalid saved theme adjustments."));
        }
        Ok(())
    }

    fn for_id(&self, id: &str, personal: bool) -> Accents {
        Accents {
            locked: self.locked_accent,
            adjustment: self.accents.get(&key(id, personal)).copied(),
        }
    }

    pub fn accents(&self, theme: &Theme) -> Accents {
        self.for_id(&theme.id, !theme.builtin)
    }

    pub fn saved_accents(&self, saved: &SavedAppearance) -> Accents {
        self.for_id(saved.theme_id(), saved.personal_theme())
    }

    pub fn set_accent(&mut self, theme: &Theme, accent: Option<Accent>) {
        self.adjust(key(&theme.id, !theme.builtin), accent);
    }

    pub fn set_saved_accent(&mut self, saved: &SavedAppearance, accent: Option<Accent>) {
        self.adjust(key(saved.theme_id(), saved.personal_theme()), accent);
    }

    fn adjust(&mut self, key: String, value: Option<Accent>) {
        if let Some(value) = value {
            self.accents.insert(key, value);
        } else {
            self.accents.remove(&key);
        }
    }
}

impl SavedAppearance {
    pub fn personalization(&self) -> &Personalization {
        &self.personalization
    }

    pub(super) fn retain_other_adjustments(&mut self, current: &Self) {
        let selected = self.accents();
        let mut next = current.personalization.clone();
        next.locked_accent = selected.locked;
        next.set_saved_accent(self, selected.adjustment);
        self.personalization = next;
    }

    pub fn accents(&self) -> Accents {
        self.personalization.saved_accents(self)
    }

    pub fn accent(&self) -> Resolved<Accent> {
        self.accents().resolve(self.colors(), self.studio)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Lock {
    accent: Option<Accent>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AccentChanges {
    lock: Option<Lock>,
    themes: BTreeMap<String, Option<Accent>>,
}

impl AccentChanges {
    pub(super) fn is_empty(&self) -> bool {
        self.lock.is_none() && self.themes.is_empty()
    }

    pub(super) fn validate(&self) -> io::Result<()> {
        if self.themes.len() > LIMIT * 2 || !self.themes.keys().all(|name| valid(name)) {
            return Err(invalid("Invalid previous theme adjustments."));
        }
        Ok(())
    }

    pub(super) fn between(from: &Personalization, to: &Personalization) -> Self {
        let lock = (from.locked_accent != to.locked_accent).then_some(Lock {
            accent: to.locked_accent,
        });
        let themes = from
            .accents
            .keys()
            .chain(to.accents.keys())
            .filter(|id| from.accents.get(*id) != to.accents.get(*id))
            .map(|id| (id.clone(), to.accents.get(id).copied()))
            .collect();
        Self { lock, themes }
    }

    pub(super) fn apply(&self, target: &mut Personalization) {
        if let Some(lock) = &self.lock {
            target.locked_accent = lock.accent;
        }
        for (id, value) in &self.themes {
            target.adjust(id.clone(), *value);
        }
    }

    pub(super) fn exclude_overlaps(&mut self, other: &Self) -> bool {
        let shared_lock = other.lock.is_some() && self.lock.take().is_some();
        let original = self.themes.len();
        self.themes.retain(|id, _| !other.themes.contains_key(id));
        shared_lock || self.themes.len() != original
    }
}

impl AppearanceLock {
    /// Merge the reviewed adjustments into the next publication under the writer lock.
    pub fn stage_personalization(&mut self, base: &SavedAppearance, draft: &PersonalizationDraft) -> io::Result<()> {
        self.staged = None;
        let mut edits = AccentChanges::between(&draft.reviewed, &draft.values);
        let concurrent = AccentChanges::between(&draft.reviewed, self.current.personalization());
        if base.last_reset() != self.current.last_reset() || edits.exclude_overlaps(&concurrent) {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "The accent changed. Review it before saving.",
            ));
        }
        let mut next = self.current.personalization.clone();
        edits.apply(&mut next);
        next.check_capacity()?;
        next.validate()?;
        self.staged = Some(next);
        Ok(())
    }
}
