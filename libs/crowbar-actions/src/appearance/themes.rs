// SPDX-License-Identifier: MIT

use super::types::AppearancePaths;
use crowbar_theme::{ActiveTheme, images};

/// Applies the theme `id` from the person's catalog, a built-in one or one of
/// their own, and publishes its background's pixels as the desktop's wallpaper.
///
/// `background` names one of the theme's backgrounds. With none, the theme
/// keeps the background it already shows, or takes its first.
///
/// This is the one way a program applies a theme. It does for `paths` exactly
/// what `crowbar_theme::images::apply` does for their store, and checks
/// nothing of its own: an `id` no theme has is refused as a theme not found,
/// and a `background` the theme does not hold as one that is not the theme's,
/// before anything is written. A caller that takes `id` or `background` from
/// another program and owes it a reply about their form checks that itself.
///
/// `appearance set` names only the three built-in themes and wallpapers, so
/// this takes what it cannot say. It leaves Studio Mode and reduced motion as
/// they are. It does not hold `appearance.lock`, so it neither waits for a
/// settings save in progress nor keeps one out.
#[expect(
    clippy::disallowed_methods,
    reason = "the one entry point, which every other crate must call instead"
)]
pub fn apply_theme(paths: &AppearancePaths, id: &str, background: Option<&str>) -> Result<ActiveTheme, String> {
    images::apply(&paths.theme_store(), id, background)
}

/// Moves the active theme on to its next background, and from its last back
/// to its first, publishing the pixels as [`apply_theme`] does.
///
/// This is the one way a program cycles the background. It does for `paths`
/// exactly what `crowbar_theme::images::cycle` does for their store.
#[expect(
    clippy::disallowed_methods,
    reason = "the one entry point, which every other crate must call instead"
)]
pub fn cycle_background(paths: &AppearancePaths) -> Result<ActiveTheme, String> {
    images::cycle(&paths.theme_store())
}
