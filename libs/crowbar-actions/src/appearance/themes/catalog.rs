// SPDX-License-Identifier: MIT

use super::{
    AppearanceError, AppearanceField, AppearancePaths, Background, PreparedTheme, finish, load_for_edit, revision,
};
use crate::ActionError;
use crowbar_theme::{Appearance, Theme, ThemeColors, ThemeStore, images};
use rustix::fs::{CWD, RenameFlags, renameat_with};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};
use tempfile::TempDir;

fn staging(store: &ThemeStore) -> Result<TempDir, ActionError> {
    let dir = store.user_themes_dir();
    crowbar_fs::refuse_symlink_ancestors(&dir)
        .and_then(|()| crowbar_fs::ensure_dir(&dir, 0o700))
        .and_then(|()| {
            tempfile::Builder::new()
                .prefix(".theme-")
                .permissions(fs::Permissions::from_mode(0o700))
                .tempdir_in(dir)
        })
        .map_err(|e| ActionError::io(format!("Could not prepare the theme directory: {e}")))
}

fn move_folder<T>(
    staging: TempDir,
    from: &Path,
    to: &Path,
    publish: impl FnOnce() -> Result<T, AppearanceError>,
) -> Result<T, AppearanceError> {
    let rename = |a: &Path, b: &Path| renameat_with(CWD, a, CWD, b, RenameFlags::NOREPLACE);
    rename(from, to).map_err(|e| ActionError::io(format!("Could not move the theme: {e}")))?;
    let result = publish();
    if let Err(error) = &result
        && let Err(restore) = rename(to, from)
    {
        let _ = staging.keep();
        return Err(ActionError::io(format!("{error} Could not restore the theme folder: {restore}")).into());
    }
    result
}

/// Create a personal design without replacing another entry. When activating
/// it, check the selection from before any images were copied.
pub fn save_custom_theme(
    paths: &AppearancePaths,
    name: &str,
    colors: ThemeColors,
    mode: Appearance,
    sources: &[PathBuf],
    apply: bool,
) -> Result<Theme, AppearanceError> {
    let store = paths.theme_store();
    let start = apply.then(|| load_for_edit(paths)).transpose()?;
    let staging = staging(&store)?;
    let scratch = ThemeStore::new(staging.path().to_owned(), store.system_dir().to_owned());
    let mut theme = scratch
        .save_custom_theme(name, colors, mode, sources)
        .map_err(ActionError::io)?;
    let source = scratch.user_themes_dir().join(&theme.id);
    let target = store.user_themes_dir().join(&theme.id);
    let mut background = None;
    for (index, image) in theme.backgrounds.iter().enumerate() {
        if apply && index == 0 {
            let mut first = Background::stage(&scratch, &theme, image.clone())?;
            first.source = target.join("backgrounds").join(image);
            background = Some(first);
        } else {
            images::load(&source.join("backgrounds").join(image)).map_err(ActionError::invalid_input)?;
        }
    }
    theme.root_dir = Some(target.clone());
    let lock = revision::lock(paths)?;
    if store.get_theme(&theme.id).is_some() || target.symlink_metadata().is_ok() {
        return Err(ActionError::conflict("That theme name is already used. Choose another name.").into());
    }
    if let Some((expected, _)) = start {
        let (current, before) = revision::read_locked(paths)?;
        let choice = PreparedTheme {
            expected,
            theme: theme.clone(),
            background,
        };
        let active = move_folder(staging, &source, &target, || choice.commit_locked(paths, &current))?;
        finish(paths, lock, &before, active)?;
    } else {
        move_folder(staging, &source, &target, || Ok(()))?;
    }
    Ok(theme)
}

/// Remove a personal design. An active override gives way to the system
/// design with the same ID, or to the default if that ID is personal only.
pub fn delete_custom_theme(paths: &AppearancePaths, id: &str) -> Result<(), AppearanceError> {
    let store = paths.theme_store();
    let folder = store.user_themes_dir().join(id);
    let target = store
        .get_theme(id)
        .filter(|theme| !theme.builtin && theme.root_dir.as_ref() == Some(&folder))
        .ok_or_else(|| ActionError::invalid_input("Choose an installed custom theme."))?;
    let (expected, active) = load_for_edit(paths)?;
    let replacement = if active.theme_id == id {
        let theme = store
            .installed_theme(id)
            .or_else(|| store.get_theme("nullkeel-dark"))
            .ok_or_else(|| ActionError::invalid_input("Default theme missing."))?;
        Some(PreparedTheme::prepare(&store, expected, active, theme, None, false)?)
    } else {
        None
    };
    let lock = revision::lock(paths)?;
    let (current, before) = revision::read_locked(paths)?;
    if store.get_theme(id).as_ref() != Some(&target) || (current.theme_id() == id) != replacement.is_some() {
        return Err(AppearanceError::Conflict {
            fields: vec![AppearanceField::Theme],
            latest: Box::new(current),
        });
    }
    if let Some(replacement) = replacement {
        crowbar_fs::refuse_symlink_ancestors(&folder).map_err(|e| ActionError::io(e.to_string()))?;
        let staging = staging(&store)?;
        let pending = staging.path().join(id);
        let active = move_folder(staging, &folder, &pending, || {
            replacement.commit_locked(paths, &current)
        })?;
        finish(paths, lock, &before, active)?;
    } else {
        store.delete_custom_theme(id).map_err(ActionError::io)?;
    }
    Ok(())
}
