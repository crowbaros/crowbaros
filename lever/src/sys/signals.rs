//! Async-signal-safe stop and SIGCHLD notification pipes.

use super::fds::nonblocking_pipe;
use std::io;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::sync::atomic::{AtomicI32, Ordering};

static SIGNAL_PIPE_WRITE: AtomicI32 = AtomicI32::new(-1);
static SIGNAL_CHLD_WRITE: AtomicI32 = AtomicI32::new(-1);

extern "C" fn handle_signal(sig: libc::c_int) {
    let fd = SIGNAL_PIPE_WRITE.load(Ordering::Relaxed);
    if fd >= 0 {
        let byte = sig as u8;
        // SAFETY: `write` to a non-blocking pipe is async-signal-safe, and
        // `errno` is put back so the call this handler interrupted still
        // reports its own error.
        unsafe {
            let errno = libc::__errno_location();
            let saved = *errno;
            let _ = libc::write(fd, (&raw const byte).cast(), 1);
            *errno = saved;
        }
    }
}

extern "C" fn handle_sigchld(_sig: libc::c_int) {
    let fd = SIGNAL_CHLD_WRITE.load(Ordering::Relaxed);
    if fd >= 0 {
        let byte = 1u8;
        // SAFETY: `write` to a non-blocking pipe is async-signal-safe, and
        // `errno` is preserved.
        unsafe {
            let errno = libc::__errno_location();
            let saved = *errno;
            let _ = libc::write(fd, (&raw const byte).cast(), 1);
            *errno = saved;
        }
    }
}

/// Receives `SIGTERM`/`SIGINT` and `SIGCHLD` over separate non-blocking pipes
/// readable by `poll`, so child exits never fill the stop-signal pipe and
/// orphans are reaped as soon as they exit.
pub struct SignalPipe {
    read: OwnedFd,
    _write: OwnedFd,
    chld_read: OwnedFd,
    _chld_write: OwnedFd,
}

impl SignalPipe {
    /// Installs signal handlers for `SIGTERM`, `SIGINT`, and `SIGCHLD` and
    /// returns the readable pipe ends.
    pub fn install() -> io::Result<Self> {
        let (read, write) = nonblocking_pipe()?;
        let (chld_read, chld_write) = nonblocking_pipe()?;
        SIGNAL_PIPE_WRITE.store(write.as_raw_fd(), Ordering::Release);
        SIGNAL_CHLD_WRITE.store(chld_write.as_raw_fd(), Ordering::Release);

        // SAFETY: `handle_signal` and `handle_sigchld` only perform an atomic
        // load and `write(2)`.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = handle_signal as *const () as libc::sighandler_t;
            libc::sigemptyset(&mut action.sa_mask);
            action.sa_flags = 0;
            for sig in [libc::SIGTERM, libc::SIGINT] {
                if libc::sigaction(sig, &action, std::ptr::null_mut()) != 0 {
                    SIGNAL_PIPE_WRITE.store(-1, Ordering::Release);
                    SIGNAL_CHLD_WRITE.store(-1, Ordering::Release);
                    return Err(io::Error::last_os_error());
                }
            }
            let mut chld_action: libc::sigaction = std::mem::zeroed();
            chld_action.sa_sigaction = handle_sigchld as *const () as libc::sighandler_t;
            libc::sigemptyset(&mut chld_action.sa_mask);
            // Use SA_RESTART so SIGCHLD does not EINTR blocking I/O while still waking poll(2) via chld_fd.
            chld_action.sa_flags = libc::SA_NOCLDSTOP | libc::SA_RESTART;
            if libc::sigaction(libc::SIGCHLD, &chld_action, std::ptr::null_mut()) != 0 {
                SIGNAL_PIPE_WRITE.store(-1, Ordering::Release);
                SIGNAL_CHLD_WRITE.store(-1, Ordering::Release);
                return Err(io::Error::last_os_error());
            }
        }

        Ok(Self {
            read,
            _write: write,
            chld_read,
            _chld_write: chld_write,
        })
    }

    pub fn fd(&self) -> RawFd {
        self.read.as_raw_fd()
    }

    /// Readable descriptor that wakes `poll(2)` whenever a child or orphan exits.
    pub fn chld_fd(&self) -> RawFd {
        self.chld_read.as_raw_fd()
    }

    /// Reads a pending signal number, if any arrived.
    pub fn take_signal(&self) -> Option<libc::c_int> {
        let mut buf = [0u8; 16];
        // SAFETY: reading from an owned non-blocking pipe descriptor.
        let n = unsafe { libc::read(self.read.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
        if n > 0 { Some(libc::c_int::from(buf[0])) } else { None }
    }

    /// Drains pending `SIGCHLD` notifications. Returns `true` if any arrived.
    pub fn drain_chld(&self) -> bool {
        let mut got = false;
        let mut buf = [0u8; 64];
        loop {
            match rustix::io::read(&self.chld_read, &mut buf) {
                Ok(n) if n > 0 => got = true,
                Ok(_) => break,
                Err(rustix::io::Errno::INTR) => {}
                Err(_) => break,
            }
        }
        got
    }
}

impl Drop for SignalPipe {
    fn drop(&mut self) {
        SIGNAL_PIPE_WRITE.store(-1, Ordering::Release);
        SIGNAL_CHLD_WRITE.store(-1, Ordering::Release);
    }
}

/// Human-readable name for a stop signal.
pub fn signal_name(sig: libc::c_int) -> &'static str {
    match sig {
        libc::SIGTERM => "SIGTERM",
        libc::SIGINT => "SIGINT",
        _ => "SIGNAL",
    }
}
