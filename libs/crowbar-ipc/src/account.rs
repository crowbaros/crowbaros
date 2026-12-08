// SPDX-License-Identifier: MIT
//! Accounts, as `/etc/passwd` lists them, and what a service that starts as
//! root does with one: binds a listening socket that an owner and one group
//! alone may use, and takes an account's groups and IDs.

use std::ffi::{CStr, CString, c_char};
use std::io;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};

/// Base's build gives the person's account this user ID whatever its name
/// (void_base.PERSON_UID): the unlock helper, the launcher, and the root helper
/// find it by it.
pub const PERSON_UID: u32 = 1003;

/// An account, as /etc/passwd lists it.
#[derive(Clone, Debug)]
pub struct Account {
    /// The account's login name.
    pub name: String,
    /// The account's user ID.
    pub uid: u32,
    /// The ID of the account's own group.
    pub gid: u32,
    /// The account's home directory.
    pub dir: PathBuf,
    /// The account's login shell, which may be empty.
    pub shell: String,
}

/// This process's real user ID.
pub fn uid() -> u32 {
    // SAFETY: getuid cannot fail.
    unsafe { libc::getuid() }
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

/// The account with this login name, if there is one.
pub fn account_by_name(name: &str) -> io::Result<Option<Account>> {
    let Ok(name) = CString::new(name) else { return Ok(None) };
    // SAFETY: the name ends in NUL, and the buffers are as large as we say.
    lookup(|entry, buffer, size, found| unsafe { libc::getpwnam_r(name.as_ptr(), entry, buffer, size, found) })
}

/// The account with this user ID, if there is one.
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
pub fn groups_of(account: &Account) -> io::Result<Vec<libc::gid_t>> {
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
pub fn take_account(uid: libc::uid_t, gid: libc::gid_t, groups: &[libc::gid_t]) -> io::Result<()> {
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
            let path = std::env::temp_dir().join(format!("crowbar-ipc-{}-{n}", std::process::id()));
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
        assert_eq!(crate::peer_uid(&ours).unwrap(), uid());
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
        // Only root may chown to root; non-root tests keep their own UID as chown(2) allows.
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
