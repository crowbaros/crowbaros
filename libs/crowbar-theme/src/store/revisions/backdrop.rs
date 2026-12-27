// SPDX-License-Identifier: MIT

use super::{files, invalid};
use crate::{
    Theme, ThemeColors,
    preferences::Wallpaper,
    validate_filename,
    wallpaper::{self, Info, Origin, Plain, PlainWallpaper, Setup, Source},
};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsStr,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

const PREFIX: &str = "wallpaper-";
const SUFFIX: &str = ".rgba";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct SavedWallpaper {
    pub(super) background: Option<Background>,
    pub(super) builtin: Wallpaper,
    pub(super) picture: Option<Picture>,
    #[serde(default)]
    pub(super) setup: Setup,
}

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

pub(super) type NewPixels<'a> = (Picture, &'a [u8]);

fn is_shipped(name: &str) -> bool {
    Wallpaper::of_background(name).is_some()
}

impl SavedWallpaper {
    pub(super) fn builtin(theme: &Theme) -> Self {
        let mut wallpaper = Self {
            background: None,
            builtin: Wallpaper::default(),
            picture: None,
            setup: Setup::default(),
        };
        wallpaper.choose(theme.backgrounds.first().map(String::as_str));
        wallpaper.show_builtin(&theme.backgrounds);
        wallpaper
    }

    pub(super) fn show_builtin(&mut self, listed: &[String]) {
        let chosen = self.background.take().map(|chosen| chosen.filename);
        let shipped = listed.iter().find(|name| is_shipped(name)).cloned();
        self.choose(
            chosen
                .clone()
                .filter(|name| is_shipped(name))
                .or(shipped)
                .or(chosen)
                .as_deref(),
        );
        self.picture = None;
        self.setup.clear();
    }

    pub(super) fn show_plain(&mut self, kind: Plain) {
        self.picture = None;
        self.setup.clear();
        self.setup.plain = Some(PlainWallpaper { kind, kept: None });
    }

    pub(super) fn settle(&mut self, colors: &ThemeColors) {
        if let Some(plain) = &mut self.setup.plain {
            plain.kept = self.setup.keep.then(|| plain.ground(colors));
        }
    }

    pub(super) fn leave_theme(&mut self, id: &str, shown: Option<&str>) {
        if self.setup.source.is_none() && self.setup.plain.is_none() {
            self.setup.source = shown.map(|file| Source::Theme {
                id: id.to_owned(),
                file: file.to_owned(),
            });
        }
    }

    pub(super) fn join_theme(&mut self, theme: &Theme) {
        let Some(Source::Theme { id, file }) = &self.setup.source else {
            return;
        };
        if *id != theme.id || !theme.backgrounds.contains(file) {
            return;
        }
        let name = file.clone();
        self.choose(Some(&name));
        self.setup.clear();
        if let (Some(chosen), Some(picture)) = (&mut self.background, &self.picture) {
            chosen.revision = Some(picture.info.revision.clone());
        }
    }

    pub(super) fn show_background<'a>(
        &mut self,
        dir: &Path,
        listed: &[String],
        name: &str,
        pixels: &'a [u8],
    ) -> io::Result<Option<NewPixels<'a>>> {
        let (info, rgba) = wallpaper::decode(pixels).map_err(invalid)?;
        if info.origin != Origin::Bundled {
            return Err(invalid("A theme background needs pixels marked as bundled."));
        }
        if !listed.iter().any(|entry| entry == name) {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "The selected background is no longer available.",
            ));
        }
        if let (Some(chosen), Some(picture)) = (&self.background, &self.picture)
            && chosen.filename == name
            && chosen.revision.as_ref() == Some(&picture.info.revision)
            && picture.shows(dir, &info, rgba)
        {
            self.setup.clear();
            return Ok(None);
        }
        self.choose(Some(name));
        self.setup.clear();
        if let Some(chosen) = &mut self.background {
            chosen.revision = Some(info.revision.clone());
        }
        Ok(Some(self.replace_picture(info, pixels)))
    }

    fn replace_picture<'a>(&mut self, info: Info, pixels: &'a [u8]) -> NewPixels<'a> {
        let picture = Picture {
            id: files::digest(pixels),
            info,
        };
        self.picture = Some(picture.clone());
        (picture, pixels)
    }

    pub(super) fn show_picture<'a>(
        &mut self,
        dir: &Path,
        source: Option<&Source>,
        pixels: &'a [u8],
    ) -> io::Result<Option<NewPixels<'a>>> {
        let (info, rgba) = wallpaper::decode(pixels).map_err(invalid)?;
        let from_theme = matches!(source, Some(Source::Theme { .. }));
        if (info.origin == Origin::Bundled) != from_theme {
            return Err(invalid("Only a theme's picture can be marked as bundled."));
        }
        let same_artwork = !from_theme || self.setup.source.as_ref() == source;
        self.setup.clear();
        self.setup.source = source.cloned();
        let shown = same_artwork
            && self
                .picture
                .as_ref()
                .is_some_and(|picture| picture.shows(dir, &info, rgba));
        Ok((!shown).then(|| self.replace_picture(info, pixels)))
    }

    pub(super) fn own_copy(&self, id: &str, shown: Option<&str>) -> Self {
        let mut own = Self {
            background: None,
            ..self.clone()
        };
        own.leave_theme(id, shown);
        own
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
            && (!files::valid_digest(&picture.id) || picture.info.validate().is_err())
        {
            return Err(invalid("Invalid saved wallpaper ID, revision or size."));
        }
        Ok(())
    }

    pub(super) fn validate_own(&self) -> io::Result<()> {
        let keeps_colors = self.setup.plain.is_none_or(|plain| plain.kept.is_some());
        if self.background.is_some() || !self.setup.keep || !keeps_colors {
            return Err(invalid("The saved lock screen wallpaper does not stay by itself."));
        }
        self.validate()
    }

    pub(super) fn verify(&self, dir: &Path) -> io::Result<()> {
        self.picture
            .as_ref()
            .map_or(Ok(()), |picture| picture.verify_header(dir))
    }

    pub(super) fn info(&self) -> Option<&Info> {
        self.picture.as_ref().map(|picture| &picture.info)
    }

    pub(super) fn bytes(&self, dir: &Path) -> io::Result<Option<Vec<u8>>> {
        self.picture.as_ref().map(|picture| picture.bytes(dir)).transpose()
    }

    pub(super) fn file(&self, dir: &Path) -> Option<PathBuf> {
        Some(self.picture.as_ref()?.path(dir))
    }
}

fn saved_header(path: &Path) -> io::Result<Info> {
    let (mut file, meta) = files::open(path, wallpaper::MAX_FILE_BYTES as u64)?
        .ok_or_else(|| invalid("The saved wallpaper is missing."))?;
    let mut header = [0; wallpaper::HEADER_LEN];
    file.read_exact(&mut header)?;
    wallpaper::read_header(&header, meta.len()).map_err(invalid)
}

fn picture_id(name: &OsStr) -> Option<&str> {
    let id = name.to_str()?.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?;
    files::valid_digest(id).then_some(id)
}

/// Refuse what was read from a saved wallpaper's file if it is not what was saved there. Any other
/// file passes.
pub fn verify_picture(file: &Path, bytes: &[u8]) -> io::Result<()> {
    file.file_name()
        .and_then(picture_id)
        .map_or(Ok(()), |id| files::verify(bytes, id))
}

pub(super) fn prune(dir: &Path, kept: &[String]) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if picture_id(&name).is_some()
            && !kept.iter().any(|kept| name == kept.as_str())
            && saved_header(&entry.path()).is_ok()
        {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

impl Picture {
    pub(super) fn filename(&self) -> String {
        format!("{PREFIX}{}{SUFFIX}", self.id)
    }

    fn path(&self, dir: &Path) -> PathBuf {
        dir.join(self.filename())
    }

    pub(super) fn write(&self, dir: &Path, bytes: &[u8]) -> io::Result<()> {
        files::content(&self.path(dir), bytes)
    }

    fn verify_header(&self, dir: &Path) -> io::Result<()> {
        if saved_header(&self.path(dir))? != self.info {
            return Err(invalid("The saved wallpaper header has changed."));
        }
        Ok(())
    }

    fn shows(&self, dir: &Path, info: &Info, rgba: &[u8]) -> bool {
        let shape = |info: &Info| (info.width, info.height, info.own_size(), info.origin);
        shape(&self.info) == shape(info)
            && self.verify_header(dir).is_ok()
            && files::read(&self.path(dir), wallpaper::MAX_FILE_BYTES as u64)
                .is_ok_and(|saved| saved.is_some_and(|bytes| bytes.get(wallpaper::HEADER_LEN..) == Some(rgba)))
    }

    fn bytes(&self, dir: &Path) -> io::Result<Vec<u8>> {
        let bytes = files::checked(&self.path(dir), &self.id, wallpaper::MAX_FILE_BYTES as u64)?;
        if wallpaper::decode(&bytes).map_err(invalid)?.0 != self.info {
            return Err(invalid("The saved wallpaper does not match this revision."));
        }
        Ok(bytes)
    }
}
