// SPDX-License-Identifier: MIT
//! The saved desktop, the choices on their way to it, and what the page shows of both.

mod choice;
mod queue;
#[cfg(test)]
mod tests;

pub(super) use choice::{Picture, origin};

use crowbar_actions::{
    ActionError, ErrorKind,
    appearance::{
        AppearanceChange, AppearancePaths, AppearancePreferences, AppearanceRevision, PreferenceEdits, SaveResult,
    },
};
use crowbar_theme::{
    Theme, ThemeColors,
    cursor::CursorEdits,
    icons::IconEdits,
    store::{LibraryTheme, SavedAppearance},
    style::StyleEdits,
    typography::FontEdits,
};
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
            .map(|meta| (meta.ino(), meta.mtime(), meta.mtime_nsec(), meta.len()));
        Self { path, stamp }
    }
}

pub(super) struct Desktop {
    pub(super) revision: AppearanceRevision,
    pub(super) picture: PictureFile,
}

impl Desktop {
    pub(super) fn read(paths: &AppearancePaths, revision: AppearanceRevision) -> Self {
        Self {
            picture: PictureFile::read(revision.wallpaper_file(paths)),
            revision,
        }
    }
}

pub(super) struct Loaded {
    pub(super) latest: Result<Desktop, ActionError>,
    pub(super) library: Vec<Entry>,
    pub(super) favorites: Vec<String>,
}

pub(super) struct Written {
    pub(super) saved: SaveResult,
    pub(super) picture: PictureFile,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Apply(AppearanceChange),
    Undo,
    Reset,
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

#[derive(Default)]
struct Waiting {
    undo: bool,
    change: AppearanceChange,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Unreadable {
    pub(super) message: String,
    pub(super) resets: bool,
}

pub(crate) struct AppearanceState {
    latest: Option<Desktop>,
    passing: Option<Desktop>,
    sending: Option<Step>,
    waiting: Waiting,
    picked: Option<PictureFile>,
    library: Vec<Entry>,
    favorites: Vec<String>,
    loading: bool,
    unreadable: Option<Unreadable>,
    reopen: Option<Reopen>,
    pub(crate) error: Option<String>,
}

fn change<T: PartialEq>(saved: T, wanted: T) -> Option<T> {
    (saved != wanted).then_some(wanted)
}

fn edits(saved: &AppearancePreferences, wanted: &AppearancePreferences) -> PreferenceEdits {
    let (style, next) = (saved.visuals, wanted.visuals);
    let (fonts, chosen) = (saved.typography, wanted.typography);
    PreferenceEdits {
        visuals: StyleEdits {
            style: change(style.style, next.style),
            density: change(style.density, next.density),
            bar_height: change(style.bar_height, next.bar_height),
            dock_icons: change(style.dock_icons, next.dock_icons),
            frame_border: change(style.frame_border, next.frame_border),
            corners: change(style.corners, next.corners),
            shadow: change(style.shadow, next.shadow),
        },
        typography: FontEdits {
            pairing: None,
            interface_family: change(fonts.interface.family, chosen.interface.family),
            interface_weight: change(fonts.interface.weight, chosen.interface.weight),
            monospace_family: change(fonts.monospace.family, chosen.monospace.family),
            monospace_weight: change(fonts.monospace.weight, chosen.monospace.weight),
        },
        icons: IconEdits {
            treatment: change(saved.icons.treatment, wanted.icons.treatment),
            folder: change(saved.icons.folder, wanted.icons.folder),
        },
        cursor: CursorEdits {
            family: change(saved.cursor.family, wanted.cursor.family),
            size: change(saved.cursor.size, wanted.cursor.size),
        },
        text_size: change(saved.text_size, wanted.text_size),
        reduced_motion: change(saved.reduced_motion, wanted.reduced_motion),
    }
}

impl AppearanceState {
    pub(super) fn new() -> Self {
        Self {
            latest: None,
            passing: None,
            sending: None,
            waiting: Waiting::default(),
            picked: None,
            library: Vec::new(),
            favorites: Vec::new(),
            loading: true,
            unreadable: None,
            reopen: None,
            error: None,
        }
    }

    fn written(&self) -> Option<&Desktop> {
        self.passing.as_ref().or(self.latest.as_ref())
    }

    pub(super) fn latest(&self) -> Option<&AppearanceRevision> {
        self.latest.as_ref().map(|desktop| &desktop.revision)
    }

    pub(super) fn saved(&self) -> &SavedAppearance {
        self.latest().map_or(&NOTHING_SAVED, AppearanceRevision::choice)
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

    pub(super) fn sending(&self) -> bool {
        self.sending.is_some()
    }

    fn sent(&self) -> Option<&AppearanceChange> {
        match &self.sending {
            Some(Step::Apply(change)) if !self.waiting.undo => Some(change),
            _ => None,
        }
    }

    pub(super) fn offers_undo(&self) -> bool {
        let choosing = !self.waiting.change.is_empty() || self.sent().is_some();
        self.editable() && (choosing || self.saved().can_undo())
    }

    fn preferences_sent(&self) -> AppearancePreferences {
        let mut preferences = *self.saved().preferences();
        if let Some(sent) = self.sent() {
            sent.preferences.apply(&mut preferences);
        }
        preferences
    }

    pub(super) fn preferences(&self) -> AppearancePreferences {
        let mut preferences = self.preferences_sent();
        self.waiting.change.preferences.apply(&mut preferences);
        preferences
    }

    pub(super) fn edit(&mut self, change: impl FnOnce(&mut AppearancePreferences)) {
        let mut wanted = self.preferences();
        change(&mut wanted);
        self.waiting.change.preferences = edits(&self.preferences_sent(), &wanted);
        self.error = None;
    }

    pub(super) fn reload(&mut self) -> bool {
        !self.loading && !self.sending() && {
            self.loading = true;
            true
        }
    }

    pub(super) fn unsaved(&self) -> bool {
        self.sending() || self.waiting.undo || !self.waiting.change.is_empty()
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
        let shown = self.written().map(AppLook::of);
        self.reopen
            .take_if(|reopen| reopen.apps.is_empty() || shown.as_ref() == Some(&reopen.started_with));
    }

    pub(super) fn observe(&mut self, read: Loaded) {
        self.loading = false;
        self.library = read.library;
        self.favorites = read.favorites;
        match read.latest {
            Ok(latest) => {
                self.latest = Some(latest);
                self.unreadable = None;
                self.forget_reopened();
            }
            Err(error) => {
                let waiting = std::mem::take(&mut self.waiting);
                if waiting.change.wallpaper.is_some() {
                    self.error = Some(PICTURE_REFUSED.into());
                }
                self.unreadable = Some(Unreadable {
                    resets: error.kind == ErrorKind::CorruptState,
                    message: error.message,
                });
            }
        }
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
