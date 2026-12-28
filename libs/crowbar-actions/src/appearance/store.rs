// SPDX-License-Identifier: MIT

use super::types::{Appearance, AppearancePaths};
use super::{
    AppReport, projection,
    revision::{AppearanceRevision, store_error},
};
use crate::error::ActionError;
use crowbar_theme::{
    ActiveTheme,
    lock_screen::CardReveal,
    store::{AppearanceLock, SavedAppearance},
};

/// The saved desktop after a change.
#[derive(Clone, Debug)]
pub struct SaveResult {
    pub appearance: Appearance,
    pub revision: AppearanceRevision,
    pub active_theme: ActiveTheme,
    /// Whether a revision was saved. False if the desktop already looked like this.
    pub changed: bool,
    /// The choice is saved, and some application settings could not be updated.
    pub theme_sync_warning: Option<String>,
    pub applications: AppReport,
    /// What the change did to the lock screen, in words for the person. None if it did nothing there
    /// that they would notice.
    pub lock_screen_change: Option<String>,
}

/// Read the person's current appearance settings (`appearance get`).
///
/// Defaults apply to an empty account. An invalid saved revision returns [`crate::error::ErrorKind::CorruptState`].
pub fn get(paths: &AppearancePaths) -> Result<Appearance, ActionError> {
    let store = paths.theme_store();
    let saved = store.display_appearance().map_err(store_error)?;
    Ok(Appearance::from_saved(&saved, &store))
}

/// Restore the embedded design without a catalog, GUI or running launcher.
pub fn reset(paths: &AppearancePaths) -> Result<SaveResult, ActionError> {
    let from_agent = crate::root_helper::thread_id_from_env().is_some();
    let store = paths.theme_store();
    let lock = store.reset_appearance(from_agent).map_err(store_error)?;
    Ok(finish(paths, lock, true, true))
}

pub(super) fn finish(paths: &AppearancePaths, lock: AppearanceLock, changed: bool, reload: bool) -> SaveResult {
    let saved = lock.current().clone();
    let lock_screen_change = lock.replaced().and_then(|before| lock_screen_change(before, &saved));
    let applications = projection::project(paths, lock, reload);
    let store = paths.theme_store();
    SaveResult {
        appearance: Appearance::from_saved(&saved, &store),
        active_theme: saved.active(&store),
        revision: AppearanceRevision::of(&store, saved),
        changed,
        theme_sync_warning: applications
            .warning()
            .map(|message| format!("Appearance saved. {message}")),
        applications,
        lock_screen_change,
    }
}

fn lock_screen_change(before: &SavedAppearance, after: &SavedAppearance) -> Option<String> {
    let drawn = |saved: &SavedAppearance| {
        let own = saved.lock_wallpaper()?;
        let pixels = saved.lock_wallpaper_info().map(|info| info.revision.clone());
        let builtin = (own.setup.plain.is_none() && pixels.is_none()).then_some(own.builtin);
        Some((own.setup.plain, pixels, builtin))
    };
    let adjusted = |saved: &SavedAppearance| saved.lock_wallpaper().map(|own| own.setup.adjustments);
    let wallpaper = match (before.lock_wallpaper(), after.lock_wallpaper()) {
        (None, Some(_)) => Some("The lock screen has its own wallpaper now."),
        (Some(_), None) => Some("The lock screen follows the desktop wallpaper again."),
        _ if drawn(before) != drawn(after) => Some("The lock screen wallpaper was changed."),
        _ if adjusted(before) != adjusted(after) => Some("The lock screen wallpaper is shown with other adjustments."),
        _ => None,
    };
    let (before, after) = (before.preferences(), after.preferences());
    let mut parts: Vec<_> = wallpaper.map(str::to_owned).into_iter().collect();
    if before.lock_layout != after.lock_layout {
        parts.push(format!("The lock screen layout is {} now.", after.lock_layout.label()));
    }
    if before.lock_card_timeout != after.lock_card_timeout {
        parts.push(match after.lock_card_timeout.duration() {
            Some(wait) => format!(
                "The sign-in card starts hidden and hides again after {} seconds of inactivity.",
                wait.as_secs()
            ),
            None => "The sign-in card stays visible.".to_owned(),
        });
    }
    if before.lock_card_reveal != after.lock_card_reveal {
        let reveal = match after.lock_card_reveal {
            CardReveal::Keyboard => "Press a key to show the sign-in card.",
            CardReveal::Mouse => "Move or click the mouse or press Enter to show the sign-in card.",
            CardReveal::Both => "Press a key or move or click the mouse to show the sign-in card.",
        };
        parts.push(reveal.to_owned());
    }
    if before.lock_hide_clock != after.lock_hide_clock {
        let clock = if after.lock_hide_clock {
            "The clock and date hide with the sign-in card."
        } else {
            "The clock and date stay visible when the sign-in card hides."
        };
        parts.push(clock.to_owned());
    }
    if before.lock_clock_dim != after.lock_clock_dim {
        let dim = after.lock_clock_dim.percent();
        parts.push(if dim == 0 {
            "The lock screen clock is at normal brightness.".to_owned()
        } else {
            format!("The lock screen clock is dimmed by {dim}%.")
        });
    }
    (!parts.is_empty()).then(|| parts.join(" "))
}
