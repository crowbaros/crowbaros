use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::UNIX_EPOCH;

pub(crate) fn parts(path: &Path) -> (u64, u64, u128) {
    let folder = path.symlink_metadata().unwrap();
    let created = folder.created().unwrap().duration_since(UNIX_EPOCH).unwrap();
    (folder.dev(), folder.ino(), created.as_nanos())
}

pub(crate) fn other_mount(device: u64) -> u64 {
    if device == 240 { 241 } else { 240 }
}
