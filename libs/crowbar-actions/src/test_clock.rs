// SPDX-License-Identifier: MIT
//! The filesystem clock, for tests that change a file and expect the change to be seen.

use std::fs;
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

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
