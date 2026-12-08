use std::ffi::CString;
use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use rustix::io::Errno;

const TARGET_MASK: u32 = libc::IN_MODIFY
    | libc::IN_CLOSE_WRITE
    | libc::IN_CREATE
    | libc::IN_MOVED_TO
    | libc::IN_DELETE
    | libc::IN_DELETE_SELF
    | libc::IN_MOVE_SELF;

const ANCESTOR_MASK: u32 = libc::IN_CREATE | libc::IN_MOVED_TO | libc::IN_DELETE_SELF | libc::IN_MOVE_SELF;

/// Non-blocking Linux `inotify` watcher for a specific set of filenames inside
/// one target directory, with automatic ancestor promotion.
pub struct DirFileWatcher {
    fd: OwnedFd,
    dir: PathBuf,
    filenames: Vec<String>,
    watched_path: Option<PathBuf>,
    at_target: bool,
    wd: Option<libc::c_int>,
}

impl AsFd for DirFileWatcher {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }
}

impl DirFileWatcher {
    pub fn new(dir: PathBuf, filenames: Vec<String>) -> io::Result<Self> {
        // SAFETY: `inotify_init1` takes only flag bits and returns a new fd or -1.
        let raw = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `raw` is a valid owned file descriptor from `inotify_init1`.
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        let mut watcher = Self {
            fd,
            dir,
            filenames,
            watched_path: None,
            at_target: false,
            wd: None,
        };
        watcher.rearm();
        Ok(watcher)
    }

    pub fn fd(&self) -> RawFd {
        self.fd.as_raw_fd()
    }

    fn matches_name(&self, name: &str) -> bool {
        self.filenames.is_empty() || self.filenames.iter().any(|wanted| wanted == name)
    }

    /// Drains all pending `inotify` events and returns `true` when a watched
    /// file changed or the target directory was newly created.
    pub fn drain_changed(&mut self) -> bool {
        let mut buf = [0u8; 4096];
        let mut changed = false;
        let mut needs_rearm = false;

        loop {
            let n = match rustix::io::read(&self.fd, &mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(Errno::INTR) => continue,
                Err(_) => break,
            };

            let mut offset = 0;
            while offset + size_of::<libc::inotify_event>() <= n {
                // SAFETY: `read_unaligned` reads an `inotify_event` header inside `buf`.
                let event = unsafe { std::ptr::read_unaligned(buf.as_ptr().add(offset).cast::<libc::inotify_event>()) };
                let header_len = size_of::<libc::inotify_event>();
                let name_len = event.len as usize;
                let end = offset.saturating_add(header_len).saturating_add(name_len).min(n);
                let name = if name_len > 0 && offset + header_len <= end {
                    let raw_name = &buf[offset + header_len..end];
                    let nul = raw_name.iter().position(|&b| b == 0).unwrap_or(raw_name.len());
                    std::str::from_utf8(&raw_name[..nul]).ok()
                } else {
                    None
                };

                if event.mask & libc::IN_Q_OVERFLOW != 0 {
                    changed = true;
                    needs_rearm = true;
                    self.watched_path = None;
                } else if self.wd == Some(event.wd) {
                    if event.mask & (libc::IN_DELETE_SELF | libc::IN_MOVE_SELF | libc::IN_IGNORED) != 0 {
                        needs_rearm = true;
                        // Clear watched_path so rearm() re-attaches even if the dir was recreated at the same path.
                        self.watched_path = None;
                        if event.mask & libc::IN_IGNORED != 0 {
                            self.wd = None;
                        }
                        if self.at_target {
                            changed = true;
                        }
                    } else if self.at_target {
                        match name {
                            Some(name) if self.matches_name(name) => changed = true,
                            None => changed = true,
                            _ => {}
                        }
                    } else {
                        needs_rearm = true;
                    }
                }

                offset = offset.saturating_add(header_len).saturating_add(name_len);
            }
        }

        if needs_rearm && self.rearm() {
            changed = true;
        }
        changed
    }

    fn rearm(&mut self) -> bool {
        let mut promoted = false;
        for _ in 0..16 {
            let Some((desired_path, at_target)) = deepest_existing_dir(&self.dir) else {
                break;
            };
            if self.watched_path.as_ref() == Some(&desired_path) && self.at_target == at_target && self.wd.is_some() {
                break;
            }
            let mask = if at_target { TARGET_MASK } else { ANCESTOR_MASK };
            let new_wd = match add_watch(self.fd.as_raw_fd(), &desired_path, mask) {
                Ok(wd) => wd,
                Err(err) => {
                    eprintln!(
                        "crowbar-actions: failed to add inotify watch for {}: {err}",
                        desired_path.display()
                    );
                    break;
                }
            };
            if let Some(old_wd) = self.wd
                && new_wd != old_wd
            {
                // SAFETY: removing an active watch descriptor on our inotify fd.
                unsafe {
                    let _ = libc::inotify_rm_watch(self.fd.as_raw_fd(), old_wd);
                }
            }
            if at_target && !self.at_target {
                promoted = true;
            }
            self.watched_path = Some(desired_path.clone());
            self.at_target = at_target;
            self.wd = Some(new_wd);

            if deepest_existing_dir(&self.dir).as_ref().map(|(p, _)| p) == Some(&desired_path) {
                break;
            }
        }
        promoted
    }
}

fn deepest_existing_dir(target: &Path) -> Option<(PathBuf, bool)> {
    if target.is_dir() {
        return Some((target.to_path_buf(), true));
    }
    let mut cur = target.parent();
    while let Some(dir) = cur {
        if dir.is_dir() {
            return Some((dir.to_path_buf(), false));
        }
        cur = dir.parent();
    }
    None
}

fn add_watch(fd: RawFd, path: &Path, mask: u32) -> io::Result<libc::c_int> {
    let c_path = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains interior NUL byte"))?;
    // SAFETY: `c_path` is a valid NUL-terminated path and `fd` is our inotify fd.
    let wd = unsafe { libc::inotify_add_watch(fd, c_path.as_ptr(), mask) };
    if wd < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(wd)
    }
}
