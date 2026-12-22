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
    identity::CaptureOwner,
    limits::{CLIENT_CAPTURE_SESSIONS, CLIENT_CAPTURE_SOURCES, CLIENT_TOPLEVEL_LISTS},
    model::{
        capture::{CaptureFrame, CaptureSession, CaptureSource, CaptureSourceKind, CursorSession, ForeignToplevelList},
        damage::DamageTracker,
        ids::ClientId,
    },
};

impl State {
    /// Validates per-client limits before binding `ext_foreign_toplevel_list_v1`.
    pub(crate) fn prepare_foreign_toplevel_list(
        &mut self,
        client_id: ClientId,
        object: u32,
    ) -> Result<ToplevelListId, ProtocolError> {
        if self.captures.toplevel_list_count_for(client_id) >= CLIENT_TOPLEVEL_LISTS {
            return Err(ProtocolError {
                object,
                code: wl_display::error::NO_MEMORY,
                message: format!("client holds {CLIENT_TOPLEVEL_LISTS} foreign toplevel lists"),
            });
        }
        if self
            .client(client_id)
            .and_then(|c| c.identity.capture_owner())
            .is_none()
        {
            return Err(ProtocolError {
                object,
                code: wl_display::error::INVALID_OBJECT,
                message: "foreign toplevel list requires a thread's socket or the recorder's".into(),
            });
        }
        Ok(self.next_resource())
    }

    /// Registers a newly bound `ext_foreign_toplevel_list_v1` and emits initial
    /// handles for every window its owner may see.
    pub(crate) fn finish_foreign_toplevel_list_bound(
        &mut self,
        client_id: ClientId,
        object: u32,
        list_id: ToplevelListId,
    ) {
        let Some(owner) = self.client(client_id).and_then(|c| c.identity.capture_owner()) else {
            return;
        };
        self.captures.insert_toplevel_list(
            list_id,
            ForeignToplevelList {
                client: client_id,
                object,
                owner,
                stopped: false,
                handles: HashMap::new(),
            },
        );
        self.captures.request_reconcile();
        let windows_meta = self.collect_window_meta();
        self.reconcile_toplevel_list(list_id, &windows_meta);
    }

    pub(crate) fn foreign_toplevel_list_request(
        &mut self,
        list_id: ToplevelListId,
        request: ext_foreign_toplevel_list_v1::Request,
    ) {
        match request {
            ext_foreign_toplevel_list_v1::Request::Stop => {
                if let Some((client_id, object)) = self.captures.stop_toplevel_list(list_id)
                    && let Some(client) = self.client_mut(client_id)
                {
                    client.send(object, ext_foreign_toplevel_list_v1::Event::Finished);
                }
            }
            ext_foreign_toplevel_list_v1::Request::Destroy => {
                self.captures.forget_toplevel_list(list_id);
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
                    .client(client_id)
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
                self.create_capture_source(
                    client_id,
                    object,
                    source,
                    CaptureSourceKind::Output(output_number),
                    None,
                )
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
                    .client(client_id)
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
                let kind = self.captures.toplevel_handle_source_kind(handle_id);
                self.create_capture_source(client_id, object, source, kind, None)
            }
            ext_foreign_toplevel_image_capture_source_manager_v1::Request::Destroy => Ok(()),
        }
    }

    pub(super) fn create_capture_source(
        &mut self,
        client_id: ClientId,
        object: u32,
        new_id: NewId,
        kind: CaptureSourceKind,
        recording: Option<u64>,
    ) -> Result<(), ProtocolError> {
        if self.captures.source_count_for(client_id) >= CLIENT_CAPTURE_SOURCES {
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
        self.captures.insert_source(
            source_id,
            CaptureSource {
                client: client_id,
                kind,
                recording,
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
                self.captures.forget_source(source_id);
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
                if self.captures.session_count_for(client_id) >= CLIENT_CAPTURE_SESSIONS {
                    return Err(ProtocolError {
                        object,
                        code: wl_display::error::NO_MEMORY,
                        message: format!("client holds {CLIENT_CAPTURE_SESSIONS} capture sessions"),
                    });
                }
                let source_id = match self
                    .client(client_id)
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
                let source_kind = self.captures.source_kind(source_id);
                let Some(owner) = self.client(client_id).and_then(|c| c.identity.capture_owner()) else {
                    return Err(ProtocolError {
                        object,
                        code: wl_display::error::INVALID_OBJECT,
                        message: "capture session requires a thread's socket or the recorder's".into(),
                    });
                };
                let recording = self.captures.source_recording(source_id);
                if recording.is_some() {
                    self.reconcile_thread_recordings();
                }
                let owner = recording.map_or(owner, CaptureOwner::ThreadRecording);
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
                let initial_size = self.capture_source_size(owner, source_kind);
                let stopped = initial_size.is_none();
                self.captures.insert_session(
                    session_id,
                    CaptureSession {
                        client: client_id,
                        object: session.0,
                        owner,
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
                self.captures.request_reconcile();
                if matches!(owner, CaptureOwner::ThreadRecording(_)) && !stopped {
                    self.queue_redraw_all();
                }
                if let Some((w, h)) = initial_size {
                    if let CaptureSourceKind::Window(surface) = source_kind {
                        self.activate_offscreen_window(surface);
                    }
                    self.send_session_constraints(client_id, session.0, w as u32, h as u32);
                } else if let Some(client) = self.client_mut(client_id) {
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
                    .client(client_id)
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
                    .client(client_id)
                    .and_then(|c| c.objects.get(&pointer.0))
                    .is_some_and(|o| matches!(o.kind, ObjectKind::Pointer));
                if !valid_pointer {
                    return Err(ProtocolError {
                        object,
                        code: wl_display::error::INVALID_OBJECT,
                        message: format!("object {} is not a wl_pointer", pointer.0),
                    });
                }
                if self.captures.cursor_session_count_for(client_id) >= CLIENT_CAPTURE_SESSIONS {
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
                self.captures.insert_cursor_session(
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
                if self.captures.session_count_for(client_id) >= CLIENT_CAPTURE_SESSIONS {
                    return Err(ProtocolError {
                        object,
                        code: wl_display::error::NO_MEMORY,
                        message: format!("client holds {CLIENT_CAPTURE_SESSIONS} capture sessions"),
                    });
                }
                match self.captures.claim_cursor_inner_session(cursor_id) {
                    None => return Ok(()),
                    Some(false) => {
                        return Err(ProtocolError {
                            object,
                            code: ext_image_copy_capture_cursor_session_v1::error::DUPLICATE_SESSION,
                            message: "get_capture_session already called on cursor session".into(),
                        });
                    }
                    Some(true) => {}
                }
                let Some(owner) = self.client(client_id).and_then(|c| c.identity.capture_owner()) else {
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
                self.captures.insert_session(
                    session_id,
                    CaptureSession {
                        client: client_id,
                        object: session.0,
                        owner,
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
                if let Some(client) = self.client_mut(client_id) {
                    client.send(session.0, ext_image_copy_capture_session_v1::Event::Stopped);
                }
                Ok(())
            }
            ext_image_copy_capture_cursor_session_v1::Request::Destroy => {
                self.captures.forget_cursor_session(cursor_id);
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
                let Some(session) = self.captures.session(session_id) else {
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
                self.captures.create_frame(
                    session_id,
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
                let captured = self.captures.frame(frame_id).is_some_and(|f| f.captured);
                if captured {
                    return Err(ProtocolError {
                        object,
                        code: ext_image_copy_capture_frame_v1::error::ALREADY_CAPTURED,
                        message: "attach_buffer sent after capture".into(),
                    });
                }
                let buffer_id = match self
                    .client(client_id)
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
                self.captures.attach_frame_buffer(frame_id, buffer_id);
                Ok(())
            }
            ext_image_copy_capture_frame_v1::Request::DamageBuffer { x, y, width, height } => {
                let captured = self.captures.frame(frame_id).is_some_and(|f| f.captured);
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
                self.captures.add_frame_buffer_damage(
                    frame_id,
                    Rect::new(x, y, width, height),
                    MAX_CLIENT_BUFFER_DAMAGE_RECTS,
                );
                Ok(())
            }
            ext_image_copy_capture_frame_v1::Request::Capture => {
                let Some((session_id, buffer_id, already)) = self
                    .captures
                    .frame(frame_id)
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
                self.captures.mark_frame_captured(frame_id);
                self.execute_capture_frame(client_id, object, session_id, buffer_id, false);
                Ok(())
            }
        }
    }
}
