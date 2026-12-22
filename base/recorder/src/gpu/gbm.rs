// SPDX-License-Identifier: MIT
//! GBM: buffers in the GPU's memory that another program can draw into.

use super::{
    dl::{Library, functions},
    error::Error,
    formats::UNSPECIFIED,
};
use crate::picture::Size;
use std::{
    ffi::{c_int, c_uint, c_void},
    fs::File,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    ptr::NonNull,
    rc::Rc,
    sync::OnceLock,
};

functions! {
    Functions {
        create_device = c"gbm_create_device" (c_int) -> *mut c_void;
        destroy_device = c"gbm_device_destroy" (*mut c_void);
        create = c"gbm_bo_create" (*mut c_void, u32, u32, u32, u32) -> *mut c_void;
        create_with_modifiers = c"gbm_bo_create_with_modifiers2"
            (*mut c_void, u32, u32, u32, *const u64, c_uint, u32) -> *mut c_void;
        destroy = c"gbm_bo_destroy" (*mut c_void);
        modifier = c"gbm_bo_get_modifier" (*mut c_void) -> u64;
        plane_count = c"gbm_bo_get_plane_count" (*mut c_void) -> c_int;
        offset = c"gbm_bo_get_offset" (*mut c_void, c_int) -> u32;
        stride = c"gbm_bo_get_stride_for_plane" (*mut c_void, c_int) -> u32;
        descriptor = c"gbm_bo_get_fd_for_plane" (*mut c_void, c_int) -> c_int;
    }
}

const USE_RENDERING: u32 = 1 << 2;

fn functions() -> Result<&'static Functions, Error> {
    static FUNCTIONS: OnceLock<Result<Functions, Error>> = OnceLock::new();
    FUNCTIONS
        .get_or_init(|| {
            let library = Library::open(&["libgbm.so.1", "libgbm.so"])?;
            Functions::load(|name| library.symbol(name))
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// A GBM device on a render node.
pub(super) struct Device {
    raw: NonNull<c_void>,
    functions: &'static Functions,
    _node: File,
}

impl Device {
    pub(super) fn new(node: File) -> Result<Rc<Self>, Error> {
        let functions = functions()?;
        // SAFETY: the descriptor is open, and the device keeps it open.
        let raw = unsafe { (functions.create_device)(node.as_raw_fd()) };
        let raw = NonNull::new(raw).ok_or_else(|| Error::Unsupported("GBM has no driver for it".to_owned()))?;
        Ok(Rc::new(Self {
            raw,
            functions,
            _node: node,
        }))
    }

    /// The device, for EGL's GBM platform.
    pub(super) fn raw(&self) -> *mut c_void {
        self.raw.as_ptr()
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: the device came from `gbm_create_device`, and every buffer
        // and display on it holds a reference to this, so none is left.
        unsafe { (self.functions.destroy_device)(self.raw()) };
    }
}

/// One plane of a dma-buf, with a descriptor of its own.
#[derive(Debug)]
pub(crate) struct Plane {
    pub(crate) descriptor: OwnedFd,
    pub(crate) offset: u32,
    pub(crate) stride: u32,
}

/// A buffer GBM made.
pub(super) struct Memory {
    raw: NonNull<c_void>,
    device: Rc<Device>,
}

impl Memory {
    /// Makes a buffer the GPU can draw into, in the best of `modifiers`.
    pub(super) fn new(
        device: &Rc<Device>,
        Size { width, height }: Size,
        fourcc: u32,
        modifiers: &[u64],
    ) -> Result<Self, Error> {
        let functions = device.functions;
        let raw = if modifiers == [UNSPECIFIED] {
            // SAFETY: the device is live.
            unsafe { (functions.create)(device.raw(), width, height, fourcc, USE_RENDERING) }
        } else {
            let count = c_uint::try_from(modifiers.len()).map_err(|error| Error::failed("GBM", error))?;
            // SAFETY: the device is live, and the pointer and count describe
            // the slice.
            unsafe {
                (functions.create_with_modifiers)(
                    device.raw(),
                    width,
                    height,
                    fourcc,
                    modifiers.as_ptr(),
                    count,
                    USE_RENDERING,
                )
            }
        };
        let raw = NonNull::new(raw)
            .ok_or_else(|| Error::failed("making a buffer in the GPU's memory", std::io::Error::last_os_error()))?;
        Ok(Self {
            raw,
            device: device.clone(),
        })
    }

    pub(super) fn modifier(&self) -> u64 {
        // SAFETY: the buffer is live.
        unsafe { (self.device.functions.modifier)(self.raw.as_ptr()) }
    }

    pub(super) fn planes(&self) -> Result<Vec<Plane>, Error> {
        let raw = self.raw.as_ptr();
        let functions = self.device.functions;
        // SAFETY: the buffer is live.
        let count = unsafe { (functions.plane_count)(raw) };
        (0..count.max(1))
            .map(|plane| {
                // SAFETY: the buffer is live and the plane is one of its own.
                let descriptor = unsafe { (functions.descriptor)(raw, plane) };
                if descriptor < 0 {
                    return Err(Error::failed("exporting a buffer", std::io::Error::last_os_error()));
                }
                // SAFETY: GBM returned a new descriptor, which is ours to
                // close, and the plane is one of the live buffer's.
                unsafe {
                    Ok(Plane {
                        descriptor: OwnedFd::from_raw_fd(descriptor),
                        offset: (functions.offset)(raw, plane),
                        stride: (functions.stride)(raw, plane),
                    })
                }
            })
            .collect()
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        // SAFETY: the buffer came from GBM on a device it keeps alive.
        unsafe { (self.device.functions.destroy)(self.raw.as_ptr()) };
    }
}
