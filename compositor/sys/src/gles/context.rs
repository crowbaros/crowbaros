use std::{
    cell::RefCell,
    collections::HashMap,
    ffi::{CStr, CString, c_char, c_void},
    io,
    path::PathBuf,
    ptr,
    rc::Rc,
};

use super::ffi::{
    Context, Display, EGL_CONTEXT_CLIENT_VERSION, EGL_DEVICE_EXT, EGL_DRM_DEVICE_FILE_EXT,
    EGL_DRM_RENDER_NODE_FILE_EXT, EGL_EXTENSIONS, EGL_NONE, EGL_OPENGL_ES_API, EGL_PLATFORM_GBM_KHR,
    EGL_PLATFORM_SURFACELESS_MESA, EGL_TRUE, EglDeviceQueries, EglDmabufQueries, EglExtensions, EglFunctions,
    EglNativeFenceFunctions, GL_COMPILE_STATUS, GL_EXTENSIONS, GL_FRAGMENT_SHADER, GL_LINK_STATUS, GL_RENDERER,
    GL_VERTEX_SHADER, GlFunctions, GlImageFunctions, libraries,
};
use crate::gbm;

/// A format and modifier EGL can import.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DmabufFormat {
    pub format: u32,
    pub modifier: u64,
    /// Sampled only as an external texture: it can be shown, not drawn into.
    pub external_only: bool,
}

const VERTEX_SHADER: &str = "
attribute vec2 position;
uniform vec2 viewport;
uniform vec4 destination;
uniform vec4 source;
varying vec2 coordinate;
void main() {
    vec2 pixel = destination.xy + position * destination.zw;
    gl_Position = vec4(pixel / viewport * 2.0 - 1.0, 0.0, 1.0);
    coordinate = source.xy + position * source.zw;
}
";

/// Premultiplied colour, optionally with red and blue swapped (shared
/// memory is uploaded as bytes, which GL reads as RGBA), optionally opaque,
/// and faded by `alpha`.
const FRAGMENT_BODY: &str = "
varying vec2 coordinate;
uniform float alpha;
uniform float swap;
uniform float opaque;
void main() {
    vec4 colour = texture2D(sampler, coordinate);
    colour = mix(colour, colour.bgra, swap);
    colour.a = mix(colour.a, 1.0, opaque);
    gl_FragColor = colour * alpha;
}
";

/// One linked program and its uniforms.
pub(super) struct Program {
    pub(super) id: u32,
    pub(super) viewport: i32,
    pub(super) destination: i32,
    pub(super) source: i32,
    pub(super) alpha: i32,
    pub(super) swap: i32,
    pub(super) opaque: i32,
}

pub(super) struct Inner {
    pub(super) egl: &'static EglFunctions,
    pub(super) extensions: EglExtensions,
    pub(super) gl: &'static GlFunctions,
    pub(super) images: Option<GlImageFunctions>,
    pub(super) read_bgra: bool,
    pub(super) native_fence: Option<EglNativeFenceFunctions>,
    dmabuf_queries: Option<EglDmabufQueries>,
    device_queries: Option<EglDeviceQueries>,
    pub(super) display: Display,
    context: Context,
    pub(super) textures: Program,
    pub(super) external: Option<Program>,
    /// Whether each format and modifier can be sampled only as an external
    /// texture.
    pub(super) external_only: RefCell<HashMap<(u32, u64), bool>>,
    /// Kept alive while EGL draws on it.
    _gbm: Option<gbm::Device>,
}

impl Inner {
    /// Makes the context current, if another thread's work has not.
    pub(super) fn current(&self) {
        // Safety: the display and context are live.
        unsafe {
            if (self.egl.eglGetCurrentContext)() != self.context {
                (self.egl.eglMakeCurrent)(self.display, ptr::null_mut(), ptr::null_mut(), self.context);
            }
        }
    }

    pub(super) fn egl_error(&self, what: &str) -> io::Error {
        // Safety: no arguments.
        let code = unsafe { (self.egl.eglGetError)() };
        io::Error::other(format!("{what} failed: EGL error {code:#x}"))
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        // The programs are this context's: it is made current to delete them.
        self.current();
        // Safety: the context and display are live, and every texture and
        // target that used them held this and is gone.
        unsafe {
            (self.gl.glDeleteProgram)(self.textures.id);
            if let Some(external) = &self.external {
                (self.gl.glDeleteProgram)(external.id);
            }
            (self.egl.eglMakeCurrent)(self.display, ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
            (self.egl.eglDestroyContext)(self.display, self.context);
        }
        // Never call eglTerminate: EGL displays are process-global per platform/device, so terminating kills sibling contexts.
    }
}

/// An EGL display and a GLES 2 context on it, current on this thread. A
/// clone is the same context, so textures one imports another draws.
#[derive(Clone)]
pub struct Gles(pub(super) Rc<Inner>);

fn has_extension(list: &str, name: &str) -> bool {
    list.split_ascii_whitespace().any(|extension| extension == name)
}

impl Gles {
    /// A context on a GBM device: the display's GPU, or a render node.
    pub fn on_gbm(device: &gbm::Device) -> io::Result<Gles> {
        Self::new(
            EGL_PLATFORM_GBM_KHR,
            device.raw(),
            "EGL_KHR_platform_gbm",
            Some(device.clone()),
        )
    }

    /// A context on no display, drawn with what GPU Mesa gives it, into
    /// offscreen textures. For the tests.
    pub fn surfaceless() -> io::Result<Gles> {
        Self::new(
            EGL_PLATFORM_SURFACELESS_MESA,
            ptr::null_mut(),
            "EGL_MESA_platform_surfaceless",
            None,
        )
    }

    fn new(platform: u32, native: *mut c_void, needed: &str, gbm: Option<gbm::Device>) -> io::Result<Gles> {
        let libraries = libraries().ok_or_else(|| io::Error::other("libEGL or libGLESv2 could not be loaded"))?;
        let egl = &libraries.egl;
        let lookup = |name: &CStr| {
            // Safety: `name` is NUL-terminated.
            unsafe { (egl.eglGetProcAddress)(name.as_ptr()) }
        };
        // Safety: EGL_NO_DISPLAY asks for the client extensions.
        let client = unsafe { (egl.eglQueryString)(ptr::null_mut(), EGL_EXTENSIONS) };
        let client = if client.is_null() {
            String::new()
        } else {
            // Safety: EGL returns a NUL-terminated string it owns.
            unsafe { CStr::from_ptr(client) }.to_string_lossy().into_owned()
        };
        if !has_extension(&client, needed) || !has_extension(&client, "EGL_EXT_platform_base") {
            return Err(io::Error::other(format!("EGL has no {needed}")));
        }
        let extensions = EglExtensions::load(lookup).map_err(|name| io::Error::other(format!("EGL has no {name}")))?;
        // Safety: the native display is a live GBM device or null for
        // surfaceless, and the attribute list is empty.
        let display = unsafe { (extensions.eglGetPlatformDisplayEXT)(platform, native, [EGL_NONE].as_ptr()) };
        if display.is_null() {
            return Err(io::Error::other("eglGetPlatformDisplayEXT failed"));
        }
        let (mut major, mut minor) = (0, 0);
        // Safety: the display is valid and the out-pointers are live.
        if unsafe { (egl.eglInitialize)(display, &mut major, &mut minor) } != EGL_TRUE {
            return Err(io::Error::other("eglInitialize failed"));
        }
        // Safety: the display was initialized.
        let display_extensions = unsafe { CStr::from_ptr((egl.eglQueryString)(display, EGL_EXTENSIONS)) }
            .to_string_lossy()
            .into_owned();
        // Leave the display initialized on error: EGL displays are process-global and may serve sibling contexts.
        for needed in ["EGL_KHR_surfaceless_context", "EGL_KHR_image_base"] {
            if !has_extension(&display_extensions, needed) {
                return Err(io::Error::other(format!("the EGL display has no {needed}")));
            }
        }
        if !has_extension(&display_extensions, "EGL_KHR_no_config_context")
            && !has_extension(&display_extensions, "EGL_MESA_configless_context")
        {
            return Err(io::Error::other("the EGL display needs a config for a context"));
        }
        // Safety: a valid API.
        unsafe { (egl.eglBindAPI)(EGL_OPENGL_ES_API) };
        let attributes = [EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE];
        // Safety: the display was initialized; no config, no sharing.
        let context = unsafe { (egl.eglCreateContext)(display, ptr::null_mut(), ptr::null_mut(), attributes.as_ptr()) };
        if context.is_null() {
            return Err(io::Error::other("eglCreateContext failed"));
        }
        // Safety: surfaceless contexts need no surfaces.
        if unsafe { (egl.eglMakeCurrent)(display, ptr::null_mut(), ptr::null_mut(), context) } != EGL_TRUE {
            // Safety: both are live.
            unsafe {
                (egl.eglDestroyContext)(display, context);
            }
            return Err(io::Error::other("eglMakeCurrent failed"));
        }
        let gl = &libraries.gl;
        // Safety: the context is current.
        let gl_extensions = unsafe { CStr::from_ptr((gl.glGetString)(GL_EXTENSIONS).cast()) }
            .to_string_lossy()
            .into_owned();
        let images = has_extension(&gl_extensions, "GL_OES_EGL_image")
            .then(|| GlImageFunctions::load(lookup).ok())
            .flatten();
        let dmabuf_queries = has_extension(&display_extensions, "EGL_EXT_image_dma_buf_import_modifiers")
            .then(|| EglDmabufQueries::load(lookup).ok())
            .flatten();
        let device_queries = has_extension(&client, "EGL_EXT_device_query")
            .then(|| EglDeviceQueries::load(lookup).ok())
            .flatten();
        let native_fence = (has_extension(&display_extensions, "EGL_KHR_fence_sync")
            && has_extension(&display_extensions, "EGL_ANDROID_native_fence_sync"))
        .then(|| EglNativeFenceFunctions::load(lookup).ok())
        .flatten();
        let compile = |prelude: &str, sampler: &str| -> io::Result<Program> {
            let fragment = format!("{prelude}precision mediump float;\nuniform {sampler} sampler;\n{FRAGMENT_BODY}");
            // Safety: the context is current.
            unsafe { link(gl, VERTEX_SHADER, &fragment) }
        };
        let textures = compile("", "sampler2D")?;
        let external = has_extension(&gl_extensions, "GL_OES_EGL_image_external")
            .then(|| compile("#extension GL_OES_EGL_image_external : require\n", "samplerExternalOES").ok())
            .flatten();
        Ok(Gles(Rc::new(Inner {
            egl,
            extensions,
            gl,
            images,
            read_bgra: cfg!(target_endian = "little") && has_extension(&gl_extensions, "GL_EXT_read_format_bgra"),
            native_fence,
            dmabuf_queries,
            device_queries,
            display,
            context,
            textures,
            external,
            external_only: RefCell::new(HashMap::new()),
            _gbm: gbm,
        })))
    }

    /// The GPU the context draws with, as GL names it.
    pub fn renderer(&self) -> String {
        self.0.current();
        // Safety: the context is current.
        unsafe { CStr::from_ptr((self.0.gl.glGetString)(GL_RENDERER).cast()) }
            .to_string_lossy()
            .into_owned()
    }

    /// Whether the EGL display supports exporting native sync fences
    /// (`EGL_ANDROID_native_fence_sync`).
    pub fn supports_native_fence(&self) -> bool {
        self.0.native_fence.is_some()
    }

    /// The render node of the device EGL draws on, where it says.
    pub fn render_node(&self) -> Option<PathBuf> {
        let queries = self.0.device_queries.as_ref()?;
        let mut device: isize = 0;
        // Safety: the display is live and the out-pointer is.
        if unsafe { (queries.eglQueryDisplayAttribEXT)(self.0.display, EGL_DEVICE_EXT, &mut device) } != EGL_TRUE {
            return None;
        }
        for name in [EGL_DRM_RENDER_NODE_FILE_EXT, EGL_DRM_DEVICE_FILE_EXT] {
            // Safety: the device came from EGL.
            let path = unsafe { (queries.eglQueryDeviceStringEXT)(device as *mut c_void, name) };
            if !path.is_null() {
                // Safety: EGL returns a NUL-terminated string it owns.
                let path = unsafe { CStr::from_ptr(path) }.to_string_lossy().into_owned();
                return Some(PathBuf::from(path));
            }
        }
        None
    }

    /// Every dma-buf format and modifier EGL imports and this context can
    /// draw: one EGL samples only as an external texture is left out where GL
    /// has none.
    pub fn dmabuf_formats(&self) -> Vec<DmabufFormat> {
        let (Some(queries), Some(_)) = (&self.0.dmabuf_queries, &self.0.images) else {
            return Vec::new();
        };
        let display = self.0.display;
        let mut count = 0;
        // Safety: asking for the count alone.
        if unsafe { (queries.eglQueryDmaBufFormatsEXT)(display, 0, ptr::null_mut(), &mut count) } != EGL_TRUE {
            return Vec::new();
        }
        let mut formats = vec![0i32; count.max(0) as usize];
        // Safety: the vector holds `count` formats.
        unsafe { (queries.eglQueryDmaBufFormatsEXT)(display, count, formats.as_mut_ptr(), &mut count) };
        formats.truncate(count.max(0) as usize);
        let mut all = Vec::new();
        for format in formats {
            let mut count = 0;
            // Safety: asking for the count alone.
            unsafe {
                (queries.eglQueryDmaBufModifiersEXT)(display, format, 0, ptr::null_mut(), ptr::null_mut(), &mut count)
            };
            let mut modifiers = vec![0u64; count.max(0) as usize];
            let mut external = vec![0u32; count.max(0) as usize];
            // Safety: both vectors hold `count` entries.
            unsafe {
                (queries.eglQueryDmaBufModifiersEXT)(
                    display,
                    format,
                    count,
                    modifiers.as_mut_ptr(),
                    external.as_mut_ptr(),
                    &mut count,
                )
            };
            let count = count.max(0) as usize;
            if count == 0 {
                // Without modifiers, the driver chooses the layout.
                all.push(DmabufFormat {
                    format: format as u32,
                    modifier: gbm::MODIFIER_INVALID,
                    external_only: false,
                });
            }
            for index in 0..count.min(modifiers.len()) {
                all.push(DmabufFormat {
                    format: format as u32,
                    modifier: modifiers[index],
                    external_only: external[index] != 0,
                });
            }
        }
        let mut known = self.0.external_only.borrow_mut();
        for format in &all {
            known.insert((format.format, format.modifier), format.external_only);
        }
        let external = self.0.external.is_some();
        all.retain(|format| external || !format.external_only);
        all
    }
}

/// Compiles and links a program, with `position` at attribute 0.
///
/// # Safety
///
/// The context must be current.
unsafe fn link(gl: &GlFunctions, vertex: &str, fragment: &str) -> io::Result<Program> {
    // Safety: as the caller promises; every pointer passed lives through the
    // call.
    unsafe {
        let compile = |kind: u32, source: &str| -> io::Result<u32> {
            let shader = (gl.glCreateShader)(kind);
            let source = CString::new(source).map_err(io::Error::other)?;
            let sources = [source.as_ptr()];
            (gl.glShaderSource)(shader, 1, sources.as_ptr(), ptr::null());
            (gl.glCompileShader)(shader);
            let mut ok = 0;
            (gl.glGetShaderiv)(shader, GL_COMPILE_STATUS, &mut ok);
            if ok == 0 {
                let mut log = vec![0 as c_char; 1024];
                (gl.glGetShaderInfoLog)(shader, log.len() as i32, ptr::null_mut(), log.as_mut_ptr());
                (gl.glDeleteShader)(shader);
                let message = CStr::from_ptr(log.as_ptr()).to_string_lossy().into_owned();
                return Err(io::Error::other(format!("a shader did not compile: {message}")));
            }
            Ok(shader)
        };
        let vertex = compile(GL_VERTEX_SHADER, vertex)?;
        let fragment = match compile(GL_FRAGMENT_SHADER, fragment) {
            Ok(shader) => shader,
            Err(error) => {
                (gl.glDeleteShader)(vertex);
                return Err(error);
            }
        };
        let program = (gl.glCreateProgram)();
        (gl.glAttachShader)(program, vertex);
        (gl.glAttachShader)(program, fragment);
        (gl.glBindAttribLocation)(program, 0, c"position".as_ptr());
        (gl.glLinkProgram)(program);
        (gl.glDeleteShader)(vertex);
        (gl.glDeleteShader)(fragment);
        let mut ok = 0;
        (gl.glGetProgramiv)(program, GL_LINK_STATUS, &mut ok);
        if ok == 0 {
            let mut log = vec![0 as c_char; 1024];
            (gl.glGetProgramInfoLog)(program, log.len() as i32, ptr::null_mut(), log.as_mut_ptr());
            (gl.glDeleteProgram)(program);
            let message = CStr::from_ptr(log.as_ptr()).to_string_lossy().into_owned();
            return Err(io::Error::other(format!("a program did not link: {message}")));
        }
        let uniform = |name: &CStr| (gl.glGetUniformLocation)(program, name.as_ptr());
        (gl.glUseProgram)(program);
        (gl.glUniform1i)(uniform(c"sampler"), 0);
        Ok(Program {
            id: program,
            viewport: uniform(c"viewport"),
            destination: uniform(c"destination"),
            source: uniform(c"source"),
            alpha: uniform(c"alpha"),
            swap: uniform(c"swap"),
            opaque: uniform(c"opaque"),
        })
    }
}
