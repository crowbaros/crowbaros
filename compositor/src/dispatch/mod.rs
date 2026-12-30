//! Request validation, decoding, and dispatch to protocol handlers.

use std::borrow::Cow;

use fulcrum_wire::{
    ArgReader, ConnectionError, DecodeError, Incoming,
    protocol::{
        crowbar_agent_v1::{
            crowbar_agent_clipboard_read_v1, crowbar_agent_context_v1, crowbar_agent_manager_v1, crowbar_agent_op_v1,
            crowbar_agent_ops_v1, crowbar_agent_recording_v1, crowbar_agent_tree_bridge_v1,
            crowbar_agent_tree_update_v1, crowbar_agent_tree_v1, crowbar_thread_socket_v1,
        },
        crowbar_app_tree_v1::crowbar_app_tree_v1,
        crowbar_recorder_v1::{crowbar_recorder_grant_v1, crowbar_recorder_source_manager_v1},
        crowbar_windows_v1::{crowbar_windows_list_v1, crowbar_windows_op_v1, crowbar_windows_v1},
        cursor_shape_v1::{wp_cursor_shape_device_v1, wp_cursor_shape_manager_v1},
        ext_foreign_toplevel_list_v1::{ext_foreign_toplevel_handle_v1, ext_foreign_toplevel_list_v1},
        ext_image_capture_source_v1::{
            ext_foreign_toplevel_image_capture_source_manager_v1, ext_image_capture_source_v1,
            ext_output_image_capture_source_manager_v1,
        },
        ext_image_copy_capture_v1::{
            ext_image_copy_capture_cursor_session_v1, ext_image_copy_capture_frame_v1,
            ext_image_copy_capture_manager_v1, ext_image_copy_capture_session_v1,
        },
        fractional_scale_v1::{wp_fractional_scale_manager_v1, wp_fractional_scale_v1},
        idle_inhibit_unstable_v1::{zwp_idle_inhibit_manager_v1, zwp_idle_inhibitor_v1},
        linux_dmabuf_v1::{zwp_linux_buffer_params_v1, zwp_linux_dmabuf_feedback_v1, zwp_linux_dmabuf_v1},
        linux_drm_syncobj_v1::{
            wp_linux_drm_syncobj_manager_v1, wp_linux_drm_syncobj_surface_v1, wp_linux_drm_syncobj_timeline_v1,
        },
        pointer_gestures_unstable_v1::{
            zwp_pointer_gesture_pinch_v1, zwp_pointer_gesture_swipe_v1, zwp_pointer_gestures_v1,
        },
        presentation_time::{wp_presentation, wp_presentation_feedback},
        primary_selection_unstable_v1::{
            zwp_primary_selection_device_manager_v1, zwp_primary_selection_device_v1, zwp_primary_selection_offer_v1,
            zwp_primary_selection_source_v1,
        },
        server_decoration::{
            org_kde_kwin_server_decoration as kde, org_kde_kwin_server_decoration_manager as kde_manager,
        },
        viewporter::{wp_viewport, wp_viewporter},
        virtual_keyboard_unstable_v1::{zwp_virtual_keyboard_manager_v1, zwp_virtual_keyboard_v1},
        wayland::{
            wl_buffer, wl_callback, wl_compositor, wl_data_device, wl_data_device_manager, wl_data_offer,
            wl_data_source, wl_display, wl_keyboard, wl_output, wl_pointer, wl_region, wl_registry, wl_seat, wl_shm,
            wl_shm_pool, wl_subcompositor, wl_subsurface, wl_surface,
        },
        wlr_foreign_toplevel_management_unstable_v1::{
            zwlr_foreign_toplevel_handle_v1, zwlr_foreign_toplevel_manager_v1,
        },
        wlr_layer_shell_unstable_v1::{zwlr_layer_shell_v1, zwlr_layer_surface_v1},
        wlr_screencopy_unstable_v1::{zwlr_screencopy_frame_v1, zwlr_screencopy_manager_v1},
        wlr_virtual_pointer_unstable_v1::{zwlr_virtual_pointer_manager_v1, zwlr_virtual_pointer_v1},
        xdg_activation_v1::{xdg_activation_token_v1, xdg_activation_v1},
        xdg_decoration_unstable_v1::{
            zxdg_decoration_manager_v1 as manager, zxdg_toplevel_decoration_v1 as decoration,
        },
        xdg_foreign_unstable_v2::{zxdg_exported_v2, zxdg_exporter_v2, zxdg_imported_v2, zxdg_importer_v2},
        xdg_output_unstable_v1::{zxdg_output_manager_v1, zxdg_output_v1},
        xdg_shell::{xdg_popup, xdg_positioner, xdg_surface, xdg_toplevel, xdg_wm_base},
    },
};

use crate::{
    State,
    client::{ObjectKind, ProtocolError},
    model::ids::{BufferId, ClientId, PoolId, PositionerId, RegionId, SurfaceId},
};

mod agent_ops;
mod registry;
mod turn;
mod wlr_toplevels;

impl State {
    pub(crate) fn dispatch(&mut self, client_id: ClientId, incoming: Incoming) -> Result<(), ProtocolError> {
        let Incoming { header, body } = incoming;
        let client = self.dispatching_client(client_id);
        let Some(object) = client.objects.get(&header.object) else {
            return Err(ProtocolError {
                object: 1,
                code: wl_display::error::INVALID_OBJECT,
                message: format!("invalid object {}", header.object),
            });
        };
        let invalid_method = |why: String| ProtocolError {
            object: header.object,
            code: wl_display::error::INVALID_METHOD,
            message: why,
        };
        let Some(info) = object.info else {
            return Err(ProtocolError {
                object: header.object,
                code: wl_display::error::IMPLEMENTATION,
                message: format!("{}#{} has no requests here", object.interface, header.object),
            });
        };
        let Some(message) = info.requests.get(usize::from(header.opcode)) else {
            return Err(invalid_method(format!(
                "invalid method {}, object {}#{}",
                header.opcode, info.name, header.object
            )));
        };
        if message.since > object.version {
            return Err(invalid_method(format!(
                "{}#{}.{} needs version {}, the object has {}",
                info.name, header.object, message.name, message.since, object.version
            )));
        }
        let what = || format!("{}#{}.{}", info.name, header.object, message.name);
        // Validate every object argument's existence and interface, matching libwayland.
        for (arg, named) in message
            .object_args(&body)
            .map_err(|error| invalid_method(format!("invalid arguments for {}: {error}", what())))?
        {
            if named == 0 {
                continue;
            }
            let fits = client
                .objects
                .get(&named)
                .is_some_and(|object| arg.interface.is_none_or(|interface| object.interface == interface));
            if !fits {
                return Err(ProtocolError {
                    object: 1,
                    code: wl_display::error::INVALID_OBJECT,
                    message: format!("invalid object {named} for {}.{}", what(), arg.name),
                });
            }
        }
        let bad_arguments = |error: DecodeError| invalid_method(format!("invalid arguments for {}: {error}", what()));
        let destructor = message.destructor;
        let opcode = header.opcode;
        let id = header.object;
        let mut fds = std::mem::take(client.conn.fds());
        let decoded = {
            let mut args = ArgReader::new(&body, &mut fds);
            match &object.kind {
                ObjectKind::Display => wl_display::Request::decode(opcode, &mut args).map(Request::Display),
                ObjectKind::Registry => wl_registry::Request::decode(opcode, &mut args).map(Request::Registry),
                ObjectKind::Callback => wl_callback::Request::decode(opcode, &mut args).map(Request::Callback),
                ObjectKind::Output(_) => wl_output::Request::decode(opcode, &mut args).map(Request::Output),
                ObjectKind::Compositor => wl_compositor::Request::decode(opcode, &mut args).map(Request::Compositor),
                ObjectKind::Surface(surface) => {
                    wl_surface::Request::decode(opcode, &mut args).map(|request| Request::Surface(*surface, request))
                }
                ObjectKind::Region(region) => {
                    wl_region::Request::decode(opcode, &mut args).map(|request| Request::Region(*region, request))
                }
                ObjectKind::Subcompositor => {
                    wl_subcompositor::Request::decode(opcode, &mut args).map(Request::Subcompositor)
                }
                ObjectKind::Subsurface(surface) => wl_subsurface::Request::decode(opcode, &mut args)
                    .map(|request| Request::Subsurface(*surface, request)),
                ObjectKind::Shm => wl_shm::Request::decode(opcode, &mut args).map(Request::Shm),
                ObjectKind::Pool(pool) => {
                    wl_shm_pool::Request::decode(opcode, &mut args).map(|request| Request::Pool(*pool, request))
                }
                ObjectKind::Buffer(buffer) => {
                    wl_buffer::Request::decode(opcode, &mut args).map(|request| Request::Buffer(*buffer, request))
                }
                ObjectKind::KdeDecorationManager => {
                    kde_manager::Request::decode(opcode, &mut args).map(Request::KdeDecorationManager)
                }
                ObjectKind::KdeDecoration(surface) => {
                    kde::Request::decode(opcode, &mut args).map(|request| Request::KdeDecoration(*surface, request))
                }
                ObjectKind::DecorationManager => {
                    manager::Request::decode(opcode, &mut args).map(Request::DecorationManager)
                }
                ObjectKind::Decoration(surface) => {
                    decoration::Request::decode(opcode, &mut args).map(|request| Request::Decoration(*surface, request))
                }
                ObjectKind::XdgWmBase => xdg_wm_base::Request::decode(opcode, &mut args).map(Request::WmBase),
                ObjectKind::Positioner(positioner) => xdg_positioner::Request::decode(opcode, &mut args)
                    .map(|request| Request::Positioner(*positioner, request)),
                ObjectKind::XdgSurface(surface) => xdg_surface::Request::decode(opcode, &mut args)
                    .map(|request| Request::XdgSurface(*surface, request)),
                ObjectKind::Toplevel(surface) => {
                    xdg_toplevel::Request::decode(opcode, &mut args).map(|request| Request::Toplevel(*surface, request))
                }
                ObjectKind::Popup(surface) => {
                    xdg_popup::Request::decode(opcode, &mut args).map(|request| Request::Popup(*surface, request))
                }
                ObjectKind::Seat => wl_seat::Request::decode(opcode, &mut args).map(Request::Seat),
                ObjectKind::Keyboard => wl_keyboard::Request::decode(opcode, &mut args).map(Request::Keyboard),
                ObjectKind::Pointer => wl_pointer::Request::decode(opcode, &mut args).map(Request::Pointer),
                ObjectKind::LayerShell => {
                    zwlr_layer_shell_v1::Request::decode(opcode, &mut args).map(Request::LayerShell)
                }
                ObjectKind::Layer(surface) => zwlr_layer_surface_v1::Request::decode(opcode, &mut args)
                    .map(|request| Request::Layer(*surface, request)),
                ObjectKind::DataDeviceManager => {
                    wl_data_device_manager::Request::decode(opcode, &mut args).map(Request::DataDeviceManager)
                }
                ObjectKind::DataSource(source) => wl_data_source::Request::decode(opcode, &mut args)
                    .map(|request| Request::DataSource(*source, request)),
                ObjectKind::DataOffer(offer) => {
                    wl_data_offer::Request::decode(opcode, &mut args).map(|request| Request::DataOffer(*offer, request))
                }
                ObjectKind::PrimaryManager => {
                    zwp_primary_selection_device_manager_v1::Request::decode(opcode, &mut args)
                        .map(Request::PrimaryManager)
                }
                ObjectKind::PrimaryDevice => {
                    zwp_primary_selection_device_v1::Request::decode(opcode, &mut args).map(Request::PrimaryDevice)
                }
                ObjectKind::PrimarySource(source) => {
                    zwp_primary_selection_source_v1::Request::decode(opcode, &mut args)
                        .map(|request| Request::PrimarySource(*source, request))
                }
                ObjectKind::PrimaryOffer(offer) => zwp_primary_selection_offer_v1::Request::decode(opcode, &mut args)
                    .map(|request| Request::PrimaryOffer(*offer, request)),
                ObjectKind::PointerGestures => {
                    zwp_pointer_gestures_v1::Request::decode(opcode, &mut args).map(Request::PointerGestures)
                }
                ObjectKind::PointerGesture { kind, .. } => match kind {
                    fulcrum_sys::libinput::GestureKind::Pinch => {
                        zwp_pointer_gesture_pinch_v1::Request::decode(opcode, &mut args)
                            .map(|zwp_pointer_gesture_pinch_v1::Request::Destroy| Request::DestroyGesture)
                    }
                    fulcrum_sys::libinput::GestureKind::Swipe => {
                        zwp_pointer_gesture_swipe_v1::Request::decode(opcode, &mut args)
                            .map(|zwp_pointer_gesture_swipe_v1::Request::Destroy| Request::DestroyGesture)
                    }
                },
                ObjectKind::DataDevice => wl_data_device::Request::decode(opcode, &mut args).map(Request::DataDevice),
                ObjectKind::Viewporter => wp_viewporter::Request::decode(opcode, &mut args).map(Request::Viewporter),
                ObjectKind::Dmabuf => zwp_linux_dmabuf_v1::Request::decode(opcode, &mut args).map(Request::Dmabuf),
                ObjectKind::BufferParams(params) => zwp_linux_buffer_params_v1::Request::decode(opcode, &mut args)
                    .map(|request| Request::BufferParams(*params, request)),
                ObjectKind::ExplicitSync => {
                    wp_linux_drm_syncobj_manager_v1::Request::decode(opcode, &mut args).map(Request::ExplicitSync)
                }
                ObjectKind::SyncobjSurface(surface) => {
                    wp_linux_drm_syncobj_surface_v1::Request::decode(opcode, &mut args)
                        .map(|request| Request::SyncobjSurface(*surface, request))
                }
                ObjectKind::SyncobjTimeline(timeline) => {
                    wp_linux_drm_syncobj_timeline_v1::Request::decode(opcode, &mut args)
                        .map(|request| Request::SyncobjTimeline(*timeline, request))
                }
                ObjectKind::Presentation => {
                    wp_presentation::Request::decode(opcode, &mut args).map(Request::Presentation)
                }
                ObjectKind::PresentationFeedback => {
                    wp_presentation_feedback::Request::decode(opcode, &mut args).map(Request::PresentationFeedback)
                }
                ObjectKind::FractionalScaleManager => {
                    wp_fractional_scale_manager_v1::Request::decode(opcode, &mut args)
                        .map(Request::FractionalScaleManager)
                }
                ObjectKind::FractionalScale(surface) => wp_fractional_scale_v1::Request::decode(opcode, &mut args)
                    .map(|request| Request::FractionalScale(*surface, request)),
                ObjectKind::IdleInhibitManager => {
                    zwp_idle_inhibit_manager_v1::Request::decode(opcode, &mut args).map(Request::IdleInhibitManager)
                }
                ObjectKind::IdleInhibitor(inhibitor) => zwp_idle_inhibitor_v1::Request::decode(opcode, &mut args)
                    .map(|request| Request::IdleInhibitor(*inhibitor, request)),
                ObjectKind::CursorShapeManager => {
                    wp_cursor_shape_manager_v1::Request::decode(opcode, &mut args).map(Request::CursorShapeManager)
                }
                ObjectKind::CursorShapeDevice => {
                    wp_cursor_shape_device_v1::Request::decode(opcode, &mut args).map(Request::CursorShapeDevice)
                }
                ObjectKind::Exporter => zxdg_exporter_v2::Request::decode(opcode, &mut args).map(Request::Exporter),
                ObjectKind::Importer => zxdg_importer_v2::Request::decode(opcode, &mut args).map(Request::Importer),
                ObjectKind::Exported(export) => zxdg_exported_v2::Request::decode(opcode, &mut args)
                    .map(|request| Request::Exported(*export, request)),
                ObjectKind::Imported(import) => zxdg_imported_v2::Request::decode(opcode, &mut args)
                    .map(|request| Request::Imported(*import, request)),
                ObjectKind::Activation => {
                    xdg_activation_v1::Request::decode(opcode, &mut args).map(Request::Activation)
                }
                ObjectKind::ActivationToken { .. } => {
                    xdg_activation_token_v1::Request::decode(opcode, &mut args).map(Request::ActivationToken)
                }
                ObjectKind::DmabufFeedback => {
                    zwp_linux_dmabuf_feedback_v1::Request::decode(opcode, &mut args).map(Request::DmabufFeedback)
                }
                ObjectKind::Viewport(surface) => {
                    wp_viewport::Request::decode(opcode, &mut args).map(|request| Request::Viewport(*surface, request))
                }
                ObjectKind::AgentManager(_) => {
                    crowbar_agent_manager_v1::Request::decode(opcode, &mut args).map(Request::AgentManager)
                }
                ObjectKind::ThreadSocket(sock_id) => crowbar_thread_socket_v1::Request::decode(opcode, &mut args)
                    .map(|request| Request::ThreadSocket(*sock_id, request)),
                ObjectKind::AgentContext => {
                    crowbar_agent_context_v1::Request::decode(opcode, &mut args).map(Request::AgentContext)
                }
                ObjectKind::AgentOps => crowbar_agent_ops_v1::Request::decode(opcode, &mut args).map(Request::AgentOps),
                ObjectKind::AgentOp => crowbar_agent_op_v1::Request::decode(opcode, &mut args).map(Request::AgentOp),
                ObjectKind::Windows => crowbar_windows_v1::Request::decode(opcode, &mut args).map(Request::Windows),
                ObjectKind::WindowsList => {
                    crowbar_windows_list_v1::Request::decode(opcode, &mut args).map(Request::WindowsList)
                }
                ObjectKind::WindowsOp(inhibitor) => crowbar_windows_op_v1::Request::decode(opcode, &mut args)
                    .map(|request| Request::WindowsOp(*inhibitor, request)),
                ObjectKind::AgentRecording => {
                    crowbar_agent_recording_v1::Request::decode(opcode, &mut args).map(Request::AgentRecording)
                }
                ObjectKind::AgentClipboardRead => {
                    crowbar_agent_clipboard_read_v1::Request::decode(opcode, &mut args).map(Request::AgentClipboardRead)
                }
                ObjectKind::AppTree => crowbar_app_tree_v1::Request::decode(opcode, &mut args).map(Request::AppTree),
                ObjectKind::AgentTreeBridge => {
                    crowbar_agent_tree_bridge_v1::Request::decode(opcode, &mut args).map(Request::AgentTreeBridge)
                }
                ObjectKind::AgentTreeUpdate => {
                    crowbar_agent_tree_update_v1::Request::decode(opcode, &mut args).map(Request::AgentTreeUpdate)
                }
                ObjectKind::AgentTree => {
                    crowbar_agent_tree_v1::Request::decode(opcode, &mut args).map(Request::AgentTree)
                }
                ObjectKind::ForeignToplevelList(list_id) => {
                    ext_foreign_toplevel_list_v1::Request::decode(opcode, &mut args)
                        .map(|request| Request::ForeignToplevelList(*list_id, request))
                }
                ObjectKind::ForeignToplevelHandle(handle_id) => {
                    ext_foreign_toplevel_handle_v1::Request::decode(opcode, &mut args)
                        .map(|request| Request::ForeignToplevelHandle(*handle_id, request))
                }
                ObjectKind::VirtualKeyboardManager => {
                    zwp_virtual_keyboard_manager_v1::Request::decode(opcode, &mut args)
                        .map(Request::VirtualKeyboardManager)
                }
                ObjectKind::VirtualKeyboard(device) => zwp_virtual_keyboard_v1::Request::decode(opcode, &mut args)
                    .map(|request| Request::VirtualKeyboard(*device, request)),
                ObjectKind::VirtualPointerManager => {
                    zwlr_virtual_pointer_manager_v1::Request::decode(opcode, &mut args)
                        .map(Request::VirtualPointerManager)
                }
                ObjectKind::VirtualPointer(device) => zwlr_virtual_pointer_v1::Request::decode(opcode, &mut args)
                    .map(|request| Request::VirtualPointer(*device, request)),
                ObjectKind::WlrToplevelManager(manager) => {
                    zwlr_foreign_toplevel_manager_v1::Request::decode(opcode, &mut args)
                        .map(|request| Request::WlrToplevelManager(*manager, request))
                }
                ObjectKind::WlrToplevelHandle(handle) => {
                    zwlr_foreign_toplevel_handle_v1::Request::decode(opcode, &mut args)
                        .map(|request| Request::WlrToplevelHandle(*handle, request))
                }
                ObjectKind::OutputCaptureSourceManager => {
                    ext_output_image_capture_source_manager_v1::Request::decode(opcode, &mut args)
                        .map(Request::OutputCaptureSourceManager)
                }
                ObjectKind::ToplevelCaptureSourceManager => {
                    ext_foreign_toplevel_image_capture_source_manager_v1::Request::decode(opcode, &mut args)
                        .map(Request::ToplevelCaptureSourceManager)
                }
                ObjectKind::RecorderSourceManager => {
                    crowbar_recorder_source_manager_v1::Request::decode(opcode, &mut args)
                        .map(Request::RecorderSourceManager)
                }
                ObjectKind::RecorderGrant(recording) => crowbar_recorder_grant_v1::Request::decode(opcode, &mut args)
                    .map(|request| Request::RecorderGrant(*recording, request)),
                ObjectKind::CaptureSource(source_id) => ext_image_capture_source_v1::Request::decode(opcode, &mut args)
                    .map(|request| Request::CaptureSource(*source_id, request)),
                ObjectKind::XdgOutputManager => {
                    zxdg_output_manager_v1::Request::decode(opcode, &mut args).map(Request::XdgOutputManager)
                }
                ObjectKind::XdgOutput(_) => zxdg_output_v1::Request::decode(opcode, &mut args).map(Request::XdgOutput),
                ObjectKind::ScreencopyManager => {
                    zwlr_screencopy_manager_v1::Request::decode(opcode, &mut args).map(Request::ScreencopyManager)
                }
                ObjectKind::ScreencopyFrame(frame) => zwlr_screencopy_frame_v1::Request::decode(opcode, &mut args)
                    .map(|request| Request::ScreencopyFrame(*frame, request)),
                ObjectKind::CopyCaptureManager => ext_image_copy_capture_manager_v1::Request::decode(opcode, &mut args)
                    .map(Request::CopyCaptureManager),
                ObjectKind::CaptureSession(session_id) => {
                    ext_image_copy_capture_session_v1::Request::decode(opcode, &mut args)
                        .map(|request| Request::CaptureSession(*session_id, request))
                }
                ObjectKind::CaptureFrame(frame_id) => {
                    ext_image_copy_capture_frame_v1::Request::decode(opcode, &mut args)
                        .map(|request| Request::CaptureFrame(*frame_id, request))
                }
                ObjectKind::CaptureCursorSession(cursor_id) => {
                    ext_image_copy_capture_cursor_session_v1::Request::decode(opcode, &mut args)
                        .map(|request| Request::CaptureCursorSession(*cursor_id, request))
                }
                #[cfg(any(test, feature = "test-support"))]
                ObjectKind::Unimplemented => {
                    *client.conn.fds() = fds;
                    return Err(ProtocolError {
                        object: id,
                        code: wl_display::error::IMPLEMENTATION,
                        message: format!("{} is not carried out by this build yet", what()),
                    });
                }
            }
        };
        // Descriptors the message did not take stay for the next one.
        *client.conn.fds() = fds;
        let request = decoded.map_err(bad_arguments)?;
        let version = object.version;
        match request {
            Request::Display(request) => self.display_request(client_id, version, request)?,
            Request::Registry(wl_registry::Request::Bind { name, id: new }) => {
                self.bind(client_id, id, name, new)?;
            }
            Request::Callback(request) => match request {},
            Request::Output(wl_output::Request::Release) => {}
            Request::Compositor(request) => self.compositor_request(client_id, version, request)?,
            Request::Surface(surface, request) => self.surface_request(client_id, id, version, surface, request)?,
            Request::Region(region, request) => self.region_request(id, region, request)?,
            Request::Subcompositor(request) => self.subcompositor_request(client_id, id, request)?,
            Request::Subsurface(surface, request) => self.subsurface_request(id, surface, request, client_id)?,
            Request::Shm(request) => self.shm_request(client_id, id, request)?,
            Request::Pool(pool, request) => self.pool_request(client_id, id, pool, request)?,
            Request::Buffer(buffer, wl_buffer::Request::Destroy) => self.forget_buffer(buffer),
            Request::KdeDecorationManager(request) => self.create_kde_decoration(client_id, request)?,
            Request::KdeDecoration(surface, request) => self.kde_decoration_request(client_id, id, surface, request),
            Request::DecorationManager(request) => self.decoration_manager_request(client_id, id, request)?,
            Request::Decoration(surface, request) => self.decoration_request(id, surface, request)?,
            Request::WmBase(request) => self.wm_base_request(client_id, id, version, request)?,
            Request::Positioner(positioner, request) => self.positioner_request(id, positioner, request)?,
            Request::XdgSurface(surface, request) => {
                self.xdg_surface_request(client_id, id, version, surface, request)?;
            }
            Request::Toplevel(surface, request) => self.toplevel_request(client_id, id, surface, request)?,
            Request::Popup(surface, request) => self.popup_request(id, surface, request)?,
            Request::LayerShell(request) => self.layer_shell_request(client_id, id, version, request)?,
            Request::Seat(request) => self.seat_request(client_id, id, version, request)?,
            Request::Keyboard(wl_keyboard::Request::Release) => {}
            Request::Pointer(request) => self.pointer_request(client_id, id, request)?,
            Request::Layer(surface, request) => self.layer_surface_request(id, surface, request)?,
            Request::DataDeviceManager(request) => self.data_device_manager_request(client_id, version, request)?,
            Request::DataSource(source, request) => self.data_source_request(client_id, id, source, request)?,
            Request::DataOffer(offer, request) => self.data_offer_request(id, offer, request)?,
            Request::PrimaryManager(request) => self.primary_manager_request(client_id, version, request)?,
            Request::PrimaryDevice(request) => self.primary_device_request(client_id, request),
            Request::PrimarySource(source, request) => self.primary_source_request(client_id, source, request)?,
            Request::PrimaryOffer(offer, request) => self.primary_offer_request(offer, request)?,
            Request::PointerGestures(request) => {
                self.pointer_gestures_request(client_id, id, version, request)?;
            }
            Request::DestroyGesture => self.forget_gesture_object(client_id, id),
            Request::DataDevice(request) => self.data_device_request(client_id, id, request)?,
            Request::Viewporter(request) => self.viewporter_request(client_id, id, request)?,
            Request::Viewport(surface, request) => self.viewport_request(id, surface, request)?,
            Request::Dmabuf(request) => self.dmabuf_request(client_id, id, version, request)?,
            Request::BufferParams(params, request) => self.buffer_params_request(client_id, id, params, request)?,
            Request::DmabufFeedback(zwp_linux_dmabuf_feedback_v1::Request::Destroy) => {}
            Request::Presentation(request) => self.presentation_request(client_id, request)?,
            Request::ExplicitSync(request) => self.explicit_sync_request(client_id, id, request)?,
            Request::SyncobjSurface(surface, request) => {
                self.syncobj_surface_request(client_id, id, surface, request)?;
            }
            Request::SyncobjTimeline(timeline, wp_linux_drm_syncobj_timeline_v1::Request::Destroy) => {
                self.forget_timeline(timeline);
            }
            Request::PresentationFeedback(request) => match request {},
            Request::FractionalScaleManager(request) => {
                self.fractional_scale_manager_request(client_id, id, request)?;
            }
            Request::FractionalScale(surface, wp_fractional_scale_v1::Request::Destroy) => {
                self.forget_fractional_scale(surface);
            }
            Request::IdleInhibitManager(request) => self.idle_inhibit_manager_request(client_id, request)?,
            Request::IdleInhibitor(inhibitor, zwp_idle_inhibitor_v1::Request::Destroy) => {
                self.forget_inhibitor(inhibitor);
            }
            Request::CursorShapeManager(request) => {
                self.cursor_shape_manager_request(client_id, id, version, request)?;
            }
            Request::CursorShapeDevice(request) => self.cursor_shape_device_request(client_id, id, version, request)?,
            Request::Exporter(request) => self.exporter_request(client_id, id, request)?,
            Request::Importer(request) => self.importer_request(client_id, request)?,
            Request::Exported(export, zxdg_exported_v2::Request::Destroy) => self.forget_export(export),
            Request::Imported(import, request) => self.imported_request(client_id, id, import, request)?,
            Request::Activation(request) => self.activation_request(client_id, request)?,
            Request::ActivationToken(request) => self.activation_token_request(client_id, id, request)?,
            Request::AgentManager(request) => self.agent_manager_request(client_id, id, request)?,
            Request::ThreadSocket(sock_id, request) => self.thread_socket_request(sock_id, request),
            Request::AgentContext(request) => self.agent_context_request(client_id, id, request),
            Request::AgentOps(request) => self.agent_ops_request(client_id, id, request)?,
            Request::AgentOp(request) => self.agent_op_request(client_id, id, request),
            Request::AgentRecording(crowbar_agent_recording_v1::Request::Destroy) => {
                self.thread_recording_let_go((client_id, id));
            }
            Request::AgentClipboardRead(request) => self.agent_clipboard_read_request(request),
            Request::AppTree(crowbar_app_tree_v1::Request::Finished { serial, accepted }) => {
                self.tree_act_reply(
                    crate::model::trees::Receiver::App(client_id, id),
                    serial,
                    Some(accepted),
                );
            }
            Request::AgentTreeBridge(crowbar_agent_tree_bridge_v1::Request::Ready { serial }) => {
                self.tree_act_reply(crate::model::trees::Receiver::Bridge(client_id, id), serial, None);
            }
            Request::AgentTreeBridge(crowbar_agent_tree_bridge_v1::Request::Finished { serial, accepted }) => {
                self.tree_act_reply(
                    crate::model::trees::Receiver::Bridge(client_id, id),
                    serial,
                    Some(accepted),
                );
            }
            Request::AppTree(request) => self.app_tree_request(client_id, id, request)?,
            Request::AgentTreeBridge(request) => self.tree_bridge_request(client_id, id, version, request)?,
            Request::AgentTreeUpdate(request) => self.tree_update_request(client_id, id, request),
            Request::AgentTree(crowbar_agent_tree_v1::Request::Destroy) => self.agent_tree_request(client_id, id),
            Request::Windows(request) => self.windows_request(client_id, version, request)?,
            Request::WindowsList(crowbar_windows_list_v1::Request::Destroy) => {}
            Request::WindowsOp(inhibitor, crowbar_windows_op_v1::Request::Destroy) => {
                if let Some(inhibitor) = inhibitor {
                    self.forget_inhibitor(inhibitor);
                }
                self.windows_op_destroyed(client_id, id);
            }
            Request::ForeignToplevelList(list_id, request) => self.foreign_toplevel_list_request(list_id, request),
            Request::ForeignToplevelHandle(handle_id, request) => {
                self.foreign_toplevel_handle_request(handle_id, request);
            }
            Request::VirtualKeyboardManager(request) => {
                self.virtual_keyboard_manager_request(client_id, id, version, request)?;
            }
            Request::VirtualKeyboard(device, request) => {
                self.virtual_keyboard_request(client_id, id, device, request)?;
            }
            Request::VirtualPointerManager(request) => {
                self.virtual_pointer_manager_request(client_id, id, version, request)?;
            }
            Request::VirtualPointer(device, request) => self.virtual_pointer_request(id, device, request)?,
            Request::WlrToplevelManager(manager, request) => {
                self.wlr_toplevel_manager_request(client_id, id, manager, request);
            }
            Request::WlrToplevelHandle(handle, request) => self.wlr_toplevel_handle_request(handle, request),
            Request::OutputCaptureSourceManager(request) => {
                self.output_capture_source_manager_request(client_id, id, request)?;
            }
            Request::ToplevelCaptureSourceManager(request) => {
                self.toplevel_capture_source_manager_request(client_id, id, request)?;
            }
            Request::RecorderSourceManager(request) => {
                self.recorder_source_manager_request(client_id, id, request)?;
            }
            Request::RecorderGrant(recording, request) => {
                self.recorder_grant_request(client_id, id, recording, request)?;
            }
            Request::CaptureSource(source_id, request) => self.capture_source_request(source_id, request),
            Request::XdgOutputManager(request) => self.xdg_output_manager_request(client_id, id, version, request)?,
            Request::XdgOutput(zxdg_output_v1::Request::Destroy) => {}
            Request::ScreencopyManager(request) => self.screencopy_manager_request(client_id, id, request)?,
            Request::ScreencopyFrame(frame, request) => self.screencopy_frame_request(client_id, id, frame, request)?,
            Request::CopyCaptureManager(request) => self.copy_capture_manager_request(client_id, id, request)?,
            Request::CaptureSession(session_id, request) => {
                self.copy_capture_session_request(client_id, id, session_id, request)?;
            }
            Request::CaptureFrame(frame_id, request) => {
                self.copy_capture_frame_request(client_id, id, frame_id, request)?;
            }
            Request::CaptureCursorSession(cursor_id, request) => {
                self.copy_capture_cursor_session_request(client_id, id, cursor_id, request)?;
            }
        }
        if destructor && let Some(client) = self.client_mut(client_id) {
            client.destroy(id);
        }
        Ok(())
    }

    fn display_request(
        &mut self,
        client_id: ClientId,
        version: u32,
        request: wl_display::Request,
    ) -> Result<(), ProtocolError> {
        let serial = self.serial;
        let client = self.dispatching_client(client_id);
        match request {
            wl_display::Request::Sync { callback } => {
                client.create(
                    callback,
                    Cow::Borrowed(wl_callback::NAME),
                    Some(&wl_callback::INFO),
                    1,
                    ObjectKind::Callback,
                )?;
                client.send(callback.0, wl_callback::Event::Done { callback_data: serial });
                client.destroy(callback.0);
            }
            wl_display::Request::GetRegistry { registry } => {
                client.create(
                    registry,
                    Cow::Borrowed(wl_registry::NAME),
                    Some(&wl_registry::INFO),
                    version,
                    ObjectKind::Registry,
                )?;
                self.fill_registry(client_id, registry.0);
            }
        }
        Ok(())
    }
}

/// A request, decoded by the interface of the object it was sent to.
enum Request {
    Display(wl_display::Request),
    Registry(wl_registry::Request),
    Callback(wl_callback::Request),
    Output(wl_output::Request),
    Compositor(wl_compositor::Request),
    Surface(SurfaceId, wl_surface::Request),
    Region(RegionId, wl_region::Request),
    Subcompositor(wl_subcompositor::Request),
    Subsurface(SurfaceId, wl_subsurface::Request),
    Shm(wl_shm::Request),
    Pool(PoolId, wl_shm_pool::Request),
    Buffer(BufferId, wl_buffer::Request),
    WmBase(xdg_wm_base::Request),
    Positioner(PositionerId, xdg_positioner::Request),
    XdgSurface(SurfaceId, xdg_surface::Request),
    KdeDecorationManager(kde_manager::Request),
    KdeDecoration(SurfaceId, kde::Request),
    DecorationManager(manager::Request),
    Decoration(SurfaceId, decoration::Request),
    Toplevel(SurfaceId, xdg_toplevel::Request),
    Popup(SurfaceId, xdg_popup::Request),
    LayerShell(zwlr_layer_shell_v1::Request),
    Seat(wl_seat::Request),
    Keyboard(wl_keyboard::Request),
    Pointer(wl_pointer::Request),
    Layer(SurfaceId, zwlr_layer_surface_v1::Request),
    DataDeviceManager(wl_data_device_manager::Request),
    DataSource(crate::model::ids::SourceId, wl_data_source::Request),
    DataOffer(crate::model::ids::OfferId, wl_data_offer::Request),
    PrimaryManager(zwp_primary_selection_device_manager_v1::Request),
    PrimaryDevice(zwp_primary_selection_device_v1::Request),
    PrimarySource(
        crate::model::ids::PrimarySourceId,
        zwp_primary_selection_source_v1::Request,
    ),
    PrimaryOffer(
        crate::model::ids::PrimaryOfferId,
        zwp_primary_selection_offer_v1::Request,
    ),
    PointerGestures(zwp_pointer_gestures_v1::Request),
    DestroyGesture,
    DataDevice(wl_data_device::Request),
    Viewporter(wp_viewporter::Request),
    Viewport(SurfaceId, wp_viewport::Request),
    Dmabuf(zwp_linux_dmabuf_v1::Request),
    BufferParams(crate::model::ids::ParamsId, zwp_linux_buffer_params_v1::Request),
    DmabufFeedback(zwp_linux_dmabuf_feedback_v1::Request),
    FractionalScaleManager(wp_fractional_scale_manager_v1::Request),
    FractionalScale(SurfaceId, wp_fractional_scale_v1::Request),
    IdleInhibitManager(zwp_idle_inhibit_manager_v1::Request),
    IdleInhibitor(crate::model::ids::InhibitorId, zwp_idle_inhibitor_v1::Request),
    CursorShapeManager(wp_cursor_shape_manager_v1::Request),
    CursorShapeDevice(wp_cursor_shape_device_v1::Request),
    Exporter(zxdg_exporter_v2::Request),
    Importer(zxdg_importer_v2::Request),
    Exported(crate::model::ids::ExportId, zxdg_exported_v2::Request),
    Imported(crate::model::ids::ImportId, zxdg_imported_v2::Request),
    Activation(xdg_activation_v1::Request),
    ActivationToken(xdg_activation_token_v1::Request),
    Presentation(wp_presentation::Request),
    ExplicitSync(wp_linux_drm_syncobj_manager_v1::Request),
    SyncobjSurface(SurfaceId, wp_linux_drm_syncobj_surface_v1::Request),
    SyncobjTimeline(crate::model::ids::TimelineId, wp_linux_drm_syncobj_timeline_v1::Request),
    PresentationFeedback(wp_presentation_feedback::Request),
    AgentManager(crowbar_agent_manager_v1::Request),
    ThreadSocket(Option<u64>, crowbar_thread_socket_v1::Request),
    AgentContext(crowbar_agent_context_v1::Request),
    AgentOps(crowbar_agent_ops_v1::Request),
    AgentOp(crowbar_agent_op_v1::Request),
    AgentRecording(crowbar_agent_recording_v1::Request),
    AgentClipboardRead(crowbar_agent_clipboard_read_v1::Request),
    AgentTreeBridge(crowbar_agent_tree_bridge_v1::Request),
    AppTree(crowbar_app_tree_v1::Request),
    AgentTreeUpdate(crowbar_agent_tree_update_v1::Request),
    AgentTree(crowbar_agent_tree_v1::Request),
    Windows(crowbar_windows_v1::Request),
    WindowsList(crowbar_windows_list_v1::Request),
    WindowsOp(Option<crate::model::ids::InhibitorId>, crowbar_windows_op_v1::Request),
    ForeignToplevelList(crate::model::ids::ToplevelListId, ext_foreign_toplevel_list_v1::Request),
    ForeignToplevelHandle(
        crate::model::ids::ToplevelHandleId,
        ext_foreign_toplevel_handle_v1::Request,
    ),
    VirtualKeyboardManager(zwp_virtual_keyboard_manager_v1::Request),
    VirtualKeyboard(crate::model::ids::VirtualDeviceId, zwp_virtual_keyboard_v1::Request),
    VirtualPointerManager(zwlr_virtual_pointer_manager_v1::Request),
    VirtualPointer(crate::model::ids::VirtualDeviceId, zwlr_virtual_pointer_v1::Request),
    WlrToplevelManager(
        crate::model::ids::WlrManagerId,
        zwlr_foreign_toplevel_manager_v1::Request,
    ),
    WlrToplevelHandle(crate::model::ids::WlrHandleId, zwlr_foreign_toplevel_handle_v1::Request),
    OutputCaptureSourceManager(ext_output_image_capture_source_manager_v1::Request),
    ToplevelCaptureSourceManager(ext_foreign_toplevel_image_capture_source_manager_v1::Request),
    RecorderSourceManager(crowbar_recorder_source_manager_v1::Request),
    RecorderGrant(Option<u64>, crowbar_recorder_grant_v1::Request),
    CaptureSource(crate::model::ids::CaptureSourceId, ext_image_capture_source_v1::Request),
    XdgOutputManager(zxdg_output_manager_v1::Request),
    XdgOutput(zxdg_output_v1::Request),
    ScreencopyManager(zwlr_screencopy_manager_v1::Request),
    ScreencopyFrame(
        Option<crate::model::screencopy::Frame>,
        zwlr_screencopy_frame_v1::Request,
    ),
    CopyCaptureManager(ext_image_copy_capture_manager_v1::Request),
    CaptureSession(
        crate::model::ids::CaptureSessionId,
        ext_image_copy_capture_session_v1::Request,
    ),
    CaptureFrame(
        crate::model::ids::CaptureFrameId,
        ext_image_copy_capture_frame_v1::Request,
    ),
    CaptureCursorSession(
        crate::model::ids::CursorSessionId,
        ext_image_copy_capture_cursor_session_v1::Request,
    ),
}

impl From<ConnectionError> for ProtocolError {
    fn from(error: ConnectionError) -> Self {
        ProtocolError {
            object: 1,
            code: wl_display::error::IMPLEMENTATION,
            message: error.to_string(),
        }
    }
}
