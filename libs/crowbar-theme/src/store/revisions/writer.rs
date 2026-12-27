// SPDX-License-Identifier: MIT

use super::{
    ACTIVE_FILE_NAME, APPEARANCE_LOCK, MAX_JSON_BYTES, REVISION_LIMIT, Record, SavedAppearance, active_bytes,
    backdrop::{self, NewPixels, SavedWallpaper},
    desktop::Desktop,
    files, invalid, load, parse,
};
use crate::{
    Theme,
    preferences::AppearancePreferences,
    store::ThemeStore,
    wallpaper::{Plain, SetupEdits, Source},
};
use rustix::{
    fs::{CWD, RenameFlags, renameat_with},
    io::Errno,
};
use std::{collections::BTreeMap, fs, io, os::unix::fs::PermissionsExt, path::Path, time::SystemTime};
use tempfile::TempDir;

const UNREADABLE_FILE_NAME: &str = "active.unreadable.json";

/// A single writer for the person's appearance and catalog.
pub struct AppearanceLock {
    pub(in crate::store) store: ThemeStore,
    _lock: fs::File,
    from_agent: bool,
    current: SavedAppearance,
    replaced: Option<SavedAppearance>,
    found: Found,
}

enum Found {
    Nothing,
    Outdated(Vec<u8>),
    Saved(Vec<u8>),
    Unreadable,
}

fn opened(record: Option<Record>) -> (SavedAppearance, Found) {
    match record {
        None => (SavedAppearance::default(), Found::Nothing),
        Some((bytes, None)) => (SavedAppearance::default(), Found::Outdated(bytes)),
        Some((bytes, Some(saved))) => (saved, Found::Saved(bytes)),
    }
}

/// One change of the desktop and the lock screen. What it leaves out stays as it is saved.
#[derive(Default)]
pub struct DesktopChange<'a> {
    pub theme: Option<&'a Theme>,
    pub wallpaper: WallpaperEdit<'a>,
    /// How the wallpaper is shown, after `wallpaper` and with the last word on whether it stays.
    pub setup: SetupEdits,
    pub preferences: Option<AppearancePreferences>,
    /// The lock screen's own wallpaper. It comes after everything this change does to the desktop, so
    /// a copy of the desktop is a copy of what this change leaves there.
    pub lock: LockEdit<'a>,
    /// How the lock screen's own wallpaper is shown, after `lock`. A lock screen that follows the
    /// desktop first gets its own copy, as with [`LockEdit::Own`]. `keep` has no meaning here, because
    /// that wallpaper always stays.
    pub lock_setup: SetupEdits,
}

/// How a change affects the displayed wallpaper.
#[derive(Clone, Copy, Default)]
pub enum WallpaperEdit<'a> {
    /// Leave the picture on screen.
    #[default]
    Keep,
    /// Show one of the theme's own backgrounds, encoded with [`Origin::Bundled`](crate::wallpaper::Origin::Bundled),
    /// and follow the theme again.
    Background { name: &'a str, pixels: &'a [u8] },
    /// Show the person's own picture, which stays when the theme changes.
    Personal(&'a [u8]),
    /// Show a picture of any theme or of the person's. Whether it stays is left as it is.
    Picture { source: &'a Source, pixels: &'a [u8] },
    /// Show the theme's colors without a picture. Whether they stay is left as it is.
    Plain(Plain),
    /// Show the picture the shell ships for this theme, without saved pixels.
    Builtin,
}

/// How a change affects the wallpaper of the lock screen. A lock screen that followed the desktop
/// starts from a copy of what the desktop shows, so it keeps the desktop's fit, dimming and tint.
#[derive(Clone, Copy, Default)]
pub enum LockEdit<'a> {
    /// Leave the lock screen as it is.
    #[default]
    Keep,
    /// Show what the desktop shows, now and after each change of the desktop.
    FollowDesktop,
    /// Stop following the desktop without a visible change. A lock screen with its own wallpaper
    /// keeps it.
    Own,
    /// Show the person's own picture, without a record of where it came from.
    Personal(&'a [u8]),
    /// Show a picture of any theme or of the person's.
    Picture { source: &'a Source, pixels: &'a [u8] },
    /// Show the applied theme's colors without a picture, and keep them when the theme changes.
    Plain(Plain),
}

impl AppearanceLock {
    pub(in crate::store) fn acquire(store: &ThemeStore) -> io::Result<Self> {
        let lock = files::lock(&store.config_dir().join(APPEARANCE_LOCK))?;
        let dir = store.appearance_directory();
        let (current, found) = opened(load(&dir, |saved| saved.desktop.wallpaper.verify(&dir))?);
        Ok(Self {
            store: store.clone(),
            _lock: lock,
            from_agent: false,
            current,
            replaced: None,
            found,
        })
    }

    pub(in crate::store) fn reset(store: &ThemeStore, from_agent: bool) -> io::Result<Self> {
        let lock = files::lock(&store.config_dir().join(APPEARANCE_LOCK))?;
        let dir = store.appearance_directory();
        let (current, found) = load(&dir, |_| Ok(())).map_or_else(|_| (salvage(store), Found::Unreadable), opened);
        let mut desktop = Desktop::default();
        desktop.preferences.reduced_motion = current.preferences().reduced_motion;
        let replaced = matches!(found, Found::Saved(_)).then_some(&current.desktop);
        let mut previous = if replaced == Some(&desktop) {
            current.previous.clone()
        } else {
            replaced.cloned()
        };
        if let Some(previous) = &mut previous
            && previous.wallpaper.verify(&dir).is_err()
        {
            previous.wallpaper.picture = None;
        }
        let mut writer = Self {
            store: store.clone(),
            _lock: lock,
            from_agent,
            current,
            replaced: None,
            found,
        };
        writer.save(desktop, previous, &[], true)?;
        Ok(writer)
    }

    /// Label edits requested by an Agent thread without recording its identity.
    pub fn with_agent_source(mut self, from_agent: bool) -> Self {
        self.from_agent = from_agent;
        self
    }

    pub fn current(&self) -> &SavedAppearance {
        &self.current
    }

    /// What the last save of this writer replaced. None before it saves, and after a reset that
    /// could not read the record.
    pub fn replaced(&self) -> Option<&SavedAppearance> {
        self.replaced.as_ref()
    }

    /// Save a change, and keep the desktop it replaces for Undo. Returns false, and saves
    /// nothing, if it would leave the saved desktop as it is. The first choice of an account
    /// is saved even if it is the default.
    pub fn publish(&mut self, change: DesktopChange<'_>) -> io::Result<bool> {
        let current = &self.current;
        let chosen = change.theme.is_some()
            || change.preferences.is_some()
            || !change.setup.is_empty()
            || !matches!(change.wallpaper, WallpaperEdit::Keep)
            || !change.lock_setup.is_empty()
            || !matches!(change.lock, LockEdit::Keep);
        let mut desktop = current.desktop.clone();
        let keep = desktop.wallpaper.setup.keep || change.setup.keep == Some(true);
        if let Some(preferences) = change.preferences {
            desktop.preferences = preferences;
        }
        if let Some(theme) = change.theme {
            let shown = desktop.wallpaper.builtin;
            if keep {
                let colors = desktop.display_colors();
                desktop.wallpaper.setup.keep = true;
                desktop.wallpaper.settle(&colors);
            }
            if !current.is_theme(theme) {
                let left = current.identity(&self.store);
                desktop
                    .wallpaper
                    .leave_theme(current.theme_id(), left.selected_background());
            }
            desktop.theme = theme.into();
            if !current.is_theme(theme) || current.background_for(theme).is_none() {
                let name = current.background_for(theme);
                let first = theme.backgrounds.first().map(String::as_str);
                desktop.wallpaper.choose(name.or(first));
                if keep {
                    desktop.wallpaper.builtin = shown;
                }
            }
            if matches!(change.wallpaper, WallpaperEdit::Keep) {
                desktop.wallpaper.join_theme(theme);
            }
        }
        let listed = change.theme.map_or_else(
            || {
                self.store
                    .get_theme(current.theme_id())
                    .map_or_default(|theme| theme.backgrounds)
            },
            |theme| theme.backgrounds.clone(),
        );
        let dir = self.store.appearance_directory();
        let pixels = match change.wallpaper {
            WallpaperEdit::Keep => None,
            WallpaperEdit::Builtin => {
                desktop.wallpaper.show_builtin(&listed);
                desktop.wallpaper.setup.keep = false;
                None
            }
            WallpaperEdit::Background { name, pixels } => {
                desktop.wallpaper.setup.keep = false;
                desktop.wallpaper.show_background(&dir, &listed, name, pixels)?
            }
            WallpaperEdit::Personal(pixels) => {
                desktop.wallpaper.setup.keep = true;
                desktop.wallpaper.show_picture(&dir, None, pixels)?
            }
            WallpaperEdit::Picture { source, pixels } => match source {
                Source::Theme { id, file } if *id == desktop.theme.id && listed.contains(file) => {
                    desktop.wallpaper.show_background(&dir, &listed, file, pixels)?
                }
                _ => desktop.wallpaper.show_picture(&dir, Some(source), pixels)?,
            },
            WallpaperEdit::Plain(kind) => {
                desktop.wallpaper.show_plain(kind);
                None
            }
        };
        change.setup.apply(&mut desktop.wallpaper.setup);
        let shown = desktop.display_colors();
        desktop.wallpaper.settle(&shown);
        let lock_pixels = self.change_lock_screen(&mut desktop, change.lock, change.lock_setup)?;
        let pixels: Vec<_> = [pixels, lock_pixels].into_iter().flatten().collect();
        let changed = !pixels.is_empty() || desktop != current.desktop;
        if !changed && (self.is_saved() || !chosen) {
            return Ok(false);
        }
        let previous = changed.then(|| current.desktop.clone());
        self.save(desktop, previous, &pixels, false)?;
        Ok(true)
    }

    fn change_lock_screen<'a>(
        &self,
        desktop: &mut Desktop,
        edit: LockEdit<'a>,
        setup: SetupEdits,
    ) -> io::Result<Option<NewPixels<'a>>> {
        if matches!(edit, LockEdit::FollowDesktop) {
            desktop.lock_wallpaper = None;
        }
        let setup = SetupEdits { keep: None, ..setup };
        if matches!(edit, LockEdit::Keep | LockEdit::FollowDesktop) && setup.is_empty() {
            return Ok(None);
        }
        let mut own = desktop
            .lock_wallpaper
            .take()
            .unwrap_or_else(|| self.copy_of_desktop(desktop));
        let dir = self.store.appearance_directory();
        let pixels = match edit {
            LockEdit::Keep | LockEdit::FollowDesktop | LockEdit::Own => None,
            LockEdit::Personal(pixels) => own.show_picture(&dir, None, pixels)?,
            LockEdit::Picture { source, pixels } => own.show_picture(&dir, Some(source), pixels)?,
            LockEdit::Plain(kind) => {
                own.show_plain(kind);
                None
            }
        };
        setup.apply(&mut own.setup);
        own.setup.keep = true;
        own.settle(&desktop.display_colors());
        desktop.lock_wallpaper = Some(own);
        Ok(pixels)
    }

    fn copy_of_desktop(&self, desktop: &Desktop) -> SavedWallpaper {
        let shown = SavedAppearance {
            revision: self.current.revision + 1,
            desktop: desktop.clone(),
            ..self.current.clone()
        }
        .identity(&self.store);
        desktop
            .wallpaper
            .own_copy(&desktop.theme.id, shown.selected_background())
    }

    /// Return to the desktop before the last change. A second Undo returns to this one.
    pub fn undo(&mut self) -> io::Result<()> {
        let SavedAppearance { desktop, previous, .. } = self
            .current
            .undone()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "There is no change to undo."))?;
        desktop.wallpaper.verify(&self.store.appearance_directory())?;
        self.save(desktop, previous, &[], false)
    }

    pub(in crate::store) fn is_committed(&self) -> bool {
        self.is_saved() && self.check_unchanged().is_ok()
    }

    fn is_saved(&self) -> bool {
        matches!(self.found, Found::Saved(_))
    }

    fn check_unchanged(&self) -> io::Result<()> {
        let expected = match &self.found {
            Found::Unreadable => return Ok(()),
            Found::Nothing => None,
            Found::Outdated(bytes) | Found::Saved(bytes) => Some(bytes),
        };
        if active_bytes(&self.store.appearance_directory())?.as_ref() == expected {
            Ok(())
        } else {
            Err(invalid(
                "The active appearance changed during this edit. Reload before saving.",
            ))
        }
    }

    fn save(
        &mut self,
        desktop: Desktop,
        previous: Option<Desktop>,
        pixels: &[NewPixels<'_>],
        reset: bool,
    ) -> io::Result<()> {
        let revision = match self.current.revision + 1 {
            next if next < REVISION_LIMIT => next,
            _ if reset => restarted_revision(),
            _ => {
                return Err(invalid(
                    "Appearance revision exhausted. Reset the appearance to continue.",
                ));
            }
        };
        self.check_unchanged()?;
        let dir = self.store.appearance_directory();
        crowbar_fs::refuse_symlink_ancestors(&dir)?;
        let mut first = None;
        match &self.found {
            Found::Outdated(_) | Found::Saved(_) => (),
            Found::Unreadable => set_aside(&dir)?,
            Found::Nothing => first = Some(first_folder(self.store.config_dir())?),
        }
        let work = first.as_ref().map_or(dir.as_path(), TempDir::path);
        for (picture, bytes) in pixels {
            picture.write(work, bytes)?;
        }
        let mut next = SavedAppearance {
            revision,
            last_reset: if reset { revision } else { self.current.last_reset },
            from_agent: self.from_agent,
            desktop,
            previous,
            backgrounds: self.current.backgrounds.clone(),
            recent: self.current.recent.clone(),
            ..SavedAppearance::default()
        };
        next.note_choice();
        let bytes = files::json_bytes(&next)?;
        if bytes.len() as u64 > MAX_JSON_BYTES || parse(&bytes)?.as_ref() != Some(&next) {
            return Err(invalid("The new appearance could not be verified."));
        }
        files::replace(&work.join(ACTIVE_FILE_NAME), &bytes)?;
        if let Some(folder) = first {
            renameat_with(CWD, folder.path(), CWD, &dir, RenameFlags::NOREPLACE)?;
            let _ = folder.keep();
            let _ = crowbar_fs::sync_parent_dir(&dir);
        }
        let _ = backdrop::prune(&dir, &[next.pictures(), self.current.pictures()].concat());
        let replaced = std::mem::replace(&mut self.current, next);
        self.replaced = (!matches!(self.found, Found::Unreadable)).then_some(replaced);
        self.found = Found::Saved(bytes);
        Ok(())
    }
}

fn first_folder(config: &Path) -> io::Result<TempDir> {
    tempfile::Builder::new()
        .prefix(".appearance-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(config)
}

fn set_aside(dir: &Path) -> io::Result<()> {
    let (active, aside) = (dir.join(ACTIVE_FILE_NAME), dir.join(UNREADABLE_FILE_NAME));
    match renameat_with(CWD, &active, CWD, &aside, RenameFlags::NOREPLACE) {
        Err(Errno::NOENT) => Ok(()),
        Err(Errno::EXIST) if aside.symlink_metadata()?.is_dir() => {
            let kept = tempfile::Builder::new()
                .prefix("active.unreadable-")
                .tempdir_in(dir)?
                .keep();
            fs::rename(&aside, kept)?;
            fs::rename(active, aside)
        }
        Err(Errno::EXIST) => Ok(renameat_with(CWD, active, CWD, aside, RenameFlags::EXCHANGE)?),
        result => Ok(result?),
    }
}

fn restarted_revision() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(1, |time| time.as_secs().clamp(1, REVISION_LIMIT - 1))
}

fn salvage(store: &ThemeStore) -> SavedAppearance {
    let values: BTreeMap<String, serde_json::Value> = active_bytes(&store.appearance_directory())
        .ok()
        .flatten()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let mut saved = SavedAppearance {
        revision: values
            .get("revision")
            .and_then(serde_json::Value::as_u64)
            .map_or(REVISION_LIMIT, |revision| revision.min(REVISION_LIMIT)),
        ..SavedAppearance::default()
    };
    if let Some(reduced) = values
        .get("desktop")
        .and_then(|desktop| desktop.pointer("/preferences/reduced_motion")?.as_bool())
    {
        saved.desktop.preferences.reduced_motion = reduced;
    }
    saved
}
