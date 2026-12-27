use super::super::ProjectError;
use super::super::copies;
use super::super::entries::{READ_FILE, excluded_name, open_entry, unchanged};
use super::super::history::Scope;
use super::keep::{Book, Change, Digest, Entry, NewPoint, Point, Trouble, insert_file, keep, lost, storage};
use crowbar_protocol::lever::{CopyFolder, DirectoryIdentity};
use rustix::fs::{
    AtFlags, FileType, Mode, OFlags, RenameFlags, fchmod, mkdirat, openat, renameat_with, statat, unlinkat,
};
use rustix::io::Errno;
use sha2::{Digest as _, Sha256};
use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

const MAX_FILE: u64 = 16 << 20;
const FOLDER: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

pub(super) struct Found {
    pub(super) bytes: Vec<u8>,
    pub(super) entry: Entry,
}

pub(super) enum Now {
    Absent,
    File(Found),
    Unusable,
}

impl Now {
    pub(super) fn entry(&self) -> Option<Entry> {
        match self {
            Self::File(found) => Some(found.entry),
            Self::Absent | Self::Unusable => None,
        }
    }

    pub(super) fn holds(&self, entry: Option<Entry>) -> bool {
        match (self, entry) {
            (Self::Absent, None) => true,
            (Self::File(found), Some(entry)) => found.entry.digest == entry.digest,
            _ => false,
        }
    }
}

/// The project folders as they are now, which bound what recovery can touch.
pub(super) struct Places<'a> {
    base: &'a Path,
    roots: Vec<(PathBuf, File)>,
    scope: &'a Scope,
    others: BTreeSet<&'a str>,
}

struct Place {
    folder: File,
    name: OsString,
}

fn read(folder: &File, name: &OsStr) -> Now {
    let look = || -> Result<Now, ProjectError> {
        let stat = match statat(folder, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(Errno::NOENT) => return Ok(Now::Absent),
            Err(error) => return Err(error.into()),
        };
        if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile
            || stat.st_nlink != 1
            || stat.st_uid != crate::sys::current_uid()
            || stat.st_size as u64 > MAX_FILE
        {
            return Ok(Now::Unusable);
        }
        let (file, meta) = open_entry(folder, name, READ_FILE, &stat)?;
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        (&file).take(MAX_FILE + 1).read_to_end(&mut bytes)?;
        unchanged(&file, &meta)?;
        let entry = Entry {
            digest: Sha256::digest(&bytes).into(),
            mode: meta.mode() & 0o777,
        };
        Ok(Now::File(Found { bytes, entry }))
    };
    look().unwrap_or(Now::Unusable)
}

impl<'a> Places<'a> {
    pub(super) fn open(
        base: &'a Path,
        saved: &Scope,
        scope: &'a Scope,
        registered: &'a [String],
    ) -> Result<Self, ProjectError> {
        let mut roots = Vec::new();
        for folder in &saved.folders {
            if !scope.folders.contains(folder) {
                return Err(lost(&format!(
                    "{} no longer belongs to this thread’s project. Nothing was changed.",
                    folder.path
                )));
            }
            let dir = copies::verify(&CopyFolder {
                path: folder.path.clone(),
                identity: folder.identity.clone(),
            })?;
            roots.push((PathBuf::from(&folder.path), dir));
        }
        roots.sort_by_key(|(path, _)| std::cmp::Reverse(path.components().count()));
        let own = |identity: &str| scope.folders.iter().any(|folder| folder.identity == identity);
        Ok(Self {
            base,
            roots,
            scope,
            others: scope
                .excluded_identities
                .iter()
                .chain(registered)
                .map(String::as_str)
                .filter(|identity| !own(identity))
                .collect(),
        })
    }

    /// The folder a file is in, or none when that folder is gone. With
    /// `made`, folders that are missing are made and listed there.
    fn place(&self, path: &str, mut made: Option<&mut Vec<(File, OsString)>>) -> Result<Option<Place>, Trouble> {
        let unsafe_place = || Trouble(lost("A file is no longer in a folder that Lever can change."));
        let full = self.base.join(path);
        if self.scope.excluded.iter().any(|other| full.starts_with(other)) {
            return Err(unsafe_place());
        }
        let (root, folder) = self
            .roots
            .iter()
            .find(|(root, _)| full.starts_with(root))
            .ok_or_else(unsafe_place)?;
        let device = folder.metadata()?.dev();
        let mut folder = folder.try_clone()?;
        let relative = full.strip_prefix(root).map_err(|_| unsafe_place())?;
        let mut parts = Vec::new();
        for part in relative.components() {
            match part {
                Component::Normal(name) if excluded_name(Path::new(name)).is_none() => parts.push(name),
                _ => return Err(unsafe_place()),
            }
        }
        let name = parts.pop().ok_or_else(unsafe_place)?.to_owned();
        for part in parts {
            let next = match openat(&folder, part, FOLDER, Mode::empty()) {
                Err(Errno::NOENT) => {
                    let Some(made) = &mut made else {
                        return Ok(None);
                    };
                    mkdirat(&folder, part, Mode::from_raw_mode(0o777))?;
                    made.push((folder.try_clone()?, part.to_owned()));
                    openat(&folder, part, FOLDER, Mode::empty())?
                }
                next => next?,
            };
            folder = next.into();
            if folder.metadata()?.dev() != device
                || self.others.contains(DirectoryIdentity::of(&folder)?.0.as_str())
                || statat(&folder, ".git", AtFlags::SYMLINK_NOFOLLOW).is_ok()
            {
                return Err(unsafe_place());
            }
        }
        Ok(Some(Place { folder, name }))
    }

    pub(super) fn look(&self, path: &str) -> Now {
        match self.place(path, None) {
            Ok(Some(place)) => read(&place.folder, &place.name),
            Ok(None) => Now::Absent,
            Err(_) => Now::Unusable,
        }
    }
}

/// A file to put back, with what it holds now and what it should hold.
pub(super) struct Wanted {
    pub(super) path: String,
    pub(super) now: Option<Found>,
    pub(super) then: Option<Found>,
}

pub(super) struct Restore<'a> {
    pub(super) id: String,
    pub(super) project: &'a str,
    pub(super) parent: &'a str,
    pub(super) at: i64,
    pub(super) scope: &'a Scope,
    pub(super) wanted: Vec<Wanted>,
}

#[derive(Default)]
pub(super) struct Done {
    pub(super) restored: Vec<String>,
    pub(super) left: Vec<String>,
}

fn move_file(place: &Place, from: &OsStr, to: &OsStr, flags: RenameFlags) -> rustix::io::Result<()> {
    renameat_with(&place.folder, from, &place.folder, to, flags)
}

fn remove(place: &Place, name: &OsStr) {
    let _ = unlinkat(&place.folder, name, AtFlags::empty());
}

impl Restore<'_> {
    fn temporary(&self, index: usize) -> String {
        format!(".crowbar-restore-{}-{index}", self.id)
    }

    /// Keeps what is about to be replaced, so that an interrupted restore can
    /// be cleaned up and a finished one taken back.
    fn record(&self, book: &mut Book) -> rusqlite::Result<()> {
        let tx = book.conn.transaction()?;
        NewPoint {
            id: &self.id,
            project: self.project,
            parent: Some(self.parent),
            at: self.at,
            scope: self.scope,
            missing: &BTreeSet::new(),
            partial: false,
            stopped: false,
        }
        .insert(&tx)?;
        for (index, file) in self.wanted.iter().enumerate() {
            for (after, found) in [(false, &file.now), (true, &file.then)] {
                let temporary = after.then(|| self.temporary(index));
                let entry = found.as_ref().map(|found| found.entry);
                if after || entry.is_some() {
                    insert_file(&tx, &self.id, after, &file.path, entry, temporary.as_deref())?;
                }
                if let Some(found) = found {
                    keep(&tx, &found.entry.digest, &found.bytes)?;
                }
            }
        }
        tx.commit()
    }

    fn stage(
        &self,
        places: &Places<'_>,
        made: &mut Vec<(File, OsString)>,
        staged: &mut Vec<Place>,
    ) -> Result<(), Trouble> {
        for (index, file) in self.wanted.iter().enumerate() {
            let place = places
                .place(&file.path, file.then.is_some().then_some(&mut *made))?
                .ok_or_else(|| lost("A folder went away. Look again before restoring. Nothing was changed."))?;
            let folder = place.folder.try_clone()?;
            staged.push(place);
            if let Some(then) = &file.then {
                let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
                let mut output = File::from(openat(
                    &folder,
                    self.temporary(index),
                    flags,
                    Mode::from_raw_mode(0o600),
                )?);
                output.write_all(&then.bytes)?;
                fchmod(&output, Mode::from_raw_mode(then.entry.mode))?;
                output.sync_all()?;
            }
        }
        Ok(())
    }

    fn swap(&self, index: usize, place: &Place) -> bool {
        let file = &self.wanted[index];
        let temporary = OsString::from(self.temporary(index));
        let is_expected = |now: &Now| now.holds(file.now.as_ref().map(|found| found.entry));
        let (from, to, flags) = match (&file.now, &file.then) {
            (Some(_), Some(_)) => (&temporary, &place.name, RenameFlags::EXCHANGE),
            (None, Some(_)) => (&temporary, &place.name, RenameFlags::NOREPLACE),
            (Some(_), None) => (&place.name, &temporary, RenameFlags::NOREPLACE),
            (None, None) => return false,
        };
        if move_file(place, from, to, flags).is_err() {
            if file.then.is_some() {
                remove(place, &temporary);
            }
            return false;
        }
        if file.now.is_some() {
            if !is_expected(&read(&place.folder, &temporary)) {
                let back = if file.then.is_some() {
                    move_file(place, &temporary, &place.name, RenameFlags::EXCHANGE)
                } else {
                    move_file(place, &temporary, &place.name, RenameFlags::NOREPLACE)
                };
                if back.is_ok() && file.then.is_some() {
                    remove(place, &temporary);
                }
                return false;
            }
            remove(place, &temporary);
        }
        let _ = place.folder.sync_all();
        true
    }

    /// Writes every file beside its place first, so that running out of space
    /// changes nothing, then swaps each in.
    pub(super) fn run(&self, book: &mut Book, places: &Places<'_>) -> Result<Done, ProjectError> {
        self.record(book).map_err(|error| storage(&error))?;
        let (mut made, mut staged) = (Vec::new(), Vec::new());
        if let Err(trouble) = self.stage(places, &mut made, &mut staged) {
            for (index, place) in staged.iter().enumerate() {
                if self.wanted[index].then.is_some() {
                    remove(place, OsStr::new(&self.temporary(index)));
                }
            }
            for (folder, name) in made.iter().rev() {
                let _ = unlinkat(folder, name, AtFlags::REMOVEDIR);
            }
            let _ = book.conn.execute("DELETE FROM points WHERE id=?1", [&self.id]);
            return Err(trouble.0);
        }
        let mut done = Done::default();
        for (index, place) in staged.iter().enumerate() {
            let path = self.wanted[index].path.clone();
            if self.swap(index, place) {
                done.restored.push(path);
            } else {
                done.left.push(path);
            }
        }
        for (folder, name) in made.iter().rev() {
            let _ = unlinkat(folder, name, AtFlags::REMOVEDIR);
        }
        finish(book, &self.id, &done.left, false).map_err(|error| storage(&error))?;
        Ok(done)
    }
}

fn finish(book: &mut Book, id: &str, left: &[String], interrupted: bool) -> rusqlite::Result<()> {
    let tx = book.conn.transaction()?;
    for path in left {
        tx.execute("DELETE FROM files WHERE point=?1 AND path=?2", [id, path])?;
    }
    tx.execute(
        "UPDATE points SET ended=1,interrupted=?2 WHERE id=?1",
        rusqlite::params![id, interrupted],
    )?;
    tx.execute(
        "DELETE FROM points WHERE id=?1 AND NOT EXISTS (SELECT 1 FROM files WHERE point=?1)",
        [id],
    )?;
    tx.commit()
}

/// Cleans up one file of a restore that stopped partway. Returns whether the
/// file was put back.
fn settle_file(places: &Places<'_>, change: &Change) -> Result<bool, Trouble> {
    let Some(temporary) = change.temporary.as_deref().map(OsStr::new) else {
        return Ok(false);
    };
    let Some(place) = places.place(&change.path, None)? else {
        return Ok(change.after.is_none());
    };
    let beside = read(&place.folder, temporary);
    let now = read(&place.folder, &place.name);
    let digest = |entry: Option<Entry>| entry.map(|entry| entry.digest);
    let was: Option<Digest> = digest(beside.entry());
    match beside {
        Now::Absent => {}
        Now::File(_) if was == digest(change.after) || was == digest(change.before) => {
            remove(&place, temporary);
        }
        _ if now.holds(change.after) => {
            let flags = if change.after.is_some() {
                RenameFlags::EXCHANGE
            } else {
                RenameFlags::NOREPLACE
            };
            move_file(&place, temporary, &place.name, flags)?;
            if change.after.is_some() {
                remove(&place, temporary);
            }
            return Ok(false);
        }
        _ if now.holds(change.before) => remove(&place, temporary),
        _ => {}
    }
    Ok(now.holds(change.after))
}

fn settle_one(book: &mut Book, point: &Point) -> Result<(), Trouble> {
    let places = Places::open(point.base()?, &point.scope, &point.scope, &[])?;
    let mut left = Vec::new();
    for change in book.changes(&point.id)? {
        if !settle_file(&places, &change)? {
            left.push(change.path);
        }
    }
    finish(book, &point.id, &left, true)?;
    Ok(())
}

/// Cleans up after restores that Lever did not finish. One whose folder is
/// away stays for the next time.
pub(super) fn settle(book: &mut Book) -> Result<(), ProjectError> {
    let unfinished: Vec<String> = book
        .conn
        .prepare("SELECT id FROM points WHERE parent IS NOT NULL AND ended=0")
        .and_then(|mut query| query.query_map([], |row| row.get(0))?.collect())
        .map_err(|error| storage(&error))?;
    for id in unfinished {
        if let Some(point) = book.point(&id)? {
            let _ = settle_one(book, &point);
        }
    }
    Ok(())
}
