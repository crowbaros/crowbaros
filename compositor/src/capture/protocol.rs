use std::{borrow::Cow, collections::HashMap};

use fulcrum_wire::{
    NewId,
    protocol::{
        ext_foreign_toplevel_list_v1::{ext_foreign_toplevel_handle_v1, ext_foreign_toplevel_list_v1},
        ext_image_capture_source_v1::{
            ext_foreign_toplevel_image_capture_source_manager_v1, ext_image_capture_source_v1,
            ext_output_image_capture_source_manager_v1,
        },
        ext_image_copy_capture_v1::{
            ext_image_copy_capture_cursor_session_v1, ext_image_copy_capture_frame_v1,
            ext_image_copy_capture_manager_v1, ext_image_copy_capture_session_v1,
        },
        wayland::wl_display,
    },
};

use super::{
    CaptureFrameId, CaptureSessionId, CaptureSourceId, CursorSessionId, MAX_CLIENT_BUFFER_DAMAGE_RECTS,
    ToplevelHandleId, ToplevelListId,
};
use crate::{
    State,
    client::{ObjectKind, ProtocolError},
    geometry::Rect,
    limits::{CLIENT_CAPTURE_SESSIONS, CLIENT_CAPTURE_SOURCES, CLIENT_TOPLEVEL_LISTS},
    model::{
        capture::{CaptureFrame, CaptureSession, CaptureSource, CaptureSourceKind, CursorSession, ForeignToplevelList},
        damage::DamageTracker,
        ids::{ClientId, SurfaceId},
        shares::ShareTarget,
    },
};

impl State {
    /// Whether `thread` may currently see/capture `surface` (desktop unlocked,
    /// non-Agent mapped window, authorized by share/allowance/use/YOLO).
    pub(crate) fn thread_can_see_window(&self, thread: &str, surface: SurfaceId) -> bool {
        // Threads can always see their own windows regardless of shares or lock state (`agent_workspaces.rs`).
        if self.thread_owns_window(thread, surface) {
            return true;
        }
        if self.locked() {
            return false;
        }
        let exists = self
            .windows
            .iter()
            .any(|w| w.surface == surface && !self.is_agent_window(w.surface));
        if !exists {
            return false;
        }
        let disp_ws = self.window_display_and_workspace_for_use(surface);
        self.shares.is_capture_authorized_wayland(
            thread,
            &ShareTarget::Window(surface),
            disp_ws.as_ref().map(|(d, ws)| (d.as_str(), *ws)),
            self.workspace,
        )
    }

    /// Whether `thread` may currently capture output `output_number`.
    pub(crate) fn thread_can_see_output(&self, thread: &str, output_number: u64) -> Option<String> {
        if self.locked() {
            return None;
        }
        let output = self.outputs.iter().find(|o| o.number == output_number)?;
        let target = ShareTarget::Display(output.name.clone());
        // Display shares pinned to a human workspace apply only while that workspace is shown, not during an agent visit.
        if self
            .shares
            .is_capture_authorized_wayland(thread, &target, None, self.workspace_on_output(output_number))
        {
            Some(output.name.clone())
        } else {
            None
        }
    }

    /// Validates per-client limits before binding `ext_foreign_toplevel_list_v1`.
    pub(crate) fn prepare_foreign_toplevel_list(
        &mut self,
        client_id: ClientId,
        object: u32,
    ) -> Result<ToplevelListId, ProtocolError> {
        let held = self
            .captures
            .toplevel_lists
            .values()
            .filter(|l| l.client == client_id)
            .count();
        if held >= CLIENT_TOPLEVEL_LISTS {
            return Err(ProtocolError {
                object,
                code: wl_display::error::NO_MEMORY,
                message: format!("client holds {CLIENT_TOPLEVEL_LISTS} foreign toplevel lists"),
            });
        }
        if self
            .clients
            .get(&client_id)
            .and_then(|c| c.identity.thread_socket())
            .is_none()
        {
            return Err(ProtocolError {
                object,
                code: wl_display::error::INVALID_OBJECT,
                message: "foreign toplevel list requires a thread socket".into(),
            });
        }
        Ok(self.next_resource())
    }

    /// Registers a newly bound `ext_foreign_toplevel_list_v1` and emits initial
    /// handles for every window the thread may see.
    pub(crate) fn finish_foreign_toplevel_list_bound(
        &mut self,
        client_id: ClientId,
        object: u32,
        list_id: ToplevelListId,
    ) {
        let Some(thread_socket) = self.clients.get(&client_id).and_then(|c| c.identity.thread_socket()) else {
            return;
        };
        self.captures.toplevel_lists.insert(
            list_id,
            ForeignToplevelList {
                client: client_id,
                object,
                thread_socket,
                stopped: false,
                handles: HashMap::new(),
            },
        );
        self.captures.force_reconcile = true;
        let windows_meta = self.collect_visible_window_meta();
        self.reconcile_toplevel_list(list_id, &windows_meta);
    }

    pub(crate) fn foreign_toplevel_list_request(
        &mut self,
        list_id: ToplevelListId,
        request: ext_foreign_toplevel_list_v1::Request,
    ) {
        match request {
            ext_foreign_toplevel_list_v1::Request::Stop => {
                if let Some(list) = self.captures.toplevel_lists.get_mut(&list_id)
                    && !list.stopped
                {
                    list.stopped = true;
                    let (client_id, object) = (list.client, list.object);
                    if let Some(client) = self.clients.get_mut(&client_id) {
                        client.send(object, ext_foreign_toplevel_list_v1::Event::Finished);
                    }
                }
            }
            ext_foreign_toplevel_list_v1::Request::Destroy => {
                self.captures.toplevel_lists.remove(&list_id);
            }
        }
    }

    pub(crate) fn foreign_toplevel_handle_request(
        &mut self,
        handle_id: ToplevelHandleId,
        request: ext_foreign_toplevel_handle_v1::Request,
    ) {
        match request {
            ext_foreign_toplevel_handle_v1::Request::Destroy => {
                self.forget_toplevel_handle(handle_id);
            }
        }
    }

    pub(crate) fn output_capture_source_manager_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        request: ext_output_image_capture_source_manager_v1::Request,
    ) -> Result<(), ProtocolError> {
        match request {
            ext_output_image_capture_source_manager_v1::Request::CreateSource { source, output } => {
                let output_number = match self
                    .clients
                    .get(&client_id)
                    .and_then(|c| c.objects.get(&output.0))
                    .map(|o| &o.kind)
                {
                    Some(ObjectKind::Output(number)) => *number,
                    _ => {
                        return Err(ProtocolError {
                            object,
                            code: wl_display::error::INVALID_OBJECT,
                            message: format!("object {} is not a wl_output", output.0),
                        });
                    }
                };
                self.create_capture_source(client_id, object, source, CaptureSourceKind::Output(output_number))
            }
            ext_output_image_capture_source_manager_v1::Request::Destroy => Ok(()),
        }
    }

    pub(crate) fn toplevel_capture_source_manager_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        request: ext_foreign_toplevel_image_capture_source_manager_v1::Request,
    ) -> Result<(), ProtocolError> {
        match request {
            ext_foreign_toplevel_image_capture_source_manager_v1::Request::CreateSource {
                source,
                toplevel_handle,
            } => {
                let handle_id = match self
                    .clients
                    .get(&client_id)
                    .and_then(|c| c.objects.get(&toplevel_handle.0))
                    .map(|o| &o.kind)
                {
                    Some(ObjectKind::ForeignToplevelHandle(id)) => *id,
                    _ => {
                        return Err(ProtocolError {
                            object,
                            code: wl_display::error::INVALID_OBJECT,
                            message: format!("object {} is not an ext_foreign_toplevel_handle_v1", toplevel_handle.0),
                        });
                    }
                };
                let kind = match self.captures.toplevel_handles.get(&handle_id) {
                    Some(handle) if !handle.closed => CaptureSourceKind::Window(handle.surface),
                    _ => CaptureSourceKind::Closed,
                };
                self.create_capture_source(client_id, object, source, kind)
            }
            ext_foreign_toplevel_image_capture_source_manager_v1::Request::Destroy => Ok(()),
        }
    }

    fn create_capture_source(
        &mut self,
        client_id: ClientId,
        object: u32,
        new_id: NewId,
        kind: CaptureSourceKind,
    ) -> Result<(), ProtocolError> {
        let held = self.captures.sources.values().filter(|s| s.client == client_id).count();
        if held >= CLIENT_CAPTURE_SOURCES {
            return Err(ProtocolError {
                object,
                code: wl_display::error::NO_MEMORY,
                message: format!("client holds {CLIENT_CAPTURE_SOURCES} capture sources"),
            });
        }
        let source_id = self.next_resource();
        let client = self.dispatching_client(client_id);
        client.create(
            new_id,
            Cow::Borrowed(ext_image_capture_source_v1::NAME),
            Some(&ext_image_capture_source_v1::INFO),
            1,
            ObjectKind::CaptureSource(source_id),
        )?;
        self.captures.sources.insert(
            source_id,
            CaptureSource {
                client: client_id,
                kind,
            },
        );
        Ok(())
    }

    pub(crate) fn capture_source_request(
        &mut self,
        source_id: CaptureSourceId,
        request: ext_image_capture_source_v1::Request,
    ) {
        match request {
            ext_image_capture_source_v1::Request::Destroy => {
                self.captures.sources.remove(&source_id);
            }
        }
    }

    pub(crate) fn copy_capture_manager_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        request: ext_image_copy_capture_manager_v1::Request,
    ) -> Result<(), ProtocolError> {
        match request {
            ext_image_copy_capture_manager_v1::Request::CreateSession {
                session,
                source,
                options,
            } => {
                if options & !ext_image_copy_capture_manager_v1::options::PAINT_CURSORS != 0 {
                    return Err(ProtocolError {
                        object,
                        code: ext_image_copy_capture_manager_v1::error::INVALID_OPTION,
                        message: format!("invalid capture options {options:#x}"),
                    });
                }
                let held = self
                    .captures
                    .sessions
                    .values()
                    .filter(|s| s.client == client_id)
                    .count();
                if held >= CLIENT_CAPTURE_SESSIONS {
                    return Err(ProtocolError {
                        object,
                        code: wl_display::error::NO_MEMORY,
                        message: format!("client holds {CLIENT_CAPTURE_SESSIONS} capture sessions"),
                    });
                }
                let source_id = match self
                    .clients
                    .get(&client_id)
                    .and_then(|c| c.objects.get(&source.0))
                    .map(|o| &o.kind)
                {
                    Some(ObjectKind::CaptureSource(id)) => *id,
                    _ => {
                        return Err(ProtocolError {
                            object,
                            code: wl_display::error::INVALID_OBJECT,
                            message: format!("object {} is not an ext_image_capture_source_v1", source.0),
                        });
                    }
                };
                let source_kind = self
                    .captures
                    .sources
                    .get(&source_id)
                    .map_or(CaptureSourceKind::Closed, |s| s.kind);
                let Some(thread_socket) = self.clients.get(&client_id).and_then(|c| c.identity.thread_socket()) else {
                    return Err(ProtocolError {
                        object,
                        code: wl_display::error::INVALID_OBJECT,
                        message: "capture session requires a thread socket".into(),
                    });
                };
                let paint_cursors = (options & ext_image_copy_capture_manager_v1::options::PAINT_CURSORS) != 0;
                let session_id = self.next_resource();
                let client = self.dispatching_client(client_id);
                client.create(
                    session,
                    Cow::Borrowed(ext_image_copy_capture_session_v1::NAME),
                    Some(&ext_image_copy_capture_session_v1::INFO),
                    1,
                    ObjectKind::CaptureSession(session_id),
                )?;
                let initial_size = self.capture_source_size(thread_socket, source_kind);
                let stopped = initial_size.is_none();
                self.captures.sessions.insert(
                    session_id,
                    CaptureSession {
                        client: client_id,
                        object: session.0,
                        thread_socket,
                        source: source_kind,
                        paint_cursors,
                        last_size: initial_size,
                        stopped,
                        session_alive: true,
                        active_frame: None,
                        has_captured_first: false,
                        last_capture_at: None,
                        last_captured_buffer: None,
                        pending_frame: None,
                        pace_timer: None,
                        is_stream: false,
                        stream_park_timer: None,
                        stream_idle_timer: None,
                        damage: DamageTracker::default(),
                    },
                );
                self.captures.force_reconcile = true;
                if let Some((w, h)) = initial_size {
                    self.send_session_constraints(client_id, session.0, w as u32, h as u32);
                } else if let Some(client) = self.clients.get_mut(&client_id) {
                    client.send(session.0, ext_image_copy_capture_session_v1::Event::Stopped);
                }
                Ok(())
            }
            ext_image_copy_capture_manager_v1::Request::CreatePointerCursorSession {
                session,
                source,
                pointer,
            } => {
                let valid_source = self
                    .clients
                    .get(&client_id)
                    .and_then(|c| c.objects.get(&source.0))
                    .is_some_and(|o| matches!(o.kind, ObjectKind::CaptureSource(_)));
                if !valid_source {
                    return Err(ProtocolError {
                        object,
                        code: wl_display::error::INVALID_OBJECT,
                        message: format!("object {} is not an ext_image_capture_source_v1", source.0),
                    });
                }
                let valid_pointer = self
                    .clients
                    .get(&client_id)
                    .and_then(|c| c.objects.get(&pointer.0))
                    .is_some_and(|o| matches!(o.kind, ObjectKind::Pointer));
                if !valid_pointer {
                    return Err(ProtocolError {
                        object,
                        code: wl_display::error::INVALID_OBJECT,
                        message: format!("object {} is not a wl_pointer", pointer.0),
                    });
                }
                let held = self
                    .captures
                    .cursor_sessions
                    .values()
                    .filter(|s| s.client == client_id)
                    .count();
                if held >= CLIENT_CAPTURE_SESSIONS {
                    return Err(ProtocolError {
                        object,
                        code: wl_display::error::NO_MEMORY,
                        message: format!("client holds {CLIENT_CAPTURE_SESSIONS} cursor capture sessions"),
                    });
                }
                let cursor_id = self.next_resource();
                let client = self.dispatching_client(client_id);
                client.create(
                    session,
                    Cow::Borrowed(ext_image_copy_capture_cursor_session_v1::NAME),
                    Some(&ext_image_copy_capture_cursor_session_v1::INFO),
                    1,
                    ObjectKind::CaptureCursorSession(cursor_id),
                )?;
                self.captures.cursor_sessions.insert(
                    cursor_id,
                    CursorSession {
                        client: client_id,
                        inner_created: false,
                    },
                );
                Ok(())
            }
            ext_image_copy_capture_manager_v1::Request::Destroy => Ok(()),
        }
    }

    pub(crate) fn copy_capture_cursor_session_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        cursor_id: CursorSessionId,
        request: ext_image_copy_capture_cursor_session_v1::Request,
    ) -> Result<(), ProtocolError> {
        match request {
            ext_image_copy_capture_cursor_session_v1::Request::GetCaptureSession { session } => {
                let held = self
                    .captures
                    .sessions
                    .values()
                    .filter(|s| s.client == client_id)
                    .count();
                if held >= CLIENT_CAPTURE_SESSIONS {
                    return Err(ProtocolError {
                        object,
                        code: wl_display::error::NO_MEMORY,
                        message: format!("client holds {CLIENT_CAPTURE_SESSIONS} capture sessions"),
                    });
                }
                let Some(cursor) = self.captures.cursor_sessions.get_mut(&cursor_id) else {
                    return Ok(());
                };
                if cursor.inner_created {
                    return Err(ProtocolError {
                        object,
                        code: ext_image_copy_capture_cursor_session_v1::error::DUPLICATE_SESSION,
                        message: "get_capture_session already called on cursor session".into(),
                    });
                }
                cursor.inner_created = true;
                let Some(thread_socket) = self.clients.get(&client_id).and_then(|c| c.identity.thread_socket()) else {
                    return Ok(());
                };
                let session_id = self.next_resource();
                let client = self.dispatching_client(client_id);
                client.create(
                    session,
                    Cow::Borrowed(ext_image_copy_capture_session_v1::NAME),
                    Some(&ext_image_copy_capture_session_v1::INFO),
                    1,
                    ObjectKind::CaptureSession(session_id),
                )?;
                self.captures.sessions.insert(
                    session_id,
                    CaptureSession {
                        client: client_id,
                        object: session.0,
                        thread_socket,
                        source: CaptureSourceKind::Closed,
                        paint_cursors: false,
                        last_size: None,
                        stopped: true,
                        session_alive: true,
                        active_frame: None,
                        has_captured_first: false,
                        last_capture_at: None,
                        last_captured_buffer: None,
                        pending_frame: None,
                        pace_timer: None,
                        is_stream: false,
                        stream_park_timer: None,
                        stream_idle_timer: None,
                        damage: DamageTracker::default(),
                    },
                );
                if let Some(client) = self.clients.get_mut(&client_id) {
                    client.send(session.0, ext_image_copy_capture_session_v1::Event::Stopped);
                }
                Ok(())
            }
            ext_image_copy_capture_cursor_session_v1::Request::Destroy => {
                self.captures.cursor_sessions.remove(&cursor_id);
                Ok(())
            }
        }
    }

    pub(crate) fn copy_capture_session_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        session_id: CaptureSessionId,
        request: ext_image_copy_capture_session_v1::Request,
    ) -> Result<(), ProtocolError> {
        match request {
            ext_image_copy_capture_session_v1::Request::CreateFrame { frame } => {
                let Some(session) = self.captures.sessions.get(&session_id) else {
                    return Ok(());
                };
                if session.active_frame.is_some() {
                    return Err(ProtocolError {
                        object,
                        code: ext_image_copy_capture_session_v1::error::DUPLICATE_FRAME,
                        message: "create_frame sent before destroying previous frame".into(),
                    });
                }
                let frame_id = self.next_resource();
                let client = self.dispatching_client(client_id);
                client.create(
                    frame,
                    Cow::Borrowed(ext_image_copy_capture_frame_v1::NAME),
                    Some(&ext_image_copy_capture_frame_v1::INFO),
                    1,
                    ObjectKind::CaptureFrame(frame_id),
                )?;
                if let Some(session) = self.captures.sessions.get_mut(&session_id) {
                    session.active_frame = Some(frame_id);
                }
                self.captures.frames.insert(
                    frame_id,
                    CaptureFrame {
                        client: client_id,
                        session_id,
                        buffer: None,
                        buffer_damage: Vec::new(),
                        captured: false,
                    },
                );
                Ok(())
            }
            ext_image_copy_capture_session_v1::Request::Destroy => {
                self.forget_capture_session_object(session_id);
                Ok(())
            }
        }
    }

    pub(crate) fn copy_capture_frame_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        frame_id: CaptureFrameId,
        request: ext_image_copy_capture_frame_v1::Request,
    ) -> Result<(), ProtocolError> {
        match request {
            ext_image_copy_capture_frame_v1::Request::Destroy => {
                self.forget_capture_frame(frame_id);
                Ok(())
            }
            ext_image_copy_capture_frame_v1::Request::AttachBuffer { buffer } => {
                let captured = self.captures.frames.get(&frame_id).is_some_and(|f| f.captured);
                if captured {
                    return Err(ProtocolError {
                        object,
                        code: ext_image_copy_capture_frame_v1::error::ALREADY_CAPTURED,
                        message: "attach_buffer sent after capture".into(),
                    });
                }
                let buffer_id = match self
                    .clients
                    .get(&client_id)
                    .and_then(|c| c.objects.get(&buffer.0))
                    .map(|o| &o.kind)
                {
                    Some(ObjectKind::Buffer(id)) => *id,
                    _ => {
                        return Err(ProtocolError {
                            object,
                            code: wl_display::error::INVALID_OBJECT,
                            message: format!("object {} is not a wl_buffer", buffer.0),
                        });
                    }
                };
                if let Some(frame) = self.captures.frames.get_mut(&frame_id) {
                    frame.buffer = Some(buffer_id);
                }
                Ok(())
            }
            ext_image_copy_capture_frame_v1::Request::DamageBuffer { x, y, width, height } => {
                let captured = self.captures.frames.get(&frame_id).is_some_and(|f| f.captured);
                if captured {
                    return Err(ProtocolError {
                        object,
                        code: ext_image_copy_capture_frame_v1::error::ALREADY_CAPTURED,
                        message: "damage_buffer sent after capture".into(),
                    });
                }
                if x < 0 || y < 0 || width <= 0 || height <= 0 {
                    return Err(ProtocolError {
                        object,
                        code: ext_image_copy_capture_frame_v1::error::INVALID_BUFFER_DAMAGE,
                        message: format!("invalid buffer damage ({x}, {y}, {width}x{height})"),
                    });
                }
                if let Some(frame) = self.captures.frames.get_mut(&frame_id) {
                    let rect = Rect::new(x, y, width, height);
                    if frame.buffer_damage.len() >= MAX_CLIENT_BUFFER_DAMAGE_RECTS {
                        let merged = frame.buffer_damage.iter().fold(rect, |acc, r| acc.union(r));
                        frame.buffer_damage.clear();
                        frame.buffer_damage.push(merged);
                    } else {
                        frame.buffer_damage.push(rect);
                    }
                }
                Ok(())
            }
            ext_image_copy_capture_frame_v1::Request::Capture => {
                let Some((session_id, buffer_id, already)) = self
                    .captures
                    .frames
                    .get(&frame_id)
                    .map(|f| (f.session_id, f.buffer, f.captured))
                else {
                    return Ok(());
                };
                if already {
                    return Err(ProtocolError {
                        object,
                        code: ext_image_copy_capture_frame_v1::error::ALREADY_CAPTURED,
                        message: "capture request already sent".into(),
                    });
                }
                let Some(buffer_id) = buffer_id else {
                    return Err(ProtocolError {
                        object,
                        code: ext_image_copy_capture_frame_v1::error::NO_BUFFER,
                        message: "capture sent without attach_buffer".into(),
                    });
                };
                if let Some(frame) = self.captures.frames.get_mut(&frame_id) {
                    frame.captured = true;
                }
                self.execute_capture_frame(client_id, object, session_id, buffer_id, false);
                Ok(())
            }
        }
    }
}
