// SPDX-License-Identifier: MIT

use super::{
    AppearanceError, AppearanceField, AppearancePaths, AppearanceRevision, PreparedTheme, SaveResult, Selection, Theme,
    WallpaperOrigin, finish, images, revision,
};
use crate::{
    ActionError,
    appearance::{Motion, store::with_motion},
};
use crowbar_theme::{preferences::Theme as Preset, store::WallpaperEdit};
use sha2::{Digest, Sha256};

/// All designs available to a local editor, including personal overrides.
pub fn theme_catalog(paths: &AppearancePaths) -> Vec<Theme> {
    paths.theme_store().list_themes()
}

/// A bounded local preview and the fingerprint of its source file.
pub struct BackgroundPreview {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub digest: [u8; 32],
}

fn explicit_preset(theme: &Theme) -> bool {
    theme.builtin && theme.root_dir.is_none() && *theme == Preset::from(theme.appearance).builtin()
}

/// Decode a catalog thumbnail away from the UI thread.
pub fn preview_background(
    paths: &AppearancePaths,
    theme: &Theme,
    name: &str,
) -> Result<BackgroundPreview, ActionError> {
    let store = paths.theme_store();
    if !theme.backgrounds.iter().any(|entry| entry == name)
        || (!explicit_preset(theme) && store.get_theme(&theme.id).as_ref() != Some(theme))
    {
        return Err(ActionError::conflict(
            "This theme changed. Review its backgrounds again.",
        ));
    }
    let source = store
        .resolve_background_path(theme, Some(name))
        .ok_or_else(|| ActionError::invalid_input("Theme background is missing."))?;
    let bytes = images::read(&source).map_err(ActionError::io)?;
    let digest = Sha256::digest(&bytes).into();
    let picture = images::thumbnail(bytes).map_err(ActionError::invalid_input)?;
    Ok(BackgroundPreview {
        width: picture.width(),
        height: picture.height(),
        rgba: picture.into_raw(),
        digest,
    })
}

/// Preview committed pixels or an explicit built-in wallpaper, independently of the catalog.
pub fn preview_wallpaper(
    paths: &AppearancePaths,
    revision: &AppearanceRevision,
    builtin: Option<crate::appearance::Wallpaper>,
) -> Result<BackgroundPreview, ActionError> {
    use crowbar_theme::store::{ShellAssetName, builtin_background_path};

    let stored = if builtin.is_none() {
        revision
            .choice()
            .wallpaper_bytes(&paths.theme_store())
            .map_err(revision::store_error)?
    } else {
        None
    };
    let (picture, digest) = if let Some(bytes) = stored {
        let digest = Sha256::digest(&bytes).into();
        let picture = images::wallpaper_thumbnail(&bytes).map_err(ActionError::corrupt_state)?;
        (picture, digest)
    } else {
        let wallpaper = builtin.unwrap_or(revision.preferences().wallpaper);
        let path = builtin_background_path(wallpaper.background_filename(), ShellAssetName::Shipped)
            .ok_or_else(|| ActionError::unavailable("Built-in wallpaper unavailable."))?;
        let bytes = images::read(&path).map_err(ActionError::io)?;
        let digest = Sha256::digest(&bytes).into();
        let picture = images::thumbnail(bytes).map_err(ActionError::invalid_input)?;
        (picture, digest)
    };
    Ok(BackgroundPreview {
        width: picture.width(),
        height: picture.height(),
        rgba: picture.into_raw(),
        digest,
    })
}

/// A local catalog draft with the switches the person edited. An omitted
/// background keeps a personal picture. An explicit one replaces it.
#[derive(Clone, Copy)]
pub struct CatalogEdit<'a> {
    pub theme: &'a Theme,
    pub background: Option<&'a str>,
    pub digest: Option<[u8; 32]>,
    pub studio: Option<bool>,
    pub reduced_motion: Option<bool>,
}

/// Check the draft and the previewed bundle, then publish the entire edit once.
pub fn save_catalog_checked(
    paths: &AppearancePaths,
    expected: &AppearanceRevision,
    edit: CatalogEdit<'_>,
    motion: &(impl Motion + ?Sized),
) -> Result<SaveResult, AppearanceError> {
    let store = paths.theme_store();
    let preset = edit.background.is_some() && explicit_preset(edit.theme);
    if !preset && store.get_theme(&edit.theme.id).as_ref() != Some(edit.theme) {
        return Err(ActionError::conflict("This theme changed. Review the catalog and choose it again.").into());
    }
    let keep_picture = edit.background.is_none()
        && expected
            .choice()
            .wallpaper_info()
            .is_some_and(|info| info.origin != WallpaperOrigin::Bundled);
    let prepared = if keep_picture {
        PreparedTheme {
            selection: Selection::Theme,
            expected: expected.clone(),
            theme: edit.theme.clone(),
            background: None,
        }
    } else {
        PreparedTheme::prepare(
            &store,
            expected.clone(),
            edit.theme.clone(),
            edit.background,
            Selection::Theme,
        )?
    };
    if edit
        .digest
        .is_some_and(|digest| prepared.background.as_ref().is_none_or(|bg| bg.digest != digest))
    {
        return Err(ActionError::conflict("This wallpaper changed. Review it and choose it again.").into());
    }
    let mut lock = revision::lock(paths)?;
    let (current, before) = revision::read_locked(paths, &lock);
    let mut fields = vec![AppearanceField::Theme, AppearanceField::Wallpaper];
    if edit.studio.is_some() {
        fields.push(AppearanceField::Studio);
    }
    if edit.reduced_motion.is_some() {
        fields.push(AppearanceField::ReducedMotion);
    }
    expected.check(&current, &fields)?;
    if let Some(bg) = &prepared.background
        && preset
    {
        if !bg.matches(&store, edit.theme) {
            return Err(ActionError::conflict("This wallpaper changed. Review it and choose it again.").into());
        }
        let mut saved = current.preferences().clone();
        saved.theme = edit.theme.appearance.into();
        saved.studio = edit.studio.unwrap_or(saved.studio);
        saved.reduced_motion = edit.reduced_motion.unwrap_or(saved.reduced_motion);
        with_motion(motion, saved.reduced_motion, || {
            lock.commit_builtin_picture(&saved, &bg.name, &bg.pixels)
        })?;
        return Ok(finish(paths, lock, &before));
    }
    prepared.verify(paths, &current)?;
    if let Some(bg) = &prepared.background
        && current.choice().matches_theme(edit.theme)
        && edit.studio.is_none()
        && edit.reduced_motion.is_none()
    {
        lock.commit_background(&bg.name, &bg.pixels)
            .map_err(revision::store_error)?;
        return Ok(finish(paths, lock, &before));
    }
    let (active, mut saved) = prepared.selection_for(paths, edit.studio)?;
    if let Some(reduced) = edit.reduced_motion {
        saved.reduced_motion = reduced;
    }
    let picture = if keep_picture {
        WallpaperEdit::Keep
    } else {
        prepared.picture()
    };
    with_motion(motion, saved.reduced_motion, || {
        lock.commit(&saved, Some(active), picture)
    })?;
    Ok(finish(paths, lock, &before))
}
