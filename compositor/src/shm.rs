//! Shared-memory buffers: `wl_shm`, `wl_shm_pool`, and `wl_buffer`.
//!
//! A client makes a pool from a file it shares, and buffers inside it. When a
//! surface commits a buffer, the compositor copies its pixels and releases it
//! at once, so the client may draw into it again. Every read of the pool goes
//! through positioned file I/O: a client that truncates its file
//! gets a protocol error, and the compositor goes on.
//!
//! A dma-buf the GPU imported is not copied: the surface shows it where it
//! is, and the compositor releases it once neither any surface nor any
//! in-flight GPU frame still holds it.

use std::{borrow::Cow, rc::Rc};

use fulcrum_sys::{gles::Target, shm::BufferFile};
use fulcrum_wire::protocol::wayland::{wl_buffer, wl_shm, wl_shm_pool};

use crate::{
    State,
    client::{ObjectKind, ProtocolError},
    geometry::Rect,
    image::{Image, format},
    model::{
        ids::{BufferId, ClientId, PoolId},
        shm::{Buffer, CaptureBufferKind, Pool, Source},
        surface::{Content, GpuContent},
    },
};

/// The largest pool, in bytes. The declared size can exceed the pixels in
/// use: `foot` reserves a sparse 512 MiB so it can scroll by moving a buffer's
/// offset.
pub const MAX_POOL_SIZE: usize = 1024 * 1024 * 1024;

impl State {
    /// A client bound `wl_shm`: tells it the formats.
    pub(crate) fn shm_bound(&mut self, client_id: ClientId, object: u32) {
        if let Some(client) = self.client_mut(client_id) {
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

    /// The client destroyed a buffer, or the client is gone. A buffer still
    /// referenced by a held commit stays alive until that commit is applied
    /// or discarded, while its protocol object is marked dead so no release
    /// event is sent on the destroyed ID.
    pub(crate) fn forget_buffer(&mut self, buffer: BufferId) {
        if let Some(state) = self.buffers.get_mut(&buffer) {
            state.object_alive = false;
            if state.pending_holds > 0 {
                return;
            }
        }
        self.remove_buffer_entry(buffer);
    }

    fn remove_buffer_entry(&mut self, buffer: BufferId) {
        if let Some(buffer) = self.buffers.remove(&buffer)
            && let Source::Pool(pool) = buffer.source
        {
            if let Some(pool_state) = self.pools.get_mut(&pool) {
                pool_state.buffers -= 1;
            }
            self.drop_pool_if_unused(pool);
        }
    }

    pub(crate) fn retain_held_buffer(&mut self, buffer: BufferId) {
        if let Some(state) = self.buffers.get_mut(&buffer) {
            state.pending_holds += 1;
        }
    }

    pub(crate) fn finish_held_buffer(&mut self, buffer: BufferId) {
        let should_remove = if let Some(state) = self.buffers.get_mut(&buffer) {
            state.pending_holds = state.pending_holds.saturating_sub(1);
            !state.object_alive && state.pending_holds == 0
        } else {
            false
        };
        if should_remove {
            self.remove_buffer_entry(buffer);
        }
    }

    pub(crate) fn discard_held_buffer(&mut self, buffer: BufferId, release_if_unused: bool) {
        let (should_remove, release_target) = if let Some(state) = self.buffers.get_mut(&buffer) {
            state.pending_holds = state.pending_holds.saturating_sub(1);
            let remove = !state.object_alive && state.pending_holds == 0;
            let release = (release_if_unused && state.object_alive && state.held == 0 && state.pending_holds == 0)
                .then_some((state.client, state.object));
            (remove, release)
        } else {
            (false, None)
        };
        if let Some((client_id, object)) = release_target
            && !self.any_surface_caches_buffer(buffer)
            && let Some(client) = self.client_mut(client_id)
        {
            client.send(object, wl_buffer::Event::Release);
        }
        if should_remove {
            self.remove_buffer_entry(buffer);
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
    /// [`State::let_go`]. When `reuse` provides the surface's previous image,
    /// its format, and buffer-coordinate damage rectangles, only the coalesced
    /// damaged pixels are read unless the pixel format changed, damage covers
    /// more than half of the buffer, or per-rectangle row reads would exceed
    /// `height`, in which case the whole buffer is read into the reused image
    /// in one call. A pool whose file the client truncated is a protocol error
    /// on the buffer.
    pub(crate) fn take_content(
        &mut self,
        buffer_id: BufferId,
        reuse: Option<(Image, u32, &[Rect])>,
        release: &mut Option<crate::model::timeline::Point>,
    ) -> Result<Content, ProtocolError> {
        let Some(buffer) = self.buffers.get_mut(&buffer_id) else {
            return Err(ProtocolError {
                object: 1,
                code: fulcrum_wire::protocol::wayland::wl_display::error::INVALID_OBJECT,
                message: "committed buffer does not exist".into(),
            });
        };
        let (client_id, object, object_alive) = (buffer.client, buffer.object, buffer.object_alive);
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
            Source::Gpu { texture, fourcc, .. } => {
                buffer.held += 1;
                return Ok(Content::Gpu(Rc::new(GpuContent {
                    texture: texture.clone(),
                    size: (width, height),
                    buffer: buffer_id,
                    opaque: *fourcc == fulcrum_sys::drm::FORMAT_XRGB8888,
                    release: release.take(),
                })));
            }
        };
        let copy_start = crate::timing::start();
        let alpha = if format == format::XRGB8888 { 0xff00_0000 } else { 0 };
        let read_error = |error| ProtocolError {
            object,
            code: wl_shm::error::INVALID_FD,
            message: format!("error accessing SHM buffer: {error}"),
        };
        let image = match reuse {
            Some((mut image, prev_format, damage)) if (image.width, image.height) == (width, height) => {
                let coalesced = coalesce_damage(damage, (width, height));
                let damaged_pixels: u64 = coalesced
                    .iter()
                    .map(|&(_, _, w, h)| (w as u64).saturating_mul(h as u64))
                    .sum();
                let total_pixels = (width as u64).saturating_mul(height as u64);
                let packed_row = stride as usize == width as usize * 4;
                let total_reads: usize = coalesced
                    .iter()
                    .map(|&(x, _, w, h)| {
                        if x == 0 && w == width as usize && packed_row {
                            1
                        } else {
                            h
                        }
                    })
                    .sum();
                if prev_format != format
                    || damaged_pixels.saturating_mul(2) > total_pixels
                    || total_reads > height as usize
                {
                    file.read_pixels(offset, stride as usize, width as usize, &mut image.pixels)
                        .map_err(read_error)?;
                    apply_alpha(&mut image.pixels, alpha);
                } else {
                    file.read_pixel_rects(
                        offset,
                        stride as usize,
                        width as usize,
                        height as usize,
                        &coalesced,
                        &mut image.pixels,
                    )
                    .map_err(read_error)?;
                    apply_alpha_rects(&mut image.pixels, width as usize, &coalesced, alpha);
                }
                image
            }
            _ => {
                let mut image = Image::new(width, height);
                file.read_pixels(offset, stride as usize, width as usize, &mut image.pixels)
                    .map_err(read_error)?;
                apply_alpha(&mut image.pixels, alpha);
                image
            }
        };
        crate::timing::record_shm_copy(copy_start);
        if object_alive && let Some(client) = self.client_mut(client_id) {
            client.send(object, wl_buffer::Event::Release);
        }
        Ok(Content::Copied(image, format))
    }

    pub(crate) fn let_go(&mut self, content: Option<Content>) {
        let Some(Content::Gpu(gpu)) = content else {
            return;
        };
        self.let_go_gpu(gpu);
    }

    pub(crate) fn let_go_gpu(&mut self, gpu: Rc<GpuContent>) {
        let Ok(gpu) = Rc::try_unwrap(gpu) else {
            return;
        };
        crate::explicit_sync::signal_release(gpu.release);
        let Some(buffer) = self.buffers.get_mut(&gpu.buffer) else {
            return;
        };
        buffer.held = buffer.held.saturating_sub(1);
        let (held, object_alive, client_id, object) = (buffer.held, buffer.object_alive, buffer.client, buffer.object);
        if held == 0
            && object_alive
            && let Some(client) = self.client_mut(client_id)
        {
            client.send(object, wl_buffer::Event::Release);
        }
    }

    pub(crate) fn release_gpu_content(&mut self, sampled: Vec<Rc<GpuContent>>) {
        for gpu in sampled {
            self.let_go_gpu(gpu);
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
            ..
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

fn apply_alpha(pixels: &mut [u32], alpha: u32) {
    if alpha == 0 && cfg!(target_endian = "little") {
        return;
    }
    for pixel in pixels {
        *pixel = u32::from_le(*pixel) | alpha;
    }
}

fn apply_alpha_rects(pixels: &mut [u32], width: usize, rects: &[(usize, usize, usize, usize)], alpha: u32) {
    if alpha == 0 && cfg!(target_endian = "little") {
        return;
    }
    for &(x, y, w, h) in rects {
        if x == 0 && w == width {
            for pixel in &mut pixels[y * width..(y + h) * width] {
                *pixel = u32::from_le(*pixel) | alpha;
            }
        } else {
            for row in y..y + h {
                let start = row * width + x;
                for pixel in &mut pixels[start..start + w] {
                    *pixel = u32::from_le(*pixel) | alpha;
                }
            }
        }
    }
}

const MAX_COALESCE_RECTS: usize = 128;

fn coalesce_damage(damage: &[Rect], size: (i32, i32)) -> Vec<(usize, usize, usize, usize)> {
    let bounds = Rect::new(0, 0, size.0, size.1);
    if bounds.is_empty() {
        return Vec::new();
    }
    let clipped: Vec<Rect> = damage
        .iter()
        .map(|rect| rect.intersection(&bounds))
        .filter(|rect| !rect.is_empty())
        .collect();
    if clipped.is_empty() {
        return Vec::new();
    }
    if clipped.len() == 1 {
        let r = clipped[0];
        return vec![(r.x as usize, r.y as usize, r.width as usize, r.height as usize)];
    }
    if clipped.len() > MAX_COALESCE_RECTS {
        let all = clipped.iter().fold(Rect::default(), |all, rect| all.union(rect));
        return vec![(all.x as usize, all.y as usize, all.width as usize, all.height as usize)];
    }

    let mut ys = Vec::with_capacity(clipped.len() * 2);
    for rect in &clipped {
        ys.push(rect.y);
        ys.push(rect.y + rect.height);
    }
    ys.sort_unstable();
    ys.dedup();

    struct Band {
        y0: i32,
        y1: i32,
        spans: Vec<(i32, i32)>,
    }

    let mut bands: Vec<Band> = Vec::with_capacity(ys.len().saturating_sub(1));
    let mut spans: Vec<(i32, i32)> = Vec::new();
    for pair in ys.windows(2) {
        let (y0, y1) = (pair[0], pair[1]);
        spans.clear();
        for rect in &clipped {
            if rect.y <= y0 && rect.y + rect.height >= y1 {
                spans.push((rect.x, rect.x + rect.width));
            }
        }
        if spans.is_empty() {
            continue;
        }
        spans.sort_unstable();
        let mut merged: Vec<(i32, i32)> = Vec::with_capacity(spans.len());
        for &(x0, x1) in &spans {
            if let Some(last) = merged.last_mut()
                && x0 <= last.1
            {
                last.1 = last.1.max(x1);
            } else {
                merged.push((x0, x1));
            }
        }
        if let Some(prev) = bands.last_mut()
            && prev.y1 == y0
            && prev.spans == merged
        {
            prev.y1 = y1;
        } else {
            bands.push(Band { y0, y1, spans: merged });
        }
    }

    let mut out = Vec::with_capacity(bands.len());
    for band in bands {
        let h = (band.y1 - band.y0) as usize;
        for (x0, x1) in band.spans {
            out.push((x0 as usize, band.y0 as usize, (x1 - x0) as usize, h));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use rustix::fs::{MemfdFlags, ftruncate, memfd_create};

    use super::*;

    fn memfd_buffer(state: &mut State, width: i32, height: i32, pixel: u32, fmt: u32) -> BufferId {
        let stride = width * 4;
        let byte_len = stride as usize * height as usize;
        let fd = memfd_create("fulcrum-shm-test", MemfdFlags::CLOEXEC).unwrap();
        ftruncate(&fd, byte_len as u64).unwrap();
        let row = vec![pixel.to_le(); width as usize];
        let row_bytes: Vec<u8> = row.iter().flat_map(|p| p.to_ne_bytes()).collect();
        for y in 0..height as usize {
            rustix::io::pwrite(&fd, &row_bytes, (y * stride as usize) as u64).unwrap();
        }
        let file = BufferFile::new(fd, byte_len).unwrap();
        let pool_id = state.next_resource();
        let buffer_id = state.next_resource();
        state.pools.insert(
            pool_id,
            Pool {
                client: 1,
                file,
                buffers: 1,
                object_alive: true,
            },
        );
        state.buffers.insert(
            buffer_id,
            Buffer::new(1, 10, Source::Pool(pool_id), 0, (width, height), stride, fmt),
        );
        buffer_id
    }

    #[test]
    fn coalesce_damage_merges_overlaps_and_adjacent_bands_without_duplicates() {
        let rects = coalesce_damage(
            &[
                Rect::new(10, 10, 20, 20),
                Rect::new(20, 15, 20, 20),
                Rect::new(10, 10, 20, 20),
            ],
            (100, 100),
        );
        assert_eq!(rects, vec![(10, 10, 20, 5), (10, 15, 30, 15), (20, 30, 20, 5)]);

        let adjacent = coalesce_damage(&[Rect::new(0, 10, 100, 20), Rect::new(0, 30, 100, 15)], (100, 100));
        assert_eq!(adjacent, vec![(0, 10, 100, 35)]);

        let clipped = coalesce_damage(
            &[
                Rect::new(-10, -5, 30, 20),
                Rect::new(200, 200, 10, 10),
                Rect::new(0, 0, 0, 10),
            ],
            (100, 100),
        );
        assert_eq!(clipped, vec![(0, 0, 20, 15)]);

        let many: Vec<Rect> = (0..130).map(|i| Rect::new(i % 50, i / 50, 2, 2)).collect();
        assert_eq!(coalesce_damage(&many, (100, 100)), vec![(0, 0, 51, 4)]);
    }

    #[test]
    fn take_content_applies_xrgb_alpha_only_to_damaged_pixels_and_falls_back_when_needed() {
        let mut state = State::new().unwrap();
        let buffer_b = memfd_buffer(&mut state, 100, 100, 0x0011_2233, format::XRGB8888);
        let mut prev = Image::new(100, 100);
        prev.pixels.fill(0x80aa_bbcc);

        let Content::Copied(partial, fmt) = state
            .take_content(
                buffer_b,
                Some((prev, format::XRGB8888, &[Rect::new(10, 20, 10, 10)])),
                &mut None,
            )
            .unwrap()
        else {
            panic!("expected copied image");
        };
        assert_eq!(fmt, format::XRGB8888);
        assert_eq!(partial.pixel(15, 25), Some(0xff11_2233));
        assert_eq!(partial.pixel(5, 25), Some(0x80aa_bbcc));
        assert_eq!(partial.pixel(15, 5), Some(0x80aa_bbcc));

        let mut prev_band = Image::new(100, 100);
        prev_band.pixels.fill(0x80aa_bbcc);
        let Content::Copied(band, _) = state
            .take_content(
                buffer_b,
                Some((prev_band, format::XRGB8888, &[Rect::new(0, 20, 100, 15)])),
                &mut None,
            )
            .unwrap()
        else {
            panic!("expected copied image");
        };
        assert_eq!(band.pixel(0, 20), Some(0xff11_2233));
        assert_eq!(band.pixel(99, 34), Some(0xff11_2233));
        assert_eq!(band.pixel(50, 19), Some(0x80aa_bbcc));
        assert_eq!(band.pixel(50, 35), Some(0x80aa_bbcc));

        let mut prev_argb = Image::new(100, 100);
        prev_argb.pixels.fill(0x80aa_bbcc);
        let Content::Copied(switched, _) = state
            .take_content(
                buffer_b,
                Some((prev_argb, format::ARGB8888, &[Rect::new(10, 20, 10, 10)])),
                &mut None,
            )
            .unwrap()
        else {
            panic!("expected copied image");
        };
        assert!(switched.pixels.iter().all(|&p| p == 0xff11_2233));

        let Content::Copied(whole, _) = state
            .take_content(
                buffer_b,
                Some((partial, format::XRGB8888, &[Rect::new(0, 0, 100, 51)])),
                &mut None,
            )
            .unwrap()
        else {
            panic!("expected copied image");
        };
        assert!(whole.pixels.iter().all(|&p| p == 0xff11_2233));

        let mut prev_strips = Image::new(100, 100);
        prev_strips.pixels.fill(0x80aa_bbcc);
        let Content::Copied(strips, _) = state
            .take_content(
                buffer_b,
                Some((
                    prev_strips,
                    format::XRGB8888,
                    &[Rect::new(0, 0, 1, 100), Rect::new(10, 0, 1, 100)],
                )),
                &mut None,
            )
            .unwrap()
        else {
            panic!("expected copied image");
        };
        assert!(strips.pixels.iter().all(|&p| p == 0xff11_2233));
    }

    #[test]
    #[ignore = "host microbenchmark"]
    fn shm_commit_copy_benchmark() {
        const WARMUP: usize = 10;
        const RUNS: usize = 300;

        fn measure(mut step: impl FnMut()) -> (Duration, Duration, Duration) {
            for _ in 0..WARMUP {
                step();
            }
            let mut times = Vec::with_capacity(RUNS);
            for _ in 0..RUNS {
                let start = Instant::now();
                step();
                times.push(start.elapsed());
            }
            times.sort_unstable();
            (times[RUNS / 2], times[RUNS * 5 / 100], times[RUNS * 95 / 100])
        }

        let mut state = State::new().unwrap();
        for (width, height) in [(1280, 960), (2560, 1440), (3840, 2160)] {
            let buffer = memfd_buffer(&mut state, width, height, 0x0022_3344, format::XRGB8888);
            let whole_fresh = measure(|| {
                let content = state.take_content(buffer, None, &mut None).unwrap();
                std::hint::black_box(content);
            });
            let mut held = Some(Image::new(width, height));
            let full_reused = measure(|| {
                let prev = held.take().unwrap();
                let Content::Copied(next, _) = state
                    .take_content(
                        buffer,
                        Some((prev, format::XRGB8888, &[Rect::new(0, 0, width, height)])),
                        &mut None,
                    )
                    .unwrap()
                else {
                    unreachable!()
                };
                held = Some(next);
            });
            let caret = measure(|| {
                let prev = held.take().unwrap();
                let Content::Copied(next, _) = state
                    .take_content(
                        buffer,
                        Some((prev, format::XRGB8888, &[Rect::new(100, 100, 2, 40)])),
                        &mut None,
                    )
                    .unwrap()
                else {
                    unreachable!()
                };
                held = Some(next);
            });
            let line = measure(|| {
                let prev = held.take().unwrap();
                let Content::Copied(next, _) = state
                    .take_content(
                        buffer,
                        Some((prev, format::XRGB8888, &[Rect::new(0, 100, width, 24)])),
                        &mut None,
                    )
                    .unwrap()
                else {
                    unreachable!()
                };
                held = Some(next);
            });
            let tenth = measure(|| {
                let prev = held.take().unwrap();
                let Content::Copied(next, _) = state
                    .take_content(
                        buffer,
                        Some((prev, format::XRGB8888, &[Rect::new(0, 0, width, height / 10)])),
                        &mut None,
                    )
                    .unwrap()
                else {
                    unreachable!()
                };
                held = Some(next);
            });
            eprintln!(
                "{width}x{height}: whole_fresh={:.3}ms (p5={:.3}, p95={:.3}) full_reused={:.3}ms caret={:.3}ms line={:.3}ms tenth={:.3}ms",
                whole_fresh.0.as_secs_f64() * 1e3,
                whole_fresh.1.as_secs_f64() * 1e3,
                whole_fresh.2.as_secs_f64() * 1e3,
                full_reused.0.as_secs_f64() * 1e3,
                caret.0.as_secs_f64() * 1e3,
                line.0.as_secs_f64() * 1e3,
                tenth.0.as_secs_f64() * 1e3,
            );
            if (width, height) == (3840, 2160) {
                assert!(
                    line.0 <= Duration::from_micros(100),
                    "4K text-line median {:.3}ms exceeded 0.100ms",
                    line.0.as_secs_f64() * 1e3,
                );
                assert!(
                    full_reused.0.as_secs_f64() <= whole_fresh.0.as_secs_f64() * 1.10,
                    "4K full-damage median {:.3}ms exceeded 110% of whole_fresh {:.3}ms",
                    full_reused.0.as_secs_f64() * 1e3,
                    whole_fresh.0.as_secs_f64() * 1e3,
                );
            }
        }
    }

    #[test]
    fn deferred_gpu_buffer_release_waits_for_last_sampling_frame() {
        use std::os::{fd::AsFd, unix::net::UnixStream};

        use fulcrum_sys::syncobj::{self, Timeline};
        use fulcrum_wire::socket::Connection;

        use crate::{client::Client, identity::Identity, model::timeline::Point};

        let Some(gles) = fulcrum_sys::skip::surfaceless_gles() else {
            return;
        };
        let texture = Rc::new(gles.upload(4, 4, &[0xff20_4080; 16]).unwrap());

        let mut state = State::new().unwrap();
        let (server, peer) = UnixStream::pair().unwrap();
        state.clients.insert(1, Client::new(1, server, Identity::App).unwrap());
        let mut peer = Connection::new(peer).unwrap();

        let buffer_id = state.next_resource();
        let wl_buffer_obj = 42u32;
        state.buffers.insert(
            buffer_id,
            Buffer::new(
                1,
                wl_buffer_obj,
                Source::Gpu {
                    texture,
                    fourcc: fulcrum_sys::drm::FORMAT_XRGB8888,
                    modifier: 0,
                    capture_target: None,
                    dmabuf_fds: Vec::new(),
                },
                0,
                (4, 4),
                16,
                format::XRGB8888,
            ),
        );

        let timeline_handle = std::fs::read_dir("/dev/dri")
            .ok()
            .and_then(|entries| {
                entries
                    .filter_map(|e| e.ok().map(|e| e.path()))
                    .find(|p| p.to_string_lossy().contains("renderD"))
            })
            .and_then(|path| std::fs::OpenOptions::new().read(true).write(true).open(path).ok())
            .map(|file| Rc::new(std::os::fd::OwnedFd::from(file)))
            .filter(|node| syncobj::supported(node.as_fd()))
            .map(|node| {
                let exported = syncobj::create_exported(node.as_fd()).unwrap();
                Rc::new(Timeline::import(&node, exported.as_fd()).unwrap())
            });

        let mut release = timeline_handle.as_ref().map(|timeline| Point {
            timeline: timeline.clone(),
            point: 7,
        });
        let content = state.take_content(buffer_id, None, &mut release).unwrap();
        assert!(release.is_none());
        let Content::Gpu(surface_ref) = content else {
            panic!("expected GPU content");
        };
        assert!(surface_ref.opaque);
        let frame1_ref = surface_ref.clone();
        let frame2_ref = surface_ref.clone();
        assert_eq!(state.buffers[&buffer_id].held, 1);

        state.let_go(Some(Content::Gpu(surface_ref)));
        let _ = state.flush_clients();
        assert_eq!(state.buffers[&buffer_id].held, 1);
        assert_eq!(peer.fill().unwrap(), 0);
        if let Some(timeline) = &timeline_handle {
            assert_eq!(timeline.signalled().unwrap(), 0);
        }

        state.release_gpu_content(vec![frame1_ref]);
        let _ = state.flush_clients();
        assert_eq!(state.buffers[&buffer_id].held, 1);
        assert_eq!(peer.fill().unwrap(), 0);
        if let Some(timeline) = &timeline_handle {
            assert_eq!(timeline.signalled().unwrap(), 0);
        }

        state.release_gpu_content(vec![frame2_ref]);
        let _ = state.flush_clients();
        assert_eq!(state.buffers[&buffer_id].held, 0);
        assert!(peer.fill().unwrap() > 0);
        let msg = peer.next_message().unwrap().expect("wl_buffer.release event");
        assert_eq!(msg.header.object, wl_buffer_obj);
        assert_eq!(msg.header.opcode, 0);
        if let Some(timeline) = &timeline_handle {
            assert_eq!(timeline.signalled().unwrap(), 7);
        }
    }
}
