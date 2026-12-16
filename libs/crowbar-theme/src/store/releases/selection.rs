// SPDX-License-Identifier: MIT

use super::{Release, hex};
use crate::{
    store::{AppearanceLock, ThemeStore, revisions::files},
    validate_filename, validate_slug,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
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
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub generation: u64,
    pub pinned: bool,
    pub current: Option<ReleaseRef>,
    pub previous: Option<ReleaseRef>,
    pub backgrounds: BTreeMap<String, String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Installation {
    pub root: PathBuf,
    pub selection: Selection,
    pub release: Release,
}

impl Release {
    /// Identify the catalog projection, including its parent pins and provenance.
    pub fn index_digest(&self, id: &str) -> Option<String> {
        Some(files::digest(&self.index(id)?))
    }
}

impl ReleaseRef {
    fn valid(&self) -> bool {
        hex(&self.index, 64) && hex(&self.files, 64)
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
        let release = Release::read(&root, id)?;
        (release.index_digest(id)? == self.index).then_some((root, release))
    }
}

impl Selection {
    fn valid(&self) -> bool {
        self.generation > 0
            && self.current.as_ref().is_some_and(ReleaseRef::valid)
            && self.previous.as_ref().is_none_or(ReleaseRef::valid)
            && self.current != self.previous
            && self.backgrounds.len() <= 16
            && self.backgrounds.iter().all(|(id, name)| {
                validate_slug(id).is_ok() && validate_filename(name).is_ok() && !name.contains(char::is_control)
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

impl ThemeStore {
    /// The installed family ID for a visible variant, including aliases.
    pub fn release_id<'a>(&self, theme: &'a crate::Theme) -> Option<&'a str> {
        if !theme.builtin {
            return None;
        }
        let root = theme.root_dir.as_ref()?.strip_prefix(self.releases_dir()).ok()?;
        let id = root.iter().next()?.to_str()?;
        validate_slug(id).ok()?;
        Some(id)
    }

    /// Read the selected release, or the original edition before the first catalog change.
    pub fn installation(&self, id: &str) -> Option<Installation> {
        validate_slug(id).ok()?;
        let dir = self.releases_dir().join(id);
        let selection = Selection::read(&dir)?;
        let (root, release) = if let Some(current) = &selection.current {
            current.read(self, id)?
        } else {
            let release = Release::read(&dir, id)?;
            (dir, release)
        };
        Some(Installation {
            root,
            selection,
            release,
        })
    }

    pub(in crate::store) fn installations(&self) -> impl Iterator<Item = Installation> {
        let dir = self.releases_dir();
        let entries = crowbar_fs::refuse_symlink_ancestors(&dir).and_then(|()| dir.read_dir());
        let mut items = entries
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| self.installation(entry.file_name().to_str()?))
            .collect::<Vec<_>>();
        items.sort_by(|a, b| a.root.cmp(&b.root));
        items.into_iter()
    }
}

impl AppearanceLock {
    /// Publish a single catalog decision without writing the active appearance or its history.
    pub fn select_release(&self, id: &str, expected: &Installation, next: &Selection) -> io::Result<()> {
        let changed = || io::Error::new(io::ErrorKind::WouldBlock, "The release changed. Review it again.");
        if self.store.installation(id).as_ref() != Some(expected)
            || !next.valid()
            || expected.selection.generation.checked_add(1) != Some(next.generation)
            || next
                .current
                .as_ref()
                .and_then(|item| item.read(&self.store, id))
                .is_none()
        {
            return Err(changed());
        }
        let bytes = serde_json::to_vec(next)?;
        if bytes.len() as u64 > LIMIT {
            return Err(changed());
        }
        files::replace(&self.store.releases_dir().join(id).join(SELECTION), &bytes)
    }
}
