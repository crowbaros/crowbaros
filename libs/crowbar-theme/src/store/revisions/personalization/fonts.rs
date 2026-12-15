// SPDX-License-Identifier: MIT

use super::{
    AppearanceField, LIMIT, Personalization, PersonalizationDraft, SavedAppearance, Theme, invalid, key, valid,
};
use crate::typography::{Font, FontEdits, FontPair, Interface, Monospace, Typography};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt, io,
};

const LOCKED: &str = "locked";

impl SavedAppearance {
    pub fn typography(&self) -> Typography {
        self.personalization().saved_typography(self)
    }
}

impl Personalization {
    pub fn typography(&self, theme: &Theme) -> Typography {
        self.fonts_for(&key(&theme.id, !theme.builtin))
    }

    pub fn saved_typography(&self, saved: &SavedAppearance) -> Typography {
        self.fonts_for(&key(saved.theme_id(), saved.personal_theme()))
    }

    pub fn set_typography(&mut self, theme: &Theme, fonts: Typography) {
        self.set_fonts(key(&theme.id, !theme.builtin), fonts);
    }

    pub fn set_saved_typography(&mut self, saved: &SavedAppearance, fonts: Typography) {
        self.set_fonts(key(saved.theme_id(), saved.personal_theme()), fonts);
    }

    fn fonts_for(&self, design: &str) -> Typography {
        Typography {
            adjustment: self.fonts.get(design).copied().unwrap_or_default(),
            locked: self.fonts.get(LOCKED).copied().unwrap_or_default(),
        }
    }

    fn set_fonts(&mut self, design: String, fonts: Typography) {
        self.set_pair(design, fonts.adjustment);
        self.set_pair(LOCKED.to_owned(), fonts.locked);
    }

    fn set_pair(&mut self, scope: String, pair: FontPair) {
        if pair == FontPair::default() {
            self.fonts.remove(&scope);
        } else {
            self.fonts.insert(scope, pair);
        }
    }

    pub(super) fn fonts_in_bounds(&self) -> bool {
        self.fonts.len() <= LIMIT + usize::from(self.fonts.contains_key(LOCKED))
    }

    pub(super) fn validate_fonts(&self) -> io::Result<()> {
        if !self.fonts_in_bounds()
            || self
                .fonts
                .iter()
                .any(|(scope, pair)| (scope != LOCKED && !valid(scope)) || *pair == FontPair::default())
        {
            return Err(invalid("Invalid saved font choices."));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in super::super) struct FontChanges {
    interface: BTreeMap<String, Option<Font<Interface>>>,
    monospace: BTreeMap<String, Option<Font<Monospace>>>,
}

impl FontChanges {
    pub(in super::super) fn describe(&self, from: &Personalization) -> Vec<FontChange> {
        let scopes = self
            .interface
            .keys()
            .chain(self.monospace.keys())
            .collect::<BTreeSet<_>>();
        scopes
            .into_iter()
            .filter_map(|scope| {
                let prior = from.fonts.get(scope).copied().unwrap_or_default();
                let mut before = FontPair::default();
                let mut after = FontPair::default();
                if let Some(value) = self.interface.get(scope) {
                    before.interface = prior.interface;
                    after.interface = *value;
                }
                if let Some(value) = self.monospace.get(scope) {
                    before.monospace = prior.monospace;
                    after.monospace = *value;
                }
                if scope == LOCKED {
                    return Some(FontChange::Lock { before, after });
                }
                let (origin, id) = scope.split_once(':')?;
                Some(FontChange::Theme {
                    theme_id: id.to_owned(),
                    personal_theme: origin == "personal",
                    before,
                    after,
                })
            })
            .collect()
    }

    pub(in super::super) fn between(from: &Personalization, to: &Personalization) -> Self {
        let mut changes = Self::default();
        for scope in from.fonts.keys().chain(to.fonts.keys()) {
            let before = from.fonts.get(scope).copied().unwrap_or_default();
            let after = to.fonts.get(scope).copied().unwrap_or_default();
            if before.interface != after.interface {
                changes.interface.insert(scope.clone(), after.interface);
            }
            if before.monospace != after.monospace {
                changes.monospace.insert(scope.clone(), after.monospace);
            }
        }
        changes
    }

    pub(in super::super) fn validate(&self) -> io::Result<()> {
        let mut scopes = self.interface.keys().chain(self.monospace.keys());
        if self.interface.len().max(self.monospace.len()) > LIMIT * 2 + 1
            || !scopes.all(|scope| scope == LOCKED || valid(scope))
        {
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
        for scope in self.interface.keys().chain(self.monospace.keys()) {
            let mut pair = target.fonts.get(scope).copied().unwrap_or_default();
            if let Some(value) = self.interface.get(scope) {
                pair.interface = *value;
            }
            if let Some(value) = self.monospace.get(scope) {
                pair.monospace = *value;
            }
            target.set_pair(scope.clone(), pair);
        }
    }

    pub(super) fn retain_shared(&mut self, other: &Self) {
        self.interface.retain(|key, _| other.interface.contains_key(key));
        self.monospace.retain(|key, _| other.monospace.contains_key(key));
    }

    pub(in super::super) fn exclude_overlaps(&mut self, other: &Self) -> Vec<AppearanceField> {
        let mut shared = self.clone();
        shared.retain_shared(other);
        self.interface.retain(|key, _| !other.interface.contains_key(key));
        self.monospace.retain(|key, _| !other.monospace.contains_key(key));
        shared.fields().collect()
    }
}

impl PersonalizationDraft {
    pub fn apply_fonts(&mut self, saved: &SavedAppearance, theme: Option<&Theme>, edits: FontEdits) {
        if edits.is_empty() {
            return;
        }
        let scope = theme.map_or_else(
            || key(saved.theme_id(), saved.personal_theme()),
            |design| key(&design.id, !design.builtin),
        );
        let mut fonts = self.values.fonts_for(&scope);
        let locks = fonts.locked;
        edits.apply(&mut fonts);
        let retained = &mut self.retained_fonts;
        if edits.edits_interface() || (edits.lock_interface == Some(true) && locks.interface.is_none()) {
            retained.interface.insert(scope.clone(), fonts.adjustment.interface);
        }
        if edits.edits_monospace() || (edits.lock_monospace == Some(true) && locks.monospace.is_none()) {
            retained.monospace.insert(scope.clone(), fonts.adjustment.monospace);
        }
        if edits.lock_interface.is_some() {
            retained.interface.insert(LOCKED.to_owned(), fonts.locked.interface);
        }
        if edits.lock_monospace.is_some() {
            retained.monospace.insert(LOCKED.to_owned(), fonts.locked.monospace);
        }
        self.values.set_fonts(scope, fonts);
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
        let mut edits = self.font_edits();
        let updates = FontChanges::between(&self.reviewed, latest);
        edits.retain_shared(&updates);
        let mut labels = Vec::new();
        let mut describe = |role: &str, scope: &str, saved: String, draft: String| {
            let subject = if scope == LOCKED {
                format!("{role} lock")
            } else {
                format!("{role} for {}", scope.replace(':', " "))
            };
            let message = format!("{subject} · Saved {saved} · Draft {draft}");
            if scope == selected || scope == LOCKED {
                labels.insert(0, message);
            } else {
                labels.push(message);
            }
        };
        for (key, value) in edits.interface {
            describe(
                "Interface",
                &key,
                label(updates.interface[&key], key == LOCKED),
                label(value, key == LOCKED),
            );
        }
        for (key, value) in edits.monospace {
            describe(
                "Monospace",
                &key,
                label(updates.monospace[&key], key == LOCKED),
                label(value, key == LOCKED),
            );
        }
        labels
    }
}

fn label<F: fmt::Display>(font: Option<Font<F>>, locked: bool) -> String {
    let empty = if locked { "unlocked" } else { "inherited" };
    font.map_or_else(|| empty.to_owned(), |font| font.to_string())
}

/// Only roles affected by this operation are present in either pair.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "scope", rename_all = "lowercase")]
pub enum FontChange {
    Lock {
        before: FontPair,
        after: FontPair,
    },
    Theme {
        theme_id: String,
        personal_theme: bool,
        before: FontPair,
        after: FontPair,
    },
}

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
