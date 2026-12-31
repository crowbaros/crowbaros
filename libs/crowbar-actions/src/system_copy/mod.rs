// SPDX-License-Identifier: MIT
//! A copy of the system to act as root in, with no ask and no effect on the
//! real one.
//!
//! The copy is a tree of files the person's account owns, which shares the
//! disk blocks of the system it was made from. A command in it is root only
//! of the namespaces `bwrap` gives it. Nothing here runs with more authority
//! than the person has. Chosen changes reach the real system only through the
//! root helper.

mod apply;
mod build;
mod compare;
mod eligible;
mod filter;
mod hold;
mod index;
mod isolation;
mod run;
mod store;
#[cfg(test)]
mod tests;
mod tree;

pub use apply::{
    SystemCopyAppliedArgs, SystemCopyApplyArgs, SystemCopyRecord, SystemCopyRecords, SystemCopyUndoArgs, applied_at,
    undo_at,
};
pub use build::LeftOut;
pub use compare::{SystemCopyChange, SystemCopyChangeKind, SystemCopyFile};
pub use run::{SystemCopyEnding, SystemCopyRan, SystemCopyRunArgs};
pub use store::Caller;

use crate::error::ActionError;
pub use crowbar_ipc::root_helper::{AppliedChanges, AppliedFile, AppliedFileState, AppliedState};
use crowbar_ipc::root_helper::{ENV_THREAD_ID, OutputStream};
use rustix::fs::{Mode, OFlags, ioctl_ficlone};
use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use store::{INDEX, KEPT, LOCK, RECORD, ROOT, Record, Store, failed};

pub(crate) const ID_PATTERN: &str = store::ID_PATTERN;
pub(crate) const MAX_SECONDS: u64 = run::MAX_SECONDS;
pub(crate) const MAX_WORDS: usize = run::MAX_WORDS;

const WORK_LIMIT: Duration = Duration::from_secs(150);
const TIDY_LIMIT: Duration = Duration::from_secs(3);
const MAX_INDEX: u64 = 512 << 20;
const MAX_PAGE: usize = 160 << 10;
const PAGE_ENTRY: usize = 256;

type Share = fn(&File, &File) -> rustix::io::Result<()>;

/// Typed arguments for `system-copy create`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemCopyCreateArgs {
    #[serde(default)]
    pub delegated: bool,
}

/// Typed arguments for `system-copy list`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemCopyListArgs {}

/// Typed arguments for `system-copy discard`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemCopyDiscardArgs {
    pub id: String,
}

/// Typed arguments for `system-copy changes`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemCopyChangesArgs {
    pub id: String,
    /// How many changes to skip, from an earlier answer's `next`.
    #[serde(default)]
    pub from: usize,
}

/// Typed answer returned by `system-copy create`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemCopyCreated {
    pub id: String,
    /// How many files, folders and links the copy holds.
    pub holds: u64,
    pub left_out: LeftOut,
}

/// One copy in a `system-copy list` answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemCopyInfo {
    pub id: String,
    /// When it was made. It is left out when its record cannot be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<String>,
    /// The thread that made it. The person's own has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub delegated: bool,
    pub in_use: bool,
}

/// Typed answer returned by `system-copy list`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemCopyList {
    pub copies: Vec<SystemCopyInfo>,
    /// The IDs of copies that are not whole and not being worked on: a create
    /// or a discard was cut short, or could not remove all of it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unfinished: Vec<String>,
}

/// Typed answer returned by `system-copy changes`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemCopyChanges {
    /// Names exactly what could be applied, over every page.
    pub digest: String,
    pub can_be_applied: usize,
    pub cannot_be_applied: usize,
    pub changes: Vec<SystemCopyChange>,
    /// Where the next page starts, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<usize>,
}

/// Typed answer returned by `system-copy discard`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemCopyDiscarded {
    pub id: String,
}

#[derive(Clone, Copy)]
pub(crate) struct Watch<'a> {
    cancelled: &'a dyn Fn() -> bool,
    deadline: Instant,
}

impl<'a> Watch<'a> {
    fn new(cancelled: &'a dyn Fn() -> bool) -> Self {
        Self {
            cancelled,
            deadline: Instant::now() + WORK_LIMIT,
        }
    }

    fn tidying(cancelled: &'a dyn Fn() -> bool) -> Self {
        Self {
            cancelled,
            deadline: Instant::now() + TIDY_LIMIT,
        }
    }

    fn over(&self) -> Option<&'static str> {
        if (self.cancelled)() {
            Some("Stopped.")
        } else if Instant::now() >= self.deadline {
            Some("This took too long.")
        } else {
            None
        }
    }

    fn check(&self, outcome: &str) -> Result<(), ActionError> {
        match self.over() {
            Some(why) => Err(ActionError::unavailable(format!("{why} {outcome}"))),
            None => Ok(()),
        }
    }
}

/// The copies one caller may use, and the system they are made from.
#[derive(Clone, Debug)]
pub struct SystemCopies {
    system: PathBuf,
    store: PathBuf,
    bwrap: isolation::Start,
    share: Share,
    caller: Caller,
}

impl SystemCopies {
    /// The copies of this machine's system, for the thread or the person this
    /// process belongs to.
    pub fn for_caller() -> Result<Self, ActionError> {
        let state =
            crowbar_fs::config::crowbar_state_dir().map_err(|error| ActionError::unavailable(error.to_string()))?;
        let cgroup = crate::root_helper::own_cgroup().map_err(|error| failed("tell who asks", error))?;
        Ok(Self {
            system: "/".into(),
            store: state.join("system-copies"),
            bwrap: isolation::bwrap,
            share: |to, from| ioctl_ficlone(to, from),
            caller: Caller::read(std::env::var(ENV_THREAD_ID).ok(), &cgroup)?,
        })
    }

    fn existing(&self, id: &str) -> Result<Store, ActionError> {
        if !store::valid_id(id) {
            return Err(ActionError::invalid_input(
                "Give the ID of a system copy, as system-copy list shows it.",
            ));
        }
        Store::open(&self.store)?.ok_or_else(|| ActionError::invalid_input(format!("There is no system copy {id}.")))
    }

    /// Makes a copy (`system-copy create`).
    pub fn create(&self, cancelled: &dyn Fn() -> bool) -> Result<SystemCopyCreated, ActionError> {
        self.create_for(SystemCopyCreateArgs::default(), cancelled)
    }

    pub(crate) fn create_for(
        &self,
        args: SystemCopyCreateArgs,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<SystemCopyCreated, ActionError> {
        if args.delegated && self.caller == Caller::Person {
            return Err(ActionError::permission_denied(
                "Only a delegate can start a delegated system copy.",
            ));
        }
        let store = Store::make(&self.store)?;
        let _alone = store.begin(cancelled)?;
        let watch = Watch::new(cancelled);
        store.room_for(&self.caller)?;
        let (id, copy) = store.start()?;
        let made = self
            .fill(&store, &copy, args.delegated, watch)
            .and_then(|made| store.finish(&id).map(|()| made));
        match made {
            Ok((holds, left_out)) => Ok(SystemCopyCreated { id, holds, left_out }),
            Err(error) => {
                let _ = store.abandon(&id);
                Err(error)
            }
        }
    }

    fn fill(
        &self,
        store: &Store,
        copy: &File,
        delegated: bool,
        watch: Watch<'_>,
    ) -> Result<(u64, LeftOut), ActionError> {
        let record = serde_json::to_vec(&Record::new(&self.caller, delegated))
            .map_err(|error| ActionError::internal(error.to_string()))?;
        write(copy, RECORD, &record)?;
        write(copy, LOCK, &[])?;
        let system: File = rustix::fs::open(
            &self.system,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|error| failed("open the system's root", error))?
        .into();
        let mut builder = build::Builder::new(&system, store.folder(), copy, self.share, watch)?;
        builder.build(&system, copy)?;
        write(copy, INDEX, &index::encode(&builder.index))?;
        let holds = builder
            .index
            .iter()
            .filter(|(path, entry)| !path.as_os_str().is_empty() && **entry != index::Entry::LeftOut)
            .count();
        Ok((holds as u64, builder.left_out))
    }

    /// Lists the copies the caller may use (`system-copy list`).
    pub fn list(&self) -> Result<SystemCopyList, ActionError> {
        let (listed, unfinished) = match Store::open(&self.store)? {
            Some(store) => (store.list(&self.caller)?, store.unfinished(&self.caller)?),
            None => (Vec::new(), Vec::new()),
        };
        let copies = listed
            .into_iter()
            .map(|copy| SystemCopyInfo {
                id: copy.id,
                created: copy
                    .record
                    .as_ref()
                    .and_then(|record| jiff::Timestamp::from_second(record.created).ok())
                    .map(|created| created.to_string()),
                delegated: copy.record.as_ref().is_some_and(|record| record.delegated),
                thread: copy.record.and_then(|record| record.thread),
                in_use: copy.in_use,
            })
            .collect();
        Ok(SystemCopyList { copies, unfinished })
    }

    /// Runs one command as root of a copy (`system-copy run`), and gives
    /// `on_output` what it writes as it does.
    pub fn run(
        &self,
        args: &SystemCopyRunArgs,
        cancelled: &dyn Fn() -> bool,
        on_output: &mut dyn FnMut(OutputStream, &str),
    ) -> Result<SystemCopyRan, ActionError> {
        run::validate(args)?;
        let held = self.existing(&args.id)?.hold(&args.id, &self.caller)?;
        run::run(&held, self.bwrap, args, cancelled, on_output)
    }

    /// Compares a copy with the system it was made from (`system-copy
    /// changes`).
    pub fn changes(
        &self,
        args: &SystemCopyChangesArgs,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<SystemCopyChanges, ActionError> {
        page(self.compared(&args.id, cancelled)?.0, args.from)
    }

    fn compared(
        &self,
        id: &str,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(Vec<SystemCopyChange>, Option<Record>), ActionError> {
        let held = self.existing(id)?.hold(id, &self.caller)?;
        let corrupt = || ActionError::corrupt_state("This system copy is damaged and cannot be compared. Discard it.");
        let open = |name: &str| tree::open_folder(&held.folder, OsStr::new(name)).map_err(|_| corrupt());
        let (root, kept) = (open(ROOT)?, open(KEPT)?);
        let mut bytes = Vec::new();
        tree::open_file(&held.folder, Path::new(INDEX))
            .map_err(|_| corrupt())?
            .take(MAX_INDEX)
            .read_to_end(&mut bytes)
            .map_err(|error| failed("read the system copy", error))?;
        let index = index::decode(&bytes).ok_or_else(corrupt)?;
        let watch = Watch::new(cancelled);
        let now = compare::read_tree(&root, &watch)?;
        let changes = compare::compare(
            &index,
            &now,
            &compare::Files {
                kept: &kept,
                root: &root,
            },
            &watch,
        )?;
        Ok((changes, held.record))
    }

    /// Removes a copy (`system-copy discard`).
    pub fn discard(
        &self,
        args: &SystemCopyDiscardArgs,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<SystemCopyDiscarded, ActionError> {
        self.existing(&args.id)?
            .discard(&args.id, &self.caller, &Watch::new(cancelled))?;
        Ok(SystemCopyDiscarded { id: args.id.clone() })
    }
}

fn page(changes: Vec<SystemCopyChange>, from: usize) -> Result<SystemCopyChanges, ActionError> {
    let digest = compare::digest(&changes)?;
    let every = changes.len();
    let can_be_applied = changes.iter().filter(|change| change.can_be_applied()).count();
    let mut room = MAX_PAGE;
    let page: Vec<_> = changes
        .into_iter()
        .skip(from)
        .enumerate()
        .take_while(|(position, change)| {
            let size = serde_json::to_string(change).map_or(MAX_PAGE, |text| text.len()) + PAGE_ENTRY;
            let fits = size <= room;
            room = room.saturating_sub(size);
            fits || *position == 0
        })
        .map(|(_, change)| change)
        .collect();
    let end = from.saturating_add(page.len());
    Ok(SystemCopyChanges {
        digest,
        can_be_applied,
        cannot_be_applied: every - can_be_applied,
        changes: page,
        next: (end < every).then_some(end),
    })
}

fn write(folder: &File, name: &str, bytes: &[u8]) -> Result<(), ActionError> {
    let io = |error| failed("write the system copy's record", error);
    let mut file: File = rustix::fs::openat(
        folder,
        name,
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )
    .map_err(|error| io(error.into()))?
    .into();
    file.write_all(bytes).and_then(|()| file.sync_all()).map_err(io)
}
