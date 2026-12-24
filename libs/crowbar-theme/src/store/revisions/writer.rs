// SPDX-License-Identifier: MIT

use super::{
    ACTIVE_FILE_NAME, APPEARANCE_LOCK, MAX_JSON_BYTES, SavedAppearance, Source, active_bytes,
    backdrop::{Background, Picture},
    desktop::Desktop,
    earlier, files, invalid, load, parse,
};
use crate::{
    Theme,
    preferences::{AppearancePreferences, Wallpaper},
    store::{ThemeStore, applications},
    wallpaper::{self, Info, Origin},
};
use rustix::fs::{CWD, RenameFlags, renameat_with};
use std::{collections::BTreeMap, fs, io, os::unix::fs::PermissionsExt, path::Path, time::SystemTime};
use tempfile::TempDir;

/// A single writer for the person's appearance and catalog.
pub struct AppearanceLock {
    pub(in crate::store) store: ThemeStore,
    _lock: fs::File,
    from_agent: bool,
    current: SavedAppearance,
    found: Found,
}

enum Found {
    Nothing,
    Saved(Source),
    Unreadable,
}

/// One change of the desktop. What it leaves out stays as it is saved.
#[derive(Default)]
pub struct DesktopChange<'a> {
    pub theme: Option<&'a Theme>,
    pub wallpaper: WallpaperEdit<'a>,
    pub preferences: Option<AppearancePreferences>,
}

/// How a change affects the displayed wallpaper.
#[derive(Clone, Copy, Default)]
pub enum WallpaperEdit<'a> {
    /// Leave the picture on screen.
    #[default]
    Keep,
    /// Show one of the theme's own backgrounds, encoded with [`Origin::Bundled`].
    Background { name: &'a str, pixels: &'a [u8] },
    /// Show the person's own picture, which stays when the theme changes.
    Personal(&'a [u8]),
    /// Show the picture the shell ships for this theme, without saved pixels.
    Builtin,
}

fn encoded(pixels: &[u8]) -> io::Result<(Info, &[u8])> {
    wallpaper::decode(pixels).map_err(invalid)
}

impl AppearanceLock {
    pub(in crate::store) fn acquire(store: &ThemeStore) -> io::Result<Self> {
        let lock = files::lock(&store.config_dir().join(APPEARANCE_LOCK))?;
        let dir = store.appearance_directory();
        let (current, found) = match load(&dir, |saved| saved.desktop.wallpaper.verify(&dir))? {
            Some(loaded) => {
                applications::leave_alone(store, &loaded.opted_out)?;
                (loaded.saved, Found::Saved(loaded.source))
            }
            None => (SavedAppearance::default(), Found::Nothing),
        };
        Ok(Self {
            store: store.clone(),
            _lock: lock,
            from_agent: false,
            current,
            found,
        })
    }

    /// Publish embedded Nullkeel Dark whatever state the saved files are in.
    pub(in crate::store) fn reset(store: &ThemeStore, from_agent: bool) -> io::Result<Self> {
        let lock = files::lock(&store.config_dir().join(APPEARANCE_LOCK))?;
        let dir = store.appearance_directory();
        let (current, found) = match load(&dir, |_| Ok(())) {
            Ok(Some(loaded)) => {
                applications::leave_alone(store, &loaded.opted_out)?;
                (loaded.saved, Found::Saved(loaded.source))
            }
            Ok(None) => (SavedAppearance::default(), Found::Nothing),
            Err(_) => (salvage(store), Found::Unreadable),
        };
        let mut desktop = Desktop::default();
        desktop.preferences.reduced_motion = current.preferences().reduced_motion;
        let previous = matches!(found, Found::Saved(_)).then(|| {
            let mut previous = current.desktop.clone();
            if previous.wallpaper.verify(&dir).is_err() {
                previous.wallpaper.picture = None;
            }
            previous
        });
        let mut writer = Self {
            store: store.clone(),
            _lock: lock,
            from_agent,
            current,
            found,
        };
        writer.save(desktop, previous, None, true)?;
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

    /// Save a change, and keep the desktop it replaces for Undo. Returns false, and saves
    /// nothing, if it would leave the saved desktop as it is. The first choice of an account
    /// is saved even if it is the default.
    pub fn publish(&mut self, change: DesktopChange<'_>) -> io::Result<bool> {
        let current = &self.current;
        let chosen =
            change.theme.is_some() || change.preferences.is_some() || !matches!(change.wallpaper, WallpaperEdit::Keep);
        let mut desktop = current.desktop.clone();
        if let Some(preferences) = change.preferences {
            desktop.preferences = preferences;
        }
        if let Some(theme) = change.theme {
            desktop.theme = theme.into();
            if !current.is_theme(theme) || current.background_for(theme).is_none() {
                let name = current.background_for(theme);
                let first = theme.backgrounds.first().map(String::as_str);
                desktop.wallpaper.choose(name.or(first));
            }
        }
        let pixels = match change.wallpaper {
            WallpaperEdit::Keep => None,
            WallpaperEdit::Builtin => {
                let chosen = desktop
                    .wallpaper
                    .background
                    .as_ref()
                    .map(|chosen| chosen.filename.clone());
                let shipped = |name: &String| Wallpaper::of_background(name).is_some();
                if !chosen.as_ref().is_some_and(shipped)
                    && let Some(name) = self.listed(change.theme).iter().find(|name| shipped(name))
                {
                    desktop.wallpaper.choose(Some(name));
                }
                if let Some(chosen) = &mut desktop.wallpaper.background {
                    chosen.revision = None;
                }
                desktop.wallpaper.picture = None;
                None
            }
            WallpaperEdit::Background { name, pixels } => {
                let (info, rgba) = encoded(pixels)?;
                if info.origin != Origin::Bundled {
                    return Err(invalid("A theme background needs pixels marked as bundled."));
                }
                if !self.listed(change.theme).iter().any(|entry| entry == name) {
                    return Err(io::Error::new(
                        io::ErrorKind::WouldBlock,
                        "The selected background is no longer available.",
                    ));
                }
                let shown = desktop.wallpaper.background.as_ref().is_some_and(|chosen| {
                    chosen.filename == name
                        && desktop.wallpaper.picture.as_ref().is_some_and(|picture| {
                            chosen.revision.as_ref() == Some(&picture.info.revision)
                                && picture.shows(&self.store.appearance_directory(), &info, rgba)
                        })
                });
                (!shown).then(|| {
                    desktop.wallpaper.choose(Some(name));
                    desktop.wallpaper.background = Some(Background {
                        filename: name.to_owned(),
                        revision: Some(info.revision.clone()),
                    });
                    (info, pixels)
                })
            }
            WallpaperEdit::Personal(pixels) => {
                let (info, rgba) = encoded(pixels)?;
                if !info.origin.pinned() {
                    return Err(invalid("A personal picture cannot be marked as bundled."));
                }
                let shown = desktop
                    .wallpaper
                    .picture
                    .as_ref()
                    .is_some_and(|picture| picture.shows(&self.store.appearance_directory(), &info, rgba));
                (!shown).then_some((info, pixels))
            }
        };
        let changed = pixels.is_some() || desktop != current.desktop;
        if !changed && (self.is_saved() || !chosen) {
            return Ok(false);
        }
        let previous = changed.then(|| current.desktop.clone());
        self.save(desktop, previous, pixels, false)?;
        Ok(true)
    }

    /// Return to the desktop before the last change. A second Undo returns to this one.
    pub fn undo(&mut self) -> io::Result<()> {
        let desktop = self
            .current
            .previous
            .clone()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "There is no change to undo."))?;
        desktop.wallpaper.verify(&self.store.appearance_directory())?;
        let previous = Some(self.current.desktop.clone());
        self.save(desktop, previous, None, false)
    }

    fn listed(&self, theme: Option<&Theme>) -> Vec<String> {
        theme.map_or_else(
            || {
                self.store
                    .get_theme(self.current.theme_id())
                    .map_or_else(Vec::new, |theme| theme.backgrounds)
            },
            |theme| theme.backgrounds.clone(),
        )
    }

    /// Whether the file still holds what this writer read or last saved.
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
            Found::Saved(Source::Current(bytes)) => Some(bytes),
            Found::Saved(Source::Earlier(record)) => Some(&record.head),
        };
        if active_bytes(&self.store.appearance_directory())?.as_ref() == expected {
            Ok(())
        } else {
            Err(invalid(
                "The active appearance changed during this edit. Reload before saving.",
            ))
        }
    }

    /// One rename is the only step that changes the desktop. Until then the record before it can
    /// be read, and afterwards only files that no record names are touched.
    fn save(
        &mut self,
        mut desktop: Desktop,
        previous: Option<Desktop>,
        pixels: Option<(Info, &[u8])>,
        reset: bool,
    ) -> io::Result<()> {
        let revision = self
            .current
            .revision
            .checked_add(1)
            .ok_or_else(|| invalid("Appearance revision exhausted."))?;
        self.check_unchanged()?;
        let dir = self.store.appearance_directory();
        crowbar_fs::refuse_symlink_ancestors(&dir)?;
        let mut first = None;
        match &self.found {
            Found::Saved(Source::Current(_)) => (),
            Found::Saved(Source::Earlier(record)) => earlier::keep(&dir, record, &self.current)?,
            Found::Unreadable => {
                earlier::rename_unreadable(&dir)?;
                earlier::set_aside(&dir)?;
            }
            Found::Nothing => first = Some(first_folder(self.store.config_dir())?),
        }
        let work = first.as_ref().map_or(dir.as_path(), TempDir::path);
        if let Some((info, bytes)) = pixels {
            desktop.wallpaper.picture = Some(Picture::stage(work, info, bytes)?);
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
        if bytes.len() as u64 > MAX_JSON_BYTES || parse(work, &bytes)?.saved != next {
            return Err(invalid("The new appearance could not be verified."));
        }
        files::replace(&work.join(ACTIVE_FILE_NAME), &bytes)?;
        if let Some(folder) = first {
            renameat_with(CWD, folder.path(), CWD, &dir, RenameFlags::NOREPLACE)?;
            let _ = folder.keep();
            let _ = crowbar_fs::sync_parent_dir(&dir);
        }
        let _ = earlier::prune(&dir, [&next, &self.current]);
        self.current = next;
        self.found = Found::Saved(Source::Current(bytes));
        Ok(())
    }
}

/// The folder of a first save is built out of sight, so an interruption leaves no part of it.
fn first_folder(config: &Path) -> io::Result<TempDir> {
    tempfile::Builder::new()
        .prefix(".appearance-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(config)
}

/// What a reset can still learn from a damaged file. Without a revision to continue from it
/// starts at the time in seconds, because running programs ignore a revision older than theirs.
fn salvage(store: &ThemeStore) -> SavedAppearance {
    const LARGEST: u64 = 1 << 53;
    let values: BTreeMap<String, serde_json::Value> = active_bytes(&store.appearance_directory())
        .ok()
        .flatten()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let now = || SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    let mut saved = SavedAppearance {
        revision: values
            .get("revision")
            .and_then(serde_json::Value::as_u64)
            .filter(|&revision| revision < LARGEST)
            .unwrap_or_else(|| now().map_or(0, |time| time.as_secs())),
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
