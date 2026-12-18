// SPDX-License-Identifier: MIT

use super::{ACTIVE_FILE_NAME, APPEARANCE_DIRECTORY, SavedAppearance, ThemeStore, collection};
use crate::{ActiveTheme, validate_slug};
use crowbar_fs::dir_watcher::{ChangeSource, DirWatcher, SnapshotWatcher, Target, Unplaced};
use std::collections::BTreeSet;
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
    store: ThemeStore,
    catalog: bool,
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
        Self::subscribe(store.clone(), false)
    }

    /// Also follow the installed and personal catalogs, including manifests and artwork.
    pub fn with_catalog(store: ThemeStore) -> io::Result<Self> {
        Self::subscribe(store, true)
    }

    fn subscribe(store: ThemeStore, catalog: bool) -> io::Result<Self> {
        let targets = if catalog {
            catalog_targets(&store)
        } else {
            revision_targets(&store)
        };
        let (files, unplaced) = DirWatcher::replacing(targets, MASK)?;
        check_placement(&files, unplaced, &store)?;
        let mut watcher = Self {
            files,
            store,
            catalog,
            latest: 0,
        };
        watcher.refresh_catalog()?;
        Ok(watcher)
    }

    fn refresh_catalog(&mut self) -> io::Result<()> {
        if !self.catalog {
            return Ok(());
        }
        let store = &self.store;
        let mut targets = catalog_targets(store);
        for root in catalog_roots(store) {
            for dir in bundles(&root.dir, store) {
                targets.push(target(&dir, root.entries));
                let dir = if root.dir == store.releases_dir()
                    && let Some(id) = dir.file_name().and_then(|n| n.to_str())
                    && let Some(selected) = store.installation(id)
                    && selected.root != dir
                {
                    targets.push(target(&selected.root, root.entries));
                    selected.root
                } else {
                    dir
                };
                for folder in root.artwork {
                    let artwork = dir.join(folder);
                    if !artwork.ancestors().take_while(|p| *p != dir).any(Path::is_symlink) {
                        targets.push(target(&artwork, &[]));
                    }
                }
            }
        }
        let unplaced = self.files.replace_targets(targets);
        check_placement(&self.files, unplaced, store)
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
        check_placement(&self.files, drained.unplaced, &self.store)?;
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

    fn reconnect(&mut self) -> io::Result<bool> {
        self.files = Self::subscribe(self.store.clone(), self.catalog)?.files;
        Ok(true)
    }
}

fn check_placement(files: &DirWatcher, unplaced: Vec<Unplaced>, store: &ThemeStore) -> io::Result<()> {
    if files.is_placed(0) && files.is_placed(1) {
        return Ok(());
    }
    Err(unplaced
        .into_iter()
        .rev()
        .find(|watch| store.appearance_directory().starts_with(&watch.path))
        .map_or_else(
            || io::Error::other("Appearance watch unavailable."),
            |refused| refused.error,
        ))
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

struct CatalogRoot {
    dir: PathBuf,
    entries: &'static [&'static str],
    artwork: &'static [&'static str],
}

fn catalog_roots(store: &ThemeStore) -> [CatalogRoot; 4] {
    let legacy = |dir| CatalogRoot {
        dir,
        entries: &["theme.json", "backgrounds"],
        artwork: &["backgrounds"],
    };
    [
        legacy(store.system_dir().to_owned()),
        legacy(store.user_themes_dir()),
        CatalogRoot {
            dir: store.releases_dir(),
            entries: &[super::releases::INDEX, super::releases::SELECTION, "source", "resolved"],
            artwork: super::releases::ART_FOLDERS,
        },
        CatalogRoot {
            dir: store.system_dir().join(collection::DIRECTORY),
            entries: &["theme.json", "wallpapers"],
            artwork: &["wallpapers"],
        },
    ]
}

fn catalog_targets(store: &ThemeStore) -> Vec<Target> {
    let mut targets = revision_targets(store);
    targets.extend(catalog_roots(store).map(|root| target(&root.dir, &[])));
    targets
}

fn bundles(root: &Path, store: &ThemeStore) -> Vec<PathBuf> {
    let Ok(entries) = root.read_dir() else {
        return Vec::new();
    };
    let entries = entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| validate_slug(name).is_ok())
        })
        .map(|entry| entry.path());
    let mut folders = BTreeSet::new();
    let mut truncated = false;
    for path in entries {
        folders.insert(path);
        if folders.len() > CATALOG_LIMIT {
            folders.pop_last();
            truncated = true;
        }
    }
    if !truncated {
        return folders.into_iter().collect();
    }
    let mut visible: BTreeSet<_> = store
        .list_themes()
        .into_iter()
        .take(CATALOG_LIMIT)
        .filter_map(|theme| theme.root_dir)
        .filter_map(|dir| Some(root.join(dir.strip_prefix(root).ok()?.iter().next()?)))
        .filter(|dir| !dir.is_symlink())
        .collect();
    for path in folders {
        if visible.len() == CATALOG_LIMIT {
            break;
        }
        visible.insert(path);
    }
    visible.into_iter().collect()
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
        let watcher = ThemeWatcher::new(&store)?;
        Ok(Self::from_watcher(store, watcher))
    }

    /// Include catalog changes when an app may use a different design from the desktop.
    pub fn with_catalog(store: ThemeStore) -> io::Result<Self> {
        let watcher = ThemeWatcher::with_catalog(store.clone())?;
        Ok(Self::from_watcher(store, watcher))
    }

    fn from_watcher(store: ThemeStore, mut watcher: ThemeWatcher) -> Self {
        let saved = store.display_appearance().ok();
        if let Some(saved) = &saved {
            watcher.observe(saved);
        }
        Self { store, watcher, saved }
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

    /// The verified snapshot the subscription will follow, including app preferences.
    pub fn saved(&self) -> Option<&SavedAppearance> {
        self.saved.as_ref()
    }

    /// Read the wallpaper source from the same snapshot as the palette.
    pub fn wallpaper_status(&self) -> Option<crate::wallpaper::Status> {
        self.saved.as_ref().map(SavedAppearance::wallpaper_status)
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

    /// Deliver the saved choice to a worker that resolves a program's palette and wallpaper together.
    pub fn spawn_with_choice<F>(self, on_change: F) -> io::Result<WatchHandle>
    where
        F: FnMut(Option<SavedAppearance>) -> bool + Send + 'static,
    {
        Revisioned(self).watch_in_thread("crowbar-theme-watch", on_change)
    }

    fn refresh(&mut self) -> bool {
        let next = self.store.display_appearance().ok();
        if (!self.watcher.catalog && self.saved == next)
            || next.as_ref().is_some_and(|saved| !self.watcher.observe(saved))
        {
            return false;
        }
        self.saved = next;
        true
    }
}

struct Revisioned(ThemeSubscription);

impl SnapshotWatcher for Revisioned {
    type Snapshot = Option<SavedAppearance>;

    fn watcher_mut(&mut self) -> &mut impl ChangeSource {
        self.0.watcher_mut()
    }

    fn capture_if_changed(&mut self) -> Option<Self::Snapshot> {
        self.0.refresh().then(|| self.0.saved.clone())
    }
}

impl SnapshotWatcher for ThemeSubscription {
    type Snapshot = ActiveTheme;

    fn watcher_mut(&mut self) -> &mut impl ChangeSource {
        &mut self.watcher
    }

    fn capture_if_changed(&mut self) -> Option<Self::Snapshot> {
        self.refresh().then(|| self.current())
    }
}

#[cfg(test)]
mod tests;
