// SPDX-License-Identifier: MIT
//! Filesystem browsing, metadata formatting, search, previews, Trash, and safe non-overwriting
//! file operations. Pure Rust with no GPUI dependency so every operation is unit-tested directly.

pub(crate) mod archive;
mod browse;
mod entry;
mod heif;
mod ops;
mod paths;
mod preview;
mod trash;

pub(crate) use browse::{
    drives, format_folder_preview, home_folders, read_directory, read_directory_cancellable, read_directory_showing,
    read_recents_cancellable, search_below_cancellable,
};
pub(crate) use entry::{
    Entry, FileCategory, SidebarEntry, SortField, SortOrder, format_inspector_date, format_item_count,
    format_permissions, format_short_date,
};
pub(crate) use ops::{
    Moves, copy_entry, create_folder, delete_permanently, duplicate_entry, item_identity, rename_entry,
};
pub(crate) use paths::{
    breadcrumbs, display_path, expand_path, folder_name, home_dir, miller_ancestors, normalize_path, picker_path,
    rename_stem_end, validate_entry_name,
};
pub(crate) use preview::{
    ImageFingerprint, ImageProbeOutcome, ImageSizes, THUMBNAIL_BUDGET_PIXELS, fits_preview, image_fingerprint,
    images_to_release, photo_size, probe_image_with_fingerprint, read_text_preview, thumbnail_choices,
};
pub(crate) use trash::{move_to_trash, move_to_trash_in, read_trash, restore_from_trash, restore_from_trash_in};

#[cfg(test)]
pub(crate) use entry::classify;

#[cfg(test)]
pub(super) mod test_support {
    use std::{
        env, fs,
        io::Write,
        os::unix::fs::MetadataExt,
        path::{Path, PathBuf},
        sync::atomic::{AtomicUsize, Ordering},
        thread,
        time::{Duration, Instant},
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
    pub(crate) fn permissions_apply() -> bool {
        !rustix::process::geteuid().is_root()
    }

    /// Waits until a change to `path` is sure to move its changed time. A kernel before 6.13 gives
    /// two changes within one clock tick the same time.
    pub(crate) fn wait_for_a_later_time(path: &Path) {
        let changed = |meta: fs::Metadata| (meta.ctime(), meta.ctime_nsec());
        let last = changed(fs::metadata(path).unwrap());
        let mut scratch = tempfile::tempfile_in(path.parent().unwrap()).unwrap();
        let limit = Instant::now() + Duration::from_secs(20);
        loop {
            scratch.write_all(b".").unwrap();
            if changed(scratch.metadata().unwrap()) != last {
                return;
            }
            assert!(Instant::now() < limit, "the filesystem clock stands still");
            thread::sleep(Duration::from_millis(1));
        }
    }

    pub(super) fn mkfifo(path: &Path) {
        assert_eq!(
            rustix::fs::mkfifoat(rustix::fs::CWD, path, rustix::fs::Mode::from_raw_mode(0o600)),
            Ok(())
        );
    }

    pub(super) fn count_entries(dir: &Path) -> usize {
        fs::read_dir(dir).map_or(0, Iterator::count)
    }

    /// Two tmpfs mounts are two filesystems, so a rename between them fails with EXDEV.
    pub(super) fn second_filesystem(root: &Path) -> Option<PathBuf> {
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
