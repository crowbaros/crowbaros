// SPDX-License-Identifier: MIT
//! An EGL display with one GLES 3 context, and the GL objects made on it.

use super::{
    dl::{Library, functions, listed},
    error::Error,
    formats::UNSPECIFIED,
    gbm,
};
use crate::picture::Size;
use std::{
    ffi::{CStr, CString, c_char, c_void},
    os::fd::AsRawFd,
    ptr::{null, null_mut},
    rc::Rc,
    sync::OnceLock,
};

const EGL_NONE: i32 = 0x3038;
const EGL_TRUE: u32 = 1;
const EGL_EXTENSIONS: i32 = 0x3055;
const EGL_OPENGL_ES_API: u32 = 0x30A0;
const EGL_CONTEXT_CLIENT_VERSION: i32 = 0x3098;
const EGL_CONTEXT_LOST: i32 = 0x300E;
const EGL_RESET_NOTIFICATION_STRATEGY: i32 = 0x3138;
const EGL_LOSE_CONTEXT_ON_RESET: i32 = 0x31BF;
const EGL_PLATFORM_GBM: u32 = 0x31D7;
#[cfg(test)]
const EGL_PLATFORM_SURFACELESS: u32 = 0x31DD;
const EGL_WIDTH: i32 = 0x3057;
const EGL_HEIGHT: i32 = 0x3056;
const EGL_LINUX_DMA_BUF: u32 = 0x3270;
const EGL_LINUX_DRM_FOURCC: i32 = 0x3271;
/// The names of a dma-buf plane's descriptor, offset, pitch and the two
/// halves of its modifier, for each of up to four planes.
const PLANE_ATTRIBUTES: [[i32; 5]; 4] = [
    [0x3272, 0x3273, 0x3274, 0x3443, 0x3444],
    [0x3275, 0x3276, 0x3277, 0x3445, 0x3446],
    [0x3278, 0x3279, 0x327A, 0x3447, 0x3448],
    [0x3440, 0x3441, 0x3442, 0x3449, 0x344A],
];

pub(super) const GL_TEXTURE_2D: u32 = 0x0DE1;
pub(super) const GL_R8: u32 = 0x8229;
pub(super) const GL_RG8: u32 = 0x822B;
pub(super) const GL_RED: u32 = 0x1903;
pub(super) const GL_RG: u32 = 0x8227;
pub(super) const GL_UNSIGNED_BYTE: u32 = 0x1401;
pub(super) const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
pub(super) const GL_PIXEL_PACK_BUFFER: u32 = 0x88EB;
const GL_RGBA: u32 = 0x1908;
const GL_RGBA8: u32 = 0x8058;
const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
const GL_TEXTURE_WRAP_S: u32 = 0x2802;
const GL_TEXTURE_WRAP_T: u32 = 0x2803;
const GL_LINEAR: i32 = 0x2601;
const GL_LINEAR_MIPMAP_LINEAR: i32 = 0x2703;
const GL_CLAMP_TO_EDGE: i32 = 0x812F;
const GL_FRAMEBUFFER: u32 = 0x8D40;
const GL_FRAMEBUFFER_COMPLETE: u32 = 0x8CD5;
const GL_COLOR_ATTACHMENT0: u32 = 0x8CE0;
const GL_VERTEX_SHADER: u32 = 0x8B31;
const GL_FRAGMENT_SHADER: u32 = 0x8B30;
const GL_COMPILE_STATUS: u32 = 0x8B81;
const GL_LINK_STATUS: u32 = 0x8B82;
const GL_EXTENSIONS: u32 = 0x1F03;
const GL_MAX_TEXTURE_SIZE: u32 = 0x0D33;
const GL_NO_ERROR: u32 = 0;
const GL_SYNC_GPU_COMMANDS_COMPLETE: u32 = 0x9117;
const GL_ALREADY_SIGNALED: u32 = 0x911A;
const GL_TIMEOUT_EXPIRED: u32 = 0x911B;
const GL_CONDITION_SATISFIED: u32 = 0x911C;
const LONGEST_WAIT_NANOSECONDS: u64 = 2_000_000_000;

functions! {
    Egl {
        error = c"eglGetError" () -> i32;
        address = c"eglGetProcAddress" (*const c_char) -> *mut c_void;
        query = c"eglQueryString" (*mut c_void, i32) -> *const c_char;
        initialize = c"eglInitialize" (*mut c_void, *mut i32, *mut i32) -> u32;
        terminate = c"eglTerminate" (*mut c_void) -> u32;
        release_thread = c"eglReleaseThread" () -> u32;
        bind_api = c"eglBindAPI" (u32) -> u32;
        create_context = c"eglCreateContext" (*mut c_void, *mut c_void, *mut c_void, *const i32) -> *mut c_void;
        destroy_context = c"eglDestroyContext" (*mut c_void, *mut c_void) -> u32;
        make_current = c"eglMakeCurrent" (*mut c_void, *mut c_void, *mut c_void, *mut c_void) -> u32;
        current_context = c"eglGetCurrentContext" () -> *mut c_void;
    }
}

functions! {
    Extensions {
        platform_display = c"eglGetPlatformDisplayEXT" (u32, *mut c_void, *const i32) -> *mut c_void;
        create_image = c"eglCreateImageKHR" (*mut c_void, *mut c_void, u32, *mut c_void, *const i32) -> *mut c_void;
        destroy_image = c"eglDestroyImageKHR" (*mut c_void, *mut c_void) -> u32;
        image_texture = c"glEGLImageTargetTexture2DOES" (u32, *mut c_void);
        formats = c"eglQueryDmaBufFormatsEXT" (*mut c_void, i32, *mut i32, *mut i32) -> u32;
        modifiers = c"eglQueryDmaBufModifiersEXT"
            (*mut c_void, i32, i32, *mut u64, *mut u32, *mut i32) -> u32;
    }
}

functions! {
    Reset {
        status = c"glGetGraphicsResetStatusEXT" () -> u32;
    }
}

functions! {
    Gl {
        error = c"glGetError" () -> u32;
        string = c"glGetString" (u32) -> *const c_char;
        integer = c"glGetIntegerv" (u32, *mut i32);
        viewport = c"glViewport" (i32, i32, i32, i32);
        clear_color = c"glClearColor" (f32, f32, f32, f32);
        clear = c"glClear" (u32);
        gen_textures = c"glGenTextures" (i32, *mut u32);
        delete_textures = c"glDeleteTextures" (i32, *const u32);
        bind_texture = c"glBindTexture" (u32, u32);
        texture_parameter = c"glTexParameteri" (u32, u32, i32);
        texture_storage = c"glTexStorage2D" (u32, i32, u32, i32, i32);
        gen_framebuffers = c"glGenFramebuffers" (i32, *mut u32);
        delete_framebuffers = c"glDeleteFramebuffers" (i32, *const u32);
        bind_framebuffer = c"glBindFramebuffer" (u32, u32);
        framebuffer_texture = c"glFramebufferTexture2D" (u32, u32, u32, u32, i32);
        framebuffer_status = c"glCheckFramebufferStatus" (u32) -> u32;
        create_shader = c"glCreateShader" (u32) -> u32;
        shader_source = c"glShaderSource" (u32, i32, *const *const c_char, *const i32);
        compile_shader = c"glCompileShader" (u32);
        shader_status = c"glGetShaderiv" (u32, u32, *mut i32);
        shader_log = c"glGetShaderInfoLog" (u32, i32, *mut i32, *mut c_char);
        delete_shader = c"glDeleteShader" (u32);
        create_program = c"glCreateProgram" () -> u32;
        attach_shader = c"glAttachShader" (u32, u32);
        link_program = c"glLinkProgram" (u32);
        program_status = c"glGetProgramiv" (u32, u32, *mut i32);
        program_log = c"glGetProgramInfoLog" (u32, i32, *mut i32, *mut c_char);
        delete_program = c"glDeleteProgram" (u32);
        use_program = c"glUseProgram" (u32);
        uniform_location = c"glGetUniformLocation" (u32, *const c_char) -> i32;
        uniform_two = c"glUniform2f" (i32, f32, f32);
        uniform_four = c"glUniform4f" (i32, f32, f32, f32, f32);
        gen_vertex_arrays = c"glGenVertexArrays" (i32, *mut u32);
        delete_vertex_arrays = c"glDeleteVertexArrays" (i32, *const u32);
        bind_vertex_array = c"glBindVertexArray" (u32);
        draw = c"glDrawArrays" (u32, i32, i32);
        read_pixels = c"glReadPixels" (i32, i32, i32, i32, u32, u32, *mut c_void);
        pixel_store = c"glPixelStorei" (u32, i32);
        gen_buffers = c"glGenBuffers" (i32, *mut u32);
        delete_buffers = c"glDeleteBuffers" (i32, *const u32);
        bind_buffer = c"glBindBuffer" (u32, u32);
        buffer_data = c"glBufferData" (u32, isize, *const c_void, u32);
        map_buffer = c"glMapBufferRange" (u32, isize, isize, u32) -> *mut c_void;
        unmap_buffer = c"glUnmapBuffer" (u32) -> u8;
        fence = c"glFenceSync" (u32, u32) -> *mut c_void;
        wait_fence = c"glClientWaitSync" (*mut c_void, u32, u64) -> u32;
        delete_fence = c"glDeleteSync" (*mut c_void);
        flush = c"glFlush" ();
        enable = c"glEnable" (u32);
        disable = c"glDisable" (u32);
        blend = c"glBlendFunc" (u32, u32);
        fill_texture = c"glTexSubImage2D" (u32, i32, i32, i32, i32, i32, u32, u32, *const c_void);
        copy_into_texture = c"glCopyTexSubImage2D" (u32, i32, i32, i32, i32, i32, i32, i32);
        shrink_texture = c"glGenerateMipmap" (u32);
    }
}

#[cfg(any(test, feature = "test-support"))]
functions! {
    Painting {
        scissor = c"glScissor" (i32, i32, i32, i32);
        finish = c"glFinish" ();
    }
}

struct Libraries {
    egl: Egl,
    gl: Gl,
    #[cfg(any(test, feature = "test-support"))]
    painting: Painting,
}

fn libraries() -> Result<&'static Libraries, Error> {
    static LIBRARIES: OnceLock<Result<Libraries, Error>> = OnceLock::new();
    LIBRARIES
        .get_or_init(|| {
            let egl = Library::open(&["libEGL.so.1", "libEGL.so"])?;
            let gles = Library::open(&["libGLESv2.so.2", "libGLESv2.so"])?;
            Ok(Libraries {
                egl: Egl::load(|name| egl.symbol(name))?,
                gl: Gl::load(|name| gles.symbol(name))?,
                #[cfg(any(test, feature = "test-support"))]
                painting: Painting::load(|name| gles.symbol(name))?,
            })
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// The native object an EGL display is made on.
struct Platform {
    kind: u32,
    native: *mut c_void,
    extension: &'static str,
    device: Option<Rc<gbm::Device>>,
}

/// A display, and the one context everything of a [`super::Gpu`] is made on.
pub(super) struct Context {
    egl: &'static Egl,
    pub(super) gl: &'static Gl,
    #[cfg(any(test, feature = "test-support"))]
    painting: &'static Painting,
    extensions: Extensions,
    reset: Option<Reset>,
    display: *mut c_void,
    context: *mut c_void,
    _device: Option<Rc<gbm::Device>>,
}

fn names(list: &str, name: &str) -> bool {
    list.split_ascii_whitespace().any(|extension| extension == name)
}

/// # Safety
///
/// `string` is null or a NUL-terminated string that outlives the call.
unsafe fn text(string: *const c_char) -> String {
    if string.is_null() {
        return String::new();
    }
    // SAFETY: as the caller promises.
    unsafe { CStr::from_ptr(string) }.to_string_lossy().into_owned()
}

/// Terminates a display that has no context yet.
struct Display {
    egl: &'static Egl,
    raw: *mut c_void,
}

impl Drop for Display {
    fn drop(&mut self) {
        // SAFETY: the display was initialized, and it is this module's alone:
        // each GBM device has a display of its own.
        unsafe {
            (self.egl.terminate)(self.raw);
            (self.egl.release_thread)();
        }
    }
}

impl Context {
    pub(super) fn on(device: &Rc<gbm::Device>) -> Result<Rc<Self>, Error> {
        Self::new(Platform {
            kind: EGL_PLATFORM_GBM,
            native: device.raw(),
            extension: "EGL_KHR_platform_gbm",
            device: Some(device.clone()),
        })
    }

    /// A context on no device, for the parts a software renderer can test.
    #[cfg(test)]
    pub(super) fn surfaceless() -> Result<Rc<Self>, Error> {
        Self::new(Platform {
            kind: EGL_PLATFORM_SURFACELESS,
            native: null_mut(),
            extension: "EGL_MESA_platform_surfaceless",
            device: None,
        })
    }

    fn new(platform: Platform) -> Result<Rc<Self>, Error> {
        let libraries = libraries()?;
        let egl = &libraries.egl;
        // SAFETY: a null display asks for the client's extensions.
        let client = unsafe { text((egl.query)(null_mut(), EGL_EXTENSIONS)) };
        for needed in [platform.extension, "EGL_EXT_platform_base"] {
            if !names(&client, needed) {
                return Err(Error::Missing(needed.to_owned()));
            }
        }
        // SAFETY: `name` is NUL-terminated.
        let lookup = |name: &CStr| unsafe { (egl.address)(name.as_ptr()) };
        let extensions = Extensions::load(lookup)?;
        // SAFETY: the native object is a live GBM device or null, as its
        // platform wants, and the attributes are terminated.
        let raw = unsafe { (extensions.platform_display)(platform.kind, platform.native, [EGL_NONE].as_ptr()) };
        if raw.is_null() {
            return Err(Error::Unsupported("EGL has no display on it".to_owned()));
        }
        // SAFETY: the display is valid, and null asks for no version.
        if unsafe { (egl.initialize)(raw, null_mut(), null_mut()) } != EGL_TRUE {
            return Err(Error::Unsupported("EGL does not start on it".to_owned()));
        }
        let display = Display { egl, raw };
        // SAFETY: the display is initialized.
        let offered = unsafe { text((egl.query)(raw, EGL_EXTENSIONS)) };
        for needed in ["EGL_KHR_surfaceless_context", "EGL_KHR_no_config_context"] {
            if !names(&offered, needed) {
                return Err(Error::Unsupported(format!("EGL has no {needed}")));
            }
        }
        let tells_of_resets = names(&offered, "EGL_EXT_create_context_robustness");
        let mut context = null_mut();
        if tells_of_resets {
            context = create_context(
                egl,
                raw,
                &[
                    EGL_CONTEXT_CLIENT_VERSION,
                    3,
                    EGL_RESET_NOTIFICATION_STRATEGY,
                    EGL_LOSE_CONTEXT_ON_RESET,
                    EGL_NONE,
                ],
            );
        }
        if context.is_null() {
            context = create_context(egl, raw, &[EGL_CONTEXT_CLIENT_VERSION, 3, EGL_NONE]);
        }
        if context.is_null() {
            return Err(Error::Unsupported("it has no OpenGL ES 3".to_owned()));
        }
        std::mem::forget(display);
        let made = Rc::new(Self {
            egl,
            gl: &libraries.gl,
            #[cfg(any(test, feature = "test-support"))]
            painting: &libraries.painting,
            extensions,
            reset: tells_of_resets.then(|| Reset::load(lookup).ok()).flatten(),
            display: raw,
            context,
            _device: platform.device,
        });
        made.enter()?;
        // SAFETY: the context is current.
        let gl_extensions = unsafe { text((made.gl.string)(GL_EXTENSIONS)) };
        if made._device.is_some() && !names(&gl_extensions, "GL_OES_EGL_image") {
            return Err(Error::Unsupported("GL has no GL_OES_EGL_image".to_owned()));
        }
        Ok(made)
    }

    /// Makes the context this thread's current one.
    pub(super) fn enter(&self) -> Result<(), Error> {
        // SAFETY: the display and context are live, and a surfaceless context
        // needs no surfaces.
        unsafe {
            if (self.egl.current_context)() == self.context
                || (self.egl.make_current)(self.display, null_mut(), null_mut(), self.context) == EGL_TRUE
            {
                return Ok(());
            }
            match (self.egl.error)() {
                EGL_CONTEXT_LOST => Err(Error::DeviceLost),
                code => Err(Error::failed("eglMakeCurrent", format_args!("{code:#x}"))),
            }
        }
    }

    /// An error if the GPU was reset or a GL call since the last check failed.
    pub(super) fn check(&self, what: &str) -> Result<(), Error> {
        if let Some(reset) = &self.reset {
            // SAFETY: the context is current.
            if unsafe { (reset.status)() } != GL_NO_ERROR {
                return Err(Error::DeviceLost);
            }
        }
        // SAFETY: the context is current.
        match unsafe { (self.gl.error)() } {
            GL_NO_ERROR => Ok(()),
            code => Err(Error::failed(what, format_args!("GL error {code:#x}"))),
        }
    }

    /// The largest width and height a texture has.
    pub(super) fn largest_texture(&self) -> Result<u32, Error> {
        self.enter()?;
        let mut largest = 0;
        // SAFETY: the context is current and the out-pointer is live.
        unsafe { (self.gl.integer)(GL_MAX_TEXTURE_SIZE, &raw mut largest) };
        Ok(u32::try_from(largest).unwrap_or(0))
    }

    /// Every format and modifier of a dma-buf that GL samples as an ordinary
    /// texture.
    pub(super) fn sampled(&self) -> Vec<(u32, u64)> {
        let mut all = Vec::new();
        for format in self.formats() {
            let Some(modifiers) = self.modifiers(format) else {
                continue;
            };
            let fourcc = format.cast_unsigned();
            if modifiers.is_empty() {
                all.push((fourcc, UNSPECIFIED));
            }
            all.extend(
                modifiers
                    .into_iter()
                    .filter(|(_, external)| *external == 0)
                    .map(|(modifier, _)| (fourcc, modifier)),
            );
        }
        all
    }

    fn formats(&self) -> Vec<i32> {
        let mut count = 0;
        // SAFETY: a capacity of zero asks for the count alone.
        let answered = unsafe { (self.extensions.formats)(self.display, 0, null_mut(), &raw mut count) };
        if answered == 0 {
            return Vec::new();
        }
        listed(usize::try_from(count).unwrap_or(0), &0, |formats| {
            let room = i32::try_from(formats.len()).ok()?;
            let mut written = 0;
            // SAFETY: the list has room for `room` formats.
            let answered =
                unsafe { (self.extensions.formats)(self.display, room, formats.as_mut_ptr(), &raw mut written) };
            (answered != 0).then(|| usize::try_from(written).unwrap_or(0))
        })
    }

    /// The modifiers of a format, each with whether it is only an external
    /// texture, or nothing when EGL does not say.
    fn modifiers(&self, format: i32) -> Option<Vec<(u64, u32)>> {
        let mut count = 0;
        // SAFETY: a capacity of zero asks for the count alone.
        let answered =
            unsafe { (self.extensions.modifiers)(self.display, format, 0, null_mut(), null_mut(), &raw mut count) };
        let room = usize::try_from(count).unwrap_or(0);
        if answered == 0 {
            return None;
        }
        let mut external = vec![0; room];
        let mut failed = false;
        let modifiers = listed(room, &0, |modifiers| {
            let mut written = 0;
            // SAFETY: both lists have room for `count` entries.
            let answered = unsafe {
                (self.extensions.modifiers)(
                    self.display,
                    format,
                    i32::try_from(room).unwrap_or(0),
                    modifiers.as_mut_ptr(),
                    external.as_mut_ptr(),
                    &raw mut written,
                )
            };
            failed = answered == 0;
            (!failed).then(|| usize::try_from(written).unwrap_or(0))
        });
        (!failed).then(|| modifiers.into_iter().zip(external).collect())
    }
}

fn create_context(egl: &Egl, display: *mut c_void, attributes: &[i32]) -> *mut c_void {
    // SAFETY: the display is initialized, no config is needed and none is
    // shared with, and the attributes are terminated.
    unsafe {
        (egl.bind_api)(EGL_OPENGL_ES_API);
        (egl.create_context)(display, null_mut(), null_mut(), attributes.as_ptr())
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        // SAFETY: both are live, everything made on them held this and is
        // gone, and the display is this context's alone.
        unsafe {
            (self.egl.make_current)(self.display, null_mut(), null_mut(), null_mut());
            (self.egl.destroy_context)(self.display, self.context);
        }
        drop(Display {
            egl: self.egl,
            raw: self.display,
        });
    }
}

/// A part of a picture in pixels from its top left.
#[cfg(any(test, feature = "test-support"))]
#[derive(Clone, Copy, Debug)]
pub(crate) struct Part {
    pub(crate) x: u32,
    pub(crate) y: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

/// A texture and the framebuffer that draws into it.
pub(super) struct Texture {
    context: Rc<Context>,
    pub(super) texture: u32,
    framebuffer: u32,
    pub(super) width: u32,
    pub(super) height: u32,
}

pub(super) fn signed(number: u32) -> Result<i32, Error> {
    i32::try_from(number).map_err(|_| Error::Unsupported(format!("{number} pixels are too many")))
}

impl Texture {
    fn named(context: &Rc<Context>, width: u32, height: u32) -> Result<Self, Error> {
        context.enter()?;
        let mut texture = 0;
        // SAFETY: the context is current and the out-pointer is live.
        unsafe {
            (context.gl.gen_textures)(1, &raw mut texture);
            (context.gl.bind_texture)(GL_TEXTURE_2D, texture);
            for (name, value) in [
                (GL_TEXTURE_MIN_FILTER, GL_LINEAR),
                (GL_TEXTURE_MAG_FILTER, GL_LINEAR),
                (GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE),
                (GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE),
            ] {
                (context.gl.texture_parameter)(GL_TEXTURE_2D, name, value);
            }
        }
        Ok(Self {
            context: context.clone(),
            texture,
            framebuffer: 0,
            width,
            height,
        })
    }

    /// An empty texture to draw into.
    pub(super) fn new(context: &Rc<Context>, format: u32, width: u32, height: u32) -> Result<Self, Error> {
        let mut made = Self::named(context, width, height)?;
        // SAFETY: the context is current with the new texture bound.
        unsafe { (context.gl.texture_storage)(GL_TEXTURE_2D, 1, format, signed(width)?, signed(height)?) };
        made.attach()?;
        Ok(made)
    }

    /// A colour picture to be filled from memory and drawn at any size.
    pub(super) fn shrinking(context: &Rc<Context>, width: u32, height: u32) -> Result<Self, Error> {
        let made = Self::named(context, width, height)?;
        let levels = signed(width.max(height).max(1).ilog2() + 1)?;
        // SAFETY: the context is current with the new texture bound.
        unsafe {
            (context.gl.texture_storage)(GL_TEXTURE_2D, levels, GL_RGBA8, signed(width)?, signed(height)?);
            (context.gl.texture_parameter)(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR_MIPMAP_LINEAR);
        }
        context.check("making a texture")?;
        Ok(made)
    }

    /// Fills a picture of [`Texture::shrinking`] with rows of four bytes a
    /// pixel. The context is current.
    pub(super) fn fill(&self, pixels: &[u8]) -> Result<(), Error> {
        if u64::try_from(pixels.len()).ok() != Some(u64::from(self.width) * u64::from(self.height) * 4) {
            return Err(Error::Failed("the picture is not of the texture's size".to_owned()));
        }
        let gl = self.context.gl;
        // SAFETY: the context is current, the texture is live, and the bytes
        // are as many as the call reads.
        unsafe {
            (gl.bind_texture)(GL_TEXTURE_2D, self.texture);
            (gl.fill_texture)(
                GL_TEXTURE_2D,
                0,
                0,
                0,
                signed(self.width)?,
                signed(self.height)?,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                pixels.as_ptr().cast(),
            );
            (gl.shrink_texture)(GL_TEXTURE_2D);
        }
        self.context.check("filling a texture")
    }

    /// Copies a square of `from` into this texture. The context is current.
    pub(super) fn copy_from(&self, from: &Self, to: (u32, u32), at: (u32, u32), side: u32) -> Result<(), Error> {
        from.bind_target();
        let gl = self.context.gl;
        // SAFETY: the context is current with the framebuffer that is read
        // bound, and both textures are live. GL refuses what is outside them.
        unsafe {
            (gl.bind_texture)(GL_TEXTURE_2D, self.texture);
            (gl.copy_into_texture)(
                GL_TEXTURE_2D,
                0,
                signed(to.0)?,
                signed(to.1)?,
                signed(at.0)?,
                signed(at.1)?,
                signed(side)?,
                signed(side)?,
            );
        }
        Ok(())
    }

    /// A colour picture of no other program's.
    #[cfg(test)]
    pub(super) fn picture(context: &Rc<Context>, width: u32, height: u32) -> Result<Self, Error> {
        Self::new(context, GL_RGBA8, width, height)
    }

    /// The picture in a dma-buf, to sample.
    pub(super) fn import(
        context: &Rc<Context>,
        Size { width, height }: Size,
        fourcc: u32,
        modifier: u64,
        planes: &[gbm::Plane],
    ) -> Result<Self, Error> {
        if planes.len() > PLANE_ATTRIBUTES.len() {
            return Err(Error::Unsupported(format!("a buffer of {} planes", planes.len())));
        }
        let mut attributes = vec![
            EGL_WIDTH,
            signed(width)?,
            EGL_HEIGHT,
            signed(height)?,
            EGL_LINUX_DRM_FOURCC,
            fourcc.cast_signed(),
        ];
        for (plane, names) in planes.iter().zip(PLANE_ATTRIBUTES) {
            let [descriptor, offset, pitch, low, high] = names;
            attributes.extend([
                descriptor,
                plane.descriptor.as_raw_fd(),
                offset,
                signed(plane.offset)?,
                pitch,
                signed(plane.stride)?,
            ]);
            if modifier != UNSPECIFIED {
                let [a, b, c, d, e, f, g, h] = modifier.to_ne_bytes();
                let (first, second) = (i32::from_ne_bytes([a, b, c, d]), i32::from_ne_bytes([e, f, g, h]));
                let (low_half, high_half) = if cfg!(target_endian = "little") {
                    (first, second)
                } else {
                    (second, first)
                };
                attributes.extend([low, low_half, high, high_half]);
            }
        }
        attributes.push(EGL_NONE);
        let made = Self::named(context, width, height)?;
        // SAFETY: the display is live, a dma-buf takes no context or client
        // buffer, and the attributes are terminated. EGL borrows the
        // descriptors for the call.
        let image = unsafe {
            (context.extensions.create_image)(
                context.display,
                null_mut(),
                EGL_LINUX_DMA_BUF,
                null_mut(),
                attributes.as_ptr(),
            )
        };
        if image.is_null() {
            // SAFETY: no arguments.
            let code = unsafe { (context.egl.error)() };
            return Err(Error::failed("eglCreateImageKHR", format_args!("{code:#x}")));
        }
        // SAFETY: the context is current with the new texture bound, which
        // keeps the image's memory once it is its target.
        unsafe {
            (context.extensions.image_texture)(GL_TEXTURE_2D, image);
            (context.extensions.destroy_image)(context.display, image);
        }
        context.check("sampling a buffer")?;
        Ok(made)
    }

    fn attach(&mut self) -> Result<(), Error> {
        let gl = self.context.gl;
        // SAFETY: the context is current and the texture is live.
        let status = unsafe {
            (gl.gen_framebuffers)(1, &raw mut self.framebuffer);
            (gl.bind_framebuffer)(GL_FRAMEBUFFER, self.framebuffer);
            (gl.framebuffer_texture)(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, self.texture, 0);
            (gl.framebuffer_status)(GL_FRAMEBUFFER)
        };
        self.context.check("making a texture")?;
        if status != GL_FRAMEBUFFER_COMPLETE {
            return Err(Error::Unsupported(format!(
                "it cannot draw into a texture ({status:#x})"
            )));
        }
        Ok(())
    }

    /// Makes this what is drawn into and read from. The context is current.
    pub(super) fn bind_target(&self) {
        // SAFETY: the context is current and the framebuffer is live.
        unsafe { (self.context.gl.bind_framebuffer)(GL_FRAMEBUFFER, self.framebuffer) };
    }

    /// Fills parts of the picture with colours, and waits until it is done.
    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn paint(&mut self, parts: &[(super::Part, [f32; 3])]) -> Result<(), Error> {
        const GL_SCISSOR_TEST: u32 = 0x0C11;
        self.context.enter()?;
        if self.framebuffer == 0 {
            self.attach()?;
        }
        self.bind_target();
        let (gl, painting) = (self.context.gl, self.context.painting);
        // SAFETY: the context is current with this texture's framebuffer bound.
        unsafe {
            (gl.enable)(GL_SCISSOR_TEST);
            for (part, [red, green, blue]) in parts {
                (painting.scissor)(
                    signed(part.x)?,
                    signed(part.y)?,
                    signed(part.width)?,
                    signed(part.height)?,
                );
                (gl.clear_color)(*red, *green, *blue, 1.);
                (gl.clear)(GL_COLOR_BUFFER_BIT);
            }
            (gl.disable)(GL_SCISSOR_TEST);
            (painting.finish)();
        }
        self.context.check("painting a picture")
    }
}

impl Drop for Texture {
    fn drop(&mut self) {
        if self.context.enter().is_err() {
            return;
        }
        // SAFETY: the context is current and both names are this texture's.
        unsafe {
            if self.framebuffer != 0 {
                (self.context.gl.delete_framebuffers)(1, &raw const self.framebuffer);
            }
            (self.context.gl.delete_textures)(1, &raw const self.texture);
        }
    }
}

/// A linked program that draws one triangle over the viewport.
pub(super) struct Program {
    context: Rc<Context>,
    pub(super) program: u32,
}

impl Program {
    pub(super) fn new(context: &Rc<Context>, vertex: &str, fragment: &str) -> Result<Self, Error> {
        context.enter()?;
        let gl = context.gl;
        // SAFETY: the context is current.
        let made = Self {
            context: context.clone(),
            program: unsafe { (gl.create_program)() },
        };
        for (kind, source) in [(GL_VERTEX_SHADER, vertex), (GL_FRAGMENT_SHADER, fragment)] {
            let source = CString::new(source).map_err(|error| Error::failed("a shader", error))?;
            let pointer = source.as_ptr();
            let mut compiled = 0;
            // SAFETY: the context is current, and every pointer lives through
            // its call. A deleted shader stays until its program goes.
            unsafe {
                let shader = (gl.create_shader)(kind);
                (gl.shader_source)(shader, 1, &raw const pointer, null());
                (gl.compile_shader)(shader);
                (gl.shader_status)(shader, GL_COMPILE_STATUS, &raw mut compiled);
                if compiled == 0 {
                    let log = log_of(|room, log| (gl.shader_log)(shader, room, null_mut(), log));
                    (gl.delete_shader)(shader);
                    return Err(Error::failed("compiling a shader", log));
                }
                (gl.attach_shader)(made.program, shader);
                (gl.delete_shader)(shader);
            }
        }
        let mut linked = 0;
        // SAFETY: the context is current, the program is live and the
        // out-pointer is.
        unsafe {
            (gl.link_program)(made.program);
            (gl.program_status)(made.program, GL_LINK_STATUS, &raw mut linked);
            if linked == 0 {
                let log = log_of(|room, log| (gl.program_log)(made.program, room, null_mut(), log));
                return Err(Error::failed("linking a program", log));
            }
        }
        Ok(made)
    }

    pub(super) fn uniform(&self, name: &CStr) -> i32 {
        // SAFETY: the program is linked and the name is NUL-terminated.
        unsafe { (self.context.gl.uniform_location)(self.program, name.as_ptr()) }
    }
}

fn log_of(read: impl FnOnce(i32, *mut c_char)) -> String {
    let mut log = [0u8; 1024];
    read(1023, log.as_mut_ptr().cast());
    CStr::from_bytes_until_nul(&log).map_or_else(|_| String::new(), |log| log.to_string_lossy().trim().to_owned())
}

impl Drop for Program {
    fn drop(&mut self) {
        if self.context.enter().is_ok() {
            // SAFETY: the context is current and the program is live.
            unsafe { (self.context.gl.delete_program)(self.program) };
        }
    }
}

/// A point in the GPU's work.
pub(super) struct Fence {
    context: Rc<Context>,
    sync: *mut c_void,
}

impl Fence {
    /// Marks the work given so far, and sends it to the GPU.
    pub(super) fn after_work(context: &Rc<Context>) -> Result<Self, Error> {
        // SAFETY: the caller has just drawn, so the context is current.
        let sync = unsafe {
            let sync = (context.gl.fence)(GL_SYNC_GPU_COMMANDS_COMPLETE, 0);
            (context.gl.flush)();
            sync
        };
        if sync.is_null() {
            context.check("glFenceSync")?;
            return Err(Error::DeviceLost);
        }
        Ok(Self {
            context: context.clone(),
            sync,
        })
    }

    pub(super) fn is_done(&self) -> Result<bool, Error> {
        self.waited(0)
    }

    /// Waits until the GPU has done the work. One that takes longer than any
    /// picture could is lost.
    pub(super) fn wait(&self) -> Result<(), Error> {
        if self.waited(LONGEST_WAIT_NANOSECONDS)? {
            Ok(())
        } else {
            Err(Error::DeviceLost)
        }
    }

    fn waited(&self, nanoseconds: u64) -> Result<bool, Error> {
        self.context.enter()?;
        // SAFETY: the context is current and the fence is live.
        match unsafe { (self.context.gl.wait_fence)(self.sync, 0, nanoseconds) } {
            GL_ALREADY_SIGNALED | GL_CONDITION_SATISFIED => Ok(true),
            GL_TIMEOUT_EXPIRED => {
                self.context.check("waiting for the GPU")?;
                Ok(false)
            }
            _ => {
                self.context.check("waiting for the GPU")?;
                Err(Error::DeviceLost)
            }
        }
    }
}

impl Drop for Fence {
    fn drop(&mut self) {
        if self.context.enter().is_ok() {
            // SAFETY: the context is current and the fence is live.
            unsafe { (self.context.gl.delete_fence)(self.sync) };
        }
    }
}
