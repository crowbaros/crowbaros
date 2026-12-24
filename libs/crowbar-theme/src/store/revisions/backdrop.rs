// SPDX-License-Identifier: MIT

use super::{files, invalid};
use crate::{
    Theme,
    preferences::Wallpaper,
    validate_filename,
    wallpaper::{self, Info},
};
use serde::{Deserialize, Serialize};
use std::{
    io::{self, Read},
    path::{Path, PathBuf},
};

pub(super) const PREFIX: &str = "wallpaper-";
pub(super) const SUFFIX: &str = ".rgba";

/// What the desktop shows behind its windows: the saved pixels, or the built-in picture without them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct SavedWallpaper {
    pub(super) background: Option<Background>,
    pub(super) builtin: Wallpaper,
    pub(super) picture: Option<Picture>,
}

/// The applied theme's own choice, which stays beneath a personal picture.
/// It names a revision once its pixels were published.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Background {
    pub(super) filename: String,
    pub(super) revision: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Picture {
    pub(super) id: String,
    pub(super) info: Info,
}

impl SavedWallpaper {
    /// The first of the theme's backgrounds that the shell ships itself.
    pub(super) fn builtin(theme: &Theme) -> Self {
        let mut wallpaper = Self {
            background: None,
            builtin: Wallpaper::default(),
            picture: None,
        };
        let shipped = theme
            .backgrounds
            .iter()
            .find(|name| Wallpaper::of_background(name).is_some());
        wallpaper.choose(shipped.or(theme.backgrounds.first()).map(String::as_str));
        wallpaper
    }

    pub(super) fn choose(&mut self, filename: Option<&str>) {
        self.background = filename.map(|name| Background {
            filename: name.to_owned(),
            revision: None,
        });
        if let Some(choice) = filename.and_then(Wallpaper::of_background) {
            self.builtin = choice;
        }
    }

    pub(super) fn validate(&self) -> io::Result<()> {
        if let Some(Background { filename, revision }) = &self.background
            && (validate_filename(filename).is_err()
                || revision
                    .as_deref()
                    .is_some_and(|value| !wallpaper::valid_revision(value)))
        {
            return Err(invalid("The saved background name or revision is invalid."));
        }
        if let Some(picture) = &self.picture
            && (!files::valid_digest(&picture.id) || !wallpaper::valid_revision(&picture.info.revision))
        {
            return Err(invalid("Invalid saved wallpaper ID or revision."));
        }
        Ok(())
    }

    pub(super) fn verify(&self, dir: &Path) -> io::Result<()> {
        self.picture
            .as_ref()
            .map_or(Ok(()), |picture| picture.verify_header(dir))
    }
}

/// Check that a file holds a whole picture without reading its pixels.
pub(super) fn saved_header(path: &Path) -> io::Result<Info> {
    let (mut file, meta) = files::open(path, wallpaper::MAX_FILE_BYTES as u64)?
        .ok_or_else(|| invalid("The saved wallpaper is missing."))?;
    let mut header = [0; wallpaper::HEADER_LEN];
    file.read_exact(&mut header)?;
    wallpaper::read_header(&header, meta.len()).map_err(invalid)
}

impl Picture {
    pub(super) fn filename(&self) -> String {
        format!("{PREFIX}{}{SUFFIX}", self.id)
    }

    fn path(&self, dir: &Path) -> PathBuf {
        dir.join(self.filename())
    }

    pub(super) fn stage(dir: &Path, info: Info, bytes: &[u8]) -> io::Result<Self> {
        let picture = Self {
            id: files::digest(bytes),
            info,
        };
        files::content(&picture.path(dir), bytes)?;
        Ok(picture)
    }

    fn verify_header(&self, dir: &Path) -> io::Result<()> {
        if saved_header(&self.path(dir))? != self.info {
            return Err(invalid("The saved wallpaper header has changed."));
        }
        Ok(())
    }

    /// Whether these are the pixels already saved, apart from the fresh revision each copy gets.
    pub(super) fn shows(&self, dir: &Path, info: &Info, rgba: &[u8]) -> bool {
        (self.info.width, self.info.height, self.info.origin) == (info.width, info.height, info.origin)
            && files::read(&self.path(dir), wallpaper::MAX_FILE_BYTES as u64)
                .is_ok_and(|saved| saved.is_some_and(|bytes| bytes.get(wallpaper::HEADER_LEN..) == Some(rgba)))
    }

    pub(super) fn bytes(&self, dir: &Path) -> io::Result<Vec<u8>> {
        let bytes = files::checked(&self.path(dir), &self.id, wallpaper::MAX_FILE_BYTES as u64)?;
        if wallpaper::decode(&bytes).map_err(invalid)?.0 != self.info {
            return Err(invalid("The saved wallpaper does not match this revision."));
        }
        Ok(bytes)
    }
}
