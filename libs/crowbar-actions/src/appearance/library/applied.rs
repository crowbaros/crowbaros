// SPDX-License-Identifier: MIT

use crate::{
    ActionError,
    appearance::{AppearancePaths, pictures, selection::draws_its_picture},
};
use crowbar_theme::{Theme, store::SavedAppearance, wallpaper};
use std::{
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

type Compared = (PathBuf, [i64; 6], String);

static LAST: Mutex<Option<(Compared, bool)>> = Mutex::new(None);

/// Whether the desktop shows this theme down to the pixels of its wallpaper, so applying it would
/// change nothing. This may decode a picture, so call it on a worker.
pub fn is_applied(paths: &AppearancePaths, saved: &SavedAppearance, theme: &Theme) -> bool {
    let store = paths.theme_store();
    if !saved.is_theme(theme) || !saved.shows_edition(theme) {
        return false;
    }
    let (Some(name), Some(info)) = (saved.background(), saved.wallpaper_info()) else {
        return true;
    };
    if saved.wallpaper_pinned() || draws_its_picture(&store, saved, theme) {
        return true;
    }
    let Some(file) = store.resolve_background_path(theme, Some(name)) else {
        return false;
    };
    let Ok(stamp) = stamp(&file) else { return false };
    let compared = (file, stamp, info.revision.clone());
    let last = || LAST.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, same)) = last().as_ref().filter(|(key, _)| *key == compared) {
        return *same;
    }
    let same = saved
        .wallpaper_bytes(&store)
        .is_ok_and(|kept| kept.is_some_and(|kept| draws_the_same(&compared.0, &kept).unwrap_or(false)));
    *last() = Some((compared, same));
    same
}

fn stamp(file: &Path) -> io::Result<[i64; 6]> {
    let meta = fs::metadata(file)?;
    Ok([
        meta.ino() as i64,
        meta.len() as i64,
        meta.mtime(),
        meta.mtime_nsec(),
        meta.ctime(),
        meta.ctime_nsec(),
    ])
}

fn draws_the_same(file: &Path, kept: &[u8]) -> Result<bool, ActionError> {
    let bytes = pictures::read_background(file).map_err(ActionError::io)?;
    let (_, fresh) = pictures::catalog_pixels(file, bytes)?;
    let decode = |bytes| wallpaper::decode(bytes).map_err(ActionError::corrupt_state);
    let ((new, fresh), (old, kept)) = (decode(&fresh)?, decode(kept)?);
    Ok((new.width, new.height) == (old.width, old.height) && fresh == kept)
}
