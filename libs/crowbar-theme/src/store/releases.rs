// SPDX-License-Identifier: MIT

use super::{MAX_JSON_BYTES, ThemeStore, read_bundle_file};
use crate::{SCHEMA_VERSION, Theme, validate_filename, validate_label, validate_slug};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

pub const INDEX: &str = "release.json";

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
            || !hex(revision, 40)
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

    fn read(root: &Path) -> Option<Self> {
        let id = root.file_name()?.to_str()?;
        validate_slug(id).ok()?;
        let bytes = read_bundle_file(root, Path::new(INDEX), MAX_JSON_BYTES).ok()?;
        let release: Self = serde_json::from_slice(&bytes).ok()?;
        release.valid_for(id).then_some(release)
    }
}

impl ThemeStore {
    /// Author releases are installed separately from editable personal themes.
    pub fn releases_dir(&self) -> PathBuf {
        self.config_dir().join("theme-releases")
    }

    /// Find the original installed source for a canonical family ID.
    pub fn release_source(&self, id: &str) -> Option<(PathBuf, Option<Release>)> {
        validate_slug(id).ok()?;
        let shipped = self.system_dir().join(super::collection::DIRECTORY).join(id);
        if shipped.is_dir() {
            return Some((shipped, None));
        }
        let root = self.releases_dir().join(id);
        let release = Release::read(&root)?;
        (release.family == id).then(|| (root.join("source"), Some(release)))
    }

    /// Read the small catalog indexes without decoding artwork or opening author files.
    pub fn installed_releases(&self) -> BTreeMap<PathBuf, Release> {
        let dir = self.releases_dir();
        if crowbar_fs::refuse_symlink_ancestors(&dir).is_err() {
            return BTreeMap::new();
        }
        dir.read_dir()
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let root = entry.path();
                Some((root.clone(), Release::read(&root)?))
            })
            .collect()
    }
}

pub(super) const ART_FOLDERS: &[&str] = &["source/wallpapers", "source/backgrounds", "resolved"];

pub(super) fn picture(root: &Path, file: &str) -> Option<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    crowbar_fs::refuse_symlink_ancestors(root).ok()?;
    let release = Release::read(root)?;
    let dir = if !release.parents.is_empty() {
        "resolved"
    } else if release.version.is_some() {
        "source/wallpapers"
    } else {
        "source/backgrounds"
    };
    let path = Path::new(dir).join(file);
    let (_, meta) = crowbar_fs::open_regular_beneath_nofollow(root, &path, None).ok()?;
    (meta.nlink() == 1).then(|| root.join(path))
}
