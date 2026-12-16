// SPDX-License-Identifier: MIT

use super::{
    AppearanceField, DesignKey, Personalization, PersonalizationDraft, SavedAppearance, Theme, invalid,
    scoped::{self, Edits, LOCKED, PairChange, label},
};
use crate::cursor::{Choices, Cursor, CursorEdits, Family, Size};
use serde::{Deserialize, Serialize};
use std::{fmt, io};

impl SavedAppearance {
    pub fn cursor(&self) -> Cursor {
        self.personalization().cursor(self)
    }
}

impl Personalization {
    pub fn cursor(&self, design: impl Into<DesignKey>) -> Cursor {
        Cursor {
            adjustment: self.cursors.get(&design.into().0),
            locked: self.cursors.get(LOCKED),
        }
    }

    pub fn set_cursor(&mut self, design: impl Into<DesignKey>, choices: Cursor) {
        self.cursors.set(design.into().0, choices.adjustment);
        self.cursors.set(LOCKED.to_owned(), choices.locked);
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in super::super) struct CursorChanges {
    family: Edits<Family>,
    size: Edits<Size>,
}

impl CursorChanges {
    pub(in super::super) fn describe(&self, from: &Personalization) -> Vec<CursorChange> {
        scoped::describe(
            &from.cursors,
            &self.family,
            &self.size,
            |pair| (pair.family, pair.size),
            |family, size| Choices { family, size },
        )
    }

    pub(in super::super) fn between(from: &Personalization, to: &Personalization) -> Self {
        Self {
            family: from.cursors.changes(&to.cursors, |pair| pair.family),
            size: from.cursors.changes(&to.cursors, |pair| pair.size),
        }
    }

    pub(in super::super) fn validate(&self) -> io::Result<()> {
        if !self.family.valid() || !self.size.valid() {
            return Err(invalid("Invalid previous cursor choices."));
        }
        Ok(())
    }

    pub(in super::super) fn is_empty(&self) -> bool {
        self.family.is_empty() && self.size.is_empty()
    }

    pub(in super::super) fn fields(&self) -> impl Iterator<Item = AppearanceField> {
        [
            (!self.family.is_empty()).then_some(AppearanceField::CursorFamily),
            (!self.size.is_empty()).then_some(AppearanceField::CursorSize),
        ]
        .into_iter()
        .flatten()
    }

    pub(in super::super) fn apply(&self, target: &mut Personalization) {
        target.cursors.apply(&self.family, |pair, value| pair.family = value);
        target.cursors.apply(&self.size, |pair, value| pair.size = value);
    }

    pub(super) fn retain_shared(&mut self, other: &Self) {
        self.family.retain_shared(&other.family);
        self.size.retain_shared(&other.size);
    }

    pub(in super::super) fn exclude_overlaps(&mut self, other: &Self) -> Vec<AppearanceField> {
        [
            self.family
                .exclude_overlaps(&other.family)
                .then_some(AppearanceField::CursorFamily),
            self.size
                .exclude_overlaps(&other.size)
                .then_some(AppearanceField::CursorSize),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

impl PersonalizationDraft {
    pub fn apply_cursor(&mut self, saved: &SavedAppearance, theme: Option<&Theme>, edits: CursorEdits) {
        if edits.is_empty() {
            return;
        }
        let key = DesignKey::selected(saved, theme);
        let mut choices = self.values.cursor(key.clone());
        let locks = choices.locked;
        edits.apply(&mut choices);
        let retained = &mut self.retained_cursors;
        retained.family.capture(
            &key.0,
            edits.edits_family(),
            choices.adjustment.family,
            edits.lock_family,
            locks.family.is_some(),
            choices.locked.family,
        );
        retained.size.capture(
            &key.0,
            edits.edits_size(),
            choices.adjustment.size,
            edits.lock_size,
            locks.size.is_some(),
            choices.locked.size,
        );
        self.values.set_cursor(key, choices);
    }

    pub(super) fn cursor_edits(&self) -> CursorChanges {
        let mut edits = self.retained_cursors.clone();
        let choices = CursorChanges::between(&self.reviewed, &self.values);
        edits.family.extend(choices.family);
        edits.size.extend(choices.size);
        edits
    }

    pub(super) fn follow_cursors(&mut self, latest: &Personalization) {
        let mut updates = CursorChanges::between(&self.reviewed, latest);
        updates.exclude_overlaps(&self.cursor_edits());
        updates.apply(&mut self.reviewed);
        updates.apply(&mut self.values);
        self.retained_cursors = CursorChanges::between(latest, &self.reviewed);
    }

    pub(super) fn cursor_conflicts(&self, latest: &Personalization, selected: &str) -> Vec<String> {
        let edits = self.cursor_edits();
        let updates = CursorChanges::between(&self.reviewed, latest);
        let mut labels = Vec::new();
        edits
            .family
            .conflicts(&updates.family, "Cursor family", selected, &mut labels);
        edits
            .size
            .conflicts(&updates.size, "Cursor size", selected, &mut labels);
        labels
    }
}

pub type CursorChange = PairChange<Choices>;

impl fmt::Display for CursorChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (before, after) = match self {
            Self::Lock { before, after } => {
                f.write_str("Cursor locks")?;
                (before, after)
            }
            Self::Theme {
                theme_id,
                personal_theme,
                before,
                after,
            } => {
                let kind = if *personal_theme { "personal" } else { "installed" };
                write!(f, "Cursor for {kind} {theme_id}")?;
                (before, after)
            }
        };
        let locked = matches!(self, Self::Lock { .. });
        if before.family != after.family {
            write!(
                f,
                " · Family {} → {}",
                label(before.family, locked),
                label(after.family, locked)
            )?;
        }
        if before.size != after.size {
            write!(
                f,
                " · Size {} → {}",
                label(before.size, locked),
                label(after.size, locked)
            )?;
        }
        Ok(())
    }
}
