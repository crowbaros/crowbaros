//! Process tree discovery, orphan reaping, pidfd monitoring, netlink proc events, and group killing.

use super::fds::poll;
use super::spawn::worker_children;
use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, waitid};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[cfg(test)]
type OnOpen = (u32, Box<dyn FnOnce()>);

#[cfg(test)]
thread_local! {
    static PROCESS_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static CHILD_LISTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static REFUSE_SIGNALS_TO: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
    pub(crate) static REFUSED_STOPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static AFTER_PIDFD_OPEN: std::cell::Cell<Option<OnOpen>> = const { std::cell::Cell::new(None) };
    pub(crate) static AFTER_HARNESS_SCAN: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
    static NO_CHILD_LISTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(crate) fn disable_child_lists_for_test() {
    NO_CHILD_LISTS.set(true);
}

#[cfg(test)]
pub(crate) fn take_process_scans_for_test() -> usize {
    PROCESS_SCANS.take()
}

pub(crate) fn limit_allocator_arenas() {
    #[cfg(target_env = "gnu")]
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 1);
    }
}

/// Every process under `pid`, read from `/proc`: its children, theirs, and so
/// on. A process that left the tree (one whose parent ended before it) is not
/// found.
pub fn descendants(pid: u32) -> Vec<u32> {
    ProcessTree::current(|tree| tree.descendants(pid))
}

fn unavailable_working_folder(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied | io::ErrorKind::NotConnected
    ) || error.raw_os_error() == Some(libc::ESRCH)
}

fn idle_harness_processes(harnesses: &[(u32, u64)]) -> HashMap<u32, u64> {
    use std::os::unix::fs::MetadataExt;

    let mut idle: HashMap<_, _> = harnesses.iter().copied().collect();
    if idle.is_empty() {
        return idle;
    }
    let Ok(lever) = std::fs::metadata("/proc/self/exe") else {
        return idle;
    };
    ProcessTree::current(|tree| {
        for &(root, began) in harnesses {
            if start_time(root) != Some(began) {
                continue;
            }
            for pid in tree.descendants(root) {
                if let Some(started) = start_time(pid)
                    && started >= began
                    && is_mcp_bridge_process(pid, None)
                    && std::fs::metadata(format!("/proc/{pid}/exe"))
                        .is_ok_and(|exe| (exe.dev(), exe.ino()) == (lever.dev(), lever.ino()))
                {
                    idle.insert(pid, started);
                }
            }
        }
    });
    idle
}

pub(crate) fn working_folders_except(harnesses: &[(u32, u64)]) -> io::Result<HashSet<(u64, u64)>> {
    use std::os::unix::fs::MetadataExt;

    let idle = idle_harness_processes(harnesses);
    let mut folders = HashSet::new();
    for entry in std::fs::read_dir("/proc")? {
        let entry = entry?;
        let Some(pid) = entry.file_name().to_str().and_then(|name| name.parse::<u32>().ok()) else {
            continue;
        };
        if idle.get(&pid).is_some_and(|&began| start_time(pid) == Some(began)) {
            continue;
        }
        match std::fs::metadata(entry.path().join("cwd")) {
            Ok(dir) => {
                folders.insert((dir.dev(), dir.ino()));
            }
            Err(e) if unavailable_working_folder(&e) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(folders)
}

thread_local! {
    static CLEANUP: RefCell<Option<Cleanup>> = const { RefCell::new(None) };
}

struct Cleanup {
    began: Instant,
    snapshot: OnceCell<ProcessTree>,
    missing_lists: OnceCell<bool>,
}

#[must_use]
pub(crate) struct CleanupPass {
    pub(crate) began: Instant,
    owner: bool,
    cached: bool,
}

impl CleanupPass {
    pub(crate) fn process_scan_complete(&self) -> bool {
        ProcessTree::current(|tree| !(tree.incomplete.get() || self.cached && tree.reused_children.get()))
    }
}

impl Drop for CleanupPass {
    fn drop(&mut self) {
        if self.owner {
            CLEANUP.take();
        }
    }
}

pub(crate) fn cleanup_pass() -> CleanupPass {
    CLEANUP.with_borrow_mut(|slot| {
        if let Some(pass) = slot {
            return CleanupPass {
                began: pass.began,
                owner: false,
                cached: pass.snapshot.get().is_some(),
            };
        }
        let began = Instant::now();
        *slot = Some(Cleanup {
            began,
            snapshot: OnceCell::new(),
            missing_lists: OnceCell::new(),
        });
        CleanupPass {
            began,
            owner: true,
            cached: false,
        }
    })
}

pub(crate) fn cleanup_started() -> Option<Instant> {
    CLEANUP.with_borrow(|pass| pass.as_ref().map(|pass| pass.began))
}

fn needs_fresh_scan() -> bool {
    CLEANUP.with_borrow(|pass| {
        pass.as_ref().is_some_and(|pass| {
            *pass.missing_lists.get_or_init(|| {
                #[cfg(test)]
                if NO_CHILD_LISTS.get() {
                    return true;
                }
                std::fs::File::open("/proc/thread-self/children").is_err()
            })
        })
    })
}

#[derive(Default)]
struct ProcessTree {
    incomplete: Cell<bool>,
    reused_children: Cell<bool>,
    exited: HashSet<(u32, u64)>,
    live_sessions: HashSet<u32>,
    children: HashMap<u32, Vec<u32>>,
    groups: HashMap<u32, Vec<(u32, u64)>>,
}

impl ProcessTree {
    fn current<R>(inspect: impl FnOnce(&Self) -> R) -> R {
        CLEANUP.with_borrow(|pass| match pass {
            Some(pass) => inspect(pass.snapshot.get_or_init(Self::read)),
            None => inspect(&Self::read()),
        })
    }

    fn for_harness(harness: u32, keep: &[u32], workers: &[u32]) -> Self {
        Self::for_group(harness, harness, keep, workers)
    }

    fn for_group(group: u32, session: u32, keep: &[u32], workers: &[u32]) -> Self {
        CLEANUP.with_borrow(|pass| {
            let Some(pass) = pass else {
                return Self::read();
            };
            let snapshot = pass.snapshot.get_or_init(Self::read);
            let mut seen = excluded_pids(snapshot, Some(group), keep, workers);
            let mut roots = vec![group];
            roots.extend(snapshot.groups.get(&group).into_iter().flatten().map(|&(pid, _)| pid));
            let mut tree = Self::default();
            tree.refresh_branches(snapshot, &mut seen, roots);
            let adopted = own_children()
                .into_iter()
                .filter(|pid| !seen.contains(pid) && tree.may_belong_to_group(*pid, group, session))
                .collect();
            tree.refresh_branches(snapshot, &mut seen, adopted);
            if tree.incomplete.get() {
                snapshot.incomplete.set(true);
            }
            tree
        })
    }

    fn refresh_branches(&mut self, snapshot: &Self, seen: &mut HashSet<u32>, mut next: Vec<u32>) {
        while let Some(pid) = next.pop() {
            if seen.insert(pid) {
                self.record(pid);
                next.extend(task_children(pid).unwrap_or_else(|| snapshot.cached_children(pid)));
            }
        }
    }

    fn cached_children(&self, pid: u32) -> Vec<u32> {
        if !pid_is_dead(pid) {
            self.reused_children.set(true);
        }
        self.children.get(&pid).cloned().unwrap_or_default()
    }

    fn may_belong_to_group(&self, pid: u32, group_id: u32, session_id: u32) -> bool {
        let Some(pid) = single_process(pid).and_then(Pid::from_raw) else {
            return false;
        };
        if rustix::process::getpgid(Some(pid))
            .ok()
            .is_none_or(|group| group.as_raw_pid() as u32 == group_id)
        {
            return true;
        }
        rustix::process::getsid(Some(pid)).ok().is_none_or(|session| {
            let session = session.as_raw_pid() as u32;
            session == session_id || self.groups.contains_key(&session)
        })
    }

    fn read() -> Self {
        let mut tree = Self::default();
        #[cfg(test)]
        PROCESS_SCANS.set(PROCESS_SCANS.get() + 1);
        let Ok(entries) = std::fs::read_dir("/proc") else {
            tree.incomplete.set(true);
            return tree;
        };
        for entry in entries {
            let Ok(entry) = entry else {
                tree.incomplete.set(true);
                continue;
            };
            if let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) {
                tree.record(pid);
            }
        }
        tree
    }

    fn record(&mut self, pid: u32) {
        let Some(stat) = read_stat(pid) else {
            if !pid_is_dead(pid) {
                self.incomplete.set(true);
            }
            return;
        };
        let Some((_, rest)) = stat.rsplit_once(')') else { return };
        let mut fields = rest.split_ascii_whitespace();
        let live = live_process(fields.clone());
        fields.next();
        if let Some(parent) = fields.next().and_then(|p| p.parse::<u32>().ok()) {
            self.children.entry(parent).or_default().push(pid);
        }
        if let Some(group) = fields.next().and_then(|p| p.parse::<u32>().ok())
            && let Some(started) = crowbar_ipc::process::start_time_from(&stat)
        {
            if live {
                self.groups.entry(group).or_default().push((pid, started));
                if let Some(session) = fields.next().and_then(|p| p.parse().ok()) {
                    self.live_sessions.insert(session);
                } else {
                    self.incomplete.set(true);
                }
            } else {
                self.exited.insert((pid, started));
            }
        }
    }

    fn exited_without_survivors(&self, member: GroupMember) -> bool {
        self.exited.contains(&(member.pid, member.started)) && !self.live_sessions.contains(&member.session)
    }

    fn descendants(&self, pid: u32) -> Vec<u32> {
        if !self.children.contains_key(&pid) {
            return Vec::new();
        }
        let mut found = Vec::new();
        let mut seen = HashSet::from([pid]);
        let mut next = vec![pid];
        while let Some(parent) = next.pop() {
            for &child in self.children.get(&parent).into_iter().flatten() {
                if seen.insert(child) {
                    found.push(child);
                    next.push(child);
                }
            }
        }
        found
    }
}

/// Makes Lever the parent of every process its harness leaves behind: one
/// whose parent ends before it comes to Lever, and not to the system, so a
/// Stop the harness ignores still finds it.
pub fn become_subreaper() -> io::Result<()> {
    // SAFETY: `prctl(PR_SET_CHILD_SUBREAPER)` only sets a flag on Lever.
    if unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Lever's own children, read from `/proc/self/task/*/children` when the kernel
/// exposes `CONFIG_PROC_CHILDREN`, falling back to scanning `/proc` by `ppid`
/// on kernels built without it.
fn own_children() -> Vec<u32> {
    task_children(std::process::id())
        .unwrap_or_else(|| ProcessTree::current(|tree| tree.cached_children(std::process::id())))
}

fn task_children(pid: u32) -> Option<Vec<u32>> {
    #[cfg(test)]
    CHILD_LISTS.set(CHILD_LISTS.get() + 1);
    #[cfg(test)]
    if NO_CHILD_LISTS.get() {
        return None;
    }
    let mut found = Vec::new();
    let mut saw_children_file = false;
    for task in std::fs::read_dir(format!("/proc/{pid}/task")).ok()? {
        let children = std::fs::read_to_string(task.ok()?.path().join("children")).ok()?;
        saw_children_file = true;
        found.extend(children.split_whitespace().filter_map(|p| p.parse::<u32>().ok()));
    }
    saw_children_file.then_some(found)
}

/// Returns `true` when `pid` (alive or zombie) belongs to the POSIX process
/// group `pgid` started at `started` (or has `ppid == pgid`).
pub fn pid_in_process_group_including_zombie(pid: u32, pgid: u32, started: u64) -> bool {
    LiveProcess::including_zombie(pid).is_some_and(|process| process.in_group_or_child((pgid, started)))
}

/// How a process ended, decoded from a Linux wait status (`waitpid`,
/// `PIDFD_INFO_EXIT`, or `/proc/<pid>/stat` field 52).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessExitStatus {
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
}

/// Decodes a raw Linux wait status integer into an exit code or terminating signal.
pub fn decode_wait_status(raw: libc::c_int) -> ProcessExitStatus {
    if libc::WIFEXITED(raw) {
        ProcessExitStatus {
            exit_code: Some(libc::WEXITSTATUS(raw)),
            signal: None,
        }
    } else if libc::WIFSIGNALED(raw) {
        ProcessExitStatus {
            exit_code: None,
            signal: Some(libc::WTERMSIG(raw)),
        }
    } else {
        ProcessExitStatus {
            exit_code: None,
            signal: None,
        }
    }
}

/// Standard POSIX name for a terminating signal number, when known.
pub fn signal_label(sig: i32) -> Option<&'static str> {
    match sig {
        libc::SIGHUP => Some("SIGHUP"),
        libc::SIGINT => Some("SIGINT"),
        libc::SIGQUIT => Some("SIGQUIT"),
        libc::SIGILL => Some("SIGILL"),
        libc::SIGTRAP => Some("SIGTRAP"),
        libc::SIGABRT => Some("SIGABRT"),
        libc::SIGBUS => Some("SIGBUS"),
        libc::SIGFPE => Some("SIGFPE"),
        libc::SIGKILL => Some("SIGKILL"),
        libc::SIGUSR1 => Some("SIGUSR1"),
        libc::SIGSEGV => Some("SIGSEGV"),
        libc::SIGUSR2 => Some("SIGUSR2"),
        libc::SIGPIPE => Some("SIGPIPE"),
        libc::SIGALRM => Some("SIGALRM"),
        libc::SIGTERM => Some("SIGTERM"),
        _ => None,
    }
}

/// Metadata captured for an orphaned descendant right before Lever reaps it
/// via `waitpid`, so Lever can attribute its exit to the owning thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReapedOrphan {
    pub pid: u32,
    pub command: Option<String>,
    pub pgrp: Option<u32>,
    pub session: Option<u32>,
    pub start_time: Option<u64>,
    pub proc_cgroup: Option<String>,
    pub status: ProcessExitStatus,
}

fn no_exit_pending(which: WaitId<'_>) -> bool {
    let options = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    matches!(waitid(which, options), Ok(None) | Err(rustix::io::Errno::CHILD))
}

/// Waits for each orphan of Lever's that has ended, returning metadata and
/// exit status for every one reaped.
///
/// An orphan is a child that came to Lever when its parent ended. Every
/// process a harness leaves runs outside Lever's own process group, because
/// each harness and worker child starts in a group of its own. So a child in
/// Lever's group is one Lever started, and is left for the code that started
/// it to wait for, as are the harnesses in `keep` and the worker children.
pub fn reap_orphans_with_info(keep: &[u32]) -> Vec<ReapedOrphan> {
    reap_with_snapshot(keep, |_, _, _, _| ())
        .into_iter()
        .map(|(orphan, ())| orphan)
        .collect()
}

pub(crate) fn reap_with_snapshot<T>(
    keep: &[u32],
    snapshot: impl Fn(u32, Option<GroupMember>, Option<&str>, &[u32]) -> T,
) -> Vec<(ReapedOrphan, T)> {
    if no_exit_pending(WaitId::All) {
        return Vec::new();
    }
    // Hold WORKER_CHILDREN lock across reaping so newly spawned worker children are not misclassified.
    let workers = worker_children();
    let protected = [keep, workers.as_slice()].concat();
    let own_group = process_group(std::process::id());
    let mut reaped = Vec::new();
    let me = std::process::id();
    let candidates = task_children(me).unwrap_or_else(|| descendants(me));
    for pid in candidates {
        if protected.contains(&pid) {
            continue;
        }
        if let Some(child) = single_process(pid).and_then(Pid::from_raw)
            && no_exit_pending(WaitId::Pid(child))
        {
            continue;
        }
        // Snapshot /proc/<pid> before waitpid(WNOHANG) while the process is still a zombie so metadata remains readable.
        let stat = read_stat(pid);
        let fields = stat.as_deref().and_then(stat_fields_from);
        let pgrp = fields
            .as_ref()
            .and_then(|f| f.get(2))
            .and_then(|p| p.parse::<u32>().ok());
        if pgrp.is_none() || pgrp == own_group {
            continue;
        }
        let command = process_command(pid);
        let started = stat.as_deref().and_then(crowbar_ipc::process::start_time_from);
        let proc_cgroup = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok();
        let session = fields.as_ref().and_then(|f| f.get(3)?.parse().ok());
        let member = GroupMember::from_parts(pid, pgrp, session, started);
        let captured = snapshot(pid, member, proc_cgroup.as_deref(), &protected);

        let mut status = 0;
        // SAFETY: waiting, without blocking, for a child of Lever's.
        let rc = unsafe { libc::waitpid(pid as libc::pid_t, &mut status, libc::WNOHANG) };
        if rc == pid as libc::pid_t {
            reaped.push((
                ReapedOrphan {
                    pid,
                    command,
                    pgrp,
                    session,
                    start_time: started,
                    proc_cgroup,
                    status: decode_wait_status(status),
                },
                captured,
            ));
        }
    }
    reaped
}

/// Waits for each orphan of Lever's that has ended, as
/// [`reap_orphans_with_info`] does. What a harness left behind comes to
/// Lever, and is taken when it ends.
pub fn reap_orphans(keep: &[u32]) {
    let _ = reap_orphans_with_info(keep);
}

/// Command name of `pid` from `/proc/<pid>/comm`, trimmed of its trailing newline.
pub fn process_command(pid: u32) -> Option<String> {
    let raw = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Reads the exit status of a zombie/dead process from `/proc/<pid>/stat`
/// field 52 (`exit_code`, Linux 3.5+), returning `None` if the process is still
/// running or already reaped.
fn proc_exit_status(pid: u32) -> Option<ProcessExitStatus> {
    let stat = read_stat(pid)?;
    let fields = stat_fields_from(&stat)?;
    let state = fields.first()?.chars().next()?;
    if !matches!(state, 'Z' | 'X') {
        return None;
    }
    // Field 52 in `/proc/<pid>/stat` is index 49 after `)` (field 3 is index 0).
    let raw: libc::c_int = fields.get(49)?.parse().ok()?;
    Some(decode_wait_status(raw))
}

/// Version-0 layout of `struct pidfd_info` (`PIDFD_INFO_SIZE_VER0 == 64`) from
/// `<linux/pidfd.h>` for `PIDFD_GET_INFO` (`PIDFD_INFO_EXIT`, Linux 6.15+).
#[repr(C)]
struct PidfdInfoV0 {
    mask: u64,
    cgroupid: u64,
    pid: u32,
    tgid: u32,
    ppid: u32,
    ruid: u32,
    rgid: u32,
    euid: u32,
    egid: u32,
    suid: u32,
    sgid: u32,
    fsuid: u32,
    fsgid: u32,
    exit_code: i32,
}

const PIDFD_INFO_EXIT: u64 = 1 << 3;
const _: () = assert!(std::mem::size_of::<PidfdInfoV0>() == 64);
// `_IOWR(0xFF, 11, sizeof(PidfdInfoV0))` on Linux asm-generic ioctl encoding.
const PIDFD_GET_INFO_VER0: libc::c_ulong =
    (3u64 << 30 | (std::mem::size_of::<PidfdInfoV0>() as u64) << 16 | (0xFFu64 << 8) | 11u64) as libc::c_ulong;

fn pidfd_get_exit_status(fd: RawFd) -> Option<ProcessExitStatus> {
    let mut info = PidfdInfoV0 {
        mask: PIDFD_INFO_EXIT,
        cgroupid: 0,
        pid: 0,
        tgid: 0,
        ppid: 0,
        ruid: 0,
        rgid: 0,
        euid: 0,
        egid: 0,
        suid: 0,
        sgid: 0,
        fsuid: 0,
        fsgid: 0,
        exit_code: 0,
    };
    // SAFETY: `fd` is a valid open pidfd and `info` matches `PIDFD_INFO_SIZE_VER0`.
    let rc = unsafe { libc::ioctl(fd, PIDFD_GET_INFO_VER0 as _, &mut info) };
    if rc == 0 && (info.mask & PIDFD_INFO_EXIT) != 0 {
        Some(decode_wait_status(info.exit_code))
    } else {
        None
    }
}

fn exit_status_across_reap(
    read_zombie: impl FnOnce() -> Option<ProcessExitStatus>,
    read_pidfd: impl FnOnce() -> Option<ProcessExitStatus>,
) -> Option<ProcessExitStatus> {
    let zombie = read_zombie();
    read_pidfd().or(zombie)
}

/// The original process group of a harness, identified by its leader’s pidfd.
pub struct GroupHandle {
    pub(crate) session: u32,
    group_probe_supported: bool,
    leader: PidFd,
}

impl GroupHandle {
    pub(crate) fn capture(pid: u32, started: u64) -> Option<Arc<Self>> {
        let leader = PidFd::open(pid).ok()?;
        let process = LiveProcess::including_zombie(pid)?;
        (process.started == started && process.group == pid).then(|| {
            Arc::new(Self {
                session: process.session,
                group_probe_supported: Self::probe(&leader).is_ok(),
                leader,
            })
        })
    }

    pub(crate) fn current(handle: Option<&Self>, (pid, started): (u32, u64)) -> io::Result<bool> {
        if let Some(handle) = handle
            && let Ok(present) = handle.present()
        {
            return Ok(present);
        }
        if started != 0
            && let Some(now) = start_time(pid)
        {
            return Ok(now == started);
        }
        if group_gone(pid) {
            return Ok(false);
        }
        note_unreadable_process(pid);
        Err(io::Error::other("Could not verify the original process group."))
    }

    fn probe(leader: &PidFd) -> io::Result<()> {
        let rc = unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                leader.raw_fd(),
                0,
                std::ptr::null::<libc::siginfo_t>(),
                libc::PIDFD_SIGNAL_PROCESS_GROUP,
            )
        };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        #[cfg(test)]
        if refused(leader.pid, 0) {
            return Err(io::Error::from_raw_os_error(libc::EPERM));
        }
        Ok(())
    }

    pub(crate) fn present(&self) -> io::Result<bool> {
        let Err(error) = Self::probe(&self.leader) else {
            return Ok(true);
        };
        match error.raw_os_error() {
            Some(libc::ESRCH) => Ok(false),
            Some(libc::EPERM) if self.group_probe_supported => Ok(true),
            _ => Err(error),
        }
    }
}

/// Non-blocking Linux `pidfd` handle that becomes `POLLIN`-readable as soon as
/// its process exits, allowing Lever to wait on a thread's process without
/// busy-polling and read its exit status even after its parent reaps it on
/// Linux 6.15+ (with `/proc/<pid>/stat` fallback on older kernels).
pub struct PidFd {
    fd: OwnedFd,
    pid: u32,
}

impl PidFd {
    /// Opens a non-blocking `pidfd` for `pid`.
    pub fn open(pid: u32) -> io::Result<Self> {
        let flags = libc::O_NONBLOCK as libc::c_uint;
        // SAFETY: `SYS_pidfd_open` returns a new `O_CLOEXEC` file descriptor or -1.
        let raw = unsafe { libc::syscall(libc::SYS_pidfd_open, pid as libc::pid_t, flags) };
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `raw` is a freshly opened valid descriptor owned by `Self`.
        let fd = unsafe { OwnedFd::from_raw_fd(raw as RawFd) };
        #[cfg(test)]
        if let Some((target, after)) = AFTER_PIDFD_OPEN.take() {
            if pid == target {
                after();
            } else {
                AFTER_PIDFD_OPEN.set(Some((target, after)));
            }
        }
        Ok(Self { fd, pid })
    }

    pub fn raw_fd(&self) -> RawFd {
        self.fd.as_raw_fd()
    }

    fn current(pid: u32, started: u64) -> Option<Self> {
        let fd = Self::open(pid).ok()?;
        (start_time(pid) == Some(started) && !fd.has_exited()).then_some(fd)
    }

    fn signal_for_stop(&self, signal: Signal) -> bool {
        #[cfg(test)]
        if refused(self.pid, signal.as_raw()) {
            return false;
        }
        rustix::process::pidfd_send_signal(&self.fd, signal).is_ok()
    }

    pub(crate) fn terminate(&self, force: bool) -> io::Result<()> {
        rustix::process::pidfd_send_signal(&self.fd, if force { Signal::KILL } else { Signal::TERM })
            .map_err(Into::into)
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Returns `true` if the watched process has already exited.
    pub fn has_exited(&self) -> bool {
        let mut pfd = [libc::pollfd {
            fd: self.fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        }];
        poll(&mut pfd, 0).is_ok() && (pfd[0].revents & (libc::POLLIN | libc::POLLHUP)) != 0
    }

    /// Reads the exited process's status via `PIDFD_GET_INFO` (`PIDFD_INFO_EXIT`)
    /// or `/proc/<pid>/stat` fallback.
    pub fn read_exit_status(&self) -> Option<ProcessExitStatus> {
        exit_status_across_reap(|| proc_exit_status(self.pid), || pidfd_get_exit_status(self.raw_fd()))
    }
}

/// A fork, an exec or an exit the kernel reported, by process ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcEvent {
    /// `parent` started the process `child`.
    Fork { parent: u32, child: u32 },
    /// The process `pid` began to run another program.
    Exec { pid: u32 },
    /// The first thread of the process `pid` ended, with `status`.
    Exit { pid: u32, status: ProcessExitStatus },
}

/// What one read of [`ProcEvents`] took.
#[derive(Debug, Default)]
pub struct ProcEventBatch {
    pub events: Vec<ProcEvent>,
    /// The kernel dropped events because Lever read too slowly.
    pub lost: bool,
}

const CN_IDX_PROC: u32 = 1;
const CN_VAL_PROC: u32 = 1;
const PROC_CN_MCAST_LISTEN: u32 = 1;
const PROC_CN_MCAST_IGNORE: u32 = 2;
pub(super) const PROC_EVENT_FORK: u32 = 0x1;
pub(super) const PROC_EVENT_EXEC: u32 = 0x2;
pub(super) const PROC_EVENT_EXIT: u32 = 0x8000_0000;
/// `struct nlmsghdr`, then `struct cn_msg`, come before each `struct proc_event`.
pub(super) const NLMSG_HEADER_LEN: usize = 16;
const _: () = assert!(NLMSG_HEADER_LEN == std::mem::size_of::<libc::nlmsghdr>());
pub(super) const CN_MSG_HEADER_LEN: usize = 20;
/// `what`, `cpu` and `timestamp_ns` come before a `struct proc_event`'s data.
pub(super) const PROC_EVENT_DATA_OFFSET: usize = 16;

/// The kernel's process-event connector (`NETLINK_CONNECTOR`, `CN_IDX_PROC`):
/// every fork, exec and exit on the machine, each exit with its status, even
/// for a process its own parent waits for at once. Linux 6.6 and later serve
/// it to an unprivileged process in the first user and process ID namespaces.
/// Where the kernel does not, opening fails or no event comes.
pub struct ProcEvents {
    fd: OwnedFd,
}

fn reserve_process_event_buffer(fd: &OwnedFd) {
    use rustix::net::sockopt::{set_socket_recv_buffer_size, socket_recv_buffer_size};

    const BURST_BYTES: usize = 1024 * 1024;
    if socket_recv_buffer_size(fd).is_ok_and(|size| size < BURST_BYTES) {
        let _ = set_socket_recv_buffer_size(fd, BURST_BYTES);
    }
}

impl ProcEvents {
    /// Opens the connector and asks the kernel to send events.
    pub fn open() -> io::Result<Self> {
        // SAFETY: `socket` returns a new descriptor or -1.
        let raw = unsafe {
            libc::socket(
                libc::AF_NETLINK,
                libc::SOCK_DGRAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
                libc::NETLINK_CONNECTOR,
            )
        };
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `raw` is a freshly opened valid descriptor owned by `Self`.
        let events = Self {
            fd: unsafe { OwnedFd::from_raw_fd(raw) },
        };
        // SAFETY: an all-zero `sockaddr_nl` is valid.
        let mut addr: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
        addr.nl_family = libc::AF_NETLINK as libc::sa_family_t;
        addr.nl_groups = CN_IDX_PROC;
        // SAFETY: `addr` is a valid `sockaddr_nl` of the length given.
        let rc = unsafe {
            libc::bind(
                raw,
                (&raw const addr).cast(),
                std::mem::size_of::<libc::sockaddr_nl>() as libc::socklen_t,
            )
        };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        reserve_process_event_buffer(&events.fd);
        events.send_op(PROC_CN_MCAST_LISTEN)?;
        Ok(events)
    }

    pub fn raw_fd(&self) -> RawFd {
        self.fd.as_raw_fd()
    }

    /// Sends the kernel `op`: to listen, or to stop.
    fn send_op(&self, op: u32) -> io::Result<()> {
        let mut msg = Vec::with_capacity(NLMSG_HEADER_LEN + CN_MSG_HEADER_LEN + 4);
        msg.extend_from_slice(&((NLMSG_HEADER_LEN + CN_MSG_HEADER_LEN + 4) as u32).to_ne_bytes());
        msg.extend_from_slice(&(libc::NLMSG_DONE as u16).to_ne_bytes());
        msg.extend_from_slice(&0u16.to_ne_bytes());
        msg.extend_from_slice(&0u32.to_ne_bytes());
        msg.extend_from_slice(&std::process::id().to_ne_bytes());
        msg.extend_from_slice(&CN_IDX_PROC.to_ne_bytes());
        msg.extend_from_slice(&CN_VAL_PROC.to_ne_bytes());
        msg.extend_from_slice(&0u32.to_ne_bytes());
        msg.extend_from_slice(&0u32.to_ne_bytes());
        msg.extend_from_slice(&4u16.to_ne_bytes());
        msg.extend_from_slice(&0u16.to_ne_bytes());
        msg.extend_from_slice(&op.to_ne_bytes());
        // SAFETY: `msg` is valid for its length.
        let sent = unsafe { libc::send(self.fd.as_raw_fd(), msg.as_ptr().cast(), msg.len(), 0) };
        if sent < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Reads every event that waits, without blocking.
    pub fn read(&self) -> ProcEventBatch {
        let mut batch = ProcEventBatch::default();
        let mut buf = [0u8; 4096];
        loop {
            // SAFETY: an all-zero `sockaddr_nl` is valid.
            let mut from: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
            let mut from_len = std::mem::size_of::<libc::sockaddr_nl>() as libc::socklen_t;
            // SAFETY: `buf` and `from` are valid for the lengths given.
            let got = unsafe {
                libc::recvfrom(
                    self.fd.as_raw_fd(),
                    buf.as_mut_ptr().cast(),
                    buf.len(),
                    0,
                    (&raw mut from).cast(),
                    &mut from_len,
                )
            };
            if got < 0 {
                match io::Error::last_os_error().raw_os_error() {
                    Some(libc::ENOBUFS) => {
                        batch.lost = true;
                        continue;
                    }
                    Some(libc::EINTR) => continue,
                    _ => return batch,
                }
            }
            // Ignore non-kernel netlink senders (kernel port ID is 0).
            if from.nl_pid != 0 {
                continue;
            }
            parse_proc_events(&buf[..got as usize], &mut batch.events);
        }
    }
}

impl Drop for ProcEvents {
    fn drop(&mut self) {
        // Kernel proc-connector reference-counts listeners across socket close, so send IGNORE explicitly.
        let _ = self.send_op(PROC_CN_MCAST_IGNORE);
    }
}

/// Reads each `struct proc_event` out of one datagram of netlink messages.
pub(super) fn parse_proc_events(mut datagram: &[u8], out: &mut Vec<ProcEvent>) {
    let u32_at =
        |bytes: &[u8], at: usize| -> Option<u32> { Some(u32::from_ne_bytes(bytes.get(at..at + 4)?.try_into().ok()?)) };
    while let Some(len) = u32_at(datagram, 0) {
        let len = len as usize;
        if len < NLMSG_HEADER_LEN || len > datagram.len() {
            return;
        }
        let event = datagram
            .get(NLMSG_HEADER_LEN + CN_MSG_HEADER_LEN..len)
            .unwrap_or_default();
        let data = |at: usize| u32_at(event, PROC_EVENT_DATA_OFFSET + at);
        match u32_at(event, 0) {
            // fork event: parent_pid, parent_tgid, child_pid, child_tgid; only processes have child_pid == child_tgid.
            Some(PROC_EVENT_FORK) => {
                if let (Some(parent), Some(child_pid), Some(child)) = (data(4), data(8), data(12))
                    && child_pid == child
                {
                    out.push(ProcEvent::Fork { parent, child });
                }
            }
            // `exec`: process_pid, process_tgid.
            Some(PROC_EVENT_EXEC) => {
                if let Some(pid) = data(4) {
                    out.push(ProcEvent::Exec { pid });
                }
            }
            // `exit`: process_pid, process_tgid, exit_code, exit_signal.
            Some(PROC_EVENT_EXIT) => {
                if let (Some(thread), Some(pid), Some(code)) = (data(0), data(4), data(8))
                    && thread == pid
                {
                    out.push(ProcEvent::Exit {
                        pid,
                        status: decode_wait_status(code as libc::c_int),
                    });
                }
            }
            _ => {}
        }
        // Messages are aligned to 4 bytes.
        let Some(rest) = datagram.get((len + 3) & !3..) else {
            return;
        };
        datagram = rest;
    }
}

/// Whether the process `pid` still has a thread besides its first. A process
/// whose first thread ended is not over while another runs.
pub fn has_other_threads(pid: u32) -> bool {
    // The 20th field of the stat, `num_threads`; the 3rd after `)` is index 0.
    stat_fields(pid)
        .and_then(|fields| fields.get(17)?.parse::<u32>().ok())
        .is_some_and(|threads| threads > 1)
}

fn read_stat(pid: u32) -> Option<String> {
    let mut stat = std::fs::read(format!("/proc/{pid}/stat")).ok()?;
    let end = stat.iter().rposition(|&byte| byte == b')')?;
    stat.drain(..end);
    String::from_utf8(stat).ok()
}

fn stat_fields_from(stat: &str) -> Option<Vec<&str>> {
    let rest = &stat[stat.rfind(')')? + 1..];
    Some(rest.split_whitespace().collect())
}

/// The fields of a process's `/proc` stat after its command name, or `None`
/// when it is gone.
fn stat_fields(pid: u32) -> Option<Vec<String>> {
    let stat = read_stat(pid)?;
    Some(stat_fields_from(&stat)?.into_iter().map(str::to_string).collect())
}

/// A process's state letter, or `None` when it is gone.
pub(crate) fn process_state(pid: u32) -> Option<char> {
    stat_fields(pid)?.first()?.chars().next()
}

fn live_process<'a>(mut fields: impl Iterator<Item = &'a str>) -> bool {
    match fields.next() {
        None | Some("X") => false,
        Some("Z") => fields
            .nth(16)
            .and_then(|n| n.parse::<u32>().ok())
            .is_some_and(|n| n > 1),
        Some(_) => true,
    }
}

pub(crate) fn note_unreadable_process(pid: u32) {
    if cleanup_started().is_some() && !pid_is_dead(pid) {
        ProcessTree::current(|tree| tree.incomplete.set(true));
    }
}

fn is_live(pid: u32) -> bool {
    let Some(stat) = read_stat(pid) else {
        note_unreadable_process(pid);
        return false;
    };
    stat.rsplit_once(')')
        .is_some_and(|(_, rest)| live_process(rest.split_ascii_whitespace()))
}

fn stopped_or_gone(pid: u32) -> bool {
    let Some(stat) = read_stat(pid) else {
        return pid_is_dead(pid);
    };
    let Some(fields) = stat_fields_from(&stat) else {
        return false;
    };
    if !matches!(fields.first().copied(), Some("T" | "t" | "X" | "Z")) {
        return false;
    }
    let Some(threads) = fields.get(17).and_then(|n| n.parse::<usize>().ok()) else {
        return false;
    };
    if threads == 1 {
        return true;
    }
    let Ok(tasks) = std::fs::read_dir(format!("/proc/{pid}/task")) else {
        return false;
    };
    let mut stopped = 0;
    for task in tasks {
        let Some(tid) = task.ok().and_then(|entry| entry.file_name().to_str()?.parse().ok()) else {
            return false;
        };
        if tid != pid && !matches!(process_state(tid), Some('T' | 't' | 'Z' | 'X')) {
            return false;
        }
        stopped += 1;
    }
    stopped == threads
}

/// Returns `true` when `pid` is Lever's own `crowbar-lever mcp-bridge` helper
/// process, so its lifecycle never falsely triggers an unfiltered
/// `process_exited` wait.
pub(crate) fn is_mcp_bridge_process(pid: u32, command: Option<&str>) -> bool {
    is_harness_helper(command, &command_arguments(pid), &[])
}

fn matches_helper(raw: &[u8], helper: &[&str]) -> bool {
    let Some((program, prefix)) = helper.split_first() else {
        return false;
    };
    let mut argv = raw.split(|&b| b == 0);
    argv.next().and_then(|path| path.rsplit(|&b| b == b'/').next()) == Some(program.as_bytes())
        && prefix.iter().all(|arg| argv.next() == Some(arg.as_bytes()))
}

pub(crate) struct CommandArguments {
    pub(crate) raw: Vec<u8>,
    pub(crate) shared_server: bool,
}

impl CommandArguments {
    pub(crate) fn matches_terminal(&self, terminal: &[&str]) -> bool {
        matches_helper(&self.raw, terminal)
    }
}

pub(crate) fn command_arguments(pid: u32) -> CommandArguments {
    let raw = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    let shared_server = matches_helper(&raw, &["crowbar-lever", super::MCP_SERVER_ARG]);
    CommandArguments { raw, shared_server }
}

pub(crate) fn is_harness_helper(command: Option<&str>, args: &CommandArguments, terminal_helper: &[&str]) -> bool {
    if command == Some("crowbar-lever") || args.shared_server || args.matches_terminal(terminal_helper) {
        return true;
    }
    let mut argv = args.raw.split(|&b| b == 0).filter(|s| !s.is_empty());
    let first = argv.next();
    argv.next() == Some(b"mcp-bridge")
        && first.is_some_and(|exe| String::from_utf8_lossy(exe).contains("crowbar-lever"))
}

pub(crate) fn retired_worker(pid: u32) -> io::Result<Option<u64>> {
    let fd = PidFd::open(pid)?;
    let started = start_time(pid).ok_or(io::ErrorKind::NotFound)?;
    let args = command_arguments(pid);
    let worker = args.shared_server || !is_harness_helper(process_command(pid).as_deref(), &args, &[]);
    if fd.has_exited() {
        return Err(io::ErrorKind::NotFound.into());
    }
    Ok(worker.then_some(started))
}

pub(crate) fn parent_group_session(pid: u32) -> Option<(u32, u32, u32)> {
    let fields = stat_fields(pid)?;
    Some((
        fields.get(1)?.parse().ok()?,
        fields.get(2)?.parse().ok()?,
        fields.get(3)?.parse().ok()?,
    ))
}

pub(crate) fn process_resources(pid: u32) -> Option<(Option<u64>, Option<u64>)> {
    let fields = stat_fields(pid)?;
    let ticks = |index: usize| fields.get(index)?.parse::<u64>().ok();
    let cpu = ticks(11)
        .and_then(|user| user.checked_add(ticks(12)?))
        .and_then(|total| total.checked_mul(1000))
        .and_then(|ms| ms.checked_div(rustix::param::clock_ticks_per_second()));
    let resident = ticks(21).and_then(|pages| pages.checked_mul(rustix::param::page_size() as u64));
    Some((cpu, resident))
}

pub(crate) fn boot_ticks() -> u64 {
    let now = rustix::time::clock_gettime(rustix::time::ClockId::Boottime);
    let hz = rustix::param::clock_ticks_per_second();
    now.tv_sec as u64 * hz + (now.tv_nsec as u64 * hz / 1_000_000_000)
}

/// A process's POSIX process group ID, or `None` when it is gone.
pub fn process_group(pid: u32) -> Option<u32> {
    // The 5th field of `/proc/<pid>/stat`; the 3rd after `)` is index 2.
    stat_fields(pid)?.get(2)?.parse().ok()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct LiveProcess {
    pub(crate) pid: u32,
    pub(crate) parent: u32,
    pub(crate) group: u32,
    pub(crate) session: u32,
    pub(crate) started: u64,
}

#[derive(Clone, Copy)]
pub(crate) struct GroupMember {
    pub(crate) pid: u32,
    pub(crate) group: u32,
    pub(crate) session: u32,
    pub(crate) started: u64,
}

fn current_group(leader: u32, started: u64) -> io::Result<bool> {
    if started == 0 {
        return Ok(false);
    }
    match start_time(leader) {
        Some(birth) => Ok(birth == started),
        None if pid_is_dead(leader) => Ok(true),
        None => {
            note_unreadable_process(leader);
            Err(io::Error::other("Could not identify the process group leader."))
        }
    }
}

impl GroupMember {
    fn from_parts(pid: u32, group: Option<u32>, session: Option<u32>, started: Option<u64>) -> Option<Self> {
        Some(Self {
            pid,
            group: group?,
            session: session?,
            started: started?,
        })
    }

    pub(crate) fn exited(self) -> Option<LiveProcess> {
        let (exited, false) = LiveProcess::identity(self.pid)? else {
            return None;
        };
        (exited.started == self.started && exited.group == self.group && exited.session == self.session)
            .then_some(exited)
    }

    pub(crate) fn survivors_before_reap(
        self,
        protected: &[u32],
        prior_session: impl Fn(u32) -> bool,
    ) -> Option<(Vec<LiveProcess>, bool)> {
        self.exited()?;
        let pass = cleanup_pass();
        let mut tree = ProcessTree::for_group(self.group, self.session, &[], &[]);
        let me = std::process::id();
        let children = if !pass.process_scan_complete()
            && ProcessTree::current(|snapshot| snapshot.incomplete.get() || !snapshot.exited_without_survivors(self))
        {
            tree = ProcessTree::read();
            tree.cached_children(me)
        } else {
            own_children()
        };
        let mut incomplete = tree.incomplete.get();
        let mut found = Vec::new();
        for &(pid, birth) in tree.groups.values().flatten() {
            if pid == self.pid || birth < self.started {
                continue;
            }
            let Some((process, live)) = LiveProcess::identity(pid) else {
                incomplete |= !pid_is_dead(pid);
                continue;
            };
            if live && process.started == birth && process.session == self.session {
                found.push(process);
            }
        }
        let own_group = process_group(me);
        for pid in children {
            if !protected.contains(&pid)
                && let Some(process) = LiveProcess::read(pid)
                && process.parent == me
                && process.started >= self.started
                && process.session != self.session
                && Some(process.group) != own_group
                && process.verified_session_leader().is_none_or(|leader| {
                    self.session == self.pid && leader.started <= self.started && prior_session(leader.pid)
                })
            {
                found.push(process);
            }
        }
        Some((found, incomplete))
    }

    fn matches_birth(pid: u32, started: u64, (leader, birth): (u32, u64)) -> bool {
        birth != 0
            && if pid == leader {
                started == birth
            } else {
                started >= birth
            }
    }

    pub(crate) fn belongs_to(self, group: (u32, u64)) -> io::Result<bool> {
        Ok(self.group == group.0
            && Self::matches_birth(self.pid, self.started, group)
            && (self.pid == self.group || current_group(group.0, group.1)?))
    }
}

impl ReapedOrphan {
    pub(crate) fn member(&self) -> Option<GroupMember> {
        GroupMember::from_parts(self.pid, self.pgrp, self.session, self.start_time)
    }
}

impl LiveProcess {
    pub(crate) fn adopted_children(protected: &[u32]) -> Vec<Self> {
        let me = std::process::id();
        let own_group = process_group(me);
        let workers = worker_children();
        task_children(me)
            .unwrap_or_else(|| ProcessTree::read().cached_children(me))
            .into_iter()
            .filter(|pid| !protected.contains(pid) && !workers.contains(pid))
            .filter_map(Self::read)
            .filter(|process| process.parent == me && Some(process.group) != own_group)
            .collect()
    }

    pub(crate) fn member(self) -> GroupMember {
        GroupMember {
            pid: self.pid,
            group: self.group,
            session: self.session,
            started: self.started,
        }
    }

    pub(crate) fn including_zombie(pid: u32) -> Option<Self> {
        Some(Self::identity(pid)?.0)
    }

    pub(crate) fn in_group_or_child(self, group: (u32, u64)) -> bool {
        (self.group == group.0 || self.parent == group.0)
            && GroupMember {
                group: group.0,
                ..self.member()
            }
            .belongs_to(group)
            .unwrap_or(false)
    }

    pub(crate) fn read(pid: u32) -> Option<Self> {
        let (process, live) = Self::identity(pid)?;
        live.then_some(process)
    }

    fn identity(pid: u32) -> Option<(Self, bool)> {
        let stat = read_stat(pid)?;
        let mut fields = stat.rsplit_once(')')?.1.split_ascii_whitespace();
        let live = live_process(fields.clone());
        let process = Self {
            pid,
            parent: fields.nth(1)?.parse().ok()?,
            group: fields.next()?.parse().ok()?,
            session: fields.next()?.parse().ok()?,
            started: crowbar_ipc::process::start_time_from(&stat)?,
        };
        Some((process, live))
    }

    pub(crate) fn in_harness(mut self, group: (u32, u64), available: impl Fn(Self) -> bool) -> bool {
        let mut seen = HashSet::new();
        while self.started >= group.1 && available(self) {
            if self.pid == group.0 {
                return group.1 != 0 && self.started == group.1;
            }
            if self.group == group.0 {
                return self.member().belongs_to(group).unwrap_or(false);
            }
            if self.parent <= 1 || !seen.insert(self.pid) {
                break;
            }
            let parent = if self.parent == std::process::id() {
                self.verified_session_leader()
            } else {
                self.verified_parent()
            };
            let Some(parent) = parent else { break };
            self = parent;
        }
        false
    }

    pub(crate) fn verified_parent_of_exit(pid: u32) -> Option<Self> {
        let (child, false) = Self::identity(pid)? else {
            return None;
        };
        if child.parent <= 1 || child.parent == std::process::id() {
            return None;
        }
        let parent = Self::read(child.parent)?;
        (parent.started <= child.started && Self::identity(pid) == Some((child, false))).then_some(parent)
    }

    pub(crate) fn verified_session_leader(self) -> Option<Self> {
        self.session_leader(Self::read)
    }

    fn session_leader(self, read_child: impl FnOnce(u32) -> Option<Self>) -> Option<Self> {
        if self.session == self.pid {
            return None;
        }
        let leader = Self::read(self.session)?;
        (leader.started <= self.started
            && live_session(self.session) == Some((self.session, leader.started))
            && read_child(self.pid) == Some(self))
        .then_some(leader)
    }

    pub(crate) fn command_parent(self, recorded: impl FnOnce((u32, u64)) -> bool) -> Option<Self> {
        if self.parent == std::process::id() {
            self.session_leader(Self::including_zombie)
                .filter(|leader| recorded((leader.pid, leader.started)))
        } else {
            self.parent_of_current(Self::including_zombie)
        }
    }

    pub(crate) fn verified_parent(self) -> Option<Self> {
        self.parent_of_current(Self::read)
    }

    fn parent_of_current(self, read_child: impl FnOnce(u32) -> Option<Self>) -> Option<Self> {
        let parent = Self::read(self.parent)?;
        (parent.started <= self.started && read_child(self.pid) == Some(self)).then_some(parent)
    }
}

/// When a process started, in clock ticks since boot.
pub fn start_time(pid: u32) -> Option<u64> {
    crowbar_ipc::process::start_time_from(&read_stat(pid)?)
}

pub(crate) fn identity_ended(pid: u32, started: u64) -> bool {
    start_time(pid).map_or_else(|| pid_is_dead(pid), |birth| birth != started)
}

/// Builds the set of PIDs belonging to workers or other active harnesses
/// (including their descendants) that must never be killed when tearing down
/// one harness.
fn excluded_pids(
    tree: &ProcessTree,
    target_harness: Option<u32>,
    keep_harnesses: &[u32],
    workers: &[u32],
) -> HashSet<u32> {
    let mut excluded = HashSet::new();
    excluded.insert(std::process::id());
    for &pid in workers {
        excluded.insert(pid);
        excluded.extend(tree.descendants(pid));
    }
    for &pid in keep_harnesses {
        if Some(pid) == target_harness {
            continue;
        }
        excluded.insert(pid);
        excluded.extend(tree.descendants(pid));
    }
    excluded
}

/// Live processes in POSIX process group `pgid` belonging to the original
/// harness instance that started at `started`, plus their descendants,
/// excluding `excluded`.
///
/// If a new, unrelated leader now holds PID `pgid` (its `/proc/<pgid>/stat`
/// start time differs from `started`), the PGID has been recycled and nothing
/// is returned.
fn live_in_process_group(tree: &ProcessTree, pgid: u32, started: u64, excluded: &HashSet<u32>) -> Vec<u32> {
    if !current_group(pgid, started).unwrap_or(false) {
        return Vec::new();
    }
    let mut found = Vec::new();
    for &(pid, birth) in tree.groups.get(&pgid).into_iter().flatten() {
        if !excluded.contains(&pid) && GroupMember::matches_birth(pid, birth, (pgid, started)) {
            found.push(pid);
            found.extend(tree.descendants(pid));
        }
    }
    found.retain(|pid| !excluded.contains(pid) && is_live(*pid));
    found.sort_unstable();
    found.dedup();
    found
}

/// Whether any live process remains in fallback POSIX process group `pgid`
/// started at `started`, excluding `keep_harnesses` and workers.
pub fn has_live_in_process_group(pgid: u32, started: u64, keep_harnesses: &[u32]) -> bool {
    if started == 0 || group_gone(pgid) {
        return false;
    }
    let workers: Vec<u32> = worker_children().clone();
    let live = |tree: &ProcessTree| {
        let excluded = excluded_pids(tree, None, keep_harnesses, &workers);
        !live_in_process_group(tree, pgid, started, &excluded).is_empty()
    };
    ProcessTree::current(live)
        || CLEANUP.with_borrow(Option::is_some) && live(&ProcessTree::for_harness(pgid, keep_harnesses, &workers))
}

pub(crate) fn group_gone(pgid: u32) -> bool {
    single_process(pgid)
        .and_then(Pid::from_raw)
        .is_none_or(|pid| rustix::process::test_kill_process_group(pid) == Err(rustix::io::Errno::SRCH))
}

pub(crate) fn original_group_remains(pgid: u32, started: u64, keep: &[u32]) -> bool {
    started != 0
        && !group_gone(pgid)
        && pgid != std::process::id()
        && !keep.contains(&pgid)
        && !worker_children().contains(&pgid)
        && current_group(pgid, started).unwrap_or(true)
}

pub(crate) fn group_needs_recheck(pgid: u32, started: u64, keep: &[u32]) -> bool {
    original_group_remains(pgid, started, keep)
        && ProcessTree::current(|tree| {
            tree.groups.get(&pgid).is_none_or(|members| {
                members
                    .iter()
                    .any(|&(pid, birth)| live_session(pid).is_none_or(|(_, now)| now != birth))
            })
        })
}

pub(crate) fn live_session(pid: u32) -> Option<(u32, u64)> {
    let stat = read_stat(pid)?;
    let fields = stat_fields_from(&stat)?;
    if !live_process(fields.iter().copied()) {
        return None;
    }
    Some((
        fields.get(3)?.parse().ok()?,
        crowbar_ipc::process::start_time_from(&stat)?,
    ))
}

fn include_adopted_children(tree: &ProcessTree, found: &mut Vec<u32>, started: u64, excluded: &HashSet<u32>) {
    let leaders: HashSet<_> = found
        .iter()
        .copied()
        .filter(|pid| !excluded.contains(pid))
        .filter_map(|pid| live_session(pid).filter(|&(session, birth)| session == pid && birth >= started))
        .collect();
    if leaders.is_empty() {
        return;
    }
    for &child in tree.children.get(&std::process::id()).into_iter().flatten() {
        if excluded.contains(&child) || found.contains(&child) {
            continue;
        }
        if let Some((session, birth)) = live_session(child)
            && let Some(leader) = start_time(session)
            && leader <= birth
            && leaders.contains(&(session, leader))
        {
            found.push(child);
            found.extend(tree.descendants(child));
        }
    }
}

/// Every process of a harness's that has not ended: the harness's own tree and
/// every process in its POSIX process group (`pgid == harness`, including
/// detached children reparented to Lever), excluding workers and other active
/// harnesses.
pub fn live_of_harness(harness: u32, started: u64, keep_harnesses: &[u32]) -> Vec<u32> {
    if started == 0 || start_time(harness).is_some_and(|birth| birth != started) {
        return Vec::new();
    }
    let mut found = Vec::new();
    // Snapshot worker PIDs without holding the mutex across `/proc` scans.
    let workers: Vec<u32> = worker_children().clone();
    let tree = ProcessTree::for_harness(harness, keep_harnesses, &workers);
    #[cfg(test)]
    if let Some(after) = AFTER_HARNESS_SCAN.take() {
        after();
    }
    let excluded = excluded_pids(&tree, Some(harness), keep_harnesses, &workers);
    if !excluded.contains(&harness) && start_time(harness) == Some(started) && is_live(harness) {
        found.push(harness);
        found.extend(tree.descendants(harness));
        include_adopted_children(&tree, &mut found, started, &excluded);
    }
    found.extend(live_in_process_group(&tree, harness, started, &excluded));
    for (&group, members) in &tree.groups {
        for &(pid, birth) in members {
            if pid != group || birth < started || excluded.contains(&pid) || found.contains(&pid) {
                continue;
            }
            if parent_group_session(pid).is_some_and(|(parent, process_group, session)| {
                parent == std::process::id() && process_group == pid && session == pid
            }) {
                found.push(pid);
                found.extend(tree.descendants(pid));
            }
        }
    }
    found.retain(|pid| !excluded.contains(pid) && is_live(*pid));
    found.sort_unstable();
    found.dedup();
    found
}

struct Hold {
    resume: Option<PidFd>,
}

impl Hold {
    fn begin(pid: u32, started: u64, eligible: impl Fn(u32) -> bool) -> Option<Self> {
        let Some(fd) = PidFd::current(pid, started) else {
            return (start_time(pid) == Some(started) && eligible(pid)).then_some(Self { resume: None });
        };
        let running = !matches!(process_state(pid)?, 'T' | 't');
        if !eligible(pid) {
            return None;
        }
        let stopped = fd.signal_for_stop(Signal::STOP);
        Some(Self {
            resume: (running && stopped).then_some(fd),
        })
    }

    fn finish(&self, pid: u32, started: u64, eligible: impl Fn(u32) -> bool) {
        let current = PidFd::current(pid, started);
        if let Some(fd) = current.as_ref().or(self.resume.as_ref())
            && eligible(pid)
            && fd.signal_for_stop(Signal::KILL)
        {
            return;
        }
        if let Some(fd) = &self.resume {
            fd.signal_for_stop(Signal::CONT);
        }
    }

    fn finish_all(held: &mut HashMap<(u32, u64), Self>, eligible: impl Fn(u32) -> bool) {
        for pinned in [true, false] {
            for ((pid, started), hold) in held.extract_if(|_, hold| hold.resume.is_some() == pinned) {
                hold.finish(pid, started, &eligible);
            }
        }
    }
}

pub(crate) struct HeldTree {
    pub(crate) command: bool,
    pub(crate) retry: Option<(u32, u64)>,
    pub(crate) root: u32,
    pub(crate) started: u64,
    pub(crate) next: Instant,
    pub(crate) deadline: Instant,
    delay: Duration,
    held: HashMap<(u32, u64), Hold>,
    stopped_before_scan: bool,
}

impl HeldTree {
    pub(crate) fn begin(root: u32, started: u64, keep: &[u32], eligible: impl Fn(u32) -> bool) -> Option<Self> {
        if !original_group_remains(root, started, keep) {
            return None;
        }
        Self::start(root, started, keep, false, eligible)
    }

    pub(crate) fn command(root: u32, started: u64, keep: &[u32], eligible: impl Fn(u32) -> bool) -> Option<Self> {
        Self::start(root, started, keep, true, eligible)
    }

    fn start(root: u32, started: u64, keep: &[u32], command: bool, eligible: impl Fn(u32) -> bool) -> Option<Self> {
        let began = cleanup_started()?;
        let mut tree = Self {
            command,
            retry: None,
            root,
            started,
            next: began,
            deadline: began + Duration::from_millis(200),
            delay: Duration::from_millis(10),
            held: HashMap::new(),
            stopped_before_scan: false,
        };
        tree.hold_new(keep, eligible);
        if needs_fresh_scan() {
            tree.stopped_before_scan = tree.stopped();
            tree.schedule(began);
        }
        Some(tree)
    }

    pub(crate) fn ready(
        &mut self,
        keep: &[u32],
        follow_group: bool,
        claim: impl Fn(u32) -> bool,
        eligible: impl Fn(u32) -> io::Result<bool>,
    ) -> bool {
        let began = cleanup_started().unwrap_or_else(Instant::now);
        if self.next > began {
            return false;
        }
        let workers = worker_children().clone();
        let excluded = ProcessTree::current(|tree| excluded_pids(tree, None, keep, &workers));
        self.held.retain(|&(pid, started), hold| {
            if identity_ended(pid, started) {
                return false;
            }
            if excluded.contains(&pid) || matches!(eligible(pid), Ok(false)) {
                hold.finish(pid, started, |_| false);
                return false;
            }
            true
        });
        let stopped = self.stopped();
        let new = follow_group && self.hold_new(keep, claim);
        if stopped && !new {
            if self.stopped_before_scan || !needs_fresh_scan() {
                return true;
            }
            self.stopped_before_scan = true;
        } else {
            if began >= self.deadline {
                return true;
            }
            self.stopped_before_scan = false;
        }
        self.schedule(began);
        false
    }

    fn stopped(&self) -> bool {
        self.held.keys().all(|&(pid, _)| stopped_or_gone(pid))
    }

    fn schedule(&mut self, began: Instant) {
        self.next = (began + self.delay)
            .min(self.deadline)
            .max(began + Duration::from_millis(1));
        self.delay *= 2;
    }

    fn hold_new(&mut self, keep: &[u32], eligible: impl Fn(u32) -> bool) -> bool {
        let mut changed = false;
        for pid in live_of_harness(self.root, self.started, keep) {
            let Some(process) = LiveProcess::read(pid) else {
                continue;
            };
            if let std::collections::hash_map::Entry::Vacant(slot) = self.held.entry((pid, process.started))
                && let Some(hold) = Hold::begin(pid, process.started, &eligible)
            {
                slot.insert(hold);
                changed = true;
            }
        }
        changed
    }

    pub(crate) fn held_children(&self) -> impl Iterator<Item = (u32, u64)> {
        self.held
            .keys()
            .copied()
            .filter(|&(pid, _)| self.command || pid != self.root)
    }

    pub(crate) fn retry_children(
        children: impl Iterator<Item = (u32, u64)>,
        keep: &[u32],
        eligible: impl Fn(u32) -> bool,
    ) {
        let mut children = children.peekable();
        if children.peek().is_none() {
            return;
        }
        let workers = worker_children().clone();
        let excluded = ProcessTree::current(|tree| excluded_pids(tree, None, keep, &workers));
        for (pid, started) in children {
            if excluded.contains(&pid) {
                continue;
            }
            if let Some(fd) = PidFd::current(pid, started)
                && eligible(pid)
            {
                fd.signal_for_stop(Signal::KILL);
            }
        }
    }

    pub(crate) fn finish(&mut self, eligible: impl Fn(u32) -> bool) {
        Hold::finish_all(&mut self.held, eligible);
    }
}

impl Drop for HeldTree {
    fn drop(&mut self) {
        self.finish(|_| false);
    }
}

fn hold_and_kill(mut find_live: impl FnMut() -> Vec<u32>, claim: impl Fn(u32) -> bool, eligible: impl Fn(u32) -> bool) {
    let mut held = HashMap::new();
    for _ in 0..100 {
        let mut new = Vec::new();
        for pid in find_live() {
            if let Some(started) = start_time(pid)
                && let std::collections::hash_map::Entry::Vacant(slot) = held.entry((pid, started))
                && let Some(hold) = Hold::begin(pid, started, &claim)
            {
                slot.insert(hold);
                new.push(pid);
            }
        }
        if new.is_empty() {
            break;
        }
        let deadline = Instant::now() + Duration::from_millis(200);
        while new.iter().any(|&pid| !stopped_or_gone(pid)) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    Hold::finish_all(&mut held, eligible);
}

/// Ends every process of a harness's at once: each is held still first,
/// and they are found again once each held one has stopped, until no
/// process is new, so none starts another while the others end.
pub fn kill_all_of_harness(harness: u32, started: u64, keep_harnesses: &[u32]) {
    kill_captured_harness(harness, started, keep_harnesses, None);
}

pub(crate) fn kill_captured_harness(harness: u32, started: u64, keep_harnesses: &[u32], handle: Option<&GroupHandle>) {
    hold_and_kill(
        || live_of_harness(harness, started, keep_harnesses),
        |pid| {
            LiveProcess::read(pid).is_some_and(|process| process.in_harness((harness, started), |_| true))
                && GroupHandle::current(handle, (harness, started)).unwrap_or(false)
        },
        |_| true,
    );
}

/// Ends every remaining process in POSIX process group `pgid` (started at or
/// after `started`), used as fallback teardown when control groups are
/// unavailable.
pub fn kill_process_group(pgid: u32, started: u64, keep_harnesses: &[u32]) {
    kill_fallback_group(
        pgid,
        started,
        keep_harnesses,
        |pid| {
            LiveProcess::read(pid).is_some_and(|process| process.in_harness((pgid, started), |_| true))
                && GroupHandle::current(None, (pgid, started)).unwrap_or(false)
        },
        |_| true,
    );
}

pub(crate) fn kill_fallback_group(
    pgid: u32,
    started: u64,
    keep_harnesses: &[u32],
    claim: impl Fn(u32) -> bool,
    eligible: impl Fn(u32) -> bool,
) {
    if !original_group_remains(pgid, started, keep_harnesses) {
        return;
    }
    hold_and_kill(|| group_members(pgid, started, keep_harnesses), claim, eligible);
}

fn group_members(pgid: u32, started: u64, keep: &[u32]) -> Vec<u32> {
    let workers = worker_children().clone();
    let tree = ProcessTree::for_harness(pgid, keep, &workers);
    let excluded = excluded_pids(&tree, None, keep, &workers);
    live_in_process_group(&tree, pgid, started, &excluded)
}

pub(crate) fn retry_process_group(pgid: u32, started: u64, keep: &[u32], eligible: impl Fn(u32) -> bool) {
    if original_group_remains(pgid, started, keep) {
        let members = group_members(pgid, started, keep)
            .into_iter()
            .filter_map(|pid| Some((pid, start_time(pid)?)));
        HeldTree::retry_children(members, keep, eligible);
    }
}

#[cfg(test)]
fn refused(pid: u32, sig: libc::c_int) -> bool {
    if REFUSE_SIGNALS_TO.get() != Some(pid) {
        return false;
    }
    if sig == libc::SIGSTOP {
        REFUSED_STOPS.set(REFUSED_STOPS.get() + 1);
    }
    true
}

/// Sends a signal to a child process.
pub fn signal_pid(pid: u32, sig: libc::c_int) {
    #[cfg(test)]
    if refused(pid, sig) {
        return;
    }
    let Some(pid) = single_process(pid) else {
        return;
    };
    // SAFETY: sending a signal to Lever's own child process.
    unsafe {
        let _ = libc::kill(pid, sig);
    }
}

fn single_process(pid: u32) -> Option<libc::pid_t> {
    libc::pid_t::try_from(pid).ok().filter(|pid| *pid > 0)
}

/// Returns `true` when the kernel reports no process with `pid` (`ESRCH`).
pub(crate) fn pid_is_dead(pid: u32) -> bool {
    let Ok(raw_pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    // SAFETY: `kill(pid, 0)` probes existence without delivering a signal.
    unsafe { libc::kill(raw_pid, 0) != 0 && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) }
}

#[cfg(test)]
pub(crate) fn in_reaper_test() -> bool {
    const ALONE: &str = "REAPER_TEST_IN_A_PROCESS_OF_ITS_OWN";
    if std::env::var_os(ALONE).is_some() {
        become_subreaper().unwrap();
        return true;
    }
    let thread = std::thread::current();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", thread.name().unwrap(), "--nocapture", "--test-threads=1"])
        .env(ALONE, "1")
        .output()
        .unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn machine_activity_confirms_an_empty_scan_after_a_process_group_changes_hands() {
        if !in_reaper_test() {
            return;
        }
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};
        let worker = |group| {
            Command::new("cat")
                .process_group(group)
                .stdin(Stdio::piped())
                .spawn()
                .unwrap()
        };
        let mut leader = worker(0);
        let group = leader.id();
        let started = start_time(group).unwrap();
        let mut successor = worker(i32::try_from(group).unwrap());
        drop(leader.stdin.take());
        assert!(leader.wait().unwrap().success());
        let _pass = cleanup_pass();
        CLEANUP.with_borrow(|pass| assert!(pass.as_ref().unwrap().snapshot.set(ProcessTree::default()).is_ok()));
        let retained = group_needs_recheck(group, started, &[]);
        assert!(original_group_remains(group, started, &[]));
        drop(successor.stdin.take());
        assert!(successor.wait().unwrap().success());
        assert!(!group_needs_recheck(group, started, &[]));
        assert!(retained, "the group was dropped while its successor was still alive");
    }

    #[test]
    fn unavailable_process_folders_do_not_block_unrelated_copy_reviews() {
        for code in [libc::ENOENT, libc::EACCES, libc::ENOTCONN, libc::ESRCH] {
            let error = io::Error::from_raw_os_error(code);
            assert!(unavailable_working_folder(&error), "{error}");
        }
        assert!(!unavailable_working_folder(&io::Error::from_raw_os_error(libc::EIO)));
    }

    #[test]
    fn an_ordinary_child_still_occupies_its_working_folder_when_the_harness_is_idle() {
        use std::os::unix::fs::MetadataExt;
        if !in_reaper_test() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let meta = dir.path().metadata().unwrap();
        let mut command = std::process::Command::new("cat")
            .current_dir(dir.path())
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let pid = std::process::id();
        let idle = [(pid, start_time(pid).unwrap())];
        let folders = working_folders_except(&idle).unwrap();
        assert!(command.try_wait().unwrap().is_none());
        command.wait().unwrap();
        assert!(folders.contains(&(meta.dev(), meta.ino())));
        assert!(
            !working_folders_except(&idle)
                .unwrap()
                .contains(&(meta.dev(), meta.ino()))
        );
    }

    #[cfg(target_env = "gnu")]
    #[test]
    fn workers_share_the_existing_arenas_without_setting_the_harness_environment() {
        const CHILD: &str = "LEVER_ALLOCATOR_TEST_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let module = module_path!().split_once("::").unwrap().1;
            let name = "workers_share_the_existing_arenas_without_setting_the_harness_environment";
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    &format!("{module}::{name}"),
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env(CHILD, "1")
                .env_remove("MALLOC_ARENA_MAX")
                .env_remove("GLIBC_TUNABLES")
                .output()
                .unwrap();
            let stats = String::from_utf8_lossy(&output.stderr);
            assert!(output.status.success(), "{stats}");
            let (before, after) = stats.split_once("workers started").unwrap();
            let arenas = |text: &str| text.lines().filter(|line| line.starts_with("Arena ")).count();
            assert!(arenas(before) > 0);
            assert_eq!(arenas(before), arenas(after), "{stats}");
            return;
        }
        limit_allocator_arenas();
        unsafe { libc::malloc_stats() };
        eprintln!("workers started");
        let ready = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    let bytes = vec![0u8; 64 * 1024];
                    ready.wait();
                    std::hint::black_box(bytes);
                });
            }
        });
        unsafe { libc::malloc_stats() };
        let check = r#"test -z "${MALLOC_ARENA_MAX+x}${GLIBC_TUNABLES+x}""#;
        let mut harness = crate::sys::spawn_harness("sh", &["-c".into(), check.into()], &[], &[]).unwrap();
        assert!(harness.wait().unwrap().success());
    }

    proptest::proptest! {
        #[test]
        fn a_process_tree_finds_exactly_the_processes_with_the_chosen_ancestor(
            choices in proptest::collection::vec(0u32..512, 0..128), pick in 0u32..512,
        ) {
            let mut tree = ProcessTree::default();
            let mut parents = vec![0, 0];
            for choice in choices {
                let child = parents.len() as u32;
                let parent = 1 + choice % (child - 1);
                parents.push(parent);
                tree.children.entry(parent).or_default().push(child);
            }
            let root = 1 + pick % (parents.len() as u32 - 1);
            let mut found = tree.descendants(root);
            found.sort_unstable();
            let expected: Vec<_> = (1..parents.len() as u32)
                .filter(|child| {
                    let mut ancestor = parents[*child as usize];
                    while ancestor > root {
                        ancestor = parents[ancestor as usize];
                    }
                    ancestor == root
                })
                .collect();
            proptest::prop_assert_eq!(found, expected);
        }

        #[test]
        fn a_terminal_helper_matches_only_its_own_argv_prefix(
            dir in "(/[a-z-]+){0,4}", extra in "[a-z-]{0,8}", tail in "[a-z-]{0,8}"
        ) {
            let helper = ["terminal", "daemon", "--runtime-dir"];
            let args = format!("{dir}/{extra}terminal\0daemon\0--runtime-dir\0{tail}\0");
            proptest::prop_assert_eq!(matches_helper(args.as_bytes(), &helper), extra.is_empty());
            proptest::prop_assert!(!matches_helper(args.as_bytes(), &[]));
            let args = format!("{dir}/terminal\0daemon{extra}\0--runtime-dir\0{tail}\0");
            proptest::prop_assert_eq!(matches_helper(args.as_bytes(), &helper), extra.is_empty());
        }
    }

    #[test]
    fn a_signal_reaches_only_a_single_positive_process_id() {
        assert_eq!(single_process(0), None);
        assert_eq!(single_process(u32::MAX), None);
        assert_eq!(single_process(i32::MAX as u32 + 1), None);
        assert_eq!(single_process(42), Some(42));
    }

    #[test]
    fn a_parent_reaping_between_reads_does_not_hide_the_exit_status() {
        let status = decode_wait_status(33 << 8);
        let reaped = std::cell::Cell::new(false);
        let observed = exit_status_across_reap(
            || (!reaped.replace(true)).then_some(status),
            || reaped.replace(true).then_some(status),
        );
        assert_eq!(observed, Some(status));
    }

    #[test]
    fn the_pidfd_identifies_the_process_even_if_the_pid_has_been_reused() {
        let original = decode_wait_status(libc::SIGTERM);
        let replacement = decode_wait_status(0);
        let observed = exit_status_across_reap(|| Some(replacement), || Some(original));
        assert_eq!(observed, Some(original));
    }

    #[test]
    fn the_process_event_socket_has_room_for_a_burst_up_to_the_kernel_limit() {
        use rustix::net::sockopt::{set_socket_recv_buffer_size, socket_recv_buffer_size};

        let socket: OwnedFd = std::os::unix::net::UnixDatagram::unbound().unwrap().into();
        set_socket_recv_buffer_size(&socket, 1024 * 1024).unwrap();
        let needed = socket_recv_buffer_size(&socket).unwrap().min(1024 * 1024);
        set_socket_recv_buffer_size(&socket, 4096).unwrap();
        reserve_process_event_buffer(&socket);
        let available = socket_recv_buffer_size(&socket).unwrap();
        assert!(
            available >= needed,
            "process event queue has {available} bytes, needs {needed}"
        );

        set_socket_recv_buffer_size(&socket, 4 * 1024 * 1024).unwrap();
        let large = socket_recv_buffer_size(&socket).unwrap();
        reserve_process_event_buffer(&socket);
        assert!(socket_recv_buffer_size(&socket).unwrap() >= large);
    }

    #[test]
    fn one_cleanup_pass_batches_held_groups_at_the_same_deadlines() {
        if !in_reaper_test() {
            return;
        }
        disable_child_lists_for_test();
        let mut first = crate::sys::spawn_harness("cat", &[], &[], &[]).unwrap();
        let mut second = crate::sys::spawn_harness("cat", &[], &[], &[]).unwrap();
        let pass = cleanup_pass();
        let hold = |pid| HeldTree::begin(pid, start_time(pid).unwrap(), &[], |_| true).unwrap();
        let a = hold(first.id());
        let b = hold(second.id());
        let deadlines = [(a.next, a.deadline), (b.next, b.deadline)];
        drop((a, b));
        first.wait().unwrap();
        second.wait().unwrap();
        assert!(deadlines[0].0 > pass.began);
        assert_eq!(deadlines[0], deadlines[1]);
    }

    #[test]
    fn one_cleanup_pass_leaves_an_unrelated_session_out_of_the_harness_walk() {
        if !in_reaper_test() {
            return;
        }
        let mut running = crate::sys::spawn_harness("cat", &[], &[], &[]).unwrap();
        let pid = running.id();
        let started = start_time(pid).unwrap();
        let _pass = cleanup_pass();
        let lookups = || {
            CHILD_LISTS.take();
            assert_eq!(live_of_harness(pid, started, &[]), [pid]);
            CHILD_LISTS.take()
        };
        let alone = lookups();
        let mut unrelated = crate::sys::spawn_harness("cat", &[], &[], &[]).unwrap();
        assert_eq!(lookups(), alone);
        unrelated.wait().unwrap();
        running.wait().unwrap();
    }

    #[test]
    fn one_cleanup_pass_skips_child_lists_when_no_child_has_ended() {
        if !in_reaper_test() {
            return;
        }
        let mut running = crate::sys::spawn_harness("cat", &[], &[], &[]).unwrap();
        CHILD_LISTS.take();
        assert!(reap_orphans_with_info(&[]).is_empty());
        assert_eq!(CHILD_LISTS.take(), 0);
        running.wait().unwrap();
    }

    #[test]
    fn orphan_reaper_and_pgid_check_capture_start_time_and_pgrp() {
        if !in_reaper_test() {
            return;
        }
        let mut harness =
            crate::sys::spawn_harness("sh", &["-c".into(), "(sleep 2; exit 9) & echo $!".into()], &[], &[]).unwrap();
        let harness_pid = harness.id();
        let mut line = String::new();
        std::io::BufRead::read_line(&mut std::io::BufReader::new(harness.stdout.take().unwrap()), &mut line).unwrap();
        let pid: u32 = line.trim().parse().unwrap();
        let expected_start = start_time(pid);
        assert!(expected_start.is_some());
        assert!(harness.wait().unwrap().success());
        assert!(no_exit_pending(WaitId::All));
        let starting_a_child = worker_children();
        let (done, reaped) = std::sync::mpsc::channel();
        std::thread::spawn(move || done.send(reap_orphans_with_info(&[]).len()));
        assert_eq!(reaped.recv_timeout(Duration::from_secs(5)), Ok(0));
        drop(starting_a_child);
        let deadline = Instant::now() + Duration::from_secs(5);
        while process_state(pid) != Some('Z') && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(process_state(pid), Some('Z'));
        assert!(!no_exit_pending(WaitId::All));
        let reaped = reap_orphans_with_info(&[]);
        assert!(no_exit_pending(WaitId::All));
        let orphan = reaped
            .into_iter()
            .find(|r| r.pid == pid)
            .expect("orphan child should be reaped");
        assert_eq!(orphan.pgrp, Some(harness_pid));
        assert_eq!(orphan.start_time, expected_start);
        assert_eq!(orphan.status.exit_code, Some(9));
        assert_eq!(orphan.status.signal, None);

        let mut pg_child = crate::sys::spawn_harness("sleep", &["30".into()], &[], &[]).unwrap();
        let pg_pid = pg_child.id();
        let pg_start = start_time(pg_pid).expect("harness start time");
        assert!(pid_in_process_group_including_zombie(pg_pid, pg_pid, pg_start));
        assert!(!pid_in_process_group_including_zombie(
            pg_pid,
            pg_pid,
            pg_start.saturating_add(1)
        ));
        let _ = pg_child.kill();
        let _ = pg_child.wait();
    }
}
