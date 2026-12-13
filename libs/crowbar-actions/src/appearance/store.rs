// SPDX-License-Identifier: MIT

use super::types::{
    APPEARANCE_SCHEMA_VERSION, Appearance, AppearanceEdits, AppearancePaths, AppearancePreferences, AppearanceSetArgs,
    Motion, NoAnimations,
};
use crate::error::ActionError;
use crate::settings_store;
use crowbar_theme::{ActiveTheme, ThemeStore};
use std::fs::{self, OpenOptions};
use std::path::Path;

use super::revision::{
    APPEARANCE_SPEC, AppearanceError, AppearanceField, AppearanceRevision, load_preferences, lock, read_locked,
};

/// Result of a committed appearance change, including the synchronized
/// [`ActiveTheme`] and any non-fatal post-commit warnings.
#[derive(Clone, Debug)]
pub struct SaveResult {
    pub appearance: Appearance,
    pub revision: AppearanceRevision,
    pub active_theme: ActiveTheme,
    /// Set if preferences committed, but clearing `wallpaper.rgba` failed.
    pub custom_wallpaper_warning: Option<String>,
    /// Set if preferences committed, but syncing `current-theme.json`/Foot/GTK failed.
    pub theme_sync_warning: Option<String>,
}

/// Read the person's current appearance settings (`appearance get`).
///
/// Falls back to defaults when `appearance.json` has not been saved yet, and
/// rejects malformed or unknown-schema files with [`crate::error::ErrorKind::CorruptState`].
pub fn get(paths: &AppearancePaths) -> Result<Appearance, ActionError> {
    let prefs = load_preferences(paths)?.unwrap_or_default();
    let custom_wallpaper = paths.custom_wallpaper_path().is_file();
    Ok(Appearance::from_preferences(&prefs, custom_wallpaper))
}

/// Load the active [`ActiveTheme`] from `paths`'s `ThemeStore`.
pub fn load_active_theme(paths: &AppearancePaths) -> ActiveTheme {
    paths.theme_store().load_active()
}

/// Apply a partial appearance update (`appearance set`) using CrowbarOS's
/// default [`NoAnimations`] motion adapter.
pub fn set(paths: &AppearancePaths, args: &AppearanceSetArgs) -> Result<Appearance, ActionError> {
    set_with_motion(paths, args, &NoAnimations).map(|r| r.appearance)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ThemeSyncMode {
    /// Sync to the built-in theme and wallpaper in `draft`.
    ApplyBuiltin,
    /// Studio-only update: keep an active custom theme in `current-theme.json` if installed.
    PreserveCustomTheme,
    /// Reduced-motion-only update: leave `crowbar-theme` untouched if `current-theme.json` exists.
    SkipIfPresent,
}

impl ThemeSyncMode {
    fn for_edit(builtin_selected: bool, studio_changed: bool) -> Self {
        if builtin_selected {
            Self::ApplyBuiltin
        } else if studio_changed {
            Self::PreserveCustomTheme
        } else {
            Self::SkipIfPresent
        }
    }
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
    let _lock = lock(paths)?;
    let (current, _) = read_locked(paths)?;
    commit_preferences(paths, current.preferences(), args, motion)
}

impl AppearanceEdits {
    /// A wallpaper-only edit keeps a built-in theme. It replaces a catalog
    /// theme that the built-in picker cannot represent.
    pub fn targets_theme(self, initial: &AppearanceRevision, latest: &AppearanceRevision) -> bool {
        self.theme
            || (self.wallpaper
                && [initial, latest]
                    .iter()
                    .any(|rev| rev.theme_id() != rev.preferences().theme.theme_id()))
    }
}

/// Merge a draft against its starting revision. An explicit choice can
/// replace a catalog entry even if the schema-1 preference does not change.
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
    let _lock = lock(paths)?;
    let (current, _) = read_locked(paths)?;
    let mut fields = Vec::new();
    if selected.targets_theme(expected, &current) {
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
    Ok(commit_preferences(paths, current.preferences(), &changes, motion)?)
}

fn current_theme_is_up_to_date(current_theme_path: &Path, appearance_path: &Path) -> bool {
    let Ok(cur_mtime) = fs::metadata(current_theme_path).and_then(|m| m.modified()) else {
        return false;
    };
    match fs::metadata(appearance_path).and_then(|m| m.modified()) {
        Ok(app_mtime) => cur_mtime >= app_mtime,
        Err(_) => true,
    }
}

fn commit_preferences(
    paths: &AppearancePaths,
    current: &AppearancePreferences,
    changes: &AppearanceSetArgs,
    motion: &(impl Motion + ?Sized),
) -> Result<SaveResult, ActionError> {
    let parent = paths.config_dir();
    let appearance_path = paths.appearance_path();
    let clear_custom_wallpaper = changes.wallpaper.is_some();
    let theme_sync = ThemeSyncMode::for_edit(
        changes.theme.is_some() || clear_custom_wallpaper,
        changes.studio.is_some(),
    );
    let draft = AppearancePreferences {
        theme: changes.theme.unwrap_or(current.theme),
        wallpaper: changes.wallpaper.unwrap_or(current.wallpaper),
        studio: changes.studio.unwrap_or(current.studio),
        reduced_motion: changes.reduced_motion.unwrap_or(current.reduced_motion),
        schema_version: APPEARANCE_SCHEMA_VERSION,
    };

    // Snapshot before writing `appearance.json` so mtime freshness reflects pre-save state.
    let theme_store = paths.theme_store();
    let current_theme_up_to_date = current_theme_is_up_to_date(&theme_store.current_theme_path(), &appearance_path);
    let prior_custom_theme = if theme_sync == ThemeSyncMode::PreserveCustomTheme && current_theme_up_to_date {
        let existing = theme_store.load_active();
        theme_store
            .get_theme(&existing.theme_id)
            .map(|_| (existing.theme_id, existing.background))
    } else {
        None
    };

    let previous = motion.reduced().map_err(ActionError::unavailable)?;
    settings_store::commit_staged_json(
        &APPEARANCE_SPEC,
        parent,
        &appearance_path,
        &draft,
        || {
            if let Err(error) = motion.set_reduced(draft.reduced_motion) {
                return match motion.set_reduced(previous) {
                    Ok(()) => Err(ActionError::unavailable(error)),
                    Err(rollback) => Err(ActionError::unavailable(format!(
                        "{error} Could not restore desktop motion: {rollback}"
                    ))),
                };
            }
            Ok(())
        },
        |(), e| {
            let rollback = motion.set_reduced(previous);
            ActionError::io(match rollback {
                Ok(()) => format!("Could not save preferences; motion was restored: {e}"),
                Err(r) => format!("Could not save preferences ({e}); motion could not be restored ({r})."),
            })
        },
    )?;

    let custom_wallpaper_warning = if clear_custom_wallpaper {
        super::pictures::publish(paths, None)
            .err()
            .map(|e| format!("Appearance saved. {e}"))
    } else {
        None
    };

    let (active_theme, theme_sync_warning) = if theme_sync == ThemeSyncMode::SkipIfPresent && current_theme_up_to_date {
        match preserve_current_theme_mtime(&theme_store.current_theme_path(), &appearance_path) {
            Ok(()) => (theme_store.load_active(), None),
            Err(error) => (
                theme_store.load_active(),
                Some(format!(
                    "Appearance saved, but theme timestamp could not be updated: {error}"
                )),
            ),
        }
    } else {
        match sync_theme_store(&theme_store, &draft, prior_custom_theme) {
            Ok(active) => {
                super::ghostty::reload(paths);
                (active, None)
            }
            Err(error) => (
                theme_store.load_active(),
                Some(format!(
                    "Appearance saved, but theme files could not be synced: {error}"
                )),
            ),
        }
    };
    let (revision, _) = read_locked(paths)?;
    Ok(SaveResult {
        appearance: revision.legacy_appearance(),
        revision,
        active_theme,
        custom_wallpaper_warning,
        theme_sync_warning,
    })
}

fn preserve_current_theme_mtime(current_theme_path: &Path, appearance_path: &Path) -> Result<(), std::io::Error> {
    let target = fs::metadata(appearance_path)
        .and_then(|m| m.modified())
        .unwrap_or_else(|_| std::time::SystemTime::now())
        .max(std::time::SystemTime::now());
    let file = OpenOptions::new().write(true).open(current_theme_path)?;
    file.set_modified(target)
}

fn sync_theme_store(
    theme_store: &ThemeStore,
    draft: &AppearancePreferences,
    prior_custom_theme: Option<(String, Option<String>)>,
) -> Result<ActiveTheme, String> {
    if let Some((theme_id, background)) = prior_custom_theme {
        return theme_store.apply_theme(&theme_id, background.as_deref(), Some(draft.studio));
    }
    theme_store.apply_theme(
        draft.theme.theme_id(),
        Some(draft.wallpaper.background_filename()),
        Some(draft.studio),
    )
}
