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
    xdg::XdgRole,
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

/// One import of a handle, and the toplevels it made children.
struct Import {
    client: ClientId,
    object: u32,
    /// The export it names, while that export lasts.
    export: Option<ExportId>,
    children: Vec<SurfaceId>,
}

#[derive(Default)]
pub(crate) struct Foreign {
    exports: HashMap<ExportId, Export>,
    handles: HashMap<String, ExportId>,
    imports: HashMap<ImportId, Import>,
}

impl Foreign {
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
            object,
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
                children: Vec::new(),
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
            .and_then(|import| import.export)
            .and_then(|export| self.foreign.exports.get(&export))
            .map(|export| export.surface)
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
        if let Some(xdg) = self.xdg.get_mut(&child) {
            xdg.toplevel.parent = Some(parent);
        }
        let record = self.foreign.imports.get_mut(&import).expect("found above");
        if !record.children.contains(&child) {
            record.children.push(child);
        }
        self.lift_children(parent);
        Ok(())
    }

    fn is_toplevel(&self, surface: SurfaceId) -> bool {
        matches!(
            self.xdg.get(&surface).map(|xdg| xdg.role),
            Some(XdgRole::Toplevel { .. })
        )
    }

    /// Whether `ancestor` is `surface` or one of its parents.
    pub(crate) fn is_ancestor_or_self(&self, ancestor: SurfaceId, surface: SurfaceId) -> bool {
        let mut at = Some(surface);
        // Parents never form a loop; the bound only keeps a mistake from
        // hanging the compositor.
        for _ in 0..=self.xdg.len() {
            match at {
                Some(found) if found == ancestor => return true,
                Some(found) => at = self.xdg.get(&found).and_then(|xdg| xdg.toplevel.parent),
                None => return false,
            }
        }
        false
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
            let children = std::mem::take(&mut import.children);
            self.take_back_parent(gone.surface, &children);
            if let Some(client) = self.clients.get_mut(&client) {
                client.send(object, zxdg_imported_v2::Event::Destroyed);
            }
        }
    }

    /// A toplevel is gone, or is no longer a toplevel: its exports go.
    pub(crate) fn forget_exports_of(&mut self, surface: SurfaceId) {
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
        let Some(gone) = self.foreign.imports.remove(&import) else {
            return;
        };
        if let Some(parent) = gone
            .export
            .and_then(|export| self.foreign.exports.get(&export))
            .map(|export| export.surface)
        {
            self.take_back_parent(parent, &gone.children);
        }
    }

    /// Clears `parent` from children an import made, unless another import
    /// of the same window still gives it.
    fn take_back_parent(&mut self, parent: SurfaceId, children: &[SurfaceId]) {
        for child in children {
            let still_given = self.foreign.imports.values().any(|import| {
                import.children.contains(child)
                    && import
                        .export
                        .and_then(|export| self.foreign.exports.get(&export))
                        .is_some_and(|export| export.surface == parent)
            });
            if still_given {
                continue;
            }
            if let Some(xdg) = self.xdg.get_mut(child)
                && xdg.toplevel.parent == Some(parent)
            {
                xdg.toplevel.parent = None;
            }
        }
    }

    /// How many exports and imports the compositor holds.
    #[doc(hidden)]
    pub fn foreign_counts(&self) -> (usize, usize) {
        (self.foreign.exports.len(), self.foreign.imports.len())
    }
}
