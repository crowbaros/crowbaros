use super::{
    File, MAX_BYTES, MAX_FILE, Path, PathBuf, ProjectCopy, Result, Visited, failure, git, stage::DIRECTORY, verify,
    verify_launch,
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
use std::time::{Duration, Instant};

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

struct Files {
    until: Instant,
    visited: Visited,
    bytes: u64,
    entries: BTreeMap<PathBuf, (Metadata, [u8; 32])>,
    git: Option<git::Tracked>,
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

impl Files {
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

    fn contents(&mut self, file: &File, len: u64) -> Result<[u8; 32]> {
        self.charge(len)?;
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
        let git = self.git.as_mut().ok_or_else(changed)?;
        let rules = git.ignores.read_file(&file, &meta, at)?;
        self.entries
            .insert(at.join(name), (meta, Sha256::digest(rules.as_bytes()).into()));
        Ok(())
    }

    fn folder(&mut self, dir: &File, at: &Path, hidden: bool) -> Result<()> {
        let before = dir.metadata()?;
        let level = self.git.as_ref().map_or(0, |git| git.ignores.stack.len());
        if self.git.is_some() && !hidden {
            self.rules(dir, at)?;
        }
        for item in Dir::read_from(dir)? {
            self.check()?;
            let item = item?;
            let name = OsStr::from_bytes(item.file_name().to_bytes());
            if name == "." || name == ".." || self.git.is_some() && at.as_os_str().is_empty() && name == ".git" {
                continue;
            }
            let path = at.join(name);
            self.visited.visit(&path)?;
            if name == ".gitignore" && self.entries.contains_key(&path) {
                continue;
            }
            let stat = statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
            let kind = FileType::from_raw_mode(stat.st_mode);
            let ignored = if let Some(git) = &mut self.git {
                let ignored = hidden || git.ignores.matched(&path, kind == FileType::Directory);
                if ignored && !git.at_or_below(&path, self.until)? {
                    if !matches!(kind, FileType::RegularFile | FileType::Symlink | FileType::Directory) {
                        return Err(failure(UNVERIFIED));
                    }
                    open(dir, name.as_ref(), OFlags::PATH | OFlags::CLOEXEC | OFlags::NOFOLLOW)?;
                    continue;
                }
                ignored
            } else {
                false
            };
            let (file, meta) = entry(dir, name, &stat)?;
            let digest = if meta.is_dir() {
                self.folder(&file, &path, ignored)?;
                [0; 32]
            } else {
                self.contents(&file, meta.len())?
            };
            unchanged(&file, &meta)?;
            self.entries.insert(path, (meta, digest));
        }
        if let Some(git) = &mut self.git {
            git.ignores.stack.truncate(level);
        }
        unchanged(dir, &before)
    }

    fn finish(&self, root: &File, mut digest: Sha256) -> Result<String> {
        for (path, (before, contents)) in &self.entries {
            self.check()?;
            let file = open(root, path, OFlags::PATH | OFlags::CLOEXEC)?;
            let now = file.metadata()?;
            if before.dev() != now.dev() || before.ino() != now.ino() {
                return Err(changed());
            }
            unchanged(&file, before)?;
            digest.update(path.as_os_str().as_bytes());
            digest.update([0]);
            digest.update(before.mode().to_le_bytes());
            digest.update(contents);
        }
        Ok(format!("{:x}", digest.finalize()))
    }
}

pub(crate) fn revision(copy: &ProjectCopy, until: Instant, starting: bool) -> std::result::Result<String, Unverified> {
    let until = until.min(Instant::now() + CHECK_TIME);
    checked_revision(copy, until, starting).map_err(|_| {
        if Instant::now() >= until {
            Unverified::TimedOut
        } else {
            Unverified::Files
        }
    })
}

fn checked_revision(copy: &ProjectCopy, until: Instant, starting: bool) -> Result<String> {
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
        git: copy.git.as_ref().map(|_| git::Tracked::default()),
    };
    files.check()?;
    let mut digest = Sha256::new();
    let git = copy.git.as_ref();
    let index = |tracked: Option<&mut git::Tracked>| {
        git.map(|info| git::version(Path::new(&copy.working.path), info, starting, tracked, until))
            .transpose()
    };
    let initial = index(files.git.as_mut())?;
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
