// SPDX-License-Identifier: MIT
//! Fonts and icon packs for the person who asks: what is installed, the few releases CrowbarOS
//! knows how to install (`fonts install`, `icon-packs install`), and the person's own font files.
//!
//! Everything goes into the person's own folders, `~/.local/share/fonts` and
//! `~/.local/share/icons`, and needs no root. Only an install the person asked for reaches the
//! network. A download is checked against the digest the catalog ships before it is unpacked, and
//! a pack appears whole or not at all. Each folder CrowbarOS makes holds a receipt of its files,
//! and only those are ever taken away.

mod catalog;
mod download;
mod drawn;
mod fonts;
mod icons;
mod store;
#[cfg(test)]
mod tests;
mod unpack;

use crate::{ActionError, curl};
pub use catalog::{Kind, PACKS, Pack, font_title};
use crowbar_theme::{
    fontconfig::{self, PERSONAL_FONTS},
    typography::FontName,
};
pub use drawn::FontRefusal;
pub use fonts::{AddedFonts, FontFamily, FontSource, RemovedFont};
pub use icons::IconPack;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The packs of the person whose home this is.
#[derive(Clone, Debug)]
pub struct Packs {
    home: PathBuf,
}

/// What an install did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Installed {
    Now,
    /// It was there whole, and nothing was downloaded.
    Already,
}

/// How an install tells how far it is and learns that it should stop.
pub struct Progress<'a> {
    /// Told the bytes downloaded so far, of [`Pack::bytes`].
    pub downloaded: &'a dyn Fn(u64),
    pub cancelled: &'a dyn Fn() -> bool,
}

/// The one pack `fonts install` or `icon-packs install` names.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackArgs {
    pub id: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PacksListArgs {}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FontsAddArgs {
    pub files: Vec<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FontsRemoveArgs {
    pub name: String,
}

/// A pack of the catalog, as the lists describe it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offer {
    pub id: String,
    pub name: String,
    pub license: String,
    pub source: String,
    pub bytes: u64,
    pub installed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FontsReport {
    pub interface: Vec<FontFamily>,
    pub monospace: Vec<FontFamily>,
    pub available: Vec<Offer>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IconPacksReport {
    pub installed: Vec<IconPack>,
    pub available: Vec<Offer>,
}

/// What an install, an addition or a removal changed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackChange {
    /// The names to choose it by: a font's family, or an icon pack's.
    pub names: Vec<String>,
    /// False when it was already so.
    pub changed: bool,
    /// The files of an addition that hold no font, by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refused: Vec<String>,
    /// The files of an addition that could not be read, by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unread: Vec<String>,
    /// The files of a removed font that stayed because they were changed since, by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kept: Vec<String>,
}

/// The catalog's pack with this ID, of the kind an action works on.
pub fn pack(id: &str, fonts: bool) -> Result<&'static Pack, ActionError> {
    PACKS
        .iter()
        .find(|pack| pack.id == id && pack.is_font() == fonts)
        .ok_or_else(|| {
            let known: Vec<_> = PACKS
                .iter()
                .filter(|pack| pack.is_font() == fonts)
                .map(|pack| pack.id)
                .collect();
            ActionError::invalid_input(format!("Choose one of {}.", known.join(", ")))
        })
}

impl Packs {
    pub fn in_home(home: PathBuf) -> Self {
        Self { home }
    }

    pub fn for_person() -> Result<Self, ActionError> {
        crate::settings_store::home_settings(".local/share").and_then(|share| {
            let home = share.ancestors().nth(2).map(Path::to_owned);
            home.map(Self::in_home)
                .ok_or_else(|| ActionError::unavailable("Cannot find your home folder."))
        })
    }

    pub fn offers(&self, fonts: bool) -> Vec<Offer> {
        PACKS
            .iter()
            .filter(|pack| pack.is_font() == fonts)
            .map(|pack| Offer {
                id: pack.id.into(),
                name: pack.name.into(),
                license: pack.license.into(),
                source: pack.site.into(),
                bytes: pack.bytes(),
                installed: self.has(pack),
            })
            .collect()
    }

    /// Whether an install put this pack here and every file of it is still as it was.
    pub fn has(&self, pack: &Pack) -> bool {
        store::whole(pack, &self.folder(pack))
    }

    /// Download, check and place one pack. Stopping it, or a failure, leaves nothing behind.
    pub fn install(&self, pack: &'static Pack, progress: &Progress<'_>) -> Result<Installed, ActionError> {
        self.install_with(curl::PROGRAM_PATH, pack, progress)
    }

    fn install_with(
        &self,
        program: &str,
        pack: &'static Pack,
        progress: &Progress<'_>,
    ) -> Result<Installed, ActionError> {
        if self.has(pack) {
            return Ok(Installed::Already);
        }
        let folder = self.folder(pack);
        store::in_the_way(&folder, pack.id)?;
        let mut pieces = Vec::new();
        let mut before = 0;
        for download in pack.downloads {
            let bytes = download::fetch_checked(program, pack, download, before, progress)?;
            pieces.extend(unpack::take(bytes, &download.take)?);
            before += download.bytes;
        }
        if !pack.is_font() {
            pieces.push(icons::describe(pack));
        }
        if (progress.cancelled)() {
            return Err(download::cancelled());
        }
        let store = self.store().map_err(|error| store::failure(&error))?;
        if self.has(pack) {
            return Ok(Installed::Already);
        }
        store.publish(pack.id, &pieces, &folder)?;
        Ok(Installed::Now)
    }

    /// Take away the files an install placed. Whatever else is in its folder stays.
    pub fn remove(&self, pack: &Pack) -> Result<bool, ActionError> {
        let folder = self.folder(pack);
        if folder.symlink_metadata().is_err() {
            return Ok(false);
        }
        let store = self.store().map_err(|error| store::not_removed(&error))?;
        store.remove(pack.id, &folder)
    }

    /// The bytes of the files that draw this font, regular first: at most
    /// [`MAX_FONT_FILES`](crowbar_protocol::launcher::MAX_FONT_FILES), and
    /// [`MAX_FONT_BYTES`](crowbar_protocol::launcher::MAX_FONT_BYTES) together. Each was read as the
    /// person and holds the family it was asked for and none of the bundled ones, by Fontconfig's own
    /// reading of the same bytes.
    pub fn font_files(&self, name: FontName) -> Result<Vec<Vec<u8>>, FontRefusal> {
        drawn::files_of_font(self, fontconfig::LIST_PATH, fontconfig::SCAN_PATH, name)
    }

    fn store(&self) -> std::io::Result<store::Store> {
        store::Store::open(&self.home)
    }

    fn folder(&self, pack: &Pack) -> PathBuf {
        let parent = if pack.is_font() {
            PERSONAL_FONTS
        } else {
            crate::apps::PERSONAL_ICONS
        };
        self.home.join(parent).join(store::folder_name(pack.id))
    }
}
