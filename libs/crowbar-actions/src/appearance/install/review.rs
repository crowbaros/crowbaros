// SPDX-License-Identifier: MIT

use super::{
    ActionError, AppearancePaths, InstallReport, Release, ThemeInstallArgs, choice_id, display_name, prepare, taken,
};
use std::path::Path;

pub struct LocalReview {
    args: ThemeInstallArgs,
    checked: Release,
    name: String,
    collision: Option<String>,
    warnings: usize,
}

impl LocalReview {
    pub fn release(&self) -> &Release {
        &self.checked
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn collision(&self) -> Option<&str> {
        self.collision.as_deref()
    }

    pub fn warnings(&self) -> usize {
        self.warnings
    }
}

pub(super) fn local_source(manifest: &Path) -> Result<String, ActionError> {
    if !manifest.is_absolute() || !manifest.ends_with("theme.json") || !manifest.is_file() {
        return Err(ActionError::invalid_input("Choose theme.json inside a theme folder."));
    }
    manifest
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| ActionError::invalid_input("Choose a UTF-8 path."))
}

/// Check a local manifest and keep the reviewed identity without retaining image data.
pub fn review_local(paths: &AppearancePaths, manifest: &Path) -> Result<LocalReview, ActionError> {
    let mut args = ThemeInstallArgs {
        source: local_source(manifest)?,
        alias: None,
        sha256: None,
        review: true,
    };
    let mut item = prepare(paths, &args, None, &|| false)?;
    item.index()?;
    let store = paths.theme_store();
    let in_use = taken(&store);
    let release = &mut item.release;
    let collision = release.variants.values().find(|v| in_use(&v.id)).map(|v| v.id.clone());
    if collision.is_some() {
        let suffix = release
            .variants
            .keys()
            .filter(|key| *key != &release.default_variant)
            .map(|key| key.len() + 1)
            .max()
            .unwrap_or(0);
        let room = 64usize.saturating_sub(suffix);
        let id = (2..=99)
            .map(|n| {
                let serial = n.to_string();
                let end = release.family.len().min(room.saturating_sub(serial.len() + 1));
                if end == 0 {
                    serial
                } else {
                    format!("{}-{serial}", release.family[..end].trim_end_matches('-'))
                }
            })
            .find(|id| {
                id.len() <= room
                    && release
                        .variants
                        .keys()
                        .all(|key| !in_use(&choice_id(id, key, &release.default_variant)))
            })
            .ok_or_else(|| ActionError::conflict("Choose a different catalog ID with crowbar theme install --as."))?;
        for (key, theme) in &mut release.variants {
            theme.id = choice_id(&id, key, &release.default_variant);
            theme.name = display_name(&item.name, key, &release.default_variant, Some(&theme.id));
        }
        item.id.clone_from(&id);
        args.alias = Some(id);
        item.index()?;
    }
    args.sha256 = Some(item.release.sha256.clone());
    Ok(LocalReview {
        args,
        checked: item.release,
        name: item.name,
        collision,
        warnings: item.warnings,
    })
}

/// Install only if the reviewed files, resolved variants and parent pins still agree.
pub fn install_reviewed(paths: &AppearancePaths, review: LocalReview) -> Result<InstallReport, ActionError> {
    let changed = || ActionError::conflict("The theme changed. Review it again.");
    let item = prepare(paths, &review.args, None, &|| false).map_err(|error| {
        if error.kind == crate::ErrorKind::Conflict {
            changed()
        } else {
            error
        }
    })?;
    if item.release != review.checked {
        return Err(changed());
    }
    item.finish(paths, false, &|| false).map_err(|error| {
        if error.kind == crate::ErrorKind::Conflict {
            ActionError::conflict("The library changed. Review the theme again.")
        } else {
            error
        }
    })
}
