// SPDX-License-Identifier: MIT
//! Theme discovery, persistence, atomic activation, and multi-background management.

mod applications;
mod backgrounds;
mod bundles;
mod collection;
mod library;
pub mod releases;
mod revisions;
#[cfg(any(test, feature = "test-support"))]
mod test_support;
mod watch;

pub use watch::{ThemeSubscription, ThemeWatcher, WatchHandle};

pub use applications::{AppFiles, AppSupport, Application, FileStatus};
pub use backgrounds::{
    SHELL_ASSETS_DIR, ShellAssetName, background_name, builtin_background_path, read_recipe, shell_asset_path,
};
pub use bundles::{DeletedTheme, StagedTheme};
pub use library::{LIBRARY_FILE_NAME, LibraryTheme, ThemeOrigin};
pub(crate) use revisions::files::digest;
pub use revisions::{
    ACTIVE_FILE_NAME, APPEARANCE_DIRECTORY, APPEARANCE_LOCK, AppearanceLock, DesktopChange, EARLIER_DIRECTORY,
    SavedAppearance, WallpaperEdit,
};

use crate::{ActiveTheme, Theme, preferences::AppearanceIdentity, validate_slug, wallpaper};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    io::{self, Read},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

pub(super) const MAX_JSON_BYTES: u64 = 256 * 1024;

/// The folder the themes CrowbarOS ships are installed in, one folder a theme.
pub const SYSTEM_THEMES_DIR: &str = "/usr/share/crowbaros/themes";

/// Manages built-in, system, and user themes plus live activation on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeStore {
    config_dir: PathBuf,
    system_dir: PathBuf,
    xdg_config_dir: PathBuf,
    #[cfg(feature = "test-support")]
    fixture_art: Option<PathBuf>,
}

impl ThemeStore {
    /// Create a store with explicit `config_dir` (e.g. `<xdg>/crowbaros`) and `system_dir`
    /// (e.g. `/usr/share/crowbaros/themes`).
    ///
    /// If `config_dir` ends with `"crowbaros"`, per-app config files (`foot/theme.ini`,
    /// `gtk-3.0/colors.css`, `gtk-4.0/colors.css`) are written under its parent directory;
    /// otherwise they are written inside `config_dir` so tests stay fully isolated.
    pub fn new(config_dir: PathBuf, system_dir: PathBuf) -> Self {
        let xdg_config_dir = if config_dir.file_name() == Some(OsStr::new("crowbaros")) {
            config_dir
                .parent()
                .map_or_else(|| config_dir.clone(), Path::to_path_buf)
        } else {
            config_dir.clone()
        };
        Self {
            config_dir,
            system_dir,
            xdg_config_dir,
            #[cfg(feature = "test-support")]
            fixture_art: None,
        }
    }

    /// Override the XDG config root where per-app theme files (`foot/`, `gtk-3.0/`, `gtk-4.0/`)
    /// are generated.
    pub fn with_xdg_config_dir(mut self, xdg_config_dir: PathBuf) -> Self {
        self.xdg_config_dir = xdg_config_dir;
        self
    }

    /// Create a store for the current person's account using `$XDG_CONFIG_HOME/crowbaros`
    /// (falling back to `$HOME/.config/crowbaros`) and `/usr/share/crowbaros/themes`.
    pub fn for_user() -> Result<Self, String> {
        let xdg_config_dir = crowbar_fs::xdg_config_dir().map_err(|e| e.to_string())?;
        Ok(Self {
            config_dir: crowbar_fs::crowbar_config_dir().map_err(|e| e.to_string())?,
            system_dir: PathBuf::from(SYSTEM_THEMES_DIR),
            xdg_config_dir,
            #[cfg(feature = "test-support")]
            fixture_art: None,
        })
    }

    /// Whether the login account's launcher serves this configuration directory.
    pub fn uses_account_config(&self) -> bool {
        use nix::unistd::{Uid, User};
        User::from_uid(Uid::effective())
            .ok()
            .flatten()
            .is_some_and(|user| user.dir.is_absolute() && crowbar_fs::person_config_dir(&user.dir) == self.config_dir)
    }

    /// Directory holding the person's saved appearance and themes.
    pub fn config_dir(&self) -> &Path {
        &self.config_dir
    }

    /// System themes directory (default `/usr/share/crowbaros/themes`).
    pub fn system_dir(&self) -> &Path {
        &self.system_dir
    }

    /// XDG config directory holding `foot/`, `gtk-3.0/`, and `gtk-4.0/`.
    pub fn xdg_config_dir(&self) -> &Path {
        &self.xdg_config_dir
    }

    /// The one file that holds the saved desktop.
    pub fn active_path(&self) -> PathBuf {
        self.appearance_directory().join(ACTIVE_FILE_NAME)
    }

    pub fn appearance_directory(&self) -> PathBuf {
        self.config_dir.join(APPEARANCE_DIRECTORY)
    }

    /// Read the saved desktop without modifying the person's files.
    pub fn saved_appearance(&self) -> io::Result<Option<SavedAppearance>> {
        revisions::read(&self.appearance_directory())
    }

    /// Publish embedded Nullkeel Dark and pause automation, even if the old picture is unreadable.
    /// The returned writer holds the committed revision for application settings.
    pub fn reset_appearance(&self, from_agent: bool) -> io::Result<AppearanceLock> {
        AppearanceLock::reset(self, from_agent)
    }

    /// Lock the person's appearance and catalog for one edit.
    pub fn lock_appearance(&self) -> io::Result<AppearanceLock> {
        AppearanceLock::acquire(self)
    }

    /// Path to `<config_dir>/themes`.
    pub fn user_themes_dir(&self) -> PathBuf {
        self.config_dir.join("themes")
    }

    /// Author releases are installed separately from editable personal themes.
    pub fn releases_dir(&self) -> PathBuf {
        self.config_dir.join(releases::DIRECTORY)
    }

    /// The installed family ID for a visible variant, including aliases and edited variants.
    pub fn release_id<'a>(&self, theme: &'a crate::Theme) -> Option<&'a str> {
        let root = installed_root(theme)?.strip_prefix(self.releases_dir()).ok()?;
        let id = root.iter().next()?.to_str()?;
        validate_slug(id).ok()?;
        Some(id)
    }

    /// Read the selected release or the original before the first catalog change.
    pub fn installation(&self, id: &str) -> Option<releases::Installation> {
        releases::Installation::open(self, id)
    }

    /// Find the original installed source for a canonical family ID.
    pub fn release_source(&self, id: &str) -> Option<(PathBuf, Option<releases::Release>)> {
        validate_slug(id).ok()?;
        let shipped = self.system_dir().join(collection::DIRECTORY).join(id);
        if shipped.is_dir() {
            return Some((shipped, None));
        }
        let installed = self.installation(id)?;
        (installed.release.family == id).then(|| (installed.root.join("source"), Some(installed.release)))
    }

    /// Read the small catalog indexes without decoding artwork or opening author files.
    pub fn installed_releases(&self) -> BTreeMap<PathBuf, releases::Release> {
        releases::Installation::all(self)
            .map(|item| (item.root, item.release))
            .collect()
    }

    /// The original family eligible for native rendering of this installed artwork.
    pub fn collection_family<'a>(&self, theme: &'a Theme, file: &str) -> Option<&'a str> {
        let root = installed_root(theme)?;
        let own = |folder: &PathBuf| folder.join("backgrounds").join(file).exists();
        if root.parent()? != self.system_dir.join(collection::DIRECTORY)
            || !theme.backgrounds.iter().any(|entry| entry == file)
            || (!theme.builtin && theme.root_dir.as_ref().is_some_and(own))
        {
            return None;
        }
        root.file_name()?.to_str().filter(|id| collection::is_original(id))
    }

    /// Match a bundled wallpaper to its installed original, including the published pixels.
    #[cfg(feature = "images")]
    pub fn original_family(&self, active: &ActiveTheme, info: &wallpaper::Info, rgba: &[u8]) -> Option<String> {
        if info.origin != wallpaper::Origin::Bundled || active.background_revision.as_ref() != Some(&info.revision) {
            return None;
        }
        let file = active.background.as_deref()?;
        let theme = self.get_theme(&active.theme_id)?;
        let family = self.collection_family(&theme, file)?;
        let path = self.resolve_background_path(&theme, Some(file))?;
        if active.background_path.as_ref() != Some(&path) {
            return None;
        }
        let image = crate::images::load(&path).ok()?;
        if image.dimensions() != (info.width, info.height) || image.as_raw() != rgba {
            return None;
        }
        Some(family.to_owned())
    }

    /// Read the active catalog identity without loading wallpaper pixels.
    pub fn load_identity(&self) -> io::Result<AppearanceIdentity> {
        Ok(self.display_appearance()?.identity(self))
    }

    /// Inspect the bounded header without loading the picture or its source path.
    pub fn wallpaper_info(&self) -> io::Result<Option<wallpaper::Info>> {
        Ok(self
            .saved_appearance()?
            .and_then(|saved| saved.wallpaper_info().cloned()))
    }

    /// Read the saved desktop, or the embedded defaults for an empty account.
    pub fn display_appearance(&self) -> io::Result<SavedAppearance> {
        Ok(self.saved_appearance()?.unwrap_or_default())
    }

    /// Read the saved desktop, using the embedded fallback if it is damaged.
    pub fn load_active(&self) -> ActiveTheme {
        self.display_appearance()
            .map_or_else(|_| ActiveTheme::fallback(), |saved| saved.active(self))
    }

    /// Identify replacements of the saved desktop without loading it.
    pub fn active_fingerprint(&self) -> Option<(u64, u64)> {
        let head = self.active_path().symlink_metadata().ok()?;
        let changed = head.ctime().wrapping_mul(1_000_000_000).wrapping_add(head.ctime_nsec());
        Some((head.ino(), changed as u64))
    }
}

/// The shipped or installed folder that holds a theme's pictures, even once the person edited it.
fn installed_root(theme: &Theme) -> Option<&PathBuf> {
    if theme.builtin {
        theme.root_dir.as_ref()
    } else {
        theme.original.as_ref()
    }
}

pub(super) fn contained(path: &Path, root: &Path) -> bool {
    match (path.canonicalize(), root.canonicalize()) {
        (Ok(path), Ok(root)) => path.starts_with(root),
        _ => false,
    }
}

pub(crate) fn read_bundle_file(root: &Path, name: &Path, limit: u64) -> Result<Vec<u8>, crowbar_fs::ReadError> {
    use crowbar_fs::{ReadError, open_regular_beneath_nofollow};
    let (file, meta) = open_regular_beneath_nofollow(root, name, Some(limit))?;
    if meta.nlink() != 1 {
        return Err(ReadError::NotRegularFile);
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(limit.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(ReadError::TooLarge { max_bytes: limit });
    }
    Ok(bytes)
}

pub(super) fn read_bounded(path: &Path, max_bytes: u64) -> Result<Vec<u8>, String> {
    crowbar_fs::read_regular_bounded(path, max_bytes).map_err(|e| match e {
        crowbar_fs::ReadError::TooLarge { max_bytes } => {
            format!("File '{}' exceeds the {} byte limit.", path.display(), max_bytes)
        }
        other => format!("Failed to read '{}': {other}", path.display()),
    })
}
