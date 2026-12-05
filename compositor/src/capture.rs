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
    borrow::Cow,
    collections::HashMap,
    hash::{Hash, Hasher},
    time::{Duration, Instant},
};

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
        wayland::{wl_display, wl_output},
    },
};

use crate::{
    State,
    client::{ClientId, ObjectKind, ProtocolError},
    control::window_id,
    damage::{DamageTracker, simplify},
    event_loop::{TimerId, TimerKey},
    geometry::Rect,
    image::format,
    json::quote,
    limits::{CLIENT_CAPTURE_SESSIONS, CLIENT_CAPTURE_SOURCES, CLIENT_TOPLEVEL_LISTS},
    log,
    shares::{CaptureOutlineTarget, ShareTarget},
    shm::{BufferId, CaptureBufferKind},
    surface::SurfaceId,
};

pub(crate) const FOREIGN_TOPLEVEL_LIST_VERSION: u32 = 1;
pub(crate) const CAPTURE_SOURCE_MANAGER_VERSION: u32 = 1;
pub(crate) const COPY_CAPTURE_MANAGER_VERSION: u32 = 1;
/// Default pacing interval (60 Hz) when a source has no known display refresh.
const DEFAULT_CAPTURE_PACE: Duration = Duration::from_micros(16_667);
/// How long a parked frame after frame 1 must wait for a source change before
/// the session counts as a live stream. Keeps Lever's synchronous unchanged
/// probe (`capture` + `wl_display.sync` + `destroy`) from triggering a stream.
pub const STREAM_PARK_GRACE: Duration = Duration::from_millis(100);
/// Cadence window for promoting a second+ frame to a stream, and idle grace
/// before a stream with no waiting frame stops counting as a stream.
pub const STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(2);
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

impl State {
    /// Whether `thread` may currently see/capture `surface` (desktop unlocked,
    /// non-Agent mapped window, authorized by share/allowance/use/YOLO).
    pub(crate) fn thread_can_see_window(&self, thread: &str, surface: SurfaceId) -> bool {
        // The thread that opened a window sees it with no share, while the
        // desktop is locked too (`agent_workspaces.rs`).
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
        // A share pinned to one of the person's workspaces covers the display
        // while it shows that one, and not while it shows an Agent's
        // workspace the person is visiting there.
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
    ) -> Result<(), ProtocolError> {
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
                Ok(())
            }
            ext_foreign_toplevel_list_v1::Request::Destroy => {
                self.captures.toplevel_lists.remove(&list_id);
                Ok(())
            }
        }
    }

    pub(crate) fn foreign_toplevel_handle_request(
        &mut self,
        handle_id: ToplevelHandleId,
        request: ext_foreign_toplevel_handle_v1::Request,
    ) -> Result<(), ProtocolError> {
        match request {
            ext_foreign_toplevel_handle_v1::Request::Destroy => {
                self.forget_toplevel_handle(handle_id);
                Ok(())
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
        let client = self.clients.get_mut(&client_id).expect("client dispatching");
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
    ) -> Result<(), ProtocolError> {
        match request {
            ext_image_capture_source_v1::Request::Destroy => {
                self.captures.sources.remove(&source_id);
                Ok(())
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
                let client = self.clients.get_mut(&client_id).expect("client dispatching");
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
                let client = self.clients.get_mut(&client_id).expect("client dispatching");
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
                let client = self.clients.get_mut(&client_id).expect("client dispatching");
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
                let client = self.clients.get_mut(&client_id).expect("client dispatching");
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

    fn capture_pacing_interval(&self, source: CaptureSourceKind) -> Duration {
        let refresh_mhz = match source {
            CaptureSourceKind::Output(number) => self
                .outputs
                .iter()
                .find(|o| o.number == number)
                .map(|o| o.refresh)
                .unwrap_or(0),
            CaptureSourceKind::Window(surface) => self
                .window_display_and_workspace_for_use(surface)
                .and_then(|(name, _)| self.outputs.iter().find(|o| o.name == name).map(|o| o.refresh))
                .unwrap_or(0),
            CaptureSourceKind::Closed => 0,
        };
        if refresh_mhz > 0 {
            Duration::from_nanos(1_000_000_000_000 / refresh_mhz as u64)
        } else {
            DEFAULT_CAPTURE_PACE
        }
    }

    /// Whether a session's timer handler is running for a timer the session
    /// has since replaced: the timer it holds now is still set. A turn takes
    /// the timers that ran out before it reads its clients, so a request
    /// read in the same turn can replace one that is already on its way.
    fn capture_timer_was_replaced(&self, held: Option<TimerId>) -> bool {
        held.is_some_and(|timer| self.event_loop.timer_is_set(timer))
    }

    pub(crate) fn capture_pace_timer(&mut self, session_id: CaptureSessionId) {
        let held = self.captures.sessions.get(&session_id).and_then(|s| s.pace_timer);
        if self.capture_timer_was_replaced(held) {
            return;
        }
        let pending = self.captures.sessions.get_mut(&session_id).and_then(|s| {
            s.pace_timer = None;
            s.pending_frame
                .map(|(frame_object, buffer_id)| (s.client, frame_object, buffer_id))
        });
        if let Some((client_id, frame_object, buffer_id)) = pending {
            self.execute_capture_frame(client_id, frame_object, session_id, buffer_id, true);
        }
    }

    /// Promotes a session to a live stream once a parked frame after frame 1
    /// has waited past [`STREAM_PARK_GRACE`], distinguishing real watchers
    /// from Lever's synchronous unchanged probe.
    pub(crate) fn capture_stream_promote_timer(&mut self, session_id: CaptureSessionId) {
        let held = self
            .captures
            .sessions
            .get(&session_id)
            .and_then(|s| s.stream_park_timer);
        if self.capture_timer_was_replaced(held) {
            return;
        }
        let mut cancel_idle = None;
        let mut promoted_source = None;
        if let Some(session) = self.captures.sessions.get_mut(&session_id) {
            session.stream_park_timer = None;
            if session.session_alive && !session.stopped && session.pending_frame.is_some() && !session.is_stream {
                session.is_stream = true;
                cancel_idle = session.stream_idle_timer.take();
                promoted_source = Some(session.source);
            }
        }
        if let Some(timer) = cancel_idle {
            self.event_loop.cancel_timer(timer);
        }
        if let Some(source) = promoted_source {
            if let Some(target) = self.capture_source_outline_target(source) {
                self.clear_transient_capture_outline(&target);
            }
            if self.capture_source_outline_visible(source) {
                self.queue_redraw_all();
            }
        }
    }

    /// Ends a session's stream state after [`STREAM_IDLE_TIMEOUT`] with no
    /// waiting frame. A frame that completes in the turn this timer runs out
    /// has set a new one, and the stream lasts until that one runs out.
    pub(crate) fn capture_stream_idle_timer(&mut self, session_id: CaptureSessionId) {
        let held = self
            .captures
            .sessions
            .get(&session_id)
            .and_then(|s| s.stream_idle_timer);
        if self.capture_timer_was_replaced(held) {
            return;
        }
        let mut cleared_source = None;
        if let Some(session) = self.captures.sessions.get_mut(&session_id) {
            session.stream_idle_timer = None;
            if session.is_stream && session.pending_frame.is_none() {
                session.is_stream = false;
                cleared_source = Some(session.source);
            }
        }
        if let Some(source) = cleared_source
            && self.capture_source_outline_visible(source)
        {
            self.queue_redraw_all();
        }
    }

    fn execute_capture_frame(
        &mut self,
        client_id: ClientId,
        frame_object: u32,
        session_id: CaptureSessionId,
        buffer_id: BufferId,
        from_pending: bool,
    ) {
        let fail_frame = |state: &mut State, reason: u32| {
            let mut cancel_pace = None;
            let mut cancel_park = None;
            let mut arm_idle = false;
            if let Some(session) = state.captures.sessions.get_mut(&session_id) {
                session.pending_frame = None;
                cancel_pace = session.pace_timer.take();
                cancel_park = session.stream_park_timer.take();
                if session.is_stream && session.session_alive && !session.stopped && session.stream_idle_timer.is_none()
                {
                    arm_idle = true;
                }
            }
            if let Some(timer) = cancel_pace {
                state.event_loop.cancel_timer(timer);
            }
            if let Some(timer) = cancel_park {
                state.event_loop.cancel_timer(timer);
            }
            if arm_idle {
                let timer = state.event_loop.set_timer(
                    Instant::now() + STREAM_IDLE_TIMEOUT,
                    TimerKey::CaptureStreamIdle(session_id),
                );
                if let Some(session) = state.captures.sessions.get_mut(&session_id) {
                    session.stream_idle_timer = Some(timer);
                } else {
                    state.event_loop.cancel_timer(timer);
                }
            }
            if let Some(client) = state.clients.get_mut(&client_id) {
                client.send(frame_object, ext_image_copy_capture_frame_v1::Event::Failed { reason });
            }
        };

        if from_pending {
            let still_pending = self
                .captures
                .sessions
                .get(&session_id)
                .is_some_and(|s| s.pending_frame == Some((frame_object, buffer_id)));
            if !still_pending {
                return;
            }
        }

        let Some((
            thread_socket,
            source,
            paint_cursors,
            last_size,
            stopped,
            session_alive,
            has_captured_first,
            last_capture_at,
            last_captured_buffer,
            active_frame,
        )) = self.captures.sessions.get(&session_id).map(|s| {
            (
                s.thread_socket,
                s.source,
                s.paint_cursors,
                s.last_size,
                s.stopped,
                s.session_alive,
                s.has_captured_first,
                s.last_capture_at,
                s.last_captured_buffer,
                s.active_frame,
            )
        })
        else {
            fail_frame(self, ext_image_copy_capture_frame_v1::failure_reason::STOPPED);
            return;
        };

        if stopped {
            fail_frame(self, ext_image_copy_capture_frame_v1::failure_reason::STOPPED);
            return;
        }

        let Some(thread_id) = self.thread_id_for_socket(thread_socket).map(str::to_string) else {
            self.stop_capture_session(session_id);
            if !from_pending {
                fail_frame(self, ext_image_copy_capture_frame_v1::failure_reason::STOPPED);
            }
            return;
        };

        let Some(current_size) = self.capture_source_size(thread_socket, source) else {
            self.stop_capture_session(session_id);
            if !from_pending {
                fail_frame(self, ext_image_copy_capture_frame_v1::failure_reason::STOPPED);
            }
            return;
        };

        if last_size != Some(current_size) {
            let session_obj = self.captures.sessions.get_mut(&session_id).map(|s| {
                s.last_size = Some(current_size);
                s.last_captured_buffer = None;
                (s.session_alive, s.object)
            });
            if let Some((true, session_obj)) = session_obj {
                self.send_session_constraints(client_id, session_obj, current_size.0 as u32, current_size.1 as u32);
            }
            fail_frame(
                self,
                ext_image_copy_capture_frame_v1::failure_reason::BUFFER_CONSTRAINTS,
            );
            return;
        }

        // Verify the attached buffer (SHM or GPU dma-buf) matches the session's constraints.
        let Some(buffer_kind) = self.capture_buffer_kind(buffer_id, current_size) else {
            fail_frame(
                self,
                ext_image_copy_capture_frame_v1::failure_reason::BUFFER_CONSTRAINTS,
            );
            return;
        };

        let scene = match source {
            CaptureSourceKind::Output(number) => self.display_capture_scene_native(number, paint_cursors),
            CaptureSourceKind::Window(surface) => {
                self.window_capture_scene_native(surface, paint_cursors).map(|(s, _)| s)
            }
            CaptureSourceKind::Closed => None,
        };
        let Some(scene) = scene else {
            self.stop_capture_session(session_id);
            if !from_pending {
                fail_frame(self, ext_image_copy_capture_frame_v1::failure_reason::STOPPED);
            }
            return;
        };
        if scene.size != current_size {
            let session_obj = self.captures.sessions.get_mut(&session_id).map(|s| {
                s.last_size = Some(scene.size);
                s.last_captured_buffer = None;
                (s.session_alive, s.object)
            });
            if let Some((true, session_obj)) = session_obj {
                self.send_session_constraints(client_id, session_obj, scene.size.0 as u32, scene.size.1 as u32);
            }
            fail_frame(
                self,
                ext_image_copy_capture_frame_v1::failure_reason::BUFFER_CONSTRAINTS,
            );
            return;
        }

        // After a session's first frame, pace subsequent frames until the
        // source has actually changed and at least one output refresh interval
        // has elapsed (ADR 0047).
        if has_captured_first {
            let changed = self
                .captures
                .sessions
                .get(&session_id)
                .is_none_or(|s| s.damage.changes(self, &scene));
            let now = Instant::now();
            let due = last_capture_at.map(|t| t + self.capture_pacing_interval(source));
            if !changed || due.is_some_and(|d| now < d) {
                let arm_deadline = if changed { due } else { None };
                let mut cancel_pace = None;
                let mut cancel_idle = None;
                let mut arm_park = false;
                let mut arm_pace = None;
                if let Some(session) = self.captures.sessions.get_mut(&session_id) {
                    session.pending_frame = Some((frame_object, buffer_id));
                    if session.is_stream {
                        cancel_idle = session.stream_idle_timer.take();
                    } else if session.session_alive && session.stream_park_timer.is_none() {
                        arm_park = true;
                    }
                    if let Some(deadline) = arm_deadline {
                        if session.pace_timer.is_none() {
                            arm_pace = Some(deadline);
                        }
                    } else {
                        cancel_pace = session.pace_timer.take();
                    }
                }
                if let Some(timer) = cancel_pace {
                    self.event_loop.cancel_timer(timer);
                }
                if let Some(timer) = cancel_idle {
                    self.event_loop.cancel_timer(timer);
                }
                if let Some(deadline) = arm_pace {
                    let timer = self.event_loop.set_timer(deadline, TimerKey::CapturePace(session_id));
                    if let Some(session) = self.captures.sessions.get_mut(&session_id) {
                        session.pace_timer = Some(timer);
                    } else {
                        self.event_loop.cancel_timer(timer);
                    }
                }
                if arm_park {
                    let timer = self
                        .event_loop
                        .set_timer(now + STREAM_PARK_GRACE, TimerKey::CaptureStreamPromote(session_id));
                    if let Some(session) = self.captures.sessions.get_mut(&session_id) {
                        session.stream_park_timer = Some(timer);
                    } else {
                        self.event_loop.cancel_timer(timer);
                    }
                }
                return;
            }
        }

        // Ready to render and fill the client buffer.
        let mut cancel_pace = None;
        let mut cancel_park = None;
        if let Some(session) = self.captures.sessions.get_mut(&session_id) {
            session.pending_frame = None;
            cancel_pace = session.pace_timer.take();
            cancel_park = session.stream_park_timer.take();
        }
        if let Some(timer) = cancel_pace {
            self.event_loop.cancel_timer(timer);
        }
        if let Some(timer) = cancel_park {
            self.event_loop.cancel_timer(timer);
        }

        let frame_buffer_damage = active_frame
            .and_then(|fid| self.captures.frames.get_mut(&fid))
            .map(|f| std::mem::take(&mut f.buffer_damage))
            .unwrap_or_default();

        let damage_rects = match buffer_kind {
            CaptureBufferKind::Shm => {
                let image = match self.render_capture(&scene) {
                    Ok(image) => image,
                    Err(err) => {
                        log::warning!("capture frame render failed: {err}");
                        fail_frame(self, ext_image_copy_capture_frame_v1::failure_reason::UNKNOWN);
                        return;
                    }
                };
                if let Err(err) = self.write_capture_buffer(buffer_id, &image) {
                    log::warning!("capture frame buffer write failed: {err}");
                    fail_frame(
                        self,
                        ext_image_copy_capture_frame_v1::failure_reason::BUFFER_CONSTRAINTS,
                    );
                    return;
                }
                let mut tracker = self
                    .captures
                    .sessions
                    .get_mut(&session_id)
                    .map(|s| std::mem::take(&mut s.damage))
                    .unwrap_or_default();
                let rects = tracker.damage(self, &scene, 1);
                if let Some(session) = self.captures.sessions.get_mut(&session_id) {
                    session.damage = tracker;
                }
                rects
            }
            CaptureBufferKind::Dmabuf => {
                // Validate/acquire the GPU render target BEFORE advancing session damage.
                let target = match self.take_dmabuf_capture_target(buffer_id) {
                    Ok(target) => target,
                    Err(err) => {
                        log::warning!("capture dma-buf target failed: {err}");
                        fail_frame(
                            self,
                            ext_image_copy_capture_frame_v1::failure_reason::BUFFER_CONSTRAINTS,
                        );
                        return;
                    }
                };
                let mut next_tracker = self
                    .captures
                    .sessions
                    .get(&session_id)
                    .map(|s| s.damage.clone())
                    .unwrap_or_default();
                let rects = next_tracker.damage(self, &scene, 1);
                let whole = Rect::new(0, 0, scene.size.0, scene.size.1);
                let draw_damage = if !has_captured_first
                    || (last_captured_buffer != Some(buffer_id) && frame_buffer_damage.is_empty())
                {
                    vec![whole]
                } else {
                    let combined: Vec<Rect> = rects.iter().copied().chain(frame_buffer_damage).collect();
                    let simplified = simplify(combined, whole);
                    if simplified.is_empty() { vec![whole] } else { simplified }
                };
                let draw_result = self.render_capture_to_dmabuf_target(&target, &scene, &draw_damage);
                self.restore_dmabuf_capture_target(buffer_id, target);
                if let Err(err) = draw_result {
                    log::warning!("capture dma-buf draw failed: {err}");
                    fail_frame(self, ext_image_copy_capture_frame_v1::failure_reason::UNKNOWN);
                    return;
                }
                if let Some(session) = self.captures.sessions.get_mut(&session_id) {
                    session.damage = next_tracker;
                }
                rects
            }
        };

        let now = Instant::now();
        let (was_stream, now_stream, old_idle) = if let Some(session) = self.captures.sessions.get_mut(&session_id) {
            let was = session.is_stream;
            let promote_cadence = has_captured_first
                && session_alive
                && last_capture_at.is_some_and(|prev| now.saturating_duration_since(prev) <= STREAM_IDLE_TIMEOUT);
            let now_stream = session_alive && (was || promote_cadence);
            session.has_captured_first = true;
            session.last_capture_at = Some(now);
            session.last_captured_buffer = Some(buffer_id);
            session.is_stream = now_stream;
            let old_idle = session.stream_idle_timer.take();
            (was, now_stream, old_idle)
        } else {
            (false, false, None)
        };
        if let Some(timer) = old_idle {
            self.event_loop.cancel_timer(timer);
        }
        if now_stream {
            let idle_timer = self
                .event_loop
                .set_timer(now + STREAM_IDLE_TIMEOUT, TimerKey::CaptureStreamIdle(session_id));
            if let Some(session) = self.captures.sessions.get_mut(&session_id) {
                session.stream_idle_timer = Some(idle_timer);
            } else {
                self.event_loop.cancel_timer(idle_timer);
            }
            if !was_stream {
                if let Some(target) = self.capture_source_outline_target(source) {
                    self.clear_transient_capture_outline(&target);
                }
                if self.capture_source_outline_visible(source) {
                    self.queue_redraw_all();
                }
            }
        }

        // Side effects: always consume one-shot shares and nudge hidden windows;
        // single captures draw the brief 1.5s outline and emit `share_take`,
        // while live streams hold the standing outline and `active_streams`.
        match source {
            CaptureSourceKind::Window(surface) if self.thread_owns_window(&thread_id, surface) => {
                // A thread's own window takes no share, so nothing is spent
                // and the mark shows no take of the person's. Locked, nothing
                // shows, so no outline is drawn.
                if !now_stream && !self.locked() {
                    self.show_capture_outline(CaptureOutlineTarget::Window(surface));
                }
                if !self.window_is_shown(surface) {
                    self.nudge_offscreen_window_once(surface);
                }
            }
            CaptureSourceKind::Window(surface) => {
                let disp_ws = self.window_display_and_workspace_for_use(surface);
                self.shares.consume_capture_once_wayland(
                    &thread_id,
                    &ShareTarget::Window(surface),
                    disp_ws.as_ref().map(|(d, ws)| (d.as_str(), *ws)),
                    self.workspace,
                );
                if !now_stream {
                    let canonical_id = window_id(surface);
                    self.show_capture_outline(CaptureOutlineTarget::Window(surface));
                    self.emit_share_take(&thread_id, "window", Some(&canonical_id));
                }
                if !self.window_is_shown(surface) {
                    self.nudge_offscreen_window_once(surface);
                }
            }
            CaptureSourceKind::Output(number) => {
                if let Some(name) = self.outputs.iter().find(|o| o.number == number).map(|o| o.name.clone()) {
                    self.shares.consume_capture_once_wayland(
                        &thread_id,
                        &ShareTarget::Display(name.clone()),
                        None,
                        self.workspace_on_output(number),
                    );
                    if !now_stream {
                        self.show_capture_outline(CaptureOutlineTarget::Display(name.clone()));
                        self.emit_share_take(&thread_id, "display", Some(&name));
                    }
                }
            }
            CaptureSourceKind::Closed => {}
        }

        let (tv_sec_hi, tv_sec_lo, tv_nsec) = monotonic_timestamp();
        if let Some(client) = self.clients.get_mut(&client_id) {
            client.send(
                frame_object,
                ext_image_copy_capture_frame_v1::Event::Transform {
                    transform: wl_output::transform::NORMAL,
                },
            );
            for rect in damage_rects {
                client.send(
                    frame_object,
                    ext_image_copy_capture_frame_v1::Event::Damage {
                        x: rect.x,
                        y: rect.y,
                        width: rect.width,
                        height: rect.height,
                    },
                );
            }
            client.send(
                frame_object,
                ext_image_copy_capture_frame_v1::Event::PresentationTime {
                    tv_sec_hi,
                    tv_sec_lo,
                    tv_nsec,
                },
            );
            client.send(frame_object, ext_image_copy_capture_frame_v1::Event::Ready);
        }

        // Reconcile topology immediately in case a one-shot capture share was
        // just consumed. Avoid re-entering parked-frame dispatch recursively.
        self.captures.force_reconcile = true;
        self.reconcile_capture_topology();
    }

    fn send_session_constraints(&mut self, client_id: ClientId, object: u32, width: u32, height: u32) {
        let dmabuf = self
            .capture_dmabuf_constraints()
            .map(|(device, formats)| (device.to_ne_bytes().to_vec(), formats.to_vec()));
        if let Some(client) = self.clients.get_mut(&client_id) {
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

    fn capture_source_outline_target(&self, source: CaptureSourceKind) -> Option<CaptureOutlineTarget> {
        match source {
            CaptureSourceKind::Window(surface) => Some(CaptureOutlineTarget::Window(surface)),
            CaptureSourceKind::Output(number) => self
                .outputs
                .iter()
                .find(|o| o.number == number)
                .map(|o| CaptureOutlineTarget::Display(o.name.clone())),
            CaptureSourceKind::Closed => None,
        }
    }

    fn capture_source_outline_visible(&self, source: CaptureSourceKind) -> bool {
        match source {
            CaptureSourceKind::Output(_) => !self.locked(),
            CaptureSourceKind::Window(surface) => !self.locked() && self.window_is_shown(surface),
            CaptureSourceKind::Closed => false,
        }
    }

    /// Returns whether `session` currently counts as an active capture stream
    /// (holding a standing outline and reporting to the shell's Looking mark).
    ///
    /// A session becomes a stream when either a frame after frame 1 stays
    /// parked waiting for a change past [`STREAM_PARK_GRACE`] (100 ms) or a
    /// subsequent frame completes within [`STREAM_IDLE_TIMEOUT`] (2 s) of the
    /// previous frame, and clears immediately on session close/stop or after
    /// [`STREAM_IDLE_TIMEOUT`] idle with no waiting frame.
    fn session_holds_stream_outline(session: &CaptureSession) -> bool {
        session.session_alive
            && !session.stopped
            && !matches!(session.source, CaptureSourceKind::Closed)
            && session.is_stream
    }

    /// Targets that currently have a live, non-stopped capture stream open
    /// (ADR 0047: a watched window or display keeps its outline while the
    /// stream is open).
    pub(crate) fn open_capture_stream_targets(&self) -> Vec<CaptureOutlineTarget> {
        if self.locked() {
            return Vec::new();
        }
        let mut targets = Vec::new();
        for session in self.captures.sessions.values() {
            if !Self::session_holds_stream_outline(session) {
                continue;
            }
            if let Some(target) = self.capture_source_outline_target(session.source)
                && !targets.contains(&target)
            {
                targets.push(target);
            }
        }
        targets
    }

    /// Deterministic JSON array of currently active capture streams for the
    /// shell's control channel (`shares_changed` / `list_shares`).
    pub(crate) fn active_streams_json(&self) -> String {
        if self.locked() {
            return "[]".to_string();
        }
        let mut entries: Vec<(String, &'static str, String)> = Vec::new();
        for session in self.captures.sessions.values() {
            if !Self::session_holds_stream_outline(session) {
                continue;
            }
            let Some(thread_id) = self.thread_id_for_socket(session.thread_socket) else {
                continue;
            };
            let entry = match session.source {
                CaptureSourceKind::Window(surface) => (thread_id.to_string(), "window", window_id(surface)),
                CaptureSourceKind::Output(number) => {
                    let Some(name) = self.outputs.iter().find(|o| o.number == number).map(|o| o.name.clone()) else {
                        continue;
                    };
                    (thread_id.to_string(), "display", name)
                }
                CaptureSourceKind::Closed => continue,
            };
            entries.push(entry);
        }
        entries.sort();
        entries.dedup();
        if entries.is_empty() {
            return "[]".to_string();
        }
        let mut out = String::from("[");
        for (idx, (thread, kind, target)) in entries.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            out.push_str(&format!(
                r#"{{"thread":{},"kind":{},"target":{}}}"#,
                quote(thread),
                quote(kind),
                quote(target)
            ));
        }
        out.push(']');
        out
    }

    #[doc(hidden)]
    pub fn has_open_capture_stream(&self) -> bool {
        !self.locked() && self.captures.sessions.values().any(Self::session_holds_stream_outline)
    }

    /// Capture render counters `(dmabuf_draws, shm_draws, gpu_readbacks)` for tests.
    #[doc(hidden)]
    pub fn capture_draw_counts(&self) -> (u64, u64, u64) {
        (
            self.captures.dmabuf_draws,
            self.captures.shm_draws,
            self.captures.gpu_readbacks,
        )
    }

    fn stop_capture_session(&mut self, session_id: CaptureSessionId) {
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
    fn capture_source_size(&self, thread_socket: u64, source: CaptureSourceKind) -> Option<(i32, i32)> {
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
        // While the desktop is locked, a thread still lists the windows it
        // opened, and nothing of the person's.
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

        // Advance any parked paced frames whose source committed new pixels.
        // Skip sessions already waiting on their refresh-interval pace timer
        // (`capture_pace_timer` will wake them when due).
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

    fn reconcile_capture_topology(&mut self) {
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

    fn reconcile_toplevel_list(&mut self, list_id: ToplevelListId, windows_meta: &[WindowVisMeta]) {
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

        // 1. Close handles (and drop destroyed-handle tombstones) for windows
        //    no longer visible to this thread.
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

        // 2. Update existing live handles or emit new ones (if list is not
        //    stopped and the client did not already destroy its handle while
        //    this window remained visible).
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
                    // Client destroyed the handle while this surface stayed
                    // visible; per spec do not create a replacement until the
                    // window leaves visibility and returns.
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
