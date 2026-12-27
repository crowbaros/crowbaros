use super::{
    File, MAX_BYTES, MAX_FILE, Path, PathBuf, ProjectCopy, Result, Visited, failure, git, stage::DIRECTORY, verify,
    verify_launch,
};
use crate::project::entries::{READ_FILE, changed, unchanged};
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, ResolveFlags, openat2, statat};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::time::{Duration, Instant};

pub(crate) const CHECK_TIME: Duration = Duration::from_secs(5);
pub(crate) const UNVERIFIED: &str =
    "Lever couldn’t check all the files in this version. Check its folder and try again.";

struct Files {
    until: Instant,
    visited: Visited,
    bytes: u64,
    entries: BTreeMap<PathBuf, (std::fs::Metadata, [u8; 32])>,
}

fn open(dir: &File, path: &Path, flags: OFlags) -> Result<File> {
    let resolve = ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV;
    Ok(openat2(dir, path, flags, Mode::empty(), resolve)?.into())
}

impl Files {
    fn check(&self) -> Result<()> {
        if Instant::now() >= self.until {
            return Err(failure(UNVERIFIED));
        }
        Ok(())
    }

    fn contents(&mut self, file: &File, len: u64) -> Result<[u8; 32]> {
        if len > MAX_FILE || len > self.bytes {
            return Err(failure(UNVERIFIED));
        }
        self.bytes -= len;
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

    fn folder(&mut self, dir: &File, at: &Path, git: bool) -> Result<()> {
        let before = dir.metadata()?;
        for item in Dir::read_from(dir)? {
            self.check()?;
            let item = item?;
            let name = OsStr::from_bytes(item.file_name().to_bytes());
            if name == "." || name == ".." || git && name == ".git" {
                continue;
            }
            let path = at.join(name);
            self.visited.visit(&path)?;
            let stat = statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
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
            let digest = if meta.is_dir() {
                self.folder(&file, &path, false)?;
                [0; 32]
            } else {
                self.contents(&file, meta.len())?
            };
            unchanged(&file, &meta)?;
            self.entries.insert(path, (meta, digest));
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

pub(crate) fn revision(copy: &ProjectCopy, until: Instant, starting: bool) -> Result<String> {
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
    };
    files.check()?;
    let mut digest = Sha256::new();
    let git = copy.git.as_ref();
    let index = || {
        git.map(|info| git::version(Path::new(&copy.working.path), info, starting))
            .transpose()
    };
    let initial = index()?;
    if let Some(state) = initial {
        digest.update([1]);
        digest.update(state);
    } else {
        digest.update([0]);
    }
    files.folder(&root, Path::new(""), git.is_some())?;
    let revision = files.finish(&root, digest)?;
    if index()? != initial {
        return Err(changed());
    }
    unchanged(&root, &before)?;
    verify_launch(copy)?;
    files.check()?;
    Ok(revision)
}
