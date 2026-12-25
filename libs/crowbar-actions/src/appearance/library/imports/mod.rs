// SPDX-License-Identifier: MIT

mod ghostty;
pub mod marketplace;
mod omarchy;
mod scheme;

use super::{
    PICTURE_LIMIT, Picture, WorkingTheme, check_name,
    left::{MAX_ART, WallpapersLeft},
    pictures::raster,
    save::save_numbered,
    source::{Sourced, sourced},
};
use crate::{ActionError, appearance::AppearancePaths};
use crowbar_fs::ReadError;
use crowbar_ipc::root_helper::unseen;
use crowbar_theme::{
    Appearance, ThemeColors,
    color::Rgb,
    contrast_ratio,
    editing::Role,
    images, parse_hex, relative_luminance, validate_filename,
    validation::{public_credits_issue, public_label_issue},
};
use marketplace::{Address, MarketTheme};
use serde::{Deserialize, Deserializer, Serialize};
use std::{
    fmt::Write as _,
    fs::{self, File},
    io::Read,
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};

const MAX_PALETTE: u64 = 256 * 1024;
const MAX_ENTRIES: usize = 64;
const MAX_FIELDS: usize = 128;
const MAX_KEY: usize = 32;
const MAX_DETAIL: usize = MAX_FIELDS * (MAX_KEY + 2) + 256;

/// The most that wallpapers may weigh to come along with the colors unasked.
pub const LIGHT_PICTURES: u64 = 25_000_000;

/// How far an import from the network is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    /// Looking up the theme and its colors.
    Colors,
    /// Reading the wallpapers, in bytes.
    Pictures { read: u64, total: u64 },
}

/// How a caller follows and stops an import from the network. Both run on the importing thread.
#[derive(Clone, Copy)]
pub struct Watch<'a> {
    pub cancelled: &'a dyn Fn() -> bool,
    pub progress: &'a dyn Fn(Progress),
}

impl Watch<'_> {
    fn check(&self) -> Result<(), ActionError> {
        if (self.cancelled)() {
            Err(ActionError::conflict("Import cancelled."))
        } else {
            Ok(())
        }
    }
}

/// Save an imported theme under its own name, or the first free number after it, unless the caller
/// stops first. Wallpapers that stay behind can be found again with [`wallpapers_left`].
pub fn save_imported(
    paths: &AppearancePaths,
    imported: &Imported,
    cancelled: &dyn Fn() -> bool,
) -> Result<WorkingTheme, ActionError> {
    let progress = |_| ();
    let watch = Watch {
        cancelled,
        progress: &progress,
    };
    let mut saved = save_numbered(paths, &imported.theme, &|| watch.check())?;
    saved.follow_wallpaper(&paths.theme_store().display_appearance().unwrap_or_default());
    Ok(saved)
}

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
    Local {
        format: ImportFormat,
        path: PathBuf,
    },
    Remote {
        format: ImportFormat,
        /// A marketplace page or theme name, or a public GitHub repository.
        address: String,
        /// Read the wallpapers whatever they weigh.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        all_wallpapers: bool,
    },
}

impl ImportSource {
    pub(super) fn read(&self, paths: &AppearancePaths, cancelled: &dyn Fn() -> bool) -> Result<Imported, ActionError> {
        match self {
            Self::Local { format, path } => import_palette(path, Some(*format)),
            Self::Remote {
                format: ImportFormat::Omarchy,
                address,
                all_wallpapers,
            } => {
                let watch = Watch {
                    cancelled,
                    progress: &|_| (),
                };
                import_omarchy(paths, address, *all_wallpapers, watch)
            }
            Self::Remote { .. } => Err(ActionError::invalid_input(
                "Only Omarchy themes can come from an address.",
            )),
        }
    }
}

/// Read an Omarchy theme from its marketplace page or name, at the version the marketplace checked,
/// or from a public GitHub repository, without saving anything. Wallpapers over [`LIGHT_PICTURES`]
/// stay behind as [`WorkingTheme::left`] unless the caller wants all of them.
pub fn import_omarchy(
    paths: &AppearancePaths,
    address: &str,
    all_wallpapers: bool,
    watch: Watch<'_>,
) -> Result<Imported, ActionError> {
    watch.check()?;
    (watch.progress)(Progress::Colors);
    let market = paths.marketplace();
    let entry = match Address::parse(address)? {
        Address::GitHub(repository) => return omarchy::import(&market, &repository, None, all_wallpapers, watch),
        Address::Page(slug) => market.entry(&slug, watch)?.ok_or_else(|| marketplace::unknown(&slug))?,
        Address::Name(name) => market.named(&name, watch)?,
    };
    omarchy::import_entry(&market, &entry, all_wallpapers, watch)
}

/// Read a theme from the marketplace's list, as [`import_omarchy`] does for an address, at the
/// version the marketplace has checked by now. If the theme is gone from there or comes from
/// another repository than the list says, this is a conflict and the list has to be read again.
pub fn import_listed(
    paths: &AppearancePaths,
    theme: &MarketTheme,
    all_wallpapers: bool,
    watch: Watch<'_>,
) -> Result<Imported, ActionError> {
    watch.check()?;
    (watch.progress)(Progress::Colors);
    let market = paths.marketplace();
    let entry = market
        .entry(theme.slug(), watch)?
        .ok_or_else(|| ActionError::conflict(format!("“{}” is no longer in the Omarchy Marketplace.", theme.name())))?;
    if !entry.project.eq_ignore_ascii_case(theme.project()) {
        return Err(ActionError::conflict(format!(
            "“{}” has changed in the marketplace and now comes from another repository. Nothing was imported. Look at it again first.",
            theme.name()
        )));
    }
    omarchy::import_entry(&market, &entry, all_wallpapers, watch)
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
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::settings_store::deserialize_some"
    )]
    wallpapers_left: Option<WallpapersLeft>,
    export: ExportPolicy,
}

impl ImportReport {
    pub fn wallpapers_left(&self) -> Option<WallpapersLeft> {
        self.wallpapers_left
    }

    /// The repository, version and license of a theme from the network.
    pub fn sourced(&self) -> Option<Sourced<'_>> {
        sourced(&self.credits)
    }

    /// What to tell a person, one label and text each. The credits of a theme from the network
    /// already say what its source would.
    pub fn rows(&self) -> Vec<(&'static str, &str)> {
        let mut rows = vec![("Credits", self.credits.as_str())];
        if self.sourced().is_none() {
            rows.insert(0, ("Source", &self.source));
        }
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
        let credits = if self.sourced().is_some() {
            public_credits_issue(&self.credits)
        } else {
            public_label_issue(&self.credits)
        };
        credits.is_none()
            && self.mapping.as_ref().is_none_or(|mapping| {
                public_label_issue(&mapping.desktop).is_none() && public_label_issue(&mapping.terminal).is_none()
            })
            && self
                .rows()
                .iter()
                .chain(&[("Source", self.source.as_str())])
                .all(|(_, text)| !text.is_empty() && text.len() <= MAX_DETAIL && !text.contains(unseen))
    }
}

/// A new theme made from someone else's, not yet saved, and what was read from it.
#[derive(Clone, Debug)]
pub struct Imported {
    pub theme: WorkingTheme,
    pub report: ImportReport,
    /// How many video wallpapers were left out.
    pub videos: usize,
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

#[derive(Default)]
struct Skips {
    other: usize,
    videos: usize,
    capped: usize,
    mismatched: usize,
    executable: usize,
    unread: usize,
    large: usize,
    linked: usize,
}

impl Skips {
    fn entry(&mut self, name: &Path) {
        let video = |ext: &std::ffi::OsStr| {
            ["mp4", "webm", "mov", "mkv"]
                .iter()
                .any(|kind| ext.eq_ignore_ascii_case(kind))
        };
        if name.extension().is_some_and(video) {
            self.videos += 1;
        } else {
            self.other += 1;
        }
    }

    fn report(&self, skipped: &mut Vec<String>) {
        for (label, count) in [
            ("Video wallpapers", self.videos),
            ("Other background entries", self.other),
            ("Mismatched extensions", self.mismatched),
            ("Ignored executable bits on pictures", self.executable),
            ("Beyond 16 wallpapers", self.capped),
            ("Pictures that cannot be read", self.unread),
            ("Pictures that are too large", self.large),
            ("Pictures that are only links", self.linked),
        ] {
            if count > 0 {
                skipped.push(format!("{label} ({count})"));
            }
        }
    }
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
        wallpapers_left: None,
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
    theme.selected = (!palette.pictures.is_empty()).then_some(0);
    theme.pictures = palette.pictures;
    theme.kept = theme.wallpaper().map(str::to_owned);
    Ok(Imported {
        theme,
        report,
        videos: 0,
    })
}

fn independent(theme: &mut WorkingTheme, roles: impl IntoIterator<Item = Role>) {
    let colors = theme.colors();
    for role in roles {
        theme.plan.set(role, Rgb::from_color(role.rgb(&colors)));
    }
}

fn segment(name: &str) -> String {
    let mut value = String::new();
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            value.push(char::from(b));
        } else {
            let _ = write!(value, "%{b:02X}");
        }
    }
    value
}

fn is_public_label(text: &str) -> bool {
    public_label_issue(text).is_none() && !text.contains(unseen)
}

fn label(text: &str) -> Result<String, ActionError> {
    if !is_public_label(text) {
        return Err(ActionError::invalid_input(
            "Use palette names and credits without paths, addresses or control characters.",
        ));
    }
    Ok(text.trim().to_owned())
}

fn rgb(key: &str, text: &str) -> Result<u32, ActionError> {
    let invalid = || ActionError::invalid_input(format!("Use a six-digit hex color for {key}."));
    if !is_public_label(text) {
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
    let mut skips = Skips::default();
    for name in names {
        let Some(format) = raster(&name) else {
            skips.entry(&name);
            continue;
        };
        if palette.pictures.len() == PICTURE_LIMIT {
            skips.capped += 1;
            continue;
        }
        let label = name.to_str().ok_or_else(invalid)?;
        if validate_filename(label).is_err() || label.contains(unseen) || label.contains(':') {
            return Err(invalid());
        }
        let data = load(&name, budget.min(images::MAX_FILE))?;
        budget -= data.bytes.len() as u64;
        let detected = images::picture_name(&name, &data.bytes).map_err(ActionError::invalid_input)?;
        if raster(Path::new(&detected)).as_ref() != Some(&format) {
            skips.mismatched += 1;
            continue;
        }
        if data.executable {
            skips.executable += 1;
        }
        let picture = Picture::imported(label.to_owned(), data.file, data.bytes)?;
        palette.pictures.push(picture);
    }
    if palette.pictures.is_empty() {
        palette.skipped.push("No backgrounds found".into());
    }
    skips.report(&mut palette.skipped);
    Ok(())
}
