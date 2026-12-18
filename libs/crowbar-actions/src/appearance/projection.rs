// SPDX-License-Identifier: MIT

use super::{AppReport, AppearancePaths, ghostty, revision};
use crate::ActionError;
use crowbar_theme::store::{AppearanceLock, FileStatus};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppearanceSyncArgs {}

/// Rebuild managed settings from the latest commit. No draft, history entry or
/// private folder is created on an account without a saved appearance.
pub fn sync_apps(paths: &AppearancePaths) -> Result<AppReport, ActionError> {
    if paths
        .theme_store()
        .saved_appearance()
        .map_err(revision::store_error)?
        .is_none()
    {
        return Ok(AppReport::default());
    }
    Ok(project(paths, revision::lock(paths)?, true))
}

pub(super) fn project(paths: &AppearancePaths, lock: AppearanceLock, retry: bool) -> AppReport {
    let files = if retry {
        lock.project_app_files()
    } else {
        lock.project_app_changes()
    };
    drop(lock);
    let ghostty = match files.ghostty {
        FileStatus::Written => ghostty::reload(paths),
        FileStatus::Unchanged if retry && files.revision != 0 => ghostty::reload(paths),
        status => status.into(),
    };
    AppReport {
        revision: files.revision,
        foot: files.foot.into(),
        ghostty,
        gtk3: files.gtk3.into(),
        gtk4: files.gtk4.into(),
    }
}
