use crate::runtime_dir;
use crate::sys;
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Time-to-live for volatile capture PNG files written for harnesses without
/// native `prompt_capabilities.image`.
pub(super) const CAPTURE_TTL: Duration = Duration::from_secs(15 * 60);

/// One volatile capture file tracked for TTL expiry, thread cleanup, and exit cleanup.
pub(super) struct CaptureEntry {
    pub(super) runtime_root: PathBuf,
    pub(super) filename: String,
    pub(super) created_at: Instant,
}

/// Where the capture files of `runtime_root` are.
pub(super) fn captures_dir(runtime_root: &Path) -> PathBuf {
    runtime_root.join("crowbar-lever").join("captures")
}

fn volatile_capture_extension(mime_type: &str) -> &'static str {
    match mime_type {
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        _ => "png",
    }
}

pub(super) fn write_volatile_capture_bytes(
    runtime_root: &Path,
    thread_id: &str,
    mime_type: &str,
    bytes: &[u8],
) -> Option<(PathBuf, String)> {
    let uid = sys::current_uid();
    let caps_fd = runtime_dir::open_verified_lever_subdir(runtime_root, uid, "captures", true)?;
    let safe_tid: String = thread_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect();
    let ext = volatile_capture_extension(mime_type);
    let filename = format!("{safe_tid}-{}.{ext}", sys::random_hex(6));
    runtime_dir::create_private_file_at(caps_fd.as_fd(), &filename, bytes, false).ok()?;
    Some((captures_dir(runtime_root).join(&filename), filename))
}

pub(super) fn remove_volatile_capture_entry(entry: &CaptureEntry) {
    let uid = sys::current_uid();
    let Some(caps_fd) = runtime_dir::open_verified_lever_subdir(&entry.runtime_root, uid, "captures", false) else {
        return;
    };
    runtime_dir::unlink_at(caps_fd.as_fd(), &entry.filename);
}

/// Startup orphan sweep: removes any leftover `.png` files in this user's
/// verified volatile captures directory from a prior abruptly exited Lever.
pub fn sweep_stale_captures_dir() {
    if let Some(root) = runtime_dir::volatile_runtime_root(std::env::var_os("XDG_RUNTIME_DIR").as_deref()) {
        sweep_stale_captures_in(&root);
    }
}

fn sweep_stale_captures_in(runtime_root: &Path) {
    let uid = sys::current_uid();
    let Some(caps_fd) = runtime_dir::open_verified_lever_subdir(runtime_root, uid, "captures", false) else {
        return;
    };
    runtime_dir::sweep_regular_files_at(caps_fd.as_fd(), uid, |b| {
        b.ends_with(b".png") || b.ends_with(b".jpg") || b.ends_with(b".jpeg") || b.ends_with(b".webp")
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    #[test]
    fn volatile_capture_requires_absolute_xdg_runtime_dir_and_never_falls_back_to_tmp() {
        assert!(runtime_dir::volatile_runtime_root(None).is_none());
        assert!(runtime_dir::volatile_runtime_root(Some(OsStr::new(""))).is_none());
        assert!(runtime_dir::volatile_runtime_root(Some(OsStr::new("relative/runtime"))).is_none());
        assert_eq!(
            runtime_dir::volatile_runtime_root(Some(OsStr::new("/run/user/1000"))),
            Some(PathBuf::from("/run/user/1000"))
        );
    }

    #[test]
    fn volatile_capture_uses_verified_dirfd_refuses_symlinks_and_sweeps_orphans() {
        let uid = sys::current_uid();
        let base = std::env::temp_dir().join(format!("crowbar-lever-share-test-{}", sys::random_hex(6)));
        let rt = base.join("runtime");
        std::fs::create_dir_all(&rt).unwrap();

        let (path, filename) =
            write_volatile_capture_bytes(&rt, "t-cap", "image/png", b"\x89PNG").expect("write capture");
        let meta = std::fs::symlink_metadata(&path).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        assert_eq!(meta.uid(), uid);
        let dir_meta = std::fs::symlink_metadata(rt.join("crowbar-lever").join("captures")).unwrap();
        assert_eq!(dir_meta.permissions().mode() & 0o777, 0o700);

        remove_volatile_capture_entry(&CaptureEntry {
            runtime_root: rt.clone(),
            filename,
            created_at: Instant::now(),
        });
        assert!(!path.exists(), "dirfd unlinkat must remove capture file");

        let (orphan, _) = write_volatile_capture_bytes(&rt, "t-old", "image/png", b"\x89PNG").unwrap();
        let (orphan_jpg, _) = write_volatile_capture_bytes(&rt, "t-old-jpg", "image/jpeg", b"\xff\xd8\xff").unwrap();
        assert!(orphan.exists());
        assert!(orphan_jpg.exists());
        assert!(orphan_jpg.to_string_lossy().ends_with(".jpg"));
        sweep_stale_captures_in(&rt);
        assert!(!orphan.exists(), "startup sweep must remove orphaned PNG captures");
        assert!(!orphan_jpg.exists(), "startup sweep must remove orphaned JPEG captures");

        let sym_rt = base.join("sym-runtime");
        std::os::unix::fs::symlink(&rt, &sym_rt).unwrap();
        assert!(
            write_volatile_capture_bytes(&sym_rt, "t-sym", "image/png", b"\x89PNG").is_none(),
            "must refuse writing through a symlinked XDG_RUNTIME_DIR"
        );
        let sym_rt_slash = PathBuf::from(format!("{}/", sym_rt.display()));
        assert!(
            write_volatile_capture_bytes(&sym_rt_slash, "t-sym-slash", "image/png", b"\x89PNG").is_none(),
            "must refuse writing through a trailing-slash symlinked XDG_RUNTIME_DIR"
        );
        let sym_rt_dot = sym_rt.join(".");
        assert!(
            write_volatile_capture_bytes(&sym_rt_dot, "t-sym-dot", "image/png", b"\x89PNG").is_none(),
            "must refuse writing through a trailing `/.` symlinked XDG_RUNTIME_DIR"
        );

        let rt2 = base.join("runtime2");
        std::fs::create_dir_all(&rt2).unwrap();
        std::os::unix::fs::symlink(&rt, rt2.join("crowbar-lever")).unwrap();
        assert!(
            write_volatile_capture_bytes(&rt2, "t-sym2", "image/png", b"\x89PNG").is_none(),
            "must refuse writing through a symlinked crowbar-lever dir"
        );

        let _ = std::fs::remove_dir_all(&base);
    }
}
