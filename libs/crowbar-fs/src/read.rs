// SPDX-License-Identifier: MIT
//! FIFO-safe `O_NONBLOCK` regular-file opens and bounded readers.

use std::{
    ffi::CString,
    fmt,
    fs::{File, Metadata, OpenOptions},
    io::{self, Read},
    os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd},
    os::unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::{Component, Path},
};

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

/// Open an existing path relative to `dir` (or `AT_FDCWD` when `dir` is `None`), always adding
/// `O_NOFOLLOW | O_CLOEXEC`. Rejects `O_CREAT` / `O_TMPFILE` because no mode is accepted.
#[expect(unsafe_code, reason = "POSIX openat(2) with O_NOFOLLOW has no std wrapper")]
pub fn open_at_nofollow(dir: Option<BorrowedFd<'_>>, path: &Path, flags: i32) -> io::Result<OwnedFd> {
    if (flags & libc::O_CREAT) != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "open_at_nofollow does not create files",
        ));
    }
    let c_path = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains NUL"))?;
    let dir_fd = dir.map_or(libc::AT_FDCWD, |fd| fd.as_raw_fd());
    // SAFETY: `c_path` is NUL-terminated and valid for the call; `dir_fd` is `AT_FDCWD` or an open
    // `BorrowedFd`; `O_CREAT` is rejected above so 3-argument `openat` is well-defined.
    let fd = unsafe { libc::openat(dir_fd, c_path.as_ptr(), flags | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `fd >= 0` is a newly opened, owned descriptor returned by `openat`.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

#[expect(unsafe_code, reason = "POSIX fstatat(2) with AT_SYMLINK_NOFOLLOW has no std wrapper")]
fn fstatat_nofollow(dir: BorrowedFd<'_>, name: &Path) -> io::Result<libc::stat> {
    let c_name = CString::new(name.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains NUL"))?;
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: `dir` is a valid open fd, `c_name` is NUL-terminated, and `stat` points to
    // properly aligned writable stack storage for `libc::stat`.
    let rc = unsafe {
        libc::fstatat(
            dir.as_raw_fd(),
            c_name.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `fstatat` succeeded and populated all fields of `stat`.
    Ok(unsafe { stat.assume_init() })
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
    let mut dir = open_at_nofollow(None, root, libc::O_RDONLY | libc::O_DIRECTORY)?;
    for part in parts {
        dir = open_at_nofollow(Some(dir.as_fd()), part, libc::O_RDONLY | libc::O_DIRECTORY)?;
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
    let mut dir = open_at_nofollow(None, root, libc::O_RDONLY | libc::O_DIRECTORY).map_err(ReadError::from_io)?;
    for folder in folders {
        dir = open_at_nofollow(Some(dir.as_fd()), folder, libc::O_RDONLY | libc::O_DIRECTORY)
            .map_err(ReadError::from_io)?;
    }

    let pre = fstatat_nofollow(dir.as_fd(), leaf).map_err(ReadError::from_io)?;
    if (pre.st_mode & libc::S_IFMT) != libc::S_IFREG {
        return Err(ReadError::NotRegularFile);
    }
    if let Some(limit) = max_bytes
        && u64::try_from(pre.st_size).unwrap_or(u64::MAX) > limit
    {
        return Err(ReadError::TooLarge { max_bytes: limit });
    }

    let fd =
        open_at_nofollow(Some(dir.as_fd()), leaf, libc::O_RDONLY | libc::O_NONBLOCK).map_err(ReadError::from_io)?;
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
