use std::collections::HashMap;

use crate::model::ids::{ClientId, ExportId, ImportId, SurfaceId};

/// One exported toplevel.
pub(crate) struct Export {
    pub(crate) client: ClientId,
    pub(crate) surface: SurfaceId,
    pub(crate) handle: String,
}

/// One import of a handle.
pub(crate) struct Import {
    pub(crate) client: ClientId,
    pub(crate) object: u32,
    /// The export it names, while that export lasts.
    pub(crate) export: Option<ExportId>,
}

#[derive(Default)]
pub(crate) struct Foreign {
    pub(crate) exports: HashMap<ExportId, Export>,
    pub(crate) handles: HashMap<String, ExportId>,
    pub(crate) imports: HashMap<ImportId, Import>,
    /// For each toplevel whose parent an import gave, the imports that
    /// still hold that parent. A parent set or changed any other way is
    /// held by no import, and the toplevel is not here.
    pub(crate) given: HashMap<SurfaceId, Vec<ImportId>>,
}

impl Foreign {
    /// The window an import names, while its export lasts.
    pub(crate) fn parent_given_by(&self, import: &Import) -> Option<SurfaceId> {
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
