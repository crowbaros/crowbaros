use super::observation::number;
use super::{CgroupManager, Directory, GroupState, ProcessOwners, create_cgroup_dir, enable_controllers, ipc_cgroup};
use crate::sys;
use crowbar_protocol::lever::{ProjectBudgets, ProjectResources, ResourceBudget, ResourceLimit};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::{Duration, Instant};

mod recovery;
pub(crate) use recovery::{CopyRelease, SavedGroup};

#[derive(Clone, Default)]
pub(super) struct Groups {
    projects: HashMap<String, Project>,
    threads: HashMap<String, Leaf>,
    unverified: HashMap<String, SavedGroup>,
    reserved_copies: Vec<recovery::ReservedCopy>,
    assigned: HashMap<String, Placement>,
    pub(super) placements: PlacementWatch,
    actions: HashMap<String, ActionLeaf>,
    interrupted: Vec<recovery::InterruptedAction>,
    budget_retry: Option<(Instant, Duration)>,
}

#[derive(Clone, Default)]
pub(crate) struct PlacementWatch(Arc<AtomicBool>);

impl PlacementWatch {
    pub(crate) fn current(&self) -> bool {
        !self.0.load(Ordering::Acquire)
    }

    pub(super) fn invalidate(&mut self) {
        std::mem::take(&mut self.0).store(true, Ordering::Release);
    }
}

impl Groups {
    fn verified_project(&self, project: &str) -> Option<&Project> {
        let group = self.projects.get(project)?;
        let verified = group.dir.contains_only(|entry| {
            let name = entry.file_name();
            let Some(id) = name.to_str() else { return false };
            self.threads
                .get(id)
                .is_some_and(|leaf| leaf.project.as_deref() == Some(project) && leaf.dir.current())
                || self
                    .actions
                    .get(id)
                    .is_some_and(|leaf| leaf.project == project && leaf.dir.current())
        });
        verified.then_some(group)
    }

    fn assign(&mut self, thread: &str, placement: Placement) {
        if self
            .assigned
            .get(thread)
            .is_some_and(|old| old.project != placement.project)
        {
            self.placements.invalidate();
        }
        self.assigned.insert(thread.into(), placement);
    }
}

#[derive(Clone)]
pub(super) struct EndingGroup {
    pub(super) thread: String,
    root: Identity,
    placement: Placement,
}

type Identity = (u32, u64);

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum Origin {
    Known(Option<String>),
    Unknown,
}

impl Origin {
    pub(super) fn project(&self) -> Option<&str> {
        match self {
            Self::Known(project) => project.as_deref(),
            Self::Unknown => None,
        }
    }
}

#[derive(Clone, Default)]
struct Placement {
    project: Option<String>,
    history: Option<Arc<History>>,
}

#[derive(Default)]
struct History {
    earlier: HashMap<Identity, EarlierProcess>,
    observed: Mutex<HashMap<Identity, Origin>>,
    commands: Mutex<HashMap<Identity, Identity>>,
    unresolved: Mutex<HashMap<Identity, UnresolvedGroup>>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct CommandSource {
    root: Identity,
    session: u32,
    origin: Origin,
}

#[derive(Clone)]
struct UnresolvedGroup {
    observed: sys::GroupMember,
    members: std::collections::HashSet<Identity>,
    sources: HashSet<CommandSource>,
    handle: Option<Arc<sys::GroupHandle>>,
}

impl UnresolvedGroup {
    fn includes(&self, group: Identity, member: sys::GroupMember) -> bool {
        self.members.contains(&(member.pid, member.started))
            || self.observed.session == member.session
                && member.belongs_to(group).unwrap_or(false)
                && sys::GroupHandle::current(self.handle.as_deref(), group).unwrap_or(false)
    }

    fn remains(&mut self, group: Identity) -> bool {
        self.members
            .retain(|&(pid, started)| !sys::identity_ended(pid, started));
        if !self.members.is_empty() {
            return true;
        }
        if group.1 == 0 && sys::start_time(group.0).is_some_and(|birth| birth > self.observed.started) {
            return false;
        }
        sys::GroupHandle::current(self.handle.as_deref(), group).unwrap_or(true)
    }

    fn covered(&self, manager: &CgroupManager) -> bool {
        let registered = |member| matches!(manager.registered_owner(member, None), Ok(Some(_)));
        if self.members.is_empty() {
            return registered(self.observed);
        }
        self.members.iter().all(|&(pid, started)| {
            sys::LiveProcess::including_zombie(pid)
                .is_some_and(|process| process.started == started && registered(process.member()))
        })
    }
}

#[derive(Clone)]
struct EarlierProcess {
    group: u32,
    session: u32,
    origin: Origin,
    role: EarlierRole,
}

#[derive(Clone, Copy)]
enum EarlierRole {
    Launcher,
    Worker,
    Unverified,
}

enum CommandBranch {
    Recorded,
    EarlierPeer,
    Unresolved,
}

impl History {
    fn observed(&self) -> MutexGuard<'_, HashMap<Identity, Origin>> {
        self.observed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn commands(&self) -> MutexGuard<'_, HashMap<Identity, Identity>> {
        self.commands.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn unresolved(&self) -> MutexGuard<'_, HashMap<Identity, UnresolvedGroup>> {
        self.unresolved.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn command_source(&self, root: Identity) -> CommandSource {
        let process = &self.earlier[&root];
        CommandSource {
            root,
            session: process.session,
            origin: process.origin.clone(),
        }
    }

    fn record_unresolved_descendant(&self, ancestor: Identity, child: Identity) -> bool {
        let mut found = false;
        for group in self.unresolved().values_mut() {
            if group.members.contains(&ancestor) {
                group.members.insert(child);
                found = true;
            }
        }
        found
    }

    fn unresolved_exit(&self, member: sys::GroupMember) -> Vec<CommandSource> {
        self.unresolved()
            .iter()
            .filter(|&(&id, group)| group.includes(id, member))
            .flat_map(|(_, group)| group.sources.iter().cloned())
            .collect()
    }

    fn remaining_groups(&self) -> MutexGuard<'_, HashMap<Identity, UnresolvedGroup>> {
        let mut groups = self.unresolved();
        groups.retain(|&id, group| group.remains(id));
        groups
    }

    fn unresolved_sources(&self) -> Vec<CommandSource> {
        self.remaining_groups()
            .values()
            .flat_map(|group| group.sources.iter().cloned())
            .collect()
    }

    fn forget_exits(&self) {
        let identities: Vec<_> = self.observed().keys().copied().collect();
        let gone: Vec<_> = identities
            .into_iter()
            .filter(|&(pid, started)| sys::identity_ended(pid, started))
            .collect();
        if !gone.is_empty() {
            let mut observed = self.observed();
            for id in gone {
                observed.remove(&id);
            }
        }
    }

    fn worker(&self, id: Identity) -> bool {
        self.commands().contains_key(&id)
    }

    fn inherited(&self, id: Identity, roots: &[Identity], selected: Option<&str>) -> Origin {
        let Some(mut child) = sys::LiveProcess::read(id.0).filter(|p| p.started == id.1) else {
            return Origin::Unknown;
        };
        while child.parent > 1 {
            let adopted = child.parent == std::process::id();
            let parent = if adopted {
                child.verified_session_leader()
            } else {
                child.verified_parent()
            };
            let Some(parent) = parent else { break };
            let key = (parent.pid, parent.started);
            if let Some(root) = self.commands().get(&key) {
                return self.earlier[root].origin.clone();
            }
            if let Some(process) = self.earlier.get(&key) {
                return match process.role {
                    EarlierRole::Worker => process.origin.clone(),
                    EarlierRole::Launcher if !adopted => Origin::Known(selected.map(str::to_owned)),
                    _ => Origin::Unknown,
                };
            }
            if let Some(origin) = self.observed().get(&key) {
                return origin.clone();
            }
            if adopted {
                break;
            }
            if roots.contains(&key) {
                return Origin::Known(selected.map(str::to_owned));
            }
            child = parent;
        }
        Origin::Unknown
    }
}

impl Placement {
    fn new(project: Option<&str>) -> Self {
        Self {
            project: project.map(str::to_owned),
            ..Default::default()
        }
    }

    fn projects(&self) -> impl Iterator<Item = &str> {
        self.project.as_deref().into_iter().chain(
            self.history
                .iter()
                .flat_map(|history| history.earlier.values().filter_map(|p| p.origin.project())),
        )
    }

    fn origin(&self, id: Identity, roots: &[Identity]) -> Origin {
        let Some(history) = &self.history else {
            return Origin::Known(self.project.clone());
        };
        if let Some(process) = history.earlier.get(&id) {
            return process.origin.clone();
        }
        if let Some(root) = history.commands().get(&id) {
            return history.earlier[root].origin.clone();
        }
        if roots.contains(&id) {
            return Origin::Known(self.project.clone());
        }
        if let Some(origin) = history.observed().get(&id) {
            return origin.clone();
        }
        let origin = history.inherited(id, roots, self.project.as_deref());
        if matches!(origin, Origin::Known(_)) {
            history.observed().insert(id, origin.clone());
        }
        origin
    }
}

#[derive(Clone)]
struct ActionLeaf {
    project: String,
    copy: Option<Arc<ActionCopy>>,
    dir: Directory,
    placement: Weak<Directory>,
}

impl ActionLeaf {
    fn in_use(&self) -> bool {
        self.placement.strong_count() != 0
            || self.copy.as_ref().map_or_else(
                || !GroupState::verified(&self.dir).vacant(),
                |copy| {
                    !copy.removed.load(Ordering::Acquire)
                        && copy
                            .group
                            .get()
                            .map_or_else(|| !GroupState::verified(&self.dir).vacant(), |group| !group.vacant())
                },
            )
    }
}

struct ActionCopy {
    id: String,
    group: OnceLock<Arc<super::OpenDirectory>>,
    removed: Arc<AtomicBool>,
}

impl ActionCopy {
    fn new(id: String) -> Arc<Self> {
        Arc::new(Self {
            id,
            group: OnceLock::new(),
            removed: Arc::new(AtomicBool::new(false)),
        })
    }
}

pub(crate) struct ActionPlacement {
    owner: Arc<Directory>,
    standalone: bool,
    destination: Option<Arc<ActionCopy>>,
}

impl ActionPlacement {
    #[cfg(test)]
    pub(crate) fn thread(owner: PathBuf) -> io::Result<Self> {
        Ok(Self {
            owner: Arc::new(Directory::identify(owner)?),
            standalone: false,
            destination: None,
        })
    }

    pub(crate) fn open(&self) -> io::Result<(super::ProjectActionGroup, fs::File)> {
        let removed = self.destination.as_ref().map(|destination| destination.removed.clone());
        let (group, members) = super::ProjectActionGroup::open(&self.owner, self.standalone, removed.clone())?;
        if let Some(destination) = &self.destination {
            destination
                .group
                .set(group.dir.clone())
                .map_err(|_| io::Error::other("The action already has a control group."))?;
        }
        Ok((group, members))
    }
}

impl Drop for ActionPlacement {
    fn drop(&mut self) {
        if self.standalone
            && self.owner.current()
            && fs::remove_dir(&self.owner.path).is_ok()
            && let Some(destination) = &self.destination
        {
            destination.removed.store(true, Ordering::Release);
        }
    }
}

fn confirmed_empty(path: &Path) -> bool {
    GroupState::read(path) == GroupState::Empty
}

#[derive(Clone)]
struct Leaf {
    prior: Option<Box<SavedGroup>>,
    recovered: bool,
    project: Option<String>,
    dir: Directory,
    action_copy: Option<Arc<ActionCopy>>,
    action_placement: Weak<Directory>,
}

impl Leaf {
    fn action_in_use(&self) -> bool {
        self.action_placement.strong_count() != 0
            || self.action_copy.as_ref().map_or_else(
                || !self.dir.nested_action_vacant(),
                |copy| {
                    !copy.removed.load(Ordering::Acquire)
                        && copy
                            .group
                            .get()
                            .map_or_else(|| !self.dir.nested_action_vacant(), |group| !group.vacant())
                },
            )
    }
}

#[derive(Clone)]
struct Project {
    dir: Directory,
    pending: Option<ResourceBudget>,
    cpu: Limit,
    memory: Limit,
}

#[derive(Clone)]
struct Limit {
    control: &'static str,
    counter: &'static str,
    field: &'static str,
    start: Option<(String, u64)>,
}

impl Limit {
    fn new(control: &'static str, counter: &'static str, field: &'static str) -> Self {
        Self {
            control,
            counter,
            field,
            start: None,
        }
    }

    fn apply(&mut self, dir: &Path, desired: String) {
        let applied = matches_limit(dir, self.control, &desired) == Some(true);
        if applied && self.start.as_ref().is_some_and(|(value, _)| *value == desired) {
            return;
        }
        let start = number(dir, self.counter, self.field);
        if !applied {
            write_limit(dir, self.control, &desired);
        }
        self.start = start
            .filter(|_| applied || matches_limit(dir, self.control, &desired) == Some(true))
            .map(|count| (desired, count));
    }

    fn read(&self, dir: &Path, desired: &str) -> (Option<bool>, Option<u64>) {
        let applied = matches_limit(dir, self.control, desired);
        let hits = self
            .start
            .as_ref()
            .filter(|(value, _)| applied == Some(true) && value == desired)
            .and_then(|(_, initial)| number(dir, self.counter, self.field)?.checked_sub(*initial));
        (applied, hits)
    }
}

fn cpu_max(budget: ResourceBudget) -> String {
    match budget.cpu_percent {
        ResourceLimit::Maximum(n) => format!("{} 100000", u64::from(n) * 1000),
        ResourceLimit::Unlimited => "max 100000".into(),
    }
}

fn memory_max(budget: ResourceBudget) -> String {
    match budget.memory_mib {
        ResourceLimit::Maximum(n) => (u64::from(n) * 1024 * 1024).to_string(),
        ResourceLimit::Unlimited => "max".into(),
    }
}

fn matches_limit(dir: &Path, key: &str, desired: &str) -> Option<bool> {
    let text = fs::read_to_string(dir.join(key)).ok()?;
    let value = text.trim();
    let mut fields = value.split_whitespace();
    let quota = fields.next()?;
    if quota != "max" {
        quota.parse::<u64>().ok()?;
    }
    if key == "cpu.max" {
        fields.next()?.parse::<u64>().ok()?;
    }
    fields.next().is_none().then_some(value == desired)
}

fn write_limit(dir: &Path, key: &str, desired: &str) {
    if let Ok(mut file) = OpenOptions::new()
        .write(true)
        .truncate(true)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join(key))
    {
        let _ = file.write_all(format!("{desired}\n").as_bytes());
    }
}

impl Project {
    fn new(dir: Directory) -> Self {
        Self {
            dir,
            pending: None,
            cpu: Limit::new("cpu.max", "cpu.stat", "nr_throttled"),
            memory: Limit::new("memory.max", "memory.events.local", "max"),
        }
    }

    fn apply(&mut self, budget: ResourceBudget) {
        self.dir.with_verified_dir(|dir| {
            self.pending = None;
            self.cpu.apply(dir, cpu_max(budget));
            self.memory.apply(dir, memory_max(budget));
        });
    }

    fn read(&self, report: &mut ProjectResources) {
        self.dir.with_verified_dir(|dir| {
            report.cpu_ms = number(dir, "cpu.stat", "usage_usec").map(|us| us / 1000);
            report.memory_bytes = number(dir, "memory.current", "");
            if let Some(budget) = report.budget {
                (report.cpu_applied, report.throttles) = self.cpu.read(dir, &cpu_max(budget));
                (report.memory_applied, report.memory_hits) = self.memory.read(dir, &memory_max(budget));
            }
        });
    }
}

fn valid(id: &str) -> io::Result<()> {
    if ipc_cgroup::is_valid_thread_cgroup_name(id) {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid control group name.",
        ))
    }
}

impl CgroupManager {
    pub(super) fn thread_leaf(&self, thread: &str) -> Option<&Directory> {
        self.groups.threads.get(thread).map(|leaf| &leaf.dir)
    }

    pub(super) fn leaf_dir(&self, thread: &str) -> Option<PathBuf> {
        let dir = self.thread_leaf(thread)?;
        dir.current().then(|| dir.path.clone())
    }

    pub(crate) fn placed_threads(&self) -> Vec<String> {
        self.groups.threads.keys().cloned().collect()
    }

    pub(crate) fn group_draining(&self, thread: &str) -> bool {
        self.leaf_dir(thread).is_some_and(|dir| !confirmed_empty(&dir))
    }

    pub(crate) fn separate_session(&mut self, thread: &str) -> io::Result<Option<PathBuf>> {
        let Some(parent) = self.leaf_dir(thread) else {
            return self.helper_dir(thread);
        };
        let group = self
            .retired_groups
            .get_mut(thread)
            .ok_or_else(|| io::Error::other("Could not confirm the earlier work."))?;
        let path = parent.join(format!("session-{}", group.id));
        fs::create_dir(&path)?;
        group.session = Some(Directory::identify(path.clone())?);
        Ok(Some(path))
    }

    pub(crate) fn session_has_other_work(&self, thread: &str) -> bool {
        let Some(session) = self.retired_groups.get(thread).and_then(|group| group.session.as_ref()) else {
            return false;
        };
        !session.current()
            || !self
                .groups
                .threads
                .get(thread)
                .is_some_and(|leaf| leaf.dir.contains_only(|entry| entry.path() == session.path))
    }

    pub(crate) fn helper_dir(&self, thread: &str) -> io::Result<Option<PathBuf>> {
        if let Some(dir) = self.leaf_dir(thread) {
            if let Some(session) = self.retired_groups.get(thread).and_then(|group| group.session.as_ref()) {
                return session
                    .current()
                    .then(|| Some(session.path.clone()))
                    .ok_or_else(|| io::Error::other("Could not confirm the running session’s control group."));
            }
            if self.placement_disabled
                && (self.retired_groups.contains_key(thread) || self.fallback_groups.contains_key(thread))
            {
                return Ok(None);
            }
            return Ok(Some(dir));
        }
        if self.placement_disabled && self.expected_dir(thread).is_none_or(|dir| dir.is_some()) {
            return Ok(None);
        }
        Err(io::Error::other(
            "Could not confirm the running thread’s control group.",
        ))
    }

    pub(super) fn pid_cgroup_owner(&self, pid: u32) -> io::Result<Option<String>> {
        let Some(root) = self.root_dir.as_deref() else {
            return Ok(None);
        };
        if let Some(subtree) = ipc_cgroup::cgroup_path_from_dir(root) {
            let content = fs::read_to_string(format!("/proc/{pid}/cgroup"))?;
            return self.verified_owner(&content, &subtree);
        }
        if let Some(owner) = self.simulated_owner(pid) {
            return Ok(Some(owner));
        }
        let threads_dir = root.join(ipc_cgroup::THREADS_DIR_NAME);
        let entries = fs::read_dir(&threads_dir)?;
        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|ft| ft.is_dir()) {
                continue;
            }
            let Some(tid) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if !ipc_cgroup::is_valid_thread_cgroup_name(&tid) {
                continue;
            }
            let mut group_pids = Vec::new();
            super::collect_cgroup_pids(&entry.path(), &mut group_pids);
            if group_pids.contains(&pid) {
                return Ok(Some(tid));
            }
        }
        Ok(None)
    }

    fn simulated_owner(&self, pid: u32) -> Option<String> {
        for (owner, leaf) in &self.groups.threads {
            if leaf.dir.current() {
                let mut members = Vec::new();
                super::collect_cgroup_pids(&leaf.dir.path, &mut members);
                if members.contains(&pid) {
                    return Some(owner.clone());
                }
            }
        }
        for (run, _, dir) in self.action_groups() {
            let mut members = Vec::new();
            super::collect_cgroup_pids(&dir, &mut members);
            if members.contains(&pid) {
                return Some(run.to_owned());
            }
        }
        None
    }

    pub(super) fn expected_dir(&self, thread: &str) -> Option<Option<PathBuf>> {
        if self.unverified_thread(thread) {
            return Some(None);
        }
        let leaf = self.groups.threads.get(thread)?;
        Some(leaf.dir.current_or_missing().then(|| leaf.dir.path.clone()))
    }

    pub(super) fn verified_owner(&self, proc: &str, root: &str) -> io::Result<Option<String>> {
        use ipc_cgroup::CgroupCaller;

        if let Some((project, id)) = ipc_cgroup::thread_scope_from_proc_cgroup_under(proc, root) {
            let thread = self
                .groups
                .threads
                .get(id)
                .is_some_and(|leaf| leaf.project.as_deref() == project && leaf.dir.current());
            if thread
                || self
                    .action_groups()
                    .any(|(run, owner, _)| id == run && Some(owner) == project)
            {
                return Ok(Some(id.to_owned()));
            }
        } else if matches!(
            ipc_cgroup::caller_from_proc_cgroup_under(proc, root),
            CgroupCaller::Other | CgroupCaller::Lever | CgroupCaller::StartedByBus
        ) {
            return Ok(None);
        }
        Err(io::Error::other(
            "The process is in an unrecognized control group under Lever.",
        ))
    }

    pub(crate) fn placed_project(&self, thread: &str) -> Option<&str> {
        self.groups.assigned.get(thread)?.project.as_deref()
    }

    pub(super) fn record_ending_group(&mut self, thread: &str, group: (u32, u64)) {
        self.ending_groups.entry(group).or_insert_with(|| EndingGroup {
            thread: thread.to_owned(),
            root: group,
            placement: self.groups.assigned.get(thread).cloned().unwrap_or_default(),
        });
    }

    pub(super) fn process_project(&self, thread: &str, id: Identity, ending: Option<&EndingGroup>) -> Origin {
        if let Some(child) = self.ending_children.get(&id)
            && child.belongs_to(thread)
        {
            return child.origin.clone();
        }
        if let Some(group) = ending {
            return group.placement.origin(id, &[group.root]);
        }
        let Some(placement) = self.groups.assigned.get(thread) else {
            return Origin::Known(None);
        };
        let roots = self.fallback_groups.get(thread).map_or(&[][..], Vec::as_slice);
        placement.origin(id, roots)
    }

    pub(super) fn forget_exited_processes(&self) {
        let ending = self.ending_groups.values().map(|group| &group.placement);
        for placement in self.groups.assigned.values().chain(ending) {
            if let Some(history) = &placement.history {
                history.forget_exits();
            }
        }
    }

    pub(crate) fn changed_project(&self, thread: &str, project: Option<&str>) -> bool {
        self.groups
            .assigned
            .get(thread)
            .is_some_and(|previous| previous.project.as_deref() != project)
    }

    pub(super) fn move_fallback(
        &mut self,
        thread: &str,
        project: Option<&str>,
        pids: Vec<u32>,
        owners: &ProcessOwners,
    ) -> bool {
        let mut history = History::default();
        let previous = self
            .groups
            .assigned
            .get(thread)
            .and_then(|placement| placement.history.as_deref());
        let harnesses = self.fallback_groups.get(thread);
        let mut candidates = Vec::new();
        for pid in pids {
            let Some(process) = sys::LiveProcess::including_zombie(pid) else {
                if sys::pid_is_dead(pid) {
                    continue;
                }
                return false;
            };
            let started = process.started;
            let id = (pid, started);
            let origin = self.process_project(thread, id, None);
            let role = if harnesses.is_some_and(|groups| groups.contains(&id)) {
                EarlierRole::Launcher
            } else if owners.commands.contains_key(&id) || previous.is_some_and(|history| history.worker(id)) {
                EarlierRole::Worker
            } else {
                let args = sys::command_arguments(pid);
                if sys::start_time(pid) != Some(started) {
                    if sys::identity_ended(pid, started) {
                        continue;
                    }
                    return false;
                }
                if args.matches_terminal(owners.terminal) {
                    EarlierRole::Launcher
                } else {
                    candidates.push(process);
                    EarlierRole::Unverified
                }
            };
            if matches!(role, EarlierRole::Worker) {
                history.commands().insert(id, id);
            }
            history.earlier.insert(
                id,
                EarlierProcess {
                    group: process.group,
                    session: process.session,
                    origin,
                    role,
                },
            );
        }
        if let Some(previous) = previous {
            history.unresolved = Mutex::new(previous.unresolved().clone());
        }
        let check_ancestry = !history.commands().is_empty() || !history.unresolved().is_empty();
        if check_ancestry
            && candidates
                .into_iter()
                .any(|process| self.record_command_branch(thread, &history, process, None).is_err())
        {
            return false;
        }
        self.assign_fallback(thread, project, history);
        true
    }

    fn assign_fallback(&mut self, thread: &str, project: Option<&str>, mut history: History) {
        if let Some(previous) = self.command_history(thread) {
            for (&id, &source) in previous.commands().iter() {
                if history.commands().contains_key(&id)
                    || sys::LiveProcess::read(id.0).is_some_and(|process| process.started == id.1)
                {
                    continue;
                }
                history
                    .earlier
                    .entry(source)
                    .or_insert_with(|| previous.earlier[&source].clone());
                history.commands().insert(id, source);
            }
        }
        let mut placement = Placement::new(project);
        if !history.earlier.is_empty() || !history.unresolved().is_empty() {
            placement.history = Some(Arc::new(history));
        }
        self.groups.assign(thread, placement);
    }

    fn command_history(&self, thread: &str) -> Option<&History> {
        self.groups.assigned.get(thread)?.history.as_deref()
    }

    pub(super) fn has_move_history(&self, thread: &str) -> bool {
        self.command_history(thread).is_some()
    }

    pub(super) fn has_moved_commands(&self) -> bool {
        self.groups.assigned.values().any(|placement| {
            placement
                .history
                .as_ref()
                .is_some_and(|history| !history.commands().is_empty())
        })
    }

    pub(super) fn moved_commands(&self, thread: &str) -> Vec<Identity> {
        let Some(history) = self.command_history(thread) else {
            return Vec::new();
        };
        let commands = history.commands();
        let mut identities: Vec<_> = commands.keys().copied().collect();
        identities.sort_unstable_by_key(|&id| (commands[&id] != id, id.1, id.0));
        identities
    }

    pub(super) fn command_owner(&self, id: Identity) -> Option<&str> {
        let mut owners = self
            .groups
            .assigned
            .iter()
            .filter_map(|(thread, placement)| placement.history.as_ref()?.worker(id).then_some(thread.as_str()));
        let owner = owners.next()?;
        owners.next().is_none().then_some(owner)
    }

    pub(super) fn command_member(&self, thread: &str, root: Identity, pid: u32) -> io::Result<bool> {
        let Some(history) = self.command_history(thread) else {
            return Ok(false);
        };
        if self.command_owner(root) != Some(thread) {
            return Ok(false);
        }
        let Some(process) = sys::LiveProcess::including_zombie(pid) else {
            if sys::pid_is_dead(pid) {
                return Ok(false);
            }
            return Err(io::Error::other("Could not identify the command."));
        };
        if process.pid == root.0 && process.started != root.1 {
            return Ok(false);
        }
        self.record_command_branch(thread, history, process, Some(root))
            .map(|branch| matches!(branch, CommandBranch::Recorded))
    }

    fn record_command_branch(
        &self,
        thread: &str,
        history: &History,
        mut process: sys::LiveProcess,
        root: Option<Identity>,
    ) -> io::Result<CommandBranch> {
        let id = (process.pid, process.started);
        let mut branch = CommandBranch::Unresolved;
        let mut seen = std::collections::HashSet::new();
        loop {
            if !seen.insert(process.pid)
                || self
                    .command_owner((process.pid, process.started))
                    .is_some_and(|owner| owner != thread)
                || self.pid_cgroup_owner(process.pid)?.is_some()
                || self
                    .registered_owner(process.member(), Some(thread))?
                    .is_some_and(|owner| owner != thread)
            {
                return Ok(branch);
            }
            let current = (process.pid, process.started);
            if root.is_none_or(|root| root == current) {
                let mut commands = history.commands();
                if let Some(&source) = commands.get(&current) {
                    commands.entry(id).or_insert(source);
                    return Ok(CommandBranch::Recorded);
                }
            }
            if root.is_none() {
                if history.record_unresolved_descendant(current, id) {
                    return Ok(CommandBranch::Unresolved);
                }
                if history.earlier.get(&current).is_some_and(|peer| {
                    matches!(peer.origin, Origin::Known(_))
                        && peer.session == process.session
                        && peer.group == process.group
                }) {
                    branch = CommandBranch::EarlierPeer;
                }
            }
            if process.parent <= 1 || root.is_some_and(|root| process.started < root.1) {
                return Ok(branch);
            }
            let Some(parent) = process.command_parent(|id| history.worker(id)) else {
                return Ok(branch);
            };
            process = parent;
        }
    }

    pub(crate) fn check_reaped_commands(&self, protected: &[u32], reaped: impl Iterator<Item = Identity>) {
        let mut missing = Vec::new();
        let seen: HashSet<_> = reaped.collect();
        for (thread, placement) in &self.groups.assigned {
            let Some(history) = placement.history.as_deref() else {
                continue;
            };
            let commands: Vec<_> = history.commands().iter().map(|(&id, &source)| (id, source)).collect();
            for (id, source) in commands {
                if seen.contains(&id) {
                    history.commands().remove(&id);
                } else if sys::identity_ended(id.0, id.1) {
                    missing.push((thread, history, id, source));
                }
            }
        }
        if missing.is_empty() {
            return;
        }
        let adopted: Vec<_> = sys::LiveProcess::adopted_children(protected)
            .into_iter()
            .map(|process| (process, process.verified_session_leader()))
            .collect();
        for (thread, history, id, source) in missing {
            let source = history.command_source(source);
            let session = source.session;
            let survivors = adopted.iter().filter_map(|&(process, leader)| {
                (process.started >= id.1 && leader.is_none_or(|leader| leader.pid == session && leader.started <= id.1))
                    .then_some(process)
            });
            self.keep_survivors(thread, history, id, &[source], None, (survivors, None));
            history.commands().remove(&id);
        }
    }

    pub(super) fn observe_exiting_command(&self, owner: Option<&str>, member: sys::GroupMember, protected: &[u32]) {
        let root = (member.pid, member.started);
        let recorded = self.command_owner(root);
        for (thread, placement) in &self.groups.assigned {
            if owner.is_some_and(|owner| owner != thread) {
                continue;
            }
            let Some(history) = placement.history.as_deref() else {
                continue;
            };
            let source = if recorded == Some(thread) {
                history.commands().get(&root).copied()
            } else {
                None
            };
            let sources = source.map_or_else(
                || history.unresolved_exit(member),
                |source| vec![history.command_source(source)],
            );
            if sources.is_empty() {
                continue;
            }
            let private = source.filter(|_| member.session == member.pid);
            self.observe_survivors(thread, history, member, private, &sources, protected);
        }
    }

    fn observe_survivors(
        &self,
        thread: &str,
        history: &History,
        member: sys::GroupMember,
        private: Option<Identity>,
        sources: &[CommandSource],
        protected: &[u32],
    ) {
        let prior_session = |session| sources.iter().any(|source| source.session == session);
        let Some((survivors, incomplete)) = member.survivors_before_reap(protected, prior_session) else {
            return;
        };
        self.keep_survivors(
            thread,
            history,
            (member.pid, member.started),
            sources,
            private.map(|id| (member.session, id)),
            (survivors, incomplete.then_some(member)),
        );
    }

    fn keep_survivors(
        &self,
        thread: &str,
        history: &History,
        root: Identity,
        sources: &[CommandSource],
        private: Option<(u32, Identity)>,
        (survivors, incomplete): (impl IntoIterator<Item = sys::LiveProcess>, Option<sys::GroupMember>),
    ) {
        let mut unresolved = HashMap::new();
        if let Some(member) = incomplete {
            unresolved.insert(member.group, vec![member]);
        }
        for process in survivors {
            let id = (process.pid, process.started);
            if self.command_owner(id).is_some()
                || matches!(self.pid_cgroup_owner(id.0), Ok(Some(_)))
                || matches!(
                    self.registered_owner(process.member(), Some(thread)),
                    Ok(Some(owner)) if owner != thread
                )
            {
                continue;
            }
            if let Some((_, source)) = private.filter(|(session, _)| process.session == *session) {
                history.commands().entry(id).or_insert(source);
            } else if !self
                .record_command_branch(thread, history, process, None)
                .is_ok_and(|branch| matches!(branch, CommandBranch::Recorded | CommandBranch::EarlierPeer))
            {
                unresolved.entry(process.group).or_default().push(process.member());
            }
        }
        for (pid, observed) in unresolved {
            let id = if root.0 == pid {
                root
            } else if let Some((id, _)) = self.registered_groups().find(|&(id, _)| {
                id.0 == pid
                    && observed
                        .iter()
                        .any(|&process| self.member_of(process, id).unwrap_or(false))
            }) {
                id
            } else {
                (pid, sys::start_time(pid).unwrap_or_default())
            };
            let mut groups = history.unresolved();
            let group = groups.entry(id).or_insert_with(|| UnresolvedGroup {
                observed: observed[0],
                members: Default::default(),
                sources: Default::default(),
                handle: self
                    .group_handles
                    .get(&id)
                    .cloned()
                    .or_else(|| sys::GroupHandle::capture(id.0, id.1)),
            });
            let origins = history.observed();
            for seen in observed {
                let identity = (seen.pid, seen.started);
                group.members.insert(identity);
                if let Some(origin) = origins
                    .get(&identity)
                    .or_else(|| history.earlier.get(&identity).map(|process| &process.origin))
                    .filter(|origin| matches!(origin, Origin::Known(_)))
                {
                    group.sources.insert(CommandSource {
                        root: identity,
                        session: seen.session,
                        origin: origin.clone(),
                    });
                } else {
                    group.sources.extend(sources.iter().cloned());
                }
            }
        }
    }

    pub(super) fn unresolved_commands(&self, thread: &str) -> bool {
        self.command_history(thread)
            .is_some_and(|history| history.remaining_groups().values().any(|group| !group.covered(self)))
    }

    fn surviving_commands(&self, thread: &str) -> impl Iterator<Item = Origin> {
        let history = self.command_history(thread);
        let outside = (!self.fallback_groups.contains_key(thread)).then(|| self.moved_commands(thread));
        let known = outside.into_iter().flatten().filter_map(move |id| {
            if !self.command_member(thread, id, id.0).unwrap_or(true) {
                return None;
            }
            let history = history?;
            let source = *history.commands().get(&id)?;
            Some(history.earlier.get(&source)?.origin.clone())
        });
        known.chain(
            history
                .into_iter()
                .flat_map(History::unresolved_sources)
                .map(|source| source.origin),
        )
    }

    pub(super) fn fallback_projects(&self) -> impl Iterator<Item = (&str, Cow<'_, str>)> {
        let active = self.fallback_groups.iter().filter_map(|(thread, groups)| {
            if groups.iter().all(|id| self.ending_groups.contains_key(id)) {
                return None;
            }
            Some((thread.as_str(), self.groups.assigned.get(thread)?))
        });
        let ending = self
            .ending_groups
            .values()
            .map(|owner| (owner.thread.as_str(), &owner.placement));
        active
            .chain(ending)
            .flat_map(|(thread, placement)| {
                placement
                    .projects()
                    .map(move |project| (thread, Cow::Borrowed(project)))
            })
            .chain(self.groups.assigned.keys().flat_map(|thread| {
                self.surviving_commands(thread).filter_map(move |origin| match origin {
                    Origin::Known(Some(project)) => Some((thread.as_str(), Cow::Owned(project))),
                    _ => None,
                })
            }))
            .chain(
                self.ending_children
                    .values()
                    .filter_map(|child| Some((child.thread.as_deref()?, Cow::Borrowed(child.origin.project()?)))),
            )
    }

    pub(super) fn has_fallback_work(&self, thread: &str) -> bool {
        self.fallback_groups.contains_key(thread)
            || self.surviving_commands(thread).next().is_some()
            || self
                .ending_groups
                .iter()
                .any(|(&(pid, started), group)| group.thread == thread && !sys::identity_ended(pid, started))
            || self
                .ending_children
                .values()
                .any(|child| child.signalled && child.belongs_to(thread))
    }

    fn project_dir(&mut self, project: &str, budget: Option<ResourceBudget>) -> io::Result<PathBuf> {
        valid(project)?;
        let root = self
            .root_dir
            .as_ref()
            .ok_or_else(|| io::Error::other("No control groups."))?;
        let threads = root.join(ipc_cgroup::THREADS_DIR_NAME);
        let base = threads.join(ipc_cgroup::PROJECT_GROUPS_DIR_NAME);
        create_cgroup_dir(&threads)?;
        create_cgroup_dir(&base)?;
        enable_controllers(&base);
        let path = base.join(project);
        if !self.groups.projects.get(project).is_some_and(|p| p.dir.current()) {
            if self
                .groups
                .projects
                .get(project)
                .is_some_and(|group| !group.dir.current_or_missing())
            {
                return Err(io::Error::other("The project control group was replaced."));
            }
            let dir = Directory::claim(path.clone())?;
            #[cfg(any(test, feature = "test-support"))]
            if ipc_cgroup::cgroup_path_from_dir(root).is_none() && fs::read_dir(&path)?.next().is_none() {
                fs::File::create_new(path.join("cgroup.procs"))?;
            }
            enable_controllers(&path);
            self.groups.projects.insert(project.into(), Project::new(dir));
        }
        if self.groups.verified_project(project).is_none() {
            return Err(io::Error::other(
                "Could not identify all the work in this project’s control group.",
            ));
        }
        if let Some(budget) = budget
            && let Some(group) = self.groups.projects.get_mut(project)
        {
            group.apply(budget);
        }
        Ok(path)
    }

    pub(crate) fn clear_unreserved_retirement(&mut self, thread: &str) {
        if self
            .retired_groups
            .get(thread)
            .is_some_and(|group| group.session.is_none())
        {
            self.retired_groups.remove(thread);
        }
    }

    pub(super) fn clear_empty_retirement(&mut self, thread: &str) {
        if self.retired_groups.contains_key(thread)
            && !self.has_fallback_work(thread)
            && self
                .groups
                .threads
                .get(thread)
                .is_none_or(|leaf| GroupState::verified(&leaf.dir).vacant())
        {
            self.clear_unreserved_retirement(thread);
        }
    }

    pub(crate) fn prepare_work(
        &mut self,
        thread: &str,
        project: Option<&str>,
        budget: Option<ResourceBudget>,
    ) -> io::Result<Option<PathBuf>> {
        valid(thread)?;
        self.clear_empty_retirement(thread);
        if self.unverified_thread(thread) {
            return Err(io::Error::other(
                "Could not verify the previous control group. Check it before starting work.",
            ));
        }
        if self.changed_project(thread, project) && self.has_fallback_work(thread) {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "The thread still has work in its earlier project.",
            ));
        }
        if let Some(leaf) = self.groups.threads.get(thread)
            && !leaf.dir.current_or_missing()
        {
            return Err(io::Error::other("The thread control group was replaced."));
        }
        if let Some(leaf) = self.groups.threads.get(thread)
            && leaf.dir.current()
        {
            if leaf.project.as_deref() == project {
                let dir = leaf.dir.path.clone();
                if let Some(id) = project {
                    self.project_dir(id, budget)?;
                }
                return Ok(Some(dir));
            }
            if !confirmed_empty(&leaf.dir.path) {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "The thread still has work in its earlier project.",
                ));
            }
            super::remove_empty_sessions(&leaf.dir.path);
            let _ = fs::remove_dir(&leaf.dir.path);
            self.groups.threads.remove(thread);
        }
        if self.placement_disabled {
            if !self.has_fallback_work(thread) {
                self.assign_fallback(thread, project, History::default());
            }
            return Ok(None);
        }
        let path = if let Some(project) = project {
            self.project_dir(project, budget)?.join(thread)
        } else {
            self.root_dir
                .as_ref()
                .and_then(|root| ipc_cgroup::thread_cgroup_dir(root, thread))
                .ok_or_else(|| io::Error::other("No thread control group."))?
        };
        let dir = Directory::claim(path.clone())?;
        if let Some(prior) = self.vacated_leaf(thread)
            && prior.path != path
        {
            super::remove_vacated_leaf(prior);
        }
        let prior = self.groups.unverified.remove(thread).map(Box::new);
        if prior.is_none() {
            self.groups.assign(thread, Placement::new(project));
        }
        self.groups.threads.insert(
            thread.to_owned(),
            Leaf {
                prior,
                recovered: false,
                project: project.map(str::to_owned),
                dir,
                action_copy: None,
                action_placement: Weak::new(),
            },
        );
        Ok(Some(path))
    }

    pub(crate) fn action_dir(
        &mut self,
        project: &str,
        thread: Option<&str>,
        run: &str,
        copy: Option<&str>,
        budget: Option<ResourceBudget>,
    ) -> Option<ActionPlacement> {
        if self.placement_disabled {
            return None;
        }
        if let Some(id) = thread {
            let path = self.prepare_work(id, Some(project), budget).ok()??;
            if !self.recovered_action_ready(&path) {
                return None;
            }
            let leaf = self.groups.threads.get_mut(id)?;
            if leaf.action_in_use() {
                return None;
            }
            let owner = Arc::new(leaf.dir.clone());
            leaf.action_placement = Arc::downgrade(&owner);
            leaf.action_copy = copy.map(|id| ActionCopy::new(id.to_owned()));
            return Some(ActionPlacement {
                owner,
                standalone: false,
                destination: leaf.action_copy.clone(),
            });
        }
        valid(run).ok()?;
        let path = self.project_dir(project, budget).ok()?.join(run);
        self.groups
            .actions
            .retain(|_, action| action.in_use() || action.copy.is_some());
        if self.groups.actions.contains_key(run) {
            return None;
        }
        fs::create_dir(&path).ok()?;
        let owner = Arc::new(Directory::identify(path).ok()?);
        self.groups.actions.insert(
            run.into(),
            ActionLeaf {
                project: project.into(),
                copy: copy.map(|id| ActionCopy::new(id.to_owned())),
                dir: owner.as_ref().clone(),
                placement: Arc::downgrade(&owner),
            },
        );
        let destination = self.groups.actions.get(run).and_then(|action| action.copy.clone());
        Some(ActionPlacement {
            owner,
            standalone: true,
            destination,
        })
    }

    pub(crate) fn apply_budgets(&mut self, budgets: &ProjectBudgets) {
        for (id, group) in &mut self.groups.projects {
            group.pending = Some(budgets.for_project(id));
        }
        self.apply_pending_budgets(Duration::from_millis(250));
    }

    fn apply_pending_budgets(&mut self, delay: Duration) {
        let pending: Vec<_> = self
            .groups
            .projects
            .iter()
            .filter_map(|(id, group)| group.pending.map(|budget| (id.clone(), budget)))
            .collect();
        self.groups.budget_retry = None;
        for (id, budget) in pending {
            let verified = self.groups.verified_project(&id).is_some();
            let Some(group) = self.groups.projects.get_mut(&id) else {
                continue;
            };
            if verified {
                group.apply(budget);
            }
            if group.pending.is_some() {
                if matches!(group.dir.check_identity(), Ok(false)) {
                    group.pending = None;
                } else {
                    self.groups.budget_retry = Some((Instant::now() + delay, delay));
                }
            }
        }
    }

    pub(crate) fn next_budget_check(&self, now: Instant) -> Option<Duration> {
        self.groups
            .budget_retry
            .map(|(next, _)| next.saturating_duration_since(now))
    }

    pub(crate) fn retry_budgets(&mut self) {
        if let Some((next, delay)) = self.groups.budget_retry
            && next <= Instant::now()
        {
            self.apply_pending_budgets((delay * 2).min(Duration::from_secs(30)));
        }
    }

    pub(crate) fn resources_for_thread(
        &self,
        thread: &str,
        project: &str,
        budget: Option<ResourceBudget>,
    ) -> ProjectResources {
        if self.placed_project(thread) != Some(project) || self.leaf_dir(thread).is_none() {
            ProjectResources {
                project: project.into(),
                budget,
                ..Default::default()
            }
        } else {
            self.resources(project, budget)
        }
    }

    pub(crate) fn resources(&self, id: &str, budget: Option<ResourceBudget>) -> ProjectResources {
        let mut report = ProjectResources {
            project: id.into(),
            budget,
            ..Default::default()
        };
        let partial = self.fallback_projects().any(|(_, project)| project == id);
        if !partial && let Some(group) = self.groups.verified_project(id) {
            group.read(&mut report);
        }
        report
    }

    pub(crate) fn release_action_copy(&mut self, thread: &str) -> bool {
        let Some(leaf) = self.groups.threads.get_mut(thread) else {
            return false;
        };
        if leaf.action_copy.is_none() || leaf.action_in_use() {
            return false;
        }
        leaf.action_copy = None;
        true
    }

    pub(crate) fn release_standalone_action(&mut self, run: &str) -> bool {
        if self.groups.actions.get(run).is_some_and(|action| !action.in_use()) {
            self.groups.actions.remove(run);
            true
        } else {
            false
        }
    }

    pub(crate) fn action_uses_copy(&self, project: &str, copy: &str) -> bool {
        self.copy_reserved(project, copy)
            || self.groups.threads.values().any(|leaf| {
                leaf.project.as_deref() == Some(project)
                    && leaf
                        .action_copy
                        .as_ref()
                        .is_some_and(|destination| destination.id == copy)
                    && leaf.action_in_use()
            })
            || self.groups.actions.values().any(|action| {
                action.project == project
                    && action.in_use()
                    && action.copy.as_ref().is_some_and(|destination| destination.id == copy)
            })
    }

    pub(super) fn action_groups(&self) -> impl Iterator<Item = (&str, &str, PathBuf)> {
        self.groups.actions.iter().filter_map(|(run, action)| {
            let group = self.groups.projects.get(&action.project)?;
            (group.dir.current() && action.dir.current() && action.in_use())
                .then(|| (run.as_str(), action.project.as_str(), action.dir.path.clone()))
        })
    }
}

#[cfg(test)]
mod tests;
