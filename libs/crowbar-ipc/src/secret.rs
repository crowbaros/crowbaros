// SPDX-License-Identifier: MIT
//! A buffer for a secret, such as the person's password, that is zeroed when
//! it is dropped and never moves.
//!
//! A `Vec` or `String` that grows copies its bytes to a larger allocation and
//! frees the old one as it is, so a password typed into one can stay behind in
//! freed memory. A [`Secret`] has the room it will ever have from the start: a
//! push past it is refused rather than reallocated, so its bytes are only ever
//! in one place, and every byte of that place is zeroed when it is dropped.

use std::fmt;
use std::sync::atomic::{Ordering, compiler_fence};

/// Zeroes `bytes` with volatile writes, which the compiler may not leave out
/// even though nothing reads them after.
pub fn wipe(bytes: &mut [u8]) {
    for byte in bytes.iter_mut() {
        // SAFETY: `byte` is a valid, aligned, exclusive reference to a u8.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
    compiler_fence(Ordering::SeqCst);
}

/// Bytes of a secret in one fixed allocation, zeroed on drop.
pub struct Secret {
    buf: Box<[u8]>,
    len: usize,
}

impl Secret {
    /// An empty secret with room for `capacity` bytes and never more.
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            buf: vec![0u8; capacity].into_boxed_slice(),
            len: 0,
        }
    }

    /// A secret of `len` zero bytes, to be filled in place through
    /// [`Secret::as_mut_slice`].
    pub fn zeroed(len: usize) -> Self {
        Self {
            buf: vec![0u8; len].into_boxed_slice(),
            len,
        }
    }

    /// The bytes held.
    pub fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }

    /// The bytes held, to be written in place.
    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        &mut self.buf[..self.len]
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// How many bytes it can ever hold.
    pub fn capacity(&self) -> usize {
        self.buf.len()
    }

    /// Adds one byte, or returns false and adds nothing when it is full.
    pub fn push(&mut self, byte: u8) -> bool {
        if self.len == self.buf.len() {
            return false;
        }
        self.buf[self.len] = byte;
        self.len += 1;
        true
    }

    /// Adds every byte of `bytes`, or returns false and adds none when they
    /// do not fit.
    pub fn extend_from_slice(&mut self, bytes: &[u8]) -> bool {
        let Some(end) = self.len.checked_add(bytes.len()).filter(|end| *end <= self.buf.len()) else {
            return false;
        };
        self.buf[self.len..end].copy_from_slice(bytes);
        self.len = end;
        true
    }

    /// Takes off the last byte, and zeroes where it was.
    pub fn pop(&mut self) {
        if self.len > 0 {
            self.len -= 1;
            wipe(&mut self.buf[self.len..self.len + 1]);
        }
    }

    /// Takes off every byte, and zeroes the whole buffer.
    pub fn clear(&mut self) {
        wipe(&mut self.buf);
        self.len = 0;
    }

    /// The whole buffer, held bytes and room alike, for tests that look for
    /// what was left in it.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn backing_for_tests(&self) -> &[u8] {
        &self.buf
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        self.clear();
    }
}

/// Never shows the bytes.
impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Secret({} bytes)", self.len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_never_grows_past_its_room() {
        let mut secret = Secret::with_capacity(3);
        assert!(secret.extend_from_slice(b"ab"));
        assert!(
            !secret.extend_from_slice(b"cd"),
            "nothing is added when all of it does not fit"
        );
        assert_eq!(secret.as_bytes(), b"ab");
        assert!(secret.push(b'c'));
        assert!(!secret.push(b'd'));
        assert_eq!(secret.as_bytes(), b"abc");
        assert_eq!(secret.capacity(), 3);
    }

    #[test]
    fn a_byte_taken_off_and_a_cleared_secret_leave_nothing_behind() {
        let mut secret = Secret::with_capacity(8);
        assert!(secret.extend_from_slice(b"pw"));
        secret.pop();
        assert_eq!(secret.as_bytes(), b"p");
        assert_eq!(secret.backing_for_tests(), &[b'p', 0, 0, 0, 0, 0, 0, 0]);
        assert!(secret.extend_from_slice(b"assword"));
        secret.clear();
        assert!(secret.is_empty());
        assert!(secret.backing_for_tests().iter().all(|b| *b == 0));
    }

    #[test]
    fn a_secret_says_how_long_it_is_and_never_what_it_holds() {
        let mut secret = Secret::with_capacity(16);
        assert!(secret.extend_from_slice(b"test-only-pw"));
        let shown = format!("{secret:?}");
        assert_eq!(shown, "Secret(12 bytes)");
    }
}
