// SPDX-License-Identifier: MIT
//! Theme discovery, persistence, atomic activation, and multi-background management.

mod backgrounds;
mod collection;
mod crud;

pub use backgrounds::{SHELL_ASSETS_DIR, ShellAssetName, builtin_background_path};

use crate::{
    ActiveTheme, SCHEMA_VERSION, Theme, ThemeColors,
    builtin::{builtin_order, builtin_themes, nullkeel_dark},
    preferences::{AppearanceIdentity, AppearancePreferences, ArrayOrder, Leniency, UnnamedFields, WallpaperText},
    validate_filename, validate_slug, wallpaper,
};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs,
    io::{self, Read},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) const MAX_JSON_BYTES: u64 = 256 * 1024;

/// The name the person's appearance preferences are saved under, in the
/// config directory a [`ThemeStore`] is given.
pub const APPEARANCE_FILE_NAME: &str = "appearance.json";

/// The name the active theme is saved under, in the config directory a
/// [`ThemeStore`] is given.
pub const CURRENT_THEME_FILE_NAME: &str = "current-theme.json";

/// The folder the themes CrowbarOS ships are installed in, one folder a theme.
pub const SYSTEM_THEMES_DIR: &str = "/usr/share/crowbaros/themes";

/// How the theme store reads the saved appearance. It refuses a field the
/// schema does not name, as a save does. Unlike a save, it takes any text as
/// the wallpaper.
const SAVED_APPEARANCE: Leniency = Leniency {
    unnamed_fields: UnnamedFields::Refused,
    wallpaper: WallpaperText::Any,
    array: ArrayOrder::WallpaperThird,
};

/// Manages built-in, system, and user themes plus live activation on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeStore {
    config_dir: PathBuf,
    system_dir: PathBuf,
    xdg_config_dir: PathBuf,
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
        })
    }

    /// Directory holding `current-theme.json`, `appearance.json`, and `themes/`.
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

    /// Path to `<config_dir>/current-theme.json`.
    pub fn current_theme_path(&self) -> PathBuf {
        self.config_dir.join(CURRENT_THEME_FILE_NAME)
    }

    /// Path to `<config_dir>/appearance.json`.
    pub fn appearance_path(&self) -> PathBuf {
        self.config_dir.join(APPEARANCE_FILE_NAME)
    }

    /// Path to `<config_dir>/themes`.
    pub fn user_themes_dir(&self) -> PathBuf {
        self.config_dir.join("themes")
    }

    fn installed(&self) -> BTreeMap<String, Theme> {
        let mut by_id: BTreeMap<String, Theme> = BTreeMap::new();

        for theme in builtin_themes()
            .into_iter()
            .chain(collection::installed(&self.system_dir))
        {
            by_id.insert(theme.id.clone(), theme);
        }

        for mut theme in scan_theme_dir(&self.system_dir) {
            theme.builtin = true;
            by_id.insert(theme.id.clone(), theme);
        }
        by_id
    }

    /// Look up the system or embedded design revealed by removing a personal override.
    pub fn installed_theme(&self, id: &str) -> Option<Theme> {
        self.installed().remove(id)
    }

    /// List all available themes: embedded built-ins merged with `system_dir` and user
    /// overrides/custom themes in `<config_dir>/themes/<slug>/theme.json`.
    ///
    /// Built-in themes appear first in canonical order, followed by extra system themes
    /// and custom themes sorted alphabetically by name.
    pub fn list_themes(&self) -> Vec<Theme> {
        let mut by_id = self.installed();
        for theme in scan_theme_dir(&self.user_themes_dir()) {
            by_id.insert(theme.id.clone(), theme);
        }

        let mut themes: Vec<Theme> = by_id.into_values().collect();
        themes.sort_by(|a, b| {
            let ao = builtin_order(&a.id);
            let bo = builtin_order(&b.id);
            match (ao, bo) {
                (Some(ai), Some(bi)) => ai.cmp(&bi),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => b
                    .builtin
                    .cmp(&a.builtin)
                    .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                    .then_with(|| a.id.cmp(&b.id)),
            }
        });
        themes
    }

    /// Look up a theme by validated slug ID.
    pub fn get_theme(&self, theme_id: &str) -> Option<Theme> {
        validate_slug(theme_id).ok()?;
        self.list_themes().into_iter().find(|t| t.id == theme_id)
    }

    /// The installed collection family for a catalog entry and its selected artwork.
    pub fn collection_family<'a>(&self, theme: &'a Theme, file: &str) -> Option<&'a str> {
        let root = theme.root_dir.as_ref()?;
        if !theme.builtin
            || root.parent()? != self.system_dir.join(collection::DIRECTORY)
            || !theme.backgrounds.iter().any(|entry| entry == file)
        {
            return None;
        }
        root.file_name()?.to_str()
    }

    /// Match a bundled wallpaper to its installed original, including the published pixel revision.
    #[cfg(feature = "images")]
    pub fn original_family(&self, active: &ActiveTheme, info: &wallpaper::Info, rgba: &[u8]) -> Option<String> {
        if info.origin != wallpaper::Origin::Bundled || active.background_revision.as_ref() != Some(&info.revision) {
            return None;
        }
        let file = active.background.as_deref()?;
        let theme = self.get_theme(&active.theme_id)?;
        let family = self.collection_family(&theme, file)?;
        let path = self.resolve_background_path(&theme, Some(file))?;
        let image = crate::images::load(&path).ok()?;
        if image.dimensions() != (info.width, info.height) || image.as_raw() != rgba {
            return None;
        }
        Some(family.to_owned())
    }

    /// Read the active catalog identity and the wallpaper header without loading pixels.
    pub fn load_identity(&self) -> io::Result<AppearanceIdentity> {
        self.identity_for(&self.read_saved_appearance().unwrap_or_default())
    }

    /// Resolve the identity using preferences already decoded by the caller.
    pub fn identity_for(&self, preferences: &AppearancePreferences) -> io::Result<AppearanceIdentity> {
        let active = self.load_active();
        let pixels = self.wallpaper_info()?;
        let shipped = if pixels.is_none() {
            self.get_theme(&active.theme_id)
                .map_or_else(Vec::new, |theme| self.shipped_backgrounds(&theme))
        } else {
            Vec::new()
        };
        Ok(preferences.identity(&active, pixels.as_ref(), &shipped))
    }

    /// Inspect the bounded header without loading the picture or its source path.
    pub fn wallpaper_info(&self) -> io::Result<Option<wallpaper::Info>> {
        Self::wallpaper_info_with(|| {
            crowbar_fs::open_regular_beneath_nofollow(
                self.config_dir(),
                Path::new(wallpaper::FILE_NAME),
                Some(wallpaper::MAX_FILE_BYTES as u64),
            )
        })
    }

    pub(super) fn wallpaper_info_with(
        mut open: impl FnMut() -> Result<(fs::File, fs::Metadata), crowbar_fs::ReadError>,
    ) -> io::Result<Option<wallpaper::Info>> {
        use crowbar_fs::ReadError;

        for _ in 0..8 {
            let (mut file, meta) = match open() {
                Ok(opened) => opened,
                Err(ReadError::NotFound(_)) => return Ok(None),
                Err(ReadError::Io(e) | ReadError::PermissionDenied(e)) => return Err(e),
                Err(e) => return Err(io::Error::new(io::ErrorKind::InvalidData, e)),
            };
            if meta.nlink() == 0 {
                continue;
            }
            if meta.nlink() > 1 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Wallpaper must have one link",
                ));
            }
            let mut header = [0; wallpaper::HEADER_LEN];
            file.read_exact(&mut header)?;
            return wallpaper::read_header(&header, meta.len())
                .map(Some)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e));
        }
        Err(io::Error::other("Wallpaper changed while being read"))
    }

    /// Load the active theme state from `<config_dir>/current-theme.json`, falling back to
    /// `<config_dir>/appearance.json` (or preferring `appearance.json` if it was updated more
    /// recently than `current-theme.json`) and finally to `nullkeel-dark`.
    pub fn load_active(&self) -> ActiveTheme {
        let legacy_is_newer = match (
            file_mtime(&self.current_theme_path()),
            file_mtime(&self.appearance_path()),
        ) {
            (Some(cur), Some(leg)) => leg > cur,
            _ => false,
        };

        if !legacy_is_newer && let Some(mut active) = self.read_current_theme() {
            let needs_resolve = active.background_path.as_ref().is_none_or(|p| !p.is_file());
            if needs_resolve
                && let Some(bg) = active.background.as_deref()
                && let Some(theme) = self.get_theme(&active.theme_id)
            {
                active.background_path = self.resolve_background_path(&theme, Some(bg));
            }
            return active;
        }

        if let Some(saved) = self.read_saved_appearance() {
            let theme = self.get_theme(saved.theme.theme_id()).unwrap_or_else(nullkeel_dark);
            let bg = saved.wallpaper.background_filename().to_string();
            let background_path = self.resolve_background_path(&theme, Some(&bg));
            let colors = if saved.studio {
                ThemeColors::studio_neutral()
            } else {
                theme.colors.clone()
            };
            return ActiveTheme {
                schema_version: SCHEMA_VERSION,
                theme_id: theme.id,
                theme_name: theme.name,
                appearance: theme.appearance,
                studio: saved.studio,
                background: Some(bg),
                background_path,
                background_revision: None,
                colors,
                generation: 0,
            };
        }

        if let Some(mut active) = self.read_current_theme() {
            let needs_resolve = active.background_path.as_ref().is_none_or(|p| !p.is_file());
            if needs_resolve
                && let Some(bg) = active.background.as_deref()
                && let Some(theme) = self.get_theme(&active.theme_id)
            {
                active.background_path = self.resolve_background_path(&theme, Some(bg));
            }
            return active;
        }

        let fallback = self.get_theme("nullkeel-dark").unwrap_or_else(nullkeel_dark);
        let bg = fallback.backgrounds.first().cloned();
        let background_path = bg
            .as_deref()
            .and_then(|name| self.resolve_background_path(&fallback, Some(name)));
        ActiveTheme {
            schema_version: SCHEMA_VERSION,
            theme_id: fallback.id,
            theme_name: fallback.name,
            appearance: fallback.appearance,
            studio: false,
            background: bg,
            background_path,
            background_revision: None,
            colors: fallback.colors,
            generation: 0,
        }
    }

    /// Return a fast `(mtime_nanos, byte_len)` fingerprint of the active theme file
    /// for live change detection without parsing JSON.
    pub fn active_fingerprint(&self) -> Option<(u64, u64)> {
        let path = self.active_watch_path()?;
        let meta = fs::metadata(path).ok()?;
        let modified = meta.modified().ok()?;
        let dur = modified.duration_since(UNIX_EPOCH).unwrap_or_default();
        let nanos = dur
            .as_secs()
            .saturating_mul(1_000_000_000)
            .saturating_add(u64::from(dur.subsec_nanos()));
        Some((nanos, meta.len()))
    }

    fn active_watch_path(&self) -> Option<PathBuf> {
        let current = self.current_theme_path();
        let legacy = self.appearance_path();
        match (file_mtime(&current), file_mtime(&legacy)) {
            (Some(c), Some(l)) => Some(if l > c { legacy } else { current }),
            (Some(_), None) => Some(current),
            (None, Some(_)) => Some(legacy),
            (None, None) => None,
        }
    }

    pub(super) fn read_current_theme(&self) -> Option<ActiveTheme> {
        let bytes = read_bounded(&self.current_theme_path(), MAX_JSON_BYTES).ok()?;
        let mut active: ActiveTheme = serde_json::from_slice(&bytes).ok()?;
        validate_slug(&active.theme_id).ok()?;
        if active
            .background
            .as_deref()
            .is_none_or(|name| validate_filename(name).is_err())
        {
            active.background = None;
            active.background_path = None;
            active.background_revision = None;
        } else if active
            .background_revision
            .as_deref()
            .is_some_and(|r| !wallpaper::valid_revision(r))
        {
            active.background_revision = None;
        }
        (active.schema_version == SCHEMA_VERSION).then_some(active)
    }

    pub(super) fn read_saved_appearance(&self) -> Option<AppearancePreferences> {
        let bytes = read_bounded(&self.appearance_path(), MAX_JSON_BYTES).ok()?;
        AppearancePreferences::read_lenient(&bytes, SAVED_APPEARANCE)
    }
}

pub(super) fn contained(path: &Path, root: &Path) -> bool {
    match (path.canonicalize(), root.canonicalize()) {
        (Ok(path), Ok(root)) => path.starts_with(root),
        _ => false,
    }
}

pub(super) fn refuse_symlink_ancestors(path: &Path) -> Result<(), String> {
    crowbar_fs::refuse_symlink_ancestors(path).map_err(|_| "Theme folders must not be symbolic links.".into())
}

fn scan_theme_dir(dir: &Path) -> Vec<Theme> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() || !contained(&path, dir) {
            continue;
        }
        let Some(folder_name) = entry.file_name().into_string().ok() else {
            continue;
        };
        if validate_slug(&folder_name).is_err() {
            continue;
        }
        let manifest = path.join("theme.json");
        let Ok(bytes) = read_bounded(&manifest, MAX_JSON_BYTES) else {
            continue;
        };
        let Ok(mut theme) = serde_json::from_slice::<Theme>(&bytes) else {
            continue;
        };
        if theme.schema_version != SCHEMA_VERSION || validate_slug(&theme.id).is_err() || theme.id != folder_name {
            continue;
        }
        theme.backgrounds.retain(|bg| validate_filename(bg).is_ok());
        theme.backgrounds.truncate(16);
        if theme.name.len() > 128 || theme.author.len() > 128 {
            continue;
        }
        theme.root_dir = Some(path);
        out.push(theme);
    }
    out
}

fn file_mtime(path: &Path) -> Option<SystemTime> {
    if !path.is_file() {
        return None;
    }
    fs::metadata(path).ok()?.modified().ok()
}

pub(super) fn read_bounded(path: &Path, max_bytes: u64) -> Result<Vec<u8>, String> {
    crowbar_fs::read_regular_bounded(path, max_bytes).map_err(|e| match e {
        crowbar_fs::ReadError::TooLarge { max_bytes } => {
            format!("File '{}' exceeds the {} byte limit.", path.display(), max_bytes)
        }
        other => format!("Failed to read '{}': {other}", path.display()),
    })
}

pub(super) fn atomic_write(path: &Path, data: &[u8]) -> Result<(), String> {
    crowbar_fs::write_atomic(
        path,
        data,
        crowbar_fs::WriteOptions::private().with_refuse_symlink_ancestors(true),
    )
    .map_err(|e| format!("Failed to write '{}': {e}", path.display()))
}
