// SPDX-License-Identifier: MIT

use super::types::{Appearance, AppearancePaths};
use super::{
    AppReport, pictures, projection,
    revision::{AppearanceRevision, store_error},
};
use crate::error::ActionError;
use crowbar_theme::{
    ActiveTheme, ThemeStore, images,
    lock_screen::LockWallpaper,
    store::{AppearanceLock, SavedAppearance},
    wallpaper,
};

/// The saved desktop after a change.
#[derive(Clone, Debug)]
pub struct SaveResult {
    pub appearance: Appearance,
    pub revision: AppearanceRevision,
    pub active_theme: ActiveTheme,
    /// Whether a revision was saved. False if the desktop already looked like this.
    pub changed: bool,
    /// The choice is saved, and some application settings could not be updated.
    pub theme_sync_warning: Option<String>,
    pub applications: AppReport,
    /// What the change did to the lock screen, in words for the person. None if it did nothing there
    /// that they would notice.
    pub lock_screen_change: Option<String>,
}

/// Read the person's current appearance settings (`appearance get`).
///
/// Defaults apply to an empty account. An invalid saved revision returns [`crate::error::ErrorKind::CorruptState`].
pub fn get(paths: &AppearancePaths) -> Result<Appearance, ActionError> {
    let store = paths.theme_store();
    let saved = store.display_appearance().map_err(store_error)?;
    Ok(Appearance::from_saved(&saved, &store))
}

/// Restore the embedded design without a catalog, GUI or running launcher.
pub fn reset(paths: &AppearancePaths) -> Result<SaveResult, ActionError> {
    let from_agent = crate::root_helper::thread_id_from_env().is_some();
    let store = paths.theme_store();
    let lock = store.reset_appearance(from_agent).map_err(store_error)?;
    Ok(finish(paths, lock, true, true))
}

pub(super) fn finish(paths: &AppearancePaths, lock: AppearanceLock, changed: bool, reload: bool) -> SaveResult {
    let saved = lock.current().clone();
    let store = paths.theme_store();
    let lock_screen_change = lock
        .replaced()
        .and_then(|before| lock_screen_change(&store, before, &saved));
    let applications = projection::project(paths, lock, reload);
    SaveResult {
        appearance: Appearance::from_saved(&saved, &store),
        active_theme: saved.active(&store),
        revision: AppearanceRevision::of(&store, saved),
        changed,
        theme_sync_warning: applications
            .warning()
            .map(|message| format!("Appearance saved. {message}")),
        applications,
        lock_screen_change,
    }
}

struct LockPicture<'a> {
    store: &'a ThemeStore,
    saved: &'a SavedAppearance,
    own: LockWallpaper,
}

impl<'a> LockPicture<'a> {
    fn of(store: &'a ThemeStore, saved: &'a SavedAppearance) -> Option<Self> {
        let own = saved.lock_wallpaper()?;
        Some(Self { store, saved, own })
    }

    fn looks_like(&self, other: &Self) -> bool {
        let plain = (self.own.setup.plain, other.own.setup.plain);
        if plain != (None, None) {
            return plain.0 == plain.1;
        }
        let revision = |picture: &Self| picture.saved.lock_wallpaper_info().map(|info| info.revision.clone());
        match (revision(self), revision(other)) {
            (None, None) => self.own.builtin == other.own.builtin,
            (before, after) if before == after => true,
            _ => self.has_the_pixels_of(other).unwrap_or(false),
        }
    }

    fn has_the_pixels_of(&self, other: &Self) -> Option<bool> {
        if self.size()? != other.size()? {
            return Some(false);
        }
        let (before, after) = (self.pixels()?, other.pixels()?);
        let (before, after) = (wallpaper::decode(&before).ok()?, wallpaper::decode(&after).ok()?);
        Some((before.0.width, before.0.height, before.1) == (after.0.width, after.0.height, after.1))
    }

    fn size(&self) -> Option<(u32, u32)> {
        match self.saved.lock_wallpaper_info() {
            Some(info) => Some(info.own_size()),
            None => images::size(&self.artwork()?).ok(),
        }
    }

    fn pixels(&self) -> Option<Vec<u8>> {
        match self.saved.lock_wallpaper_bytes(self.store).ok()? {
            Some(pixels) => Some(pixels),
            None => pictures::bundled_pixels(self.artwork()?).ok(),
        }
    }

    fn artwork(&self) -> Option<Vec<u8>> {
        images::read(&self.store.wallpaper_path(self.own.builtin)).ok()
    }
}

fn lock_screen_change(store: &ThemeStore, before: &SavedAppearance, after: &SavedAppearance) -> Option<String> {
    let adjusted = |saved: &SavedAppearance| saved.lock_wallpaper().map(|own| own.setup.adjustments);
    let wallpaper = match (LockPicture::of(store, before), LockPicture::of(store, after)) {
        (None, Some(_)) => Some("The lock screen has its own wallpaper now."),
        (Some(_), None) => Some("The lock screen follows the desktop wallpaper again."),
        (Some(was), Some(is)) if !was.looks_like(&is) => Some("The lock screen shows another wallpaper."),
        _ if adjusted(before) != adjusted(after) => Some("The lock screen wallpaper is shown with other adjustments."),
        _ => None,
    };
    let layout = after.preferences().lock_layout;
    let layout = (before.preferences().lock_layout != layout)
        .then(|| format!("The lock screen layout is {} now.", layout.label()));
    let parts: Vec<_> = wallpaper.map(str::to_owned).into_iter().chain(layout).collect();
    (!parts.is_empty()).then(|| parts.join(" "))
}
