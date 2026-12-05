//! A thread's project folder, watched for the waits on a file (ADR 0052).
//!
//! One `inotify` instance holds every scope Lever watches. A scope is one
//! folder, alone or with every folder under it, and belongs to one wait.
//! Each folder is watched once however many scopes hold it.
//!
//! What keeps an event inside the folder a scope names:
//! - Lever never follows a symbolic link: it walks the folder by what each
//!   entry is, not what it points at, and watches with `IN_DONT_FOLLOW`. A
//!   link inside the project to a folder outside it is not entered.
//! - An event's path is the watched folder's path with the entry's name, so
//!   it is a path under the scope's folder.
//! - A folder moved away is no longer watched under its old path; one moved
//!   in is watched under its new one.
//! - Before an event is passed on, the folder it came from must still be
//!   what its path names: the same folder (device and inode), reached
//!   through no link. A folder whose parent was moved out of the project,
//!   or replaced with a link, fails that, and is no longer watched. So does
//!   every folder, looked at again, when the kernel's queue overflowed.
//!
//! Bounds: a scope watches at most [`MAX_DIRS_PER_SCOPE`] folders and Lever
//! at most [`MAX_DIRS`]. A whole project does not go into `.git`; a scope set
//! on `.git` itself does.

use crate::inotify::Inotify;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsStr;
use std::io;
use std::os::fd::RawFd;
use std::path::{Path, PathBuf};

/// The most folders one scope watches.
pub const MAX_DIRS_PER_SCOPE: usize = 1024;
/// The most folders Lever watches for every scope together.
pub const MAX_DIRS: usize = 8192;
/// The most Lever reads of what changed each time it wakes.
const READ_BOUND: usize = 256 * 1024;
/// A folder a whole project's scope does not go into.
const SKIPPED: &str = ".git";

const MASK: u32 = libc::IN_CREATE
    | libc::IN_CLOSE_WRITE
    | libc::IN_DELETE
    | libc::IN_MOVED_FROM
    | libc::IN_MOVED_TO
    | libc::IN_DELETE_SELF
    | libc::IN_MOVE_SELF
    | libc::IN_ONLYDIR
    | libc::IN_DONT_FOLLOW
    | libc::IN_EXCL_UNLINK;

/// How a file changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileChange {
    /// Made, or moved in.
    Created,
    /// Closed after it was written.
    Written,
    /// Removed, or moved away.
    Removed,
}

impl FileChange {
    pub fn name(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Written => "written",
            Self::Removed => "removed",
        }
    }
}

/// A change to an entry of a watched folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEvent {
    pub path: PathBuf,
    pub change: FileChange,
}

struct Scope {
    dir: PathBuf,
    recursive: bool,
    wds: HashSet<i32>,
    /// The watch on `dir` itself. Without it the scope hears nothing.
    root_wd: Option<i32>,
}

/// A folder Lever watches, as it was when Lever began to.
struct Watched {
    path: PathBuf,
    dev: u64,
    ino: u64,
}

impl Watched {
    /// Whether `path` still names this folder, through no link.
    fn still_there(&self) -> bool {
        use std::os::unix::fs::MetadataExt;
        self.path.canonicalize().is_ok_and(|real| real == self.path)
            && std::fs::symlink_metadata(&self.path)
                .is_ok_and(|m| m.is_dir() && m.dev() == self.dev && m.ino() == self.ino)
    }
}

/// What one look at the project files found.
#[derive(Debug, Default)]
pub struct Drained {
    /// Each change, with the scopes it is for.
    pub events: Vec<(FileEvent, Vec<String>)>,
    /// Scopes whose own folder is gone, moved, or no longer what its path
    /// names, with that folder and whether the scope took all under it.
    /// They are no longer watched.
    pub lost: Vec<(String, PathBuf, bool)>,
    /// More changes wait to be read.
    pub more: bool,
}

impl Scope {
    /// Whether an entry at `path` is this scope's.
    fn covers(&self, path: &Path) -> bool {
        if !self.recursive {
            return path.parent() == Some(self.dir.as_path());
        }
        match path.strip_prefix(&self.dir) {
            Ok(rest) => {
                // Inside `.git` under the scope's folder is none of it.
                let mut parts = rest.components();
                parts.next_back();
                !rest.as_os_str().is_empty() && !parts.any(|c| c.as_os_str() == SKIPPED)
            }
            Err(_) => false,
        }
    }
}

pub struct ProjectFiles {
    inotify: Inotify,
    dirs: HashMap<i32, Watched>,
    refs: HashMap<i32, usize>,
    scopes: HashMap<String, Scope>,
}

impl ProjectFiles {
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            inotify: Inotify::new()?,
            dirs: HashMap::new(),
            refs: HashMap::new(),
            scopes: HashMap::new(),
        })
    }

    pub fn raw_fd(&self) -> RawFd {
        self.inotify.raw_fd()
    }

    pub fn is_empty(&self) -> bool {
        self.scopes.is_empty()
    }

    pub fn has_scope(&self, owner: &str) -> bool {
        self.scopes.contains_key(owner)
    }

    /// How many folders are watched.
    #[cfg(test)]
    pub fn watched(&self) -> usize {
        self.dirs.len()
    }

    /// Watches `dir` for `owner`: alone, or with every folder under it.
    pub fn add_scope(&mut self, owner: &str, dir: &Path, recursive: bool) -> Result<(), String> {
        self.remove_scope(owner);
        let meta = std::fs::symlink_metadata(dir).map_err(|e| format!("Lever cannot watch {}: {e}", dir.display()))?;
        if !meta.is_dir() {
            return Err(format!("{} is not a folder.", dir.display()));
        }
        // No link on the way to it, either.
        if dir.canonicalize().ok().as_deref() != Some(dir) {
            return Err(format!("{} goes through a link. Lever watches no link.", dir.display()));
        }
        let found = if recursive {
            walk(dir, MAX_DIRS_PER_SCOPE).ok_or_else(|| {
                format!(
                    "{} holds more than {MAX_DIRS_PER_SCOPE} folders, more than Lever watches for one wait. Name a narrower 'path'.",
                    dir.display()
                )
            })?
        } else {
            vec![dir.to_path_buf()]
        };
        let new = found
            .iter()
            .filter(|d| !self.dirs.values().any(|w| w.path == **d))
            .count();
        if self.dirs.len() + new > MAX_DIRS {
            return Err(format!(
                "Lever watches {MAX_DIRS} folders for waits already, the most it watches. End a wait on a file first."
            ));
        }
        self.scopes.insert(
            owner.to_string(),
            Scope {
                dir: dir.to_path_buf(),
                recursive,
                wds: HashSet::new(),
                root_wd: None,
            },
        );
        for (i, path) in found.iter().enumerate() {
            match self.watch_dir(path) {
                Ok(wd) => {
                    self.hold(owner, wd);
                    if i == 0
                        && let Some(scope) = self.scopes.get_mut(owner)
                    {
                        scope.root_wd = Some(wd);
                    }
                }
                // A folder that went while Lever walked is not watched, nor
                // one the person's account may not read, as the Agent
                // cannot either. Anything else, as the account's limit on
                // watches, leaves part of the folder unheard, so the wait is
                // refused.
                Err(err)
                    if i > 0
                        && (matches!(err.kind(), io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied)
                            || err.raw_os_error() == Some(libc::ENOTDIR)) => {}
                Err(err) => {
                    self.remove_scope(owner);
                    return Err(format!("Lever cannot watch {}: {err}", path.display()));
                }
            }
        }
        Ok(())
    }

    pub fn remove_scope(&mut self, owner: &str) {
        if let Some(scope) = self.scopes.remove(owner) {
            for wd in scope.wds {
                self.release(wd);
            }
        }
    }

    fn watch_dir(&mut self, path: &Path) -> io::Result<i32> {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        // The folder is opened, never through a link at its end, and the
        // watch is put on what was opened: what Lever records of it is the
        // folder watched, whatever is put at its path meanwhile.
        let folder = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_PATH | libc::O_NOFOLLOW | libc::O_DIRECTORY | libc::O_CLOEXEC)
            .open(path)?;
        let meta = folder.metadata()?;
        let opened = PathBuf::from(format!("/proc/self/fd/{}", folder.as_raw_fd()));
        let wd = self.inotify.add_watch(&opened, MASK & !libc::IN_DONT_FOLLOW)?;
        self.dirs.entry(wd).or_insert_with(|| Watched {
            path: path.to_path_buf(),
            dev: meta.dev(),
            ino: meta.ino(),
        });
        Ok(wd)
    }

    fn hold(&mut self, owner: &str, wd: i32) {
        if let Some(scope) = self.scopes.get_mut(owner)
            && scope.wds.insert(wd)
        {
            *self.refs.entry(wd).or_default() += 1;
        }
    }

    fn release(&mut self, wd: i32) {
        let left = match self.refs.get_mut(&wd) {
            Some(n) => {
                *n = n.saturating_sub(1);
                *n
            }
            None => 0,
        };
        if left == 0 {
            self.refs.remove(&wd);
            if self.dirs.remove(&wd).is_some() {
                self.inotify.rm_watch(wd);
            }
        }
    }

    /// Stops watching `wd`, for every scope: the folder is gone or moved.
    fn forget(&mut self, wd: i32) {
        for scope in self.scopes.values_mut() {
            scope.wds.remove(&wd);
        }
        self.refs.remove(&wd);
        if self.dirs.remove(&wd).is_some() {
            self.inotify.rm_watch(wd);
        }
    }

    /// Stops watching `path` and every folder under it.
    fn forget_tree(&mut self, path: &Path) {
        let gone: Vec<i32> = self
            .dirs
            .iter()
            .filter(|(_, dir)| dir.path.starts_with(path))
            .map(|(wd, _)| *wd)
            .collect();
        for wd in gone {
            self.forget(wd);
        }
    }

    /// Watches a folder made, or moved in, at `path` for each scope that
    /// takes every folder under its own, within the bounds.
    fn follow_new_dir(&mut self, path: &Path) {
        if path.file_name() == Some(OsStr::new(SKIPPED)) {
            return;
        }
        let owners: Vec<String> = self
            .scopes
            .iter()
            .filter(|(_, s)| s.recursive && s.covers(path))
            .map(|(o, _)| o.clone())
            .collect();
        for owner in owners {
            let room = MAX_DIRS_PER_SCOPE.saturating_sub(self.scopes.get(&owner).map_or(0, |s| s.wds.len()));
            // A scope that has no room for the whole new folder takes none of it.
            let Some(found) = walk(path, room) else {
                continue;
            };
            for dir in found {
                if self.dirs.len() >= MAX_DIRS {
                    return;
                }
                if let Ok(wd) = self.watch_dir(&dir) {
                    self.hold(&owner, wd);
                }
            }
        }
    }

    /// Stops watching each folder that is no longer what its path names.
    fn forget_what_moved(&mut self) {
        let moved: Vec<PathBuf> = self
            .dirs
            .values()
            .filter(|w| !w.still_there())
            .map(|w| w.path.clone())
            .collect();
        for path in moved {
            self.forget_tree(&path);
        }
    }

    /// The scopes whose own folder is no longer watched, taken out, with
    /// their folders.
    fn take_lost(&mut self) -> Vec<(String, PathBuf, bool)> {
        let lost: Vec<(String, PathBuf, bool)> = self
            .scopes
            .iter()
            .filter(|(_, s)| s.root_wd.is_none_or(|wd| !self.dirs.contains_key(&wd)))
            .map(|(o, s)| (o.clone(), s.dir.clone(), s.recursive))
            .collect();
        for (owner, _, _) in &lost {
            self.remove_scope(owner);
        }
        lost
    }

    /// What changed since the last look.
    pub fn drain(&mut self) -> Drained {
        let batch = self.inotify.read(READ_BOUND);
        if batch.overflowed {
            // The moves that would have told are lost: look at every folder.
            self.forget_what_moved();
        }
        let mut out = Vec::new();
        // Whether each folder an event came from is still what its path names.
        let mut checked: HashMap<i32, bool> = HashMap::new();
        for ev in batch.events {
            if ev.mask & libc::IN_IGNORED != 0 {
                self.forget(ev.wd);
                continue;
            }
            let Some(watched) = self.dirs.get(&ev.wd) else {
                continue;
            };
            let dir = watched.path.clone();
            if !*checked.entry(ev.wd).or_insert_with(|| watched.still_there()) {
                self.forget_tree(&dir);
                continue;
            }
            if ev.mask & (libc::IN_DELETE_SELF | libc::IN_MOVE_SELF) != 0 {
                self.forget_tree(&dir);
                continue;
            }
            let Some(name) = ev.name else {
                continue;
            };
            let path = dir.join(&name);
            let is_dir = ev.mask & libc::IN_ISDIR != 0;
            let change = if ev.mask & (libc::IN_CREATE | libc::IN_MOVED_TO) != 0 {
                FileChange::Created
            } else if ev.mask & libc::IN_CLOSE_WRITE != 0 {
                FileChange::Written
            } else if ev.mask & (libc::IN_DELETE | libc::IN_MOVED_FROM) != 0 {
                FileChange::Removed
            } else {
                continue;
            };
            if is_dir {
                match change {
                    FileChange::Removed => self.forget_tree(&path),
                    FileChange::Created => self.follow_new_dir(&path),
                    FileChange::Written => {}
                }
            }
            let owners: Vec<String> = self
                .scopes
                .iter()
                .filter(|(_, scope)| scope.covers(&path))
                .map(|(owner, _)| owner.clone())
                .collect();
            if !owners.is_empty() {
                out.push((FileEvent { path, change }, owners));
            }
        }
        Drained {
            events: out,
            lost: self.take_lost(),
            more: batch.more,
        }
    }
}

/// `dir` and every folder under it, not through a link and not into `.git`
/// below `dir`, or `None` when there are more than `max`.
fn walk(dir: &Path, max: usize) -> Option<Vec<PathBuf>> {
    if max == 0 {
        return None;
    }
    let mut found = vec![dir.to_path_buf()];
    let mut queue = VecDeque::from([dir.to_path_buf()]);
    while let Some(next) = queue.pop_front() {
        let Ok(entries) = std::fs::read_dir(&next) else {
            continue;
        };
        for entry in entries.flatten() {
            // What the entry is, not what a link points at.
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if !kind.is_dir() || entry.file_name() == SKIPPED {
                continue;
            }
            if found.len() >= max {
                return None;
            }
            found.push(entry.path());
            queue.push_back(entry.path());
        }
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys;
    use std::time::{Duration, Instant};

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "crowbar-lever-files-{tag}-{}-{}",
            std::process::id(),
            sys::random_hex(4)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    /// What changed within a second, for `owner`.
    fn changes_for(files: &mut ProjectFiles, owner: &str) -> Vec<(PathBuf, FileChange)> {
        let deadline = Instant::now() + Duration::from_secs(1);
        let mut seen = Vec::new();
        while Instant::now() < deadline {
            for (ev, owners) in files.drain().events {
                if owners.iter().any(|o| o == owner) {
                    seen.push((ev.path, ev.change));
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        seen
    }

    #[test]
    fn a_change_in_the_folder_and_in_a_folder_made_after_is_seen() {
        let root = temp_dir("tree");
        std::fs::create_dir_all(root.join("src")).unwrap();
        let mut files = ProjectFiles::new().unwrap();
        files.add_scope("w", &root, true).unwrap();
        std::fs::write(root.join("src/main.rs"), "fn main() {}").unwrap();
        std::fs::create_dir(root.join("out")).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        let _ = files.drain();
        std::fs::write(root.join("out/app"), "x").unwrap();
        std::fs::remove_file(root.join("src/main.rs")).unwrap();
        let seen = changes_for(&mut files, "w");
        assert!(seen.contains(&(root.join("out/app"), FileChange::Written)), "{seen:?}");
        assert!(
            seen.contains(&(root.join("src/main.rs"), FileChange::Removed)),
            "{seen:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_link_to_a_folder_outside_is_never_followed() {
        let root = temp_dir("inside");
        let outside = temp_dir("outside");
        std::os::unix::fs::symlink(&outside, root.join("away")).unwrap();
        let mut files = ProjectFiles::new().unwrap();
        files.add_scope("w", &root, true).unwrap();
        assert_eq!(files.watched(), 1, "only the project folder itself");
        std::fs::write(outside.join("secret"), "x").unwrap();
        std::fs::write(root.join("away/through-link"), "x").unwrap();
        let seen = changes_for(&mut files, "w");
        assert!(seen.is_empty(), "{seen:?}");
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
    }

    /// What `drain` says within a second: the changes for `owner`, and the
    /// scopes lost.
    fn look(files: &mut ProjectFiles, owner: &str) -> (Vec<(PathBuf, FileChange)>, Vec<String>) {
        let deadline = Instant::now() + Duration::from_secs(1);
        let (mut seen, mut lost) = (Vec::new(), Vec::new());
        while Instant::now() < deadline {
            let drained = files.drain();
            for (ev, owners) in drained.events {
                if owners.iter().any(|o| o == owner) {
                    seen.push((ev.path, ev.change));
                }
            }
            lost.extend(drained.lost.into_iter().map(|(owner, _, _)| owner));
            std::thread::sleep(Duration::from_millis(20));
        }
        (seen, lost)
    }

    #[test]
    fn a_folder_whose_unwatched_parent_moved_out_is_no_longer_heard() {
        let root = temp_dir("parent");
        let outside = temp_dir("parent-to");
        std::fs::create_dir_all(root.join("build/output")).unwrap();
        let mut files = ProjectFiles::new().unwrap();
        // Only `output` is watched, not `build`.
        files.add_scope("w", &root.join("build/output"), true).unwrap();
        std::fs::rename(root.join("build"), outside.join("build")).unwrap();
        std::fs::write(outside.join("build/output/app"), "x").unwrap();
        let (seen, lost) = look(&mut files, "w");
        assert!(seen.is_empty(), "{seen:?}");
        assert_eq!(lost, vec!["w".to_string()]);
        assert_eq!(files.watched(), 0);
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[test]
    fn a_scope_whose_folder_is_made_again_is_lost_and_a_link_on_the_way_is_refused() {
        let root = temp_dir("again");
        let outside = temp_dir("again-outside");
        std::fs::create_dir_all(root.join("out")).unwrap();
        let mut files = ProjectFiles::new().unwrap();
        files.add_scope("w", &root.join("out"), true).unwrap();
        std::fs::remove_dir(root.join("out")).unwrap();
        std::fs::create_dir(root.join("out")).unwrap();
        let (_, lost) = look(&mut files, "w");
        assert_eq!(lost, vec!["w".to_string()], "so its wait can watch the new one");
        assert!(files.is_empty());

        std::fs::create_dir_all(outside.join("output")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("build")).unwrap();
        let err = files.add_scope("w", &root.join("build/output"), true).unwrap_err();
        assert!(err.contains("link"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[test]
    fn a_folder_moved_away_is_no_longer_watched_under_its_old_path() {
        let root = temp_dir("moved");
        let outside = temp_dir("moved-to");
        std::fs::create_dir(root.join("sub")).unwrap();
        let mut files = ProjectFiles::new().unwrap();
        files.add_scope("w", &root, true).unwrap();
        std::fs::rename(root.join("sub"), outside.join("sub")).unwrap();
        let seen = changes_for(&mut files, "w");
        assert_eq!(seen, vec![(root.join("sub"), FileChange::Removed)]);
        std::fs::write(outside.join("sub/after"), "x").unwrap();
        let seen = changes_for(&mut files, "w");
        assert!(seen.is_empty(), "{seen:?}");
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[test]
    fn a_scope_is_bounded_and_skips_git() {
        let root = temp_dir("bounded");
        std::fs::create_dir_all(root.join(".git/objects")).unwrap();
        std::fs::create_dir_all(root.join("a")).unwrap();
        let mut files = ProjectFiles::new().unwrap();
        files.add_scope("w", &root, true).unwrap();
        assert_eq!(files.watched(), 2, "the project and a, not .git");
        std::fs::write(root.join(".git/index"), "x").unwrap();
        assert!(changes_for(&mut files, "w").is_empty());
        // `.git` itself, named, is watched.
        files.add_scope("g", &root.join(".git"), false).unwrap();
        std::fs::write(root.join(".git/HEAD"), "x").unwrap();
        assert_eq!(
            changes_for(&mut files, "g"),
            vec![
                (root.join(".git/HEAD"), FileChange::Created),
                (root.join(".git/HEAD"), FileChange::Written)
            ]
        );
        files.remove_scope("g");
        files.remove_scope("w");
        assert_eq!(files.watched(), 0);

        for i in 0..MAX_DIRS_PER_SCOPE {
            std::fs::create_dir(root.join(format!("a/{i}"))).unwrap();
        }
        let err = files.add_scope("w", &root, true).unwrap_err();
        assert!(err.contains("Name a narrower 'path'"), "{err}");
        assert_eq!(files.watched(), 0);
        let _ = std::fs::remove_dir_all(&root);
    }
}
