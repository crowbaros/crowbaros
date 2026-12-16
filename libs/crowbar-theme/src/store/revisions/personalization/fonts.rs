// SPDX-License-Identifier: MIT

use super::{
    AppearanceField, DesignKey, Personalization, PersonalizationDraft, SavedAppearance, Theme, invalid,
    scoped::{self, Edits, LOCKED, PairChange, label},
};
use crate::typography::{Font, FontEdits, FontPair, Interface, Monospace, Typography};
use serde::{Deserialize, Serialize};
use std::{fmt, io};

impl SavedAppearance {
    pub fn typography(&self) -> Typography {
        self.personalization().typography(self)
    }
}

impl Personalization {
    pub fn typography(&self, design: impl Into<DesignKey>) -> Typography {
        Typography {
            adjustment: self.fonts.get(&design.into().0),
            locked: self.fonts.get(LOCKED),
        }
    }

    pub fn set_typography(&mut self, design: impl Into<DesignKey>, choices: Typography) {
        self.fonts.set(design.into().0, choices.adjustment);
        self.fonts.set(LOCKED.to_owned(), choices.locked);
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in super::super) struct FontChanges {
    interface: Edits<Font<Interface>>,
    monospace: Edits<Font<Monospace>>,
}

impl FontChanges {
    pub(in super::super) fn describe(&self, from: &Personalization) -> Vec<FontChange> {
        scoped::describe(
            &from.fonts,
            &self.interface,
            &self.monospace,
            |pair| (pair.interface, pair.monospace),
            |interface, monospace| FontPair { interface, monospace },
        )
    }

    pub(in super::super) fn between(from: &Personalization, to: &Personalization) -> Self {
        Self {
            interface: from.fonts.changes(&to.fonts, |pair| pair.interface),
            monospace: from.fonts.changes(&to.fonts, |pair| pair.monospace),
        }
    }

    pub(in super::super) fn validate(&self) -> io::Result<()> {
        if !self.interface.valid() || !self.monospace.valid() {
            return Err(invalid("Invalid previous font choices."));
        }
        Ok(())
    }

    pub(in super::super) fn is_empty(&self) -> bool {
        self.interface.is_empty() && self.monospace.is_empty()
    }

    pub(in super::super) fn fields(&self) -> impl Iterator<Item = AppearanceField> {
        [
            (!self.interface.is_empty()).then_some(AppearanceField::InterfaceFont),
            (!self.monospace.is_empty()).then_some(AppearanceField::MonospaceFont),
        ]
        .into_iter()
        .flatten()
    }

    pub(in super::super) fn apply(&self, target: &mut Personalization) {
        target
            .fonts
            .apply(&self.interface, |pair, value| pair.interface = value);
        target
            .fonts
            .apply(&self.monospace, |pair, value| pair.monospace = value);
    }

    pub(super) fn retain_shared(&mut self, other: &Self) {
        self.interface.retain_shared(&other.interface);
        self.monospace.retain_shared(&other.monospace);
    }

    pub(in super::super) fn exclude_overlaps(&mut self, other: &Self) -> Vec<AppearanceField> {
        [
            self.interface
                .exclude_overlaps(&other.interface)
                .then_some(AppearanceField::InterfaceFont),
            self.monospace
                .exclude_overlaps(&other.monospace)
                .then_some(AppearanceField::MonospaceFont),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

impl PersonalizationDraft {
    pub fn apply_fonts(&mut self, saved: &SavedAppearance, theme: Option<&Theme>, edits: FontEdits) {
        if edits.is_empty() {
            return;
        }
        let key = DesignKey::selected(saved, theme);
        let mut choices = self.values.typography(key.clone());
        let locks = choices.locked;
        edits.apply(&mut choices);
        let retained = &mut self.retained_fonts;
        retained.interface.capture(
            &key.0,
            edits.edits_interface(),
            choices.adjustment.interface,
            edits.lock_interface,
            locks.interface.is_some(),
            choices.locked.interface,
        );
        retained.monospace.capture(
            &key.0,
            edits.edits_monospace(),
            choices.adjustment.monospace,
            edits.lock_monospace,
            locks.monospace.is_some(),
            choices.locked.monospace,
        );
        self.values.set_typography(key, choices);
    }

    pub(super) fn font_edits(&self) -> FontChanges {
        let mut edits = self.retained_fonts.clone();
        let choices = FontChanges::between(&self.reviewed, &self.values);
        edits.interface.extend(choices.interface);
        edits.monospace.extend(choices.monospace);
        edits
    }

    pub(super) fn follow_fonts(&mut self, latest: &Personalization) {
        let mut updates = FontChanges::between(&self.reviewed, latest);
        updates.exclude_overlaps(&self.font_edits());
        updates.apply(&mut self.reviewed);
        updates.apply(&mut self.values);
        self.retained_fonts = FontChanges::between(latest, &self.reviewed);
    }

    pub(super) fn font_conflicts(&self, latest: &Personalization, selected: &str) -> Vec<String> {
        let edits = self.font_edits();
        let updates = FontChanges::between(&self.reviewed, latest);
        let mut labels = Vec::new();
        edits
            .interface
            .conflicts(&updates.interface, "Interface", selected, &mut labels);
        edits
            .monospace
            .conflicts(&updates.monospace, "Monospace", selected, &mut labels);
        labels
    }
}

pub type FontChange = PairChange<FontPair>;

impl fmt::Display for FontChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (before, after) = match self {
            Self::Lock { before, after } => {
                f.write_str("Font locks")?;
                (before, after)
            }
            Self::Theme {
                theme_id,
                personal_theme,
                before,
                after,
            } => {
                let kind = if *personal_theme { "personal" } else { "installed" };
                write!(f, "Fonts for {kind} {theme_id}")?;
                (before, after)
            }
        };
        let locked = matches!(self, Self::Lock { .. });
        if before.interface != after.interface {
            write!(
                f,
                " · Interface {} → {}",
                label(before.interface, locked),
                label(after.interface, locked)
            )?;
        }
        if before.monospace != after.monospace {
            write!(
                f,
                " · Monospace {} → {}",
                label(before.monospace, locked),
                label(after.monospace, locked)
            )?;
        }
        Ok(())
    }
}
