use super::super::entries::{READ_FILE, changed, git_metadata, open_entry, unchanged};
use super::stage::{DIRECTORY, PRIVATE};
use super::{CopyExclusion, File, Path, Progress, Result, failure};
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, ioctl_ficlone, mkdirat, openat, statat};
use rustix::io::Errno;
use std::ffi::OsStr;
use std::fs::Metadata;
use std::io::{Read, Write};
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
        source.read_exact(&mut buffer[..len])?;
        dest.write_all(&buffer[..len])?;
        left -= len as u64;
    }
    Ok(())
}

fn copy_file(progress: &mut Progress<'_>, source: File, before: &Metadata, dest: File) -> Result<()> {
    progress.charge(before.len())?;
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
    dest.sync_data()?;
    progress.files += 1;
    progress.bytes += before.len();
    Ok(())
}

pub(super) fn copy_current(root: &File, dest: &File, progress: &mut Progress<'_>) -> Result<()> {
    if git_metadata(root)? {
        return Err(failure(
            "This looks like Git metadata. Choose a working folder to copy.",
        ));
    }
    visit(root, dest, Path::new(""), false, progress)
}

fn tracked(progress: &Progress<'_>, path: &Path, kind: FileType) -> bool {
    if kind != FileType::Directory {
        return progress.tracked.contains(path);
    }
    use std::ops::Bound::{Excluded, Unbounded};
    progress
        .tracked
        .range::<Path, _>((Excluded(path), Unbounded))
        .next()
        .is_some_and(|p| p.starts_with(path))
}

fn visit(source: &File, dest: &File, relative: &Path, parent_ignored: bool, progress: &mut Progress<'_>) -> Result<()> {
    let before = source.metadata()?;
    let previous = progress.ignores.stack.len();
    progress.ignores.read(source, relative)?;
    for entry in Dir::read_from(source)? {
        let entry = entry?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        if name == "." || name == ".." {
            continue;
        }
        let path = relative.join(name);
        progress.visit(&path)?;
        if progress.excluded(&path) {
            continue;
        }
        let stat = statat(source, name, AtFlags::SYMLINK_NOFOLLOW)?;
        let kind = FileType::from_raw_mode(stat.st_mode);
        let skip = parent_ignored || progress.ignores.matched(&path, kind == FileType::Directory);
        if skip && !tracked(progress, &path, kind) {
            progress.skip(&path, CopyExclusion::Ignored);
            continue;
        }
        if before.dev() != stat.st_dev {
            progress.skip(&path, CopyExclusion::Special);
            continue;
        }
        match kind {
            FileType::Directory => {
                let (child, _) = open_entry(source, name, DIRECTORY, &stat)?;
                if git_metadata(&child)? {
                    progress.skip(&path, CopyExclusion::GitMetadata);
                    continue;
                }
                let target = new_folder(dest, name)?;
                visit(&child, &target, &path, skip, progress)?;
            }
            FileType::RegularFile if stat.st_nlink == 1 => {
                let (file, meta) = open_entry(source, name, READ_FILE, &stat)?;
                let target = new_file(dest, name, meta.mode() & 0o100 != 0)?;
                copy_file(progress, file, &meta, target)?;
            }
            FileType::Symlink | FileType::RegularFile => progress.skip(&path, CopyExclusion::Link),
            _ => progress.skip(&path, CopyExclusion::Special),
        }
    }
    progress.ignores.stack.truncate(previous);
    unchanged(source, &before)?;
    dest.sync_all()?;
    Ok(())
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
        };
        let cancel = AtomicBool::new(false);
        let progress = Progress::new(&request, &cancel, Instant::now() + TIME_LIMIT);
        let bytes = vec![5; 2 * CHUNK + 17];
        let len = bytes.len() as u64;
        let mut saved = Vec::new();
        copy_chunks(&progress, &bytes[..], &mut saved, len).unwrap();
        assert_eq!(saved, bytes);
        assert!(copy_chunks(&progress, &bytes[..CHUNK], io::sink(), len).is_err());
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
