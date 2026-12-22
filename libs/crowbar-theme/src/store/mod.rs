// SPDX-License-Identifier: MIT
//! Theme discovery, persistence, atomic activation, and multi-background management.

mod applications;
mod backgrounds;
mod collection;
mod crud;
pub mod releases;
mod revisions;
mod watch;

pub use watch::{ThemeSubscription, ThemeWatcher, WatchHandle};

pub use applications::{AppFiles, AppSupport, FileStatus};
pub use revisions::{
    ACTIVE_FILE_NAME, APPEARANCE_DIRECTORY, APPEARANCE_LOCK, AccentChange, AppearanceField, AppearanceLock,
    AppearanceProfile, ChangeSource, CursorChange, DesignKey, FontChange, HistoryEntry, HistoryMatches, HistoryPlan,
    HistoryValues, IconChange, Personalization, PersonalizationDraft, ProfilePlan, SavedAppearance, ThemeFavorite,
    WallpaperEdit,
};

pub use backgrounds::{SHELL_ASSETS_DIR, ShellAssetName, builtin_background_path, read_recipe, shell_asset_path};

use crate::{
    ActiveTheme, SCHEMA_VERSION, Theme,
    builtin::{builtin_order, builtin_themes},
    preferences::AppearanceIdentity,
    validate_filename, validate_slug, wallpaper,
};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs, io,
    io::Read,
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

    /// The single published reference to the active revision.
    pub fn active_path(&self) -> PathBuf {
        self.appearance_directory().join(ACTIVE_FILE_NAME)
    }

    pub fn appearance_directory(&self) -> PathBuf {
        self.config_dir.join(APPEARANCE_DIRECTORY)
    }

    /// Read one committed revision without modifying the person's files.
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

    /// The installed family ID for a visible variant, including aliases.
    pub fn release_id<'a>(&self, theme: &'a crate::Theme) -> Option<&'a str> {
        if !theme.builtin {
            return None;
        }
        let root = theme.root_dir.as_ref()?.strip_prefix(self.releases_dir()).ok()?;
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
        for item in releases::Installation::all(self) {
            if item
                .release
                .variants
                .values()
                .all(|entry| !by_id.contains_key(&entry.id))
            {
                for mut theme in item.release.variants.into_values() {
                    if let Some(name) = item.selection.backgrounds.get(&theme.id)
                        && let Some(index) = theme.backgrounds.iter().position(|file| file == name)
                    {
                        theme.backgrounds.rotate_left(index);
                    }
                    theme.root_dir = Some(item.root.clone());
                    theme.builtin = true;
                    by_id.insert(theme.id.clone(), theme);
                }
            }
        }
        by_id
    }

    /// Look up the system or embedded design revealed by removing a personal override.
    pub fn installed_theme(&self, id: &str) -> Option<Theme> {
        self.installed().remove(id)
    }

    /// Resolve only the requested personal or installed edition of a catalog ID.
    pub fn theme_at_origin(&self, id: &str, personal: bool) -> Option<Theme> {
        if personal {
            self.get_theme(id).filter(|theme| !theme.builtin)
        } else {
            self.installed_theme(id)
        }
    }

    /// List all available themes: embedded built-ins merged with `system_dir` and user
    /// overrides/custom themes in `<config_dir>/themes/<slug>/theme.json`.
    ///
    /// Built-in themes appear first in canonical order, followed by extra system themes
    /// and custom themes sorted alphabetically by name.
    pub fn list_themes(&self) -> Vec<Theme> {
        self.themes_with_overrides().0
    }

    /// Return the ordinary catalog and the installed designs hidden by personal entries.
    pub fn themes_with_overrides(&self) -> (Vec<Theme>, Vec<Theme>) {
        let mut by_id = self.installed();
        let mut shadowed = Vec::new();
        for theme in scan_theme_dir(&self.user_themes_dir()) {
            if let Some(installed) = by_id.insert(theme.id.clone(), theme) {
                shadowed.push(installed);
            }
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
        (themes, shadowed)
    }

    /// App preferences name the origin as well as the ID, so both editions are selectable.
    pub fn app_themes(&self) -> Vec<Theme> {
        let (mut themes, shadowed) = self.themes_with_overrides();
        themes.extend(shadowed);
        themes
    }

    /// Look up a theme by validated slug ID.
    pub fn get_theme(&self, theme_id: &str) -> Option<Theme> {
        validate_slug(theme_id).ok()?;
        self.list_themes().into_iter().find(|t| t.id == theme_id)
    }

    /// The original family eligible for native rendering of this installed artwork.
    pub fn collection_family<'a>(&self, theme: &'a Theme, file: &str) -> Option<&'a str> {
        let root = theme.root_dir.as_ref()?;
        if !theme.builtin
            || root.parent()? != self.system_dir.join(collection::DIRECTORY)
            || !theme.backgrounds.iter().any(|entry| entry == file)
        {
            return None;
        }
        root.file_name()?.to_str().filter(|id| collection::is_original(id))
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

    /// Read one committed choice or the embedded defaults for an empty account.
    pub fn display_appearance(&self) -> io::Result<SavedAppearance> {
        Ok(self.saved_appearance()?.unwrap_or_default())
    }

    /// Read the committed appearance, using the embedded fallback if it is damaged.
    pub fn load_active(&self) -> ActiveTheme {
        self.display_appearance()
            .map_or_else(|_| ActiveTheme::fallback(), |saved| saved.active(self))
    }

    /// Identify replacements of the active reference without loading the record or pixels.
    pub fn active_fingerprint(&self) -> Option<(u64, u64)> {
        let head = self.active_path().symlink_metadata().ok()?;
        let changed = head.ctime().wrapping_mul(1_000_000_000).wrapping_add(head.ctime_nsec());
        Some((head.ino(), changed as u64))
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
        if theme.name.len() > 128
            || theme.author.len() > 128
            || theme
                .credits
                .as_deref()
                .is_some_and(|c| crate::validate_label(c).is_err())
        {
            continue;
        }
        theme.root_dir = Some(path);
        out.push(theme);
    }
    out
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

pub(super) fn atomic_write(path: &Path, data: &[u8]) -> Result<(), String> {
    crowbar_fs::write_atomic(
        path,
        data,
        crowbar_fs::WriteOptions::private().with_refuse_symlink_ancestors(true),
    )
    .map_err(|e| format!("Failed to write '{}': {e}", path.display()))
}
