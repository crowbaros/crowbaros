// SPDX-License-Identifier: MIT

use super::{
    CursorChanges, DesignKey, FontChanges, Personalization, PersonalizationDraft, SavedAppearance, Theme,
    scoped::LOCKED,
};
use crate::{
    cursor::{Cursor, CursorEdits},
    typography::{FontEdits, Typography},
};

impl SavedAppearance {
    pub fn typography(&self) -> Typography {
        self.personalization().typography(self)
    }

    pub fn cursor(&self) -> Cursor {
        self.personalization().cursor(self)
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

impl PersonalizationDraft {
    pub fn apply_fonts(&mut self, saved: &SavedAppearance, theme: Option<&Theme>, edits: FontEdits) {
        if edits.is_empty() {
            return;
        }
        let key = DesignKey::selected(saved, theme);
        let mut choices = self.values.typography(key.clone());
        let locks = choices.locked;
        edits.apply(&mut choices);
        self.interface_source
            .track(&key, locks.interface, choices.locked.interface);
        self.monospace_source
            .track(&key, locks.monospace, choices.locked.monospace);
        self.retained_fonts.capture(&key, edits, choices);
        self.values.set_typography(key, choices);
    }

    pub(super) fn font_edits(&self) -> FontChanges {
        let mut edits = self.retained_fonts.clone();
        let choices = FontChanges::between(&self.reviewed, &self.values);
        edits.extend(choices);
        edits
    }

    pub(super) fn font_checks(&self) -> FontChanges {
        let mut checks = self.font_edits();
        checks.check_sources(self);
        checks
    }

    pub(super) fn follow_fonts(&mut self, latest: &Personalization) {
        let mut edits = self.font_edits();
        self.retained_fonts = FontChanges::between(latest, &self.reviewed);
        self.retained_fonts.retain_shared(&edits);
        edits.check_sources(self);
        let mut updates = FontChanges::between(&self.reviewed, latest);
        updates.exclude_overlaps(&edits);
        updates.apply(&mut self.reviewed);
        updates.apply(&mut self.values);
    }

    pub(super) fn font_conflicts(&self, latest: &Personalization, selected: &str) -> Vec<String> {
        let edits = self.font_checks();
        let updates = FontChanges::between(&self.reviewed, latest);
        edits.conflicts(&updates, selected)
    }

    pub fn apply_cursor(&mut self, saved: &SavedAppearance, theme: Option<&Theme>, edits: CursorEdits) {
        if edits.is_empty() {
            return;
        }
        let key = DesignKey::selected(saved, theme);
        let mut choices = self.values.cursor(key.clone());
        let locks = choices.locked;
        edits.apply(&mut choices);
        self.family_source.track(&key, locks.family, choices.locked.family);
        self.size_source.track(&key, locks.size, choices.locked.size);
        self.retained_cursors.capture(&key, edits, choices);
        self.values.set_cursor(key, choices);
    }

    pub(super) fn cursor_edits(&self) -> CursorChanges {
        let mut edits = self.retained_cursors.clone();
        let choices = CursorChanges::between(&self.reviewed, &self.values);
        edits.extend(choices);
        edits
    }

    pub(super) fn cursor_checks(&self) -> CursorChanges {
        let mut checks = self.cursor_edits();
        checks.check_sources(self);
        checks
    }

    pub(super) fn follow_cursors(&mut self, latest: &Personalization) {
        let mut edits = self.cursor_edits();
        self.retained_cursors = CursorChanges::between(latest, &self.reviewed);
        self.retained_cursors.retain_shared(&edits);
        edits.check_sources(self);
        let mut updates = CursorChanges::between(&self.reviewed, latest);
        updates.exclude_overlaps(&edits);
        updates.apply(&mut self.reviewed);
        updates.apply(&mut self.values);
    }

    pub(super) fn cursor_conflicts(&self, latest: &Personalization, selected: &str) -> Vec<String> {
        let edits = self.cursor_checks();
        let updates = CursorChanges::between(&self.reviewed, latest);
        edits.conflicts(&updates, selected)
    }
}
