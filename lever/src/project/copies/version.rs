use super::{
    CopyExclusion, File, MAX_BYTES, MAX_ENTRIES, MAX_FILE, Path, PathBuf, ProjectCopy, Result, Visited, excluded_name,
    failure, git, seen::Stamp, stage::DIRECTORY, verify, verify_launch,
};
use crate::project::entries::{READ_FILE, changed, unchanged};
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, ResolveFlags, Stat, openat2, statat};
use rustix::io::Errno;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::Metadata;
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

pub(crate) const CHECK_TIME: Duration = Duration::from_secs(20);
const UNVERIFIED: &str = "Lever couldn’t verify the files in this version. Check for links or changes and try again.";
const TIMED_OUT: &str =
    "Lever couldn’t check this version in 20 seconds. Try again or leave out large generated folders.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unverified {
    Files,
    TimedOut,
}

impl Unverified {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::Files => UNVERIFIED,
            Self::TimedOut => TIMED_OUT,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct StartingPaths(Arc<[[u8; 32]]>);

impl StartingPaths {
    fn mark(path: &Path) -> [u8; 32] {
        Sha256::digest(path.as_os_str().as_bytes()).into()
    }

    fn contains(&self, path: &Path) -> bool {
        self.0.binary_search(&Self::mark(path)).is_ok()
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        self.0.as_flattened()
    }

    pub(crate) fn fingerprint(&self, basis: &str) -> [u8; 32] {
        Sha256::new()
            .chain_update(basis)
            .chain_update(self.bytes())
            .finalize()
            .into()
    }

    pub(crate) fn read(bytes: &[u8], basis: &str, fingerprint: &[u8]) -> Option<Self> {
        let (marks, extra) = bytes.as_chunks::<32>();
        if !extra.is_empty() || marks.len() > MAX_ENTRIES || !marks.is_sorted_by(|a, b| a < b) {
            return None;
        }
        let paths = Self(marks.into());
        (paths.fingerprint(basis) == fingerprint).then_some(paths)
    }
}

pub(crate) struct Basis {
    pub(crate) revision: String,
    pub(crate) paths: StartingPaths,
}

type Digests = BTreeMap<PathBuf, (Stamp, SystemTime, [u8; 32])>;

pub(crate) struct Recheck<'a> {
    copy: &'a ProjectCopy,
    starting: &'a StartingPaths,
    expected: &'a str,
    digests: Digests,
}

impl<'a> Recheck<'a> {
    pub(crate) fn new(copy: &'a ProjectCopy, starting: &'a StartingPaths, expected: &'a str) -> Self {
        Self {
            copy,
            starting,
            expected,
            digests: Digests::new(),
        }
    }

    pub(crate) fn current(&mut self) -> bool {
        checked_revision(
            self.copy,
            Instant::now() + CHECK_TIME,
            Some(self.starting),
            Some(&mut self.digests),
        )
        .is_ok_and(|basis| basis.revision == self.expected)
    }
}

struct Files<'a> {
    until: Instant,
    visited: Visited,
    bytes: u64,
    entries: BTreeMap<PathBuf, (Metadata, [u8; 32])>,
    repository: bool,
    tracked: git::Tracked,
    starting: Option<&'a StartingPaths>,
    digests: Option<&'a mut Digests>,
}

fn open(dir: &File, path: &Path, flags: OFlags) -> Result<File> {
    let resolve = ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV;
    Ok(openat2(dir, path, flags, Mode::empty(), resolve)?.into())
}

fn entry(dir: &File, name: &OsStr, stat: &Stat) -> Result<(File, Metadata)> {
    let flags = match FileType::from_raw_mode(stat.st_mode) {
        FileType::Directory => DIRECTORY,
        FileType::RegularFile if stat.st_nlink == 1 => READ_FILE,
        _ => return Err(failure(UNVERIFIED)),
    };
    let file = open(dir, name.as_ref(), flags)?;
    let meta = file.metadata()?;
    if meta.ino() != stat.st_ino
        || meta.mode() != stat.st_mode
        || meta.dev() != stat.st_dev
        || meta.is_file() && meta.nlink() != 1
        || meta.ctime() != stat.st_ctime
        || meta.ctime_nsec() != stat.st_ctime_nsec as i64
    {
        return Err(changed());
    }
    Ok((file, meta))
}

impl Files<'_> {
    fn check(&self) -> Result<()> {
        if Instant::now() >= self.until {
            return Err(failure(TIMED_OUT));
        }
        Ok(())
    }

    fn charge(&mut self, len: u64) -> Result<()> {
        if len > MAX_FILE || len > self.bytes {
            return Err(failure(UNVERIFIED));
        }
        self.bytes -= len;
        Ok(())
    }

    fn contents(&mut self, path: &Path, file: &File, meta: &Metadata) -> Result<[u8; 32]> {
        self.charge(meta.len())?;
        let Some(digests) = self.digests.as_deref() else {
            return self.read(file, meta.len());
        };
        let stamp = Stamp::from(meta);
        let modified = meta.modified()?;
        if let Some((before, time, digest)) = digests.get(path)
            && *before == stamp
            && *time == modified
        {
            return Ok(*digest);
        }
        let digest = self.read(file, meta.len())?;
        if let Some(digests) = self.digests.as_deref_mut() {
            digests.insert(path.to_owned(), (stamp, modified, digest));
        }
        Ok(digest)
    }

    fn read(&self, file: &File, len: u64) -> Result<[u8; 32]> {
        let mut buffer = [0; 32 * 1024];
        let mut read = file.take(len + 1);
        let mut digest = Sha256::new();
        loop {
            self.check()?;
            let n = read.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            digest.update(&buffer[..n]);
        }
        if read.limit() != 1 {
            return Err(changed());
        }
        Ok(digest.finalize().into())
    }

    fn rules(&mut self, dir: &File, at: &Path) -> Result<()> {
        let name = OsStr::new(".gitignore");
        let stat = match statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) if FileType::from_raw_mode(stat.st_mode) == FileType::Directory => return Ok(()),
            Ok(stat) => stat,
            Err(Errno::NOENT) => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        let (file, meta) = entry(dir, name, &stat)?;
        self.charge(meta.len())?;
        let rules = self.tracked.ignores.read_file(&file, &meta, at)?;
        self.entries
            .insert(at.join(name), (meta, Sha256::digest(rules.as_bytes()).into()));
        Ok(())
    }

    fn folder(&mut self, dir: &File, at: &Path, hidden: bool) -> Result<()> {
        let before = dir.metadata()?;
        let level = self.tracked.ignores.stack.len();
        if !hidden {
            self.rules(dir, at)?;
        }
        for item in Dir::read_from(dir)? {
            self.check()?;
            let item = item?;
            let name = OsStr::from_bytes(item.file_name().to_bytes());
            if name == "." || name == ".." || self.repository && at.as_os_str().is_empty() && name == ".git" {
                continue;
            }
            let path = at.join(name);
            self.visited.visit(&path)?;
            if name == ".gitignore" && self.entries.contains_key(&path) {
                continue;
            }
            let stat = statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
            let kind = FileType::from_raw_mode(stat.st_mode);
            let ignored = hidden
                || !self.repository && excluded_name(&path) == Some(CopyExclusion::Generated)
                || self.tracked.ignores.matched(&path, kind == FileType::Directory);
            if ignored
                && let Some(starting) = self.starting
                && !starting.contains(&path)
                && !self.tracked.at_or_below(&path, self.until)?
            {
                if !matches!(kind, FileType::RegularFile | FileType::Symlink | FileType::Directory) {
                    return Err(failure(UNVERIFIED));
                }
                open(dir, name.as_ref(), OFlags::PATH | OFlags::CLOEXEC | OFlags::NOFOLLOW)?;
                continue;
            }
            let (file, meta) = entry(dir, name, &stat)?;
            let digest = if meta.is_dir() {
                self.folder(&file, &path, ignored)?;
                [0; 32]
            } else {
                self.contents(&path, &file, &meta)?
            };
            unchanged(&file, &meta)?;
            self.entries.insert(path, (meta, digest));
        }
        self.tracked.ignores.stack.truncate(level);
        unchanged(dir, &before)
    }

    fn finish(&self, root: &File, mut digest: Sha256) -> Result<Basis> {
        let mut marks = Vec::new();
        for (path, (before, contents)) in &self.entries {
            self.check()?;
            let file = open(root, path, OFlags::PATH | OFlags::CLOEXEC)?;
            let now = file.metadata()?;
            if before.dev() != now.dev() || before.ino() != now.ino() {
                return Err(changed());
            }
            unchanged(&file, before)?;
            if self.starting.is_none() {
                marks.push(StartingPaths::mark(path));
            }
            digest.update(path.as_os_str().as_bytes());
            digest.update([0]);
            digest.update(before.mode().to_le_bytes());
            digest.update(contents);
        }
        let paths = self.starting.cloned().unwrap_or_else(|| {
            marks.sort_unstable();
            StartingPaths(marks.into())
        });
        Ok(Basis {
            revision: format!("{:x}", digest.finalize()),
            paths,
        })
    }
}

pub(crate) fn start(copy: &ProjectCopy, until: Instant) -> std::result::Result<Basis, Unverified> {
    check(copy, until, None)
}

pub(crate) fn revision(
    copy: &ProjectCopy,
    until: Instant,
    starting: &StartingPaths,
) -> std::result::Result<String, Unverified> {
    check(copy, until, Some(starting)).map(|basis| basis.revision)
}

fn check(
    copy: &ProjectCopy,
    until: Instant,
    starting: Option<&StartingPaths>,
) -> std::result::Result<Basis, Unverified> {
    let until = until.min(Instant::now() + CHECK_TIME);
    checked_revision(copy, until, starting, None).map_err(|_| {
        if Instant::now() >= until {
            Unverified::TimedOut
        } else {
            Unverified::Files
        }
    })
}

fn checked_revision(
    copy: &ProjectCopy,
    until: Instant,
    starting: Option<&StartingPaths>,
    digests: Option<&mut Digests>,
) -> Result<Basis> {
    verify_launch(copy)?;
    for giver in &copy.from {
        verify(giver)?;
    }
    let root = verify(&copy.working)?;
    let before = root.metadata()?;
    let mut files = Files {
        until,
        visited: Visited::default(),
        bytes: MAX_BYTES,
        entries: BTreeMap::new(),
        repository: copy.git.is_some(),
        tracked: git::Tracked::default(),
        starting,
        digests,
    };
    files.check()?;
    let mut digest = Sha256::new();
    let git = copy.git.as_ref();
    let index = |tracked: Option<&mut git::Tracked>| {
        git.map(|info| git::version(Path::new(&copy.working.path), info, starting.is_none(), tracked, until))
            .transpose()
    };
    let initial = index(Some(&mut files.tracked))?;
    if let Some(state) = initial {
        digest.update([1]);
        digest.update(state);
    } else {
        digest.update([0]);
    }
    files.folder(&root, Path::new(""), false)?;
    let revision = files.finish(&root, digest)?;
    if index(None)? != initial {
        return Err(changed());
    }
    unchanged(&root, &before)?;
    verify_launch(copy)?;
    files.check()?;
    Ok(revision)
}
