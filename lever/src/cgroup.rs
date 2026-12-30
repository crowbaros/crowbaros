//! Per-thread Linux control group (cgroup v2) lifecycle.
//!
//! On Base, Lever's runit service prepares `/sys/fs/cgroup/crowbar-lever`
//! while still root, hands it and its `lever/` leaf to the person's account,
//! and moves Lever into `crowbar-lever/lever`. At startup Lever enables
//! controllers on `crowbar-lever` and `crowbar-lever/threads` and then gives
//! each thread its own `threads/<thread_id>` control group.
//!
//! When control groups are unavailable (for example on a kernel without cgroup
//! v2 or when Lever was started outside a delegated subtree), Lever logs why
//! and falls back to per-harness POSIX process groups so every thread still
//! runs on a process of its own and ends cleanly.

use crate::log::{Event, Log};
use crate::sys;
use crowbar_ipc::cgroup as ipc_cgroup;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Default delegated cgroup v2 directory on Base.
pub const DEFAULT_CGROUP_DIR: &str = ipc_cgroup::DEFAULT_LEVER_CGROUP_DIR;

/// Controllers Lever asks its delegated subtree to offer to thread groups.
const CONTROLLERS: [&str; 3] = ["cpu", "memory", "pids"];

#[derive(Clone)]
struct StoppingGroup {
    pgid: u32,
    started: u64,
    next: Instant,
    delay: Duration,
}

/// Manages per-thread control groups under a delegated cgroup v2 root, with
/// per-thread fallback POSIX process group tracking when cgroups cannot be used.
#[derive(Clone)]
pub struct CgroupManager {
    root_dir: Option<PathBuf>,
    /// Set to `true` after a spawn-time placement failure so Lever stops
    /// attempting new control-group placements for the rest of the run while
    /// still retaining `root_dir` to tear down any thread groups already
    /// created earlier.
    placement_disabled: bool,
    /// Fallback `(pgid, start_time)` entries recorded per thread when control
    /// group placement was unavailable, so archive, delete, and unexpected
    /// exit still end every process of that thread.
    fallback_groups: HashMap<String, Vec<(u32, u64)>>,
    ending_groups: HashMap<(u32, u64), String>,
    ending_harnesses: HashSet<(u32, u64)>,
    ending_children: HashMap<(u32, u64), String>,
    stopping: Vec<StoppingGroup>,
    retired_groups: HashSet<String>,
}

impl CgroupManager {
    /// Disabled manager for in-process tests that do not spawn OS processes.
    pub fn disabled() -> Self {
        Self {
            root_dir: None,
            placement_disabled: true,
            fallback_groups: HashMap::new(),
            ending_groups: HashMap::new(),
            ending_harnesses: HashSet::new(),
            ending_children: HashMap::new(),
            stopping: Vec::new(),
            retired_groups: HashSet::new(),
        }
    }

    /// Initializes per-thread control groups under `root`.
    ///
    /// If `root` is absent, not a cgroup v2 directory, or not writable by this
    /// account, logs the reason and returns a fallback manager so Lever still
    /// runs each thread on a process of its own.
    pub fn init(root: PathBuf, log: &mut Log) -> Self {
        match prepare_root(&root) {
            Ok(()) => Self {
                root_dir: Some(root),
                placement_disabled: false,
                ..Self::disabled()
            },
            Err(err) => {
                let _ = log.write(
                    Event::Error,
                    &format!(
                        "control group {} could not be prepared ({err}); running each thread on a process of its own without a control group",
                        root.display()
                    ),
                );
                Self::disabled()
            }
        }
    }

    /// Path of `thread_id`'s control group directory, if control groups were
    /// initialized and `thread_id` is a safe single path component.
    pub fn thread_dir(&self, thread_id: &str) -> Option<PathBuf> {
        self.root_dir
            .as_deref()
            .and_then(|root| ipc_cgroup::thread_cgroup_dir(root, thread_id))
    }

    pub(crate) fn project_action_dir(&self, owner: &str) -> Option<PathBuf> {
        self.thread_dir(owner).filter(|_| !self.placement_disabled)
    }

    pub(crate) fn project_action_idle(&self, owner: &str) -> bool {
        self.project_action_dir(owner)
            .is_some_and(|group| self.action_group_stopped(&group))
    }

    pub(crate) fn project_action_running(&self, owner: &str) -> bool {
        self.thread_dir(owner)
            .is_some_and(|group| !self.action_group_stopped(&group))
    }

    pub(crate) fn end_abandoned_project_actions(&self, known: &HashSet<String>) {
        let Some(root) = &self.root_dir else {
            return;
        };
        let Ok(owners) = fs::read_dir(root.join(ipc_cgroup::THREADS_DIR_NAME)) else {
            return;
        };
        for owner in owners.flatten() {
            if !owner.file_name().to_str().is_some_and(|name| known.contains(name)) {
                continue;
            }
            let action = owner.path().join("project-action");
            if action.is_dir() && write_cgroup_file(&action.join("cgroup.kill"), "1\n").is_err() {
                kill_cgroup_procs_fallback(&action, &[]);
            }
        }
    }

    fn action_group_stopped(&self, group: &Path) -> bool {
        let action = group.join("project-action");
        match fs::read_to_string(action.join("cgroup.events")) {
            Ok(events) => events.lines().any(|line| line == "populated 0"),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.root_dir
                    .as_ref()
                    .is_some_and(|root| root.join(ipc_cgroup::THREADS_DIR_NAME).is_dir())
                    && action.try_exists().is_ok_and(|exists| !exists)
            }
            Err(_) => false,
        }
    }

    /// Ensures `threads/<thread_id>` exists and returns its path. On failure
    /// (or when placement has been disabled), returns `None` so Lever still
    /// runs the thread on its own process.
    pub fn prepare_thread_group(&self, thread_id: &str, log: &mut Log) -> Option<PathBuf> {
        if self.placement_disabled {
            return None;
        }
        let dir = self.thread_dir(thread_id)?;
        if let Err(err) = create_cgroup_dir(&dir) {
            let _ = log.write(
                Event::Error,
                &format!(
                    "could not make control group {} ({err}); running thread {thread_id} without a control group",
                    dir.display()
                ),
            );
            return None;
        }
        Some(dir)
    }

    /// Logs that moving a newly spawned harness into `thread_id`'s control
    /// group failed, cleans up the empty directory if possible, and disables
    /// further cgroup placement attempts for new spawns while preserving
    /// `root_dir` so earlier threads' control groups still tear down cleanly.
    pub fn note_spawn_placement_failed(&mut self, thread_id: &str, err: &io::Error, log: &mut Log) {
        let path = self
            .thread_dir(thread_id)
            .map_or_else(|| thread_id.to_string(), |p| p.display().to_string());
        let _ = log.write(
            Event::Error,
            &format!(
                "could not place thread {thread_id} in control group {path} ({err}); running threads on processes of their own without a control group"
            ),
        );
        self.remove_if_empty(thread_id);
        self.placement_disabled = true;
    }

    /// Records a harness's POSIX process group (`pgid == pid`) for fallback
    /// teardown when control groups are unavailable.
    pub fn record_fallback_process(&mut self, thread_id: &str, pid: u32, started: u64) {
        let entries = self.fallback_groups.entry(thread_id.to_string()).or_default();
        if !entries.iter().any(|&(p, s)| p == pid && s == started) {
            entries.push((pid, started));
        }
    }

    pub(crate) fn retire(&mut self, thread: &str) {
        self.retired_groups.insert(thread.to_owned());
    }

    pub(crate) fn retired(&self, thread: &str) -> bool {
        self.retired_groups.contains(thread)
    }

    pub(crate) fn retired_threads(&self) -> impl Iterator<Item = &String> {
        self.retired_groups.iter()
    }

    pub(crate) fn clear_retired(&mut self, thread: &str) {
        self.retired_groups.remove(thread);
    }

    pub(crate) fn retired_pids(&self, thread: &str, active: Option<(u32, u64)>, keep: &[u32]) -> Vec<u32> {
        let mut pids = self.thread_child_pids(thread, active.map(|(pid, _)| pid), keep);
        if !pids.is_empty() {
            let mut other = Vec::new();
            if let Some(dir) = self.thread_dir(thread) {
                collect_cgroup_pids(&dir.join("project-action"), &mut other);
            }
            if let Some((pid, started)) = active {
                other.extend(sys::live_of_harness(pid, started, keep));
            }
            pids.retain(|pid| !other.contains(pid));
        }
        pids
    }

    pub(crate) fn groups_to_recheck(&self, thread: &str, keep: &[u32]) -> Vec<(u32, u64)> {
        self.fallback_groups
            .get(thread)
            .into_iter()
            .flatten()
            .copied()
            .filter(|&(pgid, started)| sys::group_needs_recheck(pgid, started, keep))
            .collect()
    }

    pub(crate) fn stop_retired_group(
        &mut self,
        thread: &str,
        group: (u32, u64),
        keep: &[u32],
    ) -> Option<sys::HeldTree> {
        let groups = self.fallback_groups.get_mut(thread)?;
        let index = groups.iter().position(|&entry| entry == group)?;
        groups.swap_remove(index);
        if groups.is_empty() {
            self.fallback_groups.remove(thread);
        }
        self.end_fallback_group(thread, group.0, group.1, keep)
    }

    /// Removes `threads/<thread_id>` if it is empty (best-effort after a
    /// graceful idle stop, leaving the group in place if a background process
    /// of the thread still runs in it).
    pub fn remove_if_empty(&self, thread_id: &str) {
        if let Some(dir) = self.thread_dir(thread_id) {
            let _ = fs::remove_dir(dir);
        }
    }

    /// Drops any recorded fallback process groups for `thread_id` that have no
    /// live processes remaining, avoiding stale PID references after idle stops.
    pub fn prune_fallback_groups(&mut self, thread_id: &str, keep_pids: &[u32]) {
        if let Some(groups) = self.fallback_groups.get_mut(thread_id) {
            groups.retain(|&(pgid, started)| sys::original_group_remains(pgid, started, keep_pids));
            if groups.is_empty() {
                self.fallback_groups.remove(thread_id);
            }
        }
        if self.fallback_groups.contains_key(thread_id)
            || self.thread_dir(thread_id).is_some_and(|dir| !cgroup_is_empty(&dir))
        {
            self.retire(thread_id);
        } else {
            self.retired_groups.remove(thread_id);
        }
    }

    pub(crate) fn kill_thread_group(&mut self, thread_id: &str, keep_pids: &[u32]) -> Vec<sys::HeldTree> {
        self.retired_groups.remove(thread_id);
        if let Some(dir) = self.thread_dir(thread_id)
            && dir.exists()
        {
            kill_cgroup_dir(&dir, keep_pids);
            remove_cgroup_dir(&dir);
        }
        let mut pending = Vec::new();
        if let Some(groups) = self.fallback_groups.remove(thread_id) {
            for (pgid, started) in groups {
                pending.extend(self.end_fallback_group(thread_id, pgid, started, keep_pids));
            }
        }
        pending
    }

    fn end_fallback_group(&mut self, thread: &str, pgid: u32, started: u64, keep: &[u32]) -> Option<sys::HeldTree> {
        if !sys::original_group_remains(pgid, started, &[]) {
            return None;
        }
        self.ending_groups.insert((pgid, started), thread.to_owned());
        if let Some(tree) = sys::HeldTree::begin(pgid, started, keep) {
            return self.kill_fallback_tree(tree, keep);
        }
        sys::kill_process_group(pgid, started, keep);
        self.check_after_kill(pgid, started, keep);
        None
    }

    pub(crate) fn kill_placed_harness(&mut self, tree: &mut sys::HeldTree) {
        self.ending_harnesses.insert((tree.root, tree.started));
        tree.kill();
    }

    pub(crate) fn forget_reaped_groups(&mut self) {
        self.ending_harnesses
            .retain(|&(pid, started)| sys::start_time(pid) == Some(started));
        self.ending_groups
            .retain(|&(pgid, started), _| sys::original_group_remains(pgid, started, &[]));
        self.ending_children
            .retain(|&(pid, started), _| sys::start_time(pid) == Some(started));
    }

    fn remember_held_children(&mut self, tree: &sys::HeldTree) {
        let mut children = tree.held_children().peekable();
        if children.peek().is_some()
            && let Some(thread) = self.fallback_owner(tree.root, tree.root, tree.started)
        {
            self.ending_children.extend(children.map(|id| (id, thread.clone())));
        }
    }

    pub(crate) fn kill_fallback_tree(&mut self, mut tree: sys::HeldTree, keep: &[u32]) -> Option<sys::HeldTree> {
        let ready = tree.ready(keep);
        self.remember_held_children(&tree);
        if !ready {
            return Some(tree);
        }
        tree.kill();
        self.check_after_kill(tree.root, tree.started, keep);
        None
    }

    fn check_after_kill(&mut self, pgid: u32, started: u64, keep: &[u32]) {
        if sys::original_group_remains(pgid, started, keep)
            && !self
                .stopping
                .iter()
                .any(|group| (group.pgid, group.started) == (pgid, started))
        {
            let delay = Duration::from_millis(50);
            self.stopping.push(StoppingGroup {
                pgid,
                started,
                next: sys::cleanup_started().unwrap_or_else(Instant::now) + delay,
                delay,
            });
        }
    }

    pub(crate) fn next_fallback_check(&self) -> Option<Instant> {
        self.stopping.iter().map(|group| group.next).min()
    }

    pub(crate) fn retry_fallback_kills(&mut self, keep_for: impl Fn(u32) -> Vec<u32>) {
        let now = sys::cleanup_started().unwrap_or_else(Instant::now);
        self.stopping.retain_mut(|group| {
            if group.next > now {
                return true;
            }
            let keep = &keep_for(group.pgid);
            sys::retry_process_group(group.pgid, group.started, keep);
            group.delay *= 2;
            group.next = now + group.delay;
            group.delay < Duration::from_secs(1) && sys::original_group_remains(group.pgid, group.started, keep)
        });
    }

    /// Resolves which thread owns a reaped orphan using its `/proc/<pid>/cgroup`
    /// snapshot (when control groups are active) or its fallback POSIX process
    /// group `(pgid, start_time)`.
    pub fn thread_id_for_orphan(&self, orphan: &sys::ReapedOrphan) -> Option<String> {
        if orphan
            .start_time
            .is_some_and(|started| self.ending_harnesses.contains(&(orphan.pid, started)))
        {
            return None;
        }
        if let (Some(root), Some(proc_cgroup)) = (self.root_dir.as_deref(), orphan.proc_cgroup.as_deref())
            && let Some(subtree) = ipc_cgroup::cgroup_path_from_dir(root)
            && let Some(tid) = ipc_cgroup::thread_id_from_proc_cgroup_under(proc_cgroup, &subtree)
        {
            return Some(tid);
        }
        let group = orphan.pgrp?;
        let started = orphan.start_time?;
        if orphan.pid == group && self.ending_groups.contains_key(&(group, started)) {
            return None;
        }
        self.fallback_owner(orphan.pid, group, started)
    }

    pub(crate) fn ending_command(&self, orphan: &sys::ReapedOrphan) -> bool {
        let Some(started) = orphan.start_time else {
            return false;
        };
        self.ending_children.contains_key(&(orphan.pid, started))
            || orphan.pgrp.is_some_and(|group| {
                self.ending_groups
                    .keys()
                    .any(|&(leader, birth)| group == leader && started >= birth)
            })
    }

    /// The thread a running process belongs to: by its control group, or,
    /// for a thread whose harness could not be placed in one, by its POSIX
    /// process group.
    pub(crate) fn thread_id_for_pid(&self, process: sys::LiveProcess) -> Option<String> {
        self.pid_cgroup_owner(process.pid)
            .or_else(|| self.fallback_owner(process.pid, process.group, process.started))
    }

    pub(crate) fn ending_member(&self, thread: &str, process: sys::LiveProcess) -> bool {
        self.ending_children
            .get(&(process.pid, process.started))
            .is_some_and(|owner| owner == thread)
            || self
                .ending_groups
                .iter()
                .any(|(&(group, birth), owner)| owner == thread && group == process.group && process.started >= birth)
    }

    pub(crate) fn ending_pid(&self, thread: &str, pid: u32) -> bool {
        self.ending_groups.iter().any(|(&(group, birth), owner)| {
            owner == thread && sys::pid_in_process_group_including_zombie(pid, group, birth)
        }) || self
            .ending_children
            .iter()
            .any(|(&(child, birth), owner)| pid == child && owner == thread && sys::start_time(pid) == Some(birth))
    }

    pub(crate) fn ending_group(&self, thread: &str, group: u32, started: u64) -> bool {
        self.ending_groups
            .get(&(group, started))
            .is_some_and(|owner| owner == thread)
    }

    pub(crate) fn ending_processes(&self) -> bool {
        !self.ending_groups.is_empty() || !self.ending_children.is_empty()
    }

    pub(crate) fn ending_processes_for(&self, thread: &str) -> bool {
        self.ending_groups
            .values()
            .chain(self.ending_children.values())
            .any(|owner| owner == thread)
    }

    fn fallback_owner(&self, pid: u32, group: u32, birth: u64) -> Option<String> {
        if let Some(thread) = self.ending_children.get(&(pid, birth)) {
            return Some(thread.clone());
        }
        let matches = |&(pgid, started): &(u32, u64)| {
            started != 0
                && group == pgid
                && if pid == pgid {
                    birth == started
                } else {
                    birth >= started
                }
        };
        self.fallback_groups
            .iter()
            .find_map(|(thread, groups)| groups.iter().any(matches).then(|| thread.clone()))
            .or_else(|| {
                self.ending_groups
                    .iter()
                    .find_map(|(key, thread)| matches(key).then(|| thread.clone()))
            })
    }

    /// Returns the thread ID that owns `pid` according to control groups, if
    /// `pid` is placed in any `threads/<tid>` control group under `self.root_dir`.
    fn pid_cgroup_owner(&self, pid: u32) -> Option<String> {
        let root = self.root_dir.as_deref()?;
        if let Some(subtree) = ipc_cgroup::cgroup_path_from_dir(root) {
            if let Ok(content) = fs::read_to_string(format!("/proc/{pid}/cgroup")) {
                return ipc_cgroup::thread_id_from_proc_cgroup_under(&content, &subtree);
            }
            return None;
        }
        // Fallback scan across threads/<tid>/cgroup.procs for simulated non-/sys/fs/cgroup test roots.
        let threads_dir = root.join(ipc_cgroup::THREADS_DIR_NAME);
        let entries = fs::read_dir(&threads_dir).ok()?;
        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|ft| ft.is_dir()) {
                continue;
            }
            let Some(tid) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            let mut group_pids = Vec::new();
            collect_cgroup_pids(&entry.path(), &mut group_pids);
            if group_pids.contains(&pid) {
                return Some(tid);
            }
        }
        None
    }

    /// Lists live PIDs belonging to `thread_id` (excluding Lever itself,
    /// `harness_pid`, and `keep_harnesses`).
    ///
    /// For cgroup-backed threads, control-group membership (`cgroup.procs`
    /// beneath `threads/<thread_id>`) is authoritative. POSIX process groups
    /// are consulted only for recorded fallback launches when control-group
    /// placement was unavailable, and never admit a PID whose control group
    /// belongs to another thread.
    pub fn thread_child_pids(&self, thread_id: &str, harness_pid: Option<u32>, keep_harnesses: &[u32]) -> Vec<u32> {
        self.thread_children(thread_id, harness_pid, keep_harnesses, |_, _, _| {})
    }

    pub(crate) fn thread_children(
        &self,
        thread_id: &str,
        harness_pid: Option<u32>,
        keep_harnesses: &[u32],
        mut member: impl FnMut(u32, u32, u64),
    ) -> Vec<u32> {
        let self_pid = std::process::id();
        let mut pids = Vec::new();
        if let Some(dir) = self.thread_dir(thread_id)
            && dir.is_dir()
        {
            collect_cgroup_pids(&dir, &mut pids);
        }
        if let Some(groups) = self.fallback_groups.get(thread_id) {
            for &(pgid, started) in groups {
                for pid in sys::live_of_harness(pgid, started, keep_harnesses) {
                    if self.pid_cgroup_owner(pid).is_some_and(|owner| owner != thread_id) {
                        continue;
                    }
                    member(pid, pgid, started);
                    pids.push(pid);
                }
            }
        }
        pids.retain(|&pid| pid != self_pid && Some(pid) != harness_pid && !keep_harnesses.contains(&pid));
        pids.sort_unstable();
        pids.dedup();
        pids
    }

    /// Returns `true` when `pid` is a non-harness process belonging to `thread_id`.
    ///
    /// For cgroup-backed threads, control-group membership is authoritative so a
    /// process moved to another control group is never accepted via POSIX
    /// process-group fallback. Recorded fallback launches still match live and
    /// un-reaped zombie processes in their recorded POSIX process groups unless
    /// `/proc/<pid>/cgroup` identifies the PID as belonging to another thread.
    pub fn pid_belongs_to_thread(
        &self,
        thread_id: &str,
        pid: u32,
        harness_pid: Option<u32>,
        keep_harnesses: &[u32],
    ) -> bool {
        if pid == 0 || pid == std::process::id() || Some(pid) == harness_pid || keep_harnesses.contains(&pid) {
            return false;
        }
        if let Some(owner) = self.pid_cgroup_owner(pid) {
            return owner == thread_id;
        }
        if self
            .thread_child_pids(thread_id, harness_pid, keep_harnesses)
            .contains(&pid)
        {
            return true;
        }
        // Also match un-reaped zombies in fallback PGIDs so wait(process_exited) can open a pidfd without racing.
        if let Some(groups) = self.fallback_groups.get(thread_id) {
            for &(pgid, started) in groups {
                if sys::pid_in_process_group_including_zombie(pid, pgid, started) {
                    return true;
                }
            }
        }
        false
    }
}

fn collect_cgroup_pids(dir: &Path, out: &mut Vec<u32>) {
    if let Ok(procs) = fs::read_to_string(dir.join("cgroup.procs")) {
        for line in procs.lines() {
            if let Ok(pid) = line.trim().parse::<u32>() {
                out.push(pid);
            }
        }
    }
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|ft| ft.is_dir()) {
                collect_cgroup_pids(&entry.path(), out);
            }
        }
    }
}

#[cfg(test)]
use ipc_cgroup::is_valid_thread_cgroup_name as is_safe_cgroup_name;

/// Opens `<cgroup_dir>/cgroup.procs` for writing with `O_CLOEXEC`, ready for a
/// forked child to write `"0\n"` before `exec`.
pub(crate) fn open_procs_for_exec(cgroup_dir: &Path) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_CLOEXEC)
        .open(cgroup_dir.join("cgroup.procs"))
}

struct ActionDirectory(PathBuf);

impl Drop for ActionDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.0);
    }
}

pub(crate) struct ProjectActionGroup {
    kill: File,
    dir: ActionDirectory,
    _owner: Option<ActionDirectory>,
}

impl ProjectActionGroup {
    pub(crate) fn open(owner: &Path, standalone: bool) -> io::Result<(Self, File)> {
        let (dir, parent) = if standalone {
            fs::create_dir(owner)?;
            (owner.to_owned(), None)
        } else {
            let parent = match fs::create_dir(owner) {
                Ok(()) => Some(ActionDirectory(owner.to_owned())),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists && owner.is_dir() => None,
                Err(error) => return Err(error),
            };
            let child = owner.join("project-action");
            create_cgroup_dir(&child)?;
            (child, parent)
        };
        if !cgroup_is_empty(&dir) {
            return Err(io::Error::other("A project action is still running here."));
        }
        let dir = ActionDirectory(dir);
        let kill = OpenOptions::new().write(true).open(dir.0.join("cgroup.kill"))?;
        let procs = open_procs_for_exec(&dir.0)?;
        Ok((
            Self {
                kill,
                dir,
                _owner: parent,
            },
            procs,
        ))
    }

    pub(crate) fn finish(&mut self) -> io::Result<()> {
        self.kill.write_all(b"1\n")?;
        let deadline = Instant::now() + Duration::from_secs(2);
        while !cgroup_is_empty(&self.dir.0) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        if !cgroup_is_empty(&self.dir.0) {
            return Err(io::Error::other("The project action did not stop."));
        }
        Ok(())
    }
}

fn prepare_root(root: &Path) -> io::Result<()> {
    let meta = fs::metadata(root)?;
    if !meta.is_dir() {
        return Err(io::Error::new(io::ErrorKind::NotADirectory, "not a directory"));
    }
    if !root.join("cgroup.procs").exists() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "missing cgroup.procs (not a cgroup v2 directory)",
        ));
    }
    enable_controllers(root);
    let threads_dir = root.join(ipc_cgroup::THREADS_DIR_NAME);
    create_cgroup_dir(&threads_dir)?;
    enable_controllers(&threads_dir);
    let probe = threads_dir.join(format!(".probe-{}", std::process::id()));
    create_cgroup_dir(&probe)?;
    let _ = fs::remove_dir(&probe);
    Ok(())
}

fn create_cgroup_dir(dir: &Path) -> io::Result<()> {
    match fs::create_dir(dir) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
            if fs::metadata(dir)?.is_dir() {
                Ok(())
            } else {
                Err(io::Error::new(io::ErrorKind::AlreadyExists, "path is not a directory"))
            }
        }
        Err(err) => Err(err),
    }
}

/// Enables each available controller from `CONTROLLERS` on `dir/cgroup.subtree_control`.
/// Best-effort: cgroup membership and `cgroup.kill` work even when a controller
/// is not delegated by the Linux kernel.
fn enable_controllers(dir: &Path) {
    let Ok(available) = fs::read_to_string(dir.join("cgroup.controllers")) else {
        return;
    };
    let offered: Vec<&str> = available.split_whitespace().collect();
    let mut to_enable = Vec::new();
    for ctrl in CONTROLLERS {
        if offered.contains(&ctrl) {
            to_enable.push(ctrl);
        }
    }
    if to_enable.is_empty() {
        return;
    }
    let subtree = dir.join("cgroup.subtree_control");
    let combined = to_enable.iter().map(|c| format!("+{c}")).collect::<Vec<_>>().join(" ");
    if write_cgroup_file(&subtree, &format!("{combined}\n")).is_ok() {
        return;
    }
    for ctrl in to_enable {
        let _ = write_cgroup_file(&subtree, &format!("+{ctrl}\n"));
    }
}

fn write_cgroup_file(path: &Path, content: &str) -> io::Result<()> {
    let mut file = OpenOptions::new().write(true).open(path)?;
    file.write_all(content.as_bytes())
}

fn kill_cgroup_dir(dir: &Path, keep_pids: &[u32]) {
    let kill_path = dir.join("cgroup.kill");
    let used_cgroup_kill = write_cgroup_file(&kill_path, "1\n").is_ok();
    if !used_cgroup_kill {
        kill_cgroup_procs_fallback(dir, keep_pids);
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if cgroup_is_empty(dir) || Instant::now() >= deadline {
            break;
        }
        if used_cgroup_kill {
            let _ = write_cgroup_file(&kill_path, "1\n");
        } else {
            kill_cgroup_procs_fallback(dir, keep_pids);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn kill_cgroup_procs_fallback(dir: &Path, keep_pids: &[u32]) {
    let self_pid = std::process::id();
    let freeze_path = dir.join("cgroup.freeze");
    let froze = write_cgroup_file(&freeze_path, "1\n").is_ok();
    if let Ok(procs) = fs::read_to_string(dir.join("cgroup.procs")) {
        for line in procs.lines() {
            if let Ok(pid) = line.trim().parse::<u32>()
                && pid != self_pid
                && !keep_pids.contains(&pid)
            {
                sys::signal_pid(pid, libc::SIGKILL);
            }
        }
    }
    if froze {
        let _ = write_cgroup_file(&freeze_path, "0\n");
    }
}

fn cgroup_is_empty(dir: &Path) -> bool {
    if let Ok(events) = fs::read_to_string(dir.join("cgroup.events")) {
        for line in events.lines() {
            if let Some(val) = line.strip_prefix("populated ") {
                return val.trim() == "0";
            }
        }
    }
    match fs::read_to_string(dir.join("cgroup.procs")) {
        Ok(procs) => procs.trim().is_empty(),
        Err(_) => true,
    }
}

fn remove_cgroup_dir(dir: &Path) {
    let deadline = Instant::now() + Duration::from_millis(500);
    loop {
        match fs::remove_dir(dir) {
            Ok(()) => return,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return,
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            Err(_) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn temp_dir(name: &str) -> PathBuf {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("cl-cg-{}-{name}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_failed_action_releases_only_the_empty_owner_it_created() {
        let root = temp_dir("setup");
        let owner = root.join("t-book");
        assert!(ProjectActionGroup::open(&owner, false).is_err());
        assert!(!owner.exists());
        fs::create_dir(&owner).unwrap();
        assert!(ProjectActionGroup::open(&owner, false).is_err());
        assert!(owner.is_dir());
        assert!(!owner.join("project-action").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn missing_cgroup_root_logs_error_and_falls_back() {
        let dir = temp_dir("missing");
        let log_path = dir.join("lever.log");
        let mut log = Log::open(log_path.clone()).unwrap();
        let missing = dir.join("no-such-cgroup");

        let mgr = CgroupManager::init(missing.clone(), &mut log);
        assert!(mgr.project_action_dir("t-new").is_none());
        assert!(mgr.prepare_thread_group("t-abc", &mut log).is_none());

        let logged = fs::read_to_string(&log_path).unwrap();
        assert!(logged.contains("error:"), "{logged}");
        assert!(logged.contains(&missing.display().to_string()), "{logged}");
        assert!(logged.contains("without a control group"), "{logged}");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn one_cleanup_pass_backs_off_and_stops_retrying_a_persistent_group() {
        use std::io::{BufRead, BufReader};

        if !sys::in_reaper_test() {
            return;
        }
        let mut harness = sys::spawn_harness("sh", &["-c".into(), "sleep 30 & echo $!".into()], &[], &[]).unwrap();
        let pid = harness.id();
        let started = sys::start_time(pid).unwrap();
        let mut line = String::new();
        BufReader::new(harness.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let protected = line.trim().parse().unwrap();
        harness.wait().unwrap();
        let mut mgr = CgroupManager::disabled();
        mgr.record_fallback_process("thread", pid, started);
        mgr.kill_thread_group("thread", &[protected]);
        let mut waits = Vec::new();
        while let Some(next) = mgr.next_fallback_check() {
            if waits.len() == 8 {
                break;
            }
            waits.push(next.saturating_duration_since(Instant::now()));
            std::thread::sleep(*waits.last().unwrap());
            let _pass = sys::cleanup_pass();
            mgr.retry_fallback_kills(|_| vec![protected]);
        }
        assert!(!sys::pid_is_dead(protected));
        sys::signal_pid(protected, libc::SIGKILL);
        assert!(mgr.next_fallback_check().is_none(), "{waits:?}");
        assert!(waits.len() < 2 || waits.iter().any(|delay| *delay > Duration::from_millis(75)));
    }

    #[test]
    fn simulated_cgroup_root_prepares_threads_enables_controllers_and_kills() {
        let dir = temp_dir("sim");
        let log_path = dir.join("lever.log");
        let mut log = Log::open(log_path.clone()).unwrap();
        let root = dir.join("crowbar-lever");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("cgroup.procs"), "").unwrap();
        fs::write(root.join("cgroup.controllers"), "cpu memory pids\n").unwrap();
        fs::write(root.join("cgroup.subtree_control"), "").unwrap();

        let mut mgr = CgroupManager::init(root.clone(), &mut log);
        assert!(mgr.project_action_dir("t-new").is_some());
        assert_eq!(
            fs::read_to_string(root.join("cgroup.subtree_control")).unwrap(),
            "+cpu +memory +pids\n"
        );
        assert!(root.join("threads").is_dir());

        assert!(mgr.prepare_thread_group("../escape", &mut log).is_none());
        let tdir = mgr.prepare_thread_group("t-1234567890ab", &mut log).unwrap();
        assert_eq!(tdir, root.join("threads/t-1234567890ab"));
        assert!(tdir.is_dir());

        fs::write(tdir.join("cgroup.kill"), "").unwrap();
        fs::write(tdir.join("cgroup.events"), "populated 1\n").unwrap();
        mgr.prune_fallback_groups("t-1234567890ab", &[]);
        assert!(mgr.retired("t-1234567890ab"));
        fs::write(tdir.join("cgroup.events"), "populated 0\n").unwrap();
        mgr.prune_fallback_groups("t-1234567890ab", &[]);
        assert!(!mgr.retired("t-1234567890ab"));
        mgr.kill_thread_group("t-1234567890ab", &[]);
        assert_eq!(fs::read_to_string(tdir.join("cgroup.kill")).unwrap(), "1\n");

        fs::remove_file(tdir.join("cgroup.kill")).unwrap();
        fs::remove_file(tdir.join("cgroup.events")).unwrap();
        mgr.remove_if_empty("t-1234567890ab");
        assert!(!tdir.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn safe_cgroup_name_rejects_paths_and_empty_strings() {
        assert!(is_safe_cgroup_name("t-0123456789ab"));
        assert!(is_safe_cgroup_name("thread_1"));
        assert!(!is_safe_cgroup_name(""));
        assert!(!is_safe_cgroup_name("."));
        assert!(!is_safe_cgroup_name(".."));
        assert!(!is_safe_cgroup_name(".probe-1"));
        assert!(!is_safe_cgroup_name("cgroup.procs"));
        assert!(!is_safe_cgroup_name("a/b"));
        assert!(!is_safe_cgroup_name("../x"));
    }

    #[test]
    fn one_cleanup_pass_skips_the_harness_even_if_its_control_group_survives() {
        if !sys::in_reaper_test() {
            return;
        }
        let mut manager = CgroupManager {
            root_dir: Some(PathBuf::from(DEFAULT_CGROUP_DIR)),
            ..CgroupManager::disabled()
        };
        let mut harness = sys::spawn_harness("cat", &[], &[], &[]).unwrap();
        let pid = harness.id();
        let started = sys::start_time(pid).unwrap();
        let pass = sys::cleanup_pass();
        let mut tree = sys::HeldTree::begin(pid, started, &[]).unwrap();
        manager.kill_placed_harness(&mut tree);
        drop(pass);
        harness.wait().unwrap();
        let dir = manager.thread_dir("t-book").unwrap();
        let path = ipc_cgroup::cgroup_path_from_dir(&dir).unwrap();
        let mut orphan = sys::ReapedOrphan {
            pid,
            pgrp: Some(pid),
            start_time: Some(started),
            proc_cgroup: Some(format!("0::{path}\n")),
            command: Some("cat".into()),
            status: sys::ProcessExitStatus {
                exit_code: None,
                signal: Some(libc::SIGKILL),
            },
        };
        assert_eq!(manager.thread_id_for_orphan(&orphan), None);
        orphan.start_time = Some(started + 1);
        assert_eq!(manager.thread_id_for_orphan(&orphan).as_deref(), Some("t-book"));
    }

    #[test]
    fn generated_lever_thread_ids_round_trip_through_shared_parser() {
        assert_eq!(DEFAULT_CGROUP_DIR, ipc_cgroup::DEFAULT_LEVER_CGROUP_DIR);
        let root = Path::new(DEFAULT_CGROUP_DIR);
        for _ in 0..32 {
            let tid = format!("t-{}", sys::random_hex(6));
            assert!(is_safe_cgroup_name(&tid), "generated thread ID must be valid: {tid}");
            let dir = ipc_cgroup::thread_cgroup_dir(root, &tid).unwrap();
            let cgroup_path = ipc_cgroup::cgroup_path_from_dir(&dir).unwrap();
            let proc_content = format!("0::{cgroup_path}\n");
            assert_eq!(
                ipc_cgroup::thread_id_from_proc_cgroup_under(&proc_content, ipc_cgroup::DEFAULT_LEVER_CGROUP_PATH)
                    .as_deref(),
                Some(tid.as_str())
            );
        }
    }

    #[test]
    fn placement_failure_disables_new_placements_without_forgetting_existing_thread_groups() {
        let dir = temp_dir("place-fail");
        let log_path = dir.join("lever.log");
        let mut log = Log::open(log_path.clone()).unwrap();
        let root = dir.join("crowbar-lever");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("cgroup.procs"), "").unwrap();

        let mut mgr = CgroupManager::init(root.clone(), &mut log);
        assert!(mgr.project_action_dir("t-new").is_some());

        let dir_a = mgr.prepare_thread_group("t-aaaa", &mut log).unwrap();
        fs::write(dir_a.join("cgroup.kill"), "").unwrap();
        fs::write(dir_a.join("cgroup.events"), "populated 0\n").unwrap();

        let dir_b = mgr.prepare_thread_group("t-bbbb", &mut log).unwrap();
        assert!(dir_b.is_dir());
        mgr.note_spawn_placement_failed("t-bbbb", &io::Error::from_raw_os_error(libc::EACCES), &mut log);

        assert!(mgr.project_action_dir("t-new").is_none());
        assert!(!dir_b.exists());
        assert!(mgr.prepare_thread_group("t-cccc", &mut log).is_none());

        assert_eq!(mgr.thread_dir("t-aaaa"), Some(dir_a.clone()));
        mgr.kill_thread_group("t-aaaa", &[]);
        assert_eq!(fs::read_to_string(dir_a.join("cgroup.kill")).unwrap(), "1\n");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    #[expect(
        unsafe_code,
        reason = "test isolates child PGID with pre_exec and kills with SIGKILL"
    )]
    fn cgroup_backed_thread_does_not_accept_process_outside_cgroup_via_pgrp() {
        let dir = temp_dir("cgroup-auth");
        let log_path = dir.join("lever.log");
        let mut log = Log::open(log_path).unwrap();
        let root = dir.join("crowbar-lever");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("cgroup.procs"), "").unwrap();

        let mut mgr = CgroupManager::init(root, &mut log);
        let dir_a = mgr.prepare_thread_group("t-aaaa", &mut log).unwrap();

        let mut child = std::process::Command::new("/bin/sh");
        child
            .args(["-c", "sleep 30 & echo $!; wait"])
            .stdout(std::process::Stdio::piped())
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        unsafe {
            use std::os::unix::process::CommandExt;
            child.pre_exec(|| {
                libc::setpgid(0, 0);
                Ok(())
            });
        }
        let mut parent = child.spawn().expect("spawn sh");
        let parent_pid = parent.id();
        let mut line = String::new();
        {
            use std::io::BufRead;
            let mut reader = std::io::BufReader::new(parent.stdout.take().unwrap());
            reader.read_line(&mut line).unwrap();
        }
        let grandchild_pid: u32 = line.trim().parse().expect("grandchild pid");

        fs::write(dir_a.join("cgroup.procs"), format!("{parent_pid}\n")).unwrap();
        assert!(
            !mgr.pid_belongs_to_thread("t-aaaa", grandchild_pid, Some(parent_pid), &[]),
            "cgroup-backed thread must not accept a PID absent from its cgroup even in the harness's PGID"
        );
        assert!(
            !mgr.thread_child_pids("t-aaaa", Some(parent_pid), &[])
                .contains(&grandchild_pid),
            "cgroup-backed thread_child_pids must not leak a PID absent from its cgroup"
        );

        fs::write(dir_a.join("cgroup.procs"), format!("{parent_pid}\n{grandchild_pid}\n")).unwrap();
        assert!(mgr.pid_belongs_to_thread("t-aaaa", grandchild_pid, Some(parent_pid), &[]));
        assert!(
            mgr.thread_child_pids("t-aaaa", Some(parent_pid), &[])
                .contains(&grandchild_pid)
        );

        let parent_started = sys::start_time(parent_pid).unwrap();
        mgr.record_fallback_process("t-fallback", parent_pid, parent_started);
        assert!(
            !mgr.pid_belongs_to_thread("t-fallback", grandchild_pid, Some(parent_pid), &[]),
            "fallback PGID must not admit a PID owned by another thread's cgroup"
        );
        assert!(
            !mgr.thread_child_pids("t-fallback", Some(parent_pid), &[])
                .contains(&grandchild_pid),
            "fallback thread_child_pids must not admit a PID owned by another thread's cgroup"
        );

        fs::write(dir_a.join("cgroup.procs"), format!("{parent_pid}\n")).unwrap();
        assert!(mgr.pid_belongs_to_thread("t-fallback", grandchild_pid, Some(parent_pid), &[]));
        assert!(
            mgr.thread_child_pids("t-fallback", Some(parent_pid), &[])
                .contains(&grandchild_pid)
        );

        unsafe {
            libc::kill(-(parent_pid as i32), libc::SIGKILL);
        }
        let _ = parent.wait();
        let _ = fs::remove_dir_all(&dir);
    }
}
