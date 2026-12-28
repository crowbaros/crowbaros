// SPDX-License-Identifier: MIT

use super::{
    AppearancePaths, AppearanceRevision, SaveResult, WallpaperOrigin, pictures, revision,
    selection::{Edits, LockWallpaperChange, Selection, WallpaperChange},
    store::finish,
    types::AppearanceSetArgs,
};
use crate::ActionError;
use crowbar_theme::{
    preferences::PreferenceEdits,
    store::{DesktopChange, LockEdit, SavedAppearance, WallpaperEdit},
    wallpaper::SetupEdits,
};

const ATTEMPTS: usize = 3;

/// One change of the desktop and the lock screen. Everything it leaves out stays as it is saved, so
/// changes to different settings merge.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppearanceChange {
    /// The ID of a theme in the library. A wallpaper that is kept, or that `setup` keeps, stays
    /// unless `wallpaper` says otherwise.
    pub theme: Option<String>,
    pub wallpaper: Option<WallpaperChange>,
    pub preferences: PreferenceEdits,
    /// How the wallpaper is shown and whether it stays from now on, after `theme` and `wallpaper`.
    pub setup: SetupEdits,
    /// What the lock screen shows, after everything this changes on the desktop.
    pub lock_wallpaper: Option<LockWallpaperChange>,
    /// The fit, dim and tint of the lock screen's own wallpaper, after `lock_wallpaper`. A lock
    /// screen that follows the desktop first gets its own copy. Any of them beside
    /// [`LockWallpaperChange::FollowDesktop`] is refused, because a lock screen that follows has the
    /// desktop's. `keep` has no meaning here, because that wallpaper always stays.
    pub lock_setup: SetupEdits,
    /// Refuse the change if the saved revision is another one.
    pub expected_revision: Option<u64>,
}

impl AppearanceChange {
    pub fn is_empty(&self) -> bool {
        self.theme.is_none()
            && self.wallpaper.is_none()
            && self.preferences.is_empty()
            && self.setup.is_empty()
            && self.lock_wallpaper.is_none()
            && !self.adjusts_lock_screen()
    }

    fn adjusts_lock_screen(&self) -> bool {
        let adjustments = SetupEdits {
            keep: None,
            ..self.lock_setup
        };
        !adjustments.is_empty()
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
                lock_layout: args.lock_layout,
                lock_card_timeout: args.lock_card_timeout,
                lock_card_reveal: args.lock_card_reveal,
                lock_clock_dim: args.lock_clock_dim,
                lock_hide_clock: args.lock_hide_clock,
            },
            setup: SetupEdits::default(),
            lock_wallpaper: args.lock_wallpaper.map(LockWallpaperChange::from),
            lock_setup: args.lock_adjustments.into(),
            expected_revision: args.expected_revision,
        }
    }
}

/// Save a change of the desktop and the lock screen in one revision, which [`undo`] reverses.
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
            "Choose a theme, wallpaper, wallpaper adjustment, style, font, icon, cursor, text size, reduced motion or lock screen setting.",
        ));
    }
    if change.lock_wallpaper == Some(LockWallpaperChange::FollowDesktop) && change.adjusts_lock_screen() {
        return Err(ActionError::invalid_input(
            "A lock screen that follows the desktop has the desktop's fit, dim and tint. Leave out @desktop or the lock screen's adjustments.",
        ));
    }
    for _ in 0..ATTEMPTS {
        let selection = Selection::stage(
            paths,
            change.theme.as_deref(),
            change.wallpaper.as_ref(),
            change.setup.keep == Some(true),
        )?
        .with_lock_screen(paths, change.lock_wallpaper.as_ref())?;
        let lock = revision::lock_at(paths, change.expected_revision)?.with_agent_source(from_agent);
        if selection.is_current(paths, &lock) {
            let edits = Edits {
                preferences: change.preferences,
                setup: change.setup,
                lock_setup: change.lock_setup,
            };
            return selection.publish(paths, lock, edits);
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
    let change = DesktopChange {
        wallpaper: WallpaperEdit::Personal(&bytes),
        ..Default::default()
    };
    replace(paths, expected, revision::same_wallpaper, change).map(drop)
}

/// Give the lock screen normalized RGBA pixels of a picture of the size `own`, provided its wallpaper is
/// still the one the person saw. The desktop stays as it is.
pub fn set_personal_lock_wallpaper(
    paths: &AppearancePaths,
    expected: &AppearanceRevision,
    own: (u32, u32),
    width: u32,
    height: u32,
    pixels: &[u8],
) -> Result<(), ActionError> {
    let bytes = pictures::encode(WallpaperOrigin::Personal, own, width, height, pixels)?;
    let change = DesktopChange {
        lock: LockEdit::Personal(&bytes),
        ..Default::default()
    };
    replace(paths, expected, revision::same_lock_wallpaper, change).map(drop)
}

/// Release the lock screen's own wallpaper the person saw and show the desktop's again.
pub fn follow_desktop_wallpaper(
    paths: &AppearancePaths,
    expected: &AppearanceRevision,
) -> Result<SaveResult, ActionError> {
    let change = DesktopChange {
        lock: LockEdit::FollowDesktop,
        ..Default::default()
    };
    replace(paths, expected, revision::same_lock_wallpaper, change)
}

fn replace(
    paths: &AppearancePaths,
    expected: &AppearanceRevision,
    is_same: fn(&SavedAppearance, &SavedAppearance) -> bool,
    change: DesktopChange<'_>,
) -> Result<SaveResult, ActionError> {
    let mut lock = revision::lock(paths)?;
    let (shown, saved) = (expected.choice(), lock.current());
    if !is_same(shown, saved) || shown.last_reset() != saved.last_reset() {
        return Err(replaced());
    }
    let changed = lock.publish(change).map_err(revision::store_error)?;
    Ok(finish(paths, lock, changed, false))
}

/// Release the pinned wallpaper the person saw and return to the theme's own background.
pub fn follow_theme_wallpaper(
    paths: &AppearancePaths,
    expected: &AppearanceRevision,
) -> Result<SaveResult, ActionError> {
    let selection = Selection::stage(paths, None, Some(&WallpaperChange::Follow), false)?;
    let lock = revision::lock(paths)?;
    if !revision::same_look(expected.choice(), lock.current()) || !selection.is_current(paths, &lock) {
        return Err(replaced());
    }
    selection.publish(paths, lock, Edits::default())
}

fn replaced() -> ActionError {
    ActionError::conflict("The wallpaper changed. Review it and try again.")
}
