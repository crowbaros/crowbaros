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
    dirs: HashMap<i32, PathBuf>,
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
        let new = found.iter().filter(|d| !self.dirs.values().any(|w| w == *d)).count();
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
            },
        );
        for (i, path) in found.iter().enumerate() {
            match self.watch_dir(path) {
                Ok(wd) => self.hold(owner, wd),
                // A folder that went while Lever walked is not watched.
                Err(_) if i > 0 => {}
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
        let wd = self.inotify.add_watch(path, MASK)?;
        self.dirs.entry(wd).or_insert_with(|| path.to_path_buf());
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
            .filter(|(_, dir)| dir.starts_with(path))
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

    /// What changed since the last look, each with the scopes it is for.
    pub fn drain(&mut self) -> Vec<(FileEvent, Vec<String>)> {
        let batch = self.inotify.read(READ_BOUND);
        let mut out = Vec::new();
        for ev in batch.events {
            if ev.mask & libc::IN_IGNORED != 0 {
                self.forget(ev.wd);
                continue;
            }
            let Some(dir) = self.dirs.get(&ev.wd).cloned() else {
                continue;
            };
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
        out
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
            for (ev, owners) in files.drain() {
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
