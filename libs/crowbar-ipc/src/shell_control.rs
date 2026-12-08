// SPDX-License-Identifier: MIT
//! How the shell is handed its control channel to Fulcrum (ADR 0032).
//!
//! Base's `crowbar-shell-connect` connects to the compositor's control
//! socket as the shell's account and then becomes the shell, which inherits
//! the connection. The messages on the channel are Fulcrum's to define
//! (`compositor/README.md`, "The control channel").

/// Environment variable holding the number of the file descriptor that is
/// the shell's control channel. `crowbar-shell-connect` sets it, the shell
/// adopts the descriptor it names, and the shell removes it from the
/// environment of every program it starts.
pub const FD_ENV: &str = "CROWBAR_SHELL_CONTROL_FD";

use std::io;
use std::num::ParseIntError;
use std::os::fd::{FromRawFd, RawFd};
use std::os::unix::net::UnixStream;

/// Why the value of [`FD_ENV`] did not give the control channel.
#[derive(Debug)]
pub enum AdoptError {
    /// The value is not a number.
    NotANumber(ParseIntError),
    /// The value is a negative number, which names no descriptor.
    Negative,
    /// The descriptor could not be marked close-on-exec; it is left open and
    /// is not adopted.
    NotOpen(io::Error),
}

/// Adopts the control channel `crowbar-shell-connect` left open, from the
/// value of [`FD_ENV`], and marks it close-on-exec so the programs the shell
/// starts do not inherit it. The stream owns the descriptor from then on, so
/// the shell calls this once.
pub fn adopt(descriptor: &str) -> Result<UnixStream, AdoptError> {
    let fd: RawFd = descriptor.parse().map_err(AdoptError::NotANumber)?;
    if fd < 0 {
        return Err(AdoptError::Negative);
    }
    // SAFETY: `fcntl` with `F_SETFD` takes a descriptor number and a flag, and reads no memory of ours.
    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
        return Err(AdoptError::NotOpen(io::Error::last_os_error()));
    }
    // SAFETY: the descriptor is open, as the call above showed, and `crowbar-shell-connect` left it to this
    // process alone under this number; nothing else here owns it.
    Ok(unsafe { UnixStream::from_raw_fd(fd) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;

    #[test]
    fn the_descriptor_the_value_names_is_adopted_and_closed_on_exec() {
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        // SAFETY: `dup` takes a descriptor number and returns a new one or -1.
        let handed = unsafe { libc::dup(ours.as_raw_fd()) };
        assert!(handed >= 0);
        drop(ours);

        let mut adopted = adopt(&handed.to_string()).unwrap();
        assert_eq!(adopted.as_raw_fd(), handed);
        // SAFETY: `fcntl` with `F_GETFD` takes a descriptor number and reads no memory of ours.
        let flags = unsafe { libc::fcntl(handed, libc::F_GETFD) };
        assert_eq!(flags & libc::FD_CLOEXEC, libc::FD_CLOEXEC);
        theirs.write_all(b"hi").unwrap();
        let mut read = [0; 2];
        adopted.read_exact(&mut read).unwrap();
        assert_eq!(&read, b"hi");
    }

    #[test]
    fn a_value_that_names_no_open_descriptor_adopts_nothing() {
        assert!(matches!(adopt("control"), Err(AdoptError::NotANumber(_))));
        assert!(matches!(adopt(""), Err(AdoptError::NotANumber(_))));
        assert!(matches!(adopt("-1"), Err(AdoptError::Negative)));

        assert!(matches!(adopt(&RawFd::MAX.to_string()), Err(AdoptError::NotOpen(_))));
    }
}
