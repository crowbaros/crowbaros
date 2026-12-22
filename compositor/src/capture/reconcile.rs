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
    identity::CaptureOwner,
    image::format,
    model::{
        capture::ForeignToplevelHandle,
        ids::{ClientId, SurfaceId, window_id},
    },
};

impl State {
    pub(super) fn stop_capture_session(&mut self, session_id: CaptureSessionId) {
        let window = self.captures.session(session_id).and_then(|s| s.source.window());
        let stopped = self.captures.stop_session(session_id);
        for timer in stopped.cancel_timers {
            self.cancel_timer(timer);
        }
        if let Some((client_id, frame_object)) = stopped.fail_pending
            && let Some(client) = self.client_mut(client_id)
        {
            client.send(
                frame_object,
                ext_image_copy_capture_frame_v1::Event::Failed {
                    reason: ext_image_copy_capture_frame_v1::failure_reason::STOPPED,
                },
            );
        }
        if let Some((client_id, object)) = stopped.notify_session
            && let Some(client) = self.client_mut(client_id)
        {
            client.send(object, ext_image_copy_capture_session_v1::Event::Stopped);
        }
        if let Some(surface) = window {
            self.deactivate_offscreen_window_if_inactive(surface);
        }
        if let Some(source) = stopped.redraw_source
            && self.capture_source_outline_visible(source)
        {
            self.queue_redraw_all();
        }
    }

    pub(super) fn stop_recorder_sessions(&mut self) {
        for session in self.captures.open_recorder_sessions() {
            self.stop_capture_session(session);
        }
    }

    /// Follows the shares for what is recorded for threads. The recorder is told
    /// why a recording ended before its sessions stop, so this comes before
    /// anything else that would stop one.
    pub(super) fn reconcile_thread_recordings(&mut self) {
        for recording in self.settle_thread_recordings() {
            for session in self.captures.sessions_of_recording(recording) {
                self.stop_capture_session(session);
            }
        }
    }

    /// Follows the shares before a session of a thread's recording is looked
    /// at, since what is wrong with it may be that its recording is over.
    pub(super) fn settle_recording_of(&mut self, session: CaptureSessionId) {
        if self
            .captures
            .session(session)
            .is_some_and(|session| matches!(session.owner, CaptureOwner::ThreadRecording(_)))
        {
            self.reconcile_thread_recordings();
        }
    }

    /// Whether the recorder still holds a session, stopped or not.
    pub(crate) fn recorder_holds_session(&self) -> bool {
        self.captures.recorder_holds_session()
    }

    fn capture_state_fingerprint(&self) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.locked().hash(&mut h);
        self.workspace().hash(&mut h);
        self.agent_workspaces
            .visit()
            .map(|visit| (visit.workspace, visit.output))
            .hash(&mut h);
        self.shares.state_fingerprint().hash(&mut h);
        self.thread_sockets.made().hash(&mut h);
        self.thread_sockets.count().hash(&mut h);
        self.outputs().len().hash(&mut h);
        for o in self.outputs() {
            o.number.hash(&mut h);
            o.name.hash(&mut h);
            o.size.hash(&mut h);
            o.scale_120.hash(&mut h);
            o.position.hash(&mut h);
        }
        self.window_stack().len().hash(&mut h);
        for w in self.window_stack() {
            w.surface.hash(&mut h);
            w.workspace.hash(&mut h);
            w.minimized.hash(&mut h);
            let rect = self.window_rect(w);
            rect.x.hash(&mut h);
            rect.y.hash(&mut h);
            rect.width.hash(&mut h);
            rect.height.hash(&mut h);
            if let Some(xdg) = self.xdg_surface(w.surface) {
                xdg.toplevel.app_id.hash(&mut h);
                xdg.toplevel.title.hash(&mut h);
            }
        }
        h.finish()
    }

    pub(super) fn reconcile_capture_topology(&mut self) {
        self.reconcile_thread_recordings();
        if self.captures.is_idle() && self.wlr_toplevels.is_empty() {
            self.captures.clear_reconcile_fingerprint();
            return;
        }

        let fingerprint = self.capture_state_fingerprint();
        if self.captures.should_reconcile(fingerprint) {
            let windows_meta = self.collect_window_meta();
            for list_id in self.captures.toplevel_list_ids() {
                self.reconcile_toplevel_list(list_id, &windows_meta);
            }
            self.reconcile_orphaned_toplevel_handles(&windows_meta);
            self.reconcile_wlr_toplevels(&windows_meta);

            for session_id in self.captures.active_session_ids() {
                let Some((client_id, object, owner, source, last_size, session_alive)) = self
                    .captures
                    .session(session_id)
                    .map(|s| (s.client, s.object, s.owner, s.source, s.last_size, s.session_alive))
                else {
                    continue;
                };
                match self.capture_source_size(owner, source) {
                    None => self.stop_capture_session(session_id),
                    Some(size) if last_size != Some(size) => {
                        let (fail_pending, cancel_timers, arm_idle) =
                            self.captures.invalidate_session_size(session_id, size);
                        for timer in cancel_timers {
                            self.cancel_timer(timer);
                        }
                        if arm_idle {
                            let timer = self.set_timer(
                                Instant::now() + STREAM_IDLE_TIMEOUT,
                                TimerKey::CaptureStreamIdle(session_id),
                            );
                            if !self.captures.set_stream_idle_timer(session_id, timer) {
                                self.cancel_timer(timer);
                            }
                        }
                        if session_alive {
                            self.send_session_constraints(client_id, object, size.0 as u32, size.1 as u32);
                        }
                        if let Some(frame_object) = fail_pending
                            && let Some(client) = self.client_mut(client_id)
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

    fn owner_can_see_meta(&self, owner: CaptureOwner, meta: &WindowVisMeta) -> bool {
        match owner {
            CaptureOwner::Thread(socket) => self
                .thread_id_for_socket(socket)
                .is_some_and(|thread| self.thread_can_see_meta(thread, meta)),
            CaptureOwner::Recorder => true,
            CaptureOwner::ThreadRecording(_) => false,
        }
    }

    fn reconcile_orphaned_toplevel_handles(&mut self, windows_meta: &[WindowVisMeta]) {
        for (handle_id, client_id, obj, owner, surface) in self.captures.open_orphaned_handles() {
            let still_visible = windows_meta
                .iter()
                .find(|m| m.surface == surface)
                .is_some_and(|m| self.owner_can_see_meta(owner, m));
            if !still_visible {
                let _ = self.captures.close_toplevel_handle(handle_id);
                if let Some(client) = self.client_mut(client_id) {
                    client.send(obj, ext_foreign_toplevel_handle_v1::Event::Closed);
                }
            }
        }
    }

    pub(super) fn reconcile_toplevel_list(&mut self, list_id: ToplevelListId, windows_meta: &[WindowVisMeta]) {
        let Some((client_id, list_object, owner, stopped)) = self
            .captures
            .toplevel_list(list_id)
            .map(|l| (l.client, l.object, l.owner, l.stopped))
        else {
            return;
        };
        if let CaptureOwner::Thread(socket) = owner
            && self.thread_id_for_socket(socket).is_none()
        {
            return;
        }
        let visible: Vec<&WindowVisMeta> = windows_meta
            .iter()
            .filter(|m| self.owner_can_see_meta(owner, m))
            .collect();

        let to_remove: Vec<(SurfaceId, Option<ToplevelHandleId>)> =
            self.captures.toplevel_list(list_id).map_or_default(|l| {
                l.handles
                    .iter()
                    .filter(|(surface, _)| !visible.iter().any(|m| m.surface == **surface))
                    .map(|(&s, &h)| (s, h))
                    .collect()
            });
        for (surface, maybe_handle_id) in to_remove {
            if let Some(handle_id) = maybe_handle_id
                && let Some((cid, obj)) = self.captures.close_toplevel_handle(handle_id)
                && let Some(client) = self.client_mut(cid)
            {
                client.send(obj, ext_foreign_toplevel_handle_v1::Event::Closed);
            }
            self.captures.remove_list_surface_handle(list_id, surface);
        }

        for meta in visible {
            let existing = self
                .captures
                .toplevel_list(list_id)
                .and_then(|l| l.handles.get(&meta.surface).copied());
            match existing {
                Some(Some(handle_id)) => {
                    if let Some((cid, obj, title_changed, app_changed)) =
                        self.captures
                            .update_toplevel_handle_meta(handle_id, &meta.title, &meta.app_id)
                        && let Some(client) = self.client_mut(cid)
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
            let obj_id = match self.client_mut(client_id) {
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
            self.captures.register_toplevel_handle(
                list_id,
                handle_id,
                ForeignToplevelHandle {
                    client: client_id,
                    object: obj_id,
                    list_id,
                    owner,
                    surface: meta.surface,
                    closed: false,
                    last_title: meta.title.clone(),
                    last_app_id: meta.app_id.clone(),
                },
            );
            if let Some(client) = self.client_mut(client_id) {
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
        self.captures.forget_toplevel_handle(handle_id);
    }

    pub(crate) fn forget_capture_session_object(&mut self, session_id: CaptureSessionId) {
        let window = self.captures.session(session_id).and_then(|s| s.source.window());
        let (cancel_timers, redraw_source) = self.captures.forget_session_object(session_id);
        for timer in cancel_timers {
            self.cancel_timer(timer);
        }
        if let Some(surface) = window {
            self.deactivate_offscreen_window_if_inactive(surface);
        }
        if let Some(source) = redraw_source
            && self.capture_source_outline_visible(source)
        {
            self.queue_redraw_all();
        }
    }

    pub(crate) fn forget_capture_frame(&mut self, frame_id: CaptureFrameId) {
        let (cancel_timers, arm_idle_for) = self.captures.forget_frame(frame_id);
        for timer in cancel_timers {
            self.cancel_timer(timer);
        }
        if let Some(session_id) = arm_idle_for {
            let timer = self.set_timer(
                Instant::now() + STREAM_IDLE_TIMEOUT,
                TimerKey::CaptureStreamIdle(session_id),
            );
            if !self.captures.set_stream_idle_timer(session_id, timer) {
                self.cancel_timer(timer);
            }
        }
    }

    /// Cleans up all capture and foreign toplevel state held by `client_id`.
    pub(crate) fn forget_client_captures(&mut self, client_id: ClientId) {
        self.shares.recordings_mut().client_gone(client_id);
        let windows = self.captures.active_window_sessions_of(client_id);
        let (timers, redraw_sources) = self.captures.forget_client(client_id);
        for timer in timers {
            self.cancel_timer(timer);
        }
        for surface in windows {
            self.deactivate_offscreen_window_if_inactive(surface);
        }
        if redraw_sources
            .into_iter()
            .any(|source| self.capture_source_outline_visible(source))
        {
            self.queue_redraw_all();
        }
    }

    pub(super) fn send_session_constraints(&mut self, client_id: ClientId, object: u32, width: u32, height: u32) {
        let dmabuf = self
            .capture_dmabuf_constraints()
            .map(|(device, formats)| (device.to_ne_bytes().to_vec(), formats.to_vec()));
        if let Some(client) = self.client_mut(client_id) {
            client.send(
                object,
                ext_image_copy_capture_session_v1::Event::BufferSize { width, height },
            );
            client.send(
                object,
                ext_image_copy_capture_session_v1::Event::ShmFormat {
                    format: format::ARGB8888,
                },
            );
            client.send(
                object,
                ext_image_copy_capture_session_v1::Event::ShmFormat {
                    format: format::XRGB8888,
                },
            );
            if let Some((device, formats)) = dmabuf {
                client.send(
                    object,
                    ext_image_copy_capture_session_v1::Event::DmabufDevice { device },
                );
                for (fourcc, modifiers) in formats {
                    let encoded: Vec<u8> = modifiers.into_iter().flat_map(u64::to_ne_bytes).collect();
                    client.send(
                        object,
                        ext_image_copy_capture_session_v1::Event::DmabufFormat {
                            format: fourcc,
                            modifiers: encoded,
                        },
                    );
                }
            }
            client.send(object, ext_image_copy_capture_session_v1::Event::Done);
        }
    }
}
