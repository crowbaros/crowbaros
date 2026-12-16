// SPDX-License-Identifier: MIT

use super::{
    AppearanceField, DesignKey, Personalization, PersonalizationDraft, invalid,
    scoped::{self, Edits, PairChange, label},
};
use crate::typography::{Font, FontEdits, FontPair, Interface, Monospace, Typography};
use serde::{Deserialize, Serialize};
use std::{fmt, io};

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in super::super) struct FontChanges {
    interface: Edits<Font<Interface>>,
    monospace: Edits<Font<Monospace>>,
}

impl FontChanges {
    pub(super) fn capture(&mut self, key: &DesignKey, edits: FontEdits, choices: Typography) {
        self.interface.capture(
            &key.0,
            edits.edits_interface(),
            choices.adjustment.interface,
            edits.lock_interface,
            choices.locked.interface,
        );
        self.monospace.capture(
            &key.0,
            edits.edits_monospace(),
            choices.adjustment.monospace,
            edits.lock_monospace,
            choices.locked.monospace,
        );
    }

    pub(super) fn check_sources(&mut self, draft: &PersonalizationDraft) {
        self.interface
            .check_source(&draft.interface_source, |scope| draft.values.fonts.get(scope).interface);
        self.monospace
            .check_source(&draft.monospace_source, |scope| draft.values.fonts.get(scope).monospace);
    }

    pub(super) fn extend(&mut self, choices: Self) {
        self.interface.extend(choices.interface);
        self.monospace.extend(choices.monospace);
    }

    pub(super) fn conflicts(&self, updates: &Self, selected: &str) -> Vec<String> {
        let mut labels = Vec::new();
        self.interface
            .conflicts(&updates.interface, "Interface", selected, &mut labels);
        self.monospace
            .conflicts(&updates.monospace, "Monospace", selected, &mut labels);
        labels
    }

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
        if before == after {
            return f.write_str(" · already restored");
        }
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
