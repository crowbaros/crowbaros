use std::{os::fd::OwnedFd, rc::Rc};

use fulcrum_sys::{
    gles::{Target, Texture},
    shm::BufferFile,
};

use crate::model::ids::{ClientId, PoolId};

pub(crate) struct Pool {
    /// Its client, whose budget of shared memory it counts against.
    pub client: ClientId,
    pub(crate) file: BufferFile,
    /// Buffers made from it that still exist. A pool the client destroyed
    /// lives until its last buffer goes.
    pub(crate) buffers: usize,
    pub(crate) object_alive: bool,
}

/// Where a buffer's pixels are.
pub(crate) enum Source {
    /// A region of a shared-memory pool.
    Pool(PoolId),
    /// A dma-buf of its own that the CPU copies (see `dmabuf.rs`).
    Dmabuf { file: BufferFile },
    /// A dma-buf the GPU imported, which it draws from where it is, and (when
    /// used as an `ext-image-copy-capture-v1` target) draws straight into with
    /// no CPU readback.
    Gpu {
        texture: Rc<Texture>,
        fourcc: u32,
        modifier: u64,
        capture_target: Option<Target>,
        dmabuf_fds: Vec<OwnedFd>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CaptureBufferKind {
    Shm,
    Dmabuf,
}

pub(crate) struct Buffer {
    pub client: ClientId,
    pub object: u32,
    pub source: Source,
    pub(crate) offset: usize,
    pub(crate) width: i32,
    pub(crate) height: i32,
    pub(crate) stride: i32,
    pub(crate) format: u32,
    /// How many surfaces' contents or in-flight GPU frames hold it, uncopied.
    /// It is released once none does.
    pub(crate) held: usize,
    /// How many held commits in `explicit_sync.held` reference this buffer.
    pub(crate) pending_holds: usize,
    /// Whether the client's `wl_buffer` protocol object is still alive.
    pub(crate) object_alive: bool,
}

impl Pool {
    /// Its declared size in bytes.
    pub(crate) fn size(&self) -> usize {
        self.file.len()
    }
}

impl Buffer {
    pub(crate) fn new(
        client: ClientId,
        object: u32,
        source: Source,
        offset: usize,
        size: (i32, i32),
        stride: i32,
        format: u32,
    ) -> Buffer {
        Buffer {
            client,
            object,
            source,
            offset,
            width: size.0,
            height: size.1,
            stride,
            format,
            held: 0,
            pending_holds: 0,
            object_alive: true,
        }
    }

    pub(crate) fn size(&self) -> (i32, i32) {
        (self.width, self.height)
    }
}
