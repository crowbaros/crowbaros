// SPDX-License-Identifier: MIT

use super::{
    AppearanceField, DesignKey, LIMIT, Personalization, PersonalizationDraft, SavedAppearance, Theme, invalid, valid,
};
use crate::icons::{Adjustments, FolderColor, IconEdits, IconStyle, Icons, Treatment};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt, io,
};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct StoredIcons {
    locked: Option<IconStyle>,
    themes: BTreeMap<String, Adjustments>,
}

impl StoredIcons {
    pub(super) fn is_empty(&self) -> bool {
        self.themes.is_empty() && self.locked.is_none()
    }

    pub(super) fn in_bounds(&self) -> bool {
        self.themes.len() <= LIMIT
    }

    pub(super) fn validate(&self) -> io::Result<()> {
        if !self.in_bounds()
            || self
                .themes
                .iter()
                .any(|(scope, local)| !valid(scope) || *local == Adjustments::default())
        {
            return Err(invalid("Invalid saved icon choices."));
        }
        Ok(())
    }

    fn get(&self, scope: &str) -> Icons {
        Icons {
            adjustment: self.themes.get(scope).copied().unwrap_or_default(),
            locked: self.locked,
        }
    }

    fn set(&mut self, scope: String, icons: Icons) {
        self.locked = icons.locked;
        if icons.adjustment == Adjustments::default() {
            self.themes.remove(&scope);
        } else {
            self.themes.insert(scope, icons.adjustment);
        }
    }
}

impl SavedAppearance {
    pub fn icons(&self) -> Icons {
        self.personalization().icons(self)
    }
}

impl Personalization {
    pub fn icons(&self, design: impl Into<DesignKey>) -> Icons {
        self.icons.get(&design.into().0)
    }

    pub fn set_icons(&mut self, design: impl Into<DesignKey>, choices: Icons) {
        self.icons.set(design.into().0, choices);
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Lock {
    style: Option<IconStyle>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in super::super) struct IconChanges {
    lock: Option<Lock>,
    treatments: BTreeMap<String, Option<Treatment>>,
    folders: BTreeMap<String, Option<FolderColor>>,
}

impl IconChanges {
    pub(in super::super) fn is_empty(&self) -> bool {
        self.lock.is_none() && self.treatments.is_empty() && self.folders.is_empty()
    }

    pub(in super::super) fn validate(&self) -> io::Result<()> {
        if self.treatments.len().max(self.folders.len()) > LIMIT * 2
            || !self
                .treatments
                .keys()
                .chain(self.folders.keys())
                .all(|scope| valid(scope))
        {
            return Err(invalid("Invalid previous icon choices."));
        }
        Ok(())
    }

    pub(in super::super) fn between(from: &Personalization, to: &Personalization) -> Self {
        let (from, to) = (&from.icons, &to.icons);
        let mut changes = Self::default();
        if from.locked != to.locked {
            changes.lock = Some(Lock { style: to.locked });
        }
        for scope in from.themes.keys().chain(to.themes.keys()) {
            let before = from.get(scope).adjustment;
            let after = to.get(scope).adjustment;
            if before.treatment != after.treatment {
                changes.treatments.insert(scope.clone(), after.treatment);
            }
            if before.folder != after.folder {
                changes.folders.insert(scope.clone(), after.folder);
            }
        }
        changes
    }

    pub(in super::super) fn fields(&self) -> impl Iterator<Item = AppearanceField> {
        [
            (!self.treatments.is_empty()).then_some(AppearanceField::IconTreatment),
            (!self.folders.is_empty()).then_some(AppearanceField::FolderColor),
            self.lock.as_ref().map(|_| AppearanceField::IconLock),
        ]
        .into_iter()
        .flatten()
    }

    pub(in super::super) fn apply(&self, target: &mut Personalization) {
        if let Some(lock) = &self.lock {
            target.icons.locked = lock.style;
        }
        for scope in self.treatments.keys().chain(self.folders.keys()) {
            let mut icons = target.icons.get(scope);
            if let Some(value) = self.treatments.get(scope) {
                icons.adjustment.treatment = *value;
            }
            if let Some(value) = self.folders.get(scope) {
                icons.adjustment.folder = *value;
            }
            target.icons.set(scope.clone(), icons);
        }
    }

    fn retain_shared(&mut self, other: &Self) {
        if other.lock.is_none() {
            self.lock = None;
        }
        self.treatments.retain(|key, _| other.treatments.contains_key(key));
        self.folders.retain(|key, _| other.folders.contains_key(key));
    }

    pub(in super::super) fn exclude_overlaps(&mut self, other: &Self) -> Vec<AppearanceField> {
        let mut shared = self.clone();
        shared.retain_shared(other);
        if other.lock.is_some() {
            self.lock = None;
        }
        self.treatments.retain(|key, _| !other.treatments.contains_key(key));
        self.folders.retain(|key, _| !other.folders.contains_key(key));
        shared.fields().collect()
    }

    pub(in super::super) fn describe(&self, from: &Personalization) -> Vec<IconChange> {
        let lock = self.lock.iter().map(|lock| IconChange::Lock {
            before: from.icons.locked,
            after: lock.style,
        });
        let scopes = self
            .treatments
            .keys()
            .chain(self.folders.keys())
            .collect::<BTreeSet<_>>();
        let themes = scopes.into_iter().filter_map(|scope| {
            let (origin, id) = scope.split_once(':')?;
            let prior = from.icons.get(scope).adjustment;
            let mut before = Adjustments::default();
            let mut after = Adjustments::default();
            if let Some(value) = self.treatments.get(scope) {
                before.treatment = prior.treatment;
                after.treatment = *value;
            }
            if let Some(value) = self.folders.get(scope) {
                before.folder = prior.folder;
                after.folder = *value;
            }
            Some(IconChange::Theme {
                theme_id: id.to_owned(),
                personal_theme: origin == "personal",
                before,
                after,
            })
        });
        lock.chain(themes).collect()
    }
}

impl PersonalizationDraft {
    pub fn apply_icons(&mut self, saved: &SavedAppearance, theme: Option<&Theme>, edits: IconEdits) {
        if edits.is_empty() {
            return;
        }
        let key = DesignKey::selected(saved, theme);
        let mut icons = self.values.icons.get(&key.0);
        self.treatment_source
            .track(&key, icons.locked, edits.lock, edits.edits_treatment());
        self.folder_source
            .track(&key, icons.locked, edits.lock, edits.edits_folder());
        edits.apply(&mut icons);
        let scope = key.0;
        if edits.edits_treatment() {
            self.retained_icons
                .treatments
                .insert(scope.clone(), icons.adjustment.treatment);
        }
        if edits.edits_folder() {
            self.retained_icons
                .folders
                .insert(scope.clone(), icons.adjustment.folder);
        }
        if edits.lock.is_some() {
            self.retained_icons.lock = Some(Lock { style: icons.locked });
        }
        self.values.icons.set(scope, icons);
    }

    pub(super) fn icon_edits(&self) -> IconChanges {
        let mut edits = self.retained_icons.clone();
        let changes = IconChanges::between(&self.reviewed, &self.values);
        edits.lock = changes.lock.or(edits.lock);
        edits.treatments.extend(changes.treatments);
        edits.folders.extend(changes.folders);
        edits
    }

    fn check_icon_sources(&self, checks: &mut IconChanges) {
        if let Some(scope) = self.treatment_source.scope() {
            checks
                .treatments
                .insert(scope.to_owned(), self.values.icons.get(scope).adjustment.treatment);
        }
        if let Some(scope) = self.folder_source.scope() {
            checks
                .folders
                .insert(scope.to_owned(), self.values.icons.get(scope).adjustment.folder);
        }
    }

    pub(super) fn follow_icons(&mut self, latest: &Personalization) {
        let mut edits = self.icon_edits();
        self.retained_icons = IconChanges::between(latest, &self.reviewed);
        self.retained_icons.retain_shared(&edits);
        let reviewed = self.reviewed.icons.locked;
        let draft = self.values.icons.locked;
        self.treatment_source.release_if_unchanged(reviewed, draft);
        self.folder_source.release_if_unchanged(reviewed, draft);
        self.check_icon_sources(&mut edits);
        let mut updates = IconChanges::between(&self.reviewed, latest);
        updates.exclude_overlaps(&edits);
        updates.apply(&mut self.reviewed);
        updates.apply(&mut self.values);
    }

    pub(super) fn overlapping_icons(&self, latest: &Personalization, reset: bool) -> IconChanges {
        let mut edits = self.icon_edits();
        self.check_icon_sources(&mut edits);
        if !reset {
            edits.retain_shared(&IconChanges::between(&self.reviewed, latest));
        }
        edits
    }

    pub(super) fn icon_conflicts(&self, latest: &Personalization, selected: &str) -> Vec<String> {
        let edits = self.overlapping_icons(latest, false);
        let mut labels = Vec::new();
        if let Some(lock) = edits.lock {
            labels.push(format!(
                "Icon lock · Saved {} · Draft {}",
                locked(latest.icons.locked),
                locked(lock.style)
            ));
        }
        let mut describe = |name: &str, scope: &str, saved: String, draft: String| {
            let label = format!("{name} for {} · Saved {saved} · Draft {draft}", scope.replace(':', " "));
            if scope == selected {
                labels.insert(0, label);
            } else {
                labels.push(label);
            }
        };
        for (scope, draft) in edits.treatments {
            describe(
                "Icon treatment",
                &scope,
                label(latest.icons.get(&scope).adjustment.treatment),
                label(draft),
            );
        }
        for (scope, draft) in edits.folders {
            describe(
                "Folder color",
                &scope,
                label(latest.icons.get(&scope).adjustment.folder),
                label(draft),
            );
        }
        labels
    }
}

fn label(value: Option<impl fmt::Debug>) -> String {
    value.map_or_else(|| "inherited".to_owned(), |value| format!("{value:?}"))
}

fn locked(value: Option<IconStyle>) -> String {
    value.map_or_else(|| "unlocked".to_owned(), |value| value.to_string())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "scope", rename_all = "lowercase")]
pub enum IconChange {
    Lock {
        before: Option<IconStyle>,
        after: Option<IconStyle>,
    },
    Theme {
        theme_id: String,
        personal_theme: bool,
        before: Adjustments,
        after: Adjustments,
    },
}

impl fmt::Display for IconChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Lock { before, after } => write!(f, "Icon lock · {} → {}", locked(*before), locked(*after)),
            Self::Theme {
                theme_id,
                personal_theme,
                before,
                after,
            } => {
                let kind = if *personal_theme { "personal" } else { "installed" };
                write!(f, "Icons for {kind} {theme_id}")?;
                if before == after {
                    return f.write_str(" · already restored");
                }
                if before.treatment != after.treatment {
                    write!(
                        f,
                        " · Treatment {} → {}",
                        label(before.treatment),
                        label(after.treatment)
                    )?;
                }
                if before.folder != after.folder {
                    write!(f, " · Folders {} → {}", label(before.folder), label(after.folder))?;
                }
                Ok(())
            }
        }
    }
}
