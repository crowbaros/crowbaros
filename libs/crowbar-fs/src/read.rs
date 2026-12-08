// SPDX-License-Identifier: MIT
//! FIFO-safe `O_NONBLOCK` regular-file opens and bounded readers.

use std::{
    ffi::CString,
    fmt,
    fs::{File, Metadata, OpenOptions},
    io::{self, Read},
    os::fd::{AsFd, BorrowedFd, OwnedFd},
    os::unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::{Component, Path},
};

use rustix::fs::{AtFlags, FileType, Mode, OFlags, Stat};

const NOFOLLOW_CLOEXEC: OFlags = OFlags::NOFOLLOW.union(OFlags::CLOEXEC);
const OPEN_DIR: OFlags = OFlags::RDONLY.union(OFlags::DIRECTORY);
const OPEN_LEAF: OFlags = OFlags::RDONLY.union(OFlags::NONBLOCK);

/// Typed error returned by bounded regular-file opens and reads.
#[derive(Debug)]
pub enum ReadError {
    NotFound(io::Error),
    PermissionDenied(io::Error),
    NotRegularFile,
    TooLarge { max_bytes: u64 },
    Io(io::Error),
}

impl ReadError {
    /// Convert a standard [`io::Error`] into a [`ReadError`].
    pub fn from_io(err: io::Error) -> Self {
        match err.kind() {
            io::ErrorKind::NotFound => Self::NotFound(err),
            io::ErrorKind::PermissionDenied => Self::PermissionDenied(err),
            _ => Self::Io(err),
        }
    }
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(err) | Self::PermissionDenied(err) | Self::Io(err) => write!(f, "{err}"),
            Self::NotRegularFile => write!(f, "not a regular file"),
            Self::TooLarge { max_bytes } => write!(f, "file exceeds the {max_bytes} byte limit"),
        }
    }
}

impl std::error::Error for ReadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::NotFound(err) | Self::PermissionDenied(err) | Self::Io(err) => Some(err),
            Self::NotRegularFile | Self::TooLarge { .. } => None,
        }
    }
}

impl From<io::Error> for ReadError {
    fn from(err: io::Error) -> Self {
        Self::from_io(err)
    }
}

fn open_regular_flags(path: &Path, flags: i32, max_bytes: Option<u64>) -> Result<(File, Metadata), ReadError> {
    // Pre-stat before open() so device nodes and special files are rejected without open-time side effects.
    let pre = if (flags & libc::O_NOFOLLOW) != 0 {
        std::fs::symlink_metadata(path)
    } else {
        std::fs::metadata(path)
    }
    .map_err(ReadError::from_io)?;
    if !pre.is_file() {
        return Err(ReadError::NotRegularFile);
    }
    if let Some(limit) = max_bytes
        && pre.len() > limit
    {
        return Err(ReadError::TooLarge { max_bytes: limit });
    }

    // Re-validate on the open fd to close TOCTOU swaps between pre-stat and open.
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(flags)
        .open(path)
        .map_err(ReadError::from_io)?;
    let meta = file.metadata().map_err(ReadError::from_io)?;
    if !meta.is_file() {
        return Err(ReadError::NotRegularFile);
    }
    if let Some(limit) = max_bytes
        && meta.len() > limit
    {
        return Err(ReadError::TooLarge { max_bytes: limit });
    }
    Ok((file, meta))
}

/// Open `path` with `O_NONBLOCK | O_CLOEXEC` and verify via `fstat` that it is a regular file
/// (rejecting FIFOs, sockets, device nodes, and directories without blocking).
///
/// If `max_bytes` is `Some(limit)`, also rejects files whose reported size exceeds `limit`.
pub fn open_regular_nonblock(path: &Path, max_bytes: Option<u64>) -> Result<(File, Metadata), ReadError> {
    open_regular_flags(path, libc::O_NONBLOCK | libc::O_CLOEXEC, max_bytes)
}

/// Same as [`open_regular_nonblock`], additionally passing `O_NOFOLLOW` so the final path
/// component cannot be a symbolic link.
pub fn open_regular_nofollow_nonblock(path: &Path, max_bytes: Option<u64>) -> Result<(File, Metadata), ReadError> {
    open_regular_flags(path, libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC, max_bytes)
}

fn c_path(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains NUL"))
}

fn open_at(dir: Option<BorrowedFd<'_>>, path: &Path, flags: OFlags) -> io::Result<OwnedFd> {
    let c_path = c_path(path)?;
    Ok(rustix::fs::openat(
        dir.unwrap_or(rustix::fs::CWD),
        c_path.as_c_str(),
        flags.union(NOFOLLOW_CLOEXEC),
        Mode::empty(),
    )?)
}

/// Open an existing path relative to `dir` (or `AT_FDCWD` when `dir` is `None`), always adding
/// `O_NOFOLLOW | O_CLOEXEC`. Rejects `O_CREAT` / `O_TMPFILE` because no mode is accepted.
pub fn open_at_nofollow(dir: Option<BorrowedFd<'_>>, path: &Path, flags: i32) -> io::Result<OwnedFd> {
    if (flags & libc::O_CREAT) != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "open_at_nofollow does not create files",
        ));
    }
    open_at(dir, path, OFlags::from_bits_retain(flags.cast_unsigned()))
}

fn fstatat_nofollow(dir: BorrowedFd<'_>, name: &Path) -> io::Result<Stat> {
    let c_name = c_path(name)?;
    Ok(rustix::fs::statat(dir, c_name.as_c_str(), AtFlags::SYMLINK_NOFOLLOW)?)
}

fn plain_components(relative: &Path) -> io::Result<Vec<&Path>> {
    relative
        .components()
        .map(|part| match part {
            Component::Normal(name) => Ok(Path::new(name)),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Only plain names are opened",
            )),
        })
        .collect()
}

/// Open a directory at `relative` beneath `root`, refusing symbolic links at `root` and every
/// segment of `relative`.
pub fn open_dir_beneath_nofollow(root: &Path, relative: &Path) -> io::Result<File> {
    let parts = plain_components(relative)?;
    let mut dir = open_at(None, root, OPEN_DIR)?;
    for part in parts {
        dir = open_at(Some(dir.as_fd()), part, OPEN_DIR)?;
    }
    Ok(File::from(dir))
}

/// Open a regular file at `relative` beneath `root` without following symbolic links at `root`,
/// any intermediate segment, or the leaf, with `O_NONBLOCK | O_CLOEXEC`.
pub fn open_regular_beneath_nofollow(
    root: &Path,
    relative: &Path,
    max_bytes: Option<u64>,
) -> Result<(File, Metadata), ReadError> {
    let parts = plain_components(relative).map_err(ReadError::from_io)?;
    let Some((leaf, folders)) = parts.split_last() else {
        return Err(ReadError::Io(io::Error::new(
            io::ErrorKind::InvalidInput,
            "No path to open",
        )));
    };
    let mut dir = open_at(None, root, OPEN_DIR).map_err(ReadError::from_io)?;
    for folder in folders {
        dir = open_at(Some(dir.as_fd()), folder, OPEN_DIR).map_err(ReadError::from_io)?;
    }

    let pre = fstatat_nofollow(dir.as_fd(), leaf).map_err(ReadError::from_io)?;
    if FileType::from_raw_mode(pre.st_mode) != FileType::RegularFile {
        return Err(ReadError::NotRegularFile);
    }
    if let Some(limit) = max_bytes
        && u64::try_from(pre.st_size).unwrap_or(u64::MAX) > limit
    {
        return Err(ReadError::TooLarge { max_bytes: limit });
    }

    let fd = open_at(Some(dir.as_fd()), leaf, OPEN_LEAF).map_err(ReadError::from_io)?;
    let file = File::from(fd);
    let meta = file.metadata().map_err(ReadError::from_io)?;
    if !meta.is_file() {
        return Err(ReadError::NotRegularFile);
    }
    if let Some(limit) = max_bytes
        && meta.len() > limit
    {
        return Err(ReadError::TooLarge { max_bytes: limit });
    }
    Ok((file, meta))
}

/// Read an entire regular file into memory with `O_NONBLOCK | O_CLOEXEC`, failing with
/// [`ReadError::TooLarge`] if the file exceeds `max_bytes`.
pub fn read_regular_bounded(path: &Path, max_bytes: u64) -> Result<Vec<u8>, ReadError> {
    let (file, meta) = open_regular_nonblock(path, Some(max_bytes))?;
    let cap = (meta.len().min(max_bytes)) as usize;
    let mut bytes = Vec::with_capacity(cap);
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(ReadError::from_io)?;
    if bytes.len() as u64 > max_bytes {
        return Err(ReadError::TooLarge { max_bytes });
    }
    Ok(bytes)
}

/// Read up to `max_bytes` from the start of a regular file with `O_NONBLOCK | O_CLOEXEC`.
///
/// Unlike [`read_regular_bounded`], files larger than `max_bytes` succeed and return their
/// leading `max_bytes` bytes (suitable for header probing and text previews).
pub fn read_regular_prefix(path: &Path, max_bytes: u64) -> Result<Vec<u8>, ReadError> {
    let (file, meta) = open_regular_nonblock(path, None)?;
    let cap = (meta.len().min(max_bytes)) as usize;
    let mut bytes = Vec::with_capacity(cap);
    file.take(max_bytes)
        .read_to_end(&mut bytes)
        .map_err(ReadError::from_io)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        env,
        ffi::CString,
        fs,
        os::unix::{ffi::OsStrExt, fs::symlink},
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
        time::{SystemTime, UNIX_EPOCH},
    };

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_root(label: &str) -> PathBuf {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!("crowbar-fs-read-{label}-{}-{stamp}-{seq}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn read_regular_bounded_and_prefix_enforce_limits() {
        let root = temp_root("limits");
        let file = root.join("sample.bin");
        fs::write(&file, b"0123456789").unwrap();

        assert_eq!(read_regular_bounded(&file, 10).unwrap(), b"0123456789");
        assert!(matches!(
            read_regular_bounded(&file, 9),
            Err(ReadError::TooLarge { max_bytes: 9 })
        ));
        assert_eq!(read_regular_prefix(&file, 4).unwrap(), b"0123");
        assert!(matches!(
            read_regular_bounded(&root, 1024),
            Err(ReadError::NotRegularFile)
        ));
        assert!(matches!(
            read_regular_bounded(&root.join("missing"), 1024),
            Err(ReadError::NotFound(_))
        ));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    #[expect(unsafe_code, reason = "test creates a FIFO via libc::mkfifo")]
    fn nonblock_rejects_fifo_without_blocking_and_nofollow_rejects_symlink() {
        let root = temp_root("fifo-symlink");
        let fifo = root.join("pipe");
        let c_fifo = CString::new(fifo.as_os_str().as_bytes()).unwrap();
        // SAFETY: `c_fifo` is NUL-terminated and valid for `mkfifo`.
        let rc = unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) };
        assert_eq!(rc, 0, "mkfifo failed");

        assert!(matches!(
            read_regular_bounded(&fifo, 64),
            Err(ReadError::NotRegularFile)
        ));
        assert!(matches!(read_regular_prefix(&fifo, 64), Err(ReadError::NotRegularFile)));

        let real = root.join("real.txt");
        let link = root.join("link.txt");
        fs::write(&real, b"hello").unwrap();
        symlink(&real, &link).unwrap();

        assert_eq!(read_regular_bounded(&link, 64).unwrap(), b"hello");
        assert!(open_regular_nofollow_nonblock(&link, Some(64)).is_err());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn each_call_by_descriptor_passes_the_flags_it_names_and_no_other() {
        let bits = |flags: libc::c_int| OFlags::from_bits_retain(flags.cast_unsigned());
        assert_eq!(NOFOLLOW_CLOEXEC, bits(libc::O_NOFOLLOW | libc::O_CLOEXEC));
        assert_eq!(
            OPEN_DIR.union(NOFOLLOW_CLOEXEC),
            bits(libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        );
        assert_eq!(
            OPEN_LEAF.union(NOFOLLOW_CLOEXEC),
            bits(libc::O_RDONLY | libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        );
        let callers = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NONBLOCK | libc::O_PATH;
        assert_eq!(bits(callers).bits(), callers.cast_unsigned());
        assert_eq!(
            AtFlags::SYMLINK_NOFOLLOW,
            AtFlags::from_bits_retain(libc::AT_SYMLINK_NOFOLLOW.cast_unsigned())
        );
        assert_eq!(Mode::empty().bits(), 0);
        for (format, regular) in [
            (libc::S_IFREG, true),
            (libc::S_IFDIR, false),
            (libc::S_IFLNK, false),
            (libc::S_IFIFO, false),
            (libc::S_IFSOCK, false),
            (libc::S_IFCHR, false),
            (libc::S_IFBLK, false),
        ] {
            assert_eq!(
                FileType::from_raw_mode(format | 0o7777) == FileType::RegularFile,
                regular,
                "{format:o}"
            );
            assert_eq!((format | 0o7777) & libc::S_IFMT == libc::S_IFREG, regular, "{format:o}");
        }
    }

    #[test]
    fn an_open_by_descriptor_fails_with_the_errno_of_the_call_and_the_text_of_each_refusal() {
        let root = temp_root("errno");
        fs::create_dir_all(root.join("folder")).unwrap();
        fs::write(root.join("file"), b"x").unwrap();
        symlink(root.join("folder"), root.join("link")).unwrap();
        let directory = libc::O_RDONLY | libc::O_DIRECTORY;

        let created = open_at_nofollow(None, &root.join("new"), libc::O_WRONLY | libc::O_CREAT).unwrap_err();
        assert_eq!(created.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(created.to_string(), "open_at_nofollow does not create files");
        assert!(!root.join("new").exists());

        let nul = open_at_nofollow(None, Path::new(std::ffi::OsStr::from_bytes(b"/tmp/a\0b")), directory).unwrap_err();
        assert_eq!(nul.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(nul.to_string(), "path contains NUL");

        let folder = open_at_nofollow(None, &root, directory).unwrap();
        let errno = |name: &str, flags: i32| {
            open_at_nofollow(Some(folder.as_fd()), Path::new(name), flags)
                .unwrap_err()
                .raw_os_error()
        };
        assert_eq!(errno("missing", directory), Some(libc::ENOENT));
        assert_eq!(errno("file", directory), Some(libc::ENOTDIR));
        assert_eq!(errno("link", directory), Some(libc::ENOTDIR));
        assert_eq!(errno("link", libc::O_RDONLY), Some(libc::ELOOP));
        assert!(open_at_nofollow(Some(folder.as_fd()), Path::new("folder"), directory).is_ok());
        assert!(open_at_nofollow(None, &root.join("link"), directory).is_err());

        assert_eq!(
            fstatat_nofollow(folder.as_fd(), Path::new("missing"))
                .unwrap_err()
                .raw_os_error(),
            Some(libc::ENOENT)
        );
        let nul = fstatat_nofollow(folder.as_fd(), Path::new(std::ffi::OsStr::from_bytes(b"a\0b"))).unwrap_err();
        assert_eq!(nul.to_string(), "path contains NUL");

        let dotdot = open_dir_beneath_nofollow(&root, Path::new("folder/..")).unwrap_err();
        assert_eq!(dotdot.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(dotdot.to_string(), "Only plain names are opened");
        let none = open_regular_beneath_nofollow(&root, Path::new(""), None).unwrap_err();
        assert_eq!(none.to_string(), "No path to open");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn beneath_nofollow_walks_directories_and_rejects_symlinks_and_special_files() {
        let root = temp_root("beneath");
        let sub = root.join("a/b");
        fs::create_dir_all(&sub).unwrap();
        let file = sub.join("entry.desktop");
        fs::write(&file, b"hello").unwrap();

        let opened_dir = open_dir_beneath_nofollow(&root, Path::new("a/b")).unwrap();
        assert!(opened_dir.metadata().unwrap().is_dir());

        let (mut opened_file, meta) =
            open_regular_beneath_nofollow(&root, Path::new("a/b/entry.desktop"), Some(64)).unwrap();
        assert_eq!(meta.len(), 5);
        let mut content = String::new();
        opened_file.read_to_string(&mut content).unwrap();
        assert_eq!(content, "hello");

        assert!(matches!(
            open_regular_beneath_nofollow(&root, Path::new("a/b/entry.desktop"), Some(4)),
            Err(ReadError::TooLarge { max_bytes: 4 })
        ));
        assert!(matches!(
            open_regular_beneath_nofollow(&root, Path::new("a/b"), Some(64)),
            Err(ReadError::NotRegularFile)
        ));

        symlink(&sub, root.join("a/link_dir")).unwrap();
        assert!(open_dir_beneath_nofollow(&root, Path::new("a/link_dir")).is_err());
        assert!(open_regular_beneath_nofollow(&root, Path::new("a/link_dir/entry.desktop"), Some(64)).is_err());

        symlink(&file, sub.join("link.desktop")).unwrap();
        assert!(matches!(
            open_regular_beneath_nofollow(&root, Path::new("a/b/link.desktop"), Some(64)),
            Err(ReadError::NotRegularFile)
        ));

        let _ = fs::remove_dir_all(&root);
    }
}
