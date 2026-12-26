// SPDX-License-Identifier: MIT

use super::{LibraryTheme, WorkingTheme};
use crate::{
    ActionError,
    appearance::{
        AppearancePaths, pictures,
        selection::{draws_its_picture, own_background, stays, usual_background},
    },
};
use crowbar_theme::{Theme, images, store::SavedAppearance, wallpaper};
use std::{
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

type Compared = (PathBuf, [i64; 6], String);

static LAST: Mutex<Option<(Compared, bool)>> = Mutex::new(None);

/// The theme the desktop shows as it is in the library now, down to the pixels of its wallpaper.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OnDesktop {
    version: String,
    wallpaper: Option<String>,
    pinned: bool,
}

impl OnDesktop {
    /// Read what the desktop shows, or none if its theme has changed or left the library since. This
    /// may decode a picture, so call it on a worker.
    pub fn read(paths: &AppearancePaths, saved: &SavedAppearance, library: &[LibraryTheme]) -> Option<Self> {
        let shown = |entry: &&LibraryTheme| !entry.hidden && is_current(paths, saved, &entry.theme);
        let theme = &library.iter().find(shown)?.theme;
        Some(Self {
            version: theme.version(),
            wallpaper: own_background(saved, theme).map(str::to_owned),
            pinned: saved.wallpaper_pinned(),
        })
    }

    /// Whether applying this theme would change nothing: it is saved, the desktop has this version of
    /// it, and shows the selected picture or a wallpaper that stays.
    pub fn shows(&self, theme: &WorkingTheme) -> bool {
        theme.version().is_some_and(|version| self.has(&version))
            && theme.unchanged()
            && (self.pinned
                || theme
                    .wallpaper()
                    .is_none_or(|name| self.wallpaper.as_deref() == Some(name)))
    }

    /// Whether the desktop has this version of a theme, with any of its wallpapers.
    pub fn has(&self, version: &str) -> bool {
        self.version == version
    }
}

fn is_current(paths: &AppearancePaths, saved: &SavedAppearance, theme: &Theme) -> bool {
    let store = paths.theme_store();
    if !saved.is_theme(theme) || !saved.shows_edition(theme) {
        return false;
    }
    if stays(saved, Some(&theme.id)) {
        return usual_background(saved, theme) == saved.background();
    }
    if draws_its_picture(&store, saved, theme) {
        return true;
    }
    let Some(name) = saved.background() else {
        return true;
    };
    let Some(info) = saved.wallpaper_info() else {
        return false;
    };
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
    let bytes = images::read(file).map_err(ActionError::io)?;
    let (_, fresh) = pictures::catalog_pixels(bytes)?;
    let decode = |bytes| wallpaper::decode(bytes).map_err(ActionError::corrupt_state);
    let ((new, fresh), (old, kept)) = (decode(&fresh)?, decode(kept)?);
    Ok((new.width, new.height) == (old.width, old.height) && fresh == kept)
}
