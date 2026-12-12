// SPDX-License-Identifier: MIT

use super::{
    AppearanceError, AppearanceField, AppearanceIdentity, AppearancePaths, AppearanceRevision, WallpaperOrigin,
    load_for_edit, load_preferences, pictures, publication, revision,
};
use crate::error::ActionError;
use crowbar_theme::{ActiveTheme, Appearance, Theme, ThemeColors, ThemeStore, images, wallpaper};
use sha2::{Digest, Sha256};
use std::{io::ErrorKind, path::PathBuf};

/// Read the full catalog selection and wallpaper origin with the save path's
/// strict preference checks. The schema-1 action response stays separate.
pub fn load_identity(paths: &AppearancePaths) -> Result<AppearanceIdentity, ActionError> {
    let preferences = load_preferences(paths)?.unwrap_or_default();
    paths.theme_store().identity_for(&preferences).map_err(|e| {
        let message = format!("Cannot read wallpaper: {e}");
        match e.kind() {
            ErrorKind::InvalidData | ErrorKind::UnexpectedEof => ActionError::corrupt_state(message),
            ErrorKind::PermissionDenied => ActionError::permission_denied(message),
            _ => ActionError::io(message),
        }
    })
}

/// Apply a catalog entry with its chosen background, retaining the current
/// choice for the same theme when possible and otherwise taking its first.
pub fn apply_theme(
    paths: &AppearancePaths,
    id: &str,
    background: Option<&str>,
) -> Result<ActiveTheme, AppearanceError> {
    PreparedTheme::stage(paths, Some(id), background)?.commit(paths)
}

/// Advance from the starting background and refuse to overwrite a concurrent choice.
pub fn cycle_background(paths: &AppearancePaths) -> Result<ActiveTheme, AppearanceError> {
    PreparedTheme::stage(paths, None, None)?.commit(paths)
}

/// Reserve a new catalog name and save its files. An optional activation
/// belongs to the selection in effect before the copies were made.
pub fn save_custom_theme(
    paths: &AppearancePaths,
    name: &str,
    colors: ThemeColors,
    mode: Appearance,
    sources: &[PathBuf],
    apply: bool,
) -> Result<Theme, AppearanceError> {
    let store = paths.theme_store();
    let lock = revision::lock(paths)?;
    let start = apply.then(|| revision::read_locked(paths)).transpose()?;
    let id = crowbar_theme::slugify(name.trim());
    if store.get_theme(&id).is_some() {
        return Err(ActionError::conflict("That theme name is already used. Choose another name.").into());
    }
    let theme = store
        .save_custom_theme(name, colors, mode, sources)
        .map_err(ActionError::io)?;
    drop(lock);
    if let Some((expected, _)) = start {
        let background = theme
            .backgrounds
            .first()
            .map(|name| Background::stage(&store, &theme, name.clone()))
            .transpose()?;
        PreparedTheme {
            expected,
            theme: theme.clone(),
            background,
        }
        .commit(paths)?;
    }
    Ok(theme)
}

/// Remove a personal design, switching to the default only when that
/// design is still active and its replacement can be published.
pub fn delete_custom_theme(paths: &AppearancePaths, id: &str) -> Result<(), AppearanceError> {
    let store = paths.theme_store();
    let target = store
        .get_theme(id)
        .filter(|theme| !theme.builtin && theme.root_dir.as_ref() == Some(&store.user_themes_dir().join(id)))
        .ok_or_else(|| ActionError::invalid_input("Choose an installed custom theme."))?;
    let (expected, active) = load_for_edit(paths)?;
    let fallback = (active.theme_id == id)
        .then(|| PreparedTheme::stage(paths, Some("nullkeel-dark"), None))
        .transpose()?;
    let lock = revision::lock(paths)?;
    let (current, before) = revision::read_locked(paths)?;
    if store.get_theme(id).as_ref() != Some(&target) || (current.theme_id() == id) != fallback.is_some() {
        return Err(AppearanceError::Conflict {
            fields: vec![AppearanceField::Theme],
            latest: Box::new(current),
        });
    }
    let reload = if let Some(fallback) = fallback {
        expected.check(&current, &[AppearanceField::Theme, AppearanceField::Wallpaper])?;
        fallback.commit_locked(paths, &current)?.colors != before.colors
    } else {
        false
    };
    store.delete_custom_theme(id).map_err(ActionError::io)?;
    drop(lock);
    if reload {
        super::ghostty::reload(paths);
    }
    Ok(())
}

struct Background {
    name: String,
    source: PathBuf,
    digest: [u8; 32],
    pixels: Vec<u8>,
}

impl Background {
    fn stage(store: &ThemeStore, theme: &Theme, name: String) -> Result<Self, ActionError> {
        if !theme.backgrounds.contains(&name) {
            return Err(ActionError::invalid_input(
                "This background does not belong to the theme.",
            ));
        }
        let source = store
            .resolve_background_path(theme, Some(&name))
            .ok_or_else(|| ActionError::invalid_input("Theme background is missing."))?;
        let bytes = images::read(&source).map_err(ActionError::io)?;
        let digest = Sha256::digest(&bytes).into();
        let image = images::wallpaper_pixels(bytes).map_err(ActionError::invalid_input)?;
        let pixels = pictures::encode(WallpaperOrigin::Bundled, image.width(), image.height(), image.as_raw())?;
        Ok(Self {
            name,
            source,
            digest,
            pixels,
        })
    }

    fn matches(&self, store: &ThemeStore, theme: &Theme) -> bool {
        store.resolve_background_path(theme, Some(&self.name)).as_ref() == Some(&self.source)
            && images::read(&self.source).is_ok_and(|bytes| <[u8; 32]>::from(Sha256::digest(bytes)) == self.digest)
    }
}

pub(super) struct PreparedTheme {
    expected: AppearanceRevision,
    theme: Theme,
    background: Option<Background>,
}

impl PreparedTheme {
    pub(super) fn stage(
        paths: &AppearancePaths,
        id: Option<&str>,
        background: Option<&str>,
    ) -> Result<Self, AppearanceError> {
        let (expected, active) = load_for_edit(paths)?;
        let store = paths.theme_store();
        let theme = store.get_theme(id.unwrap_or(&active.theme_id)).ok_or_else(|| {
            ActionError::invalid_input(if id.is_some() {
                "Theme not found."
            } else {
                "Active theme is missing."
            })
        })?;
        let current = active
            .background
            .filter(|bg| theme.id == active.theme_id && theme.backgrounds.contains(bg));
        let selected = if id.is_some() {
            background
                .map(str::to_owned)
                .or(current)
                .or_else(|| theme.backgrounds.first().cloned())
        } else {
            if theme.backgrounds.is_empty() {
                return Err(ActionError::invalid_input("This theme has no backgrounds.").into());
            }
            let next = current
                .as_ref()
                .and_then(|bg| theme.backgrounds.iter().position(|b| b == bg))
                .map_or(0, |i| (i + 1) % theme.backgrounds.len());
            Some(theme.backgrounds[next].clone())
        };
        let background = selected
            .map(|name| Background::stage(&store, &theme, name))
            .transpose()?;
        Ok(Self {
            expected,
            theme,
            background,
        })
    }

    pub(super) fn commit(self, paths: &AppearancePaths) -> Result<ActiveTheme, AppearanceError> {
        let lock = revision::lock(paths)?;
        let (current, before) = revision::read_locked(paths)?;
        let active = self.commit_locked(paths, &current)?;
        drop(lock);
        if before.colors != active.colors {
            super::ghostty::reload(paths);
        }
        Ok(active)
    }

    fn commit_locked(
        self,
        paths: &AppearancePaths,
        current: &AppearanceRevision,
    ) -> Result<ActiveTheme, AppearanceError> {
        self.expected
            .check(current, &[AppearanceField::Theme, AppearanceField::Wallpaper])?;
        let store = paths.theme_store();
        let conflict = |field| AppearanceError::Conflict {
            fields: vec![field],
            latest: Box::new(current.clone()),
        };
        if store.get_theme(&self.theme.id).as_ref() != Some(&self.theme) {
            return Err(conflict(AppearanceField::Theme));
        }
        let background = self.background.as_ref();
        if background.is_some_and(|bg| !bg.matches(&store, &self.theme)) {
            return Err(conflict(AppearanceField::Wallpaper));
        }
        let pixels = background.map(|bg| bg.pixels.as_slice());
        let revision = pixels
            .map(wallpaper::decode)
            .transpose()
            .map_err(ActionError::internal)?
            .map(|(info, _)| info.revision);
        let (active, saved) = store
            .prepare_selection(&self.theme.id, background.map(|bg| bg.name.as_str()), None, revision)
            .map_err(ActionError::io)?;
        publication::publish(paths, &saved, &active, pixels)?;
        store.write_app_files(&active).map_err(|error| {
            ActionError::io(format!(
                "Theme applied, but application files could not be synced: {error}"
            ))
        })?;
        Ok(active)
    }
}
