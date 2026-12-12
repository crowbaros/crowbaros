// SPDX-License-Identifier: MIT

use super::revision::{lock, read_locked};
use super::{AppearanceError, AppearanceField, AppearancePaths, AppearanceRevision, WallpaperOrigin};
use crate::ActionError;
use std::{
    fs,
    io::{self, Read},
};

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
    let _lock = lock(paths)?;
    let (current, _) = read_locked(paths)?;
    expected.check(&current, &[AppearanceField::Wallpaper])?;
    publish(paths, bytes)?;
    Ok(())
}

pub(super) fn publish(paths: &AppearancePaths, bytes: Option<&[u8]>) -> Result<(), ActionError> {
    let path = paths.custom_wallpaper_path();
    if let Some(bytes) = bytes {
        crowbar_fs::write_atomic(
            &path,
            bytes,
            crowbar_fs::WriteOptions::private().with_refuse_symlink_ancestors(true),
        )
        .map_err(|e| ActionError::io(format!("Could not save the wallpaper: {e}")))?;
    } else {
        match fs::remove_file(&path) {
            Ok(()) => (),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => {
                return Err(ActionError::io(format!(
                    "Could not restore the built-in wallpaper: {e}"
                )));
            }
        }
    }
    crowbar_fs::sync_parent_dir(&path).map_err(|e| {
        ActionError::io(format!(
            "The wallpaper changed, but saving the folder to disk failed: {e}"
        ))
    })
}
