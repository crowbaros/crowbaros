// SPDX-License-Identifier: MIT
//! Writes the folders of the person's own themes, and of their edits to other themes.

use super::{
    AppearanceLock, DesktopChange, LibraryTheme, ThemeOrigin, ThemeStore, WallpaperEdit,
    backgrounds::is_background_name, library::read_theme, read_bundle_file, revisions::files,
};
use crate::{
    Appearance, SCHEMA_VERSION, Theme, artwork, builtin, validate_filename, validate_label, validate_name,
    validate_slug,
};
use rustix::fs::{CWD, RenameFlags, renameat_with};
use std::{
    collections::BTreeSet,
    fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};
use tempfile::TempDir;

const MANIFEST: &str = "theme.json";
const PICTURES: &str = "backgrounds";
const MAX_PICTURES: usize = 16;
const MAX_PICTURE_BYTES: u64 = 64 * 1024 * 1024;

/// A theme and its new pictures on disk, but not yet in the library.
pub struct StagedTheme {
    root: TempDir,
    theme: Theme,
    pictures: Vec<String>,
}

/// What deleting a theme did beyond removing it from the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeletedTheme {
    /// A shipped or installed theme is hidden, and can be restored.
    pub hidden: bool,
    /// The theme the desktop moved to, if it showed the deleted one.
    pub desktop_theme: Option<String>,
}

/// The theme a desktop in this tone moves to when the one it shows is deleted: embedded Nullkeel, or
/// another embedded theme if the person hid it, so that the library lists what the desktop shows.
pub fn theme_after(library: &[LibraryTheme], deleted: &str, tone: Appearance) -> Theme {
    let listed =
        |theme: &Theme| theme.id != deleted && library.iter().any(|entry| !entry.hidden && entry.theme.id == theme.id);
    let usual = [builtin::nullkeel(tone)].into_iter();
    let same = builtin::builtin_themes()
        .into_iter()
        .filter(|theme| theme.appearance == tone);
    usual
        .chain(same)
        .chain(builtin::builtin_themes())
        .find(listed)
        .unwrap_or_else(|| builtin::nullkeel(tone))
}

fn refused(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

fn stale() -> io::Error {
    io::Error::new(
        io::ErrorKind::WouldBlock,
        "This theme changed. Open it again before you continue.",
    )
}

fn taken(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::AlreadyExists, message)
}

fn check(theme: &Theme) -> io::Result<()> {
    validate_slug(&theme.id).map_err(refused)?;
    if theme.schema_version != SCHEMA_VERSION {
        return Err(refused("Unsupported theme version."));
    }
    if theme.backgrounds.len() > MAX_PICTURES {
        return Err(refused("A theme can hold at most 16 backgrounds."));
    }
    if theme.backgrounds.iter().collect::<BTreeSet<_>>().len() != theme.backgrounds.len()
        || theme.backgrounds.iter().any(|name| validate_filename(name).is_err())
    {
        return Err(refused("A background has an unsafe or repeated filename."));
    }
    Ok(())
}

fn check_introduced(theme: &Theme, current: Option<&Theme>) -> io::Result<()> {
    if current.is_none_or(|old| old.name != theme.name) {
        validate_name(&theme.name).map_err(refused)?;
    }
    if !theme.author.is_empty() && current.is_none_or(|old| old.author != theme.author) {
        validate_label(&theme.author).map_err(refused)?;
    }
    if let Some(credits) = &theme.credits {
        validate_label(credits).map_err(refused)?;
    }
    let listed = |name| current.is_some_and(|old| old.backgrounds.contains(name));
    if theme
        .backgrounds
        .iter()
        .all(|name| listed(name) || is_background_name(name))
    {
        Ok(())
    } else {
        Err(refused("A background has an unsupported filename."))
    }
}

fn manifest(theme: &Theme) -> io::Result<Vec<u8>> {
    files::json_bytes(theme)
}

fn holding_folder(store: &ThemeStore) -> io::Result<TempDir> {
    crowbar_fs::refuse_symlink_ancestors(store.config_dir())?;
    crowbar_fs::ensure_dir(store.config_dir(), 0o700)?;
    tempfile::Builder::new()
        .prefix(".theme-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(store.config_dir())
}

fn bundle(store: &ThemeStore, id: &str) -> io::Result<PathBuf> {
    let folder = store.user_themes_dir().join(id);
    crowbar_fs::refuse_symlink_ancestors(&folder)?;
    Ok(folder)
}

fn remove_bundle(store: &ThemeStore, id: &str) -> io::Result<()> {
    let folder = bundle(store, id)?;
    let holding = holding_folder(store)?;
    fs::rename(&folder, holding.path().join(id))?;
    crowbar_fs::sync_parent_dir(&folder)
}

fn expected_entry(store: &ThemeStore, id: &str, expected: &str) -> io::Result<LibraryTheme> {
    let entry = store.library_theme(id).ok_or_else(|| refused("Theme not found."))?;
    if entry.theme.version() == expected {
        Ok(entry)
    } else {
        Err(stale())
    }
}

impl StagedTheme {
    /// Write a theme beside the library without taking the lock. `pictures` holds the files to
    /// add to its folder, and the theme lists each of them among its backgrounds.
    pub fn write(
        store: &ThemeStore,
        theme: &Theme,
        pictures: impl IntoIterator<Item = io::Result<(String, Vec<u8>)>>,
    ) -> io::Result<Self> {
        check(theme)?;
        let root = holding_folder(store)?;
        let folder = root.path().join(&theme.id);
        let mut added = Vec::new();
        crowbar_fs::ensure_dir(&folder, 0o700)?;
        for picture in pictures {
            let (name, bytes) = picture?;
            if !theme.backgrounds.contains(&name) || added.contains(&name) {
                return Err(refused("Each added picture must be one of the theme's backgrounds."));
            }
            if bytes.is_empty() || bytes.len() as u64 > MAX_PICTURE_BYTES {
                return Err(refused("Choose a picture of at most 64 MiB."));
            }
            if artwork::is_recipe(Path::new(&name)) {
                artwork::Recipe::decode(&bytes).map_err(refused)?;
            }
            files::replace(&folder.join(PICTURES).join(&name), &bytes)?;
            added.push(name);
        }
        files::replace(&folder.join(MANIFEST), &manifest(theme)?)?;
        if read_theme(folder, &theme.id).is_none_or(|written| written.version() != theme.version()) {
            return Err(refused("This theme could not be saved as a readable file."));
        }
        Ok(Self {
            root,
            theme: theme.clone(),
            pictures: added,
        })
    }
}

impl AppearanceLock {
    /// Put a staged theme in the library. `expected` is the version it was edited from, or none
    /// for a new theme. A shipped or installed theme keeps its files, with these over them.
    /// The desktop stays as it is until the theme is applied.
    pub fn save_theme(&mut self, staged: StagedTheme, expected: Option<&str>) -> io::Result<LibraryTheme> {
        let StagedTheme { root, theme, pictures } = staged;
        let library = self.store.library();
        let current = library.iter().find(|entry| entry.theme.id == theme.id);
        match (current, expected) {
            (None, None) => (),
            (Some(_), None) => return Err(taken("A theme with this name already exists. Choose another name.")),
            (Some(entry), Some(version)) if entry.theme.version() == version => (),
            _ => return Err(stale()),
        }
        check_introduced(&theme, current.map(|entry| &entry.theme))?;
        let name = theme.name.to_lowercase();
        if current.is_none_or(|entry| entry.theme.name != theme.name)
            && library
                .iter()
                .any(|entry| entry.theme.id != theme.id && entry.theme.name.to_lowercase() == name)
        {
            return Err(taken("A theme with this name already exists. Choose another name."));
        }
        let folder = bundle(&self.store, &theme.id)?;
        let placed = Theme {
            root_dir: Some(folder.clone()),
            builtin: false,
            original: current.and_then(|entry| {
                let own = entry.modified || entry.origin == ThemeOrigin::Personal;
                if own {
                    entry.theme.original.clone()
                } else {
                    entry.theme.root_dir.clone()
                }
            }),
            ..theme.clone()
        };
        let known = |name: &String| {
            pictures.contains(name)
                || current.is_some_and(|entry| entry.theme.backgrounds.contains(name))
                || self.store.resolve_background_path(&placed, Some(name)).is_some()
        };
        if !theme.backgrounds.iter().all(known) {
            return Err(refused("One of the theme's backgrounds is missing."));
        }
        let ready = root.path().join(&theme.id);
        match current {
            Some(entry) if entry.theme.root_dir.as_ref() == Some(&folder) => {
                edit_bundle(&folder, &ready, &entry.theme, &theme, &pictures)?;
            }
            _ => {
                crowbar_fs::ensure_dir(&self.store.user_themes_dir(), 0o700)?;
                match renameat_with(CWD, &ready, CWD, &folder, RenameFlags::NOREPLACE) {
                    Err(rustix::io::Errno::EXIST) => {
                        return Err(taken(
                            "The folder for this theme holds other files. Move it and try again.",
                        ));
                    }
                    result => result?,
                }
                crowbar_fs::sync_parent_dir(&folder)?;
            }
        }
        self.store
            .library_theme(&theme.id)
            .filter(|entry| entry.theme.version() == theme.version())
            .ok_or_else(stale)
    }

    /// Remove the person's edits of a shipped or installed theme.
    pub fn reset_theme(&mut self, id: &str, expected: &str) -> io::Result<LibraryTheme> {
        if !expected_entry(&self.store, id, expected)?.modified {
            return Err(refused("This theme has no changes to reset."));
        }
        remove_bundle(&self.store, id)?;
        self.store.library_theme(id).ok_or_else(stale)
    }

    /// Remove a personal theme, or the edits of another theme and then hide it. If the desktop
    /// shows it, the desktop then moves to [`theme_after`].
    pub fn delete_theme(&mut self, id: &str, expected: &str) -> io::Result<DeletedTheme> {
        let entry = expected_entry(&self.store, id, expected)?;
        if entry.hidden {
            return Err(refused("This theme is already deleted."));
        }
        let personal = entry.origin == ThemeOrigin::Personal;
        let decisions = match self.store.decisions() {
            Ok(mut decisions) => {
                let changed = if personal {
                    decisions.forget(id)
                } else {
                    decisions.hide(id)?
                };
                changed.then_some(decisions)
            }
            Err(_) if personal => None,
            Err(error) => return Err(error),
        };
        if let Some(decisions) = decisions {
            self.store.save_decisions(&decisions)?;
        }
        if personal || entry.modified {
            remove_bundle(&self.store, id)?;
        }
        let mut desktop_theme = None;
        if self.current().is_theme(&entry.theme) {
            let theme = theme_after(&self.store.library(), id, self.current().appearance());
            let wallpaper = if self.current().wallpaper_pinned() {
                WallpaperEdit::Keep
            } else {
                WallpaperEdit::Builtin
            };
            let changed = self.publish(DesktopChange {
                theme: Some(&theme),
                wallpaper,
                preferences: None,
            })?;
            desktop_theme = changed.then_some(theme.id);
        }
        Ok(DeletedTheme {
            hidden: !personal,
            desktop_theme,
        })
    }
}

fn edit_bundle(folder: &Path, ready: &Path, old: &Theme, new: &Theme, pictures: &[String]) -> io::Result<()> {
    let own = folder.join(PICTURES);
    let mut missing = Vec::new();
    for name in pictures {
        let read = |root: &Path| read_bundle_file(root, Path::new(name), MAX_PICTURE_BYTES).ok();
        if own.join(name).symlink_metadata().is_err() {
            missing.push(name);
        } else if read(&own).is_none() || read(&own) != read(&ready.join(PICTURES)) {
            return Err(taken(
                "The theme already has a picture with this filename. Choose another name.",
            ));
        }
    }
    if !missing.is_empty() {
        crowbar_fs::ensure_dir(&own, 0o700)?;
        crowbar_fs::refuse_symlink_ancestors(&own)?;
        for name in missing {
            renameat_with(
                CWD,
                ready.join(PICTURES).join(name),
                CWD,
                own.join(name),
                RenameFlags::NOREPLACE,
            )?;
        }
        fs::File::open(&own)?.sync_all()?;
    }
    files::replace(&folder.join(MANIFEST), &manifest(new)?)?;
    if crowbar_fs::refuse_symlink_ancestors(&own).is_ok() {
        for name in old.backgrounds.iter().filter(|name| !new.backgrounds.contains(name)) {
            let _ = fs::remove_file(own.join(name));
        }
    }
    Ok(())
}
