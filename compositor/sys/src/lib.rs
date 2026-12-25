//! Fulcrum's bindings to the kernel and to the C libraries it links.
//!
//! This is the only Fulcrum crate with `unsafe` code. Each binding here wraps
//! the unsafe part behind a safe interface, and says in a `SAFETY` comment why
//! the wrapper holds.

#![expect(
    unsafe_code,
    reason = "this crate holds Fulcrum's bindings to the kernel and to the C libraries it links, each behind a safe interface"
)]

mod dl;
pub mod dmabuf;
pub mod drm;
pub mod gbm;
pub mod gles;
pub mod libinput;
pub mod secret;
pub mod shm;
#[cfg(any(test, feature = "test-support"))]
pub mod skip;
pub mod syncobj;
pub mod xkb;
