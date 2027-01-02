// SPDX-License-Identifier: MIT

use std::{fs, io, path::Path};

/// Renames `src` to `dst` and never replaces what is at `dst`, even if it appears after a check:
/// an existing target fails with `AlreadyExists`.
pub fn rename_noreplace(src: &Path, dst: &Path) -> io::Result<()> {
    match rustix::fs::renameat_with(
        rustix::fs::CWD,
        src,
        rustix::fs::CWD,
        dst,
        rustix::fs::RenameFlags::NOREPLACE,
    ) {
        Ok(()) => Ok(()),
        Err(err) if err == rustix::io::Errno::INVAL => rename_noreplace_fallback(src, dst),
        Err(err) => Err(io::Error::from(err)),
    }
}

pub(super) fn rename_noreplace_fallback(src: &Path, dst: &Path) -> io::Result<()> {
    if !fs::symlink_metadata(src)?.is_dir() {
        match fs::hard_link(src, dst) {
            Ok(()) => {
                return fs::remove_file(src).inspect_err(|_| {
                    let _ = fs::remove_file(dst);
                });
            }
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::from(io::ErrorKind::Unsupported))
}
