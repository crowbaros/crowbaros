//! The system calls std does not offer the launcher: dropping root for the
//! person's account, a session of a command's own, and a command that ends
//! with its parent. Accounts and the sockets they own are
//! `crowbar_person::account`'s.

use crowbar_person::account::{groups_of, take_account};
use std::io;
use std::os::unix::process::CommandExt;
use std::process::Command;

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

#[cfg(test)]
pub(crate) mod tests {
    use std::ffi::CString;
    use std::path::Path;

    /// A fresh, empty directory under the system's temporary one, removed
    /// when dropped.
    pub(crate) struct TempDir(pub(crate) std::path::PathBuf);

    impl TempDir {
        pub(crate) fn new() -> TempDir {
            static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("crowbar-launcher-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir(&path).unwrap();
            TempDir(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Makes a named pipe at `path`.
    pub(crate) fn mkfifo(path: &Path) {
        let path = CString::new(path.to_str().unwrap()).unwrap();
        // SAFETY: a NUL-ended path.
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    }
}
