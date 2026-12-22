// SPDX-License-Identifier: MIT
//! The programs a test runs.

/// Whether every program is installed. A test skips itself without one, except
/// where `CI` is set, which has to have them all.
pub(crate) fn installed(programs: &[&str]) -> bool {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let missing: Vec<_> = programs
        .iter()
        .filter(|name| !std::env::split_paths(&path).any(|folder| folder.join(name).is_file()))
        .collect();
    if missing.is_empty() {
        return true;
    }
    assert!(std::env::var_os("CI").is_none(), "CI has to install {missing:?}");
    eprintln!("skipped: {missing:?} are not installed");
    false
}
