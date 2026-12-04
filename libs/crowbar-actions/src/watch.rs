// SPDX-License-Identifier: MIT
//! Event-driven Linux `inotify` watcher for setting files on disk.
//!
//! Programs that show a setting on screen (such as Studio Settings) watch the
//! config directory where actions atomically commit files. Because the config
//! directory may not exist yet on a fresh account, [`DirFileWatcher`] watches
//! the deepest existing ancestor and promotes the watch as directories appear.

use crate::appearance::{self, Appearance, AppearancePaths, AppearancePreferences};
use crate::error::ActionError;
use crate::input::{self, InputPaths, InputSettings};
use crate::power::{self, PowerPaths, PowerSettings};
use crowbar_theme::ActiveTheme;
use std::ffi::CString;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const TARGET_MASK: u32 = libc::IN_MODIFY
    | libc::IN_CLOSE_WRITE
    | libc::IN_CREATE
    | libc::IN_MOVED_TO
    | libc::IN_DELETE
    | libc::IN_DELETE_SELF
    | libc::IN_MOVE_SELF;

const ANCESTOR_MASK: u32 = libc::IN_CREATE | libc::IN_MOVED_TO | libc::IN_DELETE_SELF | libc::IN_MOVE_SELF;

/// Coalesce back-to-back atomic writes (for example `appearance.json` followed
/// by `current-theme.json` in one action) into a single reload notification.
const COALESCE_WINDOW: Duration = Duration::from_millis(60);

/// Non-blocking Linux `inotify` watcher for a specific set of filenames inside
/// one target directory, with automatic ancestor promotion.
pub struct DirFileWatcher {
    fd: OwnedFd,
    dir: PathBuf,
    filenames: Vec<String>,
    watched_path: Option<PathBuf>,
    at_target: bool,
    wd: Option<libc::c_int>,
}

impl DirFileWatcher {
    pub fn new(dir: PathBuf, filenames: Vec<String>) -> io::Result<Self> {
        // SAFETY: `inotify_init1` takes only flag bits and returns a new fd or -1.
        let raw = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `raw` is a valid owned file descriptor from `inotify_init1`.
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        let mut watcher = Self {
            fd,
            dir,
            filenames,
            watched_path: None,
            at_target: false,
            wd: None,
        };
        watcher.rearm();
        Ok(watcher)
    }

    pub fn fd(&self) -> RawFd {
        self.fd.as_raw_fd()
    }

    fn matches_name(&self, name: &str) -> bool {
        self.filenames.is_empty() || self.filenames.iter().any(|wanted| wanted == name)
    }

    /// Drains all pending `inotify` events and returns `true` when a watched
    /// file changed or the target directory was newly created.
    pub fn drain_changed(&mut self) -> bool {
        let mut buf = [0u8; 4096];
        let mut changed = false;
        let mut needs_rearm = false;

        loop {
            // SAFETY: reading from our owned non-blocking inotify fd into `buf`.
            let n = unsafe { libc::read(self.fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if n < 0 {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::WouldBlock {
                    break;
                }
                if err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                break;
            }
            if n == 0 {
                break;
            }
            let n = n as usize;
            let mut offset = 0;
            while offset + size_of::<libc::inotify_event>() <= n {
                // SAFETY: `read_unaligned` reads an `inotify_event` header inside `buf`.
                let event = unsafe { std::ptr::read_unaligned(buf.as_ptr().add(offset).cast::<libc::inotify_event>()) };
                let header_len = size_of::<libc::inotify_event>();
                let name_len = event.len as usize;
                let end = offset.saturating_add(header_len).saturating_add(name_len).min(n);
                let name = if name_len > 0 && offset + header_len <= end {
                    let raw_name = &buf[offset + header_len..end];
                    let nul = raw_name.iter().position(|&b| b == 0).unwrap_or(raw_name.len());
                    std::str::from_utf8(&raw_name[..nul]).ok()
                } else {
                    None
                };

                if event.mask & libc::IN_Q_OVERFLOW != 0 {
                    changed = true;
                    needs_rearm = true;
                    self.watched_path = None;
                } else if self.wd == Some(event.wd) {
                    if event.mask & (libc::IN_DELETE_SELF | libc::IN_MOVE_SELF | libc::IN_IGNORED) != 0 {
                        needs_rearm = true;
                        // Force `rearm()` to reinstall on the current inode even if the
                        // directory was moved aside and recreated at the same pathname.
                        self.watched_path = None;
                        if event.mask & libc::IN_IGNORED != 0 {
                            self.wd = None;
                        }
                        if self.at_target {
                            changed = true;
                        }
                    } else if self.at_target {
                        match name {
                            Some(name) if self.matches_name(name) => changed = true,
                            None => changed = true,
                            _ => {}
                        }
                    } else {
                        needs_rearm = true;
                    }
                }

                offset = offset.saturating_add(header_len).saturating_add(name_len);
            }
        }

        if needs_rearm && self.rearm() {
            changed = true;
        }
        changed
    }

    fn rearm(&mut self) -> bool {
        let mut promoted = false;
        for _ in 0..16 {
            let Some((desired_path, at_target)) = deepest_existing_dir(&self.dir) else {
                break;
            };
            if self.watched_path.as_ref() == Some(&desired_path) && self.at_target == at_target && self.wd.is_some() {
                break;
            }
            let mask = if at_target { TARGET_MASK } else { ANCESTOR_MASK };
            let new_wd = match add_watch(self.fd.as_raw_fd(), &desired_path, mask) {
                Ok(wd) => wd,
                Err(err) => {
                    eprintln!(
                        "crowbar-actions: failed to add inotify watch for {}: {err}",
                        desired_path.display()
                    );
                    break;
                }
            };
            if let Some(old_wd) = self.wd
                && new_wd != old_wd
            {
                // SAFETY: removing an active watch descriptor on our inotify fd.
                unsafe {
                    let _ = libc::inotify_rm_watch(self.fd.as_raw_fd(), old_wd);
                }
            }
            if at_target && !self.at_target {
                promoted = true;
            }
            self.watched_path = Some(desired_path.clone());
            self.at_target = at_target;
            self.wd = Some(new_wd);

            if deepest_existing_dir(&self.dir).as_ref().map(|(p, _)| p) == Some(&desired_path) {
                break;
            }
        }
        promoted
    }
}

fn deepest_existing_dir(target: &Path) -> Option<(PathBuf, bool)> {
    if target.is_dir() {
        return Some((target.to_path_buf(), true));
    }
    let mut cur = target.parent();
    while let Some(dir) = cur {
        if dir.is_dir() {
            return Some((dir.to_path_buf(), false));
        }
        cur = dir.parent();
    }
    None
}

fn add_watch(fd: RawFd, path: &Path, mask: u32) -> io::Result<libc::c_int> {
    let c_path = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains interior NUL byte"))?;
    // SAFETY: `c_path` is a valid NUL-terminated path and `fd` is our inotify fd.
    let wd = unsafe { libc::inotify_add_watch(fd, c_path.as_ptr(), mask) };
    if wd < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(wd)
    }
}

/// Snapshot emitted by [`AppearanceWatcher`] when appearance files change on disk.
#[derive(Clone, Debug)]
pub struct AppearanceSnapshot {
    /// Raw schema-1 `appearance.json` preferences, or `Err` if the file became invalid.
    pub preferences: Result<Option<AppearancePreferences>, ActionError>,
    /// Effective appearance (defaults when `appearance.json` is absent), or `Err` if invalid.
    pub appearance: Result<Appearance, ActionError>,
    /// Live `ActiveTheme` resolved by `crowbar-theme`.
    pub active_theme: ActiveTheme,
}

impl AppearanceSnapshot {
    fn capture(paths: &AppearancePaths) -> Self {
        let preferences = appearance::load_preferences(paths);
        let custom_wallpaper = paths.custom_wallpaper_path().is_file();
        let appearance = preferences
            .as_ref()
            .map(|opt| Appearance::from_preferences(&opt.clone().unwrap_or_default(), custom_wallpaper))
            .map_err(Clone::clone);
        let active_theme = appearance::load_active_theme(paths);
        Self {
            preferences,
            appearance,
            active_theme,
        }
    }

    fn matches_observed(&self, other: &Self) -> bool {
        self.preferences == other.preferences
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
            let byte = [1u8];
            // SAFETY: writing one wake byte to our own non-blocking pipe fd.
            unsafe {
                let _ = libc::write(fd.as_raw_fd(), byte.as_ptr().cast(), 1);
            }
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
}

fn wait_change_generic<W: SnapshotWatcher>(instance: &mut W, timeout: Duration) -> Option<W::Snapshot> {
    let deadline = Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return None;
        }
        let wait_ms = remaining.as_millis().min(i32::MAX as u128) as libc::c_int;
        let mut pfd = libc::pollfd {
            fd: instance.watcher_mut().fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: polling a single valid stack `pollfd`.
        let rc = unsafe { libc::poll(&mut pfd, 1, wait_ms) };
        if rc < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return None;
        }
        if rc == 0 {
            return None;
        }
        if pfd.revents & (libc::POLLERR | libc::POLLNVAL | libc::POLLHUP) != 0 {
            return None;
        }
        if pfd.revents & libc::POLLIN == 0 {
            continue;
        }
        if !instance.watcher_mut().drain_changed() {
            continue;
        }
        // Brief coalescing window so paired writes collapse into one snapshot.
        let settle_until = Instant::now() + COALESCE_WINDOW;
        while let Some(rem) = settle_until.checked_duration_since(Instant::now()) {
            let ms = rem.as_millis().min(i32::MAX as u128) as libc::c_int;
            if ms == 0 {
                break;
            }
            let mut settle_pfd = libc::pollfd {
                fd: instance.watcher_mut().fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: polling a single valid stack `pollfd`.
            let r = unsafe { libc::poll(&mut settle_pfd, 1, ms) };
            if r > 0 {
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
    let (stop_read, stop_write) = make_pipe()?;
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
/// `current-theme.json`, and `wallpaper.raw`).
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
            Some(next)
        } else {
            None
        }
    }
}

impl AppearanceWatcher {
    pub fn new(paths: AppearancePaths) -> Result<Self, ActionError> {
        let watcher = DirFileWatcher::new(
            paths.config_dir().to_path_buf(),
            vec![
                "appearance.json".to_string(),
                "current-theme.json".to_string(),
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
        let watcher = DirFileWatcher::new(paths.config_dir().to_path_buf(), vec!["input.json".to_string()])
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
        let watcher = DirFileWatcher::new(paths.config_dir().to_path_buf(), vec!["power.json".to_string()])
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

fn make_pipe() -> Result<(OwnedFd, OwnedFd), ActionError> {
    let mut fds = [0 as libc::c_int; 2];
    // SAFETY: `pipe2` initializes both elements of `fds` on success.
    let rc = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC) };
    if rc < 0 {
        return Err(ActionError::io(format!(
            "Could not create watcher stop pipe: {}",
            io::Error::last_os_error()
        )));
    }
    // SAFETY: both descriptors are newly created owned fds.
    unsafe { Ok((OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1]))) }
}

fn run_watch_loop<W, F>(instance: &mut W, stop_read: OwnedFd, mut on_change: F)
where
    W: SnapshotWatcher,
    F: FnMut(W::Snapshot) -> bool,
{
    loop {
        let mut pfds = [
            libc::pollfd {
                fd: stop_read.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: instance.watcher_mut().fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        // SAFETY: polling a valid 2-element stack array of `pollfd`.
        let rc = unsafe { libc::poll(pfds.as_mut_ptr(), pfds.len() as libc::nfds_t, -1) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }
        if pfds[0].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
            break;
        }
        if pfds[1].revents & (libc::POLLERR | libc::POLLNVAL | libc::POLLHUP) != 0 {
            break;
        }
        if pfds[1].revents & libc::POLLIN == 0 {
            continue;
        }
        if !instance.watcher_mut().drain_changed() {
            continue;
        }
        // Coalesce paired file writes while still waking immediately on stop.
        let settle_until = Instant::now() + COALESCE_WINDOW;
        while let Some(rem) = settle_until.checked_duration_since(Instant::now()) {
            let ms = rem.as_millis().min(i32::MAX as u128) as libc::c_int;
            if ms == 0 {
                break;
            }
            let mut settle_pfds = [
                libc::pollfd {
                    fd: stop_read.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: instance.watcher_mut().fd(),
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            // SAFETY: polling a valid 2-element stack array of `pollfd`.
            let r = unsafe { libc::poll(settle_pfds.as_mut_ptr(), settle_pfds.len() as libc::nfds_t, ms) };
            if r <= 0 {
                break;
            }
            if settle_pfds[0].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
                return;
            }
            if settle_pfds[1].revents & (libc::POLLERR | libc::POLLNVAL | libc::POLLHUP) != 0 {
                return;
            }
            if settle_pfds[1].revents & libc::POLLIN != 0 {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::appearance::{AppearanceSetArgs, Theme, Wallpaper, set};
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_paths(label: &str) -> (PathBuf, AppearancePaths) {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("cb-actions-watch-{label}-{}-{stamp}-{id}", std::process::id()));
        let cfg = root.join("xdg/crowbaros");
        let sys = root.join("system-themes");
        fs::create_dir_all(&sys).unwrap();
        // Deliberately do NOT create `cfg` yet to test ancestor promotion.
        let paths = AppearancePaths::in_dir(cfg, sys);
        (root, paths)
    }

    #[test]
    fn watcher_detects_first_save_and_subsequent_reduced_motion_only_change() {
        let (root, paths) = temp_paths("first-and-motion");
        let (handle, rx) = AppearanceWatcher::spawn(paths.clone()).unwrap();

        set(
            &paths,
            &AppearanceSetArgs {
                theme: Some(Theme::Light),
                wallpaper: Some(Wallpaper::Nightwatch),
                ..Default::default()
            },
        )
        .unwrap();

        let snap1 = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("watcher should report initial save");
        let app1 = snap1.appearance.unwrap();
        assert_eq!(app1.theme, Theme::Light);
        assert_eq!(app1.wallpaper, Wallpaper::Nightwatch);
        assert_eq!(snap1.active_theme.theme_id, "nullkeel-light");

        // Changing reduced_motion alone also triggers a watcher update.
        set(
            &paths,
            &AppearanceSetArgs {
                reduced_motion: Some(false),
                ..Default::default()
            },
        )
        .unwrap();

        let snap2 = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("watcher should report reduced_motion change");
        let app2 = snap2.appearance.unwrap();
        assert_eq!(app2.theme, Theme::Light);
        assert!(!app2.reduced_motion);

        drop(handle);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn watcher_rearms_when_config_dir_is_replaced_in_place() {
        let (root, paths) = temp_paths("dir-replaced");
        set(
            &paths,
            &AppearanceSetArgs {
                theme: Some(Theme::Light),
                ..Default::default()
            },
        )
        .unwrap();

        let mut watcher = AppearanceWatcher::new(paths.clone()).unwrap();

        // Move the watched directory aside and immediately recreate a fresh directory
        // at the exact same pathname before the watcher drains inotify events.
        let moved = root.join("xdg/crowbaros-old");
        fs::rename(paths.config_dir(), &moved).unwrap();
        fs::create_dir_all(paths.config_dir()).unwrap();

        // Drain the IN_MOVE_SELF rearm; this may or may not produce an immediate
        // snapshot depending on timing, so ignore any intermediate snapshot and
        // verify a subsequent write into the replacement directory is observed.
        let _ = watcher.wait_change(Duration::from_millis(200));

        set(
            &paths,
            &AppearanceSetArgs {
                theme: Some(Theme::WarmPaper),
                ..Default::default()
            },
        )
        .unwrap();

        let snap = watcher
            .wait_change(Duration::from_secs(2))
            .expect("watcher must observe writes inside replacement directory");
        assert_eq!(snap.appearance.unwrap().theme, Theme::WarmPaper);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn input_and_power_watchers_detect_initial_creation_and_updates() {
        use crate::fulcrum::SocketFulcrumBridge;
        use crate::input::{self, InputSetArgs};
        use crate::power::{self, PowerSetArgs};

        let (root, app_paths) = temp_paths("input-power");
        let input_paths = InputPaths::in_dir(app_paths.config_dir().to_path_buf());
        let power_paths = PowerPaths::in_dir(app_paths.config_dir().to_path_buf());
        let offline = SocketFulcrumBridge::disabled();

        let (input_handle, input_rx) = InputWatcher::spawn(input_paths.clone()).unwrap();
        let (power_handle, power_rx) = PowerWatcher::spawn(power_paths.clone()).unwrap();

        input::set_with(
            &input_paths,
            &InputSetArgs {
                layout: Some("gb".into()),
                natural_scroll: Some(true),
                ..Default::default()
            },
            &offline,
        )
        .unwrap();

        let is = input_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("input watcher should report first write")
            .settings
            .unwrap()
            .unwrap();
        assert_eq!(is.layout, "gb");
        assert!(is.natural_scroll);

        power::set_with(
            &power_paths,
            &PowerSetArgs {
                lock_after_secs: Some(900),
                suspend_after_secs: Some(3600),
            },
            &offline,
        )
        .unwrap();

        let ps = power_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("power watcher should report first write")
            .settings
            .unwrap()
            .unwrap();
        assert_eq!(ps.lock_after_secs, 900);
        assert_eq!(ps.suspend_after_secs, 3600);

        drop(input_handle);
        drop(power_handle);
        let _ = fs::remove_dir_all(&root);
    }
}
