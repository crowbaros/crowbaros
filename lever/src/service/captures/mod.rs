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

pub(super) use coordinator::{AnswerShareCtx, CaptureCoordinator};

use super::shares::PendingInputOp;

#[derive(Clone, Copy)]
pub(super) struct CaptureSite<'a> {
    pub(super) peer_id: u64,
    pub(super) thread_id: &'a str,
    pub(super) turn: u64,
}

pub(super) struct VisualCaptureRequest<'a> {
    pub(super) tool: &'a str,
    pub(super) kind: &'a str,
    pub(super) target: String,
    pub(super) fresh: bool,
}

#[derive(Clone, Copy)]
pub(super) struct ZoomRegion {
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) width: i32,
    pub(super) height: i32,
}

pub(super) struct PostInputOutcome {
    pub(super) subagent_id: Option<String>,
    pub(super) op: PendingInputOp,
    pub(super) drawn: bool,
}

pub(super) struct ShareCaptureTarget<'a> {
    pub(super) tool: &'a str,
    pub(super) kind: &'a str,
    pub(super) target: String,
}
