// SPDX-License-Identifier: MIT
//! Where the copies are, whose each is, and which one a command is using.
//!
//! A copy is a folder named by its ID. One being made ends in `.new` and one
//! being removed in `.gone`, so an interruption leaves no folder a later
//! action takes for a copy. A [`Lock`] ends when it is dropped, even while a
//! program this process is just starting still holds the file open.
//!
//! The lock file is made with the copy, never by a later action, and goes
//! last, after the record of whose the copy is. Whoever removes a copy holds
//! it throughout, and [`Store::begin`] leaves such a copy alone. What cannot
//! be removed, or not soon, never keeps an action from its own work.

use super::{Watch, isolation, tree};
use crate::error::ActionError;
use crowbar_ipc::cgroup::{
    CgroupCaller, DEFAULT_LEVER_CGROUP_PATH, caller_from_proc_cgroup_bytes_under, is_valid_thread_cgroup_name,
};
use rustix::fs::{AtFlags, FlockOperation, Mode, OFlags, RenameFlags, flock, mkdirat, openat, renameat_with, unlinkat};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};
use std::ffi::{OsStr, OsString};
use std::fs::{DirBuilder, File};
use std::io::Read;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(super) const ROOT: &str = "root";
pub(super) const KEPT: &str = "kept";
pub(super) const INDEX: &str = "index";
pub(super) const RECORD: &str = "record.json";
pub(super) const LOCK: &str = "lock";
const LOCK_TRIES: u32 = 10;
const LOCK_PAUSE: Duration = Duration::from_millis(20);
const NEW: &str = ".new";
const GONE: &str = ".gone";
const ID_PREFIX: &str = "c-";
const ID_RANDOM: usize = 8;

pub(super) const ID_PATTERN: &str = "^c-[0-9A-Za-z]{8}$";
pub(super) const MAX_COPIES: usize = 16;
pub(super) const MAX_COPIES_OF_A_THREAD: usize = 2;

/// Who asks for a copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Caller {
    /// The person's own program, which may use every copy.
    Person,
    /// A thread, by its ID, which may use only the copies it made.
    Thread(String),
}

impl Caller {
    pub(super) fn read(named: Option<String>, cgroup: &[u8]) -> Result<Self, ActionError> {
        let unknown = || ActionError::permission_denied("Could not tell which thread asks for a system copy.");
        let named = named.filter(|thread| !thread.is_empty());
        if named
            .as_deref()
            .is_some_and(|thread| !is_valid_thread_cgroup_name(thread))
        {
            return Err(unknown());
        }
        match caller_from_proc_cgroup_bytes_under(cgroup, DEFAULT_LEVER_CGROUP_PATH) {
            CgroupCaller::Thread(thread) => Ok(Self::Thread(thread)),
            CgroupCaller::Other => Ok(named.map_or(Self::Person, Self::Thread)),
            CgroupCaller::Lever if named.is_some() => Ok(named.map_or(Self::Person, Self::Thread)),
            CgroupCaller::Lever | CgroupCaller::UnderLever => Err(unknown()),
            CgroupCaller::StartedByBus => Err(ActionError::permission_denied(
                "The session bus started this program, so it can't use system copies. Run it in Foot.",
            )),
        }
    }

    fn thread(&self) -> Option<&str> {
        match self {
            Self::Person => None,
            Self::Thread(thread) => Some(thread),
        }
    }

    fn may_use(&self, record: Option<&Record>) -> bool {
        match self {
            Self::Person => true,
            Self::Thread(thread) => record.is_some_and(|record| record.thread.as_ref() == Some(thread)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Record {
    pub(super) version: u32,
    pub(super) created: i64,
    pub(super) thread: Option<String>,
}

impl Record {
    pub(super) fn new(caller: &Caller) -> Self {
        Self {
            version: 1,
            created: jiff::Timestamp::now().as_second(),
            thread: caller.thread().map(str::to_owned),
        }
    }

    fn read(folder: &File) -> Option<Self> {
        let mut bytes = Vec::new();
        tree::open_file(folder, Path::new(RECORD))
            .ok()?
            .take(4096)
            .read_to_end(&mut bytes)
            .ok()?;
        serde_json::from_slice(&bytes).ok().filter(|r: &Self| r.version == 1)
    }
}

pub(super) fn valid_id(id: &str) -> bool {
    id.strip_prefix(ID_PREFIX)
        .is_some_and(|random| random.len() == ID_RANDOM && random.bytes().all(|b| b.is_ascii_alphanumeric()))
}

pub(super) fn failed(what: &str, error: impl Into<std::io::Error>) -> ActionError {
    let error = error.into();
    ActionError::io(format!("Could not {what}: {error}"))
}

pub(super) struct Lock(File);

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = flock(&self.0, FlockOperation::Unlock);
    }
}

fn lock_soon(folder: &File, making: OFlags) -> rustix::io::Result<Option<Lock>> {
    lock_soon_with(folder, making, || std::thread::sleep(LOCK_PAUSE))
}

pub(super) fn lock_soon_with(
    folder: &File,
    making: OFlags,
    mut pause: impl FnMut(),
) -> rustix::io::Result<Option<Lock>> {
    for _ in 0..LOCK_TRIES {
        if let Some(lock) = lock(folder, making)? {
            return Ok(Some(lock));
        }
        pause();
    }
    Ok(None)
}

fn lock(folder: &File, making: OFlags) -> rustix::io::Result<Option<Lock>> {
    let file: File = openat(
        folder,
        LOCK,
        OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOFOLLOW | making,
        Mode::from_raw_mode(0o600),
    )?
    .into();
    match flock(&file, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(Some(Lock(file))),
        Err(Errno::WOULDBLOCK) => Ok(None),
        Err(error) => Err(error),
    }
}

fn in_use(folder: &File) -> bool {
    tree::open_file(folder, Path::new(LOCK)).is_ok_and(|file| {
        let lock = flock(&file, FlockOperation::NonBlockingLockShared).map(|()| Lock(file));
        matches!(lock, Err(Errno::WOULDBLOCK))
    })
}

fn new_id() -> std::io::Result<String> {
    const LETTERS: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut random = [0; ID_RANDOM];
    File::open("/dev/urandom")?.read_exact(&mut random)?;
    let letters = random.map(|byte| char::from(LETTERS[usize::from(byte) % LETTERS.len()]));
    Ok(ID_PREFIX.chars().chain(letters).collect())
}

fn unfinished(name: &OsStr) -> Option<(&str, &str)> {
    let name = name.to_str()?;
    [NEW, GONE]
        .into_iter()
        .find_map(|end| Some((name.strip_suffix(end).filter(|id| valid_id(id))?, end)))
}

pub(super) struct Held {
    pub(super) folder: File,
    pub(super) path: PathBuf,
    _lock: Lock,
}

pub(super) struct Listed {
    pub(super) id: String,
    pub(super) record: Option<Record>,
    pub(super) in_use: bool,
}

pub(super) struct Store {
    path: PathBuf,
    folder: File,
}

impl Store {
    pub(super) fn make(path: &Path) -> Result<Self, ActionError> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)
            .map_err(|error| failed("make the folder for system copies", error))?;
        Self::open(path)?.ok_or_else(|| ActionError::unavailable("The folder for system copies went away."))
    }

    pub(super) fn open(path: &Path) -> Result<Option<Self>, ActionError> {
        let folder = match rustix::fs::open(
            path,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Err(Errno::NOENT) => return Ok(None),
            other => File::from(other.map_err(|error| failed("open the folder for system copies", error))?),
        };
        let meta = folder
            .metadata()
            .map_err(|error| failed("read the folder for system copies", error))?;
        if meta.uid() != rustix::process::geteuid().as_raw() || meta.mode() & 0o077 != 0 {
            return Err(ActionError::permission_denied(format!(
                "Only this account may open {}. Correct its owner and permissions first.",
                path.display()
            )));
        }
        Ok(Some(Self {
            path: path.to_owned(),
            folder,
        }))
    }

    pub(super) fn folder(&self) -> &File {
        &self.folder
    }

    fn alone(&self) -> Result<Lock, ActionError> {
        lock_soon(&self.folder, OFlags::CREATE)
            .map_err(|error| failed("lock the folder for system copies", error))?
            .ok_or_else(|| ActionError::conflict("Another system copy is being made. Try again once it is ready."))
    }

    pub(super) fn begin(&self, cancelled: &dyn Fn() -> bool) -> Result<Lock, ActionError> {
        let lock = self.alone()?;
        let watch = Watch::tidying(cancelled);
        for name in self.names()?.iter().filter(|name| unfinished(name).is_some()) {
            if watch.over().is_some() {
                break;
            }
            let _ = self.clear(name, &watch);
        }
        Ok(lock)
    }

    fn names(&self) -> Result<Vec<OsString>, ActionError> {
        tree::names(&self.folder).map_err(|error| failed("read the folder for system copies", error))
    }

    fn open_copy(&self, name: &OsStr) -> Result<Option<File>, ActionError> {
        match tree::open_folder(&self.folder, name) {
            Err(Errno::NOENT) => Ok(None),
            other => other.map(Some).map_err(|error| failed("open a system copy", error)),
        }
    }

    fn remove(&self, name: &OsStr, folder: &File, watch: &Watch<'_>) -> Result<(), ActionError> {
        let every = || {
            let mut names = tree::names(folder)?;
            names.sort_by_key(|name| (name == LOCK, name == RECORD));
            for name in names {
                tree::remove(folder, &name, &|| watch.over().is_some())?;
            }
            tree::unless_gone(unlinkat(&self.folder, name, AtFlags::REMOVEDIR))
        };
        every().map_err(|error| {
            let rest = "Not all of the system copy was removed. The next create or discard clears the rest.";
            match watch.check(rest) {
                Err(stopped) if error == Errno::CANCELED => stopped,
                _ => failed(&format!("remove all of {}", self.path.join(name).display()), error),
            }
        })
    }

    fn clear(&self, name: &OsStr, watch: &Watch<'_>) -> Result<bool, ActionError> {
        let Some(folder) = self.open_copy(name)? else {
            return Ok(false);
        };
        let _lock = match lock(&folder, OFlags::empty()) {
            Err(Errno::NOENT) => None,
            Ok(None) => return Err(in_use_by_another()),
            other => other.map_err(|error| failed("lock the system copy", error))?,
        };
        self.remove(name, &folder, watch).map(|()| true)
    }

    fn records(&self) -> Result<Vec<(String, File, Option<Record>)>, ActionError> {
        let mut found = Vec::new();
        for name in self.names()? {
            if let Some(id) = name.to_str().filter(|id| valid_id(id))
                && let Some(folder) = self.open_copy(&name)?
            {
                let record = Record::read(&folder);
                found.push((id.to_owned(), folder, record));
            }
        }
        Ok(found)
    }

    pub(super) fn list(&self, caller: &Caller) -> Result<Vec<Listed>, ActionError> {
        let own = self
            .records()?
            .into_iter()
            .filter(|(_, _, record)| caller.may_use(record.as_ref()));
        Ok(own
            .map(|(id, folder, record)| Listed {
                id,
                in_use: in_use(&folder),
                record,
            })
            .collect())
    }

    pub(super) fn unfinished(&self, caller: &Caller) -> Result<Vec<String>, ActionError> {
        let left = |name: &OsString| {
            let (id, end) = unfinished(name)?;
            let folder = tree::open_folder(&self.folder, name).ok()?;
            let worked_on = in_use(if end == NEW { &self.folder } else { &folder });
            (!worked_on && caller.may_use(Record::read(&folder).as_ref())).then(|| id.to_owned())
        };
        Ok(self.names()?.iter().filter_map(left).collect())
    }

    pub(super) fn room_for(&self, caller: &Caller) -> Result<(), ActionError> {
        let every = self.records()?;
        let own = every
            .iter()
            .filter(|(_, _, record)| caller.may_use(record.as_ref()))
            .count();
        if matches!(caller, Caller::Thread(_)) && own >= MAX_COPIES_OF_A_THREAD {
            return Err(ActionError::conflict(format!(
                "This thread already has {MAX_COPIES_OF_A_THREAD} system copies. Discard one first."
            )));
        }
        if every.len() >= MAX_COPIES {
            return Err(ActionError::conflict(format!(
                "There are already {MAX_COPIES} system copies. The person can list and discard them with crowbar system-copy."
            )));
        }
        Ok(())
    }

    pub(super) fn start(&self) -> Result<(String, File), ActionError> {
        let io = |error| failed("make a folder for the system copy", error);
        loop {
            let id = new_id().map_err(io)?;
            let name = format!("{id}{NEW}");
            match mkdirat(&self.folder, &name, Mode::RWXU) {
                Err(Errno::EXIST) => {}
                made => {
                    let opened = made.and_then(|()| tree::open_folder(&self.folder, OsStr::new(&name)));
                    return Ok((id, opened.map_err(|error| io(error.into()))?));
                }
            }
        }
    }

    pub(super) fn finish(&self, id: &str) -> Result<(), ActionError> {
        self.rename(&format!("{id}{NEW}"), id)
            .map_err(|error| failed("finish the system copy", error))
    }

    pub(super) fn abandon(&self, id: &str) -> Result<(), ActionError> {
        self.clear(OsStr::new(&format!("{id}{NEW}")), &Watch::tidying(&|| false))
            .map(drop)
    }

    fn rename(&self, from: &str, to: &str) -> rustix::io::Result<()> {
        renameat_with(&self.folder, from, &self.folder, to, RenameFlags::NOREPLACE)
    }

    pub(super) fn hold(&self, id: &str, caller: &Caller) -> Result<Held, ActionError> {
        let name = OsStr::new(id);
        let folder = self.open_copy(name)?.ok_or_else(|| no_copy(id))?;
        if !caller.may_use(Record::read(&folder).as_ref()) {
            return Err(not_the_callers());
        }
        let lock = match lock_soon(&folder, OFlags::empty()) {
            Err(Errno::NOENT) => None,
            Ok(None) => return Err(in_use_by_another()),
            other => other.map_err(|error| failed("lock the system copy", error))?,
        };
        let place = |file: &File| file.metadata().map(|meta| (meta.dev(), meta.ino())).ok();
        let now = self.open_copy(name)?.ok_or_else(|| no_copy(id))?;
        if place(&now).is_none() || place(&now) != place(&folder) {
            return Err(no_copy(id));
        }
        let path = self.path.join(id);
        let lock = lock.ok_or_else(|| {
            ActionError::corrupt_state(format!("This system copy lost its lock. Delete {}.", path.display()))
        })?;
        if let Ok(root) = tree::open(&folder, Path::new(ROOT), OFlags::PATH | OFlags::DIRECTORY) {
            isolation::end_leftovers(&root)?;
        }
        Ok(Held {
            folder,
            path,
            _lock: lock,
        })
    }

    pub(super) fn discard(&self, id: &str, caller: &Caller, watch: &Watch<'_>) -> Result<(), ActionError> {
        match self.hold(id, caller) {
            Ok(held) => {
                let gone = format!("{id}{GONE}");
                self.rename(id, &gone)
                    .map_err(|error| failed("discard the system copy", error))?;
                self.remove(OsStr::new(&gone), &held.folder, watch)?;
            }
            Err(refused) if !self.clear_unfinished(id, caller, watch)? => return Err(refused),
            Err(_) => {}
        }
        let _ = self.begin(watch.cancelled);
        Ok(())
    }

    fn clear_unfinished(&self, id: &str, caller: &Caller, watch: &Watch<'_>) -> Result<bool, ActionError> {
        for end in [GONE, NEW] {
            let name = OsString::from(format!("{id}{end}"));
            let Some(folder) = self.open_copy(&name)? else {
                continue;
            };
            if !caller.may_use(Record::read(&folder).as_ref()) {
                return Err(not_the_callers());
            }
            let _alone = if end == NEW { Some(self.alone()?) } else { None };
            return self.clear(&name, watch);
        }
        Ok(false)
    }
}

fn in_use_by_another() -> ActionError {
    ActionError::conflict("Something else is using this system copy. Stop it or wait for it to end.")
}

fn not_the_callers() -> ActionError {
    ActionError::permission_denied("Another thread or the person made this system copy.")
}

fn no_copy(id: &str) -> ActionError {
    ActionError::invalid_input(format!("There is no system copy {id}."))
}
