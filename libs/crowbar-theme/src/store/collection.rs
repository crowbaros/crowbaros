// SPDX-License-Identifier: MIT

use super::{MAX_JSON_BYTES, read_bounded};
use crate::{Appearance, SCHEMA_VERSION, Theme, ThemeColors, validate_filename, validate_slug};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

const ORIGINALS: &str = include_str!("../../collection/originals.txt");
const COMMUNITY: &str = include_str!("../../collection/community.txt");
pub(super) const DIRECTORY: &str = "collection";

#[derive(Deserialize)]
struct Family {
    schema_version: u32,
    id: String,
    name: String,
    author: String,
    default_variant: String,
    #[serde(default)]
    defaults: Defaults,
    variants: BTreeMap<String, Variant>,
    wallpapers: BTreeMap<String, Picture>,
}

#[derive(Default, Deserialize)]
struct Defaults {
    wallpapers: Vec<String>,
}

#[derive(Deserialize)]
struct Variant {
    appearance: Appearance,
    colors: ThemeColors,
    wallpapers: Option<Vec<String>>,
    default_wallpaper: String,
}

#[derive(Deserialize)]
struct Picture {
    file: String,
}

pub(super) fn installed(system: &Path) -> Vec<Theme> {
    let collection = system.join(DIRECTORY);
    if !collection.is_dir() {
        return Vec::new();
    }
    ORIGINALS
        .lines()
        .chain(COMMUNITY.lines().filter_map(|line| line.split_whitespace().next()))
        .filter_map(|id| load_family(&collection, id))
        .flatten()
        .collect()
}

fn regular(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|meta| meta.is_file() && meta.nlink() == 1)
}

pub(super) fn picture(root: &Path, file: &str) -> Option<PathBuf> {
    let dir = root.join("wallpapers");
    crowbar_fs::refuse_symlink_ancestors(&dir).ok()?;
    let path = dir.join(file);
    regular(&path).then_some(path)
}

pub(super) fn is_original(id: &str) -> bool {
    ORIGINALS.lines().any(|family| family == id)
}

fn community_label(id: &str) -> Option<&'static str> {
    Some(match id {
        "catppuccin-latte" => "Latte",
        "catppuccin-frappe" => "Frappé",
        "catppuccin-macchiato" => "Macchiato",
        "catppuccin-mocha" => "Mocha",
        "dracula-classic" => "Classic",
        "dracula-alucard" => "Alucard",
        "gruvbox-dark" | "solarized-dark" | "nord" | "one-dark" => "Dark",
        "gruvbox-dark-hard" => "Dark Hard",
        "gruvbox-dark-soft" => "Dark Soft",
        "gruvbox-light-hard" => "Light Hard",
        "gruvbox-light-soft" => "Light Soft",
        "gruvbox-light" | "solarized-light" | "nord-light" | "tokyo-night-light" | "one-light" => "Light",
        "rose-pine-main" => "Main",
        "rose-pine-moon" => "Moon",
        "rose-pine-dawn" => "Dawn",
        "tokyo-night" => "Night",
        "tokyo-night-storm" => "Storm",
        _ => return None,
    })
}

pub(super) fn variant_label(id: &str, tone: Appearance, personal: bool) -> &'static str {
    if personal {
        return tone.label();
    }
    match id {
        "nullkeel-black" => "Black",
        "nullkeel-paper" => "Paper",
        "nullkeel-mono" => "Mono",
        _ if is_original(id) || id.strip_suffix("-daylight").is_some_and(is_original) => {
            if tone.is_dark() {
                "Dark"
            } else {
                "Daylight"
            }
        }
        _ => community_label(id).unwrap_or_else(|| tone.label()),
    }
}

impl Theme {
    /// The installed variant's display name, or the tone of a standalone design.
    pub fn variant_label(&self) -> &'static str {
        variant_label(&self.id, self.appearance, !self.builtin)
    }
}

fn choice(id: &str, name: &str, primary: &str, key: &str) -> Option<(String, String)> {
    let slug = format!("{id}-{key}");
    let label = match (id, key) {
        ("dracula", "alucard") => return Some((slug, "Alucard Classic".into())),
        ("nord" | "one-dark", "dark") | ("tokyo-night", "night") => return Some((id.into(), name.into())),
        ("one-dark", "light") => return Some(("one-light".into(), "One Light".into())),
        ("rose-pine", "main") => return Some((slug, name.into())),
        (_, "dark" | "daylight") if is_original(id) => {
            if key == primary {
                return Some((id.into(), name.into()));
            }
            if key == "dark" { "Dark" } else { "Daylight" }
        }
        _ => community_label(&slug)?,
    };
    Some((slug, format!("{name} {label}")))
}

fn load_family(collection: &Path, folder: &str) -> Option<Vec<Theme>> {
    let root = collection.join(folder);
    let path = root.join("theme.json");
    if !regular(&path) {
        return None;
    }
    crowbar_fs::refuse_symlink_ancestors(&root).ok()?;
    let bytes = read_bounded(&path, MAX_JSON_BYTES).ok()?;
    let family: Family = serde_json::from_slice(&bytes).ok()?;
    if family.schema_version != 2
        || family.id != folder
        || family.author.len() > 128
        || family.wallpapers.len() > 16
        || !family.variants.contains_key(&family.default_variant)
    {
        return None;
    }
    let art = root.join("wallpapers");
    let safe = crowbar_fs::refuse_symlink_ancestors(&art).is_ok();
    let mut available = BTreeSet::new();
    for picture in family.wallpapers.values() {
        validate_filename(&picture.file).ok()?;
        if safe && regular(&art.join(&picture.file)) {
            available.insert(&picture.file);
        }
    }
    let mut themes = Vec::new();
    for (key, variant) in family.variants {
        let (id, name) = choice(&family.id, &family.name, &family.default_variant, &key)?;
        validate_slug(&id).ok()?;
        let order = variant.wallpapers.as_ref().unwrap_or(&family.defaults.wallpapers);
        if name.len() > 128 || order.len() > 16 {
            return None;
        }
        let start = order.iter().position(|id| *id == variant.default_wallpaper)?;
        let mut backgrounds = Vec::new();
        for id in order[start..].iter().chain(&order[..start]) {
            let file = &family.wallpapers.get(id)?.file;
            if available.contains(file) {
                backgrounds.push(file.clone());
            }
        }
        themes.push(Theme {
            schema_version: SCHEMA_VERSION,
            id,
            name,
            author: family.author.clone(),
            credits: None,
            appearance: variant.appearance,
            colors: variant.colors,
            backgrounds,
            root_dir: Some(root.clone()),
            builtin: true,
        });
    }
    Some(themes)
}
