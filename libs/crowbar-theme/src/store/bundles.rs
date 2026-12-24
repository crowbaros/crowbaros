// SPDX-License-Identifier: MIT
//! Writes the folders of the person's own themes, and of their edits to other themes.

use super::{
    AppearanceLock, DesktopChange, LibraryTheme, ThemeOrigin, ThemeStore, WallpaperEdit,
    backgrounds::is_background_name, revisions::files,
};
use crate::{SCHEMA_VERSION, Theme, artwork, builtin, validate_label, validate_name, validate_slug};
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
const MAX_PICTURE_BYTES: usize = 64 * 1024 * 1024;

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
    validate_name(&theme.name).map_err(refused)?;
    if theme.schema_version != SCHEMA_VERSION {
        return Err(refused("Unsupported theme version."));
    }
    let author = (!theme.author.is_empty()).then_some(theme.author.as_str());
    for text in author.into_iter().chain(theme.credits.as_deref()) {
        validate_label(text).map_err(refused)?;
    }
    if theme.backgrounds.len() > MAX_PICTURES {
        return Err(refused("A theme can hold at most 16 backgrounds."));
    }
    if theme.backgrounds.iter().collect::<BTreeSet<_>>().len() != theme.backgrounds.len()
        || !theme.backgrounds.iter().all(|name| is_background_name(name))
    {
        return Err(refused("A background has an unsupported or repeated filename."));
    }
    Ok(())
}

fn manifest(theme: &Theme) -> io::Result<Vec<u8>> {
    files::json_bytes(theme)
}

impl ThemeStore {
    fn holding_folder(&self) -> io::Result<TempDir> {
        crowbar_fs::refuse_symlink_ancestors(self.config_dir())?;
        crowbar_fs::ensure_dir(self.config_dir(), 0o700)?;
        tempfile::Builder::new()
            .prefix(".theme-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(self.config_dir())
    }

    /// Write a theme beside the library without taking the lock. `pictures` holds the files to
    /// add to its folder, and the theme lists each of them among its backgrounds.
    pub fn stage_theme(
        &self,
        theme: &Theme,
        pictures: impl IntoIterator<Item = io::Result<(String, Vec<u8>)>>,
    ) -> io::Result<StagedTheme> {
        check(theme)?;
        let root = self.holding_folder()?;
        let folder = root.path().join(&theme.id);
        let mut added = Vec::new();
        crowbar_fs::ensure_dir(&folder, 0o700)?;
        for picture in pictures {
            let (name, bytes) = picture?;
            if !theme.backgrounds.contains(&name) || added.contains(&name) {
                return Err(refused("Each added picture must be one of the theme's backgrounds."));
            }
            if bytes.is_empty() || bytes.len() > MAX_PICTURE_BYTES {
                return Err(refused("Choose a picture of at most 64 MiB."));
            }
            if artwork::is_recipe(Path::new(&name)) {
                artwork::Recipe::decode(&bytes).map_err(refused)?;
            }
            files::replace(&folder.join(PICTURES).join(&name), &bytes)?;
            added.push(name);
        }
        files::replace(&folder.join(MANIFEST), &manifest(theme)?)?;
        Ok(StagedTheme {
            root,
            theme: theme.clone(),
            pictures: added,
        })
    }

    /// Bring back a hidden theme as it was.
    pub fn restore_theme(&self, id: &str) -> io::Result<LibraryTheme> {
        let _lock = files::lock(&self.config_dir().join(super::APPEARANCE_LOCK))?;
        let mut decisions = self.decisions()?;
        if !self.library_theme(id).is_some_and(|entry| entry.hidden) || !decisions.restore(id) {
            return Err(refused("This theme is not hidden."));
        }
        self.save_decisions(&decisions)?;
        self.library_theme(id).ok_or_else(stale)
    }

    fn library_entry(&self, id: &str, expected: &str) -> io::Result<LibraryTheme> {
        let entry = self.library_theme(id).ok_or_else(|| refused("Theme not found."))?;
        if entry.theme.version() == expected {
            Ok(entry)
        } else {
            Err(stale())
        }
    }

    /// Take the folder out of the library in one step, then delete it.
    fn remove_bundle(&self, id: &str) -> io::Result<()> {
        let folder = self.bundle(id)?;
        let holding = self.holding_folder()?;
        fs::rename(&folder, holding.path().join(id))?;
        crowbar_fs::sync_parent_dir(&folder)
    }

    fn bundle(&self, id: &str) -> io::Result<PathBuf> {
        let folder = self.user_themes_dir().join(id);
        crowbar_fs::refuse_symlink_ancestors(&folder)?;
        Ok(folder)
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
        let name = theme.name.to_lowercase();
        if current.is_none_or(|entry| entry.theme.name != theme.name)
            && library
                .iter()
                .any(|entry| entry.theme.id != theme.id && entry.theme.name.to_lowercase() == name)
        {
            return Err(taken("A theme with this name already exists. Choose another name."));
        }
        let folder = self.store.bundle(&theme.id)?;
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
        if !self.store.library_entry(id, expected)?.modified {
            return Err(refused("This theme has no changes to reset."));
        }
        self.store.remove_bundle(id)?;
        self.store.library_theme(id).ok_or_else(stale)
    }

    /// Remove a personal theme, or the edits of another theme and then hide it. If the desktop
    /// shows it, the desktop moves to embedded Nullkeel in the same tone first.
    pub fn delete_theme(&mut self, id: &str, expected: &str) -> io::Result<DeletedTheme> {
        let entry = self.store.library_entry(id, expected)?;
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
        let mut desktop_theme = None;
        if self.current().is_theme(&entry.theme) {
            let theme = builtin::nullkeel(self.current().appearance());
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
        if let Some(decisions) = decisions {
            self.store.save_decisions(&decisions)?;
        }
        if personal || entry.modified {
            self.store.remove_bundle(id)?;
        }
        Ok(DeletedTheme {
            hidden: !personal,
            desktop_theme,
        })
    }
}

/// Edit a folder the person may keep other files in. The new pictures come first and the
/// manifest is the one step that changes the theme, so an interruption leaves the old one whole.
fn edit_bundle(folder: &Path, ready: &Path, old: &Theme, new: &Theme, pictures: &[String]) -> io::Result<()> {
    let own = folder.join(PICTURES);
    if pictures.iter().any(|name| own.join(name).symlink_metadata().is_ok()) {
        return Err(taken(
            "The theme already has a picture with this filename. Choose another name.",
        ));
    }
    if !pictures.is_empty() {
        crowbar_fs::ensure_dir(&own, 0o700)?;
        crowbar_fs::refuse_symlink_ancestors(&own)?;
        for name in pictures {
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
