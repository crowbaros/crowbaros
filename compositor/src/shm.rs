//! Shared-memory buffers: `wl_shm`, `wl_shm_pool`, and `wl_buffer`.
//!
//! A client makes a pool from a file it shares, and buffers inside it. When a
//! surface commits a buffer, the compositor copies its pixels and releases it
//! at once, so the client may draw into it again. Every read of the pool goes
//! through positioned file I/O: a client that truncates its file
//! gets a protocol error, and the compositor goes on.
//!
//! A dma-buf the GPU imported is not copied: the surface shows it where it
//! is, and the compositor releases it once other content replaces it.

use std::{borrow::Cow, rc::Rc};

use fulcrum_sys::{
    gles::{Target, Texture},
    shm::BufferFile,
};
use fulcrum_wire::protocol::wayland::{wl_buffer, wl_shm, wl_shm_pool};

use crate::{
    State,
    client::{ClientId, ObjectKind, ProtocolError},
    image::{Image, format},
    surface::{Content, GpuContent},
};

/// The largest pool, in bytes. The declared size can exceed the pixels in
/// use: `foot` reserves a sparse 512 MiB so it can scroll by moving a buffer's
/// offset.
pub const MAX_POOL_SIZE: usize = 1024 * 1024 * 1024;

pub(crate) type PoolId = u64;
pub(crate) type BufferId = u64;

pub(crate) struct Pool {
    /// Its client, whose budget of shared memory it counts against.
    pub client: ClientId,
    file: BufferFile,
    /// Buffers made from it that still exist. A pool the client destroyed
    /// lives until its last buffer goes.
    buffers: usize,
    object_alive: bool,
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
    offset: usize,
    width: i32,
    height: i32,
    stride: i32,
    format: u32,
    /// How many surfaces' contents show it, uncopied. It is released when
    /// none does.
    held: usize,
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
        }
    }

    pub(crate) fn size(&self) -> (i32, i32) {
        (self.width, self.height)
    }
}

impl State {
    pub(crate) fn next_resource(&mut self) -> u64 {
        self.next_resource += 1;
        self.next_resource
    }

    /// A client bound `wl_shm`: tells it the formats.
    pub(crate) fn shm_bound(&mut self, client_id: ClientId, object: u32) {
        if let Some(client) = self.clients.get_mut(&client_id) {
            for format in [format::ARGB8888, format::XRGB8888] {
                client.send(object, wl_shm::Event::Format { format });
            }
        }
    }

    pub(crate) fn shm_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        request: wl_shm::Request,
    ) -> Result<(), ProtocolError> {
        let wl_shm::Request::CreatePool { id, fd, size } = request else {
            // Release: the dispatch destroys the object.
            return Ok(());
        };
        let fail = |code, message: String| ProtocolError { object, code, message };
        let size = usize::try_from(size)
            .ok()
            .filter(|size| *size > 0 && *size <= MAX_POOL_SIZE)
            .ok_or_else(|| fail(wl_shm::error::INVALID_STRIDE, format!("invalid pool size {size}")))?;
        self.may_make_pool(client_id, size).map_err(|over| {
            fail(
                fulcrum_wire::protocol::wayland::wl_display::error::NO_MEMORY,
                format!("no pool: {over}"),
            )
        })?;
        let file = BufferFile::new(fd, size)
            .map_err(|error| fail(wl_shm::error::INVALID_FD, format!("could not open the pool: {error}")))?;
        let pool = self.next_resource();
        let client = self.dispatching_client(client_id);
        client.create(
            id,
            Cow::Borrowed(wl_shm_pool::NAME),
            Some(&wl_shm_pool::INFO),
            client.objects.get(&object).map_or(1, |object| object.version),
            ObjectKind::Pool(pool),
        )?;
        self.pools.insert(
            pool,
            Pool {
                client: client_id,
                file,
                buffers: 0,
                object_alive: true,
            },
        );
        Ok(())
    }

    pub(crate) fn pool_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        pool_id: PoolId,
        request: wl_shm_pool::Request,
    ) -> Result<(), ProtocolError> {
        let fail = |code, message: String| ProtocolError { object, code, message };
        match request {
            wl_shm_pool::Request::CreateBuffer {
                id,
                offset,
                width,
                height,
                stride,
                format,
            } => {
                if format != format::ARGB8888 && format != format::XRGB8888 {
                    return Err(fail(
                        wl_shm::error::INVALID_FORMAT,
                        format!("invalid format {format:#x}"),
                    ));
                }
                let pool_size = self.pools.get(&pool_id).map_or(0, Pool::size);
                let end = (offset >= 0 && width > 0 && height > 0)
                    .then(|| i64::from(width) * 4)
                    .filter(|row| i64::from(stride) >= *row)
                    .and_then(|_| i64::from(stride).checked_mul(i64::from(height)))
                    .and_then(|bytes| bytes.checked_add(i64::from(offset)));
                if end.is_none_or(|end| end > pool_size as i64) {
                    return Err(fail(
                        wl_shm::error::INVALID_STRIDE,
                        format!(
                            "invalid buffer: offset {offset}, {width}x{height}, stride {stride}, in a pool of {pool_size}"
                        ),
                    ));
                }
                self.may_make_buffer(client_id).map_err(|over| ProtocolError {
                    object: 1,
                    code: fulcrum_wire::protocol::wayland::wl_display::error::NO_MEMORY,
                    message: format!("no buffer: {over}"),
                })?;
                let buffer = self.next_resource();
                let client = self.dispatching_client(client_id);
                client.create(
                    id,
                    Cow::Borrowed(wl_buffer::NAME),
                    Some(&wl_buffer::INFO),
                    1,
                    ObjectKind::Buffer(buffer),
                )?;
                if let Some(pool) = self.pools.get_mut(&pool_id) {
                    pool.buffers += 1;
                }
                self.buffers.insert(
                    buffer,
                    Buffer::new(
                        client_id,
                        id.0,
                        Source::Pool(pool_id),
                        offset as usize,
                        (width, height),
                        stride,
                        format,
                    ),
                );
                Ok(())
            }
            wl_shm_pool::Request::Destroy => {
                if let Some(pool) = self.pools.get_mut(&pool_id) {
                    pool.object_alive = false;
                }
                self.drop_pool_if_unused(pool_id);
                Ok(())
            }
            wl_shm_pool::Request::Resize { size } => {
                let size = usize::try_from(size).unwrap_or(0);
                let growth = size.saturating_sub(self.pools.get(&pool_id).map_or(0, Pool::size));
                self.may_grow_pool(client_id, growth).map_err(|over| {
                    fail(
                        fulcrum_wire::protocol::wayland::wl_display::error::NO_MEMORY,
                        format!("the pool cannot grow: {over}"),
                    )
                })?;
                let Some(pool) = self.pools.get_mut(&pool_id) else {
                    return Ok(());
                };
                if size < pool.size() {
                    return Err(fail(wl_shm::error::INVALID_STRIDE, "shrinking pool invalid".into()));
                }
                if size > MAX_POOL_SIZE {
                    return Err(fail(wl_shm::error::INVALID_STRIDE, format!("invalid pool size {size}")));
                }
                pool.file
                    .grow(size)
                    .map_err(|error| fail(wl_shm::error::INVALID_FD, format!("could not resize the pool: {error}")))
            }
        }
    }

    /// The client destroyed a buffer, or the client is gone.
    pub(crate) fn forget_buffer(&mut self, buffer: BufferId) {
        if let Some(buffer) = self.buffers.remove(&buffer)
            && let Source::Pool(pool) = buffer.source
        {
            if let Some(pool_state) = self.pools.get_mut(&pool) {
                pool_state.buffers -= 1;
            }
            self.drop_pool_if_unused(pool);
        }
    }

    /// The client destroyed a pool's object, or the client is gone.
    pub(crate) fn forget_pool(&mut self, pool: PoolId) {
        if let Some(pool_state) = self.pools.get_mut(&pool) {
            pool_state.object_alive = false;
        }
        self.drop_pool_if_unused(pool);
    }

    fn drop_pool_if_unused(&mut self, pool: PoolId) {
        if self
            .pools
            .get(&pool)
            .is_some_and(|pool| !pool.object_alive && pool.buffers == 0)
        {
            self.pools.remove(&pool);
        }
    }

    /// What a committed buffer shows. Pixels are copied and the buffer is
    /// released at once; a dma-buf the GPU imported is held, uncopied, until
    /// [`State::let_go`]. A pool whose file the client truncated is a
    /// protocol error on the buffer.
    pub(crate) fn take_content(&mut self, buffer_id: BufferId) -> Result<Content, ProtocolError> {
        let Some(buffer) = self.buffers.get_mut(&buffer_id) else {
            return Err(ProtocolError {
                object: 1,
                code: fulcrum_wire::protocol::wayland::wl_display::error::INVALID_OBJECT,
                message: "committed buffer does not exist".into(),
            });
        };
        let (client_id, object) = (buffer.client, buffer.object);
        let (offset, width, height, stride, format) =
            (buffer.offset, buffer.width, buffer.height, buffer.stride, buffer.format);
        let file = match &mut buffer.source {
            Source::Pool(pool) => match self.pools.get(pool) {
                Some(pool) => &pool.file,
                None => {
                    return Err(ProtocolError {
                        object,
                        code: fulcrum_wire::protocol::wayland::wl_display::error::INVALID_OBJECT,
                        message: "buffer pool no longer exists".into(),
                    });
                }
            },
            Source::Dmabuf { file } => file,
            Source::Gpu { texture, .. } => {
                buffer.held += 1;
                return Ok(Content::Gpu(GpuContent {
                    texture: texture.clone(),
                    size: (width, height),
                    buffer: buffer_id,
                    release: None,
                }));
            }
        };
        let mut image = Image::new(width, height);
        file.read_pixels(offset, stride as usize, width as usize, &mut image.pixels)
            .map_err(|error| ProtocolError {
                object,
                code: wl_shm::error::INVALID_FD,
                message: format!("error accessing SHM buffer: {error}"),
            })?;
        let alpha = if format == format::XRGB8888 { 0xff00_0000 } else { 0 };
        for pixel in &mut image.pixels {
            *pixel = u32::from_le(*pixel) | alpha;
        }
        if let Some(client) = self.clients.get_mut(&client_id) {
            client.send(object, wl_buffer::Event::Release);
        }
        Ok(Content::Copied(image))
    }

    /// Content a surface no longer shows. A dma-buf it held is done with:
    /// its release point is signalled, and the buffer is released once no
    /// surface shows it.
    pub(crate) fn let_go(&mut self, content: Option<Content>) {
        let Some(Content::Gpu(gpu)) = content else {
            return;
        };
        State::signal_release(gpu.release);
        let Some(buffer) = self.buffers.get_mut(&gpu.buffer) else {
            return;
        };
        buffer.held = buffer.held.saturating_sub(1);
        if buffer.held == 0
            && let Some(client) = self.clients.get_mut(&buffer.client)
        {
            client.send(buffer.object, wl_buffer::Event::Release);
        }
    }

    /// Whether a buffer is shown without a copy, so that showing it costs no
    /// pixels of the client's budget.
    pub(crate) fn on_gpu(&self, buffer: BufferId) -> bool {
        self.buffers
            .get(&buffer)
            .is_some_and(|buffer| matches!(buffer.source, Source::Gpu { .. }))
    }

    pub(crate) fn buffer_size(&self, buffer: BufferId) -> Option<(i32, i32)> {
        self.buffers.get(&buffer).map(Buffer::size)
    }

    /// Whether `buffer_id` is a valid capture destination matching `size`:
    /// either a shared-memory buffer (`ARGB8888`/`XRGB8888`) or a GPU-imported
    /// renderable dma-buf advertised by this compositor. Rejects any buffer
    /// currently held by a live `wl_surface` so capture cannot overwrite a
    /// surface or create a GLES rendering feedback loop.
    pub(crate) fn capture_buffer_kind(&self, buffer_id: BufferId, size: (i32, i32)) -> Option<CaptureBufferKind> {
        let buffer = self.buffers.get(&buffer_id)?;
        if buffer.held > 0 {
            return None;
        }
        if self.is_valid_shm_capture_buffer(buffer_id, size) {
            return Some(CaptureBufferKind::Shm);
        }
        if (buffer.width, buffer.height) != size {
            return None;
        }
        let Source::Gpu {
            texture,
            fourcc,
            modifier,
            ..
        } = &buffer.source
        else {
            return None;
        };
        if texture.is_external() || !self.is_renderable_capture_dmabuf(*fourcc, *modifier) {
            return None;
        }
        Some(CaptureBufferKind::Dmabuf)
    }

    /// Ensures a GPU dma-buf capture buffer has a live GLES render target
    /// cached on it and temporarily takes ownership of that target for a draw.
    pub(crate) fn take_dmabuf_capture_target(&mut self, buffer_id: BufferId) -> Result<Target, &'static str> {
        let gles = self
            .dmabufs
            .gpu_context()
            .ok_or("GPU renderer unavailable for dma-buf capture")?;
        let buffer = self
            .buffers
            .get_mut(&buffer_id)
            .ok_or("capture dma-buf no longer exists")?;
        let Source::Gpu {
            texture,
            fourcc,
            modifier,
            capture_target,
        } = &mut buffer.source
        else {
            return Err("capture buffer is not a GPU dma-buf");
        };
        if let Some(target) = capture_target.take() {
            return Ok(target);
        }
        gles.target_from_texture(texture).map_err(|err| {
            crate::log::warning!(
                "capture dma-buf target rejected fourcc={:#010x} modifier={:#018x}: {err}",
                *fourcc,
                *modifier
            );
            "dma-buf cannot be used as a GLES render target"
        })
    }

    /// Returns a borrowed dma-buf capture render target to its buffer's cache.
    pub(crate) fn restore_dmabuf_capture_target(&mut self, buffer_id: BufferId, target: Target) {
        if let Some(buffer) = self.buffers.get_mut(&buffer_id)
            && let Source::Gpu { capture_target, .. } = &mut buffer.source
        {
            *capture_target = Some(target);
        }
    }

    /// Whether `buffer_id` is an SHM `wl_buffer` matching `size` and a
    /// supported capture pixel format (`ARGB8888` or `XRGB8888`).
    pub(crate) fn is_valid_shm_capture_buffer(&self, buffer_id: BufferId, size: (i32, i32)) -> bool {
        let Some(buffer) = self.buffers.get(&buffer_id) else {
            return false;
        };
        let Source::Pool(pool_id) = buffer.source else {
            return false;
        };
        if !self.pools.contains_key(&pool_id) {
            return false;
        }
        (buffer.width, buffer.height) == size
            && (buffer.format == format::ARGB8888 || buffer.format == format::XRGB8888)
    }

    pub(crate) fn matches_screencopy_buffer(&self, id: BufferId, size: (i32, i32)) -> bool {
        self.is_valid_shm_capture_buffer(id, size)
            && self
                .buffers
                .get(&id)
                .is_some_and(|b| b.format == format::ARGB8888 && Some(b.stride) == size.0.checked_mul(4))
    }

    /// Writes a rendered capture [`Image`] into a client-supplied shared-memory
    /// `wl_buffer`.
    pub(crate) fn write_capture_buffer(&self, buffer_id: BufferId, image: &Image) -> std::io::Result<()> {
        let Some(buffer) = self.buffers.get(&buffer_id) else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "capture buffer no longer exists",
            ));
        };
        if (buffer.width, buffer.height) != (image.width, image.height) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "capture buffer size mismatch",
            ));
        }
        let Source::Pool(pool_id) = buffer.source else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "capture buffer is not shared memory",
            ));
        };
        let Some(pool) = self.pools.get(&pool_id) else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "capture buffer pool no longer exists",
            ));
        };
        let alpha_mask = if buffer.format == format::XRGB8888 {
            0xff00_0000
        } else {
            0
        };
        if alpha_mask == 0 && cfg!(target_endian = "little") {
            pool.file.write_pixels(
                buffer.offset,
                buffer.stride as usize,
                buffer.width as usize,
                &image.pixels,
            )
        } else {
            let encoded: Vec<u32> = image.pixels.iter().map(|&px| (px | alpha_mask).to_le()).collect();
            pool.file
                .write_pixels(buffer.offset, buffer.stride as usize, buffer.width as usize, &encoded)
        }
    }
}
