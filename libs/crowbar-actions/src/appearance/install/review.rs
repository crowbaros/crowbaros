// SPDX-License-Identifier: MIT

use super::{ActionError, AppearancePaths, InstallReport, Release, ThemeInstallArgs, check_ids, prepare};
use std::path::Path;

pub struct LocalReview {
    args: ThemeInstallArgs,
    checked: Release,
    warnings: usize,
}

impl LocalReview {
    pub fn release(&self) -> &Release {
        &self.checked
    }
    pub fn warnings(&self) -> usize {
        self.warnings
    }
}

/// Check a local manifest and keep the reviewed identity without retaining image data.
pub fn review_local(paths: &AppearancePaths, manifest: &Path) -> Result<LocalReview, ActionError> {
    if !manifest.is_absolute() || !manifest.ends_with("theme.json") || !manifest.is_file() {
        return Err(ActionError::invalid_input("Choose theme.json inside a theme folder."));
    }
    let mut args = ThemeInstallArgs {
        source: manifest
            .to_str()
            .ok_or_else(|| ActionError::invalid_input("Choose a UTF-8 path."))?
            .to_owned(),
        alias: None,
        sha256: None,
        review: true,
    };
    let item = prepare(paths, &args, None, &|| false)?;
    item.index()?;
    check_ids(&paths.theme_store(), &item.release)?;
    args.sha256 = Some(item.release.sha256.clone());
    Ok(LocalReview {
        args,
        checked: item.release,
        warnings: item.warnings,
    })
}

/// Install only if the reviewed files, resolved variants and parent pins still agree.
pub fn install_reviewed(paths: &AppearancePaths, review: LocalReview) -> Result<InstallReport, ActionError> {
    let item = prepare(paths, &review.args, None, &|| false)?;
    if item.release != review.checked {
        return Err(ActionError::conflict("The theme changed. Review it again."));
    }
    item.finish(paths, false, &|| false)
}
