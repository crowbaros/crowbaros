use std::os::fd::OwnedFd;
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crowbar_theme::ActiveTheme;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::pipe::PipeFlags;

use super::inotify::DirFileWatcher;
use crate::appearance::{self, Appearance, AppearancePaths, AppearancePreferences, AppearanceRevision};
use crate::error::{ActionError, ErrorKind};
use crate::input::{self, INPUT_FILE_NAME, InputPaths, InputSettings};
use crate::power::{self, POWER_FILE_NAME, PowerPaths, PowerSettings};

/// Coalesce back-to-back atomic writes (for example `appearance.json` followed
/// by `current-theme.json` in one action) into a single reload notification.
const COALESCE_WINDOW: Duration = Duration::from_millis(60);

fn timespec_from_duration(d: Duration) -> Timespec {
    Timespec {
        tv_sec: d.as_secs().min(i64::MAX as u64) as i64,
        tv_nsec: i64::from(d.subsec_nanos()),
    }
}

/// Snapshot emitted by [`AppearanceWatcher`] when appearance files change on disk.
#[derive(Clone, Debug)]
pub struct AppearanceSnapshot {
    pub revision: Result<AppearanceRevision, ActionError>,
    /// Raw schema-1 `appearance.json` preferences, or `Err` if the file became invalid.
    pub preferences: Result<Option<AppearancePreferences>, ActionError>,
    /// Effective appearance (defaults when `appearance.json` is absent), or `Err` if invalid.
    pub appearance: Result<Appearance, ActionError>,
    /// Live `ActiveTheme` resolved by `crowbar-theme`.
    pub active_theme: ActiveTheme,
}

impl AppearanceSnapshot {
    fn capture(paths: &AppearancePaths) -> Self {
        let (revision, active_theme) = match appearance::load_for_edit(paths) {
            Ok((revision, active)) => (Ok(revision), active),
            Err(error) => (Err(error), appearance::load_active_theme(paths)),
        };
        let preferences = revision
            .as_ref()
            .map(|value| value.saved().cloned())
            .map_err(Clone::clone);
        let appearance = revision
            .as_ref()
            .map(AppearanceRevision::legacy_appearance)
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

/// Handle keeping a spawned settings watcher thread alive. Dropping the handle
/// wakes and joins the background watcher cleanly.
pub struct WatchHandle {
    stop_write: Option<OwnedFd>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for WatchHandle {
    fn drop(&mut self) {
        if let Some(fd) = self.stop_write.take() {
            let _ = rustix::io::write(&fd, &[1u8]);
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

/// Alias retained for callers of [`AppearanceWatcher::spawn`] and [`AppearanceWatcher::spawn_with`].
pub type AppearanceWatchHandle = WatchHandle;

/// Shared trait for file-backed setting watchers that block in `poll(2)` on a
/// [`DirFileWatcher`] and emit typed snapshots when the observed state changes.
trait SnapshotWatcher: Send + 'static {
    type Snapshot: Clone + Send + 'static;

    fn watcher_mut(&mut self) -> &mut DirFileWatcher;
    fn capture_if_changed(&mut self) -> Option<Self::Snapshot>;
    fn retry_pending(&self) -> bool {
        false
    }
}

fn wait_change_generic<W: SnapshotWatcher>(instance: &mut W, timeout: Duration) -> Option<W::Snapshot> {
    let deadline = Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return None;
        }
        let retry = instance.retry_pending();
        let ts = timespec_from_duration(if retry {
            remaining.min(COALESCE_WINDOW)
        } else {
            remaining
        });
        let revents = {
            let mut fds = [PollFd::new(instance.watcher_mut(), PollFlags::IN)];
            match poll(&mut fds, Some(&ts)) {
                Err(Errno::INTR) => continue,
                Ok(0) if retry => {
                    if let Some(next) = instance.capture_if_changed() {
                        return Some(next);
                    }
                    continue;
                }
                Err(_) | Ok(0) => return None,
                Ok(_) => fds[0].revents(),
            }
        };
        if revents.intersects(PollFlags::ERR | PollFlags::NVAL | PollFlags::HUP) {
            return None;
        }
        if !revents.contains(PollFlags::IN) {
            continue;
        }
        if !instance.watcher_mut().drain_changed() {
            continue;
        }
        let settle_until = Instant::now() + COALESCE_WINDOW;
        while let Some(rem) = settle_until.checked_duration_since(Instant::now()) {
            if rem < Duration::from_millis(1) {
                break;
            }
            let ts = timespec_from_duration(rem);
            let ready = {
                let mut settle_fds = [PollFd::new(instance.watcher_mut(), PollFlags::IN)];
                poll(&mut settle_fds, Some(&ts)).is_ok_and(|n| n > 0)
            };
            if ready {
                let _ = instance.watcher_mut().drain_changed();
            } else {
                break;
            }
        }
        if let Some(next) = instance.capture_if_changed() {
            return Some(next);
        }
    }
}

fn spawn_watcher<W, F>(thread_name: &str, mut instance: W, on_change: F) -> Result<WatchHandle, ActionError>
where
    W: SnapshotWatcher,
    F: FnMut(W::Snapshot) -> bool + Send + 'static,
{
    let (stop_read, stop_write) = rustix::pipe::pipe_with(PipeFlags::NONBLOCK | PipeFlags::CLOEXEC)
        .map_err(|e| ActionError::io(format!("Could not create watcher stop pipe: {e}")))?;
    let thread = thread::Builder::new()
        .name(thread_name.into())
        .spawn(move || {
            run_watch_loop(&mut instance, stop_read, on_change);
        })
        .map_err(|e| ActionError::io(format!("Could not spawn {thread_name} thread: {e}")))?;
    Ok(WatchHandle {
        stop_write: Some(stop_write),
        thread: Some(thread),
    })
}

/// Event-driven watcher for the person's appearance files (`appearance.json`,
/// `current-theme.json`, and `wallpaper.rgba`).
pub struct AppearanceWatcher {
    paths: AppearancePaths,
    watcher: DirFileWatcher,
    last: AppearanceSnapshot,
}

impl SnapshotWatcher for AppearanceWatcher {
    type Snapshot = AppearanceSnapshot;

    fn watcher_mut(&mut self) -> &mut DirFileWatcher {
        &mut self.watcher
    }

    fn capture_if_changed(&mut self) -> Option<Self::Snapshot> {
        let next = AppearanceSnapshot::capture(&self.paths);
        if !next.matches_observed(&self.last) {
            self.last = next.clone();
            (!self.retry_pending()).then_some(next)
        } else {
            None
        }
    }

    fn retry_pending(&self) -> bool {
        self.last
            .revision
            .as_ref()
            .is_err_and(|error| error.kind == ErrorKind::Conflict)
    }
}

impl AppearanceWatcher {
    pub fn new(paths: AppearancePaths) -> Result<Self, ActionError> {
        let watcher = DirFileWatcher::new(
            paths.config_dir().to_path_buf(),
            vec![
                crowbar_theme::store::APPEARANCE_FILE_NAME.to_string(),
                crowbar_theme::store::CURRENT_THEME_FILE_NAME.to_string(),
                crowbar_theme::wallpaper::FILE_NAME.to_string(),
            ],
        )
        .map_err(|e| ActionError::io(format!("Could not start appearance watcher: {e}")))?;
        let last = AppearanceSnapshot::capture(&paths);
        Ok(Self { paths, watcher, last })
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
        wait_change_generic(self, timeout)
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

    fn watcher_mut(&mut self) -> &mut DirFileWatcher {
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
        wait_change_generic(self, timeout)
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

    fn watcher_mut(&mut self) -> &mut DirFileWatcher {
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
        wait_change_generic(self, timeout)
    }
}

fn run_watch_loop<W, F>(instance: &mut W, stop_read: OwnedFd, mut on_change: F)
where
    W: SnapshotWatcher,
    F: FnMut(W::Snapshot) -> bool,
{
    loop {
        let retry = instance
            .retry_pending()
            .then(|| timespec_from_duration(COALESCE_WINDOW));
        let (stop_revents, watch_revents) = {
            let mut pfds = [
                PollFd::new(&stop_read, PollFlags::IN),
                PollFd::new(instance.watcher_mut(), PollFlags::IN),
            ];
            match poll(&mut pfds, retry.as_ref()) {
                Err(Errno::INTR) => continue,
                Ok(0) => {
                    if let Some(next) = instance.capture_if_changed()
                        && !on_change(next)
                    {
                        break;
                    }
                    continue;
                }
                Err(_) => break,
                Ok(_) => (pfds[0].revents(), pfds[1].revents()),
            }
        };
        if stop_revents.intersects(PollFlags::IN | PollFlags::HUP | PollFlags::ERR | PollFlags::NVAL) {
            break;
        }
        if watch_revents.intersects(PollFlags::ERR | PollFlags::NVAL | PollFlags::HUP) {
            break;
        }
        if !watch_revents.contains(PollFlags::IN) {
            continue;
        }
        if !instance.watcher_mut().drain_changed() {
            continue;
        }
        // Coalesce paired file writes while still waking immediately on stop.
        let settle_until = Instant::now() + COALESCE_WINDOW;
        while let Some(rem) = settle_until.checked_duration_since(Instant::now()) {
            if rem < Duration::from_millis(1) {
                break;
            }
            let ts = timespec_from_duration(rem);
            let settle_revents = {
                let mut settle_pfds = [
                    PollFd::new(&stop_read, PollFlags::IN),
                    PollFd::new(instance.watcher_mut(), PollFlags::IN),
                ];
                match poll(&mut settle_pfds, Some(&ts)) {
                    Ok(n) if n > 0 => Some((settle_pfds[0].revents(), settle_pfds[1].revents())),
                    _ => None,
                }
            };
            let Some((stop_r, watch_r)) = settle_revents else {
                break;
            };
            if stop_r.intersects(PollFlags::IN | PollFlags::HUP | PollFlags::ERR | PollFlags::NVAL) {
                return;
            }
            if watch_r.intersects(PollFlags::ERR | PollFlags::NVAL | PollFlags::HUP) {
                return;
            }
            if watch_r.contains(PollFlags::IN) {
                let _ = instance.watcher_mut().drain_changed();
            }
        }
        if let Some(next) = instance.capture_if_changed()
            && !on_change(next)
        {
            break;
        }
    }
}
