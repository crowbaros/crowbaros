// SPDX-License-Identifier: MIT

use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::pipe::PipeFlags;

const COALESCE_WINDOW: Duration = Duration::from_millis(60);

/// A non-blocking source of directory changes.
pub trait ChangeSource: AsFd {
    /// Drain queued events. Return true when a snapshot may have changed.
    fn drain_changed(&mut self) -> io::Result<bool>;
}

/// A reader that takes a fresh snapshot after a burst of directory changes.
pub trait SnapshotWatcher: Sized + Send + 'static {
    type Snapshot;

    fn watcher_mut(&mut self) -> &mut impl ChangeSource;
    fn capture_if_changed(&mut self) -> Option<Self::Snapshot>;

    /// Block until a changed snapshot arrives or the deadline passes.
    fn wait_for_change(&mut self, timeout: Duration) -> io::Result<Option<Self::Snapshot>> {
        next_change(self, None, Instant::now().checked_add(timeout))
    }

    /// Wait for the next changed snapshot, returning `None` if `stop` becomes readable or hangs up.
    fn wait_until_stopped(&mut self, stop: &impl AsFd) -> io::Result<Option<Self::Snapshot>> {
        next_change(self, Some(stop.as_fd()), None)
    }

    /// Wait indefinitely while idle. Returning false from the callback stops the thread.
    fn watch_in_thread<F>(mut self, name: &str, mut on_change: F) -> io::Result<WatchHandle>
    where
        F: FnMut(Self::Snapshot) -> bool + Send + 'static,
    {
        let (stop_read, stop_write) = rustix::pipe::pipe_with(PipeFlags::NONBLOCK | PipeFlags::CLOEXEC)?;
        let thread = thread::Builder::new().name(name.into()).spawn(move || {
            loop {
                match self.wait_until_stopped(&stop_read) {
                    Ok(Some(snapshot)) => {
                        if !on_change(snapshot) {
                            return;
                        }
                    }
                    Ok(None) => return,
                    Err(error) => {
                        eprintln!("Directory watch stopped: {error}");
                        return;
                    }
                }
            }
        })?;
        Ok(WatchHandle {
            stop_write: Some(stop_write),
            thread: Some(thread),
        })
    }
}

/// Dropping the handle wakes the watcher and joins its thread.
pub struct WatchHandle {
    stop_write: Option<OwnedFd>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for WatchHandle {
    fn drop(&mut self) {
        drop(self.stop_write.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn next_change<W: SnapshotWatcher>(
    instance: &mut W,
    stop: Option<BorrowedFd<'_>>,
    deadline: Option<Instant>,
) -> io::Result<Option<W::Snapshot>> {
    let mut settle = None;
    loop {
        let remaining = settle
            .or(deadline)
            .map(|end: Instant| end.saturating_duration_since(Instant::now()));
        if remaining == Some(Duration::ZERO) {
            if settle.take().is_none() {
                return Ok(None);
            }
            if let Some(snapshot) = instance.capture_if_changed() {
                return Ok(Some(snapshot));
            }
            continue;
        }
        let timeout = remaining.and_then(|duration| Timespec::try_from(duration).ok());
        let ready = {
            let source = instance.watcher_mut();
            let mut fds = vec![PollFd::new(source, PollFlags::IN)];
            if let Some(stop) = &stop {
                fds.push(PollFd::new(stop, PollFlags::IN));
            }
            match poll(&mut fds, timeout.as_ref()) {
                Err(Errno::INTR) | Ok(0) => continue,
                Err(error) => return Err(error.into()),
                Ok(_) if fds.get(1).is_some_and(|fd| !fd.revents().is_empty()) => return Ok(None),
                Ok(_) => fds[0].revents(),
            }
        };
        if ready.intersects(PollFlags::ERR | PollFlags::NVAL | PollFlags::HUP) {
            return Err(io::Error::other("Directory watcher unavailable."));
        }
        if ready.contains(PollFlags::IN) && instance.watcher_mut().drain_changed()? {
            settle.get_or_insert_with(|| {
                let end = Instant::now() + COALESCE_WINDOW;
                deadline.map_or(end, |limit| limit.min(end))
            });
        }
    }
}
