//! The system calls std does not offer the helpers: a command run as an
//! account, signals to init and to a process group, and a descriptor kept
//! across exec. Accounts and the sockets they own are `crowbar_person::account`'s.

use crowbar_person::account::{groups_of, take_account};
use std::io;
use std::os::fd::AsRawFd;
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

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;

    /// A fresh, empty directory under the system's temporary one, removed
    /// when dropped.
    pub(crate) struct TempDir(pub(crate) std::path::PathBuf);

    impl TempDir {
        pub(crate) fn new() -> TempDir {
            static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("crowbar-helpers-{}-{n}", std::process::id()));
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

    #[test]
    fn a_peer_is_known_by_its_user_id() {
        let (ours, _theirs) = UnixStream::pair().unwrap();
        assert_eq!(peer_uid(&ours).unwrap(), uid());
    }
}
