// SPDX-License-Identifier: MIT

use super::WorkingTheme;
use crate::{
    ActionError,
    appearance::{
        AppearancePaths, BackgroundPreview,
        pictures::PictureFile,
        selection::usual_background,
        thumbnails::{ThumbnailRequest, ThumbnailSize, Thumbnails},
    },
};
use crowbar_fs::FileTarget;
use crowbar_theme::{
    ThemeStore,
    artwork::{self, Recipe},
    color::Rgb,
    extract, images,
    store::SavedAppearance,
};
use sha2::{Digest, Sha256};
use std::{fs::File, path::Path, sync::Arc};

pub const PICTURE_LIMIT: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PictureUse {
    /// Replace the selected picture and take a new accent from this one.
    Study,
    /// Add a wallpaper and keep the palette.
    Add,
}

/// One wallpaper of a theme that is open for editing. It stays readable if its file moves.
#[derive(Clone, Debug)]
pub struct Picture {
    pub(super) name: String,
    source: Source,
    preview: Arc<BackgroundPreview>,
    samples: Vec<Rgb>,
}

#[derive(Clone, Debug)]
enum Source {
    Generated(Recipe),
    File { file: PictureFile, recipe: Option<Recipe> },
}

/// A finished, cancellable preview ready to add to a working theme.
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

impl Picture {
    /// The filename this will have in the theme.
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn preview(&self) -> &BackgroundPreview {
        &self.preview
    }

    pub(super) fn digest(&self) -> [u8; 32] {
        self.preview.digest
    }

    pub fn recipe(&self) -> Option<Recipe> {
        match &self.source {
            Source::Generated(recipe) => Some(*recipe),
            Source::File { recipe, .. } => *recipe,
        }
    }

    pub(super) fn from_theme(thumbnails: &Thumbnails, path: &Path, name: String) -> Result<Self, ActionError> {
        let unreadable = || {
            ActionError::corrupt_state(format!(
                "The wallpaper {name} cannot be read. Restore or remove its file, then open the theme again."
            ))
        };
        let (Some(root), Some(file)) = (path.parent(), path.file_name()) else {
            return Err(unreadable());
        };
        let file = PictureFile::open(root, Path::new(file)).map_err(|_| unreadable())?;
        let bytes = file.read().map_err(|_| unreadable())?;
        let (preview, recipe) = if artwork::is_recipe(path) {
            BackgroundPreview::background(path, bytes).map_err(|_| unreadable())?
        } else {
            let request = ThumbnailRequest {
                file: path.to_owned(),
                size: ThumbnailSize::Standard,
            };
            let small = thumbnails.get(&request).map_err(|_| unreadable())?;
            let preview = BackgroundPreview {
                width: small.width,
                height: small.height,
                rgba: small.rgba,
                digest: Sha256::digest(&bytes).into(),
            };
            (preview, None)
        };
        Ok(Self {
            source: Source::File { file, recipe },
            name,
            preview: Arc::new(preview),
            samples: Vec::new(),
        })
    }

    pub(super) fn imported(name: String, file: File, bytes: Vec<u8>) -> Result<Self, ActionError> {
        let file = PictureFile::new(file, bytes.len() as u64);
        let (preview, recipe) = BackgroundPreview::background(Path::new(&name), bytes)?;
        Ok(Self {
            source: Source::File { file, recipe },
            name,
            preview: Arc::new(preview),
            samples: Vec::new(),
        })
    }

    /// The same picture, read from now on from the copy in the library.
    pub(super) fn kept_at(self, path: &Path) -> Self {
        let recipe = self.recipe();
        let copy = path
            .parent()
            .zip(path.file_name())
            .and_then(|(root, name)| PictureFile::open(root, Path::new(name)).ok());
        match copy {
            Some(file) => Self {
                source: Source::File { file, recipe },
                ..self
            },
            None => self,
        }
    }

    /// Read a local picture with its dominant colors.
    pub(super) fn read(path: &Path) -> Result<Self, ActionError> {
        let linked = || ActionError::invalid_input("Choose a regular image file without a link.");
        let target = FileTarget::inspect(path).map_err(|_| linked())?;
        images::read(target.path()).map_err(ActionError::invalid_input)?;
        let (Some(root), Some(name)) = (target.path().parent(), target.path().file_name()) else {
            return Err(linked());
        };
        let file = PictureFile::open(root, Path::new(name)).map_err(|_| linked())?;
        let bytes = file.read().map_err(|_| changed())?;
        let name = images::picture_name(target.path(), &bytes).map_err(ActionError::invalid_input)?;
        let digest = Sha256::digest(&bytes).into();
        let pixels = images::wallpaper_pixels(bytes).map_err(ActionError::invalid_input)?;
        let samples = sample(&pixels)?;
        let thumb = images::thumbnail_from_pixels(pixels);
        Ok(Self {
            source: Source::File { file, recipe: None },
            name,
            preview: Arc::new(BackgroundPreview {
                width: thumb.width(),
                height: thumb.height(),
                rgba: thumb.into_raw(),
                digest,
            }),
            samples,
        })
    }

    /// Read a picture that an image generator wrote, under a name that says nothing of its source.
    pub(super) fn returned(path: &Path) -> Result<Self, ActionError> {
        let mut picture = Self::read(path)?;
        let (_, extension) = picture.name.rsplit_once('.').ok_or_else(changed)?;
        picture.name = format!("artwork.{extension}");
        Ok(picture)
    }

    /// Decode the picture again at a size that covers this many pixels. This blocks, so call it on a worker.
    pub fn sharp(&self, width: u32, height: u32) -> Result<BackgroundPreview, ActionError> {
        if self.recipe().is_some() {
            return Ok(self.preview().clone());
        }
        let pixels =
            images::cover(&self.verified_bytes()?, width, height, |_| ()).map_err(ActionError::invalid_input)?;
        Ok(BackgroundPreview {
            width: pixels.width(),
            height: pixels.height(),
            rgba: pixels.into_raw(),
            digest: self.preview.digest,
        })
    }

    fn colors(&self) -> Result<Vec<Rgb>, ActionError> {
        if !self.samples.is_empty() {
            return Ok(self.samples.clone());
        }
        if self.recipe().is_some() {
            return Err(ActionError::invalid_input("Choose a picture to take colors from."));
        }
        sample(&images::wallpaper_pixels(self.verified_bytes()?).map_err(ActionError::invalid_input)?)
    }

    /// The file as it was previewed, or a conflict if it changed since.
    pub(in crate::appearance) fn verified_bytes(&self) -> Result<Vec<u8>, ActionError> {
        let bytes = match &self.source {
            Source::File { file, .. } => file.read().map_err(|_| changed())?,
            Source::Generated(recipe) => recipe.encode().map_err(ActionError::internal)?,
        };
        if <[u8; 32]>::from(Sha256::digest(&bytes)) != self.preview.digest {
            return Err(changed());
        }
        Ok(bytes)
    }
}

fn sample(pixels: &image::RgbaImage) -> Result<Vec<Rgb>, ActionError> {
    let colors = extract::dominant_colors(pixels.as_raw()).map_err(ActionError::invalid_input)?;
    Ok(colors.into_iter().map(Rgb::from_color).collect())
}

fn changed() -> ActionError {
    ActionError::conflict("A picture changed. Choose it again before saving.")
}

/// Backgrounds this theme had when the desktop showed it. Another picture under one of these names
/// would pass for the one the desktop has.
pub(super) fn shown_names(store: &ThemeStore, id: &str) -> Vec<String> {
    store
        .display_appearance()
        .map_or_else(|_| Vec::new(), |saved| saved.shown_backgrounds(id))
}

fn full() -> ActionError {
    ActionError::invalid_input("A theme holds at most 16 wallpapers.")
}

impl WorkingTheme {
    /// A new theme with colors taken from this picture, which becomes its wallpaper.
    pub fn from_picture(picture: Picture) -> Result<Self, ActionError> {
        let samples = picture.colors()?;
        Ok(Self {
            accent: samples[0],
            samples,
            pictures: vec![picture],
            ..Self::blank()
        })
    }

    pub fn pictures(&self) -> &[Picture] {
        &self.pictures
    }

    /// The picture that applying this theme shows, unless the person pinned one of their own.
    pub fn selected(&self) -> Option<usize> {
        (!self.pictures.is_empty()).then_some(self.selected)
    }

    /// Select the picture this desktop has with the theme, unless another one was chosen here.
    pub fn follow_wallpaper(&mut self, desktop: &SavedAppearance) {
        let Some(theme) = &self.saved else { return };
        let usual = usual_background(desktop, theme);
        if !self.chose_wallpaper()
            && let Some(index) = self.pictures.iter().position(|picture| Some(picture.name()) == usual)
        {
            self.selected = index;
        }
        self.kept = usual.map(str::to_owned);
    }

    pub fn select(&mut self, index: usize) -> Result<(), ActionError> {
        if index >= self.pictures.len() {
            return Err(ActionError::invalid_input("Choose a picture in this theme."));
        }
        self.selected = index;
        Ok(())
    }

    /// Take a picture out. If it was the selected one, the one the desktop has with this theme is
    /// selected again, or the next one if that is gone too.
    pub fn remove(&mut self, index: usize) -> Result<(), ActionError> {
        if index >= self.pictures.len() {
            return Err(ActionError::invalid_input("Choose a picture in this theme."));
        }
        let selected = self.selected == index;
        self.pictures.remove(index);
        if self.selected > index || self.selected == self.pictures.len() {
            self.selected = self.selected.saturating_sub(1);
        }
        let shown = |picture: &Picture| Some(picture.name()) == self.kept.as_deref();
        if selected && let Some(shown) = self.pictures.iter().position(shown) {
            self.selected = shown;
        }
        Ok(())
    }

    /// Add the displayed study or update one generated wallpaper, preserving the theme's colors.
    pub fn use_wallpaper(
        &mut self,
        paths: &AppearancePaths,
        study: &WallpaperStudy,
        replace: Option<usize>,
    ) -> Result<(), ActionError> {
        let recipe = study.recipe;
        if let Some(index) = replace {
            match self.pictures.get(index).and_then(Picture::recipe) {
                None => return Err(ActionError::invalid_input("Choose a generated wallpaper to update.")),
                Some(current) if current == recipe => return self.select(index),
                Some(_) => (),
            }
        }
        if self
            .pictures
            .iter()
            .enumerate()
            .any(|(index, item)| Some(index) != replace && item.recipe() == Some(recipe))
        {
            return Err(ActionError::invalid_input("This wallpaper is already in the theme."));
        }
        let style = recipe.settings.generator.label().to_ascii_lowercase();
        let picture = Picture {
            source: Source::Generated(recipe),
            name: format!("{style}-{}.{}", recipe.settings.seed, artwork::EXTENSION),
            preview: study.preview.clone(),
            samples: Vec::new(),
        };
        self.place(paths, picture, replace)
    }

    /// Study a replacement picture or add a wallpaper while keeping the current palette.
    pub fn picture(&mut self, paths: &AppearancePaths, path: &Path, usage: PictureUse) -> Result<(), ActionError> {
        if usage == PictureUse::Add && self.pictures.len() == PICTURE_LIMIT {
            return Err(full());
        }
        if !path.is_absolute() {
            return Err(ActionError::invalid_input("Choose an absolute local image path."));
        }
        let picture = Picture::read(path)?;
        let samples = picture.samples.clone();
        let replace = (usage == PictureUse::Study).then(|| self.selected()).flatten();
        self.add_picture(paths, picture, replace)?;
        if usage == PictureUse::Study {
            self.choose_accent(samples[0]);
            self.samples = samples;
        }
        Ok(())
    }

    /// Grow a new palette from the selected picture's colors. The wallpapers stay as they are.
    pub fn use_picture_colors(&mut self) -> Result<(), ActionError> {
        let picture = self
            .selected()
            .and_then(|index| self.pictures.get(index))
            .ok_or_else(|| ActionError::invalid_input("Add a picture first."))?;
        self.samples = picture.colors()?;
        self.choose_accent(self.samples[0]);
        Ok(())
    }

    /// Add a prepared picture, such as a generated one, or put it in place of another.
    pub fn add_picture(
        &mut self,
        paths: &AppearancePaths,
        picture: Picture,
        replace: Option<usize>,
    ) -> Result<(), ActionError> {
        if self
            .pictures
            .iter()
            .enumerate()
            .any(|(index, other)| Some(index) != replace && other.digest() == picture.digest())
        {
            return Err(ActionError::invalid_input("This picture is already in the theme."));
        }
        self.place(paths, picture, replace)
    }

    fn place(
        &mut self,
        paths: &AppearancePaths,
        mut picture: Picture,
        replace: Option<usize>,
    ) -> Result<(), ActionError> {
        if replace.is_none() && self.pictures.len() >= PICTURE_LIMIT {
            return Err(full());
        }
        let store = paths.theme_store();
        let mut taken = self.id().map_or_else(Vec::new, |id| shown_names(&store, id));
        taken.extend(self.names.iter().cloned());
        taken.extend(self.pictures.iter().map(|other| other.name.clone()));
        picture.name = store
            .background_name(Path::new(&picture.name), self.id(), &taken)
            .map_err(ActionError::invalid_input)?;
        self.names.insert(picture.name.clone());
        let index = replace.unwrap_or(self.pictures.len());
        if index == self.pictures.len() {
            self.pictures.push(picture);
        } else {
            self.pictures[index] = picture;
        }
        self.select(index)
    }
}
