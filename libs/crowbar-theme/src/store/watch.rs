// SPDX-License-Identifier: MIT

use super::{ACTIVE_FILE_NAME, APPEARANCE_DIRECTORY, SavedAppearance, ThemeStore, collection};
use crate::{ActiveTheme, validate_slug};
use crowbar_fs::dir_watcher::{ChangeSource, DirWatcher, SnapshotWatcher, Target, Unplaced};
use std::io;
use std::os::fd::{AsFd, BorrowedFd};
use std::path::{Path, PathBuf};

pub use crowbar_fs::dir_watcher::WatchHandle;

const MASK: u32 = libc::IN_CLOSE_WRITE
    | libc::IN_MOVED_TO
    | libc::IN_MOVED_FROM
    | libc::IN_CREATE
    | libc::IN_DELETE
    | libc::IN_DELETE_SELF
    | libc::IN_MOVE_SELF;
const CATALOG_LIMIT: usize = 128;

/// Filesystem notifications for the saved appearance and, optionally, the theme catalog.
/// Place the watch before reading the initial state, then wait on its file descriptor.
pub struct ThemeWatcher {
    files: DirWatcher,
    catalog: Option<ThemeStore>,
    latest: u64,
}

impl AsFd for ThemeWatcher {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.files.as_fd()
    }
}

impl ThemeWatcher {
    /// Follow the first publication and each replacement of the active reference.
    pub fn new(store: &ThemeStore) -> io::Result<Self> {
        Self::subscribe(revision_targets(store), None)
    }

    /// Also follow the installed and personal catalogs, including manifests and artwork.
    pub fn with_catalog(store: ThemeStore) -> io::Result<Self> {
        let mut watcher = Self::subscribe(catalog_targets(&store), Some(store))?;
        watcher.refresh_catalog()?;
        Ok(watcher)
    }

    fn subscribe(targets: Vec<Target>, catalog: Option<ThemeStore>) -> io::Result<Self> {
        let (files, unplaced) = DirWatcher::replacing(targets, MASK)?;
        check_placement(unplaced, catalog.as_ref())?;
        Ok(Self {
            files,
            catalog,
            latest: 0,
        })
    }

    fn refresh_catalog(&mut self) -> io::Result<()> {
        let Some(store) = &self.catalog else {
            return Ok(());
        };
        let mut targets = catalog_targets(store);
        for (root, art) in catalog_roots(store) {
            for dir in bundles(&root) {
                targets.push(target(&dir, &["theme.json", art]));
                let artwork = dir.join(art);
                if !artwork.is_symlink() {
                    targets.push(target(&artwork, &[]));
                }
            }
        }
        check_placement(self.files.replace_targets(targets), Some(store))
    }

    /// Record a verified read, rejecting revisions older than the last good one.
    /// A missing store starts a new sequence at zero. A read error leaves the sequence intact.
    pub fn observe(&mut self, saved: &SavedAppearance) -> bool {
        let revision = saved.revision();
        if revision != 0 && revision < self.latest {
            return false;
        }
        self.latest = revision;
        true
    }

    /// Drain a burst, rearm lost watches and report whether to reread the current state.
    /// A queue overflow also requires a fresh read.
    pub fn drain_changed(&mut self) -> io::Result<bool> {
        let drained = self.files.drain();
        check_placement(drained.unplaced, self.catalog.as_ref())?;
        if drained.changed {
            self.refresh_catalog()?;
        }
        Ok(drained.changed)
    }
}

impl ChangeSource for ThemeWatcher {
    fn drain_changed(&mut self) -> io::Result<bool> {
        self.drain_changed()
    }
}

fn check_placement(unplaced: Vec<Unplaced>, catalog: Option<&ThemeStore>) -> io::Result<()> {
    match unplaced
        .into_iter()
        .find(|watch| catalog.is_none_or(|store| store.appearance_directory().starts_with(&watch.path)))
    {
        Some(refused) => Err(refused.error),
        None => Ok(()),
    }
}

fn target(dir: &Path, filenames: &[&str]) -> Target {
    Target {
        dir: dir.to_path_buf(),
        filenames: filenames.iter().map(|name| (*name).to_owned()).collect(),
    }
}

fn revision_targets(store: &ThemeStore) -> Vec<Target> {
    vec![
        target(store.config_dir(), &[APPEARANCE_DIRECTORY]),
        target(&store.appearance_directory(), &[ACTIVE_FILE_NAME]),
    ]
}

fn catalog_roots(store: &ThemeStore) -> [(PathBuf, &'static str); 3] {
    [
        (store.system_dir().to_owned(), "backgrounds"),
        (store.user_themes_dir(), "backgrounds"),
        (store.system_dir().join(collection::DIRECTORY), "wallpapers"),
    ]
}

fn catalog_targets(store: &ThemeStore) -> Vec<Target> {
    let mut targets = revision_targets(store);
    targets.extend(catalog_roots(store).map(|(root, _)| target(&root, &[])));
    targets
}

fn bundles(root: &Path) -> Vec<PathBuf> {
    let Ok(entries) = root.read_dir() else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| validate_slug(name).is_ok())
        })
        .take(CATALOG_LIMIT)
        .map(|entry| entry.path())
        .collect()
}

/// A client's view of the last committed appearance, including the empty account and damaged state.
pub struct ThemeSubscription {
    store: ThemeStore,
    watcher: ThemeWatcher,
    saved: Option<SavedAppearance>,
}

impl ThemeSubscription {
    /// Subscribe before taking the initial snapshot.
    pub fn new(store: ThemeStore) -> io::Result<Self> {
        let mut watcher = ThemeWatcher::new(&store)?;
        let saved = store.display_appearance().ok();
        if let Some(saved) = &saved {
            watcher.observe(saved);
        }
        Ok(Self { store, watcher, saved })
    }

    /// Subscribe to the person's saved appearance.
    pub fn for_user() -> Result<Self, String> {
        Self::new(ThemeStore::for_user()?).map_err(|error| error.to_string())
    }

    pub fn store(&self) -> &ThemeStore {
        &self.store
    }

    /// The observed revision, zero for a fresh account or absent on damage.
    pub fn revision(&self) -> Option<u64> {
        self.saved.as_ref().map(SavedAppearance::revision)
    }

    /// Project the observed snapshot, falling back to Nullkeel Dark on damage.
    pub fn current(&self) -> ActiveTheme {
        self.saved
            .as_ref()
            .map_or_else(ActiveTheme::fallback, |choice| choice.active(&self.store))
    }

    /// Read the latest revision only if a queued event requires it.
    pub fn drain(&mut self) -> io::Result<Option<ActiveTheme>> {
        if self.watcher.drain_changed()? {
            Ok(self.capture_if_changed())
        } else {
            Ok(None)
        }
    }

    /// Deliver coalesced changes on a worker until the handle is dropped or the callback returns false.
    pub fn spawn_with<F>(self, on_change: F) -> io::Result<WatchHandle>
    where
        F: FnMut(ActiveTheme) -> bool + Send + 'static,
    {
        self.watch_in_thread("crowbar-theme-watch", on_change)
    }
}

impl SnapshotWatcher for ThemeSubscription {
    type Snapshot = ActiveTheme;

    fn watcher_mut(&mut self) -> &mut impl ChangeSource {
        &mut self.watcher
    }

    fn capture_if_changed(&mut self) -> Option<Self::Snapshot> {
        let next = self.store.display_appearance().ok();
        if self.saved == next || next.as_ref().is_some_and(|saved| !self.watcher.observe(saved)) {
            return None;
        }
        self.saved = next;
        Some(self.current())
    }
}

#[cfg(test)]
mod tests;
