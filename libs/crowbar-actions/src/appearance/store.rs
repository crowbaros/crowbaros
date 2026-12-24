// SPDX-License-Identifier: MIT

use super::types::{Appearance, AppearancePaths};
use super::{
    AppReport, projection,
    revision::{AppearanceRevision, store_error},
};
use crate::error::ActionError;
use crowbar_theme::{ActiveTheme, store::AppearanceLock};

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
    let lock = paths.theme_store().reset_appearance(from_agent).map_err(store_error)?;
    Ok(finish(paths, lock, true, true))
}

pub(super) fn finish(paths: &AppearancePaths, lock: AppearanceLock, changed: bool, reload: bool) -> SaveResult {
    let saved = lock.current().clone();
    let applications = projection::project(paths, lock, reload);
    let store = paths.theme_store();
    SaveResult {
        appearance: Appearance::from_saved(&saved, &store),
        active_theme: saved.active(&store),
        revision: AppearanceRevision::of(&store, saved),
        changed,
        theme_sync_warning: applications
            .warning()
            .map(|message| format!("Appearance saved. {message}")),
        applications,
    }
}
