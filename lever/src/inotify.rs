//! A non-blocking Linux `inotify` instance that reads its events as
//! [`RawEvent`]s, for the waits' event sources (ADR 0052): Base's service
//! report and a thread's project folder.

use std::ffi::OsString;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::Path;

/// One event as the kernel gave it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RawEvent {
    pub wd: i32,
    pub mask: u32,
    /// The entry in the watched directory, when the event is about one.
    pub name: Option<OsString>,
}

/// What one read returned.
#[derive(Debug, Default)]
pub(crate) struct Batch {
    pub events: Vec<RawEvent>,
    /// The kernel's queue overflowed: events were lost.
    pub overflowed: bool,
    /// More waits to be read: the read stopped at its bound.
    pub more: bool,
}

pub(crate) struct Inotify {
    fd: OwnedFd,
}

impl Inotify {
    pub(crate) fn new() -> io::Result<Self> {
        // SAFETY: `inotify_init1` takes only flag bits and returns a new fd or -1.
        let raw = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `raw` is a valid file descriptor `inotify_init1` just gave us.
        Ok(Self {
            fd: unsafe { OwnedFd::from_raw_fd(raw) },
        })
    }

    pub(crate) fn raw_fd(&self) -> RawFd {
        self.fd.as_raw_fd()
    }

    pub(crate) fn add_watch(&self, path: &Path, mask: u32) -> io::Result<i32> {
        let mut bytes = path.as_os_str().as_bytes().to_vec();
        if bytes.contains(&0) {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        bytes.push(0);
        // SAFETY: `bytes` is a NUL-terminated path with no NUL inside it.
        let wd = unsafe { libc::inotify_add_watch(self.fd.as_raw_fd(), bytes.as_ptr().cast(), mask) };
        if wd < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(wd)
        }
    }

    pub(crate) fn rm_watch(&self, wd: i32) {
        // SAFETY: removing a watch descriptor from our own instance; a stale one fails harmlessly.
        unsafe {
            libc::inotify_rm_watch(self.fd.as_raw_fd(), wd);
        }
    }

    /// Reads what waits, at most `max_bytes` of it, so a folder that never
    /// stops changing cannot hold Lever.
    pub(crate) fn read(&self, max_bytes: usize) -> Batch {
        let mut batch = Batch::default();
        let mut buf = vec![0u8; 16 * 1024];
        let mut total = 0usize;
        loop {
            if total >= max_bytes {
                batch.more = true;
                return batch;
            }
            // SAFETY: reading into a buffer we own, of the length we pass.
            let n = unsafe { libc::read(self.fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if n < 0 {
                if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return batch;
            }
            if n == 0 {
                return batch;
            }
            let n = n as usize;
            total += n;
            let header = size_of::<libc::inotify_event>();
            let mut offset = 0;
            while offset + header <= n {
                // SAFETY: the kernel wrote a whole `inotify_event` header at `offset`.
                let event = unsafe { std::ptr::read_unaligned(buf.as_ptr().add(offset).cast::<libc::inotify_event>()) };
                let name_len = event.len as usize;
                let name_end = (offset + header + name_len).min(n);
                let name = (name_len > 0).then(|| {
                    let raw = &buf[offset + header..name_end];
                    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
                    OsString::from_vec(raw[..end].to_vec())
                });
                if event.mask & libc::IN_Q_OVERFLOW != 0 {
                    batch.overflowed = true;
                } else {
                    batch.events.push(RawEvent {
                        wd: event.wd,
                        mask: event.mask,
                        name: name.filter(|n| !n.is_empty()),
                    });
                }
                offset += header + name_len;
            }
        }
    }
}
