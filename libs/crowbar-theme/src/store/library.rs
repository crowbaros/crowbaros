// SPDX-License-Identifier: MIT
//! One list of themes, whoever made them, and what the person decided about them.

use super::{
    MAX_JSON_BYTES, ThemeStore, collection, contained, read_bounded, releases,
    revisions::{APPEARANCE_LOCK, files, legacy},
};
#[cfg(feature = "images")]
use crate::{ActiveTheme, wallpaper};
use crate::{
    SCHEMA_VERSION, Theme,
    builtin::{builtin_order, builtin_themes},
    validate_filename, validate_slug,
};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
};

pub const LIBRARY_FILE_NAME: &str = "library.json";
const OLD_FAVORITES: &str = "theme-favorites.json";
const FAVORITES: usize = 128;
const HIDDEN: usize = 1024;

/// Where a theme came from. An edited one keeps the origin of the theme beneath it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeOrigin {
    Shipped,
    Installed,
    Personal,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LibraryTheme {
    pub theme: Theme,
    pub origin: ThemeOrigin,
    /// The person edited it, and its original can be brought back.
    pub modified: bool,
    pub hidden: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Decisions {
    schema_version: u32,
    #[serde(default)]
    favorites: Vec<String>,
    #[serde(default)]
    hidden: BTreeSet<String>,
}

impl Decisions {
    pub(super) fn forget(&mut self, id: &str) -> bool {
        let before = self.favorites.len();
        self.favorites.retain(|entry| entry != id);
        self.favorites.len() != before
    }

    pub(super) fn hide(&mut self, id: &str) -> io::Result<bool> {
        if self.hidden.len() >= HIDDEN {
            return Err(refused("Restore a hidden theme before hiding another."));
        }
        Ok(self.hidden.insert(id.to_owned()))
    }

    pub(super) fn restore(&mut self, id: &str) -> bool {
        self.hidden.remove(id)
    }

    fn valid(&self) -> bool {
        self.schema_version == SCHEMA_VERSION
            && self.favorites.len() <= FAVORITES
            && self.hidden.len() <= HIDDEN
            && self
                .favorites
                .iter()
                .chain(&self.hidden)
                .all(|id| validate_slug(id).is_ok())
    }
}

fn refused(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

impl ThemeStore {
    fn library_path(&self) -> PathBuf {
        self.user_themes_dir().join(LIBRARY_FILE_NAME)
    }

    fn old_favorites(&self) -> Option<Vec<String>> {
        let bytes = files::read(&self.config_dir().join(OLD_FAVORITES), MAX_JSON_BYTES).ok()??;
        legacy::favorites(&bytes)
    }

    pub(super) fn decisions(&self) -> io::Result<Decisions> {
        let Some(bytes) = files::read(&self.library_path(), MAX_JSON_BYTES)? else {
            return Ok(Decisions {
                schema_version: SCHEMA_VERSION,
                favorites: self.old_favorites().unwrap_or_default(),
                hidden: BTreeSet::new(),
            });
        };
        serde_json::from_slice::<Decisions>(&bytes)
            .ok()
            .filter(Decisions::valid)
            .ok_or_else(|| files::invalid("The list of favorite and hidden themes cannot be read."))
    }

    pub(super) fn save_decisions(&self, decisions: &Decisions) -> io::Result<()> {
        let old = self.old_favorites();
        files::replace(&self.library_path(), &files::json_bytes(decisions)?)?;
        if old.is_some() {
            let _ = fs::remove_file(self.config_dir().join(OLD_FAVORITES));
        }
        Ok(())
    }

    /// Favorite theme IDs, or an error if they cannot be read.
    pub fn favorites(&self) -> io::Result<Vec<String>> {
        Ok(self.decisions()?.favorites)
    }

    pub fn set_favorite(&self, id: &str, favorite: bool) -> io::Result<()> {
        validate_slug(id).map_err(|message| refused(&message))?;
        let _lock = files::lock(&self.config_dir().join(APPEARANCE_LOCK))?;
        let mut decisions = self.decisions()?;
        if decisions.favorites.iter().any(|entry| entry == id) == favorite {
            return Ok(());
        }
        if !favorite {
            decisions.forget(id);
        } else if decisions.favorites.len() < FAVORITES {
            decisions.favorites.push(id.to_owned());
        } else {
            return Err(refused("Remove a favorite before adding another."));
        }
        self.save_decisions(&decisions)
    }

    /// Bring back a hidden theme as it was.
    pub fn restore_theme(&self, id: &str) -> io::Result<LibraryTheme> {
        let _lock = files::lock(&self.config_dir().join(APPEARANCE_LOCK))?;
        let mut decisions = self.decisions()?;
        if !self.library_theme(id).is_some_and(|entry| entry.hidden) || !decisions.restore(id) {
            return Err(refused("This theme is not hidden."));
        }
        self.save_decisions(&decisions)?;
        self.library_theme(id).ok_or_else(|| refused("Theme not found."))
    }

    fn installed(&self) -> BTreeMap<String, LibraryTheme> {
        let entry = |mut theme: Theme, origin| {
            theme.builtin = true;
            let entry = LibraryTheme {
                theme,
                origin,
                modified: false,
                hidden: false,
            };
            (entry.theme.id.clone(), entry)
        };
        let mut by_id: BTreeMap<String, LibraryTheme> = builtin_themes()
            .into_iter()
            .chain(collection::installed(self.system_dir()))
            .chain(scan_theme_dir(self.system_dir()))
            .map(|theme| entry(theme, ThemeOrigin::Shipped))
            .collect();
        for item in releases::Installation::all(self) {
            let variants = item.release.variants;
            if variants.values().any(|theme| by_id.contains_key(&theme.id)) {
                continue;
            }
            for mut theme in variants.into_values() {
                if let Some(name) = item.selection.backgrounds.get(&theme.id)
                    && let Some(index) = theme.backgrounds.iter().position(|file| file == name)
                {
                    theme.backgrounds.rotate_left(index);
                }
                theme.root_dir = Some(item.root.clone());
                by_id.extend([entry(theme, ThemeOrigin::Installed)]);
            }
        }
        by_id
    }

    /// Every theme, each ID once, including the hidden ones. Shipped themes come first in their
    /// own order, and the rest by name. Editing a theme does not move it.
    pub fn library(&self) -> Vec<LibraryTheme> {
        let hidden = self.decisions().map_or_default(|decisions| decisions.hidden);
        let mut by_id = self.installed();
        for mut theme in scan_theme_dir(&self.user_themes_dir()) {
            let beneath = by_id.remove(&theme.id);
            theme.original = beneath.as_ref().and_then(|entry| entry.theme.root_dir.clone());
            self.drop_missing_backgrounds(&mut theme, beneath.as_ref().map(|entry| &entry.theme));
            let entry = LibraryTheme {
                origin: beneath.as_ref().map_or(ThemeOrigin::Personal, |entry| entry.origin),
                modified: beneath.is_some(),
                hidden: false,
                theme,
            };
            by_id.insert(entry.theme.id.clone(), entry);
        }
        let mut themes: Vec<LibraryTheme> = by_id.into_values().collect();
        for entry in &mut themes {
            entry.hidden = entry.origin != ThemeOrigin::Personal && hidden.contains(&entry.theme.id);
        }
        themes.sort_by(|a, b| match (builtin_order(&a.theme.id), builtin_order(&b.theme.id)) {
            (Some(a), Some(b)) => a.cmp(&b),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => (a.origin == ThemeOrigin::Personal)
                .cmp(&(b.origin == ThemeOrigin::Personal))
                .then_with(|| a.theme.name.to_lowercase().cmp(&b.theme.name.to_lowercase()))
                .then_with(|| a.theme.id.cmp(&b.theme.id)),
        });
        themes
    }

    fn drop_missing_backgrounds(&self, theme: &mut Theme, original: Option<&Theme>) {
        let mut found = theme.backgrounds.clone();
        found.retain(|name| self.resolve_background_path(theme, Some(name)).is_some());
        theme.backgrounds = match original {
            Some(original) if found.is_empty() && !theme.backgrounds.is_empty() => original.backgrounds.clone(),
            _ => found,
        };
    }

    /// The themes to offer, without the hidden ones.
    pub fn list_themes(&self) -> Vec<Theme> {
        self.library()
            .into_iter()
            .filter(|entry| !entry.hidden)
            .map(|entry| entry.theme)
            .collect()
    }

    /// Look up a theme by ID, even a hidden one.
    pub fn get_theme(&self, id: &str) -> Option<Theme> {
        self.library_theme(id).map(|entry| entry.theme)
    }

    pub fn library_theme(&self, id: &str) -> Option<LibraryTheme> {
        validate_slug(id).ok()?;
        self.library().into_iter().find(|entry| entry.theme.id == id)
    }

    /// Match a bundled wallpaper to its installed original, including the published pixels.
    #[cfg(feature = "images")]
    pub fn original_family(&self, active: &ActiveTheme, info: &wallpaper::Info, rgba: &[u8]) -> Option<String> {
        if info.origin != wallpaper::Origin::Bundled || active.background_revision.as_ref() != Some(&info.revision) {
            return None;
        }
        let file = active.background.as_deref()?;
        let theme = self.get_theme(&active.theme_id)?;
        let family = self.collection_family(&theme, file)?;
        let path = self.resolve_background_path(&theme, Some(file))?;
        if active.background_path.as_ref() != Some(&path) {
            return None;
        }
        let image = crate::images::load(&path).ok()?;
        if image.dimensions() != (info.width, info.height) || image.as_raw() != rgba {
            return None;
        }
        Some(family.to_owned())
    }

    /// The shipped or installed theme with this ID, as it is beneath the person's edits.
    pub fn original_theme(&self, id: &str) -> Option<Theme> {
        self.installed().remove(id).map(|entry| entry.theme)
    }
}

fn scan_theme_dir(dir: &Path) -> Vec<Theme> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let id = entry.file_name().into_string().ok()?;
            let path = entry.path();
            (validate_slug(&id).is_ok() && path.is_dir() && contained(&path, dir)).then(|| read_theme(path, &id))?
        })
        .collect()
}

pub(super) fn read_theme(folder: PathBuf, id: &str) -> Option<Theme> {
    let bytes = read_bounded(&folder.join("theme.json"), MAX_JSON_BYTES).ok()?;
    let mut theme = serde_json::from_slice::<Theme>(&bytes).ok()?;
    let mut seen = BTreeSet::new();
    theme
        .backgrounds
        .retain(|name| validate_filename(name).is_ok() && seen.insert(name.clone()));
    theme.backgrounds.truncate(16);
    let credits = theme.credits.as_deref();
    let valid = theme.schema_version == SCHEMA_VERSION
        && theme.id == id
        && theme.name.len() <= 128
        && theme.author.len() <= 128
        && credits.is_none_or(|text| crate::validate_label(text).is_ok());
    theme.root_dir = Some(folder);
    valid.then_some(theme)
}
