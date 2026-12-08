// SPDX-License-Identifier: MIT

use super::types::AppearancePaths;
use crowbar_theme::{ActiveTheme, images, validate_filename, validate_slug};

/// Applies the theme `id` from the person's catalog, a built-in one or one of
/// their own, and publishes its background's pixels as the desktop's wallpaper.
///
/// `background` names one of the theme's backgrounds. With none, the theme
/// keeps the background it already shows, or takes its first. `id` must be a
/// theme ID and `background` a plain file name: a path is refused before
/// anything is read.
///
/// `appearance set` names only the three built-in themes and wallpapers, so
/// this takes what it cannot say. It leaves Studio Mode and reduced motion as
/// they are. It does not hold `appearance.lock`, so it neither waits for a
/// settings save in progress nor keeps one out.
pub fn apply_theme(paths: &AppearancePaths, id: &str, background: Option<&str>) -> Result<ActiveTheme, String> {
    validate_slug(id)?;
    if let Some(background) = background {
        validate_filename(background)?;
    }
    images::apply(&paths.theme_store(), id, background)
}

/// Moves the active theme on to its next background, and from its last back
/// to its first, publishing the pixels as [`apply_theme`] does.
pub fn cycle_background(paths: &AppearancePaths) -> Result<ActiveTheme, String> {
    images::cycle(&paths.theme_store())
}
