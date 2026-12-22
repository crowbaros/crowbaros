// SPDX-License-Identifier: MIT
use super::{
    convert::{Converter, Reading},
    device::{Buffer, Gpu},
    egl::{Context, Fence, GL_PIXEL_PACK_BUFFER, GL_RED, GL_RG, GL_UNSIGNED_BYTE, Texture, signed},
    error::Error,
};
use crate::bubble::Worn;
use crate::picture::Size;
use std::{collections::VecDeque, ffi::c_void, ptr::null, rc::Rc, slice};

/// Pictures that can be on their way at once, besides the one given out.
const DEPTH: usize = 3;
const GL_STREAM_READ: u32 = 0x88E1;
const GL_MAP_READ: u32 = 1;
const GL_PACK_ALIGNMENT: u32 = 0x0D05;

/// Pictures to NV12 in memory, with one copy, for a program that encodes on
/// another GPU or on the CPU. The bytes of a frame are its luma rows, then
/// its rows of paired chroma, with nothing between: BT.709, limited range.
pub(crate) struct PictureReader {
    pending: VecDeque<(usize, Fence)>,
    pixels: Vec<Pixels>,
    converter: Converter,
    context: Rc<Context>,
    shown: Option<usize>,
    size: usize,
}

impl PictureReader {
    /// Prepares to read frames of an even `size`.
    pub(crate) fn new(gpu: &Gpu, size: Size) -> Result<Self, Error> {
        Self::on(&gpu.context, size)
    }

    pub(super) fn on(context: &Rc<Context>, frame: Size) -> Result<Self, Error> {
        let converter = Converter::new(context, frame)?;
        let size = usize::try_from(u64::from(frame.width) * u64::from(frame.height) / 2 * 3)
            .map_err(|error| Error::failed("a frame", error))?;
        let reader = Self {
            pending: VecDeque::with_capacity(DEPTH),
            pixels: (0..=DEPTH)
                .map(|_| Pixels::new(context, size))
                .collect::<Result<_, _>>()?,
            converter,
            context: context.clone(),
            shown: None,
            size,
        };
        if let Some(pixels) = reader.pixels.first() {
            reader.read_into(pixels).map_err(|error| match error {
                Error::DeviceLost => error,
                error => Error::Unsupported(format!("it cannot read a frame back ({error})")),
            })?;
        }
        Ok(reader)
    }

    /// Makes the picture in `buffer` the one of the frames from here on.
    pub(crate) fn draw(&mut self, buffer: &Buffer) -> Result<Reading, Error> {
        self.draw_texture(&buffer.texture)
    }

    pub(super) fn draw_texture(&mut self, picture: &Texture) -> Result<Reading, Error> {
        let free = self.free()?;
        let reading = self.converter.draw(picture)?;
        self.send(free)?;
        Ok(reading)
    }

    /// Has the camera's bubble in the frames from here on, or none.
    pub(crate) fn wear(&mut self, bubble: Option<Worn>) {
        self.converter.wear(bubble);
    }

    /// A buffer that holds no frame.
    fn free(&mut self) -> Result<usize, Error> {
        loop {
            let unused = (0..self.pixels.len())
                .find(|place| self.shown != Some(*place) && self.pending.iter().all(|(pending, _)| pending != place));
            if let Some(place) = unused {
                return Ok(place);
            }
            self.settle(true)?;
        }
    }

    /// Puts what the converter holds on its way.
    fn send(&mut self, free: usize) -> Result<(), Error> {
        if let Some(pixels) = self.pixels.get(free) {
            self.read_into(pixels)?;
            self.pending.push_back((free, Fence::after_work(&self.context)?));
        }
        Ok(())
    }

    /// The bytes of one frame: the newest picture that is read back. It is
    /// waited for only when there is no earlier one.
    pub(crate) fn tick(&mut self) -> Result<&[u8], Error> {
        if self.converter.dress()? {
            let free = self.free()?;
            self.send(free)?;
        }
        while self.settle(self.shown.is_none())? {}
        let pixels = self.shown.and_then(|place| self.pixels.get(place));
        let mapped = pixels.map_or(null(), |pixels| pixels.mapped);
        if mapped.is_null() {
            return Err(Error::Failed("no picture has been drawn".to_owned()));
        }
        // SAFETY: the buffer is mapped with this size, and stays so until the
        // next picture is shown, which takes this by `&mut`.
        Ok(unsafe { slice::from_raw_parts(mapped.cast::<u8>(), self.size) })
    }

    /// Shows the oldest picture on its way, if it is read back. False means
    /// there is none, or that it is not ready and `wait` is false.
    fn settle(&mut self, wait: bool) -> Result<bool, Error> {
        let Some((_, fence)) = self.pending.front() else {
            return Ok(false);
        };
        if wait {
            fence.wait()?;
        } else if !fence.is_done()? {
            return Ok(false);
        }
        let Some((place, _)) = self.pending.pop_front() else {
            return Ok(false);
        };
        if let Some(pixels) = self.shown.take().and_then(|shown| self.pixels.get_mut(shown)) {
            pixels.unmap()?;
        }
        if let Some(pixels) = self.pixels.get_mut(place) {
            pixels.map(self.size)?;
            self.shown = Some(place);
        }
        Ok(true)
    }

    /// Starts reading the frame the converter holds into `pixels`.
    fn read_into(&self, pixels: &Pixels) -> Result<(), Error> {
        let gl = self.context.gl;
        self.context.enter()?;
        // SAFETY: the context is current and the buffer is live.
        unsafe {
            (gl.bind_buffer)(GL_PIXEL_PACK_BUFFER, pixels.buffer);
            (gl.pixel_store)(GL_PACK_ALIGNMENT, 1);
        }
        let mut offset = 0;
        for (plane, format, bytes) in [(self.converter.luma(), GL_RED, 1), (self.converter.chroma(), GL_RG, 2)] {
            plane.bind_target();
            // SAFETY: the context is current with the plane's framebuffer
            // bound. The pointer is an offset into the bound buffer, which has
            // room for both planes without gaps.
            unsafe {
                (gl.read_pixels)(
                    0,
                    0,
                    signed(plane.width)?,
                    signed(plane.height)?,
                    format,
                    GL_UNSIGNED_BYTE,
                    std::ptr::without_provenance_mut(offset),
                );
            }
            offset += usize::try_from(plane.width * plane.height * bytes).unwrap_or(0);
        }
        // SAFETY: the context is current.
        unsafe { (gl.bind_buffer)(GL_PIXEL_PACK_BUFFER, 0) };
        self.context.check("glReadPixels")
    }
}

/// A buffer the GPU copies a frame into and the CPU reads.
struct Pixels {
    context: Rc<Context>,
    buffer: u32,
    mapped: *const c_void,
}

impl Pixels {
    fn new(context: &Rc<Context>, size: usize) -> Result<Self, Error> {
        context.enter()?;
        let size = isize::try_from(size).map_err(|error| Error::failed("a frame", error))?;
        let mut buffer = 0;
        // SAFETY: the context is current, the out-pointer is live, and null
        // leaves the buffer's bytes unset.
        unsafe {
            (context.gl.gen_buffers)(1, &raw mut buffer);
            (context.gl.bind_buffer)(GL_PIXEL_PACK_BUFFER, buffer);
            (context.gl.buffer_data)(GL_PIXEL_PACK_BUFFER, size, null(), GL_STREAM_READ);
            (context.gl.bind_buffer)(GL_PIXEL_PACK_BUFFER, 0);
        }
        let made = Self {
            context: context.clone(),
            buffer,
            mapped: null(),
        };
        context.check("glBufferData")?;
        Ok(made)
    }

    fn map(&mut self, size: usize) -> Result<(), Error> {
        self.context.enter()?;
        let gl = self.context.gl;
        // SAFETY: the context is current, and the buffer is live, `size` bytes
        // long and not mapped.
        unsafe {
            (gl.bind_buffer)(GL_PIXEL_PACK_BUFFER, self.buffer);
            self.mapped = (gl.map_buffer)(GL_PIXEL_PACK_BUFFER, 0, size.cast_signed(), GL_MAP_READ);
            (gl.bind_buffer)(GL_PIXEL_PACK_BUFFER, 0);
        }
        if self.mapped.is_null() {
            self.context.check("glMapBufferRange")?;
            return Err(Error::DeviceLost);
        }
        Ok(())
    }

    fn unmap(&mut self) -> Result<(), Error> {
        if self.mapped.is_null() {
            return Ok(());
        }
        self.context.enter()?;
        self.mapped = null();
        let gl = self.context.gl;
        // SAFETY: the context is current and the buffer is mapped.
        unsafe {
            (gl.bind_buffer)(GL_PIXEL_PACK_BUFFER, self.buffer);
            (gl.unmap_buffer)(GL_PIXEL_PACK_BUFFER);
            (gl.bind_buffer)(GL_PIXEL_PACK_BUFFER, 0);
        }
        Ok(())
    }
}

impl Drop for Pixels {
    fn drop(&mut self) {
        let _ = self.unmap();
        if self.context.enter().is_ok() {
            // SAFETY: the context is current and the buffer is this one's.
            unsafe { (self.context.gl.delete_buffers)(1, &raw const self.buffer) };
        }
    }
}
