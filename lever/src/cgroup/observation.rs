use crate::sys;
use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

#[derive(Clone)]
pub(super) struct Directory {
    pub(super) path: PathBuf,
    device: u64,
    inode: u64,
}

pub(super) struct OpenDirectory {
    file: fs::File,
    pub(super) path: PathBuf,
}

impl OpenDirectory {
    pub(super) fn vacant(&self) -> bool {
        self.file.metadata().is_ok_and(|meta| meta.nlink() == 0) || GroupState::read(&self.path) == GroupState::Empty
    }
}

impl Directory {
    pub(super) fn identity(&self) -> (u64, u64) {
        (self.device, self.inode)
    }

    pub(super) fn claim(path: PathBuf) -> io::Result<Self> {
        match fs::create_dir(&path) {
            Ok(()) => {}
            Err(error)
                if error.kind() == io::ErrorKind::AlreadyExists && GroupState::read(&path) == GroupState::Empty => {}
            Err(error) => return Err(error),
        }
        Self::identify(path)
    }

    pub(super) fn identify(path: PathBuf) -> io::Result<Self> {
        let meta = fs::symlink_metadata(&path)?;
        if !meta.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotADirectory,
                "Expected a control group.",
            ));
        }
        Ok(Self {
            path,
            device: meta.dev(),
            inode: meta.ino(),
        })
    }

    fn matches(&self, meta: &fs::Metadata) -> bool {
        meta.is_dir() && meta.dev() == self.device && meta.ino() == self.inode
    }

    pub(super) fn check_identity(&self) -> io::Result<bool> {
        match fs::symlink_metadata(&self.path) {
            Ok(meta) => Ok(self.matches(&meta)),
            Err(error) if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => Ok(false),
            Err(error) => Err(error),
        }
    }

    pub(super) fn current(&self) -> bool {
        self.check_identity().unwrap_or(false)
    }

    pub(super) fn current_or_missing(&self) -> bool {
        match fs::symlink_metadata(&self.path) {
            Ok(meta) => self.matches(&meta),
            Err(error) => error.kind() == io::ErrorKind::NotFound,
        }
    }

    pub(super) fn open_verified(&self) -> Option<OpenDirectory> {
        let dir = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_PATH)
            .open(&self.path)
            .ok()?;
        let meta = dir.metadata().ok()?;
        if !self.matches(&meta) || !self.current() {
            return None;
        }
        let path = PathBuf::from(format!("/proc/self/fd/{}/.", dir.as_raw_fd()));
        Some(OpenDirectory { file: dir, path })
    }

    pub(super) fn with_verified_dir<T>(&self, use_dir: impl FnOnce(&Path) -> T) -> Option<T> {
        let dir = self.open_verified()?;
        Some(use_dir(&dir.path))
    }
}

pub(super) fn number(dir: &Path, file: &str, key: &str) -> Option<u64> {
    let read = fs::read_to_string(dir.join(file)).ok()?;
    if key.is_empty() {
        return read.trim().parse().ok();
    }
    let mut rows = read.lines().filter_map(|line| {
        let mut fields = line.split_whitespace();
        if fields.next()? != key {
            return None;
        }
        let value = fields.next()?.parse().ok()?;
        fields.next().is_none().then_some(value)
    });
    let value = rows.next()?;
    rows.next().is_none().then_some(value)
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum GroupState {
    Empty,
    Populated,
    Unavailable,
    Missing,
    Displaced,
}

impl GroupState {
    pub(super) fn vacant(self) -> bool {
        matches!(self, Self::Empty | Self::Missing)
    }

    pub(super) fn verified(dir: &Directory) -> Self {
        Self::observe(&dir.path, Some(dir))
    }

    pub(super) fn read(path: &Path) -> Self {
        Self::observe(path, None)
    }

    fn observe(path: &Path, expected: Option<&Directory>) -> Self {
        match fs::symlink_metadata(path) {
            Ok(meta) if !meta.is_dir() || expected.is_some_and(|dir| !dir.matches(&meta)) => return Self::Displaced,
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Self::Missing,
            Err(error) if error.kind() == io::ErrorKind::NotADirectory => return Self::Displaced,
            Err(_) => return Self::Unavailable,
        }
        let state = Self::population(path).unwrap_or_else(|| Self::check_members(path));
        if expected.is_some_and(|dir| !dir.current()) {
            return Self::Unavailable;
        }
        state
    }

    fn population(path: &Path) -> Option<Self> {
        match number(path, "cgroup.events", "populated")? {
            0 => Some(Self::Empty),
            1 => Some(Self::Populated),
            _ => Some(Self::Unavailable),
        }
    }

    fn check_members(path: &Path) -> Self {
        let mut nested = Self::Empty;
        let mut found = false;
        let complete = visit_members(
            path,
            |child| {
                let Some(state) = Self::population(child) else {
                    return true;
                };
                if state != Self::Empty && nested != Self::Populated {
                    nested = state;
                }
                false
            },
            |_| found = true,
        );
        if found || nested == Self::Populated {
            Self::Populated
        } else if complete {
            nested
        } else {
            Self::Unavailable
        }
    }
}

fn read_members(dir: &Path, mut visit: impl FnMut(u32), mut descend: impl FnMut(PathBuf)) -> bool {
    let mut complete = true;
    match fs::read_to_string(dir.join("cgroup.procs")) {
        Ok(procs) => {
            for line in procs.lines() {
                match line.trim().parse::<u32>() {
                    Ok(pid) => visit(pid),
                    Err(_) => complete = false,
                }
            }
        }
        Err(_) => complete = false,
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for entry in entries {
        let Ok(entry) = entry else {
            complete = false;
            continue;
        };
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => descend(entry.path()),
            Ok(kind) if kind.is_file() => {}
            _ => complete = false,
        }
    }
    complete
}

pub(super) fn visit_members(dir: &Path, mut include: impl FnMut(&Path) -> bool, mut visit: impl FnMut(u32)) -> bool {
    let mut dirs = vec![dir.to_owned()];
    let mut complete = true;
    while let Some(path) = dirs.pop() {
        complete &= read_members(&path, &mut visit, |child| {
            if include(&child) {
                dirs.push(child);
            }
        });
    }
    complete
}

#[derive(Default, Clone, Copy, Eq, PartialEq)]
enum Enumeration {
    #[default]
    Complete,
    Unverified,
    Uncounted,
}

#[derive(Default)]
pub(crate) struct Membership {
    pub(crate) pids: Vec<u32>,
    enumeration: Enumeration,
}

enum Visit {
    Read(PathBuf),
    CheckPopulation(usize),
}

impl Membership {
    pub(super) fn complete(&self) -> bool {
        self.enumeration == Enumeration::Complete
    }

    pub(super) fn mark_unverified(&mut self) {
        if self.complete() {
            self.enumeration = Enumeration::Unverified;
        }
    }

    pub(super) fn unverified() -> Self {
        Self {
            pids: Vec::new(),
            enumeration: Enumeration::Unverified,
        }
    }

    pub(super) fn earlier(dir: &Directory, session: Option<&Directory>, departing: bool) -> Self {
        let displaced = || session.is_some_and(|live| !live.current_or_missing());
        if displaced() {
            return Self::unverified();
        }
        let action = dir.path.join("project-action");
        let found = Self::read(
            dir,
            || {
                departing
                    || session.is_some_and(|live| !GroupState::verified(live).vacant())
                    || !GroupState::read(&action).vacant()
            },
            |child| child == action || session.is_some_and(|live| child == live.path),
        );
        if displaced() { Self::unverified() } else { found }
    }

    pub(super) fn session_unresolved(dir: &Directory) -> bool {
        Self::read(dir, || false, |_| false).enumeration != Enumeration::Complete
    }

    fn read(dir: &Directory, separate: impl FnOnce() -> bool, excluded: impl Fn(&Path) -> bool) -> Self {
        if !dir.current() {
            return if GroupState::verified(dir).vacant() {
                Self::default()
            } else {
                Self::unverified()
            };
        }
        let separate = separate();
        let mut found = Self::default();
        let mut complete = true;
        let mut occupied = false;
        let mut pending = vec![Visit::Read(dir.path.clone())];
        while let Some(step) = pending.pop() {
            let path = match step {
                Visit::CheckPopulation(before) => {
                    if before == found.pids.len() {
                        found.enumeration = Enumeration::Uncounted;
                    }
                    continue;
                }
                Visit::Read(path) => path,
            };
            match GroupState::population(&path) {
                Some(GroupState::Empty) => continue,
                Some(GroupState::Populated) if !separate || path != dir.path => {
                    occupied = true;
                    pending.push(Visit::CheckPopulation(found.pids.len()));
                }
                _ => {}
            }
            complete &= read_members(
                &path,
                |pid| found.pids.push(pid),
                |child| {
                    if !excluded(&child) {
                        pending.push(Visit::Read(child));
                    }
                },
            );
        }
        if !dir.current() {
            return Self::unverified();
        }
        if !complete && found.enumeration == Enumeration::Complete {
            found.enumeration = if occupied {
                Enumeration::Uncounted
            } else {
                Enumeration::Unverified
            };
        }
        found
    }
}

#[derive(Default)]
pub(super) struct Background {
    pub(super) workers: HashSet<(u32, u64)>,
    enumeration: Enumeration,
}

impl Background {
    pub(super) fn observe(departing: Option<(u32, u64)>, mut members: impl FnMut() -> Membership) -> Self {
        let mut work = Self::default();
        for _ in 0..3 {
            let scan = members();
            work.workers.clear();
            work.enumeration = scan.enumeration;
            let mut retry = false;
            for pid in scan.pids {
                match sys::retired_worker(pid) {
                    Ok(Some(birth)) if departing != Some((pid, birth)) => {
                        work.workers.insert((pid, birth));
                    }
                    Ok(_) => {}
                    Err(_) => retry = true,
                }
            }
            if !retry {
                return work;
            }
        }
        work.enumeration = Enumeration::Uncounted;
        work
    }

    pub(super) fn present(&self) -> bool {
        !self.workers.is_empty() || self.enumeration == Enumeration::Uncounted
    }

    pub(super) fn may_remain(&self) -> bool {
        !self.workers.is_empty() || self.enumeration != Enumeration::Complete
    }

    pub(super) fn count(&self) -> Option<usize> {
        (self.enumeration == Enumeration::Complete).then_some(self.workers.len())
    }
}

pub(crate) fn has_commands(mut members: impl FnMut() -> Vec<u32>) -> bool {
    Background::observe(None, || Membership {
        pids: members(),
        ..Membership::default()
    })
    .present()
}
