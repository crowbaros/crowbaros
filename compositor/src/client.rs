//! One connected client: its connection, who it is, and its objects.
//!
//! Every client starts with one object, `wl_display` at ID 1. A client makes
//! objects with IDs below [`SERVER_ID_START`], each unused when it is made. An
//! object a client destroys, or one the compositor destroys for it, is
//! confirmed with `wl_display.delete_id`, so the client can use the ID again.
//!
//! A client that breaks the protocol is sent `wl_display.error` and is then
//! disconnected, as libwayland does. Every other client goes on being served.

use std::{borrow::Cow, collections::HashMap, os::unix::net::UnixStream, time::Instant};

use fulcrum_wire::{
    Connection, ConnectionError, Encode, InterfaceInfo, NewId,
    codec::SERVER_ID_START,
    protocol::wayland::{wl_display, wl_registry},
};

use crate::{identity::Identity, log, model::ids::ClientId};

/// The most objects one client may hold at once.
pub(crate) const MAX_OBJECTS: usize = 16 * 1024;

/// What an object is, and the compositor's state for it.
#[derive(Debug)]
pub(crate) enum ObjectKind {
    Display,
    Registry,
    Callback,
    /// A `wl_output`, for the output with this number. Surfaces read it when
    /// they enter outputs.
    Output(u64),
    Compositor,
    Surface(crate::model::ids::SurfaceId),
    Region(crate::model::ids::RegionId),
    Subcompositor,
    /// A `wl_subsurface`, for the surface it gives the role to.
    Subsurface(crate::model::ids::SurfaceId),
    Shm,
    Pool(crate::model::ids::PoolId),
    Buffer(crate::model::ids::BufferId),
    XdgWmBase,
    DecorationManager,
    KdeDecorationManager,
    KdeDecoration(crate::model::ids::SurfaceId),
    Decoration(crate::model::ids::SurfaceId),
    Positioner(crate::model::ids::PositionerId),
    /// An `xdg_surface`, for the surface it is made for.
    XdgSurface(crate::model::ids::SurfaceId),
    Toplevel(crate::model::ids::SurfaceId),
    Popup(crate::model::ids::SurfaceId),
    LayerShell,
    Seat,
    Keyboard,
    Pointer,
    /// A `zwlr_layer_surface_v1`, for the surface it gives the role to.
    Layer(crate::model::ids::SurfaceId),
    DataDeviceManager,
    DataSource(crate::model::ids::SourceId),
    /// A `wl_data_offer` the compositor made, of a selection.
    DataOffer(crate::model::ids::OfferId),
    PrimaryManager,
    PrimaryDevice,
    PrimarySource(crate::model::ids::PrimarySourceId),
    /// A `zwp_primary_selection_offer_v1` the compositor made.
    PrimaryOffer(crate::model::ids::PrimaryOfferId),
    PointerGestures,
    PointerGesture {
        kind: fulcrum_sys::libinput::GestureKind,
        pointer: Option<u32>,
    },
    DataDevice,
    Viewporter,
    /// A `wp_viewport`, for the surface it crops and scales.
    Viewport(crate::model::ids::SurfaceId),
    Dmabuf,
    BufferParams(crate::model::ids::ParamsId),
    DmabufFeedback,
    FractionalScaleManager,
    /// A `wp_fractional_scale_v1`, for its surface.
    FractionalScale(crate::model::ids::SurfaceId),
    IdleInhibitManager,
    IdleInhibitor(crate::model::ids::InhibitorId),
    CursorShapeManager,
    CursorShapeDevice,
    Exporter,
    Importer,
    /// A `zxdg_exported_v2`, for its export.
    Exported(crate::model::ids::ExportId),
    /// A `zxdg_imported_v2`, for its import.
    Imported(crate::model::ids::ImportId),
    Activation,
    /// An `xdg_activation_token_v1`, and whether it was committed.
    ActivationToken {
        committed: bool,
    },
    Presentation,
    PresentationFeedback,
    ExplicitSync,
    /// A `wp_linux_drm_syncobj_surface_v1`, for its surface.
    SyncobjSurface(crate::model::ids::SurfaceId),
    SyncobjTimeline(crate::model::ids::TimelineId),
    /// Lever's manager global for creating per-thread Wayland sockets.
    AgentManager(Vec<String>),
    /// A per-thread Wayland socket handle on Lever's manager connection.
    ThreadSocket(Option<u64>),
    /// Desktop context watcher (`crowbar_agent_context_v1`) on Lever's or a thread's socket.
    AgentContext,
    /// Per-thread Agent ops global (`crowbar_agent_ops_v1`) on a thread's socket.
    AgentOps,
    /// One in-flight or completed input/wait op (`crowbar_agent_op_v1`).
    AgentOp,
    /// One clipboard/selection descriptor read (`crowbar_agent_clipboard_read_v1`).
    AgentClipboardRead,
    /// One recording a thread asked for (`crowbar_agent_recording_v1`).
    AgentRecording,
    /// Lever's bridge from the accessibility bus (`crowbar_agent_tree_bridge_v1`).
    AgentTreeBridge,
    AppTree,
    /// One change to a window's tree, from the bridge (`crowbar_agent_tree_update_v1`).
    AgentTreeUpdate,
    /// One live read of a window's tree on a thread's socket (`crowbar_agent_tree_v1`).
    AgentTree,
    /// The actions on windows and workspaces (`crowbar_windows_v1`).
    Windows,
    /// The answer to one list of windows (`crowbar_windows_list_v1`).
    WindowsList,
    /// The answer to one action on a window or a workspace (`crowbar_windows_op_v1`).
    WindowsOp(Option<crate::model::ids::InhibitorId>),
    /// `zwp_virtual_keyboard_manager_v1`, on a thread's socket.
    VirtualKeyboardManager,
    /// A `zwp_virtual_keyboard_v1`, for its device.
    VirtualKeyboard(crate::model::ids::VirtualDeviceId),
    /// `zwlr_virtual_pointer_manager_v1`, on a thread's socket.
    VirtualPointerManager,
    /// A `zwlr_virtual_pointer_v1`, for its device.
    VirtualPointer(crate::model::ids::VirtualDeviceId),
    /// `zwlr_foreign_toplevel_manager_v1`, on a thread's socket.
    WlrToplevelManager(crate::model::ids::WlrManagerId),
    /// A `zwlr_foreign_toplevel_handle_v1` the compositor made.
    WlrToplevelHandle(crate::model::ids::WlrHandleId),
    /// `ext_foreign_toplevel_list_v1` bound on a thread's socket or the recorder's.
    ForeignToplevelList(crate::model::ids::ToplevelListId),
    /// `ext_foreign_toplevel_handle_v1` emitted on a thread's socket or the recorder's.
    ForeignToplevelHandle(crate::model::ids::ToplevelHandleId),
    /// `ext_output_image_capture_source_manager_v1`.
    OutputCaptureSourceManager,
    /// `ext_foreign_toplevel_image_capture_source_manager_v1`.
    ToplevelCaptureSourceManager,
    /// `crowbar_recorder_source_manager_v1`, on the recorder's socket.
    RecorderSourceManager,
    /// What the recorder may record for a thread (`crowbar_recorder_grant_v1`),
    /// by the recording's number, once it is granted.
    RecorderGrant(Option<u64>),
    /// `ext_image_capture_source_v1`.
    CaptureSource(crate::model::ids::CaptureSourceId),
    XdgOutputManager,
    XdgOutput(u64),
    ScreencopyManager,
    ScreencopyFrame(Option<crate::model::screencopy::Frame>),
    /// `ext_image_copy_capture_manager_v1`.
    CopyCaptureManager,
    /// `ext_image_copy_capture_session_v1`.
    CaptureSession(crate::model::ids::CaptureSessionId),
    /// `ext_image_copy_capture_frame_v1`.
    CaptureFrame(crate::model::ids::CaptureFrameId),
    /// `ext_image_copy_capture_cursor_session_v1`.
    CaptureCursorSession(crate::model::ids::CursorSessionId),
    /// The object of a global a test planted. Any request on it is a
    /// protocol error.
    #[cfg(any(test, feature = "test-support"))]
    Unimplemented,
}

#[derive(Debug)]
pub(crate) struct Object {
    pub interface: Cow<'static, str>,
    /// The generated description, or none for a planted global.
    pub info: Option<&'static InterfaceInfo>,
    pub version: u32,
    pub kind: ObjectKind,
}

pub(crate) struct Client {
    pub id: ClientId,
    pub conn: Connection,
    pub identity: Identity,
    /// Peer process ID reported by `SO_PEERCRED` on connect, when known.
    pub pid: Option<u32>,
    /// When the client connected.
    pub connected_at: Instant,
    /// On the person's actions socket, the thread whose rules the peer is
    /// held to, or `(unattributed)` where it is in Lever's control group and
    /// in no thread's, or its group cannot be read or understood. `None`
    /// where the peer is the person's own.
    pub acting_thread: Option<String>,
    pub objects: HashMap<u32, Object>,
    /// The client broke the protocol, or its connection failed. It is
    /// disconnected once what is queued for it has been sent.
    pub doomed: bool,
    /// Its socket is watched for room to write.
    pub watching_writes: bool,
    /// Bytes of pixels the compositor holds for its surfaces.
    pub pixel_bytes: usize,
    /// The next ID the compositor gives an object it makes for the client.
    next_server_id: u32,
}

/// Why a client cannot be served any longer.
#[derive(Debug)]
pub(crate) struct ProtocolError {
    pub object: u32,
    pub code: u32,
    pub message: String,
}

impl Client {
    pub(crate) fn new(id: ClientId, stream: UnixStream, identity: Identity) -> std::io::Result<Self> {
        let mut objects = HashMap::new();
        objects.insert(
            1,
            Object {
                interface: Cow::Borrowed(wl_display::NAME),
                info: Some(&wl_display::INFO),
                version: 1,
                kind: ObjectKind::Display,
            },
        );
        Ok(Client {
            id,
            conn: Connection::new(stream)?,
            identity,
            pid: None,
            connected_at: Instant::now(),
            acting_thread: None,
            objects,
            doomed: false,
            watching_writes: false,
            pixel_bytes: 0,
            next_server_id: SERVER_ID_START,
        })
    }

    /// Queues an event on one of this client's objects. A client that
    /// stopped reading is doomed rather than given more.
    pub(crate) fn send(&mut self, object: u32, event: impl Encode) {
        if self.doomed {
            return;
        }
        match event.to_message(object) {
            Ok((bytes, fds)) => {
                if let Err(error) = self.conn.queue(bytes, fds) {
                    log::warning!("client {}: {error}; disconnecting it", self.id);
                    self.doomed = true;
                }
            }
            Err(error) => {
                log::error!("client {}: an event could not be written: {error}", self.id);
                self.doomed = true;
            }
        }
    }

    /// Sends the protocol error and dooms the client.
    pub(crate) fn post_error(&mut self, error: ProtocolError) {
        if self.doomed {
            return;
        }
        log::warning!(
            "client {}: protocol error on object {} (code {}): {}",
            self.id,
            error.object,
            error.code,
            error.message
        );
        self.send(
            1,
            wl_display::Event::Error {
                object_id: fulcrum_wire::ObjectId(error.object),
                code: error.code,
                message: error.message,
            },
        );
        self.doomed = true;
    }

    /// Makes an object with an ID the client chose.
    pub(crate) fn create(
        &mut self,
        id: NewId,
        interface: Cow<'static, str>,
        info: Option<&'static InterfaceInfo>,
        version: u32,
        kind: ObjectKind,
    ) -> Result<(), ProtocolError> {
        if id.0 >= SERVER_ID_START || self.objects.contains_key(&id.0) {
            return Err(ProtocolError {
                object: 1,
                code: wl_display::error::INVALID_OBJECT,
                message: format!("invalid new id {}", id.0),
            });
        }
        if self.objects.len() >= MAX_OBJECTS {
            return Err(ProtocolError {
                object: 1,
                code: wl_display::error::NO_MEMORY,
                message: format!("more than {MAX_OBJECTS} objects"),
            });
        }
        self.objects.insert(
            id.0,
            Object {
                interface,
                info,
                version,
                kind,
            },
        );
        Ok(())
    }

    /// Makes an object whose ID the compositor chooses, as for a buffer an
    /// event hands the client. Its IDs start at [`SERVER_ID_START`].
    pub(crate) fn create_server_object(
        &mut self,
        interface: Cow<'static, str>,
        info: Option<&'static InterfaceInfo>,
        version: u32,
        kind: ObjectKind,
    ) -> Result<u32, ProtocolError> {
        if self.objects.len() >= MAX_OBJECTS {
            return Err(ProtocolError {
                object: 1,
                code: wl_display::error::NO_MEMORY,
                message: format!("more than {MAX_OBJECTS} objects"),
            });
        }
        let mut id = self.next_server_id;
        while self.objects.contains_key(&id) {
            id = id.checked_add(1).unwrap_or(SERVER_ID_START);
        }
        self.next_server_id = id.checked_add(1).unwrap_or(SERVER_ID_START);
        self.objects.insert(
            id,
            Object {
                interface,
                info,
                version,
                kind,
            },
        );
        Ok(id)
    }

    /// Destroys an object and tells the client its ID is free.
    pub(crate) fn destroy(&mut self, id: u32) {
        if self.objects.remove(&id).is_some() && id < SERVER_ID_START {
            self.send(1, wl_display::Event::DeleteId { id });
        }
    }

    /// The client's `wl_output` objects for one output.
    pub(crate) fn outputs_bound(&self, output: u64) -> Vec<u32> {
        self.objects
            .iter()
            .filter(|(_, object)| matches!(object.kind, ObjectKind::Output(number) if number == output))
            .map(|(id, _)| *id)
            .collect()
    }

    /// The IDs of this client's registries.
    pub(crate) fn registries(&self) -> Vec<u32> {
        self.objects
            .iter()
            .filter(|(_, object)| matches!(object.kind, ObjectKind::Registry))
            .map(|(id, _)| *id)
            .collect()
    }

    /// Tells each of the client's registries about a global.
    pub(crate) fn announce(&mut self, name: u32, interface: &str, version: u32) {
        for registry in self.registries() {
            self.send(
                registry,
                wl_registry::Event::Global {
                    name,
                    interface: interface.to_string(),
                    version,
                },
            );
        }
    }

    pub(crate) fn fail(&mut self, error: &ConnectionError) {
        if !self.doomed {
            log::debug!("client {}: {error}", self.id);
            self.doomed = true;
        }
    }
}
