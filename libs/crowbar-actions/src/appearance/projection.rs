// SPDX-License-Identifier: MIT

use super::{AppReport, AppearancePaths, ghostty, revision};
use crate::ActionError;
use crowbar_theme::store::{AppearanceLock, FileStatus};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppearanceSyncArgs {}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Projection {
    Changes,
    All,
    Retry,
}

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
    Ok(project(paths, revision::lock(paths)?, Projection::Retry))
}

pub(super) fn project(paths: &AppearancePaths, lock: AppearanceLock, mode: Projection) -> AppReport {
    let files = match mode {
        Projection::Changes => lock.project_app_changes(),
        Projection::All | Projection::Retry => lock.project_app_files(),
    };
    drop(lock);
    let ghostty = match files.ghostty {
        FileStatus::Written => ghostty::reload(paths),
        FileStatus::Unchanged if mode == Projection::Retry && files.revision != 0 => ghostty::reload(paths),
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
