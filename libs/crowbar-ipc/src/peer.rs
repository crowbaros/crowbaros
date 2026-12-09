// SPDX-License-Identifier: MIT
//! Safe `SO_PEERCRED` and `SO_PEERPIDFD` peer identity lookups for Unix domain sockets.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

/// Kernel-verified identity of the peer connected to a Unix domain socket, as
/// recorded when `connect(2)` was called (`SO_PEERCRED`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeerCred {
    pub pid: u32,
    pub uid: u32,
    pub gid: u32,
}

/// Returns the PID, UID, and GID of the peer connected to a Unix domain socket
/// (`SO_PEERCRED`).
pub fn peer_cred(socket: &impl AsRawFd) -> io::Result<PeerCred> {
    let mut cred = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut len = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: `cred` and `len` describe a valid writable `libc::ucred` buffer for `SO_PEERCRED`.
    let rc = unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut cred).cast(),
            &mut len,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    let pid = u32::try_from(cred.pid)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "SO_PEERCRED returned a negative PID"))?;
    Ok(PeerCred {
        pid,
        uid: cred.uid,
        gid: cred.gid,
    })
}

/// Returns the user ID of the peer connected to a Unix domain socket, as
/// recorded by the kernel when `connect(2)` was called (`SO_PEERCRED`).
pub fn peer_uid(socket: &impl AsRawFd) -> io::Result<u32> {
    peer_cred(socket).map(|cred| cred.uid)
}

/// Returns the effective user ID of the current process (`geteuid(2)`).
pub fn current_euid() -> u32 {
    // SAFETY: `geteuid` has no preconditions and always succeeds.
    unsafe { libc::geteuid() }
}

/// Linux `SO_PEERPIDFD` socket option (added in Linux 6.5, `asm-generic/socket.h` value 77).
#[cfg(all(
    target_os = "linux",
    any(
        target_arch = "x86_64",
        target_arch = "aarch64",
        target_arch = "riscv64",
        target_arch = "x86",
        target_arch = "arm"
    )
))]
const SO_PEERPIDFD: Option<libc::c_int> = Some(77);

#[cfg(all(
    target_os = "linux",
    not(any(
        target_arch = "x86_64",
        target_arch = "aarch64",
        target_arch = "riscv64",
        target_arch = "x86",
        target_arch = "arm"
    ))
))]
const SO_PEERPIDFD: Option<libc::c_int> = None;

/// Opens a pidfd referring to the peer connected to a Unix domain socket
/// (`SO_PEERPIDFD`, Linux 6.5+).
///
/// Returns `Ok(None)` on kernels or architectures where `SO_PEERPIDFD` is not
/// available (`ENOPROTOOPT` / `EOPNOTSUPP`), allowing callers to fall back to
/// `SO_PEERCRED` PID lookup.
#[cfg(target_os = "linux")]
pub fn peer_pidfd(socket: &impl AsRawFd) -> io::Result<Option<OwnedFd>> {
    let Some(optname) = SO_PEERPIDFD else {
        return Ok(None);
    };
    let mut raw_fd: libc::c_int = -1;
    let mut len = size_of::<libc::c_int>() as libc::socklen_t;
    // SAFETY: `raw_fd` and `len` describe a valid writable `c_int` buffer for `SO_PEERPIDFD`.
    let rc = unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            optname,
            (&raw mut raw_fd).cast(),
            &mut len,
        )
    };
    if rc != 0 {
        let err = io::Error::last_os_error();
        if matches!(err.raw_os_error(), Some(libc::ENOPROTOOPT | libc::EOPNOTSUPP)) {
            return Ok(None);
        }
        return Err(err);
    }
    if len as usize != size_of::<libc::c_int>() || raw_fd < 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "SO_PEERPIDFD returned an invalid file descriptor",
        ));
    }
    // SAFETY: `raw_fd` was freshly created by `SO_PEERPIDFD` and belongs to us.
    let fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };
    // Defensively ensure FD_CLOEXEC is set even though the kernel sets O_CLOEXEC.
    // SAFETY: `fd` is a valid owned file descriptor.
    let _ = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
    Ok(Some(fd))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;

    #[test]
    fn peer_cred_and_uid_match_current_process() {
        let (ours, _theirs) = UnixStream::pair().unwrap();
        // SAFETY: `getuid`, `getgid`, and `getpid` cannot fail.
        let (uid, gid, pid) = unsafe { (libc::getuid(), libc::getgid(), libc::getpid() as u32) };
        let cred = peer_cred(&ours).unwrap();
        assert_eq!(cred, PeerCred { pid, uid, gid });
        assert_eq!(peer_uid(&ours).unwrap(), uid);
    }

    #[test]
    fn current_euid_matches_libc_geteuid() {
        // SAFETY: `geteuid` has no preconditions and always succeeds.
        assert_eq!(current_euid(), unsafe { libc::geteuid() });
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn peer_pidfd_succeeds_or_reports_unsupported_cleanly() {
        let (ours, _theirs) = UnixStream::pair().unwrap();
        let pidfd = peer_pidfd(&ours).expect("SO_PEERPIDFD should succeed or return Ok(None)");
        if let Some(fd) = pidfd {
            let info = std::fs::read_to_string(format!("/proc/self/fdinfo/{}", fd.as_raw_fd())).unwrap();
            let expected = format!("Pid:\t{}", std::process::id());
            assert!(info.lines().any(|line| line == expected), "unexpected fdinfo:\n{info}");
        }
    }
}
