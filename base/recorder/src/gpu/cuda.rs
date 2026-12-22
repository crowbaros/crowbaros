// SPDX-License-Identifier: MIT
//! The part of CUDA that takes a frame from GL's textures to memory NVENC
//! reads.

use super::{
    dl::{Library, functions},
    egl::{self, GL_TEXTURE_2D, Texture},
    error::Error,
};
use std::{
    ffi::{CStr, c_char, c_int, c_uint, c_void},
    ptr::{null, null_mut},
    rc::Rc,
    sync::OnceLock,
};

const NO_DEVICE: c_int = 100;
const INVALID_GRAPHICS_CONTEXT: c_int = 219;
const OPERATING_SYSTEM: c_int = 304;
const UNKNOWN: c_int = 999;
/// A GPU that failed or left: `DEVICE_UNAVAILABLE`, `ECC_UNCORRECTABLE`,
/// `HARDWARE_STACK_ERROR` and `LAUNCH_FAILED`.
const LOST: [c_int; 4] = [46, 214, 714, 719];

/// Wait for the GPU asleep.
const SCHEDULE_BLOCKING: c_uint = 4;
const REGISTER_READ_ONLY: c_uint = 1;
const EVERY_DEVICE: c_uint = 1;
const MEMORY_DEVICE: c_uint = 2;
const MEMORY_ARRAY: c_uint = 3;

/// `CUDA_MEMCPY2D`.
#[repr(C)]
pub(super) struct Copy2D {
    source_x: usize,
    source_y: usize,
    source_kind: c_uint,
    source_host: *const c_void,
    source_device: u64,
    source_array: *mut c_void,
    source_pitch: usize,
    destination_x: usize,
    destination_y: usize,
    destination_kind: c_uint,
    destination_host: *mut c_void,
    destination_device: u64,
    destination_array: *mut c_void,
    destination_pitch: usize,
    width: usize,
    height: usize,
}

const _: () = assert!(size_of::<Copy2D>() == 128);

functions! {
    Functions {
        initialize = c"cuInit" (c_uint) -> c_int;
        error_name = c"cuGetErrorName" (c_int, *mut *const c_char) -> c_int;
        gl_devices = c"cuGLGetDevices_v2" (*mut c_uint, *mut c_int, c_uint, c_uint) -> c_int;
        create_context = c"cuCtxCreate_v2" (*mut *mut c_void, c_uint, c_int) -> c_int;
        destroy_context = c"cuCtxDestroy_v2" (*mut c_void) -> c_int;
        push_context = c"cuCtxPushCurrent_v2" (*mut c_void) -> c_int;
        pop_context = c"cuCtxPopCurrent_v2" (*mut *mut c_void) -> c_int;
        create_stream = c"cuStreamCreate" (*mut *mut c_void, c_uint) -> c_int;
        destroy_stream = c"cuStreamDestroy_v2" (*mut c_void) -> c_int;
        allocate = c"cuMemAllocPitch_v2" (*mut u64, *mut usize, usize, usize, c_uint) -> c_int;
        free = c"cuMemFree_v2" (u64) -> c_int;
        copy = c"cuMemcpy2DAsync_v2" (*const Copy2D, *mut c_void) -> c_int;
        register = c"cuGraphicsGLRegisterImage" (*mut *mut c_void, u32, u32, c_uint) -> c_int;
        unregister = c"cuGraphicsUnregisterResource" (*mut c_void) -> c_int;
        map = c"cuGraphicsMapResources" (c_uint, *mut *mut c_void, *mut c_void) -> c_int;
        unmap = c"cuGraphicsUnmapResources" (c_uint, *mut *mut c_void, *mut c_void) -> c_int;
        array = c"cuGraphicsSubResourceGetMappedArray" (*mut *mut c_void, *mut c_void, c_uint, c_uint) -> c_int;
    }
}

fn functions() -> Result<&'static Functions, Error> {
    static FUNCTIONS: OnceLock<Result<Functions, Error>> = OnceLock::new();
    FUNCTIONS
        .get_or_init(|| {
            let library = Library::open(&["libcuda.so.1", "libcuda.so"])?;
            Functions::load(|name| library.symbol(name))
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// A context on the GPU that GL draws with, and one stream of work on it.
pub(super) struct Cuda {
    functions: &'static Functions,
    context: *mut c_void,
    stream: *mut c_void,
}

impl Cuda {
    /// A context on the GPU of `gl`, which is NVIDIA's.
    pub(super) fn on(gl: &egl::Context) -> Result<Rc<Self>, Error> {
        let functions = functions()?;
        gl.enter()?;
        // SAFETY: the one flag there is is zero.
        match unsafe { (functions.initialize)(0) } {
            0 => {}
            NO_DEVICE => return Err(Error::NoEncoder),
            code => return Err(failure(functions, "cuInit", code)),
        }
        let (mut count, mut device) = (0, 0);
        // SAFETY: the GL context is current, and there is room for the one
        // device asked for.
        let code = unsafe { (functions.gl_devices)(&raw mut count, &raw mut device, 1, EVERY_DEVICE) };
        match code {
            0 if count > 0 => {}
            0 | NO_DEVICE | INVALID_GRAPHICS_CONTEXT | OPERATING_SYSTEM | UNKNOWN => return Err(Error::NoEncoder),
            code => return Err(failure(functions, "cuGLGetDevices", code)),
        }
        let mut context = null_mut();
        // SAFETY: the device came from CUDA and the out-pointer is live. The
        // new context is current until it is popped below.
        let code = unsafe { (functions.create_context)(&raw mut context, SCHEDULE_BLOCKING, device) };
        if code != 0 {
            return Err(failure(functions, "cuCtxCreate", code));
        }
        let mut made = Self {
            functions,
            context,
            stream: null_mut(),
        };
        // SAFETY: the new context is current and the out-pointer is live.
        let code = unsafe { (functions.create_stream)(&raw mut made.stream, 0) };
        // SAFETY: as above.
        unsafe { (functions.pop_context)(&raw mut context) };
        made.checked("cuStreamCreate", code)?;
        Ok(Rc::new(made))
    }

    pub(super) fn context(&self) -> *mut c_void {
        self.context
    }

    /// Where the stream's handle is kept, which is how NVENC takes it.
    pub(super) fn stream_place(&self) -> *mut c_void {
        (&raw const self.stream).cast_mut().cast()
    }

    /// Runs `work` with the context current on this thread.
    fn with<T>(&self, work: impl FnOnce(&Functions) -> Result<T, Error>) -> Result<T, Error> {
        // SAFETY: the context is live.
        let code = unsafe { (self.functions.push_context)(self.context) };
        self.checked("cuCtxPushCurrent", code)?;
        let result = work(self.functions);
        let mut popped = null_mut();
        // SAFETY: the context pushed above is on top, since `work` leaves the
        // stack as it finds it.
        unsafe { (self.functions.pop_context)(&raw mut popped) };
        result
    }

    fn checked(&self, call: &str, code: c_int) -> Result<(), Error> {
        if code == 0 {
            Ok(())
        } else {
            Err(failure(self.functions, call, code))
        }
    }
}

fn failure(functions: &Functions, call: &str, code: c_int) -> Error {
    if LOST.contains(&code) {
        return Error::DeviceLost;
    }
    let mut name = null();
    // SAFETY: the out-pointer is live, and CUDA gives a string it owns or
    // leaves null for a code it does not know.
    let name = unsafe {
        (functions.error_name)(code, &raw mut name);
        if name.is_null() {
            code.to_string()
        } else {
            CStr::from_ptr(name).to_string_lossy().into_owned()
        }
    };
    Error::failed(call, name)
}

impl Drop for Cuda {
    fn drop(&mut self) {
        let _ = self.with(|functions| {
            if !self.stream.is_null() {
                // SAFETY: the context is current, and the stream is its own.
                unsafe { (functions.destroy_stream)(self.stream) };
            }
            Ok(())
        });
        // SAFETY: everything made in the context held this and is gone.
        unsafe { (self.functions.destroy_context)(self.context) };
    }
}

/// A frame of NV12 in the GPU's memory: the luma rows, then the chroma.
pub(super) struct Frame {
    cuda: Rc<Cuda>,
    pub(super) pointer: u64,
    pub(super) pitch: usize,
    width: usize,
    height: usize,
}

fn length(number: u32) -> Result<usize, Error> {
    usize::try_from(number).map_err(|error| Error::failed("a frame", error))
}

impl Frame {
    pub(super) fn new(cuda: &Rc<Cuda>, width: u32, height: u32) -> Result<Self, Error> {
        let (width, height) = (length(width)?, length(height)?);
        let (mut pointer, mut pitch) = (0, 0);
        cuda.with(|functions| {
            // SAFETY: the context is current and the out-pointers are live.
            let code = unsafe { (functions.allocate)(&raw mut pointer, &raw mut pitch, width, height / 2 * 3, 16) };
            cuda.checked("cuMemAllocPitch", code)
        })?;
        Ok(Self {
            cuda: cuda.clone(),
            pointer,
            pitch,
            width,
            height,
        })
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        let _ = self.cuda.with(|functions| {
            // SAFETY: the context is current, and the memory is this frame's.
            // CUDA frees it once the work that uses it is done.
            unsafe { (functions.free)(self.pointer) };
            Ok(())
        });
    }
}

/// The luma and chroma textures of a frame, registered with CUDA.
pub(super) struct Planes {
    cuda: Rc<Cuda>,
    gl: Rc<egl::Context>,
    resources: Vec<*mut c_void>,
}

impl Planes {
    pub(super) fn new(cuda: &Rc<Cuda>, gl: &Rc<egl::Context>, luma: &Texture, chroma: &Texture) -> Result<Self, Error> {
        gl.enter()?;
        let mut planes = Self {
            cuda: cuda.clone(),
            gl: gl.clone(),
            resources: Vec::with_capacity(2),
        };
        for plane in [luma, chroma] {
            let mut resource = null_mut();
            cuda.with(|functions| {
                // SAFETY: both contexts are current, the texture is live and
                // the out-pointer is.
                let code = unsafe {
                    (functions.register)(&raw mut resource, plane.texture, GL_TEXTURE_2D, REGISTER_READ_ONLY)
                };
                cuda.checked("cuGraphicsGLRegisterImage", code)
            })?;
            planes.resources.push(resource);
        }
        Ok(planes)
    }

    /// Copies what GL has drawn into `frame`. This only queues the copy, and
    /// what reads the frame on the same stream reads it after.
    pub(super) fn copy_to(&mut self, frame: &Frame) -> Result<(), Error> {
        self.gl.enter()?;
        let cuda = self.cuda.clone();
        let count = c_uint::try_from(self.resources.len()).map_err(|error| Error::failed("CUDA", error))?;
        cuda.with(|functions| {
            // SAFETY: both contexts are current and the resources are
            // registered. Mapping makes the stream wait for GL's drawing.
            let code = unsafe { (functions.map)(count, self.resources.as_mut_ptr(), cuda.stream) };
            cuda.checked("cuGraphicsMapResources", code)?;
            let copied = self.copy_mapped(functions, frame);
            // SAFETY: as above, and the resources are mapped.
            let code = unsafe { (functions.unmap)(count, self.resources.as_mut_ptr(), cuda.stream) };
            copied?;
            cuda.checked("cuGraphicsUnmapResources", code)
        })
    }

    fn copy_mapped(&self, functions: &Functions, frame: &Frame) -> Result<(), Error> {
        let rows = [(0, frame.height), (frame.height, frame.height / 2)];
        for (&resource, (first, height)) in self.resources.iter().zip(rows) {
            let mut array = null_mut();
            // SAFETY: the resource is a mapped texture with one image.
            let code = unsafe { (functions.array)(&raw mut array, resource, 0, 0) };
            self.cuda.checked("cuGraphicsSubResourceGetMappedArray", code)?;
            let copy = Copy2D {
                source_x: 0,
                source_y: 0,
                source_kind: MEMORY_ARRAY,
                source_host: null(),
                source_device: 0,
                source_array: array,
                source_pitch: 0,
                destination_x: 0,
                destination_y: first,
                destination_kind: MEMORY_DEVICE,
                destination_host: null_mut(),
                destination_device: frame.pointer,
                destination_array: null_mut(),
                destination_pitch: frame.pitch,
                width: frame.width,
                height,
            };
            // SAFETY: a row of either plane is `width` bytes. The array has
            // `height` of them, and the frame has room for both planes.
            let code = unsafe { (functions.copy)(&raw const copy, self.cuda.stream) };
            self.cuda.checked("cuMemcpy2DAsync", code)?;
        }
        Ok(())
    }
}

impl Drop for Planes {
    fn drop(&mut self) {
        if self.gl.enter().is_err() {
            return;
        }
        let _ = self.cuda.with(|functions| {
            for &resource in &self.resources {
                // SAFETY: both contexts are current, and the resource is
                // registered and not mapped.
                unsafe { (functions.unregister)(resource) };
            }
            Ok(())
        });
    }
}
