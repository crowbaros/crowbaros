// SPDX-License-Identifier: MIT
//! The Linux control group (cgroup v2) paths that tell a caller apart: Lever's
//! per-thread groups, and the group of the person's buses.
//!
//! On Base, Lever's runit service (`base/desktop/lever-run`) delegates
//! `/sys/fs/cgroup/crowbar-lever` to the person's account, places Lever itself
//! in `/sys/fs/cgroup/crowbar-lever/lever`, and lets Lever place each thread's
//! harness and its descendants in
//! `threads/<thread_id>` or `threads/.projects/<project_id>/<thread_id>`
//! under the delegated root.
//!
//! Every thread ID Lever generates has the form `t-<12 lowercase hex digits>`,
//! which satisfies [`is_valid_thread_cgroup_name`] (1 to 255 bytes of ASCII
//! `[A-Za-z0-9_-]`). Because `.` and `/` are excluded, the literal thread ID is
//! used directly as the cgroup directory name with no escaping, cannot traverse
//! paths, and cannot collide with cgroup interface files (`cgroup.procs`,
//! `cgroup.kill`, etc.) or Lever's startup probe (`.probe-<pid>`).
//!
//! `/proc/<pid>/cgroup` reports paths relative to the *reader's* cgroup
//! namespace. This contract assumes the reader runs in the initial cgroup
//! namespace (as Base's root helper does under runit), so a thread calling
//! `unshare(CLONE_NEWCGROUP)` cannot spoof its path to the root helper.
//!
//! Both Lever and the root helper share this module so path layout, directory
//! naming, and `/proc/<pid>/cgroup` parsing stay in lockstep.
//!
//! The launcher service puts the person's session bus and accessibility bus in
//! [`BUS_CGROUP_DIR`], which root owns and hands to nobody. A program that a bus
//! starts when its name is asked for is the bus's child and inherits the group,
//! whoever asked. The bus does not say who that was, so such a program may be
//! the person's or a thread's: [`CgroupCaller::StartedByBus`].

use crate::peer;
use std::io;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

/// Where a process sits relative to Lever's delegated cgroup v2 subtree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CgroupCaller {
    /// Inside `<lever_subtree>/threads/<thread_id>` (or a safe nested subgroup).
    Thread(String),
    /// Inside Lever's own `<lever_subtree>/lever` leaf (or a safe nested subgroup).
    Lever,
    /// Inside Lever's subtree, but in no thread's group and not in Lever's
    /// own leaf: a group a thread made, or one whose name is not a thread's
    /// or not UTF-8; or a process whose `/proc/<pid>/cgroup` cannot be read
    /// as outside the subtree at all. It is attributed as
    /// [`CgroupCaller::Other`] is, but it is the Agent's side, never the
    /// person's own program.
    UnderLever,
    /// Inside [`BUS_CGROUP_PATH`]: one of the person's buses, a program a bus
    /// started, or a program that one started. A thread may have asked for it,
    /// so it is not taken for the person.
    StartedByBus,
    /// Outside Lever's subtree and the buses' group (the person's own program).
    Other,
}

/// Mount point of the Linux cgroup v2 unified hierarchy.
pub const CGROUP_FS_ROOT: &str = "/sys/fs/cgroup";

/// Default cgroup v2 hierarchy path of Lever's delegated subtree on Base, as
/// reported after `0::` in `/proc/<pid>/cgroup`.
pub const DEFAULT_LEVER_CGROUP_PATH: &str = "/crowbar-lever";

/// Default filesystem path of Lever's delegated cgroup v2 subtree on Base.
pub const DEFAULT_LEVER_CGROUP_DIR: &str = "/sys/fs/cgroup/crowbar-lever";

/// Cgroup v2 hierarchy path of the group the person's buses run in.
pub const BUS_CGROUP_PATH: &str = "/crowbar-bus";

/// Filesystem path of the group the person's buses run in.
pub const BUS_CGROUP_DIR: &str = "/sys/fs/cgroup/crowbar-bus";

/// Leaf directory under Lever's subtree where Lever itself runs (not a thread).
pub const LEVER_LEAF_NAME: &str = "lever";

/// Directory under Lever's subtree that holds one child cgroup per thread.
pub const THREADS_DIR_NAME: &str = "threads";

pub const PROJECT_GROUPS_DIR_NAME: &str = ".projects";

/// Maximum byte length of a thread cgroup directory name (Linux `NAME_MAX`).
pub const MAX_THREAD_CGROUP_NAME_LEN: usize = 255;

/// Suffix the Linux kernel appends to a `/proc/<pid>/cgroup` path when the
/// cgroup has been removed.
const DELETED_SUFFIX: &str = " (deleted)";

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
#[cfg(test)]
fn thread_cgroup_path(lever_subtree: &str, thread_id: &str) -> Option<String> {
    if !is_valid_cgroup_subtree(lever_subtree) || !is_valid_thread_cgroup_name(thread_id) {
        return None;
    }
    Some(format!("{lever_subtree}/{THREADS_DIR_NAME}/{thread_id}"))
}

/// Converts a filesystem cgroup directory under [`CGROUP_FS_ROOT`] (such as
/// `/sys/fs/cgroup/crowbar-lever`) into its cgroup v2 hierarchy path (such as
/// `/crowbar-lever`), tolerating a single trailing `/`.
///
/// Returns `None` for `/sys/fs/cgroup` itself, paths outside `/sys/fs/cgroup`,
/// non-UTF-8 paths, or paths containing `.`, `..`, empty (`//`) segments, or
/// control bytes.
pub fn cgroup_path_from_dir(cgroup_dir: &Path) -> Option<String> {
    let raw = cgroup_dir.to_str()?;
    let rest = raw.strip_prefix(CGROUP_FS_ROOT)?;
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    if !is_valid_cgroup_subtree(rest) {
        return None;
    }
    Some(rest.to_string())
}

/// Parses the contents of `/proc/<pid>/cgroup` (either a full file or a single
/// `0::...` line) against the cgroup v2 subtree path `lever_subtree`, which is
/// [`DEFAULT_LEVER_CGROUP_PATH`] on Base or a temporary delegated test subtree.
///
/// Returns `Some(thread_id)` when the cgroup v2 unified hierarchy (`0::`) entry
/// places the process in `<lever_subtree>/threads/<thread_id>` or any safe
/// nested subgroup beneath it, and `None` for Lever's own `<lever_subtree>/lever`
/// leaf, any non-thread process, cgroup v1 lines, dead (` (deleted)`) cgroups,
/// or malformed/spoofed paths.
pub fn thread_id_from_proc_cgroup_under(content: &str, lever_subtree: &str) -> Option<String> {
    thread_id_from_proc_cgroup_bytes_under(content.as_bytes(), lever_subtree)
}

fn extract_v2_cgroup_path(content: &[u8]) -> Option<&str> {
    std::str::from_utf8(extract_v2_cgroup_bytes(content)?).ok()
}

/// The unified (`0::`) line's path, as bytes, or None when the contents are
/// not those of `/proc/<pid>/cgroup`.
fn extract_v2_cgroup_bytes(content: &[u8]) -> Option<&[u8]> {
    let body = content.strip_suffix(b"\n").unwrap_or(content);
    if body.is_empty() {
        return None;
    }
    let mut v2_path: Option<&[u8]> = None;
    for line in body.split(|&b| b == b'\n') {
        if let Some(path) = line.strip_prefix(b"0::") {
            if v2_path.is_some() {
                // Linux emits at most one unified hierarchy (`0::`) line.
                return None;
            }
            v2_path = Some(path);
        } else if !is_valid_v1_cgroup_line(line) {
            return None;
        }
    }
    v2_path
}

/// Parses raw bytes from `/proc/<pid>/cgroup` against `lever_subtree`.
///
/// Every line must be either the single unified cgroup v2 entry (`0::...`) or a
/// syntactically valid cgroup v1 entry (`<nonzero-id>:<controllers>:/<path>`).
/// Non-UTF-8 bytes in unrelated v1 lines are tolerated; non-UTF-8 bytes on the
/// `0::` line return `None` rather than failing the caller with an I/O error.
pub fn thread_id_from_proc_cgroup_bytes_under(content: &[u8], lever_subtree: &str) -> Option<String> {
    if !is_valid_cgroup_subtree(lever_subtree) {
        return None;
    }
    let v2_str = extract_v2_cgroup_path(content)?;
    thread_id_from_cgroup_path(v2_str, lever_subtree)
}

/// Classifies a cgroup v2 hierarchy path (the portion after `0::`) under
/// `lever_subtree` as a Lever thread, Lever's own `lever` leaf, a program one
/// of the person's buses started, or another process (the person's own program).
pub fn caller_from_cgroup_path(cgroup_path: &str, lever_subtree: &str) -> CgroupCaller {
    if !is_valid_cgroup_subtree(lever_subtree) {
        return CgroupCaller::Other;
    }
    let path = cgroup_path.strip_suffix(DELETED_SUFFIX).unwrap_or(cgroup_path);
    if !is_in_group(path.as_bytes(), lever_subtree) {
        return if is_in_group(path.as_bytes(), BUS_CGROUP_PATH) {
            CgroupCaller::StartedByBus
        } else {
            CgroupCaller::Other
        };
    }
    if cgroup_path.ends_with(DELETED_SUFFIX) {
        return CgroupCaller::UnderLever;
    }
    if let Some(tid) = thread_id_from_cgroup_path(cgroup_path, lever_subtree) {
        return CgroupCaller::Thread(tid);
    }
    let Some(rest) = cgroup_path
        .strip_prefix(lever_subtree)
        .and_then(|s| s.strip_prefix('/'))
        .and_then(|s| s.strip_prefix(LEVER_LEAF_NAME))
    else {
        return CgroupCaller::UnderLever;
    };
    if rest.is_empty() {
        return CgroupCaller::Lever;
    }
    if let Some(nested) = rest.strip_prefix('/')
        && nested.split('/').all(is_safe_nested_segment)
    {
        return CgroupCaller::Lever;
    }
    CgroupCaller::UnderLever
}

fn is_in_group(path: &[u8], subtree: &str) -> bool {
    path.strip_prefix(subtree.as_bytes())
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(b"/"))
}

/// Parses raw bytes from `/proc/<pid>/cgroup` against `lever_subtree` and
/// classifies the process as a Lever thread, Lever itself, a program one of the
/// person's buses started, or another process.
pub fn caller_from_proc_cgroup_bytes_under(content: &[u8], lever_subtree: &str) -> CgroupCaller {
    if !is_valid_cgroup_subtree(lever_subtree) {
        return CgroupCaller::Other;
    }
    // Fail closed to UnderLever on unparseable /proc/<pid>/cgroup or non-UTF-8 subtree paths.
    let Some(raw) = extract_v2_cgroup_bytes(content) else {
        return CgroupCaller::UnderLever;
    };
    match std::str::from_utf8(raw) {
        Ok(path) => caller_from_cgroup_path(path, lever_subtree),
        Err(_) if is_in_group(raw, lever_subtree) => CgroupCaller::UnderLever,
        Err(_) if is_in_group(raw, BUS_CGROUP_PATH) => CgroupCaller::StartedByBus,
        Err(_) => CgroupCaller::Other,
    }
}

/// Parses `/proc/<pid>/cgroup` text against `lever_subtree`.
pub fn caller_from_proc_cgroup_under(content: &str, lever_subtree: &str) -> CgroupCaller {
    caller_from_proc_cgroup_bytes_under(content.as_bytes(), lever_subtree)
}

/// Parses a cgroup v2 hierarchy path (the portion after `0::`) under
/// `lever_subtree`, returning `Some(thread_id)` for
/// `<lever_subtree>/threads/<thread_id>` and any safe nested subgroup beneath
/// it.
pub fn thread_id_from_cgroup_path(cgroup_path: &str, lever_subtree: &str) -> Option<String> {
    thread_scope(cgroup_path, lever_subtree).map(|(_, id)| id.to_owned())
}

pub fn thread_scope_from_proc_cgroup_under<'a>(
    contents: &'a str,
    lever_subtree: &str,
) -> Option<(Option<&'a str>, &'a str)> {
    thread_scope(extract_v2_cgroup_path(contents.as_bytes())?, lever_subtree)
}

fn thread_scope<'a>(cgroup_path: &'a str, lever_subtree: &str) -> Option<(Option<&'a str>, &'a str)> {
    if !is_valid_cgroup_subtree(lever_subtree) || cgroup_path.ends_with(DELETED_SUFFIX) {
        return None;
    }
    let rest = cgroup_path
        .strip_prefix(lever_subtree)?
        .strip_prefix('/')?
        .strip_prefix(THREADS_DIR_NAME)?
        .strip_prefix('/')?;
    let mut segments = rest.split('/');
    let (project, thread_id) = match segments.next()? {
        PROJECT_GROUPS_DIR_NAME => {
            let id = segments.next()?;
            if !is_valid_thread_cgroup_name(id) {
                return None;
            }
            (Some(id), segments.next()?)
        }
        thread => (None, thread),
    };
    if !is_valid_thread_cgroup_name(thread_id) {
        return None;
    }
    if !segments.all(is_safe_nested_segment) {
        return None;
    }
    Some((project, thread_id))
}

/// Reads `/proc/<pid>/cgroup` and returns the thread ID when `pid` lives in a
/// Lever thread control group under the cgroup v2 subtree `lever_subtree`.
///
/// Returns `Ok(None)` when `pid` is live and outside Lever's thread groups
/// (including Lever's own `lever` leaf, or a process whose cgroup name is not
/// valid UTF-8), and `Err` if `pid` is `0` or `/proc/<pid>/cgroup` cannot be
/// read (for example because the process exited).
///
/// Note on PID lifetimes: looking up `/proc/<pid>/cgroup` from a `SO_PEERCRED`
/// PID has an inherent exit/PID-reuse window between `connect(2)` and reading
/// `/proc`. Thread attribution is for routing and display rather
/// than a privilege wall; callers that want tighter lifetime binding can pair
/// `SO_PEERPIDFD` or inspect an opened `/proc/<pid>` handle directly.
///
/// Returns `Err(ErrorKind::InvalidInput)` if `pid` is `0` or `lever_subtree` is
/// not a valid canonical cgroup v2 subtree path.
pub fn thread_id_for_pid_under(pid: u32, lever_subtree: &str) -> io::Result<Option<String>> {
    if pid == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "pid must be non-zero"));
    }
    if !is_valid_cgroup_subtree(lever_subtree) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid lever cgroup subtree path",
        ));
    }
    let content = std::fs::read(format!("/proc/{pid}/cgroup"))?;
    Ok(thread_id_from_proc_cgroup_bytes_under(&content, lever_subtree))
}

/// Parses the `Pid:` line from `/proc/self/fdinfo/<pidfd>`.
fn parse_fdinfo_pid(content: &str) -> Option<u32> {
    content.lines().find_map(|line| {
        let rest = line.strip_prefix("Pid:")?;
        let trimmed = rest.trim();
        let pid: i64 = trimmed.parse().ok()?;
        (pid > 0).then(|| u32::try_from(pid).ok()).flatten()
    })
}

/// Reads `/proc/<pid>/cgroup` for the peer of `socket`, using `SO_PEERPIDFD`
/// when the kernel supports it to ensure `pid` still refers to the exact
/// connecting process both before and after reading `/proc/<pid>/cgroup`.
pub fn caller_for_peer_under(socket: &impl AsRawFd, pid: u32, lever_subtree: &str) -> io::Result<CgroupCaller> {
    if pid == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "pid must be non-zero"));
    }
    if !is_valid_cgroup_subtree(lever_subtree) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid lever cgroup subtree path",
        ));
    }

    let content = read_peer_proc_file(socket, pid, "cgroup")?;
    Ok(caller_from_proc_cgroup_bytes_under(&content, lever_subtree))
}

/// Reads `/proc/<pid>/<name>` for the peer of `socket`. Where the kernel has
/// `SO_PEERPIDFD`, it checks the peer's pidfd still names `pid` both before
/// and after the read, so the file read is the connecting process's own and
/// not that of a process that took its PID after it exited.
pub(crate) fn read_peer_proc_file(socket: &impl AsRawFd, pid: u32, name: &str) -> io::Result<Vec<u8>> {
    if pid == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "pid must be non-zero"));
    }
    #[cfg(target_os = "linux")]
    let pidfd = peer::peer_pidfd(socket)?;
    #[cfg(not(target_os = "linux"))]
    let pidfd: Option<std::os::fd::OwnedFd> = {
        let _ = socket;
        None
    };

    if let Some(ref fd) = pidfd {
        let fdinfo_path = format!("/proc/self/fdinfo/{}", fd.as_raw_fd());
        let before = std::fs::read_to_string(&fdinfo_path)?;
        if parse_fdinfo_pid(&before) != Some(pid) {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("peer process exited before its {name} was read"),
            ));
        }
        let content = std::fs::read(format!("/proc/{pid}/{name}"))?;
        let after = std::fs::read_to_string(&fdinfo_path)?;
        if parse_fdinfo_pid(&after) != Some(pid) {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("peer process exited while its {name} was read"),
            ));
        }
        return Ok(content);
    }

    std::fs::read(format!("/proc/{pid}/{name}"))
}

fn is_valid_v1_cgroup_line(line: &[u8]) -> bool {
    let Some(first_colon) = line.iter().position(|&b| b == b':') else {
        return false;
    };
    let id = &line[..first_colon];
    if id.is_empty() || !id.iter().all(u8::is_ascii_digit) || id.iter().all(|&b| b == b'0') {
        return false;
    }
    let rest = &line[first_colon + 1..];
    let Some(second_colon) = rest.iter().position(|&b| b == b':') else {
        return false;
    };
    let controllers = &rest[..second_colon];
    let path = &rest[second_colon + 1..];
    !controllers.is_empty()
        && !controllers.iter().any(u8::is_ascii_control)
        && path.starts_with(b"/")
        && !path.iter().any(u8::is_ascii_control)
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
    use proptest::prelude::*;

    #[test]
    fn default_constants_stay_consistent() {
        assert_eq!(
            cgroup_path_from_dir(Path::new(DEFAULT_LEVER_CGROUP_DIR)).as_deref(),
            Some(DEFAULT_LEVER_CGROUP_PATH)
        );
        assert_eq!(
            cgroup_path_from_dir(Path::new(BUS_CGROUP_DIR)).as_deref(),
            Some(BUS_CGROUP_PATH)
        );
    }

    fn group_below() -> impl Strategy<Value = Vec<u8>> {
        prop::collection::vec(
            prop::collection::vec(any::<u8>().prop_filter("a kernel name", |b| !b"/\n".contains(b)), 1..12),
            0..4,
        )
        .prop_map(|names| {
            names
                .into_iter()
                .flat_map(|name| [b"/".to_vec(), name].concat())
                .collect()
        })
    }

    fn proc_cgroup(path: &[u8], deleted: bool, hybrid: bool) -> Vec<u8> {
        let first: &[u8] = if hybrid { b"1:name=elogind:/1\n" } else { b"" };
        let last: &[u8] = if deleted { b" (deleted)\n" } else { b"\n" };
        [first, b"0::", path, last].concat()
    }

    proptest! {
        #[test]
        fn a_caller_in_the_buses_group_or_below_it_is_one_a_bus_started(
            below in group_below(), deleted: bool, hybrid: bool,
        ) {
            let path = [BUS_CGROUP_PATH.as_bytes(), &below].concat();
            for lever in [DEFAULT_LEVER_CGROUP_PATH, "/user.slice/lever-test"] {
                let caller = caller_from_proc_cgroup_bytes_under(&proc_cgroup(&path, deleted, hybrid), lever);
                prop_assert_eq!(caller, CgroupCaller::StartedByBus);
            }
        }

        #[test]
        fn a_group_that_is_not_the_buses_is_never_taken_for_it(
            name in "[a-z.-]{0,12}", below in group_below(), deleted: bool, hybrid: bool,
        ) {
            let beside = format!("{BUS_CGROUP_PATH}x{name}").into_bytes();
            let inside_another = format!("/{name}x{BUS_CGROUP_PATH}").into_bytes();
            let before = format!("/x{name}").into_bytes();
            for group in [beside, inside_another, before, b"/user.slice".to_vec()] {
                let path = [group, below.clone()].concat();
                let caller = caller_from_proc_cgroup_bytes_under(
                    &proc_cgroup(&path, deleted, hybrid), DEFAULT_LEVER_CGROUP_PATH);
                prop_assert_eq!(caller, CgroupCaller::Other);
            }
        }

        #[test]
        fn a_caller_under_lever_is_never_one_a_bus_started(
            below in group_below(), deleted: bool, hybrid: bool,
        ) {
            let path = [DEFAULT_LEVER_CGROUP_PATH.as_bytes(), &below].concat();
            let caller = caller_from_proc_cgroup_bytes_under(
                &proc_cgroup(&path, deleted, hybrid), DEFAULT_LEVER_CGROUP_PATH);
            prop_assert!(!matches!(caller, CgroupCaller::StartedByBus | CgroupCaller::Other), "{:?}", caller);
        }
    }

    proptest::proptest! {
        #[test]
        fn project_cgroups_name_the_exact_thread_even_inside_nested_controls(
            project in "[A-Za-z0-9_-]{1,255}",
            thread in "[A-Za-z0-9_-]{1,255}",
            nested in "(/[A-Za-z0-9_-]{1,24}){0,5}",
        ) {
            let root = DEFAULT_LEVER_CGROUP_PATH;
            let proc = format!("0::{root}/threads/.projects/{project}/{thread}{nested}\n");
            proptest::prop_assert_eq!(thread_scope_from_proc_cgroup_under(&proc, root), Some((Some(project.as_str()), thread.as_str())));
            proptest::prop_assert_eq!(caller_from_proc_cgroup_under(&proc, root), CgroupCaller::Thread(thread.clone()));
            for invalid in ["", ".", "..", "bad.group", "p?"] {
                let malformed = format!("0::{root}/threads/.projects/{invalid}/{thread}{nested}\n");
                proptest::prop_assert_eq!(caller_from_proc_cgroup_under(&malformed, root), CgroupCaller::UnderLever);
            }
        }
    }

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
            assert_eq!(
                thread_id_from_proc_cgroup_under(&proc_line, DEFAULT_LEVER_CGROUP_PATH).as_deref(),
                Some(tid)
            );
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
        assert_eq!(
            thread_id_from_proc_cgroup_under("0::/crowbar-lever/threads/t-0123456789ab\n", DEFAULT_LEVER_CGROUP_PATH)
                .as_deref(),
            Some("t-0123456789ab")
        );
        assert_eq!(
            thread_id_from_proc_cgroup_under("0::/crowbar-lever/threads/t-0123456789ab", DEFAULT_LEVER_CGROUP_PATH)
                .as_deref(),
            Some("t-0123456789ab")
        );
        assert_eq!(
            thread_id_from_proc_cgroup_under(
                "0::/crowbar-lever/threads/t-0123456789ab/worker\n",
                DEFAULT_LEVER_CGROUP_PATH
            )
            .as_deref(),
            Some("t-0123456789ab")
        );
        assert_eq!(
            thread_id_from_proc_cgroup_under(
                "0::/crowbar-lever/threads/t-0123456789ab/a/b.scope/sub 1\n",
                DEFAULT_LEVER_CGROUP_PATH
            )
            .as_deref(),
            Some("t-0123456789ab")
        );
        let hybrid = "\
12:pids:/user.slice/user-1003.slice
1:name=systemd:/crowbar-lever/threads/t-ignored-v1
0::/crowbar-lever/threads/t-real12345678/nested
";
        assert_eq!(
            thread_id_from_proc_cgroup_under(hybrid, DEFAULT_LEVER_CGROUP_PATH).as_deref(),
            Some("t-real12345678")
        );
    }

    #[test]
    fn non_utf8_cgroup_bytes_do_not_error_and_only_affect_v2_line() {
        let hybrid_non_utf8_v1 = b"1:name=systemd:/bad-\xff-name\n0::/crowbar-lever/threads/t-0123456789ab\n";
        assert_eq!(
            thread_id_from_proc_cgroup_bytes_under(hybrid_non_utf8_v1, DEFAULT_LEVER_CGROUP_PATH).as_deref(),
            Some("t-0123456789ab")
        );

        assert_eq!(
            thread_id_from_proc_cgroup_bytes_under(b"0::/other-\xff\n", DEFAULT_LEVER_CGROUP_PATH),
            None
        );
        assert_eq!(
            thread_id_from_proc_cgroup_bytes_under(
                b"0::/crowbar-lever/threads/t-0123456789ab/sub-\xff\n",
                DEFAULT_LEVER_CGROUP_PATH
            ),
            None
        );
    }

    #[test]
    fn lever_leaf_and_non_thread_processes_return_none() {
        let lever_leaf = format!("0::{DEFAULT_LEVER_CGROUP_PATH}/{LEVER_LEAF_NAME}\n");
        let lever_nested = format!("0::{DEFAULT_LEVER_CGROUP_PATH}/{LEVER_LEAF_NAME}/child\n");
        let lever_spoof = format!("0::{DEFAULT_LEVER_CGROUP_PATH}/{LEVER_LEAF_NAME}/threads/t-0123456789ab\n");
        for content in [
            lever_leaf.as_str(),
            lever_nested.as_str(),
            lever_spoof.as_str(),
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
                thread_id_from_proc_cgroup_under(content, DEFAULT_LEVER_CGROUP_PATH),
                None,
                "expected None for {content:?}"
            );
        }
    }

    #[test]
    fn malformed_and_spoofed_paths_outside_lever_subtree_return_none() {
        for content in [
            "",
            "\n",
            "1:name=systemd:/crowbar-lever/threads/t-0123456789ab\n0::/user.slice/session-1.scope\n",
            "12:pids:/crowbar-lever/threads/t-0123456789ab\n",
            "1::/crowbar-lever/threads/t-0123456789ab\n",
            "10::/crowbar-lever/threads/t-0123456789ab\n",
            "0:cpu:/crowbar-lever/threads/t-0123456789ab\n",
            "::/crowbar-lever/threads/t-0123456789ab\n",
            "0::/crowbar-lever/threads/t-0123456789ab/sub\nbad\n",
            "0::/crowbar-lever/threads/t-0123456789ab\n/../../lever\n",
            "0::/crowbar-lever/threads/t-0123456789ab\n\n",
            "garbage\n0::/crowbar-lever/threads/t-0123456789ab\n",
            "0:cpu:/other\n0::/crowbar-lever/threads/t-0123456789ab\n",
            "1:pids:relative/path\n0::/crowbar-lever/threads/t-0123456789ab\n",
            " 0::/crowbar-lever/threads/t-0123456789ab\n",
            "0::crowbar-lever/threads/t-0123456789ab\n",
            "0::/crowbar-lever/threads/t-0123456789ab \n",
            "0::/crowbar-lever/threads/t-0123456789ab\r\n",
            "0::/crowbar-lever/threads/t-111111111111\n0::/crowbar-lever/threads/t-222222222222\n",
            "0::/user.slice\n0::/crowbar-lever/threads/t-111111111111\n",
            "0::/other/crowbar-lever/threads/t-0123456789ab\n",
            "0::/user.slice/crowbar-lever/threads/t-0123456789ab\n",
            "0::/crowbar-lever-evil/threads/t-0123456789ab\n",
            "0::/crowbar-lever/threads-evil/t-0123456789ab\n",
            "0::/crowbar-lever/threads2/t-0123456789ab\n",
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
            "0::/crowbar-lever/threads/t-0123456789ab (deleted)\n",
            "0::/crowbar-lever/threads/t-0123456789ab/worker (deleted)\n",
            "0::/crowbar-lever/threads/t-0123456789ab/sub\0bad\n",
            "0::/crowbar-lever/threads/t-0123456789ab/sub\r\n",
        ] {
            assert_eq!(
                thread_id_from_proc_cgroup_under(content, DEFAULT_LEVER_CGROUP_PATH),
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
        assert_eq!(thread_id_from_proc_cgroup_under(&line, DEFAULT_LEVER_CGROUP_PATH), None);

        assert_eq!(
            cgroup_path_from_dir(Path::new("/sys/fs/cgroup/crowbar-lever/")).as_deref(),
            Some("/crowbar-lever")
        );

        for bad_dir in [
            "/sys/fs/cgroup",
            "/sys/fs/cgroup/",
            "/sys/fs/cgroup-evil/crowbar-lever",
            "/tmp/crowbar-lever",
            "/sys/fs/cgroup/./crowbar-lever",
            "/sys/fs/cgroup/crowbar-lever/.",
            "/sys/fs/cgroup/crowbar-lever/./sub",
            "/sys/fs/cgroup/crowbar-lever//sub",
            "/sys/fs/cgroup/crowbar-lever//",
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
            "/crowbar-lever/.",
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
    fn thread_id_for_pid_handles_live_process_invalid_inputs_and_missing_pid() {
        let pid = std::process::id();
        // May return Ok(Some(_)) inside a CrowbarOS thread or Ok(None) on host, so only assert is_ok().
        assert!(thread_id_for_pid_under(pid, DEFAULT_LEVER_CGROUP_PATH).is_ok());

        assert_eq!(
            thread_id_for_pid_under(pid, "/crowbar-lever-unit-test-nonexistent").unwrap(),
            None
        );

        assert_eq!(
            thread_id_for_pid_under(0, DEFAULT_LEVER_CGROUP_PATH)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            thread_id_for_pid_under(pid, "/crowbar-lever/").unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );

        assert_eq!(
            thread_id_for_pid_under(u32::MAX, DEFAULT_LEVER_CGROUP_PATH)
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn caller_classification_distinguishes_thread_lever_and_other() {
        assert_eq!(
            caller_from_proc_cgroup_under("0::/crowbar-lever/threads/t-0123456789ab\n", DEFAULT_LEVER_CGROUP_PATH),
            CgroupCaller::Thread("t-0123456789ab".to_string())
        );
        assert_eq!(
            caller_from_proc_cgroup_under(
                "0::/crowbar-lever/threads/t-0123456789ab/worker\n",
                DEFAULT_LEVER_CGROUP_PATH
            ),
            CgroupCaller::Thread("t-0123456789ab".to_string())
        );
        assert_eq!(
            caller_from_proc_cgroup_under("0::/crowbar-lever/lever\n", DEFAULT_LEVER_CGROUP_PATH),
            CgroupCaller::Lever
        );
        assert_eq!(
            caller_from_proc_cgroup_under("0::/crowbar-lever/lever/child\n", DEFAULT_LEVER_CGROUP_PATH),
            CgroupCaller::Lever
        );
        for under in [
            "0::/crowbar-lever/lever-evil\n",
            "0::/crowbar-lever/lever/\n",
            "0::/crowbar-lever/lever/..\n",
            "0::/crowbar-lever/lever (deleted)\n",
            "0::/crowbar-lever/lever/child (deleted)\n",
            "0::/crowbar-lever\n",
            "0::/crowbar-lever/threads\n",
            "0::/crowbar-lever/threads/not.a.thread\n",
            "0::/crowbar-lever/threads/t-0123456789ab/..\n",
            "0::/crowbar-lever/threads/t-0123456789ab (deleted)\n",
            "0::/crowbar-lever/made-by-a-thread\n",
            "",
            "0::/a\n0::/b\n",
        ] {
            assert_eq!(
                caller_from_proc_cgroup_under(under, DEFAULT_LEVER_CGROUP_PATH),
                CgroupCaller::UnderLever,
                "for {under:?}"
            );
        }
        for other in ["0::/crowbar-lever-evil\n", "0::/user.slice/user-1003.slice\n", "0::/\n"] {
            assert_eq!(
                caller_from_proc_cgroup_under(other, DEFAULT_LEVER_CGROUP_PATH),
                CgroupCaller::Other,
                "for {other:?}"
            );
        }
    }

    #[test]
    fn a_group_inside_levers_subtree_with_a_name_that_is_not_utf8_is_the_agents_side() {
        let mut inside = b"0::/crowbar-lever/threads/t-0123456789ab/".to_vec();
        inside.extend_from_slice(&[0xff, 0xfe]);
        inside.push(b'\n');
        assert_eq!(
            caller_from_proc_cgroup_bytes_under(&inside, DEFAULT_LEVER_CGROUP_PATH),
            CgroupCaller::UnderLever
        );
        let mut outside = b"0::/user.slice/".to_vec();
        outside.extend_from_slice(&[0xff, 0xfe]);
        outside.push(b'\n');
        assert_eq!(
            caller_from_proc_cgroup_bytes_under(&outside, DEFAULT_LEVER_CGROUP_PATH),
            CgroupCaller::Other
        );
        let mut beside = b"0::/crowbar-lever".to_vec();
        beside.extend_from_slice(&[0xff]);
        beside.push(b'\n');
        assert_eq!(
            caller_from_proc_cgroup_bytes_under(&beside, DEFAULT_LEVER_CGROUP_PATH),
            CgroupCaller::Other
        );
    }

    #[test]
    fn caller_for_peer_and_fdinfo_parser_work_on_live_socket() {
        use std::os::unix::net::UnixStream;

        assert_eq!(parse_fdinfo_pid("pos:\t0\nPid:\t4242\nNSpid:\t4242\n"), Some(4242));
        assert_eq!(parse_fdinfo_pid("Pid:\t-1\n"), None);
        assert_eq!(parse_fdinfo_pid("Pid:\t0\n"), None);
        assert_eq!(parse_fdinfo_pid("pos:\t0\n"), None);

        let (ours, _theirs) = UnixStream::pair().unwrap();
        let pid = std::process::id();
        assert_eq!(
            caller_for_peer_under(&ours, pid, "/crowbar-lever-unit-test-nonexistent").unwrap(),
            CgroupCaller::Other
        );
        assert_eq!(
            caller_for_peer_under(&ours, 0, DEFAULT_LEVER_CGROUP_PATH)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn each_control_group_file_names_the_thread_fulcrums_contract_gives_it() {
        let dir = Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../compositor/tests/fixtures/thread-cgroup/"
        ));
        let threads: std::collections::BTreeMap<String, Option<String>> =
            serde_json::from_str(&std::fs::read_to_string(dir.join("threads.json")).unwrap()).unwrap();
        assert!(!threads.is_empty());

        for (file, thread) in &threads {
            let content = std::fs::read(dir.join(file)).unwrap();
            assert_eq!(
                thread_id_from_proc_cgroup_under(std::str::from_utf8(&content).unwrap(), DEFAULT_LEVER_CGROUP_PATH),
                *thread,
                "{file}"
            );
            let caller = caller_from_proc_cgroup_bytes_under(&content, DEFAULT_LEVER_CGROUP_PATH);
            match thread {
                Some(thread) => assert_eq!(caller, CgroupCaller::Thread(thread.clone()), "{file}"),
                None => assert!(!matches!(caller, CgroupCaller::Thread(_)), "{file}: {caller:?}"),
            }
            assert_eq!(caller == CgroupCaller::StartedByBus, file == "bus.cgroup", "{file}");
        }

        let held: std::collections::BTreeSet<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|file| file != "README.md" && file != "threads.json")
            .collect();
        assert_eq!(held, threads.into_keys().collect());
    }
}
