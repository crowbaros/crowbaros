// SPDX-License-Identifier: MIT

use crate::error::ActionError;
use crate::settings_store;
use crowbar_theme::preferences::InvalidName;
pub use crowbar_theme::preferences::{AppearancePreferences, Theme, Wallpaper};
pub use crowbar_theme::typography::TextSize;
use crowbar_theme::{
    ThemeStore,
    applications::{AppChoice, AppChoices, AppDesign, Application},
    cursor::{Choices, Cursor, CursorEdits, Family, Size},
    icons::{Adjustments, FolderColor, IconEdits, Icons, Treatment},
    personalization::{Accent, Resolved, Source},
    store::{AppSupport, PersonalizationDraft, SavedAppearance},
    style::{StyleEdits, StyleSettings},
    typography::{Font, FontEdits, Interface, Monospace, Typography},
    wallpaper::Origin,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Normalized pixels held only by the editor until Save.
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

/// An explicit picture edit kept with the other unsaved appearance choices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PhotoEdit {
    Pin(PersonalPicture),
    FollowSelection,
    FollowBuiltin([u8; 32]),
    FollowTheme {
        theme: Box<crowbar_theme::Theme>,
        background: String,
        digest: [u8; 32],
    },
}

/// Schema version of an appearance preference draft.
pub const APPEARANCE_SCHEMA_VERSION: u32 = crowbar_theme::SCHEMA_VERSION;

impl From<InvalidName> for ActionError {
    fn from(name: InvalidName) -> Self {
        Self::invalid_input(name.to_string())
    }
}

/// Origin of the wallpaper in a saved appearance, including the built-in fallback.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WallpaperKind {
    BuiltIn,
    Bundled,
    Personal,
    Ambiguous,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FontChoice<F> {
    #[serde(flatten)]
    pub choice: Font<F>,
    pub source: Source,
    pub adjustment: Option<Font<F>>,
}

impl<F: std::fmt::Display> std::fmt::Display for FontChoice<F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} · {}", self.choice, self.source.label())?;
        if self.source == Source::Locked {
            match &self.adjustment {
                Some(local) => write!(f, " · This theme: {local}")?,
                None => f.write_str(" · This theme: inherited")?,
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FontChoices {
    pub interface: FontChoice<Interface>,
    pub monospace: FontChoice<Monospace>,
}

impl Default for FontChoices {
    fn default() -> Self {
        Typography::default().into()
    }
}

impl From<Typography> for FontChoices {
    fn from(fonts: Typography) -> Self {
        let requested = fonts.requested();
        Self {
            interface: FontChoice {
                choice: requested.interface.choice,
                source: requested.interface.choice_source,
                adjustment: fonts.adjustment.interface,
            },
            monospace: FontChoice {
                choice: requested.monospace.choice,
                source: requested.monospace.choice_source,
                adjustment: fonts.adjustment.monospace,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IconChoices {
    pub treatment: Resolved<Treatment>,
    pub folder: Resolved<FolderColor>,
    pub adjustment: Adjustments,
}

impl Default for IconChoices {
    fn default() -> Self {
        Self::from_icons(Icons::default(), false)
    }
}

fn setting_label<T: std::fmt::Display>(value: Resolved<T>, local: Option<T>) -> String {
    use std::fmt::Write;
    let mut text = format!("{} · {}", value.value, value.source.label());
    if value.source != value.choice_source {
        let _ = write!(text, " (keeps {} · {})", value.choice, value.choice_source.label());
    }
    if value.choice_source == Source::Locked {
        let label = local.map_or_else(|| "inherited".to_owned(), |v| v.to_string());
        let _ = write!(text, " · This theme: {label}");
    }
    text
}

impl IconChoices {
    pub fn treatment_label(self) -> String {
        setting_label(self.treatment, self.adjustment.treatment)
    }

    pub fn folder_label(self) -> String {
        setting_label(self.folder, self.adjustment.folder)
    }

    pub fn from_icons(icons: Icons, studio: bool) -> Self {
        let resolved = icons.resolve(studio);
        Self {
            treatment: resolved.treatment,
            folder: resolved.folder,
            adjustment: icons.adjustment,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CursorChoices {
    pub family: Resolved<Family>,
    pub size: Resolved<Size>,
    pub adjustment: Choices,
}

impl From<Cursor> for CursorChoices {
    fn from(cursor: Cursor) -> Self {
        let resolved = cursor.resolve();
        Self {
            family: resolved.family,
            size: resolved.size,
            adjustment: cursor.adjustment,
        }
    }
}

impl Default for CursorChoices {
    fn default() -> Self {
        Cursor::default().into()
    }
}

impl CursorChoices {
    pub fn family_label(self) -> String {
        setting_label(self.family, self.adjustment.family)
    }

    pub fn size_label(self) -> String {
        setting_label(self.size, self.adjustment.size)
    }
}

/// The requested palette, the resolved design and the program's integration limits.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppAppearance {
    pub choice: AppChoice,
    pub theme_id: Option<String>,
    pub available: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub retained: bool,
    pub dark_available: bool,
    pub light_available: bool,
    pub support: AppSupport,
}

impl AppAppearance {
    pub(crate) fn status(&self) -> String {
        if self.theme_id.is_none() {
            return "No file changes or reloads.".into();
        }
        let support = self.support.description();
        if self.available {
            return support.into();
        }
        let new_variant = match self.choice {
            AppChoice::AlwaysDark => self.dark_available,
            AppChoice::AlwaysLight => self.light_available,
            _ => false,
        };
        let status = if self.retained {
            "Edition unavailable. Using saved colors."
        } else if new_variant {
            "Following desktop. Repeat the choice to use the new variant."
        } else {
            "Choice unavailable. Following desktop."
        };
        format!("{status} {support}")
    }

    fn choices(saved: &SavedAppearance, store: &ThemeStore) -> std::collections::BTreeMap<Application, Self> {
        let catalog = store.app_themes();
        let resolve = |choice: &AppChoice| saved.app_design(choice, None, &catalog);
        let dark_available = resolve(&AppChoice::AlwaysDark) != AppDesign::Unavailable;
        let light_available = resolve(&AppChoice::AlwaysLight) != AppDesign::Unavailable;
        Application::ALL
            .into_iter()
            .map(|app| {
                let choice = saved.personalization().app(app).clone();
                let design = resolve(&choice);
                let theme_id = saved.app_theme(app).map(|active| active.theme_id);
                let available = saved.personalization().app_matches(app, design);
                (
                    app,
                    Self {
                        choice,
                        theme_id,
                        available,
                        retained: !available && saved.personalization().app_palette(app).is_some(),
                        dark_available,
                        light_available,
                        support: AppSupport::inspect(store, saved, app),
                    },
                )
            })
            .collect()
    }
}

/// The saved catalog choice and wallpaper, even while Studio Mode masks them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Appearance {
    pub revision: u64,
    #[serde(default)]
    pub apps: std::collections::BTreeMap<Application, AppAppearance>,
    #[serde(default)]
    pub visuals: StyleSettings,
    #[serde(default)]
    pub typography: FontChoices,
    #[serde(default)]
    pub icons: IconChoices,
    #[serde(default)]
    pub cursor: CursorChoices,
    pub theme_id: String,
    pub personal_theme: bool,
    pub accent: Resolved<Accent>,
    pub theme_accent: Option<Accent>,
    pub background: Option<String>,
    pub background_revision: Option<String>,
    pub selected_background: Option<String>,
    pub wallpaper_origin: WallpaperKind,
    pub wallpaper_pinned: bool,
    pub wallpaper_revision: Option<String>,
    pub theme: Theme,
    pub wallpaper: Wallpaper,
    pub studio: bool,
    pub reduced_motion: bool,
    pub high_contrast: bool,
    pub text_size: TextSize,
    pub contrast_adjusted: bool,
    pub custom_wallpaper: bool,
    pub automation_paused: bool,
}

impl Appearance {
    pub fn from_saved(saved: &SavedAppearance, store: &ThemeStore) -> Self {
        let prefs = saved.preferences();
        let identity = saved.identity(store);
        let display = saved.display_colors();
        let selected_background = identity.selected_background().map(str::to_owned);
        let pixels = saved.wallpaper_info();
        Self {
            revision: saved.revision(),
            apps: AppAppearance::choices(saved, store),
            visuals: saved.personalization().visuals,
            typography: saved.typography().into(),
            icons: IconChoices::from_icons(saved.icons(), prefs.studio),
            cursor: saved.cursor().into(),
            theme_id: identity.theme_id,
            personal_theme: saved.personal_theme(),
            accent: display.accent,
            theme_accent: saved.accents().adjustment,
            background: identity.background,
            background_revision: identity.background_revision,
            selected_background,
            wallpaper_pinned: saved.wallpaper_pinned(),
            wallpaper_origin: match pixels.map(|info| info.origin) {
                None => WallpaperKind::BuiltIn,
                Some(Origin::Bundled) => WallpaperKind::Bundled,
                Some(Origin::Personal) => WallpaperKind::Personal,
                Some(Origin::Ambiguous) => WallpaperKind::Ambiguous,
            },
            wallpaper_revision: pixels.map(|info| info.revision.clone()),
            theme: prefs.theme,
            wallpaper: prefs.wallpaper,
            studio: prefs.studio,
            reduced_motion: prefs.reduced_motion,
            high_contrast: prefs.high_contrast,
            text_size: prefs.text_size,
            contrast_adjusted: display.contrast == crowbar_theme::accessibility::ContrastMode::Adjusted,
            custom_wallpaper: pixels.is_some(),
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
pub struct ThemeListArgs {
    #[serde(default)]
    pub offset: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DraftPreviewArgs {
    pub expected_revision: u64,
    #[serde(
        default,
        deserialize_with = "settings_store::deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub variant: Option<crowbar_theme::Appearance>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemePreviewArgs {
    pub id: String,
    #[serde(
        default,
        deserialize_with = "settings_store::deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub draft: Option<DraftPreviewArgs>,
    #[serde(
        default,
        deserialize_with = "settings_store::deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub background: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeCancelArgs {
    pub trial_id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DraftApplyArgs {
    pub expected_revision: u64,
    pub expected_appearance: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeApplyArgs {
    #[serde(
        default,
        deserialize_with = "settings_edits",
        skip_serializing_if = "Option::is_none"
    )]
    pub draft: Option<DraftApplyArgs>,
    #[serde(
        default,
        deserialize_with = "settings_store::deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub trial_id: Option<String>,
    pub id: String,
    #[serde(
        default,
        deserialize_with = "settings_store::deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub background: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WallpaperSetArgs {
    pub background: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WallpaperNextArgs {}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WallpaperPinArgs {
    pub path: PathBuf,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WallpaperFollowArgs {}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeEntry {
    pub id: String,
    pub name: String,
    pub theme: Theme,
    pub personal_theme: bool,
    pub favorite: Option<bool>,
    pub recent_rank: Option<usize>,
    pub backgrounds: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeList {
    pub active: Appearance,
    pub themes: Vec<ThemeEntry>,
    pub next_offset: Option<usize>,
}

/// Set or clear the adjustment for one design while preserving any separate lock.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum AccentEdit {
    Set(Accent),
    Inherit,
}

impl TryFrom<String> for AccentEdit {
    type Error = &'static str;

    fn try_from(input: String) -> Result<Self, Self::Error> {
        let message = "Choose an accent like #ff8c42 or use inherit.";
        if input == "inherit" {
            return Ok(Self::Inherit);
        }
        if input.len() != 7 || !input.starts_with('#') {
            return Err(message);
        }
        input.parse().map(Self::Set).map_err(|_| message)
    }
}

impl From<AccentEdit> for String {
    fn from(edit: AccentEdit) -> Self {
        match edit {
            AccentEdit::Set(color) => color.to_string(),
            AccentEdit::Inherit => "inherit".into(),
        }
    }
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

fn app_edits<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<AppChoices, D::Error> {
    let apps: AppChoices = settings_edits(deserializer)?;
    if apps.get(&Application::Editor) == Some(&AppChoice::LeaveUnchanged) {
        return Err(serde::de::Error::custom(
            "Editor has no separate configuration. Choose Follow desktop or a palette.",
        ));
    }
    Ok(apps)
}

/// Typed arguments for `appearance set`. At least one field must be specified.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppearanceSetArgs {
    #[serde(
        default,
        skip_serializing_if = "AppChoices::is_empty",
        deserialize_with = "app_edits"
    )]
    pub apps: AppChoices,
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
    #[serde(default)]
    pub theme: Option<Theme>,
    #[serde(default)]
    pub wallpaper: Option<Wallpaper>,
    #[serde(default)]
    pub studio: Option<bool>,
    #[serde(default)]
    pub reduced_motion: Option<bool>,
    #[serde(
        default,
        deserialize_with = "settings_store::deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub high_contrast: Option<bool>,
    #[serde(
        default,
        deserialize_with = "settings_store::deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub text_size: Option<TextSize>,
    #[serde(
        default,
        deserialize_with = "settings_store::deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub accent: Option<AccentEdit>,
    #[serde(
        default,
        deserialize_with = "settings_store::deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub lock_accent: Option<bool>,
    #[serde(
        default,
        deserialize_with = "settings_store::deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub expected_revision: Option<u64>,
}

impl AppearanceSetArgs {
    pub fn is_empty(&self) -> bool {
        self.apps.is_empty()
            && self.visuals.is_empty()
            && self.typography.is_empty()
            && self.icons.is_empty()
            && self.cursor.is_empty()
            && self.theme.is_none()
            && self.wallpaper.is_none()
            && self.studio.is_none()
            && self.reduced_motion.is_none()
            && self.high_contrast.is_none()
            && self.text_size.is_none()
            && self.accent.is_none()
            && self.lock_accent.is_none()
    }
}

/// Compositor motion adapter.
///
/// Fulcrum has no window or workspace animations, so the `crowbar` command,
/// the Agent, and Studio Settings all pass [`NoAnimations`] and persist
/// `reduced_motion` in the saved revision. Tests supply a fake to verify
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
    store: ThemeStore,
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
        Self {
            store: ThemeStore::new(config_dir, system_themes_dir),
            launcher_socket: None,
            agent_socket: None,
            session_bus: None,
        }
    }

    /// Override the XDG config directory holding `foot/`, `gtk-3.0/`, `gtk-4.0/`.
    pub fn with_xdg_config_dir(mut self, xdg_config_dir: PathBuf) -> Self {
        self.store = self.store.with_xdg_config_dir(xdg_config_dir);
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

    pub fn config_dir(&self) -> &Path {
        self.store.config_dir()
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
            launcher_socket: None,
            agent_socket: None,
            session_bus: None,
        }
    }
}

/// Fields explicitly chosen in a draft, including choices that match the
/// starting revision but differ from a more recent change.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppearanceEdits {
    pub photo: Option<PhotoEdit>,
    pub personalization: Option<PersonalizationDraft>,
    pub theme: bool,
    pub wallpaper: bool,
    pub studio: bool,
    pub reduced_motion: bool,
    pub high_contrast: bool,
    pub text_size: bool,
}

impl AppearanceEdits {
    pub fn any(&self) -> bool {
        self.photo.is_some()
            || self.personalization.is_some()
            || self.theme
            || self.wallpaper
            || self.studio
            || self.reduced_motion
            || self.high_contrast
            || self.text_size
    }
}
