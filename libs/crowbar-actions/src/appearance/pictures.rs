// SPDX-License-Identifier: MIT

use super::{PersonalPicture, WallpaperOrigin};
use crate::ActionError;
use crowbar_theme::{images, wallpaper::Ground};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    os::unix::fs::FileExt,
    path::Path,
    sync::{Arc, LazyLock},
};

#[derive(Clone, Debug)]
pub(super) struct PictureFile {
    file: Arc<fs::File>,
    limit: u64,
}

impl PictureFile {
    pub(super) fn open(root: &Path, name: &Path) -> Result<Self, crowbar_fs::ReadError> {
        let (file, _) = crowbar_fs::open_regular_beneath_nofollow(root, name, Some(images::MAX_FILE))?;
        Ok(Self::new(file, images::MAX_FILE))
    }

    pub(super) fn new(file: fs::File, limit: u64) -> Self {
        Self {
            file: Arc::new(file),
            limit,
        }
    }

    pub(super) fn read(&self) -> Result<Vec<u8>, crowbar_fs::ReadError> {
        let size = self.file.metadata()?.len();
        if size > self.limit {
            return Err(crowbar_fs::ReadError::TooLarge { max_bytes: self.limit });
        }
        let mut bytes = vec![0; size as usize];
        self.file.read_exact_at(&mut bytes, 0)?;
        Ok(bytes)
    }
}

static CATALOG: LazyLock<images::CatalogImages> = LazyLock::new(Default::default);

pub(super) fn catalog_pixels(bytes: Vec<u8>) -> Result<([u8; 32], Vec<u8>), ActionError> {
    let own = images::size(&bytes).map_err(ActionError::invalid_input)?;
    CATALOG
        .with_pixels(bytes, |digest, image| {
            encode(
                WallpaperOrigin::Bundled,
                own,
                image.width(),
                image.height(),
                image.as_bytes(),
            )
            .map(|pixels| (digest, pixels))
        })
        .map_err(ActionError::invalid_input)?
}

pub(super) fn bundled_pixels(bytes: Vec<u8>) -> Result<Vec<u8>, ActionError> {
    let own = images::size(&bytes).map_err(ActionError::invalid_input)?;
    let image = images::wallpaper_pixels(bytes).map_err(ActionError::invalid_input)?;
    encode(
        WallpaperOrigin::Bundled,
        own,
        image.width(),
        image.height(),
        image.as_raw(),
    )
}

/// A bounded local preview and the fingerprint of its source file.
#[derive(Clone, PartialEq, Eq)]
pub struct BackgroundPreview {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub digest: [u8; 32],
}

impl std::fmt::Debug for BackgroundPreview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BackgroundPreview")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

impl BackgroundPreview {
    pub(super) fn catalog(source: &Path) -> Result<Self, ActionError> {
        let bytes = images::read(source).map_err(ActionError::io)?;
        CATALOG
            .with_pixels(bytes, |digest, image| {
                let picture = images::thumbnail_of(image);
                Self {
                    width: picture.width(),
                    height: picture.height(),
                    rgba: picture.into_raw(),
                    digest,
                }
            })
            .map_err(ActionError::invalid_input)
    }

    pub(super) fn file(source: &Path) -> Result<Self, ActionError> {
        Self::background(images::read(source).map_err(ActionError::io)?)
    }

    pub(super) fn plain(ground: Ground) -> Self {
        let (width, height) = (384, 216);
        let rgba = ground.pixels(width, height);
        Self {
            width,
            height,
            digest: Sha256::digest(&rgba).into(),
            rgba,
        }
    }

    pub(super) fn background(bytes: Vec<u8>) -> Result<Self, ActionError> {
        let digest = Sha256::digest(&bytes).into();
        let picture = images::thumbnail(bytes).map_err(ActionError::invalid_input)?;
        Ok(Self {
            width: picture.width(),
            height: picture.height(),
            rgba: picture.into_raw(),
            digest,
        })
    }

    pub(super) fn covering(bytes: &[u8], width: u32, height: u32) -> Result<(Self, (u32, u32)), ActionError> {
        let own = images::size(bytes).map_err(ActionError::invalid_input)?;
        let pixels = images::cover(bytes, width, height, |_| ()).map_err(ActionError::invalid_input)?;
        let shown = Self {
            width: pixels.width(),
            height: pixels.height(),
            rgba: pixels.into_raw(),
            digest: Sha256::digest(bytes).into(),
        };
        Ok((shown, own))
    }

    pub(super) fn stored(bytes: &[u8]) -> Result<Self, ActionError> {
        let picture = images::wallpaper_thumbnail(bytes).map_err(ActionError::corrupt_state)?;
        Ok(Self {
            width: picture.width(),
            height: picture.height(),
            rgba: picture.into_raw(),
            digest: Sha256::digest(bytes).into(),
        })
    }
}

pub(super) fn encode(
    origin: WallpaperOrigin,
    own: (u32, u32),
    width: u32,
    height: u32,
    pixels: &[u8],
) -> Result<Vec<u8>, ActionError> {
    let mut revision = [0; 16];
    fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut revision))
        .map_err(|e| ActionError::io(format!("Could not create a wallpaper revision: {e}")))?;
    origin
        .encode_of(own, width, height, revision, pixels)
        .map_err(ActionError::invalid_input)
}

impl PersonalPicture {
    pub fn preview(&self) -> Result<BackgroundPreview, ActionError> {
        BackgroundPreview::stored(&self.0)
    }

    pub fn read(path: &Path) -> Result<Self, ActionError> {
        if !path.is_absolute() {
            return Err(ActionError::invalid_input("Choose an absolute local image path."));
        }
        let source = images::read(path)
            .map_err(|_| ActionError::invalid_input("Choose a readable image file of at most 64 MiB."))?;
        let unusable = |_| ActionError::invalid_input("This image is damaged, too large or unsupported.");
        let own = images::size(&source).map_err(unusable)?;
        let image = images::wallpaper_pixels(source).map_err(unusable)?;
        let bytes = encode(
            WallpaperOrigin::Personal,
            own,
            image.width(),
            image.height(),
            image.as_raw(),
        )?;
        Ok(Self(Arc::new(bytes)))
    }
}
