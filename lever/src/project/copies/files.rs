use super::super::entries::{READ_FILE, changed, git_metadata, open_entry, unchanged};
use super::rules::{Found, Within, find};
use super::seen::{Listed, Seen};
use super::stage::{DIRECTORY, PRIVATE};
use super::{CopyExclusion, File, MAX_BLOB, Path, Progress, Result, failure};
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
    progress: &mut Progress<'_>,
) -> Result<()> {
    if git_metadata(root)? {
        return Err(failure(
            "This looks like Git metadata. Choose a working folder to copy.",
        ));
    }
    for path in &progress.kept {
        progress.tracked.entry(path.clone()).or_insert(None);
    }
    let mut walk = Walk { progress, objects };
    walk.folder(root, dest, Path::new(""), None)
}

fn same_text(progress: &Progress<'_>, mut source: impl Read, length: u64, committed: &[u8]) -> Result<bool> {
    if length > MAX_BLOB as u64 {
        return Ok(false);
    }
    let mut left = length as usize;
    let normalize = left > committed.len();
    let mut remaining = Some(committed);
    let mut buffer = vec![0; left.min(CHUNK)];
    let mut carry = 0;
    while left > 0 {
        progress.check()?;
        let want = left.min(buffer.len() - carry);
        let read = match source.read(&mut buffer[carry..carry + want]) {
            Ok(0) => return Err(changed()),
            Ok(read) => read,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) if error.kind() == ErrorKind::UnexpectedEof => return Err(changed()),
            Err(error) => return Err(error.into()),
        };
        left -= read;
        let end = carry + read;
        carry = usize::from(normalize && left > 0 && buffer[end - 1] == b'\r');
        if let Some(expected) = remaining {
            let chunk = &mut buffer[..end - carry];
            let bytes = if normalize { normalized(chunk) } else { chunk };
            remaining = expected.strip_prefix(bytes);
        }
        if carry > 0 {
            buffer[0] = b'\r';
        }
    }
    progress.check()?;
    Ok(remaining.is_some_and(<[u8]>::is_empty))
}

fn normalized(data: &mut [u8]) -> &[u8] {
    let mut kept = 0;
    for i in 0..data.len() {
        if data[i] != b'\r' || data.get(i + 1) != Some(&b'\n') {
            data[kept] = data[i];
            kept += 1;
        }
    }
    &data[..kept]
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
        if !same_mode
            || self.progress.unedited(path, meta) != Some(id)
                && !same_text(self.progress, file, meta.len(), blob.data())?
        {
            self.progress.skip(path, CopyExclusion::SensitiveEdit);
        }
        unchanged(file, meta)?;
        write_file(self.progress, path, dest, executable, (id, blob.data()))
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::request;
    use super::super::{CopyStart, CreateProjectCopy, ProjectError, TIME_LIMIT};
    use super::*;
    use proptest::prelude::*;
    use std::io;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;

    struct Reader<F>(F);

    impl<F: FnMut(&mut [u8]) -> io::Result<usize>> Read for Reader<F> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.0(buffer)
        }
    }

    fn bytes() -> impl Strategy<Value = Vec<u8>> {
        prop::collection::vec(prop_oneof![any::<u8>(), Just(b'\r'), Just(b'\n'), Just(0)], 0..512)
    }

    proptest! {
        #[test]
        fn sensitive_comparison_accepts_exact_bytes_or_only_working_crlf_removed(
            working in bytes(), other in bytes(), width in 1..80usize, change in 0..512usize
        ) {
            let request = request();
            let cancel = AtomicBool::new(false);
            let progress = Progress::new(&request, None, &cancel, Instant::now() + TIME_LIMIT);
            let without_cr: Vec<_> = working.iter().enumerate().filter_map(|(i, &byte)| {
                (byte != b'\r' || working.get(i + 1) != Some(&b'\n')).then_some(byte)
            }).collect();
            let mut edited = without_cr.clone();
            if !edited.is_empty() {
                let index = change % edited.len();
                edited[index] ^= 1;
            }
            for committed in [&working, &without_cr, &edited, &other] {
                let mut source = working.as_slice();
                let reader = Reader(|buf: &mut [u8]| {
                    let take = buf.len().min(width);
                    source.read(&mut buf[..take])
                });
                let same = same_text(&progress, reader, working.len() as u64, committed).unwrap();
                prop_assert_eq!(same, &working == committed || &without_cr == committed);
                prop_assert!(source.is_empty());
            }
        }
    }

    #[test]
    fn the_comparison_keeps_a_split_crlf_and_a_final_cr_within_one_chunk_of_storage() {
        let request = request();
        let cancel = AtomicBool::new(false);
        let progress = Progress::new(&request, None, &cancel, Instant::now() + TIME_LIMIT);
        let mut working = vec![0xff; CHUNK - 1];
        let mut committed = working.clone();
        working.extend_from_slice(b"\r\n\0\r\r\nline\n\r");
        committed.extend_from_slice(b"\n\0\r\nline\n\r");
        for (expected, same) in [
            (&working[..], true),
            (&committed[..], true),
            (&committed[..committed.len() - 1], false),
            (&working[..working.len() - 1], false),
            (&[][..], false),
        ] {
            let mut bytes = working.as_slice();
            let reader = Reader(|buf: &mut [u8]| {
                assert!(buf.len() <= CHUNK);
                bytes.read(buf)
            });
            assert_eq!(
                same_text(&progress, reader, working.len() as u64, expected).unwrap(),
                same
            );
        }
        assert!(same_text(&progress, io::empty(), 0, b"").unwrap());
        assert!(!same_text(&progress, io::empty(), 0, b"\r").unwrap());
        assert!(!same_text(&progress, io::empty(), MAX_BLOB as u64 + 1, b"").unwrap());
    }

    #[test]
    fn comparison_checks_short_reads_errors_and_cancellation_even_after_a_difference() {
        let request = request();
        let cancel = AtomicBool::new(false);
        let progress = Progress::new(&request, None, &cancel, Instant::now() + TIME_LIMIT);
        assert_eq!(same_text(&progress, &b"x"[..], 2, b"xy"), Err(changed()));
        let ended = Reader(|_: &mut [u8]| Err(ErrorKind::UnexpectedEof.into()));
        assert_eq!(same_text(&progress, ended, 1, b"x"), Err(changed()));
        let broken = Reader(|_: &mut [u8]| Err(io::Error::other("unreadable")));
        let result = same_text(&progress, (&b"x"[..]).chain(broken), 2, b"yz");
        assert_eq!(result, Err(io::Error::other("unreadable").into()));
        let mut first = true;
        let interrupted = Reader(|buf: &mut [u8]| {
            if std::mem::take(&mut first) {
                return Err(ErrorKind::Interrupted.into());
            }
            buf[0] = b'x';
            Ok(1)
        });
        assert!(same_text(&progress, interrupted, 1, b"x").unwrap());
        for length in [1, 2] {
            cancel.store(false, Ordering::Relaxed);
            let stopped = Reader(|buf: &mut [u8]| {
                assert!(!cancel.swap(true, Ordering::Relaxed));
                buf[0] = b'x';
                Ok(1)
            });
            assert_eq!(
                same_text(&progress, stopped, length, b"y"),
                Err(ProjectError::Cancelled)
            );
        }
        cancel.store(false, Ordering::Relaxed);
        let expired = Progress::new(&request, None, &cancel, Instant::now());
        assert_eq!(
            same_text(&expired, io::empty(), 1, b"x"),
            Err(failure(super::super::TIMEOUT))
        );
    }

    #[test]
    fn a_sensitive_file_that_shrinks_during_a_read_or_grows_beyond_the_read_is_retried() {
        use super::super::Committed;
        use std::io::Seek;

        let request = request();
        let cancel = AtomicBool::new(false);
        let mut progress = Progress::new(&request, None, &cancel, Instant::now() + TIME_LIMIT);
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(b"ab").unwrap();
        file.rewind().unwrap();
        let before = file.metadata().unwrap();
        let reader = Reader(|buf: &mut [u8]| {
            let read = file.read(&mut buf[..1])?;
            file.set_len(1)?;
            Ok(read)
        });
        assert_eq!(same_text(&progress, reader, before.len(), b"ab"), Err(changed()));

        file.write_all(b"bc").unwrap();
        file.rewind().unwrap();
        let root = tempfile::tempdir().unwrap();
        let repo = git2::Repository::init_bare(root.path()).unwrap();
        let objects = repo.odb().unwrap();
        let id = objects.write(git2::ObjectType::Blob, b"ab").unwrap();
        let path = Path::new(".env");
        progress
            .committed
            .insert(path.into(), Committed { id, executable: false });
        let mut walk = Walk {
            progress: &mut progress,
            objects: Some(&objects),
        };
        let dest = File::open(root.path()).unwrap();
        assert_eq!(walk.committed(path, &file, &before, &dest), Err(changed()));
        assert!(!root.path().join(path).exists());
    }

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
