// SPDX-License-Identifier: MIT

use super::revision::{lock, read_locked, store_error};
use super::{
    AppearanceError, AppearanceField, AppearancePaths, AppearanceRevision, SaveResult, WallpaperOrigin, store::saved,
};
use crate::ActionError;
use crowbar_theme::store::WallpaperEdit;
use std::{fs, io::Read, path::Path};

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
    let source = crowbar_theme::images::read(path)
        .map_err(|_| ActionError::invalid_input("Choose a readable image file of at most 64 MiB."))?;
    let image = crowbar_theme::images::wallpaper_pixels(source)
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
) -> Result<SaveResult, AppearanceError> {
    replace_checked(
        paths,
        expected,
        None,
        &[AppearanceField::Theme, AppearanceField::Wallpaper],
    )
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
