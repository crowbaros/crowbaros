// SPDX-License-Identifier: MIT
//! A non-blocking Linux `inotify` instance, and the parts this crate's watcher
//! of directories that may not exist yet is made of: the deepest ancestor
//! that does exist, the events to ask of it, and what one event means for a
//! watch.
//!
//! The instance holds watches by path and reads its events as [`Event`]s. A
//! caller that knows its directories are there places its own watches on it.
//! The parts for following a directory that may not exist yet are the
//! crate's own, so its `DirWatcher` is the only watcher made of them.

use std::{
    ffi::{CString, OsStr, OsString},
    io,
    os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

/// The events to ask of an ancestor that stands in for a directory which does
/// not exist yet: an entry appeared in it, or it was deleted or moved itself.
pub(crate) const ANCESTOR_MASK: u32 = libc::IN_CREATE | libc::IN_MOVED_TO | libc::IN_DELETE_SELF | libc::IN_MOVE_SELF;

/// One event as the kernel gave it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// The watch descriptor [`Inotify::add_watch`] returned for the directory.
    pub wd: i32,
    /// The `libc::IN_*` bits the kernel set.
    pub mask: u32,
    /// The entry in the watched directory, when the event is about one.
    pub name: Option<OsString>,
}

/// What one event asks of a watcher that follows a directory through its
/// ancestors.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Reaction {
    /// The directory, or an entry the watcher wants in it, changed.
    pub(crate) changed: bool,
    /// The watch must be placed again, on the deepest directory that exists now.
    pub(crate) rearm: bool,
}

impl Event {
    /// Whether the watched directory was deleted or moved, or the kernel
    /// dropped its watch.
    pub fn watch_lost(&self) -> bool {
        self.mask & (libc::IN_DELETE_SELF | libc::IN_MOVE_SELF | libc::IN_IGNORED) != 0
    }

    /// What this event asks of a watcher whose watch is on its own directory
    /// (`at_target`) or on an ancestor standing in for it.
    ///
    /// On an ancestor, every event asks for the watch to be placed again. On
    /// the directory itself, an event is a change when it names one of
    /// `filenames`, when `filenames` is empty, or when it carries no name that
    /// is valid UTF-8. A lost watch is a change only on the directory itself.
    pub(crate) fn reaction(&self, at_target: bool, filenames: &[String]) -> Reaction {
        if self.watch_lost() {
            return Reaction {
                changed: at_target,
                rearm: true,
            };
        }
        if !at_target {
            return Reaction {
                changed: false,
                rearm: true,
            };
        }
        let changed = match self.name.as_deref().and_then(OsStr::to_str) {
            Some(name) => filenames.is_empty() || filenames.iter().any(|wanted| wanted == name),
            None => true,
        };
        Reaction { changed, rearm: false }
    }
}

/// What one [`Inotify::read`] returned.
#[derive(Debug, Default)]
pub struct Batch {
    /// The events read, oldest first.
    pub events: Vec<Event>,
    /// The kernel's queue overflowed: events were lost.
    pub overflowed: bool,
    /// More waits to be read: the read stopped at its bound.
    pub more: bool,
}

/// A non-blocking, close-on-exec `inotify` instance.
#[derive(Debug)]
pub struct Inotify {
    fd: OwnedFd,
}

impl AsFd for Inotify {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }
}

#[expect(
    unsafe_code,
    clippy::disallowed_methods,
    reason = "Linux inotify has no std wrapper: the instance, its watches, and its events go through libc, here alone"
)]
impl Inotify {
    /// Creates an instance with no watches.
    pub fn new() -> io::Result<Self> {
        // SAFETY: `inotify_init1` takes only flag bits and returns a new fd or -1.
        let raw = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `raw` is a valid file descriptor `inotify_init1` just gave us.
        Ok(Self {
            fd: unsafe { OwnedFd::from_raw_fd(raw) },
        })
    }

    /// The descriptor to wait on in `poll(2)`: readable when events wait.
    pub fn raw_fd(&self) -> RawFd {
        self.fd.as_raw_fd()
    }

    /// Watches `path` for the `libc::IN_*` events in `mask` and returns its
    /// watch descriptor. A path already watched keeps its descriptor and takes
    /// the new mask.
    pub fn add_watch(&self, path: &Path, mask: u32) -> io::Result<i32> {
        let c_path =
            CString::new(path.as_os_str().as_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        // SAFETY: `c_path` is a valid NUL-terminated path and the fd is our own instance.
        let wd = unsafe { libc::inotify_add_watch(self.fd.as_raw_fd(), c_path.as_ptr(), mask) };
        if wd < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(wd)
        }
    }

    /// Stops the watch `wd`. A descriptor the kernel already dropped is
    /// ignored.
    pub fn rm_watch(&self, wd: i32) {
        // SAFETY: removing a watch descriptor from our own instance; a stale one fails harmlessly.
        unsafe {
            libc::inotify_rm_watch(self.fd.as_raw_fd(), wd);
        }
    }

    /// Reads what waits, without blocking. It stops once `max_bytes` have
    /// been read and sets [`Batch::more`], so a directory that never stops
    /// changing cannot hold its watcher. A read error ends the batch.
    pub fn read(&self, max_bytes: usize) -> Batch {
        let mut batch = Batch::default();
        let mut buf = vec![0u8; 16 * 1024];
        let mut total = 0usize;
        loop {
            if total >= max_bytes {
                batch.more = true;
                return batch;
            }
            // SAFETY: reading into a buffer we own, of the length we pass.
            let n = unsafe { libc::read(self.fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if n < 0 {
                if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return batch;
            }
            if n == 0 {
                return batch;
            }
            let n = n as usize;
            total += n;
            let header = size_of::<libc::inotify_event>();
            let mut offset = 0;
            while offset + header <= n {
                // SAFETY: the kernel wrote a whole `inotify_event` header at `offset`.
                let event = unsafe { std::ptr::read_unaligned(buf.as_ptr().add(offset).cast::<libc::inotify_event>()) };
                let name_len = event.len as usize;
                let name_end = (offset + header + name_len).min(n);
                let name = (name_len > 0).then(|| {
                    let raw = &buf[offset + header..name_end];
                    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
                    OsString::from_vec(raw[..end].to_vec())
                });
                if event.mask & libc::IN_Q_OVERFLOW != 0 {
                    batch.overflowed = true;
                } else {
                    batch.events.push(Event {
                        wd: event.wd,
                        mask: event.mask,
                        name: name.filter(|n| !n.is_empty()),
                    });
                }
                offset += header + name_len;
            }
        }
    }
}

/// The directory to watch on behalf of `target`: `target` itself when it is a
/// directory (`true`), or else its nearest ancestor that is one (`false`).
/// `None` when no ancestor is a directory.
pub(crate) fn deepest_existing_dir(target: &Path) -> Option<(PathBuf, bool)> {
    let mut cur = target;
    let mut exact = true;
    loop {
        if cur.is_dir() {
            return Some((cur.to_path_buf(), exact));
        }
        exact = false;
        cur = cur.parent()?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        env, fs,
        sync::atomic::{AtomicU64, Ordering},
        thread,
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_root(label: &str) -> PathBuf {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!(
            "crowbar-fs-inotify-{label}-{}-{stamp}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn event(mask: u32, name: Option<&[u8]>) -> Event {
        Event {
            wd: 1,
            mask,
            name: name.map(|bytes| OsString::from_vec(bytes.to_vec())),
        }
    }

    #[test]
    fn read_is_empty_when_nothing_happened_and_names_the_entry_that_appeared() {
        let root = temp_root("create");
        let inotify = Inotify::new().unwrap();
        let wd = inotify.add_watch(&root, libc::IN_CREATE).unwrap();

        let quiet = inotify.read(64 * 1024);
        assert!(quiet.events.is_empty());
        assert!(!quiet.overflowed);
        assert!(!quiet.more);

        fs::write(root.join("settings.json"), "{}").unwrap();
        let batch = inotify.read(64 * 1024);
        assert_eq!(
            batch.events,
            vec![Event {
                wd,
                mask: libc::IN_CREATE,
                name: Some(OsString::from("settings.json")),
            }]
        );
        assert!(!batch.overflowed);
        assert!(!batch.more);
        assert!(
            inotify.read(64 * 1024).events.is_empty(),
            "a read takes what it returns"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn watching_a_path_again_keeps_its_descriptor_and_takes_the_new_mask() {
        let root = temp_root("again");
        let inotify = Inotify::new().unwrap();
        let wd = inotify.add_watch(&root, libc::IN_DELETE).unwrap();
        assert_eq!(inotify.add_watch(&root, libc::IN_CREATE).unwrap(), wd);

        fs::write(root.join("entry"), "").unwrap();
        fs::remove_file(root.join("entry")).unwrap();
        let masks: Vec<u32> = inotify.read(64 * 1024).events.iter().map(|e| e.mask).collect();
        assert_eq!(masks, vec![libc::IN_CREATE]);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_removed_watch_is_reported_ignored_and_removing_it_again_is_harmless() {
        let root = temp_root("remove");
        let inotify = Inotify::new().unwrap();
        let wd = inotify.add_watch(&root, libc::IN_CREATE).unwrap();

        inotify.rm_watch(wd);
        inotify.rm_watch(wd);
        let batch = inotify.read(64 * 1024);
        assert_eq!(
            batch.events,
            vec![Event {
                wd,
                mask: libc::IN_IGNORED,
                name: None,
            }]
        );
        assert!(batch.events[0].watch_lost());

        fs::write(root.join("after"), "").unwrap();
        assert!(inotify.read(64 * 1024).events.is_empty());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_deleted_directory_reports_itself_gone_then_its_watch_ignored() {
        let root = temp_root("deleted");
        let dir = root.join("store");
        fs::create_dir(&dir).unwrap();
        let inotify = Inotify::new().unwrap();
        let wd = inotify.add_watch(&dir, libc::IN_DELETE_SELF).unwrap();

        fs::remove_dir(&dir).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut events = Vec::new();
        while events.len() < 2 && Instant::now() < deadline {
            events.extend(inotify.read(64 * 1024).events);
            thread::sleep(Duration::from_millis(1));
        }
        let seen: Vec<(i32, u32)> = events.iter().map(|e| (e.wd, e.mask)).collect();
        assert_eq!(seen, vec![(wd, libc::IN_DELETE_SELF), (wd, libc::IN_IGNORED)]);
        assert!(events.iter().all(Event::watch_lost));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn add_watch_refuses_a_missing_path_and_a_path_with_a_nul_byte() {
        let root = temp_root("refuse");
        let inotify = Inotify::new().unwrap();

        let missing = inotify.add_watch(&root.join("missing"), libc::IN_CREATE).unwrap_err();
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);

        let nul = inotify
            .add_watch(Path::new(OsStr::from_bytes(b"/tmp/a\0b")), libc::IN_CREATE)
            .unwrap_err();
        assert_eq!(nul.kind(), io::ErrorKind::InvalidInput);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn read_stops_at_its_bound_and_later_reads_return_the_rest() {
        const ENTRIES: usize = 1000;
        let root = temp_root("bound");
        let inotify = Inotify::new().unwrap();
        inotify.add_watch(&root, libc::IN_CREATE).unwrap();
        for i in 0..ENTRIES {
            fs::write(root.join(format!("entry-{i:04}")), "").unwrap();
        }

        let first = inotify.read(1);
        assert!(first.more, "a read that reached its bound says more may wait");
        assert!(!first.events.is_empty());
        assert!(first.events.len() < ENTRIES);

        let mut names: Vec<OsString> = first.events.into_iter().filter_map(|e| e.name).collect();
        loop {
            let batch = inotify.read(1);
            names.extend(batch.events.into_iter().filter_map(|e| e.name));
            if !batch.more {
                break;
            }
        }
        let expected: Vec<OsString> = (0..ENTRIES).map(|i| OsString::from(format!("entry-{i:04}"))).collect();
        assert_eq!(names, expected);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn an_overflowed_queue_is_reported_apart_from_the_events_that_fit() {
        let limit: usize = fs::read_to_string("/proc/sys/fs/inotify/max_queued_events")
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let root = temp_root("overflow");
        let inotify = Inotify::new().unwrap();
        inotify
            .add_watch(&root, libc::IN_OPEN | libc::IN_CLOSE_NOWRITE)
            .unwrap();
        for _ in 0..=limit / 2 {
            drop(fs::File::open(&root).unwrap());
        }

        let mut events = 0usize;
        let mut overflowed = false;
        loop {
            let batch = inotify.read(64 * 1024);
            assert!(
                batch.events.iter().all(|e| e.mask & libc::IN_Q_OVERFLOW == 0),
                "the overflow is a flag on the batch, never an event"
            );
            events += batch.events.len();
            overflowed |= batch.overflowed;
            if !batch.more {
                break;
            }
        }
        assert!(overflowed);
        assert!(events > 0, "the events queued before the overflow are still read");
        assert!(events <= limit);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn deepest_existing_dir_is_the_target_or_its_nearest_ancestor_that_is_a_directory() {
        let root = temp_root("deepest");
        let present = root.join("a");
        fs::create_dir(&present).unwrap();
        fs::write(root.join("file"), "").unwrap();

        assert_eq!(deepest_existing_dir(&present), Some((present.clone(), true)));
        assert_eq!(deepest_existing_dir(&present.join("b/c")), Some((present, false)));
        assert_eq!(
            deepest_existing_dir(&root.join("file")),
            Some((root.clone(), false)),
            "a file is not a directory to watch"
        );
        assert_eq!(deepest_existing_dir(Path::new("no-such-relative-directory")), None);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn reaction_on_the_directory_itself_is_a_change_for_wanted_or_unnamed_entries() {
        let wanted = vec!["store.db".to_string()];
        let quiet = Reaction::default();
        let changed = Reaction {
            changed: true,
            rearm: false,
        };

        assert_eq!(
            event(libc::IN_MODIFY, Some(b"store.db")).reaction(true, &wanted),
            changed
        );
        assert_eq!(
            event(libc::IN_MODIFY, Some(b"other.log")).reaction(true, &wanted),
            quiet
        );
        assert_eq!(event(libc::IN_MODIFY, Some(b"other.log")).reaction(true, &[]), changed);
        assert_eq!(event(libc::IN_MODIFY, None).reaction(true, &wanted), changed);
        assert_eq!(
            event(libc::IN_MODIFY, Some(b"\xff\xfe")).reaction(true, &wanted),
            changed
        );
    }

    #[test]
    fn reaction_on_an_ancestor_or_to_a_lost_watch_asks_for_the_watch_again() {
        let wanted = vec!["store.db".to_string()];
        let rearm = Reaction {
            changed: false,
            rearm: true,
        };
        let changed_and_rearm = Reaction {
            changed: true,
            rearm: true,
        };

        assert_eq!(
            event(libc::IN_CREATE, Some(b"store.db")).reaction(false, &wanted),
            rearm
        );
        assert_eq!(event(libc::IN_CREATE, Some(b"share")).reaction(false, &wanted), rearm);
        for lost in [libc::IN_DELETE_SELF, libc::IN_MOVE_SELF, libc::IN_IGNORED] {
            assert_eq!(event(lost, None).reaction(false, &wanted), rearm);
            assert_eq!(event(lost, None).reaction(true, &wanted), changed_and_rearm);
        }
    }
}
