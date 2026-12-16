// SPDX-License-Identifier: MIT

use super::Package;
use crate::ActionError;
use crowbar_theme::{
    ThemeStore,
    store::releases::Dependency,
    validation::{PackageFiles, ResolvedBundle, ValidationError, package_parent, resolve_package},
};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

fn invalid(error: ValidationError) -> ActionError {
    ActionError::invalid_input(error.to_string())
}

pub(super) fn resolve(store: &ThemeStore, package: &Package) -> Result<(ResolvedBundle, Vec<Dependency>), ActionError> {
    let mut parents = Vec::<PackageFiles>::new();
    let mut pins = Vec::<Dependency>::new();
    let mut prior = package.artwork;
    let mut expected = Vec::new();
    while let Some(pin) = package_parent(parents.last().unwrap_or(&package.files)).map_err(invalid)? {
        if pins.len() >= 7 || pins.iter().any(|p| p.id == pin.id && p.version == pin.version) {
            return Err(ActionError::invalid_input(
                "A theme needs at most seven distinct parents.",
            ));
        }
        let missing = || ActionError::invalid_input(format!("Install the exact parent {pin} first."));
        let (folder, installed) = store.release_source(&pin.id).ok_or_else(missing)?;
        if installed
            .as_ref()
            .is_some_and(|release| release.version.as_ref() != Some(&pin.version))
        {
            return Err(missing());
        }
        let parent = Package::with_artwork(&folder, prior)?;
        prior = parent.artwork;
        let digest = parent.digest();
        if let Some(release) = installed {
            if digest != release.content_sha256 {
                return Err(ActionError::conflict(format!("Installed parent {pin} changed.")));
            }
            expected.push((pins.len() + 1, release.parents));
        }
        pins.push(Dependency {
            id: pin.id,
            variant: pin.variant,
            version: pin.version,
            content_sha256: digest,
        });
        parents.push(parent.files);
    }
    if expected
        .into_iter()
        .any(|(offset, ancestors)| ancestors != pins[offset..])
    {
        return Err(ActionError::conflict(
            "An installed parent uses different dependencies.",
        ));
    }
    let resolved = resolve_package(&package.files, &parents).map_err(invalid)?;
    Ok((resolved, pins))
}

pub(super) fn retain_art(bundle: &mut ResolvedBundle) -> Result<BTreeMap<PathBuf, Vec<u8>>, ActionError> {
    let mut files = BTreeMap::new();
    if !bundle.ancestors.is_empty() {
        for (id, picture) in &mut bundle.wallpapers {
            let extension = Path::new(&picture.file)
                .extension()
                .and_then(|s| s.to_str())
                .ok_or_else(|| ActionError::invalid_input("Missing wallpaper type."))?;
            picture.file = format!("{id}.{extension}");
            files.insert(
                Path::new("resolved").join(&picture.file),
                std::mem::take(&mut picture.bytes),
            );
        }
    }
    Ok(files)
}

pub(super) fn check_parents(store: &ThemeStore, pins: &[Dependency]) -> Result<(), ActionError> {
    let changed = || ActionError::conflict("A parent release changed. Review the theme again.");
    for (index, pin) in pins.iter().enumerate() {
        let (root, installed) = store.release_source(&pin.id).ok_or_else(changed)?;
        if installed.is_some_and(|r| {
            r.version.as_ref() != Some(&pin.version)
                || r.content_sha256 != pin.content_sha256
                || r.parents != pins[index + 1..]
        }) || Package::folder(&root).map_err(|_| changed())?.digest() != pin.content_sha256
        {
            return Err(changed());
        }
    }
    Ok(())
}
