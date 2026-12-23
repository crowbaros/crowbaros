use std::sync::mpsc;
use std::time::Duration;

pub use crowbar_fs::dir_watcher::WatchHandle;
use crowbar_fs::dir_watcher::{ChangeSource, SnapshotWatcher};
use crowbar_theme::{ActiveTheme, ThemeWatcher};

use super::inotify::DirFileWatcher;
use crate::appearance::{self, Appearance, AppearancePaths, AppearancePreferences, AppearanceRevision};
use crate::apps::FolderApps;
use crate::error::ActionError;
use crate::idle_art::{self, IDLE_ART_FILE_NAME, IdleArtPaths, IdleArtSettings};
use crate::input::{self, INPUT_FILE_NAME, InputPaths, InputSettings};
use crate::power::{self, POWER_FILE_NAME, PowerPaths, PowerSettings};
use crate::spelling::{self, SpellingPaths};
use crate::time_format::{self, TimeFormat, TimeFormatPaths};
use crate::zone_suggestions::{self, ZONE_SUGGESTIONS_FILE_NAME, ZoneSuggestions, ZoneSuggestionsPaths};

/// Snapshot emitted by [`AppearanceWatcher`] when appearance files change on disk.
#[derive(Clone, Debug)]
pub struct AppearanceSnapshot {
    pub revision: Result<AppearanceRevision, ActionError>,
    /// Committed preferences, or `None` before the first save.
    pub preferences: Result<Option<AppearancePreferences>, ActionError>,
    /// Effective appearance or a diagnostic for an invalid revision.
    pub appearance: Result<Appearance, ActionError>,
    /// Live `ActiveTheme` resolved by `crowbar-theme`.
    pub active_theme: ActiveTheme,
}

impl AppearanceSnapshot {
    fn capture(paths: &AppearancePaths) -> Self {
        let (revision, active_theme) = match appearance::load_for_edit(paths) {
            Ok((revision, active)) => (Ok(revision), active),
            Err(error) => (Err(error), ActiveTheme::fallback()),
        };
        let preferences = revision
            .as_ref()
            .map(|value| value.saved().cloned())
            .map_err(Clone::clone);
        let appearance = revision
            .as_ref()
            .map(|value| Appearance::from_saved(value.choice(), &paths.theme_store()))
            .map_err(Clone::clone);
        Self {
            revision,
            preferences,
            appearance,
            active_theme,
        }
    }

    fn matches_observed(&self, other: &Self) -> bool {
        self.revision == other.revision
            && self.appearance == other.appearance
            && self.active_theme.theme_id == other.active_theme.theme_id
            && self.active_theme.studio == other.active_theme.studio
            && self.active_theme.background == other.active_theme.background
            && self.active_theme.colors == other.active_theme.colors
    }
}

/// Alias retained for callers of [`AppearanceWatcher::spawn`] and [`AppearanceWatcher::spawn_with`].
pub type AppearanceWatchHandle = WatchHandle;

fn spawn_watcher<W, F>(thread_name: &str, instance: W, on_change: F) -> Result<WatchHandle, ActionError>
where
    W: SnapshotWatcher,
    F: FnMut(W::Snapshot) -> bool + Send + 'static,
{
    instance
        .watch_in_thread(thread_name, on_change)
        .map_err(|e| ActionError::io(format!("Could not start {thread_name}: {e}")))
}

/// Watch the first installation and subsequent switches of the active revision.
pub struct AppearanceWatcher {
    paths: AppearancePaths,
    watcher: ThemeWatcher,
    last: AppearanceSnapshot,
    include_catalog: bool,
}

impl SnapshotWatcher for AppearanceWatcher {
    type Snapshot = AppearanceSnapshot;

    fn watcher_mut(&mut self) -> &mut impl ChangeSource {
        &mut self.watcher
    }

    fn capture_if_changed(&mut self) -> Option<Self::Snapshot> {
        let next = AppearanceSnapshot::capture(&self.paths);
        if !self.include_catalog
            && let Ok(current) = &next.revision
            && !self.watcher.observe(current.choice())
        {
            return None;
        }
        if self.include_catalog || !next.matches_observed(&self.last) {
            self.last = next.clone();
            Some(next)
        } else {
            None
        }
    }
}

impl AppearanceWatcher {
    pub fn new(paths: AppearancePaths) -> Result<Self, ActionError> {
        Self::subscribe(paths, false)
    }

    fn subscribe(paths: AppearancePaths, include_catalog: bool) -> Result<Self, ActionError> {
        let mut watcher = if include_catalog {
            ThemeWatcher::with_catalog(paths.theme_store())
        } else {
            ThemeWatcher::new(&paths.theme_store())
        }
        .map_err(|e| ActionError::io(format!("Could not start appearance watcher: {e}")))?;
        let last = AppearanceSnapshot::capture(&paths);
        if let Ok(revision) = &last.revision {
            watcher.observe(revision.choice());
        }
        Ok(Self {
            paths,
            watcher,
            last,
            include_catalog,
        })
    }

    /// Also deliver a snapshot after catalog changes, including edits to inactive themes.
    /// A replacement store can restart revision numbers. Verify changes against the store before updating a draft.
    pub fn spawn_with_catalog<F>(paths: AppearancePaths, on_change: F) -> Result<AppearanceWatchHandle, ActionError>
    where
        F: FnMut(AppearanceSnapshot) -> bool + Send + 'static,
    {
        spawn_watcher("crowbar-catalog-watch", Self::subscribe(paths, true)?, on_change)
    }

    pub fn for_user() -> Result<Self, ActionError> {
        Self::new(AppearancePaths::for_user()?)
    }

    /// Spawn a background thread that blocks in `poll(2)` on `inotify` (zero
    /// idle wakeups) and sends [`AppearanceSnapshot`] whenever appearance files
    /// change on disk.
    pub fn spawn(
        paths: AppearancePaths,
    ) -> Result<(AppearanceWatchHandle, mpsc::Receiver<AppearanceSnapshot>), ActionError> {
        let (tx, rx) = mpsc::channel();
        let handle = Self::spawn_with(paths, move |snapshot| tx.send(snapshot).is_ok())?;
        Ok((handle, rx))
    }

    /// Spawn a background thread that blocks in `poll(2)` on `inotify` (zero
    /// idle wakeups) and delivers each [`AppearanceSnapshot`] to `on_change`.
    /// Returning `false` from `on_change` stops the watcher cleanly.
    pub fn spawn_with<F>(paths: AppearancePaths, on_change: F) -> Result<AppearanceWatchHandle, ActionError>
    where
        F: FnMut(AppearanceSnapshot) -> bool + Send + 'static,
    {
        spawn_watcher("crowbar-appearance-watch", Self::new(paths)?, on_change)
    }

    /// Block until an appearance change occurs or `timeout` elapses.
    pub fn wait_change(&mut self, timeout: Duration) -> Option<AppearanceSnapshot> {
        self.wait_for_change(timeout).ok().flatten()
    }
}

/// Reports changes to the personal and system default app lists. Subscribe before the first read.
pub struct DefaultAppsWatcher(DirFileWatcher);

impl SnapshotWatcher for DefaultAppsWatcher {
    type Snapshot = ();

    fn watcher_mut(&mut self) -> &mut impl ChangeSource {
        &mut self.0
    }

    fn capture_if_changed(&mut self) -> Option<()> {
        Some(())
    }
}

impl DefaultAppsWatcher {
    pub fn spawn_with(
        paths: &FolderApps,
        mut on_change: impl FnMut() -> bool + Send + 'static,
    ) -> Result<WatchHandle, ActionError> {
        let watcher = DirFileWatcher::for_files(&[paths.personal_mimeapps(), paths.system_mimeapps.clone()])
            .map_err(|e| ActionError::io(format!("Could not watch default apps: {e}")))?;
        spawn_watcher("crowbar-default-apps-watch", Self(watcher), move |()| on_change())
    }
}

/// Watch the person's settings directory before reading the first spelling snapshot.
pub struct SpellingWatcher {
    paths: SpellingPaths,
    watcher: DirFileWatcher,
    last: Result<spelling::Snapshot, ActionError>,
}

impl SnapshotWatcher for SpellingWatcher {
    type Snapshot = Result<spelling::Snapshot, ActionError>;

    fn watcher_mut(&mut self) -> &mut impl ChangeSource {
        &mut self.watcher
    }

    fn capture_if_changed(&mut self) -> Option<Self::Snapshot> {
        let next = spelling::snapshot(&self.paths);
        if next == self.last {
            return None;
        }
        self.last.clone_from(&next);
        Some(next)
    }
}

impl SpellingWatcher {
    /// Deliver the first snapshot immediately and later snapshots on the watcher thread.
    pub fn spawn_with<F>(paths: SpellingPaths, mut on_change: F) -> Result<WatchHandle, ActionError>
    where
        F: FnMut(Result<spelling::Snapshot, ActionError>) -> bool + Send + 'static,
    {
        let watcher = DirFileWatcher::new(paths.dir.clone(), vec![spelling::FILE_NAME.to_owned()])
            .map_err(|_| ActionError::io("Could not start the spelling watcher."))?;
        let last = spelling::snapshot(&paths);
        if !on_change(last.clone()) {
            return Err(ActionError::unavailable("Spelling subscriber closed."));
        }
        spawn_watcher("crowbar-spelling-watch", Self { paths, watcher, last }, on_change)
    }
}

/// Watch the person's settings directory before reading the first time format.
pub struct TimeFormatWatcher {
    paths: TimeFormatPaths,
    watcher: DirFileWatcher,
    last: Result<TimeFormat, ActionError>,
}

impl SnapshotWatcher for TimeFormatWatcher {
    type Snapshot = Result<TimeFormat, ActionError>;

    fn watcher_mut(&mut self) -> &mut impl ChangeSource {
        &mut self.watcher
    }

    fn capture_if_changed(&mut self) -> Option<Self::Snapshot> {
        let next = time_format::get(&self.paths).map(|saved| saved.format);
        if next == self.last {
            return None;
        }
        self.last.clone_from(&next);
        Some(next)
    }
}

impl TimeFormatWatcher {
    /// Deliver the saved format before returning and later ones on the watcher thread.
    pub fn spawn_with<F>(paths: TimeFormatPaths, mut on_change: F) -> Result<WatchHandle, ActionError>
    where
        F: FnMut(Result<TimeFormat, ActionError>) -> bool + Send + 'static,
    {
        let watcher = DirFileWatcher::new(paths.dir.clone(), vec![time_format::FILE_NAME.to_owned()])
            .map_err(|_| ActionError::io("Could not start the time format watcher."))?;
        let last = time_format::get(&paths).map(|saved| saved.format);
        if !on_change(last.clone()) {
            return Err(ActionError::unavailable("Time format subscriber closed."));
        }
        spawn_watcher("crowbar-time-watch", Self { paths, watcher, last }, on_change)
    }

    /// Deliver each choice that can be read from the caller's own settings. A file that cannot be
    /// read delivers nothing, so a program keeps the last choice it had.
    pub fn for_user<F>(mut on_choice: F) -> Result<WatchHandle, ActionError>
    where
        F: FnMut(TimeFormat) -> bool + Send + 'static,
    {
        Self::spawn_with(TimeFormatPaths::for_user()?, move |next| {
            next.map_or(true, &mut on_choice)
        })
    }
}

/// Follows whether time zones are suggested.
pub struct ZoneSuggestionsWatcher {
    paths: ZoneSuggestionsPaths,
    watcher: DirFileWatcher,
    last: Result<ZoneSuggestions, ActionError>,
}

impl SnapshotWatcher for ZoneSuggestionsWatcher {
    type Snapshot = Result<ZoneSuggestions, ActionError>;

    fn watcher_mut(&mut self) -> &mut impl ChangeSource {
        &mut self.watcher
    }

    fn capture_if_changed(&mut self) -> Option<Self::Snapshot> {
        let next = zone_suggestions::get(&self.paths);
        if next == self.last {
            return None;
        }
        self.last.clone_from(&next);
        Some(next)
    }
}

impl ZoneSuggestionsWatcher {
    /// Delivers the setting at once, and again on the watcher's thread each
    /// time it changes. Returning `false` from `on_change` stops the watcher.
    pub fn spawn_with<F>(paths: ZoneSuggestionsPaths, mut on_change: F) -> Result<WatchHandle, ActionError>
    where
        F: FnMut(Result<ZoneSuggestions, ActionError>) -> bool + Send + 'static,
    {
        let watcher = DirFileWatcher::new(
            paths.config_dir().to_path_buf(),
            vec![ZONE_SUGGESTIONS_FILE_NAME.to_owned()],
        )
        .map_err(|e| ActionError::io(format!("Could not start the zone suggestions watcher: {e}")))?;
        let last = zone_suggestions::get(&paths);
        if !on_change(last.clone()) {
            return Err(ActionError::unavailable("The zone suggestions subscriber closed."));
        }
        spawn_watcher(
            "crowbar-zone-suggestions-watch",
            Self { paths, watcher, last },
            on_change,
        )
    }
}

/// Snapshot emitted by [`InputWatcher`] when `input.json` changes on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputSnapshot {
    /// Raw schema-1 `input.json` settings (`Ok(None)` when absent), or `Err` if invalid.
    pub settings: Result<Option<InputSettings>, ActionError>,
}

impl InputSnapshot {
    fn capture(paths: &InputPaths) -> Self {
        Self {
            settings: input::load_saved(paths),
        }
    }
}

/// Event-driven watcher for `$XDG_CONFIG_HOME/crowbaros/input.json`.
pub struct InputWatcher {
    paths: InputPaths,
    watcher: DirFileWatcher,
    last: InputSnapshot,
}

impl SnapshotWatcher for InputWatcher {
    type Snapshot = InputSnapshot;

    fn watcher_mut(&mut self) -> &mut impl ChangeSource {
        &mut self.watcher
    }

    fn capture_if_changed(&mut self) -> Option<Self::Snapshot> {
        let next = InputSnapshot::capture(&self.paths);
        if next != self.last {
            self.last = next.clone();
            Some(next)
        } else {
            None
        }
    }
}

impl InputWatcher {
    pub fn new(paths: InputPaths) -> Result<Self, ActionError> {
        let watcher = DirFileWatcher::new(paths.config_dir().to_path_buf(), vec![INPUT_FILE_NAME.to_string()])
            .map_err(|e| ActionError::io(format!("Could not start input watcher: {e}")))?;
        let last = InputSnapshot::capture(&paths);
        Ok(Self { paths, watcher, last })
    }

    pub fn for_user() -> Result<Self, ActionError> {
        Self::new(InputPaths::for_user()?)
    }

    pub fn spawn(paths: InputPaths) -> Result<(WatchHandle, mpsc::Receiver<InputSnapshot>), ActionError> {
        let (tx, rx) = mpsc::channel();
        let handle = Self::spawn_with(paths, move |snapshot| tx.send(snapshot).is_ok())?;
        Ok((handle, rx))
    }

    pub fn spawn_with<F>(paths: InputPaths, on_change: F) -> Result<WatchHandle, ActionError>
    where
        F: FnMut(InputSnapshot) -> bool + Send + 'static,
    {
        spawn_watcher("crowbar-input-watch", Self::new(paths)?, on_change)
    }

    pub fn wait_change(&mut self, timeout: Duration) -> Option<InputSnapshot> {
        self.wait_for_change(timeout).ok().flatten()
    }
}

/// Snapshot emitted by [`PowerWatcher`] when `power.json` changes on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PowerSnapshot {
    /// Raw schema-1 `power.json` settings (`Ok(None)` when absent), or `Err` if invalid.
    pub settings: Result<Option<PowerSettings>, ActionError>,
}

impl PowerSnapshot {
    fn capture(paths: &PowerPaths) -> Self {
        Self {
            settings: power::load_saved(paths),
        }
    }
}

/// Event-driven watcher for `$XDG_CONFIG_HOME/crowbaros/power.json`.
pub struct PowerWatcher {
    paths: PowerPaths,
    watcher: DirFileWatcher,
    last: PowerSnapshot,
}

impl SnapshotWatcher for PowerWatcher {
    type Snapshot = PowerSnapshot;

    fn watcher_mut(&mut self) -> &mut impl ChangeSource {
        &mut self.watcher
    }

    fn capture_if_changed(&mut self) -> Option<Self::Snapshot> {
        let next = PowerSnapshot::capture(&self.paths);
        if next != self.last {
            self.last = next.clone();
            Some(next)
        } else {
            None
        }
    }
}

impl PowerWatcher {
    pub fn new(paths: PowerPaths) -> Result<Self, ActionError> {
        let watcher = DirFileWatcher::new(paths.config_dir().to_path_buf(), vec![POWER_FILE_NAME.to_string()])
            .map_err(|e| ActionError::io(format!("Could not start power watcher: {e}")))?;
        let last = PowerSnapshot::capture(&paths);
        Ok(Self { paths, watcher, last })
    }

    pub fn for_user() -> Result<Self, ActionError> {
        Self::new(PowerPaths::for_user()?)
    }

    pub fn spawn(paths: PowerPaths) -> Result<(WatchHandle, mpsc::Receiver<PowerSnapshot>), ActionError> {
        let (tx, rx) = mpsc::channel();
        let handle = Self::spawn_with(paths, move |snapshot| tx.send(snapshot).is_ok())?;
        Ok((handle, rx))
    }

    pub fn spawn_with<F>(paths: PowerPaths, on_change: F) -> Result<WatchHandle, ActionError>
    where
        F: FnMut(PowerSnapshot) -> bool + Send + 'static,
    {
        spawn_watcher("crowbar-power-watch", Self::new(paths)?, on_change)
    }

    pub fn wait_change(&mut self, timeout: Duration) -> Option<PowerSnapshot> {
        self.wait_for_change(timeout).ok().flatten()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdleArtSnapshot {
    pub settings: Result<Option<IdleArtSettings>, ActionError>,
}

impl IdleArtSnapshot {
    fn capture(paths: &IdleArtPaths) -> Self {
        Self {
            settings: idle_art::load_saved(paths),
        }
    }
}

pub struct IdleArtWatcher {
    paths: IdleArtPaths,
    watcher: DirFileWatcher,
    last: IdleArtSnapshot,
}

impl SnapshotWatcher for IdleArtWatcher {
    type Snapshot = IdleArtSnapshot;

    fn watcher_mut(&mut self) -> &mut impl ChangeSource {
        &mut self.watcher
    }

    fn capture_if_changed(&mut self) -> Option<Self::Snapshot> {
        let next = IdleArtSnapshot::capture(&self.paths);
        if next != self.last {
            self.last = next.clone();
            Some(next)
        } else {
            None
        }
    }
}

impl IdleArtWatcher {
    pub fn new(paths: IdleArtPaths) -> Result<Self, ActionError> {
        let watcher = DirFileWatcher::new(paths.config_dir().to_path_buf(), vec![IDLE_ART_FILE_NAME.to_string()])
            .map_err(|e| ActionError::io(format!("Could not start idle-art watcher: {e}")))?;
        let last = IdleArtSnapshot::capture(&paths);
        Ok(Self { paths, watcher, last })
    }

    pub fn spawn_with<F>(paths: IdleArtPaths, on_change: F) -> Result<WatchHandle, ActionError>
    where
        F: FnMut(IdleArtSnapshot) -> bool + Send + 'static,
    {
        spawn_watcher("crowbar-idle-art-watch", Self::new(paths)?, on_change)
    }
}
