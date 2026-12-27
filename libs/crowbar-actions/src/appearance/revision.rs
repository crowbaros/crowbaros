// SPDX-License-Identifier: MIT

use super::types::AppearancePaths;
use crate::error::ActionError;
use crowbar_theme::{
    ActiveTheme, Theme, ThemeStore,
    store::{AppearanceLock, SavedAppearance},
    wallpaper::Source,
};
use sha2::{Digest, Sha256};
use std::{io, path::PathBuf};

/// Fingerprint the edition of a theme shown to the person, without its location on disk.
pub fn catalog_fingerprint(theme: &Theme) -> Result<[u8; 32], ActionError> {
    let data = serde_json::to_vec(theme).map_err(|_| ActionError::internal("Cannot identify the selected theme."))?;
    Ok(Sha256::digest(data).into())
}

pub(super) fn store_error(error: io::Error) -> ActionError {
    match error.kind() {
        io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof | io::ErrorKind::FileTooLarge => {
            ActionError::corrupt_state(error.to_string())
        }
        io::ErrorKind::InvalidInput => ActionError::invalid_input(error.to_string()),
        io::ErrorKind::PermissionDenied => ActionError::permission_denied(error.to_string()),
        io::ErrorKind::WouldBlock | io::ErrorKind::AlreadyExists => ActionError::conflict(error.to_string()),
        _ => ActionError::io(error.to_string()),
    }
}

pub(super) fn lock(paths: &AppearancePaths) -> Result<AppearanceLock, ActionError> {
    let writer = paths.theme_store().lock_appearance().map_err(store_error)?;
    Ok(writer.with_agent_source(crate::root_helper::thread_id_from_env().is_some()))
}

pub(super) fn lock_at(paths: &AppearancePaths, expected: Option<u64>) -> Result<AppearanceLock, ActionError> {
    let lock = lock(paths)?;
    check_revision(lock.current(), expected)?;
    Ok(lock)
}

pub(super) fn check_revision(current: &SavedAppearance, expected: Option<u64>) -> Result<(), ActionError> {
    if expected.is_some_and(|number| number != current.revision()) {
        return Err(ActionError::conflict(format!(
            "The appearance changed. Review revision {} before choosing again.",
            current.revision()
        )));
    }
    Ok(())
}

pub(super) fn same_wallpaper(a: &SavedAppearance, b: &SavedAppearance) -> bool {
    let (shown, other) = (a.wallpaper(), b.wallpaper());
    a.wallpaper_info() == b.wallpaper_info()
        && a.builtin_wallpaper() == b.builtin_wallpaper()
        && (shown.keep, &shown.plain, &shown.source) == (other.keep, &other.plain, &other.source)
}

pub(super) fn same_lock_wallpaper(a: &SavedAppearance, b: &SavedAppearance) -> bool {
    let own = |saved: &SavedAppearance| {
        let own = saved.lock_wallpaper()?;
        Some((own.builtin, own.setup.plain, own.setup.source))
    };
    a.lock_wallpaper_info() == b.lock_wallpaper_info() && own(a) == own(b)
}

/// Whether both show the same theme and wallpaper, with no reset between them.
pub(super) fn same_look(a: &SavedAppearance, b: &SavedAppearance) -> bool {
    a.last_reset() == b.last_reset()
        && a.theme_id() == b.theme_id()
        && a.theme_name() == b.theme_name()
        && a.appearance() == b.appearance()
        && a.colors() == b.colors()
        && a.background() == b.background()
        && same_wallpaper(a, b)
}

/// The saved desktop an edit starts from, and which of the theme's pictures it shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppearanceRevision {
    choice: SavedAppearance,
    selected_background: Option<String>,
    builtin_wallpaper: bool,
}

impl AppearanceRevision {
    pub fn choice(&self) -> &SavedAppearance {
        &self.choice
    }

    /// The theme's picture to highlight, excluding personal or unrelated pixels.
    pub fn selected_background(&self) -> Option<&str> {
        self.selected_background.as_deref()
    }

    pub fn uses_builtin_wallpaper(&self) -> bool {
        self.builtin_wallpaper
    }

    /// The file to show for the saved desktop: its own pixels, or the built-in artwork. A solid
    /// color or a gradient has none.
    pub fn wallpaper_file(&self, paths: &AppearancePaths) -> Option<PathBuf> {
        if self.choice.wallpaper().plain.is_some() {
            return None;
        }
        let store = paths.theme_store();
        let saved = self.choice.wallpaper_file(&store);
        Some(saved.unwrap_or_else(|| store.wallpaper_path(self.choice.builtin_wallpaper())))
    }

    /// Where the picture on show came from, unless its pixels are all there is.
    pub fn wallpaper_source(&self) -> Option<Source> {
        let choice = &self.choice;
        choice.wallpaper().source.clone().or_else(|| {
            Some(Source::Theme {
                id: choice.theme_id().to_owned(),
                file: self.selected_background()?.to_owned(),
            })
        })
    }

    /// The desktop an [`undo`](super::undo) of the last change saves.
    pub fn undone(&self, paths: &AppearancePaths) -> Option<Self> {
        Some(Self::of(&paths.theme_store(), self.choice.undone()?))
    }

    pub(super) fn of(store: &ThemeStore, choice: SavedAppearance) -> Self {
        let shipped = choice.shipped_backgrounds(store);
        let identity = choice.active_without_path().identity(choice.wallpaper_info(), &shipped);
        let selected_background = identity.selected_background().map(str::to_owned);
        let builtin_wallpaper = (choice.wallpaper_info().is_none() && choice.wallpaper().plain.is_none())
            || (selected_background.as_deref() == Some(choice.builtin_wallpaper().background_filename())
                && shipped.iter().any(|name| Some(name) == selected_background.as_ref()));
        Self {
            choice,
            selected_background,
            builtin_wallpaper,
        }
    }
}

/// Read the saved desktop and what it shows, or the defaults before the first save.
pub fn load_for_edit(paths: &AppearancePaths) -> Result<(AppearanceRevision, ActiveTheme), ActionError> {
    let store = paths.theme_store();
    let saved = store.display_appearance().map_err(store_error)?;
    let active = saved.active(&store);
    Ok((AppearanceRevision::of(&store, saved), active))
}

/// Start a wallpaper edit only if the source shown to the person is still current.
pub fn load_wallpaper_for_edit(
    paths: &AppearancePaths,
    shown: crowbar_theme::wallpaper::Status,
) -> Result<AppearanceRevision, ActionError> {
    let (current, _) = load_for_edit(paths)?;
    if current.choice().wallpaper_status() != shown {
        return Err(ActionError::conflict(
            "The appearance changed. Review the wallpaper and try again.",
        ));
    }
    Ok(current)
}
