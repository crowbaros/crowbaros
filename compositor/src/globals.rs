//! Globals and the registry.
//!
//! A global is advertised to a client, and can be bound by it, only if the
//! policy table offers its interface to that client's identity (ADR 0020).
//! A client that binds a global it was not offered, by guessing its number,
//! gets the same protocol error as for a number that was never used: it
//! learns nothing about what exists. Global numbers are never reused.

use std::borrow::Cow;

use fulcrum_wire::{
    DynamicNewId, InterfaceInfo,
    protocol::{self, wayland::wl_display},
};

use fulcrum_wire::protocol::{
    crowbar_agent_v1::{
        crowbar_agent_context_v1, crowbar_agent_manager_v1, crowbar_agent_ops_v1, crowbar_agent_tree_bridge_v1,
    },
    crowbar_windows_v1::crowbar_windows_v1,
    cursor_shape_v1::wp_cursor_shape_manager_v1,
    ext_foreign_toplevel_list_v1::ext_foreign_toplevel_list_v1,
    ext_image_capture_source_v1::{
        ext_foreign_toplevel_image_capture_source_manager_v1, ext_output_image_capture_source_manager_v1,
    },
    ext_image_copy_capture_v1::ext_image_copy_capture_manager_v1,
    idle_inhibit_unstable_v1::zwp_idle_inhibit_manager_v1,
    primary_selection_unstable_v1::zwp_primary_selection_device_manager_v1,
    virtual_keyboard_unstable_v1::zwp_virtual_keyboard_manager_v1,
    wlr_foreign_toplevel_management_unstable_v1::zwlr_foreign_toplevel_manager_v1,
    wlr_screencopy_unstable_v1::zwlr_screencopy_manager_v1,
    wlr_virtual_pointer_unstable_v1::zwlr_virtual_pointer_manager_v1,
    xdg_foreign_unstable_v2::{zxdg_exporter_v2, zxdg_importer_v2},
    xdg_output_unstable_v1::zxdg_output_manager_v1,
};

use crate::{
    State,
    client::{ObjectKind, ProtocolError},
    identity::Identity,
    model::{
        globals::{Global, GlobalKind},
        ids::ClientId,
    },
    policy,
};

impl State {
    /// The globals of ADR 0020's table that every compositor has. Each is
    /// advertised now so that what a client is offered can be checked. Their
    /// requests are carried out as Milestones 1 and 2 build them; until then
    /// a request on one is a protocol error.
    pub(crate) fn add_table_globals(&mut self) {
        use fulcrum_wire::protocol::{viewporter, wayland, wlr_layer_shell_unstable_v1 as layer, xdg_shell};
        self.add_global(&wayland::wl_compositor::INFO, 6, GlobalKind::Compositor);
        self.add_global(&wayland::wl_subcompositor::INFO, 1, GlobalKind::Subcompositor);
        self.add_global(&zxdg_output_manager_v1::INFO, 2, GlobalKind::XdgOutputManager);
        self.add_global(&zwlr_screencopy_manager_v1::INFO, 1, GlobalKind::ScreencopyManager);
        self.add_global(&wayland::wl_shm::INFO, 2, GlobalKind::Shm);
        self.add_global(
            &xdg_shell::xdg_wm_base::INFO,
            crate::xdg::XDG_WM_BASE_VERSION,
            GlobalKind::XdgWmBase,
        );
        self.add_global(
            &layer::zwlr_layer_shell_v1::INFO,
            crate::layer::LAYER_SHELL_VERSION,
            GlobalKind::LayerShell,
        );
        self.add_global(&wayland::wl_seat::INFO, crate::seat::SEAT_VERSION, GlobalKind::Seat);
        self.add_global(
            &wayland::wl_data_device_manager::INFO,
            crate::data_device::DATA_DEVICE_MANAGER_VERSION,
            GlobalKind::DataDeviceManager,
        );
        self.add_global(
            &fulcrum_wire::protocol::presentation_time::wp_presentation::INFO,
            crate::presentation::PRESENTATION_VERSION,
            GlobalKind::Presentation,
        );
        self.add_global(
            &fulcrum_wire::protocol::fractional_scale_v1::wp_fractional_scale_manager_v1::INFO,
            crate::fractional_scale::FRACTIONAL_SCALE_VERSION,
            GlobalKind::FractionalScaleManager,
        );
        self.add_global(
            &viewporter::wp_viewporter::INFO,
            crate::viewporter::VIEWPORTER_VERSION,
            GlobalKind::Viewporter,
        );
        self.add_global(
            &zwp_primary_selection_device_manager_v1::INFO,
            crate::primary_selection::PRIMARY_SELECTION_VERSION,
            GlobalKind::PrimarySelection,
        );
        self.add_global(
            &zwp_idle_inhibit_manager_v1::INFO,
            crate::idle_inhibit::IDLE_INHIBIT_VERSION,
            GlobalKind::IdleInhibitManager,
        );
        self.add_global(
            &wp_cursor_shape_manager_v1::INFO,
            crate::cursor_shape::CURSOR_SHAPE_VERSION,
            GlobalKind::CursorShapeManager,
        );
        self.add_global(
            &zxdg_exporter_v2::INFO,
            crate::xdg_foreign::XDG_FOREIGN_VERSION,
            GlobalKind::Exporter,
        );
        self.add_global(
            &zxdg_importer_v2::INFO,
            crate::xdg_foreign::XDG_FOREIGN_VERSION,
            GlobalKind::Importer,
        );
        self.add_global(
            &crowbar_agent_manager_v1::INFO,
            crate::thread_sockets::AGENT_MANAGER_VERSION,
            GlobalKind::AgentManager,
        );
        self.add_global(
            &crowbar_agent_context_v1::INFO,
            crate::agent_ops::AGENT_CONTEXT_VERSION,
            GlobalKind::AgentContext,
        );
        self.add_global(
            &crowbar_agent_ops_v1::INFO,
            crate::agent_ops::AGENT_OPS_VERSION,
            GlobalKind::AgentOps,
        );
        self.add_global(
            &crowbar_agent_tree_bridge_v1::INFO,
            crate::trees::TREE_BRIDGE_VERSION,
            GlobalKind::AgentTreeBridge,
        );
        self.add_global(
            &crowbar_windows_v1::INFO,
            crate::window_actions::WINDOWS_VERSION,
            GlobalKind::Windows,
        );
        self.add_global(
            &ext_foreign_toplevel_list_v1::INFO,
            crate::capture::FOREIGN_TOPLEVEL_LIST_VERSION,
            GlobalKind::ForeignToplevelList,
        );
        self.add_global(
            &zwp_virtual_keyboard_manager_v1::INFO,
            crate::virtual_input::VIRTUAL_KEYBOARD_MANAGER_VERSION,
            GlobalKind::VirtualKeyboardManager,
        );
        self.add_global(
            &zwlr_virtual_pointer_manager_v1::INFO,
            crate::virtual_input::VIRTUAL_POINTER_MANAGER_VERSION,
            GlobalKind::VirtualPointerManager,
        );
        self.add_global(
            &zwlr_foreign_toplevel_manager_v1::INFO,
            crate::wlr_toplevels::WLR_TOPLEVEL_MANAGER_VERSION,
            GlobalKind::WlrToplevelManager,
        );
        self.add_global(
            &ext_output_image_capture_source_manager_v1::INFO,
            crate::capture::CAPTURE_SOURCE_MANAGER_VERSION,
            GlobalKind::OutputCaptureSourceManager,
        );
        self.add_global(
            &ext_foreign_toplevel_image_capture_source_manager_v1::INFO,
            crate::capture::CAPTURE_SOURCE_MANAGER_VERSION,
            GlobalKind::ToplevelCaptureSourceManager,
        );
        self.add_global(
            &ext_image_copy_capture_manager_v1::INFO,
            crate::capture::COPY_CAPTURE_MANAGER_VERSION,
            GlobalKind::CopyCaptureManager,
        );
    }

    /// Adds a global of an interface Fulcrum knows, and tells every client
    /// the table offers it to.
    pub(crate) fn add_global(&mut self, info: &'static InterfaceInfo, version: u32, kind: GlobalKind) -> u32 {
        assert!(
            version >= 1 && version <= info.version,
            "{} has no version {version}",
            info.name
        );
        self.add_global_named(Cow::Borrowed(info.name), Some(info), version, kind)
    }

    fn add_global_named(
        &mut self,
        interface: Cow<'static, str>,
        info: Option<&'static InterfaceInfo>,
        version: u32,
        kind: GlobalKind,
    ) -> u32 {
        self.globals.next_name += 1;
        let name = self.globals.next_name;
        for client in self.clients.values_mut() {
            if policy::offers(&client.identity, &interface) {
                client.announce(name, &interface, version);
            }
        }
        self.globals.list.push(Global {
            name,
            interface,
            info,
            version,
            kind,
        });
        name
    }

    /// Removes a global, and tells every client that was offered it.
    pub(crate) fn remove_global(&mut self, name: u32) {
        let Some(index) = self.globals.list.iter().position(|global| global.name == name) else {
            return;
        };
        let global = self.globals.list.remove(index);
        for client in self.clients.values_mut() {
            if policy::offers(&client.identity, &global.interface) {
                for registry in client.registries() {
                    client.send(
                        registry,
                        fulcrum_wire::protocol::wayland::wl_registry::Event::GlobalRemove { name },
                    );
                }
            }
        }
    }

    /// Adds a global that does nothing, of any interface, for the tests of
    /// the table: with no row it must reach nobody, whatever it is.
    #[doc(hidden)]
    pub fn plant_global(&mut self, interface: &str) -> u32 {
        let info = protocol::interface(interface);
        self.add_global_named(Cow::Owned(interface.to_string()), info, 1, GlobalKind::Planted)
    }

    /// How many clients have bound a planted global.
    #[doc(hidden)]
    pub fn planted_binds(&self) -> usize {
        self.planted_binds
    }

    /// Sends a new registry every global its client is offered.
    pub(crate) fn fill_registry(&mut self, client_id: ClientId, registry: u32) {
        let Some(client) = self.clients.get_mut(&client_id) else {
            return;
        };
        for global in &self.globals.list {
            if policy::offers(&client.identity, &global.interface) {
                client.send(
                    registry,
                    fulcrum_wire::protocol::wayland::wl_registry::Event::Global {
                        name: global.name,
                        interface: global.interface.to_string(),
                        version: global.version,
                    },
                );
            }
        }
    }

    /// `wl_registry.bind`: makes the object, if the client is offered the
    /// global, names its interface, and asks for a version it has.
    pub(crate) fn bind(
        &mut self,
        client_id: ClientId,
        registry: u32,
        name: u32,
        id: DynamicNewId,
    ) -> Result<(), ProtocolError> {
        let identity: Identity = match self.clients.get(&client_id) {
            Some(client) => client.identity,
            None => return Ok(()),
        };
        let refused = || ProtocolError {
            object: registry,
            code: wl_display::error::INVALID_OBJECT,
            message: format!("invalid global {} ({name})", id.interface),
        };
        let Some(global) = self.globals.get(name) else {
            return Err(refused());
        };
        if !policy::offers(&identity, &global.interface) {
            return Err(refused());
        }
        if global.interface != id.interface {
            return Err(ProtocolError {
                object: registry,
                code: wl_display::error::INVALID_OBJECT,
                message: format!(
                    "invalid interface for global {name}: have {}, wanted {}",
                    id.interface, global.interface
                ),
            });
        }
        if id.version == 0 || id.version > global.version {
            return Err(ProtocolError {
                object: registry,
                code: wl_display::error::INVALID_OBJECT,
                message: format!(
                    "invalid version for global {} ({name}): have {}, wanted {}",
                    global.interface, global.version, id.version
                ),
            });
        }
        let (interface, info, kind) = (global.interface.clone(), global.info, global.kind);
        let object_kind = match kind {
            GlobalKind::Output(output) => ObjectKind::Output(output),
            GlobalKind::Compositor => ObjectKind::Compositor,
            GlobalKind::Subcompositor => ObjectKind::Subcompositor,
            GlobalKind::Shm => ObjectKind::Shm,
            GlobalKind::XdgWmBase => ObjectKind::XdgWmBase,
            GlobalKind::LayerShell => ObjectKind::LayerShell,
            GlobalKind::Seat => ObjectKind::Seat,
            GlobalKind::DataDeviceManager => ObjectKind::DataDeviceManager,
            GlobalKind::Viewporter => ObjectKind::Viewporter,
            GlobalKind::Dmabuf => ObjectKind::Dmabuf,
            GlobalKind::FractionalScaleManager => ObjectKind::FractionalScaleManager,
            GlobalKind::Presentation => ObjectKind::Presentation,
            GlobalKind::ExplicitSync => ObjectKind::ExplicitSync,
            GlobalKind::PrimarySelection => ObjectKind::PrimaryManager,
            GlobalKind::IdleInhibitManager => ObjectKind::IdleInhibitManager,
            GlobalKind::CursorShapeManager => ObjectKind::CursorShapeManager,
            GlobalKind::Exporter => ObjectKind::Exporter,
            GlobalKind::Importer => ObjectKind::Importer,
            GlobalKind::AgentManager => ObjectKind::AgentManager,
            GlobalKind::AgentContext => ObjectKind::AgentContext,
            GlobalKind::AgentOps => ObjectKind::AgentOps,
            GlobalKind::AgentTreeBridge => ObjectKind::AgentTreeBridge,
            GlobalKind::Windows => ObjectKind::Windows,
            GlobalKind::ForeignToplevelList => ObjectKind::ForeignToplevelList(0),
            GlobalKind::VirtualKeyboardManager => ObjectKind::VirtualKeyboardManager,
            GlobalKind::VirtualPointerManager => ObjectKind::VirtualPointerManager,
            GlobalKind::WlrToplevelManager => ObjectKind::WlrToplevelManager(0),
            GlobalKind::OutputCaptureSourceManager => ObjectKind::OutputCaptureSourceManager,
            GlobalKind::ToplevelCaptureSourceManager => ObjectKind::ToplevelCaptureSourceManager,
            GlobalKind::XdgOutputManager => ObjectKind::XdgOutputManager,
            GlobalKind::ScreencopyManager => ObjectKind::ScreencopyManager,
            GlobalKind::CopyCaptureManager => ObjectKind::CopyCaptureManager,
            GlobalKind::Planted => {
                self.planted_binds += 1;
                ObjectKind::Unimplemented
            }
        };
        if kind == GlobalKind::ForeignToplevelList {
            let list_id = self.prepare_foreign_toplevel_list(client_id, id.id)?;
            let client = self.dispatching_client(client_id);
            client.create(
                fulcrum_wire::NewId(id.id),
                interface,
                info,
                id.version,
                ObjectKind::ForeignToplevelList(list_id),
            )?;
            self.finish_foreign_toplevel_list_bound(client_id, id.id, list_id);
            return Ok(());
        }
        if kind == GlobalKind::WlrToplevelManager {
            let manager = self.prepare_wlr_toplevel_manager(client_id, registry)?;
            let client = self.dispatching_client(client_id);
            client.create(
                fulcrum_wire::NewId(id.id),
                interface,
                info,
                id.version,
                ObjectKind::WlrToplevelManager(manager),
            )?;
            self.wlr_toplevel_manager_bound(client_id, id.id, id.version, manager);
            return Ok(());
        }
        if kind == GlobalKind::AgentContext
            && self.agent_context_watcher_count(client_id) >= crate::limits::CLIENT_AGENT_CONTEXT_WATCHERS
        {
            return Err(ProtocolError {
                object: registry,
                code: wl_display::error::NO_MEMORY,
                message: format!(
                    "too many crowbar_agent_context_v1 objects (limit {})",
                    crate::limits::CLIENT_AGENT_CONTEXT_WATCHERS
                ),
            });
        }
        if kind == GlobalKind::AgentOps
            && self.agent_ops_watcher_count(client_id) >= crate::limits::CLIENT_AGENT_OPS_WATCHERS
        {
            return Err(ProtocolError {
                object: registry,
                code: wl_display::error::NO_MEMORY,
                message: format!(
                    "too many crowbar_agent_ops_v1 objects (limit {})",
                    crate::limits::CLIENT_AGENT_OPS_WATCHERS
                ),
            });
        }
        if kind == GlobalKind::AgentTreeBridge {
            self.prepare_tree_bridge(registry)?;
        }
        let client = self.dispatching_client(client_id);
        client.create(fulcrum_wire::NewId(id.id), interface, info, id.version, object_kind)?;
        match kind {
            GlobalKind::Output(output) => self.output_bound(client_id, id.id, output),
            GlobalKind::Shm => self.shm_bound(client_id, id.id),
            GlobalKind::Seat => self.seat_bound(client_id, id.id),
            GlobalKind::Presentation => self.presentation_bound(client_id, id.id),
            GlobalKind::AgentContext => self.agent_context_bound(client_id, id.id),
            GlobalKind::AgentOps => self.agent_ops_bound(client_id, id.id),
            GlobalKind::AgentTreeBridge => self.tree_bridge_bound(client_id, id.id),
            _ => {}
        }
        Ok(())
    }
}
