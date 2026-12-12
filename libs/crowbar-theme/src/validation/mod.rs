// SPDX-License-Identifier: MIT

mod files;
mod json;
mod palette;
#[cfg(test)]
mod tests;
mod v2;

use crate::Appearance;
use crowbar_fs::ReadError;
use files::Bundle;
use json::Field;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, fmt, path::Path};

/// Version of the theme authoring format, independent of saved preferences.
pub const BUNDLE_SCHEMA_VERSION: u32 = 2;
pub const LEGACY_BUNDLE_SCHEMA_VERSION: u32 = 1;

const MAX_ITEMS: usize = 16;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Parent {
    pub id: String,
    pub version: String,
    pub variant: String,
}

impl fmt::Display for Parent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}@{} ({})", self.id, self.version, self.variant)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ContrastWarning {
    pub path: String,
    pub against: String,
    pub ratio: f64,
    pub minimum: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ValidationReport {
    pub schema_version: u32,
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub default_variant: String,
    pub variants: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extends: Option<Parent>,
    pub warnings: Vec<ContrastWarning>,
    pub export_restrictions: Vec<String>,
}

#[derive(Debug)]
pub enum ValidationError {
    Invalid { path: String, message: String },
    Read { path: String, source: ReadError },
}

impl ValidationError {
    fn invalid(path: &str, message: impl fmt::Display) -> Self {
        Self::Invalid {
            path: path.to_owned(),
            message: message.to_string(),
        }
    }

    fn read(path: &str, source: ReadError) -> Self {
        Self::Read {
            path: path.to_owned(),
            source,
        }
    }

    pub fn path(&self) -> &str {
        let path = match self {
            Self::Invalid { path, .. } | Self::Read { path, .. } => path,
        };
        if path.is_empty() { "theme.json" } else { path }
    }
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: ", self.path())?;
        match self {
            Self::Invalid { message, .. } => f.write_str(message),
            Self::Read {
                source: ReadError::NotFound(_),
                ..
            } => f.write_str("missing local file"),
            Self::Read {
                source: ReadError::NotRegularFile,
                ..
            } => f.write_str("expected a regular file without links"),
            Self::Read { source, .. } => source.fmt(f),
        }
    }
}

impl std::error::Error for ValidationError {}

type Result<T> = std::result::Result<T, ValidationError>;

/// Check a local theme folder or manifest and its optional standalone parent.
/// No catalog, preferences, application settings or network are needed.
pub fn validate_bundle(path: &Path, parent: Option<&Path>) -> Result<ValidationReport> {
    let bundle = Bundle::open(path, "")?;
    let root = Field::new("", &bundle.manifest);
    root.object()?;
    let version = match root.get("schema_version") {
        None if root.get("colors").is_some() => Some(u64::from(LEGACY_BUNDLE_SCHEMA_VERSION)),
        Some(field) => field.value.as_u64(),
        None => None,
    };
    match version {
        Some(v) if v == u64::from(BUNDLE_SCHEMA_VERSION) => v2::validate(&bundle, &root, parent),
        Some(v) if v == u64::from(LEGACY_BUNDLE_SCHEMA_VERSION) => {
            if parent.is_some() {
                return Err(ValidationError::invalid("parent", "v1 themes cannot extend a parent"));
            }
            check_legacy(&bundle, &root)
        }
        _ => Err(ValidationError::invalid(
            "schema_version",
            "expected theme schema version 1 or 2",
        )),
    }
}

fn check_legacy(bundle: &Bundle<'_>, root: &Field<'_>) -> Result<ValidationReport> {
    root.only(&[
        "schema_version",
        "id",
        "name",
        "author",
        "appearance",
        "colors",
        "backgrounds",
    ])?;
    let id = root.require("id")?.slug()?.to_owned();
    let name = root.require("name")?;
    for label in [Some(name), root.get("author")].into_iter().flatten() {
        if label.text()?.len() > 128 {
            return Err(label.invalid("expected at most 128 bytes"));
        }
    }
    let tone = appearance(&root.require("appearance")?)?.as_str().to_owned();
    let mut warnings = Vec::new();
    palette::check(&root.require("colors")?, true, &mut warnings)?;
    if let Some(files) = root.get("backgrounds") {
        let files = files.array()?;
        if files.len() > MAX_ITEMS {
            return Err(ValidationError::invalid(
                "backgrounds",
                "expected at most 16 backgrounds",
            ));
        }
        let mut destinations = BTreeSet::new();
        for (index, file) in files.iter().enumerate() {
            let field = Field::new(&format!("backgrounds[{index}]"), file);
            if !destinations.insert(field.text()?) {
                return Err(field.invalid("duplicate background file"));
            }
            bundle.image("backgrounds", &field)?;
        }
    }
    Ok(ValidationReport {
        schema_version: LEGACY_BUNDLE_SCHEMA_VERSION,
        id,
        version: None,
        variants: vec![tone.clone()],
        default_variant: tone,
        extends: None,
        warnings,
        export_restrictions: vec!["Check redistribution rights for the v1 theme and its backgrounds.".into()],
    })
}

fn appearance(field: &Field<'_>) -> Result<Appearance> {
    let name = field.text()?;
    Appearance::ALL
        .into_iter()
        .find(|a| a.as_str() == name)
        .ok_or_else(|| field.invalid("expected dark, light or warm-paper"))
}
