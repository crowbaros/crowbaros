// SPDX-License-Identifier: MIT

use super::{LibraryTheme, Picture, WorkingTheme, check_name, left, pictures::shown_names, renamed};
use crate::{
    ActionError,
    appearance::{
        AppReport, AppearanceChange, AppearancePaths, SaveResult, WallpaperChange, change::apply, revision,
        selection::own_background, store::finish,
    },
};
use crowbar_theme::{Theme, ThemeStore, slugify, store::StagedTheme};
use serde::{Deserialize, Serialize};
use std::{io, path::Path};

/// What `theme delete` did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeDeletion {
    pub id: String,
    /// A shipped or installed theme is hidden and can be restored.
    pub hidden: bool,
    /// The theme the desktop moved to, if it showed the deleted one.
    pub desktop_theme: Option<String>,
    /// The application settings that moved with the desktop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applications: Option<AppReport>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

fn missing() -> ActionError {
    ActionError::invalid_input("Theme not found.")
}

pub(super) fn deleted() -> ActionError {
    ActionError::conflict("This theme was deleted. Restore it before you continue.")
}

fn stale() -> ActionError {
    ActionError::conflict("This theme changed. Open it again before you continue.")
}

/// Open any theme for editing, with its own colors and pictures. The one the desktop has with this
/// theme is selected, or none while the desktop has another wallpaper that this theme leaves alone.
pub fn open_theme(paths: &AppearancePaths, id: &str) -> Result<WorkingTheme, ActionError> {
    let mut theme = read_theme(paths, id)?;
    theme.follow_wallpaper(&paths.theme_store().display_appearance().unwrap_or_default());
    Ok(theme)
}

/// The picture the desktop has with a theme after this save. If another one was chosen there in the
/// meantime, the working copy keeps what it knew, for [`WorkingTheme::follow_wallpaper`] to see.
fn kept_after(store: &ThemeStore, theme: &WorkingTheme, saved: &Theme) -> Option<String> {
    if theme.saved.is_none() && theme.selected.is_some() && !theme.chose_wallpaper() {
        return saved.backgrounds.first().cloned();
    }
    let desktop = store.display_appearance().unwrap_or_default();
    let before = theme.saved.as_ref().and_then(|theme| own_background(&desktop, theme));
    let known = theme.kept.as_deref();
    let kept = if before == known {
        own_background(&desktop, saved)
    } else {
        known
    };
    kept.map(str::to_owned)
}

/// Whether the picture the desktop has after saving this theme came from that save or an earlier one.
fn gives_wallpaper(theme: &WorkingTheme, kept: Option<&str>) -> bool {
    let known = theme.illustrated().is_some() && kept == theme.kept.as_deref();
    kept.is_some()
        && if known {
            theme.kept_by_save
        } else {
            theme.selected.is_some()
        }
}

/// Read a theme with its first picture selected, whatever the desktop shows.
pub(super) fn read_theme(paths: &AppearancePaths, id: &str) -> Result<WorkingTheme, ActionError> {
    let store = paths.theme_store();
    let entry = store.library_theme(id).ok_or_else(missing)?;
    if entry.hidden {
        return Err(deleted());
    }
    let theme = entry.theme;
    let thumbnails = paths.thumbnails();
    let left = left::of(paths, id, theme.credits.as_deref());
    let read = |name: &String| {
        let path = store.resolve_background_path(&theme, Some(name)).ok_or_else(stale)?;
        Picture::from_theme(&thumbnails, &path, name.clone(), left.is_some())
    };
    let pictures = std::thread::scope(|scope| {
        let readers: Vec<_> = theme
            .backgrounds
            .iter()
            .map(|name| scope.spawn(|| read(name)))
            .collect();
        readers
            .into_iter()
            .map(|reader| reader.join().unwrap_or_else(|_| Err(stale())))
            .collect::<Result<_, _>>()
    })?;
    Ok(WorkingTheme {
        pictures,
        left,
        names: theme.backgrounds.iter().cloned().collect(),
        kept: theme.backgrounds.first().cloned(),
        selected: (!theme.backgrounds.is_empty()).then_some(0),
        ..WorkingTheme::colors_of(&theme)
    })
}

/// Save a new theme, or the changes of an open one in its place. The desktop stays as it is. A
/// theme changed elsewhere since it was opened is refused, and the working copy keeps every edit.
pub fn save_theme(paths: &AppearancePaths, theme: &WorkingTheme) -> Result<WorkingTheme, ActionError> {
    save_unless(paths, theme, &|| Ok(()))
}

/// Save a new theme under its own name, or the first free number after it.
pub(super) fn save_numbered(
    paths: &AppearancePaths,
    theme: &WorkingTheme,
    stopped: &dyn Fn() -> Result<(), ActionError>,
) -> Result<WorkingTheme, ActionError> {
    let library = paths.theme_store().library();
    let mut named = theme.clone();
    for number in 2..=1000 {
        let id = check_name(&named.name)?;
        let taken =
            |entry: &LibraryTheme| entry.theme.id == id || entry.theme.name.to_lowercase() == named.name.to_lowercase();
        if !library.iter().any(taken) {
            break;
        }
        named.name = renamed(&theme.name, &number.to_string());
    }
    save_unless(paths, &named, stopped)
}

pub(super) fn save_unless(
    paths: &AppearancePaths,
    theme: &WorkingTheme,
    stopped: &dyn Fn() -> Result<(), ActionError>,
) -> Result<WorkingTheme, ActionError> {
    let store = paths.theme_store();
    let version = theme.version();
    if theme.unchanged() {
        let current = theme.id().and_then(|id| store.library_theme(id));
        return match current {
            Some(entry) if entry.hidden => Err(deleted()),
            Some(entry) if Some(entry.theme.version()) == version => Ok(theme.clone()),
            _ => Err(stale()),
        };
    }
    let (next, pictures) = prepare(&store, theme)?;
    let known = theme.saved.as_ref().map_or_default(|saved| saved.backgrounds.clone());
    let added = pictures
        .iter()
        .filter(|picture| !known.contains(&picture.name))
        .map(|picture| match picture.verified_bytes() {
            Ok(bytes) => Ok((picture.name.clone(), bytes)),
            Err(error) => Err(io::Error::new(io::ErrorKind::WouldBlock, error.message)),
        });
    let staged = StagedTheme::write(&store, &next, added).map_err(revision::store_error)?;
    let mut lock = revision::lock(paths)?;
    let hidden = store.library_theme(&next.id).is_some_and(|entry| entry.hidden);
    if hidden {
        return Err(if version.is_some() {
            deleted()
        } else {
            ActionError::conflict("A deleted theme has this name. Restore it or choose another name.")
        });
    }
    stopped()?;
    let entry = lock
        .save_theme(staged, version.as_deref())
        .map_err(revision::store_error)?;
    let lacks = theme.left().cloned();
    left::keep(paths, &entry.theme.id, lacks.as_deref());
    let pictures = pictures
        .into_iter()
        .map(
            |picture| match store.resolve_background_path(&entry.theme, Some(picture.name())) {
                Some(path) if !known.contains(&picture.name) => picture.kept_at(&path),
                _ => picture,
            },
        )
        .collect();
    let kept = kept_after(&store, theme, &entry.theme);
    Ok(WorkingTheme {
        name: entry.theme.name.clone(),
        pictures,
        selected: theme.selected.map(|at| if theme.puts_first() { 0 } else { at }),
        kept_by_save: gives_wallpaper(theme, kept.as_deref()),
        kept,
        saved: Some(entry.theme),
        left: lacks,
        ..theme.clone()
    })
}

fn prepare(store: &ThemeStore, theme: &WorkingTheme) -> Result<(Theme, Vec<Picture>), ActionError> {
    let name = theme.name.trim();
    if theme.saved.as_ref().is_none_or(|saved| saved.name != name) {
        check_name(name)?;
    }
    let mut pictures: Vec<_> = theme.arranged().into_iter().cloned().collect();
    let mut next = if let Some(saved) = &theme.saved {
        Theme {
            name: name.to_owned(),
            appearance: theme.appearance,
            colors: theme.colors(),
            ..saved.clone()
        }
    } else {
        let present = |name: &&String| pictures.iter().any(|picture| picture.name == **name);
        let mut taken = shown_names(store, &slugify(name));
        taken.extend(theme.names.iter().filter(|name| !present(name)).cloned());
        for picture in &mut pictures {
            picture.name = store
                .background_name(Path::new(&picture.name), None, &taken)
                .map_err(ActionError::invalid_input)?;
            taken.push(picture.name.clone());
        }
        Theme::named(name, theme.appearance, theme.colors()).map_err(ActionError::invalid_input)?
    };
    next.credits = theme.credits();
    next.backgrounds = pictures.iter().map(|picture| picture.name.clone()).collect();
    Ok((next, pictures))
}

/// Save a theme and then show it on the desktop. The save stands even if the desktop could not
/// change, so the second result reports the desktop alone.
pub fn save_and_apply(
    paths: &AppearancePaths,
    theme: &WorkingTheme,
    expected_revision: Option<u64>,
) -> Result<(WorkingTheme, Result<SaveResult, ActionError>), ActionError> {
    let mut saved = save_theme(paths, theme)?;
    let applied = show(paths, &saved, expected_revision);
    if applied.is_ok()
        && let Some(theme) = &saved.saved
    {
        let desktop = paths.theme_store().display_appearance().unwrap_or_default();
        if !desktop.wallpaper_pinned() {
            let kept = own_background(&desktop, theme).map(str::to_owned);
            saved.kept_by_save = gives_wallpaper(&saved, kept.as_deref());
            saved.kept = kept;
        }
    }
    Ok((saved, applied))
}

fn show(
    paths: &AppearancePaths,
    theme: &WorkingTheme,
    expected_revision: Option<u64>,
) -> Result<SaveResult, ActionError> {
    let desktop = paths
        .theme_store()
        .display_appearance()
        .map_err(revision::store_error)?;
    let usual = theme.saved.as_ref().and_then(|theme| own_background(&desktop, theme));
    let chosen = theme
        .wallpaper()
        .filter(|name| !desktop.wallpaper_pinned() && usual != Some(name));
    apply(
        paths,
        &AppearanceChange {
            theme: theme.id().map(str::to_owned),
            wallpaper: chosen.map(|name| WallpaperChange::Background(name.to_owned())),
            expected_revision,
            ..Default::default()
        },
    )
}

/// Bring back a shipped or installed theme as it was before the person's edits.
pub fn reset_theme(paths: &AppearancePaths, id: &str, expected_version: &str) -> Result<LibraryTheme, ActionError> {
    revision::lock(paths)?
        .reset_theme(id, expected_version)
        .map_err(revision::store_error)
}

/// Remove a personal theme, or hide a shipped or installed one until [`restore_theme`]. A desktop
/// that shows it moves to another theme in the same tone, Nullkeel if it is listed.
pub fn delete_theme(paths: &AppearancePaths, id: &str, expected_version: &str) -> Result<ThemeDeletion, ActionError> {
    let mut lock = revision::lock(paths)?;
    let deleted = lock.delete_theme(id, expected_version).map_err(revision::store_error)?;
    left::keep(paths, id, None);
    let desktop = deleted
        .desktop_theme
        .is_some()
        .then(|| finish(paths, lock, None, true, false));
    Ok(ThemeDeletion {
        id: id.to_owned(),
        hidden: deleted.hidden,
        desktop_theme: deleted.desktop_theme,
        applications: desktop.as_ref().map(|saved| saved.applications),
        warnings: desktop.and_then(|saved| saved.theme_sync_warning).into_iter().collect(),
    })
}

/// List a deleted shipped or installed theme again.
pub fn restore_theme(paths: &AppearancePaths, id: &str) -> Result<LibraryTheme, ActionError> {
    paths.theme_store().restore_theme(id).map_err(revision::store_error)
}
