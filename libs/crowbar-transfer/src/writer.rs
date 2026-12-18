// SPDX-License-Identifier: MIT

use crowbar_protocol::transfer::MAX_PATH;
use rustix::fs::{AtFlags, FileType, Mode, OFlags, RenameFlags, mkdirat, openat, renameat_with, statat, unlinkat};
use rustix::io::Errno;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

#[derive(Debug)]
pub enum WriterError {
    InvalidPath,
    LengthMismatch,
    ChecksumMismatch,
    Io(io::Error),
}

impl std::fmt::Display for WriterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidPath => f.write_str("Invalid transfer path."),
            Self::LengthMismatch => f.write_str("The transfer did not match its declared length."),
            Self::ChecksumMismatch => f.write_str("The transfer did not match its SHA-256 checksum."),
            Self::Io(error) => write!(f, "Could not save the transfer: {error}"),
        }
    }
}

impl std::error::Error for WriterError {}

impl From<io::Error> for WriterError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

pub fn sanitize_relative_path(path: &Path) -> Result<PathBuf, WriterError> {
    let name = path.to_str().ok_or(WriterError::InvalidPath)?;
    if name.len() > MAX_PATH
        || name.contains('\\')
        || name.chars().any(char::is_control)
        || name.split('/').any(|part| {
            matches!(part, "" | "." | "..")
                || part.len() > 255
                || (part.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
                    && part.as_bytes().get(1) == Some(&b':'))
        })
    {
        return Err(WriterError::InvalidPath);
    }
    Ok(path.to_owned())
}

fn directories(mut dir: File, relative: &Path) -> io::Result<File> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    for part in relative.components() {
        let Component::Normal(name) = part else {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "Invalid download folder."));
        };
        let child = match openat(&dir, name, flags, Mode::empty()) {
            Err(Errno::NOENT) => {
                match mkdirat(&dir, name, Mode::RWXU) {
                    Ok(()) | Err(Errno::EXIST) => {}
                    Err(error) => return Err(error.into()),
                }
                openat(&dir, name, flags, Mode::empty())?
            }
            other => other?,
        };
        dir = File::from(child);
    }
    Ok(dir)
}

pub struct SafeWriter {
    destination: PathBuf,
    root: File,
}

impl SafeWriter {
    pub fn new(destination: impl Into<PathBuf>) -> Result<Self, WriterError> {
        let destination = destination.into();
        let relative = destination.strip_prefix("/").map_err(|_| WriterError::InvalidPath)?;
        let root = directories(File::open("/")?, relative)?;
        Ok(Self { destination, root })
    }

    pub fn destination(&self) -> &Path {
        &self.destination
    }

    /// The reader must end at the end of the body. No file is published on short or excess input.
    pub fn write_exact(&self, relative: &Path, input: impl Read, length: u64) -> Result<PathBuf, WriterError> {
        self.write_verified(relative, input, length, None)
    }

    /// Publish only after the body length and optional SHA-256 digest match the offer.
    pub fn write_verified(
        &self,
        relative: &Path,
        input: impl Read,
        length: u64,
        sha256: Option<&str>,
    ) -> Result<PathBuf, WriterError> {
        let relative = sanitize_relative_path(relative)?;
        let parent = relative.parent().ok_or(WriterError::InvalidPath)?;
        let name = relative
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or(WriterError::InvalidPath)?;
        let dir = directories(self.root.try_clone()?, parent)?;
        let mut staged = Staged::create(&dir)?;
        staged.copy(input, length, sha256)?;
        let filename = staged.publish(name)?;
        Ok(self.destination.join(parent).join(filename))
    }
}

struct Staged<'a> {
    dir: &'a File,
    name: String,
    file: File,
}

impl<'a> Staged<'a> {
    fn create(dir: &'a File) -> io::Result<Self> {
        let nonce = getrandom::u64().map_err(|_| io::Error::other("Could not name temporary file."))?;
        let name = format!(".crowbar-{nonce:016x}.partial");
        let fd = openat(
            dir,
            name.as_str(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )?;
        Ok(Self {
            dir,
            name,
            file: File::from(fd),
        })
    }

    fn copy(&mut self, mut input: impl Read, mut left: u64, checksum: Option<&str>) -> Result<(), WriterError> {
        let mut digest = checksum.map(|_| Sha256::new());
        let mut buffer = [0_u8; 64 * 1024];
        loop {
            let read = match input.read(&mut buffer) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => result?,
            };
            if read == 0 {
                break;
            }
            left = left.checked_sub(read as u64).ok_or(WriterError::LengthMismatch)?;
            self.file.write_all(&buffer[..read])?;
            if let Some(digest) = &mut digest {
                digest.update(&buffer[..read]);
            }
        }
        if left != 0 {
            return Err(WriterError::LengthMismatch);
        }
        if let (Some(digest), Some(expected)) = (digest, checksum)
            && !expected.eq_ignore_ascii_case(&format!("{:x}", digest.finalize()))
        {
            return Err(WriterError::ChecksumMismatch);
        }
        self.file.sync_all()?;
        Ok(())
    }

    fn publish(mut self, name: &str) -> Result<String, WriterError> {
        let original = Path::new(name);
        let stem = original
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or(WriterError::InvalidPath)?;
        let extension = &name[stem.len()..];
        let mut candidate = name.to_owned();
        for index in 2..=u32::MAX {
            match renameat_with(
                self.dir,
                self.name.as_str(),
                self.dir,
                candidate.as_str(),
                RenameFlags::NOREPLACE,
            ) {
                Ok(()) => {
                    self.name.clear();
                    let _ = self.dir.sync_all();
                    return Ok(candidate);
                }
                Err(Errno::EXIST) => {
                    if statat(self.dir, candidate.as_str(), AtFlags::SYMLINK_NOFOLLOW)
                        .is_ok_and(|s| FileType::from_raw_mode(s.st_mode) == FileType::Symlink)
                    {
                        return Err(WriterError::InvalidPath);
                    }
                    let suffix = format!(" ({index})");
                    let (base, tail) = if suffix.len() + extension.len() >= 255 {
                        (name, "")
                    } else {
                        (stem, extension)
                    };
                    let limit = 255 - suffix.len() - tail.len();
                    let end = base.floor_char_boundary(limit.min(base.len()));
                    candidate = format!("{}{suffix}{tail}", &base[..end]);
                }
                Err(error) => return Err(io::Error::from(error).into()),
            }
        }
        Err(WriterError::Io(io::ErrorKind::AlreadyExists.into()))
    }
}

impl Drop for Staged<'_> {
    fn drop(&mut self) {
        if !self.name.is_empty() {
            let _ = unlinkat(self.dir, self.name.as_str(), AtFlags::empty());
        }
    }
}

#[cfg(test)]
mod tests;
