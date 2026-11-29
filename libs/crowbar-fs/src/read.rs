// SPDX-License-Identifier: MIT
//! FIFO-safe `O_NONBLOCK` regular-file opens and bounded readers.

use std::{
    fmt,
    fs::{File, Metadata, OpenOptions},
    io::{self, Read},
    os::unix::fs::OpenOptionsExt,
    path::Path,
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
    // Pre-check metadata before calling open() so device nodes and ordinary special files are
    // rejected without side effects from opening them.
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

    // Open with O_NONBLOCK | O_CLOEXEC (and O_NOFOLLOW if requested) and re-validate on the open
    // descriptor to close TOCTOU replacements between stat and open.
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
    fn nonblock_rejects_fifo_without_blocking_and_nofollow_rejects_symlink() {
        let root = temp_root("fifo-symlink");
        let fifo = root.join("pipe");
        let c_fifo = CString::new(fifo.as_os_str().as_bytes()).unwrap();
        let rc = unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) };
        assert_eq!(rc, 0, "mkfifo failed");

        // Must return immediately with NotRegularFile instead of hanging for a writer.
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
}
