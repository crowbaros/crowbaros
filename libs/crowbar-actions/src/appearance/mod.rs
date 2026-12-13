// SPDX-License-Identifier: MIT
//! Shared actions for theme, wallpaper, Studio Mode and reduced motion.

mod ghostty;
mod pictures;
mod projection;
mod report;
mod revision;
mod store;
mod themes;
mod types;

#[cfg(test)]
mod tests;

pub use crowbar_theme::preferences::{AppearanceIdentity, WallpaperSource};
pub use crowbar_theme::wallpaper::Origin as WallpaperOrigin;
pub use pictures::{restore_wallpaper, set_personal_wallpaper};
pub use projection::{AppearanceSyncArgs, sync_apps};
pub use report::{AppReport, AppStatus};
pub use revision::{AppearanceError, AppearanceField, AppearanceRevision, load_for_edit, load_preferences};
pub use store::{SaveResult, get, load_active_theme, save_checked, set, set_with_motion};
pub use themes::{apply_theme, cycle_background, delete_custom_theme, load_identity, save_custom_theme};
pub use types::{
    APPEARANCE_SCHEMA_VERSION, Appearance, AppearanceEdits, AppearanceGetArgs, AppearancePaths, AppearancePreferences,
    AppearanceSetArgs, Motion, NoAnimations, Theme, Wallpaper,
};
