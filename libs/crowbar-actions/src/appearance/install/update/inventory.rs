// SPDX-License-Identifier: MIT

use super::{ActionError, Package, Path, Prepared, Release, ReleaseRef};
use crowbar_theme::{images, validate_filename};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    os::unix::fs::MetadataExt,
};

#[derive(Default, PartialEq, Eq)]
pub(super) struct Inventory(pub BTreeMap<String, [u8; 32]>);

fn changed() -> ActionError {
    ActionError::conflict("Installed files are missing or changed. Restore the saved release before updating.")
}

impl Inventory {
    pub(super) fn staged(item: &Prepared) -> Result<Self, ActionError> {
        let mut files = BTreeMap::new();
        for (name, data) in &item.staged {
            let path = name.to_str().ok_or_else(changed)?;
            files.insert(path.to_owned(), Sha256::digest(data).into());
        }
        Ok(Self(files))
    }

    pub(super) fn read(root: &Path, release: &Release) -> Result<Self, ActionError> {
        let source = Package::folder(&root.join("source")).map_err(|_| changed())?;
        if source.digest() != release.content_sha256 {
            return Err(changed());
        }
        let mut files = BTreeMap::new();
        for (name, data) in source.files.into_iter().chain(source.notices) {
            files.insert(format!("source/{name}"), Sha256::digest(data).into());
        }
        let dir = root.join("resolved");
        if !release.parents.is_empty()
            && !matches!(dir.symlink_metadata(),Err(e) if e.kind()==std::io::ErrorKind::NotFound)
        {
            crowbar_fs::refuse_symlink_ancestors(&dir).map_err(|_| changed())?;
            let mut remaining = 128 * 1024 * 1024;
            for (i, entry) in dir.read_dir().map_err(|_| changed())?.enumerate() {
                let name = entry
                    .map_err(|_| changed())?
                    .file_name()
                    .into_string()
                    .map_err(|_| changed())?;
                if i >= 96 || validate_filename(&name).is_err() || name.contains(char::is_control) {
                    return Err(changed());
                }
                let limit = remaining.min(images::MAX_FILE);
                let (file, meta) = crowbar_fs::open_regular_beneath_nofollow(&dir, Path::new(&name), Some(limit))
                    .map_err(|_| changed())?;
                if meta.nlink() != 1 || meta.mode() & 0o7111 != 0 {
                    return Err(changed());
                }
                let mut hash = Sha256::new();
                let size = std::io::copy(&mut file.take(limit + 1), &mut hash).map_err(|_| changed())?;
                if size != meta.len() || size > limit {
                    return Err(changed());
                }
                remaining -= size;
                files.insert(format!("resolved/{name}"), hash.finalize().into());
            }
        }
        Ok(Self(files))
    }

    pub(super) fn reference(&self, id: &str, release: &Release, original: bool) -> Result<ReleaseRef, ActionError> {
        let files = super::digest(&self.0)?;
        let index = release.index_digest(id).ok_or_else(changed)?;
        let folder = release.art_folder();
        let mut wallpapers = BTreeSet::new();
        for name in release.variants.values().flat_map(|theme| &theme.backgrounds) {
            let sha256 = self
                .0
                .get(&format!("{folder}/{name}"))
                .ok_or_else(|| ActionError::conflict(format!("Missing installed wallpaper {name}.")))?;
            wallpapers.insert(ReleaseRef::wallpaper_digest(name, sha256));
        }
        Ok(ReleaseRef {
            original,
            index,
            files,
            wallpapers,
        })
    }

    pub(super) fn verified(
        root: &Path,
        id: &str,
        release: &Release,
        expected: &ReleaseRef,
    ) -> Result<Self, ActionError> {
        let files = Self::read(root, release)?;
        if files.reference(id, release, expected.original)? != *expected {
            return Err(changed());
        }
        Ok(files)
    }
}
