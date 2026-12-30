use super::super::stage::pinned;
use super::{CHANGED, File, OFlags, Path, Removal, Result, failure, under};
use rustix::fs::{AtFlags, CWD, FileType, Stat, linkat, statat, unlinkat};
use rustix::io::Errno;
use sha2::{Digest, Sha256};
use std::io::{BufWriter, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::os::unix::fs::PermissionsExt;

pub(super) const MAX_FILES: usize = 2_000_000;
const WIDTH: usize = 32;
type Mark = [u8; WIDTH];

fn mark(path: &Path, stat: &Stat, directory: Option<&str>, linked: bool) -> Mark {
    let mut hash = Sha256::new();
    hash.update(stat.st_ino.to_le_bytes());
    if let Some(identity) = directory {
        hash.update(FileType::from_raw_mode(stat.st_mode).as_raw_mode().to_le_bytes());
        hash.update(identity.len().to_le_bytes());
        hash.update(identity);
    } else {
        hash.update(stat.st_mode.to_le_bytes());
        hash.update(stat.st_size.to_le_bytes());
        hash.update(stat.st_mtime.to_le_bytes());
        hash.update(stat.st_mtime_nsec.to_le_bytes());
        if !linked {
            hash.update(stat.st_ctime.to_le_bytes());
            hash.update(stat.st_ctime_nsec.to_le_bytes());
        }
    }
    hash.update(path.as_os_str().as_bytes());
    hash.finalize().into()
}

#[derive(Default)]
pub(super) struct Inventory {
    hash: Sha256,
    file: Option<BufWriter<File>>,
}

impl Inventory {
    pub(super) fn record_file(&mut self, path: &Path, stat: &Stat) {
        self.hash.update(mark(path, stat, None, false));
    }

    pub(super) fn prepare(parent: &File) -> Result<Self> {
        let file = tempfile::tempfile_in(pinned(parent))?;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        Ok(Self {
            hash: Sha256::new(),
            file: Some(BufWriter::new(file)),
        })
    }

    pub(super) fn add(&mut self, path: &Path, stat: &Stat, directory: Option<&str>) -> Result<()> {
        let entry = mark(path, stat, directory, stat.st_nlink > 1);
        self.hash.update(entry);
        if let Some(file) = &mut self.file {
            file.write_all(&entry)?;
        }
        Ok(())
    }

    pub(super) fn digest(&self) -> String {
        format!("{:x}", self.hash.clone().finalize())
    }

    pub(super) fn save(self, parent: &File, removal: &Removal) -> Result<()> {
        let mut output = self.file.ok_or_else(|| failure(CHANGED))?;
        output.flush()?;
        let file = output.into_inner().map_err(std::io::IntoInnerError::into_error)?;
        file.sync_all()?;
        let target = name(removal);
        match linkat(CWD, pinned(&file), parent, target.as_str(), AtFlags::SYMLINK_FOLLOW) {
            Ok(()) => {}
            Err(Errno::EXIST) => {
                Saved::read(parent, removal)?.ok_or_else(|| failure(CHANGED))?;
            }
            Err(Errno::NOENT | Errno::OPNOTSUPP | Errno::PERM) => {
                let mut source = file;
                std::io::Seek::rewind(&mut source)?;
                let mut staged = tempfile::NamedTempFile::new_in(pinned(parent))?;
                std::io::copy(&mut source, &mut staged)?;
                staged.as_file().sync_all()?;
                staged
                    .persist_noclobber(pinned(parent).join(target))
                    .map_err(|error| error.error)?;
            }
            Err(error) => return Err(error.into()),
        }
        parent.sync_all()?;
        Ok(())
    }
}

fn name(removal: &Removal) -> String {
    format!(".approved-{}", removal.nonce)
}

pub(super) struct Saved {
    file: File,
    entries: Vec<u8>,
}

impl Saved {
    pub(super) fn read(parent: &File, removal: &Removal) -> Result<Option<Self>> {
        let name = name(removal);
        let before = match statat(parent, name.as_str(), AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(Errno::NOENT) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        if FileType::from_raw_mode(before.st_mode) != FileType::RegularFile || before.st_nlink != 1 {
            return Err(failure(CHANGED));
        }
        let file = under(
            parent,
            Path::new(&name),
            OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC,
        )?;
        let meta = file.metadata()?;
        if !meta.is_file()
            || meta.dev() != before.st_dev
            || meta.ino() != before.st_ino
            || meta.len() > (MAX_FILES * WIDTH) as u64
            || !meta.len().is_multiple_of(WIDTH as u64)
        {
            return Err(failure(CHANGED));
        }
        let mut entries = vec![0; meta.len() as usize];
        (&file).read_exact(&mut entries)?;
        let expected = removal.seal.split_once('.').ok_or_else(|| failure(CHANGED))?.1;
        if format!("{:x}", Sha256::digest(&entries)) != expected {
            return Err(failure(CHANGED));
        }
        entries.as_chunks_mut::<WIDTH>().0.sort_unstable();
        Ok(Some(Self { file, entries }))
    }

    pub(super) fn check(&self, path: &Path, stat: &Stat, directory: Option<&str>) -> Result<()> {
        let entries = self.entries.as_chunks::<WIDTH>().0;
        let approved = |linked| entries.binary_search(&mark(path, stat, directory, linked)).is_ok();
        if approved(stat.st_nlink > 1) || directory.is_none() && stat.st_nlink == 1 && approved(true) {
            Ok(())
        } else {
            Err(failure(CHANGED))
        }
    }

    pub(super) fn clear(self, parent: &File, removal: &Removal) -> Result<()> {
        let name = name(removal);
        let before = self.file.metadata()?;
        let current = statat(parent, name.as_str(), AtFlags::SYMLINK_NOFOLLOW)?;
        if current.st_dev != before.dev() || current.st_ino != before.ino() {
            return Err(failure(CHANGED));
        }
        unlinkat(parent, name.as_str(), AtFlags::empty())?;
        parent.sync_all()?;
        Ok(())
    }
}
