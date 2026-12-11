use std::collections::HashMap;

use crate::model::ids::{ClientId, SurfaceId, WlrHandleId, WlrManagerId};

pub(crate) struct Manager {
    pub(crate) client: ClientId,
    pub(crate) object: u32,
    pub(crate) version: u32,
    pub(crate) thread_socket: u64,
    /// The handle for each window this manager lists. `None` remembers that
    /// the client destroyed a live handle while its window stayed in sight,
    /// so the window is not announced again until it leaves and comes back,
    /// as for `ext_foreign_toplevel_list_v1`.
    pub(crate) handles: HashMap<SurfaceId, Option<WlrHandleId>>,
}

pub(crate) struct Handle {
    pub(crate) manager: WlrManagerId,
    pub(crate) client: ClientId,
    pub(crate) object: u32,
    pub(crate) thread_socket: u64,
    pub(crate) surface: SurfaceId,
    pub(crate) closed: bool,
    pub(crate) title: String,
    pub(crate) app_id: String,
    pub(crate) activated: bool,
    pub(crate) minimized: bool,
}

#[derive(Default)]
pub(crate) struct WlrToplevels {
    pub(crate) managers: HashMap<WlrManagerId, Manager>,
    pub(crate) handles: HashMap<WlrHandleId, Handle>,
    next_id: u64,
}

impl WlrToplevels {
    pub(crate) fn is_empty(&self) -> bool {
        self.managers.is_empty() && self.handles.values().all(|h| h.closed)
    }

    pub(crate) fn next(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }
}
