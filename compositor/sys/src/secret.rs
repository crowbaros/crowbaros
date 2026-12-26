//! Clears a password from memory once it is no longer needed.

use std::sync::atomic::{Ordering, compiler_fence};

/// Zeroes `bytes` with writes the compiler may not leave out, though nothing
/// reads them after.
pub fn wipe(bytes: &mut [u8]) {
    for byte in bytes.iter_mut() {
        // SAFETY: `byte` is a valid, aligned, exclusive reference to a u8.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
    compiler_fence(Ordering::SeqCst);
}
