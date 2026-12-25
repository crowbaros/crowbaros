//! A tar archive compressed with gzip or zstd, unpacked as the person. Every entry
//! must stay inside the app's folder, and none may be a device or a pipe.

use std::cell::Cell;
use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

use flate2::read::GzDecoder;
use tar::{Archive, EntryType};

use super::zstd::{self, SUFFIX};
use crowbar_actions::vendor_apps::catalog::INSTALL_RECORD;

/// The most a tarball may unpack to: far more than any app's release.
pub(crate) const UNPACKED_LIMIT: u64 = 16 << 30;
/// The most entries a tarball or `.deb` may hold.
pub(crate) const MAX_ENTRIES: usize = 65_536;
/// The most decoded bytes allowed for tar headers, extension metadata,
/// padding, and trailers beyond the entry body limit.
const METADATA_LIMIT: u64 = 128 << 20;
/// The most header/extension metadata bytes `tar::Archive::entries` may read
/// and buffer before yielding a single entry (caps PAX/GNU long-name OOM).
const HEADER_BUDGET: u64 = 1 << 20;

/// Unpacks the tarball `download`, which came as the file `asset`: one whose
/// name ends in `.zst` is compressed with zstd, and any other with gzip.
pub(crate) fn unpack(download: &Path, asset: &str, into: &Path) -> Result<(), String> {
    unpack_at_most(download, asset, into, UNPACKED_LIMIT)
}

/// As `unpack`, refusing a tarball whose files hold more than `limit`
/// bytes in all, before the file that would pass it is written.
fn unpack_at_most(download: &Path, asset: &str, into: &Path, limit: u64) -> Result<(), String> {
    let file = File::open(download).map_err(|e| format!("cannot open {}: {e}", download.display()))?;
    if asset.ends_with(SUFFIX) {
        let decoder = zstd::decoder(BufReader::new(file)).map_err(|e| format!("the tarball cannot be read: {e}"))?;
        unpack_tar(decoder, into, limit, &|_| true)
    } else {
        unpack_tar(GzDecoder::new(file), into, limit, &|_| true)
    }
}

/// A reader wrapper that bounds total decoded bytes, caps per-step reads
/// (so tar extension headers cannot buffer unboundedly in RAM), and tracks
/// trailing zero bytes so truncated tar archives are caught even at 512-byte
/// boundaries.
struct TarStream<R> {
    inner: R,
    limit: u64,
    step_remaining: Rc<Cell<u64>>,
    bytes_read: u64,
    tail_zero_bytes: u64,
}

impl<R> TarStream<R> {
    fn new(inner: R, limit: u64, step_remaining: Rc<Cell<u64>>) -> Self {
        Self {
            inner,
            limit,
            step_remaining,
            bytes_read: 0,
            tail_zero_bytes: 0,
        }
    }
}

impl<R: Read> Read for TarStream<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let step = self.step_remaining.get();
        if step == 0 {
            let mut probe = [0u8; 1];
            if self.inner.read(&mut probe)? == 0 {
                return Ok(0);
            }
            return Err(io::Error::other(
                "the tarball's header metadata exceeds the allowed limit, so it is refused",
            ));
        }
        let max_len = (buf.len() as u64).min(step) as usize;
        let n = self.inner.read(&mut buf[..max_len])?;
        if n == 0 {
            return Ok(0);
        }
        self.step_remaining.set(step - n as u64);
        self.bytes_read = self.bytes_read.saturating_add(n as u64);
        if self.bytes_read > self.limit {
            return Err(io::Error::other(format!(
                "the tarball decodes to more than {} bytes, so it is refused",
                self.limit
            )));
        }
        let slice = &buf[..n];
        match slice.iter().rposition(|&b| b != 0) {
            Some(pos) => self.tail_zero_bytes = (n - 1 - pos) as u64,
            None => self.tail_zero_bytes = self.tail_zero_bytes.saturating_add(n as u64),
        }
        Ok(n)
    }
}

/// Unpacks the tar archive `tar` reads into `into`, as `unpack` does,
/// passing over each entry whose path, with no `./` before it, `keep`
/// refuses, and what is under it.
pub(crate) fn unpack_tar(tar: impl Read, into: &Path, limit: u64, keep: &dyn Fn(&Path) -> bool) -> Result<(), String> {
    unpack_tar_with_limits(tar, into, limit, MAX_ENTRIES, METADATA_LIMIT, HEADER_BUDGET, keep)
}

fn unpack_tar_with_limits(
    tar: impl Read,
    into: &Path,
    limit: u64,
    max_entries: usize,
    metadata_limit: u64,
    header_budget: u64,
    keep: &dyn Fn(&Path) -> bool,
) -> Result<(), String> {
    let mut total: u64 = 0;
    let mut entry_count: usize = 0;
    let mut last_entry_end: u64 = 0;
    std::fs::create_dir_all(into).map_err(|e| format!("cannot make {}: {e}", into.display()))?;
    let step_remaining = Rc::new(Cell::new(header_budget));
    let stream = TarStream::new(tar, limit.saturating_add(metadata_limit), Rc::clone(&step_remaining));
    let mut archive = Archive::new(stream);
    {
        let entries = archive
            .entries()
            .map_err(|e| format!("the tarball cannot be read: {e}"))?;
        for entry in entries {
            let mut entry = entry.map_err(|e| format!("the tarball cannot be read: {e}"))?;
            entry_count += 1;
            if entry_count > max_entries {
                return Err(format!(
                    "the tarball holds more than {max_entries} entries, so it is refused"
                ));
            }
            let size = entry.size();
            // Count every entry before filtering so excluded paths (like etc/) cannot hide a decompression bomb.
            total = total.saturating_add(size);
            if total > limit {
                return Err(format!(
                    "the tarball unpacks to more than {limit} bytes, so it is refused"
                ));
            }
            let padded = size.saturating_add(511) & !511;
            last_entry_end = last_entry_end.max(entry.raw_file_position().saturating_add(padded));

            let entry_type = entry.header().entry_type();
            match entry_type {
                EntryType::XGlobalHeader | EntryType::XHeader | EntryType::GNULongName | EntryType::GNULongLink => {
                    step_remaining.set(padded.saturating_add(header_budget));
                    continue;
                }
                EntryType::Regular | EntryType::Directory | EntryType::Symlink | EntryType::Link => {}
                other => {
                    let shown = entry
                        .path()
                        .map_or_else(|_| "<invalid>".into(), |p| p.display().to_string());
                    return Err(format!(
                        "the tarball's entry {shown} is a {other:?}, which is not unpacked"
                    ));
                }
            }

            let path = entry
                .path()
                .map_err(|e| format!("the tarball cannot be read: {e}"))?
                .into_owned();
            let plain = check_archive_path(&path, "the tarball's entry")?;
            if !keep(&plain) {
                step_remaining.set(padded.saturating_add(header_budget));
                continue;
            }
            let shown = path.display().to_string();
            match entry_type {
                EntryType::Directory => {
                    // Ignore tarball dir mode and use 0755 so contents can always be written and later removed.
                    make_folder(into, &plain).map_err(|e| format!("cannot unpack {shown}: {e}"))?;
                    step_remaining.set(header_budget);
                }
                EntryType::Regular => {
                    let (parent, name) = split_parent_name(&plain, &shown)?;
                    let dir =
                        crate::beneath::ensure_dir(into, parent).map_err(|e| format!("cannot unpack {shown}: {e}"))?;
                    let mode = entry
                        .header()
                        .mode()
                        .map_err(|e| format!("cannot unpack {shown}: {e}"))?;
                    let mut file = dir
                        .create_file(name)
                        .map_err(|e| format!("cannot unpack {shown}: {e}"))?;
                    step_remaining.set(padded);
                    let written = io::copy(&mut entry, &mut file).map_err(|e| format!("cannot unpack {shown}: {e}"))?;
                    if written != size {
                        return Err(format!("the tarball's entry {shown} ended partway through"));
                    }
                    crate::beneath::Dir::finish_file_mode(&file, mode, &shown)
                        .map_err(|e| format!("cannot unpack {shown}: {e}"))?;
                    step_remaining.set(step_remaining.get().saturating_add(header_budget));
                }
                EntryType::Symlink => {
                    let (parent, name) = split_parent_name(&plain, &shown)?;
                    let target = entry
                        .link_name()
                        .map_err(|e| format!("the tarball cannot be read: {e}"))?
                        .ok_or_else(|| format!("the tarball's link {shown} names no target"))?
                        .into_owned();
                    if target.as_os_str().is_empty() {
                        return Err(format!("the tarball's link {shown} names no target"));
                    }
                    let dir =
                        crate::beneath::ensure_dir(into, parent).map_err(|e| format!("cannot unpack {shown}: {e}"))?;
                    dir.create_symlink(name, &target)
                        .map_err(|e| format!("cannot unpack {shown}: {e}"))?;
                    step_remaining.set(header_budget);
                }
                EntryType::Link => {
                    let (parent, name) = split_parent_name(&plain, &shown)?;
                    let target = entry
                        .link_name()
                        .map_err(|e| format!("the tarball cannot be read: {e}"))?
                        .ok_or_else(|| format!("the tarball's hard link {shown} names no target"))?
                        .into_owned();
                    let target_shown = target.display().to_string();
                    let plain_target = check_archive_path(&target, "the tarball's hard-link target")?;
                    if !keep(&plain_target) {
                        return Err(format!(
                            "the tarball's hard link {shown} points at excluded path {target_shown}"
                        ));
                    }
                    let (target_parent, target_name) = split_parent_name(&plain_target, &target_shown)?;
                    let target_dir = crate::beneath::dir(into, target_parent, false)
                        .map_err(|e| format!("cannot unpack {shown}: {e}"))?
                        .ok_or_else(|| format!("the tarball's hard link {shown} points at missing {target_shown}"))?;
                    let dir =
                        crate::beneath::ensure_dir(into, parent).map_err(|e| format!("cannot unpack {shown}: {e}"))?;
                    dir.hard_link(name, &target_dir, target_name)
                        .map_err(|e| format!("cannot unpack {shown}: {e}"))?;
                    step_remaining.set(header_budget);
                }
                _ => unreachable!(),
            }
        }
    }
    // Drain trailing zero blocks and stream footer to catch truncated or corrupt streams.
    step_remaining.set(header_budget);
    let mut stream = archive.into_inner();
    io::copy(&mut stream, &mut io::sink()).map_err(|e| format!("the tarball cannot be read: {e}"))?;
    if stream.bytes_read == 0
        || !stream.bytes_read.is_multiple_of(512)
        || stream.bytes_read < last_entry_end.saturating_add(512)
        || stream.tail_zero_bytes < 512
    {
        return Err("the tarball ends partway through without an end-of-archive marker".into());
    }
    Ok(())
}

/// Validates that `path` stays inside the app's folder and does not touch the
/// install record, returning its normalized relative path without `.` segments.
fn check_archive_path(path: &Path, label: &str) -> Result<PathBuf, String> {
    let shown = path.display().to_string();
    let inside = path
        .components()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
    if !inside {
        return Err(format!("{label} {shown} would land outside the app's folder"));
    }
    if path.components().find(|c| matches!(c, Component::Normal(_))) == Some(Component::Normal(INSTALL_RECORD.as_ref()))
    {
        return Err(format!(
            "the tarball holds {INSTALL_RECORD}, the name crowbar vendor-apps keeps for itself"
        ));
    }
    Ok(path
        .components()
        .filter(|c| matches!(c, Component::Normal(_)))
        .collect())
}

fn split_parent_name<'a>(plain: &'a Path, shown: &str) -> Result<(&'a Path, &'a std::ffi::OsStr), String> {
    let name = plain
        .file_name()
        .ok_or_else(|| format!("the tarball's entry {shown} has no file name"))?;
    let parent = plain.parent().unwrap_or_else(|| Path::new(""));
    Ok((parent, name))
}

/// The folder `plain` inside `into`, made if missing, with mode 0755. Each
/// part is opened with no link followed, so a link the tarball made on the
/// way is refused, and nothing outside the app's folder is made or changed.
fn make_folder(into: &Path, plain: &Path) -> Result<(), String> {
    let folder = crate::beneath::ensure_dir(into, plain)?;
    folder.set_mode(0o755)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use proptest::prelude::*;
    use std::os::unix::fs::PermissionsExt;
    use tempfile::TempDir;

    const GZIP: &str = "app.tar.gz";

    /// A tarball holding each `(path, mode, contents)`.
    pub(crate) fn tarball(files: &[(&str, u32, &[u8])]) -> Vec<u8> {
        let mut builder = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        for (path, mode, contents) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(contents.len() as u64);
            header.set_mode(*mode);
            header.set_entry_type(EntryType::Regular);
            builder.append_data(&mut header, path, *contents).unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap()
    }

    fn zstd(bytes: &[u8]) -> Vec<u8> {
        ruzstd::encoding::compress_to_vec(bytes, ruzstd::encoding::CompressionLevel::Fastest)
    }

    fn gzip(bytes: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap()
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(48))]
        #[test]
        fn a_tarball_unpacks_to_the_same_files_whichever_way_it_is_compressed_and_never_when_cut_short(
            files in prop::collection::btree_map(
                "[a-z]{1,8}(/[a-z]{1,8}){0,2}\\.f",
                prop::collection::vec(prop_oneof![Just(0u8), any::<u8>()], 0..3000),
                1..5,
            ),
            cut in any::<prop::sample::Index>(),
        ) {
            let mut builder = tar::Builder::new(Vec::new());
            for (path, contents) in &files {
                let mut header = tar::Header::new_gnu();
                header.set_size(contents.len() as u64);
                header.set_mode(0o644);
                builder.append_data(&mut header, path, &contents[..]).unwrap();
            }
            let tar = builder.into_inner().unwrap();
            let total: u64 = files.values().map(|contents| contents.len() as u64).sum();
            let (start, end) = tar.split_at(tar.len() / 2);
            let two_frames = [zstd(start), zstd(end)].concat();
            for (asset, packed) in [
                ("app.tar.gz", gzip(&tar)),
                ("app.tar.zst", zstd(&tar)),
                ("app.tar.zst", two_frames),
            ] {
                let dir = TempDir::new().unwrap();
                let download = dir.path().join("download");
                std::fs::write(&download, &packed).unwrap();
                let into = dir.path().join("app");
                unpack_at_most(&download, asset, &into, total).unwrap();
                for (path, contents) in &files {
                    prop_assert_eq!(&std::fs::read(into.join(path)).unwrap(), contents);
                }
                if total > 0 {
                    let error = unpack_at_most(&download, asset, &dir.path().join("over"), total - 1).unwrap_err();
                    prop_assert!(error.contains("so it is refused"), "{}", error);
                }
                std::fs::write(&download, &packed[..cut.index(packed.len())]).unwrap();
                prop_assert!(unpack(&download, asset, &dir.path().join("cut")).is_err(), "{}", asset);
            }
        }
    }

    #[test]
    fn a_tarball_compressed_the_other_way_than_its_name_says_is_refused() {
        let dir = TempDir::new().unwrap();
        let download = dir.path().join("download");
        std::fs::write(&download, tarball(&[("a", 0o644, b"a")])).unwrap();
        let error = unpack(&download, "app.tar.zst", &dir.path().join("app")).unwrap_err();
        assert!(error.contains("not compressed with zstd"), "{error}");
    }

    #[test]
    fn a_tarball_unpacks_with_its_programs_runnable() {
        let dir = TempDir::new().unwrap();
        let download = dir.path().join("download");
        std::fs::write(
            &download,
            tarball(&[("codex-x", 0o4755, b"#!/bin/sh\n"), ("doc/README", 0o644, b"hi")]),
        )
        .unwrap();
        let into = dir.path().join("app");
        unpack(&download, GZIP, &into).unwrap();
        let mode = std::fs::metadata(into.join("codex-x")).unwrap().permissions().mode();
        assert_eq!(mode & 0o7777, 0o755, "no setuid from a vendor's tarball");
        assert_eq!(std::fs::read(into.join("doc/README")).unwrap(), b"hi");
    }

    #[test]
    fn an_entry_outside_the_folder_or_the_record_s_name_is_refused() {
        let dir = TempDir::new().unwrap();
        let download = dir.path().join("download");
        // tar::Builder refuses to write `..`, so the name goes in raw.
        let mut header = tar::Header::new_gnu();
        header.as_gnu_mut().unwrap().name[..9].copy_from_slice(b"../escape");
        header.set_size(1);
        header.set_mode(0o644);
        header.set_entry_type(EntryType::Regular);
        header.set_cksum();
        let mut builder = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        builder.append(&header, &b"x"[..]).unwrap();
        std::fs::write(&download, builder.into_inner().unwrap().finish().unwrap()).unwrap();
        let error = unpack(&download, GZIP, &dir.path().join("app")).unwrap_err();
        assert!(error.contains("outside the app's folder"), "{error}");
        assert!(!dir.path().join("escape").exists());

        std::fs::write(&download, tarball(&[(INSTALL_RECORD, 0o644, b"{}")])).unwrap();
        assert!(
            unpack(&download, GZIP, &dir.path().join("app2"))
                .unwrap_err()
                .contains("keeps for itself")
        );
    }

    #[test]
    fn a_size_a_pax_header_gives_counts_against_the_limit() {
        let dir = TempDir::new().unwrap();
        let download = dir.path().join("download");
        let mut builder = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        builder.append_pax_extensions([("size", &b"2000"[..])]).unwrap();
        let mut header = tar::Header::new_gnu();
        header.set_size(0);
        header.set_mode(0o644);
        header.set_entry_type(EntryType::Regular);
        header.set_path("big").unwrap();
        header.set_cksum();
        builder.append(&header, &[3u8; 2000][..]).unwrap();
        std::fs::write(&download, builder.into_inner().unwrap().finish().unwrap()).unwrap();
        let error = unpack_at_most(&download, GZIP, &dir.path().join("app"), 1000).unwrap_err();
        assert!(error.contains("more than 1000 bytes"), "{error}");
        assert!(!dir.path().join("app/big").exists());
        unpack_at_most(&download, GZIP, &dir.path().join("app2"), 2000).unwrap();
        assert_eq!(std::fs::read(dir.path().join("app2/big")).unwrap().len(), 2000);
    }

    /// A tarball with the folder `ro` at 0555, before or after a file in it.
    fn read_only_folder(folder_first: bool) -> Vec<u8> {
        let mut builder = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        let mut folder = tar::Header::new_gnu();
        folder.set_size(0);
        folder.set_mode(0o555);
        folder.set_entry_type(EntryType::Directory);
        let mut file = tar::Header::new_gnu();
        file.set_size(2);
        file.set_mode(0o644);
        file.set_entry_type(EntryType::Regular);
        if folder_first {
            builder.append_data(&mut folder, "ro", &[][..]).unwrap();
        }
        builder.append_data(&mut file, "ro/file", &b"hi"[..]).unwrap();
        if !folder_first {
            builder.append_data(&mut folder, "ro", &[][..]).unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn a_folder_the_tarball_makes_read_only_can_be_written_in_and_removed() {
        for folder_first in [true, false] {
            let dir = TempDir::new().unwrap();
            let download = dir.path().join("download");
            std::fs::write(&download, read_only_folder(folder_first)).unwrap();
            let into = dir.path().join("app");
            unpack(&download, GZIP, &into).unwrap();
            let mode = std::fs::metadata(into.join("ro")).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o755, "folder first: {folder_first}");
            assert_eq!(std::fs::read(into.join("ro/file")).unwrap(), b"hi");
            std::fs::remove_dir_all(&into).unwrap();
        }
    }

    #[test]
    fn a_folder_entry_through_a_link_the_tarball_made_is_refused_and_nothing_outside_changed() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new().unwrap();
        let victim = dir.path().join("victim");
        std::fs::create_dir_all(&victim).unwrap();
        std::fs::set_permissions(&victim, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut builder = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        let mut link = tar::Header::new_gnu();
        link.set_size(0);
        link.set_mode(0o777);
        link.set_entry_type(EntryType::Symlink);
        builder.append_link(&mut link, "escape", &victim).unwrap();
        for folder in ["escape", "escape/created_outside"] {
            let mut header = tar::Header::new_gnu();
            header.set_size(0);
            header.set_mode(0o755);
            header.set_entry_type(EntryType::Directory);
            builder.append_data(&mut header, folder, &[][..]).unwrap();
        }
        let download = dir.path().join("download");
        std::fs::write(&download, builder.into_inner().unwrap().finish().unwrap()).unwrap();
        let error = unpack(&download, GZIP, &dir.path().join("app")).unwrap_err();
        assert!(error.contains("is a symbolic link"), "{error}");
        let mode = std::fs::metadata(&victim).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        assert_eq!(std::fs::read_dir(&victim).unwrap().count(), 0);
    }

    #[test]
    fn a_tarball_that_unpacks_to_more_than_the_limit_is_refused() {
        let dir = TempDir::new().unwrap();
        let download = dir.path().join("download");
        std::fs::write(&download, tarball(&[("a", 0o644, &[1; 600]), ("b", 0o644, &[2; 600])])).unwrap();
        let error = unpack_at_most(&download, GZIP, &dir.path().join("app"), 1000).unwrap_err();
        assert!(error.contains("more than 1000 bytes"), "{error}");
        assert!(!dir.path().join("app/b").exists());
        unpack_at_most(&download, GZIP, &dir.path().join("app2"), 1200).unwrap();
    }

    #[test]
    fn a_release_of_several_gib_is_unpacked_and_one_over_16_gib_is_refused() {
        let dir = TempDir::new().unwrap();
        let entry_of = |size: u64| {
            let mut header = tar::Header::new_gnu();
            header.set_size(size);
            header.set_mode(0o644);
            header.set_path("model").unwrap();
            header.set_cksum();
            unpack_tar(&header.as_bytes()[..], &dir.path().join("app"), UNPACKED_LIMIT, &|_| {
                true
            })
            .unwrap_err()
        };
        assert!(entry_of(16 << 30).contains("ended partway"), "{}", entry_of(16 << 30));
        assert!(entry_of((16 << 30) + 1).contains("so it is refused"));
    }

    #[test]
    fn a_file_that_is_not_a_tarball_is_refused() {
        let dir = TempDir::new().unwrap();
        let download = dir.path().join("download");
        std::fs::write(&download, b"not a tarball").unwrap();
        assert!(unpack(&download, GZIP, &dir.path().join("app")).is_err());
    }

    #[test]
    fn in_tree_symlinks_cannot_bypass_record_or_excluded_paths() {
        let dir = TempDir::new().unwrap();
        let mut builder = tar::Builder::new(Vec::new());
        let mut link = tar::Header::new_gnu();
        link.set_size(0);
        link.set_mode(0o777);
        link.set_entry_type(EntryType::Symlink);
        builder.append_link(&mut link, "alias", ".").unwrap();
        let mut file = tar::Header::new_gnu();
        file.set_size(2);
        file.set_mode(0o644);
        file.set_entry_type(EntryType::Regular);
        builder
            .append_data(&mut file, format!("alias/{INSTALL_RECORD}"), &b"{}"[..])
            .unwrap();
        let raw = builder.into_inner().unwrap();
        let into = dir.path().join("app1");
        let err = unpack_tar(raw.as_slice(), &into, UNPACKED_LIMIT, &|_| true).unwrap_err();
        assert!(err.contains("is a symbolic link"), "{err}");
        assert!(!into.join(INSTALL_RECORD).exists());

        let mut builder = tar::Builder::new(Vec::new());
        let mut link = tar::Header::new_gnu();
        link.set_size(0);
        link.set_mode(0o777);
        link.set_entry_type(EntryType::Symlink);
        builder.append_link(&mut link, "alias", "etc").unwrap();
        let mut file = tar::Header::new_gnu();
        file.set_size(2);
        file.set_mode(0o644);
        file.set_entry_type(EntryType::Regular);
        builder.append_data(&mut file, "alias/job", &b"hi"[..]).unwrap();
        let raw = builder.into_inner().unwrap();
        let into = dir.path().join("app2");
        let err = unpack_tar(raw.as_slice(), &into, UNPACKED_LIMIT, &|p| !p.starts_with("etc")).unwrap_err();
        assert!(err.contains("is a symbolic link"), "{err}");
        assert!(!into.join("etc").exists());
    }

    #[test]
    fn internal_hard_link_works_and_excluded_hard_link_is_refused() {
        let dir = TempDir::new().unwrap();
        let mut builder = tar::Builder::new(Vec::new());
        let mut file = tar::Header::new_gnu();
        file.set_size(5);
        file.set_mode(0o755);
        file.set_entry_type(EntryType::Regular);
        builder.append_data(&mut file, "bin/a", &b"hello"[..]).unwrap();
        let mut hlink = tar::Header::new_gnu();
        hlink.set_size(0);
        hlink.set_mode(0o755);
        hlink.set_entry_type(EntryType::Link);
        builder.append_link(&mut hlink, "bin/b", "bin/a").unwrap();
        let raw = builder.into_inner().unwrap();
        let into = dir.path().join("app1");
        unpack_tar(raw.as_slice(), &into, UNPACKED_LIMIT, &|_| true).unwrap();
        assert_eq!(std::fs::read(into.join("bin/b")).unwrap(), b"hello");

        let mut builder = tar::Builder::new(Vec::new());
        let mut hlink = tar::Header::new_gnu();
        hlink.set_size(0);
        hlink.set_mode(0o644);
        hlink.set_entry_type(EntryType::Link);
        builder.append_link(&mut hlink, "bin/escape", "etc/passwd").unwrap();
        let raw = builder.into_inner().unwrap();
        let err = unpack_tar(raw.as_slice(), &dir.path().join("app2"), UNPACKED_LIMIT, &|p| {
            !p.starts_with("etc")
        })
        .unwrap_err();
        assert!(err.contains("excluded path"), "{err}");
    }

    #[test]
    fn entry_count_limit_and_truncated_tar_are_refused() {
        let dir = TempDir::new().unwrap();
        let mut builder = tar::Builder::new(Vec::new());
        for i in 0..6 {
            let mut h = tar::Header::new_gnu();
            h.set_size(0);
            h.set_mode(0o644);
            h.set_entry_type(EntryType::Regular);
            builder.append_data(&mut h, format!("f{i}"), &[][..]).unwrap();
        }
        let raw = builder.into_inner().unwrap();
        let err = unpack_tar_with_limits(
            raw.as_slice(),
            &dir.path().join("many"),
            1024,
            5,
            65536,
            HEADER_BUDGET,
            &|_| true,
        )
        .unwrap_err();
        assert!(err.contains("more than 5 entries"), "{err}");

        let mut builder = tar::Builder::new(Vec::new());
        let mut h = tar::Header::new_gnu();
        h.set_size(4);
        h.set_mode(0o644);
        h.set_entry_type(EntryType::Regular);
        builder.append_data(&mut h, "a", &b"1234"[..]).unwrap();
        let mut raw = builder.into_inner().unwrap();
        raw.truncate(1024); // 512-byte header + 512-byte data block, omitting the zero trailer.
        let err = unpack_tar(raw.as_slice(), &dir.path().join("trunc"), 1024, &|_| true).unwrap_err();
        assert!(err.contains("end-of-archive marker"), "{err}");
    }

    #[test]
    fn oversized_pax_metadata_is_refused_and_staging_symlinks_preserve_sibling_files() {
        let dir = TempDir::new().unwrap();
        let mut builder = tar::Builder::new(Vec::new());
        let big_comment = vec![b'x'; 8192];
        builder
            .append_pax_extensions([("comment", big_comment.as_slice())])
            .unwrap();
        let mut h = tar::Header::new_gnu();
        h.set_size(2);
        h.set_mode(0o644);
        h.set_entry_type(EntryType::Regular);
        builder.append_data(&mut h, "a", &b"hi"[..]).unwrap();
        let raw = builder.into_inner().unwrap();
        let err = unpack_tar_with_limits(
            raw.as_slice(),
            &dir.path().join("pax"),
            UNPACKED_LIMIT,
            MAX_ENTRIES,
            METADATA_LIMIT,
            4096,
            &|_| true,
        )
        .unwrap_err();
        assert!(err.contains("header metadata exceeds"), "{err}");

        let mut builder = tar::Builder::new(Vec::new());
        let mut sibling = tar::Header::new_gnu();
        sibling.set_size(4);
        sibling.set_mode(0o644);
        sibling.set_entry_type(EntryType::Regular);
        builder
            .append_data(&mut sibling, ".foo.crowbar-install", &b"keep"[..])
            .unwrap();
        let mut sym = tar::Header::new_gnu();
        sym.set_size(0);
        sym.set_mode(0o777);
        sym.set_entry_type(EntryType::Symlink);
        builder.append_link(&mut sym, "foo", "target").unwrap();
        let mut file = tar::Header::new_gnu();
        file.set_size(2);
        file.set_mode(0o644);
        file.set_entry_type(EntryType::Regular);
        builder.append_data(&mut file, "a", &b"ok"[..]).unwrap();
        let mut self_hl = tar::Header::new_gnu();
        self_hl.set_size(0);
        self_hl.set_mode(0o644);
        self_hl.set_entry_type(EntryType::Link);
        builder.append_link(&mut self_hl, "a", "a").unwrap();
        let raw = builder.into_inner().unwrap();
        let into = dir.path().join("preserve");
        unpack_tar(raw.as_slice(), &into, UNPACKED_LIMIT, &|_| true).unwrap();
        assert_eq!(std::fs::read(into.join(".foo.crowbar-install")).unwrap(), b"keep");
        assert_eq!(std::fs::read_link(into.join("foo")).unwrap(), Path::new("target"));
        assert_eq!(std::fs::read(into.join("a")).unwrap(), b"ok");
    }
}
