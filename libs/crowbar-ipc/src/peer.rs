// SPDX-License-Identifier: MIT
//! Safe `SO_PEERCRED` peer-UID lookup for Unix domain sockets.

use std::io;
use std::os::fd::AsRawFd;

/// Returns the user ID of the peer connected to a Unix domain socket, as
/// recorded by the kernel when `connect(2)` was called (`SO_PEERCRED`).
pub fn peer_uid(socket: &impl AsRawFd) -> io::Result<u32> {
    let mut cred = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut len = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: `cred` and `len` describe a valid writable `libc::ucred` buffer
    // matching what `SO_PEERCRED` populates on Linux.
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
    Ok(cred.uid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;

    #[test]
    fn peer_uid_matches_current_user() {
        let (ours, _theirs) = UnixStream::pair().unwrap();
        // SAFETY: `getuid` cannot fail.
        let expected = unsafe { libc::getuid() };
        assert_eq!(peer_uid(&ours).unwrap(), expected);
    }
}
