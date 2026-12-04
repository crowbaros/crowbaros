// SPDX-License-Identifier: MIT
//! Lever's per-thread Linux control group (cgroup v2) path contract (ADR 0050, ADR 0054).
//!
//! On Base, Lever's runit service (`base/desktop/lever-run`) delegates
//! `/sys/fs/cgroup/crowbar-lever` to the person's account, places Lever itself
//! in `/sys/fs/cgroup/crowbar-lever/lever`, and lets Lever place each thread's
//! harness and its descendants in
//! `/sys/fs/cgroup/crowbar-lever/threads/<thread_id>`.
//!
//! Every thread ID Lever generates has the form `t-<12 lowercase hex digits>`,
//! which satisfies [`is_valid_thread_cgroup_name`] (1 to 255 bytes of ASCII
//! `[A-Za-z0-9_-]`). Because `.` and `/` are excluded, the literal thread ID is
//! used directly as the cgroup directory name with no escaping, cannot traverse
//! paths, and cannot collide with cgroup interface files (`cgroup.procs`,
//! `cgroup.kill`, etc.) or Lever's startup probe (`.probe-<pid>`).
//!
//! Both Lever and the root helper share this module so path layout, directory
//! naming, and `/proc/<pid>/cgroup` parsing stay in lockstep.

use std::io;
use std::path::{Component, Path, PathBuf};

/// Mount point of the Linux cgroup v2 unified hierarchy.
pub const CGROUP_FS_ROOT: &str = "/sys/fs/cgroup";

/// Default cgroup v2 hierarchy path of Lever's delegated subtree on Base, as
/// reported after `0::` in `/proc/<pid>/cgroup`.
pub const DEFAULT_LEVER_CGROUP_PATH: &str = "/crowbar-lever";

/// Default filesystem path of Lever's delegated cgroup v2 subtree on Base.
pub const DEFAULT_LEVER_CGROUP_DIR: &str = "/sys/fs/cgroup/crowbar-lever";

/// Leaf directory under Lever's subtree where Lever itself runs (not a thread).
pub const LEVER_LEAF_NAME: &str = "lever";

/// Directory under Lever's subtree that holds one child cgroup per thread.
pub const THREADS_DIR_NAME: &str = "threads";

/// Maximum byte length of a thread cgroup directory name (Linux `NAME_MAX`).
pub const MAX_THREAD_CGROUP_NAME_LEN: usize = 255;

/// Returns whether `name` is a valid thread cgroup directory name.
///
/// Valid names are 1 to [`MAX_THREAD_CGROUP_NAME_LEN`] bytes of ASCII
/// `[A-Za-z0-9_-]`. Every thread ID Lever generates (`t-` followed by 12
/// lowercase hex digits) satisfies this rule and round-trips literally with no
/// escaping. Because `.` and `/` are excluded, `.` / `..` traversal, cgroup
/// interface files (`cgroup.procs`, etc.), and Lever's `.probe-<pid>` startup
/// check are all rejected.
pub fn is_valid_thread_cgroup_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_THREAD_CGROUP_NAME_LEN
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Returns the filesystem directory `<lever_cgroup_root>/threads/<thread_id>`
/// when `thread_id` satisfies [`is_valid_thread_cgroup_name`].
pub fn thread_cgroup_dir(lever_cgroup_root: &Path, thread_id: &str) -> Option<PathBuf> {
    if !is_valid_thread_cgroup_name(thread_id) {
        return None;
    }
    Some(lever_cgroup_root.join(THREADS_DIR_NAME).join(thread_id))
}

/// Returns the cgroup v2 hierarchy path `<lever_subtree>/threads/<thread_id>`
/// when both `lever_subtree` and `thread_id` are valid.
pub fn thread_cgroup_path(lever_subtree: &str, thread_id: &str) -> Option<String> {
    if !is_valid_cgroup_subtree(lever_subtree) || !is_valid_thread_cgroup_name(thread_id) {
        return None;
    }
    Some(format!("{lever_subtree}/{THREADS_DIR_NAME}/{thread_id}"))
}

/// Converts a filesystem cgroup directory under [`CGROUP_FS_ROOT`] (such as
/// `/sys/fs/cgroup/crowbar-lever`) into its cgroup v2 hierarchy path (such as
/// `/crowbar-lever`).
///
/// Returns `None` for `/sys/fs/cgroup` itself, paths outside `/sys/fs/cgroup`,
/// non-UTF-8 paths, or paths containing `.` / `..` or control bytes.
pub fn cgroup_path_from_dir(cgroup_dir: &Path) -> Option<String> {
    let rel = cgroup_dir.strip_prefix(CGROUP_FS_ROOT).ok()?;
    let mut path = String::new();
    for component in rel.components() {
        match component {
            Component::Normal(part) => {
                let seg = part.to_str()?;
                if !is_safe_nested_segment(seg) {
                    return None;
                }
                path.push('/');
                path.push_str(seg);
            }
            _ => return None,
        }
    }
    if path.is_empty() {
        return None;
    }
    Some(path)
}

/// Parses the contents of `/proc/<pid>/cgroup` (either a full file or a single
/// `0::...` line) against [`DEFAULT_LEVER_CGROUP_PATH`].
///
/// Returns `Some(thread_id)` when the cgroup v2 unified hierarchy (`0::`) entry
/// places the process in `/crowbar-lever/threads/<thread_id>` or any nested
/// subgroup beneath it, and `None` for Lever's own `/crowbar-lever/lever` leaf,
/// any non-thread process, cgroup v1 lines, or malformed/spoofed paths.
pub fn thread_id_from_proc_cgroup(content: &str) -> Option<String> {
    thread_id_from_proc_cgroup_under(content, DEFAULT_LEVER_CGROUP_PATH)
}

/// Same as [`thread_id_from_proc_cgroup`], matching against a caller-specified
/// cgroup v2 subtree path (such as a temporary delegated test subtree) instead
/// of [`DEFAULT_LEVER_CGROUP_PATH`].
pub fn thread_id_from_proc_cgroup_under(content: &str, lever_subtree: &str) -> Option<String> {
    if !is_valid_cgroup_subtree(lever_subtree) {
        return None;
    }
    let body = content.strip_suffix('\n').unwrap_or(content);
    let mut v2_path: Option<&str> = None;
    for line in body.split('\n') {
        if let Some(path) = line.strip_prefix("0::") {
            if v2_path.is_some() {
                // Linux emits at most one unified hierarchy (`0::`) line.
                return None;
            }
            v2_path = Some(path);
        }
    }
    thread_id_from_cgroup_path(v2_path?, lever_subtree)
}

/// Parses a cgroup v2 hierarchy path (the portion after `0::`) under
/// `lever_subtree`, returning `Some(thread_id)` for
/// `<lever_subtree>/threads/<thread_id>` and any safe nested subgroup beneath
/// it.
pub fn thread_id_from_cgroup_path(cgroup_path: &str, lever_subtree: &str) -> Option<String> {
    if !is_valid_cgroup_subtree(lever_subtree) {
        return None;
    }
    let rest = cgroup_path
        .strip_prefix(lever_subtree)?
        .strip_prefix('/')?
        .strip_prefix(THREADS_DIR_NAME)?
        .strip_prefix('/')?;
    let mut segments = rest.split('/');
    let thread_id = segments.next()?;
    if !is_valid_thread_cgroup_name(thread_id) {
        return None;
    }
    if !segments.all(is_safe_nested_segment) {
        return None;
    }
    Some(thread_id.to_string())
}

/// Reads `/proc/<pid>/cgroup` and returns the thread ID when `pid` lives in a
/// Lever thread control group under [`DEFAULT_LEVER_CGROUP_PATH`].
///
/// Returns `Ok(None)` when `pid` is live and outside Lever's thread groups
/// (including Lever's own `lever` leaf), and `Err` if `pid` is `0` or
/// `/proc/<pid>/cgroup` cannot be read (for example because the process exited).
pub fn thread_id_for_pid(pid: u32) -> io::Result<Option<String>> {
    thread_id_for_pid_under(pid, DEFAULT_LEVER_CGROUP_PATH)
}

/// Same as [`thread_id_for_pid`], matching against a caller-specified cgroup v2
/// subtree path instead of [`DEFAULT_LEVER_CGROUP_PATH`].
pub fn thread_id_for_pid_under(pid: u32, lever_subtree: &str) -> io::Result<Option<String>> {
    if pid == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "pid must be non-zero"));
    }
    let content = std::fs::read_to_string(format!("/proc/{pid}/cgroup"))?;
    Ok(thread_id_from_proc_cgroup_under(&content, lever_subtree))
}

fn is_valid_cgroup_subtree(path: &str) -> bool {
    let Some(rest) = path.strip_prefix('/') else {
        return false;
    };
    !rest.is_empty() && rest.split('/').all(is_safe_nested_segment)
}

fn is_safe_nested_segment(seg: &str) -> bool {
    !seg.is_empty() && seg != "." && seg != ".." && !seg.bytes().any(|b| b.is_ascii_control())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_thread_cgroup_names_round_trip_losslessly() {
        let max_len = "t-".to_string() + &"a".repeat(MAX_THREAD_CGROUP_NAME_LEN - 2);
        for tid in [
            "t-0123456789ab",
            "t-fedcba987654",
            "t-abc",
            "thread_1",
            "T_0-9",
            max_len.as_str(),
        ] {
            assert!(is_valid_thread_cgroup_name(tid), "should accept {tid}");
            let dir = thread_cgroup_dir(Path::new(DEFAULT_LEVER_CGROUP_DIR), tid).unwrap();
            assert_eq!(
                dir,
                PathBuf::from(format!("/sys/fs/cgroup/crowbar-lever/threads/{tid}"))
            );

            let path = thread_cgroup_path(DEFAULT_LEVER_CGROUP_PATH, tid).unwrap();
            assert_eq!(path, format!("/crowbar-lever/threads/{tid}"));

            let proc_line = format!("0::{path}\n");
            assert_eq!(thread_id_from_proc_cgroup(&proc_line).as_deref(), Some(tid));
        }
    }

    #[test]
    fn invalid_thread_cgroup_names_are_rejected() {
        let too_long = "t-".to_string() + &"a".repeat(MAX_THREAD_CGROUP_NAME_LEN - 1);
        for bad in [
            "",
            ".",
            "..",
            ".probe-1234",
            "cgroup.procs",
            "t.123",
            "a/b",
            "../escape",
            "t-abc/sub",
            "t-abc (deleted)",
            "t-abc:1",
            "t-abc\n",
            "t-abc\r",
            "t-abc\0",
            "t-é",
            too_long.as_str(),
        ] {
            assert!(!is_valid_thread_cgroup_name(bad), "should reject {bad:?}");
            assert!(thread_cgroup_dir(Path::new(DEFAULT_LEVER_CGROUP_DIR), bad).is_none());
            assert!(thread_cgroup_path(DEFAULT_LEVER_CGROUP_PATH, bad).is_none());
        }
    }

    #[test]
    fn parses_direct_thread_process_and_nested_subgroups() {
        // Direct thread harness or child/grandchild in the same leaf.
        assert_eq!(
            thread_id_from_proc_cgroup("0::/crowbar-lever/threads/t-0123456789ab\n").as_deref(),
            Some("t-0123456789ab")
        );
        // Without trailing newline.
        assert_eq!(
            thread_id_from_proc_cgroup("0::/crowbar-lever/threads/t-0123456789ab").as_deref(),
            Some("t-0123456789ab")
        );
        // Grandchild or worker in a nested subgroup under the thread's cgroup.
        assert_eq!(
            thread_id_from_proc_cgroup("0::/crowbar-lever/threads/t-0123456789ab/worker\n").as_deref(),
            Some("t-0123456789ab")
        );
        assert_eq!(
            thread_id_from_proc_cgroup("0::/crowbar-lever/threads/t-0123456789ab/a/b.scope/sub 1\n").as_deref(),
            Some("t-0123456789ab")
        );
        // Hybrid v1 + v2 /proc/<pid>/cgroup where v2 is in a thread's cgroup.
        let hybrid = "\
12:pids:/user.slice/user-1003.slice
1:name=systemd:/crowbar-lever/threads/t-ignored-v1
0::/crowbar-lever/threads/t-real12345678/nested
";
        assert_eq!(thread_id_from_proc_cgroup(hybrid).as_deref(), Some("t-real12345678"));
    }

    #[test]
    fn lever_leaf_and_non_thread_processes_return_none() {
        for content in [
            "0::/crowbar-lever/lever\n",
            "0::/crowbar-lever/lever/child\n",
            "0::/crowbar-lever/lever/threads/t-0123456789ab\n",
            "0::/crowbar-lever\n",
            "0::/crowbar-lever/threads\n",
            "0::/crowbar-lever/threads/\n",
            "0::/crowbar-lever/threads/.probe-42\n",
            "0::/crowbar-lever/threads/cgroup.procs\n",
            "0::/\n",
            "0::/user.slice/user-1003.slice/session-1.scope\n",
            "0::/init.scope\n",
        ] {
            assert_eq!(
                thread_id_from_proc_cgroup(content),
                None,
                "expected None for {content:?}"
            );
        }
    }

    #[test]
    fn malformed_and_spoofed_paths_outside_lever_subtree_return_none() {
        for content in [
            // Empty or missing v2 line.
            "",
            "\n",
            // Spoofed via cgroup v1 line while v2 is outside Lever.
            "1:name=systemd:/crowbar-lever/threads/t-0123456789ab\n0::/user.slice/session-1.scope\n",
            "12:pids:/crowbar-lever/threads/t-0123456789ab\n",
            // Wrong hierarchy ID or non-empty controller list.
            "1::/crowbar-lever/threads/t-0123456789ab\n",
            "10::/crowbar-lever/threads/t-0123456789ab\n",
            "0:cpu:/crowbar-lever/threads/t-0123456789ab\n",
            "::/crowbar-lever/threads/t-0123456789ab\n",
            // Leading/trailing whitespace or missing leading slash.
            " 0::/crowbar-lever/threads/t-0123456789ab\n",
            "0::crowbar-lever/threads/t-0123456789ab\n",
            "0::/crowbar-lever/threads/t-0123456789ab \n",
            "0::/crowbar-lever/threads/t-0123456789ab\r\n",
            // Duplicate unified hierarchy lines.
            "0::/crowbar-lever/threads/t-111111111111\n0::/crowbar-lever/threads/t-222222222222\n",
            "0::/user.slice\n0::/crowbar-lever/threads/t-111111111111\n",
            // Prefix and sibling spoofs outside /crowbar-lever/threads/.
            "0::/other/crowbar-lever/threads/t-0123456789ab\n",
            "0::/user.slice/crowbar-lever/threads/t-0123456789ab\n",
            "0::/crowbar-lever-evil/threads/t-0123456789ab\n",
            "0::/crowbar-lever/threads-evil/t-0123456789ab\n",
            "0::/crowbar-lever/threads2/t-0123456789ab\n",
            // Path traversal and empty segments.
            "0::/crowbar-lever/threads/..\n",
            "0::/crowbar-lever/threads/.\n",
            "0::/crowbar-lever/threads/../threads/t-0123456789ab\n",
            "0::/crowbar-lever/threads/./t-0123456789ab\n",
            "0::/crowbar-lever/threads/t-0123456789ab/..\n",
            "0::/crowbar-lever/threads/t-0123456789ab/.\n",
            "0::/crowbar-lever/threads/t-0123456789ab/../../lever\n",
            "0::/crowbar-lever/threads/t-0123456789ab/sub/..\n",
            "0::/crowbar-lever/threads/t-0123456789ab/\n",
            "0::/crowbar-lever/threads//t-0123456789ab\n",
            "0::/crowbar-lever/threads/t-0123456789ab//sub\n",
            // Control bytes or deleted suffix.
            "0::/crowbar-lever/threads/t-0123456789ab (deleted)\n",
            "0::/crowbar-lever/threads/t-0123456789ab/sub\0bad\n",
            "0::/crowbar-lever/threads/t-0123456789ab/sub\r\n",
        ] {
            assert_eq!(
                thread_id_from_proc_cgroup(content),
                None,
                "expected None for spoofed/malformed {content:?}"
            );
        }
    }

    #[test]
    fn custom_subtree_and_dir_conversion_work_and_validate_inputs() {
        let dir = Path::new("/sys/fs/cgroup/user.slice/user-1000.slice/crowbar-lever-test-1-0");
        let subtree = cgroup_path_from_dir(dir).unwrap();
        assert_eq!(subtree, "/user.slice/user-1000.slice/crowbar-lever-test-1-0");

        let line = format!("0::{subtree}/threads/t-abcdef012345/grandchild\n");
        assert_eq!(
            thread_id_from_proc_cgroup_under(&line, &subtree).as_deref(),
            Some("t-abcdef012345")
        );
        // Same line does not match Base's default /crowbar-lever subtree.
        assert_eq!(thread_id_from_proc_cgroup(&line), None);

        // Trailing slash on directory is normalized cleanly.
        assert_eq!(
            cgroup_path_from_dir(Path::new("/sys/fs/cgroup/crowbar-lever/")).as_deref(),
            Some("/crowbar-lever")
        );

        // Invalid directories and subtree prefixes are rejected.
        for bad_dir in [
            "/sys/fs/cgroup",
            "/sys/fs/cgroup/",
            "/tmp/crowbar-lever",
            "/sys/fs/cgroup/crowbar-lever/../other",
            "crowbar-lever",
        ] {
            assert_eq!(cgroup_path_from_dir(Path::new(bad_dir)), None, "{bad_dir}");
        }
        for bad_subtree in [
            "",
            "/",
            "crowbar-lever",
            "/crowbar-lever/",
            "/crowbar-lever/../other",
            "/crowbar-lever//sub",
        ] {
            assert_eq!(
                thread_id_from_proc_cgroup_under("0::/crowbar-lever/threads/t-abc\n", bad_subtree),
                None,
                "{bad_subtree:?}"
            );
            assert_eq!(thread_cgroup_path(bad_subtree, "t-abc"), None, "{bad_subtree:?}");
        }
    }

    #[test]
    fn thread_id_for_pid_handles_live_non_thread_process_and_invalid_pids() {
        // Test runner itself is not in /crowbar-lever/threads/<id>.
        assert_eq!(thread_id_for_pid(std::process::id()).unwrap(), None);

        // PID 0 is rejected as invalid input.
        let zero_err = thread_id_for_pid(0).unwrap_err();
        assert_eq!(zero_err.kind(), io::ErrorKind::InvalidInput);

        // Nonexistent PID surfaces NotFound from /proc/<pid>/cgroup.
        let missing_err = thread_id_for_pid(u32::MAX).unwrap_err();
        assert_eq!(missing_err.kind(), io::ErrorKind::NotFound);
    }
}
