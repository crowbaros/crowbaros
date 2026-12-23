//! The system calls std does not offer the launcher: dropping root for the
//! person's account, a session of a command's own, a command in a control group
//! root keeps, and a command that ends with its parent. Accounts and the
//! sockets they own are `crowbar_person::account`'s.

use crowbar_person::account::{groups_of, take_account};
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::sync::Arc;

/// The user ID of the process at the other end of a Unix socket, as the
/// kernel recorded it when the connection was made.
pub(crate) use crowbar_ipc::peer_uid;
pub(crate) use crowbar_person::account::{Account, account_by_name, account_by_uid, listen_as, require, uid};

/// Drops root for this account and its groups, for good.
pub(crate) fn become_account(account: &Account) -> io::Result<()> {
    take_account(account.uid, account.gid, &groups_of(account)?)?;
    let check = |rc: libc::c_int| {
        if rc == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    };
    let (mut r, mut e, mut s) = (0, 0, 0);
    // SAFETY: three out-parameters of ours.
    check(unsafe { libc::getresuid(&mut r, &mut e, &mut s) })?;
    // SAFETY: with a size of 0, getgroups only counts.
    let count = unsafe { libc::getgroups(0, std::ptr::null_mut()) };
    let mut now = vec![0 as libc::gid_t; count.max(0) as usize];
    // SAFETY: `now` holds `count` entries.
    let count = unsafe { libc::getgroups(count, now.as_mut_ptr()) };
    now.truncate(count.max(0) as usize);
    if [r, e, s] != [account.uid; 3] || now.contains(&0) || count < 0 {
        return Err(io::Error::other("could not become the person"));
    }
    Ok(())
}

/// Has the command start in a session of its own, as a login's would.
pub(crate) fn new_session(command: &mut Command) {
    // SAFETY: setsid is async-signal-safe, as pre_exec requires.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        });
    }
}

/// Has the command's process move itself, before it runs, into the control group
/// whose `cgroup.procs` is `procs`. One that cannot says so on its standard
/// error and runs where it is.
pub(crate) fn enter_group(command: &mut Command, procs: Arc<File>) {
    // SAFETY: the hook only calls write, which is async-signal-safe, as pre_exec requires.
    unsafe {
        command.pre_exec(move || {
            if rustix::io::write(&procs, b"0\n").is_err() {
                let _ = rustix::io::write(
                    io::stderr(),
                    b"crowbar-launcher: A bus could not enter its control group\n",
                );
            }
            Ok(())
        });
    }
}

/// Has the command's process sent SIGTERM when the thread that starts it
/// ends, as it does when the process ends. If this process has ended before
/// the command runs, the command does not run.
pub(crate) fn end_with_parent(command: &mut Command) {
    // SAFETY: a plain system call, before the fork.
    let parent = unsafe { libc::getpid() };
    // SAFETY: prctl and getppid are async-signal-safe, as pre_exec requires.
    unsafe {
        command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) < 0 {
                Err(io::Error::last_os_error())
            } else if libc::getppid() != parent {
                // Not io::Error::other, which allocates.
                Err(io::Error::from_raw_os_error(libc::ESRCH))
            } else {
                Ok(())
            }
        });
    }
}

pub(crate) fn idle_display(command: &mut Command, display: OwnedFd) -> io::Result<()> {
    let inherited = rustix::io::fcntl_dupfd_cloexec(display, 3)?;
    command
        .env("WAYLAND_SOCKET", inherited.as_raw_fd().to_string())
        .env("WAYLAND_DISPLAY", "/dev/null");
    unsafe {
        command.pre_exec(move || {
            rustix::io::fcntl_setfd(&inherited, rustix::io::FdFlags::empty()).map_err(io::Error::from)
        });
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use std::ffi::CString;
    use std::path::Path;

    /// Makes a named pipe at `path`.
    pub(crate) fn mkfifo(path: &Path) {
        let path = CString::new(path.to_str().unwrap()).unwrap();
        // SAFETY: a NUL-ended path.
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    }
}
