// SPDX-License-Identifier: MIT
//! Places a pack's folder and takes it away again. Each folder holds a receipt of every file
//! CrowbarOS put in it. Only a file that is still as its receipt says is ever removed.

use super::{Pack, catalog::Take};
use crate::ActionError;
use crowbar_theme::typography::FontName;
use rustix::fs::{AtFlags, CWD, FlockOperation, Mode, OFlags, RenameFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, FileTimes},
    io::{self, Read, Write},
    os::{fd::AsRawFd, unix::ffi::OsStrExt},
    path::{Component, Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};

const PREFIX: &str = "crowbaros-";
const STAGING: &str = ".local/share/crowbaros/packs";
const UNFINISHED: &str = "unfinished-";
const VERSION: u32 = 1;
const MOST_SYNCED: usize = 64;
const MOST_RECEIPT_BYTES: u64 = 8 << 20;
pub(super) const RECEIPT: &str = "crowbaros-receipt.json";
pub(super) const INDEX: &str = crate::apps::INDEX_FILE;
pub(super) const APPS: &str = "apps";

pub(super) fn folder_name(id: &str) -> String {
    format!("{PREFIX}{id}")
}

pub(super) fn failure(error: &io::Error) -> ActionError {
    match error.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => {
            ActionError::io("There is not enough free space. Nothing was installed.")
        }
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => {
            ActionError::permission_denied("Cannot write to ~/.local/share. Nothing was installed.")
        }
        _ => ActionError::io("Could not write the files. Nothing was installed."),
    }
}

pub(super) fn not_removed(error: &io::Error) -> ActionError {
    match error.kind() {
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => {
            ActionError::permission_denied("Cannot change ~/.local/share.")
        }
        _ => ActionError::io("Could not remove all of the files."),
    }
}

fn shown(folder: &Path) -> String {
    let parts: Vec<_> = folder.iter().rev().take(2).map(|part| part.to_string_lossy()).collect();
    format!("~/.local/share/{}/{}", parts[1], parts[0])
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(super) enum Content {
    Bytes(Vec<u8>),
    Link(String),
}

pub(super) struct Piece {
    pub(super) path: String,
    pub(super) content: Content,
    pub(super) fonts: Vec<FontName>,
}

impl Piece {
    pub(super) fn new(path: impl Into<String>, bytes: Vec<u8>) -> Self {
        Self {
            path: path.into(),
            content: Content::Bytes(bytes),
            fonts: Vec::new(),
        }
    }

    pub(super) fn entry(&self) -> Entry {
        let (bytes, link) = match &self.content {
            Content::Bytes(bytes) => (&bytes[..], false),
            Content::Link(target) => (target.as_bytes(), true),
        };
        Entry {
            path: self.path.clone(),
            bytes: bytes.len() as u64,
            sha256: digest(bytes),
            link,
            fonts: self.fonts.clone(),
        }
    }

    pub(super) fn place(&self, folder: &Path, lasting: bool) -> io::Result<()> {
        let path = folder.join(&self.path);
        match &self.content {
            Content::Bytes(bytes) => place_whole(&path, bytes, lasting),
            Content::Link(target) => std::os::unix::fs::symlink(target, path),
        }
    }
}

fn place_whole(path: &Path, bytes: &[u8], lasting: bool) -> io::Result<()> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let mode = Mode::from_raw_mode(0o644);
    match rustix::fs::open(parent, OFlags::TMPFILE | OFlags::WRONLY | OFlags::CLOEXEC, mode) {
        Ok(file) => {
            let mut file = File::from(file);
            file.write_all(bytes)?;
            if lasting {
                file.sync_all()?;
            }
            let unnamed = format!("/proc/self/fd/{}", file.as_raw_fd());
            Ok(rustix::fs::linkat(CWD, unnamed, CWD, path, AtFlags::SYMLINK_FOLLOW)?)
        }
        Err(_) => {
            let flags = OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let mut file = File::from(rustix::fs::open(path, flags, mode)?);
            file.write_all(bytes)?;
            if lasting { file.sync_all() } else { Ok(()) }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Entry {
    pub(super) path: String,
    pub(super) bytes: u64,
    pub(super) sha256: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) link: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) fonts: Vec<FontName>,
}

impl Entry {
    fn is_plain(&self) -> bool {
        let path = Path::new(&self.path);
        !self.path.is_empty()
            && self.path != RECEIPT
            && path.components().all(|part| matches!(part, Component::Normal(_)))
            && path.components().count() <= 2
    }

    pub(super) fn agrees(&self, folder: &Path) -> bool {
        let path = Path::new(&self.path);
        if self.link {
            let Ok(parent) = crowbar_fs::open_dir_beneath_nofollow(folder, path.parent().unwrap_or(Path::new("")))
            else {
                return false;
            };
            return path
                .file_name()
                .and_then(|name| rustix::fs::readlinkat(&parent, name, Vec::new()).ok())
                .is_some_and(|target| {
                    target.to_bytes().len() as u64 == self.bytes && digest(target.to_bytes()) == self.sha256
                });
        }
        let Ok((mut file, meta)) = crowbar_fs::open_regular_beneath_nofollow(folder, path, Some(self.bytes)) else {
            return false;
        };
        let mut seen = Sha256::new();
        meta.len() == self.bytes
            && io::copy(&mut file, &mut seen).is_ok()
            && format!("{:x}", seen.finalize()) == self.sha256
    }

    pub(super) fn is_ours(&self, folder: &Path) -> bool {
        let empty = || crowbar_fs::open_regular_beneath_nofollow(folder, Path::new(&self.path), Some(0)).is_ok();
        self.agrees(folder) || !self.link && empty()
    }

    fn remove(&self, folder: &Path) -> io::Result<()> {
        if !self.is_ours(folder) {
            return Ok(());
        }
        let path = Path::new(&self.path);
        let parent = crowbar_fs::open_dir_beneath_nofollow(folder, path.parent().unwrap_or(Path::new("")))?;
        let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        Ok(rustix::fs::unlinkat(&parent, name, AtFlags::empty())?)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Receipt {
    version: u32,
    pack: String,
    pub(super) files: Vec<Entry>,
}

fn is_folder(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|meta| meta.is_dir())
}

impl Receipt {
    pub(super) fn new(pack: &str, files: Vec<Entry>) -> Self {
        Self {
            version: VERSION,
            pack: pack.to_owned(),
            files,
        }
    }

    fn read_any(folder: &Path) -> Option<Self> {
        if !is_folder(folder) {
            return None;
        }
        let (file, _) =
            crowbar_fs::open_regular_beneath_nofollow(folder, Path::new(RECEIPT), Some(MOST_RECEIPT_BYTES)).ok()?;
        let mut text = Vec::new();
        file.take(MOST_RECEIPT_BYTES).read_to_end(&mut text).ok()?;
        let receipt: Self = serde_json::from_slice(&text).ok()?;
        let paths: BTreeSet<_> = receipt.files.iter().map(|entry| &entry.path).collect();
        let sound = receipt.version == VERSION
            && paths.len() == receipt.files.len()
            && receipt.files.iter().all(Entry::is_plain);
        sound.then_some(receipt)
    }

    pub(super) fn read(folder: &Path, pack: &str) -> Option<Self> {
        Self::read_any(folder).filter(|receipt| receipt.pack == pack)
    }

    fn text(&self) -> io::Result<Vec<u8>> {
        serde_json::to_vec(self).map_err(io::Error::other)
    }

    fn folders(&self) -> BTreeSet<&Path> {
        self.files
            .iter()
            .filter_map(|entry| Path::new(&entry.path).parent())
            .filter(|parent| !parent.as_os_str().is_empty())
            .collect()
    }

    fn whole(&self, folder: &Path) -> bool {
        self.files.iter().all(|entry| entry.agrees(folder))
    }

    fn covers(&self, folder: &Path) -> bool {
        let folders = self.folders();
        let files: BTreeMap<_, _> = self.files.iter().map(|entry| (Path::new(&entry.path), entry)).collect();
        let ours = |path: &Path, is_folder: bool| match files.get(path) {
            _ if is_folder => folders.contains(path),
            Some(entry) => entry.is_ours(folder),
            None => path == Path::new(RECEIPT),
        };
        let within = |inside: &Path| {
            folder.join(inside).read_dir().is_ok_and(|entries| {
                entries.into_iter().all(|entry| {
                    entry.is_ok_and(|entry| {
                        let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
                        ours(&inside.join(entry.file_name()), is_folder)
                    })
                })
            })
        };
        std::iter::once(Path::new(""))
            .chain(folders.iter().copied().filter(|inside| is_folder(&folder.join(inside))))
            .all(within)
    }

    pub(super) fn write(&self, folder: &Path) -> io::Result<()> {
        let options = crowbar_fs::WriteOptions::private().with_file_mode(0o644);
        crowbar_fs::write_atomic(&folder.join(RECEIPT), &self.text()?, options)
    }

    pub(super) fn keep(&self, folder: &Path) -> io::Result<()> {
        if self.files.is_empty() && self.covers(folder) {
            let _ = fs::remove_file(folder.join(RECEIPT));
            let _ = fs::remove_dir(folder);
            return Ok(());
        }
        self.write(folder)
    }

    fn take_away(&self, folder: &Path) -> io::Result<()> {
        for entry in &self.files {
            entry.remove(folder)?;
        }
        for inside in self.folders() {
            if is_folder(&folder.join(inside)) {
                let _ = fs::remove_dir(folder.join(inside));
            }
        }
        if Self::read_any(folder).as_ref() == Some(self) {
            fs::remove_file(folder.join(RECEIPT))?;
        }
        let _ = fs::remove_dir(folder);
        Ok(())
    }
}

pub(super) fn whole(pack: &Pack, folder: &Path) -> bool {
    let Some(receipt) = Receipt::read(folder, pack.id) else {
        return false;
    };
    let named = |name: &str| receipt.files.iter().any(|entry| entry.path == name);
    let complete = pack.downloads.iter().all(|download| match download.take {
        Take::File(name) => named(name),
        Take::Files(_, names) => names.iter().all(|name| named(name)),
        Take::Icons { .. } => named(INDEX) && receipt.folders().contains(Path::new(APPS)),
    });
    complete && receipt.whole(folder)
}

pub(super) fn in_the_way(folder: &Path, id: &str) -> Result<(), ActionError> {
    let refuse = |why: &str| Err(ActionError::conflict(format!("{} {why}", shown(folder))));
    if folder
        .parent()
        .is_some_and(|parent| crowbar_fs::refuse_symlink_ancestors(parent).is_err())
    {
        return refuse("is behind a link. CrowbarOS installs only into a real folder. Nothing was installed.");
    }
    match folder.symlink_metadata() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(failure(&error)),
        Ok(meta) if !meta.is_dir() => {
            return refuse("is another file. Move it and try again.");
        }
        Ok(_) => {}
    }
    if folder.read_dir().is_ok_and(|mut entries| entries.next().is_none()) {
        return Ok(());
    }
    match Receipt::read(folder, id) {
        Some(receipt) if receipt.covers(folder) => Ok(()),
        Some(_) => refuse("holds files that CrowbarOS did not put there. Move them and try again."),
        None => refuse("was not made by CrowbarOS. Move it and try again."),
    }
}

fn second_of(folder: &Path) -> u64 {
    let changed = folder.metadata().and_then(|meta| meta.modified()).ok();
    changed
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_secs())
}

pub(super) struct FolderTimes {
    folder: PathBuf,
    latest: u64,
}

impl FolderTimes {
    pub(super) fn before(folder: &Path) -> Self {
        Self {
            latest: second_of(folder).max(folder.parent().map_or(0, second_of)),
            folder: folder.to_owned(),
        }
    }

    pub(super) fn pass_every_earlier_one(self) {
        let mut latest = self.latest;
        for folder in [Some(&*self.folder), self.folder.parent()].into_iter().flatten() {
            latest = latest.max(second_of(folder)) + 1;
            let next = UNIX_EPOCH + Duration::from_secs(latest);
            if let Ok(folder) = File::open(folder) {
                let _ = folder.set_times(FileTimes::new().set_accessed(next).set_modified(next));
            }
        }
    }
}

pub(super) struct Store {
    staging: PathBuf,
    _lock: File,
}

struct Staged {
    folder: PathBuf,
    receipt: Receipt,
}

impl Drop for Staged {
    fn drop(&mut self) {
        let _ = self.receipt.take_away(&self.folder);
    }
}

impl Staged {
    fn new(staging: &Path, pack: &str, pieces: &[Piece]) -> io::Result<Self> {
        let receipt = Receipt::new(pack, pieces.iter().map(Piece::entry).collect());
        let folder = tempfile::Builder::new().prefix(UNFINISHED).tempdir_in(staging)?.keep();
        let staged = Self { folder, receipt };
        place_whole(&staged.folder.join(RECEIPT), &staged.receipt.text()?, true)?;
        for inside in staged.receipt.folders() {
            fs::create_dir(staged.folder.join(inside))?;
        }
        for piece in pieces {
            piece.place(&staged.folder, pieces.len() <= MOST_SYNCED)?;
        }
        use std::os::unix::fs::PermissionsExt;
        for inside in staged.receipt.folders().into_iter().chain([Path::new("")]) {
            fs::set_permissions(staged.folder.join(inside), fs::Permissions::from_mode(0o755))?;
        }
        Ok(staged)
    }
}

impl Store {
    pub(super) fn open(home: &Path) -> io::Result<Self> {
        let staging = home.join(STAGING);
        crowbar_fs::refuse_symlink_ancestors(&staging)?;
        crowbar_fs::ensure_dir(&staging, 0o700)?;
        let lock = File::open(&staging)?;
        rustix::fs::flock(&lock, FlockOperation::LockExclusive)?;
        let store = Self { staging, _lock: lock };
        store.clear_abandoned();
        Ok(store)
    }

    fn clear_abandoned(&self) {
        for entry in self.staging.read_dir().into_iter().flatten().flatten() {
            if entry.file_name().as_bytes().starts_with(UNFINISHED.as_bytes())
                && let Some(receipt) = Receipt::read_any(&entry.path())
            {
                let _ = receipt.take_away(&entry.path());
            }
        }
    }

    pub(super) fn publish(&self, pack: &str, pieces: &[Piece], folder: &Path) -> Result<(), ActionError> {
        in_the_way(folder, pack)?;
        let written = |error: io::Error| failure(&error);
        let parent = folder
            .parent()
            .ok_or_else(|| ActionError::internal("No folder for the pack."))?;
        crowbar_fs::ensure_dir(parent, 0o755).map_err(written)?;
        let staged = Staged::new(&self.staging, pack, pieces).map_err(written)?;
        let times = FolderTimes::before(folder);
        if let Some(old) = Receipt::read(folder, pack) {
            old.take_away(folder).map_err(written)?;
        }
        let _ = fs::remove_dir(folder);
        match rustix::fs::renameat_with(CWD, &staged.folder, CWD, folder, RenameFlags::NOREPLACE) {
            Ok(()) => {}
            Err(rustix::io::Errno::EXIST) => {
                in_the_way(folder, pack)?;
                return Err(failure(&io::ErrorKind::AlreadyExists.into()));
            }
            Err(error) => return Err(written(error.into())),
        }
        let _ = crowbar_fs::sync_parent_dir(folder);
        times.pass_every_earlier_one();
        Ok(())
    }

    pub(super) fn extend(&self, receipt: &Receipt, pieces: &[Piece], folder: &Path) -> Result<(), ActionError> {
        let times = FolderTimes::before(folder);
        let mut next = receipt.clone();
        next.files.extend(pieces.iter().map(Piece::entry));
        let placed = next.write(folder).and_then(|()| {
            pieces.iter().enumerate().try_for_each(|(at, piece)| {
                piece.place(folder, true).inspect_err(|_| {
                    for piece in &pieces[..at] {
                        let _ = piece.entry().remove(folder);
                    }
                })
            })
        });
        if placed.is_err() {
            let _ = receipt.write(folder);
        }
        times.pass_every_earlier_one();
        placed.map_err(|error| failure(&error))
    }

    pub(super) fn remove(&self, pack: &str, folder: &Path) -> Result<bool, ActionError> {
        match folder.symlink_metadata() {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(not_removed(&error)),
            Ok(_) => {}
        }
        let Some(receipt) = Receipt::read(folder, pack) else {
            return Err(ActionError::conflict(format!(
                "{} was not made by CrowbarOS. Nothing was removed.",
                shown(folder)
            )));
        };
        let times = FolderTimes::before(folder);
        let removed = receipt.take_away(folder).map_err(|error| not_removed(&error));
        times.pass_every_earlier_one();
        removed.map(|()| true)
    }
}
