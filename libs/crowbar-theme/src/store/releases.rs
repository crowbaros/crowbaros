// SPDX-License-Identifier: MIT

mod selection;

use super::{MAX_JSON_BYTES, read_bundle_file, revisions::files};
use crate::{SCHEMA_VERSION, Theme, validate_filename, validate_label, validate_slug};
pub(super) use selection::SELECTION;
pub use selection::{Installation, ReleaseRef, Selection, VERSIONS};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

pub const INDEX: &str = "release.json";
pub(super) const DIRECTORY: &str = "theme-releases";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Release {
    pub family: String,
    pub version: Option<String>,
    pub sha256: String,
    pub content_sha256: String,
    pub remote: Option<Remote>,
    pub parents: Vec<Dependency>,
    pub default_variant: String,
    pub variants: BTreeMap<String, Theme>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dependency {
    pub id: String,
    pub version: String,
    pub variant: String,
    pub content_sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Remote {
    pub repository: String,
    pub revision: String,
}

fn hex(value: &str, length: usize) -> bool {
    value.len() == length && value.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

impl Remote {
    /// Recognize the public GitHub project and full commit stored with a release.
    pub fn project<'a>(repository: &'a str, revision: &str) -> Option<&'a str> {
        if !hex(revision, 40) {
            return None;
        }
        Self::github_project(repository)
    }

    /// Return the owner and repository from a plain public GitHub URL.
    pub fn github_project(repository: &str) -> Option<&str> {
        let path = repository.strip_prefix("https://github.com/")?;
        let (owner, repo) = path.split_once('/')?;
        if owner.is_empty()
            || owner.len() > 39
            || owner.starts_with('-')
            || owner.ends_with('-')
            || !owner.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || repo.is_empty()
            || repo.len() > 100
            || repo.starts_with('.')
            || repo.contains("..")
            || repo.ends_with(".git")
            || !repo.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        {
            return None;
        }
        Some(path)
    }
}

/// The default variant takes the chosen catalog ID.
pub fn choice_id(id: &str, variant: &str, default: &str) -> String {
    if variant == default {
        id.to_owned()
    } else {
        format!("{id}-{variant}")
    }
}

impl Release {
    fn valid_for(&self, id: &str) -> bool {
        validate_slug(id).is_ok()
            && validate_slug(&self.family).is_ok()
            && self
                .version
                .as_deref()
                .is_none_or(|v| v.len() <= 128 && validate_label(v).is_ok())
            && hex(&self.sha256, 64)
            && hex(&self.content_sha256, 64)
            && self
                .remote
                .as_ref()
                .is_none_or(|r| Remote::project(&r.repository, &r.revision).is_some())
            && self.parents.len() <= 7
            && self.parents.iter().all(|pin| {
                validate_slug(&pin.id).is_ok()
                    && validate_slug(&pin.variant).is_ok()
                    && validate_label(&pin.version).is_ok()
                    && hex(&pin.content_sha256, 64)
            })
            && self.variants.contains_key(&self.default_variant)
            && self.variants.len() <= 16
            && self.variants.iter().all(|(key, theme)| {
                validate_slug(key).is_ok()
                    && theme.schema_version == SCHEMA_VERSION
                    && theme.id == choice_id(id, key, &self.default_variant)
                    && validate_slug(&theme.id).is_ok()
                    && theme.name.len() <= 128
                    && validate_label(&theme.name).is_ok()
                    && (theme.author.is_empty() || validate_label(&theme.author).is_ok())
                    && theme.credits.as_deref().is_none_or(|c| validate_label(c).is_ok())
                    && theme.backgrounds.len() <= 16
                    && theme
                        .backgrounds
                        .iter()
                        .all(|file| validate_filename(file).is_ok() && !file.contains(char::is_control))
            })
    }

    /// Encode only an index that fits the catalog reader's budget.
    pub fn index(&self, id: &str) -> Option<Vec<u8>> {
        if !self.valid_for(id) {
            return None;
        }
        let bytes = serde_json::to_vec(self).ok()?;
        (bytes.len() as u64 <= MAX_JSON_BYTES).then_some(bytes)
    }

    /// The release-relative location of the resolved wallpapers.
    pub fn art_folder(&self) -> &'static str {
        if !self.parents.is_empty() {
            "resolved"
        } else if self.version.is_some() {
            "source/wallpapers"
        } else {
            "source/backgrounds"
        }
    }

    /// The installed index and the digest of its bytes. An index written by an earlier version
    /// can encode differently today, so only the bytes identify it.
    fn read(root: &Path, id: &str) -> Option<(Self, String)> {
        validate_slug(id).ok()?;
        let bytes = read_bundle_file(root, Path::new(INDEX), MAX_JSON_BYTES).ok()?;
        let release: Self = serde_json::from_slice(&bytes).ok()?;
        release.valid_for(id).then(|| (release, files::digest(&bytes)))
    }
}

pub(super) const ART_FOLDERS: &[&str] = &["source/wallpapers", "source/backgrounds", "resolved"];

pub(super) fn picture(dir: &Path, root: &Path, file: &str) -> Option<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    crowbar_fs::refuse_symlink_ancestors(root).ok()?;
    let relative = root.strip_prefix(dir).ok()?;
    let mut components = relative.iter();
    let id = components.next()?.to_str()?;
    let (release, digest) = Release::read(root, id)?;
    if let Some(folder) = components.next()
        && (folder != VERSIONS || components.next()?.to_str()? != digest || components.next().is_some())
    {
        return None;
    }
    let path = Path::new(release.art_folder()).join(file);
    let (_, meta) = crowbar_fs::open_regular_beneath_nofollow(root, &path, None).ok()?;
    (meta.nlink() == 1).then(|| root.join(path))
}
