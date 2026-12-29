// SPDX-License-Identifier: MIT

use crate::{Error, State};
use rustix::fs::{AtFlags, FileType, Mode, OFlags, openat, statat};
use rustix::io::Errno;
use std::fs::{File, Metadata};
use std::io::Read;
use std::os::{fd::AsRawFd, unix::fs::MetadataExt};
use std::path::{Path, PathBuf};

const FILE: &str = "auth.json";
const MAX_BYTES: usize = 16 * 1024 * 1024;

pub(super) struct Store(File);

pub(super) fn private(file: &File, mode: u32) -> Result<Metadata, Error> {
    let meta = file.metadata().map_err(|_| Error::Storage)?;
    if meta.uid() != rustix::process::geteuid().as_raw() || meta.mode() & 0o7777 != mode {
        return Err(Error::Storage);
    }
    Ok(meta)
}

impl Store {
    pub(super) fn open(directory: &Path) -> Result<(Self, Option<State>), Error> {
        let relative = directory.strip_prefix("/").map_err(|_| Error::Storage)?;
        crowbar_fs::refuse_symlink_ancestors(directory).map_err(|_| Error::Storage)?;
        crowbar_fs::ensure_dir(directory, 0o700).map_err(|_| Error::Storage)?;
        let folder = crowbar_fs::open_dir_beneath_nofollow(Path::new("/"), relative).map_err(|_| Error::Storage)?;
        private(&folder, 0o700)?;
        folder.try_lock().map_err(|_| Error::Storage)?;
        let store = Self(folder);
        let state = store.load()?;
        Ok((store, state))
    }

    fn load(&self) -> Result<Option<State>, Error> {
        match statat(&self.0, FILE, AtFlags::SYMLINK_NOFOLLOW) {
            Err(Errno::NOENT) => return Ok(None),
            Ok(stat) if FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile => {}
            _ => return Err(Error::Storage),
        }
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let file = File::from(openat(&self.0, FILE, flags, Mode::empty()).map_err(|_| Error::Storage)?);
        let meta = private(&file, 0o600)?;
        if !meta.is_file() || meta.nlink() != 1 || meta.len() > MAX_BYTES as u64 {
            return Err(Error::Storage);
        }
        let mut data = Vec::new();
        file.take(MAX_BYTES as u64 + 1)
            .read_to_end(&mut data)
            .map_err(|_| Error::Storage)?;
        if data.len() > MAX_BYTES {
            return Err(Error::Storage);
        }
        serde_json::from_slice(&data).map(Some).map_err(|_| Error::Storage)
    }

    /// The folder opened again, without a share in this store's lock.
    pub(super) fn folder(&self) -> std::io::Result<File> {
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
        Ok(openat(&self.0, ".", flags, Mode::empty())?.into())
    }

    pub(super) fn save(&self, state: &State) -> Result<(), Error> {
        private(&self.0, 0o700)?;
        let data = serde_json::to_vec(state).map_err(|_| Error::Storage)?;
        if data.len() > MAX_BYTES {
            return Err(Error::Storage);
        }
        let directory = PathBuf::from(format!("/proc/self/fd/{}", self.0.as_raw_fd()));
        crowbar_fs::write_private_atomic(&directory.join(FILE), &data).map_err(|_| Error::Storage)
    }
}

#[cfg(test)]
mod tests;
