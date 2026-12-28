// SPDX-License-Identifier: MIT
//! The saved desktop, the choices on their way to it, and what the page shows of both.

mod choice;
mod look;
mod queue;
#[cfg(test)]
mod tests;

pub(in crate::pages) use crowbar_ui::wallpaper_title as title;
pub(in crate::pages) use look::origin;

use crowbar_actions::{
    ActionError,
    appearance::{
        AppearanceChange, AppearancePaths, AppearancePreferences, AppearanceRevision, SaveResult, WallpaperFile,
    },
};
use crowbar_theme::{
    Theme, ThemeColors,
    lock_screen::LockScreenLayout,
    preferences::Wallpaper,
    store::{LibraryTheme, SavedAppearance},
    wallpaper::{Plain, Source, Status},
};
use queue::{Queue, Reason};
use std::{collections::BTreeSet, path::PathBuf, sync::LazyLock};

const WALLPAPER_REFUSED: &str = "Your choice was not applied. Make it again once your saved appearance can be read.";

static NOTHING_SAVED: LazyLock<SavedAppearance> = LazyLock::new(SavedAppearance::default);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(in crate::pages) enum Choice {
    Plain(Plain),
    Picture(Source),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::pages) struct Listed {
    pub(in crate::pages) file: WallpaperFile,
    pub(in crate::pages) picture: PictureFile,
}

pub(in crate::pages) struct Entry {
    pub(in crate::pages) listed: LibraryTheme,
    pub(in crate::pages) shipped: Vec<String>,
    pub(in crate::pages) pictures: Vec<Option<PictureFile>>,
}

impl Entry {
    pub(in crate::pages) fn theme(&self) -> &Theme {
        &self.listed.theme
    }

    pub(in crate::pages) fn picture(&self, name: &str) -> Option<&PictureFile> {
        let index = self.theme().backgrounds.iter().position(|listed| listed == name)?;
        self.pictures.get(index)?.as_ref()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(in crate::pages) struct PictureFile {
    pub(in crate::pages) path: PathBuf,
    pub(in crate::pages) stamp: Option<(u64, i64, i64, u64)>,
}

impl PictureFile {
    pub(in crate::pages) fn read(path: PathBuf) -> Self {
        use std::os::unix::fs::MetadataExt;
        let stamp = std::fs::metadata(&path)
            .ok()
            .map(|meta| (meta.ino(), meta.ctime(), meta.ctime_nsec(), meta.len()));
        Self { path, stamp }
    }
}

pub(in crate::pages) struct Desktop {
    pub(in crate::pages) revision: AppearanceRevision,
    pub(in crate::pages) picture: Option<PictureFile>,
    lock_picture: Option<PictureFile>,
    builtins: [PictureFile; Wallpaper::ALL.len()],
    pub(in crate::pages) undone: Option<Box<Desktop>>,
}

impl Desktop {
    fn of(paths: &AppearancePaths, revision: AppearanceRevision) -> Self {
        let store = paths.theme_store();
        let own = revision.choice().lock_wallpaper();
        let lock_picture = own.filter(|own| own.setup.plain.is_none()).map(|own| {
            let saved = revision.choice().lock_wallpaper_file(&store);
            PictureFile::read(saved.unwrap_or_else(|| store.wallpaper_path(own.builtin)))
        });
        Self {
            lock_picture,
            picture: revision.wallpaper_file(paths).map(PictureFile::read),
            builtins: Wallpaper::ALL.map(|builtin| PictureFile::read(store.wallpaper_path(builtin))),
            revision,
            undone: None,
        }
    }

    pub(in crate::pages) fn read(paths: &AppearancePaths, revision: AppearanceRevision) -> Self {
        let undone = revision.undone(paths).map(|before| Box::new(Self::of(paths, before)));
        Self {
            undone,
            ..Self::of(paths, revision)
        }
    }
}

pub(in crate::pages) struct Loaded {
    pub(in crate::pages) latest: Result<Desktop, ActionError>,
    pub(in crate::pages) library: Vec<Entry>,
    pub(in crate::pages) favorites: Vec<String>,
    pub(in crate::pages) wallpapers: Option<Vec<Listed>>,
}

pub(in crate::pages) struct Written {
    desktop: Desktop,
    changed: bool,
    apps: Vec<&'static str>,
    warning: Option<String>,
}

impl Written {
    pub(in crate::pages) fn read(paths: &AppearancePaths, saved: SaveResult) -> Self {
        Self {
            desktop: Desktop::read(paths, saved.revision),
            changed: saved.changed,
            apps: saved.applications.apps_to_reopen(),
            warning: saved.theme_sync_warning,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::pages) enum Step {
    Apply(Box<AppearanceChange>, Status),
    Undo(u64),
    Reset,
}

impl Step {
    pub(in crate::pages) fn event(&self) -> &'static str {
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
            lock_layout: LockScreenLayout::default(),
            lock_card_timeout: Default::default(),
            lock_card_reveal: Default::default(),
            lock_clock_dim: Default::default(),
            lock_hide_clock: false,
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
pub(in crate::pages) struct Unreadable {
    pub(in crate::pages) message: String,
    pub(in crate::pages) resets: bool,
}

pub(crate) struct AppearanceState {
    latest: Option<Desktop>,
    queue: Queue,
    library: Vec<Entry>,
    favorites: Vec<String>,
    wallpapers: Option<Vec<Listed>>,
    loading: bool,
    unreadable: Option<Unreadable>,
    reopen: Option<Reopen>,
    pub(crate) error: Option<String>,
    reason: Reason,
}

impl AppearanceState {
    pub(in crate::pages) fn new() -> Self {
        Self {
            latest: None,
            queue: Queue::default(),
            library: Vec::new(),
            favorites: Vec::new(),
            wallpapers: None,
            loading: true,
            unreadable: None,
            reopen: None,
            error: None,
            reason: Reason::Read,
        }
    }

    pub(in crate::pages) fn latest(&self) -> Option<&AppearanceRevision> {
        self.latest.as_ref().map(|desktop| &desktop.revision)
    }

    pub(in crate::pages) fn saved(&self) -> &SavedAppearance {
        self.latest().map_or(&NOTHING_SAVED, AppearanceRevision::choice)
    }

    fn entry(&self, id: &str) -> Option<&Entry> {
        self.library.iter().find(|entry| entry.theme().id == id)
    }

    pub(in crate::pages) fn wallpapers(&self) -> Option<&[Listed]> {
        self.wallpapers.as_deref()
    }

    pub(in crate::pages) fn listed(&self, source: &Source) -> Option<&Listed> {
        self.wallpapers()?
            .iter()
            .find(|listed| listed.file.places.contains(source))
    }

    pub(in crate::pages) fn forget_wallpaper(&mut self, source: &Source) {
        if let Some(wallpapers) = &mut self.wallpapers {
            for listed in wallpapers.iter_mut() {
                listed.file.places.retain(|place| place != source);
            }
            wallpapers.retain(|listed| !listed.file.places.is_empty());
        }
    }

    pub(in crate::pages) fn library(&self) -> &[Entry] {
        &self.library
    }

    pub(in crate::pages) fn favorite(&self, theme: &Theme) -> bool {
        self.favorites.contains(&theme.id)
    }

    pub(in crate::pages) fn ready(&self) -> bool {
        !self.loading
    }

    pub(in crate::pages) fn unreadable(&self) -> Option<&Unreadable> {
        self.unreadable.as_ref()
    }

    pub(in crate::pages) fn editable(&self) -> bool {
        !self.loading && self.unreadable.is_none()
    }

    pub(in crate::pages) fn apps_to_reopen(&self) -> Option<String> {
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

    pub(in crate::pages) fn log(&self, event: &str) {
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
