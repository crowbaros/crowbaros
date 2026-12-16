// SPDX-License-Identifier: MIT

use crowbar_fs::{ReadError, WriteOptions};
use rustix::fs::OFlags;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    time::{Duration, Instant},
};

pub(super) fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

pub(super) fn lock(path: &Path) -> io::Result<File> {
    crowbar_fs::refuse_symlink_ancestors(path)?;
    let dir = path.parent().ok_or_else(|| invalid("Missing settings directory."))?;
    crowbar_fs::ensure_dir(dir, 0o700)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || !owned(&meta) || meta.nlink() != 1 {
        return Err(invalid("Invalid appearance lock."));
    }
    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(fs::TryLockError::WouldBlock) => {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "Another settings save is in progress. Try again.",
                ));
            }
            Err(fs::TryLockError::Error(error)) => return Err(error),
        }
    }
}

fn owned(meta: &fs::Metadata) -> bool {
    meta.uid() == rustix::process::geteuid().as_raw()
}

pub(super) fn open(path: &Path, limit: u64) -> io::Result<Option<(File, fs::Metadata)>> {
    open_owned(path, |root, relative| {
        crowbar_fs::open_regular_beneath_nofollow(root, relative, Some(limit))
    })
}

fn open_owned(
    path: &Path,
    mut open_regular: impl FnMut(&Path, &Path) -> Result<(File, fs::Metadata), ReadError>,
) -> io::Result<Option<(File, fs::Metadata)>> {
    let (root, relative) = match path.strip_prefix("/") {
        Ok(relative) => (Path::new("/"), relative),
        Err(_) => (Path::new("."), path),
    };
    let active = path.ends_with(super::ACTIVE_FILE_NAME);
    for _ in 0..8 {
        match open_regular(root, relative) {
            Ok((_, meta)) if meta.nlink() == 0 && !active => continue,
            Ok((file, meta)) if owned(&meta) && meta.nlink() <= 1 => return Ok(Some((file, meta))),
            Ok(_) => {
                return Err(invalid(
                    "The saved file must belong to the person and have a single link.",
                ));
            }
            Err(ReadError::NotFound(_)) => return Ok(None),
            Err(ReadError::TooLarge { .. }) => {
                return Err(io::Error::new(
                    io::ErrorKind::FileTooLarge,
                    "The saved file exceeds its size limit.",
                ));
            }
            Err(ReadError::Io(error) | ReadError::PermissionDenied(error)) => return Err(error),
            Err(error) => return Err(invalid(error.to_string())),
        }
    }
    Err(io::Error::other("Appearance changed while being read."))
}

pub(in crate::store) fn read(path: &Path, limit: u64) -> io::Result<Option<Vec<u8>>> {
    let Some((file, meta)) = open(path, limit)? else {
        return Ok(None);
    };
    contents(file, &meta).map(Some)
}

fn contents(file: File, meta: &fs::Metadata) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(meta.len() + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != meta.len() {
        return Err(invalid("Appearance file changed size while being read."));
    }
    Ok(bytes)
}

pub(in crate::store) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(super) fn checked(path: &Path, id: &str, limit: u64) -> io::Result<Vec<u8>> {
    let data = read(path, limit)?.ok_or_else(|| invalid("A saved appearance file is missing."))?;
    if digest(&data) != id {
        return Err(invalid("A saved appearance file is damaged."));
    }
    Ok(data)
}

pub(super) fn immutable(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path.parent().ok_or_else(|| invalid("Missing appearance directory."))?;
    crowbar_fs::refuse_symlink_ancestors(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    match temp.persist_noclobber(path) {
        Ok(_) => (),
        Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e.error),
    }
    if read(path, bytes.len() as u64)?.as_deref() != Some(bytes) {
        return Err(invalid("The staged appearance file does not match its contents."));
    }
    crowbar_fs::sync_parent_dir(path)
}

pub(in crate::store) fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    crowbar_fs::write_atomic(path, bytes, WriteOptions::private().with_refuse_symlink_ancestors(true))
}

pub(super) fn json_bytes(value: &impl Serialize) -> io::Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::ACTIVE_FILE_NAME;

    #[test]
    fn a_reader_can_finish_the_active_reference_even_if_every_open_overlaps_publication() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join(ACTIVE_FILE_NAME);
        replace(&path, b"first").unwrap();
        let (file, meta) = open_owned(&path, |dir, name| {
            let (file, _) = crowbar_fs::open_regular_beneath_nofollow(dir, name, Some(32))?;
            replace(&path, b"second").unwrap();
            let meta = file.metadata().unwrap();
            assert_eq!(meta.nlink(), 0);
            Ok((file, meta))
        })
        .unwrap()
        .unwrap();
        assert_eq!(contents(file, &meta).unwrap(), b"first");
        assert_eq!(read(&path, 32).unwrap().unwrap(), b"second");
    }
}
