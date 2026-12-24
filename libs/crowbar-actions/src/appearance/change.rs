// SPDX-License-Identifier: MIT

use super::{
    AppearancePaths, AppearanceRevision, PersonalPicture, SaveResult, WallpaperOrigin, pictures, revision,
    selection::Selection, store::finish, types::AppearanceSetArgs,
};
use crate::ActionError;
use crowbar_theme::{
    preferences::PreferenceEdits,
    store::{DesktopChange, WallpaperEdit},
};

const ATTEMPTS: usize = 3;

/// One change of the desktop. Everything it leaves out stays as it is saved, so changes to
/// different settings merge.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppearanceChange {
    /// The ID of a theme in the library. A pinned picture stays unless `wallpaper` says otherwise.
    pub theme: Option<String>,
    pub wallpaper: Option<WallpaperChange>,
    pub preferences: PreferenceEdits,
    /// Refuse the change if the saved revision is another one.
    pub expected_revision: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WallpaperChange {
    /// One of the theme's own backgrounds, by filename.
    Background(String),
    /// The background after this one in the theme's list. Refused while a picture is pinned.
    Next,
    /// Release the pinned picture and return to the theme's own background.
    Follow,
    /// The person's own picture, which stays when the theme changes.
    Personal(PersonalPicture),
}

impl AppearanceChange {
    pub fn is_empty(&self) -> bool {
        self.theme.is_none() && self.wallpaper.is_none() && self.preferences.is_empty()
    }
}

impl From<AppearanceSetArgs> for AppearanceChange {
    fn from(args: AppearanceSetArgs) -> Self {
        Self {
            theme: args.theme,
            wallpaper: args.wallpaper.map(WallpaperChange::Background),
            preferences: PreferenceEdits {
                visuals: args.visuals,
                typography: args.typography,
                icons: args.icons,
                cursor: args.cursor,
                text_size: args.text_size,
                reduced_motion: args.reduced_motion,
            },
            expected_revision: args.expected_revision,
        }
    }
}

/// Save a change of the desktop in one revision, which [`undo`] reverses.
pub fn apply(paths: &AppearancePaths, change: &AppearanceChange) -> Result<SaveResult, ActionError> {
    apply_as(paths, change, crate::root_helper::thread_id_from_env().is_some())
}

pub(super) fn apply_as(
    paths: &AppearancePaths,
    change: &AppearanceChange,
    from_agent: bool,
) -> Result<SaveResult, ActionError> {
    if change.is_empty() {
        return Err(ActionError::invalid_input(
            "Choose a theme, wallpaper, style, font, icon, cursor, text size or reduced motion setting.",
        ));
    }
    let store = paths.theme_store();
    for _ in 0..ATTEMPTS {
        let selection = Selection::stage(paths, change.theme.as_deref(), change.wallpaper.as_ref())?;
        let lock = revision::lock_at(paths, change.expected_revision)?.with_agent_source(from_agent);
        if selection.is_current(&store, &lock) {
            return selection.publish(paths, lock, &change.preferences);
        }
    }
    Err(ActionError::conflict("The desktop is still changing. Try again."))
}

/// Return to the desktop before the last change. A second Undo brings the change back.
pub fn undo(paths: &AppearancePaths, expected_revision: Option<u64>) -> Result<SaveResult, ActionError> {
    let mut lock = revision::lock_at(paths, expected_revision)?;
    lock.undo().map_err(revision::store_error)?;
    Ok(finish(paths, lock, true, false))
}

/// Show the theme's next background.
pub fn cycle_background_result(paths: &AppearancePaths) -> Result<SaveResult, ActionError> {
    apply(
        paths,
        &AppearanceChange {
            wallpaper: Some(WallpaperChange::Next),
            ..Default::default()
        },
    )
}

/// Pin normalized RGBA pixels, provided the wallpaper is still the one the person saw.
pub fn set_personal_wallpaper(
    paths: &AppearancePaths,
    expected: &AppearanceRevision,
    width: u32,
    height: u32,
    pixels: &[u8],
) -> Result<(), ActionError> {
    let bytes = pictures::encode(WallpaperOrigin::Personal, width, height, pixels)?;
    let mut lock = revision::lock(paths)?;
    let (shown, current) = (expected.choice(), lock.current());
    if shown.wallpaper_info() != current.wallpaper_info() || shown.last_reset() != current.last_reset() {
        return Err(replaced());
    }
    let changed = lock
        .publish(DesktopChange {
            wallpaper: WallpaperEdit::Personal(&bytes),
            ..Default::default()
        })
        .map_err(revision::store_error)?;
    finish(paths, lock, changed, false);
    Ok(())
}

/// Release the pinned picture the person saw and return to the theme's own background.
pub fn follow_theme_wallpaper(
    paths: &AppearancePaths,
    expected: &AppearanceRevision,
) -> Result<SaveResult, ActionError> {
    let selection = Selection::stage(paths, None, Some(&WallpaperChange::Follow))?;
    let lock = revision::lock(paths)?;
    if !revision::same_look(expected.choice(), lock.current()) || !selection.is_current(&paths.theme_store(), &lock) {
        return Err(replaced());
    }
    selection.publish(paths, lock, &PreferenceEdits::default())
}

fn replaced() -> ActionError {
    ActionError::conflict("The wallpaper changed. Review it and try again.")
}
