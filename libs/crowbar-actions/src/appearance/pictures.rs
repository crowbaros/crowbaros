// SPDX-License-Identifier: MIT

use super::revision::{lock, read_locked, store_error};
use super::{
    AppearanceError, AppearanceField, AppearancePaths, AppearanceRevision, SaveResult, WallpaperOrigin, store::saved,
};
use crate::ActionError;
use crowbar_theme::{images, store::WallpaperEdit};
use sha2::{Digest, Sha256};
use std::{fs, io::Read, os::unix::fs::FileExt, path::Path, sync::Arc};

#[derive(Clone, Debug)]
pub(super) struct PictureFile(Arc<fs::File>);

impl PictureFile {
    pub(super) fn open(root: &Path, name: &Path) -> Result<Self, crowbar_fs::ReadError> {
        let (file, _) = crowbar_fs::open_regular_beneath_nofollow(root, name, Some(images::MAX_FILE))?;
        Ok(Self(Arc::new(file)))
    }

    pub(super) fn read(&self) -> Result<Vec<u8>, crowbar_fs::ReadError> {
        let size = self.0.metadata()?.len();
        if size > images::MAX_FILE {
            return Err(crowbar_fs::ReadError::TooLarge {
                max_bytes: images::MAX_FILE,
            });
        }
        let mut bytes = vec![0; size as usize];
        self.0.read_exact_at(&mut bytes, 0)?;
        Ok(bytes)
    }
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
    pub(super) fn file(source: &Path) -> Result<Self, ActionError> {
        Self::image(images::read(source).map_err(ActionError::io)?)
    }

    pub(super) fn image(bytes: Vec<u8>) -> Result<Self, ActionError> {
        let digest = Sha256::digest(&bytes).into();
        let picture = images::thumbnail(bytes).map_err(ActionError::invalid_input)?;
        Ok(Self {
            width: picture.width(),
            height: picture.height(),
            rgba: picture.into_raw(),
            digest,
        })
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
    if !path.is_absolute() {
        return Err(ActionError::invalid_input("Choose an absolute local image path.").into());
    }
    let source = images::read(path)
        .map_err(|_| ActionError::invalid_input("Choose a readable image file of at most 64 MiB."))?;
    let image = images::wallpaper_pixels(source)
        .map_err(|_| ActionError::invalid_input("This image is damaged, too large or unsupported."))?;
    let bytes = encode(WallpaperOrigin::Personal, image.width(), image.height(), image.as_raw())?;
    replace_checked(paths, expected, Some(&bytes), &[AppearanceField::Wallpaper])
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

pub(super) fn follow_builtin(
    paths: &AppearancePaths,
    expected: &AppearanceRevision,
    asset: &Path,
) -> Result<SaveResult, AppearanceError> {
    let unavailable =
        || ActionError::unavailable("The built-in wallpaper is missing or damaged. Your picture is still pinned.");
    let bytes = images::read(asset).map_err(|_| unavailable())?;
    images::validate(&bytes).map_err(|_| unavailable())?;
    let mut lock = lock(paths)?;
    let (current, _) = read_locked(paths, &lock);
    expected.check(&current, &[AppearanceField::Theme, AppearanceField::Wallpaper])?;
    if images::read(asset).map_err(|_| unavailable())? != bytes {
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
