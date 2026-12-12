// SPDX-License-Identifier: MIT

use super::types::{
    APPEARANCE_SCHEMA_VERSION, Appearance, AppearancePaths, AppearancePreferences, AppearanceSetArgs, Motion,
    NoAnimations, SaveResult,
};
use crate::error::ActionError;
use crate::settings_store::{self, StoreSpec};
use crowbar_theme::{ActiveTheme, ThemeStore};
use std::fs::{self, OpenOptions};
use std::path::Path;

const APPEARANCE_SPEC: StoreSpec = StoreSpec {
    title: "Preferences",
    noun: "preferences",
    temp_prefix: "appearance",
    max_bytes: 65_536,
    expected_schema: APPEARANCE_SCHEMA_VERSION,
    write_denied_hint: Some("Restore write permission for your account, then choose Save changes again."),
    save_failed_hint: Some("Check available space and write access, then try Save changes again."),
    lock_conflict_msg: "Another settings save is in progress. Try again.",
};

/// Load the raw schema-1 `appearance.json` preferences, returning `Ok(None)`
/// when the file does not exist yet.
pub fn load_preferences(paths: &AppearancePaths) -> Result<Option<AppearancePreferences>, ActionError> {
    settings_store::load_bounded_json(
        &APPEARANCE_SPEC,
        &paths.appearance_path(),
        |prefs: &AppearancePreferences| prefs.schema_version,
        |_| Ok(()),
    )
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
    let clear_custom_wallpaper = args.wallpaper.is_some();
    let theme_sync = ThemeSyncMode::for_edit(args.theme.is_some() || clear_custom_wallpaper, args.studio.is_some());
    commit_preferences(
        paths,
        None,
        |current| {
            let mut next = current.cloned().unwrap_or_default();
            if let Some(theme) = args.theme {
                next.theme = theme;
            }
            if let Some(wallpaper) = args.wallpaper {
                next.wallpaper = wallpaper;
            }
            if let Some(studio) = args.studio {
                next.studio = studio;
            }
            if let Some(reduced_motion) = args.reduced_motion {
                next.reduced_motion = reduced_motion;
            }
            next
        },
        clear_custom_wallpaper,
        theme_sync,
        motion,
    )
}

/// An explicit built-in choice can replace an installed theme even when
/// the saved appearance category and wallpaper name stay the same.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BuiltinSelection {
    #[default]
    Unchanged,
    Theme,
    Wallpaper,
}

/// Save a complete [`AppearancePreferences`] draft with optimistic concurrency
/// checking against `expected` (used by Studio Settings' explicit Save/Undo).
pub fn save_checked(
    paths: &AppearancePaths,
    draft: &AppearancePreferences,
    expected: &Option<AppearancePreferences>,
    selection: BuiltinSelection,
    motion: &(impl Motion + ?Sized),
) -> Result<SaveResult, ActionError> {
    if draft.schema_version != APPEARANCE_SCHEMA_VERSION {
        return Err(ActionError::invalid_input("Unsupported settings version."));
    }
    let theme_sync = match expected {
        Some(saved) => ThemeSyncMode::for_edit(
            selection != BuiltinSelection::Unchanged
                || saved.theme != draft.theme
                || saved.wallpaper != draft.wallpaper,
            saved.studio != draft.studio,
        ),
        None => ThemeSyncMode::ApplyBuiltin,
    };
    commit_preferences(
        paths,
        Some(expected),
        |_| draft.clone(),
        selection == BuiltinSelection::Wallpaper,
        theme_sync,
        motion,
    )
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

fn commit_preferences<F>(
    paths: &AppearancePaths,
    expected: Option<&Option<AppearancePreferences>>,
    build_next: F,
    clear_custom_wallpaper: bool,
    theme_sync: ThemeSyncMode,
    motion: &(impl Motion + ?Sized),
) -> Result<SaveResult, ActionError>
where
    F: FnOnce(Option<&AppearancePreferences>) -> AppearancePreferences,
{
    let parent = paths.config_dir();
    let appearance_path = paths.appearance_path();
    let _lock = settings_store::open_and_acquire_lock(&APPEARANCE_SPEC, parent, &parent.join("appearance.lock"))?;

    let current = load_preferences(paths)?;
    if let Some(expected) = expected
        && &current != expected
    {
        return Err(ActionError::conflict(
            "Preferences changed in another window. Use Reload saved, then make your changes again.",
        ));
    }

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

    let draft = build_next(current.as_ref());
    if draft.schema_version != APPEARANCE_SCHEMA_VERSION {
        return Err(ActionError::invalid_input("Unsupported settings version."));
    }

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

    let mut custom_wallpaper_warning = None;
    if clear_custom_wallpaper {
        let wallpaper_path = paths.custom_wallpaper_path();
        match fs::remove_file(&wallpaper_path) {
            Ok(()) => {
                let _ = crowbar_fs::sync_parent_dir(&appearance_path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                custom_wallpaper_warning = Some(format!(
                    "Appearance saved, but the custom wallpaper could not be cleared: {error}."
                ));
            }
        }
    }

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
    let custom_wallpaper = paths.custom_wallpaper_path().is_file();

    Ok(SaveResult {
        appearance: Appearance::from_preferences(&draft, custom_wallpaper),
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
