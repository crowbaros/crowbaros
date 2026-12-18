// SPDX-License-Identifier: MIT

use super::Draft;
use crate::{
    ActionError,
    appearance::{
        BackgroundPreview,
        pictures::{self, PictureFile},
        revision,
    },
};
use crowbar_fs::FileTarget;
use crowbar_theme::{
    artwork::{self, Recipe},
    extract, images,
    personalization::Accent,
    validate_filename,
};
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
    source: Source,
    generated_here: bool,
    name: String,
    preview: Arc<BackgroundPreview>,
}

#[derive(Clone, Debug)]
enum Source {
    Local(PathBuf),
    Generated(Recipe),
    Stored {
        path: PathBuf,
        file: PictureFile,
        recipe: Option<Recipe>,
    },
}

/// A finished, cancellable preview ready to add to a working draft.
#[derive(Clone, Debug)]
pub struct WallpaperStudy {
    recipe: Recipe,
    preview: Arc<BackgroundPreview>,
}

impl WallpaperStudy {
    /// Prepare this study on a worker before presenting or accepting it.
    pub fn render(recipe: Recipe, cancelled: &dyn Fn() -> bool) -> Result<Self, ActionError> {
        let bytes = recipe.encode().map_err(ActionError::internal)?;
        let digest = Sha256::digest(bytes).into();
        let preview = BackgroundPreview::generated(recipe, digest, cancelled)?;
        Ok(Self {
            recipe,
            preview: Arc::new(preview),
        })
    }

    pub fn recipe(&self) -> Recipe {
        self.recipe
    }

    pub fn preview(&self) -> &BackgroundPreview {
        &self.preview
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Asset {
    pub(super) name: String,
    digest: [u8; 32],
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) generated_here: bool,
}

impl Asset {
    pub(super) fn is_returned(&self) -> bool {
        !self.generated_here
            && self.name.starts_with("artwork.")
            && validate_filename(&self.name).is_ok()
            && !artwork::is_recipe(Path::new(&self.name))
    }

    pub(super) fn matches(&self, picture: &Picture) -> bool {
        self.name == picture.name
            && self.digest == picture.preview.digest
            && self.generated_here == picture.generated_here
    }

    fn relative(&self, index: usize) -> PathBuf {
        PathBuf::from(index.to_string()).join(&self.name)
    }

    fn file(&self, dir: &Path, index: usize) -> Result<PictureFile, ActionError> {
        validate_filename(&self.name).map_err(|_| ActionError::corrupt_state("Invalid draft picture name."))?;
        PictureFile::open(dir, &self.relative(index)).map_err(|_| changed())
    }

    pub(super) fn recipe(&self, dir: &Path, index: usize) -> Result<Option<Recipe>, ActionError> {
        if !artwork::is_recipe(Path::new(&self.name)) {
            return Ok(None);
        }
        Recipe::decode(&self.verified_bytes(dir, index)?)
            .map(Some)
            .map_err(ActionError::corrupt_state)
    }

    pub(super) fn wallpaper(&self, dir: &Path, index: usize) -> Result<Vec<u8>, ActionError> {
        pictures::bundled_pixels(Path::new(&self.name), self.verified_bytes(dir, index)?)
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
        let picture = Picture::retained(
            dir.join(self.relative(index)),
            self.name.clone(),
            file,
            self.generated_here,
        )?;
        if picture.preview.digest != self.digest {
            return Err(ActionError::corrupt_state("A saved draft picture changed."));
        }
        Ok(picture)
    }
}

impl Picture {
    pub(super) fn use_generic_name(&mut self) -> Result<(), ActionError> {
        let (_, extension) = self.name.rsplit_once('.').ok_or_else(changed)?;
        self.name = format!("artwork.{extension}");
        Ok(())
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn preview(&self) -> &BackgroundPreview {
        &self.preview
    }

    pub fn recipe(&self) -> Option<Recipe> {
        match &self.source {
            Source::Generated(recipe) => Some(*recipe),
            Source::Stored { recipe, .. } => *recipe,
            Source::Local(_) => None,
        }
    }

    /// Only a study created in this draft can take its public credit and terms.
    pub fn authored_recipe(&self) -> Option<Recipe> {
        self.recipe().filter(|_| self.generated_here)
    }

    pub(super) fn saved_path(&self) -> Result<PathBuf, ActionError> {
        match &self.source {
            Source::Stored { path, .. } => Ok(path.clone()),
            Source::Local(_) | Source::Generated(_) => Err(ActionError::internal("Save the draft first.")),
        }
    }

    fn path(&self) -> Option<&Path> {
        match &self.source {
            Source::Local(path) | Source::Stored { path, .. } => Some(path),
            Source::Generated(_) => None,
        }
    }

    pub(super) fn from_theme(path: &Path, name: String) -> Result<Self, ActionError> {
        let root = path.parent().ok_or_else(changed)?;
        let file = path.file_name().ok_or_else(changed)?;
        let handle = PictureFile::open(root, Path::new(file)).map_err(|_| changed())?;
        Self::retained(path.into(), name, handle, false)
    }

    fn retained(path: PathBuf, name: String, file: PictureFile, generated_here: bool) -> Result<Self, ActionError> {
        let bytes = file.read().map_err(|_| changed())?;
        Self::from_bytes(path, name, file, generated_here, bytes)
    }

    pub(super) fn imported(
        path: PathBuf,
        name: String,
        handle: std::fs::File,
        bytes: Vec<u8>,
    ) -> Result<Self, ActionError> {
        let file = PictureFile::new(handle, bytes.len() as u64);
        Self::from_bytes(path, name, file, false, bytes)
    }

    fn from_bytes(
        path: PathBuf,
        name: String,
        file: PictureFile,
        generated_here: bool,
        bytes: Vec<u8>,
    ) -> Result<Self, ActionError> {
        let (preview, recipe) = BackgroundPreview::background(&path, bytes)?;
        Ok(Self {
            source: Source::Stored { path, file, recipe },
            generated_here,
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
                source: Source::Local(file.path().to_owned()),
                generated_here: false,
                name,
                preview,
            },
            samples,
        ))
    }

    pub(in crate::appearance) fn verified_bytes(&self) -> Result<Vec<u8>, ActionError> {
        let bytes = match &self.source {
            Source::Stored { file, .. } => file.read().map_err(|_| changed())?,
            Source::Local(path) => images::read(path).map_err(|_| changed())?,
            Source::Generated(recipe) => recipe.encode().map_err(ActionError::internal)?,
        };
        let digest = self.preview.digest;
        if <[u8; 32]>::from(Sha256::digest(&bytes)) != digest {
            return Err(changed());
        }
        Ok(bytes)
    }

    pub(super) fn stage(&mut self, staging: &Path, target: &Path, index: usize) -> Result<Asset, ActionError> {
        let bytes = self.verified_bytes()?;
        let asset = Asset {
            name: self.name.clone(),
            digest: self.preview.digest,
            generated_here: self.generated_here,
        };
        let relative = asset.relative(index);
        crowbar_fs::write_private_atomic(&staging.join(&relative), &bytes).map_err(revision::store_error)?;
        self.source = Source::Stored {
            file: PictureFile::open(staging, &relative).map_err(|_| changed())?,
            path: target.join(relative),
            recipe: self.recipe(),
        };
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

    /// Add the displayed study or update one generated wallpaper, preserving the draft colors.
    pub fn use_wallpaper(&mut self, study: &WallpaperStudy, replace: Option<usize>) -> Result<(), ActionError> {
        if let Some(index) = replace {
            if self.pictures.get(index).and_then(Picture::recipe).is_none() {
                return Err(ActionError::invalid_input("Choose a generated wallpaper to update."));
            }
        } else if self.pictures.len() >= PICTURE_LIMIT {
            return Err(ActionError::invalid_input("A draft holds at most 16 wallpapers."));
        }
        let recipe = study.recipe;
        if let Some(index) = replace
            && self.pictures[index].recipe() == Some(recipe)
        {
            self.selected = index;
            return Ok(());
        }
        if self
            .pictures
            .iter()
            .enumerate()
            .any(|(index, item)| Some(index) != replace && item.recipe() == Some(recipe))
        {
            return Err(ActionError::invalid_input("This wallpaper is already in the draft."));
        }
        let style = recipe.settings.generator.label().to_ascii_lowercase();
        let name = format!("{style}-{}.{}", recipe.settings.seed, artwork::EXTENSION);
        let picture = Picture {
            source: Source::Generated(recipe),
            generated_here: true,
            name,
            preview: study.preview.clone(),
        };
        self.selected = replace.unwrap_or(self.pictures.len());
        if let Some(index) = replace {
            self.pictures[index] = picture;
        } else {
            self.pictures.push(picture);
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
                && (other.path() == picture.path() || other.preview.digest == picture.preview.digest)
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
