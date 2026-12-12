// SPDX-License-Identifier: MIT

use super::{AppearanceIdentity, AppearancePaths, WallpaperOrigin, load_preferences};
use crate::error::ActionError;
use crowbar_theme::{ActiveTheme, images};
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::Path;

/// Read the full catalog selection and wallpaper origin with the save path's
/// strict preference checks. The schema-1 action response stays separate.
pub fn load_identity(paths: &AppearancePaths) -> Result<AppearanceIdentity, ActionError> {
    let preferences = load_preferences(paths)?.unwrap_or_default();
    paths.theme_store().identity_for(&preferences).map_err(|e| {
        let message = format!("Cannot read wallpaper: {e}");
        match e.kind() {
            ErrorKind::InvalidData | ErrorKind::UnexpectedEof => ActionError::corrupt_state(message),
            ErrorKind::PermissionDenied => ActionError::permission_denied(message),
            _ => ActionError::io(message),
        }
    })
}

/// Applies the theme `id` from the person's catalog, a built-in one or one of
/// their own, and publishes its background's pixels as the desktop's wallpaper.
///
/// `background` names one of the theme's backgrounds. With none, the theme
/// keeps the background it already shows, or takes its first.
///
/// This is the one way a program applies a theme. An `id` no theme has is
/// refused as a theme not found, and a `background` the theme does not hold
/// as one that is not the theme's, before anything is written. Neither is
/// checked for its form: a caller that takes `id` or `background` from
/// another program and owes it a reply about their form checks that itself.
///
/// The background is decoded to bounded pixels before anything is written, so
/// one that cannot be read leaves the active theme as it was. Then the theme
/// store activates the theme, and last the pixels replace `wallpaper.rgba`
/// under a fresh revision. A theme with no background removes that file.
///
/// `appearance set` names only the three built-in themes and wallpapers, so
/// this takes what it cannot say. It leaves Studio Mode and reduced motion as
/// they are. It does not hold `appearance.lock`, so it neither waits for a
/// settings save in progress nor keeps one out.
pub fn apply_theme(paths: &AppearancePaths, id: &str, background: Option<&str>) -> Result<ActiveTheme, String> {
    let store = paths.theme_store();
    let theme = store.get_theme(id).ok_or("Theme not found.")?;
    let previous = store.load_active();
    let selected = background
        .map(str::to_owned)
        .or_else(|| {
            (previous.theme_id == id)
                .then_some(previous.background)
                .flatten()
                .filter(|bg| theme.backgrounds.contains(bg))
        })
        .or_else(|| theme.backgrounds.first().cloned());
    if selected.as_ref().is_some_and(|bg| !theme.backgrounds.contains(bg)) {
        return Err("This background does not belong to the theme.".into());
    }
    let pixels = if let Some(bg) = selected.as_deref() {
        let path = store
            .resolve_background_path(&theme, Some(bg))
            .ok_or("Theme background is missing.")?;
        Some(images::load(&path)?)
    } else {
        None
    };
    let payload = pixels
        .map(|pixels| {
            let mut revision = [0; 16];
            File::open("/dev/urandom")
                .and_then(|mut f| f.read_exact(&mut revision))
                .map_err(|e| e.to_string())?;
            WallpaperOrigin::Bundled.encode(pixels.width(), pixels.height(), revision, pixels.as_raw())
        })
        .transpose()?;
    let revision = payload
        .as_deref()
        .map(crowbar_theme::wallpaper::decode)
        .transpose()?
        .map(|(info, _)| info.revision);
    let active = store.apply_with_wallpaper(id, selected.as_deref(), None, revision)?;
    if previous.colors != active.colors {
        super::ghostty::reload(paths);
    }
    let path = paths.custom_wallpaper_path();
    if let Some(bytes) = payload {
        replace_wallpaper(&path, &bytes)?;
    } else {
        match std::fs::remove_file(path) {
            Ok(()) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(active)
}

fn replace_wallpaper(path: &Path, bytes: &[u8]) -> Result<(), String> {
    crowbar_fs::write_atomic(
        path,
        bytes,
        crowbar_fs::WriteOptions::private().with_refuse_symlink_ancestors(true),
    )
    .map_err(|e| format!("Failed to write '{}': {e}", path.display()))
}

/// Moves the active theme on to its next background, and from its last back
/// to its first, publishing the pixels as [`apply_theme`] does.
///
/// This is the one way a program cycles the background. An active theme the
/// catalog no longer holds, and one with no backgrounds, are refused before
/// anything is written.
pub fn cycle_background(paths: &AppearancePaths) -> Result<ActiveTheme, String> {
    let store = paths.theme_store();
    let active = store.load_active();
    let theme = store.get_theme(&active.theme_id).ok_or("Active theme is missing.")?;
    if theme.backgrounds.is_empty() {
        return Err("This theme has no backgrounds.".into());
    }
    let next = active
        .background
        .as_ref()
        .and_then(|bg| theme.backgrounds.iter().position(|b| b == bg))
        .map_or(0, |i| (i + 1) % theme.backgrounds.len());
    apply_theme(paths, &theme.id, Some(&theme.backgrounds[next]))
}

/// Delete a personal catalog entry and display its replacement if it is active.
pub fn delete_custom_theme(paths: &AppearancePaths, id: &str) -> Result<(), String> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};

    let store = paths.theme_store();
    let folder = store.user_themes_dir().join(id);
    if !store
        .get_theme(id)
        .is_some_and(|t| !t.builtin && t.root_dir.as_ref() == Some(&folder))
    {
        return Err("Choose an installed custom theme.".into());
    }
    if store.load_active().theme_id != id {
        return store.delete_custom_theme(id);
    }
    crowbar_fs::refuse_symlink_ancestors(&folder).map_err(|e| e.to_string())?;
    let pending = folder.with_file_name(format!(".removing-{id}"));
    let move_folder = |from: &Path, to: &Path| renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE);
    move_folder(&folder, &pending).map_err(|e| format!("Could not set aside the personal theme: {e}"))?;
    let replacement = if store.get_theme(id).is_some() {
        id
    } else {
        "nullkeel-dark"
    };
    if let Err(error) = apply_theme(paths, replacement, None) {
        move_folder(&pending, &folder)
            .map_err(|e| format!("{error} Could not restore the personal theme folder: {e}"))?;
        return Err(error);
    }
    std::fs::remove_dir_all(pending).map_err(|e| format!("Theme switched, but the personal files remain: {e}"))
}
