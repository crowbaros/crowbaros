//! The system calls std does not offer the helpers: a command run as an
//! account, signals to init and to a process group, a descriptor kept across
//! exec, one that stands for a process, a wait on several of them, and the
//! names of a file's extended attributes. Accounts and the
//! sockets they own are `crowbar_person::account`'s.

use crowbar_person::account::{groups_of, take_account};
use std::io;
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::process::Command;

/// The user ID of the process at the other end of a Unix socket, as the
/// kernel recorded it when the connection was made.
pub(crate) use crowbar_ipc::peer_uid;
pub(crate) use crowbar_person::account::{Account, account_by_name, account_by_uid, listen_as, require, uid};

/// Has the command run as this account, with its groups, while this process
/// stays as it is.
pub(crate) fn run_as(command: &mut Command, account: &Account) -> io::Result<()> {
    let groups = groups_of(account)?;
    let (uid, gid) = (account.uid, account.gid);
    // SAFETY: take_account makes only system calls, as pre_exec requires.
    unsafe {
        command.pre_exec(move || take_account(uid, gid, &groups));
    }
    Ok(())
}

/// Has the command run as this account, with its groups, and with every file
/// and folder it makes its account's alone (umask `077`), while this process
/// stays as it is.
pub(crate) fn run_as_alone(command: &mut Command, account: &Account) -> io::Result<()> {
    let groups = groups_of(account)?;
    let (uid, gid) = (account.uid, account.gid);
    // SAFETY: umask and take_account make only system calls, as pre_exec requires.
    unsafe {
        command.pre_exec(move || {
            libc::umask(0o077);
            take_account(uid, gid, &groups)
        });
    }
    Ok(())
}

/// Sends init SIGINT, as the kernel does for Ctrl+Alt+Del on a console.
pub(crate) fn ctrl_alt_del_to_init() {
    // SAFETY: a plain system call.
    unsafe { libc::kill(1, libc::SIGINT) };
}

/// Kills every process in the process group `leader` leads.
pub(crate) fn kill_process_group(leader: u32) {
    let Ok(pgid) = i32::try_from(leader) else {
        return;
    };
    if pgid <= 1 {
        return;
    }
    // SAFETY: a plain system call, to the group a child of ours leads.
    unsafe { libc::kill(-pgid, libc::SIGKILL) };
}

/// Lets a descriptor pass to the program this process becomes.
pub(crate) fn keep_across_exec(fd: &impl AsRawFd) -> io::Result<()> {
    // SAFETY: F_SETFD on a descriptor we hold.
    if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, 0) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(crate) fn process(pid: u32) -> io::Result<OwnedFd> {
    // SAFETY: a plain system call, which gives a new descriptor or an error.
    let raw = unsafe { libc::syscall(libc::SYS_pidfd_open, libc::pid_t::try_from(pid).unwrap_or(-1), 0) };
    let raw = i32::try_from(raw)
        .ok()
        .filter(|raw| *raw >= 0)
        .ok_or_else(io::Error::last_os_error)?;
    // SAFETY: the descriptor was just made for us, and nothing else holds it.
    Ok(unsafe { OwnedFd::from_raw_fd(raw) })
}

pub(crate) fn first_ready(watched: &[BorrowedFd<'_>], wait: libc::c_int) -> io::Result<Option<usize>> {
    let mut polled: Vec<libc::pollfd> = watched
        .iter()
        .map(|fd| libc::pollfd {
            fd: fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        })
        .collect();
    loop {
        // SAFETY: `polled` is a valid array of its own length, of descriptors
        // borrowed for the call.
        let ready = unsafe { libc::poll(polled.as_mut_ptr(), polled.len() as libc::nfds_t, wait) };
        if ready >= 0 {
            return Ok(polled.iter().position(|fd| fd.revents != 0));
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// The names of the extended attributes an open file or folder has, each
/// ended by a NUL. An access list is one of them.
pub(crate) fn attributes(file: &std::fs::File) -> io::Result<Vec<u8>> {
    let mut names = vec![0_u8; 64 << 10];
    // SAFETY: the kernel writes at most `names.len()` bytes into `names`,
    // through a descriptor we hold.
    let size = unsafe { libc::flistxattr(file.as_raw_fd(), names.as_mut_ptr().cast(), names.len()) };
    match usize::try_from(size) {
        Ok(size) => {
            names.truncate(size);
            Ok(names)
        }
        Err(_) => match io::Error::last_os_error() {
            error if error.raw_os_error() == Some(libc::EOPNOTSUPP) => Ok(Vec::new()),
            error => Err(error),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;

    #[test]
    fn a_peer_is_known_by_its_user_id() {
        let (ours, _theirs) = UnixStream::pair().unwrap();
        assert_eq!(peer_uid(&ours).unwrap(), uid());
    }
}
