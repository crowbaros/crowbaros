// SPDX-License-Identifier: MIT

mod ghostty;
mod omarchy;
mod scheme;

pub use omarchy::import_omarchy;

use super::{PICTURE_LIMIT, Picture, WorkingTheme, check_name};
use crate::ActionError;
use crowbar_fs::ReadError;
use crowbar_theme::{
    Appearance, ThemeColors, color::Rgb, contrast_ratio, editing::Role, images, parse_hex, relative_luminance,
    validate_filename, validation::public_label_issue,
};
use serde::{Deserialize, Deserializer, Serialize};
use std::{
    fs::{self, File},
    io::Read,
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};

const MAX_PALETTE: u64 = 256 * 1024;
const MAX_ART: u64 = 128 * 1024 * 1024;
const MAX_ENTRIES: usize = 64;
const MAX_FIELDS: usize = 128;
const MAX_KEY: usize = 32;
const MAX_DETAIL: usize = MAX_FIELDS * (MAX_KEY + 2) + 256;

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImportFormat {
    Omarchy,
    Base16,
    Base24,
    Ghostty,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum ImportSource {
    Local { format: ImportFormat, path: PathBuf },
    Repository { format: ImportFormat, repository: String },
}

impl ImportSource {
    pub(super) fn read(&self, cancelled: &dyn Fn() -> bool) -> Result<Imported, ActionError> {
        match self {
            Self::Local { format, path } => import_palette(path, Some(*format)),
            Self::Repository {
                format: ImportFormat::Omarchy,
                repository,
            } => import_omarchy(repository, cancelled),
            Self::Repository { .. } => Err(ActionError::invalid_input(
                "Only Omarchy themes can use a GitHub repository.",
            )),
        }
    }
}

pub(super) fn source<'de, D: Deserializer<'de>>(d: D) -> Result<Option<ImportSource>, D::Error> {
    let fields = serde_json::Map::deserialize(d)?;
    if fields.get("format").is_some_and(|v| !v.is_string()) {
        return Err(serde::de::Error::custom("Use a palette format name."));
    }
    ImportSource::deserialize(serde_json::Value::Object(fields))
        .map(Some)
        .map_err(serde::de::Error::custom)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum ExportPolicy {
    PrivatePictures,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Mapping {
    desktop: String,
    terminal: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportReport {
    source: String,
    pub(super) credits: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::settings_store::deserialize_some"
    )]
    mapping: Option<Mapping>,
    inferred: String,
    skipped: String,
    export: ExportPolicy,
}

impl ImportReport {
    pub fn rows(&self) -> Vec<(&'static str, &str)> {
        let mut rows = vec![("Source", self.source.as_str()), ("Credits", self.credits.as_str())];
        if let Some(mapping) = &self.mapping {
            rows.push(("Desktop", &mapping.desktop));
            rows.push(("Terminal", &mapping.terminal));
        }
        let export = match self.export {
            ExportPolicy::PrivatePictures => {
                "Imported pictures stay private. Share colors only with permission and keep the credits."
            }
        };
        rows.push(("Inferred", &self.inferred));
        rows.push(("Skipped", &self.skipped));
        rows.push(("Export", export));
        rows
    }

    pub(super) fn valid(&self) -> bool {
        public_label_issue(&self.credits).is_none()
            && self.mapping.as_ref().is_none_or(|mapping| {
                public_label_issue(&mapping.desktop).is_none() && public_label_issue(&mapping.terminal).is_none()
            })
            && self
                .rows()
                .iter()
                .all(|(_, text)| !text.is_empty() && text.len() <= MAX_DETAIL && !text.contains(char::is_control))
    }
}

/// A new theme made from someone else's, not yet saved, and what was read from it.
#[derive(Clone, Debug)]
pub struct Imported {
    pub theme: WorkingTheme,
    pub report: ImportReport,
}

struct Palette {
    name: String,
    source: String,
    mapping: Option<Mapping>,
    credits: String,
    tone: Appearance,
    colors: ThemeColors,
    inferred: Vec<String>,
    skipped: Vec<String>,
    pictures: Vec<Picture>,
}

/// Preview an explicit format, or recognize one file chosen in Theme Studio.
pub fn import_palette(path: &Path, format: Option<ImportFormat>) -> Result<Imported, ActionError> {
    match format {
        Some(ImportFormat::Omarchy) => omarchy::read(path),
        Some(ImportFormat::Base16) => scheme::read(path, Some(scheme::System::Base16)),
        Some(ImportFormat::Base24) => scheme::read(path, Some(scheme::System::Base24)),
        Some(ImportFormat::Ghostty) => ghostty::read(path),
        None if path.ends_with(omarchy::FILE) => omarchy::read(path),
        None if path
            .extension()
            .is_none_or(|ext| ext.eq_ignore_ascii_case("ghostty") || ext.eq_ignore_ascii_case("conf")) =>
        {
            ghostty::read(path)
        }
        None if path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("yaml") || ext.eq_ignore_ascii_case("yml")) =>
        {
            scheme::read(path, None)
        }
        None => Err(ActionError::invalid_input(
            "Choose a Ghostty theme, an Omarchy colors.toml or a Base16 or Base24 YAML file.",
        )),
    }
}

fn imported(palette: Palette) -> Result<Imported, ActionError> {
    let report = ImportReport {
        source: palette.source,
        mapping: palette.mapping,
        credits: palette.credits,
        inferred: palette.inferred.join(", "),
        skipped: if palette.skipped.is_empty() {
            "Nothing".into()
        } else {
            palette.skipped.join(", ")
        },
        export: ExportPolicy::PrivatePictures,
    };
    if !report.valid() {
        return Err(ActionError::invalid_input(
            "Use short, plain labels and public credits in the palette.",
        ));
    }
    let name = if check_name(&palette.name).is_ok() {
        palette.name
    } else {
        "Imported colors".into()
    };
    let credits = Some(report.credits.clone());
    let mut theme = WorkingTheme::from_palette(name, palette.tone, palette.colors, credits);
    theme.pictures = palette.pictures;
    Ok(Imported { theme, report })
}

fn independent(theme: &mut WorkingTheme, roles: impl IntoIterator<Item = Role>) {
    let colors = theme.colors();
    for role in roles {
        theme.plan.set(role, Rgb::from_color(role.rgb(&colors)));
    }
}

fn label(text: &str) -> Result<String, ActionError> {
    if public_label_issue(text).is_some() {
        return Err(ActionError::invalid_input(
            "Use palette names and credits without paths, addresses or control characters.",
        ));
    }
    Ok(text.trim().to_owned())
}

fn rgb(key: &str, text: &str) -> Result<u32, ActionError> {
    let invalid = || ActionError::invalid_input(format!("Use a six-digit hex color for {key}."));
    if public_label_issue(text).is_some() {
        return Err(invalid());
    }
    parse_hex(text).map_err(|_| invalid())
}

fn on_accent(accent: u32) -> u32 {
    if contrast_ratio(accent, 0) > contrast_ratio(accent, 0xffffff) {
        0
    } else {
        0xffffff
    }
}

fn tone(canvas: u32, text: u32, inferred: &mut Vec<String>) -> Appearance {
    inferred.push("Tone".into());
    if relative_luminance(canvas) < relative_luminance(text) {
        Appearance::Dark
    } else {
        Appearance::Light
    }
}

fn invalid() -> ActionError {
    ActionError::invalid_input("Choose a palette with regular data files, safe names and no links.")
}

fn local(path: &Path) -> Result<&Path, ActionError> {
    let path = path.components().as_path();
    if !path.is_absolute() || path.components().any(|part| part == Component::ParentDir) {
        return Err(invalid());
    }
    crowbar_fs::refuse_symlink_ancestors(path).map_err(|_| invalid())?;
    Ok(path)
}

struct Data {
    file: File,
    bytes: Vec<u8>,
    executable: bool,
}

fn read(root: &Path, relative: &Path, limit: u64) -> Result<Data, ReadError> {
    let (mut file, meta) = crowbar_fs::open_regular_beneath_nofollow(root, relative, Some(limit))?;
    if meta.nlink() != 1 || meta.mode() & 0o7000 != 0 {
        return Err(ReadError::NotRegularFile);
    }
    let mut bytes = vec![0; meta.len() as usize];
    file.read_exact(&mut bytes)?;
    if !matches!(file.read(&mut [0]), Ok(0)) {
        return Err(ReadError::NotRegularFile);
    }
    Ok(Data {
        file,
        bytes,
        executable: meta.mode() & 0o111 != 0,
    })
}

fn palette_bytes(path: &Path, format: &str) -> Result<Vec<u8>, ActionError> {
    let path = local(path)?;
    let root = path.parent().ok_or_else(invalid)?;
    let file = Path::new(path.file_name().ok_or_else(invalid)?);
    match read(root, file, MAX_PALETTE) {
        Ok(data) if !data.executable => Ok(data.bytes),
        _ => Err(ActionError::invalid_input(format!(
            "Choose a regular {format} file up to 256 KiB, without links or executable permissions."
        ))),
    }
}

fn raster(path: &Path) -> Option<String> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "jpeg" | "jpg" => Some("jpg".into()),
        "tif" | "tiff" => Some("tiff".into()),
        other @ ("png" | "webp" | "bmp" | "gif") => Some(other.into()),
        _ => None,
    }
}

fn entries(dir: &Path) -> Result<Vec<PathBuf>, ActionError> {
    let entries = match fs::read_dir(local(dir)?) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(invalid()),
    };
    let mut names = Vec::new();
    for entry in entries {
        if names.len() == MAX_ENTRIES {
            return Err(ActionError::invalid_input(
                "Choose a backgrounds folder with at most 64 entries.",
            ));
        }
        names.push(PathBuf::from(entry.map_err(|_| invalid())?.file_name()));
    }
    Ok(names)
}

fn backgrounds(
    palette: &mut Palette,
    mut names: Vec<PathBuf>,
    mut load: impl FnMut(&Path, u64) -> Result<Data, ActionError>,
) -> Result<(), ActionError> {
    names.sort();
    let mut budget = MAX_ART;
    let (mut other, mut videos, mut capped, mut mismatched, mut executable) = (0, 0, 0, 0, 0);
    for name in names {
        let Some(format) = raster(&name) else {
            if name.extension().is_some_and(|ext| {
                ["mp4", "webm", "mov", "mkv"]
                    .iter()
                    .any(|kind| ext.eq_ignore_ascii_case(kind))
            }) {
                videos += 1;
            } else {
                other += 1;
            }
            continue;
        };
        if palette.pictures.len() == PICTURE_LIMIT {
            capped += 1;
            continue;
        }
        let label = name.to_str().ok_or_else(invalid)?;
        if validate_filename(label).is_err() || label.contains(char::is_control) || label.contains(':') {
            return Err(invalid());
        }
        let data = load(&name, budget.min(images::MAX_FILE))?;
        budget -= data.bytes.len() as u64;
        let detected = images::picture_name(&name, &data.bytes).map_err(ActionError::invalid_input)?;
        if raster(Path::new(&detected)).as_ref() != Some(&format) {
            mismatched += 1;
            continue;
        }
        if data.executable {
            executable += 1;
        }
        let picture = Picture::imported(label.to_owned(), data.file, data.bytes)?;
        palette.pictures.push(picture);
    }
    if palette.pictures.is_empty() {
        palette.skipped.push("No backgrounds found".into());
    }
    for (label, count) in [
        ("Video wallpapers", videos),
        ("Other background entries", other),
        ("Mismatched extensions", mismatched),
        ("Ignored executable bits on pictures", executable),
        ("Beyond 16 wallpapers", capped),
    ] {
        if count > 0 {
            palette.skipped.push(format!("{label} ({count})"));
        }
    }
    Ok(())
}
