// SPDX-License-Identifier: MIT

use super::{
    AccentChange, AppReport, Appearance, AppearanceField, AppearancePaths, BackgroundPreview, CursorChange, FontChange,
    IconChange, NoAnimations, WallpaperOrigin, revision, store,
};
use crate::ActionError;
use crowbar_theme::store::{AppearanceLock, HistoryPlan, HistoryValues, SavedAppearance};
use serde::{Deserialize, Serialize};
use std::io;

mod lookup;
mod review;
pub use review::UndoValue;
pub(crate) use review::history_label;

pub(crate) use lookup::HISTORY_PAGE_SIZE;
pub use lookup::{AppearanceHistoryArgs, HistoryLookup, HistoryPage, LookupStatus, history};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppearancePinArgs {
    pub revision: u64,
    #[serde(
        default,
        deserialize_with = "crate::settings_store::deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub expected_revision: Option<u64>,
    #[serde(default)]
    pub remove: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinResult {
    pub revision: u64,
    pub pinned: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryTargetArgs {
    pub revision: u64,
    #[serde(
        default,
        deserialize_with = "crate::settings_store::deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub expected_revision: Option<u64>,
}

pub type AppearanceRestoreArgs = HistoryTargetArgs;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemovalResult {
    pub removed_revision: u64,
    pub revision: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", try_from = "String")]
pub enum Overlap {
    Keep,
    Replace,
}

impl TryFrom<String> for Overlap {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        match value.as_str() {
            "keep" => Ok(Self::Keep),
            "replace" => Ok(Self::Replace),
            _ => Err("Choose keep or replace for later edits."),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeUndoArgs {
    #[serde(
        default,
        deserialize_with = "crate::settings_store::deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub revision: Option<u64>,
    #[serde(
        default,
        deserialize_with = "crate::settings_store::deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub expected_revision: Option<u64>,
    #[serde(
        default,
        deserialize_with = "crate::settings_store::deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub overlap: Option<Overlap>,
    #[serde(default)]
    pub agent: bool,
    #[serde(default)]
    pub review: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HistoryStatus {
    Applied,
    Unchanged,
    NeedsDecision,
    Review,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryResult {
    pub status: HistoryStatus,
    pub source_revision: u64,
    pub source_from_agent: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<UndoValue>,
    #[serde(flatten)]
    pub appearance: Appearance,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub applications: Option<AppReport>,
    pub fields: Vec<AppearanceField>,
    pub conflicts: Vec<AppearanceField>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accent_changes: Vec<AccentChange>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accent_conflicts: Vec<AccentChange>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub font_changes: Vec<FontChange>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub font_conflicts: Vec<FontChange>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub icon_changes: Vec<IconChange>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub icon_conflicts: Vec<IconChange>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cursor_changes: Vec<CursorChange>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cursor_conflicts: Vec<CursorChange>,
    pub warnings: Vec<String>,
}

fn error(err: io::Error) -> ActionError {
    match err.kind() {
        io::ErrorKind::NotFound => ActionError::invalid_input("That appearance revision is not retained."),
        io::ErrorKind::InvalidInput => ActionError::invalid_input(err.to_string()),
        _ => revision::store_error(err),
    }
}

fn valid_revision(number: u64) -> Result<(), ActionError> {
    if number == 0 {
        return Err(ActionError::invalid_input("Choose a saved revision starting at 1."));
    }
    Ok(())
}

/// A local sample with the saved colors and eligible installed artwork.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryScene {
    pub name: String,
    pub colors: crowbar_theme::ThemeColors,
    pub dark: bool,
    pub in_catalog: bool,
    pub picture_available: bool,
    pub artwork: Option<BackgroundPreview>,
}

pub(super) fn builtin_available(asset: &std::path::Path) -> bool {
    use crowbar_theme::images;
    images::read(asset).is_ok_and(|bytes| images::validate(&bytes).is_ok())
}

/// Inspect the saved assets, even when the original design has left the catalog.
pub fn history_scene(paths: &AppearancePaths, revision: u64) -> Result<HistoryScene, ActionError> {
    valid_revision(revision)?;
    let store = paths.theme_store();
    let saved = store.history_choice(revision).map_err(error)?;
    let active = saved.active_without_path();
    let catalog = store
        .get_theme(saved.theme_id())
        .filter(|theme| saved.matches_theme(theme));
    let installed = catalog.as_ref().filter(|theme| !active.studio && theme.builtin);
    let (picture_available, artwork) = match saved.wallpaper_bytes(&store) {
        Err(_) => (false, None),
        Ok(Some(bytes)) => {
            let image = match (installed, saved.wallpaper_info(), &active.background) {
                (Some(theme), Some(info), Some(name))
                    if info.origin == WallpaperOrigin::Bundled
                        && active.background_revision.as_ref() == Some(&info.revision)
                        && theme.backgrounds.contains(name) =>
                {
                    BackgroundPreview::stored(&bytes).ok()
                }
                _ => None,
            };
            (true, image)
        }
        Ok(None) => {
            let path = store.wallpaper_path(saved.preferences().wallpaper);
            if installed.is_some() {
                let image = BackgroundPreview::file(&path).ok();
                (image.is_some(), image)
            } else {
                (builtin_available(&path), None)
            }
        }
    };
    Ok(HistoryScene {
        name: active.theme_name,
        colors: active.colors,
        dark: active.studio || active.appearance.is_dark(),
        in_catalog: catalog.is_some(),
        picture_available,
        artwork,
    })
}

/// Retain a revision past the recent window or release an existing pin.
pub fn pin(paths: &AppearancePaths, args: &AppearancePinArgs) -> Result<PinResult, ActionError> {
    valid_revision(args.revision)?;
    let mut lock = writer(paths, args.expected_revision)?;
    lock.set_pinned(args.revision, !args.remove).map_err(error)?;
    Ok(PinResult {
        revision: args.revision,
        pinned: !args.remove,
    })
}

fn writer(paths: &AppearancePaths, expected: Option<u64>) -> Result<AppearanceLock, ActionError> {
    if let Some(value) = expected {
        valid_revision(value)?;
    }
    revision::lock_at(paths, expected)
}

/// Remove one unpinned prior choice while keeping the active desktop.
pub fn remove_history(paths: &AppearancePaths, args: &HistoryTargetArgs) -> Result<RemovalResult, ActionError> {
    valid_revision(args.revision)?;
    let mut lock = writer(paths, args.expected_revision)?;
    lock.remove_history(args.revision).map_err(error)?;
    Ok(RemovalResult {
        removed_revision: args.revision,
        revision: lock.current().revision(),
    })
}

/// Make a retained design, its wallpaper and preferences current again.
pub fn restore(paths: &AppearancePaths, args: &AppearanceRestoreArgs) -> Result<HistoryResult, ActionError> {
    valid_revision(args.revision)?;
    let lock = writer(paths, args.expected_revision)?;
    let plan = lock.prepare_restore(args.revision).map_err(error)?;
    apply(paths, lock, args.revision, plan)
}

/// Undo one change. A decision about later edits must name both the source
/// and the revision that was current when the overlaps were presented.
pub fn undo(paths: &AppearancePaths, args: &ThemeUndoArgs) -> Result<HistoryResult, ActionError> {
    if let Some(value) = args.revision {
        valid_revision(value)?;
    }
    if let Some(value) = args.expected_revision {
        valid_revision(value)?;
    }
    if args.agent && (args.revision.is_none() || args.expected_revision.is_none()) {
        return Err(ActionError::invalid_input(
            "Choose an Agent edit and the current revision from appearance history.",
        ));
    }
    if args.review {
        let source = args
            .revision
            .ok_or_else(|| ActionError::invalid_input("Choose a revision to review."))?;
        if args.overlap.is_some() {
            return Err(ActionError::invalid_input(
                "Review the edit before deciding how to handle overlaps.",
            ));
        }
        let (current, plan) = paths.theme_store().review_undo(source).map_err(error)?;
        revision::check_revision(&current, args.expected_revision)?;
        args.check_source(&plan)?;
        return Ok(HistoryResult::review(paths, &current, source, &plan));
    }
    if args.overlap.is_some() && (args.revision.is_none() || args.expected_revision.is_none()) {
        return Err(ActionError::invalid_input(
            "To decide an overlap, supply the change's revision and the current revision you reviewed.",
        ));
    }
    let lock = writer(paths, args.expected_revision)?;
    let source = args.revision.unwrap_or_else(|| lock.current().revision());
    if source == 0 {
        return Err(ActionError::invalid_input("There is no saved appearance to undo."));
    }
    let plan = match (args.overlap, args.expected_revision) {
        (Some(Overlap::Replace), Some(reviewed)) => lock.prepare_undo_including_conflicts(source, reviewed),
        _ => lock.prepare_undo(source),
    }
    .map_err(error)?;
    args.check_source(&plan)?;
    if args.overlap.is_none() && !plan.conflicts().is_empty() {
        return Ok(HistoryResult::review(paths, lock.current(), source, &plan));
    }
    apply(paths, lock, source, plan)
}

impl ThemeUndoArgs {
    fn check_source(&self, plan: &HistoryPlan) -> Result<(), ActionError> {
        if self.agent && !plan.source_from_agent() {
            return Err(ActionError::invalid_input(
                "That revision is not marked as an Agent edit.",
            ));
        }
        Ok(())
    }
}

impl HistoryResult {
    fn planned(paths: &AppearancePaths, current: &SavedAppearance, source_revision: u64, plan: &HistoryPlan) -> Self {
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
}

fn apply(
    paths: &AppearancePaths,
    mut lock: AppearanceLock,
    source_revision: u64,
    plan: HistoryPlan,
) -> Result<HistoryResult, ActionError> {
    let mut result = HistoryResult::planned(paths, lock.current(), source_revision, &plan);
    if result.fields.is_empty() {
        return Ok(result);
    }
    let store = paths.theme_store();
    for wallpaper in plan.builtin_wallpapers(lock.current()) {
        if !builtin_available(&store.wallpaper_path(wallpaper)) {
            return Err(ActionError::unavailable(format!(
                "{} is missing or damaged. Repair it before applying this change.",
                wallpaper.label()
            )));
        }
    }
    let before = lock.current().effective_colors();
    store::with_motion(&NoAnimations, plan.reduced_motion(), || lock.apply_history(plan))?;
    result.status = HistoryStatus::Applied;
    result.appearance = Appearance::from_saved(lock.current(), &store);
    if result.fields.iter().any(|f| {
        matches!(
            f,
            AppearanceField::Theme | AppearanceField::Studio | AppearanceField::Accent | AppearanceField::HighContrast
        )
    }) {
        let changed = before != lock.current().effective_colors();
        let report = super::projection::project(paths, lock, changed);
        result.warnings.extend(report.warning());
        result.warnings.extend(report.restart_notice());
        result.applications = Some(report);
    }
    Ok(result)
}
