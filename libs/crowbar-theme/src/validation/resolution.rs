// SPDX-License-Identifier: MIT

use super::{Parent, Result, ValidationReport, files::Bundle, json::Field, read_bundle};
use crate::{Appearance, ThemeColors, images};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

/// Explicit local paths keyed by family ID and exact release, including build metadata.
pub type LocalCatalog = BTreeMap<(String, String), PathBuf>;

/// Resolve a local family without installing anything or searching for dependencies.
pub fn resolve_bundle(path: &Path, catalog: &LocalCatalog) -> Result<ResolvedBundle> {
    read_bundle(path, Parents::Catalog(catalog))
}

/// Resolve and verify an explicit chain of local parents, nearest first.
pub fn resolve_chain(path: &Path, parents: &[PathBuf]) -> Result<ResolvedBundle> {
    let resolved = read_bundle(path, Parents::Chain(parents))?;
    if resolved.ancestors.len() != parents.len() {
        return Err(super::ValidationError::invalid(
            "parents",
            "supply only the declared parents, nearest first",
        ));
    }
    Ok(resolved)
}

#[derive(Debug)]
pub struct ResolvedBundle {
    pub report: ValidationReport,
    pub name: String,
    pub variants: BTreeMap<String, ResolvedVariant>,
    pub wallpapers: BTreeMap<String, Artwork>,
    pub attribution: Attribution,
    pub ancestors: Vec<(Parent, Attribution)>,
    /// Qualified preview IDs across the family. Preview pixels are never retained.
    pub previews: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ResolvedVariant {
    pub appearance: Appearance,
    pub colors: ThemeColors,
    /// Ordered wallpaper IDs for v2 or original background filenames for v1.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub wallpapers: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_wallpaper: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct Attribution {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credits: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
}

impl Attribution {
    pub(super) fn from_field(field: &Field<'_>) -> Result<Self> {
        Self::deserialize(field.value).map_err(|error| field.invalid(error))
    }
}

#[derive(Debug)]
pub struct Artwork {
    pub file: String,
    pub attribution: Attribution,
    pub bytes: Vec<u8>,
}

pub(super) enum Parents<'a> {
    Standalone(Option<&'a Path>),
    Catalog(&'a LocalCatalog),
    Chain(&'a [PathBuf]),
    Packages(&'a [super::PackageFiles]),
}

pub(super) const MAX_ART_BYTES: u64 = 128 * 1024 * 1024;

pub(super) struct Budget {
    entries: usize,
    image_bytes: u64,
    retain_wallpapers: bool,
}

impl Budget {
    pub(super) fn new(parents: &Parents<'_>) -> Self {
        Self {
            entries: 96,
            image_bytes: MAX_ART_BYTES,
            retain_wallpapers: !matches!(parents, Parents::Standalone(_)),
        }
    }

    pub(super) fn charge(&mut self, group: &Field<'_>) -> Result<()> {
        self.entries = self
            .entries
            .checked_sub(group.object()?.len())
            .ok_or_else(|| group.invalid("at most 96 variants and assets across the chain"))?;
        Ok(())
    }

    pub(super) fn image(&mut self, bundle: &Bundle<'_>, folder: &str, file: &Field<'_>) -> Result<Vec<u8>> {
        let limit = self.image_bytes.min(images::MAX_FILE);
        let bytes = bundle.image(folder, file, limit)?;
        self.image_bytes -= bytes.len() as u64;
        if self.retain_wallpapers && folder != "previews" {
            return Ok(bytes);
        }
        Ok(Vec::new())
    }
}
