// SPDX-License-Identifier: MIT
//! Appearance settings action: reading and writing theme, wallpaper, Studio Mode,
//! and reduced motion atomically across `appearance.json` and `crowbar-theme`.

use crate::error::ActionError;
use crowbar_theme::{ActiveTheme, ThemeStore, builtin};
use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

/// Schema version of `$XDG_CONFIG_HOME/crowbaros/appearance.json`.
pub const APPEARANCE_SCHEMA_VERSION: u32 = 1;

const MAX_APPEARANCE_BYTES: u64 = 65_536;

/// Built-in Studio Settings appearance theme choice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Theme {
    #[default]
    Dark,
    Light,
    WarmPaper,
}

impl Theme {
    pub const ALL: [Self; 3] = [Self::Dark, Self::Light, Self::WarmPaper];

    pub const fn slug(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
            Self::WarmPaper => "warm-paper",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::Light => "Light",
            Self::WarmPaper => "Warm Paper",
        }
    }

    /// Canonical built-in `crowbar-theme` ID for this theme choice.
    pub const fn theme_id(self) -> &'static str {
        match self {
            Self::Dark => "nullkeel-dark",
            Self::Light => "nullkeel-light",
            Self::WarmPaper => "warm-paper",
        }
    }
}

impl fmt::Display for Theme {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.slug())
    }
}

impl FromStr for Theme {
    type Err = ActionError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "dark" => Ok(Self::Dark),
            "light" => Ok(Self::Light),
            "warm-paper" => Ok(Self::WarmPaper),
            other => Err(ActionError::invalid_input(format!(
                "Invalid theme '{other}'. Expected one of: dark, light, warm-paper."
            ))),
        }
    }
}

/// Built-in CrowbarOS wallpaper choice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Wallpaper {
    #[default]
    SignalFeather,
    Nightwatch,
    QuietSignal,
}

impl Wallpaper {
    pub const ALL: [Self; 3] = [Self::SignalFeather, Self::Nightwatch, Self::QuietSignal];

    pub const fn slug(self) -> &'static str {
        match self {
            Self::SignalFeather => "signal-feather",
            Self::Nightwatch => "nightwatch",
            Self::QuietSignal => "quiet-signal",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::SignalFeather => "Signal Feather",
            Self::Nightwatch => "Nightwatch",
            Self::QuietSignal => "Quiet Signal",
        }
    }

    /// Filename under `/usr/share/crowbaros-shell/` and `apps/shell/assets/`.
    pub const fn asset_name(self) -> &'static str {
        match self {
            Self::SignalFeather => "wallpaper.png",
            Self::Nightwatch => "nightwatch.png",
            Self::QuietSignal => "quiet-signal.png",
        }
    }

    /// Canonical background filename inside `crowbar-theme` bundles.
    pub const fn background_filename(self) -> &'static str {
        match self {
            Self::SignalFeather => "signal-feather.png",
            Self::Nightwatch => "nightwatch.png",
            Self::QuietSignal => "quiet-signal.png",
        }
    }
}

impl fmt::Display for Wallpaper {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.slug())
    }
}

impl FromStr for Wallpaper {
    type Err = ActionError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "signal-feather" => Ok(Self::SignalFeather),
            "nightwatch" => Ok(Self::Nightwatch),
            "quiet-signal" => Ok(Self::QuietSignal),
            other => Err(ActionError::invalid_input(format!(
                "Invalid wallpaper '{other}'. Expected one of: signal-feather, nightwatch, quiet-signal."
            ))),
        }
    }
}

/// Strict schema-1 on-disk model for `$XDG_CONFIG_HOME/crowbaros/appearance.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppearancePreferences {
    pub schema_version: u32,
    pub theme: Theme,
    #[serde(default)]
    pub wallpaper: Wallpaper,
    pub studio: bool,
    pub reduced_motion: bool,
}

impl Default for AppearancePreferences {
    fn default() -> Self {
        Self {
            schema_version: APPEARANCE_SCHEMA_VERSION,
            theme: Theme::Dark,
            wallpaper: Wallpaper::SignalFeather,
            studio: false,
            reduced_motion: true,
        }
    }
}

/// Typed answer returned by `appearance get` and `appearance set`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Appearance {
    pub theme: Theme,
    pub wallpaper: Wallpaper,
    pub studio: bool,
    pub reduced_motion: bool,
    pub custom_wallpaper: bool,
}

impl Appearance {
    pub fn from_preferences(prefs: &AppearancePreferences, custom_wallpaper: bool) -> Self {
        Self {
            theme: prefs.theme,
            wallpaper: prefs.wallpaper,
            studio: prefs.studio,
            reduced_motion: prefs.reduced_motion,
            custom_wallpaper,
        }
    }

    pub fn to_preferences(&self) -> AppearancePreferences {
        AppearancePreferences {
            schema_version: APPEARANCE_SCHEMA_VERSION,
            theme: self.theme,
            wallpaper: self.wallpaper,
            studio: self.studio,
            reduced_motion: self.reduced_motion,
        }
    }
}

/// Typed arguments for `appearance get` (none).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppearanceGetArgs {}

/// Typed arguments for `appearance set`. At least one field must be specified.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppearanceSetArgs {
    #[serde(default)]
    pub theme: Option<Theme>,
    #[serde(default)]
    pub wallpaper: Option<Wallpaper>,
    #[serde(default)]
    pub studio: Option<bool>,
    #[serde(default)]
    pub reduced_motion: Option<bool>,
}

impl AppearanceSetArgs {
    pub fn is_empty(&self) -> bool {
        self.theme.is_none() && self.wallpaper.is_none() && self.studio.is_none() && self.reduced_motion.is_none()
    }
}

/// Compositor motion adapter.
///
/// Fulcrum has no window or workspace animations, so CrowbarOS actions use
/// [`NoAnimations`] by default and persist `reduced_motion` in
/// `appearance.json`. Studio Settings may supply a desktop adapter when running
/// outside `CROWBAR_SESSION=crowbaros`, and tests may supply a fake to verify
/// rollback on failure.
pub trait Motion {
    fn reduced(&self) -> Result<bool, String>;
    fn set_reduced(&self, reduced: bool) -> Result<(), String>;
}

/// Default CrowbarOS motion adapter: Fulcrum has no animations, so the
/// preference is saved without issuing a compositor call.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoAnimations;

impl Motion for NoAnimations {
    fn reduced(&self) -> Result<bool, String> {
        Ok(true)
    }

    fn set_reduced(&self, _reduced: bool) -> Result<(), String> {
        Ok(())
    }
}

/// Filesystem roots for appearance preferences and `crowbar-theme`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppearancePaths {
    config_dir: PathBuf,
    system_themes_dir: PathBuf,
    xdg_config_dir: PathBuf,
}

impl AppearancePaths {
    /// Resolve paths for the current person's account (`$XDG_CONFIG_HOME/crowbaros`,
    /// falling back to `$HOME/.config/crowbaros`).
    pub fn for_user() -> Result<Self, ActionError> {
        let xdg_config_dir = crowbar_fs::xdg_config_dir()
            .map_err(|_| ActionError::unavailable("Cannot find your configuration directory."))?;
        Ok(Self {
            config_dir: xdg_config_dir.join("crowbaros"),
            system_themes_dir: PathBuf::from("/usr/share/crowbaros/themes"),
            xdg_config_dir,
        })
    }

    /// Construct isolated paths rooted in `config_dir` and `system_themes_dir`.
    ///
    /// Matches [`ThemeStore::new`]: when `config_dir` ends with `"crowbaros"`,
    /// generated per-app theme files (`foot/`, `gtk-3.0/`, `gtk-4.0/`) live
    /// under its parent directory; otherwise they live inside `config_dir`.
    pub fn in_dir(config_dir: PathBuf, system_themes_dir: PathBuf) -> Self {
        let xdg_config_dir = if config_dir.file_name() == Some(OsStr::new("crowbaros")) {
            config_dir
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| config_dir.clone())
        } else {
            config_dir.clone()
        };
        Self {
            config_dir,
            system_themes_dir,
            xdg_config_dir,
        }
    }

    /// Override the XDG config directory holding `foot/`, `gtk-3.0/`, `gtk-4.0/`.
    pub fn with_xdg_config_dir(mut self, xdg_config_dir: PathBuf) -> Self {
        self.xdg_config_dir = xdg_config_dir;
        self
    }

    pub fn config_dir(&self) -> &Path {
        &self.config_dir
    }

    pub fn system_themes_dir(&self) -> &Path {
        &self.system_themes_dir
    }

    pub fn xdg_config_dir(&self) -> &Path {
        &self.xdg_config_dir
    }

    pub fn appearance_path(&self) -> PathBuf {
        self.config_dir.join("appearance.json")
    }

    pub fn custom_wallpaper_path(&self) -> PathBuf {
        self.config_dir.join(crowbar_theme::wallpaper::FILE_NAME)
    }

    pub fn theme_store(&self) -> ThemeStore {
        ThemeStore::new(self.config_dir.clone(), self.system_themes_dir.clone())
            .with_xdg_config_dir(self.xdg_config_dir.clone())
    }
}

/// Result of a committed appearance change, including the synchronized
/// [`ActiveTheme`] and any non-fatal post-commit warnings.
#[derive(Clone, Debug)]
pub struct SaveResult {
    pub appearance: Appearance,
    pub active_theme: ActiveTheme,
    /// Set if preferences committed, but clearing `wallpaper.raw` failed.
    pub custom_wallpaper_warning: Option<String>,
    /// Set if preferences committed, but syncing `current-theme.json`/Foot/GTK failed.
    pub theme_sync_warning: Option<String>,
}

/// Build an in-memory [`ActiveTheme`] matching `prefs` without touching disk.
pub fn fallback_active_theme(prefs: &AppearancePreferences) -> ActiveTheme {
    let theme = match prefs.theme {
        Theme::Dark => builtin::nullkeel_dark(),
        Theme::Light => builtin::nullkeel_light(),
        Theme::WarmPaper => builtin::warm_paper(),
    };
    ActiveTheme::from_theme(
        theme,
        prefs.studio,
        Some(prefs.wallpaper.background_filename().to_string()),
    )
}

/// Load the raw schema-1 `appearance.json` preferences, returning `Ok(None)`
/// when the file does not exist yet.
pub fn load_preferences(paths: &AppearancePaths) -> Result<Option<AppearancePreferences>, ActionError> {
    let path = paths.appearance_path();
    let bytes = match crowbar_fs::read_regular_bounded(&path, MAX_APPEARANCE_BYTES) {
        Ok(bytes) => bytes,
        Err(crowbar_fs::ReadError::NotFound(_)) => return Ok(None),
        Err(crowbar_fs::ReadError::TooLarge { .. }) => {
            return Err(ActionError::corrupt_state(
                "Preferences exceed the 64 KiB limit; file left unchanged.",
            ));
        }
        Err(crowbar_fs::ReadError::Io(source)) if source.kind() == std::io::ErrorKind::PermissionDenied => {
            return Err(ActionError::permission_denied(format!(
                "Cannot read preferences: {source}"
            )));
        }
        Err(e) => return Err(ActionError::io(format!("Cannot read preferences: {e}"))),
    };
    let prefs: AppearancePreferences = serde_json::from_slice(&bytes)
        .map_err(|e| ActionError::corrupt_state(format!("Preferences are invalid; file left unchanged: {e}")))?;
    if prefs.schema_version != APPEARANCE_SCHEMA_VERSION {
        return Err(ActionError::corrupt_state(format!(
            "Preferences use schema {}. This version supports schema {}; file left unchanged.",
            prefs.schema_version, APPEARANCE_SCHEMA_VERSION
        )));
    }
    Ok(Some(prefs))
}

/// Read the person's current appearance settings (`appearance get`).
///
/// Falls back to defaults when `appearance.json` has not been saved yet, and
/// rejects malformed or unknown-schema files with [`crate::error::ErrorKind::CorruptState`].
pub fn get(paths: &AppearancePaths) -> Result<Appearance, ActionError> {
    let prefs = load_preferences(paths)?.unwrap_or_default();
    let custom_wallpaper = paths.custom_wallpaper_path().is_file();
    Ok(Appearance::from_preferences(&prefs, custom_wallpaper))
}

/// Load the active [`ActiveTheme`] from `paths`'s `ThemeStore`.
pub fn load_active_theme(paths: &AppearancePaths) -> ActiveTheme {
    paths.theme_store().load_active()
}

/// Apply a partial appearance update (`appearance set`) using CrowbarOS's
/// default [`NoAnimations`] motion adapter.
pub fn set(paths: &AppearancePaths, args: &AppearanceSetArgs) -> Result<Appearance, ActionError> {
    set_with_motion(paths, args, &NoAnimations).map(|r| r.appearance)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ThemeSyncMode {
    /// Sync to the built-in theme and wallpaper in `draft`.
    ApplyBuiltin,
    /// Studio-only update: keep an active custom theme in `current-theme.json` if installed.
    PreserveCustomTheme,
    /// Reduced-motion-only update: leave `crowbar-theme` untouched if `current-theme.json` exists.
    SkipIfPresent,
}

/// Apply a partial appearance update (`appearance set`) with an explicit
/// [`Motion`] adapter.
pub fn set_with_motion(
    paths: &AppearancePaths,
    args: &AppearanceSetArgs,
    motion: &(impl Motion + ?Sized),
) -> Result<SaveResult, ActionError> {
    if args.is_empty() {
        return Err(ActionError::invalid_input(
            "Provide at least one setting to change: theme, wallpaper, studio, or reduced_motion.",
        ));
    }
    let clear_custom_wallpaper = args.wallpaper.is_some();
    let theme_sync = if args.theme.is_some() || args.wallpaper.is_some() {
        ThemeSyncMode::ApplyBuiltin
    } else if args.studio.is_some() {
        ThemeSyncMode::PreserveCustomTheme
    } else {
        ThemeSyncMode::SkipIfPresent
    };
    commit_preferences(
        paths,
        None,
        |current| {
            let mut next = current.cloned().unwrap_or_default();
            if let Some(theme) = args.theme {
                next.theme = theme;
            }
            if let Some(wallpaper) = args.wallpaper {
                next.wallpaper = wallpaper;
            }
            if let Some(studio) = args.studio {
                next.studio = studio;
            }
            if let Some(reduced_motion) = args.reduced_motion {
                next.reduced_motion = reduced_motion;
            }
            next
        },
        clear_custom_wallpaper,
        theme_sync,
        motion,
    )
}

/// Save a complete [`AppearancePreferences`] draft with optimistic concurrency
/// checking against `expected` (used by Studio Settings' explicit Save/Undo).
pub fn save_checked(
    paths: &AppearancePaths,
    draft: &AppearancePreferences,
    expected: &Option<AppearancePreferences>,
    clear_custom_wallpaper: bool,
    motion: &(impl Motion + ?Sized),
) -> Result<SaveResult, ActionError> {
    if draft.schema_version != APPEARANCE_SCHEMA_VERSION {
        return Err(ActionError::invalid_input("Unsupported settings version."));
    }
    commit_preferences(
        paths,
        Some(expected),
        |_| draft.clone(),
        clear_custom_wallpaper,
        ThemeSyncMode::ApplyBuiltin,
        motion,
    )
}

fn write_error(config_dir: &Path, error: std::io::Error) -> ActionError {
    let folder = config_dir.display();
    if error.kind() == std::io::ErrorKind::PermissionDenied {
        ActionError::permission_denied(format!(
            "Cannot write settings in {folder}. Restore write permission for your account, then choose Save changes again."
        ))
    } else {
        ActionError::io(format!(
            "Cannot save settings in {folder}: {error}. Check available space and write access, then try Save changes again."
        ))
    }
}

/// Waits up to a second for the lock. A save that names the preferences it
/// expects waits too: they are compared once the lock is held, so a change
/// made meanwhile is still refused, and a hold that is not a save (a forked
/// child that inherited the descriptor before its exec) is not.
fn acquire_lock(lock: &fs::File) -> Result<(), ActionError> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
    loop {
        match lock.try_lock() {
            Ok(()) => return Ok(()),
            Err(fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            Err(_) => {
                return Err(ActionError::conflict(
                    "Another settings save is in progress. Try again.",
                ));
            }
        }
    }
}

/// Whether `current-theme.json` exists and is at least as recent as
/// `appearance.json` (so `ThemeStore::load_active()` is currently honoring it
/// rather than falling back to a newer `appearance.json` from an earlier
/// partial sync).
fn current_theme_is_up_to_date(current_theme_path: &Path, appearance_path: &Path) -> bool {
    let Ok(cur_mtime) = fs::metadata(current_theme_path).and_then(|m| m.modified()) else {
        return false;
    };
    match fs::metadata(appearance_path).and_then(|m| m.modified()) {
        Ok(app_mtime) => cur_mtime >= app_mtime,
        Err(_) => true,
    }
}

fn commit_preferences<F>(
    paths: &AppearancePaths,
    expected: Option<&Option<AppearancePreferences>>,
    build_next: F,
    clear_custom_wallpaper: bool,
    theme_sync: ThemeSyncMode,
    motion: &(impl Motion + ?Sized),
) -> Result<SaveResult, ActionError>
where
    F: FnOnce(Option<&AppearancePreferences>) -> AppearancePreferences,
{
    let parent = paths.config_dir();
    let appearance_path = paths.appearance_path();
    crowbar_fs::ensure_dir(parent, 0o700).map_err(|e| write_error(parent, e))?;

    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(parent.join("appearance.lock"))
        .map_err(|e| write_error(parent, e))?;
    acquire_lock(&lock)?;

    let current = load_preferences(paths)?;
    if let Some(expected) = expected
        && &current != expected
    {
        return Err(ActionError::conflict(
            "Preferences changed in another window. Use Reload saved, then make your changes again.",
        ));
    }

    // Snapshot the active theme before writing `appearance.json` so a
    // studio-only update can preserve a custom theme in `current-theme.json`,
    // and verify `current-theme.json` is already up to date with `appearance.json`
    // before skipping a theme-store sync on a reduced-motion-only update.
    let theme_store = paths.theme_store();
    let current_theme_up_to_date = current_theme_is_up_to_date(&theme_store.current_theme_path(), &appearance_path);
    let prior_custom_theme = if theme_sync == ThemeSyncMode::PreserveCustomTheme && current_theme_up_to_date {
        let existing = theme_store.load_active();
        theme_store
            .get_theme(&existing.theme_id)
            .map(|_| (existing.theme_id, existing.background))
    } else {
        None
    };

    let draft = build_next(current.as_ref());
    if draft.schema_version != APPEARANCE_SCHEMA_VERSION {
        return Err(ActionError::invalid_input("Unsupported settings version."));
    }

    let (temp, mut file) =
        crowbar_fs::create_private_temp(parent, "appearance", 0o600).map_err(|e| write_error(parent, e))?;
    let write_result = (|| -> Result<(), ActionError> {
        let bytes = serde_json::to_vec_pretty(&draft).map_err(|e| ActionError::internal(e.to_string()))?;
        file.write_all(&bytes)
            .and_then(|_| file.write_all(b"\n"))
            .and_then(|_| file.sync_all())
            .map_err(|e| write_error(parent, e))?;
        drop(file);

        let previous = motion.reduced().map_err(ActionError::unavailable)?;
        if let Err(error) = motion.set_reduced(draft.reduced_motion) {
            return match motion.set_reduced(previous) {
                Ok(()) => Err(ActionError::unavailable(error)),
                Err(rollback) => Err(ActionError::unavailable(format!(
                    "{error} Could not restore desktop motion: {rollback}"
                ))),
            };
        }
        if let Err(e) = fs::rename(&temp, &appearance_path) {
            let rollback = motion.set_reduced(previous);
            return Err(ActionError::io(match rollback {
                Ok(()) => format!("Could not save preferences; motion was restored: {e}"),
                Err(r) => format!("Could not save preferences ({e}); motion could not be restored ({r})."),
            }));
        }
        // The atomic rename is the commit point.
        let _ = crowbar_fs::sync_parent_dir(&appearance_path);
        Ok(())
    })();
    let _ = fs::remove_file(temp);
    write_result?;

    let mut custom_wallpaper_warning = None;
    if clear_custom_wallpaper {
        let wallpaper_path = paths.custom_wallpaper_path();
        match fs::remove_file(&wallpaper_path) {
            Ok(()) => {
                let _ = crowbar_fs::sync_parent_dir(&appearance_path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                custom_wallpaper_warning = Some(format!(
                    "Appearance saved, but the custom wallpaper could not be cleared: {error}."
                ));
            }
        }
    }

    let (active_theme, theme_sync_warning) = if theme_sync == ThemeSyncMode::SkipIfPresent && current_theme_up_to_date {
        match preserve_current_theme_mtime(&theme_store.current_theme_path(), &appearance_path) {
            Ok(()) => (theme_store.load_active(), None),
            Err(error) => (
                theme_store.load_active(),
                Some(format!(
                    "Appearance saved, but theme timestamp could not be updated: {error}"
                )),
            ),
        }
    } else {
        match sync_theme_store(&theme_store, &draft, prior_custom_theme) {
            Ok(active) => (active, None),
            Err(error) => (
                theme_store.load_active(),
                Some(format!(
                    "Appearance saved, but theme files could not be synced: {error}"
                )),
            ),
        }
    };
    let custom_wallpaper = paths.custom_wallpaper_path().is_file();

    Ok(SaveResult {
        appearance: Appearance::from_preferences(&draft, custom_wallpaper),
        active_theme,
        custom_wallpaper_warning,
        theme_sync_warning,
    })
}

/// Ensures `current-theme.json`'s modification time is at least as recent as
/// `appearance.json` so `ThemeStore::load_active()` does not treat a
/// reduced-motion-only edit as a newer legacy theme change, without rewriting
/// Foot/GTK files or requiring the active custom theme's source folder to exist.
///
/// Opening `current-theme.json` for writing and updating its timestamp does
/// emit a harmless metadata event to watchers (without bumping `generation`).
fn preserve_current_theme_mtime(current_theme_path: &Path, appearance_path: &Path) -> Result<(), std::io::Error> {
    let target = fs::metadata(appearance_path)
        .and_then(|m| m.modified())
        .unwrap_or_else(|_| std::time::SystemTime::now())
        .max(std::time::SystemTime::now());
    let file = OpenOptions::new().write(true).open(current_theme_path)?;
    file.set_modified(target)
}

fn sync_theme_store(
    theme_store: &ThemeStore,
    draft: &AppearancePreferences,
    prior_custom_theme: Option<(String, Option<String>)>,
) -> Result<ActiveTheme, String> {
    if let Some((theme_id, background)) = prior_custom_theme {
        return theme_store.apply_theme(&theme_id, background.as_deref(), Some(draft.studio));
    }
    theme_store.apply_theme(
        draft.theme.theme_id(),
        Some(draft.wallpaper.background_filename()),
        Some(draft.studio),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorKind;
    use std::cell::Cell;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    struct Fixture {
        root: PathBuf,
        paths: AppearancePaths,
    }

    impl Fixture {
        fn new(label: &str) -> Self {
            let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
            let id = SEQ.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!(
                "cb-actions-appearance-{label}-{}-{stamp}-{id}",
                std::process::id()
            ));
            let config_dir = root.join("xdg/crowbaros");
            let system_dir = root.join("system-themes");
            fs::create_dir_all(&system_dir).unwrap();
            let paths = AppearancePaths::in_dir(config_dir, system_dir);
            Self { root, paths }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    struct FakeMotion {
        reduced: Cell<bool>,
        fail: bool,
    }

    impl Motion for FakeMotion {
        fn reduced(&self) -> Result<bool, String> {
            Ok(self.reduced.get())
        }
        fn set_reduced(&self, reduced: bool) -> Result<(), String> {
            if self.fail {
                Err("compositor unavailable".into())
            } else {
                self.reduced.set(reduced);
                Ok(())
            }
        }
    }

    #[test]
    fn get_returns_defaults_when_uninitialized_without_creating_files() {
        let fx = Fixture::new("defaults");
        let got = get(&fx.paths).unwrap();
        assert_eq!(
            got,
            Appearance {
                theme: Theme::Dark,
                wallpaper: Wallpaper::SignalFeather,
                studio: false,
                reduced_motion: true,
                custom_wallpaper: false,
            }
        );
        assert!(!fx.paths.appearance_path().exists());
        assert!(!fx.paths.theme_store().current_theme_path().exists());
    }

    #[test]
    fn set_writes_appearance_current_theme_foot_and_gtk_and_roundtrips() {
        let fx = Fixture::new("set-roundtrip");
        let updated = set(
            &fx.paths,
            &AppearanceSetArgs {
                theme: Some(Theme::Light),
                wallpaper: Some(Wallpaper::Nightwatch),
                studio: Some(false),
                reduced_motion: Some(false),
            },
        )
        .unwrap();
        assert_eq!(
            updated,
            Appearance {
                theme: Theme::Light,
                wallpaper: Wallpaper::Nightwatch,
                studio: false,
                reduced_motion: false,
                custom_wallpaper: false,
            }
        );
        assert_eq!(get(&fx.paths).unwrap(), updated);

        // Strict schema-1 appearance.json preserved.
        let prefs = load_preferences(&fx.paths).unwrap().unwrap();
        assert_eq!(prefs.schema_version, 1);
        assert_eq!(prefs.theme, Theme::Light);
        assert_eq!(prefs.wallpaper, Wallpaper::Nightwatch);
        assert!(!prefs.studio);
        assert!(!prefs.reduced_motion);

        // ThemeStore outputs written alongside appearance.json.
        let ts = fx.paths.theme_store();
        let active = ts.load_active();
        assert_eq!(active.theme_id, "nullkeel-light");
        assert_eq!(active.background.as_deref(), Some("nightwatch.png"));
        assert!(!active.studio);
        assert!(ts.current_theme_path().is_file());
        assert!(ts.xdg_config_dir().join("foot/theme.ini").is_file());
        assert!(ts.xdg_config_dir().join("gtk-3.0/colors.css").is_file());
        assert!(ts.xdg_config_dir().join("gtk-4.0/colors.css").is_file());

        // Partial update preserves untouched fields.
        let partial = set(
            &fx.paths,
            &AppearanceSetArgs {
                studio: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(partial.theme, Theme::Light);
        assert_eq!(partial.wallpaper, Wallpaper::Nightwatch);
        assert!(partial.studio);
        assert!(!partial.reduced_motion);
    }

    #[test]
    fn empty_set_changes_nothing_and_returns_invalid_input() {
        let fx = Fixture::new("empty-set");
        let err = set(&fx.paths, &AppearanceSetArgs::default()).unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput);
        assert!(!fx.paths.appearance_path().exists());
        assert!(!fx.paths.theme_store().current_theme_path().exists());
    }

    #[test]
    fn bad_existing_state_is_refused_without_modifying_files() {
        let fx = Fixture::new("corrupt");
        fs::create_dir_all(fx.paths.config_dir()).unwrap();
        fs::write(fx.paths.appearance_path(), b"not valid json").unwrap();

        let err = get(&fx.paths).unwrap_err();
        assert_eq!(err.kind, ErrorKind::CorruptState);

        let err = set(
            &fx.paths,
            &AppearanceSetArgs {
                theme: Some(Theme::Light),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::CorruptState);
        assert_eq!(fs::read(fx.paths.appearance_path()).unwrap(), b"not valid json");
        assert!(!fx.paths.theme_store().current_theme_path().exists());
    }

    #[test]
    fn unknown_schema_version_is_refused_without_modifying_files() {
        let fx = Fixture::new("schema99");
        fs::create_dir_all(fx.paths.config_dir()).unwrap();
        let bad = r#"{"schema_version":99,"theme":"light","wallpaper":"signal-feather","studio":false,"reduced_motion":true}"#;
        fs::write(fx.paths.appearance_path(), bad).unwrap();

        let err = get(&fx.paths).unwrap_err();
        assert_eq!(err.kind, ErrorKind::CorruptState);
        assert!(err.message.contains("schema 99"));

        let err = set(
            &fx.paths,
            &AppearanceSetArgs {
                studio: Some(true),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::CorruptState);
        assert_eq!(fs::read_to_string(fx.paths.appearance_path()).unwrap(), bad);
    }

    #[test]
    fn wallpaper_update_clears_custom_wallpaper_while_other_updates_preserve_it() {
        let fx = Fixture::new("custom-wallpaper");
        fs::create_dir_all(fx.paths.config_dir()).unwrap();
        let custom = fx.paths.custom_wallpaper_path();
        fs::write(&custom, b"custom pixels").unwrap();

        assert!(get(&fx.paths).unwrap().custom_wallpaper);

        // Changing theme alone keeps the custom wallpaper.
        let after_theme = set(
            &fx.paths,
            &AppearanceSetArgs {
                theme: Some(Theme::WarmPaper),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(after_theme.custom_wallpaper);
        assert_eq!(fs::read(&custom).unwrap(), b"custom pixels");

        // Explicitly setting a built-in wallpaper clears the custom override.
        let after_wp = set(
            &fx.paths,
            &AppearanceSetArgs {
                wallpaper: Some(Wallpaper::SignalFeather),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(!after_wp.custom_wallpaper);
        assert!(!custom.exists());
    }

    #[test]
    fn reduced_motion_only_update_preserves_custom_theme_in_theme_store() {
        let fx = Fixture::new("preserve-custom-theme");
        let ts = fx.paths.theme_store();
        ts.apply_theme("tokyo-night", None, Some(false)).unwrap();

        let updated = set(
            &fx.paths,
            &AppearanceSetArgs {
                reduced_motion: Some(false),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(!updated.reduced_motion);
        assert_eq!(ts.load_active().theme_id, "tokyo-night");
    }

    #[test]
    fn failed_motion_leaves_disk_unchanged_and_optimistic_conflict_is_reported() {
        let fx = Fixture::new("motion-and-conflict");
        let failing = FakeMotion {
            reduced: Cell::new(true),
            fail: true,
        };
        let err = save_checked(&fx.paths, &AppearancePreferences::default(), &None, false, &failing).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Unavailable);
        assert!(!fx.paths.appearance_path().exists());

        let ok_motion = FakeMotion {
            reduced: Cell::new(false),
            fail: false,
        };
        let first = AppearancePreferences::default();
        save_checked(&fx.paths, &first, &None, false, &ok_motion).unwrap();
        assert!(ok_motion.reduced.get());

        // Stale expected state fails with Conflict without modifying disk.
        let second = AppearancePreferences {
            theme: Theme::Light,
            ..first.clone()
        };
        let err = save_checked(&fx.paths, &second, &None, false, &ok_motion).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Conflict);
        assert_eq!(load_preferences(&fx.paths).unwrap(), Some(first));
    }

    #[test]
    fn failed_rename_restores_previous_motion() {
        let fx = Fixture::new("rename-rollback");
        struct Sabotage {
            path: PathBuf,
            reduced: Cell<bool>,
            calls: Cell<u32>,
        }
        impl Motion for Sabotage {
            fn reduced(&self) -> Result<bool, String> {
                Ok(self.reduced.get())
            }
            fn set_reduced(&self, v: bool) -> Result<(), String> {
                self.reduced.set(v);
                self.calls.set(self.calls.get() + 1);
                if self.calls.get() == 1 {
                    fs::create_dir(&self.path).unwrap();
                }
                Ok(())
            }
        }
        let motion = Sabotage {
            path: fx.paths.appearance_path(),
            reduced: Cell::new(false),
            calls: Cell::new(0),
        };
        let err = save_checked(&fx.paths, &AppearancePreferences::default(), &None, false, &motion).unwrap_err();
        assert!(err.message.contains("motion was restored"));
        assert!(!motion.reduced.get());
        assert_eq!(motion.calls.get(), 2);
    }

    #[test]
    fn a_save_with_expected_preferences_waits_out_a_brief_hold_on_the_lock() {
        let fx = Fixture::new("brief-lock");
        let first = AppearancePreferences {
            theme: Theme::Light,
            ..AppearancePreferences::default()
        };
        save_checked(&fx.paths, &first, &None, false, &NoAnimations).unwrap();

        // Another holder of the lock, such as a forked child that inherited its
        // descriptor before exec, lets go a moment later.
        let held = OpenOptions::new()
            .read(true)
            .write(true)
            .open(fx.paths.config_dir().join("appearance.lock"))
            .unwrap();
        held.lock().unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(100));
            drop(held);
        });

        let second = AppearancePreferences {
            theme: Theme::WarmPaper,
            ..first.clone()
        };
        let saved = save_checked(&fx.paths, &second, &Some(first), false, &NoAnimations).unwrap();
        release.join().unwrap();
        assert_eq!(saved.appearance.theme, Theme::WarmPaper);
    }

    #[test]
    fn theme_sync_failure_after_commit_returns_ok_with_warning_and_allows_subsequent_save() {
        let fx = Fixture::new("theme-sync-warning");
        // Block `gtk-4.0/colors.css` with a directory so `sync_theme_store` fails after
        // `appearance.json` has already committed.
        let blocking_dir = fx.paths.xdg_config_dir().join("gtk-4.0/colors.css");
        fs::create_dir_all(&blocking_dir).unwrap();

        let first = AppearancePreferences {
            theme: Theme::Light,
            ..AppearancePreferences::default()
        };
        let saved = save_checked(&fx.paths, &first, &None, false, &NoAnimations).unwrap();
        assert_eq!(saved.appearance.theme, Theme::Light);
        assert!(saved.theme_sync_warning.is_some());
        assert_eq!(load_preferences(&fx.paths).unwrap(), Some(first.clone()));

        // A follow-up save using the committed `first` as `expected` must not hit Conflict.
        let second = AppearancePreferences {
            theme: Theme::WarmPaper,
            ..first.clone()
        };
        let saved2 = save_checked(&fx.paths, &second, &Some(first), false, &NoAnimations).unwrap();
        assert_eq!(saved2.appearance.theme, Theme::WarmPaper);
        assert!(saved2.theme_sync_warning.is_some());
        assert_eq!(load_preferences(&fx.paths).unwrap(), Some(second));
    }

    #[test]
    fn reduced_motion_only_skips_theme_store_even_if_custom_theme_dir_was_removed() {
        let fx = Fixture::new("reduced-motion-skip-theme-store");
        let ts = fx.paths.theme_store();
        let custom_dir = ts.user_themes_dir().join("my-custom");
        fs::create_dir_all(&custom_dir).unwrap();
        let custom_theme = crowbar_theme::Theme {
            id: "my-custom".to_string(),
            name: "My Custom".to_string(),
            ..crowbar_theme::builtin::nullkeel_dark()
        };
        fs::write(
            custom_dir.join("theme.json"),
            serde_json::to_vec_pretty(&custom_theme).unwrap(),
        )
        .unwrap();
        let applied = ts.apply_theme("my-custom", None, Some(false)).unwrap();
        let gen_before = applied.generation;

        // Remove the custom theme bundle on disk after it was applied.
        fs::remove_dir_all(&custom_dir).unwrap();
        assert!(ts.get_theme("my-custom").is_none());

        let result = set_with_motion(
            &fx.paths,
            &AppearanceSetArgs {
                reduced_motion: Some(false),
                ..Default::default()
            },
            &NoAnimations,
        )
        .unwrap();
        assert!(!result.appearance.reduced_motion);
        assert!(result.theme_sync_warning.is_none());
        // `current-theme.json` was not rewritten, so the custom theme and generation survive.
        let active = ts.load_active();
        assert_eq!(active.theme_id, "my-custom");
        assert_eq!(active.generation, gen_before);
    }

    #[test]
    fn studio_only_update_preserves_custom_theme_in_theme_store() {
        let fx = Fixture::new("studio-only-custom-theme");
        let ts = fx.paths.theme_store();
        ts.apply_theme("tokyo-night", None, Some(false)).unwrap();

        let result = set_with_motion(
            &fx.paths,
            &AppearanceSetArgs {
                studio: Some(true),
                ..Default::default()
            },
            &NoAnimations,
        )
        .unwrap();
        assert!(result.appearance.studio);
        assert!(result.theme_sync_warning.is_none());
        let active = ts.load_active();
        assert_eq!(active.theme_id, "tokyo-night");
        assert!(active.studio);
    }

    #[test]
    fn reduced_motion_only_after_failed_theme_sync_does_not_resurrect_stale_theme() {
        let fx = Fixture::new("stale-theme-after-failed-sync");
        // Seed Dark cleanly so `current-theme.json` holds `nullkeel-dark`.
        set(
            &fx.paths,
            &AppearanceSetArgs {
                theme: Some(Theme::Dark),
                ..Default::default()
            },
        )
        .unwrap();
        let ts = fx.paths.theme_store();
        assert_eq!(ts.load_active().theme_id, "nullkeel-dark");

        // Simulate a save of Light where `appearance.json` committed but
        // `current-theme.json` was left behind (stale Dark, older mtime).
        let stale_cur = fs::read(ts.current_theme_path()).unwrap();
        let blocking_dir = fx.paths.xdg_config_dir().join("gtk-4.0/colors.css");
        fs::remove_file(&blocking_dir).unwrap();
        fs::create_dir_all(&blocking_dir).unwrap();

        let light_res = set_with_motion(
            &fx.paths,
            &AppearanceSetArgs {
                theme: Some(Theme::Light),
                ..Default::default()
            },
            &NoAnimations,
        )
        .unwrap();
        assert!(light_res.theme_sync_warning.is_some());

        // Put stale Dark `current-theme.json` back with an older mtime than
        // `appearance.json`, representing a sync failure before `current-theme.json`
        // was renamed (e.g. ENOSPC).
        fs::write(ts.current_theme_path(), &stale_cur).unwrap();
        let older = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        OpenOptions::new()
            .write(true)
            .open(ts.current_theme_path())
            .unwrap()
            .set_modified(older)
            .unwrap();
        assert_eq!(ts.load_active().theme_id, "nullkeel-light");

        // Running a reduced_motion-only update while `current-theme.json` is stale
        // must NOT blindly touch `current-theme.json`'s mtime and resurrect `nullkeel-dark`.
        let rm_res = set_with_motion(
            &fx.paths,
            &AppearanceSetArgs {
                reduced_motion: Some(false),
                ..Default::default()
            },
            &NoAnimations,
        )
        .unwrap();
        assert!(!rm_res.appearance.reduced_motion);
        assert_eq!(rm_res.appearance.theme, Theme::Light);
        assert_eq!(rm_res.active_theme.theme_id, "nullkeel-light");
        assert_eq!(ts.load_active().theme_id, "nullkeel-light");

        // Once the block is removed, a reduced_motion-only update succeeds cleanly without warning.
        fs::remove_dir_all(&blocking_dir).unwrap();
        let healed = set_with_motion(
            &fx.paths,
            &AppearanceSetArgs {
                reduced_motion: Some(true),
                ..Default::default()
            },
            &NoAnimations,
        )
        .unwrap();
        assert!(healed.theme_sync_warning.is_none());
        assert_eq!(healed.active_theme.theme_id, "nullkeel-light");
    }
}
