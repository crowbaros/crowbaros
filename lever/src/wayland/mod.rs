//! Wayland client for Lever (`--fulcrum-wayland-socket` and per-thread sockets),
//! native-resolution `ext-image-copy-capture-v1` frame capture, scaling/PNG
//! encoding, and an off-loop capture worker thread (CrowbarOS #531, #525).

mod capture_session;
mod encode;
mod manager;
#[cfg(test)]
mod tests;
mod tree_messages;
mod wire;
mod worker;

#[cfg(test)]
use capture_session::RawFrame;
pub(crate) use capture_session::{CaptureOutcome, CaptureTarget, LogicalCrop, UnchangedCapture};
#[cfg(test)]
use encode::{CAPTURE_LOSSLESS_BUDGET_BYTES, encode_capture_frame, encode_capture_frame_with_budget};
pub(crate) use manager::AllowanceCheck;
#[cfg(test)]
use manager::{ContextCache, refresh_tree_watch_scales};
pub use manager::{FulcrumWaylandManager, TreeBridgeEvent};
pub(crate) use manager::{ThreadContextWatcher, WindowEvent};
pub use tree_messages::{OutNode, Output, SCALE_ONE, Watch};
pub(crate) use wire::{DISPLAY_ID, RawWayland, WireError};
pub(crate) use worker::{
    CaptureCompletion, CaptureSpec, CaptureWorker, DamageMode, expected_capture_size, owned_window_refusal,
};
#[cfg(test)]
use worker::{classify_capture_refusal, expected_window_capture_pixel_size};
