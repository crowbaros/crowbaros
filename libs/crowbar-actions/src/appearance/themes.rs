// SPDX-License-Identifier: MIT

mod catalog;
mod editor;
mod trial;

pub use trial::ThemeTrial;

pub use editor::{
    CatalogEdit, ThemeCatalog, preview_background, preview_wallpaper, save_catalog_checked, theme_catalog,
};

pub(super) use catalog::PersonalDesign;
pub use catalog::{ThemeRemoval, delete_custom_theme, delete_reviewed_theme, review_theme_removal, save_custom_theme};

use super::{
    AppearanceError, AppearanceField, AppearanceIdentity, AppearancePaths, AppearanceRevision, PhotoEdit, SaveResult,
    ThemeEntry, ThemeList, ThemeListArgs, get, load_for_edit, pictures, revision,
};
use crate::error::ActionError;
use crowbar_theme::store::{AppearanceLock, WallpaperEdit, releases::ReleaseRef};
use crowbar_theme::{ActiveTheme, Theme, ThemeStore, wallpaper};
use sha2::{Digest, Sha256};
use std::path::PathBuf;

pub(crate) const THEME_PAGE_LIMIT: usize = 128;
const THEME_PAGE_BYTES: usize = 192 * 1024;

/// Read a page of catalog entries and the saved choice without returning any filesystem paths.
pub fn list_themes(paths: &AppearancePaths, args: &ThemeListArgs) -> Result<ThemeList, ActionError> {
    let active = get(paths)?;
    let mut themes = Vec::new();
    let mut bytes = 0;
    let mut next_offset = None;
    let catalog = theme_catalog(paths).themes;
    let hints = super::ThemeHints::read(paths);
    for (index, theme) in catalog.into_iter().enumerate().skip(args.offset) {
        let entry = ThemeEntry {
            favorite: hints.favorite(&theme),
            recent_rank: hints.recent_rank(&theme),
            id: theme.id,
            name: theme.name,
            theme: theme.appearance.into(),
            personal_theme: !theme.builtin,
            backgrounds: theme.backgrounds,
        };
        bytes += serde_json::to_vec_pretty(&entry)
            .map_err(|e| ActionError::internal(e.to_string()))?
            .len();
        if themes.len() == THEME_PAGE_LIMIT || bytes > THEME_PAGE_BYTES {
            next_offset = Some(index);
            break;
        }
        themes.push(entry);
    }
    Ok(ThemeList {
        active,
        themes,
        next_offset,
    })
}

/// Read the full catalog selection and wallpaper origin from the active revision.
pub fn load_identity(paths: &AppearancePaths) -> Result<AppearanceIdentity, ActionError> {
    paths.theme_store().load_identity().map_err(revision::store_error)
}

/// Apply a catalog design. Without an explicit background, keep a pin or recall this design's own picture.
pub fn apply_theme(
    paths: &AppearancePaths,
    id: &str,
    background: Option<&str>,
) -> Result<ActiveTheme, AppearanceError> {
    applied(apply_theme_result(paths, id, background)?)
}

/// Apply exactly the catalog entry shown to the person, including its edition.
pub fn apply_listed_theme(paths: &AppearancePaths, shown: &Theme) -> Result<ActiveTheme, AppearanceError> {
    let prepared = PreparedTheme::stage(paths, Some(&shown.id), None)?;
    if prepared.theme != *shown {
        return Err(ActionError::conflict("This theme changed. Refresh the library and review it again.").into());
    }
    applied(prepared.commit(paths)?)
}

/// Match a selected author release against the saved design and displayed pixels.
pub fn applied_release(paths: &AppearancePaths) -> Option<Theme> {
    let store = paths.theme_store();
    let saved = store.saved_appearance().ok()??;
    let theme = store.get_theme(saved.theme_id())?;
    store.release_id(&theme)?;
    if !saved.matches_theme(&theme) {
        return None;
    }
    if saved.wallpaper_pinned() {
        return Some(theme);
    }
    let Some(name) = saved.background() else {
        return theme.backgrounds.is_empty().then_some(theme);
    };
    let shown = Background::stage(&store, &theme, name.to_owned()).ok()?;
    shown.is_displayed(&store, &saved).then_some(theme)
}

/// Advance from the starting background and refuse to overwrite a concurrent choice.
pub fn cycle_background(paths: &AppearancePaths) -> Result<ActiveTheme, AppearanceError> {
    applied(cycle_background_result(paths)?)
}

/// Apply a catalog selection and report the exact revision committed by this write.
pub fn apply_theme_result(
    paths: &AppearancePaths,
    id: &str,
    background: Option<&str>,
) -> Result<SaveResult, AppearanceError> {
    PreparedTheme::stage(paths, Some(id), background)?.commit(paths)
}

/// Choose a named background from the active design.
pub fn set_background(paths: &AppearancePaths, background: &str) -> Result<SaveResult, AppearanceError> {
    PreparedTheme::stage(paths, None, Some(background))?.commit(paths)
}

/// Change only the picture, provided the switcher still shows the current design.
pub fn set_background_for(paths: &AppearancePaths, id: &str, background: &str) -> Result<SaveResult, AppearanceError> {
    let (expected, _) = load_for_edit(paths)?;
    if expected.choice().wallpaper_pinned() {
        return Err(ActionError::conflict("Choose Follow theme wallpaper before replacing the pinned picture.").into());
    }
    let store = paths.theme_store();
    let theme = store
        .get_theme(id)
        .filter(|design| expected.choice().matches_theme(design))
        .ok_or_else(|| ActionError::conflict("The active design changed. Choose its wallpaper again."))?;
    PreparedTheme::prepare(&store, expected, theme, Some(background), Selection::Wallpaper)?.commit(paths)
}

/// Release a personal picture and restore the saved design's own background.
pub fn follow_theme_wallpaper(
    paths: &AppearancePaths,
    expected: &AppearanceRevision,
) -> Result<SaveResult, AppearanceError> {
    if let Some(prepared) = prepare_follow(paths, expected)? {
        return prepared.commit(paths);
    }
    let asset = paths.theme_store().wallpaper_path(expected.preferences().wallpaper);
    pictures::follow_builtin(paths, expected, &asset)
}

impl PhotoEdit {
    pub fn follow(paths: &AppearancePaths, expected: &AppearanceRevision) -> Result<Self, AppearanceError> {
        if let Some(prepared) = prepare_follow(paths, expected)? {
            let picture = prepared
                .background
                .ok_or_else(|| ActionError::unavailable("The theme picture is missing."))?;
            return Ok(Self::FollowTheme {
                theme: Box::new(prepared.theme),
                background: picture.name,
                digest: picture.digest,
            });
        }
        let asset = paths.theme_store().wallpaper_path(expected.preferences().wallpaper);
        Ok(Self::FollowBuiltin(pictures::builtin_digest(&asset)?))
    }

    pub fn pinned(&self) -> bool {
        matches!(self, Self::Pin(_))
    }
}

fn prepare_follow(
    paths: &AppearancePaths,
    expected: &AppearanceRevision,
) -> Result<Option<PreparedTheme>, AppearanceError> {
    let saved = expected.choice();
    if !saved.wallpaper_pinned() {
        return Err(ActionError::invalid_input("No personal picture is pinned.").into());
    }
    let store = paths.theme_store();
    if expected.uses_builtin_theme()
        && saved.background() == Some(expected.preferences().wallpaper.background_filename())
        && saved.active(&store).background_revision.is_none()
    {
        return Ok(None);
    }
    let theme = saved.selected_theme(&store).ok_or_else(|| {
        ActionError::conflict("The active design changed. Choose a theme before releasing the picture.")
    })?;
    let Some(name) = saved
        .background()
        .or_else(|| theme.backgrounds.first().map(String::as_str))
    else {
        return Ok(None);
    };
    let name = name.to_owned();
    let prepared = PreparedTheme::prepare(&store, expected.clone(), theme, Some(&name), Selection::Wallpaper)?;
    if prepared
        .background
        .as_ref()
        .is_none_or(|picture| !picture.belongs_to(&prepared.theme))
    {
        return Err(ActionError::invalid_input(
            "The personal theme's own picture is missing. Restore it or choose a wallpaper explicitly.",
        )
        .into());
    }
    Ok(Some(prepared))
}

/// Advance to the next background and report the exact revision committed by this write.
pub fn cycle_background_result(paths: &AppearancePaths) -> Result<SaveResult, AppearanceError> {
    PreparedTheme::stage(paths, None, None)?.commit(paths)
}

fn applied(result: SaveResult) -> Result<ActiveTheme, AppearanceError> {
    match result.applications.filter(|report| report.warning().is_some()) {
        Some(report) => Err(AppearanceError::ApplicationSync(report)),
        None => Ok(result.active_theme),
    }
}

pub(super) fn preview_pixels(
    paths: &AppearancePaths,
    theme: &Theme,
    name: &str,
    digest: Option<[u8; 32]>,
) -> Result<(Vec<u8>, [u8; 32]), ActionError> {
    let store = paths.theme_store();
    if !editor::previewable(&store, theme) {
        return Err(ActionError::conflict("This theme changed. Review it again."));
    }
    let background = Background::stage(&store, theme, name.to_owned())?;
    if digest.is_some_and(|digest| background.digest != digest) {
        return Err(ActionError::conflict("This picture changed. Choose it again."));
    }
    Ok((background.pixels, background.digest))
}

pub(super) struct Background {
    name: String,
    source: PathBuf,
    pub(super) digest: [u8; 32],
    pub(super) pixels: Vec<u8>,
}

impl Background {
    pub(super) fn stage(store: &ThemeStore, theme: &Theme, name: String) -> Result<Self, ActionError> {
        if !theme.backgrounds.contains(&name) {
            return Err(ActionError::invalid_input(
                "This background does not belong to the theme.",
            ));
        }
        let source = store
            .resolve_background_path(theme, Some(&name))
            .ok_or_else(|| ActionError::invalid_input("Theme background is missing."))?;
        let bytes = pictures::read_background(&source).map_err(ActionError::io)?;
        let (digest, pixels) = pictures::catalog_pixels(&source, bytes)?;
        if let Some(id) = store.release_id(theme) {
            let changed = || ActionError::conflict("The installed wallpaper changed. Restore the accepted release.");
            let installed = store.installation(id).ok_or_else(changed)?;
            if theme.root_dir.as_ref() != Some(&installed.root)
                || installed
                    .selection
                    .current
                    .is_some_and(|item| !item.wallpapers.contains(&ReleaseRef::wallpaper_digest(&name, &digest)))
            {
                return Err(changed());
            }
        }
        Ok(Self {
            name,
            source,
            digest,
            pixels,
        })
    }

    pub(super) fn is_displayed(&self, store: &ThemeStore, current: &crowbar_theme::store::SavedAppearance) -> bool {
        let Ok(Some(bytes)) = current.wallpaper_bytes(store) else {
            return false;
        };
        let (Ok((a, old)), Ok((b, new))) = (wallpaper::decode(&bytes), wallpaper::decode(&self.pixels)) else {
            return false;
        };
        a.width == b.width && a.height == b.height && old == new
    }

    pub(super) fn belongs_to(&self, theme: &Theme) -> bool {
        theme.builtin
            || theme
                .root_dir
                .as_ref()
                .is_some_and(|root| self.source.starts_with(root))
    }

    pub(super) fn matches(&self, store: &ThemeStore, theme: &Theme) -> bool {
        store.resolve_background_path(theme, Some(&self.name)).as_ref() == Some(&self.source)
            && pictures::read_background(&self.source)
                .is_ok_and(|bytes| <[u8; 32]>::from(Sha256::digest(bytes)) == self.digest)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Selection {
    Theme,
    KeepPhoto,
    Wallpaper,
}

pub(super) struct PreparedTheme {
    selection: Selection,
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
        if id.is_some_and(|id| crowbar_theme::validate_slug(id).is_err()) {
            return Err(ActionError::invalid_input("Theme not found.").into());
        }
        let (expected, active) = load_for_edit(paths)?;
        let store = paths.theme_store();
        let theme = store.get_theme(id.unwrap_or(&active.theme_id)).ok_or_else(|| {
            ActionError::invalid_input(if id.is_some() {
                "Theme not found."
            } else {
                "Active theme is missing."
            })
        })?;
        if background.is_some_and(|name| crowbar_theme::validate_filename(name).is_err()) {
            return Err(ActionError::invalid_input("This background does not belong to the theme.").into());
        }
        if id.is_none() && !expected.choice().matches_theme(&theme) {
            return Err(ActionError::conflict(
                "The active design changed. Choose a theme before changing backgrounds.",
            )
            .into());
        }
        let selection = if id.is_some() {
            Selection::Theme
        } else {
            Selection::Wallpaper
        };
        Self::prepare(&store, expected, theme, background, selection)
    }

    fn prepare(
        store: &ThemeStore,
        expected: AppearanceRevision,
        theme: Theme,
        background: Option<&str>,
        selection: Selection,
    ) -> Result<Self, AppearanceError> {
        if background.is_none() && expected.choice().wallpaper_pinned() {
            if selection == Selection::Wallpaper {
                return Err(ActionError::conflict(
                    "Your picture is pinned. Choose Follow theme wallpaper before cycling backgrounds.",
                )
                .into());
            }
            return Ok(Self {
                selection: Selection::KeepPhoto,
                expected,
                theme,
                background: None,
            });
        }
        let current = expected.choice().background_for(&theme);
        let selected = if selection == Selection::Theme || background.is_some() {
            background
                .or(current)
                .or_else(|| theme.backgrounds.first().map(String::as_str))
        } else {
            if theme.backgrounds.is_empty() {
                return Err(ActionError::invalid_input("This theme has no backgrounds.").into());
            }
            let next = current
                .and_then(|bg| theme.backgrounds.iter().position(|b| b == bg))
                .map_or(0, |i| (i + 1) % theme.backgrounds.len());
            Some(theme.backgrounds[next].as_str())
        };
        let background = selected
            .map(|name| Background::stage(store, &theme, name.to_owned()))
            .transpose()?;
        Ok(Self {
            selection,
            expected,
            theme,
            background,
        })
    }

    pub(super) fn commit(self, paths: &AppearancePaths) -> Result<SaveResult, AppearanceError> {
        self.publish(paths, revision::lock(paths)?)
    }

    fn publish(&self, paths: &AppearancePaths, mut lock: AppearanceLock) -> Result<SaveResult, AppearanceError> {
        let (current, _) = revision::read_locked(paths, &lock);
        self.commit_locked(paths, &current, &mut lock)?;
        Ok(finish(paths, lock))
    }

    fn commit_locked(
        &self,
        paths: &AppearancePaths,
        current: &AppearanceRevision,
        lock: &mut AppearanceLock,
    ) -> Result<(), AppearanceError> {
        self.expected
            .check(current, &[AppearanceField::Theme, AppearanceField::Wallpaper])?;
        self.verify(paths, current)?;
        if self.selection == Selection::Wallpaper {
            let bg = self
                .background
                .as_ref()
                .ok_or_else(|| ActionError::invalid_input("This theme has no backgrounds."))?;
            lock.commit_background(&bg.name, &bg.pixels)
                .map_err(revision::store_error)?;
            return Ok(());
        }
        let (active, saved) = self.selection_for(paths, None)?;
        lock.commit(&saved, Some(active), self.picture())
            .map_err(revision::store_error)?;
        Ok(())
    }

    fn verify(&self, paths: &AppearancePaths, current: &AppearanceRevision) -> Result<(), AppearanceError> {
        let store = paths.theme_store();
        let conflict = |field| AppearanceError::Conflict {
            fields: vec![field],
            latest: Box::new(current.clone()),
        };
        let edition = if self.selection == Selection::Wallpaper && current.choice().wallpaper_pinned() {
            current.choice().selected_theme(&store)
        } else {
            store.get_theme(&self.theme.id)
        };
        if edition.as_ref() != Some(&self.theme) {
            return Err(conflict(AppearanceField::Theme));
        }
        let background = self.background.as_ref();
        if background.is_some_and(|bg| !bg.matches(&store, &self.theme)) {
            return Err(conflict(AppearanceField::Wallpaper));
        }
        Ok(())
    }

    fn picture(&self) -> WallpaperEdit<'_> {
        if self.selection == Selection::KeepPhoto {
            return WallpaperEdit::Keep;
        }
        self.background
            .as_ref()
            .map_or(WallpaperEdit::Restore, |bg| WallpaperEdit::Replace(&bg.pixels))
    }

    fn selection_for(
        &self,
        paths: &AppearancePaths,
        studio: Option<bool>,
    ) -> Result<(ActiveTheme, super::AppearancePreferences), ActionError> {
        let background = self.background.as_ref();
        let pixels = background.map(|bg| bg.pixels.as_slice());
        let revision = pixels
            .map(wallpaper::decode)
            .transpose()
            .map_err(ActionError::internal)?
            .map(|(info, _)| info.revision);
        paths
            .theme_store()
            .prepare_selection(&self.theme.id, background.map(|bg| bg.name.as_str()), studio, revision)
            .map_err(ActionError::io)
    }
}

fn finish(paths: &AppearancePaths, lock: AppearanceLock) -> SaveResult {
    let mut result = super::store::saved(paths, lock, Some(super::projection::Projection::All));
    result.theme_sync_warning = result
        .applications
        .and_then(super::AppReport::warning)
        .map(|message| format!("Theme applied. {message}"));
    result
}
