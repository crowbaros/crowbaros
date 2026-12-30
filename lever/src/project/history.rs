use super::entries::{Ignores, READ_FILE, excluded_name, git_metadata, group_id, open_entry, unchanged};
use super::{Folder, ProjectError, copies};
use crowbar_protocol::lever::{
    ChangeDetail, ChangeKind, ChangedFile, CopyExclusion, CopyFolder, DirectoryIdentity, EMPTY_FILE_DIFF,
    TRUNCATED_DIFF,
};
use rustix::fs::{AtFlags, Dir, FileType, OFlags, statat};
use rustix::io::Errno;
use sha2::{Digest, Sha256};
use similar::TextDiff;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::{File, Metadata};
use std::io::Read;
use std::ops::Bound::{Excluded, Unbounded};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[cfg(test)]
mod tests;

#[cfg(test)]
thread_local! {
    pub(super) static NEXT_LIMITS: std::cell::Cell<Option<TimeLimits>> = const { std::cell::Cell::new(None) };
}

const MAX_ENTRIES: usize = 16_384;
const MAX_DEPTH: usize = 48;
const MAX_PATH_BYTES: usize = 2 * 1024 * 1024;
const MAX_FILE: usize = 16 * 1024 * 1024;
const MAX_READ: usize = 96 * 1024 * 1024;
const MAX_HASHED: usize = 48 * 1024 * 1024;
const MAX_TEXT_FILE: usize = 512 * 1024;
const MAX_TEXT: usize = 20 * 1024 * 1024;
const MAX_CHANGES: usize = 128;
const MAX_CHANGE_PATHS: usize = 64 * 1024;
const MAX_DIFF: usize = 64 * 1024;
const MAX_DIFFS: usize = 256 * 1024;
const MAX_DIFF_LINES: usize = 16_384;
const ALL: Holding<'static> = Holding {
    large: true,
    earlier: None,
};
pub(crate) const TIME_LIMITS: TimeLimits = TimeLimits {
    capture: Duration::from_millis(500),
    hash: Duration::from_millis(125),
    compare: Duration::from_millis(250),
};

#[derive(Clone, Copy)]
pub(crate) struct TimeLimits {
    capture: Duration,
    hash: Duration,
    compare: Duration,
}

impl TimeLimits {
    pub(crate) const fn new(capture: Duration, hash: Duration) -> Self {
        Self {
            capture,
            hash,
            compare: Duration::ZERO,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Scope {
    pub(crate) cwd: String,
    pub(crate) folders: Vec<Folder>,
    pub(crate) excluded: BTreeSet<PathBuf>,
    pub(crate) excluded_identities: BTreeSet<String>,
}

pub(crate) struct Comparison {
    pub(crate) ancestors: Vec<Folder>,
    pub(crate) incomplete: bool,
    pub(crate) files: Vec<(ChangedFile, Option<String>)>,
    same_metadata: bool,
}

impl Comparison {
    pub(crate) fn project_unchanged(&self) -> bool {
        self.same_metadata && !self.incomplete && self.files.is_empty()
    }
}

pub(crate) enum Contents {
    Text(Arc<String>),
    WatcherProbe(&'static str),
    Binary([u8; 32]),
    Digest([u8; 32]),
}

impl Contents {
    pub(crate) fn text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            Self::WatcherProbe(text) => Some(text),
            Self::Binary(_) | Self::Digest(_) => None,
        }
    }

    pub(crate) fn into_text(self) -> Option<String> {
        match self {
            Self::Text(text) => Some(Arc::unwrap_or_clone(text)),
            Self::WatcherProbe(text) => Some(text.into()),
            Self::Binary(_) | Self::Digest(_) => None,
        }
    }

    pub(crate) fn digest(&self) -> [u8; 32] {
        match self {
            Self::Text(text) => Sha256::digest(text.as_bytes()).into(),
            Self::WatcherProbe(text) => Sha256::digest(text.as_bytes()).into(),
            Self::Binary(hash) | Self::Digest(hash) => *hash,
        }
    }

    /// The digest a capture already computed. Text has none until someone hashes it.
    fn known_digest(&self) -> Option<[u8; 32]> {
        match self {
            Self::Binary(digest) | Self::Digest(digest) => Some(*digest),
            Self::Text(_) | Self::WatcherProbe(_) => None,
        }
    }

    fn same(&self, other: &Self) -> bool {
        if let (Some(left), Some(right)) = (self.text(), other.text()) {
            std::ptr::eq(left, right) || left == right
        } else {
            self.digest() == other.digest()
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct ObservedEntry {
    inode: u64,
    created: Option<u128>,
    mode: u32,
    group: u32,
}

#[derive(Default)]
pub(crate) struct Snapshot {
    ancestors: Vec<Folder>,
    pub(super) git_heads: Option<Vec<Option<String>>>,
    pub(super) entries: BTreeMap<PathBuf, ObservedEntry>,
    pub(crate) files: BTreeMap<PathBuf, Contents>,
    pub(crate) modes: BTreeMap<PathBuf, u32>,
    pub(crate) folders: BTreeMap<PathBuf, u32>,
    pub(super) groups: BTreeMap<PathBuf, u32>,
    pub(crate) skipped: BTreeSet<PathBuf>,
    pub(crate) ignored: BTreeSet<PathBuf>,
    pub(super) omissions: BTreeMap<PathBuf, BTreeMap<CopyExclusion, u64>>,
    excluded_inputs: bool,
    incomplete: bool,
    stopped: bool,
    stopped_in: Option<PathBuf>,
    large: Large,
}

/// Contents that a comparison knows only by their digest.
pub(crate) type Large = HashMap<[u8; 32], Vec<u8>>;

impl Snapshot {
    fn record_entry(&mut self, path: &Path, metadata: &Metadata) {
        let modes = if metadata.is_dir() {
            &mut self.folders
        } else {
            &mut self.modes
        };
        modes.insert(path.to_owned(), metadata.mode() & 0o777);
        let group = group_id(metadata);
        self.groups.insert(path.to_owned(), group);
        if self.git_heads.is_some() {
            self.entries.insert(
                path.to_owned(),
                ObservedEntry {
                    inode: metadata.ino(),
                    created: metadata
                        .created()
                        .ok()
                        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|time| time.as_nanos()),
                    mode: metadata.mode(),
                    group,
                },
            );
        }
    }

    pub(crate) fn take_large(&mut self) -> Large {
        std::mem::take(&mut self.large)
    }

    pub(crate) fn is_partial(&self) -> bool {
        self.incomplete || self.stopped
    }

    pub(super) fn covers_project(&self) -> bool {
        !self.is_partial() && !self.excluded_inputs && self.skipped.is_empty()
    }

    pub(crate) fn is_stopped(&self) -> bool {
        self.stopped
    }

    pub(crate) fn covers(&self, path: &Path) -> bool {
        !path.ancestors().any(|part| self.skipped.contains(part))
    }

    pub(super) fn observed(&self, path: &Path) -> bool {
        self.covers(path)
            && (!self.stopped
                || self.groups.contains_key(path)
                || self.stopped_in.as_ref().is_some_and(|stopped| {
                    path.ancestors()
                        .find(|parent| self.folders.contains_key(*parent))
                        .is_some_and(|parent| !stopped.starts_with(parent))
                }))
    }
}

fn kind_of_change(before: &Snapshot, after: &Snapshot, path: &Path) -> Option<ChangeKind> {
    match (before.files.get(path), after.files.get(path)) {
        (None | Some(Contents::WatcherProbe(_)), None | Some(Contents::WatcherProbe(_))) => None,
        (Some(left), Some(right)) if !left.same(right) => Some(ChangeKind::Modified),
        (None, Some(_)) if !before.stopped => Some(ChangeKind::Added),
        (Some(_), None) if !after.stopped => Some(ChangeKind::Deleted),
        _ => None,
    }
}

/// Every path that differs between two snapshots which both cover it.
pub(crate) fn changed_paths<'a>(before: &'a Snapshot, after: &'a Snapshot) -> BTreeSet<&'a Path> {
    before
        .files
        .keys()
        .chain(after.files.keys())
        .map(PathBuf::as_path)
        .filter(|path| kind_of_change(before, after, path).is_some() && before.covers(path) && after.covers(path))
        .collect()
}

/// Which contents a capture holds on to besides the text it reads.
#[derive(Clone, Copy)]
pub(crate) struct Holding<'a> {
    /// Whether contents known by their digest are kept for a recovery point.
    pub(crate) large: bool,
    /// The snapshot this capture will be compared with. Equal text is shared
    /// with it, and equal large contents are not held again.
    pub(crate) earlier: Option<&'a Snapshot>,
}

struct Scan<'a> {
    scope: &'a Scope,
    holding: Holding<'a>,
    registered: &'a [String],
    others: HashSet<&'a str>,
    base: &'a Path,
    track_project: bool,
    snapshot: Snapshot,
    tracked: BTreeSet<PathBuf>,
    tracked_root: PathBuf,
    ignores: Ignores,
    entries: usize,
    paths: usize,
    read: usize,
    hashed: usize,
    hash_left: Duration,
    text: usize,
    deadline: Instant,
}

impl Scope {
    fn contains(&self, ancestors: &[Folder], registered: &[String]) -> bool {
        let mut inside = false;
        for folder in ancestors.iter().rev() {
            if self.excluded.contains(Path::new(&folder.path))
                || self.excluded_identities.iter().any(|saved| *saved == folder.identity)
            {
                return false;
            }
            if self
                .folders
                .iter()
                .any(|saved| saved.is(&folder.path, &folder.identity))
            {
                inside = true;
            } else if inside && registered.contains(&folder.identity) {
                return false;
            }
        }
        inside
    }

    fn verified_base(&self, ancestors: &[Folder], registered: &[String]) -> Option<&Path> {
        if !self.contains(ancestors, registered) {
            return None;
        }
        common_base(&self.folders)
    }
}

/// The folder that a project's comparisons name files from.
pub(crate) fn common_base(folders: &[Folder]) -> Option<&Path> {
    Path::new(&folders.first()?.path)
        .ancestors()
        .skip(usize::from(folders.len() > 1))
        .find(|p| folders.iter().all(|folder| Path::new(&folder.path).starts_with(p)))
}

pub(crate) fn capture(scope: &Scope, registered: &[String], limits: TimeLimits) -> Snapshot {
    capture_holding(scope, registered, limits, ALL)
}

pub(crate) fn capture_project(scope: &Scope, registered: &[String], limits: TimeLimits) -> Snapshot {
    capture_holding(scope, registered, limits, ALL)
}

pub(super) fn capture_prepared(scope: &Scope, limits: TimeLimits) -> Snapshot {
    scan(scope, &[], limits, ALL, false)
}

pub(crate) fn capture_holding(
    scope: &Scope,
    registered: &[String],
    limits: TimeLimits,
    holding: Holding<'_>,
) -> Snapshot {
    scan(scope, registered, limits, holding, true)
}

fn scan(
    scope: &Scope,
    registered: &[String],
    limits: TimeLimits,
    holding: Holding<'_>,
    track_project: bool,
) -> Snapshot {
    #[cfg(test)]
    let limits = NEXT_LIMITS.take().unwrap_or(limits);
    let deadline = Instant::now() + limits.capture;
    let ancestors = std::env::home_dir()
        .and_then(|home| Folder::for_match(&scope.cwd, &home))
        .unwrap_or_default();
    let Some(base) = scope.verified_base(&ancestors, registered) else {
        return Snapshot {
            incomplete: true,
            stopped: true,
            ..Snapshot::default()
        };
    };
    let mut scan = Scan {
        scope,
        holding,
        registered,
        others: scope
            .excluded_identities
            .iter()
            .chain(registered)
            .map(String::as_str)
            .collect(),
        base,
        track_project,
        snapshot: Snapshot {
            ancestors,
            git_heads: track_project.then(Vec::new),
            ..Snapshot::default()
        },
        tracked: BTreeSet::new(),
        tracked_root: PathBuf::new(),
        ignores: Ignores::default(),
        entries: 0,
        paths: 0,
        read: 0,
        hashed: 0,
        hash_left: limits.hash,
        text: 0,
        deadline,
    };
    for folder in &scope.folders {
        let root = Path::new(&folder.path);
        scan.ignores.stack.clear();
        if scan.folder(root, folder).is_err() {
            scan.snapshot.incomplete = true;
            scan.snapshot.skipped.insert(scan.relative(root));
        }
        if scan.snapshot.stopped {
            break;
        }
    }
    scan.snapshot
}

fn unavailable() -> ProjectError {
    ProjectError::Filesystem("The project could not be read completely.".into())
}

fn watcher_probe(path: &Path, owner: u32, bytes: &[u8]) -> Option<&'static str> {
    let value = match bytes {
        b"" => "",
        b"0" => "0",
        b"1" => "1",
        _ => return None,
    };
    let dir = path.parent()?;
    let nonce = dir.file_name()?.to_str()?.strip_prefix("fswatch-probe-")?;
    (path.ends_with("probe")
        && nonce.len() == 12
        && nonce.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        && owner == crate::sys::current_uid()
        && dir.parent()?.ends_with(format!("claude-{owner}")))
    .then_some(value)
}

fn is_text(text: &str) -> bool {
    !text.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
}

fn utf8_tail(bytes: &[u8]) -> Option<usize> {
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(e) if e.error_len().is_none() => std::str::from_utf8(&bytes[..e.valid_up_to()]).ok()?,
        Err(_) => return None,
    };
    is_text(text).then_some(bytes.len() - text.len())
}

impl<'a> Scan<'a> {
    fn omit(&mut self, reason: CopyExclusion) {
        if self.holding.large && self.holding.earlier.is_none() {
            let counts = self.snapshot.omissions.entry(self.tracked_root.clone()).or_default();
            *counts.entry(reason).or_default() += 1;
        }
    }

    fn earlier(&self, path: &Path) -> Option<&'a Contents> {
        self.holding.earlier?.files.get(&self.relative(path))
    }

    fn relative(&self, path: &Path) -> PathBuf {
        path.strip_prefix(self.base).unwrap_or(path).to_owned()
    }

    fn tracked_path(&self, path: &Path) -> PathBuf {
        path.strip_prefix(&self.tracked_root).unwrap_or(path).to_owned()
    }

    fn tracked(&self, path: &Path) -> bool {
        self.tracked.contains(&self.tracked_path(path))
    }

    fn tracked_or_below(&self, path: &Path) -> bool {
        let path = self.tracked_path(path);
        self.tracked
            .range::<Path, _>((Excluded(path.as_path()), Unbounded))
            .next()
            .is_some_and(|tracked| tracked.starts_with(&path))
    }

    fn folder(&mut self, root: &Path, folder: &Folder) -> Result<(), ProjectError> {
        if root.parent().is_none()
            || std::env::home_dir().as_deref() == Some(root)
            || !self.scope.contains(&Folder::ancestors(&folder.path), self.registered)
            || root.ancestors().any(|p| {
                matches!(
                    excluded_name(p),
                    Some(CopyExclusion::GitMetadata | CopyExclusion::Sensitive)
                )
            })
        {
            return Err(unavailable());
        }
        let source = CopyFolder {
            path: folder.path.clone(),
            identity: folder.identity.clone(),
        };
        let dir = copies::verify(&source)?;
        if git_metadata(&dir)? {
            return Err(unavailable());
        }
        let head = self.track_project.then(|| copies::head(root).ok()).flatten();
        root.clone_into(&mut self.tracked_root);
        self.tracked = if self.track_project {
            match copies::tracked(root) {
                Ok(tracked) => tracked,
                Err(_) => {
                    self.snapshot.git_heads = None;
                    BTreeSet::new()
                }
            }
        } else {
            BTreeSet::new()
        };
        let excludes = self
            .track_project
            .then(|| copies::info_exclude(root))
            .transpose()?
            .flatten();
        if let Some(rules) = &excludes {
            self.ignores.add(root, rules)?;
        }
        self.visit(&dir, root, 0, false)?;
        copies::verify(&source)?;
        if self.track_project && copies::info_exclude(root)? != excludes {
            return Err(unavailable());
        }
        if let Some(heads) = &mut self.snapshot.git_heads {
            match head {
                Some(before) if copies::head(root).is_ok_and(|after| after == before) => heads.push(before),
                _ => self.snapshot.git_heads = None,
            }
        }
        Ok(())
    }

    fn visit(&mut self, dir: &File, path: &Path, depth: usize, ignored: bool) -> Result<(), ProjectError> {
        let before = dir.metadata()?;
        if self.track_project {
            self.ignores.read(dir, path)?;
        }
        self.snapshot.record_entry(&self.relative(path), &before);
        for entry in Dir::read_from(dir)? {
            let entry = entry?;
            let name = OsStr::from_bytes(entry.file_name().to_bytes());
            if name == "." || name == ".." {
                continue;
            }
            let full = path.join(name);
            let relative = self.relative(&full);
            self.entries += 1;
            self.paths += relative.as_os_str().len();
            if self.entries > MAX_ENTRIES || self.paths > MAX_PATH_BYTES || Instant::now() >= self.deadline {
                self.snapshot.stopped = true;
                self.snapshot.stopped_in = Some(self.relative(path));
                break;
            }
            if let Some(reason) = excluded_name(&full) {
                if name != ".git" || depth != 0 {
                    self.omit(reason);
                }
                self.snapshot.excluded_inputs |= name != ".git" || depth != 0;
                continue;
            }
            if self.scope.excluded.contains(&full) || self.scope.folders.iter().any(|f| Path::new(&f.path) == full) {
                self.omit(CopyExclusion::NotKept);
                self.snapshot.excluded_inputs = true;
                continue;
            }
            let levels = self.ignores.stack.len();
            let result = self.entry(dir, before.dev(), &full, depth, ignored);
            self.ignores.stack.truncate(levels);
            match result {
                Ok(None) => {}
                Ok(Some(reason)) => {
                    self.omit(reason);
                    self.snapshot.skipped.insert(relative);
                }
                Err(_) => {
                    self.snapshot.incomplete = true;
                    self.snapshot.skipped.insert(relative);
                }
            }
            if self.snapshot.stopped {
                break;
            }
        }
        unchanged(dir, &before)
    }

    fn entry(
        &mut self,
        dir: &File,
        device: u64,
        full: &Path,
        depth: usize,
        parent_ignored: bool,
    ) -> Result<Option<CopyExclusion>, ProjectError> {
        let name = full.file_name().ok_or_else(unavailable)?;
        if full.as_os_str().len() > 4096 || name.to_str().is_none_or(|s| s.contains(char::is_control)) {
            return Err(unavailable());
        }
        let stat = statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
        let kind = FileType::from_raw_mode(stat.st_mode);
        if stat.st_dev != device {
            return Ok(Some(CopyExclusion::Special));
        }
        let relative = self.relative(full);
        let ignored = parent_ignored || self.ignores.matched(full, kind == FileType::Directory);
        let admitted = match kind {
            FileType::Directory => self.tracked_or_below(full),
            FileType::RegularFile => self.tracked(full),
            _ => false,
        };
        if ignored && !admitted {
            self.snapshot.ignored.insert(relative);
            return Ok(Some(CopyExclusion::Ignored));
        }
        match kind {
            FileType::Directory => {
                if depth >= MAX_DEPTH {
                    return Err(unavailable());
                }
                let (child, _) = open_entry(dir, name, READ_FILE | OFlags::DIRECTORY, &stat)?;
                let identity = DirectoryIdentity::of(&child)?;
                if self.others.contains(identity.0.as_str())
                    || git_metadata(&child)?
                    || match statat(&child, ".git", AtFlags::SYMLINK_NOFOLLOW) {
                        Ok(_) => true,
                        Err(Errno::NOENT) => false,
                        Err(err) => return Err(err.into()),
                    }
                {
                    return Ok(Some(CopyExclusion::NotKept));
                }
                self.visit(&child, full, depth + 1, ignored)?;
            }
            FileType::RegularFile if stat.st_nlink == 1 => {
                let (file, meta) = open_entry(dir, name, READ_FILE, &stat)?;
                let len = usize::try_from(meta.len()).map_err(|_| unavailable())?;
                if len > MAX_FILE || len > MAX_READ - self.read {
                    return Err(unavailable());
                }
                let contents = self.read_file(&file, len, full, meta.uid())?;
                unchanged(&file, &meta)?;
                let relative = self.relative(full);
                self.snapshot.record_entry(&relative, &meta);
                self.snapshot.files.insert(relative, contents);
            }
            FileType::Symlink | FileType::RegularFile => return Ok(Some(CopyExclusion::Link)),
            _ => return Ok(Some(CopyExclusion::Special)),
        }
        Ok(None)
    }

    fn read_file(&mut self, mut file: &File, len: usize, path: &Path, owner: u32) -> Result<Contents, ProjectError> {
        let mut bytes = vec![0; len.min(4096)];
        self.read += bytes.len();
        file.read_exact(&mut bytes)?;
        if let Some(value) = watcher_probe(path, owner, &bytes) {
            return Ok(Contents::WatcherProbe(value));
        }
        let mut tail = utf8_tail(&bytes);
        if let Some(carry) = tail
            && len <= MAX_TEXT_FILE
            && len <= MAX_TEXT - self.text
        {
            let start = bytes.len();
            self.read += len - start;
            bytes.reserve_exact(len - start);
            bytes.resize(len, 0);
            file.read_exact(&mut bytes[start..])?;
            bytes = match String::from_utf8(bytes) {
                Ok(text) if is_text(&text[start - carry..]) => {
                    self.text += len;
                    return Ok(Contents::Text(match self.earlier(path) {
                        Some(Contents::Text(earlier)) if **earlier == text => earlier.clone(),
                        _ => Arc::new(text),
                    }));
                }
                Ok(text) => text.into_bytes(),
                Err(error) => error.into_bytes(),
            };
            tail = None;
        }
        let start = Instant::now();
        if len > MAX_HASHED - self.hashed || self.hash_left.is_zero() {
            return Err(unavailable());
        }
        self.hashed += len;
        let mut hash = Sha256::new();
        hash.update(&bytes);
        let mut remaining = len - bytes.len();
        if self.holding.large {
            bytes.reserve_exact(remaining);
        }
        let mut buffer = [0u8; 16 * 1024];
        if let Some(n) = tail {
            buffer[..n].copy_from_slice(&bytes[bytes.len() - n..]);
        }
        self.read += remaining;
        while remaining > 0 {
            if Instant::now() >= self.deadline || start.elapsed() >= self.hash_left {
                self.hash_left = Duration::ZERO;
                return Err(unavailable());
            }
            let carry = tail.unwrap_or_default();
            let size = remaining.min(buffer.len() - carry);
            let end = carry + size;
            let chunk = &mut buffer[carry..end];
            file.read_exact(chunk)?;
            hash.update(&*chunk);
            if self.holding.large {
                bytes.extend_from_slice(chunk);
            }
            if tail.is_some() {
                tail = utf8_tail(&buffer[..end]);
                if let Some(n) = tail {
                    buffer.copy_within(end - n..end, 0);
                }
            }
            remaining -= size;
        }
        self.hash_left = self.hash_left.saturating_sub(start.elapsed());
        let digest = hash.finalize().into();
        let contents = if tail == Some(0) {
            Contents::Digest(digest)
        } else {
            Contents::Binary(digest)
        };
        if self.holding.large && self.earlier(path).and_then(Contents::known_digest) != Some(digest) {
            self.snapshot.large.insert(digest, bytes);
        }
        Ok(contents)
    }
}

pub(crate) fn compare(before: &Snapshot, after: &Snapshot, limits: TimeLimits) -> Comparison {
    let deadline = Instant::now() + limits.compare;
    let mut result = Comparison {
        ancestors: after.ancestors.clone(),
        incomplete: before.is_partial() || after.is_partial(),
        files: Vec::new(),
        same_metadata: before.covers_project()
            && after.covers_project()
            && before.git_heads.is_some()
            && before.git_heads == after.git_heads
            && before.entries == after.entries,
    };
    let mut path_bytes = 0;
    let mut remaining = MAX_DIFFS;
    let names: BTreeSet<_> = before.files.keys().chain(after.files.keys()).collect();
    for path in names {
        if Instant::now() >= deadline {
            result.incomplete = true;
            break;
        }
        let old = before.files.get(path);
        let new = after.files.get(path);
        result.same_metadata &=
            matches!(old, Some(Contents::WatcherProbe(_))) == matches!(new, Some(Contents::WatcherProbe(_)));
        let Some(kind) = kind_of_change(before, after, path) else {
            continue;
        };
        if !before.covers(path) || !after.covers(path) {
            result.incomplete = true;
            continue;
        }
        path_bytes += path.as_os_str().len();
        if path_bytes > MAX_CHANGE_PATHS || result.files.len() >= MAX_CHANGES {
            result.incomplete = true;
            break;
        }
        let (detail, patch) = if [old, new]
            .into_iter()
            .flatten()
            .any(|c| matches!(c, Contents::Binary(_)))
        {
            (ChangeDetail::Binary, None)
        } else if let Some((text, clipped)) = difference(old, new, remaining.min(MAX_DIFF), deadline) {
            result.incomplete |= clipped;
            remaining -= text.len();
            (ChangeDetail::Text, Some(text))
        } else {
            result.incomplete = true;
            (ChangeDetail::Unavailable, None)
        };
        result.files.push((
            ChangedFile {
                path: path.to_string_lossy().into_owned(),
                kind,
                detail,
            },
            patch,
        ));
    }
    result
}

fn too_many_lines(text: &str) -> bool {
    let breaks = text
        .match_indices(['\r', '\n'])
        .filter(|(i, c)| *c != "\r" || text.as_bytes().get(i + 1) != Some(&b'\n'))
        .take(MAX_DIFF_LINES + 1)
        .count();
    let unterminated = !text.is_empty() && !text.ends_with(['\r', '\n']);
    breaks + usize::from(unterminated) > MAX_DIFF_LINES
}

fn difference(
    old: Option<&Contents>,
    new: Option<&Contents>,
    limit: usize,
    deadline: Instant,
) -> Option<(String, bool)> {
    fn text(c: Option<&Contents>) -> Option<&str> {
        c.map_or(Some(""), Contents::text)
    }
    let (old, new) = (text(old)?, text(new)?);
    if limit < TRUNCATED_DIFF.len() || too_many_lines(old) || too_many_lines(new) {
        return None;
    }
    if old.is_empty() && new.is_empty() {
        return Some((EMPTY_FILE_DIFF.into(), false));
    }
    let diff = TextDiff::configure()
        .deadline(deadline.min(Instant::now() + Duration::from_millis(30)))
        .diff_lines(old, new);
    let mut patch = diff.unified_diff().to_string();
    let clipped = patch.len() > limit;
    if clipped {
        patch.truncate(patch.floor_char_boundary(limit - TRUNCATED_DIFF.len()));
        patch.push_str(TRUNCATED_DIFF);
        patch.shrink_to_fit();
    }
    Some((patch, clipped))
}
