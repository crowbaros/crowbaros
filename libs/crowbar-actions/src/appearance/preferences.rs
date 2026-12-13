// SPDX-License-Identifier: MIT

use super::revision::{AppearanceError, AppearanceField, AppearanceRevision, lock, read_locked};
use super::store::{SaveResult, saved, with_motion};
use super::types::{
    APPEARANCE_SCHEMA_VERSION, Appearance, AppearanceEdits, AppearancePaths, AppearancePreferences, AppearanceSetArgs,
    Motion, NoAnimations,
};
use crate::error::ActionError;
use crowbar_theme::store::{AppearanceLock, WallpaperEdit};

/// Apply a partial appearance update (`appearance set`) using CrowbarOS's
/// default [`NoAnimations`] motion adapter.
pub fn set(paths: &AppearancePaths, args: &AppearanceSetArgs) -> Result<Appearance, ActionError> {
    set_with_motion(paths, args, &NoAnimations).map(|r| r.appearance)
}

/// Apply a partial appearance update (`appearance set`) with an explicit
/// [`Motion`] adapter.
pub fn set_with_motion(
    paths: &AppearancePaths,
    args: &AppearanceSetArgs,
    motion: &(impl Motion + ?Sized),
) -> Result<SaveResult, ActionError> {
    if args.is_empty() {
        return Err(ActionError::invalid_input(
            "Provide at least one setting to change: theme, wallpaper, studio, or reduced_motion.",
        ));
    }
    if args.theme.is_some() && args.wallpaper.is_none() {
        let (expected, _) = super::load_for_edit(paths)?;
        return save_changes(paths, &expected, args.clone(), motion)
            .map_err(|error| ActionError::new(error.kind(), error.to_string()));
    }
    commit_preferences(paths, lock(paths)?, args, motion)
}

impl AppearanceEdits {
    /// A wallpaper-only edit keeps a built-in theme. It replaces a catalog
    /// theme that the built-in picker cannot represent.
    pub fn targets_theme(self, initial: &AppearanceRevision, latest: &AppearanceRevision) -> bool {
        self.theme || (self.wallpaper && (!initial.uses_builtin_theme() || !latest.uses_builtin_theme()))
    }
}

/// Merge a draft against its starting revision. An explicit choice can
/// replace a catalog entry even if the built-in preference does not change.
pub fn save_checked(
    paths: &AppearancePaths,
    draft: &AppearancePreferences,
    expected: &AppearanceRevision,
    selection: AppearanceEdits,
    motion: &(impl Motion + ?Sized),
) -> Result<SaveResult, AppearanceError> {
    if draft.schema_version != APPEARANCE_SCHEMA_VERSION {
        return Err(ActionError::invalid_input("Unsupported settings version.").into());
    }
    let base = expected.preferences();
    let selected = AppearanceEdits {
        theme: base.theme != draft.theme || selection.theme,
        wallpaper: base.wallpaper != draft.wallpaper || selection.wallpaper,
        studio: base.studio != draft.studio || selection.studio,
        reduced_motion: base.reduced_motion != draft.reduced_motion || selection.reduced_motion,
    };
    let changes = AppearanceSetArgs {
        theme: selected.theme.then_some(draft.theme),
        wallpaper: selected.wallpaper.then_some(draft.wallpaper),
        studio: selected.studio.then_some(draft.studio),
        reduced_motion: selected.reduced_motion.then_some(draft.reduced_motion),
    };
    save_changes(paths, expected, changes, motion)
}

fn save_changes(
    paths: &AppearancePaths,
    expected: &AppearanceRevision,
    mut changes: AppearanceSetArgs,
    motion: &(impl Motion + ?Sized),
) -> Result<SaveResult, AppearanceError> {
    if let Some(preset) = changes.theme
        && changes.wallpaper.is_none()
        && !expected.choice().wallpaper_pinned()
        && !expected.choice().matches_theme(&preset.builtin())
        && let Some(name) = expected.choice().background_for(&preset.builtin())
    {
        let Some(wallpaper) = expected.choice().preset_wallpaper(preset) else {
            let edit = super::CatalogEdit {
                theme: &preset.builtin(),
                background: Some(name),
                digest: None,
                studio: changes.studio,
                reduced_motion: changes.reduced_motion,
            };
            return super::save_catalog_checked(paths, expected, edit, motion);
        };
        changes.wallpaper = Some(wallpaper);
    }
    let lock = lock(paths)?;
    let (current, _) = read_locked(paths, &lock);
    let selection = AppearanceEdits {
        theme: changes.theme.is_some(),
        wallpaper: changes.wallpaper.is_some(),
        ..Default::default()
    };
    let mut fields = Vec::new();
    if selection.targets_theme(expected, &current) {
        fields.push(AppearanceField::Theme);
    }
    if changes.wallpaper.is_some() {
        fields.push(AppearanceField::Wallpaper);
    }
    if changes.studio.is_some() {
        fields.push(AppearanceField::Studio);
    }
    if changes.reduced_motion.is_some() {
        fields.push(AppearanceField::ReducedMotion);
    }
    expected.check(&current, &fields)?;
    Ok(commit_preferences(paths, lock, &changes, motion)?)
}

fn commit_preferences(
    paths: &AppearancePaths,
    mut lock: AppearanceLock,
    changes: &AppearanceSetArgs,
    motion: &(impl Motion + ?Sized),
) -> Result<SaveResult, ActionError> {
    let current = lock.current().preferences();
    let remembered = changes.theme.and_then(|theme| lock.current().preset_wallpaper(theme));
    let draft = AppearancePreferences {
        theme: changes.theme.unwrap_or(current.theme),
        wallpaper: changes.wallpaper.or(remembered).unwrap_or(current.wallpaper),
        studio: changes.studio.unwrap_or(current.studio),
        reduced_motion: changes.reduced_motion.unwrap_or(current.reduced_motion),
        schema_version: APPEARANCE_SCHEMA_VERSION,
    };
    let selected = changes.theme.is_some() || changes.wallpaper.is_some();
    let picture = if changes.wallpaper.is_some() {
        WallpaperEdit::Restore
    } else {
        WallpaperEdit::Keep
    };
    let sync_apps = selected || changes.studio.is_some() || lock.current().revision() == 0;
    with_motion(motion, draft.reduced_motion, || {
        if selected {
            lock.commit_builtin(&draft, picture)
        } else {
            lock.commit(&draft, None, picture)
        }
    })?;
    Ok(saved(paths, lock, sync_apps.then_some(false)))
}
