// SPDX-License-Identifier: MIT
//! The saved desktop, the choices on their way to it, and what the page shows of both.

mod choice;
mod look;
mod queue;
#[cfg(test)]
mod tests;

pub(super) use look::{Picture, origin};

use crowbar_actions::{
    ActionError,
    appearance::{AppearanceChange, AppearancePaths, AppearancePreferences, AppearanceRevision, SaveResult},
};
use crowbar_theme::{
    Theme, ThemeColors,
    store::{LibraryTheme, SavedAppearance},
    wallpaper::Status,
};
use queue::{Queue, Reason};
use std::{collections::BTreeSet, path::PathBuf, sync::LazyLock};

const PICTURE_REFUSED: &str = "The wallpaper was not applied. Choose it again once your saved appearance can be read.";

static NOTHING_SAVED: LazyLock<SavedAppearance> = LazyLock::new(SavedAppearance::default);

pub(super) struct Entry {
    pub(super) listed: LibraryTheme,
    pub(super) pictures: Vec<Option<PictureFile>>,
}

impl Entry {
    pub(super) fn theme(&self) -> &Theme {
        &self.listed.theme
    }

    pub(super) fn picture(&self, name: &str) -> Option<&PictureFile> {
        let index = self.theme().backgrounds.iter().position(|listed| listed == name)?;
        self.pictures.get(index)?.as_ref()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PictureFile {
    pub(super) path: PathBuf,
    pub(super) stamp: Option<(u64, i64, i64, u64)>,
}

impl PictureFile {
    pub(super) fn read(path: PathBuf) -> Self {
        use std::os::unix::fs::MetadataExt;
        let stamp = std::fs::metadata(&path)
            .ok()
            .map(|meta| (meta.ino(), meta.ctime(), meta.ctime_nsec(), meta.len()));
        Self { path, stamp }
    }
}

pub(super) struct Desktop {
    pub(super) revision: AppearanceRevision,
    pub(super) picture: PictureFile,
    pub(super) undone: Option<Box<Desktop>>,
}

impl Desktop {
    fn of(paths: &AppearancePaths, revision: AppearanceRevision) -> Self {
        Self {
            picture: PictureFile::read(revision.wallpaper_file(paths)),
            revision,
            undone: None,
        }
    }

    pub(super) fn read(paths: &AppearancePaths, revision: AppearanceRevision) -> Self {
        let undone = revision.undone(paths).map(|before| Box::new(Self::of(paths, before)));
        Self {
            undone,
            ..Self::of(paths, revision)
        }
    }
}

pub(super) struct Loaded {
    pub(super) latest: Result<Desktop, ActionError>,
    pub(super) library: Vec<Entry>,
    pub(super) favorites: Vec<String>,
}

pub(super) struct Written {
    desktop: Desktop,
    changed: bool,
    apps: Vec<&'static str>,
    warning: Option<String>,
}

impl Written {
    pub(super) fn read(paths: &AppearancePaths, saved: SaveResult) -> Self {
        Self {
            desktop: Desktop::read(paths, saved.revision),
            changed: saved.changed,
            apps: saved.applications.apps_to_reopen(),
            warning: saved.theme_sync_warning,
        }
    }

    pub(super) fn picture(&self) -> &PictureFile {
        &self.desktop.picture
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Apply(Box<AppearanceChange>, Status),
    Undo(u64),
    Reset,
}

impl Step {
    pub(super) fn event(&self) -> &'static str {
        match self {
            Self::Undo(_) => "undone",
            Self::Apply(..) | Self::Reset => "saved",
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct AppLook(ThemeColors, AppearancePreferences);

impl AppLook {
    fn of(desktop: &Desktop) -> Self {
        let saved = desktop.revision.choice();
        let preferences = AppearancePreferences {
            reduced_motion: false,
            ..*saved.preferences()
        };
        Self(saved.colors().clone(), preferences)
    }
}

struct Reopen {
    apps: BTreeSet<&'static str>,
    started_with: AppLook,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Unreadable {
    pub(super) message: String,
    pub(super) resets: bool,
}

pub(crate) struct AppearanceState {
    latest: Option<Desktop>,
    queue: Queue,
    opened: u64,
    library: Vec<Entry>,
    favorites: Vec<String>,
    loading: bool,
    unreadable: Option<Unreadable>,
    reopen: Option<Reopen>,
    pub(crate) error: Option<String>,
    reason: Reason,
}

impl AppearanceState {
    pub(super) fn new() -> Self {
        Self {
            latest: None,
            queue: Queue::default(),
            opened: 0,
            library: Vec::new(),
            favorites: Vec::new(),
            loading: true,
            unreadable: None,
            reopen: None,
            error: None,
            reason: Reason::Read,
        }
    }

    pub(super) fn latest(&self) -> Option<&AppearanceRevision> {
        self.latest.as_ref().map(|desktop| &desktop.revision)
    }

    pub(super) fn saved(&self) -> &SavedAppearance {
        self.latest().map_or(&NOTHING_SAVED, AppearanceRevision::choice)
    }

    fn entry(&self, id: &str) -> Option<&Entry> {
        self.library.iter().find(|entry| entry.theme().id == id)
    }

    pub(super) fn library(&self) -> &[Entry] {
        &self.library
    }

    pub(super) fn favorite(&self, theme: &Theme) -> bool {
        self.favorites.contains(&theme.id)
    }

    pub(super) fn ready(&self) -> bool {
        !self.loading
    }

    pub(super) fn unreadable(&self) -> Option<&Unreadable> {
        self.unreadable.as_ref()
    }

    pub(super) fn editable(&self) -> bool {
        !self.loading && self.unreadable.is_none()
    }

    pub(super) fn apps_to_reopen(&self) -> Option<String> {
        let apps = self.reopen.as_ref()?.apps.iter().copied().collect::<Vec<_>>();
        let (last, others) = apps.split_last()?;
        Some(match others {
            [] => (*last).to_owned(),
            _ => format!("{} and {last}", others.join(", ")),
        })
    }

    fn note_apps(&mut self, before: Option<AppLook>, apps: Vec<&'static str>) {
        let names = apps
            .into_iter()
            .map(|app| if app.starts_with("GTK") { "GTK apps" } else { app });
        match (&mut self.reopen, before) {
            (Some(reopen), _) => reopen.apps.extend(names),
            (None, Some(started_with)) => {
                let apps = names.collect();
                self.reopen = Some(Reopen { apps, started_with });
            }
            (None, None) => {}
        }
        self.forget_reopened();
    }

    fn forget_reopened(&mut self) {
        let shown = self.latest.as_ref().map(AppLook::of);
        self.reopen
            .take_if(|reopen| reopen.apps.is_empty() || shown.as_ref() == Some(&reopen.started_with));
    }

    pub(super) fn log(&self, event: &str) {
        log::info!(
            "STUDIO event={event} theme={} reduced_motion={} wallpaper={}",
            self.saved().theme_id(),
            self.saved().preferences().reduced_motion,
            self.latest()
                .and_then(AppearanceRevision::selected_background)
                .unwrap_or("none"),
        );
    }
}
