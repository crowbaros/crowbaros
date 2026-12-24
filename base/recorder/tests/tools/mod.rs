// SPDX-License-Identifier: MIT
//! The programs a test runs.

/// An encoder that takes everything and never ends by itself, whether it
/// encodes or rewrites.
pub(crate) const ENDLESS: &str = r#"case "$*" in
*"-c:v copy"*) exec sleep 60 ;;
*h264_nvenc*|*h264_vaapi*) exit 1 ;;
esac
printf '\000\000\000\010ftyp\000\000\000\010moov\000\000\000\010moof\000\000\000\010mdat'
cat > /dev/null
exec sleep 60
"#;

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

/// Whether a stand-in for the camera's FFmpeg in `folder` runs. A program that
/// is killed has its files open until it is a zombie, long after its command
/// line is gone.
pub(crate) fn films(folder: &std::path::Path) -> bool {
    let started = std::fs::read_to_string(folder.join("tools/camera.pids")).unwrap_or_default();
    started.lines().any(|process| {
        std::fs::read_to_string(format!("/proc/{process}/stat"))
            .ok()
            .and_then(|stat| stat.rsplit_once(") ").map(|(_, rest)| !rest.starts_with(['Z', 'X'])))
            .unwrap_or(false)
    })
}
