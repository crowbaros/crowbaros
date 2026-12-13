// SPDX-License-Identifier: MIT

use super::types::{AppearancePaths, AppearancePreferences};
use crate::error::{ActionError, ErrorKind};
use crowbar_theme::{
    ActiveTheme, ThemeStore,
    store::{AppearanceLock, SavedAppearance},
};
use std::{fmt, io};

/// Read the committed preferences, or `None` before the first save.
pub fn load_preferences(paths: &AppearancePaths) -> Result<Option<AppearancePreferences>, ActionError> {
    paths
        .theme_store()
        .saved_appearance()
        .map(|saved| saved.map(|choice| choice.preferences()))
        .map_err(store_error)
}

pub(super) fn store_error(error: io::Error) -> ActionError {
    match error.kind() {
        io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof | io::ErrorKind::FileTooLarge => {
            ActionError::corrupt_state(error.to_string())
        }
        io::ErrorKind::PermissionDenied => ActionError::permission_denied(error.to_string()),
        io::ErrorKind::WouldBlock => ActionError::conflict(error.to_string()),
        _ => ActionError::io(error.to_string()),
    }
}

pub(super) fn lock(paths: &AppearancePaths) -> Result<AppearanceLock, ActionError> {
    paths.theme_store().lock_appearance().map_err(store_error)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppearanceField {
    Theme,
    Wallpaper,
    Studio,
    ReducedMotion,
}

impl AppearanceField {
    pub fn label(self) -> &'static str {
        match self {
            Self::Theme => "theme",
            Self::Wallpaper => "wallpaper",
            Self::Studio => "Studio Mode",
            Self::ReducedMotion => "reduced motion",
        }
    }
}

/// A path-free snapshot of the values a draft started from, including the
/// catalog choice and the revision of the displayed picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppearanceRevision {
    preferences: AppearancePreferences,
    choice: SavedAppearance,
    builtin_wallpaper: bool,
}

impl AppearanceRevision {
    pub fn preferences(&self) -> &AppearancePreferences {
        &self.preferences
    }

    pub fn saved(&self) -> Option<&AppearancePreferences> {
        (self.choice.revision() != 0).then_some(&self.preferences)
    }

    pub fn theme_id(&self) -> &str {
        self.choice.theme_id()
    }

    pub fn choice(&self) -> &SavedAppearance {
        &self.choice
    }

    pub fn uses_builtin_theme(&self) -> bool {
        self.choice.matches_theme(&self.preferences.theme.builtin())
    }

    pub fn uses_builtin_wallpaper(&self) -> bool {
        self.builtin_wallpaper
    }

    pub(super) fn check(&self, current: &Self, fields: &[AppearanceField]) -> Result<(), AppearanceError> {
        let fields = fields
            .iter()
            .copied()
            .filter(|field| match field {
                AppearanceField::Theme => {
                    self.theme_id() != current.theme_id()
                        || self.choice.personal_theme() != current.choice.personal_theme()
                        || self.choice.colors() != current.choice.colors()
                        || self.preferences.theme != current.preferences.theme
                }
                AppearanceField::Wallpaper => {
                    self.choice.wallpaper_info() != current.choice.wallpaper_info()
                        || self.preferences.wallpaper != current.preferences.wallpaper
                        || (self.theme_id() == current.theme_id()
                            && self.choice.background() != current.choice.background())
                }
                AppearanceField::Studio => self.preferences.studio != current.preferences.studio,
                AppearanceField::ReducedMotion => self.preferences.reduced_motion != current.preferences.reduced_motion,
            })
            .collect::<Vec<_>>();
        if fields.is_empty() {
            Ok(())
        } else {
            Err(AppearanceError::Conflict {
                fields,
                latest: Box::new(current.clone()),
            })
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppearanceError {
    Conflict {
        fields: Vec<AppearanceField>,
        latest: Box<AppearanceRevision>,
    },
    ApplicationSync(super::AppReport),
    Failed(ActionError),
}

impl AppearanceError {
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::Conflict { .. } => ErrorKind::Conflict,
            Self::ApplicationSync(_) => ErrorKind::IoError,
            Self::Failed(error) => error.kind,
        }
    }
}

impl From<ActionError> for AppearanceError {
    fn from(error: ActionError) -> Self {
        Self::Failed(error)
    }
}

impl fmt::Display for AppearanceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Conflict { fields, .. } => {
                let names = fields.iter().map(|field| field.label()).collect::<Vec<_>>().join(", ");
                write!(
                    f,
                    "Another change affects {names}. Review the latest settings before saving."
                )
            }
            Self::ApplicationSync(report) => {
                write!(
                    f,
                    "Theme applied. Check application files. {}",
                    report.warning().unwrap_or_default()
                )
            }
            Self::Failed(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for AppearanceError {}

fn snapshot(store: &ThemeStore, choice: SavedAppearance) -> (AppearanceRevision, ActiveTheme) {
    let active = choice.active(store);
    let preferences = choice.preferences();
    let builtin_wallpaper = choice.wallpaper_info().is_none_or(|info| {
        let selected = preferences.wallpaper.background_filename();
        preferences.identity(&active, Some(info), &[]).selected_background() == Some(selected)
            && store
                .get_theme(&active.theme_id)
                .filter(|theme| choice.matches_theme(theme))
                .is_some_and(|theme| store.shipped_backgrounds(&theme).iter().any(|name| name == selected))
    });
    (
        AppearanceRevision {
            choice,
            preferences,
            builtin_wallpaper,
        },
        active,
    )
}

pub(super) fn read_locked(paths: &AppearancePaths, lock: &AppearanceLock) -> (AppearanceRevision, ActiveTheme) {
    snapshot(&paths.theme_store(), lock.current().clone())
}

/// Read a draft and its active theme from one revision or the unsaved defaults.
pub fn load_for_edit(paths: &AppearancePaths) -> Result<(AppearanceRevision, ActiveTheme), ActionError> {
    let store = paths.theme_store();
    let saved = store.display_appearance().map_err(store_error)?;
    Ok(snapshot(&store, saved))
}
