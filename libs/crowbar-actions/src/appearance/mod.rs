// SPDX-License-Identifier: MIT
//! Shared actions for theme, wallpaper, Studio Mode and reduced motion.

mod ghostty;
mod history;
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
pub use crowbar_theme::store::{ChangeSource, HistoryEntry, HistoryValues};
pub use crowbar_theme::wallpaper::Origin as WallpaperOrigin;
pub(crate) use history::HISTORY_PAGE_SIZE;
pub use history::{
    AppearanceHistoryArgs, AppearancePinArgs, AppearanceRestoreArgs, HistoryPage, HistoryResult, HistoryStatus,
    Overlap, PinResult, ThemeUndoArgs, history, pin, restore, undo,
};
pub use pictures::{restore_wallpaper, set_personal_wallpaper};
pub use projection::{AppearanceSyncArgs, sync_apps};
pub use report::{AppReport, AppStatus};
pub use revision::{AppearanceError, AppearanceField, AppearanceRevision, load_for_edit, load_preferences};
pub use store::{SaveResult, get, load_active_theme, save_checked, set, set_with_motion};
pub(crate) use themes::THEME_PAGE_LIMIT;
pub use themes::{
    BackgroundPreview, CatalogEdit, ThemeTrial, apply_theme, apply_theme_result, cycle_background,
    cycle_background_result, delete_custom_theme, list_themes, load_identity, preview_background, save_catalog_checked,
    save_custom_theme, set_background, theme_catalog,
};
pub use types::{
    APPEARANCE_SCHEMA_VERSION, Appearance, AppearanceEdits, AppearanceGetArgs, AppearancePaths, AppearancePreferences,
    AppearanceSetArgs, Motion, NoAnimations, Theme, ThemeApplyArgs, ThemeEntry, ThemeList, ThemeListArgs, Wallpaper,
    WallpaperKind, WallpaperNextArgs, WallpaperSetArgs,
};
