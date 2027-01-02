//! Per-thread Linux control group (cgroup v2) lifecycle.
//!
//! On Base, Lever's runit service prepares `/sys/fs/cgroup/crowbar-lever`
//! while still root, hands it and its `lever/` leaf to the person's account,
//! and moves Lever into `crowbar-lever/lever`. At startup Lever enables
//! controllers on `crowbar-lever` and `crowbar-lever/threads` and then gives
//! each thread a control group, beneath its project group when it has one.
//!
//! When control groups are unavailable (for example on a kernel without cgroup
//! v2 or when Lever was started outside a delegated subtree), Lever logs why
//! and falls back to per-harness POSIX process groups so every thread still
//! runs on a process of its own and ends cleanly.

mod activity;
mod budgets;
mod observation;
mod registration;
pub(crate) use activity::Inspection;
pub(crate) use budgets::{ActionPlacement, CopyRelease, PlacementWatch, SavedGroup};
pub(crate) use observation::has_commands;
use observation::{Background, Directory, GroupState, Membership, OpenDirectory, visit_members};

use crate::log::{Event, Log};
use crate::sys;
use crowbar_ipc::cgroup as ipc_cgroup;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Default delegated cgroup v2 directory on Base.
pub const DEFAULT_CGROUP_DIR: &str = ipc_cgroup::DEFAULT_LEVER_CGROUP_DIR;

/// Controllers Lever asks its delegated subtree to offer to thread groups.
const CONTROLLERS: [&str; 3] = ["cpu", "memory", "pids"];

#[derive(Default)]
pub(crate) struct ProcessOwners {
    pub(crate) harness: Option<(u32, u64)>,
    pub(crate) terminal: &'static [&'static str],
    pub(crate) first_prompt: Option<u64>,
    pub(crate) commands: CommandOwners,
}

pub(crate) type CommandOwners = HashMap<(u32, u64), (u64, Option<String>)>;

#[derive(Clone)]
struct StoppingGroup {
    command: bool,
    pgid: u32,
    started: u64,
    next: Instant,
    delay: Duration,
}

enum RetryScope<'a> {
    Thread(&'a str),
    Group((u32, u64)),
}

#[derive(Clone)]
struct EndingChild {
    thread: Option<String>,
    origin: budgets::Origin,
    group: (u32, u64),
    signalled: bool,
}

impl EndingChild {
    fn belongs_to(&self, thread: &str) -> bool {
        self.thread.as_deref() == Some(thread)
    }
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
    group_handles: HashMap<(u32, u64), Arc<sys::GroupHandle>>,
    reused_leaders: HashMap<u32, u64>,
    ending_groups: HashMap<(u32, u64), budgets::EndingGroup>,
    ending_harnesses: HashSet<(u32, u64)>,
    ending_children: HashMap<(u32, u64), EndingChild>,
    stopping: Vec<StoppingGroup>,
    retired_groups: HashMap<String, Retirement>,
    groups: budgets::Groups,
}

pub(crate) enum EarlierWork<'a> {
    Empty,
    Unverified,
    Present(&'a str, Option<usize>),
}

#[cfg(test)]
impl<'a> EarlierWork<'a> {
    pub(crate) fn confirmed(self) -> Option<(&'a str, Option<usize>)> {
        match self {
            Self::Present(id, count) => Some((id, count)),
            Self::Empty | Self::Unverified => None,
        }
    }
}

#[derive(Clone)]
struct Retirement {
    id: String,
    departing: Option<(u32, u64)>,
    fallback: Vec<(u32, u64)>,
    session: Option<Directory>,
}

impl Retirement {
    fn new(harness: Option<u32>, fallback: Vec<(u32, u64)>) -> Self {
        Self {
            id: sys::random_hex(12),
            departing: harness.and_then(|pid| sys::start_time(pid).map(|start| (pid, start))),
            fallback,
            session: None,
        }
    }
}

#[derive(Clone, Copy)]
enum Members {
    All,
    Earlier,
    Current,
}

impl CgroupManager {
    /// Disabled manager for in-process tests that do not spawn OS processes.
    pub fn disabled() -> Self {
        Self {
            root_dir: None,
            placement_disabled: true,
            fallback_groups: HashMap::new(),
            group_handles: HashMap::new(),
            reused_leaders: HashMap::new(),
            ending_groups: HashMap::new(),
            ending_harnesses: HashSet::new(),
            ending_children: HashMap::new(),
            stopping: Vec::new(),
            retired_groups: HashMap::new(),
            groups: Default::default(),
        }
    }

    /// Initializes per-thread control groups under `root`.
    ///
    /// If `root` is absent, not a cgroup v2 directory, or not writable by this
    /// account, logs the reason and returns a fallback manager so Lever still
    /// runs each thread on a process of its own.
    pub fn init(root: PathBuf, log: &mut Log) -> Self {
        let mut unavailable = |err: &io::Error| {
            let _ = log.write(
                Event::Error,
                &format!(
                    "control group {} could not be prepared ({err}). New threads can run without a control group",
                    root.display()
                ),
            );
        };
        let Ok(threads) = prepare_root(&root).inspect_err(&mut unavailable) else {
            return Self::disabled();
        };
        let probe = threads.join(format!(".probe-{}", std::process::id()));
        let placement_disabled = create_cgroup_dir(&probe).inspect_err(unavailable).is_err();
        if !placement_disabled {
            let _ = fs::remove_dir(&probe);
        }
        Self {
            root_dir: Some(root),
            placement_disabled,
            ..Self::disabled()
        }
    }

    /// Path of `thread_id`'s control group directory, if control groups were
    /// initialized and `thread_id` is a safe single path component.
    pub fn thread_dir(&self, thread_id: &str) -> Option<PathBuf> {
        if let Some(path) = self.expected_dir(thread_id) {
            return path;
        }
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
        if let Some(running) = self.saved_action_may_remain(owner) {
            return running;
        }
        if self.root_dir.is_none() {
            return false;
        }
        self.thread_dir(owner)
            .is_none_or(|group| !self.action_group_stopped(&group))
    }

    fn end_legacy_project_action(&self, id: &str) {
        let Some(root) = &self.root_dir else { return };
        let Some(owner) = ipc_cgroup::thread_cgroup_dir(root, id) else {
            return;
        };
        let action = owner.join("project-action");
        if ![&owner, &action]
            .into_iter()
            .all(|path| fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()))
        {
            return;
        }
        if write_cgroup_file(&action.join("cgroup.kill"), "1\n").is_err() {
            kill_cgroup_procs_fallback(&action, &[]);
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
        self.release_session(thread_id);
        self.placement_disabled = true;
    }

    pub(crate) fn release_session(&mut self, thread_id: &str) {
        self.remove_if_empty(thread_id);
        if let Some(group) = self.retired_groups.get_mut(thread_id) {
            group.session = None;
        }
        self.clear_empty_retirement(thread_id);
    }

    /// Records a harness's POSIX process group (`pgid == pid`) for fallback
    /// teardown when control groups are unavailable.
    pub fn record_fallback_process(&mut self, thread_id: &str, pid: u32, started: u64) {
        self.record_fallback_group(thread_id, (pid, started), None);
    }

    pub(crate) fn record_fallback_group(
        &mut self,
        thread_id: &str,
        group: (u32, u64),
        handle: Option<Arc<sys::GroupHandle>>,
    ) {
        let (pid, started) = group;
        if self.superseded(group) {
            return;
        }
        self.remember_group(group, handle);
        if self.tracks_fallback(thread_id, group) {
            return;
        }
        let replaced: Vec<_> = self
            .registered_groups()
            .filter(|&((leader, birth), _)| leader == pid && birth < started)
            .map(|(id, thread)| (id, thread.clone()))
            .collect();
        if !replaced.is_empty()
            || self.reused_leaders.contains_key(&pid)
            || self
                .stopping
                .iter()
                .any(|stop| stop.pgid == pid && stop.started < started)
            || self
                .ending_children
                .values()
                .any(|child| child.group.0 == pid && child.group.1 < started)
        {
            self.reused_leaders.insert(pid, started);
        }
        for (id, thread) in replaced {
            self.remove_ending_group(id);
            self.remove_fallback_group(&thread, id);
            self.clear_empty_retirement(&thread);
        }
        self.fallback_groups
            .entry(thread_id.to_owned())
            .or_default()
            .push(group);
    }

    pub(crate) fn needs_new_group(
        &mut self,
        thread: &str,
        project: Option<&str>,
        owners: impl FnOnce() -> ProcessOwners,
    ) -> bool {
        if !self.changed_project(thread, project) {
            return false;
        }
        if self.placement_disabled && self.expected_dir(thread).is_none() {
            let pass = sys::cleanup_pass();
            let mut current = Vec::new();
            let members = self.members(thread, None, &[], Members::All, |pid, group, birth| {
                if !self.ending_group(thread, group, birth) {
                    current.push(pid);
                }
            });
            if !members.complete() || self.has_fallback_work(thread) && !pass.process_scan_complete() {
                return true;
            }
            return !self.move_fallback(thread, project, current, &owners());
        }
        true
    }

    pub(crate) fn retire(&mut self, thread: &str, harness: Option<u32>) {
        let fallback = self.fallback_groups.get(thread).cloned().unwrap_or_default();
        self.retired_groups
            .insert(thread.to_owned(), Retirement::new(harness, fallback));
    }

    pub(crate) fn group_may_remain(&self, thread: &str) -> bool {
        self.has_fallback_work(thread) || self.group_draining(thread)
    }

    pub(crate) fn retired(&self, thread: &str) -> bool {
        self.retired_groups.contains_key(thread)
    }

    pub(crate) fn retired_threads(&self) -> impl Iterator<Item = &String> {
        self.retired_groups.keys()
    }

    fn background(&self, thread: &str, active: Option<(u32, u64)>, keep: &[u32]) -> Background {
        let _pass = sys::cleanup_pass();
        let departing = self.retired_groups.get(thread).and_then(|group| group.departing);
        Background::observe(departing, || self.earlier_members(thread, active, keep))
    }

    pub(crate) fn copy_in_use(&self, thread: &str, active: Option<(u32, u64)>, keep: &[u32]) -> bool {
        self.background(thread, active, keep).may_remain()
            || self
                .retired_groups
                .get(thread)
                .and_then(|group| group.session.as_ref())
                .is_some_and(Membership::session_unresolved)
    }

    fn retired_background(&self, thread: &str, active: Option<(u32, u64)>, keep: &[u32]) -> Background {
        if self.retired(thread)
            || self.expected_dir(thread) == Some(None)
            || !self.moved_commands(thread).is_empty()
            || self.unresolved_commands(thread)
        {
            self.background(thread, active, keep)
        } else {
            Background::default()
        }
    }

    pub(crate) fn retirement(&self, thread: &str, active: Option<(u32, u64)>, keep: &[u32]) -> EarlierWork<'_> {
        let work = self.retired_background(thread, active, keep);
        if work.present()
            && let Some(group) = self.retired_groups.get(thread)
        {
            EarlierWork::Present(&group.id, work.count())
        } else if work.may_remain() {
            EarlierWork::Unverified
        } else {
            EarlierWork::Empty
        }
    }

    pub(crate) fn earlier_members(&self, thread: &str, active: Option<(u32, u64)>, keep: &[u32]) -> Membership {
        let mut found = self.members(thread, active.map(|(pid, _)| pid), keep, Members::Earlier, |_, _, _| {});
        if !found.pids.is_empty() {
            let mut other = Vec::new();
            if let Some(dir) = self.leaf_dir(thread) {
                collect_cgroup_pids(&dir.join("project-action"), &mut other);
            }
            if let Some((pid, started)) = active
                && self.group_current((pid, started)).unwrap_or(false)
            {
                other.extend(sys::live_of_harness(pid, started, keep));
            }
            found.pids.retain(|pid| !other.contains(pid));
        }
        found
    }

    pub(crate) fn groups_to_recheck(&self, thread: &str, keep: &[u32]) -> Vec<(u32, u64)> {
        self.fallback_groups
            .get(thread)
            .into_iter()
            .flatten()
            .copied()
            .filter(|&(pgid, started)| {
                self.group_current((pgid, started)).unwrap_or(false) && sys::group_needs_recheck(pgid, started, keep)
            })
            .collect()
    }

    pub(crate) fn stop_retired_group(
        &mut self,
        thread: &str,
        group: (u32, u64),
        keep: &[u32],
    ) -> Option<sys::HeldTree> {
        self.remove_fallback_group(thread, group)?;
        self.end_fallback_group(thread, group.0, group.1, keep)
    }

    fn remove_fallback_group(&mut self, thread: &str, group: (u32, u64)) -> Option<()> {
        if let Some(retired) = self.retired_groups.get_mut(thread) {
            retired.fallback.retain(|&id| id != group);
        }
        let groups = self.fallback_groups.get_mut(thread)?;
        let index = groups.iter().position(|&entry| entry == group)?;
        groups.swap_remove(index);
        self.groups.placements.invalidate();
        if groups.is_empty() {
            self.fallback_groups.remove(thread);
        }
        Some(())
    }

    fn remove_ending_group(&mut self, group: (u32, u64)) -> Option<budgets::EndingGroup> {
        let owner = self.ending_groups.remove(&group)?;
        self.groups.placements.invalidate();
        Some(owner)
    }

    /// Removes `threads/<thread_id>` if it is empty (best-effort after a
    /// graceful idle stop, leaving the group in place if a background process
    /// of the thread still runs in it).
    pub fn remove_if_empty(&self, thread_id: &str) {
        if let Some(dir) = self.leaf_dir(thread_id) {
            remove_empty_sessions(&dir);
            let _ = fs::remove_dir(dir);
        } else if let Some(leaf) = self.vacated_leaf(thread_id) {
            remove_vacated_leaf(leaf);
        }
    }

    /// Drops any recorded fallback process groups for `thread_id` that have no
    /// live processes remaining, avoiding stale PID references after idle stops.
    pub fn prune_fallback_groups(&mut self, thread_id: &str, keep_pids: &[u32]) {
        self.prune_empty_fallback_groups(thread_id, keep_pids);
        self.release_transferred_groups(thread_id);
        self.clear_empty_retirement(thread_id);
        self.retire_remaining_work(thread_id);
    }

    fn fallback_group_expired(&self, (pgid, started): (u32, u64), keep_pids: &[u32]) -> bool {
        if started == 0 {
            sys::group_gone(pgid)
        } else {
            self.group_expired((pgid, started)) || !sys::original_group_remains(pgid, started, keep_pids)
        }
    }

    pub(crate) fn prune_empty_fallback_groups(&mut self, thread_id: &str, keep_pids: &[u32]) {
        let expired: Vec<_> = self
            .fallback_groups
            .get(thread_id)
            .into_iter()
            .flatten()
            .copied()
            .filter(|&group| self.fallback_group_expired(group, keep_pids))
            .collect();
        for group in expired {
            self.remove_fallback_group(thread_id, group);
        }
    }

    pub(crate) fn prune_empty_fallback_group(&mut self, thread_id: &str, group: (u32, u64)) {
        let _ = self.remove_fallback_group(thread_id, group);
    }

    fn retire_remaining_work(&mut self, thread_id: &str) {
        if !self.retired(thread_id) && self.group_may_remain(thread_id) {
            self.retire(thread_id, None);
        }
    }

    fn earlier_control_group(&self, thread: &str, dir: &Directory) -> Membership {
        let retirement = self.retired_groups.get(thread);
        let departing = retirement
            .and_then(|group| group.departing)
            .is_some_and(|(pid, started)| !sys::identity_ended(pid, started));
        Membership::earlier(dir, retirement.and_then(|group| group.session.as_ref()), departing)
    }

    fn kill_control_group(&mut self, thread_id: &str, keep_pids: &[u32]) {
        if matches!(self.retirement(thread_id, None, keep_pids), EarlierWork::Unverified)
            && self
                .thread_leaf(thread_id)
                .is_none_or(|dir| !self.earlier_control_group(thread_id, dir).complete())
        {
            if self.thread_leaf(thread_id).is_some_and(Directory::current)
                && let Some(group) = self.retired_groups.get_mut(thread_id)
                && let Some(session) = group.session.take_if(|dir| dir.current_or_missing())
            {
                session.with_verified_dir(|dir| {
                    kill_cgroup_dir(dir, keep_pids);
                    if cgroup_is_empty(dir) {
                        remove_cgroup_dir(&session);
                    }
                });
            }
            return;
        }
        self.retired_groups.remove(thread_id);
        if let Some(leaf) = self.thread_leaf(thread_id) {
            leaf.with_verified_dir(|dir| {
                kill_cgroup_dir(dir, keep_pids);
                remove_empty_sessions(dir);
                if cgroup_is_empty(dir) {
                    remove_cgroup_dir(leaf);
                }
            });
        }
    }

    pub(crate) fn kill_thread_group(&mut self, thread_id: &str, keep_pids: &[u32]) -> Vec<sys::HeldTree> {
        let commands = self.moved_commands(thread_id);
        let pass = self.has_move_history(thread_id).then(sys::cleanup_pass);
        let mut pending = self.retry_children(keep_pids, RetryScope::Thread(thread_id));
        self.kill_control_group(thread_id, keep_pids);
        if let Some(groups) = self.fallback_groups.remove(thread_id) {
            self.groups.placements.invalidate();
            for (pgid, started) in groups {
                pending.extend(self.end_fallback_group(thread_id, pgid, started, keep_pids));
            }
        }
        for root in commands {
            if !self.ending_children.contains_key(&root)
                && let Some(tree) = self.hold_command(thread_id, root, keep_pids)
            {
                pending.extend(self.kill_fallback_tree(tree, keep_pids));
            }
        }
        drop(pass);
        let pending = self.finish_standalone(pending, |_| keep_pids.to_vec());
        self.retire_remaining_work(thread_id);
        pending
    }

    fn hold_command(&self, thread: &str, root: (u32, u64), keep: &[u32]) -> Option<sys::HeldTree> {
        if keep.contains(&root.0) || !self.command_member(thread, root, root.0).unwrap_or(false) {
            return None;
        }
        sys::LiveProcess::read(root.0)?;
        sys::HeldTree::command(root.0, root.1, keep, |pid| {
            self.command_member(thread, root, pid).unwrap_or(false)
        })
    }

    fn end_fallback_group(&mut self, thread: &str, pgid: u32, started: u64, keep: &[u32]) -> Option<sys::HeldTree> {
        if self.group_expired((pgid, started)) || !sys::original_group_remains(pgid, started, &[]) {
            return None;
        }
        self.record_ending_group(thread, (pgid, started));
        let claim = |pid| self.claim_fallback(pid, (pgid, started));
        if let Some(tree) = sys::HeldTree::begin(pgid, started, keep, claim) {
            return self.kill_fallback_tree(tree, keep);
        }
        sys::kill_fallback_group(pgid, started, keep, claim, |pid| self.fallback_target(pid));
        self.check_after_kill(pgid, started, keep, false);
        None
    }

    pub(crate) fn kill_placed_harness(&mut self, thread: &str, tree: &mut sys::HeldTree) {
        self.ending_harnesses.insert((tree.root, tree.started));
        tree.finish(|pid| self.stop_target(pid, Some(thread)));
    }

    fn group_transferred(&self, pgid: u32, started: u64) -> bool {
        if self.root_dir.is_none() || !self.group_current((pgid, started)).unwrap_or(false) {
            return false;
        }
        let pass = sys::cleanup_pass();
        let members = sys::live_of_harness(pgid, started, &[]);
        !members.is_empty()
            && pass.process_scan_complete()
            && members
                .into_iter()
                .all(|pid| matches!(self.pid_cgroup_owner(pid), Ok(Some(_))))
    }

    fn release_transferred_groups(&mut self, thread: &str) {
        let Some(retired) = self.retired_groups.get(thread) else {
            return;
        };
        let transferred: Vec<_> = retired
            .fallback
            .iter()
            .copied()
            .filter(|&(pgid, started)| {
                !self.ending_groups.contains_key(&(pgid, started)) && self.group_transferred(pgid, started)
            })
            .collect();
        for group in transferred {
            self.remove_fallback_group(thread, group);
        }
    }

    pub(crate) fn empty_fallback_owners(&self) -> impl Iterator<Item = (String, (u32, u64))> + '_ {
        self.fallback_registrations()
            .filter(|&(group, _)| self.fallback_group_expired(group, &[]))
            .map(|(group, thread)| (thread.clone(), group))
    }

    pub(crate) fn forget_reaped_groups(&mut self) {
        self.ending_harnesses
            .retain(|&(pid, started)| !sys::identity_ended(pid, started));
        let mut ended: HashSet<_> = self
            .ending_groups
            .keys()
            .copied()
            .chain(
                self.stopping
                    .iter()
                    .filter(|stop| !stop.command)
                    .map(|stop| (stop.pgid, stop.started)),
            )
            .collect();
        ended.retain(|&(pgid, started)| {
            self.superseded((pgid, started))
                || !sys::original_group_remains(pgid, started, &[])
                || self.group_transferred(pgid, started)
        });
        for &identity in &ended {
            if let Some(owner) = self.remove_ending_group(identity) {
                self.remove_fallback_group(&owner.thread, identity);
                self.clear_empty_retirement(&owner.thread);
            }
        }
        if !self.group_handles.is_empty() {
            let tracked: HashSet<_> = self.registered_groups().map(|(group, _)| group).collect();
            self.group_handles
                .retain(|group, handle| tracked.contains(group) || handle.present().unwrap_or(false));
        }
        let gone: Vec<_> = self
            .ending_children
            .keys()
            .copied()
            .filter(|&(pid, started)| {
                sys::identity_ended(pid, started) || matches!(self.pid_cgroup_owner(pid), Ok(Some(_)))
            })
            .collect();
        let mut finished: HashSet<_> = gone
            .into_iter()
            .filter_map(|id| self.ending_children.remove(&id)?.thread)
            .collect();
        finished.extend(
            self.retired_groups
                .iter()
                .filter(|(thread, group)| !group.fallback.is_empty() || self.has_move_history(thread))
                .map(|(thread, _)| thread.clone()),
        );
        for thread in finished {
            self.release_transferred_groups(&thread);
            self.clear_empty_retirement(&thread);
        }
        self.stopping.retain(|stop| {
            let group = (stop.pgid, stop.started);
            !stop.command && !ended.contains(&group)
                || self
                    .ending_children
                    .values()
                    .any(|child| child.signalled && child.group == group)
        });
    }

    fn remember_held_children(&mut self, tree: &sys::HeldTree, ready: bool) {
        let group = tree.retry.unwrap_or((tree.root, tree.started));
        let thread = if tree.command {
            self.command_owner((tree.root, tree.started)).map(str::to_owned)
        } else {
            self.registered_groups()
                .find_map(|(id, owner)| (id == group).then(|| owner.clone()))
        };
        for id in tree.held_children() {
            if !self.ending_children.contains_key(&id) {
                let origin = thread.as_deref().map_or(budgets::Origin::Unknown, |thread| {
                    self.process_project(thread, id, self.ending_groups.get(&group))
                });
                self.ending_children.insert(
                    id,
                    EndingChild {
                        thread: thread.clone(),
                        origin,
                        group,
                        signalled: false,
                    },
                );
            }
            if ready && let Some(child) = self.ending_children.get_mut(&id) {
                child.signalled = true;
                if let Some(thread) = &child.thread {
                    self.retired_groups
                        .entry(thread.clone())
                        .or_insert_with(|| Retirement::new(None, Vec::new()));
                }
            }
        }
    }

    pub(crate) fn kill_fallback_tree(&mut self, mut tree: sys::HeldTree, keep: &[u32]) -> Option<sys::HeldTree> {
        let group = (tree.root, tree.started);
        let command = tree.command;
        let ready = tree.ready(
            keep,
            command || !self.superseded(group),
            |pid| {
                if command {
                    self.command_owner(group)
                        .is_some_and(|thread| self.command_member(thread, group, pid).unwrap_or(false))
                } else {
                    self.claim_fallback(pid, group)
                }
            },
            |pid| self.pid_cgroup_owner(pid).map(|owner| owner.is_none()),
        );
        self.remember_held_children(&tree, ready || tree.retry.is_some());
        if !ready {
            return Some(tree);
        }
        tree.finish(|pid| self.fallback_target(pid));
        if tree.retry.is_none() {
            self.check_after_kill(tree.root, tree.started, keep, command);
        }
        None
    }

    fn check_after_kill(&mut self, pgid: u32, started: u64, keep: &[u32], command: bool) {
        let identity = (pgid, started);
        let same_group = |group: &StoppingGroup| (group.pgid, group.started) == identity;
        if kept_harness(keep, identity) && !self.stopping.iter().any(same_group) {
            return;
        }
        let mut remains = !command && !self.superseded(identity) && sys::original_group_remains(pgid, started, &[]);
        if !command && (!remains || self.group_transferred(pgid, started)) {
            self.forget_reaped_groups();
            remains = self.ending_groups.contains_key(&identity);
        }
        if !remains
            && !self
                .ending_children
                .values()
                .any(|child| child.signalled && child.group == identity)
        {
            return;
        }
        if remains && let Some(owner) = self.ending_groups.get(&identity).map(|group| group.thread.clone()) {
            self.record_fallback_process(&owner, pgid, started);
            let group = self
                .retired_groups
                .entry(owner)
                .or_insert_with(|| Retirement::new(None, Vec::new()));
            if !group.fallback.contains(&identity) {
                group.fallback.push(identity);
            }
        }
        if let Some(retry) = self.stopping.iter_mut().find(|group| same_group(group)) {
            if remains {
                retry.command = false;
            }
        } else {
            let delay = Duration::from_millis(50);
            self.stopping.push(StoppingGroup {
                command,
                pgid,
                started,
                next: sys::cleanup_started().unwrap_or_else(Instant::now) + delay,
                delay,
            });
        }
    }

    pub(crate) fn next_fallback_check(&self) -> Option<Instant> {
        self.stopping
            .iter()
            .map(|group| group.next)
            .chain(self.next_action_retry())
            .min()
    }

    pub(crate) fn stop_target(&self, pid: u32, placed: Option<&str>) -> bool {
        self.pid_cgroup_owner(pid).is_ok_and(|owner| owner.as_deref() == placed)
    }

    pub(crate) fn claim_fallback(&self, pid: u32, group: (u32, u64)) -> bool {
        self.fallback_target(pid) && self.fallback_member(pid, group)
    }

    fn fallback_target(&self, pid: u32) -> bool {
        self.stop_target(pid, None)
    }

    fn retry_children(&mut self, keep: &[u32], scope: RetryScope<'_>) -> Vec<sys::HeldTree> {
        let mut pending = Vec::new();
        let mut children: Vec<_> = self
            .ending_children
            .iter()
            .filter_map(|(&id, child)| {
                let include = match scope {
                    RetryScope::Thread(thread) => child.belongs_to(thread),
                    RetryScope::Group(group) => child.group == group,
                };
                (child.signalled && include && !kept_harness(keep, child.group)).then_some((id, child.group))
            })
            .collect();
        children.sort_unstable_by_key(|&(id, group)| (id != group, id.1, id.0));
        let mut held = HashSet::new();
        let mut exact = Vec::new();
        for (id, group) in children {
            if held.contains(&id) || keep.contains(&id.0) {
                continue;
            }
            let Some(thread) = self.command_owner(id) else {
                exact.push(id);
                continue;
            };
            if self.ending_children[&id].belongs_to(thread)
                && let Some(mut tree) = self.hold_command(thread, id, keep)
            {
                held.extend(tree.held_children());
                tree.retry = Some(group);
                pending.extend(self.kill_fallback_tree(tree, keep));
                if matches!(scope, RetryScope::Thread(_)) {
                    self.check_after_kill(group.0, group.1, keep, true);
                }
            }
        }
        sys::HeldTree::retry_children(exact.into_iter(), keep, |pid| self.fallback_target(pid));
        pending
    }

    pub(crate) fn retry_fallback_kills(&mut self, keep_for: impl Fn(u32) -> Vec<u32>) -> Vec<sys::HeldTree> {
        let mut pending = Vec::new();
        let pass = sys::cleanup_pass();
        let now = pass.began;
        self.retry_interrupted_actions(now);
        let mut stopping = std::mem::take(&mut self.stopping);
        stopping.retain_mut(|group| {
            if group.next > now {
                return true;
            }
            let keep = &keep_for(group.pgid);
            let identity = (group.pgid, group.started);
            let trees = self.retry_children(keep, RetryScope::Group(identity));
            if !group.command && !self.superseded(identity) {
                sys::retry_process_group(group.pgid, group.started, keep, |pid| {
                    sys::start_time(pid).is_some_and(|birth| !self.ending_children.contains_key(&(pid, birth)))
                        && self.claim_fallback(pid, identity)
                });
            }
            group.delay *= 2;
            group.next = trees.iter().map(|tree| tree.deadline).max().unwrap_or(now) + group.delay;
            pending.extend(trees);
            group.delay < Duration::from_secs(1) && !kept_harness(keep, identity)
        });
        self.stopping = stopping;
        self.forget_reaped_groups();
        drop(pass);
        self.finish_standalone(pending, keep_for)
    }

    fn finish_standalone(
        &mut self,
        mut pending: Vec<sys::HeldTree>,
        keep_for: impl Fn(u32) -> Vec<u32>,
    ) -> Vec<sys::HeldTree> {
        if sys::cleanup_started().is_none() {
            while let Some(tree) = pending.pop() {
                std::thread::sleep(tree.next.saturating_duration_since(Instant::now()));
                let _pass = sys::cleanup_pass();
                let keep = keep_for(tree.root);
                pending.extend(self.kill_fallback_tree(tree, &keep));
            }
        }
        pending
    }

    /// Resolves which thread owns a reaped orphan using its `/proc/<pid>/cgroup`
    /// snapshot (when control groups are active) or its fallback POSIX process
    /// group `(pgid, start_time)`.
    pub fn thread_id_for_orphan(&self, orphan: &sys::ReapedOrphan) -> Option<String> {
        self.orphan_owner(orphan).map(|(thread, _)| thread)
    }

    pub(crate) fn orphan_owner(&self, orphan: &sys::ReapedOrphan) -> Option<(String, Option<sys::GroupMember>)> {
        self.owner_at_exit(orphan.pid, orphan.member(), orphan.proc_cgroup.as_deref(), &[])
    }

    pub(crate) fn owner_at_exit(
        &self,
        pid: u32,
        member: Option<sys::GroupMember>,
        cgroup: Option<&str>,
        protected: &[u32],
    ) -> Option<(String, Option<sys::GroupMember>)> {
        if member.is_some_and(|process| self.ending_harnesses.contains(&(pid, process.started))) {
            return None;
        }
        if let (Some(root), Some(proc_cgroup)) = (self.root_dir.as_deref(), cgroup)
            && let Some(subtree) = ipc_cgroup::cgroup_path_from_dir(root)
            && let Some(tid) = self.verified_owner(proc_cgroup, &subtree).ok()?
        {
            return Some((tid, None));
        }
        let member = member?;
        if member.pid == member.group && self.ending_groups.contains_key(&(member.group, member.started)) {
            return None;
        }
        let owner = self.fallback_owner(member, || member.exited());
        self.observe_exiting_command(owner.as_ref().ok().and_then(Option::as_deref), member, protected);
        Some((owner.ok()??, Some(member)))
    }

    /// The thread a running process belongs to: by its control group, or,
    /// for a thread whose harness could not be placed in one, by its POSIX
    /// process group.
    pub fn thread_id_for_pid(&self, pid: u32) -> Option<String> {
        self.identified_thread(pid).ok().flatten()
    }

    pub(crate) fn identified_thread(&self, pid: u32) -> io::Result<Option<String>> {
        if let Some(tid) = self.pid_cgroup_owner(pid)? {
            return Ok(Some(tid));
        }

        if self.fallback_groups.is_empty() && !self.ending_processes() && !self.has_moved_commands() {
            return Ok(None);
        }
        let process = sys::LiveProcess::read(pid).ok_or_else(|| io::Error::other("Could not identify the process."))?;
        self.fallback_owner(process.member(), || Some(process))
    }

    fn command_ancestor(&self, mut process: sys::LiveProcess) -> io::Result<Option<String>> {
        let pid = process.pid;
        let mut seen = HashSet::new();
        while process.parent > 1 && seen.insert(process.pid) {
            let Some(parent) = process.command_parent(|id| self.command_owner(id).is_some()) else {
                break;
            };
            let root = (parent.pid, parent.started);
            if let Some(thread) = self.command_owner(root) {
                return Ok(self.command_member(thread, root, pid)?.then(|| thread.to_owned()));
            }
            process = parent;
        }
        Ok(None)
    }

    pub(crate) fn ending_member(&self, thread: &str, process: sys::GroupMember) -> bool {
        self.ending_children
            .get(&(process.pid, process.started))
            .is_some_and(|child| child.belongs_to(thread))
            || self
                .ending_groups
                .iter()
                .any(|(&group, owner)| owner.thread == thread && self.member_of(process, group).unwrap_or(false))
    }

    pub(crate) fn ending_pid(&self, thread: &str, pid: u32) -> bool {
        self.ending_groups
            .iter()
            .any(|(&group, owner)| owner.thread == thread && self.member_including_zombie(pid, group))
            || self.ending_children.iter().any(|(&(child, birth), owner)| {
                pid == child && owner.belongs_to(thread) && sys::start_time(pid) == Some(birth)
            })
    }

    pub(crate) fn ending_group(&self, thread: &str, group: u32, started: u64) -> bool {
        self.ending_groups
            .get(&(group, started))
            .is_some_and(|owner| owner.thread == thread)
    }

    pub(crate) fn ending_processes(&self) -> bool {
        !self.ending_groups.is_empty() || !self.ending_children.is_empty()
    }

    pub(crate) fn ending_processes_for(&self, thread: &str) -> bool {
        self.ending_groups.values().any(|owner| owner.thread == thread)
            || self.ending_children.values().any(|child| child.belongs_to(thread))
    }

    fn fallback_owner(
        &self,
        member: sys::GroupMember,
        process: impl FnOnce() -> Option<sys::LiveProcess>,
    ) -> io::Result<Option<String>> {
        let command = self.command_owner((member.pid, member.started));
        let owner = self.registered_owner(member, command).map(|owner| owner.or(command));
        if !matches!(owner, Ok(Some(_)))
            && self.has_moved_commands()
            && let Some(process) = process()
            && let Some(thread) = self.command_ancestor(process)?
        {
            return Ok(Some(thread));
        }
        Ok(owner?.map(str::to_owned))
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
        member: impl FnMut(u32, u32, u64),
    ) -> Vec<u32> {
        self.members(thread_id, harness_pid, keep_harnesses, Members::All, member)
            .pids
    }

    pub(crate) fn session_child_pids(&self, thread: &str, harness: u32, keep_harnesses: &[u32]) -> Vec<u32> {
        self.members(thread, Some(harness), keep_harnesses, Members::Current, |_, _, _| {})
            .pids
    }

    fn members(
        &self,
        thread_id: &str,
        harness_pid: Option<u32>,
        keep_harnesses: &[u32],
        scope: Members,
        mut member: impl FnMut(u32, u32, u64),
    ) -> Membership {
        let self_pid = std::process::id();
        let retirement = self.retired_groups.get(thread_id);
        let session = retirement.and_then(|group| group.session.as_ref());
        let mut found = Membership::default();
        match scope {
            Members::Earlier => {
                if let Some(dir) = self.thread_leaf(thread_id) {
                    found = self.earlier_control_group(thread_id, dir);
                } else if self.unverified_work(thread_id) {
                    found = Membership::unverified();
                }
            }
            Members::Current if session.is_some() => {
                if let Some(live) = session
                    && live.current()
                    && self.leaf_dir(thread_id).is_some()
                {
                    collect_cgroup_pids(&live.path, &mut found.pids);
                }
            }
            Members::Current if retirement.is_some() && self.placement_disabled => {}
            _ => {
                if let Some(dir) = self.leaf_dir(thread_id) {
                    collect_cgroup_pids(&dir, &mut found.pids);
                }
            }
        }
        let mut unresolved = false;
        let pids = &mut found.pids;
        if let Some(groups) = self.fallback_groups.get(thread_id) {
            for &(pgid, started) in groups {
                let earlier = retirement.is_some_and(|group| group.fallback.contains(&(pgid, started)));
                if matches!((scope, earlier), (Members::Earlier, false) | (Members::Current, true)) {
                    continue;
                }
                match self.group_current((pgid, started)) {
                    Ok(true) => {}
                    Ok(false) => continue,
                    Err(_) => {
                        unresolved = true;
                        continue;
                    }
                }
                for pid in sys::live_of_harness(pgid, started, keep_harnesses) {
                    let Ok(owner) = self.pid_cgroup_owner(pid) else {
                        sys::note_unreadable_process(pid);
                        continue;
                    };
                    if owner.map_or_else(|| self.fallback_member(pid, (pgid, started)), |id| id == thread_id) {
                        member(pid, pgid, started);
                        pids.push(pid);
                    }
                }
            }
        }
        if matches!(scope, Members::All | Members::Earlier) {
            unresolved |= self.unresolved_commands(thread_id);
            let commands = self.moved_commands(thread_id);
            if !commands.is_empty() {
                for &pid in pids.as_slice() {
                    if let Some(process) = sys::LiveProcess::read(pid)
                        && !commands.contains(&(pid, process.started))
                        && self.command_ancestor(process).is_err()
                    {
                        unresolved = true;
                    }
                }
            }
            for root in commands {
                if pids.contains(&root.0) || keep_harnesses.contains(&root.0) {
                    continue;
                }
                match self.command_member(thread_id, root, root.0) {
                    Ok(true) => {}
                    Ok(false) => continue,
                    Err(_) => {
                        unresolved = true;
                        continue;
                    }
                }
                for pid in sys::live_of_harness(root.0, root.1, keep_harnesses) {
                    match self.command_member(thread_id, root, pid) {
                        Ok(true) => {
                            member(pid, root.0, root.1);
                            pids.push(pid);
                        }
                        Ok(false) => {}
                        Err(_) => unresolved = true,
                    }
                }
            }
        }
        if !matches!(scope, Members::Current) {
            for (&(pid, started), child) in &self.ending_children {
                if child.signalled
                    && child.belongs_to(thread_id)
                    && sys::LiveProcess::read(pid).is_some_and(|process| process.started == started)
                    && self.fallback_target(pid)
                {
                    pids.push(pid);
                }
            }
        }
        pids.retain(|&pid| pid != self_pid && Some(pid) != harness_pid && !keep_harnesses.contains(&pid));
        pids.sort_unstable();
        pids.dedup();
        if unresolved {
            found.mark_unverified();
        }
        found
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
        match self.pid_cgroup_owner(pid) {
            Ok(Some(owner)) => return owner == thread_id,
            Err(_) => return false,
            Ok(None) => {}
        }
        if !self.ending_children.is_empty()
            && let Some(started) = sys::start_time(pid)
            && let Some(child) = self.ending_children.get(&(pid, started))
        {
            return child.belongs_to(thread_id);
        }
        if self
            .thread_child_pids(thread_id, harness_pid, keep_harnesses)
            .contains(&pid)
        {
            return self.fallback_target(pid);
        }
        if self.has_move_history(thread_id)
            && let Some(process) = sys::LiveProcess::including_zombie(pid)
        {
            let id = (pid, process.started);
            if self.command_owner(id) == Some(thread_id) {
                return self.command_member(thread_id, id, pid).unwrap_or(false);
            }
            if !keep_harnesses.contains(&process.parent)
                && sys::LiveProcess::verified_parent_of_exit(pid).is_some()
                && self
                    .command_ancestor(process)
                    .is_ok_and(|owner| owner.as_deref() == Some(thread_id))
            {
                return true;
            }
        }
        // Also match un-reaped zombies in fallback PGIDs so wait(process_exited) can open a pidfd without racing.
        if let Some(groups) = self.fallback_groups.get(thread_id) {
            for &(pgid, started) in groups {
                if self.member_including_zombie(pid, (pgid, started)) {
                    return self.fallback_target(pid);
                }
            }
        }
        false
    }
}

fn kept_harness(keep: &[u32], (pid, started): (u32, u64)) -> bool {
    keep.contains(&pid) && !sys::identity_ended(pid, started)
}

fn collect_cgroup_pids(dir: &Path, out: &mut Vec<u32>) {
    visit_members(dir, |_| true, |pid| out.push(pid));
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

struct ActionDirectory {
    child: Directory,
    _owner: OpenDirectory,
    removed: Arc<AtomicBool>,
}

impl Drop for ActionDirectory {
    fn drop(&mut self) {
        if self.child.current() && fs::remove_dir(&self.child.path).is_ok() {
            self.removed.store(true, Ordering::Release);
        }
    }
}

pub(crate) struct ProjectActionGroup {
    kill: File,
    dir: Arc<OpenDirectory>,
    _nested: Option<ActionDirectory>,
}

impl ProjectActionGroup {
    fn open(owner: &Directory, standalone: bool, removed: Option<Arc<AtomicBool>>) -> io::Result<(Self, File)> {
        let replaced = || io::Error::other("The action’s control group was replaced.");
        let parent = owner.open_verified().ok_or_else(replaced)?;
        let (dir, nested) = if standalone {
            (parent, None)
        } else {
            let path = parent.path.join("project-action");
            create_cgroup_dir(&path)?;
            let nested = ActionDirectory {
                child: Directory::identify(path)?,
                _owner: parent,
                removed: removed.unwrap_or_else(|| Arc::new(AtomicBool::new(false))),
            };
            let dir = nested.child.open_verified().ok_or_else(replaced)?;
            (dir, Some(nested))
        };
        if GroupState::read(&dir.path) != GroupState::Empty {
            return Err(io::Error::other("A project action is still running here."));
        }
        let kill = OpenOptions::new().write(true).open(dir.path.join("cgroup.kill"))?;
        let procs = open_procs_for_exec(&dir.path)?;
        if !owner.current() || nested.as_ref().is_some_and(|group| !group.child.current()) {
            return Err(replaced());
        }
        Ok((
            Self {
                kill,
                dir: Arc::new(dir),
                _nested: nested,
            },
            procs,
        ))
    }

    pub(crate) fn finish(&mut self) -> io::Result<()> {
        self.kill.write_all(b"1\n")?;
        let deadline = Instant::now() + Duration::from_secs(2);
        while !cgroup_is_empty(&self.dir.path) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        if !cgroup_is_empty(&self.dir.path) {
            return Err(io::Error::other("The project action did not stop."));
        }
        Ok(())
    }
}

fn prepare_root(root: &Path) -> io::Result<PathBuf> {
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
    Ok(threads_dir)
}

fn create_cgroup_dir(dir: &Path) -> io::Result<()> {
    match fs::create_dir(dir) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
            if fs::symlink_metadata(dir)?.is_dir() {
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
    let mut file = OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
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
    let mut pids = Vec::new();
    collect_cgroup_pids(dir, &mut pids);
    let mut members = Vec::new();
    let mut pending = pids
        .into_iter()
        .filter(|&pid| pid != self_pid && !keep_pids.contains(&pid))
        .peekable();
    while pending.peek().is_some() {
        let Ok(scan_reserve) = File::open(dir) else { break };
        let mut candidates = HashMap::new();
        while candidates.len() < 64
            && let Some(&pid) = pending.peek()
        {
            match sys::PidFd::open(pid) {
                Ok(fd) => {
                    candidates.insert(pid, fd);
                }
                Err(error) if matches!(error.raw_os_error(), Some(libc::EMFILE | libc::ENFILE)) => break,
                Err(_) => {}
            }
            pending.next();
        }
        drop(scan_reserve);
        if candidates.is_empty() {
            break;
        }
        members.clear();
        collect_cgroup_pids(dir, &mut members);
        for pid in &members {
            if let Some(process) = candidates.remove(pid) {
                let _ = process.terminate(true);
            }
        }
    }
    if froze {
        let _ = write_cgroup_file(&freeze_path, "0\n");
    }
}

fn cgroup_is_empty(dir: &Path) -> bool {
    GroupState::read(dir).vacant()
}

fn remove_vacated_leaf(leaf: Directory) {
    leaf.with_verified_dir(remove_empty_sessions);
    if leaf.current() {
        let _ = fs::remove_dir(leaf.path);
    }
}

fn remove_empty_sessions(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        if entry
            .file_name()
            .to_str()
            .and_then(|name| name.strip_prefix("session-"))
            .is_some_and(|id| id.len() == 24 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
            && entry.file_type().is_ok_and(|kind| kind.is_dir())
        {
            let _ = fs::remove_dir(entry.path());
        }
    }
}

fn remove_cgroup_dir(dir: &Directory) {
    let deadline = Instant::now() + Duration::from_millis(500);
    while dir.current() {
        match fs::remove_dir(&dir.path) {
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
    fn a_failed_action_releases_only_the_empty_child_it_created() {
        let root = temp_dir("setup");
        let owner = root.join("t-book");
        assert!(
            ActionPlacement::thread(owner.clone())
                .and_then(|placement| placement.open())
                .is_err()
        );
        assert!(!owner.exists());
        fs::create_dir(&owner).unwrap();
        assert!(
            ActionPlacement::thread(owner.clone())
                .and_then(|placement| placement.open())
                .is_err()
        );
        assert!(owner.is_dir());
        assert!(!owner.join("project-action").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn machine_activity_uses_each_live_identity_once_and_keeps_server_arguments_private() {
        use crowbar_protocol::lever::{ActivityThread, ProcessRole};
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};
        if !sys::in_reaper_test() {
            return;
        }

        let dir = temp_dir("activity");
        let mut log = Log::open(dir.join("test.log")).unwrap();
        fs::write(dir.join("cgroup.procs"), "").unwrap();
        let mut groups = CgroupManager::init(dir.clone(), &mut log);
        let book = groups.prepare_work("book", None, None).unwrap().unwrap();
        let trip = groups.prepare_work("trip", None, None).unwrap().unwrap();
        fs::write(dir.join("mcp-server"), "read line\n").unwrap();
        let mut server = Command::new("/bin/sh")
            .arg0("crowbar-lever")
            .args(["mcp-server", "private-value"])
            .current_dir(&dir)
            .process_group(0)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let mut command = Command::new("/bin/sh")
            .args(["-c", "read line"])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let pid = server.id();
        let job = command.id();
        let started = sys::start_time(pid).unwrap();
        let birth = sys::start_time(job).unwrap();
        groups.record_fallback_process("trip", pid, started);
        fs::write(book.join("cgroup.procs"), format!("{pid}\n{pid}\n4294967295\n")).unwrap();
        fs::write(trip.join("cgroup.procs"), format!("{job}\n")).unwrap();
        let mut owners = HashMap::new();
        owners.insert(
            "trip".into(),
            ProcessOwners {
                commands: HashMap::from([((job, birth), (4, Some("helper".into()))), ((pid, started), (7, None))]),
                ..Default::default()
            },
        );
        let scan = Inspection { groups, owners };
        let mut rows = ["trip", "book"].map(|id| {
            serde_json::from_value::<ActivityThread>(serde_json::json!({
                "thread":id,"project":id,"title":id,"working":false,"waiting":false,"outcome":"done",
                "queued":false,"requests":[],"helpers":[],"waits":0,"assignments":0,"processes":[]
            }))
            .unwrap()
        });
        scan.measure(&mut rows);
        assert_eq!(rows[0].processes.len(), 1);
        assert_eq!(rows[0].processes[0].pid, job);
        assert_eq!(rows[0].processes[0].helper.as_deref(), Some("helper"));
        assert_eq!(rows[0].processes[0].turn, Some(4));
        assert_eq!(rows[1].processes.len(), 1);
        assert_eq!(rows[1].processes[0].role, ProcessRole::McpServer);
        assert_eq!(rows[1].processes[0].pid, pid);
        assert!(rows[1].processes[0].cpu_ms.is_some());
        assert!(rows[1].processes[0].resident_bytes.is_some());
        assert!(!serde_json::to_string(&rows).unwrap().contains("private-value"));
        drop(server.stdin.take());
        drop(command.stdin.take());
        server.wait().unwrap();
        command.wait().unwrap();
        scan.measure(&mut rows);
        assert!(rows.iter().all(|r| r.processes.is_empty()));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn missing_cgroup_root_logs_error_and_falls_back() {
        let dir = temp_dir("missing");
        let log_path = dir.join("lever.log");
        let mut log = Log::open(log_path.clone()).unwrap();
        let missing = dir.join("no-such-cgroup");

        let mut mgr = CgroupManager::init(missing.clone(), &mut log);
        assert!(mgr.project_action_dir("t-new").is_none());
        assert!(mgr.prepare_work("t-abc", None, None).unwrap().is_none());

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
        let mut mgr = CgroupManager::disabled();
        mgr.record_fallback_process("thread", pid, started);
        harness.wait().unwrap();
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

    pub(super) fn group_child(group: i32) -> std::process::Child {
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};

        Command::new("cat")
            .process_group(group)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap()
    }

    #[test]
    fn machine_activity_never_attributes_a_reused_group_to_the_earlier_run() {
        let mut leader = group_child(0);
        let group = leader.id();
        let birth = sys::start_time(group).unwrap();
        let mut worker = group_child(i32::try_from(group).unwrap());
        let process = sys::LiveProcess::read(worker.id()).unwrap();
        let orphan = sys::ReapedOrphan {
            pid: process.pid,
            pgrp: Some(process.group),
            session: Some(process.session),
            start_time: Some(process.started),
            proc_cgroup: None,
            command: None,
            status: sys::decode_wait_status(0),
        };
        let mut groups = CgroupManager::disabled();
        groups.record_fallback_process("earlier", group, birth - 1);
        let listed = groups.thread_child_pids("earlier", None, &[]);
        let owner = groups.thread_id_for_pid(worker.id());
        let reported = groups.thread_id_for_orphan(&orphan);
        groups.record_ending_group("earlier", (group, birth - 1));
        let stopping = groups.ending_member("earlier", process.member());
        let ending = groups.orphan_owner(&orphan).is_some();
        groups.record_fallback_process("current", group, birth);
        let live = groups.thread_id_for_pid(worker.id());
        worker.wait().unwrap();
        let exited = groups.thread_id_for_orphan(&orphan);
        leader.wait().unwrap();
        assert!(listed.is_empty(), "{listed:?}");
        assert_eq!(owner, None);
        assert_eq!(reported, None);
        assert!(!stopping);
        assert!(!ending);
        assert_eq!(live.as_deref(), Some("current"));
        assert_eq!(exited.as_deref(), Some("current"));
    }

    #[test]
    fn machine_activity_a_reused_group_stays_with_the_new_run_after_its_leader_exits() {
        if !sys::in_reaper_test() {
            return;
        }
        let mut leader = group_child(0);
        let group = leader.id();
        let birth = sys::start_time(group).unwrap();
        let mut worker = group_child(i32::try_from(group).unwrap());
        let mut groups = CgroupManager::disabled();
        groups.prepare_work("earlier", Some("book"), None).unwrap();
        groups.prepare_work("current", Some("trip"), None).unwrap();
        groups.record_fallback_process("earlier", group, birth - 1);
        groups.record_ending_group("earlier", (group, birth - 1));
        groups.retire("earlier", None);
        groups.stopping.push(StoppingGroup {
            command: false,
            pgid: group,
            started: birth - 1,
            next: Instant::now(),
            delay: Duration::from_millis(10),
        });
        let delayed = groups.groups.placements.clone();
        groups.record_fallback_process("current", group, birth);
        assert!(leader.wait().unwrap().success());
        groups.record_fallback_process("earlier", group, birth - 1);
        let stale = groups.thread_child_pids("earlier", None, &[]);
        let current = groups.thread_child_pids("current", None, &[]);
        let owner = groups.thread_id_for_pid(worker.id());
        let ending = groups.ending_member("earlier", sys::LiveProcess::read(worker.id()).unwrap().member());
        let projects = groups
            .fallback_projects()
            .map(|(thread, project)| (thread.to_owned(), project.into_owned()))
            .collect::<Vec<_>>();
        groups.retry_fallback_kills(|_| Vec::new());
        groups.kill_thread_group("earlier", &[]);
        let survived = worker.wait().unwrap().success();
        assert!(survived);
        assert_eq!(projects, [("current".to_owned(), "trip".to_owned())]);
        assert!(!delayed.current());
        assert!(stale.is_empty());
        assert_eq!(current, [worker.id()]);
        assert_eq!(owner.as_deref(), Some("current"));
        assert!(!ending);
    }

    #[test]
    fn an_expired_fallback_registration_does_not_prune_a_replacement() {
        if !sys::in_reaper_test() {
            return;
        }
        let mut leader = group_child(0);
        let group = leader.id();
        let birth = sys::start_time(group).unwrap();
        let mut groups = CgroupManager::disabled();
        groups.record_fallback_process("earlier", group, birth);
        assert!(leader.wait().unwrap().success());
        let mut empty = groups.empty_fallback_owners().collect::<Vec<_>>();
        assert_eq!(empty.len(), 1);
        let (thread, expired) = empty.pop().unwrap();
        let replacement = (group, birth + 1);
        groups.record_fallback_group("current", replacement, None);
        groups.prune_empty_fallback_group(&thread, expired);
        assert!(!groups.tracks_fallback("earlier", expired));
        assert!(groups.tracks_fallback("current", replacement));
    }

    #[test]
    fn machine_activity_a_group_check_distinguishes_signal_permission_from_ownership() {
        if !sys::in_reaper_test() {
            return;
        }
        let mut leader = group_child(0);
        let group = leader.id();
        let birth = sys::start_time(group).unwrap();
        let mut worker = group_child(i32::try_from(group).unwrap());
        let mut groups = CgroupManager::disabled();
        groups.record_fallback_process("review", group, birth);
        sys::REFUSE_SIGNALS_TO.set(Some(group));
        let blocked = sys::GroupHandle::capture(group, birth).unwrap();
        groups.retire("review", Some(group));
        assert!(leader.wait().unwrap().success());
        let owner = groups.thread_id_for_pid(worker.id());
        let members = groups.earlier_members("review", None, &[]).pids;
        let unresolved = sys::GroupHandle::current(Some(&blocked), (group, birth)).is_err();
        let held = groups.copy_in_use("review", None, &[]);
        sys::REFUSE_SIGNALS_TO.set(None);
        assert!(worker.wait().unwrap().success());
        assert_eq!(owner.as_deref(), Some("review"));
        assert_eq!(members, [worker.id()]);
        assert!(held && unresolved);
        assert!(!groups.group_current((group, birth)).unwrap());
    }

    #[test]
    fn machine_activity_a_reaped_leader_identifies_only_its_original_group() {
        use std::os::unix::process::ExitStatusExt;

        if !sys::in_reaper_test() {
            return;
        }
        let mut original = group_child(0);
        let expired = sys::GroupHandle::capture(original.id(), sys::start_time(original.id()).unwrap()).unwrap();
        assert!(original.wait().unwrap().success());
        let mut leader = group_child(0);
        let group = leader.id();
        let birth = sys::start_time(group).unwrap();
        let mut worker = group_child(i32::try_from(group).unwrap());
        let mut current = CgroupManager::disabled();
        current.record_fallback_process("current", group, birth);
        let mut stale = CgroupManager::disabled();
        stale.record_fallback_group("earlier", (group, birth - 1), Some(expired));
        assert!(leader.wait().unwrap().success());
        let old = stale.thread_id_for_pid(worker.id());
        let empty = stale.empty_fallback_owners().collect::<Vec<_>>();
        let mut copy = stale.clone();
        copy.prune_fallback_groups("earlier", &[]);
        stale.kill_thread_group("earlier", &[]);
        let owner = current.thread_id_for_pid(worker.id());
        current.kill_thread_group("current", &[]);
        let status = worker.wait().unwrap();
        assert_eq!(old, None);
        assert_eq!(empty, [("earlier".to_owned(), (group, birth - 1))]);
        assert!(!copy.tracks_fallback("earlier", (group, birth - 1)));
        assert_eq!(owner.as_deref(), Some("current"));
        assert_eq!(status.signal(), Some(libc::SIGKILL));
    }

    #[test]
    fn one_cleanup_pass_retries_held_children_after_their_leader_number_is_reused() {
        use std::os::unix::process::ExitStatusExt;

        if !sys::in_reaper_test() {
            return;
        }
        sys::disable_child_lists_for_test();
        for automatic in [false, true] {
            let mut groups = CgroupManager::disabled();
            let mut leader = group_child(0);
            let group = leader.id();
            let birth = sys::start_time(group).unwrap();
            let mut held = group_child(i32::try_from(group).unwrap());
            let handle = sys::GroupHandle::capture(group, birth).unwrap();
            assert!(leader.wait().unwrap().success());
            groups.record_fallback_group("earlier", (group, birth - 1), Some(handle.clone()));
            let mut pending = {
                let _pass = sys::cleanup_pass();
                groups.kill_thread_group("earlier", &[])
            };
            assert_eq!(pending.len(), 1);
            groups.record_fallback_group("current", (group, birth), Some(handle));
            let mut worker = group_child(i32::try_from(group).unwrap());
            sys::REFUSE_SIGNALS_TO.set(Some(held.id()));
            while let Some(tree) = pending.pop() {
                std::thread::sleep(tree.next.saturating_duration_since(Instant::now()));
                let _pass = sys::cleanup_pass();
                pending.extend(groups.kill_fallback_tree(tree, &[group]));
            }
            let retry = groups.next_fallback_check();
            if let Some(at) = retry {
                std::thread::sleep(at.saturating_duration_since(Instant::now()));
                groups.retry_fallback_kills(|_| vec![group]);
            }
            sys::REFUSE_SIGNALS_TO.set(None);
            let next = groups.next_fallback_check();
            if automatic {
                groups.prune_fallback_groups("current", &[group]);
                if let Some(at) = next {
                    std::thread::sleep(at.saturating_duration_since(Instant::now()));
                    groups.retry_fallback_kills(|_| Vec::new());
                }
            } else {
                groups.kill_thread_group("earlier", &[group]);
            }
            sys::signal_pid(held.id(), libc::SIGCONT);
            let stopped = held.wait().unwrap();
            assert!(worker.wait().unwrap().success());
            assert_eq!(stopped.signal(), Some(libc::SIGKILL), "automatic={automatic}");
            assert!(retry.is_some() && next.is_some());
        }
    }

    #[test]
    fn one_cleanup_pass_rechecks_a_workers_group_before_its_first_hold() {
        use std::io::{BufRead, BufReader, Write};
        use std::os::fd::AsFd;
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};

        if !sys::in_reaper_test() {
            return;
        }
        let mut leader = group_child(0);
        let mut other = group_child(0);
        let mut groups = CgroupManager::disabled();
        let current = other.id();
        groups.record_fallback_process("earlier", leader.id(), sys::start_time(leader.id()).unwrap());
        groups.record_fallback_process("current", current, sys::start_time(current).unwrap());
        let mut worker = Command::new("python3")
            .args([
                "-I",
                "-c",
                "import os,sys; os.setpgid(0,int(input())); print(os.getpgrp(),flush=True); sys.stdin.read()",
            ])
            .process_group(i32::try_from(leader.id()).unwrap())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let pid = worker.id();
        let mut send = File::from(worker.stdin.as_ref().unwrap().as_fd().try_clone_to_owned().unwrap());
        let mut read = BufReader::new(worker.stdout.take().unwrap());
        assert_eq!(groups.thread_id_for_pid(pid).as_deref(), Some("earlier"));
        sys::AFTER_HARNESS_SCAN.set(Some(Box::new(move || {
            writeln!(send, "{current}").unwrap();
            let mut line = String::new();
            read.read_line(&mut line).unwrap();
            assert_eq!(line.trim(), current.to_string());
        })));
        sys::REFUSE_SIGNALS_TO.set(Some(pid));
        sys::REFUSED_STOPS.set(0);
        let pending = {
            let _pass = sys::cleanup_pass();
            groups.kill_thread_group("earlier", &[current])
        };
        let stops = sys::REFUSED_STOPS.get();
        let owner = groups.thread_id_for_pid(pid);
        sys::REFUSE_SIGNALS_TO.set(None);
        drop(pending);
        assert!(worker.wait().unwrap().success());
        other.wait().unwrap();
        leader.wait().unwrap();
        assert_eq!(stops, 0);
        assert_eq!(owner.as_deref(), Some("current"));
    }

    pub(super) fn finish_pending(groups: &mut CgroupManager, mut pending: Vec<sys::HeldTree>) {
        while let Some(tree) = pending.pop() {
            std::thread::sleep(tree.next.saturating_duration_since(Instant::now()));
            let _pass = sys::cleanup_pass();
            pending.extend(groups.kill_fallback_tree(tree, &[]));
        }
    }

    #[test]
    fn one_cleanup_pass_retries_a_probe_without_a_thread_until_its_worker_exits() {
        use std::os::unix::process::ExitStatusExt;

        let mut groups = CgroupManager::disabled();
        let mut probe = group_child(0);
        let pid = probe.id();
        let started = sys::start_time(pid).unwrap();
        let mut worker = group_child(i32::try_from(pid).unwrap());
        sys::REFUSE_SIGNALS_TO.set(Some(worker.id()));
        let pending = {
            let _pass = sys::cleanup_pass();
            let tree = sys::HeldTree::begin(pid, started, &[], |pid| groups.fallback_target(pid)).unwrap();
            groups.kill_fallback_tree(tree, &[])
        };
        finish_pending(&mut groups, pending.into_iter().collect());
        sys::REFUSE_SIGNALS_TO.set(None);
        let probe_status = probe.wait().unwrap();
        let next = groups.next_fallback_check().unwrap();
        groups.forget_reaped_groups();
        let retained = groups.next_fallback_check();
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
        groups.retry_fallback_kills(|_| Vec::new());
        let worker_status = worker.wait().unwrap();
        groups.forget_reaped_groups();
        assert_eq!(probe_status.signal(), Some(libc::SIGKILL));
        assert_eq!(retained, Some(next), "probe worker ended with {worker_status}");
        assert_eq!(worker_status.signal(), Some(libc::SIGKILL));
        assert!(groups.next_fallback_check().is_none());
    }

    #[test]
    fn one_cleanup_pass_retries_only_the_verified_child_even_in_a_new_group() {
        use std::os::unix::process::ExitStatusExt;

        let root = tempfile::tempdir().unwrap();
        let mut log = Log::open(root.path().join("test.log")).unwrap();
        fs::write(root.path().join("cgroup.procs"), "").unwrap();
        let mut groups = CgroupManager::init(root.path().into(), &mut log);
        let other = groups.prepare_work("other", None, None).unwrap().unwrap();
        let mut harness = group_child(0);
        let original = (harness.id(), sys::start_time(harness.id()).unwrap());
        assert!(harness.wait().unwrap().success());
        let mut target = group_child(0);
        let group = i32::try_from(target.id()).unwrap();
        let mut others: [_; 5] = std::array::from_fn(|_| group_child(group));
        let [stale, kept, moved, separate, pending] = others.each_ref().map(std::process::Child::id);
        fs::write(other.join("cgroup.procs"), format!("{moved}\n")).unwrap();
        for pid in [target.id(), stale, kept, moved, separate, pending] {
            let started = sys::start_time(pid).unwrap() + u64::from(pid == stale);
            groups.ending_children.insert(
                (pid, started),
                EndingChild {
                    thread: Some(if pid == separate { "other" } else { "thread" }.into()),
                    origin: budgets::Origin::Known(None),
                    group: original,
                    signalled: pid != pending,
                },
            );
        }
        let earlier = groups.earlier_members("thread", None, &[kept]).pids;
        let current = groups.session_child_pids("thread", pending, &[kept]);
        groups.kill_thread_group("thread", &[kept]);
        let stopped = target.wait().unwrap();
        let protected = others.each_mut().map(|process| process.wait().unwrap());
        assert_eq!(earlier, [target.id()]);
        assert!(current.is_empty());
        assert_eq!(stopped.signal(), Some(libc::SIGKILL));
        assert!(protected.iter().all(std::process::ExitStatus::success), "{protected:?}");
    }

    #[test]
    fn one_cleanup_pass_does_not_retire_a_held_child_that_has_already_been_reaped() {
        let mut groups = CgroupManager::disabled();
        groups.prepare_work("thread", Some("book"), None).unwrap();
        let mut harness = group_child(0);
        let group = harness.id();
        groups.record_fallback_process("thread", group, sys::start_time(group).unwrap());
        let mut worker = group_child(i32::try_from(group).unwrap());
        sys::REFUSE_SIGNALS_TO.set(Some(worker.id()));
        let pending = {
            let _pass = sys::cleanup_pass();
            groups.kill_thread_group("thread", &[])
        };
        sys::REFUSE_SIGNALS_TO.set(None);
        assert!(worker.wait().unwrap().success());
        groups.forget_reaped_groups();
        assert!(groups.ending_children.is_empty());
        assert!(!pending.is_empty());
        finish_pending(&mut groups, pending);
        harness.wait().unwrap();
        groups.prune_fallback_groups("thread", &[]);
        assert!(groups.ending_children.is_empty());
        assert!(!groups.retired("thread"));
        assert!(groups.prepare_work("thread", Some("trip"), None).unwrap().is_none());
    }

    #[test]
    fn one_cleanup_pass_leaves_a_command_that_moved_to_another_control_group_alone() {
        if !sys::in_reaper_test() {
            return;
        }
        let outcomes = [false, true].map(stop_after_group_move);
        assert!(outcomes.iter().all(std::process::ExitStatus::success), "{outcomes:?}");
    }

    fn stop_after_group_move(automatic: bool) -> std::process::ExitStatus {
        let root = tempfile::tempdir().unwrap();
        let mut log = Log::open(root.path().join("test.log")).unwrap();
        fs::write(root.path().join("cgroup.procs"), "").unwrap();
        let mut groups = CgroupManager::init(root.path().into(), &mut log);
        let other = groups.prepare_work("other", None, None).unwrap().unwrap();
        let mut harness = group_child(0);
        let group = harness.id();
        groups.record_fallback_process("thread", group, sys::start_time(group).unwrap());
        let mut worker = group_child(i32::try_from(group).unwrap());
        let pid = worker.id();
        assert!(harness.wait().unwrap().success());
        sys::REFUSE_SIGNALS_TO.set(Some(pid));
        groups.kill_thread_group("thread", &[]);
        sys::REFUSE_SIGNALS_TO.set(None);
        let next = groups.next_fallback_check().unwrap();
        fs::write(other.join("cgroup.procs"), format!("{pid}\n")).unwrap();
        let was_owned = groups.thread_id_for_pid(pid);
        let visible = groups.thread_child_pids("thread", None, &[]);
        if automatic {
            std::thread::sleep(next.saturating_duration_since(Instant::now()));
            groups.retry_fallback_kills(|_| Vec::new());
        } else {
            let pending = {
                let _pass = sys::cleanup_pass();
                groups.kill_thread_group("thread", &[])
            };
            finish_pending(&mut groups, pending);
        }
        let restored = !groups.retired("thread") && groups.next_fallback_check().is_none();
        groups.forget_reaped_groups();
        groups.prune_fallback_groups("thread", &[]);
        let retired = groups.retired("thread");
        let frozen = sys::process_state(pid) == Some('T');
        if frozen {
            sys::signal_pid(pid, libc::SIGCONT);
        }
        let status = worker.wait().unwrap();
        assert!(!frozen);
        assert!(!retired);
        assert!(
            restored,
            "a transferred group kept a reservation or scheduled another retry, automatic={automatic}"
        );
        assert_eq!(was_owned.as_deref(), Some("other"));
        assert!(visible.is_empty());
        status
    }

    #[test]
    fn one_cleanup_pass_graceful_departure_releases_a_wholly_transferred_group() {
        graceful_transfer(false);
    }

    #[test]
    fn one_cleanup_pass_a_cached_departure_does_not_release_an_unseen_worker() {
        if !sys::in_reaper_test() {
            return;
        }
        sys::disable_child_lists_for_test();
        graceful_transfer(true);
    }

    fn graceful_transfer(late: bool) {
        let root = tempfile::tempdir().unwrap();
        let mut log = Log::open(root.path().join("test.log")).unwrap();
        fs::write(root.path().join("cgroup.procs"), "").unwrap();
        let mut groups = CgroupManager::init(root.path().into(), &mut log);
        let other = groups.prepare_work("other", None, None).unwrap().unwrap();
        groups.placement_disabled = true;
        groups.prepare_work("thread", Some("book"), None).unwrap();
        let mut harness = group_child(0);
        let group = harness.id();
        groups.record_fallback_process("thread", group, sys::start_time(group).unwrap());
        let mut worker = group_child(i32::try_from(group).unwrap());
        let pid = worker.id();
        let cached = late.then(|| {
            let pass = sys::cleanup_pass();
            assert!(sys::descendants(std::process::id()).contains(&pid));
            pass
        });
        let mut second = group_child(i32::try_from(group).unwrap());
        groups.retire("thread", Some(group));
        assert!(harness.wait().unwrap().success());
        groups.prune_fallback_groups("thread", &[]);
        assert!(groups.retired("thread"));
        fs::write(other.join("cgroup.procs"), format!("{pid}\n")).unwrap();
        groups.forget_reaped_groups();
        drop(cached);
        assert_eq!(groups.earlier_members("thread", None, &[]).pids, [second.id()]);
        assert_eq!(
            groups.prepare_work("thread", Some("trip"), None).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        fs::write(other.join("cgroup.procs"), format!("{pid}\n{}\n", second.id())).unwrap();
        groups.forget_reaped_groups();
        let owner = groups.thread_id_for_pid(pid);
        let earlier = groups.earlier_members("thread", None, &[]).pids;
        let next = groups.prepare_work("thread", Some("trip"), None);
        assert!(worker.wait().unwrap().success());
        assert!(second.wait().unwrap().success());
        assert_eq!(owner.as_deref(), Some("other"));
        assert!(earlier.is_empty());
        assert!(
            next.is_ok(),
            "a wholly transferred group blocked the new project: {next:?}"
        );
        assert!(!groups.retired("thread"));
    }

    #[derive(Clone, Copy)]
    enum TransferAt {
        BeforeCheck,
        Delivery,
        NoDescriptors,
    }

    #[test]
    fn one_cleanup_pass_releases_a_transferred_hold_after_descriptor_exhaustion() {
        if run_with_private_descriptor_limit("one_cleanup_pass_releases_a_transferred_hold_after_descriptor_exhaustion")
        {
            check_hold_after_transfer(TransferAt::NoDescriptors);
        }
    }

    #[test]
    fn one_cleanup_pass_dropping_a_pending_stop_releases_a_transferred_process() {
        if !sys::in_reaper_test() {
            return;
        }
        sys::disable_child_lists_for_test();
        let root = tempfile::tempdir().unwrap();
        let mut log = Log::open(root.path().join("test.log")).unwrap();
        fs::write(root.path().join("cgroup.procs"), "").unwrap();
        let mut groups = CgroupManager::init(root.path().into(), &mut log);
        let other = groups.prepare_work("other", None, None).unwrap().unwrap();
        let mut worker = group_child(0);
        let pid = worker.id();
        groups.record_fallback_process("thread", pid, sys::start_time(pid).unwrap());
        let pending = {
            let _pass = sys::cleanup_pass();
            groups.kill_thread_group("thread", &[])
        };
        assert_eq!(pending.len(), 1);
        fs::write(other.join("cgroup.procs"), format!("{pid}\n")).unwrap();
        drop(pending);
        let frozen = sys::process_state(pid) == Some('T');
        if frozen {
            sys::signal_pid(pid, libc::SIGCONT);
        }
        let status = worker.wait().unwrap();
        assert!(status.success() && !frozen, "frozen={frozen}, {status}");
    }

    #[test]
    fn one_cleanup_pass_releases_only_its_own_hold_after_a_transfer() {
        check_hold_after_transfer(TransferAt::BeforeCheck);
        check_hold_after_transfer(TransferAt::Delivery);
    }

    fn check_hold_after_transfer(at: TransferAt) {
        for already_stopped in [false, true] {
            for placed in [Some("thread"), None] {
                transferred_hold(placed, already_stopped, at);
            }
        }
    }

    fn transferred_hold(placed: Option<&str>, already_stopped: bool, at: TransferAt) {
        use rustix::process::{Resource, getrlimit, setrlimit};

        let root = tempfile::tempdir().unwrap();
        let mut log = Log::open(root.path().join("test.log")).unwrap();
        fs::write(root.path().join("cgroup.procs"), "").unwrap();
        let mut groups = CgroupManager::init(root.path().into(), &mut log);
        let other = groups.prepare_work("other", None, None).unwrap().unwrap();
        let mut worker = group_child(0);
        let pid = worker.id();
        let birth = sys::start_time(pid).unwrap();
        let wait_for_stop = || {
            let deadline = Instant::now() + Duration::from_secs(2);
            while sys::process_state(pid) != Some('T') {
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        if already_stopped {
            sys::signal_pid(pid, libc::SIGSTOP);
            wait_for_stop();
        }
        let original = if let Some(thread) = placed {
            let dir = groups.prepare_work(thread, None, None).unwrap().unwrap();
            fs::write(dir.join("cgroup.procs"), format!("{pid}\n")).unwrap();
            Some(dir)
        } else {
            groups.record_fallback_process("thread", pid, birth);
            None
        };
        let mut held = {
            let _pass = sys::cleanup_pass();
            sys::HeldTree::begin(pid, birth, &[], |child| groups.stop_target(child, placed)).unwrap()
        };
        wait_for_stop();
        let transfer = move || {
            if let Some(dir) = original {
                fs::write(dir.join("cgroup.procs"), "").unwrap();
            }
            fs::write(other.join("cgroup.procs"), format!("{pid}\n")).unwrap();
        };
        if matches!(at, TransferAt::Delivery) {
            sys::AFTER_PIDFD_OPEN.set(Some((pid, Box::new(transfer))));
        } else {
            transfer();
        }
        std::thread::sleep(held.next.saturating_duration_since(Instant::now()));
        let saved = getrlimit(Resource::Nofile);
        if matches!(at, TransferAt::NoDescriptors) {
            let mut limited = saved;
            limited.current = Some(0);
            setrlimit(Resource::Nofile, limited).unwrap();
        }
        let pending = if let Some(thread) = placed {
            groups.kill_placed_harness(thread, &mut held);
            None
        } else {
            let _pass = sys::cleanup_pass();
            groups.kill_fallback_tree(held, &[])
        };
        if matches!(at, TransferAt::NoDescriptors) {
            setrlimit(Resource::Nofile, saved).unwrap();
        }
        finish_pending(&mut groups, pending.into_iter().collect());
        let frozen = sys::process_state(pid) == Some('T');
        if frozen {
            sys::signal_pid(pid, libc::SIGCONT);
        }
        let result = worker.wait().unwrap();
        assert!(sys::AFTER_PIDFD_OPEN.take().is_none());
        assert!(result.success(), "the transferred command exited with {result}");
        assert_eq!(frozen, already_stopped);
    }

    #[test]
    fn machine_activity_fallback_stop_rechecks_the_session_before_signalling_a_process() {
        use rustix::fs::{CWD, Mode, mkfifoat};
        use std::os::unix::process::ExitStatusExt;
        use std::process::{Command, Stdio};

        let fixture = tempfile::tempdir().unwrap();
        let thread = fixture.path();
        let session = thread.join("session-0123456789abcdef01234567");
        fs::create_dir(&session).unwrap();
        let child = || Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
        let mut left = child();
        let mut current = child();
        let procs = thread.join("cgroup.procs");
        fs::write(&procs, format!("{}\n", left.id())).unwrap();
        let members = session.join("cgroup.procs");
        mkfifoat(CWD, &members, Mode::RUSR | Mode::WUSR).unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let mut initial = OpenOptions::new().write(true).open(&members).unwrap();
                fs::write(&procs, "").unwrap();
                fs::remove_file(&members).unwrap();
                fs::write(&members, format!("{}\n", current.id())).unwrap();
                writeln!(initial, "{}", current.id()).unwrap();
            });
            kill_cgroup_procs_fallback(thread, &[]);
        });
        drop(left.stdin.take());
        drop(current.stdin.take());
        let moved = left.wait().unwrap();
        let stopped = current.wait().unwrap();
        assert!(moved.success(), "the process left before Stop: {moved}");
        assert_eq!(stopped.signal(), Some(libc::SIGKILL));
    }

    fn run_with_private_descriptor_limit(name: &str) -> bool {
        use std::process::Command;
        const CHILD: &str = "LEVER_TEST_LOW_DESCRIPTOR_LIMIT";
        if std::env::var_os(CHILD).is_none() {
            let module = module_path!().split_once("::").unwrap().1;
            let output = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    &format!("{module}::{name}"),
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env(CHILD, "1")
                .output()
                .unwrap();
            assert!(
                output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            return false;
        }
        true
    }

    #[test]
    fn one_cleanup_pass_preserves_room_to_stop_every_member_when_handles_are_scarce() {
        use rustix::process::{Resource, getrlimit, setrlimit};
        use std::os::fd::AsRawFd;
        use std::os::unix::process::ExitStatusExt;
        if !run_with_private_descriptor_limit(
            "one_cleanup_pass_preserves_room_to_stop_every_member_when_handles_are_scarce",
        ) {
            return;
        }
        for pending in [false, true] {
            let harness = group_child(0);
            let root = harness.id();
            let started = sys::start_time(root).unwrap();
            let mut jobs = vec![harness];
            jobs.extend((0..6).map(|_| group_child(i32::try_from(root).unwrap())));
            let saved = getrlimit(Resource::Nofile);
            let mut limited = saved;
            let free: [_; 4] = std::array::from_fn(|_| File::open("/proc/self").unwrap());
            limited.current = Some(u64::try_from(free[3].as_raw_fd()).unwrap() + 1);
            setrlimit(Resource::Nofile, limited).unwrap();
            drop(free);
            if pending {
                let mut groups = CgroupManager::disabled();
                groups.record_fallback_process("thread", root, started);
                let held = {
                    let _pass = sys::cleanup_pass();
                    groups.kill_thread_group("thread", &[])
                };
                finish_pending(&mut groups, held);
            } else {
                sys::kill_all_of_harness(root, started, &[]);
            }
            setrlimit(Resource::Nofile, saved).unwrap();
            let statuses: Vec<_> = jobs
                .into_iter()
                .map(|mut job| {
                    if sys::process_state(job.id()) == Some('T') {
                        sys::signal_pid(job.id(), libc::SIGCONT);
                    }
                    job.wait().unwrap()
                })
                .collect();
            assert!(
                statuses.iter().all(|status| status.signal() == Some(libc::SIGKILL)),
                "pending={pending}, {statuses:?}"
            );
        }
    }

    #[test]
    fn machine_activity_keeps_a_posix_group_for_retry_when_the_process_scan_runs_out_of_descriptors() {
        use rustix::process::{Resource, getrlimit, setrlimit};
        use std::os::fd::AsRawFd;
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};

        if !run_with_private_descriptor_limit(
            "machine_activity_keeps_a_posix_group_for_retry_when_the_process_scan_runs_out_of_descriptors",
        ) {
            return;
        }
        let mut groups = CgroupManager::disabled();
        let mut worker = Command::new("cat")
            .process_group(0)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let pid = worker.id();
        let handle = sys::PidFd::open(pid).unwrap();
        groups.record_fallback_process("book", pid, sys::start_time(pid).unwrap());
        groups.retire("book", None);
        let saved = getrlimit(Resource::Nofile);
        let mut limited = saved;
        let one = File::open("/proc/self").unwrap();
        limited.current = Some(u64::try_from(one.as_raw_fd()).unwrap() + 1);
        setrlimit(Resource::Nofile, limited).unwrap();
        drop(one);
        groups.kill_thread_group("book", &[]);
        setrlimit(Resource::Nofile, saved).unwrap();
        let retry = groups.retired("book");
        let owner = groups.thread_id_for_pid(pid);
        let alive = !handle.has_exited();
        groups.kill_thread_group("book", &[]);
        let deadline = Instant::now() + Duration::from_secs(2);
        while !handle.has_exited() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let stopped = handle.has_exited();
        drop(worker.stdin.take());
        let _ = worker.wait();
        assert!(
            alive && retry && stopped,
            "alive={alive}, retry={retry}, owner={owner:?}, stopped={stopped}"
        );
        assert_eq!(owner.as_deref(), Some("book"));
        groups.prune_fallback_groups("book", &[]);
        assert!(!groups.retired("book"));
    }

    #[test]
    fn machine_activity_fallback_leaves_room_to_verify_membership_and_retains_survivors() {
        use rustix::process::{Resource, getrlimit, setrlimit};
        use std::os::fd::AsRawFd;
        use std::os::unix::process::ExitStatusExt;
        use std::process::{Command, Stdio};

        if !run_with_private_descriptor_limit(
            "machine_activity_fallback_leaves_room_to_verify_membership_and_retains_survivors",
        ) {
            return;
        }
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        let mut log = Log::open(root.join("test.log")).unwrap();
        fs::write(root.join("cgroup.procs"), "").unwrap();
        let mut groups = CgroupManager::init(root.to_owned(), &mut log);
        let thread = groups.prepare_work("book", None, None).unwrap().unwrap();
        let session = thread.join("session-0123456789abcdef01234567");
        fs::create_dir(&session).unwrap();
        fs::write(thread.join("cgroup.procs"), "").unwrap();
        let mut jobs: Vec<_> = (0..8)
            .map(|_| Command::new("cat").stdin(Stdio::piped()).spawn().unwrap())
            .collect();
        let pids = jobs.iter().map(|p| p.id().to_string()).collect::<Vec<_>>().join("\n");
        fs::write(session.join("cgroup.procs"), pids).unwrap();
        let saved = getrlimit(Resource::Nofile);
        let mut limited = saved;
        let [one, two, three, four] = std::array::from_fn(|_| File::open(root).unwrap());
        limited.current = Some(u64::try_from(four.as_raw_fd()).unwrap() + 1);
        fs::write(thread.join("cgroup.events"), "populated 1\n").unwrap();
        groups.retire("book", None);
        setrlimit(Resource::Nofile, limited).unwrap();
        drop(one);
        groups.kill_thread_group("book", &[]);
        let retry = groups.retired("book");
        drop((two, three, four));
        kill_cgroup_procs_fallback(&thread, &[]);
        setrlimit(Resource::Nofile, saved).unwrap();
        let signals = jobs
            .iter_mut()
            .map(|child| {
                drop(child.stdin.take());
                child.wait().unwrap().signal()
            })
            .collect::<Vec<_>>();

        fs::write(session.join("cgroup.procs"), "").unwrap();
        assert!(
            signals.iter().all(|s| *s == Some(libc::SIGKILL)) && retry,
            "signals={signals:?}, retry={retry}"
        );
        fs::write(thread.join("cgroup.events"), "populated 0\n").unwrap();
        groups.kill_thread_group("book", &[]);
        assert!(!groups.retired("book"));
    }

    #[test]
    fn machine_activity_fallback_checks_nested_sessions_when_events_are_unavailable() {
        let fixture = tempfile::tempdir().unwrap();
        let thread = fixture.path();
        let session = thread.join("session-0123456789abcdef01234567");
        fs::create_dir(&session).unwrap();
        fs::write(thread.join("cgroup.procs"), "").unwrap();
        fs::write(session.join("cgroup.procs"), "42\n").unwrap();
        assert!(!cgroup_is_empty(thread));
        fs::write(session.join("cgroup.procs"), "").unwrap();
        assert!(cgroup_is_empty(thread));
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

        assert!(mgr.prepare_work("../escape", None, None).is_err());
        let tdir = mgr.prepare_work("t-1234567890ab", None, None).unwrap().unwrap();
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
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        fs::write(root.join("cgroup.procs"), "").unwrap();
        let mut log = Log::open(root.join("test.log")).unwrap();
        let mut manager = CgroupManager::init(root.to_owned(), &mut log);
        manager.prepare_work("t-book", None, None).unwrap().unwrap();
        manager.root_dir = Some(PathBuf::from(DEFAULT_CGROUP_DIR));
        let mut harness = sys::spawn_harness("cat", &[], &[], &[]).unwrap();
        let pid = harness.id();
        let started = sys::start_time(pid).unwrap();
        let pass = sys::cleanup_pass();
        let mut tree = sys::HeldTree::begin(pid, started, &[], |_| true).unwrap();
        manager.kill_placed_harness("t-book", &mut tree);
        drop(pass);
        harness.wait().unwrap();
        let dir = ipc_cgroup::thread_cgroup_dir(Path::new(DEFAULT_CGROUP_DIR), "t-book").unwrap();
        let path = ipc_cgroup::cgroup_path_from_dir(&dir).unwrap();
        let mut orphan = sys::ReapedOrphan {
            pid,
            pgrp: Some(pid),
            session: Some(pid),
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

        let dir_a = mgr.prepare_work("t-aaaa", None, None).unwrap().unwrap();
        fs::write(dir_a.join("cgroup.kill"), "").unwrap();
        fs::write(dir_a.join("cgroup.events"), "populated 0\n").unwrap();

        let dir_b = mgr.prepare_work("t-bbbb", None, None).unwrap().unwrap();
        assert!(dir_b.is_dir());
        mgr.note_spawn_placement_failed("t-bbbb", &io::Error::from_raw_os_error(libc::EACCES), &mut log);

        assert!(mgr.project_action_dir("t-new").is_none());
        assert!(!dir_b.exists());
        assert!(mgr.prepare_work("t-cccc", None, None).unwrap().is_none());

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
        let dir_a = mgr.prepare_work("t-aaaa", None, None).unwrap().unwrap();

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
