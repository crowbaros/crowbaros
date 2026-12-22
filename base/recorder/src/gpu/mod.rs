// SPDX-License-Identifier: MIT
//! Buffers in a GPU's memory for Fulcrum to draw a recording into, and the
//! two ways a picture in one becomes video.
//!
//! [`Gpu`] opens a render node and makes [`Buffer`]s from the formats Fulcrum
//! offers. [`NvidiaEncoder`] turns their pictures into H.264 without a copy
//! through the CPU. [`PictureReader`] turns them into NV12 in memory for a
//! program that encodes. Both scale a picture into a frame of one size and
//! are used the same way: `draw` takes a new picture, `wear` the camera's
//! bubble over it, and `tick` gives the bytes of one frame and repeats the last
//! picture when there is no new one.
//!
//! Fulcrum sends `ready` once a picture is complete, so a buffer is drawn from
//! with no wait. `draw` returns a [`Reading`], and the buffer goes back to
//! Fulcrum once that is done.
//!
//! Every library is loaded when it is first used. One that is absent is an
//! [`Error`], as is a GPU or driver that cannot do the work. Everything here
//! belongs to the thread that opened the GPU.
#![expect(
    unsafe_code,
    reason = "GBM, EGL, GLES, CUDA and NVENC are C libraries loaded at run time"
)]

mod convert;
mod cuda;
mod device;
mod dl;
mod egl;
mod error;
mod formats;
mod gbm;
mod nvenc;
mod nvidia;
mod overlay;
mod readback;
#[cfg(test)]
pub(crate) mod tests;

pub(crate) use convert::Reading;
pub(crate) use device::{Buffer, Gpu, Plane};
#[cfg(any(test, feature = "test-support"))]
pub(crate) use egl::Part;
pub(crate) use error::Error;
pub(crate) use formats::Format;
pub(crate) use nvidia::NvidiaEncoder;
pub(crate) use readback::PictureReader;
