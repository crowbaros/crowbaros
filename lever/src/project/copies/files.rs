use super::stage::{DIRECTORY, PRIVATE};
use super::{CopyExclusion, File, Metadata, Path, Progress, Result, failure};
use ignore::gitignore::GitignoreBuilder;
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, Stat, ioctl_ficlone, mkdirat, openat, statat};
use rustix::io::Errno;
use std::ffi::OsStr;
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;

const CHUNK: usize = 64 * 1024;
pub(super) const IGNORE_BYTES: u64 = 64 * 1024;
const READ_FILE: OFlags = OFlags::RDONLY
    .union(OFlags::CLOEXEC)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK);

fn character_class(chars: &mut std::str::Chars<'_>) -> Option<()> {
    if chars.as_str().starts_with(['!', '^']) {
        chars.next();
    }
    let mut first = true;
    while let Some(member) = chars.next() {
        match member {
            ']' if !first => return Some(()),
            '-' if !first && !chars.as_str().starts_with(']') => return None,
            '\\' => return None,
            '[' if chars.as_str().starts_with(':') => {
                let (name, tail) = chars.as_str()[1..].split_once(":]")?;
                if !matches!(
                    name,
                    "alnum"
                        | "alpha"
                        | "blank"
                        | "cntrl"
                        | "digit"
                        | "graph"
                        | "lower"
                        | "print"
                        | "punct"
                        | "space"
                        | "upper"
                        | "xdigit"
                ) {
                    return None;
                }
                *chars = tail.chars();
            }
            _ if !member.is_ascii() => return None,
            _ if chars.as_str().starts_with('-') && !chars.as_str().starts_with("-]") => {
                chars.next();
                let end = chars.next()?;
                if !end.is_ascii() || end < member || matches!(end, '\\' | '[' | '-') {
                    return None;
                }
            }
            _ => {}
        }
        first = false;
    }
    None
}

fn git_pattern(line: &str) -> Option<std::borrow::Cow<'_, str>> {
    if line.starts_with('#') || !line.contains(['[', '{', '}']) {
        return Some(line.into());
    }
    let mut pattern = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                pattern.push(c);
                pattern.extend(chars.next());
            }
            '[' => {
                pattern.push(c);
                let rest = chars.as_str();
                character_class(&mut chars)?;
                pattern.push_str(&rest[..rest.len() - chars.as_str().len()]);
            }
            '{' | '}' => {
                pattern.push('\\');
                pattern.push(c);
            }
            _ => pattern.push(c),
        }
    }
    Some(pattern.into())
}

pub(super) fn add_ignores(progress: &mut Progress<'_>, root: &Path, rules: &str) -> Result<()> {
    let mut builder = GitignoreBuilder::new(root);
    builder.allow_unclosed_class(false);
    let bad = || failure("Could not check this folder's ignore rules. Review them before copying.");
    progress.ignore_bytes += rules.len();
    if rules.len() > IGNORE_BYTES as usize || progress.ignore_bytes > 1024 * 1024 || rules.lines().count() > 2048 {
        return Err(bad());
    }
    for line in rules.strip_prefix('\u{feff}').unwrap_or(rules).lines() {
        if line.len() > super::MAX_PATH {
            return Err(bad());
        }
        builder
            .add_line(None, &git_pattern(line).ok_or_else(bad)?)
            .map_err(|_| bad())?;
    }
    progress.ignores.push(builder.build().map_err(|_| bad())?);
    Ok(())
}

fn read_ignores(progress: &mut Progress<'_>, dir: &File, root: &Path) -> Result<()> {
    let stat = match statat(dir, ".gitignore", AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => stat,
        Err(Errno::NOENT) => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let kind = FileType::from_raw_mode(stat.st_mode);
    if kind == FileType::Directory {
        return Ok(());
    }
    if kind != FileType::RegularFile || stat.st_nlink != 1 || stat.st_dev != dir.metadata()?.dev() {
        return Err(failure(
            "Lever needs a local, regular .gitignore file without links. Check the file or exclude the folder.",
        ));
    }
    let (file, meta) = open_entry(dir, OsStr::new(".gitignore"), READ_FILE, &stat)?;
    if meta.len() > IGNORE_BYTES {
        return Err(failure("Each .gitignore must fit in 64 KiB. Review it before copying."));
    }
    let mut text = String::new();
    let size = (&file).take(IGNORE_BYTES + 1).read_to_string(&mut text)?;
    unchanged(&file, &meta)?;
    if size as u64 != meta.len() {
        return Err(changed());
    }
    add_ignores(progress, root, &text)
}

fn ignored(progress: &Progress<'_>, relative: &Path, is_dir: bool) -> bool {
    progress
        .ignores
        .iter()
        .rev()
        .map(|rules| rules.matched(relative, is_dir))
        .find(|m| !m.is_none())
        .is_some_and(|m| m.is_ignore())
}

fn changed() -> super::ProjectError {
    failure("The source changed while Lever was copying it. Check the files and try again.")
}

fn open_entry(dir: &File, name: &OsStr, flags: OFlags, stat: &Stat) -> Result<(File, Metadata)> {
    let entry = File::from(openat(dir, name, flags, Mode::empty())?);
    let meta = entry.metadata()?;
    if meta.dev() != stat.st_dev
        || meta.ino() != stat.st_ino
        || meta.mode() != stat.st_mode
        || meta.ctime() != stat.st_ctime
        || meta.ctime_nsec() != stat.st_ctime_nsec as i64
    {
        return Err(changed());
    }
    Ok((entry, meta))
}

fn unchanged(file: &File, before: &Metadata) -> Result<()> {
    let after = file.metadata()?;
    if after.ctime() != before.ctime() || after.ctime_nsec() != before.ctime_nsec() || after.len() != before.len() {
        return Err(changed());
    }
    Ok(())
}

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

fn git_metadata(dir: &File) -> Result<bool> {
    for (name, expected) in [
        ("HEAD", FileType::RegularFile),
        ("objects", FileType::Directory),
        ("refs", FileType::Directory),
    ] {
        match statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) if FileType::from_raw_mode(stat.st_mode) == expected => {}
            Ok(_) | Err(Errno::NOENT) => return Ok(false),
            Err(error) => return Err(error.into()),
        }
    }
    Ok(true)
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
    let previous = progress.ignores.len();
    read_ignores(progress, source, relative)?;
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
        let skip = parent_ignored || ignored(progress, &path, kind == FileType::Directory);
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
    progress.ignores.truncate(previous);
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
