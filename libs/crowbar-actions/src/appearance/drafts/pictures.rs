// SPDX-License-Identifier: MIT

use super::Draft;
use crate::{
    ActionError,
    appearance::{BackgroundPreview, pictures::PictureFile, revision},
};
use crowbar_fs::FileTarget;
use crowbar_theme::{extract, images, personalization::Accent, validate_filename};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

pub const PICTURE_LIMIT: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PictureUse {
    Study,
    Add,
}

#[derive(Clone, Debug)]
pub struct Picture {
    pub(super) source: PathBuf,
    saved: Option<PictureFile>,
    name: String,
    preview: Arc<BackgroundPreview>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Asset {
    name: String,
    digest: [u8; 32],
}

impl Asset {
    pub(super) fn matches(&self, picture: &Picture) -> bool {
        self.name == picture.name && self.digest == picture.preview.digest
    }

    fn relative(&self, index: usize) -> PathBuf {
        PathBuf::from(index.to_string()).join(&self.name)
    }

    fn file(&self, dir: &Path, index: usize) -> Result<PictureFile, ActionError> {
        validate_filename(&self.name).map_err(|_| ActionError::corrupt_state("Invalid draft picture name."))?;
        PictureFile::open(dir, &self.relative(index)).map_err(|_| changed())
    }

    pub(super) fn verified_bytes(&self, dir: &Path, index: usize) -> Result<Vec<u8>, ActionError> {
        let bytes = self.file(dir, index)?.read().map_err(|_| changed())?;
        if <[u8; 32]>::from(Sha256::digest(&bytes)) != self.digest {
            return Err(ActionError::corrupt_state("A saved draft picture changed."));
        }
        Ok(bytes)
    }

    pub(super) fn open(&self, dir: &Path, index: usize) -> Result<Picture, ActionError> {
        let file = self.file(dir, index)?;
        let preview = BackgroundPreview::image(file.read().map_err(|_| changed())?)?;
        if preview.digest != self.digest {
            return Err(ActionError::corrupt_state("A saved draft picture changed."));
        }
        Ok(Picture {
            source: dir.join(self.relative(index)),
            saved: Some(file),
            name: self.name.clone(),
            preview: Arc::new(preview),
        })
    }
}

impl Picture {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn preview(&self) -> &BackgroundPreview {
        &self.preview
    }

    pub(super) fn from_theme(path: &Path, name: String) -> Result<Self, ActionError> {
        let root = path.parent().ok_or_else(changed)?;
        let file = path.file_name().ok_or_else(changed)?;
        let handle = PictureFile::open(root, Path::new(file)).map_err(|_| changed())?;
        let preview = BackgroundPreview::image(handle.read().map_err(|_| changed())?)?;
        Ok(Self {
            source: path.into(),
            saved: Some(handle),
            name,
            preview: Arc::new(preview),
        })
    }

    fn read(path: &Path) -> Result<(Self, Vec<Accent>), ActionError> {
        let file = FileTarget::inspect(path)
            .map_err(|_| ActionError::invalid_input("Choose a regular image file without a link."))?;
        let bytes = images::read(file.path()).map_err(ActionError::invalid_input)?;
        let name = images::picture_name(file.path(), &bytes).map_err(ActionError::invalid_input)?;
        let digest = Sha256::digest(&bytes).into();
        let pixels = images::wallpaper_pixels(bytes).map_err(ActionError::invalid_input)?;
        file.verify().map_err(|_| changed())?;
        let samples = extract::dominant_colors(pixels.as_raw())
            .map_err(ActionError::invalid_input)?
            .into_iter()
            .map(Accent::from_color)
            .collect();
        let thumb = images::thumbnail_from_pixels(pixels);
        let preview = Arc::new(BackgroundPreview {
            width: thumb.width(),
            height: thumb.height(),
            rgba: thumb.into_raw(),
            digest,
        });
        Ok((
            Self {
                source: file.path().to_owned(),
                saved: None,
                name,
                preview,
            },
            samples,
        ))
    }

    pub(super) fn stage(&mut self, staging: &Path, target: &Path, index: usize) -> Result<Asset, ActionError> {
        let bytes = match &self.saved {
            Some(file) => file.read().map_err(|_| changed())?,
            None => images::read(&self.source).map_err(|_| changed())?,
        };
        let digest = self.preview.digest;
        if <[u8; 32]>::from(Sha256::digest(&bytes)) != digest {
            return Err(changed());
        }
        let asset = Asset {
            name: self.name.clone(),
            digest,
        };
        let relative = asset.relative(index);
        crowbar_fs::write_private_atomic(&staging.join(&relative), &bytes).map_err(revision::store_error)?;
        self.saved = Some(PictureFile::open(staging, &relative).map_err(|_| changed())?);
        self.source = target.join(relative);
        Ok(asset)
    }
}

fn changed() -> ActionError {
    ActionError::conflict("A picture changed. Choose it again before saving.")
}

impl Draft {
    pub fn pictures(&self) -> &[Picture] {
        &self.pictures
    }

    pub fn selected(&self) -> Option<usize> {
        (!self.pictures.is_empty()).then_some(self.selected)
    }

    pub fn select(&mut self, index: usize) -> Result<(), ActionError> {
        if index >= self.pictures.len() {
            return Err(ActionError::invalid_input("Choose a picture in this draft."));
        }
        self.selected = index;
        Ok(())
    }

    pub fn remove(&mut self, index: usize) -> Result<(), ActionError> {
        if index >= self.pictures.len() {
            return Err(ActionError::invalid_input("Choose a picture in this draft."));
        }
        self.pictures.remove(index);
        if self.selected > index || self.selected == self.pictures.len() {
            self.selected = self.selected.saturating_sub(1);
        }
        Ok(())
    }

    /// Study a replacement picture or add a wallpaper while keeping the current palette.
    pub fn picture(&mut self, path: &Path, usage: PictureUse) -> Result<(), ActionError> {
        let add = usage == PictureUse::Add;
        if add && self.pictures.len() == PICTURE_LIMIT {
            return Err(ActionError::invalid_input("A draft holds at most 16 wallpapers."));
        }
        let (picture, samples) = Picture::read(path)?;
        if self.pictures.iter().enumerate().any(|(i, other)| {
            (add || i != self.selected)
                && (other.source == picture.source || other.preview.digest == picture.preview.digest)
        }) {
            return Err(ActionError::invalid_input("This picture is already in the draft."));
        }
        if !add {
            self.original = None;
            self.accent = samples[0];
            self.samples = samples;
        }
        if add || self.pictures.is_empty() {
            self.selected = self.pictures.len();
            self.pictures.push(picture);
        } else {
            self.pictures[self.selected] = picture;
        }
        Ok(())
    }
}
