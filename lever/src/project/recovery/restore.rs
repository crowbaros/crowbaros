mod access;
mod progress;
mod settle;
mod target;
mod temporary;

pub(super) use settle::settle;
pub(super) use target::Target;

use super::super::ProjectError;
use super::super::copies;
use super::super::entries::{
    IGNORE_BYTES, Ignores, READ_FILE, excluded_name, git_metadata, git_metadata_after, open_entry, unchanged,
};
use super::super::history::Scope;
use super::Settlement;
use super::keep::{Book, Change, Entry, NewPoint, Point, Trouble, insert_file, keep, keep_folder, lost, storage};
use super::selection::Journal;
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
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const MAX_FILE: u64 = 16 << 20;
const UNCONFIRMED: &str = "Lever couldn’t confirm the files. Review the saved result before retrying.";
pub(super) const GROUP: &str =
    "Lever can’t keep this file’s group in this folder. Check the group and folder permissions before trying again.";
pub(super) const GIT_LAYOUT: &str =
    "These additions would make the folder look like Git metadata and block recovery. Choose different files.";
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

    pub(super) fn group(&self) -> Option<u32> {
        match self {
            Self::File(found) => found.group,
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

struct Root<'a> {
    path: PathBuf,
    source: CopyFolder,
    folder: File,
    tracked: Option<BTreeSet<PathBuf>>,
    excluded: &'a BTreeSet<PathBuf>,
    others: BTreeSet<&'a str>,
}

/// The project folders as they are now, which bound what recovery can touch.
pub(super) struct Places<'a> {
    base: &'a Path,
    roots: Vec<Root<'a>>,
    integration: bool,
    settlement: Option<Arc<Settlement>>,
    reviewed: Option<BTreeMap<String, Target>>,
}

#[derive(Default)]
pub(super) struct PreviewRules {
    levels: Vec<(PathBuf, Result<Ignores, ProjectError>)>,
}

impl PreviewRules {
    fn at(
        &mut self,
        depth: usize,
        folder: &Path,
        load: impl FnOnce(&mut Ignores) -> Result<(), ProjectError>,
    ) -> Result<&Ignores, ProjectError> {
        if self.levels.get(depth).is_none_or(|(path, _)| path != folder) {
            self.levels.truncate(depth);
            let mut rules = self
                .levels
                .last()
                .map(|(_, rules)| rules.clone())
                .transpose()?
                .unwrap_or_default();
            self.levels.push((folder.to_owned(), load(&mut rules).map(|()| rules)));
        }
        self.levels[depth].1.as_ref().map_err(Clone::clone)
    }
}

pub(super) struct Place {
    folder: File,
    name: OsString,
    integration: bool,
    settlement: Option<Arc<Settlement>>,
    progress: Progress,
}

impl Place {
    fn inherited_group(&self) -> Option<u32> {
        let folder = self.folder.metadata().ok()?;
        Some(if folder.mode() & 0o2000 != 0 {
            crate::project::entries::group_id(&folder)
        } else {
            rustix::process::getegid().as_raw()
        })
    }

    fn read(&self, name: &OsStr) -> Now {
        read(&self.folder, name, self.integration)
    }

    fn remove_verified(
        &self,
        name: &OsStr,
        owner: Option<progress::Identity>,
        integration: bool,
        matches: impl FnOnce(&Found) -> bool,
    ) -> Result<bool, Trouble> {
        let Some(actual) = progress::at(self, name)? else {
            return Ok(true);
        };
        if Some(actual) != owner {
            return Ok(false);
        }
        let Now::File(file) = read(&self.folder, name, integration) else {
            return Ok(false);
        };
        if !matches(&file) || progress::at(self, name)? != Some(actual) {
            return Ok(false);
        }
        unlinkat(&self.folder, name, AtFlags::empty())?;
        if let Some(settlement) = &self.settlement {
            settlement.record_edit();
        }
        self.folder.sync_all()?;
        Ok(true)
    }

    fn discard(&self, temporary: &OsStr, then: Option<Entry>) -> Result<Swapped, Trouble> {
        let removed = self.remove_verified(temporary, self.progress.created, self.integration, |file| {
            Some(file.entry) == then
        })?;
        Ok(if removed { Swapped::Left } else { Swapped::Beside })
    }

    pub(super) fn release_original(&self, temporary: &OsStr, original: Entry) -> Result<Swapped, Trouble> {
        let removed = self.remove_verified(temporary, self.progress.original, self.integration, |file| {
            file.entry == original
        })?;
        Ok(if removed { Swapped::Done } else { Swapped::DoneBeside })
    }

    fn clean_partial(&self, temporary: &OsStr, expected: &[u8]) -> Result<Swapped, Trouble> {
        let removed = self.remove_verified(temporary, self.progress.created, false, |file| {
            expected.starts_with(&file.bytes)
        })?;
        Ok(if removed { Swapped::Left } else { Swapped::Beside })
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
            || stat.st_dev != folder.metadata()?.dev()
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
            group: Some(crate::project::entries::group_id(&meta)),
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

fn source_folder(folder: &crate::project::Folder) -> CopyFolder {
    CopyFolder {
        path: folder.path.clone(),
        identity: folder.identity.clone(),
    }
}

pub(super) fn available(folder: &crate::project::Folder) -> bool {
    verified(&source_folder(folder)).is_ok()
}

pub(super) fn available_scope(saved: &Scope, current: &[&Scope]) -> Scope {
    let mut scope = saved.clone();
    scope
        .folders
        .retain(|folder| current.iter().any(|scope| scope.folders.contains(folder)) && available(folder));
    if scope.folders.len() < saved.folders.len()
        && let Some(first) = scope.folders.first()
    {
        scope.cwd.clone_from(&first.path);
    }
    scope
}

impl<'a> Places<'a> {
    pub(super) fn for_integration(scope: &'a Scope, registered: &'a [String]) -> Result<Self, ProjectError> {
        let mut places = Self::open(Path::new(&scope.cwd), scope, &[scope], registered)?;
        places.integration = true;
        Ok(places)
    }

    pub(super) fn open(
        base: &'a Path,
        saved: &Scope,
        scopes: &[&'a Scope],
        registered: &'a [String],
    ) -> Result<Self, ProjectError> {
        let mut roots = Vec::new();
        for folder in &saved.folders {
            let Some(scope) = scopes.iter().copied().find(|scope| scope.folders.contains(folder)) else {
                return Err(lost(&format!(
                    "{} no longer belongs to this thread’s project. Nothing was changed.",
                    folder.path
                )));
            };
            let source = source_folder(folder);
            let own = |identity: &str| scope.folders.iter().any(|folder| folder.identity == identity);
            roots.push(Root {
                path: PathBuf::from(&folder.path),
                folder: verified(&source)?,
                source,
                tracked: copies::tracked(Path::new(&folder.path)).ok(),
                excluded: &scope.excluded,
                others: scope
                    .excluded_identities
                    .iter()
                    .chain(registered)
                    .map(String::as_str)
                    .filter(|identity| !own(identity))
                    .collect(),
            });
        }
        roots.sort_by_key(|root| std::cmp::Reverse(root.path.components().count()));
        Ok(Self {
            base,
            roots,
            integration: false,
            settlement: None,
            reviewed: None,
        })
    }

    fn root(&self, full: &Path) -> Option<&Root<'a>> {
        self.roots.iter().find(|root| full.starts_with(&root.path))
    }

    pub(super) fn reviewed(mut self, targets: BTreeMap<String, Target>) -> Self {
        self.reviewed = Some(targets);
        self
    }

    fn ready(&self, restore: &Restore<'_>, staged: &[Place], restored: &[String], made: &[Made]) -> bool {
        self.reviewed.as_ref().is_none_or(|targets| {
            let guarded = targets.values().flat_map(Target::guarded).collect();
            targets
                .iter()
                .all(|(path, target)| restored.contains(path) || target.matches(self, path, Some(made)))
                && access::only_staged(self, &guarded, restore, staged, restored, made)
        })
    }

    /// Whether the path still leads to the folder found for it before.
    fn still_holds(&self, folder: &File, path: &str) -> bool {
        let same = || {
            let root = self.root(&self.base.join(path))?;
            verified(&root.source).ok()?;
            let now = self.place(path, None).ok()??.folder.metadata().ok()?;
            let then = folder.metadata().ok()?;
            Some((now.dev(), now.ino()) == (then.dev(), then.ino()))
        };
        same().unwrap_or(false)
    }

    /// The folder a file is in, or none when that folder is gone. With
    /// `made`, folders that are missing are made and listed there.
    pub(super) fn place(&self, path: &str, made: Option<&mut Vec<Made>>) -> Result<Option<Place>, Trouble> {
        self.walk(path, made, |_, _| Ok(()))
    }

    pub(super) fn folders_before_removal(&self, wanted: &[Wanted]) -> Result<BTreeMap<String, u32>, ProjectError> {
        let mut modes = BTreeMap::new();
        for file in wanted.iter().filter(|file| file.then.is_none()) {
            self.walk(&file.path, None, |name, dir| {
                if !name.is_empty() && !modes.contains_key(name) {
                    let folder = access::Folder::read(dir)?;
                    if folder.ordinary {
                        modes.insert(name.to_owned(), folder.mode & 0o777);
                    }
                }
                Ok(())
            })?;
        }
        Ok(modes)
    }

    fn walk(
        &self,
        path: &str,
        mut made: Option<&mut Vec<Made>>,
        mut visit: impl FnMut(&str, &File) -> Result<(), Trouble>,
    ) -> Result<Option<Place>, Trouble> {
        let unsafe_place = || Trouble(lost("A file is no longer in a folder that Lever can change."));
        let full = self.base.join(path);
        let Root {
            path: root,
            folder,
            excluded,
            others,
            ..
        } = self.root(&full).ok_or_else(unsafe_place)?;
        if excluded.iter().any(|other| full.starts_with(other)) {
            return Err(unsafe_place());
        }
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
        visit("", &folder)?;
        for part in parts {
            at.push(part);
            let relative = at
                .strip_prefix(self.base)
                .unwrap_or(&at)
                .to_str()
                .ok_or_else(unsafe_place)?;
            let next = match openat(&folder, part, FOLDER, Mode::empty()) {
                Err(Errno::NOENT) => {
                    let Some(made) = &mut made else {
                        return Ok(None);
                    };
                    if let Some(reviewed) = &self.reviewed
                        && !reviewed
                            .get(path)
                            .is_some_and(|target| target.can_create(relative, &folder, made))
                    {
                        return Err(unsafe_place());
                    }
                    if self.integration
                        && matches!(part.as_encoded_bytes(), b"objects" | b"refs")
                        && git_metadata_after(Some(&folder), |name, kind| kind == FileType::Directory && part == name)?
                    {
                        return Err(lost(GIT_LAYOUT).into());
                    }
                    mkdirat(&folder, part, Mode::from_raw_mode(0o700))?;
                    let new = File::from(openat(&folder, part, FOLDER, Mode::empty())?);
                    made.push(Made {
                        folder: new.try_clone()?,
                        parent: folder.try_clone()?,
                        name: part.to_owned(),
                        path: relative.into(),
                    });
                    new
                }
                next => next?.into(),
            };
            folder = next;
            if folder.metadata()?.dev() != device
                || others.contains(DirectoryIdentity::of(&folder)?.0.as_str())
                || statat(&folder, ".git", AtFlags::SYMLINK_NOFOLLOW).is_ok()
                || git_metadata(&folder)?
            {
                return Err(unsafe_place());
            }
            visit(relative, &folder)?;
        }
        Ok(Some(Place {
            folder,
            name,
            integration: self.integration,
            settlement: self.settlement.clone(),
            progress: Progress::default(),
        }))
    }

    /// Whether the project's rules leave the file out now.
    pub(super) fn ignored(&self, path: &str, planned: &[Wanted]) -> Result<bool, ProjectError> {
        self.ignored_with(path, planned, &mut PreviewRules::default())
    }

    fn ignored_with(&self, path: &str, planned: &[Wanted], rules: &mut PreviewRules) -> Result<bool, ProjectError> {
        let full = self.base.join(path);
        let Some(Root {
            path: root,
            folder,
            tracked,
            ..
        }) = self.root(&full)
        else {
            return Ok(true);
        };
        let (mut folder, mut at) = (Some(folder.try_clone()?), root.clone());
        let mut ignored = false;
        let mut parts = full
            .strip_prefix(root)
            .unwrap_or(&full)
            .components()
            .enumerate()
            .peekable();
        while let Some((depth, part)) = parts.next() {
            let ignores = rules.at(depth, &at, |ignores| {
                if depth == 0
                    && let Some(exclude) = copies::info_exclude(root)?
                {
                    ignores.add(root, &exclude)?;
                }
                let replacement = planned.iter().find(|file| {
                    let name = Path::new(&file.path);
                    name.ends_with(".gitignore") && name.parent().is_some_and(|parent| self.base.join(parent) == at)
                });
                if let Some(replacement) = replacement {
                    if let Some(file) = &replacement.then {
                        let text = std::str::from_utf8(&file.bytes)
                            .ok()
                            .filter(|text| text.len() as u64 <= IGNORE_BYTES)
                            .ok_or_else(|| lost("Lever couldn’t read the proposed ignore rules."))?;
                        ignores.add(&at, text)?;
                    }
                } else if let Some(folder) = &folder {
                    ignores.read(folder, &at)?;
                }
                Ok(())
            })?;
            at.push(part);
            ignored |= ignores.matched(&at, parts.peek().is_some());
            if parts.peek().is_none() {
                let relative = at.strip_prefix(root).unwrap_or(&at);
                return Ok(ignored && !tracked.as_ref().is_some_and(|tracked| tracked.contains(relative)));
            }
            let relative = at.strip_prefix(root).unwrap_or(&at);
            if ignored
                && !tracked.as_ref().is_some_and(|tracked| {
                    tracked
                        .range::<Path, _>((std::ops::Bound::Excluded(relative), std::ops::Bound::Unbounded))
                        .next()
                        .is_some_and(|path| path.starts_with(relative))
                })
            {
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

    pub(super) fn keeps_layout(&self, file: &Wanted, planned: &[Wanted]) -> bool {
        if file.now.is_some() || file.then.is_none() {
            return true;
        }
        let path = Path::new(&file.path);
        for part in path.ancestors() {
            let Some(parent) = part.parent() else { break };
            let name = part.file_name().and_then(OsStr::to_str);
            if !(part == path && name == Some("HEAD") || part != path && matches!(name, Some("objects" | "refs"))) {
                continue;
            }
            let head = parent.join("HEAD");
            let Some(head) = head.to_str() else { return false };
            let Ok(place) = self.place(head, None) else {
                return false;
            };
            let added = |name: &str, kind: FileType| {
                let entry = parent.join(name);
                planned.iter().any(|item| {
                    let target = Path::new(&item.path);
                    item.then.is_some()
                        && match kind {
                            FileType::Directory => target != entry && target.starts_with(&entry),
                            FileType::RegularFile => target == entry,
                            _ => false,
                        }
                })
            };
            if !matches!(git_metadata_after(place.as_ref().map(|p| &p.folder), added), Ok(false)) {
                return false;
            }
        }
        true
    }

    fn nearest(&self, path: &str) -> Option<Place> {
        for name in Path::new(path).ancestors() {
            if let Some(place) = self.place(name.to_str()?, None).ok()? {
                return Some(place);
            }
        }
        None
    }

    pub(super) fn inherited_group(&self, path: &str) -> Option<u32> {
        self.nearest(path)?.inherited_group()
    }

    pub(super) fn keeps_group(&self, file: &Wanted) -> bool {
        file.group()
            .is_none_or(|group| self.inherited_group(&file.path) == Some(group))
    }

    pub(super) fn look(&self, path: &str) -> Now {
        self.preview(path, &mut PreviewRules::default())
    }

    pub(super) fn preview(&self, path: &str, rules: &mut PreviewRules) -> Now {
        if self.ignored_with(path, &[], rules).unwrap_or(true) {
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

impl Made {
    fn in_place(&self) -> bool {
        matches!(
            (self.folder.metadata(), statat(&self.parent, &self.name, AtFlags::SYMLINK_NOFOLLOW)),
            (Ok(meta), Ok(stat)) if (meta.dev(), meta.ino()) == (stat.st_dev, stat.st_ino)
        )
    }
}

#[derive(Default)]
pub(super) struct Done {
    pub(super) restored: Vec<String>,
    pub(super) left: Vec<String>,
}

impl Done {
    fn record(&mut self, swapped: Swapped, path: String, temporary: &str, kept: &mut Vec<(String, String)>) {
        if matches!(swapped, Swapped::Beside | Swapped::DoneBeside) {
            let beside = Path::new(&path).with_file_name(temporary);
            kept.push((path.clone(), beside.to_string_lossy().into_owned()));
        }
        match swapped {
            Swapped::Done | Swapped::DoneBeside => self.restored.push(path),
            Swapped::Left | Swapped::Beside => self.left.push(path),
            Swapped::AwaitingCleanup => {}
        }
    }
}

fn move_file(place: &Place, from: &OsStr, to: &OsStr, flags: RenameFlags) -> rustix::io::Result<()> {
    renameat_with(&place.folder, from, &place.folder, to, flags)?;
    if let Some(settlement) = &place.settlement {
        settlement.record_edit();
    }
    Ok(())
}

/// How a file's swap ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Swapped {
    Done,
    DoneBeside,
    AwaitingCleanup,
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
        return if back.is_ok() && place.folder.sync_all().is_ok() {
            Swapped::Left
        } else {
            Swapped::Beside
        };
    }
    if move_file(place, temporary, &place.name, RenameFlags::EXCHANGE).is_err() {
        return Swapped::Beside;
    }
    match place.discard(temporary, written) {
        Ok(Swapped::Left) => return Swapped::Left,
        Err(_) => return Swapped::Beside,
        Ok(_) => {}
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
    pub(super) fn record(&self, book: &mut Book, journal: Option<&Journal<'_>>) -> rusqlite::Result<()> {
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
        if let Some(journal) = journal {
            if let Some(key) = journal.key {
                tx.execute(
                    "INSERT INTO restore_selections(point,selection) VALUES (?1,?2)",
                    rusqlite::params![self.id, key],
                )?;
            }
            for (path, mode) in &journal.folders {
                keep_folder(&tx, &self.id, path, *mode)?;
            }
        }
        for (index, file) in self.wanted.iter().enumerate() {
            if let Some((member, local)) = journal.and_then(|journal| journal.sources.get(&file.path)) {
                tx.prepare_cached("INSERT INTO restore_sources(point,path,member,local) VALUES (?1,?2,?3,?4)")?
                    .execute(rusqlite::params![self.id, file.path, member, local])?;
            }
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
            if places.integration && !places.keeps_layout(file, &self.wanted) {
                return Err(lost(GIT_LAYOUT).into());
            }
            let mut place = access::stage(book, places, self, file, made)?
                .ok_or_else(|| lost("A folder went away. Look again before restoring. Nothing was changed."))?;
            if let Some(reviewed) = &places.reviewed
                && (!reviewed
                    .get(&file.path)
                    .is_some_and(|target| target.matches(places, &file.path, Some(made)))
                    || !places.still_holds(&place.folder, &file.path)
                    || !place.read(&place.name).matches_file(file.now.as_ref()))
            {
                return Err(lost("The file or its folder changed. Review the saved result again.").into());
            }
            place.progress.original = progress::at(&place, &place.name)?;
            let expected_group = file.group();
            if expected_group.is_some() && expected_group != place.inherited_group() {
                return Err(lost(GROUP).into());
            }
            staged.push(place);
            let place = &mut staged[index];
            let group = if let Some(then) = &file.then {
                let name = self.temporary(index);
                let output = temporary::Temporary::create(&place.folder, &name)?;
                #[cfg(test)]
                super::tests::staging::reached(super::tests::staging::Stop::Created);
                place.progress.created = Some(progress::opened(&place.folder, &output.file)?);
                place.progress.save(book, &self.id, &file.path, &place.folder)?;
                Some(output.fill(place, &name, then, expected_group)?)
            } else {
                place.progress.save(book, &self.id, &file.path, &place.folder)?;
                expected_group
            };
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
        cancelled: &AtomicBool,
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
        #[cfg(test)]
        super::tests::staging::read_staged_file();
        if !places.still_holds(&place.folder, &file.path)
            || !places.look(&file.path).matches_file(file.now.as_ref())
            || progress::at(place, &place.name)? != place.progress.original
            || places.integration && !places.keeps_layout(file, &self.wanted)
            || cancelled.load(Ordering::Acquire)
            || move_file(place, from, to, flags).is_err()
        {
            return place.discard(&temporary, then);
        }
        if let Some(now) = &file.now {
            let replaced = place.read(&temporary);
            if !replaced.matches_file(Some(now))
                || !places.still_holds(&place.folder, &file.path)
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
    pub(super) fn run(
        &self,
        book: &mut Book,
        places: &Places<'_>,
        journal: Option<&Journal<'_>>,
    ) -> Result<Done, ProjectError> {
        self.run_checked(book, places, journal, &AtomicBool::new(false), |_, _| true)
    }

    pub(super) fn run_checked(
        &self,
        book: &mut Book,
        places: &Places<'_>,
        journal: Option<&Journal<'_>>,
        cancelled: &AtomicBool,
        mut current: impl FnMut(&str, bool) -> bool,
    ) -> Result<Done, ProjectError> {
        self.record(book, journal).map_err(|error| storage(&error))?;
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
                    clean &= matches!(
                        place.clean_partial(OsStr::new(&self.temporary(index)), &then.bytes),
                        Ok(Swapped::Left)
                    );
                }
            }
            remove_empty(places, &made);
            if clean {
                let _ = book.conn.execute("DELETE FROM points WHERE id=?1", [&self.id]);
            } else {
                return Err(lost(
                    "A temporary file may contain other edits. Review the recovery point for its name before trying again.",
                ));
            }
            return Err(trouble.0);
        }
        let (mut done, mut beside_kept) = (Done::default(), Vec::new());
        for (index, place) in staged.iter().enumerate() {
            let path = self.wanted[index].path.clone();
            let swapped = if !cancelled.load(Ordering::Acquire)
                && current(&path, done.left.is_empty() && beside_kept.is_empty())
                && places.ready(self, &staged, &done.restored, &made)
            {
                self.swap(book, places, index, place, cancelled)
            } else {
                let temporary = self.temporary(index);
                let then = self.wanted[index].then.as_ref().map(|file| file.entry);
                place.discard(OsStr::new(&temporary), then)
            }
            .map_err(|_| {
                lost("Lever couldn’t finish putting the files in place. Review the saved result before retrying.")
            })?;
            done.record(swapped, path, &self.temporary(index), &mut beside_kept);
        }
        if !made.is_empty() && !done.left.is_empty() {
            record_left(book, &self.id, &done.left, &beside_kept).map_err(|_| lost(UNCONFIRMED))?;
        }
        remove_empty(places, &made);
        if !places.integration {
            self.open_up(&made);
        } else if !self.folders.is_empty() {
            access::open_created(book, places, &self.id, &done)?;
        }
        if finish(book, &self.id, &done, &beside_kept, Ended::Whole, places.integration).is_err() && places.integration
        {
            return Err(lost(UNCONFIRMED));
        }
        done.left.extend(beside_kept.into_iter().map(|(_, path)| path));
        Ok(done)
    }
}

fn remove_empty(places: &Places<'_>, made: &[Made]) {
    for folder in made.iter().rev() {
        if places.still_holds(&folder.parent, &folder.path)
            && folder.in_place()
            && unlinkat(&folder.parent, &folder.name, AtFlags::REMOVEDIR).is_ok()
        {
            if let Some(settlement) = &places.settlement {
                settlement.record_edit();
            }
            let _ = folder.parent.sync_all();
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

fn save_left(
    tx: &rusqlite::Transaction<'_>,
    id: &str,
    left: &[String],
    beside: &[(String, String)],
) -> rusqlite::Result<()> {
    for (path, kept) in beside {
        let (parent, local): (String, String) = tx.query_row(
            "SELECT coalesce(s.member,p.parent),coalesce(s.local,?2)
             FROM points p LEFT JOIN restore_sources s ON s.point=p.id AND s.path=?2 WHERE p.id=?1",
            [id, path],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let name = Path::new(kept).file_name().unwrap_or_default();
        let local = Path::new(&local).with_file_name(name);
        tx.execute(
            "INSERT OR IGNORE INTO restore_kept(parent,path) VALUES (?1,?2)",
            rusqlite::params![parent, local.to_string_lossy()],
        )?;
    }
    for path in left {
        tx.execute("DELETE FROM files WHERE point=?1 AND path=?2", [id, path])?;
        tx.execute("DELETE FROM restore_groups WHERE point=?1 AND path=?2", [id, path])?;
    }
    Ok(())
}

fn record_left(book: &mut Book, id: &str, left: &[String], beside: &[(String, String)]) -> rusqlite::Result<()> {
    let tx = book.conn.transaction()?;
    save_left(&tx, id, left, beside)?;
    tx.commit()
}

fn finish(
    book: &mut Book,
    id: &str,
    done: &Done,
    beside: &[(String, String)],
    ended: Ended,
    integration: bool,
) -> rusqlite::Result<()> {
    let tx = book.conn.transaction()?;
    save_left(&tx, id, &done.left, beside)?;
    if ended != Ended::NotYet {
        tx.execute(
            "DELETE FROM restore_steps WHERE point=?1 AND NOT (written AND ?2)",
            rusqlite::params![id, integration],
        )?;
    }
    for path in &done.restored {
        tx.execute(
            "UPDATE files SET temporary=NULL WHERE point=?1 AND path=?2 AND after",
            [id, path],
        )?;
    }
    tx.execute(
        "UPDATE points SET ended=?2,interrupted=?3 WHERE id=?1",
        rusqlite::params![id, ended != Ended::NotYet, ended != Ended::Whole],
    )?;
    tx.execute(
        "DELETE FROM points WHERE id=?1 AND NOT EXISTS (SELECT 1 FROM files WHERE point=?1 AND after)",
        [id],
    )?;
    tx.commit()
}
