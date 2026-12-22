// SPDX-License-Identifier: MIT

use super::{
    AppearanceError, AppearanceField, AppearancePaths, AppearanceRevision, PreparedTheme, SaveResult, Selection, Theme,
    finish, revision,
};
use crate::{
    ActionError,
    appearance::{BackgroundPreview, Motion, store::with_motion},
};
use crowbar_theme::preferences::Theme as Preset;
use crowbar_theme::typography::TextSize;

/// Catalog entries for the desktop and installed designs still selectable by origin for individual apps.
pub struct ThemeCatalog {
    pub themes: Vec<Theme>,
    pub shadowed: Vec<Theme>,
}

pub fn theme_catalog(paths: &AppearancePaths) -> ThemeCatalog {
    let (themes, shadowed) = paths.theme_store().themes_with_overrides();
    ThemeCatalog { themes, shadowed }
}

fn explicit_preset(theme: &Theme) -> bool {
    theme.builtin && theme.root_dir.is_none() && *theme == Preset::from(theme.appearance).builtin()
}

pub(super) fn previewable(store: &crowbar_theme::ThemeStore, theme: &Theme) -> bool {
    explicit_preset(theme) || store.theme_at_origin(&theme.id, !theme.builtin).as_ref() == Some(theme)
}

/// Decode a catalog thumbnail away from the UI thread.
pub fn preview_background(
    paths: &AppearancePaths,
    theme: &Theme,
    name: &str,
) -> Result<BackgroundPreview, ActionError> {
    let store = paths.theme_store();
    if !theme.backgrounds.iter().any(|entry| entry == name) || !previewable(&store, theme) {
        return Err(ActionError::conflict(
            "This theme changed. Review its backgrounds again.",
        ));
    }
    let source = store
        .resolve_background_path(theme, Some(name))
        .ok_or_else(|| ActionError::invalid_input("Theme background is missing."))?;
    BackgroundPreview::catalog(&source)
}

/// Preview committed pixels or an explicit built-in wallpaper, independently of the catalog.
pub fn preview_wallpaper(
    paths: &AppearancePaths,
    revision: &AppearanceRevision,
    builtin: Option<crate::appearance::Wallpaper>,
) -> Result<BackgroundPreview, ActionError> {
    let stored = if builtin.is_none() {
        revision
            .choice()
            .wallpaper_bytes(&paths.theme_store())
            .map_err(revision::store_error)?
    } else {
        None
    };
    if let Some(bytes) = stored {
        return BackgroundPreview::stored(&bytes);
    }
    let wallpaper = builtin.unwrap_or(revision.preferences().wallpaper);
    BackgroundPreview::file(&paths.theme_store().wallpaper_path(wallpaper))
}

/// A local catalog draft with the switches the person edited. An omitted
/// background keeps a personal picture. An explicit one replaces it.
#[derive(Clone, Copy)]
pub struct CatalogEdit<'a> {
    pub photo: Option<&'a super::PhotoEdit>,
    pub theme: &'a Theme,
    pub personalization: Option<&'a crowbar_theme::store::PersonalizationDraft>,
    pub expected_revision: Option<u64>,
    pub background: Option<&'a str>,
    pub digest: Option<[u8; 32]>,
    pub studio: Option<bool>,
    pub reduced_motion: Option<bool>,
    pub high_contrast: Option<bool>,
    pub text_size: Option<TextSize>,
}

/// Check the draft and the previewed bundle, then publish the entire edit once.
pub fn save_catalog_checked(
    paths: &AppearancePaths,
    expected: &AppearanceRevision,
    edit: CatalogEdit<'_>,
    motion: &(impl Motion + ?Sized),
) -> Result<SaveResult, AppearanceError> {
    revision::check_revision(expected.choice(), edit.expected_revision)?;
    let store = paths.theme_store();
    let preset = edit.background.is_some() && explicit_preset(edit.theme);
    let follow = matches!(edit.photo, Some(super::PhotoEdit::FollowTheme { .. }))
        && edit.background.is_some()
        && expected.choice().wallpaper_pinned()
        && expected.choice().matches_theme(edit.theme);
    if !preset {
        let edition = if follow {
            expected.choice().selected_theme(&store)
        } else {
            store.get_theme(&edit.theme.id)
        };
        if edition.as_ref() != Some(edit.theme) {
            return Err(ActionError::conflict("This theme changed. Review the catalog and choose it again.").into());
        }
    }
    let pin = match edit.photo {
        Some(super::PhotoEdit::Pin(image)) => Some(image),
        _ => None,
    };
    let mut prepared = if pin.is_some() {
        PreparedTheme {
            selection: Selection::KeepPhoto,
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
            if follow { Selection::Wallpaper } else { Selection::Theme },
        )?
    };
    if edit.photo.is_some() && pin.is_none() && prepared.theme.backgrounds.is_empty() {
        prepared.selection = Selection::Theme;
    }
    if pin.is_none()
        && edit
            .digest
            .is_some_and(|digest| prepared.background.as_ref().is_none_or(|bg| bg.digest != digest))
    {
        return Err(ActionError::conflict("This wallpaper changed. Review it and choose it again.").into());
    }
    let mut lock = revision::lock_at(paths, edit.expected_revision)?;
    let (current, _) = revision::read_locked(paths, &lock);
    let mut fields = vec![AppearanceField::Theme, AppearanceField::Wallpaper];
    if edit.studio.is_some() {
        fields.push(AppearanceField::Studio);
    }
    if edit.reduced_motion.is_some() {
        fields.push(AppearanceField::ReducedMotion);
    }
    if edit.high_contrast.is_some() {
        fields.push(AppearanceField::HighContrast);
    }
    if edit.text_size.is_some() {
        fields.push(AppearanceField::TextSize);
    }
    expected.check(&current, &fields)?;
    expected.stage_edits(&mut lock, &current, edit.personalization)?;
    if !preset {
        prepared.verify(paths, &current)?;
    }
    if preset || follow {
        let mut saved = current.preferences().clone();
        saved.theme = edit.theme.appearance.into();
        saved.studio = edit.studio.unwrap_or(saved.studio);
        saved.reduced_motion = edit.reduced_motion.unwrap_or(saved.reduced_motion);
        saved.high_contrast = edit.high_contrast.unwrap_or(saved.high_contrast);
        saved.text_size = edit.text_size.unwrap_or(saved.text_size);
        if let Some(pin) = pin {
            with_motion(motion, saved.skip_transitions(), || {
                lock.commit_builtin_pinned(&saved, edit.background, &pin.0)
            })?;
        } else {
            let bg = prepared
                .background
                .as_ref()
                .filter(|bg| bg.matches(&store, edit.theme))
                .ok_or_else(|| ActionError::conflict("This wallpaper changed. Review it and choose it again."))?;
            with_motion(motion, saved.skip_transitions(), || {
                if preset {
                    lock.commit_builtin_picture(&saved, &bg.name, &bg.pixels)
                } else {
                    lock.commit_background_with_preferences(&saved, &bg.name, &bg.pixels)
                }
            })?;
        }
        return Ok(finish(paths, lock));
    }
    if let Some(bg) = &prepared.background
        && current.choice().matches_theme(edit.theme)
        && edit.studio.is_none()
        && edit.reduced_motion.is_none()
        && edit.high_contrast.is_none()
        && edit.text_size.is_none()
    {
        lock.commit_background(&bg.name, &bg.pixels)
            .map_err(revision::store_error)?;
        return Ok(finish(paths, lock));
    }
    let (active, mut saved) = if pin.is_some() {
        store
            .prepare_selection(&edit.theme.id, edit.background, edit.studio, None)
            .map_err(ActionError::io)?
    } else {
        prepared.selection_for(paths, edit.studio)?
    };
    saved.reduced_motion = edit.reduced_motion.unwrap_or(saved.reduced_motion);
    saved.high_contrast = edit.high_contrast.unwrap_or(saved.high_contrast);
    saved.text_size = edit.text_size.unwrap_or(saved.text_size);
    with_motion(motion, saved.skip_transitions(), || {
        let picture = pin.map_or_else(
            || prepared.picture(),
            |image| crowbar_theme::store::WallpaperEdit::Replace(&image.0),
        );
        lock.commit(&saved, Some(active), picture)
    })?;
    Ok(finish(paths, lock))
}
