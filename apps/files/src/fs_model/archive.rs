// SPDX-License-Identifier: MIT
//! Archive jobs build inside a private sibling directory and publish only completed output.

use rustix::fs::{CWD, Dir, Mode, OFlags, RenameFlags, openat, renameat_with};
use std::{
    cell::Cell,
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{self, Read},
    os::{
        fd::AsRawFd,
        unix::{
            ffi::OsStrExt,
            fs::{OpenOptionsExt, PermissionsExt},
        },
    },
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};

#[derive(Clone, Copy)]
pub enum Format {
    Zip,
    TarZst,
}

impl Format {
    fn extension(self) -> &'static str {
        match self {
            Self::Zip => ".zip",
            Self::TarZst => ".tar.zst",
        }
    }
}

#[derive(Clone, Copy)]
pub enum Action {
    Compress(Format),
    Extract,
}

#[derive(Default)]
pub struct Progress {
    cancelled: AtomicBool,
    bytes: AtomicU64,
}

impl Progress {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    pub fn bytes(&self) -> u64 {
        self.bytes.load(Ordering::Relaxed)
    }

    fn check(&self) -> io::Result<()> {
        if self.cancelled.load(Ordering::Relaxed) {
            Err(io::Error::other("Archive operation cancelled."))
        } else {
            Ok(())
        }
    }
}

fn archive_suffix(name: &OsStr) -> Option<&'static [u8]> {
    [b".tar.zst".as_slice(), b".tar.gz", b".tgz", b".tar", b".zip"]
        .into_iter()
        .find(|suffix| {
            name.as_bytes().len() > suffix.len()
                && name.as_bytes()[name.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
        })
}

pub fn supported(path: &Path) -> bool {
    path.file_name().and_then(archive_suffix).is_some()
}

impl Action {
    pub fn available(self, entry: &super::Entry) -> bool {
        if entry.is_symlink {
            return false;
        }
        match self {
            Self::Compress(_) => entry.is_dir || entry.mode & libc::S_IFMT == libc::S_IFREG,
            Self::Extract => entry.mode & libc::S_IFMT == libc::S_IFREG && supported(&entry.path),
        }
    }
}

pub fn run(action: Action, sources: &[PathBuf], progress: &Progress) -> io::Result<PathBuf> {
    progress.check()?;
    let src = sources
        .first()
        .ok_or_else(|| io::Error::other("Select an item to archive."))?;
    let parent = src
        .parent()
        .ok_or_else(|| io::Error::other("Select a file or folder."))?;
    let name = src
        .file_name()
        .ok_or_else(|| io::Error::other("The selected item has no name."))?;
    let stage = tempfile::Builder::new()
        .prefix(".crowbaros-archive-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)?;
    let staged = stage.path().join("output");
    let target = match action {
        Action::Compress(format) => {
            let output = File::options().write(true).create_new(true).mode(0o600).open(&staged)?;
            let mut writer = ArchiveWriter::new(output, format)?;
            let mut names = std::collections::HashSet::new();
            for source in sources {
                let folder = source
                    .parent()
                    .ok_or_else(|| io::Error::other("Select a named item."))?;
                if parent.starts_with(source) {
                    return Err(io::Error::other("Select the containing folder on its own."));
                }
                let name = source
                    .file_name()
                    .ok_or_else(|| io::Error::other("Select a named item."))?;
                if !names.insert(name) {
                    return Err(io::Error::other("Duplicate archive member name."));
                }
                append(&mut writer, &File::open(folder)?, Path::new(name), name, progress, 0)?;
            }
            writer.finish()?;
            let mut target = if sources.len() == 1 {
                name.to_owned()
            } else {
                OsString::from("Archive")
            };
            target.push(format.extension());
            target
        }
        Action::Extract => {
            let suffix = archive_suffix(name).ok_or_else(|| io::Error::other("Unsupported archive format."))?;
            let file = open_source(&File::open(parent)?, name)?;
            if !file.metadata()?.is_file() {
                return Err(io::Error::other("Select a regular archive file."));
            }
            fs::create_dir(&staged)?;
            if suffix == b".zip" {
                extract_zip(file, &staged, progress)?;
            } else {
                let reader: Box<dyn Read> = match suffix {
                    b".tar.gz" | b".tgz" => Box::new(flate2::read::MultiGzDecoder::new(file)),
                    b".tar.zst" => {
                        let mut decoder = zstd::Decoder::new(file)?;
                        decoder.window_log_max(27)?;
                        Box::new(decoder)
                    }
                    _ => Box::new(file),
                };
                extract(reader, &staged, progress)?;
            }
            let stem = OsStr::from_bytes(&name.as_bytes()[..name.len() - suffix.len()]);
            if Path::new(stem).file_name() == Some(stem) {
                stem.to_owned()
            } else {
                OsString::from("Extracted")
            }
        }
    };

    progress.check()?;
    // Fail closed on mounts that cannot publish with RENAME_NOREPLACE.
    match action {
        Action::Extract => super::ops::place_new(parent, &target, true, |path| {
            Ok(renameat_with(CWD, &staged, CWD, path, RenameFlags::NOREPLACE)?)
        }),
        Action::Compress(_) => {
            let dest = parent.join(target);
            renameat_with(CWD, staged, CWD, &dest, RenameFlags::NOREPLACE)?;
            Ok(dest)
        }
    }
}

// Pin the actual inode before opening it for data. No link is followed or device opened,
// even if a directory entry is replaced while the worker is walking the tree.
fn open_source(parent: &File, name: &OsStr) -> io::Result<File> {
    let fd = openat(
        parent,
        name,
        OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    let pinned = File::from(fd);
    let meta = pinned.metadata()?;
    if !(meta.is_file() || meta.is_dir()) {
        return Err(io::Error::other(format!(
            "Only regular files and folders can be archived: {}",
            name.display()
        )));
    }
    File::open(format!("/proc/self/fd/{}", pinned.as_raw_fd()))
}

struct Counted<'a, R> {
    reader: R,
    progress: &'a Progress,
}

impl<R: Read> Read for Counted<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.progress.check()?;
        let n = self.reader.read(buf)?;
        self.progress.bytes.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

enum ArchiveWriter {
    Tar(tar::Builder<zstd::Encoder<'static, File>>),
    Zip(Box<zip::ZipWriter<File>>),
}

impl ArchiveWriter {
    fn new(file: File, format: Format) -> io::Result<Self> {
        Ok(match format {
            Format::TarZst => Self::Tar(tar::Builder::new(zstd::Encoder::new(file, 3)?)),
            Format::Zip => Self::Zip(Box::new(zip::ZipWriter::new(file))),
        })
    }

    fn entry(&mut self, path: &Path, meta: &fs::Metadata, mut body: impl Read) -> io::Result<()> {
        match self {
            Self::Tar(tar) => {
                let mut header = tar::Header::new_gnu();
                header.set_metadata(meta);
                header.set_mode(meta.permissions().mode() & 0o777);
                tar.append_data(&mut header, path, body)?;
            }
            Self::Zip(zip) => {
                let name = path
                    .to_str()
                    .ok_or_else(|| io::Error::other("Use tar.zst for names that are not UTF-8."))?;
                zip_member_path(Path::new(""), name)?;
                let options = zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Deflated)
                    .unix_permissions(meta.permissions().mode())
                    .large_file(meta.len() >= u32::MAX as u64);
                if meta.is_dir() {
                    zip.add_directory(name, options)?;
                } else {
                    zip.start_file(name, options)?;
                    io::copy(&mut body, zip)?;
                }
            }
        }
        Ok(())
    }

    fn finish(self) -> io::Result<()> {
        match self {
            Self::Tar(tar) => {
                tar.into_inner()?.finish()?;
            }
            Self::Zip(zip) => {
                zip.finish()?;
            }
        }
        Ok(())
    }
}

fn zip_member_path(root: &Path, name: &str) -> io::Result<PathBuf> {
    if name.contains(['\\', '\0']) || name.as_bytes().get(1) == Some(&b':') || name.is_empty() {
        return Err(io::Error::other("Invalid ZIP member path."));
    }
    member_path(root, Path::new(name))
}

fn extract_zip(input: File, dest: &Path, progress: &Progress) -> io::Result<()> {
    let mut zip = zip::ZipArchive::new(input)?;
    for index in 0..zip.len() {
        progress.check()?;
        let mut entry = zip.by_index(index)?;
        let path = zip_member_path(dest, entry.name())?;
        let mode = entry.unix_mode().unwrap_or(0);
        let kind = mode & libc::S_IFMT;
        if entry.is_dir() && matches!(kind, 0 | libc::S_IFDIR) && entry.size() == 0 {
            fs::create_dir_all(path)?;
        } else if !entry.is_dir() && matches!(kind, 0 | libc::S_IFREG) {
            let expected = entry.size();
            fs::create_dir_all(path.parent().ok_or_else(|| io::Error::other("Missing parent."))?)?;
            let mut output = File::create_new(path)?;
            if io::copy(
                &mut Counted {
                    reader: &mut entry,
                    progress,
                },
                &mut output,
            )? != expected
            {
                return Err(io::Error::other("Invalid ZIP member size."));
            }
            output.set_permissions(fs::Permissions::from_mode(0o600 | (mode & 0o100)))?;
        } else {
            return Err(io::Error::other(
                "ZIP contains a link, special file, or unsupported entry.",
            ));
        }
    }
    Ok(())
}

fn append(
    archive: &mut ArchiveWriter,
    parent: &File,
    path: &Path,
    name: &OsStr,
    progress: &Progress,
    depth: usize,
) -> io::Result<()> {
    progress.check()?;
    if depth >= 256 {
        return Err(io::Error::other("Folder nesting exceeds 256 levels."));
    }
    let file = open_source(parent, name)?;
    let meta = file.metadata()?;
    if meta.is_file() {
        let mut reader = Counted {
            reader: file.take(meta.len()),
            progress,
        };
        archive.entry(path, &meta, &mut reader)?;
        let after = reader.reader.get_ref().metadata()?;
        if reader.reader.limit() != 0 || meta.len() != after.len() || meta.modified()? != after.modified()? {
            return Err(io::Error::other("A file changed during compression."));
        }
    } else {
        archive.entry(path, &meta, io::empty())?;
        for entry in Dir::read_from(&file)? {
            let entry = entry?;
            let child = OsStr::from_bytes(entry.file_name().to_bytes());
            if child != "." && child != ".." {
                append(archive, &file, &path.join(child), child, progress, depth + 1)?;
            }
        }
    }
    Ok(())
}

// Like crowbar-install's tar reader, bound what tar may buffer for a PAX or GNU
// extension before it returns the next entry. Payloads are streamed separately.
struct TarReader<'a, R> {
    reader: R,
    remaining: &'a Cell<u64>,
    consumed: u64,
}

impl<R: Read> Read for TarReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let size = (buf.len() as u64).min(self.remaining.get()) as usize;
        if size == 0 && !buf.is_empty() {
            return Err(io::Error::other("Archive metadata is too large."));
        }
        let n = self.reader.read(&mut buf[..size])?;
        self.remaining.set(self.remaining.get() - n as u64);
        self.consumed += n as u64;
        Ok(n)
    }
}

fn member_path(root: &Path, path: &Path) -> io::Result<PathBuf> {
    if !path
        .components()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return Err(io::Error::other(
            "Archive contains a non-relative path or a parent component.",
        ));
    }
    Ok(root.join(path))
}

fn extract(input: impl Read, dest: &Path, progress: &Progress) -> io::Result<()> {
    const HEADER_LIMIT: u64 = 1 << 20;
    let remaining = Cell::new(HEADER_LIMIT);
    let mut archive = tar::Archive::new(TarReader {
        reader: Counted {
            reader: input,
            progress,
        },
        remaining: &remaining,
        consumed: 0,
    });
    let mut end = 0;
    for item in archive.entries()? {
        let mut item = item?;
        progress.check()?;
        let output = member_path(dest, &item.path()?)?;
        let size = item.size();
        end = item
            .raw_file_position()
            .checked_add(
                size.checked_next_multiple_of(512)
                    .ok_or_else(|| io::Error::other("Invalid archive size."))?,
            )
            .ok_or_else(|| io::Error::other("Invalid archive size."))?;
        remaining.set(size.saturating_add(HEADER_LIMIT));
        match item.header().entry_type() {
            tar::EntryType::Directory if size == 0 => fs::create_dir_all(output)?,
            tar::EntryType::Regular => {
                let mode = item.header().mode()?;
                fs::create_dir_all(output.parent().ok_or_else(|| io::Error::other("Missing parent."))?)?;
                let mut file = File::create_new(output)?;
                if io::copy(&mut item, &mut file)? != size {
                    return Err(io::Error::other("Archive file ends prematurely."));
                }
                file.set_permissions(fs::Permissions::from_mode(0o600 | (mode & 0o100)))?;
            }
            _ => {
                return Err(io::Error::other(
                    "Archive contains a link, special file, or unsupported entry.",
                ));
            }
        }
        remaining.set(HEADER_LIMIT);
    }
    let mut reader = archive.into_inner();
    if reader.consumed.checked_sub(end) != Some(512) {
        return Err(io::Error::other("Archive is missing its end marker."));
    }
    // Finish the decoder (including its checksum), allowing only zero padding.
    let mut buf = [0; 8192];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            return Ok(());
        }
        if buf[..n].iter().any(|&b| b != 0) {
            return Err(io::Error::other("Unexpected data after the archive."));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::tempdir;

    #[test]
    fn zstd_round_trip_preserves_bytes_and_empty_folders_without_overwriting() {
        let tmp = tempdir().unwrap();
        let folder = tmp.path().join("Sketches");
        fs::create_dir_all(folder.join("empty")).unwrap();
        fs::write(folder.join("notes.txt"), b"first draft").unwrap();
        let progress = Progress::default();
        let archive = run(
            Action::Compress(Format::TarZst),
            std::slice::from_ref(&folder),
            &progress,
        )
        .unwrap();
        assert_eq!(progress.bytes(), 11);
        fs::write(folder.join("notes.txt"), b"second draft").unwrap();
        assert_eq!(
            run(
                Action::Compress(Format::TarZst),
                std::slice::from_ref(&folder),
                &progress
            )
            .unwrap_err()
            .kind(),
            io::ErrorKind::AlreadyExists
        );
        let extracted = run(Action::Extract, std::slice::from_ref(&archive), &progress).unwrap();
        assert_eq!(extracted, tmp.path().join("Sketches (copy)"));
        assert!(extracted.join("Sketches/empty").is_dir());
        assert_eq!(fs::read(extracted.join("Sketches/notes.txt")).unwrap(), b"first draft");
        assert_eq!(fs::read(folder.join("notes.txt")).unwrap(), b"second draft");
    }

    #[test]
    fn multiple_roots_round_trip_in_both_formats() {
        for format in [Format::Zip, Format::TarZst] {
            let tmp = tempdir().unwrap();
            let sources = [tmp.path().join("Plans"), tmp.path().join("notes.txt")];
            fs::create_dir(&sources[0]).unwrap();
            fs::write(sources[0].join("draft"), b"folder member").unwrap();
            fs::write(&sources[1], b"top-level member").unwrap();
            let archive = run(Action::Compress(format), &sources, &Progress::default()).unwrap();
            assert_eq!(
                archive.file_name().unwrap().to_str().unwrap(),
                format!("Archive{}", format.extension())
            );
            let taken = tmp.path().join("Archive");
            fs::write(&taken, b"keep").unwrap();
            let output = run(Action::Extract, &[archive], &Progress::default()).unwrap();
            assert_eq!(fs::read(taken).unwrap(), b"keep");
            assert_eq!(fs::read(output.join("Plans/draft")).unwrap(), b"folder member");
            assert_eq!(fs::read(output.join("notes.txt")).unwrap(), b"top-level member");
        }
    }

    #[test]
    fn zip_refuses_links_and_ambiguous_paths() {
        let tmp = tempdir().unwrap();
        let archive = tmp.path().join("links.zip");
        let mut zip = zip::ZipWriter::new(File::create(&archive).unwrap());
        zip.add_symlink("shortcut", "notes.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.finish().unwrap();
        assert!(run(Action::Extract, &[archive], &Progress::default()).is_err());
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
        for name in ["/absolute", "a/../b", r"folder\file", "C:/folder"] {
            assert!(zip_member_path(tmp.path(), name).is_err());
        }
    }

    fn directory_archive() -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Directory);
        header.set_mode(0o755);
        header.set_size(0);
        builder.append_data(&mut header, "./documents", io::empty()).unwrap();
        builder.into_inner().unwrap()
    }

    #[test]
    fn opens_tar_and_both_gzip_suffixes() {
        let tar = directory_archive();
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gzip.write_all(&tar).unwrap();
        let gzip = gzip.finish().unwrap();
        for (name, contents) in [("docs.TAR", &tar), ("docs.tgz", &gzip), ("docs.tar.gz", &gzip)] {
            let tmp = tempdir().unwrap();
            let input = tmp.path().join(name);
            fs::write(&input, contents).unwrap();
            let out = run(Action::Extract, std::slice::from_ref(&input), &Progress::default()).unwrap();
            assert!(out.join("documents").is_dir());
        }
    }

    #[test]
    fn archive_members_must_be_relative_and_have_no_parent_components() {
        let root = Path::new("staging");
        for path in ["/absolute", "../parent", "docs/../notes"] {
            assert!(member_path(root, Path::new(path)).is_err());
        }
        assert_eq!(
            member_path(root, Path::new("./docs/notes")).unwrap(),
            root.join("docs/notes")
        );
    }

    #[test]
    fn refuses_link_and_special_members_without_publishing_partial_output() {
        for kind in [
            tar::EntryType::Symlink,
            tar::EntryType::Link,
            tar::EntryType::Fifo,
            tar::EntryType::Block,
            tar::EntryType::Char,
        ] {
            let tmp = tempdir().unwrap();
            let archive = tmp.path().join("entries.tar");
            let mut writer = tar::Builder::new(File::create(&archive).unwrap());
            let mut header = tar::Header::new_gnu();
            header.set_size(0);
            header.set_entry_type(kind);
            header.set_link_name("target").unwrap();
            writer.append_data(&mut header, "entry", io::empty()).unwrap();
            writer.finish().unwrap();
            assert!(run(Action::Extract, std::slice::from_ref(&archive), &Progress::default()).is_err());
            assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
        }
    }

    #[test]
    fn refuses_missing_end_marker_and_cancelled_streams() {
        let tmp = tempdir().unwrap();
        let path = tmp.path().join("cut.tar");
        fs::write(&path, &directory_archive()[..512]).unwrap();
        let progress = Progress::default();
        assert!(run(Action::Extract, std::slice::from_ref(&path), &progress).is_err());
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
        let mut reader = Counted {
            reader: io::repeat(0),
            progress: &progress,
        };
        assert_eq!(reader.read(&mut [0; 1024]).unwrap(), 1024);
        progress.cancel();
        assert!(reader.read(&mut [0; 1024]).is_err());
        assert!(run(Action::Compress(Format::TarZst), std::slice::from_ref(&path), &progress).is_err());
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }
}
