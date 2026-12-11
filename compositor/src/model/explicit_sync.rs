use std::{collections::HashMap, os::fd::OwnedFd, rc::Rc};

use fulcrum_sys::syncobj::Timeline;

use crate::model::{
    ids::{BufferId, SurfaceId, TimelineId},
    surface::Pending,
};

/// A commit held until its acquire point or implicit dma-buf read fence is
/// signalled.
pub(crate) struct Held {
    pub state: Pending,
    /// Readable once the acquire point or implicit dma-buf fence is signalled.
    pub event: OwnedFd,
    /// The buffer kept alive across `wl_buffer.destroy` while this commit waits.
    pub held_buffer: Option<BufferId>,
}

#[derive(Default)]
pub(crate) struct ExplicitSync {
    /// The DRM device the timelines are imported on. Each timeline shares
    /// this descriptor, so importing one takes no descriptor.
    pub(crate) device: Option<Rc<OwnedFd>>,
    pub timelines: HashMap<TimelineId, Rc<Timeline>>,
    pub(crate) next: TimelineId,
    pub held: HashMap<SurfaceId, Held>,
}
