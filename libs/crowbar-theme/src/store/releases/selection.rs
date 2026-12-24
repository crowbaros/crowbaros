// SPDX-License-Identifier: MIT

use super::{Release, hex};
use crate::{
    store::{AppearanceLock, ThemeStore, revisions::files},
    validate_filename, validate_slug,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::{Path, PathBuf},
};

pub const VERSIONS: &str = "versions";
pub(in crate::store) const SELECTION: &str = "selection.json";
const LIMIT: u64 = 32 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseRef {
    pub original: bool,
    pub index: String,
    pub files: String,
    pub wallpapers: BTreeSet<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub generation: u64,
    pub pinned: bool,
    pub current: Option<ReleaseRef>,
    pub previous: Option<ReleaseRef>,
    pub backgrounds: BTreeMap<String, String>,
    pub previous_backgrounds: BTreeMap<String, String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Installation {
    pub root: PathBuf,
    pub selection: Selection,
    pub release: Release,
    /// The SHA-256 of the index file, which a [`ReleaseRef`] to this edition names.
    pub index: String,
}

impl Release {
    /// Identify the index this release would be written as. An installed one has [`Installation::index`].
    pub fn index_digest(&self, id: &str) -> Option<String> {
        Some(files::digest(&self.index(id)?))
    }
}

impl ReleaseRef {
    /// Bind an installed wallpaper's filename to the SHA-256 of the accepted bytes.
    pub fn wallpaper_digest(name: &str, sha256: &[u8; 32]) -> String {
        files::digest(&[name.as_bytes(), sha256].concat())
    }

    fn valid(&self) -> bool {
        hex(&self.index, 64)
            && hex(&self.files, 64)
            && self.wallpapers.len() <= 96
            && self.wallpapers.iter().all(|value| hex(value, 64))
    }

    /// Open a retained edition under its catalog ID without following a changed selection.
    pub fn read(&self, store: &ThemeStore, id: &str) -> Option<(PathBuf, Release)> {
        validate_slug(id).ok()?;
        if !self.valid() {
            return None;
        }
        let mut root = store.releases_dir().join(id);
        if !self.original {
            root = root.join(VERSIONS).join(&self.index);
        }
        crowbar_fs::refuse_symlink_ancestors(&root).ok()?;
        let (release, digest) = Release::read(&root, id)?;
        (digest == self.index).then_some((root, release))
    }
}

impl Selection {
    fn valid(&self) -> bool {
        self.generation > 0
            && self.current.as_ref().is_some_and(ReleaseRef::valid)
            && self.previous.as_ref().is_none_or(ReleaseRef::valid)
            && self.current != self.previous
            && (self.previous.is_some() || self.previous_backgrounds.is_empty())
            && [&self.backgrounds, &self.previous_backgrounds].iter().all(|choices| {
                choices.len() <= 16
                    && choices.iter().all(|(id, name)| {
                        validate_slug(id).is_ok() && validate_filename(name).is_ok() && !name.contains(char::is_control)
                    })
            })
    }

    fn read(dir: &Path) -> Option<Self> {
        let Some(bytes) = files::read(&dir.join(SELECTION), LIMIT).ok()? else {
            return Some(Self::default());
        };
        let selection: Self = serde_json::from_slice(&bytes).ok()?;
        selection.valid().then_some(selection)
    }
}

impl Installation {
    pub(in crate::store) fn open(store: &ThemeStore, id: &str) -> Option<Installation> {
        validate_slug(id).ok()?;
        let dir = store.releases_dir().join(id);
        let selection = Selection::read(&dir)?;
        let (root, release, index) = if let Some(current) = &selection.current {
            let (root, release) = current.read(store, id)?;
            (root, release, current.index.clone())
        } else {
            let (release, index) = Release::read(&dir, id)?;
            (dir, release, index)
        };
        Some(Installation {
            root,
            selection,
            release,
            index,
        })
    }

    pub(in crate::store) fn all(store: &ThemeStore) -> impl Iterator<Item = Installation> {
        let dir = store.releases_dir();
        let entries = crowbar_fs::refuse_symlink_ancestors(&dir).and_then(|()| dir.read_dir());
        let mut items = entries
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| Self::open(store, entry.file_name().to_str()?))
            .collect::<Vec<_>>();
        items.sort_by(|a, b| a.root.cmp(&b.root));
        items.into_iter()
    }
}

impl Selection {
    /// Publish a single catalog decision without writing the active appearance.
    pub fn publish(&self, writer: &AppearanceLock, id: &str, expected: &Installation) -> io::Result<()> {
        let changed = || io::Error::new(io::ErrorKind::WouldBlock, "The release changed. Review it again.");
        if writer.store.installation(id).as_ref() != Some(expected)
            || !self.valid()
            || expected.selection.generation.checked_add(1) != Some(self.generation)
            || self
                .current
                .as_ref()
                .and_then(|item| item.read(&writer.store, id))
                .is_none()
        {
            return Err(changed());
        }
        let bytes = serde_json::to_vec(self)?;
        if bytes.len() as u64 > LIMIT {
            return Err(changed());
        }
        files::replace(&writer.store.releases_dir().join(id).join(SELECTION), &bytes)
    }
}
