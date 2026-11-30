//! A tar archive compressed with gzip, unpacked as the person. Every entry
//! must stay inside the app's folder, and none may be a device or a pipe.

use std::fs::File;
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
    let mut total: u64 = 0;
    let file = File::open(download).map_err(|e| format!("cannot open {}: {e}", download.display()))?;
    std::fs::create_dir_all(into).map_err(|e| format!("cannot make {}: {e}", into.display()))?;
    let mut archive = Archive::new(GzDecoder::new(file));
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
        total = total.saturating_add(entry.header().size().unwrap_or(u64::MAX));
        if total > limit {
            return Err(format!(
                "the tarball unpacks to more than {limit} bytes, so it is refused"
            ));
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
