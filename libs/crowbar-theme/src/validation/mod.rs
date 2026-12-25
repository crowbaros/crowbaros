// SPDX-License-Identifier: MIT

mod files;
mod flatten;
mod json;
mod notices;
mod palette;
mod portable;
mod resolution;
#[cfg(test)]
mod tests;
mod v2;

pub use flatten::FlattenedBundle;
pub use portable::{Exclusion, LabelIssue, PortableBundle, WallpaperChoice, public_credits_issue, public_label_issue};
pub use resolution::{
    Artwork, Attribution, LocalCatalog, ResolvedBundle, ResolvedVariant, resolve_bundle, resolve_chain,
};
use resolution::{Budget, Parents};

use crate::Appearance;
use crowbar_fs::ReadError;
use files::Bundle;
use json::Field;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fmt, path::Path};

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
    Ok(read_bundle(path, Parents::Standalone(parent))?.report)
}

fn read_bundle(path: &Path, parents: Parents<'_>) -> Result<ResolvedBundle> {
    resolve(&Bundle::open(path, "")?, parents)
}

pub type PackageFiles = BTreeMap<String, Vec<u8>>;

/// Read only the exact dependency requested by a package.
pub fn package_parent(files: &PackageFiles) -> Result<Option<Parent>> {
    let bundle = Bundle::package(files)?;
    Field::new("", &bundle.manifest)
        .get("extends")
        .map(|f| v2::dependency(&f))
        .transpose()
}

/// Resolve in-memory package files before extraction. Parents are nearest first.
pub fn resolve_package(files: &PackageFiles, parents: &[PackageFiles]) -> Result<ResolvedBundle> {
    let bundle = Bundle::package(files)?;
    let resolved = resolve(&bundle, Parents::Packages(parents))?;
    if resolved.ancestors.len() != parents.len() {
        return Err(ValidationError::invalid("parents", "unexpected dependency"));
    }
    let mut declared = 1;
    if resolved.report.schema_version == LEGACY_BUNDLE_SCHEMA_VERSION {
        declared += resolved.wallpapers.len();
    } else {
        for group in ["variants", "wallpapers", "previews"] {
            if let Some(items) = bundle.manifest[group].as_object() {
                declared += items.values().filter(|item| item.get("file").is_some()).count();
            }
        }
    }
    if files.len() != declared {
        return Err(ValidationError::invalid(
            "theme.json",
            "the package has undeclared files",
        ));
    }
    Ok(resolved)
}

fn resolve(bundle: &Bundle<'_>, parents: Parents<'_>) -> Result<ResolvedBundle> {
    let mut budget = Budget::new(&parents);
    let root = Field::new("", &bundle.manifest);
    root.object()?;
    let version = match root.get("schema_version") {
        None if root.get("colors").is_some() => Some(u64::from(LEGACY_BUNDLE_SCHEMA_VERSION)),
        Some(field) => field.value.as_u64(),
        None => None,
    };
    match version {
        Some(v) if v == u64::from(BUNDLE_SCHEMA_VERSION) => v2::resolve(bundle, &root, &parents, &mut budget),
        Some(v) if v == u64::from(LEGACY_BUNDLE_SCHEMA_VERSION) => {
            if matches!(parents, Parents::Standalone(Some(_))) {
                return Err(ValidationError::invalid("parent", "v1 themes cannot extend a parent"));
            }
            check_legacy(bundle, &root, &mut budget)
        }
        _ => Err(ValidationError::invalid(
            "schema_version",
            "expected theme schema version 1 or 2",
        )),
    }
}

fn check_legacy(bundle: &Bundle<'_>, root: &Field<'_>, budget: &mut Budget) -> Result<ResolvedBundle> {
    root.only(&[
        "schema_version",
        "id",
        "name",
        "author",
        "credits",
        "appearance",
        "colors",
        "backgrounds",
    ])?;
    let id = root.require("id")?.slug()?.to_owned();
    let name = root.require("name")?;
    for label in [Some(&name), root.get("author").as_ref()].into_iter().flatten() {
        if label.text()?.len() > 128 {
            return Err(label.invalid("expected at most 128 bytes"));
        }
    }
    if let Some(field) = root.get("credits") {
        crate::validate_credits(field.text()?).map_err(|reason| field.invalid(reason))?;
    }
    let appearance = appearance(&root.require("appearance")?)?;
    let tone = appearance.as_str().to_owned();
    let mut warnings = Vec::new();
    let colors = palette::check(&root.require("colors")?, true, &mut warnings)?;
    let mut wallpapers = BTreeMap::new();
    let mut order = Vec::new();
    if let Some(files) = root.get("backgrounds") {
        let files = files.array()?;
        if files.len() > MAX_ITEMS {
            return Err(ValidationError::invalid(
                "backgrounds",
                "expected at most 16 backgrounds",
            ));
        }
        for (index, file) in files.iter().enumerate() {
            let field = Field::new(&format!("backgrounds[{index}]"), file);
            let filename = field.text()?.to_owned();
            if wallpapers.contains_key(&filename) {
                return Err(field.invalid("duplicate background file"));
            }
            let bytes = budget.image(bundle, "backgrounds", &field)?;
            order.push(filename.clone());
            wallpapers.insert(
                filename.clone(),
                Artwork {
                    file: filename,
                    attribution: Attribution::default(),
                    bytes,
                },
            );
        }
    }
    let report = ValidationReport {
        schema_version: LEGACY_BUNDLE_SCHEMA_VERSION,
        id,
        version: None,
        variants: vec![tone.clone()],
        default_variant: tone.clone(),
        extends: None,
        warnings,
        export_restrictions: vec!["Check redistribution rights for the v1 theme and its backgrounds.".into()],
    };
    let variant = ResolvedVariant {
        appearance,
        colors,
        default_wallpaper: order.first().cloned(),
        wallpapers: order,
    };
    Ok(ResolvedBundle {
        report,
        name: name.text()?.to_owned(),
        variants: BTreeMap::from([(tone, variant)]),
        wallpapers,
        attribution: Attribution::from_field(root)?,
        previews: Vec::new(),
        ancestors: Vec::new(),
    })
}

fn appearance(field: &Field<'_>) -> Result<Appearance> {
    let name = field.text()?;
    match name {
        "dark" => Ok(Appearance::Dark),
        "light" | "warm-paper" => Ok(Appearance::Light),
        _ => Err(field.invalid("expected dark or light")),
    }
}
