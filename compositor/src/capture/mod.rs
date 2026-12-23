//! Foreign toplevel listing and image copy capture, for a thread on its
//! Wayland socket and for the person's screen recorder on the recorder's.
//!
//! Offered on those two sockets alone (`Identity::Thread` and
//! `Identity::Recorder`), never on the shell's or the person's apps':
//!
//! - `ext_foreign_toplevel_list_v1`: advertises to a thread only the mapped
//!   non-Agent windows it may currently see (under a live share, allowance,
//!   use share, or unlocked YOLO mode), and to the recorder every mapped
//!   window, the popped-out Agent window among them.
//! - `ext_output_image_capture_source_manager_v1` and
//!   `ext_foreign_toplevel_image_capture_source_manager_v1`: create opaque
//!   capture sources for an output or a foreign toplevel handle. On the
//!   recorder's socket alone, `crowbar_recorder_source_manager_v1` makes one
//!   for a region of an output, and says whether the desktop is locked.
//! - `ext_image_copy_capture_manager_v1`: creates capture sessions and frames
//!   that draw rendered scenes straight into client-supplied GPU dma-bufs (with
//!   `wl_shm` fallback), tracking per-session damage. A frame's `ready` is
//!   sent only once its pixels are complete.
//!
//! What a thread takes is gated and shown: standing watched outlines and
//! `active_streams` for streaming sessions, and brief capture outlines and
//! `share_take` for single takes. What the recorder takes is the person's own:
//! it needs and spends no share, and draws and reports nothing. Its frames
//! hold what the display shows, less the asks and the layers
//! `model::layer` keeps from a recording. A lock stops each of its sessions at once.
//! What it records for a thread is held to that thread's shares and shown as
//! the thread's watching is (`src/shares/recordings.rs`).

use std::time::Duration;

use crate::model::ids::{
    CaptureFrameId, CaptureSessionId, CaptureSourceId, CursorSessionId, ToplevelHandleId, ToplevelListId,
};

pub(crate) const FOREIGN_TOPLEVEL_LIST_VERSION: u32 = 1;
pub(crate) const CAPTURE_SOURCE_MANAGER_VERSION: u32 = 1;
pub(crate) const COPY_CAPTURE_MANAGER_VERSION: u32 = 1;
/// Default pacing interval (60 Hz) when a source has no known display refresh.
const DEFAULT_CAPTURE_PACE: Duration = Duration::from_micros(16_667);
/// The least time from the end of one capture of a recording to the next: far
/// below a refresh, so that a recording misses none, and enough that a client
/// that asks at every commit leaves the loop its time.
const RECORDER_CAPTURE_FLOOR: Duration = Duration::from_millis(4);
/// How long a parked frame after frame 1 must wait for a source change before
/// the session counts as a live stream. Keeps Lever's synchronous unchanged
/// probe (`capture` + `wl_display.sync` + `destroy`) from triggering a stream.
pub(crate) const STREAM_PARK_GRACE: Duration = Duration::from_millis(100);
/// Cadence window for promoting a second+ frame to a stream, and idle grace
/// before a stream with no waiting frame stops counting as a stream.
pub(crate) const STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(2);
/// Maximum per-frame `damage_buffer` rectangles kept before collapsing to one.
const MAX_CLIENT_BUFFER_DAMAGE_RECTS: usize = 64;

pub(crate) use crate::model::capture::WindowVisMeta;
pub(crate) use recorder::RECORDER_SOURCE_MANAGER_VERSION;

pub(crate) fn monotonic_timestamp() -> (u32, u32, u32) {
    let ts = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    let secs = ts.tv_sec.max(0) as u64;
    let nsec = ts.tv_nsec.clamp(0, 999_999_999) as u32;
    ((secs >> 32) as u32, secs as u32, nsec)
}

mod frame;
mod protocol;
mod reconcile;
mod recorder;
mod render;
mod source;
