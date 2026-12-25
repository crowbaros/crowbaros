// SPDX-License-Identifier: MIT
//! Whether a peer came from a login: a text console or SSH.
//!
//! A login through PAM's `pam_loginuid`, as Base's `login` and `sshd` both do,
//! sets the kernel's login user ID (`/proc/<pid>/loginuid`) on the session's
//! first process. Every process started from it inherits that, through a
//! terminal multiplexer, `setsid`, or `nohup`, and only a process with
//! `CAP_AUDIT_CONTROL` changes it once set. Base's desktop never logs in: its
//! services start from runit, and apps from the launcher, so a process on the
//! desktop has none. The root helper takes a person's act from a caller with
//! one as an act off the desktop.
//!
//! A process with none may set its own, which only marks it as off the
//! desktop: that costs it the person's password, and gains it nothing.

use crate::cgroup::read_peer_proc_file;
use std::io;
use std::os::fd::AsRawFd;

/// What `/proc/<pid>/loginuid` holds for a process that no login started:
/// `(uid_t)-1`.
pub const NO_LOGIN_UID: u32 = u32::MAX;

/// The login user ID `/proc/<pid>/loginuid` holds, or None for a process no
/// login started, or text that is not one.
pub fn login_uid_from(content: &[u8]) -> Option<u32> {
    let text = std::str::from_utf8(content).ok()?.trim();
    text.parse::<u32>().ok().filter(|uid| *uid != NO_LOGIN_UID)
}

/// The login user ID of the peer of `socket`, read as the root helper reads
/// its control group: from `/proc/<pid>/loginuid`, checked against the peer's
/// pidfd where the kernel has one. None when no login started it, and also
/// when the kernel keeps no login user IDs (built without audit), so the
/// file is not there.
pub fn peer_login_uid(socket: &impl AsRawFd, pid: u32) -> io::Result<Option<u32>> {
    match read_peer_proc_file(socket, pid, "loginuid") {
        Ok(content) => Ok(login_uid_from(&content)),
        // A kernel built without audit has no such file for any process.
        Err(e) if e.kind() == io::ErrorKind::NotFound && !std::path::Path::new("/proc/self/loginuid").exists() => {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

/// The login user ID of this process, or None when no login started it, as
/// on the desktop.
pub fn own_login_uid() -> Option<u32> {
    login_uid_from(&std::fs::read("/proc/self/loginuid").ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;

    #[test]
    fn a_login_uid_is_read_and_none_is_told_apart() {
        assert_eq!(login_uid_from(b"1003\n"), Some(1003));
        assert_eq!(login_uid_from(b"0"), Some(0));
        assert_eq!(login_uid_from(b"4294967295"), None);
        assert_eq!(login_uid_from(b"4294967295\n"), None);
        assert_eq!(login_uid_from(b""), None);
        assert_eq!(login_uid_from(b"-1"), None);
        assert_eq!(login_uid_from(b"1003x"), None);
    }

    #[test]
    fn a_peers_login_uid_is_the_connecting_processs_own() {
        let (ours, _theirs) = UnixStream::pair().unwrap();
        let pid = std::process::id();
        let own = std::fs::read(format!("/proc/{pid}/loginuid"))
            .ok()
            .and_then(|content| login_uid_from(&content));
        assert_eq!(peer_login_uid(&ours, pid).unwrap(), own);
        assert_eq!(own_login_uid(), own);
    }
}
