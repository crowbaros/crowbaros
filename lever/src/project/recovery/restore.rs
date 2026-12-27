mod progress;

use super::super::ProjectError;
use super::super::copies;
use super::super::entries::{IGNORE_BYTES, Ignores, READ_FILE, excluded_name, git_metadata, open_entry, unchanged};
use super::super::history::Scope;
use super::keep::{Book, Change, Entry, NewPoint, Point, Trouble, insert_file, keep, lost, storage};
use crowbar_protocol::lever::{CopyFolder, DirectoryIdentity};
use progress::Progress;
use rustix::fs::{
    AtFlags, FileType, Mode, OFlags, RenameFlags, fchmod, mkdirat, openat, renameat_with, statat, unlinkat,
};
use rustix::io::Errno;
use sha2::{Digest as _, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

const MAX_FILE: u64 = 16 << 20;
pub(super) const GROUP: &str =
    "Lever can’t keep this file’s group in this folder. Check the group and folder permissions before trying again.";
const FOLDER: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

#[derive(Clone)]
pub(super) struct Found {
    pub(super) bytes: Vec<u8>,
    pub(super) entry: Entry,
    pub(super) group: Option<u32>,
}

pub(super) enum Now {
    Absent,
    File(Found),
    Unusable,
}

impl Now {
    fn matches_file(&self, expected: Option<&Found>) -> bool {
        self.matches(expected.map(|file| file.entry))
            && expected
                .and_then(|file| file.group)
                .is_none_or(|group| matches!(self, Self::File(found) if found.group == Some(group)))
    }

    pub(super) fn matches(&self, expected: Option<Entry>) -> bool {
        match self {
            Self::Absent => expected.is_none(),
            Self::File(found) => expected == Some(found.entry),
            Self::Unusable => false,
        }
    }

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
    roots: Vec<(PathBuf, CopyFolder, File)>,
    scope: &'a Scope,
    others: BTreeSet<&'a str>,
    integration: bool,
}

pub(super) struct Place {
    folder: File,
    name: OsString,
    integration: bool,
    progress: Progress,
}

impl Place {
    fn inherits(&self, group: u32) -> bool {
        self.folder.metadata().is_ok_and(|folder| {
            let inherited = if folder.mode() & 0o2000 != 0 {
                folder.gid()
            } else {
                rustix::process::getegid().as_raw()
            };
            inherited == group
        })
    }

    fn read(&self, name: &OsStr) -> Now {
        read(&self.folder, name, self.integration)
    }

    fn discard(&self, temporary: &OsStr, then: Option<Entry>) -> Result<Swapped, Trouble> {
        let Some(created) = self.progress.created else {
            return Ok(Swapped::Left);
        };
        if !self.read(temporary).matches(then) || progress::at(self, temporary)? != Some(created) {
            return Ok(Swapped::Beside);
        }
        unlinkat(&self.folder, temporary, AtFlags::empty())?;
        Ok(Swapped::Left)
    }

    pub(super) fn release_original(&self, temporary: &OsStr, original: Entry) -> Result<Swapped, Trouble> {
        if progress::at(self, temporary)?.is_none() {
            return Ok(Swapped::Done);
        }
        if !self.read(temporary).matches(Some(original)) || progress::at(self, temporary)? != self.progress.original {
            return Ok(Swapped::DoneBeside);
        }
        unlinkat(&self.folder, temporary, AtFlags::empty())?;
        self.folder.sync_all()?;
        Ok(Swapped::Done)
    }

    fn clean_partial(&self, temporary: &OsStr, expected: &[u8]) -> Result<(), Trouble> {
        let Some(created) = self.progress.created else {
            return Ok(());
        };
        if progress::at(self, temporary)? != Some(created) {
            return Ok(());
        }
        let file = match read(&self.folder, temporary, false) {
            Now::Absent => return Ok(()),
            Now::Unusable => return Err(lost("Lever couldn’t verify a temporary file. Review it again.").into()),
            Now::File(file) => file,
        };
        if expected.starts_with(&file.bytes) && progress::at(self, temporary)? == Some(created) {
            unlinkat(&self.folder, temporary, AtFlags::empty())?;
            self.folder.sync_all()?;
        }
        Ok(())
    }
}

fn plain(file: &File) -> bool {
    matches!(
        rustix::fs::flistxattr(file, &mut [0u8; 1]),
        Ok(0) | Err(Errno::OPNOTSUPP)
    )
}

fn read(folder: &File, name: &OsStr, integration: bool) -> Now {
    let look = || -> Result<Now, ProjectError> {
        let stat = match statat(folder, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(Errno::NOENT) => return Ok(Now::Absent),
            Err(error) => return Err(error.into()),
        };
        if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile
            || stat.st_nlink != 1
            || stat.st_mode & 0o7000 != 0
            || stat.st_uid != crate::sys::current_uid()
            || stat.st_size as u64 > MAX_FILE
        {
            return Ok(Now::Unusable);
        }
        let (file, meta) = open_entry(folder, name, READ_FILE, &stat)?;
        if integration && !plain(&file) {
            return Ok(Now::Unusable);
        }
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        (&file).take(MAX_FILE + 1).read_to_end(&mut bytes)?;
        unchanged(&file, &meta)?;
        let entry = Entry {
            digest: Sha256::digest(&bytes).into(),
            mode: meta.mode() & 0o777,
        };
        Ok(Now::File(Found {
            bytes,
            entry,
            group: Some(meta.gid()),
        }))
    };
    look().unwrap_or(Now::Unusable)
}

fn verified(folder: &CopyFolder) -> Result<File, ProjectError> {
    let dir = copies::verify(folder)?;
    if git_metadata(&dir)? {
        return Err(lost(
            "The project folder now holds Git’s own files. Nothing was changed.",
        ));
    }
    Ok(dir)
}

impl<'a> Places<'a> {
    pub(super) fn for_integration(scope: &'a Scope, registered: &'a [String]) -> Result<Self, ProjectError> {
        let mut places = Self::open(Path::new(&scope.cwd), scope, scope, registered)?;
        places.integration = true;
        Ok(places)
    }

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
            let source = CopyFolder {
                path: folder.path.clone(),
                identity: folder.identity.clone(),
            };
            let dir = verified(&source)?;
            roots.push((PathBuf::from(&folder.path), source, dir));
        }
        roots.sort_by_key(|(path, ..)| std::cmp::Reverse(path.components().count()));
        let own = |identity: &str| scope.folders.iter().any(|folder| folder.identity == identity);
        Ok(Self {
            base,
            roots,
            scope,
            integration: false,
            others: scope
                .excluded_identities
                .iter()
                .chain(registered)
                .map(String::as_str)
                .filter(|identity| !own(identity))
                .collect(),
        })
    }

    fn root(&self, full: &Path) -> Option<&(PathBuf, CopyFolder, File)> {
        self.roots.iter().find(|(root, ..)| full.starts_with(root))
    }

    /// Whether the path still leads to the folder found for it before.
    fn still_holds(&self, place: &Place, path: &str) -> bool {
        let same = || {
            let (_, source, _) = self.root(&self.base.join(path))?;
            verified(source).ok()?;
            let now = self.place(path, None).ok()??.folder.metadata().ok()?;
            let then = place.folder.metadata().ok()?;
            Some((now.dev(), now.ino()) == (then.dev(), then.ino()))
        };
        same().unwrap_or(false)
    }

    /// The folder a file is in, or none when that folder is gone. With
    /// `made`, folders that are missing are made and listed there.
    pub(super) fn place(&self, path: &str, mut made: Option<&mut Vec<Made>>) -> Result<Option<Place>, Trouble> {
        let unsafe_place = || Trouble(lost("A file is no longer in a folder that Lever can change."));
        let full = self.base.join(path);
        if self.scope.excluded.iter().any(|other| full.starts_with(other)) {
            return Err(unsafe_place());
        }
        let (root, _, folder) = self.root(&full).ok_or_else(unsafe_place)?;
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
        let mut at = root.clone();
        for part in parts {
            at.push(part);
            let next = match openat(&folder, part, FOLDER, Mode::empty()) {
                Err(Errno::NOENT) => {
                    let Some(made) = &mut made else {
                        return Ok(None);
                    };
                    mkdirat(&folder, part, Mode::from_raw_mode(0o700))?;
                    let new = File::from(openat(&folder, part, FOLDER, Mode::empty())?);
                    made.push(Made {
                        folder: new.try_clone()?,
                        parent: folder.try_clone()?,
                        name: part.to_owned(),
                        path: at.strip_prefix(self.base).unwrap_or(&at).to_string_lossy().into_owned(),
                    });
                    new
                }
                next => next?.into(),
            };
            folder = next;
            if folder.metadata()?.dev() != device
                || self.others.contains(DirectoryIdentity::of(&folder)?.0.as_str())
                || statat(&folder, ".git", AtFlags::SYMLINK_NOFOLLOW).is_ok()
                || git_metadata(&folder)?
            {
                return Err(unsafe_place());
            }
        }
        Ok(Some(Place {
            folder,
            name,
            integration: self.integration,
            progress: Progress::default(),
        }))
    }

    /// Whether the project's rules leave the file out now.
    fn ignored(&self, path: &str, planned: &[Wanted]) -> Result<bool, ProjectError> {
        let full = self.base.join(path);
        let Some((root, _, folder)) = self.root(&full) else {
            return Ok(true);
        };
        let mut ignores = Ignores::default();
        if let Some(rules) = copies::info_exclude(root)? {
            ignores.add(root, &rules)?;
        }
        let (mut folder, mut at) = (Some(folder.try_clone()?), root.clone());
        let mut parts = full.strip_prefix(root).unwrap_or(&full).components().peekable();
        while let Some(part) = parts.next() {
            let replacement = planned.iter().find(|file| {
                let name = Path::new(&file.path);
                name.ends_with(".gitignore") && name.parent().is_some_and(|parent| self.base.join(parent) == at)
            });
            if let Some(replacement) = replacement {
                if let Some(file) = &replacement.then {
                    let Ok(text) = std::str::from_utf8(&file.bytes) else {
                        return Ok(true);
                    };
                    if text.len() as u64 > IGNORE_BYTES {
                        return Ok(true);
                    }
                    ignores.add(&at, text)?;
                }
            } else if let Some(folder) = &folder {
                ignores.read(folder, &at)?;
            }
            at.push(part);
            if parts.peek().is_none() {
                return Ok(ignores.matched(&at, false));
            }
            if ignores.matched(&at, true) {
                return Ok(true);
            }
            folder = match folder.map(|folder| openat(&folder, part.as_os_str(), FOLDER, Mode::empty())) {
                None | Some(Err(Errno::NOENT)) => None,
                Some(next) => Some(next?.into()),
            };
        }
        Ok(true)
    }

    pub(super) fn stays_visible(&self, path: &str, planned: &[Wanted]) -> bool {
        planned.iter().enumerate().all(|(index, file)| {
            let rule = Path::new(&file.path);
            !rule.ends_with(".gitignore")
                || rule.parent().is_none_or(|dir| !Path::new(path).starts_with(dir))
                || matches!(self.ignored(path, &planned[..=index]), Ok(false))
        })
    }

    pub(super) fn keeps_group(&self, file: &Wanted) -> bool {
        let Some(group) = file.group() else { return true };
        match self.place(&file.path, None) {
            Ok(Some(place)) => place.inherits(group),
            Ok(None) => true,
            Err(_) => false,
        }
    }

    pub(super) fn look(&self, path: &str) -> Now {
        if self.ignored(path, &[]).unwrap_or(true) {
            return Now::Unusable;
        }
        match self.place(path, None) {
            Ok(Some(place)) => place.read(&place.name),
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

impl Wanted {
    fn group(&self) -> Option<u32> {
        self.now
            .as_ref()
            .and_then(|file| file.group)
            .or_else(|| self.then.as_ref()?.group)
    }
}

pub(super) struct Restore<'a> {
    pub(super) id: String,
    pub(super) project: &'a str,
    pub(super) parent: &'a str,
    pub(super) at: i64,
    pub(super) scope: &'a Scope,
    /// The permissions of folders as they were, for those that must be made
    /// again.
    pub(super) folders: BTreeMap<String, u32>,
    pub(super) wanted: Vec<Wanted>,
}

/// A folder that a restore made. It is private until the restore is done.
pub(super) struct Made {
    folder: File,
    parent: File,
    name: OsString,
    path: String,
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

/// How a file's swap ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Swapped {
    Done,
    DoneBeside,
    /// The file is as it was.
    Left,
    /// It changed twice at that moment. The newest version is in its place
    /// and the other is kept beside it.
    Beside,
}

/// Returns a file that was moved to `temporary` to its place. Only what Lever
/// wrote there itself is removed.
pub(super) fn put_back(place: &Place, temporary: &OsStr, written: Option<Entry>) -> Swapped {
    if written.is_none() {
        let back = move_file(place, temporary, &place.name, RenameFlags::NOREPLACE);
        return if back.is_ok() { Swapped::Left } else { Swapped::Beside };
    }
    if move_file(place, temporary, &place.name, RenameFlags::EXCHANGE).is_err() {
        return Swapped::Beside;
    }
    if place.read(temporary).entry() == written
        && place
            .progress
            .created
            .is_none_or(|id| progress::at(place, temporary).ok() == Some(Some(id)))
    {
        remove(place, temporary);
        return Swapped::Left;
    }
    let _ = move_file(place, temporary, &place.name, RenameFlags::EXCHANGE);
    Swapped::Beside
}

impl Restore<'_> {
    fn temporary(&self, index: usize) -> String {
        format!(".crowbar-restore-{}-{index}", self.id)
    }

    /// Keeps what is about to be replaced, so that an interrupted restore can
    /// be cleaned up and a finished one taken back.
    pub(super) fn record(&self, book: &mut Book) -> rusqlite::Result<()> {
        let tx = book.conn.transaction()?;
        NewPoint {
            id: &self.id,
            project: self.project,
            parent: Some(self.parent),
            at: self.at,
            scope: self.scope,
            missing: BTreeSet::new(),
            partial: false,
            stopped: false,
        }
        .insert(&tx)?;
        for (index, file) in self.wanted.iter().enumerate() {
            Progress::begin(&tx, &self.id, &file.path)?;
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

    pub(super) fn stage(
        &self,
        book: &Book,
        places: &Places<'_>,
        made: &mut Vec<Made>,
        staged: &mut Vec<Place>,
    ) -> Result<(), Trouble> {
        for (index, file) in self.wanted.iter().enumerate() {
            let mut place = places
                .place(&file.path, file.then.is_some().then_some(&mut *made))?
                .ok_or_else(|| lost("A folder went away. Look again before restoring. Nothing was changed."))?;
            place.progress.original = progress::at(&place, &place.name)?;
            let expected_group = file.group();
            if expected_group.is_some_and(|group| !place.inherits(group)) {
                return Err(lost(GROUP).into());
            }
            let mut group = expected_group;
            if let Some(then) = &file.then {
                let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
                let mut output = File::from(openat(
                    &place.folder,
                    self.temporary(index),
                    flags,
                    Mode::from_raw_mode(0o600),
                )?);
                #[cfg(test)]
                super::tests::staging::reached(super::tests::staging::Stop::Created);
                place.progress.created = Some(progress::opened(&output)?);
                staged.push(place);
                staged[index].progress.save(book, &self.id, &file.path)?;
                let inherited = output.metadata()?.gid();
                #[cfg(test)]
                let inherited = super::tests::staging::inherited(inherited);
                if expected_group.is_some_and(|expected| expected != inherited) {
                    return Err(lost(GROUP).into());
                }
                group = Some(inherited);
                #[cfg(test)]
                super::tests::staging::before_write(&mut output, &then.bytes)?;
                output.write_all(&then.bytes)?;
                fchmod(&output, Mode::from_raw_mode(then.entry.mode))?;
                if places.integration && !plain(&output) {
                    return Err(lost(
                        "The project folder adds file attributes that Lever can’t preserve. No files changed.",
                    )
                    .into());
                }
                output.sync_all()?;
            } else {
                place.progress.save(book, &self.id, &file.path)?;
                staged.push(place);
            }
            if let Some(group) = group {
                book.conn
                    .prepare_cached("INSERT INTO restore_groups(point,path,group_id) VALUES (?1,?2,?3)")?
                    .execute(rusqlite::params![self.id, file.path, group])?;
            }
        }
        Ok(())
    }

    pub(super) fn swap(
        &self,
        book: &Book,
        places: &Places<'_>,
        index: usize,
        place: &Place,
    ) -> Result<Swapped, Trouble> {
        let file = &self.wanted[index];
        let temporary = OsString::from(self.temporary(index));
        let then = file.then.as_ref().map(|found| found.entry);
        let (from, to, flags) = match (&file.now, &file.then) {
            (Some(_), Some(_)) => (&temporary, &place.name, RenameFlags::EXCHANGE),
            (None, Some(_)) => (&temporary, &place.name, RenameFlags::NOREPLACE),
            (Some(_), None) => (&place.name, &temporary, RenameFlags::NOREPLACE),
            (None, None) => return Ok(Swapped::Left),
        };
        if !place.read(&temporary).matches(then) || progress::at(place, &temporary)? != place.progress.created {
            return Ok(Swapped::Beside);
        }
        if !places.still_holds(place, &file.path)
            || !places.look(&file.path).matches_file(file.now.as_ref())
            || progress::at(place, &place.name)? != place.progress.original
            || move_file(place, from, to, flags).is_err()
        {
            return place.discard(&temporary, then);
        }
        if let Some(now) = &file.now {
            let replaced = place.read(&temporary);
            if !replaced.matches_file(Some(now))
                || !places.still_holds(place, &file.path)
                || progress::at(place, &temporary)? != place.progress.original
            {
                return Ok(put_back(place, &temporary, then));
            }
        }
        place.folder.sync_all()?;
        Progress::mark_written(book, &self.id, &file.path)?;
        #[cfg(test)]
        super::tests::staging::reached(super::tests::staging::Stop::Written);
        if let Some(now) = &file.now {
            return place.release_original(&temporary, now.entry);
        }
        Ok(Swapped::Done)
    }

    /// Gives the folders that were made the permissions they had.
    pub(super) fn open_up(&self, made: &[Made]) {
        for folder in made.iter().rev() {
            if let Some(mode) = self.folders.get(&folder.path) {
                let _ = fchmod(&folder.folder, Mode::from_raw_mode(*mode));
            }
        }
    }

    /// Writes every file beside its place first, so that running out of space
    /// changes nothing, then swaps each in.
    pub(super) fn run(&self, book: &mut Book, places: &Places<'_>) -> Result<Done, ProjectError> {
        self.run_checked(book, places, |_, _| true)
    }

    pub(super) fn run_checked(
        &self,
        book: &mut Book,
        places: &Places<'_>,
        mut current: impl FnMut(&str, bool) -> bool,
    ) -> Result<Done, ProjectError> {
        self.record(book).map_err(|error| storage(&error))?;
        let (mut made, mut staged) = (Vec::new(), Vec::new());
        let ready = self.stage(book, places, &mut made, &mut staged).and_then(|()| {
            book.conn
                .execute("UPDATE points SET staged=1 WHERE id=?1", [&self.id])
                .map_err(Trouble::from)
        });
        if let Err(trouble) = ready {
            let mut clean = true;
            for (index, place) in staged.iter().enumerate() {
                if let Some(then) = &self.wanted[index].then {
                    clean &= place
                        .clean_partial(OsStr::new(&self.temporary(index)), &then.bytes)
                        .is_ok();
                }
            }
            remove_empty(&made);
            if clean {
                let _ = book.conn.execute("DELETE FROM points WHERE id=?1", [&self.id]);
            }
            return Err(trouble.0);
        }
        let (mut done, mut beside_kept) = (Done::default(), Vec::new());
        for (index, place) in staged.iter().enumerate() {
            let path = self.wanted[index].path.clone();
            let swapped = if current(&path, done.left.is_empty() && beside_kept.is_empty()) {
                self.swap(book, places, index, place)
            } else {
                let temporary = self.temporary(index);
                let then = self.wanted[index].then.as_ref().map(|file| file.entry);
                place.discard(OsStr::new(&temporary), then)
            }
            .map_err(|_| {
                lost("Lever couldn’t finish putting the files in place. Review the saved result before retrying.")
            })?;
            if matches!(swapped, Swapped::Beside | Swapped::DoneBeside) {
                let beside = Path::new(&path).with_file_name(self.temporary(index));
                beside_kept.push(beside.to_string_lossy().into_owned());
            }
            match swapped {
                Swapped::Done | Swapped::DoneBeside => done.restored.push(path),
                Swapped::Left | Swapped::Beside => done.left.push(path),
            }
        }
        remove_empty(&made);
        self.open_up(&made);
        if finish(book, &self.id, &done.left, Ended::Whole).is_err() && places.integration {
            return Err(lost(
                "Lever couldn’t confirm the files. Review the saved result before retrying.",
            ));
        }
        done.left.extend(beside_kept);
        Ok(done)
    }
}

fn remove_empty(made: &[Made]) {
    for folder in made.iter().rev() {
        if let (Ok(meta), Ok(stat)) = (
            folder.folder.metadata(),
            statat(&folder.parent, &folder.name, AtFlags::SYMLINK_NOFOLLOW),
        ) && (meta.dev(), meta.ino()) == (stat.st_dev, stat.st_ino)
        {
            let _ = unlinkat(&folder.parent, &folder.name, AtFlags::REMOVEDIR);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Ended {
    Whole,
    Interrupted,
    /// Some of it could not be looked at yet.
    NotYet,
}

fn finish(book: &mut Book, id: &str, left: &[String], ended: Ended) -> rusqlite::Result<()> {
    let tx = book.conn.transaction()?;
    if ended != Ended::NotYet {
        tx.execute("DELETE FROM restore_steps WHERE point=?1", [id])?;
    }
    for path in left {
        tx.execute("DELETE FROM files WHERE point=?1 AND path=?2", [id, path])?;
        tx.execute("DELETE FROM restore_groups WHERE point=?1 AND path=?2", [id, path])?;
    }
    tx.execute(
        "UPDATE points SET ended=?2,interrupted=?3 WHERE id=?1",
        rusqlite::params![id, ended != Ended::NotYet, ended != Ended::Whole],
    )?;
    tx.execute(
        "DELETE FROM points WHERE id=?1 AND NOT EXISTS (SELECT 1 FROM files WHERE point=?1)",
        [id],
    )?;
    tx.commit()
}

fn settle_step(book: &Book, point: &Point, change: &Change, place: &Place, temporary: &OsStr) -> Result<bool, Trouble> {
    let progress = &place.progress;
    if !point.staged {
        if let Some(after) = change.after
            && let Some(bytes) = book.contents(&after.digest)?
        {
            place.clean_partial(temporary, &bytes)?;
        }
        return Ok(false);
    }
    let beside = progress::at(place, temporary)?;
    let displaced = progress.original.is_some() && beside == progress.original;
    if progress.written || displaced && place.read(temporary).matches(change.before) {
        if !progress.written {
            Progress::mark_written(book, &point.id, &change.path)?;
        }
        if displaced && let Some(before) = change.before {
            place.release_original(temporary, before)?;
        }
        return Ok(true);
    }
    if progress.created.is_some() && beside == progress.created {
        place.discard(temporary, change.after)?;
        return Ok(false);
    }
    let installed = progress::at(place, &place.name)? == progress.created;
    if installed && displaced && place.read(&place.name).matches(change.after) {
        return Ok(put_back(place, temporary, change.after) != Swapped::Left);
    }
    let written = installed && progress.created.is_some();
    if written {
        Progress::mark_written(book, &point.id, &change.path)?;
    }
    Ok(written)
}

fn settle_file(book: &Book, places: &Places<'_>, change: &Change, point: &Point) -> Result<bool, Trouble> {
    let Some(temporary) = change.temporary.as_deref().map(OsStr::new) else {
        return Ok(true);
    };
    let progress = Progress::load(book, &point.id, &change.path)?;
    let Some(mut place) = places.place(&change.path, None)? else {
        let legacy = point.staged && (!places.integration || change.after.is_some());
        return Ok(progress.map_or(legacy, |step| step.written));
    };
    if let Some(progress) = progress {
        place.progress = progress;
        return settle_step(book, point, change, &place, temporary);
    }
    let beside = place.read(temporary);
    if !point.staged {
        if let (Some(after), Now::File(file)) = (change.after, &beside)
            && (file.entry == after
                || book
                    .contents(&after.digest)?
                    .is_some_and(|bytes| bytes.starts_with(&file.bytes))
                || matches!(place.read(&place.name), Now::File(at)
                    if at.entry.digest == after.digest && at.bytes.starts_with(&file.bytes)))
        {
            remove(&place, temporary);
        }
        return Ok(false);
    }
    let now = place.read(&place.name);
    if matches!(beside, Now::Absent) {
        return Ok(change.after.is_some() || !places.integration && !now.holds(change.before));
    }
    if change.before.is_some() && beside.entry() == change.before {
        remove(&place, temporary);
        return Ok(true);
    }
    if change.after.is_some() && beside.entry() == change.after {
        remove(&place, temporary);
        return Ok(false);
    }
    Ok(!now.holds(change.after) || put_back(&place, temporary, change.after) != Swapped::Left)
}

fn settle_one(book: &mut Book, point: &Point, scope: &Scope, registered: &[String]) -> Result<(), Trouble> {
    let mut places = Places::open(point.base()?, &point.scope, scope, registered)?;
    places.integration = book.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM integrations WHERE point=?1)",
        [&point.parent],
        |row| row.get(0),
    )?;
    let (mut left, mut ended) = (Vec::new(), Ended::Interrupted);
    for change in book.changes(&point.id)? {
        match settle_file(book, &places, &change, point) {
            Ok(true) => {}
            Ok(false) => left.push(change.path),
            Err(_) => ended = Ended::NotYet,
        }
    }
    finish(book, &point.id, &left, ended)?;
    Ok(())
}

/// Cleans up after restores of a turn that Lever did not finish, within the
/// project as it is now. One whose folder is away stays for the next time.
pub(super) fn settle(book: &mut Book, turn: &str, scope: &Scope, registered: &[String]) -> Result<(), ProjectError> {
    let unfinished: Vec<String> = book
        .conn
        .prepare("SELECT id FROM points WHERE parent=?1 AND ended=0")
        .and_then(|mut query| query.query_map([turn], |row| row.get(0))?.collect())
        .map_err(|error| storage(&error))?;
    for id in unfinished {
        if let Some(point) = book.point(&id)? {
            let _ = settle_one(book, &point, scope, registered);
        }
    }
    Ok(())
}
