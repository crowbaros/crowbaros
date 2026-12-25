use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use crate::{
    event_loop::TimerId,
    geometry::Rect,
    identity::CaptureOwner,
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
    pub owner: CaptureOwner,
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
    pub owner: CaptureOwner,
    pub surface: SurfaceId,
    pub closed: bool,
    pub last_title: String,
    pub last_app_id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CaptureSourceKind {
    Output(u64),
    /// Part of an output, in its logical coordinates from its top left corner.
    Region(u64, Rect),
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
            CaptureSourceKind::Region(..) | CaptureSourceKind::Closed => None,
        }
    }

    /// The window it is, if it is one.
    pub(crate) fn window(self) -> Option<SurfaceId> {
        match self {
            CaptureSourceKind::Window(surface) => Some(surface),
            CaptureSourceKind::Output(_) | CaptureSourceKind::Region(..) | CaptureSourceKind::Closed => None,
        }
    }
}

pub(crate) struct CaptureSource {
    pub client: ClientId,
    pub kind: CaptureSourceKind,
    /// The thread's recording it is for.
    pub recording: Option<u64>,
}

pub(crate) struct CaptureSession {
    pub client: ClientId,
    pub object: u32,
    pub owner: CaptureOwner,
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

/// Timer changes produced when parking a capture frame for pacing.
pub(crate) struct ParkFramePlan {
    pub(crate) cancel_pace: Option<TimerId>,
    pub(crate) cancel_idle: Option<TimerId>,
    pub(crate) arm_park: bool,
    pub(crate) arm_pace: Option<Instant>,
}

/// Notifications and timers produced when stopping a capture session.
pub(crate) struct StoppedSession {
    pub(crate) notify_session: Option<(ClientId, u32)>,
    pub(crate) fail_pending: Option<(ClientId, u32)>,
    pub(crate) cancel_timers: Vec<TimerId>,
    pub(crate) redraw_source: Option<CaptureSourceKind>,
}

#[derive(Default)]
pub(crate) struct Captures {
    toplevel_lists: HashMap<ToplevelListId, ForeignToplevelList>,
    toplevel_handles: HashMap<ToplevelHandleId, ForeignToplevelHandle>,
    sources: HashMap<CaptureSourceId, CaptureSource>,
    sessions: HashMap<CaptureSessionId, CaptureSession>,
    frames: HashMap<CaptureFrameId, CaptureFrame>,
    cursor_sessions: HashMap<CursorSessionId, CursorSession>,
    last_fingerprint: Option<u64>,
    force_reconcile: bool,
    dmabuf_draws: u64,
    shm_draws: u64,
    gpu_readbacks: u64,
    /// The wait before a parked frame makes a stream, where a test sets
    /// another than `STREAM_PARK_GRACE`.
    park_grace: Option<Duration>,
}

impl CaptureSession {
    /// Whether the person is shown this session as a thread's watching. What
    /// their own recorder holds never is.
    fn may_stream(&self) -> bool {
        self.session_alive && matches!(self.owner, CaptureOwner::Thread(_))
    }

    fn records(&self) -> bool {
        self.owner.is_recorders() && self.session_alive && !self.stopped
    }

    /// Returns whether the session currently counts as an active capture stream
    /// (holding a standing outline and reporting to the shell's Looking mark).
    ///
    /// A session becomes a stream when either a frame after frame 1 stays
    /// parked waiting for a change past `STREAM_PARK_GRACE` (100 ms) or a
    /// subsequent frame completes within `STREAM_IDLE_TIMEOUT` (2 s) of the
    /// previous frame, and clears immediately on session close/stop or after
    /// `STREAM_IDLE_TIMEOUT` idle with no waiting frame. What the recorder
    /// records for a thread counts as one from its first moment to its last.
    pub(crate) fn holds_stream_outline(&self) -> bool {
        let streams = self.is_stream || matches!(self.owner, CaptureOwner::ThreadRecording(_));
        self.session_alive && !self.stopped && !matches!(self.source, CaptureSourceKind::Closed) && streams
    }
}

impl Captures {
    /// Targets that currently have a live, non-stopped capture stream open
    /// (a watched window or display keeps its outline while the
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

    /// Active capture streams, each with whose it is.
    pub(crate) fn active_stream_sessions(&self) -> impl Iterator<Item = (CaptureOwner, CaptureSourceKind)> + '_ {
        self.sessions
            .values()
            .filter(|s| s.holds_stream_outline() && s.owner != CaptureOwner::Recorder)
            .map(|s| (s.owner, s.source))
    }

    /// The recording a source is for, where it is for a thread's.
    pub(crate) fn source_recording(&self, id: CaptureSourceId) -> Option<u64> {
        self.sources.get(&id)?.recording
    }

    /// The sessions of a thread's recording that are not stopped.
    pub(crate) fn sessions_of_recording(&self, recording: u64) -> Vec<CaptureSessionId> {
        self.sessions
            .iter()
            .filter(|(_, s)| s.owner == CaptureOwner::ThreadRecording(recording) && !s.stopped)
            .map(|(id, _)| *id)
            .collect()
    }

    /// The threads' recordings that have a session.
    pub(crate) fn recordings_with_sessions(&self) -> Vec<u64> {
        self.sessions
            .values()
            .filter(|s| s.session_alive && !s.stopped)
            .filter_map(|s| match s.owner {
                CaptureOwner::ThreadRecording(recording) => Some(recording),
                _ => None,
            })
            .collect()
    }

    /// Whether the person's recorder holds an open session.
    pub(crate) fn is_recording(&self) -> bool {
        self.sessions.values().any(CaptureSession::records)
    }

    /// Whether the person's recorder holds an open session on this window.
    pub(crate) fn records_window(&self, surface: SurfaceId) -> bool {
        self.sessions
            .values()
            .any(|s| s.records() && s.source == CaptureSourceKind::Window(surface))
    }

    /// Every session of the recorder's that is not stopped.
    pub(crate) fn open_recorder_sessions(&self) -> Vec<CaptureSessionId> {
        self.sessions
            .iter()
            .filter(|(_, s)| s.owner.is_recorders() && !s.stopped)
            .map(|(id, _)| *id)
            .collect()
    }

    /// Whether the recorder still holds a session, stopped or not.
    pub(crate) fn recorder_holds_session(&self) -> bool {
        self.sessions
            .values()
            .any(|s| s.owner.is_recorders() && s.session_alive)
    }

    pub(crate) fn has_active_window_session(&self, surface: SurfaceId) -> bool {
        self.sessions
            .values()
            .any(|s| !s.stopped && s.session_alive && s.source == CaptureSourceKind::Window(surface))
    }

    pub(crate) fn active_window_sessions_of(&self, client_id: ClientId) -> Vec<SurfaceId> {
        self.sessions
            .values()
            .filter(|s| s.client == client_id && !s.stopped && s.session_alive)
            .filter_map(|s| s.source.window())
            .collect()
    }

    /// The wait before a parked frame makes a stream, where a test set
    /// another.
    pub(crate) fn park_grace(&self) -> Option<Duration> {
        self.park_grace
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn set_park_grace(&mut self, grace: Option<Duration>) {
        self.park_grace = grace;
    }

    /// Whether any capture session currently holds an open stream outline.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn has_open_stream(&self) -> bool {
        self.sessions.values().any(CaptureSession::holds_stream_outline)
    }

    /// Forces topology reconciliation on the next check.
    pub(crate) fn request_reconcile(&mut self) {
        self.force_reconcile = true;
    }

    /// Whether there are no toplevel lists, handles, or capture sessions to reconcile.
    pub(crate) fn is_idle(&self) -> bool {
        self.toplevel_lists.is_empty() && self.toplevel_handles.is_empty() && self.sessions.is_empty()
    }

    /// Resets the topology reconciliation fingerprint when idle.
    pub(crate) fn clear_reconcile_fingerprint(&mut self) {
        self.last_fingerprint = None;
        self.force_reconcile = false;
    }

    /// Returns whether topology must reconcile for `fingerprint`, updating
    /// the stored fingerprint and clearing the force flag when it does.
    pub(crate) fn should_reconcile(&mut self, fingerprint: u64) -> bool {
        if self.force_reconcile || self.last_fingerprint != Some(fingerprint) {
            self.force_reconcile = false;
            self.last_fingerprint = Some(fingerprint);
            true
        } else {
            false
        }
    }

    /// How many foreign toplevel lists `client` holds.
    pub(crate) fn toplevel_list_count_for(&self, client: ClientId) -> usize {
        self.toplevel_lists.values().filter(|l| l.client == client).count()
    }

    /// Registers a foreign toplevel list.
    pub(crate) fn insert_toplevel_list(&mut self, id: ToplevelListId, list: ForeignToplevelList) {
        self.toplevel_lists.insert(id, list);
    }

    /// Looks up a foreign toplevel list.
    pub(crate) fn toplevel_list(&self, id: ToplevelListId) -> Option<&ForeignToplevelList> {
        self.toplevel_lists.get(&id)
    }

    /// Every foreign toplevel list identifier.
    pub(crate) fn toplevel_list_ids(&self) -> Vec<ToplevelListId> {
        self.toplevel_lists.keys().copied().collect()
    }

    /// Stops a foreign toplevel list if not already stopped, returning its `(client, object)`.
    pub(crate) fn stop_toplevel_list(&mut self, id: ToplevelListId) -> Option<(ClientId, u32)> {
        let list = self.toplevel_lists.get_mut(&id)?;
        if list.stopped {
            return None;
        }
        list.stopped = true;
        Some((list.client, list.object))
    }

    /// A foreign toplevel list's object is gone.
    pub(crate) fn forget_toplevel_list(&mut self, list: ToplevelListId) {
        self.toplevel_lists.remove(&list);
    }

    /// The capture source kind for a foreign toplevel handle.
    pub(crate) fn toplevel_handle_source_kind(&self, id: ToplevelHandleId) -> CaptureSourceKind {
        match self.toplevel_handles.get(&id) {
            Some(handle) if !handle.closed => CaptureSourceKind::Window(handle.surface),
            _ => CaptureSourceKind::Closed,
        }
    }

    /// Non-closed foreign toplevel handles whose parent list has already been destroyed.
    pub(crate) fn open_orphaned_handles(&self) -> Vec<(ToplevelHandleId, ClientId, u32, CaptureOwner, SurfaceId)> {
        self.toplevel_handles
            .iter()
            .filter(|(_, h)| !h.closed && !self.toplevel_lists.contains_key(&h.list_id))
            .map(|(&id, h)| (id, h.client, h.object, h.owner, h.surface))
            .collect()
    }

    /// Marks a foreign toplevel handle closed if not already closed, returning its `(client, object)`.
    pub(crate) fn close_toplevel_handle(&mut self, id: ToplevelHandleId) -> Option<(ClientId, u32)> {
        let h = self.toplevel_handles.get_mut(&id)?;
        if h.closed {
            return None;
        }
        h.closed = true;
        Some((h.client, h.object))
    }

    /// Removes `surface` from a toplevel list's tracked handle map.
    pub(crate) fn remove_list_surface_handle(&mut self, list_id: ToplevelListId, surface: SurfaceId) {
        if let Some(list) = self.toplevel_lists.get_mut(&list_id) {
            list.handles.remove(&surface);
        }
    }

    /// Updates a live handle's title and app ID if either changed, returning
    /// `(client, object, title_changed, app_changed)`.
    pub(crate) fn update_toplevel_handle_meta(
        &mut self,
        id: ToplevelHandleId,
        title: &str,
        app_id: &str,
    ) -> Option<(ClientId, u32, bool, bool)> {
        let h = self.toplevel_handles.get_mut(&id)?;
        if h.closed {
            return None;
        }
        let title_changed = h.last_title != title;
        let app_changed = h.last_app_id != app_id;
        if !title_changed && !app_changed {
            return None;
        }
        h.last_title = title.to_string();
        h.last_app_id = app_id.to_string();
        Some((h.client, h.object, title_changed, app_changed))
    }

    /// Inserts a new foreign toplevel handle and records it under its list.
    pub(crate) fn register_toplevel_handle(
        &mut self,
        list_id: ToplevelListId,
        handle_id: ToplevelHandleId,
        handle: ForeignToplevelHandle,
    ) {
        let surface = handle.surface;
        self.toplevel_handles.insert(handle_id, handle);
        if let Some(list) = self.toplevel_lists.get_mut(&list_id) {
            list.handles.insert(surface, Some(handle_id));
        }
    }

    /// Removes a destroyed foreign toplevel handle and updates its parent list.
    pub(crate) fn forget_toplevel_handle(&mut self, handle_id: ToplevelHandleId) {
        if let Some(handle) = self.toplevel_handles.remove(&handle_id)
            && let Some(list) = self.toplevel_lists.get_mut(&handle.list_id)
            && list.handles.get(&handle.surface) == Some(&Some(handle_id))
        {
            if handle.closed {
                list.handles.remove(&handle.surface);
            } else {
                list.handles.insert(handle.surface, None);
            }
        }
    }

    /// How many capture sources `client` holds.
    pub(crate) fn source_count_for(&self, client: ClientId) -> usize {
        self.sources.values().filter(|s| s.client == client).count()
    }

    /// Registers a capture source.
    pub(crate) fn insert_source(&mut self, id: CaptureSourceId, source: CaptureSource) {
        self.sources.insert(id, source);
    }

    /// The kind of a capture source, or [`CaptureSourceKind::Closed`] if missing.
    pub(crate) fn source_kind(&self, id: CaptureSourceId) -> CaptureSourceKind {
        self.sources.get(&id).map_or(CaptureSourceKind::Closed, |s| s.kind)
    }

    /// A capture source's object is gone.
    pub(crate) fn forget_source(&mut self, source: CaptureSourceId) {
        self.sources.remove(&source);
    }

    /// How many cursor capture sessions `client` holds.
    pub(crate) fn cursor_session_count_for(&self, client: ClientId) -> usize {
        self.cursor_sessions.values().filter(|s| s.client == client).count()
    }

    /// Registers a cursor capture session.
    pub(crate) fn insert_cursor_session(&mut self, id: CursorSessionId, cursor: CursorSession) {
        self.cursor_sessions.insert(id, cursor);
    }

    /// Claims the inner capture session on a cursor session. Returns `None` if
    /// missing, `Some(false)` if already claimed, or `Some(true)` if newly claimed.
    pub(crate) fn claim_cursor_inner_session(&mut self, id: CursorSessionId) -> Option<bool> {
        let cursor = self.cursor_sessions.get_mut(&id)?;
        if cursor.inner_created {
            return Some(false);
        }
        cursor.inner_created = true;
        Some(true)
    }

    /// A cursor session's object is gone.
    pub(crate) fn forget_cursor_session(&mut self, session: CursorSessionId) {
        self.cursor_sessions.remove(&session);
    }

    /// How many capture sessions `client` holds.
    pub(crate) fn session_count_for(&self, client: ClientId) -> usize {
        self.sessions.values().filter(|s| s.client == client).count()
    }

    /// Registers a capture session.
    pub(crate) fn insert_session(&mut self, id: CaptureSessionId, session: CaptureSession) {
        self.sessions.insert(id, session);
    }

    /// Looks up a capture session.
    pub(crate) fn session(&self, id: CaptureSessionId) -> Option<&CaptureSession> {
        self.sessions.get(&id)
    }

    /// Every non-stopped capture session identifier.
    pub(crate) fn active_session_ids(&self) -> Vec<CaptureSessionId> {
        self.sessions
            .iter()
            .filter(|(_, s)| !s.stopped)
            .map(|(id, _)| *id)
            .collect()
    }

    /// Sessions with a parked frame and no active refresh-pace timer.
    pub(crate) fn unpaced_pending_sessions(&self) -> Vec<(CaptureSessionId, ClientId, u32, BufferId)> {
        self.sessions
            .iter()
            .filter_map(|(&sid, s)| {
                if s.stopped || s.pace_timer.is_some() {
                    return None;
                }
                let (frame_object, buffer_id) = s.pending_frame?;
                Some((sid, s.client, frame_object, buffer_id))
            })
            .collect()
    }

    /// Registers a newly created capture frame as its session's active frame.
    pub(crate) fn create_frame(&mut self, session_id: CaptureSessionId, frame_id: CaptureFrameId, frame: CaptureFrame) {
        if let Some(session) = self.sessions.get_mut(&session_id) {
            session.active_frame = Some(frame_id);
        }
        self.frames.insert(frame_id, frame);
    }

    /// Looks up a capture frame.
    pub(crate) fn frame(&self, id: CaptureFrameId) -> Option<&CaptureFrame> {
        self.frames.get(&id)
    }

    /// Attaches a buffer to a capture frame.
    pub(crate) fn attach_frame_buffer(&mut self, id: CaptureFrameId, buffer: BufferId) {
        if let Some(frame) = self.frames.get_mut(&id) {
            frame.buffer = Some(buffer);
        }
    }

    /// Adds a client-supplied buffer damage rectangle to a capture frame.
    pub(crate) fn add_frame_buffer_damage(&mut self, id: CaptureFrameId, rect: Rect, max_rects: usize) {
        if let Some(frame) = self.frames.get_mut(&id) {
            if frame.buffer_damage.len() >= max_rects {
                let merged = frame.buffer_damage.iter().fold(rect, |acc, r| acc.union(r));
                frame.buffer_damage.clear();
                frame.buffer_damage.push(merged);
            } else {
                frame.buffer_damage.push(rect);
            }
        }
    }

    /// Marks a capture frame as having received its `capture` request.
    pub(crate) fn mark_frame_captured(&mut self, id: CaptureFrameId) {
        if let Some(frame) = self.frames.get_mut(&id) {
            frame.captured = true;
        }
    }

    /// Takes the accumulated client buffer damage rectangles from a frame.
    pub(crate) fn take_frame_buffer_damage(&mut self, id: CaptureFrameId) -> Vec<Rect> {
        self.frames
            .get_mut(&id)
            .map_or_default(|f| std::mem::take(&mut f.buffer_damage))
    }

    /// Clears a session's pace timer when it fires and returns any pending frame.
    pub(crate) fn take_pace_fired(&mut self, id: CaptureSessionId) -> Option<(ClientId, u32, BufferId)> {
        let s = self.sessions.get_mut(&id)?;
        s.pace_timer = None;
        s.pending_frame
            .map(|(frame_object, buffer_id)| (s.client, frame_object, buffer_id))
    }

    /// Promotes a parked session to a live capture stream when its park grace timer fires.
    pub(crate) fn promote_stream(&mut self, id: CaptureSessionId) -> (Option<TimerId>, Option<CaptureSourceKind>) {
        let Some(session) = self.sessions.get_mut(&id) else {
            return (None, None);
        };
        session.stream_park_timer = None;
        if session.session_alive && !session.stopped && session.pending_frame.is_some() && !session.is_stream {
            session.is_stream = true;
            (session.stream_idle_timer.take(), Some(session.source))
        } else {
            (None, None)
        }
    }

    /// Clears a session's stream state when its idle timer fires with no waiting frame.
    pub(crate) fn expire_stream_idle(&mut self, id: CaptureSessionId) -> Option<CaptureSourceKind> {
        let session = self.sessions.get_mut(&id)?;
        session.stream_idle_timer = None;
        if session.is_stream && session.pending_frame.is_none() {
            session.is_stream = false;
            Some(session.source)
        } else {
            None
        }
    }

    /// Clears pending frame state on frame failure, returning timers to cancel
    /// and whether a stream idle timer should be armed.
    pub(crate) fn fail_pending_frame(&mut self, id: CaptureSessionId) -> (Option<TimerId>, Option<TimerId>, bool) {
        let Some(session) = self.sessions.get_mut(&id) else {
            return (None, None, false);
        };
        session.pending_frame = None;
        let cancel_pace = session.pace_timer.take();
        let cancel_park = session.stream_park_timer.take();
        let arm_idle =
            session.is_stream && session.session_alive && !session.stopped && session.stream_idle_timer.is_none();
        (cancel_pace, cancel_park, arm_idle)
    }

    /// Stores a session's stream idle timer; returns `false` if the session is gone.
    pub(crate) fn set_stream_idle_timer(&mut self, id: CaptureSessionId, timer: TimerId) -> bool {
        if let Some(session) = self.sessions.get_mut(&id) {
            session.stream_idle_timer = Some(timer);
            true
        } else {
            false
        }
    }

    /// Stores a session's pace timer; returns `false` if the session is gone.
    pub(crate) fn set_pace_timer(&mut self, id: CaptureSessionId, timer: TimerId) -> bool {
        if let Some(session) = self.sessions.get_mut(&id) {
            session.pace_timer = Some(timer);
            true
        } else {
            false
        }
    }

    /// Stores a session's stream park timer; returns `false` if the session is gone.
    pub(crate) fn set_stream_park_timer(&mut self, id: CaptureSessionId, timer: TimerId) -> bool {
        if let Some(session) = self.sessions.get_mut(&id) {
            session.stream_park_timer = Some(timer);
            true
        } else {
            false
        }
    }

    /// Updates a session's recorded source size and clears its last captured buffer,
    /// returning `(session_alive, object)`.
    pub(crate) fn update_session_size(&mut self, id: CaptureSessionId, size: (i32, i32)) -> Option<(bool, u32)> {
        let s = self.sessions.get_mut(&id)?;
        s.last_size = Some(size);
        s.last_captured_buffer = None;
        Some((s.session_alive, s.object))
    }

    /// Parks a frame while waiting for changes or the next pacing interval.
    pub(crate) fn park_frame(
        &mut self,
        id: CaptureSessionId,
        frame_object: u32,
        buffer_id: BufferId,
        arm_deadline: Option<Instant>,
    ) -> ParkFramePlan {
        let mut plan = ParkFramePlan {
            cancel_pace: None,
            cancel_idle: None,
            arm_park: false,
            arm_pace: None,
        };
        if let Some(session) = self.sessions.get_mut(&id) {
            session.pending_frame = Some((frame_object, buffer_id));
            if session.is_stream {
                plan.cancel_idle = session.stream_idle_timer.take();
            } else if session.may_stream() && session.stream_park_timer.is_none() {
                plan.arm_park = true;
            }
            if let Some(deadline) = arm_deadline {
                if session.pace_timer.is_none() {
                    plan.arm_pace = Some(deadline);
                }
            } else {
                plan.cancel_pace = session.pace_timer.take();
            }
        }
        plan
    }

    /// Clears parked frame state right before rendering, returning timers to cancel.
    pub(crate) fn begin_frame_capture(&mut self, id: CaptureSessionId) -> (Option<TimerId>, Option<TimerId>) {
        let Some(session) = self.sessions.get_mut(&id) else {
            return (None, None);
        };
        session.pending_frame = None;
        (session.pace_timer.take(), session.stream_park_timer.take())
    }

    /// Takes a session's damage tracker to compute damage against the current scene.
    pub(crate) fn take_session_damage(&mut self, id: CaptureSessionId) -> DamageTracker {
        self.sessions
            .get_mut(&id)
            .map_or_default(|s| std::mem::take(&mut s.damage))
    }

    /// Stores a session's updated damage tracker.
    pub(crate) fn set_session_damage(&mut self, id: CaptureSessionId, tracker: DamageTracker) {
        if let Some(session) = self.sessions.get_mut(&id) {
            session.damage = tracker;
        }
    }

    /// Records a completed frame capture and updates stream state, returning
    /// `(was_stream, now_stream, old_idle_timer)`.
    pub(crate) fn complete_frame(
        &mut self,
        id: CaptureSessionId,
        buffer_id: BufferId,
        now: Instant,
        stream_idle_timeout: Duration,
    ) -> (bool, bool, Option<TimerId>) {
        let Some(session) = self.sessions.get_mut(&id) else {
            return (false, false, None);
        };
        let was = session.is_stream;
        let promote_cadence = session.has_captured_first
            && session.may_stream()
            && session
                .last_capture_at
                .is_some_and(|prev| now.saturating_duration_since(prev) <= stream_idle_timeout);
        let now_stream = session.session_alive && (was || promote_cadence);
        session.has_captured_first = true;
        session.last_capture_at = Some(now);
        session.last_captured_buffer = Some(buffer_id);
        session.is_stream = now_stream;
        let old_idle = session.stream_idle_timer.take();
        (was, now_stream, old_idle)
    }

    /// Stops a capture session and collects the pending frame, timers, and notifications.
    pub(crate) fn stop_session(&mut self, id: CaptureSessionId) -> StoppedSession {
        let mut stopped = StoppedSession {
            notify_session: None,
            fail_pending: None,
            cancel_timers: Vec::new(),
            redraw_source: None,
        };
        if let Some(s) = self.sessions.get_mut(&id) {
            if let Some((frame_object, _)) = s.pending_frame.take() {
                stopped.fail_pending = Some((s.client, frame_object));
            }
            if let Some(t) = s.pace_timer.take() {
                stopped.cancel_timers.push(t);
            }
            if let Some(t) = s.stream_park_timer.take() {
                stopped.cancel_timers.push(t);
            }
            if let Some(t) = s.stream_idle_timer.take() {
                stopped.cancel_timers.push(t);
            }
            let was_stream = s.is_stream;
            s.is_stream = false;
            if !s.stopped {
                s.stopped = true;
                if s.session_alive {
                    stopped.notify_session = Some((s.client, s.object));
                    if was_stream {
                        stopped.redraw_source = Some(s.source);
                    }
                }
            }
        }
        stopped
    }

    /// Updates a session's size during reconciliation and clears any parked frame,
    /// returning `(failed_frame_object, cancel_timers, arm_idle)`.
    pub(crate) fn invalidate_session_size(
        &mut self,
        id: CaptureSessionId,
        size: (i32, i32),
    ) -> (Option<u32>, Vec<TimerId>, bool) {
        let mut fail_pending = None;
        let mut cancel_timers = Vec::new();
        let mut arm_idle = false;
        if let Some(session) = self.sessions.get_mut(&id) {
            session.last_size = Some(size);
            session.last_captured_buffer = None;
            if let Some((frame_object, _)) = session.pending_frame.take() {
                fail_pending = Some(frame_object);
            }
            if let Some(t) = session.pace_timer.take() {
                cancel_timers.push(t);
            }
            if let Some(t) = session.stream_park_timer.take() {
                cancel_timers.push(t);
            }
            if session.is_stream && session.session_alive && session.stream_idle_timer.is_none() {
                arm_idle = true;
            }
        }
        (fail_pending, cancel_timers, arm_idle)
    }

    /// Marks a capture session object destroyed, removing the session once no
    /// frame remains active. Returns `(cancel_timers, redraw_source)`.
    pub(crate) fn forget_session_object(&mut self, id: CaptureSessionId) -> (Vec<TimerId>, Option<CaptureSourceKind>) {
        let mut cancel_timers = Vec::new();
        let mut redraw_source = None;
        if let Some(session) = self.sessions.get_mut(&id) {
            if session.is_stream && session.session_alive && !session.stopped {
                redraw_source = Some(session.source);
            }
            session.is_stream = false;
            session.session_alive = false;
            if let Some(t) = session.stream_park_timer.take() {
                cancel_timers.push(t);
            }
            if let Some(t) = session.stream_idle_timer.take() {
                cancel_timers.push(t);
            }
            if session.active_frame.is_none() {
                if let Some(t) = session.pace_timer.take() {
                    cancel_timers.push(t);
                }
                self.sessions.remove(&id);
            }
        }
        (cancel_timers, redraw_source)
    }

    /// Removes a destroyed capture frame and updates its session, returning
    /// `(cancel_timers, session_to_arm_idle)`.
    pub(crate) fn forget_frame(&mut self, id: CaptureFrameId) -> (Vec<TimerId>, Option<CaptureSessionId>) {
        let mut cancel_timers = Vec::new();
        let mut arm_idle_for = None;
        if let Some(frame) = self.frames.remove(&id)
            && let Some(session) = self.sessions.get_mut(&frame.session_id)
        {
            if session.active_frame == Some(id) {
                session.active_frame = None;
                session.pending_frame = None;
                if let Some(t) = session.pace_timer.take() {
                    cancel_timers.push(t);
                }
                if let Some(t) = session.stream_park_timer.take() {
                    cancel_timers.push(t);
                }
                if session.is_stream && session.session_alive && !session.stopped && session.stream_idle_timer.is_none()
                {
                    arm_idle_for = Some(frame.session_id);
                }
            }
            if !session.session_alive {
                if let Some(t) = session.stream_idle_timer.take() {
                    cancel_timers.push(t);
                }
                self.sessions.remove(&frame.session_id);
            }
        }
        (cancel_timers, arm_idle_for)
    }

    /// Removes all capture and toplevel state owned by `client_id`, returning
    /// `(timers_to_cancel, redraw_sources)`.
    pub(crate) fn forget_client(&mut self, client_id: ClientId) -> (Vec<TimerId>, Vec<CaptureSourceKind>) {
        let redraw_sources: Vec<CaptureSourceKind> = self
            .sessions
            .values()
            .filter(|s| s.client == client_id && s.is_stream && s.session_alive && !s.stopped)
            .map(|s| s.source)
            .collect();
        let mut timers = Vec::new();
        for s in self.sessions.values_mut().filter(|s| s.client == client_id) {
            if let Some(t) = s.pace_timer.take() {
                timers.push(t);
            }
            if let Some(t) = s.stream_park_timer.take() {
                timers.push(t);
            }
            if let Some(t) = s.stream_idle_timer.take() {
                timers.push(t);
            }
        }
        self.toplevel_lists.retain(|_, l| l.client != client_id);
        self.toplevel_handles.retain(|_, h| h.client != client_id);
        self.sources.retain(|_, s| s.client != client_id);
        self.frames.retain(|_, f| f.client != client_id);
        self.sessions.retain(|_, s| s.client != client_id);
        self.cursor_sessions.retain(|_, s| s.client != client_id);
        (timers, redraw_sources)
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
    pub(crate) minimized: bool,
}
