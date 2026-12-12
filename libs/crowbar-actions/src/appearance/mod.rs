// SPDX-License-Identifier: MIT
//! Appearance settings action: reading and writing theme, wallpaper, Studio Mode,
//! and reduced motion atomically across `appearance.json` and `crowbar-theme`,
//! and applying a theme from the person's catalog with its background.

mod ghostty;
mod store;
mod themes;
mod types;

#[cfg(test)]
mod tests;

pub use crowbar_theme::preferences::{AppearanceIdentity, WallpaperSource};
pub use crowbar_theme::wallpaper::Origin as WallpaperOrigin;
pub use store::{get, load_active_theme, load_preferences, save_checked, set, set_with_motion};
pub use themes::{apply_theme, cycle_background, delete_custom_theme, load_identity};
pub use types::{
    APPEARANCE_SCHEMA_VERSION, Appearance, AppearanceGetArgs, AppearancePaths, AppearancePreferences,
    AppearanceSetArgs, BuiltinSelection, Motion, NoAnimations, SaveResult, Theme, Wallpaper,
};
