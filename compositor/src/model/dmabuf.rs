use std::{collections::HashMap, os::fd::OwnedFd};

use fulcrum_sys::gles::Gles;

use crate::model::ids::ParamsId;

/// One plane a client added.
pub(crate) struct Plane {
    pub fd: OwnedFd,
    pub(crate) offset: u32,
    pub(crate) stride: u32,
    pub(crate) modifier: u64,
}

/// A `zwp_linux_buffer_params_v1`: planes on their way to a buffer.
#[derive(Default)]
pub(crate) struct Params {
    pub planes: [Option<Plane>; 4],
    pub(crate) used: bool,
}

#[derive(Default)]
pub(crate) struct Dmabufs {
    pub params: HashMap<ParamsId, Params>,
    pub(crate) next: ParamsId,
    /// The format table, sealed, and its size.
    pub(crate) table: Option<(OwnedFd, u32)>,
    /// What the table lists, in its order.
    pub(crate) formats: Vec<(u32, u64)>,
    /// Renderable dma-buf `(fourcc, modifiers)` pairs advertised to
    /// `ext_image_copy_capture_session_v1` clients when GPU rendering is active.
    pub(crate) capture_formats: Vec<(u32, Vec<u64>)>,
    /// The `dev_t` of the device clients should allocate on.
    pub(crate) device: u64,
    /// The GPU that imports dma-bufs: the renderer's.
    pub(crate) gpu: Option<Gles>,
    /// For the tests, whose machines have no dma-bufs to make: memfds go to
    /// the GPU's import too.
    pub(crate) import_memfds: bool,
}

impl Dmabufs {
    /// Descriptors a client's params hold.
    pub(crate) fn params_descriptors(&self, params: ParamsId) -> usize {
        self.params
            .get(&params)
            .map_or(0, |params| params.planes.iter().filter(|plane| plane.is_some()).count())
    }

    pub(crate) fn gpu_context(&self) -> Option<Gles> {
        self.gpu.clone()
    }
}
