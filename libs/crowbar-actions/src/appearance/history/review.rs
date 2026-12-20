// SPDX-License-Identifier: MIT

use super::{
    Appearance, AppearanceField, AppearancePaths, HistoryPlan, HistoryResult, HistoryStatus, HistoryValues,
    SavedAppearance, WallpaperOrigin,
};
use crowbar_theme::editing::differences;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UndoValue {
    pub field: AppearanceField,
    pub current: String,
    pub proposed: String,
}

impl UndoValue {
    fn distinguish_designs(&mut self, current: &SavedAppearance, proposed: &SavedAppearance) {
        if self.current != self.proposed {
            return;
        }
        let palettes;
        let (from, to) = match self.field {
            AppearanceField::App(app) if !current.personalization().same_app(app, proposed.personalization()) => {
                palettes = (
                    current.personalization().app_palette(app),
                    proposed.personalization().app_palette(app),
                );
                (
                    palettes.0.as_ref().map_or(current.colors(), |p| &p.colors),
                    palettes.1.as_ref().map_or(proposed.colors(), |p| &p.colors),
                )
            }
            AppearanceField::Theme if !current.same_design(proposed) => (current.colors(), proposed.colors()),
            _ => return,
        };
        let mut colors = differences(from, to);
        if let Some(first) = colors.next() {
            let role = first.role.label();
            let more = match colors.count() {
                0 => String::new(),
                n => format!(" and {n} more"),
            };
            self.current = format!("{} · {role} #{:06x}{more}", self.current, first.a);
            self.proposed = format!("{} · {role} #{:06x}{more}", self.proposed, first.b);
        } else {
            self.current.push_str(" · current version");
            self.proposed.push_str(" · earlier version");
        }
    }
}

pub(crate) fn history_label(values: &HistoryValues, field: AppearanceField) -> String {
    let toggle = |enabled| if enabled { "on" } else { "off" };
    let value = match field {
        AppearanceField::App(app) => return values.apps.get(&app).cloned().unwrap_or_default().to_string(),
        AppearanceField::Theme => &values.theme_id,
        AppearanceField::Visual(field) => field.value(values.visuals),
        AppearanceField::InterfaceFont => return values.typography.requested().interface.choice.to_string(),
        AppearanceField::MonospaceFont => return values.typography.requested().monospace.choice.to_string(),
        AppearanceField::IconTreatment => return format!("{:?}", values.icons.resolve(values.studio).treatment.choice),
        AppearanceField::FolderColor => return format!("{:?}", values.icons.resolve(values.studio).folder.choice),
        AppearanceField::IconLock => toggle(values.icons.locked.is_some()),
        AppearanceField::CursorFamily => return values.cursor.selection().family.to_string(),
        AppearanceField::CursorSize => return values.cursor.selection().size.to_string(),
        AppearanceField::TextSize => return values.text_size.to_string(),
        AppearanceField::Accent => {
            let mut explanation = values.accent.explanation();
            if let Some(local) = values.masked_accent() {
                explanation.push_str(" · ");
                explanation.push_str(&local);
            }
            return explanation;
        }
        AppearanceField::Wallpaper => {
            let Some(info) = &values.picture else {
                return values.wallpaper.slug().to_owned();
            };
            match info.origin {
                WallpaperOrigin::Personal => "personal picture",
                WallpaperOrigin::Bundled => values
                    .background
                    .as_deref()
                    .filter(|_| values.background_revision.as_ref() == Some(&info.revision))
                    .unwrap_or("bundled picture"),
                WallpaperOrigin::Ambiguous => "picture",
            }
        }
        AppearanceField::Studio => toggle(values.studio),
        AppearanceField::ReducedMotion => toggle(values.reduced_motion),
        AppearanceField::HighContrast => toggle(values.high_contrast),
    };
    value.to_owned()
}

fn label(values: &HistoryValues, field: AppearanceField) -> String {
    let label = history_label(values, field);
    match field {
        AppearanceField::Theme if values.personal_theme => format!("{label} (personal)"),
        AppearanceField::Wallpaper if let Some(picture) = &values.picture => {
            format!(
                "{label} ({}×{}, {:.8})",
                picture.width, picture.height, picture.revision
            )
        }
        _ => label,
    }
}

impl HistoryResult {
    pub(super) fn planned(
        paths: &AppearancePaths,
        current: &SavedAppearance,
        source_revision: u64,
        plan: &HistoryPlan,
    ) -> Self {
        Self {
            status: HistoryStatus::Unchanged,
            source_revision,
            source_from_agent: plan.source_from_agent(),
            values: Vec::new(),
            appearance: Appearance::from_saved(current, &paths.theme_store()),
            applications: None,
            fields: plan.fields().to_vec(),
            conflicts: plan.conflicts().to_vec(),
            accent_changes: plan.accent_changes(current),
            accent_conflicts: plan.accent_conflicts().to_vec(),
            icon_changes: plan.icon_changes(current),
            icon_conflicts: plan.icon_conflicts().to_vec(),
            cursor_changes: plan.cursor_changes(current),
            cursor_conflicts: plan.cursor_conflicts().to_vec(),
            font_changes: plan.font_changes(current),
            font_conflicts: plan.font_conflicts().to_vec(),
            warnings: Vec::new(),
        }
    }

    pub(super) fn review(
        paths: &AppearancePaths,
        current: &SavedAppearance,
        source_revision: u64,
        plan: &HistoryPlan,
    ) -> Self {
        let mut result = Self::planned(paths, current, source_revision, plan);
        if !result.conflicts.is_empty() {
            result.status = HistoryStatus::NeedsDecision;
        } else if !result.fields.is_empty() {
            result.status = HistoryStatus::Review;
        }
        let active = HistoryValues::from(current);
        let proposed = HistoryValues::from(plan.proposed_choice());
        for &field in result.fields.iter().chain(&result.conflicts) {
            if matches!(
                field,
                AppearanceField::App(_)
                    | AppearanceField::Theme
                    | AppearanceField::Wallpaper
                    | AppearanceField::Visual(_)
                    | AppearanceField::Studio
                    | AppearanceField::ReducedMotion
                    | AppearanceField::HighContrast
                    | AppearanceField::TextSize
            ) {
                let mut value = UndoValue {
                    field,
                    current: label(&active, field),
                    proposed: label(&proposed, field),
                };
                value.distinguish_designs(current, plan.proposed_choice());
                result.values.push(value);
            }
        }
        result
    }

    fn lines<'a>(&'a self, fields: &'a [AppearanceField]) -> impl Iterator<Item = String> + 'a {
        self.values
            .iter()
            .filter(move |value| fields.contains(&value.field))
            .map(|value| {
                let name = value.field.label();
                if value.current == value.proposed {
                    format!("{name} · {} (same value)", value.current)
                } else {
                    format!("{name} · {} → {}", value.current, value.proposed)
                }
            })
    }

    /// Current and proposed values for the changes that do not overlap later edits.
    pub fn undo_changes(&self) -> impl Iterator<Item = String> + '_ {
        self.lines(&self.fields)
            .chain(self.accent_changes.iter().map(ToString::to_string))
            .chain(self.font_changes.iter().map(ToString::to_string))
            .chain(self.icon_changes.iter().map(ToString::to_string))
            .chain(self.cursor_changes.iter().map(ToString::to_string))
    }

    /// Later choices and the values that replacing those choices would restore.
    pub fn undo_overlaps(&self) -> impl Iterator<Item = String> + '_ {
        self.lines(&self.conflicts)
            .chain(self.accent_conflicts.iter().map(ToString::to_string))
            .chain(self.font_conflicts.iter().map(ToString::to_string))
            .chain(self.icon_conflicts.iter().map(ToString::to_string))
            .chain(self.cursor_conflicts.iter().map(ToString::to_string))
    }
}
