// SPDX-License-Identifier: MIT

use super::{WorkingTheme, source::blob_id};
use crate::{
    ActionError,
    appearance::{
        AppearancePaths, BackgroundPreview,
        pictures::PictureFile,
        selection::{own_background, stays},
        thumbnails::{self, ThumbnailRequest, ThumbnailSize, Thumbnails},
    },
};
use crowbar_fs::FileTarget;
use crowbar_theme::{ThemeStore, color::Rgb, extract, images, store::SavedAppearance};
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
    file: PictureFile,
    preview: Arc<BackgroundPreview>,
    samples: Vec<Rgb>,
    blob: Option<String>,
}

impl Picture {
    /// The filename this will have in the theme.
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn preview(&self) -> &BackgroundPreview {
        &self.preview
    }

    pub(super) fn is_blob(&self, id: &str) -> bool {
        self.blob.as_deref() == Some(id)
    }

    pub(super) fn digest(&self) -> [u8; 32] {
        self.preview.digest
    }

    /// `lacks` tells whether the theme still lacks wallpapers of its import, which this may be one of.
    pub(super) fn from_theme(
        thumbnails: &Thumbnails,
        path: &Path,
        name: String,
        lacks: bool,
    ) -> Result<Self, ActionError> {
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
        let blob = lacks.then(|| blob_id(&bytes));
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
        Ok(Self {
            file,
            name,
            preview: Arc::new(preview),
            samples: Vec::new(),
            blob,
        })
    }

    pub(super) fn imported(name: String, file: File, bytes: Vec<u8>) -> Result<Self, ActionError> {
        let file = PictureFile::new(file, bytes.len() as u64);
        let preview = BackgroundPreview::background(bytes)?;
        Ok(Self {
            file,
            name,
            preview: Arc::new(preview),
            samples: Vec::new(),
            blob: None,
        })
    }

    /// A picture from the network with its own private copy.
    pub(super) fn fetched(name: String, blob: String, file: File, bytes: &[u8]) -> Result<Self, ActionError> {
        let small = thumbnails::shrink(bytes)?;
        Ok(Self {
            file: PictureFile::new(file, bytes.len() as u64),
            name,
            preview: Arc::new(BackgroundPreview {
                width: small.width,
                height: small.height,
                rgba: small.rgba,
                digest: Sha256::digest(bytes).into(),
            }),
            samples: Vec::new(),
            blob: Some(blob),
        })
    }

    /// The same picture, read from now on from the copy in the library.
    pub(super) fn kept_at(self, path: &Path) -> Self {
        let copy = path
            .parent()
            .zip(path.file_name())
            .and_then(|(root, name)| PictureFile::open(root, Path::new(name)).ok());
        match copy {
            Some(file) => Self { file, ..self },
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
        let blob = Some(blob_id(&bytes));
        let pixels = images::wallpaper_pixels(bytes).map_err(ActionError::invalid_input)?;
        let samples = sample(&pixels)?;
        let thumb = images::thumbnail_from_pixels(pixels);
        Ok(Self {
            file,
            name,
            preview: Arc::new(BackgroundPreview {
                width: thumb.width(),
                height: thumb.height(),
                rgba: thumb.into_raw(),
                digest,
            }),
            samples,
            blob,
        })
    }

    /// Read a picture that an image generator wrote, under a name that says nothing of its source.
    pub(super) fn returned(path: &Path) -> Result<Self, ActionError> {
        let mut picture = Self::read(path)?;
        let (_, extension) = picture.name.rsplit_once('.').ok_or_else(changed)?;
        picture.name = format!("artwork.{extension}");
        Ok(picture)
    }

    /// Decode the picture again at a size that covers this many pixels, with its own width and height.
    /// This blocks, so call it on a worker.
    pub fn sharp(&self, width: u32, height: u32) -> Result<(BackgroundPreview, (u32, u32)), ActionError> {
        BackgroundPreview::covering(&self.verified_bytes()?, width, height)
    }

    fn colors(&self) -> Result<Vec<Rgb>, ActionError> {
        if !self.samples.is_empty() {
            return Ok(self.samples.clone());
        }
        sample(&images::wallpaper_pixels(self.verified_bytes()?).map_err(ActionError::invalid_input)?)
    }

    /// The file as it was previewed, or a conflict if it changed since.
    pub(in crate::appearance) fn verified_bytes(&self) -> Result<Vec<u8>, ActionError> {
        let bytes = self.file.read().map_err(|_| changed())?;
        if <[u8; 32]>::from(Sha256::digest(&bytes)) != self.preview.digest {
            return Err(changed());
        }
        Ok(bytes)
    }
}

/// What came of pictures that joined a theme together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PicturesAdded {
    pub added: usize,
    /// How many the theme had already.
    pub known: usize,
}

/// The format that a picture's name promises, or nothing for another kind of file.
pub(super) fn raster(path: &Path) -> Option<String> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "jpeg" | "jpg" => Some("jpg".into()),
        "tif" | "tiff" => Some("tiff".into()),
        other @ ("png" | "webp" | "bmp" | "gif") => Some(other.into()),
        _ => None,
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
            selected: Some(0),
            chosen: true,
            ..Self::blank()
        })
    }

    pub fn pictures(&self) -> &[Picture] {
        &self.pictures
    }

    /// The picture that applying this theme shows, unless the wallpaper on the desktop is pinned.
    /// None if applying it leaves the wallpaper on the desktop as it is.
    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    /// Whether applying this theme leaves the wallpaper of this desktop as it is, without a picture
    /// chosen here.
    pub fn leaves_wallpaper(&self, desktop: &SavedAppearance) -> bool {
        self.selected.is_none() && stays(desktop, self.id())
    }

    /// Select the picture this desktop has with the theme, or none while it has another wallpaper
    /// that stays, unless a picture was chosen here.
    pub fn follow_wallpaper(&mut self, desktop: &SavedAppearance) {
        let first = (!self.pictures.is_empty()).then_some(0);
        let Some(theme) = self.illustrated() else {
            let left_alone = !desktop.wallpaper_pinned() && stays(desktop, self.id());
            if !self.chose_wallpaper() {
                self.selected = self.selected.or(first).filter(|_| !left_alone);
                self.kept = self.wallpaper().map(str::to_owned);
                self.chosen = false;
            } else if left_alone {
                self.kept = None;
            }
            return;
        };
        let own = own_background(desktop, theme).map(str::to_owned);
        if !self.chose_wallpaper() {
            self.selected = own.as_deref().and_then(|name| {
                let listed = self.pictures.iter().position(|picture| picture.name() == name);
                listed.or(self.selected).or(first)
            });
            self.chosen = false;
        }
        self.kept = own;
        self.chosen = self.chose_wallpaper();
    }

    pub fn select(&mut self, index: usize) -> Result<(), ActionError> {
        if index >= self.pictures.len() {
            return Err(ActionError::invalid_input("Choose a picture in this theme."));
        }
        self.selected = Some(index);
        self.chosen = true;
        Ok(())
    }

    /// Take a picture out. If it was the selected one, what the desktop has with this theme is
    /// selected again, or the next one if that is gone too, which nobody chose.
    pub fn remove(&mut self, index: usize) -> Result<(), ActionError> {
        if index >= self.pictures.len() {
            return Err(ActionError::invalid_input("Choose a picture in this theme."));
        }
        self.pictures.remove(index);
        let removed_selected = self.selected == Some(index);
        self.selected = match self.selected {
            Some(at) if at == index => {
                let had = self.illustrated().is_some();
                match &self.kept {
                    None if had => None,
                    kept => {
                        let shown = |picture: &Picture| Some(picture.name()) == kept.as_deref();
                        let next = self.pictures.len().checked_sub(1).map(|last| index.min(last));
                        self.pictures.iter().position(shown).or(next)
                    }
                }
            }
            Some(at) if at > index => Some(at - 1),
            other => other,
        };
        if removed_selected {
            self.chosen = false;
            if self.illustrated().is_none() {
                self.kept = self.wallpaper().map(str::to_owned);
            }
        }
        Ok(())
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
        let index = self.place(paths, picture, replace)?;
        self.select(index)
    }

    /// Add wallpapers that came after the theme, as many as fit. One that is already in it stays as
    /// it is, and so does the selected wallpaper. A theme that had none now has its first one by
    /// itself, unless the desktop has a wallpaper that stays. Going back to an earlier state of the
    /// theme then chooses nothing.
    pub fn add_pictures(
        &mut self,
        paths: &AppearancePaths,
        pictures: Vec<Picture>,
    ) -> Result<PicturesAdded, ActionError> {
        let before = self.pictures.len();
        let mut known = 0;
        for picture in pictures {
            if self.pictures.iter().any(|other| other.digest() == picture.digest()) {
                known += 1;
            } else if self.pictures.len() < PICTURE_LIMIT {
                self.place(paths, picture, None)?;
            }
        }
        if self.selected.is_none() {
            let known = self.illustrated().and(self.kept.clone());
            self.follow_wallpaper(&paths.theme_store().display_appearance().unwrap_or_default());
            if known.is_some() && self.kept.is_some() {
                self.kept = known;
            }
        }
        Ok(PicturesAdded {
            added: self.pictures.len() - before,
            known,
        })
    }

    fn place(
        &mut self,
        paths: &AppearancePaths,
        mut picture: Picture,
        replace: Option<usize>,
    ) -> Result<usize, ActionError> {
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
        Ok(index)
    }
}
