// SPDX-License-Identifier: MIT
//! Appearance settings action: reading and writing theme, wallpaper, Studio Mode,
//! and reduced motion atomically across `appearance.json` and `crowbar-theme`,
//! and applying a theme from the person's catalog with its background.

mod ghostty;
mod pictures;
mod publication;
mod revision;
mod store;
mod themes;
mod types;

#[cfg(test)]
mod tests;

pub use crowbar_theme::preferences::{AppearanceIdentity, WallpaperSource};
pub use crowbar_theme::wallpaper::Origin as WallpaperOrigin;
pub use pictures::{restore_wallpaper, set_personal_wallpaper};
pub use revision::{AppearanceError, AppearanceField, AppearanceRevision, load_for_edit, load_preferences};
pub use store::{SaveResult, get, load_active_theme, save_checked, set, set_with_motion};
pub use themes::{apply_theme, cycle_background, delete_custom_theme, load_identity, save_custom_theme};
pub use types::{
    APPEARANCE_SCHEMA_VERSION, Appearance, AppearanceGetArgs, AppearancePaths, AppearancePreferences,
    AppearanceSetArgs, BuiltinSelection, Motion, NoAnimations, Theme, Wallpaper,
};
