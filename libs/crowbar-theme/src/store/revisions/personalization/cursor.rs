// SPDX-License-Identifier: MIT

use super::{
    AppearanceField, DesignKey, Personalization, PersonalizationDraft, invalid,
    scoped::{self, Edits, PairChange, label},
};
use crate::cursor::{Choices, Cursor, CursorEdits, Family, Size};
use serde::{Deserialize, Serialize};
use std::{fmt, io};

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in super::super) struct CursorChanges {
    family: Edits<Family>,
    size: Edits<Size>,
}

impl CursorChanges {
    pub(super) fn capture(&mut self, key: &DesignKey, edits: CursorEdits, choices: Cursor) {
        self.family.capture(
            &key.0,
            edits.edits_family(),
            choices.adjustment.family,
            edits.lock_family,
            choices.locked.family,
        );
        self.size.capture(
            &key.0,
            edits.edits_size(),
            choices.adjustment.size,
            edits.lock_size,
            choices.locked.size,
        );
    }

    pub(super) fn check_sources(&mut self, draft: &PersonalizationDraft) {
        self.family
            .check_source(&draft.family_source, |scope| draft.values.cursors.get(scope).family);
        self.size
            .check_source(&draft.size_source, |scope| draft.values.cursors.get(scope).size);
    }

    pub(super) fn extend(&mut self, choices: Self) {
        self.family.extend(choices.family);
        self.size.extend(choices.size);
    }

    pub(super) fn conflicts(&self, updates: &Self, selected: &str) -> Vec<String> {
        let mut labels = Vec::new();
        self.family
            .conflicts(&updates.family, "Cursor family", selected, &mut labels);
        self.size.conflicts(&updates.size, "Cursor size", selected, &mut labels);
        labels
    }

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
        if before == after {
            return f.write_str(" · already restored");
        }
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
