// SPDX-License-Identifier: MIT
//! Shared actions for theme, wallpaper, Studio Mode and reduced motion.

pub mod drafts;
pub mod export;
mod favorites;
mod ghostty;
mod history;
pub mod install;
mod pictures;
mod preferences;
pub mod profiles;
mod projection;
mod report;
mod revision;
mod store;
mod themes;
mod trials;
mod types;

#[cfg(test)]
mod tests;

fn hex(value: &str, length: usize) -> bool {
    value.len() == length && value.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub use crowbar_protocol::launcher::{TRIAL_INVITATION_ENV, TrialCanceled, TrialInfo};
pub use crowbar_theme::preferences::{AppearanceIdentity, WallpaperSource};
pub use crowbar_theme::store::{
    AccentChange, ChangeSource, CursorChange, FontChange, HistoryEntry, HistoryValues, IconChange,
};
pub use crowbar_theme::wallpaper::Origin as WallpaperOrigin;
pub use favorites::{FavoriteResult, ThemeFavoriteArgs, ThemeHints, favorite_theme};
pub use history::{
    AppearanceHistoryArgs, AppearancePinArgs, AppearanceRestoreArgs, HistoryLookup, HistoryPage, HistoryResult,
    HistoryScene, HistoryStatus, HistoryTargetArgs, LookupStatus, Overlap, PinResult, RemovalResult, ThemeUndoArgs,
    UndoValue, history, history_scene, pin, remove_history, restore, undo,
};
pub(crate) use history::{HISTORY_PAGE_SIZE, history_label};
pub use pictures::{BackgroundPreview, pin_wallpaper, restore_wallpaper, set_personal_wallpaper};
pub use preferences::{save_checked, set, set_with_motion};
pub use projection::{AppearanceSyncArgs, sync_apps};
pub use report::{AppReport, AppStatus};
pub use revision::{
    AppearanceError, AppearanceField, AppearanceRevision, catalog_fingerprint, load_for_edit, load_preferences,
    load_wallpaper_for_edit,
};
pub use store::{SaveResult, get, load_active_theme, reset};
pub(crate) use themes::THEME_PAGE_LIMIT;
pub use themes::{
    CatalogEdit, ThemeCatalog, ThemeRemoval, ThemeTrial, applied_release, apply_listed_theme, apply_theme,
    apply_theme_result, cycle_background, cycle_background_result, delete_custom_theme, delete_reviewed_theme,
    follow_theme_wallpaper, list_themes, load_identity, preview_background, preview_wallpaper, review_theme_removal,
    save_catalog_checked, save_custom_theme, set_background, set_background_for, theme_catalog,
};
#[cfg(any(test, feature = "test-support"))]
pub mod preview_fixture;
pub use trials::{
    ConnectedTrial, DraftConnection, EditorTrial, LiveEdit, LivePreview, ThemeApplied, TrialWatch, accept_trial,
    apply_named_theme, apply_saved_draft, cancel_trial, connect_draft_trial, connected_trial, current_trial,
    preview_theme,
};
pub use types::{
    APPEARANCE_SCHEMA_VERSION, AccentEdit, AppAppearance, Appearance, AppearanceEdits, AppearanceGetArgs,
    AppearancePaths, AppearancePreferences, AppearanceResetArgs, AppearanceSetArgs, CursorChoices, DraftApplyArgs,
    DraftPreviewArgs, FontChoice, FontChoices, IconChoices, Motion, NoAnimations, PersonalPicture, PhotoEdit, TextSize,
    Theme, ThemeApplyArgs, ThemeCancelArgs, ThemeEntry, ThemeList, ThemeListArgs, ThemePreviewArgs, Wallpaper,
    WallpaperFollowArgs, WallpaperKind, WallpaperNextArgs, WallpaperPinArgs, WallpaperSetArgs,
};
