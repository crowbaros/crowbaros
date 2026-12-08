use std::{collections::HashMap, time::Instant};

use crate::{
    event_loop::TimerId,
    geometry::Rect,
    model::{
        damage::DamageTracker,
        ids::{
            BufferId, CaptureFrameId, CaptureSessionId, CaptureSourceId, ClientId, CursorSessionId, SurfaceId,
            ToplevelHandleId, ToplevelListId,
        },
    },
};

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
    pub(crate) disp_ws: Option<(String, u32)>,
    pub(crate) app_id: String,
    pub(crate) title: String,
}
