//! What each act that changes files found and made, kept where only root
//! reads it.
//!
//! A record is written before the first file is touched and again after each
//! one, so a restart finds in it all it needs to say what took effect.

use super::edits::{Edit, checked, recorded};
use super::tree::Tree;
use super::{FilesAct, Refusal};
use crowbar_ipc::root_helper::{
    AppliedFile, AppliedFileState, AppliedRecord, AppliedState, RootErrorCode, SystemCopyEdit, is_valid_applied_record,
};
use serde::{Deserialize, Serialize};
use std::fs::{DirBuilder, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Most records kept. The oldest whole one makes room for a new one.
pub(super) const MAX_RECORDS: usize = 32;
const MAX_RECORD_BYTES: u64 = 1 << 20;
const VERSION: u32 = 1;
const ENDING: &str = ".json";
const NEW: &str = ".new";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct KeptFile {
    pub(super) change: SystemCopyEdit,
    pub(super) state: AppliedFileState,
}

/// One act on files, with both sides of each.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Kept {
    version: u32,
    pub(super) record: String,
    created_ms: u64,
    thread: Option<String>,
    pub(super) undoes: Option<String>,
    pub(super) files: Vec<KeptFile>,
}

impl Kept {
    pub(super) fn state(&self) -> AppliedState {
        AppliedState::of(self.files.iter().map(|file| file.state))
    }

    /// The name of the temporary file beside the file numbered `index`.
    pub(super) fn temporary(&self, index: usize) -> String {
        format!(".crowbar-{}-{index}", self.record)
    }

    pub(super) fn edits(&self) -> Result<Vec<Edit>, Refusal> {
        checked(self.files.iter().map(|file| file.change.clone()).collect())
    }

    /// The record without the text of its files.
    pub(super) fn told(&self) -> AppliedRecord {
        AppliedRecord {
            record: self.record.clone(),
            created: self.created_ms / 1000,
            thread: self.thread.clone(),
            undoes: self.undoes.clone(),
            state: self.state(),
            files: self
                .files
                .iter()
                .map(|file| AppliedFile {
                    path: file.change.path.clone(),
                    state: file.state,
                })
                .collect(),
        }
    }

    /// Says of each file what `tree` holds there now.
    pub(super) fn compare(&mut self, tree: &Tree) -> Result<(), Refusal> {
        for file in &mut self.files {
            let edit = recorded(&file.change).ok_or_else(|| failed("The record could not be read", "a wrong mode"))?;
            file.state = if tree.holds(&edit.path, edit.after.as_ref()) {
                match file.state {
                    AppliedFileState::NotApplied | AppliedFileState::Undone => file.state,
                    _ => AppliedFileState::Applied,
                }
            } else if tree.holds(&edit.path, edit.before.as_ref()) {
                match file.state {
                    AppliedFileState::Waiting | AppliedFileState::NotApplied => AppliedFileState::NotApplied,
                    _ => AppliedFileState::Undone,
                }
            } else {
                match file.state {
                    AppliedFileState::NotApplied | AppliedFileState::Undone => file.state,
                    _ => AppliedFileState::ChangedSince,
                }
            };
        }
        Ok(())
    }
}

/// The folder the records are in.
#[derive(Clone, Debug)]
pub(super) struct Records {
    pub(super) folder: PathBuf,
    pub(super) owner: u32,
}

fn failed(what: &str, error: impl std::fmt::Display) -> Refusal {
    (RootErrorCode::IoError, format!("{what}: {error}"))
}

fn random_id() -> io::Result<String> {
    const LETTERS: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";
    let mut bytes = [0; 8];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let name = bytes.map(|byte| char::from(LETTERS[usize::from(byte % 32)]));
    Ok(format!("a-{}", name.iter().collect::<String>()))
}

impl Records {
    fn at(&self, record: &str, ending: &str) -> PathBuf {
        self.folder.join(format!("{record}{ending}"))
    }

    fn open(&self) -> io::Result<File> {
        DirBuilder::new().recursive(true).mode(0o700).create(&self.folder)?;
        let folder = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(&self.folder)?;
        let meta = folder.metadata()?;
        if meta.uid() != self.owner || meta.mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "others than root can open its folder",
            ));
        }
        Ok(folder)
    }

    /// Writes the record so that a crash leaves it as it was or as it is now.
    pub(super) fn save(&self, kept: &Kept) -> io::Result<()> {
        let folder = self.open()?;
        let new = self.at(&kept.record, NEW);
        self.put(kept, &new).inspect_err(|_| {
            let _ = std::fs::remove_file(&new);
        })?;
        folder.sync_all()
    }

    fn put(&self, kept: &Kept, new: &Path) -> io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(new)?;
        file.write_all(&serde_json::to_vec(kept)?)?;
        file.sync_all()?;
        std::fs::rename(new, self.at(&kept.record, ENDING))
    }

    fn read(&self, record: &str) -> io::Result<Kept> {
        let mut bytes = Vec::new();
        File::open(self.at(record, ENDING))?
            .take(MAX_RECORD_BYTES)
            .read_to_end(&mut bytes)?;
        let kept: Kept = serde_json::from_slice(&bytes)?;
        if kept.version == VERSION && kept.record == record {
            Ok(kept)
        } else {
            Err(io::Error::other("it is no record of this version"))
        }
    }

    /// The record named `record`.
    pub(super) fn load(&self, record: &str) -> Result<Kept, Refusal> {
        let none = || {
            (
                RootErrorCode::InvalidInput,
                format!(
                    "There is no record '{}'. List them with: crowbar system-copy applied",
                    record.escape_debug()
                ),
            )
        };
        if !is_valid_applied_record(record) {
            return Err(none());
        }
        self.read(record).map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => none(),
            _ => failed(&format!("The record {record} could not be read"), error),
        })
    }

    fn names(&self, ending: &str) -> io::Result<Vec<String>> {
        let entries = match std::fs::read_dir(&self.folder) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            other => other?,
        };
        let mut names = Vec::new();
        for entry in entries {
            let name = entry?.file_name();
            if let Some(record) = name.to_str().and_then(|name| name.strip_suffix(ending))
                && is_valid_applied_record(record)
            {
                names.push(record.to_owned());
            }
        }
        Ok(names)
    }

    /// Every record that can be read, newest first.
    pub(super) fn every(&self) -> Result<Vec<Kept>, Refusal> {
        let names = self
            .names(ENDING)
            .map_err(|error| failed("The records could not be read", error))?;
        let mut every: Vec<Kept> = names.iter().filter_map(|record| self.read(record).ok()).collect();
        every.sort_by(|a, b| (b.created_ms, &b.record).cmp(&(a.created_ms, &a.record)));
        Ok(every)
    }

    /// Makes the folder if it is not there, and removes the records a crash
    /// cut short before they took their name.
    pub(super) fn clear_unnamed(&self) -> io::Result<()> {
        self.open()?;
        for record in self.names(NEW)? {
            std::fs::remove_file(self.at(&record, NEW))?;
        }
        Ok(())
    }

    /// Drops the oldest records there is no more need of. An undo keeps the
    /// one it takes back, and always has room.
    fn make_room(&self, tree: &Tree, undoes: Option<&str>) -> Result<(), Refusal> {
        let mut every = self.every()?;
        while every.len() >= MAX_RECORDS {
            let whole = |kept: &Kept| {
                undoes != Some(kept.record.as_str())
                    && !matches!(kept.state(), AppliedState::Applying | AppliedState::Partial)
            };
            let oldest = every.iter().rposition(whole).or_else(|| {
                every
                    .iter_mut()
                    .rposition(|kept| kept.compare(tree).is_ok() && whole(kept))
            });
            let Some(oldest) = oldest else {
                if undoes.is_some() {
                    return Ok(());
                }
                return Err((
                    RootErrorCode::Conflict,
                    format!(
                        "Nothing changed. {MAX_RECORDS} earlier acts were cut short, and their records are kept. Undo one first. List them with: crowbar system-copy applied"
                    ),
                ));
            };
            let gone = every.remove(oldest);
            std::fs::remove_file(self.at(&gone.record, ENDING))
                .map_err(|error| failed("Nothing changed. An old record could not be removed", error))?;
        }
        Ok(())
    }

    /// Writes the record of an act that is about to begin.
    pub(super) fn begin(&self, act: &FilesAct, tree: &Tree) -> Result<Kept, Refusal> {
        self.make_room(tree, act.undoes.as_deref())?;
        let unwritten = |error| failed("Nothing changed. Its record could not be written", error);
        let mut record = random_id().map_err(unwritten)?;
        while self.at(&record, ENDING).exists() {
            record = random_id().map_err(unwritten)?;
        }
        let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let kept = Kept {
            version: VERSION,
            record,
            created_ms: u64::try_from(since.as_millis()).unwrap_or(u64::MAX),
            thread: act.asked_by.thread().map(str::to_owned),
            undoes: act.undoes.clone(),
            files: act
                .edits
                .iter()
                .map(|edit| KeptFile {
                    change: edit.written(),
                    state: AppliedFileState::Waiting,
                })
                .collect(),
        };
        self.save(&kept).map_err(unwritten)?;
        Ok(kept)
    }
}
