//! Non-blocking pipes, wake self-pipes, polling, descriptor mode helpers, random IDs, and lexical/date utilities.

use rustix::event::{PollFd, PollFlags, Timespec};
use rustix::pipe::{PipeFlags, pipe_with};
use std::collections::HashSet;
use std::io;
use std::os::fd::{AsFd, AsRawFd, OwnedFd, RawFd};
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) fn nonblocking_pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    pipe_with(PipeFlags::NONBLOCK | PipeFlags::CLOEXEC).map_err(io::Error::from)
}

/// Non-blocking self-pipe waking Lever's `poll(2)` loop from background threads.
pub(crate) struct WakePipe {
    read_fd: OwnedFd,
    write_fd: Arc<OwnedFd>,
}

/// Clonable sender end of a [`WakePipe`].
#[derive(Clone)]
pub(crate) struct WakeSender {
    write_fd: Arc<OwnedFd>,
}

impl WakeSender {
    pub(crate) fn wake(&self) {
        let _ = rustix::io::write(&*self.write_fd, &[1u8]);
    }
}

impl WakePipe {
    pub(crate) fn new() -> io::Result<Self> {
        let (read_fd, write_fd) = nonblocking_pipe()?;
        Ok(Self {
            read_fd,
            write_fd: Arc::new(write_fd),
        })
    }

    pub(crate) fn fd(&self) -> RawFd {
        self.read_fd.as_raw_fd()
    }

    pub(crate) fn sender(&self) -> WakeSender {
        WakeSender {
            write_fd: Arc::clone(&self.write_fd),
        }
    }

    /// Drains all pending wake bytes and returns whether at least one arrived.
    pub(crate) fn drain(&self) -> bool {
        let mut any = false;
        let mut buf = [0u8; 64];
        loop {
            match rustix::io::read(&self.read_fd, &mut buf) {
                Ok(n) if n > 0 => any = true,
                Ok(_) => break,
                Err(rustix::io::Errno::INTR) => {}
                Err(_) => break,
            }
        }
        any
    }
}

/// The user ID of the peer connected to a Unix stream socket, as recorded by
/// the kernel at `connect(2)`.
pub use crowbar_ipc::peer_uid;

/// Effective user ID of the current process.
pub fn current_uid() -> u32 {
    crowbar_ipc::current_euid()
}

/// Waits on `fds` until at least one descriptor is ready, `timeout_ms` elapses,
/// or a signal interrupts.
pub fn poll(fds: &mut [libc::pollfd], timeout_ms: libc::c_int) -> io::Result<usize> {
    // SAFETY: `fds` is a valid mutable slice of `pollfd`.
    let rc = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout_ms) };
    if rc < 0 {
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::Interrupted {
            return Ok(0);
        }
        return Err(err);
    }
    Ok(rc as usize)
}

pub(crate) fn ready_now(fd: &impl AsFd, flags: PollFlags) -> rustix::io::Result<PollFlags> {
    let mut fds = [PollFd::new(fd, flags)];
    rustix::io::retry_on_intr(|| rustix::event::poll(&mut fds, Some(&Timespec::default())))?;
    Ok(fds[0].revents())
}

/// Marks a file descriptor non-blocking.
pub fn set_nonblocking(fd: RawFd) -> io::Result<()> {
    // SAFETY: `fcntl` on an open file descriptor.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `fcntl` with `O_NONBLOCK` added to the existing flags.
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Sets the file mode bits on an open descriptor.
pub fn fchmod(fd: &impl AsRawFd, mode: u32) -> io::Result<()> {
    // SAFETY: `fchmod` on a valid open file descriptor.
    if unsafe { libc::fchmod(fd.as_raw_fd(), mode as libc::mode_t) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Sets the file mode bits on a path.
pub fn chmod(path: &Path, mode: u32) -> io::Result<()> {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

/// Removes `path` only if it is an existing Unix socket left behind by an
/// earlier process that did not stop cleanly.
pub fn remove_stale_socket(path: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_socket() => std::fs::remove_file(path),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Why [`lock_exclusive`] did not take its lock.
#[derive(Debug)]
pub enum LockError {
    /// Another open file holds the lock.
    Held,
    /// Opening or locking the file failed.
    Io(io::Error),
}

/// Opens `path` (created if missing), takes an exclusive `flock(2)` on it
/// without waiting, and sets its mode to `0600` once held. The kernel releases
/// the lock when the returned file is closed or the process dies.
pub fn lock_exclusive(path: &Path) -> Result<std::fs::File, LockError> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)
        .map_err(LockError::Io)?;
    match rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => {}
        Err(rustix::io::Errno::WOULDBLOCK) => return Err(LockError::Held),
        Err(e) => return Err(LockError::Io(e.into())),
    }
    fchmod(&file, 0o600).map_err(LockError::Io)?;
    Ok(file)
}

/// Generates `bytes` of random data formatted as lowercase hex, for Lever's
/// own thread IDs.
pub fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    let mut filled = 0;
    while filled < buf.len() {
        // SAFETY: `buf[filled..]` is valid writable memory of the passed length.
        let rc = unsafe { libc::getrandom(buf[filled..].as_mut_ptr().cast(), buf.len() - filled, 0) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            // Fallback unique-byte generator if getrandom fails.
            static MADE: AtomicU64 = AtomicU64::new(0);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |since| since.as_nanos() as u64);
            let mut seed = u64::from(std::process::id()) ^ nanos.rotate_left(17) ^ MADE.fetch_add(1, Ordering::Relaxed);
            for slot in &mut buf[filled..] {
                // SplitMix64: each step gives eight well-mixed bits.
                seed = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
                let mut mixed = seed;
                mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
                *slot = (mixed ^ (mixed >> 31)) as u8;
            }
            break;
        }
        filled += rc as usize;
    }
    let mut hex = String::with_capacity(bytes * 2);
    for byte in buf {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

/// Resolves `.` and `..` components lexically without touching the filesystem.
pub(crate) fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            c => out.push(c.as_os_str()),
        }
    }
    out
}

/// The file a path leads to now, through every link, and whether that is
/// certain. It is not when the path is a link itself, which can have been
/// meant instead of its file, or goes up from a folder that is not there.
/// Parts that are not there stay as they are written.
fn real_path(path: &Path) -> (PathBuf, bool) {
    let found = path.ancestors().find_map(|part| {
        let rest = path.strip_prefix(part).ok()?;
        Some((part.canonicalize().ok()?.join(rest), rest))
    });
    let (real, rest) = found.unwrap_or_else(|| (path.to_owned(), path));
    let is_link = path.symlink_metadata().is_ok_and(|meta| meta.is_symlink());
    let goes_up = rest.components().any(|part| part == Component::ParentDir);
    (normalize_lexical(&real), !is_link && !goes_up)
}

fn avoids_reported_links(path: &Path, links: &HashSet<(u64, u64)>, remaining: u8) -> bool {
    let mut at = PathBuf::new();
    let mut parts = path.components();
    while let Some(part) = parts.next() {
        at.push(part);
        if !matches!(part, Component::Normal(_)) {
            continue;
        }
        let metadata = match at.symlink_metadata() {
            Ok(metadata) => metadata,
            Err(error) => return error.kind() == io::ErrorKind::NotFound,
        };
        if metadata.is_symlink() {
            if remaining == 0 || links.contains(&(metadata.dev(), metadata.ino())) {
                return false;
            }
            let Ok(target) = at.read_link() else {
                return false;
            };
            at.pop();
            return avoids_reported_links(&at.join(target).join(parts.as_path()), links, remaining - 1);
        }
    }
    true
}

pub(crate) fn real_edits(paths: Vec<PathBuf>) -> impl Iterator<Item = (PathBuf, bool)> {
    let links: HashSet<_> = paths
        .iter()
        .filter_map(|path| path.symlink_metadata().ok())
        .filter(|metadata| metadata.is_symlink())
        .map(|metadata| (metadata.dev(), metadata.ino()))
        .collect();
    paths.into_iter().map(move |path| {
        let (real, certain) = real_path(&path);
        (
            real,
            certain && (links.is_empty() || avoids_reported_links(&path, &links, 40)),
        )
    })
}

/// Howard Hinnant's civil-from-epoch day count (`1970-01-01 => 0`).
pub(crate) fn days_from_civil(year: i64, month: u32, day: u32) -> Option<i64> {
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
            if leap { 29 } else { 28 }
        }
        _ => return None,
    };
    if day == 0 || day > max_day {
        return None;
    }
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400) as u64;
    let m = u64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + u64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe as i64 - 719_468)
}

/// Howard Hinnant's algorithm converting days since `1970-01-01` to `(year, month, day)`.
pub(crate) fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32)
}
