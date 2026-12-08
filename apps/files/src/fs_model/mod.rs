// SPDX-License-Identifier: MIT
//! Filesystem browsing, metadata formatting, search, previews, Trash, and safe non-overwriting
//! file operations. Pure Rust with no GPUI dependency so every operation is unit-tested directly.

pub(crate) mod archive;
mod browse;
mod entry;
mod ops;
mod paths;
mod preview;
mod trash;

pub(crate) use browse::{
    drives, format_folder_preview, home_folders, read_directory, read_directory_cancellable, read_recents_cancellable,
    search_below_cancellable,
};
pub(crate) use entry::{
    Entry, SidebarEntry, SortField, SortOrder, format_inspector_date, format_item_count, format_permissions,
    format_short_date, format_size,
};
pub(crate) use ops::{
    copy_entry, create_folder, delete_permanently, duplicate_entry, item_identity, move_entry, rename_entry,
};
pub(crate) use paths::{
    breadcrumbs, display_path, expand_path, home_dir, miller_ancestors, normalize_path, rename_stem_end,
};
pub(crate) use preview::{
    ImageFingerprint, ImageProbeOutcome, ImageSizes, THUMBNAIL_BUDGET_PIXELS, fits_preview, images_to_release,
    probe_image_with_fingerprint, read_text_preview, thumbnail_choices,
};
pub(crate) use trash::{move_to_trash, move_to_trash_in, read_trash, restore_from_trash, restore_from_trash_in};

#[cfg(test)]
pub(crate) use entry::classify;

#[cfg(test)]
pub(super) mod test_support {
    use std::{
        env,
        ffi::CString,
        fs,
        os::unix::ffi::OsStrExt,
        path::{Path, PathBuf},
        sync::atomic::{AtomicUsize, Ordering},
    };

    pub(super) fn temp_dir(label: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let p = env::temp_dir().join(format!("crowbaros-files-test-{}-{id}-{label}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    /// Root ignores permission bits, so the tests that rely on them say so and pass vacuously there.
    pub(super) fn permissions_apply() -> bool {
        // SAFETY: geteuid has no preconditions.
        unsafe { libc::geteuid() != 0 }
    }

    pub(super) fn mkfifo(path: &Path) {
        let c = CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: c is a valid NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    }

    pub(super) fn count_entries(dir: &Path) -> usize {
        fs::read_dir(dir).map(Iterator::count).unwrap_or(0)
    }

    /// Two tmpfs mounts are two filesystems, so a rename between them fails with EXDEV.
    pub(super) fn second_filesystem(root: &Path) -> Option<PathBuf> {
        use std::os::unix::fs::MetadataExt;
        let shm = Path::new("/dev/shm");
        let dev = |p: &Path| fs::metadata(p).ok().map(|m| m.dev());
        if dev(shm)? == dev(root)? {
            return None;
        }
        let dir = shm.join(root.file_name()?);
        fs::create_dir_all(&dir).ok()?;
        Some(dir)
    }
}
