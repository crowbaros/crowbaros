// SPDX-License-Identifier: MIT

use crate::error::ActionError;
use crate::settings_store;
use crowbar_theme::{ActiveTheme, ThemeStore};
use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

/// Schema version of `$XDG_CONFIG_HOME/crowbaros/appearance.json`.
pub const APPEARANCE_SCHEMA_VERSION: u32 = 1;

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
        let config_dir = settings_store::user_crowbar_config_dir()?;
        let xdg_config_dir = config_dir
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| config_dir.clone());
        Ok(Self {
            config_dir,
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
        self.config_dir.join(crowbar_theme::store::APPEARANCE_FILE_NAME)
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
