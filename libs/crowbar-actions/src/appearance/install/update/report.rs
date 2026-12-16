// SPDX-License-Identifier: MIT

use super::{Inventory, Release};
use crowbar_theme::{
    Theme,
    editing::differences,
    store::{SavedAppearance, releases::Selection},
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Edition {
    pub family: String,
    pub name: String,
    pub author: String,
    pub swatches: [u32; 6],
    pub version: Option<String>,
    pub source: String,
    pub revision: Option<String>,
    pub sha256: String,
}

impl From<&Release> for Edition {
    fn from(release: &Release) -> Self {
        let primary = &release.variants[&release.default_variant];
        let c = &primary.colors;
        Self {
            name: primary.name.clone(),
            author: primary.author.clone(),
            swatches: [c.canvas, c.surface, c.text, c.accent, c.danger, c.success],
            family: release.family.clone(),
            version: release.version.clone(),
            source: release
                .remote
                .as_ref()
                .map_or_else(|| "local".into(), |r| r.repository.clone()),
            revision: release.remote.as_ref().map(|r| r.revision.clone()),
            sha256: release.sha256.clone(),
        }
    }
}

impl Edition {
    pub fn label(&self) -> String {
        let version = self.version.as_deref().unwrap_or("unversioned");
        format!("{} · {version}", self.family)
    }

    pub fn origin(&self) -> String {
        self.revision
            .as_ref()
            .map_or_else(|| "Local package".to_owned(), |rev| format!("{} @ {rev}", self.source))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Operation {
    Inspect,
    Update,
    Rollback,
    Pin,
    Unpin,
}

impl Operation {
    pub fn label(self) -> &'static str {
        match self {
            Self::Inspect => "Installed release",
            Self::Update => "Update",
            Self::Rollback => "Roll back",
            Self::Pin => "Pin version",
            Self::Unpin => "Unpin version",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UpdateReport {
    pub id: String,
    pub operation: Operation,
    pub current: Edition,
    pub previous: Option<Edition>,
    pub proposed: Option<Edition>,
    pub pinned: bool,
    pub changes: Vec<String>,
    pub missing: Vec<String>,
    pub conflicts: Vec<String>,
    pub review: Option<String>,
    pub accepted: bool,
}

impl UpdateReport {
    pub fn message(&self) -> String {
        let mut lines = vec![format!("{} · {}", self.id, self.operation.label())];
        let selected = self.accepted && self.proposed.is_some();
        let previous = self.previous.as_ref().filter(|_| self.proposed.is_none());
        for (label, edition) in [
            (if selected { "Before" } else { "Current" }, Some(&self.current)),
            ("Previous", previous),
            (if selected { "Selected" } else { "Proposed" }, self.proposed.as_ref()),
        ] {
            if let Some(edition) = edition {
                lines.push(format!("{label} · {} · {}", edition.label(), edition.origin()));
                if !edition.author.is_empty() {
                    lines.push(format!("Author · {}", edition.author));
                }
                lines.push(format!("SHA-256 {}", edition.sha256));
            }
        }
        lines.push(if self.pinned { "Pinned" } else { "Unpinned" }.into());
        lines.extend(self.changes.iter().cloned());
        lines.extend(self.missing.iter().map(|name| format!("Missing · {name}")));
        lines.extend(self.conflicts.iter().map(|issue| format!("Conflict · {issue}")));
        if self.accepted {
            lines.push("Saved in the library. Desktop unchanged.".into());
        } else if let Some(code) = &self.review {
            lines.push(format!("Repeat with --accept {code} to confirm. Apply separately."));
        }
        lines.join("\n")
    }

    pub(super) fn compare(&mut self, old: &Release, new: &Release, before: &Inventory, after: &Inventory) {
        let proposed = Edition::from(new);
        if old.remote.is_none() && new.remote.is_none() && self.current.author != proposed.author {
            self.conflicts
                .push("The local author differs. Install it under a separate ID.".into());
        }
        self.proposed = Some(proposed);
        if old.family != new.family
            || old.remote.as_ref().map(|r| &r.repository) != new.remote.as_ref().map(|r| &r.repository)
        {
            self.conflicts
                .push("The family or source differs. Install it under a separate ID.".into());
        }
        if old.default_variant != new.default_variant {
            self.conflicts.push(format!(
                "The default changes from {} to {}. Install separately to protect personal settings.",
                old.default_variant, new.default_variant
            ));
        }
        if old == new {
            self.conflicts.push("This release is already selected.".into());
        }
        if self.pinned {
            self.conflicts
                .push("This version is pinned. Unpin it before changing releases.".into());
        }
        if old.parents != new.parents {
            for (label, values) in [("Current", &old.parents), ("Proposed", &new.parents)] {
                for pin in values {
                    self.changes.push(format!(
                        "{label} parent {}@{} · {} · {}",
                        pin.id, pin.version, pin.variant, pin.content_sha256
                    ));
                }
            }
        }
        for (key, previous) in &old.variants {
            if let Some(next) = new.variants.get(key) {
                self.variant(previous, next);
            } else {
                self.missing
                    .push(format!("Variant {}. Its personal settings stay saved.", previous.id));
            }
        }
        for (key, next) in &new.variants {
            if !old.variants.contains_key(key) {
                self.changes
                    .push(format!("Added variant {} · {}", next.id, next.appearance.label()));
            }
        }
        for (file, hash) in &before.0 {
            match after.0.get(file) {
                None => self.missing.push(asset(file).to_owned()),
                Some(new) if new != hash => self.changes.push(format!("Changed {}", asset(file))),
                _ => (),
            }
        }
        for file in after.0.keys().filter(|p| !before.0.contains_key(*p)) {
            self.changes.push(format!("Added {}", asset(file)));
        }
    }

    fn variant(&mut self, old: &Theme, new: &Theme) {
        let id = &old.id;
        if old.name != new.name {
            self.changes.push(format!("{id} · {} → {}", old.name, new.name));
        }
        if old.appearance != new.appearance {
            self.changes.push(format!(
                "{id} · {} → {}",
                old.appearance.label(),
                new.appearance.label()
            ));
        }
        if old.author != new.author || old.credits != new.credits {
            self.changes.push(format!("{id} · Author or credits changed."));
        }
        for difference in differences(&old.colors, &new.colors) {
            self.changes.push(format!(
                "{id} · {} #{:06x} → #{:06x}",
                difference.role.label().to_lowercase(),
                difference.a,
                difference.b
            ));
        }
        if old.backgrounds != new.backgrounds {
            let default = |theme: &Theme| theme.backgrounds.first().cloned().unwrap_or_else(|| "none".into());
            self.changes.push(format!(
                "{id} · Wallpaper list changed. Default {} → {}.",
                default(old),
                default(new)
            ));
        }
    }

    pub(super) fn carry_choices(
        &mut self,
        saved: &SavedAppearance,
        old: &Release,
        new: &Release,
        selection: &mut Selection,
    ) {
        let mut departing = std::mem::take(&mut selection.backgrounds);
        for theme in old.variants.values() {
            let mut design = theme.clone();
            design.builtin = true;
            if let Some(name) = saved.background_for(&design) {
                departing.insert(design.id, name.to_owned());
            }
        }
        let choices = saved.personalization();
        for next in new.variants.values() {
            let mut design = next.clone();
            design.builtin = true;
            let id = &design.id;
            let adjustments = [
                ("accent", choices.accents(&design).adjustment.is_some()),
                ("fonts", choices.typography(&design).adjustment != Default::default()),
                ("icons", choices.icons(&design).adjustment != Default::default()),
                ("cursor", choices.cursor(&design).adjustment != Default::default()),
            ];
            let keep = adjustments
                .iter()
                .filter_map(|(name, present)| present.then_some(*name))
                .collect::<Vec<_>>();
            if !keep.is_empty() {
                self.changes.push(format!("{id} · Keep personal {}.", keep.join(", ")));
            }
            let previous = selection.previous_backgrounds.get(id).map(String::as_str);
            let active = saved
                .background()
                .filter(|_| !saved.personal_theme() && saved.theme_id() == id);
            if let Some(name) = saved
                .background_for(&design)
                .or(previous.filter(|_| self.operation == Operation::Rollback))
                .or_else(|| departing.get(id).map(String::as_str))
                .or(active)
                .or(previous)
            {
                if next.backgrounds.iter().any(|file| file == name) {
                    selection.backgrounds.insert(id.clone(), name.to_owned());
                    self.changes.push(format!("{id} · Keep wallpaper {name}."));
                } else {
                    self.missing
                        .push(format!("{id} · Selected wallpaper {name}. Apply uses the new default."));
                }
            }
        }
        if saved.wallpaper_pinned() {
            self.changes.push("Your pinned picture stays on the desktop.".into());
        }
        selection.previous_backgrounds = departing;
    }
}

fn asset(file: &str) -> &str {
    file.strip_prefix("source/").unwrap_or(file)
}
