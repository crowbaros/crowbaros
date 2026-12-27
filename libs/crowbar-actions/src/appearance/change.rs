// SPDX-License-Identifier: MIT

use super::{
    AppearancePaths, AppearanceRevision, SaveResult, WallpaperOrigin, pictures, revision,
    selection::{Selection, WallpaperChange},
    store::finish,
    types::AppearanceSetArgs,
};
use crate::ActionError;
use crowbar_theme::{
    preferences::PreferenceEdits,
    store::{DesktopChange, WallpaperEdit},
    wallpaper::SetupEdits,
};

const ATTEMPTS: usize = 3;

/// One change of the desktop. Everything it leaves out stays as it is saved, so changes to
/// different settings merge.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppearanceChange {
    /// The ID of a theme in the library. A wallpaper that is kept, or that `setup` keeps, stays
    /// unless `wallpaper` says otherwise.
    pub theme: Option<String>,
    pub wallpaper: Option<WallpaperChange>,
    pub preferences: PreferenceEdits,
    /// How the wallpaper is shown and whether it stays from now on, after `theme` and `wallpaper`.
    pub setup: SetupEdits,
    /// Refuse the change if the saved revision is another one.
    pub expected_revision: Option<u64>,
}

impl AppearanceChange {
    pub fn is_empty(&self) -> bool {
        self.theme.is_none() && self.wallpaper.is_none() && self.preferences.is_empty() && self.setup.is_empty()
    }
}

impl From<AppearanceSetArgs> for AppearanceChange {
    fn from(args: AppearanceSetArgs) -> Self {
        Self {
            theme: args.theme,
            wallpaper: args.wallpaper.map(WallpaperChange::from),
            preferences: PreferenceEdits {
                visuals: args.visuals,
                typography: args.typography,
                icons: args.icons,
                cursor: args.cursor,
                text_size: args.text_size,
                reduced_motion: args.reduced_motion,
                lock_layout: None,
            },
            setup: SetupEdits::default(),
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
            "Choose a theme, wallpaper, wallpaper adjustment, style, font, icon, cursor, text size or reduced motion setting.",
        ));
    }
    let store = paths.theme_store();
    for _ in 0..ATTEMPTS {
        let selection = Selection::stage(
            paths,
            change.theme.as_deref(),
            change.wallpaper.as_ref(),
            change.setup.keep == Some(true),
        )?;
        let lock = revision::lock_at(paths, change.expected_revision)?.with_agent_source(from_agent);
        if selection.is_current(&store, &lock) {
            return selection.publish(paths, lock, &change.preferences, change.setup);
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

/// Pin normalized RGBA pixels of a picture of the size `own`, provided the wallpaper is still the one the person saw.
pub fn set_personal_wallpaper(
    paths: &AppearancePaths,
    expected: &AppearanceRevision,
    own: (u32, u32),
    width: u32,
    height: u32,
    pixels: &[u8],
) -> Result<(), ActionError> {
    let bytes = pictures::encode(WallpaperOrigin::Personal, own, width, height, pixels)?;
    let mut lock = revision::lock(paths)?;
    let (shown, current) = (expected.choice(), lock.current());
    if !revision::same_wallpaper(shown, current) || shown.last_reset() != current.last_reset() {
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

/// Release the pinned wallpaper the person saw and return to the theme's own background.
pub fn follow_theme_wallpaper(
    paths: &AppearancePaths,
    expected: &AppearanceRevision,
) -> Result<SaveResult, ActionError> {
    let selection = Selection::stage(paths, None, Some(&WallpaperChange::Follow), false)?;
    let lock = revision::lock(paths)?;
    if !revision::same_look(expected.choice(), lock.current()) || !selection.is_current(&paths.theme_store(), &lock) {
        return Err(replaced());
    }
    selection.publish(paths, lock, &PreferenceEdits::default(), SetupEdits::default())
}

fn replaced() -> ActionError {
    ActionError::conflict("The wallpaper changed. Review it and try again.")
}
