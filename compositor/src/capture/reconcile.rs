use std::{
    borrow::Cow,
    hash::{Hash, Hasher},
    time::Instant,
};

use fulcrum_wire::{
    NewId,
    protocol::{
        ext_foreign_toplevel_list_v1::{ext_foreign_toplevel_handle_v1, ext_foreign_toplevel_list_v1},
        ext_image_copy_capture_v1::{ext_image_copy_capture_frame_v1, ext_image_copy_capture_session_v1},
    },
};

use super::{CaptureFrameId, CaptureSessionId, STREAM_IDLE_TIMEOUT, ToplevelHandleId, ToplevelListId, WindowVisMeta};
use crate::{
    State,
    client::ObjectKind,
    event_loop::TimerKey,
    model::{
        capture::{CaptureSourceKind, ForeignToplevelHandle},
        ids::{BufferId, ClientId, SurfaceId, window_id},
        shares::ShareTarget,
    },
};

impl State {
    pub(super) fn stop_capture_session(&mut self, session_id: CaptureSessionId) {
        let mut notify_session = None;
        let mut fail_pending = None;
        let mut cancel_timers = Vec::new();
        let mut redraw_source = None;
        if let Some(s) = self.captures.sessions.get_mut(&session_id) {
            if let Some((frame_object, _)) = s.pending_frame.take() {
                fail_pending = Some((s.client, frame_object));
            }
            if let Some(t) = s.pace_timer.take() {
                cancel_timers.push(t);
            }
            if let Some(t) = s.stream_park_timer.take() {
                cancel_timers.push(t);
            }
            if let Some(t) = s.stream_idle_timer.take() {
                cancel_timers.push(t);
            }
            let was_stream = s.is_stream;
            s.is_stream = false;
            if !s.stopped {
                s.stopped = true;
                if s.session_alive {
                    notify_session = Some((s.client, s.object));
                    if was_stream {
                        redraw_source = Some(s.source);
                    }
                }
            }
        }
        for timer in cancel_timers {
            self.event_loop.cancel_timer(timer);
        }
        if let Some((client_id, frame_object)) = fail_pending
            && let Some(client) = self.clients.get_mut(&client_id)
        {
            client.send(
                frame_object,
                ext_image_copy_capture_frame_v1::Event::Failed {
                    reason: ext_image_copy_capture_frame_v1::failure_reason::STOPPED,
                },
            );
        }
        if let Some((client_id, object)) = notify_session
            && let Some(client) = self.clients.get_mut(&client_id)
        {
            client.send(object, ext_image_copy_capture_session_v1::Event::Stopped);
        }
        if let Some(source) = redraw_source
            && self.capture_source_outline_visible(source)
        {
            self.queue_redraw_all();
        }
    }

    /// Computes the native pixel buffer size of `source` if `thread_socket` is
    /// currently authorized to capture it and the desktop is unlocked.
    pub(super) fn capture_source_size(&self, thread_socket: u64, source: CaptureSourceKind) -> Option<(i32, i32)> {
        let thread_id = self.thread_id_for_socket(thread_socket)?;
        if self.locked()
            && !matches!(source, CaptureSourceKind::Window(surface) if self.thread_owns_window(thread_id, surface))
        {
            return None;
        }
        match source {
            CaptureSourceKind::Output(number) => {
                self.thread_can_see_output(thread_id, number)?;
                let output = self.outputs.iter().find(|o| o.number == number)?;
                (output.size.0 > 0 && output.size.1 > 0).then_some(output.size)
            }
            CaptureSourceKind::Window(surface) => {
                if !self.thread_can_see_window(thread_id, surface) {
                    return None;
                }
                self.window_capture_pixel_size(surface)
            }
            CaptureSourceKind::Closed => None,
        }
    }

    fn capture_state_fingerprint(&self) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.locked().hash(&mut h);
        self.workspace.hash(&mut h);
        self.agent_workspaces
            .visit
            .map(|visit| (visit.workspace, visit.output))
            .hash(&mut h);
        self.shares.state_fingerprint().hash(&mut h);
        self.thread_sockets.next_id.hash(&mut h);
        self.thread_sockets.sockets.len().hash(&mut h);
        self.outputs.len().hash(&mut h);
        for o in &self.outputs {
            o.number.hash(&mut h);
            o.name.hash(&mut h);
            o.size.hash(&mut h);
            o.scale_120.hash(&mut h);
            o.position.hash(&mut h);
        }
        self.windows.len().hash(&mut h);
        for w in &self.windows {
            w.surface.hash(&mut h);
            w.workspace.hash(&mut h);
            let rect = self.window_rect(w);
            rect.x.hash(&mut h);
            rect.y.hash(&mut h);
            rect.width.hash(&mut h);
            rect.height.hash(&mut h);
            if let Some(xdg) = self.xdg.get(&w.surface) {
                xdg.toplevel.app_id.hash(&mut h);
                xdg.toplevel.title.hash(&mut h);
            }
        }
        h.finish()
    }

    pub(crate) fn collect_visible_window_meta(&self) -> Vec<WindowVisMeta> {
        // While locked, threads still list their own windows but none of the person's.
        let locked = self.locked();
        self.windows
            .iter()
            .filter(|w| !self.is_agent_window(w.surface))
            .filter(|w| !locked || w.thread.is_some())
            .map(|w| {
                let disp_ws = self.window_display_and_workspace_for_use(w.surface);
                let (app_id, title) = self
                    .xdg
                    .get(&w.surface)
                    .map(|xdg| (xdg.toplevel.app_id.clone(), xdg.toplevel.title.clone()))
                    .unwrap_or_default();
                WindowVisMeta {
                    surface: w.surface,
                    disp_ws,
                    app_id,
                    title,
                }
            })
            .collect()
    }

    pub(crate) fn thread_can_see_meta(&self, thread: &str, meta: &WindowVisMeta) -> bool {
        if self.thread_owns_window(thread, meta.surface) {
            return true;
        }
        if self.locked() {
            return false;
        }
        self.shares.is_capture_authorized_wayland(
            thread,
            &ShareTarget::Window(meta.surface),
            meta.disp_ws.as_ref().map(|(d, ws)| (d.as_str(), *ws)),
            self.workspace,
        )
    }

    /// Reconciles every active `ext_foreign_toplevel_list_v1`, orphaned
    /// `ext_foreign_toplevel_handle_v1`, and `ext_image_copy_capture_session_v1`
    /// with current windows, outputs, shares, and lock state, and advances any
    /// parked paced capture frames whose sources changed.
    ///
    /// Topology reconciliation is skipped on ticks where the capture
    /// fingerprint has not changed. Parked-frame checks run only for sessions
    /// that currently have a parked frame and no active refresh-pace timer.
    pub(crate) fn reconcile_capture_state(&mut self) {
        self.reconcile_capture_topology();

        // Skip parked sessions waiting on `capture_pace_timer`; it wakes them when their refresh interval elapses.
        let pending_sessions: Vec<(CaptureSessionId, ClientId, u32, BufferId)> = self
            .captures
            .sessions
            .iter()
            .filter_map(|(&sid, s)| {
                if s.stopped || s.pace_timer.is_some() {
                    return None;
                }
                let (frame_object, buffer_id) = s.pending_frame?;
                Some((sid, s.client, frame_object, buffer_id))
            })
            .collect();
        for (session_id, client_id, frame_object, buffer_id) in pending_sessions {
            self.execute_capture_frame(client_id, frame_object, session_id, buffer_id, true);
        }
    }

    pub(super) fn reconcile_capture_topology(&mut self) {
        if self.captures.toplevel_lists.is_empty()
            && self.captures.toplevel_handles.is_empty()
            && self.captures.sessions.is_empty()
            && self.wlr_toplevels.is_empty()
        {
            self.captures.last_fingerprint = None;
            self.captures.force_reconcile = false;
            return;
        }

        let fingerprint = self.capture_state_fingerprint();
        if self.captures.force_reconcile || self.captures.last_fingerprint != Some(fingerprint) {
            self.captures.force_reconcile = false;
            self.captures.last_fingerprint = Some(fingerprint);

            let windows_meta = self.collect_visible_window_meta();
            let list_ids: Vec<ToplevelListId> = self.captures.toplevel_lists.keys().copied().collect();
            for list_id in list_ids {
                self.reconcile_toplevel_list(list_id, &windows_meta);
            }
            self.reconcile_orphaned_toplevel_handles(&windows_meta);
            self.reconcile_wlr_toplevels(&windows_meta);

            let session_ids: Vec<CaptureSessionId> = self
                .captures
                .sessions
                .iter()
                .filter(|(_, s)| !s.stopped)
                .map(|(id, _)| *id)
                .collect();
            for session_id in session_ids {
                let Some((client_id, object, thread_socket, source, last_size, session_alive)) =
                    self.captures.sessions.get(&session_id).map(|s| {
                        (
                            s.client,
                            s.object,
                            s.thread_socket,
                            s.source,
                            s.last_size,
                            s.session_alive,
                        )
                    })
                else {
                    continue;
                };
                match self.capture_source_size(thread_socket, source) {
                    None => self.stop_capture_session(session_id),
                    Some(size) if last_size != Some(size) => {
                        let mut fail_pending = None;
                        let mut cancel_timers = Vec::new();
                        let mut arm_idle = false;
                        if let Some(session) = self.captures.sessions.get_mut(&session_id) {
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
                        for timer in cancel_timers {
                            self.event_loop.cancel_timer(timer);
                        }
                        if arm_idle {
                            let timer = self.event_loop.set_timer(
                                Instant::now() + STREAM_IDLE_TIMEOUT,
                                TimerKey::CaptureStreamIdle(session_id),
                            );
                            if let Some(session) = self.captures.sessions.get_mut(&session_id) {
                                session.stream_idle_timer = Some(timer);
                            } else {
                                self.event_loop.cancel_timer(timer);
                            }
                        }
                        if session_alive {
                            self.send_session_constraints(client_id, object, size.0 as u32, size.1 as u32);
                        }
                        if let Some(frame_object) = fail_pending
                            && let Some(client) = self.clients.get_mut(&client_id)
                        {
                            client.send(
                                frame_object,
                                ext_image_copy_capture_frame_v1::Event::Failed {
                                    reason: ext_image_copy_capture_frame_v1::failure_reason::BUFFER_CONSTRAINTS,
                                },
                            );
                        }
                    }
                    Some(_) => {}
                }
            }
        }
    }

    fn reconcile_orphaned_toplevel_handles(&mut self, windows_meta: &[WindowVisMeta]) {
        let orphan_ids: Vec<(ToplevelHandleId, ClientId, u32, u64, SurfaceId)> = self
            .captures
            .toplevel_handles
            .iter()
            .filter(|(_, h)| !h.closed && !self.captures.toplevel_lists.contains_key(&h.list_id))
            .map(|(&id, h)| (id, h.client, h.object, h.thread_socket, h.surface))
            .collect();
        for (handle_id, client_id, obj, thread_socket, surface) in orphan_ids {
            let still_visible = self.thread_id_for_socket(thread_socket).is_some_and(|tid| {
                windows_meta
                    .iter()
                    .find(|m| m.surface == surface)
                    .is_some_and(|m| self.thread_can_see_meta(tid, m))
            });
            if !still_visible {
                if let Some(h) = self.captures.toplevel_handles.get_mut(&handle_id) {
                    h.closed = true;
                }
                if let Some(client) = self.clients.get_mut(&client_id) {
                    client.send(obj, ext_foreign_toplevel_handle_v1::Event::Closed);
                }
            }
        }
    }

    pub(super) fn reconcile_toplevel_list(&mut self, list_id: ToplevelListId, windows_meta: &[WindowVisMeta]) {
        let Some((client_id, list_object, thread_socket, stopped)) = self
            .captures
            .toplevel_lists
            .get(&list_id)
            .map(|l| (l.client, l.object, l.thread_socket, l.stopped))
        else {
            return;
        };
        let Some(thread_id) = self.thread_id_for_socket(thread_socket).map(str::to_string) else {
            return;
        };
        let visible: Vec<&WindowVisMeta> = windows_meta
            .iter()
            .filter(|m| self.thread_can_see_meta(&thread_id, m))
            .collect();

        let to_remove: Vec<(SurfaceId, Option<ToplevelHandleId>)> = self
            .captures
            .toplevel_lists
            .get(&list_id)
            .map(|l| {
                l.handles
                    .iter()
                    .filter(|(surface, _)| !visible.iter().any(|m| m.surface == **surface))
                    .map(|(&s, &h)| (s, h))
                    .collect()
            })
            .unwrap_or_default();
        for (surface, maybe_handle_id) in to_remove {
            if let Some(handle_id) = maybe_handle_id {
                let notify = self.captures.toplevel_handles.get_mut(&handle_id).and_then(|h| {
                    if h.closed {
                        return None;
                    }
                    h.closed = true;
                    Some((h.client, h.object))
                });
                if let Some((cid, obj)) = notify
                    && let Some(client) = self.clients.get_mut(&cid)
                {
                    client.send(obj, ext_foreign_toplevel_handle_v1::Event::Closed);
                }
            }
            if let Some(list) = self.captures.toplevel_lists.get_mut(&list_id) {
                list.handles.remove(&surface);
            }
        }

        for meta in visible {
            let existing = self
                .captures
                .toplevel_lists
                .get(&list_id)
                .and_then(|l| l.handles.get(&meta.surface).copied());
            match existing {
                Some(Some(handle_id)) => {
                    let changed = self.captures.toplevel_handles.get_mut(&handle_id).and_then(|h| {
                        if h.closed {
                            return None;
                        }
                        let title_changed = h.last_title != meta.title;
                        let app_changed = h.last_app_id != meta.app_id;
                        if !title_changed && !app_changed {
                            return None;
                        }
                        h.last_title = meta.title.clone();
                        h.last_app_id = meta.app_id.clone();
                        Some((h.client, h.object, title_changed, app_changed))
                    });
                    if let Some((cid, obj, title_changed, app_changed)) = changed
                        && let Some(client) = self.clients.get_mut(&cid)
                    {
                        if app_changed {
                            client.send(
                                obj,
                                ext_foreign_toplevel_handle_v1::Event::AppId {
                                    app_id: meta.app_id.clone(),
                                },
                            );
                        }
                        if title_changed {
                            client.send(
                                obj,
                                ext_foreign_toplevel_handle_v1::Event::Title {
                                    title: meta.title.clone(),
                                },
                            );
                        }
                        client.send(obj, ext_foreign_toplevel_handle_v1::Event::Done);
                    }
                    continue;
                }
                Some(None) => {
                    // Per wlr-foreign-toplevel spec, do not replace a client-destroyed handle until the window leaves and re-enters visibility.
                    continue;
                }
                None => {}
            }
            if stopped {
                continue;
            }
            let handle_id = self.next_resource();
            let obj_id = match self.clients.get_mut(&client_id) {
                Some(client) => match client.create_server_object(
                    Cow::Borrowed(ext_foreign_toplevel_handle_v1::NAME),
                    Some(&ext_foreign_toplevel_handle_v1::INFO),
                    1,
                    ObjectKind::ForeignToplevelHandle(handle_id),
                ) {
                    Ok(obj_id) => obj_id,
                    Err(_) => continue,
                },
                None => return,
            };
            self.captures.toplevel_handles.insert(
                handle_id,
                ForeignToplevelHandle {
                    client: client_id,
                    object: obj_id,
                    list_id,
                    thread_socket,
                    surface: meta.surface,
                    closed: false,
                    last_title: meta.title.clone(),
                    last_app_id: meta.app_id.clone(),
                },
            );
            if let Some(list) = self.captures.toplevel_lists.get_mut(&list_id) {
                list.handles.insert(meta.surface, Some(handle_id));
            }
            if let Some(client) = self.clients.get_mut(&client_id) {
                client.send(
                    list_object,
                    ext_foreign_toplevel_list_v1::Event::Toplevel {
                        toplevel: NewId(obj_id),
                    },
                );
                client.send(
                    obj_id,
                    ext_foreign_toplevel_handle_v1::Event::Identifier {
                        identifier: window_id(meta.surface),
                    },
                );
                client.send(
                    obj_id,
                    ext_foreign_toplevel_handle_v1::Event::AppId {
                        app_id: meta.app_id.clone(),
                    },
                );
                client.send(
                    obj_id,
                    ext_foreign_toplevel_handle_v1::Event::Title {
                        title: meta.title.clone(),
                    },
                );
                client.send(obj_id, ext_foreign_toplevel_handle_v1::Event::Done);
            }
        }
    }

    pub(crate) fn forget_toplevel_handle(&mut self, handle_id: ToplevelHandleId) {
        if let Some(handle) = self.captures.toplevel_handles.remove(&handle_id)
            && let Some(list) = self.captures.toplevel_lists.get_mut(&handle.list_id)
            && list.handles.get(&handle.surface) == Some(&Some(handle_id))
        {
            if handle.closed {
                list.handles.remove(&handle.surface);
            } else {
                list.handles.insert(handle.surface, None);
            }
        }
    }

    pub(crate) fn forget_capture_session_object(&mut self, session_id: CaptureSessionId) {
        let mut cancel_timers = Vec::new();
        let mut redraw_source = None;
        if let Some(session) = self.captures.sessions.get_mut(&session_id) {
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
                self.captures.sessions.remove(&session_id);
            }
        }
        for timer in cancel_timers {
            self.event_loop.cancel_timer(timer);
        }
        if let Some(source) = redraw_source
            && self.capture_source_outline_visible(source)
        {
            self.queue_redraw_all();
        }
    }

    pub(crate) fn forget_capture_frame(&mut self, frame_id: CaptureFrameId) {
        let mut cancel_timers = Vec::new();
        let mut arm_idle_for = None;
        if let Some(frame) = self.captures.frames.remove(&frame_id)
            && let Some(session) = self.captures.sessions.get_mut(&frame.session_id)
        {
            if session.active_frame == Some(frame_id) {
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
                self.captures.sessions.remove(&frame.session_id);
            }
        }
        for timer in cancel_timers {
            self.event_loop.cancel_timer(timer);
        }
        if let Some(session_id) = arm_idle_for {
            let timer = self.event_loop.set_timer(
                Instant::now() + STREAM_IDLE_TIMEOUT,
                TimerKey::CaptureStreamIdle(session_id),
            );
            if let Some(session) = self.captures.sessions.get_mut(&session_id) {
                session.stream_idle_timer = Some(timer);
            } else {
                self.event_loop.cancel_timer(timer);
            }
        }
    }

    /// Cleans up all capture and foreign toplevel state held by `client_id`.
    pub(crate) fn forget_client_captures(&mut self, client_id: ClientId) {
        let redraw_sources: Vec<CaptureSourceKind> = self
            .captures
            .sessions
            .values()
            .filter(|s| s.client == client_id && s.is_stream && s.session_alive && !s.stopped)
            .map(|s| s.source)
            .collect();
        let mut timers = Vec::new();
        for s in self.captures.sessions.values_mut().filter(|s| s.client == client_id) {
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
        for timer in timers {
            self.event_loop.cancel_timer(timer);
        }
        self.captures.toplevel_lists.retain(|_, l| l.client != client_id);
        self.captures.toplevel_handles.retain(|_, h| h.client != client_id);
        self.captures.sources.retain(|_, s| s.client != client_id);
        self.captures.frames.retain(|_, f| f.client != client_id);
        self.captures.sessions.retain(|_, s| s.client != client_id);
        self.captures.cursor_sessions.retain(|_, s| s.client != client_id);
        if redraw_sources
            .into_iter()
            .any(|source| self.capture_source_outline_visible(source))
        {
            self.queue_redraw_all();
        }
    }
}
