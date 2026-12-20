// SPDX-License-Identifier: MIT

use super::types::{AppearancePaths, AppearancePreferences};
use crate::error::{ActionError, ErrorKind};
pub use crowbar_theme::store::AppearanceField;
use crowbar_theme::{
    ActiveTheme, ThemeStore,
    store::{AppearanceLock, SavedAppearance},
};
use std::{fmt, io};

/// Fingerprint a catalog entry including its origin and excluding its filesystem location.
pub fn catalog_fingerprint(design: &crowbar_theme::Theme) -> Result<[u8; 32], ActionError> {
    use sha2::{Digest, Sha256};
    let data = serde_json::to_vec(&(design.builtin, design))
        .map_err(|_| ActionError::internal("Cannot identify the selected theme."))?;
    Ok(Sha256::digest(data).into())
}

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
        io::ErrorKind::InvalidInput => ActionError::invalid_input(error.to_string()),
        io::ErrorKind::PermissionDenied => ActionError::permission_denied(error.to_string()),
        io::ErrorKind::WouldBlock => ActionError::conflict(error.to_string()),
        _ => ActionError::io(error.to_string()),
    }
}

pub(super) fn lock(paths: &AppearancePaths) -> Result<AppearanceLock, ActionError> {
    let writer = paths.theme_store().lock_appearance().map_err(store_error)?;
    Ok(writer.with_agent_source(crate::root_helper::thread_id_from_env().is_some()))
}

pub(super) fn lock_at(paths: &AppearancePaths, expected: Option<u64>) -> Result<AppearanceLock, ActionError> {
    let lock = lock(paths)?;
    check_revision(lock.current(), expected)?;
    Ok(lock)
}

pub(super) fn check_revision(current: &SavedAppearance, expected: Option<u64>) -> Result<(), ActionError> {
    if expected.is_some_and(|number| number != current.revision()) {
        return Err(ActionError::conflict(format!(
            "The appearance changed. Review revision {} before choosing again.",
            current.revision()
        )));
    }
    Ok(())
}

/// A path-free snapshot of the values a draft started from, including the
/// catalog choice and the revision of the displayed picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppearanceRevision {
    preferences: AppearancePreferences,
    choice: SavedAppearance,
    app_support: std::collections::BTreeMap<crowbar_theme::applications::Application, crowbar_theme::store::AppSupport>,
    builtin_wallpaper: bool,
    selected_background: Option<String>,
}

impl AppearanceRevision {
    pub fn app_support(&self, app: crowbar_theme::applications::Application) -> crowbar_theme::store::AppSupport {
        self.app_support
            .get(&app)
            .copied()
            .unwrap_or(crowbar_theme::store::AppSupport::Unavailable)
    }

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

    /// The catalog picture to highlight, excluding personal or unrelated pixels.
    pub fn selected_background(&self) -> Option<&str> {
        self.selected_background.as_deref()
    }

    pub fn uses_builtin_wallpaper(&self) -> bool {
        self.builtin_wallpaper
    }

    pub(super) fn stage_edits(
        &self,
        lock: &mut AppearanceLock,
        current: &Self,
        edits: Option<&crowbar_theme::store::PersonalizationDraft>,
    ) -> Result<(), AppearanceError> {
        let Some(draft) = edits else { return Ok(()) };
        lock.stage_personalization(self.choice(), draft).map_err(|error| {
            if error.kind() == io::ErrorKind::WouldBlock {
                AppearanceError::Conflict {
                    fields: draft.conflicting_fields(self.choice(), current.choice()),
                    latest: Box::new(current.clone()),
                }
            } else {
                store_error(error).into()
            }
        })
    }

    pub(super) fn check(&self, current: &Self, fields: &[AppearanceField]) -> Result<(), AppearanceError> {
        if !fields.is_empty() && self.choice.last_reset() != current.choice.last_reset() {
            return Err(AppearanceError::Conflict {
                fields: fields.to_vec(),
                latest: Box::new(current.clone()),
            });
        }
        let fields = fields
            .iter()
            .copied()
            .filter(|field| match field {
                AppearanceField::App(app) => !self
                    .choice
                    .personalization()
                    .same_app(*app, current.choice.personalization()),
                AppearanceField::Theme => !self.choice.same_design(&current.choice),
                AppearanceField::Accent => self.choice.accents() != current.choice.accents(),
                AppearanceField::InterfaceFont => {
                    let (before, after) = (self.choice.typography(), current.choice.typography());
                    before.adjustment.interface != after.adjustment.interface
                        || before.locked.interface != after.locked.interface
                }
                AppearanceField::MonospaceFont => {
                    let (before, after) = (self.choice.typography(), current.choice.typography());
                    before.adjustment.monospace != after.adjustment.monospace
                        || before.locked.monospace != after.locked.monospace
                }
                AppearanceField::IconTreatment => {
                    self.choice.icons().adjustment.treatment != current.choice.icons().adjustment.treatment
                }
                AppearanceField::FolderColor => {
                    self.choice.icons().adjustment.folder != current.choice.icons().adjustment.folder
                }
                AppearanceField::IconLock => self.choice.icons().locked != current.choice.icons().locked,
                AppearanceField::CursorFamily => {
                    let (before, after) = (self.choice.cursor(), current.choice.cursor());
                    before.adjustment.family != after.adjustment.family || before.locked.family != after.locked.family
                }
                AppearanceField::CursorSize => {
                    let (before, after) = (self.choice.cursor(), current.choice.cursor());
                    before.adjustment.size != after.adjustment.size || before.locked.size != after.locked.size
                }
                AppearanceField::Visual(field) => {
                    field.value(self.choice.personalization().visuals)
                        != field.value(current.choice.personalization().visuals)
                }
                AppearanceField::Wallpaper => {
                    self.choice.wallpaper_info() != current.choice.wallpaper_info()
                        || self.preferences.wallpaper != current.preferences.wallpaper
                        || (self.theme_id() == current.theme_id()
                            && self.choice.background() != current.choice.background())
                }
                AppearanceField::Studio => self.preferences.studio != current.preferences.studio,
                AppearanceField::ReducedMotion => self.preferences.reduced_motion != current.preferences.reduced_motion,
                AppearanceField::HighContrast => self.preferences.high_contrast != current.preferences.high_contrast,
                AppearanceField::TextSize => self.preferences.text_size != current.preferences.text_size,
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

pub(super) fn snapshot(store: &ThemeStore, choice: SavedAppearance) -> (AppearanceRevision, ActiveTheme) {
    let active = choice.active(store);
    let preferences = choice.preferences();
    let shipped = choice.shipped_backgrounds(store);
    let identity = preferences.identity(&active, choice.wallpaper_info(), &shipped);
    let selected_background = identity.selected_background().map(str::to_owned);
    let builtin_wallpaper = choice.wallpaper_info().is_none()
        || (selected_background.as_deref() == Some(preferences.wallpaper.background_filename())
            && shipped.iter().any(|name| Some(name) == selected_background.as_ref()));
    (
        AppearanceRevision {
            app_support: crowbar_theme::applications::Application::ALL
                .map(|app| (app, crowbar_theme::store::AppSupport::inspect(store, &choice, app)))
                .into(),
            choice,
            preferences,
            builtin_wallpaper,
            selected_background,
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

/// Start a wallpaper edit only if the source shown to the person is still current.
pub fn load_wallpaper_for_edit(
    paths: &AppearancePaths,
    shown: crowbar_theme::wallpaper::Status,
) -> Result<AppearanceRevision, ActionError> {
    let (current, _) = load_for_edit(paths)?;
    if current.choice().wallpaper_status() != shown {
        return Err(ActionError::conflict(
            "The desktop changed. Review the wallpaper and try again.",
        ));
    }
    Ok(current)
}
