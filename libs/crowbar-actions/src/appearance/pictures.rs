// SPDX-License-Identifier: MIT

use super::revision::{lock, read_locked, store_error};
use super::{
    AppearanceError, AppearanceField, AppearancePaths, AppearanceRevision, PersonalPicture, SaveResult,
    WallpaperOrigin, store::saved,
};
use crate::ActionError;
use crowbar_theme::{
    artwork::{self, Recipe},
    images,
    store::{WallpaperEdit, read_recipe},
};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    os::unix::fs::{FileExt, MetadataExt},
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
        let recipe = artwork::is_recipe(name);
        let limit = if recipe {
            crowbar_fs::refuse_symlink_ancestors(root)?;
            artwork::MAX_RECIPE_BYTES
        } else {
            images::MAX_FILE
        };
        let (file, meta) = crowbar_fs::open_regular_beneath_nofollow(root, name, Some(limit))?;
        if recipe && meta.nlink() != 1 {
            return Err(crowbar_fs::ReadError::NotRegularFile);
        }
        Ok(Self::new(file, limit))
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

pub(super) fn read_background(path: &Path) -> Result<Vec<u8>, String> {
    if artwork::is_recipe(path) {
        read_recipe(path)
    } else {
        images::read(path)
    }
}

static CATALOG: LazyLock<images::CatalogImages> = LazyLock::new(Default::default);

pub(super) fn catalog_pixels(path: &Path, bytes: Vec<u8>) -> Result<([u8; 32], Vec<u8>), ActionError> {
    if artwork::is_recipe(path) {
        return Ok((Sha256::digest(&bytes).into(), bundled_pixels(path, bytes)?));
    }
    CATALOG
        .with_pixels(bytes, |digest, image| {
            encode(
                WallpaperOrigin::Bundled,
                image.width(),
                image.height(),
                image.as_bytes(),
            )
            .map(|pixels| (digest, pixels))
        })
        .map_err(ActionError::invalid_input)?
}

pub(super) fn bundled_pixels(path: &Path, bytes: Vec<u8>) -> Result<Vec<u8>, ActionError> {
    if artwork::is_recipe(path) {
        let recipe = Recipe::decode(&bytes).map_err(ActionError::invalid_input)?;
        let rgba = recipe.render(2560, 1440, &|| false).ok_or_else(render_error)?;
        return encode(WallpaperOrigin::Bundled, 2560, 1440, &rgba);
    }
    let image = images::wallpaper_pixels(bytes).map_err(ActionError::invalid_input)?;
    encode(WallpaperOrigin::Bundled, image.width(), image.height(), image.as_raw())
}

fn render_error() -> ActionError {
    ActionError::unavailable("Could not draw this wallpaper. Try again.")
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
        if artwork::is_recipe(source) {
            return Self::file(source);
        }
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
        Self::background(source, read_background(source).map_err(ActionError::io)?).map(|(preview, _)| preview)
    }

    pub(super) fn generated(
        recipe: Recipe,
        digest: [u8; 32],
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Self, ActionError> {
        let width = 384;
        let height = 216;
        let rgba = recipe.render(width, height, cancelled).ok_or_else(render_error)?;
        Ok(Self {
            width,
            height,
            rgba,
            digest,
        })
    }

    pub(super) fn background(source: &Path, bytes: Vec<u8>) -> Result<(Self, Option<Recipe>), ActionError> {
        let digest = Sha256::digest(&bytes).into();
        if artwork::is_recipe(source) {
            let recipe = Recipe::decode(&bytes).map_err(ActionError::invalid_input)?;
            return Ok((Self::generated(recipe, digest, &|| false)?, Some(recipe)));
        }
        let picture = images::thumbnail(bytes).map_err(ActionError::invalid_input)?;
        Ok((
            Self {
                width: picture.width(),
                height: picture.height(),
                rgba: picture.into_raw(),
                digest,
            },
            None,
        ))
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

pub(super) fn encode(origin: WallpaperOrigin, width: u32, height: u32, pixels: &[u8]) -> Result<Vec<u8>, ActionError> {
    let mut revision = [0; 16];
    fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut revision))
        .map_err(|e| ActionError::io(format!("Could not create a wallpaper revision: {e}")))?;
    origin
        .encode(width, height, revision, pixels)
        .map_err(ActionError::invalid_input)
}

/// Pin a local image without keeping its source path.
pub fn pin_wallpaper(
    paths: &AppearancePaths,
    expected: &AppearanceRevision,
    path: &Path,
) -> Result<SaveResult, AppearanceError> {
    let photo = PersonalPicture::read(path)?;
    replace_checked(paths, expected, Some(&photo.0), &[AppearanceField::Wallpaper])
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
        let image = images::wallpaper_pixels(source)
            .map_err(|_| ActionError::invalid_input("This image is damaged, too large or unsupported."))?;
        let bytes = encode(WallpaperOrigin::Personal, image.width(), image.height(), image.as_raw())?;
        Ok(Self(Arc::new(bytes)))
    }
}

/// Publish bounded, normalized RGBA pixels supplied by the person.
pub fn set_personal_wallpaper(
    paths: &AppearancePaths,
    expected: &AppearanceRevision,
    width: u32,
    height: u32,
    pixels: &[u8],
) -> Result<(), AppearanceError> {
    let bytes = encode(WallpaperOrigin::Personal, width, height, pixels)?;
    replace_checked(paths, expected, Some(&bytes), &[AppearanceField::Wallpaper]).map(drop)
}

/// Restore the built-in choice only if the picture has not changed.
pub fn restore_wallpaper(paths: &AppearancePaths, expected: &AppearanceRevision) -> Result<(), AppearanceError> {
    replace_checked(paths, expected, None, &[AppearanceField::Wallpaper]).map(drop)
}

pub(super) fn builtin_digest(asset: &Path) -> Result<[u8; 32], ActionError> {
    let unavailable =
        || ActionError::unavailable("The built-in wallpaper is missing or damaged. Your picture is still pinned.");
    let bytes = images::read(asset).map_err(|_| unavailable())?;
    images::validate(&bytes).map_err(|_| unavailable())?;
    Ok(Sha256::digest(&bytes).into())
}

pub(super) fn follow_builtin(
    paths: &AppearancePaths,
    expected: &AppearanceRevision,
    asset: &Path,
) -> Result<SaveResult, AppearanceError> {
    let digest = builtin_digest(asset)?;
    let mut lock = lock(paths)?;
    let (current, _) = read_locked(paths, &lock);
    expected.check(&current, &[AppearanceField::Theme, AppearanceField::Wallpaper])?;
    if builtin_digest(asset)? != digest {
        return Err(ActionError::conflict("The built-in wallpaper changed. Review it and try again.").into());
    }
    lock.commit(current.preferences(), None, WallpaperEdit::Restore)
        .map_err(store_error)?;
    Ok(saved(paths, lock, None))
}

fn replace_checked(
    paths: &AppearancePaths,
    expected: &AppearanceRevision,
    bytes: Option<&[u8]>,
    fields: &[AppearanceField],
) -> Result<SaveResult, AppearanceError> {
    let mut lock = lock(paths)?;
    let (current, _) = read_locked(paths, &lock);
    expected.check(&current, fields)?;
    let change = bytes.map_or(WallpaperEdit::Restore, WallpaperEdit::Replace);
    lock.commit(current.preferences(), None, change).map_err(store_error)?;
    Ok(saved(paths, lock, None))
}
