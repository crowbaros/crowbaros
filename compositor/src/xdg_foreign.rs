//! xdg-foreign: one client names its window to another, so that the other
//! can make a dialog that window's child, as a portal's file picker does for
//! the app that asked for it (CrowbarOS ADR 0041).
//!
//! A client exports one of its toplevels with `zxdg_exporter_v2` and is sent
//! a handle: random bytes, written out, that no other client can guess. It
//! passes the handle on as it likes. Another client imports the handle with
//! `zxdg_importer_v2` and makes the window it names the parent of one of its
//! own toplevels. That parent is the same as one `xdg_toplevel.set_parent`
//! gives: the child opens over its parent and stays above it (see
//! `windows.rs`).
//!
//! A handle that is unknown, or whose window or export has gone, does
//! nothing: its import is told it is destroyed, and the parent it gave is
//! taken back. Nothing one client does here ends another. Each client may
//! hold [`crate::limits::CLIENT_EXPORTS`] exports. The table offers both
//! globals to every client (ADR 0032).

use std::{borrow::Cow, collections::HashMap};

use fulcrum_wire::protocol::{
    wayland::wl_display,
    xdg_foreign_unstable_v2::{zxdg_exported_v2, zxdg_exporter_v2, zxdg_imported_v2, zxdg_importer_v2},
};

use crate::{
    State,
    client::{ClientId, ObjectKind, ProtocolError},
    surface::SurfaceId,
};

/// The `zxdg_exporter_v2` and `zxdg_importer_v2` version Fulcrum offers.
pub const XDG_FOREIGN_VERSION: u32 = 1;

/// Random bytes in a handle: 128 bits, written as hex.
const HANDLE_BYTES: usize = 16;

pub(crate) type ExportId = u64;
pub(crate) type ImportId = u64;

/// One exported toplevel.
struct Export {
    client: ClientId,
    surface: SurfaceId,
    handle: String,
}

/// One import of a handle.
struct Import {
    client: ClientId,
    object: u32,
    /// The export it names, while that export lasts.
    export: Option<ExportId>,
}

#[derive(Default)]
pub(crate) struct Foreign {
    exports: HashMap<ExportId, Export>,
    handles: HashMap<String, ExportId>,
    imports: HashMap<ImportId, Import>,
    /// For each toplevel whose parent an import gave, the imports that
    /// still hold that parent. A parent set or changed any other way is
    /// held by no import, and the toplevel is not here.
    given: HashMap<SurfaceId, Vec<ImportId>>,
}

impl Foreign {
    /// The window an import names, while its export lasts.
    fn parent_given_by(&self, import: &Import) -> Option<SurfaceId> {
        import
            .export
            .and_then(|export| self.exports.get(&export))
            .map(|export| export.surface)
    }

    /// A toplevel's parent was set or changed by something other than an
    /// import: no import holds it any longer.
    pub(crate) fn parent_changed(&mut self, child: SurfaceId) {
        self.given.remove(&child);
    }

    /// How many exports a client holds.
    pub(crate) fn exports_held(&self, client_id: ClientId) -> usize {
        self.exports
            .values()
            .filter(|export| export.client == client_id)
            .count()
    }
}

impl State {
    pub(crate) fn exporter_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        request: zxdg_exporter_v2::Request,
    ) -> Result<(), ProtocolError> {
        let zxdg_exporter_v2::Request::ExportToplevel { id, surface } = request else {
            return Ok(());
        };
        let surface_id = self
            .surface_of(client_id, surface)
            .expect("the dispatch checked the argument's interface");
        if !self.is_toplevel(surface_id) {
            return Err(ProtocolError {
                object,
                code: zxdg_exporter_v2::error::INVALID_SURFACE,
                message: format!("wl_surface#{} is not an xdg_toplevel", surface.0),
            });
        }
        self.may_export(client_id).map_err(|over| ProtocolError {
            object: 1,
            code: wl_display::error::NO_MEMORY,
            message: format!("no export: {over}"),
        })?;
        let handle = self.new_handle()?;
        let export = self.next_resource();
        let client = self.clients.get_mut(&client_id).expect("the client is dispatching");
        client.create(
            id,
            Cow::Borrowed(zxdg_exported_v2::NAME),
            Some(&zxdg_exported_v2::INFO),
            1,
            ObjectKind::Exported(export),
        )?;
        client.send(id.0, zxdg_exported_v2::Event::Handle { handle: handle.clone() });
        self.foreign.handles.insert(handle.clone(), export);
        self.foreign.exports.insert(
            export,
            Export {
                client: client_id,
                surface: surface_id,
                handle,
            },
        );
        Ok(())
    }

    /// A handle no export has: random bytes from the kernel, written as hex.
    fn new_handle(&self) -> Result<String, ProtocolError> {
        loop {
            let mut bytes = [0u8; HANDLE_BYTES];
            let mut filled = 0;
            while filled < bytes.len() {
                filled += rustix::rand::getrandom(&mut bytes[filled..], rustix::rand::GetRandomFlags::empty())
                    .map_err(|error| ProtocolError {
                        object: 1,
                        code: wl_display::error::IMPLEMENTATION,
                        message: format!("no random bytes for a handle: {error}"),
                    })?;
            }
            let handle: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
            if !self.foreign.handles.contains_key(&handle) {
                return Ok(handle);
            }
        }
    }

    pub(crate) fn importer_request(
        &mut self,
        client_id: ClientId,
        request: zxdg_importer_v2::Request,
    ) -> Result<(), ProtocolError> {
        let zxdg_importer_v2::Request::ImportToplevel { id, handle } = request else {
            return Ok(());
        };
        let import = self.next_resource();
        let export = self.foreign.handles.get(&handle).copied();
        let client = self.clients.get_mut(&client_id).expect("the client is dispatching");
        client.create(
            id,
            Cow::Borrowed(zxdg_imported_v2::NAME),
            Some(&zxdg_imported_v2::INFO),
            1,
            ObjectKind::Imported(import),
        )?;
        if export.is_none() {
            client.send(id.0, zxdg_imported_v2::Event::Destroyed);
        }
        self.foreign.imports.insert(
            import,
            Import {
                client: client_id,
                object: id.0,
                export,
            },
        );
        Ok(())
    }

    pub(crate) fn imported_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        import: ImportId,
        request: zxdg_imported_v2::Request,
    ) -> Result<(), ProtocolError> {
        let zxdg_imported_v2::Request::SetParentOf { surface } = request else {
            self.forget_import(import);
            return Ok(());
        };
        let child = self
            .surface_of(client_id, surface)
            .expect("the dispatch checked the argument's interface");
        if !self.is_toplevel(child) {
            return Err(ProtocolError {
                object,
                code: zxdg_imported_v2::error::INVALID_SURFACE,
                message: format!("wl_surface#{} is not an xdg_toplevel", surface.0),
            });
        }
        let Some(parent) = self
            .foreign
            .imports
            .get(&import)
            .and_then(|import| self.foreign.parent_given_by(import))
        else {
            // The handle named nothing, or no longer does: the import was
            // told so, and the request does nothing.
            return Ok(());
        };
        // A toplevel may not be its own ancestor. The other client's
        // windows decide part of the chain, so a link that would close a
        // loop is not made, and no client is ended for it.
        if self.is_ancestor_or_self(child, parent) {
            crate::log::debug!("xdg-foreign: surface {child} would be its own ancestor; parent not set");
            return Ok(());
        }
        let Some(xdg) = self.xdg.get_mut(&child) else {
            return Ok(());
        };
        let had = xdg.toplevel.parent.replace(parent);
        // Imports of the same window that gave this parent before hold it
        // too. A different parent before was someone else's doing, and no
        // import holds what replaced it.
        let holders = self.foreign.given.entry(child).or_default();
        if had != Some(parent) {
            holders.clear();
        }
        if !holders.contains(&import) {
            holders.push(import);
        }
        self.lift_children(parent);
        Ok(())
    }

    /// An exported object is destroyed, or its client is gone: each import
    /// of it is told, and the parents they gave are taken back.
    pub(crate) fn forget_export(&mut self, export: ExportId) {
        let Some(gone) = self.foreign.exports.remove(&export) else {
            return;
        };
        self.foreign.handles.remove(&gone.handle);
        let imports: Vec<ImportId> = self
            .foreign
            .imports
            .iter()
            .filter(|(_, import)| import.export == Some(export))
            .map(|(id, _)| *id)
            .collect();
        for id in imports {
            let import = self.foreign.imports.get_mut(&id).expect("listed above");
            import.export = None;
            let (client, object) = (import.client, import.object);
            self.take_back_parents(id);
            if let Some(client) = self.clients.get_mut(&client) {
                client.send(object, zxdg_imported_v2::Event::Destroyed);
            }
        }
    }

    /// A toplevel is gone, or is no longer a toplevel: its exports go, and
    /// no import holds a parent for it any longer.
    pub(crate) fn forget_foreign_toplevel(&mut self, surface: SurfaceId) {
        self.foreign.given.remove(&surface);
        self.forget_exports_of(surface);
    }

    fn forget_exports_of(&mut self, surface: SurfaceId) {
        let exports: Vec<ExportId> = self
            .foreign
            .exports
            .iter()
            .filter(|(_, export)| export.surface == surface)
            .map(|(id, _)| *id)
            .collect();
        for export in exports {
            self.forget_export(export);
        }
    }

    /// An imported object is destroyed, or its client is gone: the parents
    /// it gave are taken back.
    pub(crate) fn forget_import(&mut self, import: ImportId) {
        if self.foreign.imports.remove(&import).is_some() {
            self.take_back_parents(import);
        }
    }

    /// Clears each parent an import still holds, unless another import
    /// holds it too.
    fn take_back_parents(&mut self, import: ImportId) {
        let mut released = Vec::new();
        self.foreign.given.retain(|child, holders| {
            holders.retain(|holder| *holder != import);
            if holders.is_empty() {
                released.push(*child);
            }
            !holders.is_empty()
        });
        for child in released {
            if let Some(xdg) = self.xdg.get_mut(&child) {
                xdg.toplevel.parent = None;
            }
        }
    }

    /// How many exports and imports the compositor holds, and how many
    /// parents the imports hold.
    #[doc(hidden)]
    pub fn foreign_counts(&self) -> (usize, usize, usize) {
        let children = self.foreign.given.values().map(Vec::len).sum();
        (self.foreign.exports.len(), self.foreign.imports.len(), children)
    }
}
