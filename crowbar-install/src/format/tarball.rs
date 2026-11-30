//! A tar archive compressed with gzip, unpacked as the person. Every entry
//! must stay inside the app's folder, and none may be a device or a pipe.

use std::fs::File;
use std::io::Read;
use std::path::{Component, Path};

use flate2::read::GzDecoder;
use tar::{Archive, EntryType};

use crate::store::RECORD;

/// The most a tarball may unpack to: far more than any app's release.
pub const UNPACKED_LIMIT: u64 = 4 << 30;

pub fn unpack(download: &Path, into: &Path) -> Result<(), String> {
    unpack_at_most(download, into, UNPACKED_LIMIT)
}

/// As `unpack`, refusing a tarball whose files hold more than `limit`
/// bytes in all, before the file that would pass it is written.
fn unpack_at_most(download: &Path, into: &Path, limit: u64) -> Result<(), String> {
    let file = File::open(download).map_err(|e| format!("cannot open {}: {e}", download.display()))?;
    unpack_tar(GzDecoder::new(file), into, limit, &|_| true)
}

/// Unpacks the tar archive `tar` reads into `into`, as `unpack` does,
/// passing over each entry whose path, with no `./` before it, `keep`
/// refuses, and what is under it.
pub fn unpack_tar(tar: impl Read, into: &Path, limit: u64, keep: &dyn Fn(&Path) -> bool) -> Result<(), String> {
    let mut total: u64 = 0;
    std::fs::create_dir_all(into).map_err(|e| format!("cannot make {}: {e}", into.display()))?;
    let mut archive = Archive::new(tar);
    archive.set_preserve_permissions(false);
    archive.set_unpack_xattrs(false);
    let entries = archive
        .entries()
        .map_err(|e| format!("the tarball cannot be read: {e}"))?;
    for entry in entries {
        let mut entry = entry.map_err(|e| format!("the tarball cannot be read: {e}"))?;
        let path = entry
            .path()
            .map_err(|e| format!("the tarball cannot be read: {e}"))?
            .into_owned();
        let shown = path.display().to_string();
        let inside = path
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
        if !inside {
            return Err(format!(
                "the tarball's entry {shown} would land outside the app's folder"
            ));
        }
        if path.components().find(|c| matches!(c, Component::Normal(_))) == Some(Component::Normal(RECORD.as_ref())) {
            return Err(format!(
                "the tarball holds {RECORD}, the name crowbar-install keeps for itself"
            ));
        }
        let plain: std::path::PathBuf = path
            .components()
            .filter(|c| matches!(c, Component::Normal(_)))
            .collect();
        if !keep(&plain) {
            continue;
        }
        match entry.header().entry_type() {
            EntryType::Regular | EntryType::Directory | EntryType::Symlink | EntryType::Link => {}
            EntryType::XGlobalHeader | EntryType::XHeader | EntryType::GNULongName | EntryType::GNULongLink => {
                continue;
            }
            other => {
                return Err(format!(
                    "the tarball's entry {shown} is a {other:?}, which is not unpacked"
                ));
            }
        }
        // The size the entry unpacks to, which a PAX header may give in
        // place of the one in the entry's own header.
        total = total.saturating_add(entry.size());
        if total > limit {
            return Err(format!(
                "the tarball unpacks to more than {limit} bytes, so it is refused"
            ));
        }
        if entry.header().entry_type() == EntryType::Directory {
            // Made with owner rwx whatever mode the tarball gives, so what
            // goes in it can be written, and it can be removed again.
            make_folder(into, &path).map_err(|e| format!("cannot unpack {shown}: {e}"))?;
            continue;
        }
        let unpacked = entry
            .unpack_in(into)
            .map_err(|e| format!("cannot unpack {shown}: {e}"))?;
        if !unpacked {
            return Err(format!(
                "the tarball's entry {shown} would land outside the app's folder"
            ));
        }
    }
    Ok(())
}

/// The folder `path` inside `into`, made if missing, with mode 0755. Each
/// part is opened with no link followed, so a link the tarball made on the
/// way is refused, and nothing outside the app's folder is made or changed.
fn make_folder(into: &Path, path: &Path) -> Result<(), String> {
    let plain: std::path::PathBuf = path
        .components()
        .filter(|c| matches!(c, Component::Normal(_)))
        .collect();
    let folder = crate::beneath::dir(into, &plain, true)?.expect("made when missing");
    folder.set_mode(0o755)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::testdir::TestDir;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use std::os::unix::fs::PermissionsExt;

    /// A tarball holding each `(path, mode, contents)`.
    pub fn tarball(files: &[(&str, u32, &[u8])]) -> Vec<u8> {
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

    #[test]
    fn a_tarball_unpacks_with_its_programs_runnable() {
        let dir = TestDir::new();
        let download = dir.path().join("download");
        std::fs::write(
            &download,
            tarball(&[("codex-x", 0o4755, b"#!/bin/sh\n"), ("doc/README", 0o644, b"hi")]),
        )
        .unwrap();
        let into = dir.path().join("app");
        unpack(&download, &into).unwrap();
        let mode = std::fs::metadata(into.join("codex-x")).unwrap().permissions().mode();
        assert_eq!(mode & 0o7777, 0o755, "no setuid from a vendor's tarball");
        assert_eq!(std::fs::read(into.join("doc/README")).unwrap(), b"hi");
    }

    #[test]
    fn an_entry_outside_the_folder_or_the_record_s_name_is_refused() {
        let dir = TestDir::new();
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
        let error = unpack(&download, &dir.path().join("app")).unwrap_err();
        assert!(error.contains("outside the app's folder"), "{error}");
        assert!(!dir.path().join("escape").exists());

        std::fs::write(&download, tarball(&[(RECORD, 0o644, b"{}")])).unwrap();
        assert!(
            unpack(&download, &dir.path().join("app2"))
                .unwrap_err()
                .contains("keeps for itself")
        );
    }

    #[test]
    fn a_size_a_pax_header_gives_counts_against_the_limit() {
        let dir = TestDir::new();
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
        let error = unpack_at_most(&download, &dir.path().join("app"), 1000).unwrap_err();
        assert!(error.contains("more than 1000 bytes"), "{error}");
        assert!(!dir.path().join("app/big").exists());
        unpack_at_most(&download, &dir.path().join("app2"), 2000).unwrap();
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
            let dir = TestDir::new();
            let download = dir.path().join("download");
            std::fs::write(&download, read_only_folder(folder_first)).unwrap();
            let into = dir.path().join("app");
            unpack(&download, &into).unwrap();
            let mode = std::fs::metadata(into.join("ro")).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o755, "folder first: {folder_first}");
            assert_eq!(std::fs::read(into.join("ro/file")).unwrap(), b"hi");
            std::fs::remove_dir_all(&into).unwrap();
        }
    }

    #[test]
    fn a_folder_entry_through_a_link_the_tarball_made_is_refused_and_nothing_outside_changed() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDir::new();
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
        let error = unpack(&download, &dir.path().join("app")).unwrap_err();
        assert!(error.contains("is a symbolic link"), "{error}");
        let mode = std::fs::metadata(&victim).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        assert_eq!(std::fs::read_dir(&victim).unwrap().count(), 0);
    }

    #[test]
    fn a_tarball_that_unpacks_to_more_than_the_limit_is_refused() {
        let dir = TestDir::new();
        let download = dir.path().join("download");
        std::fs::write(&download, tarball(&[("a", 0o644, &[1; 600]), ("b", 0o644, &[2; 600])])).unwrap();
        let error = unpack_at_most(&download, &dir.path().join("app"), 1000).unwrap_err();
        assert!(error.contains("more than 1000 bytes"), "{error}");
        assert!(!dir.path().join("app/b").exists());
        unpack_at_most(&download, &dir.path().join("app2"), 1200).unwrap();
    }

    #[test]
    fn a_file_that_is_not_a_tarball_is_refused() {
        let dir = TestDir::new();
        let download = dir.path().join("download");
        std::fs::write(&download, b"not a tarball").unwrap();
        assert!(unpack(&download, &dir.path().join("app")).is_err());
    }
}
