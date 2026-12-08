//! Share-filtered foreign toplevel listing and image copy capture on a
//! thread's Wayland socket (ADR 0047).
//!
//! Offered only on a thread's socket (`Identity::Thread`), never on the
//! shell's socket or the person's apps' socket:
//!
//! - `ext_foreign_toplevel_list_v1`: advertises only mapped non-Agent windows
//!   that the socket's thread may currently see (under a live share, allowance,
//!   use share, or unlocked YOLO mode).
//! - `ext_output_image_capture_source_manager_v1` and
//!   `ext_foreign_toplevel_image_capture_source_manager_v1`: create opaque
//!   capture sources for an output or a foreign toplevel handle.
//! - `ext_image_copy_capture_manager_v1`: creates capture sessions and frames
//!   that draw rendered scenes straight into client-supplied GPU dma-bufs (with
//!   `wl_shm` fallback), tracking per-session damage, standing watched outlines
//!   and `active_streams` for streaming sessions, and brief capture outlines /
//!   `share_take` reporting for single takes.

use std::time::Duration;

use crate::model::ids::{
    CaptureFrameId, CaptureSessionId, CaptureSourceId, CursorSessionId, SurfaceId, ToplevelHandleId, ToplevelListId,
};

pub(crate) const FOREIGN_TOPLEVEL_LIST_VERSION: u32 = 1;
pub(crate) const CAPTURE_SOURCE_MANAGER_VERSION: u32 = 1;
pub(crate) const COPY_CAPTURE_MANAGER_VERSION: u32 = 1;
/// Default pacing interval (60 Hz) when a source has no known display refresh.
const DEFAULT_CAPTURE_PACE: Duration = Duration::from_micros(16_667);
/// How long a parked frame after frame 1 must wait for a source change before
/// the session counts as a live stream. Keeps Lever's synchronous unchanged
/// probe (`capture` + `wl_display.sync` + `destroy`) from triggering a stream.
pub(crate) const STREAM_PARK_GRACE: Duration = Duration::from_millis(100);
/// Cadence window for promoting a second+ frame to a stream, and idle grace
/// before a stream with no waiting frame stops counting as a stream.
pub(crate) const STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(2);
/// Maximum per-frame `damage_buffer` rectangles kept before collapsing to one.
const MAX_CLIENT_BUFFER_DAMAGE_RECTS: usize = 64;

pub(crate) struct WindowVisMeta {
    pub(crate) surface: SurfaceId,
    disp_ws: Option<(String, u32)>,
    pub(crate) app_id: String,
    pub(crate) title: String,
}

pub(crate) fn monotonic_timestamp() -> (u32, u32, u32) {
    let ts = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    let secs = ts.tv_sec.max(0) as u64;
    let nsec = ts.tv_nsec.clamp(0, 999_999_999) as u32;
    ((secs >> 32) as u32, secs as u32, nsec)
}

mod frame;
mod protocol;
mod reconcile;
