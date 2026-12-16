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

pub(super) fn add_ignores(progress: &mut Progress<'_>, root: &Path, rules: &str) -> Result<()> {
    let mut builder = GitignoreBuilder::new(root);
    let bad = || failure("Could not check this folder's ignore rules. Review them before copying.");
    progress.ignore_bytes += rules.len();
    if rules.len() > IGNORE_BYTES as usize || progress.ignore_bytes > 1024 * 1024 || rules.lines().count() > 2048 {
        return Err(bad());
    }
    for line in rules.lines() {
        if line.len() > super::MAX_PATH {
            return Err(bad());
        }
        builder.add_line(None, line).map_err(|_| bad())?;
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
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile || stat.st_nlink != 1 {
        return Ok(());
    }
    let (file, meta) = open_entry(dir, OsStr::new(".gitignore"), READ_FILE, &stat)?;
    let mut text = String::new();
    let size = file.take(IGNORE_BYTES + 1).read_to_string(&mut text)?;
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

fn copy_file(progress: &mut Progress<'_>, mut source: File, before: &Metadata, mut dest: File) -> Result<()> {
    progress.charge(before.len())?;
    if let Err(error) = ioctl_ficlone(&dest, &source) {
        if !matches!(
            error,
            Errno::OPNOTSUPP | Errno::XDEV | Errno::NOTTY | Errno::INVAL | Errno::NOSYS | Errno::PERM
        ) {
            return Err(error.into());
        }
        let mut left = before.len();
        let mut buffer = vec![0; CHUNK];
        while left > 0 {
            progress.check()?;
            let len = left.min(CHUNK as u64) as usize;
            source.read_exact(&mut buffer[..len])?;
            dest.write_all(&buffer[..len])?;
            left -= len as u64;
        }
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
        if skip
            && !progress
                .tracked
                .range(path.clone()..)
                .next()
                .is_some_and(|p| p.starts_with(&path))
        {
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
                let target = new_file(dest, name, meta.mode() & 0o111 != 0)?;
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
