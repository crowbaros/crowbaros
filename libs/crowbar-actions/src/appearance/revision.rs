// SPDX-License-Identifier: MIT

use super::types::{APPEARANCE_SCHEMA_VERSION, AppearancePaths, AppearancePreferences};
use crate::error::{ActionError, ErrorKind};
use crate::settings_store::{self, StoreSpec};
use crowbar_theme::{ActiveTheme, wallpaper};
use std::{fmt, fs, io, os::unix::fs::MetadataExt};

pub(super) const APPEARANCE_SPEC: StoreSpec = StoreSpec {
    title: "Preferences",
    noun: "preferences",
    temp_prefix: "appearance",
    max_bytes: 65_536,
    expected_schema: APPEARANCE_SCHEMA_VERSION,
    write_denied_hint: Some("Restore write permission for your account, then choose Save changes again."),
    save_failed_hint: Some("Check available space and write access, then try Save changes again."),
    lock_conflict_msg: "Another settings save is in progress. Try again.",
};

/// Load the raw schema-1 `appearance.json` preferences, returning `Ok(None)`
/// when the file does not exist yet.
pub fn load_preferences(paths: &AppearancePaths) -> Result<Option<AppearancePreferences>, ActionError> {
    settings_store::load_bounded_json(
        &APPEARANCE_SPEC,
        &paths.appearance_path(),
        |prefs: &AppearancePreferences| prefs.schema_version,
        |_| Ok(()),
    )
}

const LOCK: &str = "appearance.lock";

pub(super) fn lock(paths: &AppearancePaths) -> Result<fs::File, ActionError> {
    let path = paths.config_dir().join(LOCK);
    crowbar_fs::refuse_symlink_ancestors(&path).map_err(|e| ActionError::io(e.to_string()))?;
    settings_store::open_and_acquire_lock(&APPEARANCE_SPEC, paths.config_dir(), &path)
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

#[derive(Clone, Debug, PartialEq, Eq)]
enum Picture {
    BuiltIn,
    Pixels(wallpaper::Info),
    Unreadable {
        file: bool,
        device: u64,
        inode: u64,
        changed: (i64, i64),
    },
}

impl Picture {
    fn read(paths: &AppearancePaths) -> Result<Self, ActionError> {
        match paths.theme_store().wallpaper_info() {
            Ok(None) => Ok(Self::BuiltIn),
            Ok(Some(info)) => Ok(Self::Pixels(info)),
            Err(_) => match fs::symlink_metadata(paths.custom_wallpaper_path()) {
                Ok(meta) => Ok(Self::Unreadable {
                    file: paths.custom_wallpaper_path().is_file(),
                    device: meta.dev(),
                    inode: meta.ino(),
                    changed: (meta.ctime(), meta.ctime_nsec()),
                }),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::BuiltIn),
                Err(e) => Err(ActionError::io(format!("Cannot inspect wallpaper: {e}"))),
            },
        }
    }
}

/// A path-free snapshot of the values a draft started from, including the
/// catalog choice and the revision of the displayed picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppearanceRevision {
    preferences: AppearancePreferences,
    saved: bool,
    theme_id: String,
    background: Option<String>,
    generation: u64,
    picture: Picture,
    builtin_wallpaper: bool,
}

impl AppearanceRevision {
    pub fn preferences(&self) -> &AppearancePreferences {
        &self.preferences
    }

    pub fn saved(&self) -> Option<&AppearancePreferences> {
        self.saved.then_some(&self.preferences)
    }

    pub fn theme_id(&self) -> &str {
        &self.theme_id
    }

    pub fn uses_builtin_wallpaper(&self) -> bool {
        self.builtin_wallpaper
    }

    pub(crate) fn legacy_appearance(&self) -> super::Appearance {
        let present = matches!(
            self.picture,
            Picture::Pixels(_) | Picture::Unreadable { file: true, .. }
        );
        super::Appearance::from_preferences(&self.saved().cloned().unwrap_or_default(), present)
    }

    pub(super) fn check(&self, current: &Self, fields: &[AppearanceField]) -> Result<(), AppearanceError> {
        let fields = fields
            .iter()
            .copied()
            .filter(|field| match field {
                AppearanceField::Theme => {
                    self.theme_id != current.theme_id || self.preferences.theme != current.preferences.theme
                }
                AppearanceField::Wallpaper => {
                    self.picture != current.picture
                        || self.preferences.wallpaper != current.preferences.wallpaper
                        || (self.theme_id == current.theme_id && self.background != current.background)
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
    Failed(ActionError),
}

impl AppearanceError {
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::Conflict { .. } => ErrorKind::Conflict,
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
            Self::Failed(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for AppearanceError {}

pub(super) fn read_locked(paths: &AppearancePaths) -> Result<(AppearanceRevision, ActiveTheme), ActionError> {
    let saved = load_preferences(paths)?;
    let store = paths.theme_store();
    let active = store.load_active();
    let preferences = saved
        .clone()
        .unwrap_or_else(|| AppearancePreferences::beside(&active, None));
    let picture = Picture::read(paths)?;
    let builtin_wallpaper = match &picture {
        Picture::BuiltIn => true,
        Picture::Pixels(info) => {
            let selected = preferences.wallpaper.background_filename();
            preferences.identity(&active, Some(info), &[]).selected_background() == Some(selected)
                && store
                    .get_theme(&active.theme_id)
                    .is_some_and(|theme| store.shipped_backgrounds(&theme).iter().any(|name| name == selected))
        }
        Picture::Unreadable { .. } => false,
    };
    let revision = AppearanceRevision {
        saved: saved.is_some(),
        preferences,
        theme_id: active.theme_id.clone(),
        background: active.background.clone(),
        generation: active.generation,
        picture,
        builtin_wallpaper,
    };
    Ok((revision, active))
}

/// Read the values for a draft together. A first read leaves an empty
/// account alone, retrying under the lock if a first save starts during it.
pub fn load_for_edit(paths: &AppearancePaths) -> Result<(AppearanceRevision, ActiveTheme), ActionError> {
    let path = paths.config_dir().join(LOCK);
    if !path.try_exists().map_err(|e| ActionError::io(e.to_string()))? {
        let first = read_locked(paths);
        if !path.try_exists().map_err(|e| ActionError::io(e.to_string()))? {
            return first;
        }
    }
    let _lock = lock(paths)?;
    read_locked(paths)
}
