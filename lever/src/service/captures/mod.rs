//! Off-loop Wayland capture coordination for Lever (CrowbarOS #531).
//!
//! All visual captures (`capture_window`, `capture_display`, `capture`, `zoom`,
//! attached visual shares on `send`/`steer`/`queue`, and post-wait captures on
//! input tools) run on [`CaptureWorker`]'s background thread over the thread's
//! own Fulcrum Wayland socket (`ext-image-copy-capture-v1`), scaling and PNG-
//! encoding off Lever's `poll(2)` loop and waking Lever through a non-blocking
//! pipe.

mod complete;
mod coordinator;
mod start;

pub(super) use coordinator::CaptureCoordinator;

pub(super) struct ShareCaptureTarget<'a> {
    pub(super) tool: &'a str,
    pub(super) kind: &'a str,
    pub(super) target: String,
}
