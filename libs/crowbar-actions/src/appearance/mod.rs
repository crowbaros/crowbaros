// SPDX-License-Identifier: MIT
//! Shared actions for the desktop's theme, wallpaper and preferences, and for the theme library.

mod change;
pub mod export;
mod ghostty;
pub mod install;
pub mod library;
mod pictures;
#[cfg(any(test, feature = "test-support"))]
pub mod preview_fixture;
mod projection;
mod report;
mod revision;
mod selection;
mod store;
#[cfg(test)]
mod tests;
mod themes;
pub mod thumbnails;
mod trials;
mod types;
mod wallpapers;

fn hex(value: &str, length: usize) -> bool {
    value.len() == length && value.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub use change::{
    AppearanceChange, apply, cycle_background_result, follow_desktop_wallpaper, follow_theme_wallpaper,
    set_personal_lock_wallpaper, set_personal_wallpaper, undo,
};
pub use crowbar_protocol::launcher::{TrialCanceled, TrialInfo};
pub use crowbar_theme::wallpaper::Origin as WallpaperOrigin;
pub use pictures::BackgroundPreview;
pub use projection::{AppearanceSyncArgs, sync_apps};
pub use report::{AppReport, AppStatus};
pub use revision::{AppearanceRevision, catalog_fingerprint, load_for_edit, load_wallpaper_for_edit};
pub use selection::{LockWallpaperChange, WallpaperChange};
pub use store::{SaveResult, get, reset};
pub(crate) use themes::THEME_PAGE_LIMIT;
pub use themes::{FavoriteResult, ThemeFavoriteArgs, ThemeMarks, favorite_theme, list_themes, preview_background};
pub use trials::{
    ConnectedTrial, LiveEdit, LivePreview, ThemeApplied, ThemeTrial, TrialWatch, apply_named_theme, cancel_trial,
    connected_trial, current_trial, preview_theme,
};
pub use types::{
    Appearance, AppearanceGetArgs, AppearancePaths, AppearancePreferences, AppearanceResetArgs, AppearanceSetArgs,
    AppearanceUndoArgs, LockAdjustments, LockScreenAppearance, OWN_WALLPAPERS, PersonalPicture, PreferenceEdits,
    TextSize, ThemeApplyArgs, ThemeCancelArgs, ThemeEntry, ThemeList, ThemeListArgs, ThemePreviewArgs, Wallpaper,
    WallpaperAdjustArgs, WallpaperFollowArgs, WallpaperKind, WallpaperNextArgs, WallpaperPinArgs, WallpaperSetArgs,
    WallpaperTarget,
};
pub use wallpapers::{
    WallpaperAddArgs, WallpaperEntry, WallpaperFile, WallpaperList, WallpaperListArgs, WallpaperRemoveArgs,
    WallpaperRemoved, add_wallpaper, keep_generated, list_wallpapers, remove_wallpaper, wallpaper_pixels,
    wallpaper_size, wallpapers,
};
