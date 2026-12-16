// SPDX-License-Identifier: MIT

use super::{
    AppearanceError, AppearanceField, AppearancePaths, Background, PreparedTheme, applied, finish, load_for_edit,
    revision,
};
use crate::{
    ActionError,
    appearance::{
        SaveResult,
        drafts::Draft,
        pictures::{PictureFile, read_background},
    },
};
use crowbar_theme::{Appearance, Theme, ThemeColors, ThemeStore, artwork, images};
use rustix::fs::{CWD, RenameFlags, renameat_with};
use sha2::{Digest, Sha256};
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
) -> Result<(T, TempDir), AppearanceError> {
    let rename = |a: &Path, b: &Path| renameat_with(CWD, a, CWD, b, RenameFlags::NOREPLACE);
    rename(from, to).map_err(|e| ActionError::io(format!("Could not move the theme: {e}")))?;
    let result = publish();
    if let Err(error) = &result
        && let Err(restore) = rename(to, from)
    {
        let _ = staging.keep();
        return Err(ActionError::io(format!("{error} Could not restore the theme folder: {restore}")).into());
    }
    result.map(|published| (published, staging))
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
    let design = PersonalDesign::prepare(paths, name, colors, mode, sources, None, apply)?;
    let (theme, saved) = design.commit(paths, None, |_| Ok(()))?;
    if let Some(result) = saved {
        applied(result)?;
    }
    Ok(theme)
}

pub(in crate::appearance) fn save_reviewed_design(
    paths: &AppearancePaths,
    name: &str,
    draft: &Draft,
    sources: &[PathBuf],
    credits: Option<&str>,
    apply_at: Option<u64>,
    verify: impl FnOnce(&[(PathBuf, [u8; 32])]) -> Result<(), ActionError>,
) -> Result<(Theme, Option<SaveResult>), AppearanceError> {
    let design = PersonalDesign::prepare(
        paths,
        name,
        draft.colors(),
        draft.variant,
        sources,
        credits,
        apply_at.is_some(),
    )?;
    design.commit(paths, apply_at, verify)
}

struct PersonalDesign {
    staging: TempDir,
    theme: Theme,
    images: Vec<(PathBuf, [u8; 32])>,
    selection: Option<(super::AppearanceRevision, Option<Background>)>,
}

impl PersonalDesign {
    fn prepare(
        paths: &AppearancePaths,
        name: &str,
        colors: ThemeColors,
        mode: Appearance,
        sources: &[PathBuf],
        credits: Option<&str>,
        apply: bool,
    ) -> Result<Self, AppearanceError> {
        let store = paths.theme_store();
        let start = apply.then(|| load_for_edit(paths)).transpose()?.map(|pair| pair.0);
        let staging = staging(&store)?;
        let scratch = ThemeStore::new(staging.path().to_owned(), store.system_dir().to_owned());
        let theme = scratch
            .save_custom_theme_with_credits(name, colors, mode, sources, credits)
            .map_err(ActionError::io)?;
        let source = scratch.user_themes_dir().join(&theme.id);
        let target = store.user_themes_dir().join(&theme.id);
        let mut background = None;
        let mut images = Vec::new();
        for (index, image) in theme.backgrounds.iter().enumerate() {
            if index == 0 && start.as_ref().is_some_and(|rev| !rev.choice().wallpaper_pinned()) {
                let mut first = Background::stage(&scratch, &theme, image.clone())?;
                images.push((first.source.clone(), first.digest));
                first.source = target.join("backgrounds").join(image);
                background = Some(first);
            } else {
                let path = source.join("backgrounds").join(image);
                let bytes = read_background(&path).map_err(ActionError::invalid_input)?;
                if artwork::is_recipe(&path) {
                    artwork::Recipe::decode(&bytes).map_err(ActionError::invalid_input)?;
                } else {
                    images::validate(&bytes).map_err(ActionError::invalid_input)?;
                }
                images.push((path, Sha256::digest(&bytes).into()));
            }
        }

        Ok(Self {
            staging,
            theme,
            images,
            selection: start.map(|expected| (expected, background)),
        })
    }

    fn commit(
        self,
        paths: &AppearancePaths,
        apply_at: Option<u64>,
        verify: impl FnOnce(&[(PathBuf, [u8; 32])]) -> Result<(), ActionError>,
    ) -> Result<(Theme, Option<SaveResult>), AppearanceError> {
        let Self {
            staging,
            mut theme,
            images,
            selection,
        } = self;
        let store = paths.theme_store();
        let scratch = ThemeStore::new(staging.path().to_owned(), store.system_dir().to_owned());
        let source = scratch.user_themes_dir().join(&theme.id);
        let target = store.user_themes_dir().join(&theme.id);
        let mut lock = revision::lock_at(paths, apply_at)?;
        verify(&images)?;
        if store.get_theme(&theme.id).is_some() || target.symlink_metadata().is_ok() {
            return Err(ActionError::conflict("Name already used.").into());
        }
        if scratch.get_theme(&theme.id).as_ref() != Some(&theme)
            || !images.iter().all(|(path, digest)| {
                read_background(path).is_ok_and(|bytes| <[u8; 32]>::from(Sha256::digest(bytes)) == *digest)
            })
        {
            return Err(ActionError::conflict("The design changed while saving. Review it and try again.").into());
        }
        theme.root_dir = Some(target.clone());
        if let Some((expected, background)) = selection {
            let (current, before) = revision::read_locked(paths, &lock);
            if apply_at.is_some() {
                let saved = current.choice();
                let mut edits = saved.personalization().draft();
                edits.values.set_typography(&theme, saved.typography());
                edits.values.set_icons(&theme, saved.icons());
                edits.values.set_cursor(&theme, saved.cursor());
                edits.values.set_accent(&theme, None);
                current.stage_edits(&mut lock, &current, Some(&edits))?;
            }
            let choice = PreparedTheme {
                selection: if expected.choice().wallpaper_pinned() {
                    super::Selection::KeepPhoto
                } else {
                    super::Selection::Theme
                },
                expected,
                theme: theme.clone(),
                background,
            };
            move_folder(staging, &source, &target, || {
                choice.commit_locked(paths, &current, &mut lock)
            })?;
            return Ok((theme, Some(finish(paths, lock, &before))));
        }
        move_folder(staging, &source, &target, || Ok(()))?;
        Ok((theme, None))
    }
}

/// Remove a personal design. An active override gives way to the system
/// design with the same ID, or to the default if that ID is personal only.
pub fn delete_custom_theme(paths: &AppearancePaths, id: &str) -> Result<(), AppearanceError> {
    delete_reviewed_theme(paths, review_theme_removal(paths, id)?)
}

/// A personal design and the exact desktop replacement prepared before confirmation.
pub struct ThemeRemoval {
    target: Theme,
    artwork: Vec<Option<[u8; 32]>>,
    replacement: Option<PreparedTheme>,
}

impl ThemeRemoval {
    pub fn name(&self) -> &str {
        &self.target.name
    }

    pub fn replacement_name(&self) -> Option<&str> {
        self.replacement
            .as_ref()
            .map(|replacement| replacement.theme.name.as_str())
    }
}

fn personal_artwork(folder: &Path, theme: &Theme) -> Result<Vec<Option<[u8; 32]>>, ActionError> {
    crowbar_fs::refuse_symlink_ancestors(folder).map_err(revision::store_error)?;
    theme
        .backgrounds
        .iter()
        .map(|name| {
            let path = Path::new("backgrounds").join(name);
            match PictureFile::open(folder, &path).and_then(|file| file.read()) {
                Ok(bytes) => Ok(Some(Sha256::digest(bytes).into())),
                Err(crowbar_fs::ReadError::NotFound(_)) => Ok(None),
                Err(_) => Err(ActionError::io("Could not verify this theme’s wallpapers.")),
            }
        })
        .collect()
}

fn selected(choice: &super::AppearanceRevision, id: &str) -> bool {
    choice.theme_id() == id && choice.choice().personal_theme()
}

/// Find the design and prepare its replacement without modifying the catalog.
pub fn review_theme_removal(paths: &AppearancePaths, id: &str) -> Result<ThemeRemoval, AppearanceError> {
    let store = paths.theme_store();
    let folder = store.user_themes_dir().join(id);
    let target = store
        .get_theme(id)
        .filter(|theme| !theme.builtin && theme.root_dir.as_ref() == Some(&folder))
        .ok_or_else(|| ActionError::invalid_input("Choose an installed custom theme."))?;
    let (expected, _) = load_for_edit(paths)?;
    let replacement = if selected(&expected, id) {
        let theme = store
            .installed_theme(id)
            .or_else(|| store.get_theme("nullkeel-dark"))
            .ok_or_else(|| ActionError::invalid_input("Default theme missing."))?;
        Some(PreparedTheme::prepare(
            &store,
            expected,
            theme,
            None,
            super::Selection::Theme,
        )?)
    } else {
        None
    };
    let artwork = personal_artwork(&folder, &target)?;
    Ok(ThemeRemoval {
        target,
        artwork,
        replacement,
    })
}

/// Delete the reviewed design only if its identity and effect on the desktop still match.
pub fn delete_reviewed_theme(paths: &AppearancePaths, removal: ThemeRemoval) -> Result<(), AppearanceError> {
    let ThemeRemoval {
        target,
        artwork,
        replacement,
    } = removal;
    let id = target.id.as_str();
    let store = paths.theme_store();
    let folder = store.user_themes_dir().join(id);
    let mut lock = revision::lock(paths)?;
    let (current, before) = revision::read_locked(paths, &lock);
    if store.get_theme(id).as_ref() != Some(&target)
        || selected(&current, id) != replacement.is_some()
        || personal_artwork(&folder, &target).as_ref().ok() != Some(&artwork)
    {
        return Err(AppearanceError::Conflict {
            fields: vec![AppearanceField::Theme],
            latest: Box::new(current),
        });
    }
    if let Some(replacement) = replacement {
        let staging = staging(&store)?;
        let pending = staging.path().join(id);
        let ((), removed) = move_folder(staging, &folder, &pending, || {
            replacement.commit_locked(paths, &current, &mut lock)
        })?;
        let applied = applied(finish(paths, lock, &before));
        if let Err(error) = removed.close() {
            let status = applied
                .err()
                .map_or_else(|| "Theme removed.".to_owned(), |e| e.to_string());
            return Err(ActionError::io(format!("{status} Some personal files could not be deleted: {error}")).into());
        }
        applied?;
    } else {
        lock.delete_custom_theme(id).map_err(ActionError::io)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staged_edits_to_the_manifest_or_a_secondary_image_prevent_installation() {
        let root = tempfile::tempdir().unwrap();
        let paths = AppearancePaths::in_dir(root.path().join("config"), root.path().join("system"));
        let image = root.path().join("scene.png");
        let png = crate::appearance::tests::ONE_BLUE_PIXEL_PNG;
        fs::write(&image, png).unwrap();
        for (apply, file) in [
            (false, "theme.json"),
            (false, "backgrounds/scene.png"),
            (true, "backgrounds/scene-2.png"),
        ] {
            let design = PersonalDesign::prepare(
                &paths,
                "Study",
                crowbar_theme::builtin::nord().colors,
                Appearance::Dark,
                &[image.clone(), image.clone()],
                None,
                apply,
            )
            .unwrap();
            fs::write(design.theme.root_dir.as_ref().unwrap().join(file), b"damaged").unwrap();
            let error = design.commit(&paths, None, |_| Ok(())).unwrap_err();
            assert_eq!(error.kind(), crate::ErrorKind::Conflict, "{file}");
            assert!(!paths.theme_store().user_themes_dir().join("study").exists());
            assert!(!paths.theme_store().active_path().exists());
        }
    }
}
