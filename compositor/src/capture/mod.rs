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

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use crate::{
    client::ClientId, damage::DamageTracker, event_loop::TimerId, geometry::Rect, shm::BufferId, surface::SurfaceId,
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

pub(crate) type ToplevelListId = u64;
pub(crate) type ToplevelHandleId = u64;
pub(crate) type CaptureSourceId = u64;
pub(crate) type CaptureSessionId = u64;
pub(crate) type CaptureFrameId = u64;
pub(crate) type CursorSessionId = u64;

pub(crate) struct ForeignToplevelList {
    pub client: ClientId,
    pub object: u32,
    pub thread_socket: u64,
    pub stopped: bool,
    /// Per-surface handle tracking for this list. `Some(id)` is a live handle;
    /// `None` remembers that the client destroyed its handle while the window
    /// remained visible so the compositor does not re-emit a handle until the
    /// window leaves visibility and returns (per `ext-foreign-toplevel-list-v1`).
    pub handles: HashMap<SurfaceId, Option<ToplevelHandleId>>,
}

pub(crate) struct ForeignToplevelHandle {
    pub client: ClientId,
    pub object: u32,
    pub list_id: ToplevelListId,
    pub thread_socket: u64,
    pub surface: SurfaceId,
    pub closed: bool,
    pub last_title: String,
    pub last_app_id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CaptureSourceKind {
    Output(u64),
    Window(SurfaceId),
    Closed,
}

pub(crate) struct CaptureSource {
    pub client: ClientId,
    pub kind: CaptureSourceKind,
}

pub(crate) struct CaptureSession {
    pub client: ClientId,
    pub object: u32,
    pub thread_socket: u64,
    pub source: CaptureSourceKind,
    pub paint_cursors: bool,
    pub last_size: Option<(i32, i32)>,
    pub stopped: bool,
    pub session_alive: bool,
    pub active_frame: Option<CaptureFrameId>,
    pub has_captured_first: bool,
    pub last_capture_at: Option<Instant>,
    pub last_captured_buffer: Option<BufferId>,
    pub pending_frame: Option<(u32, BufferId)>,
    pub pace_timer: Option<TimerId>,
    pub is_stream: bool,
    pub stream_park_timer: Option<TimerId>,
    pub stream_idle_timer: Option<TimerId>,
    pub damage: DamageTracker,
}

pub(crate) struct CaptureFrame {
    pub client: ClientId,
    pub session_id: CaptureSessionId,
    pub buffer: Option<BufferId>,
    pub buffer_damage: Vec<Rect>,
    pub captured: bool,
}

pub(crate) struct CursorSession {
    pub client: ClientId,
    pub inner_created: bool,
}

#[derive(Default)]
pub(crate) struct Captures {
    pub toplevel_lists: HashMap<ToplevelListId, ForeignToplevelList>,
    pub toplevel_handles: HashMap<ToplevelHandleId, ForeignToplevelHandle>,
    pub sources: HashMap<CaptureSourceId, CaptureSource>,
    pub sessions: HashMap<CaptureSessionId, CaptureSession>,
    pub frames: HashMap<CaptureFrameId, CaptureFrame>,
    pub cursor_sessions: HashMap<CursorSessionId, CursorSession>,
    pub last_fingerprint: Option<u64>,
    pub force_reconcile: bool,
    pub dmabuf_draws: u64,
    pub shm_draws: u64,
    pub gpu_readbacks: u64,
}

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
