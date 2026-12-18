// SPDX-License-Identifier: MIT

use super::types::{Appearance, AppearancePaths, Motion};
use super::{
    projection::Projection,
    revision::{AppearanceRevision, snapshot, store_error},
};
use crate::error::ActionError;
use crowbar_theme::{ActiveTheme, store::AppearanceLock};

/// Result of a committed appearance change, including the synchronized
/// [`ActiveTheme`] and any non-fatal post-commit warnings.
#[derive(Clone, Debug)]
pub struct SaveResult {
    pub appearance: Appearance,
    pub revision: AppearanceRevision,
    pub active_theme: ActiveTheme,
    /// The choice committed and some theme files could not be updated.
    pub theme_sync_warning: Option<String>,
    pub applications: Option<super::AppReport>,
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
    Ok(saved(paths, lock, Some(Projection::Retry)))
}

/// Load the active [`ActiveTheme`] from `paths`'s `ThemeStore`.
pub fn load_active_theme(paths: &AppearancePaths) -> ActiveTheme {
    paths.theme_store().load_active()
}

pub(super) fn saved(paths: &AppearancePaths, lock: AppearanceLock, mode: Option<Projection>) -> SaveResult {
    let choice = lock.current().clone();
    let applications = mode.map(|mode| super::projection::project(paths, lock, mode));
    let store = paths.theme_store();
    let (revision, active_theme) = snapshot(&store, choice);
    let appearance = Appearance::from_saved(revision.choice(), &store);
    let theme_sync_warning = applications
        .and_then(super::AppReport::warning)
        .map(|message| format!("Appearance saved. {message}"));
    SaveResult {
        appearance,
        revision,
        active_theme,
        theme_sync_warning,
        applications,
    }
}

pub(super) fn with_motion(
    motion: &(impl Motion + ?Sized),
    reduced: bool,
    publish: impl FnOnce() -> std::io::Result<()>,
) -> Result<(), ActionError> {
    let previous = motion.reduced().map_err(ActionError::unavailable)?;
    if let Err(error) = motion.set_reduced(reduced) {
        return match motion.set_reduced(previous) {
            Ok(()) => Err(ActionError::unavailable(error)),
            Err(rollback) => Err(ActionError::unavailable(format!(
                "{error} Could not restore desktop motion: {rollback}"
            ))),
        };
    }
    if let Err(error) = publish() {
        let mut failure = store_error(error);
        failure.message = match motion.set_reduced(previous) {
            Ok(()) => format!("Could not save preferences. Desktop motion was restored. {failure}"),
            Err(rollback) => {
                format!("Could not save preferences ({failure}). Could not restore desktop motion ({rollback}).")
            }
        };
        return Err(failure);
    }
    Ok(())
}
