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

/// Whether a stand-in for PipeWire's recorder in `folder` listens to `source`.
pub(crate) fn listens(folder: &std::path::Path, source: &str) -> bool {
    if !folder.join("tools").join(format!("heard-{source}")).exists() {
        return false;
    }
    let title = format!("title={}", folder.join("tools").join(source).display());
    std::fs::read_dir("/proc").unwrap().flatten().any(|entry| {
        std::fs::read(entry.path().join("cmdline"))
            .is_ok_and(|words| words.split(|byte| *byte == 0).any(|word| word == title.as_bytes()))
    })
}
