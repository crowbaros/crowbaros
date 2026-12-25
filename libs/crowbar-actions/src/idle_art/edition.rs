// SPDX-License-Identifier: MIT

use crowbar_fs::open_regular_beneath_nofollow;
use sha2::{Digest, Sha256};
use std::{
    fs::{File, Metadata},
    io::{self, Read},
    os::unix::fs::MetadataExt,
    path::Path,
    sync::Mutex,
};

pub const EDITION: &str = "/usr/local/lib/murmuration";
pub const PLAYER: &str = "fjord";
pub const PACK: &str = "Fjord.pack";
const PINS: &str = "pair.sha256";
const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_PACK_BYTES: u64 = 96 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    device: u64,
    inode: u64,
    size: u64,
    changed: (i64, i64),
    modified: (i64, i64),
}

impl From<&Metadata> for Stamp {
    fn from(meta: &Metadata) -> Self {
        Self {
            device: meta.dev(),
            inode: meta.ino(),
            size: meta.len(),
            changed: (meta.ctime(), meta.ctime_nsec()),
            modified: (meta.mtime(), meta.mtime_nsec()),
        }
    }
}

pub fn installed() -> bool {
    verify_pair(Path::new(EDITION), 0)
}

pub fn verify_pair(directory: &Path, owner: u32) -> bool {
    static VERIFIED: Mutex<Option<[Stamp; 3]>> = Mutex::new(None);
    let trusted = |meta: &Metadata| meta.uid() == owner && meta.mode() & 0o022 == 0;
    if !directory
        .symlink_metadata()
        .is_ok_and(|meta| meta.is_dir() && trusted(&meta) && meta.mode() & 1 != 0)
    {
        return false;
    }
    let open = |name: &str, limit, mode| {
        let (file, meta) = open_regular_beneath_nofollow(directory, Path::new(name), Some(limit)).ok()?;
        (trusted(&meta) && meta.len() > 0 && meta.mode() & mode == mode).then(|| (file, Stamp::from(&meta)))
    };
    let (Some((player, exe)), Some((pack, world)), Some((pins, record))) = (
        open(PLAYER, MAX_FILE_BYTES, 0o005),
        open(PACK, MAX_PACK_BYTES, 0o004),
        open(PINS, 256, 0o004),
    ) else {
        return false;
    };
    let stamps = [exe, world, record];
    let cached = || VERIFIED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if *cached() == Some(stamps) {
        return true;
    }
    let digest = |file: File, size| {
        let mut hash = Sha256::new();
        (io::copy(&mut file.take(size + 1), &mut hash).ok()? == size).then(|| hash.finalize())
    };
    let mut expected = Vec::new();
    if pins.take(257).read_to_end(&mut expected).is_err() {
        return false;
    }
    let (Some(binary), Some(assets)) = (digest(player, exe.size), digest(pack, world.size)) else {
        return false;
    };
    if expected != format!("{binary:x}  {PLAYER}\n{assets:x}  {PACK}\n").as_bytes()
        || ![PLAYER, PACK, PINS].into_iter().zip(stamps).all(|(name, stamp)| {
            directory
                .join(name)
                .symlink_metadata()
                .is_ok_and(|meta| Stamp::from(&meta) == stamp)
        })
    {
        return false;
    }
    *cached() = Some(stamps);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_clock::wait_for_a_later_time;
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn pins_permissions_and_replacements_are_checked_even_after_a_cache_hit() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let uid = root.metadata().unwrap().uid();
        let pins = format!(
            "{:x}  fjord\n{:x}  Fjord.pack\n",
            Sha256::digest(b"exe"),
            Sha256::digest(b"pack")
        );
        let files = [
            (PLAYER, "exe", 0o755),
            (PACK, "pack", 0o644),
            (PINS, pins.as_str(), 0o644),
        ];
        let mode = |file: &Path, mode| fs::set_permissions(file, fs::Permissions::from_mode(mode)).unwrap();
        mode(root, 0o755);
        for (name, good, access) in files {
            assert!(!verify_pair(root, uid));
            let file = root.join(name);
            fs::write(&file, good).unwrap();
            mode(&file, access);
        }
        assert!(verify_pair(root, uid));
        assert!(verify_pair(root, uid));
        assert!(!verify_pair(root, uid.wrapping_add(1)));
        mode(root, 0o775);
        assert!(!verify_pair(root, uid));
        mode(root, 0o755);
        for (name, good, access) in files {
            let file = root.join(name);
            wait_for_a_later_time(&file);
            fs::write(&file, "x".repeat(good.len())).unwrap();
            assert!(!verify_pair(root, uid));
            fs::write(&file, good).unwrap();
            assert!(verify_pair(root, uid));
            for wrong in [access | 0o020, access & !0o004, 0o600] {
                mode(&file, wrong);
                assert!(!verify_pair(root, uid));
            }
            mode(&file, access);
            assert!(verify_pair(root, uid));
            fs::rename(&file, root.join("other")).unwrap();
            symlink("other", &file).unwrap();
            assert!(!verify_pair(root, uid));
            fs::remove_file(&file).unwrap();
            fs::write(&file, "x".repeat(good.len())).unwrap();
            mode(&file, access);
            assert!(!verify_pair(root, uid));
            fs::rename(root.join("other"), &file).unwrap();
            assert!(verify_pair(root, uid));
        }
        mode(&root.join(PLAYER), 0o644);
        assert!(!verify_pair(root, uid));
        mode(&root.join(PLAYER), 0o755);
        wait_for_a_later_time(&root.join(PINS));
        for bad in [
            pins.trim_end().to_owned(),
            pins.replace('\n', "\r\n"),
            pins.to_uppercase(),
        ] {
            fs::write(root.join(PINS), bad).unwrap();
            assert!(!verify_pair(root, uid));
        }
        fs::write(root.join(PACK), []).unwrap();
        fs::write(
            root.join(PINS),
            pins.replace(
                &format!("{:x}", Sha256::digest(b"pack")),
                &format!("{:x}", Sha256::digest([])),
            ),
        )
        .unwrap();
        assert!(!verify_pair(root, uid));
        File::create(root.join(PACK))
            .unwrap()
            .set_len(MAX_PACK_BYTES + 1)
            .unwrap();
        assert!(!verify_pair(root, uid));
    }
}
