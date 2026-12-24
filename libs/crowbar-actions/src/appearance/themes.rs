// SPDX-License-Identifier: MIT

use super::{
    Appearance, AppearancePaths, AppearanceRevision, BackgroundPreview, ThemeEntry, ThemeList, ThemeListArgs, revision,
    selection::Background,
};
use crate::error::ActionError;
use crowbar_theme::{
    Theme, ThemeStore,
    preferences::Wallpaper,
    store::{LibraryTheme, SavedAppearance},
};
use serde::{Deserialize, Serialize};

pub(crate) const THEME_PAGE_LIMIT: usize = 128;
const THEME_PAGE_BYTES: usize = 192 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeFavoriteArgs {
    pub id: String,
    #[serde(default)]
    pub remove: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteResult {
    pub id: String,
    pub favorite: bool,
}

/// Mark or unmark a favorite theme without applying it.
pub fn favorite_theme(paths: &AppearancePaths, args: &ThemeFavoriteArgs) -> Result<FavoriteResult, ActionError> {
    let store = paths.theme_store();
    if !args.remove && store.get_theme(&args.id).is_none() {
        return Err(ActionError::invalid_input("Theme not found."));
    }
    store
        .set_favorite(&args.id, !args.remove)
        .map_err(revision::store_error)?;
    Ok(FavoriteResult {
        id: args.id.clone(),
        favorite: !args.remove,
    })
}

/// The person's marks on the library, read once for a whole list.
pub struct ThemeMarks {
    favorites: Option<Vec<String>>,
    recent: Vec<String>,
}

impl ThemeMarks {
    pub fn read(store: &ThemeStore, saved: &SavedAppearance) -> Self {
        Self {
            favorites: store.favorites().ok(),
            recent: saved.recent().to_vec(),
        }
    }

    /// None if the favorites cannot be read.
    pub fn favorite(&self, id: &str) -> Option<bool> {
        Some(self.favorites.as_ref()?.iter().any(|favorite| favorite == id))
    }

    /// Position among the themes applied last, starting at one.
    pub fn recent_rank(&self, id: &str) -> Option<usize> {
        self.recent
            .iter()
            .position(|recent| recent == id)
            .map(|index| index + 1)
    }

    pub(super) fn entry(&self, listed: LibraryTheme) -> ThemeEntry {
        let LibraryTheme {
            theme,
            origin,
            modified,
            hidden,
        } = listed;
        ThemeEntry {
            favorite: self.favorite(&theme.id),
            recent_rank: self.recent_rank(&theme.id),
            version: theme.version(),
            id: theme.id,
            name: theme.name,
            appearance: theme.appearance,
            origin,
            modified,
            hidden,
            backgrounds: theme.backgrounds,
        }
    }
}

/// Read a page of the library and the saved desktop without returning any filesystem paths.
pub fn list_themes(paths: &AppearancePaths, args: &ThemeListArgs) -> Result<ThemeList, ActionError> {
    let store = paths.theme_store();
    let saved = store.display_appearance().map_err(revision::store_error)?;
    let marks = ThemeMarks::read(&store, &saved);
    let mut themes = Vec::new();
    let mut bytes = 0;
    let mut next_offset = None;
    let library = store.library().into_iter().filter(|entry| args.hidden || !entry.hidden);
    for (index, listed) in library.enumerate().skip(args.offset) {
        let entry = marks.entry(listed);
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
        active: Appearance::from_saved(&saved, &store),
        themes,
        next_offset,
    })
}

/// The installed release on screen, if the desktop shows its accepted colors and picture.
pub fn applied_release(paths: &AppearancePaths) -> Option<Theme> {
    let store = paths.theme_store();
    let saved = store.saved_appearance().ok()??;
    let theme = store.get_theme(saved.theme_id())?;
    store.release_id(&theme)?;
    if !saved.shows_edition(&theme) {
        return None;
    }
    if saved.wallpaper_pinned() {
        return Some(theme);
    }
    let Some(name) = saved.background() else {
        return theme.backgrounds.is_empty().then_some(theme);
    };
    let shown = Background::stage(&store, &theme, name).ok()?;
    shown.is_displayed(&store, &saved).then_some(theme)
}

/// Decode a thumbnail of a listed theme's background, away from the UI thread.
pub fn preview_background(
    paths: &AppearancePaths,
    theme: &Theme,
    name: &str,
) -> Result<BackgroundPreview, ActionError> {
    let store = paths.theme_store();
    if !theme.backgrounds.iter().any(|entry| entry == name) || store.get_theme(&theme.id).as_ref() != Some(theme) {
        return Err(ActionError::conflict(
            "This theme changed. Review its backgrounds again.",
        ));
    }
    let source = store
        .resolve_background_path(theme, Some(name))
        .ok_or_else(|| ActionError::invalid_input("Theme background is missing."))?;
    BackgroundPreview::catalog(&source)
}

/// Decode a thumbnail of the saved wallpaper, or of a built-in one.
pub fn preview_wallpaper(
    paths: &AppearancePaths,
    revision: &AppearanceRevision,
    builtin: Option<Wallpaper>,
) -> Result<BackgroundPreview, ActionError> {
    let store = paths.theme_store();
    if builtin.is_none()
        && let Some(bytes) = revision
            .choice()
            .wallpaper_bytes(&store)
            .map_err(revision::store_error)?
    {
        return BackgroundPreview::stored(&bytes);
    }
    let wallpaper = builtin.unwrap_or(revision.choice().builtin_wallpaper());
    BackgroundPreview::file(&store.wallpaper_path(wallpaper))
}
