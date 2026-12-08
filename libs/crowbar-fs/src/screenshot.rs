// SPDX-License-Identifier: MIT
//! Publish a completed screenshot in the person's Pictures directory.
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

pub const MAX_BYTES: u64 = 512 << 20;

/// The folder under the person's home directory that holds their screenshots.
pub fn dir(home: &Path) -> PathBuf {
    home.join("Pictures/Screenshots")
}

fn valid_stamp(stamp: &str) -> bool {
    stamp.len() == 15
        && stamp
            .bytes()
            .enumerate()
            .all(|(i, b)| if i == 8 { b == b'-' } else { b.is_ascii_digit() })
}

pub fn valid_filename(name: &str) -> bool {
    let Some(stem) = name.strip_prefix("screenshot-").and_then(|s| s.strip_suffix(".png")) else {
        return false;
    };
    if let Some((stamp, suffix)) = stem.rsplit_once('-')
        && valid_stamp(stamp)
    {
        return !suffix.is_empty() && suffix.len() <= 3 && suffix.bytes().all(|b| b.is_ascii_digit());
    }
    valid_stamp(stem)
}

/// The JSON header carries the length. A disconnected writer cannot publish a
/// partial file. A hard link publishes without replacing a same-second capture.
pub fn save(home: &Path, stamp: &str, len: u64, input: &mut impl Read) -> io::Result<String> {
    if !valid_stamp(stamp) || !(8..=MAX_BYTES).contains(&len) {
        return Err(io::Error::other("Invalid screenshot timestamp or length"));
    }
    let mut signature = [0; 8];
    input.read_exact(&mut signature)?;
    if signature != *b"\x89PNG\r\n\x1a\n" {
        return Err(io::Error::other("Expected PNG data"));
    }
    let dir = dir(home);
    crate::ensure_dir(&dir, 0o700)?;
    let (tmp, mut file) = crate::create_private_temp(&dir, "screenshot", 0o600)?;
    let result = (|| {
        file.write_all(&signature)?;
        if io::copy(&mut input.take(len - 8), &mut file)? != len - 8 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "Incomplete screenshot"));
        }
        file.sync_all()?;
        for n in 0..1000 {
            let name = if n == 0 {
                format!("screenshot-{stamp}.png")
            } else {
                format!("screenshot-{stamp}-{n}.png")
            };
            let dest = dir.join(&name);
            match fs::hard_link(&tmp, &dest) {
                Ok(()) => {
                    let _ = crate::sync_parent_dir(&dest);
                    return Ok(name);
                }
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
                Err(err) => return Err(err),
            }
        }
        Err(io::Error::other("Too many screenshots in one second"))
    })();
    fs::remove_file(tmp)?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn truncated_upload_leaves_no_file_and_same_second_captures_survive() {
        let (home, file) = crate::create_private_temp(&std::env::temp_dir(), "capture-test", 0o600).unwrap();
        drop(file);
        fs::remove_file(&home).unwrap();
        fs::create_dir(&home).unwrap();
        let bytes = b"\x89PNG\r\n\x1a\nexample";
        let stamp = "20261204-203040";
        let dir = home.join("Pictures/Screenshots");
        assert!(save(&home, stamp, 99, &mut &bytes[..]).is_err());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        for name in ["screenshot-20261204-203040.png", "screenshot-20261204-203040-1.png"] {
            assert!(valid_filename(name));
            assert_eq!(save(&home, stamp, bytes.len() as u64, &mut &bytes[..]).unwrap(), name);
            assert_eq!(fs::read(dir.join(name)).unwrap(), bytes);
        }
        assert!(!valid_filename("../screenshot-20261204-203040.png"));
        fs::remove_dir_all(home).unwrap();
    }
}
