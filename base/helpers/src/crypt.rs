//! Password hashing through libcrypt (libxcrypt), as /etc/shadow keeps it.
//!
//! The reentrant calls, `crypt_rn` and `crypt_gensalt_rn`, keep their work in
//! buffers of ours rather than libcrypt's static ones. The password, as
//! libcrypt is given it, and libcrypt's work on it are each in a
//! [`Secret`], zeroed once the hash is made.

use crowbar_ipc::secret::Secret;
use std::ffi::{CStr, CString, c_char, c_int, c_ulong, c_void};

#[link(name = "crypt")]
unsafe extern "C" {
    fn crypt_rn(phrase: *const c_char, setting: *const c_char, data: *mut c_void, size: c_int) -> *mut c_char;
    fn crypt_gensalt_rn(
        prefix: *const c_char,
        count: c_ulong,
        rbytes: *const c_char,
        nrbytes: c_int,
        output: *mut c_char,
        output_size: c_int,
    ) -> *mut c_char;
}

/// Room for libxcrypt's `struct crypt_data`, which is 32 KiB; `crypt_rn`
/// refuses a buffer smaller than it and takes a larger one.
const CRYPT_DATA: usize = 64 << 10;
/// libxcrypt's CRYPT_GENSALT_OUTPUT_SIZE.
const GENSALT_OUTPUT: usize = 192;

/// The password, ended in NUL as libcrypt takes it, in a [`Secret`]. None
/// when it holds a NUL.
fn phrase(password: &[u8]) -> Option<Secret> {
    if password.contains(&0) {
        return None;
    }
    let mut phrase = Secret::with_capacity(password.len() + 1);
    phrase.extend_from_slice(password);
    phrase.push(0);
    Some(phrase)
}

/// The password hashed with `setting`, which is a salt or a whole stored
/// hash. None when libcrypt fails, or the password or setting holds a NUL.
pub fn crypt(password: &[u8], setting: &[u8]) -> Option<Vec<u8>> {
    let phrase = phrase(password)?;
    let setting = CString::new(setting).ok()?;
    let mut data = Secret::zeroed(CRYPT_DATA);
    // SAFETY: both strings end in NUL, and `data` is as large as we say.
    let out = unsafe {
        crypt_rn(
            phrase.as_bytes().as_ptr().cast(),
            setting.as_ptr(),
            data.as_mut_slice().as_mut_ptr().cast(),
            CRYPT_DATA as c_int,
        )
    };
    if out.is_null() {
        return None;
    }
    // SAFETY: on success `out` is a NUL-ended string inside `data`.
    let hashed = unsafe { CStr::from_ptr(out) }.to_bytes().to_vec();
    // `phrase` and `data` are zeroed as they drop here.
    // libcrypt's failure token starts with `*`; no hash does.
    (!hashed.starts_with(b"*")).then_some(hashed)
}

/// A new SHA-512 hash of the password, with a fresh salt, as /etc/shadow
/// takes it.
pub fn hash(password: &[u8]) -> Option<Vec<u8>> {
    let mut salt = [0u8; GENSALT_OUTPUT];
    // SAFETY: the prefix ends in NUL; with no random bytes given, libcrypt
    // draws its own; `salt` is as large as we say.
    let out = unsafe {
        crypt_gensalt_rn(
            c"$6$".as_ptr(),
            0,
            std::ptr::null(),
            0,
            salt.as_mut_ptr().cast(),
            GENSALT_OUTPUT as c_int,
        )
    };
    if out.is_null() {
        return None;
    }
    let salt = CStr::from_bytes_until_nul(&salt).ok()?.to_bytes();
    crypt(password, salt)
}

/// Whether the password hashes to `stored`, compared in constant time.
pub fn matches(password: &[u8], stored: &[u8]) -> bool {
    crypt(password, stored).is_some_and(|computed| same(&computed, stored))
}

/// Byte strings compared without stopping at the first difference.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hash_matches_its_password_and_no_other() {
        let stored = hash(b"crowbar").unwrap();
        assert!(stored.starts_with(b"$6$"));
        assert!(matches(b"crowbar", &stored));
        assert!(!matches(b"wrong", &stored));
        assert!(!matches(b"", &stored));
        assert!(!matches(b"crow\0bar", &stored));
    }

    #[test]
    fn the_password_libcrypt_is_given_is_held_in_a_secret_that_ends_in_nul() {
        let phrase = phrase(b"test-only-pw").unwrap();
        assert_eq!(phrase.as_bytes(), b"test-only-pw\0");
        assert_eq!(phrase.capacity(), phrase.len(), "it never grows, so it is never copied");
        assert!(super::phrase(b"a\0b").is_none());
    }
}
