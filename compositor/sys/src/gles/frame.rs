use std::os::fd::{FromRawFd, OwnedFd};

use super::{
    context::{Gles, Inner},
    ffi::{
        EGL_NONE, EGL_SYNC_NATIVE_FENCE_ANDROID, GL_BGRA_EXT, GL_BLEND, GL_COLOR_BUFFER_BIT, GL_FLOAT, GL_FRAMEBUFFER,
        GL_ONE, GL_ONE_MINUS_SRC_ALPHA, GL_PACK_ALIGNMENT, GL_RGBA, GL_SCISSOR_TEST, GL_TEXTURE_2D,
        GL_TEXTURE_EXTERNAL_OES, GL_TEXTURE0, GL_TRIANGLE_STRIP, GL_UNSIGNED_BYTE,
    },
    resources::{Target, Texture},
};

impl Gles {
    /// Starts drawing into a target.
    pub fn frame<'a>(&'a self, target: &'a Target) -> Frame<'a> {
        let inner = &self.0;
        inner.current();
        // Safety: the context is current and the framebuffer is live.
        unsafe {
            (inner.gl.glBindFramebuffer)(GL_FRAMEBUFFER, target.framebuffer);
            (inner.gl.glViewport)(0, 0, target.width, target.height);
            (inner.gl.glEnable)(GL_SCISSOR_TEST);
        }
        Frame { inner, target }
    }
}

/// Drawing into one target.
pub struct Frame<'a> {
    inner: &'a Inner,
    target: &'a Target,
}

/// A rectangle in pixels: x, y, width, height.
pub type Rect = (i32, i32, i32, i32);

impl Frame<'_> {
    fn scissor(&self, clip: Rect) -> bool {
        let (x, y, width, height) = clip;
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + width).min(self.target.width);
        let y1 = (y + height).min(self.target.height);
        if x1 <= x0 || y1 <= y0 {
            return false;
        }
        // Safety: the context is current.
        unsafe { (self.inner.gl.glScissor)(x0, y0, x1 - x0, y1 - y0) };
        true
    }

    /// Fills a rectangle with one premultiplied ARGB colour.
    pub fn clear(&mut self, rect: Rect, argb: u32) {
        if !self.scissor(rect) {
            return;
        }
        let channel = |shift: u32| ((argb >> shift) & 0xff) as f32 / 255.0;
        // Safety: the context is current.
        unsafe {
            (self.inner.gl.glClearColor)(channel(16), channel(8), channel(0), channel(24));
            (self.inner.gl.glClear)(GL_COLOR_BUFFER_BIT);
        }
    }

    /// Draws `source`, a rectangle of the texture in its pixels, onto
    /// `destination`, only where it falls inside `clip`. `opaque` ignores
    /// the texture's alpha, as for a buffer with no alpha channel.
    pub fn draw(
        &mut self,
        texture: &Texture,
        source: (f32, f32, f32, f32),
        destination: Rect,
        clip: Rect,
        opaque: bool,
        alpha: f32,
    ) {
        let program = match (texture.external, &self.inner.external) {
            (false, _) => &self.inner.textures,
            (true, Some(external)) => external,
            (true, None) => return,
        };
        if !self.scissor(clip) || texture.width <= 0 || texture.height <= 0 {
            return;
        }
        let gl = self.inner.gl;
        let target_kind = if texture.external {
            GL_TEXTURE_EXTERNAL_OES
        } else {
            GL_TEXTURE_2D
        };
        let quad: [f32; 8] = [0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0];
        let (width, height) = (texture.width as f32, texture.height as f32);
        // Safety: the context is current, the texture and program are live,
        // and `quad` outlives the draw that reads it.
        unsafe {
            (gl.glUseProgram)(program.id);
            (gl.glActiveTexture)(GL_TEXTURE0);
            (gl.glBindTexture)(target_kind, texture.id);
            (gl.glUniform2f)(program.viewport, self.target.width as f32, self.target.height as f32);
            (gl.glUniform4f)(
                program.destination,
                destination.0 as f32,
                destination.1 as f32,
                destination.2 as f32,
                destination.3 as f32,
            );
            (gl.glUniform4f)(
                program.source,
                source.0 / width,
                source.1 / height,
                source.2 / width,
                source.3 / height,
            );
            (gl.glUniform1f)(program.alpha, alpha);
            (gl.glUniform1f)(program.swap, if texture.swap { 1.0 } else { 0.0 });
            (gl.glUniform1f)(program.opaque, if opaque { 1.0 } else { 0.0 });
            if opaque && alpha >= 1.0 {
                (gl.glDisable)(GL_BLEND);
            } else {
                (gl.glEnable)(GL_BLEND);
                (gl.glBlendFunc)(GL_ONE, GL_ONE_MINUS_SRC_ALPHA);
            }
            (gl.glVertexAttribPointer)(0, 2, GL_FLOAT, 0, 0, quad.as_ptr().cast());
            (gl.glEnableVertexAttribArray)(0);
            (gl.glDrawArrays)(GL_TRIANGLE_STRIP, 0, 4);
        }
    }

    /// Reads a rectangle back as premultiplied ARGB, rows from the top.
    pub fn read(&self, rect: Rect) -> Vec<u32> {
        self.read_reusing(rect, Vec::new())
    }

    /// Reads as for [`Self::read`], reusing storage. A failed read returns black.
    pub fn read_reusing(&self, rect: Rect, mut bytes: Vec<u32>) -> Vec<u32> {
        let (x, y, width, height) = rect;
        if width <= 0 || height <= 0 {
            bytes.clear();
            return bytes;
        }
        bytes.resize(width as usize * height as usize, 0);
        if x < 0 || y < 0 || x > self.target.width - width || y > self.target.height - height {
            bytes.fill(0);
            return bytes;
        }
        // Safety: the context is current, and `bytes` holds the rectangle.
        unsafe {
            let gl = self.inner.gl;
            const GL_CONTEXT_LOST: u32 = 0x0507;
            loop {
                match (gl.glGetError)() {
                    0 => break,
                    GL_CONTEXT_LOST => {
                        bytes.fill(0);
                        return bytes;
                    }
                    _ => {}
                }
            }
            (gl.glPixelStorei)(GL_PACK_ALIGNMENT, 4);
            let mut read = |format| {
                (gl.glReadPixels)(x, y, width, height, format, GL_UNSIGNED_BYTE, bytes.as_mut_ptr().cast());
                (gl.glGetError)()
            };
            if self.inner.read_bgra {
                match read(GL_BGRA_EXT) {
                    0 => return bytes,
                    GL_CONTEXT_LOST => {
                        bytes.fill(0);
                        return bytes;
                    }
                    _ => {}
                }
            }
            if read(GL_RGBA) != 0 {
                bytes.fill(0);
                return bytes;
            }
        }
        for pixel in &mut bytes {
            let [red, green, blue, alpha] = pixel.to_ne_bytes();
            *pixel = u32::from_be_bytes([alpha, red, green, blue]);
        }
        bytes
    }

    /// Waits until the GPU has drawn everything, so the display may show it.
    pub fn finish(self) {
        // Safety: the context is current.
        unsafe { (self.inner.gl.glFinish)() };
    }

    /// Creates a native EGL fence after the queued draws and flushes the GPU
    /// stream without blocking on `glFinish`. Falls back to `glFinish` and
    /// returns `None` when native fence sync is unavailable or fails.
    pub fn flush_fence(self) -> Option<OwnedFd> {
        if let Some(fence) = &self.inner.native_fence {
            let attributes = [EGL_NONE];
            // SAFETY: the EGL display and GLES context are live and current,
            // and `attributes` is terminated by `EGL_NONE`.
            let sync = unsafe {
                (fence.eglCreateSyncKHR)(self.inner.display, EGL_SYNC_NATIVE_FENCE_ANDROID, attributes.as_ptr())
            };
            if !sync.is_null() {
                // SAFETY: the context is current; flushing before duping the
                // native fence fd is required by `EGL_ANDROID_native_fence_sync`.
                let raw_fd = unsafe {
                    (self.inner.gl.glFlush)();
                    let fd = (fence.eglDupNativeFenceFDANDROID)(self.inner.display, sync);
                    (fence.eglDestroySyncKHR)(self.inner.display, sync);
                    fd
                };
                if raw_fd >= 0 {
                    // SAFETY: `eglDupNativeFenceFDANDROID` returned a newly
                    // created descriptor owned by this caller.
                    let fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };
                    let _ = rustix::io::fcntl_setfd(&fd, rustix::io::FdFlags::CLOEXEC);
                    return Some(fd);
                }
            }
        }
        // SAFETY: the context is current.
        unsafe { (self.inner.gl.glFinish)() };
        None
    }
}
