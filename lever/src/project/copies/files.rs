use super::super::entries::{READ_FILE, changed, git_metadata, open_entry, unchanged};
use super::rules::{Found, Within, find};
use super::seen::{Listed, Seen};
use super::stage::{DIRECTORY, PRIVATE};
use super::{CopyExclusion, File, MAX_BLOB, Path, PathBuf, Progress, Result, failure};
use git2::{Odb, Oid};
use rustix::fs::{Dir, Mode, OFlags, ioctl_ficlone, mkdirat, openat};
use rustix::io::Errno;
use std::ffi::OsStr;
use std::fs::Metadata;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;

const CHUNK: usize = 64 * 1024;

pub(super) fn new_folder(parent: &File, name: &OsStr) -> Result<File> {
    mkdirat(parent, name, PRIVATE)?;
    Ok(openat(parent, name, DIRECTORY, Mode::empty())?.into())
}

pub(super) fn new_file(parent: &File, name: &OsStr, executable: bool) -> Result<File> {
    let mode = if executable {
        PRIVATE
    } else {
        Mode::from_raw_mode(0o600)
    };
    Ok(openat(
        parent,
        name,
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC | OFlags::NOFOLLOW,
        mode,
    )?
    .into())
}

fn copy_chunks(progress: &Progress<'_>, mut source: impl Read, mut dest: impl Write, mut left: u64) -> Result<()> {
    let mut buffer = vec![0; left.min(CHUNK as u64) as usize];
    while left > 0 {
        progress.check()?;
        let len = left.min(CHUNK as u64) as usize;
        source
            .read_exact(&mut buffer[..len])
            .map_err(|error| match error.kind() {
                ErrorKind::UnexpectedEof => changed(),
                _ => error.into(),
            })?;
        dest.write_all(&buffer[..len])?;
        left -= len as u64;
    }
    Ok(())
}

pub(super) fn is_executable(meta: &Metadata) -> bool {
    meta.mode() & 0o100 != 0
}

pub(super) fn copy_file(
    progress: &mut Progress<'_>,
    path: &Path,
    source: File,
    before: &Metadata,
    dir: &File,
    name: &OsStr,
) -> Result<()> {
    progress.charge(before.len())?;
    let executable = is_executable(before);
    let dest = new_file(dir, name, executable)?;
    if let Err(error) = ioctl_ficlone(&dest, &source) {
        if !matches!(
            error,
            Errno::OPNOTSUPP | Errno::XDEV | Errno::NOTTY | Errno::INVAL | Errno::NOSYS | Errno::PERM
        ) {
            return Err(error.into());
        }
        copy_chunks(progress, &source, &dest, before.len())?;
    }
    if dest.metadata()?.len() != before.len() {
        return Err(changed());
    }
    unchanged(&source, before)?;
    let known = progress.unedited(path, before);
    progress.wrote(path, executable, before.len(), known);
    Ok(())
}

pub(super) fn write_file(
    progress: &mut Progress<'_>,
    path: &Path,
    dir: &File,
    executable: bool,
    (id, data): (Oid, &[u8]),
) -> Result<()> {
    let size = data.len() as u64;
    progress.charge(size)?;
    let name = path.file_name().ok_or_else(changed)?;
    new_file(dir, name, executable)?.write_all(data)?;
    progress.wrote(path, executable, size, Some(id));
    Ok(())
}

pub(super) fn copy_current(
    root: &File,
    dest: &File,
    objects: Option<&Odb<'_>>,
    settings: &[PathBuf],
    progress: &mut Progress<'_>,
) -> Result<()> {
    if git_metadata(root)? {
        return Err(failure(
            "This looks like Git metadata. Choose a working folder to copy.",
        ));
    }
    for path in settings {
        progress.tracked.entry(path.clone()).or_insert(None);
    }
    let mut walk = Walk { progress, objects };
    walk.folder(root, dest, Path::new(""), None)
}

fn same_text(file: &File, meta: &Metadata, committed: &[u8]) -> Result<bool> {
    if meta.len() > MAX_BLOB as u64 {
        return Ok(false);
    }
    let mut data = Vec::new();
    file.take(meta.len()).read_to_end(&mut data)?;
    unchanged(file, meta)?;
    if data == committed {
        return Ok(true);
    }
    let mut kept = 0;
    for i in 0..data.len() {
        if data[i] != b'\r' || data.get(i + 1) != Some(&b'\n') {
            data[kept] = data[i];
            kept += 1;
        }
    }
    data.truncate(kept);
    Ok(data == committed)
}

struct Walk<'w, 'p> {
    progress: &'w mut Progress<'p>,
    objects: Option<&'w Odb<'w>>,
}

impl Walk<'_, '_> {
    fn folder(&mut self, source: &File, dest: &File, relative: &Path, hidden: Option<CopyExclusion>) -> Result<()> {
        let before = source.metadata()?;
        let within = Within {
            device: before.dev(),
            hidden,
        };
        let mut again = false;
        let previous = self.progress.ignores.stack.len();
        self.progress.ignores.read(source, relative)?;
        for entry in Dir::read_from(source)? {
            let entry = entry?;
            let name = OsStr::from_bytes(entry.file_name().to_bytes());
            if name == "." || name == ".." {
                continue;
            }
            let path = relative.join(name);
            self.progress.visit(&path)?;
            match find(self.progress, &self.progress.ignores, source, &path, within)? {
                Found::Gone => return Err(changed()),
                Found::Named(why) => self.progress.skip(&path, why),
                Found::Unusable(why) => {
                    again = true;
                    self.progress.skip(&path, why);
                }
                Found::Folder(child, hidden) => {
                    let target = new_folder(dest, name)?;
                    self.folder(&child, &target, &path, hidden)?;
                }
                Found::File(stat, committed) => {
                    let (file, meta) = open_entry(source, name, READ_FILE, &stat)?;
                    self.progress.seen.insert(path.clone(), Seen::file(&meta));
                    if committed {
                        self.committed(&path, &file, &meta, dest)?;
                    } else {
                        copy_file(self.progress, &path, file, &meta, dest, name)?;
                    }
                }
            }
        }
        self.progress.ignores.stack.truncate(previous);
        self.progress
            .seen
            .insert(relative.to_owned(), Seen::folder(&before, Listed { within, again }));
        Ok(())
    }

    fn committed(&mut self, path: &Path, file: &File, meta: &Metadata, dest: &File) -> Result<()> {
        let (Some(objects), Some(item)) = (self.objects, self.progress.committed.get(path)) else {
            return Err(changed());
        };
        let (id, executable) = (item.id, item.executable);
        let blob = objects.read(id)?;
        let same_mode = self.progress.ignores_modes || executable == is_executable(meta);
        if !same_mode || self.progress.unedited(path, meta) != Some(id) && !same_text(file, meta, blob.data())? {
            self.progress.skip(path, CopyExclusion::SensitiveEdit);
        }
        write_file(self.progress, path, dest, executable, (id, blob.data()))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{CopyStart, CreateProjectCopy, ProjectError, TIME_LIMIT};
    use super::*;
    use std::io;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;

    struct OneChunk<'a> {
        written: usize,
        cancel: Option<&'a AtomicBool>,
    }

    impl Write for OneChunk<'_> {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            if self.written > 0 {
                return Err(io::ErrorKind::StorageFull.into());
            }
            self.written += data.len();
            if let Some(cancel) = self.cancel {
                cancel.store(true, Ordering::Relaxed);
            }
            Ok(data.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn the_byte_copy_checks_each_chunk_and_stops_on_a_short_source_full_disk_or_cancellation() {
        let request = CreateProjectCopy {
            project: "p-book".into(),
            key: "draft".into(),
            folder: None,
            start: CopyStart::Current,
            branch: None,
            exclude: Vec::new(),
            compare_with: None,
        };
        let cancel = AtomicBool::new(false);
        let progress = Progress::new(&request, None, &cancel, Instant::now() + TIME_LIMIT);
        let bytes = vec![5; 2 * CHUNK + 17];
        let len = bytes.len() as u64;
        let mut saved = Vec::new();
        copy_chunks(&progress, &bytes[..], &mut saved, len).unwrap();
        assert_eq!(saved, bytes);
        let short = copy_chunks(&progress, &bytes[..CHUNK], io::sink(), len);
        assert!(matches!(short, Err(ProjectError::SourceChanged(_))));
        for stop in [false, true] {
            let mut dest = OneChunk {
                written: 0,
                cancel: stop.then_some(&cancel),
            };
            let error = copy_chunks(&progress, &bytes[..], &mut dest, len).unwrap_err();
            assert_eq!(dest.written, CHUNK);
            if stop {
                assert_eq!(error, ProjectError::Cancelled);
            } else {
                assert_eq!(error, ProjectError::from(io::Error::from(io::ErrorKind::StorageFull)));
            }
        }
    }
}
