// SPDX-License-Identifier: MIT

use super::revision::{lock, read_locked, store_error};
use super::{AppearanceError, AppearanceField, AppearancePaths, AppearanceRevision, WallpaperOrigin};
use crate::ActionError;
use crowbar_theme::store::WallpaperEdit;
use std::{fs, io::Read};

pub(super) fn encode(origin: WallpaperOrigin, width: u32, height: u32, pixels: &[u8]) -> Result<Vec<u8>, ActionError> {
    let mut revision = [0; 16];
    fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut revision))
        .map_err(|e| ActionError::io(format!("Could not create a wallpaper revision: {e}")))?;
    origin
        .encode(width, height, revision, pixels)
        .map_err(ActionError::invalid_input)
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
    replace_checked(paths, expected, Some(&bytes))
}

/// Restore the built-in choice only if the picture has not changed.
pub fn restore_wallpaper(paths: &AppearancePaths, expected: &AppearanceRevision) -> Result<(), AppearanceError> {
    replace_checked(paths, expected, None)
}

fn replace_checked(
    paths: &AppearancePaths,
    expected: &AppearanceRevision,
    bytes: Option<&[u8]>,
) -> Result<(), AppearanceError> {
    let mut lock = lock(paths)?;
    let (current, _) = read_locked(paths, &lock);
    expected.check(&current, &[AppearanceField::Wallpaper])?;
    let change = bytes.map_or(WallpaperEdit::Restore, WallpaperEdit::Replace);
    lock.commit(current.preferences(), None, change).map_err(store_error)?;
    Ok(())
}
