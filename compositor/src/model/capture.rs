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
        output::Output,
        shares::CaptureOutlineTarget,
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

impl CaptureSourceKind {
    /// What an outline around the source goes around: the window, or the
    /// display, by its name among `outputs`.
    pub(crate) fn outline_target(self, outputs: &[Output]) -> Option<CaptureOutlineTarget> {
        match self {
            CaptureSourceKind::Window(surface) => Some(CaptureOutlineTarget::Window(surface)),
            CaptureSourceKind::Output(number) => outputs
                .iter()
                .find(|o| o.number == number)
                .map(|o| CaptureOutlineTarget::Display(o.name.clone())),
            CaptureSourceKind::Closed => None,
        }
    }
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
    dmabuf_draws: u64,
    shm_draws: u64,
    gpu_readbacks: u64,
}

impl CaptureSession {
    /// Returns whether the session currently counts as an active capture stream
    /// (holding a standing outline and reporting to the shell's Looking mark).
    ///
    /// A session becomes a stream when either a frame after frame 1 stays
    /// parked waiting for a change past `STREAM_PARK_GRACE` (100 ms) or a
    /// subsequent frame completes within `STREAM_IDLE_TIMEOUT` (2 s) of the
    /// previous frame, and clears immediately on session close/stop or after
    /// `STREAM_IDLE_TIMEOUT` idle with no waiting frame.
    pub(crate) fn holds_stream_outline(&self) -> bool {
        self.session_alive && !self.stopped && !matches!(self.source, CaptureSourceKind::Closed) && self.is_stream
    }
}

impl Captures {
    /// Targets that currently have a live, non-stopped capture stream open
    /// (ADR 0047: a watched window or display keeps its outline while the
    /// stream is open).
    pub(crate) fn open_stream_targets(&self, outputs: &[Output]) -> Vec<CaptureOutlineTarget> {
        let mut targets = Vec::new();
        for session in self.sessions.values() {
            if !session.holds_stream_outline() {
                continue;
            }
            if let Some(target) = session.source.outline_target(outputs)
                && !targets.contains(&target)
            {
                targets.push(target);
            }
        }
        targets
    }

    /// A foreign toplevel list's object is gone.
    pub(crate) fn forget_toplevel_list(&mut self, list: ToplevelListId) {
        self.toplevel_lists.remove(&list);
    }

    /// A capture source's object is gone.
    pub(crate) fn forget_source(&mut self, source: CaptureSourceId) {
        self.sources.remove(&source);
    }

    /// A cursor session's object is gone.
    pub(crate) fn forget_cursor_session(&mut self, session: CursorSessionId) {
        self.cursor_sessions.remove(&session);
    }

    /// A capture was drawn into shared memory.
    pub(crate) fn drew_to_shm(&mut self) {
        self.shm_draws += 1;
    }

    /// A capture was drawn on the GPU and read back.
    pub(crate) fn read_back_from_gpu(&mut self) {
        self.gpu_readbacks += 1;
    }

    /// A capture was drawn straight into a client's dma-buf.
    pub(crate) fn drew_to_dmabuf(&mut self) {
        self.dmabuf_draws += 1;
    }

    /// How many captures were drawn into shared memory.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn shm_draws(&self) -> u64 {
        self.shm_draws
    }

    /// How many captures were drawn on the GPU and read back.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn gpu_readbacks(&self) -> u64 {
        self.gpu_readbacks
    }

    /// How many captures were drawn straight into a client's dma-buf.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn dmabuf_draws(&self) -> u64 {
        self.dmabuf_draws
    }
}

pub(crate) struct WindowVisMeta {
    pub(crate) surface: SurfaceId,
    pub(crate) disp_ws: Option<(String, u32)>,
    pub(crate) app_id: String,
    pub(crate) title: String,
}
