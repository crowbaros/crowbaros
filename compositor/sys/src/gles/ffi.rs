use std::{
    ffi::{c_char, c_void},
    sync::OnceLock,
};

use crate::dl::{Library, functions};

pub(super) type Display = *mut c_void;
pub(super) type Context = *mut c_void;
pub(super) type Image = *mut c_void;
pub(super) type Sync = *mut c_void;

pub(super) const EGL_NONE: i32 = 0x3038;
pub(super) const EGL_TRUE: u32 = 1;
pub(super) const EGL_EXTENSIONS: i32 = 0x3055;
pub(super) const EGL_OPENGL_ES_API: u32 = 0x30A0;
pub(super) const EGL_CONTEXT_CLIENT_VERSION: i32 = 0x3098;
pub(super) const EGL_PLATFORM_GBM_KHR: u32 = 0x31D7;
pub(super) const EGL_PLATFORM_SURFACELESS_MESA: u32 = 0x31DD;
pub(super) const EGL_WIDTH: i32 = 0x3057;
pub(super) const EGL_HEIGHT: i32 = 0x3056;
pub(super) const EGL_LINUX_DMA_BUF_EXT: u32 = 0x3270;
pub(super) const EGL_LINUX_DRM_FOURCC_EXT: i32 = 0x3271;
pub(super) const EGL_IMAGE_PRESERVED_KHR: i32 = 0x30D2;
pub(super) const EGL_DEVICE_EXT: i32 = 0x322C;
pub(super) const EGL_DRM_DEVICE_FILE_EXT: i32 = 0x3233;
pub(super) const EGL_DRM_RENDER_NODE_FILE_EXT: i32 = 0x3377;
pub(super) const EGL_SYNC_NATIVE_FENCE_ANDROID: u32 = 0x3144;

/// The EGL attribute names for each of up to four dma-buf planes.
pub(super) const PLANE_ATTRIBUTES: [[i32; 5]; 4] = [
    [0x3272, 0x3273, 0x3274, 0x3443, 0x3444],
    [0x3275, 0x3276, 0x3277, 0x3445, 0x3446],
    [0x3278, 0x3279, 0x327A, 0x3447, 0x3448],
    [0x3440, 0x3441, 0x3442, 0x3449, 0x344A],
];

pub(super) const GL_TEXTURE_2D: u32 = 0x0DE1;
pub(super) const GL_TEXTURE_EXTERNAL_OES: u32 = 0x8D65;
pub(super) const GL_BGRA_EXT: u32 = 0x80E1;
pub(super) const GL_RGBA: u32 = 0x1908;
pub(super) const GL_UNSIGNED_BYTE: u32 = 0x1401;
pub(super) const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
pub(super) const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
pub(super) const GL_TEXTURE_WRAP_S: u32 = 0x2802;
pub(super) const GL_TEXTURE_WRAP_T: u32 = 0x2803;
pub(super) const GL_LINEAR: i32 = 0x2601;
pub(super) const GL_CLAMP_TO_EDGE: i32 = 0x812F;
pub(super) const GL_FRAMEBUFFER: u32 = 0x8D40;
pub(super) const GL_RENDERBUFFER: u32 = 0x8D41;
pub(super) const GL_COLOR_ATTACHMENT0: u32 = 0x8CE0;
pub(super) const GL_FRAMEBUFFER_COMPLETE: u32 = 0x8CD5;
pub(super) const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
pub(super) const GL_SCISSOR_TEST: u32 = 0x0C11;
pub(super) const GL_BLEND: u32 = 0x0BE2;
pub(super) const GL_ONE: u32 = 1;
pub(super) const GL_ONE_MINUS_SRC_ALPHA: u32 = 0x0303;
pub(super) const GL_VERTEX_SHADER: u32 = 0x8B31;
pub(super) const GL_FRAGMENT_SHADER: u32 = 0x8B30;
pub(super) const GL_COMPILE_STATUS: u32 = 0x8B81;
pub(super) const GL_LINK_STATUS: u32 = 0x8B82;
pub(super) const GL_FLOAT: u32 = 0x1406;
pub(super) const GL_TRIANGLE_STRIP: u32 = 0x0005;
pub(super) const GL_EXTENSIONS: u32 = 0x1F03;
pub(super) const GL_RENDERER: u32 = 0x1F01;
pub(super) const GL_TEXTURE0: u32 = 0x84C0;
pub(super) const GL_PACK_ALIGNMENT: u32 = 0x0D05;
pub(super) const GL_UNPACK_ALIGNMENT: u32 = 0x0CF5;

functions! {
    /// The core of EGL, from libEGL.
    #[expect(non_snake_case, reason = "C symbol names match EGL headers")]
    EglFunctions {
        fn eglGetProcAddress(name: *const c_char) -> *mut c_void;
        fn eglGetError() -> i32;
        fn eglQueryString(display: Display, name: i32) -> *const c_char;
        fn eglInitialize(display: Display, major: *mut i32, minor: *mut i32) -> u32;
        fn eglBindAPI(api: u32) -> u32;
        fn eglCreateContext(display: Display, config: *mut c_void, share: Context, attributes: *const i32) -> Context;
        fn eglDestroyContext(display: Display, context: Context) -> u32;
        fn eglMakeCurrent(display: Display, draw: *mut c_void, read: *mut c_void, context: Context) -> u32;
        fn eglGetCurrentContext() -> Context;
    }
}

functions! {
    /// EGL's extensions, from `eglGetProcAddress`.
    #[expect(non_snake_case, reason = "C symbol names match EGL headers")]
    EglExtensions {
        fn eglGetPlatformDisplayEXT(platform: u32, native: *mut c_void, attributes: *const i32) -> Display;
        fn eglCreateImageKHR(display: Display, context: Context, target: u32, buffer: *mut c_void, attributes: *const i32) -> Image;
        fn eglDestroyImageKHR(display: Display, image: Image) -> u32;
    }
}

functions! {
    /// Listing the dma-buf formats and modifiers EGL imports.
    #[expect(non_snake_case, reason = "C symbol names match EGL headers")]
    EglDmabufQueries {
        fn eglQueryDmaBufFormatsEXT(display: Display, max: i32, formats: *mut i32, count: *mut i32) -> u32;
        fn eglQueryDmaBufModifiersEXT(
            display: Display,
            format: i32,
            max: i32,
            modifiers: *mut u64,
            external_only: *mut u32,
            count: *mut i32,
        ) -> u32;
    }
}

functions! {
    /// Which DRM device an EGL display is on.
    #[expect(non_snake_case, reason = "C symbol names match EGL headers")]
    EglDeviceQueries {
        fn eglQueryDisplayAttribEXT(display: Display, attribute: i32, value: *mut isize) -> u32;
        fn eglQueryDeviceStringEXT(device: *mut c_void, name: i32) -> *const c_char;
    }
}

functions! {
    /// Native sync fences exported from an EGL display (`EGL_ANDROID_native_fence_sync`).
    #[expect(non_snake_case, reason = "C symbol names match EGL headers")]
    EglNativeFenceFunctions {
        fn eglCreateSyncKHR(display: Display, kind: u32, attributes: *const i32) -> Sync;
        fn eglDestroySyncKHR(display: Display, sync: Sync) -> u32;
        fn eglDupNativeFenceFDANDROID(display: Display, sync: Sync) -> i32;
    }
}

functions! {
    /// GLES 2.0, from libGLESv2.
    #[expect(non_snake_case, reason = "C symbol names match GLES headers")]
    GlFunctions {
        fn glGetError() -> u32;
        fn glGetString(name: u32) -> *const u8;
        fn glViewport(x: i32, y: i32, width: i32, height: i32);
        fn glScissor(x: i32, y: i32, width: i32, height: i32);
        fn glEnable(capability: u32);
        fn glDisable(capability: u32);
        fn glBlendFunc(source: u32, destination: u32);
        fn glClearColor(red: f32, green: f32, blue: f32, alpha: f32);
        fn glClear(mask: u32);
        fn glPixelStorei(name: u32, value: i32);
        fn glGenTextures(count: i32, textures: *mut u32);
        fn glDeleteTextures(count: i32, textures: *const u32);
        fn glBindTexture(target: u32, texture: u32);
        fn glActiveTexture(unit: u32);
        fn glTexParameteri(target: u32, name: u32, value: i32);
        fn glTexImage2D(
            target: u32,
            level: i32,
            internal: i32,
            width: i32,
            height: i32,
            border: i32,
            format: u32,
            kind: u32,
            pixels: *const c_void,
        );
        fn glTexSubImage2D(
            target: u32,
            level: i32,
            x: i32,
            y: i32,
            width: i32,
            height: i32,
            format: u32,
            kind: u32,
            pixels: *const c_void,
        );
        fn glGenFramebuffers(count: i32, framebuffers: *mut u32);
        fn glDeleteFramebuffers(count: i32, framebuffers: *const u32);
        fn glBindFramebuffer(target: u32, framebuffer: u32);
        fn glFramebufferTexture2D(target: u32, attachment: u32, texture_target: u32, texture: u32, level: i32);
        fn glFramebufferRenderbuffer(target: u32, attachment: u32, renderbuffer_target: u32, renderbuffer: u32);
        fn glCheckFramebufferStatus(target: u32) -> u32;
        fn glGenRenderbuffers(count: i32, renderbuffers: *mut u32);
        fn glDeleteRenderbuffers(count: i32, renderbuffers: *const u32);
        fn glBindRenderbuffer(target: u32, renderbuffer: u32);
        fn glCreateShader(kind: u32) -> u32;
        fn glShaderSource(shader: u32, count: i32, sources: *const *const c_char, lengths: *const i32);
        fn glCompileShader(shader: u32);
        fn glGetShaderiv(shader: u32, name: u32, value: *mut i32);
        fn glGetShaderInfoLog(shader: u32, max: i32, length: *mut i32, log: *mut c_char);
        fn glDeleteShader(shader: u32);
        fn glCreateProgram() -> u32;
        fn glAttachShader(program: u32, shader: u32);
        fn glBindAttribLocation(program: u32, index: u32, name: *const c_char);
        fn glLinkProgram(program: u32);
        fn glGetProgramiv(program: u32, name: u32, value: *mut i32);
        fn glGetProgramInfoLog(program: u32, max: i32, length: *mut i32, log: *mut c_char);
        fn glDeleteProgram(program: u32);
        fn glUseProgram(program: u32);
        fn glGetUniformLocation(program: u32, name: *const c_char) -> i32;
        fn glUniform1i(location: i32, value: i32);
        fn glUniform1f(location: i32, value: f32);
        fn glUniform2f(location: i32, x: f32, y: f32);
        fn glUniform4f(location: i32, x: f32, y: f32, z: f32, w: f32);
        fn glVertexAttribPointer(index: u32, size: i32, kind: u32, normalized: u8, stride: i32, pointer: *const c_void);
        fn glEnableVertexAttribArray(index: u32);
        fn glDrawArrays(mode: u32, first: i32, count: i32);
        fn glReadPixels(x: i32, y: i32, width: i32, height: i32, format: u32, kind: u32, pixels: *mut c_void);
        fn glFlush();
        fn glFinish();
    }
}

functions! {
    /// Textures and renderbuffers from EGL images.
    #[expect(non_snake_case, reason = "C symbol names match GLES headers")]
    GlImageFunctions {
        fn glEGLImageTargetTexture2DOES(target: u32, image: Image);
        fn glEGLImageTargetRenderbufferStorageOES(target: u32, image: Image);
    }
}

pub(super) struct Libraries {
    pub(super) egl: EglFunctions,
    pub(super) gl: GlFunctions,
}

pub(super) fn libraries() -> Option<&'static Libraries> {
    static LIBRARIES: OnceLock<Option<Libraries>> = OnceLock::new();
    LIBRARIES
        .get_or_init(|| {
            let egl = Library::open(&[c"libEGL.so.1", c"libEGL.so"])?;
            let gles = Library::open(&[c"libGLESv2.so.2", c"libGLESv2.so"])?;
            const {
                assert!(!std::mem::needs_drop::<Library>());
            };
            Some(Libraries {
                egl: EglFunctions::load(|name| egl.symbol(name)).ok()?,
                gl: GlFunctions::load(|name| gles.symbol(name)).ok()?,
            })
        })
        .as_ref()
}
