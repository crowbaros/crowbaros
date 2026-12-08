use std::{
    io,
    os::fd::{AsRawFd, OwnedFd},
    ptr,
    rc::Rc,
};

use super::{
    context::{Gles, Inner},
    ffi::{
        EGL_HEIGHT, EGL_IMAGE_PRESERVED_KHR, EGL_LINUX_DMA_BUF_EXT, EGL_LINUX_DRM_FOURCC_EXT, EGL_NONE, EGL_WIDTH,
        GL_CLAMP_TO_EDGE, GL_COLOR_ATTACHMENT0, GL_FRAMEBUFFER, GL_FRAMEBUFFER_COMPLETE, GL_LINEAR, GL_RENDERBUFFER,
        GL_RGBA, GL_TEXTURE_2D, GL_TEXTURE_EXTERNAL_OES, GL_TEXTURE_MAG_FILTER, GL_TEXTURE_MIN_FILTER,
        GL_TEXTURE_WRAP_S, GL_TEXTURE_WRAP_T, GL_UNPACK_ALIGNMENT, GL_UNSIGNED_BYTE, GlFunctions, Image,
        PLANE_ATTRIBUTES,
    },
};
use crate::gbm;

/// One plane of a dma-buf.
#[derive(Debug)]
pub struct DmabufPlane {
    pub fd: OwnedFd,
    pub offset: u32,
    pub stride: u32,
}

/// A buffer in the GPU's memory, shared by descriptors.
#[derive(Debug)]
pub struct Dmabuf {
    pub width: i32,
    pub height: i32,
    /// A DRM fourcc.
    pub format: u32,
    pub modifier: u64,
    pub planes: Vec<DmabufPlane>,
}

/// A format and modifier EGL can import.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DmabufFormat {
    pub format: u32,
    pub modifier: u64,
    /// Sampled only as an external texture: it can be shown, not drawn into.
    pub external_only: bool,
}

/// A texture the renderer can draw.
pub struct Texture {
    gles: Rc<Inner>,
    pub(super) id: u32,
    image: Option<Image>,
    pub(super) external: bool,
    /// Uploaded from shared memory, whose bytes are BGRA.
    pub(super) swap: bool,
    pub width: i32,
    pub height: i32,
}

impl Texture {
    /// Whether this texture can only be sampled as an external texture and
    /// therefore cannot be drawn into as a render target.
    pub fn is_external(&self) -> bool {
        self.external
    }
}

/// What the renderer draws into.
pub struct Target {
    gles: Rc<Inner>,
    pub(super) framebuffer: u32,
    renderbuffer: Option<u32>,
    texture: Option<u32>,
    image: Option<Image>,
    /// Keeps an imported dma-buf texture (and its EGLImage) alive when this
    /// target draws into it without owning the EGLImage itself.
    _source_texture: Option<Rc<Texture>>,
    pub width: i32,
    pub height: i32,
}

impl Gles {
    /// Uploads premultiplied ARGB pixels from shared memory.
    pub fn upload(&self, width: i32, height: i32, pixels: &[u32]) -> io::Result<Texture> {
        if width <= 0 || height <= 0 || pixels.len() < (width as usize) * (height as usize) {
            return Err(io::Error::other("a texture's pixels do not fill it"));
        }
        let inner = &self.0;
        inner.current();
        let gl = inner.gl;
        let mut id = 0;
        // Safety: the context is current, and `pixels` holds width x height
        // pixels of four bytes, rows packed.
        unsafe {
            (gl.glGenTextures)(1, &mut id);
            (gl.glBindTexture)(GL_TEXTURE_2D, id);
            set_texture_parameters(gl, GL_TEXTURE_2D);
            (gl.glPixelStorei)(GL_UNPACK_ALIGNMENT, 4);
            (gl.glTexImage2D)(
                GL_TEXTURE_2D,
                0,
                GL_RGBA as i32,
                width,
                height,
                0,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                pixels.as_ptr().cast(),
            );
        }
        Ok(Texture {
            gles: inner.clone(),
            id,
            image: None,
            external: false,
            swap: true,
            width,
            height,
        })
    }

    /// Replaces a rectangle of a texture uploaded from shared memory, from
    /// pixels `stride` wide.
    pub fn update(&self, texture: &Texture, pixels: &[u32], stride: i32, rect: (i32, i32, i32, i32)) {
        let (x, y, width, height) = rect;
        let fits = x >= 0
            && y >= 0
            && width > 0
            && height > 0
            && x + width <= texture.width
            && y + height <= texture.height
            && x + width <= stride
            && pixels.len() >= (stride as usize) * ((y + height) as usize);
        if !fits || texture.image.is_some() {
            return;
        }
        let rows: Vec<u32> = (y..y + height)
            .flat_map(|row| {
                let start = (row * stride + x) as usize;
                pixels[start..start + width as usize].iter().copied()
            })
            .collect();
        let inner = &self.0;
        inner.current();
        // Safety: the context is current, the texture is live, and `rows`
        // holds width x height pixels.
        unsafe {
            (inner.gl.glBindTexture)(GL_TEXTURE_2D, texture.id);
            (inner.gl.glPixelStorei)(GL_UNPACK_ALIGNMENT, 4);
            (inner.gl.glTexSubImage2D)(
                GL_TEXTURE_2D,
                0,
                x,
                y,
                width,
                height,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                rows.as_ptr().cast(),
            );
        }
    }

    fn create_image(&self, dmabuf: &Dmabuf) -> io::Result<Image> {
        let inner = &self.0;
        if dmabuf.planes.is_empty() || dmabuf.planes.len() > 4 {
            return Err(io::Error::other("a dma-buf has one to four planes"));
        }
        let mut attributes = vec![
            EGL_WIDTH,
            dmabuf.width,
            EGL_HEIGHT,
            dmabuf.height,
            EGL_LINUX_DRM_FOURCC_EXT,
            dmabuf.format as i32,
        ];
        for (plane, names) in dmabuf.planes.iter().zip(PLANE_ATTRIBUTES) {
            attributes.extend([
                names[0],
                plane.fd.as_raw_fd(),
                names[1],
                plane.offset as i32,
                names[2],
                plane.stride as i32,
            ]);
            if dmabuf.modifier != gbm::MODIFIER_INVALID {
                attributes.extend([
                    names[3],
                    (dmabuf.modifier & 0xffff_ffff) as i32,
                    names[4],
                    (dmabuf.modifier >> 32) as i32,
                ]);
            }
        }
        attributes.extend([EGL_IMAGE_PRESERVED_KHR, 1, EGL_NONE]);
        // Safety: the display is live, and the attributes name descriptors
        // that stay open until the image is made.
        let image = unsafe {
            (inner.extensions.eglCreateImageKHR)(
                inner.display,
                ptr::null_mut(),
                EGL_LINUX_DMA_BUF_EXT,
                ptr::null_mut(),
                attributes.as_ptr(),
            )
        };
        if image.is_null() {
            return Err(inner.egl_error("importing a dma-buf"));
        }
        Ok(image)
    }

    /// A texture that shows a dma-buf.
    pub fn import(&self, dmabuf: &Dmabuf) -> io::Result<Texture> {
        let inner = &self.0;
        let images = inner
            .images
            .as_ref()
            .ok_or_else(|| io::Error::other("GL cannot use EGL images"))?;
        inner.current();
        let external_only = inner
            .external_only
            .borrow()
            .get(&(dmabuf.format, dmabuf.modifier))
            .copied()
            .unwrap_or(false);
        if external_only && inner.external.is_none() {
            return Err(io::Error::other(
                "the dma-buf needs external textures, which GL has not",
            ));
        }
        let image = self.create_image(dmabuf)?;
        let target = if external_only {
            GL_TEXTURE_EXTERNAL_OES
        } else {
            GL_TEXTURE_2D
        };
        let mut id = 0;
        // Safety: the context is current and the image is live.
        unsafe {
            (inner.gl.glGenTextures)(1, &mut id);
            (inner.gl.glBindTexture)(target, id);
            set_texture_parameters(inner.gl, target);
            (images.glEGLImageTargetTexture2DOES)(target, image);
        }
        Ok(Texture {
            gles: inner.clone(),
            id,
            image: Some(image),
            external: external_only,
            swap: false,
            width: dmabuf.width,
            height: dmabuf.height,
        })
    }

    /// A target that draws into a dma-buf, as a display's buffer.
    pub fn target(&self, dmabuf: &Dmabuf) -> io::Result<Target> {
        let inner = &self.0;
        let images = inner
            .images
            .as_ref()
            .ok_or_else(|| io::Error::other("GL cannot use EGL images"))?;
        inner.current();
        let image = self.create_image(dmabuf)?;
        let gl = inner.gl;
        let (mut framebuffer, mut renderbuffer) = (0, 0);
        // Safety: the context is current and the image is live.
        let status = unsafe {
            (gl.glGenRenderbuffers)(1, &mut renderbuffer);
            (gl.glBindRenderbuffer)(GL_RENDERBUFFER, renderbuffer);
            (images.glEGLImageTargetRenderbufferStorageOES)(GL_RENDERBUFFER, image);
            (gl.glGenFramebuffers)(1, &mut framebuffer);
            (gl.glBindFramebuffer)(GL_FRAMEBUFFER, framebuffer);
            (gl.glFramebufferRenderbuffer)(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_RENDERBUFFER, renderbuffer);
            (gl.glCheckFramebufferStatus)(GL_FRAMEBUFFER)
        };
        let target = Target {
            gles: inner.clone(),
            framebuffer,
            renderbuffer: Some(renderbuffer),
            texture: None,
            image: Some(image),
            _source_texture: None,
            width: dmabuf.width,
            height: dmabuf.height,
        };
        if status != GL_FRAMEBUFFER_COMPLETE {
            return Err(io::Error::other(format!("a dma-buf cannot be drawn into: {status:#x}")));
        }
        Ok(target)
    }

    /// A target that draws straight into a client-supplied dma-buf already
    /// imported as `texture`, keeping the texture's EGLImage alive with no
    /// extra file descriptors and no CPU readback.
    pub fn target_from_texture(&self, texture: &Rc<Texture>) -> io::Result<Target> {
        let inner = &self.0;
        if !Rc::ptr_eq(inner, &texture.gles) {
            return Err(io::Error::other("texture belongs to a different GLES context"));
        }
        if texture.external {
            return Err(io::Error::other("external-only dma-buf cannot be drawn into"));
        }
        inner.current();
        let gl = inner.gl;
        // Prefer an EGLImage renderbuffer (matching KMS scanout targets); fall back to 2D texture attachment if unsupported.
        if let (Some(images), Some(image)) = (&inner.images, texture.image) {
            let (mut framebuffer, mut renderbuffer) = (0, 0);
            // Safety: the context is current and `texture` (and its EGLImage) stays alive
            // for at least as long as `Target` via `_source_texture`.
            let status = unsafe {
                (gl.glGenRenderbuffers)(1, &mut renderbuffer);
                (gl.glBindRenderbuffer)(GL_RENDERBUFFER, renderbuffer);
                (images.glEGLImageTargetRenderbufferStorageOES)(GL_RENDERBUFFER, image);
                (gl.glGenFramebuffers)(1, &mut framebuffer);
                (gl.glBindFramebuffer)(GL_FRAMEBUFFER, framebuffer);
                (gl.glFramebufferRenderbuffer)(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_RENDERBUFFER, renderbuffer);
                (gl.glCheckFramebufferStatus)(GL_FRAMEBUFFER)
            };
            let target = Target {
                gles: inner.clone(),
                framebuffer,
                renderbuffer: Some(renderbuffer),
                texture: None,
                image: None,
                _source_texture: Some(texture.clone()),
                width: texture.width,
                height: texture.height,
            };
            if status == GL_FRAMEBUFFER_COMPLETE {
                return Ok(target);
            }
            drop(target);
            // Clear any GL error left by the rejected renderbuffer import before falling back.
            // Safety: the context is current.
            unsafe {
                let _ = (gl.glGetError)();
            }
        }
        let mut framebuffer = 0;
        // Safety: the context is current and `texture.id` stays alive via `_source_texture`.
        let status = unsafe {
            (gl.glGenFramebuffers)(1, &mut framebuffer);
            (gl.glBindFramebuffer)(GL_FRAMEBUFFER, framebuffer);
            (gl.glFramebufferTexture2D)(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, texture.id, 0);
            (gl.glCheckFramebufferStatus)(GL_FRAMEBUFFER)
        };
        let target = Target {
            gles: inner.clone(),
            framebuffer,
            renderbuffer: None,
            texture: None,
            image: None,
            _source_texture: Some(texture.clone()),
            width: texture.width,
            height: texture.height,
        };
        if status != GL_FRAMEBUFFER_COMPLETE {
            return Err(io::Error::other(format!(
                "a dma-buf texture cannot be drawn into: {status:#x}"
            )));
        }
        Ok(target)
    }

    /// A target in a texture of the GPU's own, as for tests.
    pub fn offscreen(&self, width: i32, height: i32) -> io::Result<Target> {
        let inner = &self.0;
        inner.current();
        let gl = inner.gl;
        let (mut framebuffer, mut texture) = (0, 0);
        // Safety: the context is current.
        let status = unsafe {
            (gl.glGenTextures)(1, &mut texture);
            (gl.glBindTexture)(GL_TEXTURE_2D, texture);
            set_texture_parameters(gl, GL_TEXTURE_2D);
            (gl.glTexImage2D)(
                GL_TEXTURE_2D,
                0,
                GL_RGBA as i32,
                width,
                height,
                0,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                ptr::null(),
            );
            (gl.glGenFramebuffers)(1, &mut framebuffer);
            (gl.glBindFramebuffer)(GL_FRAMEBUFFER, framebuffer);
            (gl.glFramebufferTexture2D)(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, texture, 0);
            (gl.glCheckFramebufferStatus)(GL_FRAMEBUFFER)
        };
        let target = Target {
            gles: inner.clone(),
            framebuffer,
            renderbuffer: None,
            texture: Some(texture),
            image: None,
            _source_texture: None,
            width,
            height,
        };
        if status != GL_FRAMEBUFFER_COMPLETE {
            return Err(io::Error::other(format!(
                "an offscreen target is incomplete: {status:#x}"
            )));
        }
        Ok(target)
    }
}

/// Clamped edges, and linear filtering when scaled.
///
/// # Safety
///
/// The context must be current, with the texture bound to `target`.
unsafe fn set_texture_parameters(gl: &GlFunctions, target: u32) {
    // Safety: as the caller promises.
    unsafe {
        (gl.glTexParameteri)(target, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
        (gl.glTexParameteri)(target, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
        (gl.glTexParameteri)(target, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
        (gl.glTexParameteri)(target, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
    }
}

impl Drop for Texture {
    fn drop(&mut self) {
        self.gles.current();
        // Safety: the context is current; the texture and image are this
        // one's.
        unsafe {
            (self.gles.gl.glDeleteTextures)(1, &self.id);
            if let Some(image) = self.image {
                (self.gles.extensions.eglDestroyImageKHR)(self.gles.display, image);
            }
        }
    }
}

impl Drop for Target {
    fn drop(&mut self) {
        self.gles.current();
        // Safety: the context is current; these objects are this target's.
        unsafe {
            (self.gles.gl.glDeleteFramebuffers)(1, &self.framebuffer);
            if let Some(renderbuffer) = self.renderbuffer {
                (self.gles.gl.glDeleteRenderbuffers)(1, &renderbuffer);
            }
            if let Some(texture) = self.texture {
                (self.gles.gl.glDeleteTextures)(1, &texture);
            }
            if let Some(image) = self.image {
                (self.gles.extensions.eglDestroyImageKHR)(self.gles.display, image);
            }
        }
    }
}
