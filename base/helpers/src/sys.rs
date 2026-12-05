//! The system calls std does not offer: a socket peer's user ID, accounts,
//! and dropping root.

use std::ffi::{CStr, CString, c_char};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixListener;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// An account, as /etc/passwd lists it.
#[derive(Clone, Debug)]
pub struct Account {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    pub dir: PathBuf,
    pub shell: String,
}

/// This process's real user ID.
pub fn uid() -> u32 {
    // SAFETY: getuid cannot fail.
    unsafe { libc::getuid() }
}

/// The user ID of the process at the other end of a Unix socket, as the
/// kernel recorded it when the connection was made.
pub use crowbar_ipc::peer_uid;

/// The process ID at the other end of a Unix socket, as the kernel recorded
/// it: for a connection to a listening socket, the process that began to
/// listen.
pub fn peer_pid(socket: &impl AsRawFd) -> io::Result<u32> {
    // SAFETY: an all-zero ucred is valid; getsockopt fills it in.
    let mut credentials: libc::ucred = unsafe { std::mem::zeroed() };
    let mut size = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: the buffer and its size describe `credentials`.
    let result = unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut credentials as *mut libc::ucred).cast(),
            &mut size,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(credentials.pid as u32)
}

/// Looks an account up with `getpwnam_r` or `getpwuid_r`, given as `call`.
fn lookup(
    call: impl Fn(*mut libc::passwd, *mut c_char, usize, *mut *mut libc::passwd) -> libc::c_int,
) -> io::Result<Option<Account>> {
    let mut size = 1024;
    loop {
        let mut buffer = vec![0 as c_char; size];
        // SAFETY: an all-zero passwd is valid; the call fills it in.
        let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
        let mut found = std::ptr::null_mut();
        match call(&mut entry, buffer.as_mut_ptr(), size, &mut found) {
            libc::ERANGE if size < 1 << 20 => size *= 2,
            0 if found.is_null() => return Ok(None),
            0 => {
                // SAFETY: on success each field is a NUL-ended string in `buffer`.
                let text = |p: *const c_char| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
                return Ok(Some(Account {
                    name: text(entry.pw_name),
                    uid: entry.pw_uid,
                    gid: entry.pw_gid,
                    dir: PathBuf::from(text(entry.pw_dir)),
                    shell: text(entry.pw_shell),
                }));
            }
            // Not finding the name is not an error, whatever errno says.
            libc::ENOENT | libc::ESRCH | libc::EBADF | libc::EPERM => return Ok(None),
            errno => return Err(io::Error::from_raw_os_error(errno)),
        }
    }
}

pub fn account_by_name(name: &str) -> io::Result<Option<Account>> {
    let Ok(name) = CString::new(name) else { return Ok(None) };
    // SAFETY: the name ends in NUL, and the buffers are as large as we say.
    lookup(|entry, buffer, size, found| unsafe { libc::getpwnam_r(name.as_ptr(), entry, buffer, size, found) })
}

pub fn account_by_uid(uid: u32) -> io::Result<Option<Account>> {
    // SAFETY: the buffers are as large as we say.
    lookup(|entry, buffer, size, found| unsafe { libc::getpwuid_r(uid, entry, buffer, size, found) })
}

/// The account, or an error that names it.
pub fn require(account: io::Result<Option<Account>>, what: &str) -> Result<Account, String> {
    account
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("no account {what}"))
}

/// A listening socket at `path`, in place of anything there before, owned by
/// `owner` and `gid`, which only they may use.
pub fn listen_as(path: &Path, owner: u32, gid: u32) -> io::Result<UnixListener> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let listener = UnixListener::bind(path)?;
    std::os::unix::fs::chown(path, Some(owner), Some(gid))?;
    std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o660))?;
    Ok(listener)
}

/// The groups this account is in, its own first.
fn groups_of(account: &Account) -> io::Result<Vec<libc::gid_t>> {
    let name = CString::new(account.name.as_str())?;
    let mut groups = vec![0 as libc::gid_t; 64];
    loop {
        let mut count = groups.len() as libc::c_int;
        // SAFETY: `groups` holds `count` entries.
        if unsafe { libc::getgrouplist(name.as_ptr(), account.gid, groups.as_mut_ptr(), &mut count) } >= 0 {
            groups.truncate(count as usize);
            return Ok(groups);
        }
        groups.resize((count as usize).max(groups.len() * 2), 0);
    }
}

/// Takes this account's groups, group ID, and user ID, in that order, as
/// root may. Async-signal-safe, so a child may call it before it runs.
fn take_account(uid: libc::uid_t, gid: libc::gid_t, groups: &[libc::gid_t]) -> io::Result<()> {
    let check = |rc: libc::c_int| {
        if rc == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    };
    // SAFETY: plain system calls on values we own.
    unsafe {
        check(libc::setgroups(groups.len(), groups.as_ptr()))?;
        check(libc::setresgid(gid, gid, gid))?;
        check(libc::setresuid(uid, uid, uid))
    }
}

/// Has the command run as this account, with its groups, while this process
/// stays as it is.
pub fn run_as(command: &mut Command, account: &Account) -> io::Result<()> {
    let groups = groups_of(account)?;
    let (uid, gid) = (account.uid, account.gid);
    // SAFETY: take_account makes only system calls, as pre_exec requires.
    unsafe {
        command.pre_exec(move || take_account(uid, gid, &groups));
    }
    Ok(())
}

/// Drops root for this account and its groups, for good.
pub fn become_account(account: &Account) -> io::Result<()> {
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

/// Opens `name` in the directory `at` (or the working directory, for
/// `AT_FDCWD`), following no symbolic link.
pub fn open_at(at: RawFd, name: &str, flags: libc::c_int) -> io::Result<OwnedFd> {
    let name = CString::new(name)?;
    // SAFETY: a NUL-ended name, and a descriptor we hold or AT_FDCWD.
    let fd = unsafe { libc::openat(at, name.as_ptr(), flags | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openat just gave us this descriptor.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Has the command start in a session of its own, as a login's would.
pub fn new_session(command: &mut Command) {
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
pub fn end_with_parent(command: &mut Command) {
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

/// Sends init SIGINT, as the kernel does for Ctrl+Alt+Del on a console.
pub fn ctrl_alt_del_to_init() {
    // SAFETY: a plain system call.
    unsafe { libc::kill(1, libc::SIGINT) };
}

/// Kills every process in the process group `leader` leads.
pub fn kill_process_group(leader: u32) {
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
pub fn keep_across_exec(fd: &impl AsRawFd) -> io::Result<()> {
    // SAFETY: F_SETFD on a descriptor we hold.
    if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, 0) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;

    /// A fresh, empty directory under the system's temporary one, removed
    /// when dropped.
    pub struct TempDir(pub std::path::PathBuf);

    impl TempDir {
        pub fn new() -> TempDir {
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

    /// Makes a named pipe at `path`.
    pub fn mkfifo(path: &Path) {
        let path = CString::new(path.to_str().unwrap()).unwrap();
        // SAFETY: a NUL-ended path.
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    }

    #[test]
    fn a_peer_is_known_by_its_user_id() {
        let (ours, _theirs) = UnixStream::pair().unwrap();
        assert_eq!(peer_uid(&ours).unwrap(), uid());
    }

    #[test]
    fn an_account_is_found_by_name_and_by_user_id() {
        let me = account_by_uid(uid()).unwrap().expect("this test's own account");
        assert_eq!(me.uid, uid());
        let by_name = account_by_name(&me.name).unwrap().unwrap();
        assert_eq!((by_name.uid, by_name.gid, by_name.dir), (me.uid, me.gid, me.dir));
        assert!(account_by_name("no-such-crowbar-account").unwrap().is_none());
    }

    #[test]
    fn a_socket_is_bound_for_its_group_alone() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let dir = TempDir::new();
        let path = dir.0.join("socket");
        std::fs::write(&path, "stale").unwrap();
        let gid = account_by_uid(uid()).unwrap().unwrap().gid;
        // Only root may give the socket to root; a test that is not root
        // keeps it, as chown(2) allows an owner to keep its own.
        let owner = if uid() == 0 { 0 } else { uid() };
        let _listener = listen_as(&path, owner, gid).unwrap();
        let meta = std::fs::metadata(&path).unwrap();
        assert_eq!(
            (meta.uid(), meta.gid(), meta.permissions().mode() & 0o7777),
            (owner, gid, 0o660)
        );
        UnixStream::connect(&path).unwrap();
    }
}
