//! Off-loop Wayland capture coordination for Lever (CrowbarOS #531).
//!
//! All visual captures (`capture_window`, `capture_display`, `capture`, `zoom`,
//! attached visual shares on `send`/`steer`/`queue`, and post-wait captures on
//! input tools) run on [`CaptureWorker`]'s background thread over the thread's
//! own Fulcrum Wayland socket (`ext-image-copy-capture-v1`), scaling and PNG-
//! encoding off Lever's `poll(2)` loop and waking Lever through a non-blocking
//! pipe. Recordings run on workers of their own (`recordings.rs`).

mod complete;
mod coordinator;
mod files;
mod recordings;
mod start;

pub(super) use coordinator::CaptureCoordinator;
pub use files::sweep_stale_captures_dir;
pub(super) use recordings::{Entry, Finished, Recordings, Stage, Waiter};

use super::Service;
#[cfg(any(test, feature = "test-support"))]
use std::path::PathBuf;
use std::time::Duration;

pub(super) struct ShareCaptureTarget<'a> {
    pub(super) tool: &'a str,
    pub(super) kind: &'a str,
    pub(super) target: String,
}

impl Service {
    pub(super) fn capturing_delegates(&self) -> impl Iterator<Item = &crowbar_protocol::lever::SendDelegate> {
        self.captures.send_delegates()
    }

    /// The recordings threads have made for them.
    pub(super) fn recordings(&mut self) -> &mut Recordings {
        self.captures.recordings_mut()
    }

    /// Time until the next volatile capture file expires under TTL, if any.
    pub(super) fn next_capture_expiry(&self) -> Option<Duration> {
        self.captures.next_file_expiry()
    }

    /// Removes volatile capture PNG files older than the configured TTL.
    pub(super) fn sweep_expired_captures(&mut self) {
        self.captures.sweep_expired_files();
    }
}

#[cfg(any(test, feature = "test-support"))]
impl Service {
    pub(super) fn set_capture_ttl_for_test(&mut self, ttl: Duration) {
        self.captures.set_ttl_for_test(ttl);
    }

    pub(super) fn set_capture_runtime_dir_override_for_test(&mut self, dir: PathBuf) {
        self.captures.set_runtime_dir_for_test(dir);
    }
}
