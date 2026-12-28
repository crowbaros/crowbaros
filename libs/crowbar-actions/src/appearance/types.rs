// SPDX-License-Identifier: MIT

use super::thumbnails::Thumbnails;
use crate::curl::Curl;
use crate::error::ActionError;
use crate::settings_store::{self, deserialize_some};
pub use crowbar_theme::preferences::{AppearancePreferences, PreferenceEdits, Wallpaper};
pub use crowbar_theme::typography::TextSize;
use crowbar_theme::{
    Appearance as Tone, ThemeStore,
    color::Rgb,
    cursor::{Cursor, CursorEdits},
    icons::{IconEdits, IconStyle},
    lock_screen::{CardReveal, CardTimeout, ClockDim, LockScreenLayout, LockWallpaper},
    store::{AppSupport, Application, SavedAppearance, ThemeOrigin},
    style::{StyleEdits, StyleSettings},
    typography::{FontEdits, Typography},
    wallpaper::{Adjustments, Dim, Fit, Info, Origin, Plain, Setup, SetupEdits},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};

/// A person's picture, normalized and held in memory until it is saved.
#[derive(Clone)]
pub struct PersonalPicture(pub(super) Arc<Vec<u8>>);

impl std::fmt::Debug for PersonalPicture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PersonalPicture").finish_non_exhaustive()
    }
}

impl PartialEq for PersonalPicture {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for PersonalPicture {}

/// Origin of the wallpaper in a saved appearance, including the built-in fallback.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WallpaperKind {
    BuiltIn,
    /// The theme's colors without a picture.
    Plain,
    Bundled,
    Personal,
    Ambiguous,
}

impl WallpaperKind {
    fn of(setup: &Setup, pixels: Option<&Info>) -> Self {
        match pixels.map(|info| info.origin) {
            None if setup.plain.is_some() => Self::Plain,
            None => Self::BuiltIn,
            Some(Origin::Bundled) => Self::Bundled,
            Some(Origin::Personal) => Self::Personal,
            Some(Origin::Ambiguous) => Self::Ambiguous,
        }
    }
}

fn choice(setup: &Setup) -> Option<String> {
    let plain = |kind| match kind {
        Plain::Solid => "@solid".to_owned(),
        Plain::Gradient => "@gradient".to_owned(),
    };
    let source = || setup.source.as_ref().map(ToString::to_string);
    setup.plain.map(|shown| plain(shown.kind)).or_else(source)
}

/// How the lock screen is laid out and the wallpaper on show there. While it follows the desktop,
/// that is the desktop's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockScreenAppearance {
    pub layout: LockScreenLayout,
    pub card_timeout: CardTimeout,
    pub card_reveal: CardReveal,
    pub clock_dim: ClockDim,
    #[serde(default)]
    pub hide_clock: bool,
    pub follows_desktop: bool,
    pub wallpaper: Wallpaper,
    pub wallpaper_origin: WallpaperKind,
    pub wallpaper_revision: Option<String>,
    /// What `wallpaper set` takes to show this wallpaper again. None for pixels without a file.
    pub wallpaper_choice: Option<String>,
    pub wallpaper_adjustments: Adjustments,
}

impl LockScreenAppearance {
    fn own(preferences: &AppearancePreferences, own: &LockWallpaper, pixels: Option<&Info>) -> Self {
        Self {
            layout: preferences.lock_layout,
            card_timeout: preferences.lock_card_timeout,
            card_reveal: preferences.lock_card_reveal,
            clock_dim: preferences.lock_clock_dim,
            hide_clock: preferences.lock_hide_clock,
            follows_desktop: false,
            wallpaper: own.builtin,
            wallpaper_origin: WallpaperKind::of(&own.setup, pixels),
            wallpaper_revision: pixels.map(|info| info.revision.clone()),
            wallpaper_choice: choice(&own.setup),
            wallpaper_adjustments: own.setup.adjustments,
        }
    }
}

/// The saved desktop: the applied theme, its wallpaper, the preferences for every theme and the lock
/// screen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Appearance {
    pub revision: u64,
    pub theme_id: String,
    pub theme_name: String,
    pub appearance: Tone,
    /// The library holds a newer edition of the applied theme.
    pub theme_changed: bool,
    pub accent: Rgb,
    pub contrast_adjusted: bool,
    pub background: Option<String>,
    pub background_revision: Option<String>,
    pub selected_background: Option<String>,
    pub wallpaper: Wallpaper,
    pub wallpaper_origin: WallpaperKind,
    pub wallpaper_revision: Option<String>,
    pub wallpaper_pinned: bool,
    pub custom_wallpaper: bool,
    /// What `wallpaper set` takes to show this wallpaper again, unless its picture or theme was
    /// removed since. None for pixels without a file.
    pub wallpaper_choice: Option<String>,
    pub wallpaper_adjustments: Adjustments,
    pub lock_screen: LockScreenAppearance,
    pub visuals: StyleSettings,
    pub typography: Typography,
    pub text_size: TextSize,
    pub icons: IconStyle,
    pub cursor: Cursor,
    pub reduced_motion: bool,
    pub apps: BTreeMap<Application, AppSupport>,
    pub can_undo: bool,
    pub changed_by_agent: bool,
    pub automation_paused: bool,
}

impl Appearance {
    pub fn from_saved(saved: &SavedAppearance, store: &ThemeStore) -> Self {
        let preferences = *saved.preferences();
        let identity = saved.identity(store);
        let display = saved.display_colors();
        let selected_background = identity.selected_background().map(str::to_owned);
        let pixels = saved.wallpaper_info();
        let wallpaper_origin = WallpaperKind::of(saved.wallpaper(), pixels);
        let wallpaper_revision = pixels.map(|info| info.revision.clone());
        let wallpaper_choice = choice(saved.wallpaper()).or_else(|| {
            let name = selected_background.as_ref()?;
            Some(format!("{}/{name}", saved.theme_id()))
        });
        let lock_screen = match saved.lock_wallpaper() {
            Some(own) => LockScreenAppearance::own(&preferences, &own, saved.lock_wallpaper_info()),
            None => LockScreenAppearance {
                layout: preferences.lock_layout,
                card_timeout: preferences.lock_card_timeout,
                card_reveal: preferences.lock_card_reveal,
                clock_dim: preferences.lock_clock_dim,
                hide_clock: preferences.lock_hide_clock,
                follows_desktop: true,
                wallpaper: saved.builtin_wallpaper(),
                wallpaper_origin,
                wallpaper_revision: wallpaper_revision.clone(),
                wallpaper_choice: wallpaper_choice.clone(),
                wallpaper_adjustments: saved.wallpaper().adjustments,
            },
        };
        Self {
            revision: saved.revision(),
            theme_id: identity.theme_id,
            theme_name: saved.theme_name().to_owned(),
            appearance: saved.appearance(),
            theme_changed: store
                .get_theme(saved.theme_id())
                .is_some_and(|theme| !saved.shows_edition(&theme)),
            accent: Rgb::from_color(display.colors.accent),
            contrast_adjusted: display.contrast == crowbar_theme::accessibility::ContrastMode::Adjusted,
            background: identity.background,
            background_revision: identity.background_revision,
            selected_background,
            wallpaper: saved.builtin_wallpaper(),
            wallpaper_origin,
            wallpaper_revision,
            wallpaper_pinned: saved.wallpaper_pinned(),
            custom_wallpaper: pixels.is_some(),
            wallpaper_choice,
            wallpaper_adjustments: saved.wallpaper().adjustments,
            lock_screen,
            visuals: preferences.visuals,
            typography: preferences.typography,
            text_size: preferences.text_size,
            icons: preferences.icons,
            cursor: preferences.cursor,
            reduced_motion: preferences.reduced_motion,
            apps: Application::ALL
                .map(|app| (app, AppSupport::inspect(store, saved, app)))
                .into(),
            can_undo: saved.can_undo(),
            changed_by_agent: saved.from_agent(),
            automation_paused: saved.automation_paused(),
        }
    }
}

/// Typed arguments for `appearance get` (none).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppearanceGetArgs {}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppearanceResetArgs {}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppearanceUndoArgs {
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub expected_revision: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeListArgs {
    #[serde(default)]
    pub offset: usize,
    /// List the deleted shipped and installed themes too.
    #[serde(default)]
    pub hidden: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemePreviewArgs {
    pub id: String,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub background: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeCancelArgs {
    pub trial_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeApplyArgs {
    pub id: String,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub background: Option<String>,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub trial_id: Option<String>,
}

/// Whose wallpaper an action changes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WallpaperTarget {
    #[default]
    Desktop,
    Lock,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WallpaperSetArgs {
    pub background: String,
    #[serde(default)]
    pub target: WallpaperTarget,
}

/// Typed arguments for `wallpaper adjust`. At least one choice must be specified.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WallpaperAdjustArgs {
    #[serde(default)]
    pub target: WallpaperTarget,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub fit: Option<Fit>,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub dim: Option<Dim>,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub tint: Option<bool>,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub keep: Option<bool>,
}

impl From<WallpaperAdjustArgs> for SetupEdits {
    fn from(args: WallpaperAdjustArgs) -> Self {
        let WallpaperAdjustArgs {
            fit, dim, tint, keep, ..
        } = args;
        Self { fit, dim, tint, keep }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WallpaperNextArgs {}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WallpaperPinArgs {
    pub path: PathBuf,
    #[serde(default)]
    pub target: WallpaperTarget,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WallpaperFollowArgs {
    #[serde(default)]
    pub target: WallpaperTarget,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeEntry {
    pub id: String,
    pub name: String,
    pub appearance: Tone,
    pub origin: ThemeOrigin,
    pub modified: bool,
    pub hidden: bool,
    pub favorite: Option<bool>,
    pub recent_rank: Option<usize>,
    pub backgrounds: Vec<String>,
    pub version: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeList {
    pub active: Appearance,
    pub themes: Vec<ThemeEntry>,
    pub next_offset: Option<usize>,
}

fn settings_edits<'de, D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned>(
    deserializer: D,
) -> Result<T, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    if value.as_object().is_none_or(serde_json::Map::is_empty) {
        return Err(serde::de::Error::custom("Supply at least one setting to change."));
    }
    serde_json::from_value(value).map_err(serde::de::Error::custom)
}

/// How `appearance set` shows the lock screen's own wallpaper. What it leaves out stays.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockAdjustments {
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub fit: Option<Fit>,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub dim: Option<Dim>,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub tint: Option<bool>,
}

impl LockAdjustments {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

impl From<LockAdjustments> for SetupEdits {
    fn from(LockAdjustments { fit, dim, tint }: LockAdjustments) -> Self {
        Self {
            fit,
            dim,
            tint,
            keep: None,
        }
    }
}

/// Typed arguments for `appearance set`. At least one field must be specified.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppearanceSetArgs {
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub theme: Option<String>,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub wallpaper: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "StyleEdits::is_empty",
        deserialize_with = "settings_edits"
    )]
    pub visuals: StyleEdits,
    #[serde(
        default,
        skip_serializing_if = "FontEdits::is_empty",
        deserialize_with = "settings_edits"
    )]
    pub typography: FontEdits,
    #[serde(
        default,
        skip_serializing_if = "IconEdits::is_empty",
        deserialize_with = "settings_edits"
    )]
    pub icons: IconEdits,
    #[serde(
        default,
        skip_serializing_if = "CursorEdits::is_empty",
        deserialize_with = "settings_edits"
    )]
    pub cursor: CursorEdits,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub text_size: Option<TextSize>,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub reduced_motion: Option<bool>,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub lock_layout: Option<LockScreenLayout>,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub lock_card_timeout: Option<CardTimeout>,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub lock_card_reveal: Option<CardReveal>,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub lock_clock_dim: Option<ClockDim>,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub lock_hide_clock: Option<bool>,
    /// What `wallpaper set` takes, or `@desktop` to follow the desktop.
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub lock_wallpaper: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "LockAdjustments::is_empty",
        deserialize_with = "settings_edits"
    )]
    pub lock_adjustments: LockAdjustments,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub expected_revision: Option<u64>,
}

/// The folder of the person's own wallpapers in their home. Made pictures are in `Generated` inside it.
pub const OWN_WALLPAPERS: &str = "Pictures/Wallpapers";

/// Filesystem roots for appearance preferences and `crowbar-theme`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppearancePaths {
    store: ThemeStore,
    pub(super) cache_dir: Option<PathBuf>,
    pub(super) pictures_dir: PathBuf,
    pub(super) trash: PathBuf,
    pub(super) curl: Curl,
    pub(super) session_bus: Option<String>,
    pub(super) launcher_socket: Option<PathBuf>,
    pub(super) agent_socket: Option<PathBuf>,
}

impl AppearancePaths {
    /// Resolve paths for the current person's account (`$XDG_CONFIG_HOME/crowbaros`,
    /// falling back to `$HOME/.config/crowbaros`).
    pub fn for_user() -> Result<Self, ActionError> {
        let config_dir = settings_store::user_crowbar_config_dir()?;
        let mut paths = Self::in_dir(config_dir, PathBuf::from(crowbar_theme::store::SYSTEM_THEMES_DIR));
        paths.cache_dir = crowbar_fs::crowbar_cache_dir().ok();
        if let Some(home) = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|home| home.is_absolute())
        {
            paths.pictures_dir = home.join(OWN_WALLPAPERS);
        }
        if let Ok(trash) = crowbar_fs::trash::trash_root() {
            paths.trash = trash;
        }
        paths.launcher_socket = crowbar_protocol::launcher::trial_socket(|| paths.store.uses_account_config());
        paths.agent_socket = match std::env::var_os(crowbar_protocol::lever::LEVER_SOCKET_ENV) {
            Some(value) => (!value.is_empty()).then(|| PathBuf::from(value)),
            None => paths
                .store
                .uses_account_config()
                .then(crowbar_protocol::lever::default_person_socket_path),
        };
        Ok(paths)
    }

    /// Construct isolated paths rooted in `config_dir` and `system_themes_dir`,
    /// with the generated per-app theme files (`foot/`, `gtk-3.0/`, `gtk-4.0/`)
    /// where [`ThemeStore::new`] puts them.
    pub fn in_dir(config_dir: PathBuf, system_themes_dir: PathBuf) -> Self {
        Self::from(&ThemeStore::new(config_dir, system_themes_dir))
    }

    /// Override the XDG config directory holding `foot/`, `gtk-3.0/`, `gtk-4.0/`.
    pub fn with_xdg_config_dir(mut self, xdg_config_dir: PathBuf) -> Self {
        self.store = self.store.with_xdg_config_dir(xdg_config_dir);
        self
    }

    /// Keep small pictures between runs in this private folder. Only [`Self::for_user`] has one of its own.
    pub fn with_cache_dir(mut self, cache_dir: PathBuf) -> Self {
        self.cache_dir = Some(cache_dir);
        self
    }

    /// Small pictures of wallpapers, kept in this account's cache.
    pub fn thumbnails(&self) -> Thumbnails {
        Thumbnails::new(self.cache_dir.as_ref().map(|dir| dir.join("thumbnails")))
    }

    /// What the marketplace sent before, and the notes on wallpapers that were left on GitHub.
    pub(super) fn marketplace_cache(&self) -> Option<PathBuf> {
        Some(self.cache_dir.as_ref()?.join("omarchy-marketplace"))
    }

    /// Read the network through a stand-in for `curl`.
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_curl(mut self, program: String) -> Self {
        self.curl = Curl::standing_in(program);
        self
    }

    /// Use the person's session bus when the caller runs outside the app environment.
    pub fn with_session_bus(mut self, address: String) -> Self {
        self.session_bus = Some(address);
        self
    }

    /// Connect to the person-side socket serving this account's configuration.
    pub fn with_launcher_socket(mut self, path: PathBuf) -> Self {
        self.launcher_socket = Some(path);
        self
    }

    /// Where the person's own wallpapers are kept. Only [`Self::for_user`] uses their Pictures folder.
    pub fn pictures_dir(&self) -> &Path {
        &self.pictures_dir
    }

    pub fn config_dir(&self) -> &Path {
        self.store.config_dir()
    }

    /// The folder to repair when this account may not use its own settings.
    pub fn refused_folder(&self) -> PathBuf {
        let record = self.store.appearance_directory();
        let locked = std::fs::metadata(&record).is_ok_and(|folder| folder.permissions().readonly());
        if locked { record } else { self.config_dir().to_owned() }
    }

    pub fn system_themes_dir(&self) -> &Path {
        self.store.system_dir()
    }

    pub fn xdg_config_dir(&self) -> &Path {
        self.store.xdg_config_dir()
    }

    pub fn theme_store(&self) -> ThemeStore {
        self.store.clone()
    }
}

/// The paths of a theme store, so that the appearance actions work on the
/// directories that store was given.
impl From<&ThemeStore> for AppearancePaths {
    fn from(store: &ThemeStore) -> Self {
        Self {
            store: store.clone(),
            cache_dir: None,
            pictures_dir: store.config_dir().join("Wallpapers"),
            trash: store.config_dir().join("Trash"),
            curl: Curl::default(),
            launcher_socket: None,
            agent_socket: None,
            session_bus: None,
        }
    }
}
