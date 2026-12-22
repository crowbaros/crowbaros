//! `wl_registry.bind`: the object a client gets for a global it is offered.

use fulcrum_wire::{DynamicNewId, protocol::wayland::wl_display};

use crate::{
    State,
    client::{ObjectKind, ProtocolError},
    identity::Identity,
    model::{globals::GlobalKind, ids::ClientId},
    policy,
};

impl State {
    /// `wl_registry.bind`: makes the object, if the client is offered the
    /// global, names its interface, and asks for a version it has.
    pub(crate) fn bind(
        &mut self,
        client_id: ClientId,
        registry: u32,
        name: u32,
        id: DynamicNewId,
    ) -> Result<(), ProtocolError> {
        let identity: Identity = match self.client(client_id) {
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
            GlobalKind::KdeDecorationManager => ObjectKind::KdeDecorationManager,
            GlobalKind::DecorationManager => ObjectKind::DecorationManager,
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
            GlobalKind::PointerGestures => ObjectKind::PointerGestures,
            GlobalKind::IdleInhibitManager => ObjectKind::IdleInhibitManager,
            GlobalKind::CursorShapeManager => ObjectKind::CursorShapeManager,
            GlobalKind::Exporter => ObjectKind::Exporter,
            GlobalKind::Importer => ObjectKind::Importer,
            GlobalKind::Activation => ObjectKind::Activation,
            GlobalKind::AgentManager => ObjectKind::AgentManager(Vec::new()),
            GlobalKind::AgentContext => ObjectKind::AgentContext,
            GlobalKind::AgentOps => ObjectKind::AgentOps,
            GlobalKind::AgentTreeBridge => ObjectKind::AgentTreeBridge,
            GlobalKind::AppTree => ObjectKind::AppTree,
            GlobalKind::Windows => ObjectKind::Windows,
            GlobalKind::ForeignToplevelList => ObjectKind::ForeignToplevelList(0),
            GlobalKind::VirtualKeyboardManager => ObjectKind::VirtualKeyboardManager,
            GlobalKind::VirtualPointerManager => ObjectKind::VirtualPointerManager,
            GlobalKind::WlrToplevelManager => ObjectKind::WlrToplevelManager(0),
            GlobalKind::OutputCaptureSourceManager => ObjectKind::OutputCaptureSourceManager,
            GlobalKind::ToplevelCaptureSourceManager => ObjectKind::ToplevelCaptureSourceManager,
            GlobalKind::RecorderSourceManager => ObjectKind::RecorderSourceManager,
            GlobalKind::XdgOutputManager => ObjectKind::XdgOutputManager,
            GlobalKind::ScreencopyManager => ObjectKind::ScreencopyManager,
            GlobalKind::CopyCaptureManager => ObjectKind::CopyCaptureManager,
            #[cfg(any(test, feature = "test-support"))]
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
            GlobalKind::KdeDecorationManager => self.kde_decoration_bound(client_id, id.id),
            GlobalKind::Shm => self.shm_bound(client_id, id.id),
            GlobalKind::Seat => self.seat_bound(client_id, id.id),
            GlobalKind::Presentation => self.presentation_bound(client_id, id.id),
            GlobalKind::AgentContext => self.agent_context_bound(client_id, id.id),
            GlobalKind::AgentOps => self.agent_ops_bound(client_id, id.id),
            GlobalKind::AgentTreeBridge => self.tree_bridge_bound(client_id, id.id),
            GlobalKind::RecorderSourceManager => self.recorder_source_manager_bound(client_id, id.id),
            _ => {}
        }
        Ok(())
    }
}
