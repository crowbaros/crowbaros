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
        .filter_map(move |id| originals(&collection, id))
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

fn originals(collection: &Path, folder: &str) -> Option<Vec<Theme>> {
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
        let label = match key.as_str() {
            "dark" => "Dark",
            "daylight" => "Daylight",
            _ => return None,
        };
        let (id, name) = if key == family.default_variant {
            (family.id.clone(), family.name.clone())
        } else {
            (format!("{}-{key}", family.id), format!("{} {label}", family.name))
        };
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
            appearance: variant.appearance,
            colors: variant.colors,
            backgrounds,
            root_dir: Some(root.clone()),
            builtin: true,
        });
    }
    Some(themes)
}
