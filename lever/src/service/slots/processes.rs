use crate::cgroup::CgroupManager;
use crate::sys::{self, PidFd, ProcessExitStatus, WakePipe};
use crowbar_protocol::lever::ActState;
use std::collections::{HashMap, HashSet};
use std::os::fd::RawFd;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

mod connection;
mod route;
mod scan;
mod terminals;
use crate::service::command_process::{Process, ProcessId, ReportOpening, ReportedProcess};
use connection::Connections;
use scan::{Child, Families, Listener};

#[cfg(test)]
fn children(pids: Vec<u32>, terminal_helper: &[&str]) -> Vec<Child> {
    scan::children(pids, terminal_helper, &HashSet::new())
}

const RECHECK: Duration = Duration::from_secs(1);
static NEXT_PROMPT_ID: AtomicU64 = AtomicU64::new(1);

type CommandRoots = HashMap<ProcessId, ProcessId>;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(in crate::service) struct Owner {
    pub(in crate::service) turn: u64,
    pub(in crate::service) helper: Option<String>,
}

struct Prompt {
    id: u64,
    owner: Option<Owner>,
    began: u64,
    held: bool,
}

struct PendingReport {
    start: u64,
    members: HashSet<ProcessId>,
}

#[derive(Default)]
pub(super) struct Processes {
    prompts: Vec<Prompt>,
    unrecorded_report: Option<PendingReport>,
    prompts_at_report: HashMap<ProcessId, usize>,
    commands: HashSet<Owner>,
    group_stop: GroupStop,
    checked_idle: Option<Instant>,
    next: Option<Instant>,
    scan: Option<Scan>,
    connection: Option<Connections>,
    running: HashMap<String, Running>,
    terminals: HashMap<String, terminals::Invocation>,
    terminal_members: HashSet<ProcessId>,
    confirming_survivors: bool,
    candidates: HashMap<ProcessId, Owner>,
    parents: HashMap<ProcessId, ProcessId>,
    command_roots: CommandRoots,
    pending_roots: CommandRoots,
    linked: Vec<ProcessChange>,
}

#[derive(Default, PartialEq)]
enum GroupStop {
    #[default]
    None,
    IfBusy,
    AfterReply,
}

struct Running {
    owner: Owner,
    source: Source,
    members: Vec<Process>,
    sockets: HashMap<u64, Listener>,
    stop: Stop,
    selected: HashSet<ProcessId>,
    signalled: HashMap<ProcessId, Stop>,
    reported_group: Option<ReportedGroup>,
}

struct ReportedGroup {
    leader: ProcessId,
    session: u32,
    confirming: bool,
}

impl ReportedGroup {
    fn from_leader(leader: &Child) -> Option<Self> {
        let id = leader.process.id;
        (leader.group == Some(id.pid)).then_some(Self {
            leader: id,
            session: leader.session?,
            confirming: false,
        })
    }

    fn current(&self) -> bool {
        sys::start_time(self.leader.pid).is_none_or(|birth| birth == self.leader.started)
    }

    fn matches(&self, child: &Child) -> bool {
        child.group == Some(self.leader.pid)
            && child.session == Some(self.session)
            && child.process.id.started >= self.leader.started
    }
}

impl Families<'_> {
    fn command_branch(
        &self,
        root: ProcessId,
        group: Option<&ReportedGroup>,
        roots: &HashSet<ProcessId>,
        listed: &HashSet<ProcessId>,
        commands: &CommandRoots,
    ) -> HashSet<ProcessId> {
        let mut seeds = vec![root];
        if let Some(group) = group.filter(|group| group.current()) {
            seeds.extend(self.by_pid.values().filter_map(|child| {
                let id = child.process.id;
                (child.parent == Some(std::process::id())
                    && group.matches(child)
                    && !roots.contains(&id)
                    && !listed.contains(&id)
                    && commands.get(&id).is_none_or(|command| *command == root))
                .then_some(id)
            }));
        }
        self.branch(seeds, roots)
    }
}

enum Source {
    Checking,
    Reported(ProcessId),
    Discovered(String),
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum Stop {
    None,
    Asked,
    Force,
}

struct Scan {
    wake: WakePipe,
    receiver: Receiver<(Vec<Child>, Option<Connections>)>,
    checking: HashSet<String>,
}

pub(in crate::service) struct ProcessChange {
    pub(in crate::service) call: String,
    pub(in crate::service) start: Option<(Owner, String)>,
    pub(in crate::service) state: ActState,
    pub(in crate::service) detail: Option<String>,
    pub(in crate::service) tracked_by: Option<String>,
}

impl Processes {
    fn new_prompt(&mut self, owner: Option<Owner>, began: u64, held: bool) -> u64 {
        let id = NEXT_PROMPT_ID.fetch_add(1, Ordering::Relaxed);
        self.prompts.push(Prompt { id, owner, began, held });
        id
    }
    #[cfg(test)]
    pub(super) fn start_last_prompt_at_for_test(&mut self, began: u64) {
        self.prompts.last_mut().unwrap().began = began;
    }

    pub(super) fn begin(&mut self, turn: u64) {
        self.connection = None;
        self.group_stop = GroupStop::None;
        self.track_report(turn, false);
    }

    pub(super) fn await_report(&mut self) -> ReportOpening {
        let report = match self.unrecorded_report.as_ref() {
            Some(report) => report.start,
            None => {
                let start = match self.prompts.last() {
                    Some(prompt) if prompt.owner.is_none() => prompt.id,
                    _ => self.new_prompt(None, sys::boot_ticks(), true),
                };
                self.unrecorded_report = Some(PendingReport {
                    start,
                    members: HashSet::new(),
                });
                start
            }
        };
        if self.prompts.last().is_none_or(|prompt| prompt.owner.is_some()) {
            self.new_prompt(None, sys::boot_ticks(), true);
        }
        ReportOpening {
            report,
            command: self.prompts.last().map(|prompt| prompt.id),
        }
    }

    pub(super) fn pending_command(&self) -> Option<ReportOpening> {
        Some(ReportOpening {
            report: self.unrecorded_report.as_ref()?.start,
            command: None,
        })
    }

    pub(super) fn start_report_command(&mut self, opening: &mut ReportOpening) {
        let Some(report) = self.prompts.iter().find(|prompt| prompt.id == opening.report) else {
            return;
        };
        if let Some(owner) = &report.owner {
            opening.command = Some(self.new_prompt(Some(owner.clone()), sys::boot_ticks(), true));
        } else if self
            .unrecorded_report
            .as_ref()
            .is_some_and(|pending| pending.start == opening.report)
        {
            opening.command = Some(self.new_prompt(None, sys::boot_ticks(), true));
        }
    }

    pub(super) fn forget_report(&mut self) {
        if let Some(PendingReport { start, .. }) = self.unrecorded_report.take() {
            let Some(start) = self.prompts.iter().position(|prompt| prompt.id == start) else {
                self.prompts.retain(|prompt| prompt.owner.is_some());
                let length = self.prompts.len();
                self.prompts_at_report
                    .values_mut()
                    .for_each(|limit| *limit = (*limit).min(length));
                return;
            };
            for limit in self.prompts_at_report.values_mut().filter(|n| **n > start) {
                *limit -= self.prompts[start..*limit].iter().filter(|p| p.owner.is_none()).count();
            }
            self.prompts.retain(|prompt| prompt.owner.is_some());
        }
    }

    pub(super) fn track_report(&mut self, turn: u64, recovered: bool) {
        let owner = Owner { turn, helper: None };
        if recovered && let Some(PendingReport { start, members }) = self.unrecorded_report.take() {
            let Some(start) = self.prompts.iter().position(|prompt| prompt.id == start) else {
                self.prompts.retain(|prompt| prompt.owner.is_some());
                let length = self.prompts.len();
                self.prompts_at_report
                    .values_mut()
                    .for_each(|limit| *limit = (*limit).min(length));
                self.new_prompt(Some(owner), sys::boot_ticks(), false);
                return;
            };
            for id in members {
                self.prompts_at_report.entry(id).or_insert(start + 1);
            }
            if let Some(prompt) = self.prompts.get_mut(start) {
                prompt.held = false;
            }
            for prompt in &mut self.prompts[start..] {
                prompt.owner.get_or_insert_with(|| owner.clone());
            }
            return;
        }
        self.forget_report();
        self.new_prompt(Some(owner), sys::boot_ticks(), false);
    }

    pub(super) fn command(&mut self, turn: u64, helper: Option<&str>) {
        let owner = Owner {
            turn,
            helper: helper.map(str::to_owned),
        };
        if !self
            .prompts
            .iter()
            .any(|prompt| prompt.owner.as_ref().is_some_and(|owner| owner.turn == turn))
        {
            return;
        }
        match self
            .prompts
            .last_mut()
            .filter(|prompt| !prompt.held)
            .and_then(|prompt| prompt.owner.as_mut())
        {
            Some(previous) if *previous == owner => {}
            Some(previous) if previous.turn == turn && !self.commands.contains(previous) => {
                for candidate in self.candidates.values_mut() {
                    if *candidate == *previous {
                        *candidate = owner.clone();
                    }
                }
                *previous = owner.clone();
            }
            _ => {
                self.new_prompt(Some(owner.clone()), sys::boot_ticks(), false);
            }
        }
        self.commands.insert(owner);
    }

    pub(super) fn terminal(&mut self, harness: u32, turn: u64, helper: Option<&str>, call: &str, line: &str) {
        if let Some(command) = terminals::Invocation::parse(harness, turn, helper, line) {
            self.terminals.insert(call.to_owned(), command);
        }
    }

    pub(super) fn finish_foreground(&mut self, turn: u64, helper: Option<&str>, background: &[String]) {
        self.terminals.retain(|call, job| {
            job.turn != turn || job.helper.as_deref() != helper || background.binary_search(call).is_ok()
        });
        self.check();
    }

    pub(super) fn terminal_ended(&mut self, call: &str, turn: u64) {
        if self.terminals.get(call).is_some_and(|job| job.turn == turn) {
            self.terminals.remove(call);
            self.check();
        }
    }

    pub(super) fn check(&mut self) {
        if !self.prompts.is_empty() || self.has_work() {
            self.next = Some(Instant::now());
        }
    }

    pub(super) fn note_report(&mut self, process_id: ProcessId, opening: Option<ReportOpening>) {
        self.prompts_at_report.entry(process_id).or_insert_with(|| {
            if let Some(opening) = opening
                && let Some(report) = self.prompts.iter().position(|prompt| prompt.id == opening.report)
                && self.prompts[report].began <= process_id.started
            {
                let command = opening
                    .command
                    .and_then(|command_id| self.prompts.iter().position(|prompt| prompt.id == command_id));
                if command.is_some_and(|command| process_id.started < self.prompts[command].began)
                    || self
                        .unrecorded_report
                        .as_ref()
                        .is_some_and(|pending| pending.start == opening.report)
                {
                    return report + 1;
                }
                if let Some(command) = command.filter(|&command| self.prompts[command].owner.is_some()) {
                    return command + 1;
                }
            }
            self.prompts
                .iter()
                .enumerate()
                .rposition(|(_, prompt)| {
                    prompt.began <= process_id.started
                        && (!prompt.held
                            || (prompt.owner.is_some() && prompt.began < process_id.started)
                            || opening.and_then(|opening| opening.command) == Some(prompt.id))
                })
                .map_or(0, |index| index + 1)
        });
    }

    pub(super) fn reported(&mut self, call: String, report: impl Into<ReportedProcess>, owner: Owner) {
        if self.running.contains_key(&call) {
            return;
        }
        let ReportedProcess { process, opening } = report.into();
        if let Some(process) = &process {
            self.note_report(process.id, opening);
        }
        let job = if let Some(id) = process.as_ref().map(|p| p.id)
            && self
                .candidates
                .get(&id)
                .is_some_and(|candidate| candidate.turn == owner.turn)
            && let Some((server, mut job)) = self
                .running
                .extract_if(|_, job| {
                    matches!(job.source, Source::Discovered(_))
                        && job.owner.turn == owner.turn
                        && job
                            .members
                            .iter()
                            .any(|member| member.id == id && !member.fd.has_exited())
                })
                .next()
        {
            self.linked.push(ProcessChange::listed_with(server, Some(call.clone())));
            job.owner = owner;
            job.source = Source::Reported(id);
            job
        } else {
            Running {
                owner,
                source: Source::Checking,
                members: process.into_iter().collect(),
                sockets: HashMap::new(),
                stop: Stop::None,
                selected: HashSet::new(),
                signalled: HashMap::new(),
                reported_group: None,
            }
        };
        self.running.insert(call, job);
        self.check();
    }

    pub(super) fn command_owners(&self) -> crate::cgroup::CommandOwners {
        let mut owners = HashMap::new();
        let mut commands = HashMap::new();
        for job in self.running.values() {
            match job.source {
                Source::Checking => continue,
                Source::Reported(root) => {
                    commands.insert(root, &job.owner);
                }
                Source::Discovered(_) => {}
            }
            for member in &job.members {
                owners.insert(
                    (member.id.pid, member.id.started),
                    (job.owner.turn, job.owner.helper.clone()),
                );
            }
        }
        for (id, root) in &self.command_roots {
            if let Some(owner) = commands.get(root) {
                owners.insert((id.pid, id.started), (owner.turn, owner.helper.clone()));
            }
        }
        for id in self.pending_roots.keys() {
            owners.remove(&(id.pid, id.started));
        }
        owners
    }

    pub(super) fn has_work(&self) -> bool {
        !self.running.is_empty()
    }

    pub(super) fn lost_connection(&self, pid: u32, started: u64) -> bool {
        self.connection
            .as_ref()
            .is_some_and(|connection| connection.lost(pid, started))
    }

    pub(super) fn check_before_idle(&mut self, since: Instant) -> bool {
        if self.candidates.is_empty() || self.checked_idle == Some(since) {
            return false;
        }
        self.checked_idle = Some(since);
        self.check();
        true
    }

    pub(super) fn has_children(&self) -> bool {
        self.has_work() || !self.candidates.is_empty()
    }

    fn reported_roots(&self) -> HashSet<ProcessId> {
        self.running
            .values()
            .filter_map(|job| match job.source {
                Source::Reported(id) => Some(id),
                Source::Checking => job.members.first().map(|p| p.id),
                Source::Discovered(_) => None,
            })
            .collect()
    }

    pub(super) fn first_prompt(&self) -> Option<u64> {
        self.prompts.first().map(|prompt| prompt.began)
    }

    pub(super) fn could_own(&self, pids: Vec<u32>, terminal_helper: &[&str]) -> bool {
        self.first_prompt().is_some_and(|began| {
            scan::commands(pids, terminal_helper, &self.reported_roots())
                .iter()
                .any(|child| child.process.id.started >= began)
        })
    }

    pub(super) fn stop_group(&mut self, commands: bool, working: bool, pending_child: bool) -> bool {
        let children = self.has_children() || pending_child;
        self.group_stop = if commands || children {
            GroupStop::AfterReply
        } else {
            GroupStop::IfBusy
        };
        self.has_work() || (!working && children)
    }

    pub(super) fn ending_group(&self) -> bool {
        match self.group_stop {
            GroupStop::None => false,
            GroupStop::IfBusy => self.has_children(),
            GroupStop::AfterReply => true,
        }
    }

    pub(super) fn stop_selected(&mut self, call: &str) -> bool {
        if let Some(job) = self.running.get_mut(call)
            && matches!(job.source, Source::Discovered(_))
        {
            job.selected.extend(job.members.iter().filter_map(|member| {
                self.candidates
                    .get(&member.id)
                    .is_some_and(|candidate| candidate.turn == job.owner.turn)
                    .then_some(member.id)
            }));
        }
        self.stop(call)
    }

    pub(super) fn stop(&mut self, call: &str) -> bool {
        let Some(running) = self.running.get_mut(call) else {
            return false;
        };
        running.stop = running.stop.max(Stop::Asked);
        self.check();
        true
    }

    pub(super) fn force(&mut self, call: &str) -> bool {
        let Some(running) = self.running.get_mut(call) else {
            return false;
        };
        running.stop = Stop::Force;
        self.check();
        true
    }

    pub(super) fn fds(&self) -> impl Iterator<Item = RawFd> + '_ {
        self.scan.iter().map(|scan| scan.wake.fd()).chain(
            self.running
                .values()
                .filter(|job| self.scan.is_none() && !matches!(job.source, Source::Checking))
                .flat_map(|job| job.members.iter().map(|member| member.fd.raw_fd())),
        )
    }

    pub(super) fn wait(&self, now: Instant) -> Option<Duration> {
        if self.scan.is_some() {
            return None;
        }
        self.next.map(|next| next.saturating_duration_since(now))
    }

    pub(super) fn checking(&self) -> bool {
        self.confirming_survivors || self.scan.is_some() || self.next.is_some_and(|next| next <= Instant::now())
    }

    pub(super) fn start(
        &mut self,
        groups: &CgroupManager,
        thread: String,
        harness: u32,
        others: Vec<u32>,
        terminal_helper: &'static [&'static str],
        check_connection: bool,
    ) {
        let Ok(wake) = WakePipe::new() else {
            self.next = Some(Instant::now() + RECHECK);
            return;
        };
        let checking = self.running.keys().cloned().collect();
        let reported = self.reported_roots();
        let (sender, receiver) = mpsc::channel();
        let notify = wake.sender();
        let groups = groups.clone();
        let worker = std::thread::Builder::new()
            .name("thread-processes".into())
            .spawn(move || {
                let members = || groups.session_child_pids(&thread, harness, &others);
                let mut found = scan::children(members(), terminal_helper, &reported);
                if !found.is_empty() {
                    let confirmed = members();
                    found.retain(|child| {
                        confirmed.binary_search(&child.process.id.pid).is_ok() || child.process.fd.has_exited()
                    });
                }
                let connection = if check_connection && found.is_empty() {
                    Connections::capture(harness)
                } else {
                    None
                };
                let _ = sender.send((found, connection));
                notify.wake();
            });
        if worker.is_ok() {
            self.next = None;
            self.scan = Some(Scan {
                wake,
                receiver,
                checking,
            });
        } else {
            self.next = Some(Instant::now() + RECHECK);
        }
    }

    pub(super) fn changes_for(&mut self, groups: &CgroupManager, thread: &str) -> Vec<ProcessChange> {
        self.collect_changes(|pid| groups.pid_belongs_to_thread(thread, pid, None, &[]))
    }

    fn collect_changes(&mut self, eligible: impl Fn(u32) -> bool) -> Vec<ProcessChange> {
        let mut changes = std::mem::take(&mut self.linked);
        if let Some(scan) = self.scan.take() {
            match scan.receiver.try_recv() {
                Ok((found, connection)) => {
                    self.connection = connection;
                    self.observe(scan, found, &mut changes, eligible);
                }
                Err(TryRecvError::Disconnected) => self.check(),
                Err(TryRecvError::Empty) => {
                    self.scan = Some(scan);
                    return changes;
                }
            }
        }
        self.running.retain(|call, job| {
            if matches!(job.source, Source::Checking) || !job.members.iter().any(|p| p.fd.has_exited()) {
                return true;
            }
            if job.needs_scan_on_exit() {
                if self.scan.is_none() {
                    self.next = Some(Instant::now());
                }
                return true;
            }
            changes.push(job.ended(call, false));
            false
        });
        changes
    }

    fn owners(&mut self, children: &[Child]) -> HashMap<ProcessId, Owner> {
        let mut owners = HashMap::new();
        let mut by_pid = HashMap::new();
        let reported = self.unrecorded_report.as_ref().map(|_| self.reported_roots());
        for child in children {
            let id = child.process.id;
            let parent = child.parent.and_then(|pid| by_pid.get(&pid));
            let known = reported.as_ref().is_some_and(|roots| roots.contains(&id));
            let owner = if let Some(&limit) = self.prompts_at_report.get(&id) {
                let prompt = self.prompts[..limit]
                    .iter()
                    .rev()
                    .find(|p| p.began <= id.started && (p.owner.is_some() || !known));
                if !known
                    && let Some(held) = &mut self.unrecorded_report
                    && let Some(prompt) = prompt
                    && (prompt.owner.is_none()
                        || held.members.contains(&id)
                        || parent.is_some_and(|key| held.members.contains(key)))
                {
                    held.members.insert(id);
                    None
                } else {
                    prompt.and_then(|prompt| prompt.owner.as_ref())
                }
            } else {
                self.candidates
                    .get(&id)
                    .or_else(|| parent.and_then(|key| owners.get(key)))
                    .or_else(|| {
                        let prompt = self
                            .prompts
                            .iter()
                            .rev()
                            .find(|p| p.began <= id.started && (p.owner.is_some() || !known))?;
                        if !known
                            && let Some(held) = &mut self.unrecorded_report
                            && (prompt.owner.is_none()
                                || held.members.contains(&id)
                                || parent.is_some_and(|key| held.members.contains(key)))
                        {
                            held.members.insert(id);
                            return None;
                        }
                        prompt.owner.as_ref()
                    })
            };
            if let Some(owner) = owner {
                owners.insert(id, owner.clone());
            }
            by_pid.insert(id.pid, id);
        }
        if let Some(held) = &mut self.unrecorded_report {
            held.members
                .retain(|id| by_pid.get(&id.pid) == Some(id) && !owners.contains_key(id));
        }
        self.prompts_at_report
            .retain(|id, _| !owners.contains_key(id) && sys::start_time(id.pid) == Some(id.started));
        self.command_roots
            .retain(|id, _| owners.contains_key(id) || sys::start_time(id.pid) == Some(id.started));
        owners
    }

    fn link_servers(
        &mut self,
        families: &Families<'_>,
        roots: &HashSet<ProcessId>,
        owners: &mut HashMap<ProcessId, Owner>,
        listed: &mut HashSet<ProcessId>,
        changes: &mut Vec<ProcessChange>,
    ) {
        if !listed.is_empty() {
            self.running.retain(|call, job| {
                if job.stop == Stop::None && job.covered_by(listed) {
                    changes.push(ProcessChange::listed_with(call.clone(), None));
                    return false;
                }
                true
            });
        }
        if roots.is_empty() {
            return;
        }
        let commands: Vec<_> = self
            .running
            .iter()
            .filter_map(|(call, job)| {
                let Source::Reported(id) = job.source else { return None };
                Some((id, call.clone(), job.owner.turn))
            })
            .collect();
        let mut verified = HashMap::new();
        for (root, call, turn) in commands {
            let Some(command) = self.running.get_mut(&call) else {
                continue;
            };
            let (active, branch) = command.reported_branch(root, families, roots, listed, &self.command_roots);
            if branch.is_empty() {
                continue;
            }
            verified.insert(root, (command.owner.clone(), active));
            let servers: Vec<_> = self
                .running
                .extract_if(|_, job| job.owner.turn == turn && job.covered_by(&branch))
                .collect();
            if let Some(command) = self.running.get_mut(&call) {
                for id in &branch {
                    self.command_roots.insert(*id, root);
                }
                for (name, server) in servers {
                    command.inherit_stop(server);
                    changes.push(ProcessChange::listed_with(name, Some(call.clone())));
                }
            }
        }
        for (id, root) in &self.command_roots {
            if let Some((owner, active)) = verified.get(root)
                && !self.pending_roots.contains_key(id)
            {
                if let Some(candidate) = owners.get_mut(id) {
                    candidate.clone_from(owner);
                }
                if *active {
                    listed.insert(*id);
                }
            }
        }
        self.running.retain(|call, job| {
            if !matches!(job.source, Source::Discovered(_)) {
                return true;
            }
            let previous = job.members.len();
            job.members.retain(|member| {
                self.pending_roots.contains_key(&member.id)
                    || self
                        .command_roots
                        .get(&member.id)
                        .and_then(|root| verified.get(root))
                        .is_none_or(|(owner, _)| {
                            job.selected.contains(&member.id) || job.stop != Stop::None && owner.turn == job.owner.turn
                        })
            });
            if job.members.len() < previous && job.members.iter().all(|member| member.fd.has_exited()) {
                changes.push(
                    if job.members.iter().any(|member| job.signalled.contains_key(&member.id)) {
                        job.ended(call, false)
                    } else {
                        ProcessChange::listed_with(call.clone(), None)
                    },
                );
                return false;
            }
            true
        });
    }

    fn stopping_members(&self, families: &Families<'_>, assigned: &HashSet<ProcessId>) -> HashMap<ProcessId, String> {
        let mut stopping = HashMap::new();
        if self.running.values().all(|job| job.stop == Stop::None) {
            return stopping;
        }
        for (call, job) in &self.running {
            if job.stop == Stop::None || matches!(job.source, Source::Checking) {
                continue;
            }
            let mut roots: Vec<_> = job.claimed_members(&self.command_roots).collect();
            if let Source::Reported(root) = job.source {
                let group = job.reported_group.as_ref().filter(|group| group.current());
                roots.extend(families.by_pid.values().filter_map(|child| {
                    let id = child.process.id;
                    if assigned.contains(&id) {
                        return None;
                    }
                    let belongs = match self.command_roots.get(&id) {
                        Some(command) => *command == root,
                        None => {
                            child.parent == Some(std::process::id()) && group.is_some_and(|group| group.matches(child))
                        }
                    };
                    belongs.then_some(id)
                }));
            }
            for id in families.branch(roots, assigned) {
                stopping.insert(id, call.clone());
            }
        }
        stopping
    }

    fn observe(
        &mut self,
        scan: Scan,
        mut children: Vec<Child>,
        changes: &mut Vec<ProcessChange>,
        eligible: impl Fn(u32) -> bool,
    ) {
        children.sort_unstable_by_key(|child| child.process.id);
        let mut owners = self.owners(&children);
        let mut pending = HashSet::new();
        let mut reported = HashSet::new();
        self.running.retain(|call, job| {
            if matches!(job.source, Source::Checking) {
                let id = job.members.first().map(|p| p.id);
                if !scan.checking.contains(call) {
                    pending.extend(id);
                    return true;
                }
                let Some(id) = id.filter(|id| owners.get(id).is_some_and(|owner| owner.turn == job.owner.turn)) else {
                    changes.push(job.ended(call, false));
                    return false;
                };
                job.source = Source::Reported(id);
            }
            if let Source::Reported(id) = job.source {
                reported.insert(id);
            }
            true
        });
        children.retain(|child| {
            let id = child.process.id;
            owners.contains_key(&id)
                && (!child.process.fd.has_exited()
                    || sys::start_time(id.pid).is_none_or(|started| started == id.started))
        });
        let mut listed = if self.terminals.is_empty() {
            HashSet::new()
        } else {
            let live = Families::from_children(children.iter().filter(|child| !child.process.fd.has_exited()));
            terminals::listed(&live, &mut owners, &self.terminals)
        };
        let mut families = Families::from_children(&children);
        let previous = std::mem::replace(&mut self.terminal_members, listed.clone());
        for (id, root) in self.pending_roots.drain() {
            if reported.contains(&root) && (owners.contains_key(&id) || sys::start_time(id.pid) == Some(id.started)) {
                self.command_roots.insert(id, root);
            }
        }
        families.follow_adoptions(&mut self.parents, &reported, &self.command_roots);
        reported.extend(&pending);
        for child in &children {
            let id = child.process.id;
            if !reported.contains(&id)
                && let Some(root) = self
                    .parents
                    .get(&id)
                    .and_then(|parent| self.command_roots.get(parent))
                    .copied()
            {
                self.command_roots.entry(id).or_insert(root);
            }
        }
        for &root in &pending {
            let group = families
                .by_pid
                .get(&root.pid)
                .filter(|child| child.process.id == root)
                .and_then(|child| ReportedGroup::from_leader(child));
            for id in families.command_branch(root, group.as_ref(), &reported, &listed, &self.command_roots) {
                self.pending_roots.insert(id, root);
            }
        }
        self.link_servers(&families, &reported, &mut owners, &mut listed, changes);
        pending.extend(self.pending_roots.keys());
        let mut assigned: HashSet<_> = self
            .running
            .values()
            .flat_map(|job| job.claimed_members(&self.command_roots))
            .collect();
        let stopping = self.stopping_members(&families, &assigned);
        assigned.extend(stopping.keys());
        children.retain(|child| {
            let id = child.process.id;
            !pending.contains(&id)
                && !child.process.fd.has_exited()
                && (stopping.contains_key(&id)
                    || reported.contains(&id)
                    || !child.sockets.is_empty()
                    || child.parent == Some(std::process::id()) && self.commands.contains(&owners[&id]))
        });
        self.running.retain(|call, job| {
            if matches!(job.source, Source::Checking) {
                return true;
            }
            let group = children
                .extract_if(.., |child| match stopping.get(&child.process.id) {
                    Some(target) => target == call,
                    None => {
                        job.can_claim(child.process.id, &self.command_roots)
                            && (job.members.iter().any(|p| p.id == child.process.id) || job.shares(child, &assigned))
                    }
                })
                .collect::<Vec<_>>();
            if group.is_empty() {
                if job.members.iter().any(|member| pending.contains(&member.id)) {
                    return true;
                }
                if job.stop != Stop::None
                    && let Some(stopping) = &mut job.reported_group
                    && !stopping.confirming
                {
                    stopping.confirming = true;
                    self.next = Some(Instant::now());
                    return true;
                }
                let owned = job.members.iter().any(|p| owners.contains_key(&p.id));
                changes.push(job.ended(call, owned));
                return false;
            }
            let mut deferred = Vec::new();
            if !pending.is_empty() && job.stop != Stop::None && matches!(job.source, Source::Discovered(_)) {
                deferred.extend(job.members.extract_if(.., |member| pending.contains(&member.id)));
            }
            if let Some(title) = job.update(group, &mut children, &mut owners, &self.command_roots, &assigned) {
                changes.push(ProcessChange::began(call.clone(), &job.owner, title));
            }
            job.signal(&eligible);
            job.members.extend(deferred);
            true
        });
        children.retain(|child| !listed.contains(&child.process.id));
        self.confirming_survivors = children.iter().any(|child| previous.contains(&child.process.id));
        children.retain(|child| !previous.contains(&child.process.id));
        children.reverse();
        while let Some(first) = children.pop() {
            let Some(owner) = owners.get(&first.process.id).cloned() else {
                continue;
            };
            let mut job = Running {
                owner,
                source: Source::Discovered(String::new()),
                members: Vec::new(),
                sockets: HashMap::new(),
                stop: Stop::None,
                selected: HashSet::new(),
                signalled: HashMap::new(),
                reported_group: None,
            };
            let call = format!("process-{}", sys::random_hex(12));
            if let Some(title) = job.update(vec![first], &mut children, &mut owners, &self.command_roots, &assigned) {
                changes.push(ProcessChange::began(call.clone(), &job.owner, title));
            }
            self.running.insert(call, job);
        }
        self.candidates = owners;
        if !self.candidates.is_empty() && self.next.is_none() {
            self.next = Some(Instant::now() + RECHECK);
        }
    }
}

impl Running {
    fn reported_branch(
        &mut self,
        root: ProcessId,
        families: &Families<'_>,
        roots: &HashSet<ProcessId>,
        listed: &HashSet<ProcessId>,
        commands: &CommandRoots,
    ) -> (bool, HashSet<ProcessId>) {
        let leader = families.by_pid.get(&root.pid).filter(|child| child.process.id == root);
        if let Some(group) = leader.and_then(|child| ReportedGroup::from_leader(child)) {
            self.reported_group = Some(group);
        }
        let active = leader.is_some_and(|child| !child.process.fd.has_exited());
        let group = self.reported_group.as_ref().filter(|_| {
            active
                || self
                    .members
                    .iter()
                    .any(|member| member.id == root && member.fd.has_exited())
        });
        (active, families.command_branch(root, group, roots, listed, commands))
    }

    fn covered_by(&self, ids: &HashSet<ProcessId>) -> bool {
        matches!(self.source, Source::Discovered(_))
            && self.members.iter().any(|member| ids.contains(&member.id))
            && self
                .members
                .iter()
                .all(|member| ids.contains(&member.id) || member.fd.has_exited())
    }

    fn inherit_stop(&mut self, server: Self) {
        self.stop = self.stop.max(server.stop);
        self.selected.extend(server.selected);
        for (id, stage) in server.signalled {
            self.signalled
                .entry(id)
                .and_modify(|sent| *sent = (*sent).max(stage))
                .or_insert(stage);
        }
    }

    fn claimed_members<'a>(&'a self, roots: &'a CommandRoots) -> impl Iterator<Item = ProcessId> + 'a {
        self.members
            .iter()
            .map(|member| member.id)
            .filter(move |id| !matches!(self.source, Source::Reported(_)) || self.can_claim(*id, roots))
    }

    fn can_claim(&self, id: ProcessId, roots: &CommandRoots) -> bool {
        match (roots.get(&id), &self.source) {
            (Some(command), Source::Reported(root)) => command == root,
            (Some(command), Source::Discovered(_)) => self
                .members
                .iter()
                .any(|member| member.id == id || roots.get(&member.id) == Some(command)),
            _ => true,
        }
    }

    fn shares(&self, child: &Child, assigned: &HashSet<ProcessId>) -> bool {
        !assigned.contains(&child.process.id) && child.sockets.keys().any(|key| self.sockets.contains_key(key))
    }

    fn update(
        &mut self,
        mut group: Vec<Child>,
        others: &mut Vec<Child>,
        owners: &mut HashMap<ProcessId, Owner>,
        roots: &CommandRoots,
        assigned: &HashSet<ProcessId>,
    ) -> Option<String> {
        if let Some(group) = &mut self.reported_group {
            group.confirming = false;
        }
        self.sockets.clear();
        self.members.clear();
        let name = group.first_mut().and_then(|child| child.name.take());
        while !group.is_empty() {
            for child in group.drain(..) {
                if let Some(owner) = owners.get_mut(&child.process.id)
                    && owner.turn == self.owner.turn
                    && !roots.contains_key(&child.process.id)
                {
                    owner.helper.clone_from(&self.owner.helper);
                }
                self.sockets.extend(child.sockets);
                self.members.push(child.process);
            }
            group.extend(others.extract_if(.., |child| {
                self.shares(child, assigned) && self.can_claim(child.process.id, roots)
            }));
        }
        self.members.sort_unstable_by_key(|p| p.id);
        let Source::Discovered(title) = &mut self.source else {
            return None;
        };
        let next = match self.sockets.values().min() {
            Some(Listener::Tcp(port)) => format!("Server on port {port}"),
            Some(Listener::Local) => "Server on a local socket".into(),
            None => name
                .filter(|name| {
                    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
                })
                .unwrap_or_else(|| "Background command".to_owned()),
        };
        if *title == next {
            return None;
        }
        title.clone_from(&next);
        Some(next)
    }
}

impl ProcessChange {
    fn listed_with(call: String, command: Option<String>) -> Self {
        Self {
            call,
            start: None,
            state: ActState::Done,
            detail: Some("Listed with the command that started it.".into()),
            tracked_by: command,
        }
    }

    fn began(call: String, owner: &Owner, title: String) -> Self {
        Self {
            call,
            start: Some((owner.clone(), title)),
            state: ActState::Background,
            detail: None,
            tracked_by: None,
        }
    }
}

impl Running {
    fn needs_scan_on_exit(&self) -> bool {
        self.reported_group.is_some() || self.members.len() > 1 || !self.sockets.is_empty()
    }

    fn signal(&mut self, eligible: impl Fn(u32) -> bool) {
        if matches!(self.source, Source::Checking) || self.stop == Stop::None {
            return;
        }
        for member in self.members.iter().rev() {
            if self.signalled.get(&member.id).is_none_or(|stage| *stage < self.stop)
                && eligible(member.id.pid)
                && member.fd.terminate(self.stop == Stop::Force).is_ok()
            {
                self.signalled.insert(member.id, self.stop);
            }
        }
    }

    fn stop_confirmed(&self) -> bool {
        let mut prior = self.selected.clone();
        prior.extend(self.signalled.keys().copied());
        if let Source::Reported(root) = self.source {
            prior.insert(root);
        }
        for member in &self.members {
            if !member.fd.has_exited() {
                return false;
            }
            prior.remove(&member.id);
        }
        prior
            .into_iter()
            .all(|id| sys::identity_ended(id.pid, id.started) || PidFd::open(id.pid).is_ok_and(|fd| fd.has_exited()))
    }

    fn ended(&self, call: &str, owned: bool) -> ProcessChange {
        let fd = self.members.first().map(|member| &member.fd);
        let status = fd
            .filter(|fd| !matches!(self.source, Source::Checking) && fd.has_exited())
            .and_then(PidFd::read_exit_status);
        let (state, detail) = if !self.signalled.is_empty() && fd.is_some() && !matches!(self.source, Source::Checking)
        {
            if self.stop_confirmed() {
                (ActState::Stopped, "Stopped.".into())
            } else {
                (
                    ActState::Failed,
                    "Lever couldn’t confirm that the command stopped.".into(),
                )
            }
        } else if let Some(ProcessExitStatus {
            exit_code: Some(code), ..
        }) = status
        {
            (
                if code == 0 { ActState::Done } else { ActState::Failed },
                format!("Ended with exit code {code}."),
            )
        } else if let Some(ProcessExitStatus {
            signal: Some(signal), ..
        }) = status
        {
            (ActState::Failed, format!("Ended by signal {signal}."))
        } else if !self.sockets.is_empty() && owned {
            (ActState::Done, "The server stopped listening.".into())
        } else {
            (ActState::Failed, "Lever couldn’t check how the command ended.".into())
        };
        ProcessChange {
            call: call.into(),
            start: None,
            state,
            detail: Some(detail),
            tracked_by: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Processes {
        fn changes(&mut self) -> Vec<ProcessChange> {
            self.collect_changes(|_| true)
        }
    }

    fn checking(processes: &mut Processes) -> mpsc::Sender<(Vec<Child>, Option<Connections>)> {
        let (sender, receiver) = mpsc::channel();
        processes.scan = Some(Scan {
            wake: WakePipe::new().unwrap(),
            receiver,
            checking: processes.running.keys().cloned().collect(),
        });
        sender
    }

    fn checked(processes: &mut Processes, found: Vec<Child>) {
        checking(processes).send((found, None)).ok().unwrap();
    }

    fn wait_for_exit(fd: &PidFd) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while !fd.has_exited() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn an_exit_during_ownership_verification_keeps_the_verified_exit_code() {
        use std::process::{Command, Stdio};

        for ready in [true, false] {
            for code in [0, 7] {
                let mut processes = Processes::default();
                processes.begin(1);
                let mut command = Command::new("sh")
                    .args(["-c", &format!("read line; exit {code}")])
                    .stdin(Stdio::piped())
                    .spawn()
                    .unwrap();
                let pid = command.id();
                processes.reported("job".into(), pid, Owner { turn: 1, helper: None });
                let sender = checking(&mut processes);
                let found = children(vec![pid], &[]);
                drop(command.stdin.take());
                wait_for_exit(&found[0].process.fd);
                if !ready {
                    assert!(processes.changes().is_empty());
                }
                sender.send((found, None)).ok().unwrap();
                let changes = processes.changes();
                assert_eq!(command.wait().unwrap().code(), Some(code));
                assert_eq!(changes.len(), 1);
                assert_eq!(changes[0].detail, Some(format!("Ended with exit code {code}.")));
                assert_eq!(
                    changes[0].state,
                    if code == 0 { ActState::Done } else { ActState::Failed }
                );
                assert!(processes.changes().is_empty());
            }
        }
    }

    #[test]
    fn a_command_event_can_qualify_an_orphan_seen_by_an_earlier_scan() {
        use std::process::{Command, Stdio};

        let mut processes = Processes::default();
        processes.begin(1);
        let mut job = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
        let pid = job.id();
        checked(&mut processes, children(vec![pid], &[]));
        assert!(processes.changes().is_empty());
        processes.command(1, Some("helper"));
        processes.begin(2);
        checked(&mut processes, children(vec![pid], &[]));
        let changes = processes.changes();
        drop(job.stdin.take());
        assert!(job.wait().unwrap().success());
        assert_eq!(changes.len(), 1);
        let owner = &changes[0].start.as_ref().unwrap().0;
        assert_eq!(owner.turn, 1);
        assert_eq!(owner.helper.as_deref(), Some("helper"));
    }

    #[test]
    fn a_missing_terminal_result_cannot_hide_a_listener_after_the_turn_ends() {
        let mut jobs = Processes::default();
        jobs.begin(1);
        jobs.command(1, None);
        jobs.terminal(101, 1, None, "background", "serve a");
        jobs.terminal(101, 1, None, "unfinished", "serve b");
        jobs.command(1, Some("helper"));
        jobs.terminal(101, 1, Some("helper"), "parallel", "serve c");
        jobs.finish_foreground(1, None, &["background".into()]);
        assert!(jobs.terminals.contains_key("background"));
        assert!(jobs.terminals.contains_key("parallel"));
        assert!(!jobs.terminals.contains_key("unfinished"));
        jobs.terminal_ended("background", 1);
        jobs.finish_foreground(1, Some("helper"), &[]);
        assert!(jobs.terminals.is_empty());
    }

    #[test]
    fn a_late_process_report_keeps_the_running_command_and_its_stop() {
        use std::process::{Command, Stdio};

        for stopped in [true, false] {
            for in_flight in [true, false] {
                let mut processes = Processes::default();
                processes.begin(1);
                processes.command(1, None);
                let mut server = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
                let pid = server.id();
                let listener = || {
                    let mut found = children(vec![pid], &[]);
                    found[0].sockets.insert(1, Listener::Tcp(8080));
                    found
                };
                checked(&mut processes, listener());
                let began = processes.changes();
                let discovered = &began[0].call;
                if stopped {
                    assert!(processes.stop(discovered));
                }
                let pending = in_flight.then(|| checking(&mut processes));
                processes.reported("command".into(), pid, Owner { turn: 1, helper: None });
                let scan = pending.unwrap_or_else(|| checking(&mut processes));
                scan.send((listener(), None)).ok().unwrap();
                let changes = processes.changes();
                assert!(
                    changes.iter().all(|change| change.call != "command"),
                    "the live command ended early"
                );
                assert!(processes.running.contains_key("command"));
                assert_eq!(processes.running.len(), 1);
                let job = &processes.running["command"];
                assert_eq!(job.stop == Stop::Asked, stopped, "the command lost its Stop");
                assert_eq!(changes.len(), 1);
                assert_eq!(&changes[0].call, discovered);
                assert_eq!(changes[0].state, ActState::Done);
                assert_eq!(changes[0].tracked_by.as_deref(), Some("command"));
                if !stopped {
                    drop(server.stdin.take());
                }
                wait_for_exit(&job.members[0].fd);
                checked(&mut processes, Vec::new());
                let ended = processes.changes();
                assert_eq!(server.wait().unwrap().success(), !stopped);
                assert_eq!(ended.len(), 1);
                assert_eq!(ended[0].call, "command");
                assert_eq!(ended[0].state, if stopped { ActState::Stopped } else { ActState::Done });
                assert_eq!(
                    ended[0].detail.as_deref(),
                    Some(if stopped { "Stopped." } else { "Ended with exit code 0." })
                );
            }
        }
    }

    #[test]
    fn a_scan_in_flight_cannot_attach_a_later_turns_server_to_an_earlier_one() {
        use std::process::{Command, Stdio};

        let mut server = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
        let pid = server.id();
        let started = sys::start_time(pid).unwrap();
        for (second, owner) in [(started + 1, 1), (started, 2), (started - 1, 2)] {
            let mut processes = Processes::default();
            processes.begin(1);
            processes.prompts.last_mut().unwrap().began = started - 2;
            let scan = Scan {
                wake: WakePipe::new().unwrap(),
                receiver: mpsc::channel().1,
                checking: HashSet::new(),
            };
            processes.begin(2);
            processes.prompts.last_mut().unwrap().began = second;
            let mut found = children(vec![pid], &[]);
            found[0].sockets.insert(1, Listener::Local);
            let mut changes = Vec::new();
            processes.observe(scan, found, &mut changes, |_| true);
            assert_eq!(changes.len(), 1);
            assert_eq!(changes[0].start.as_ref().unwrap().0.turn, owner);
        }
        drop(server.stdin.take());
        assert!(server.wait().unwrap().success());
    }

    #[test]
    fn an_adopted_job_keeps_its_act_and_its_turn_while_workers_share_a_late_listener() {
        use std::io::{BufRead, BufReader, Write};
        use std::process::{Command, Stdio};

        let mut processes = Processes::default();
        processes.begin(1);
        processes.command(1, None);
        let mut leader = Command::new("cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(leader.stdin.as_mut().unwrap(), "ready").unwrap();
        let mut lines = BufReader::new(leader.stdout.take().unwrap()).lines();
        assert_eq!(lines.next().unwrap().unwrap(), "ready");
        let pid = leader.id();
        let one = || children(vec![pid], &[]);
        checked(&mut processes, one());
        let began = processes.changes();
        assert_eq!(began.len(), 1);
        let call = &began[0].call;
        processes.begin(2);
        let mut worker = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
        let mut group = children(vec![pid, worker.id()], &[]);
        group[1].parent = Some(pid);
        for child in &mut group {
            child.sockets.insert(1, Listener::Tcp(8080));
        }
        checked(&mut processes, group);
        let bound = processes.changes();
        assert_eq!(bound.len(), 1);
        assert_eq!(&bound[0].call, call);
        assert_eq!(
            bound[0].start,
            Some((Owner { turn: 1, helper: None }, "Server on port 8080".into()))
        );
        assert_eq!(processes.running[call].members.len(), 2);
        assert_eq!(processes.running.len(), 1);
        drop(worker.stdin.take());
        assert!(worker.wait().unwrap().success());
        checked(&mut processes, one());
        let closed = processes.changes();
        assert_eq!(closed.len(), 1);
        assert_eq!(&closed[0].call, call);
        assert_eq!(closed[0].start, began[0].start);
        assert_eq!(closed[0].state, ActState::Background);
        drop(leader.stdin.take());
        wait_for_exit(&processes.running[call].members[0].fd);
        let ended = processes.changes();
        assert!(leader.wait().unwrap().success());
        assert_eq!(ended.len(), 1);
        assert_eq!(&ended[0].call, call);
        assert_eq!(ended[0].state, ActState::Done);
        assert_eq!(ended[0].detail.as_deref(), Some("Ended with exit code 0."));
    }

    #[test]
    fn a_lazy_shared_server_needs_no_rechecks_but_a_reported_command_below_it_is_tracked() {
        use crowbar_protocol::lever::ProcessRole;
        use std::io::{BufRead, BufReader};
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};

        if !private_process_group_test() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("mcp-server"),
            r#"sh -c 'cat <&3 & worker=$!; echo "$$ $worker"; wait "$worker"' 3<&0
exit $?"#,
        )
        .unwrap();
        let mut processes = Processes::default();
        processes.begin(1);
        let mut adapter = Command::new("sh")
            .arg0("/bin/crowbar-lever")
            .arg("mcp-server")
            .current_dir(dir.path())
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut ready = String::new();
        BufReader::new(adapter.stdout.take().unwrap())
            .read_line(&mut ready)
            .unwrap();
        let (server, worker) = ready.trim().split_once(' ').unwrap();
        let worker = worker.parse().unwrap();
        let pids = vec![worker, server.parse().unwrap(), adapter.id()];
        let scan = |jobs: &Processes| scan::children(pids.clone(), &[], &jobs.reported_roots());
        assert!(!processes.could_own(pids.clone(), &[]));
        let found = scan(&processes);
        checked(&mut processes, found);
        assert!(processes.changes().is_empty());
        assert!(!processes.has_children());
        assert!(processes.wait(Instant::now()).is_none());

        processes.reported(
            "build".into(),
            worker,
            Owner {
                turn: 1,
                helper: Some("index".into()),
            },
        );
        let found = scan(&processes);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].process.id.pid, worker);
        checked(&mut processes, found);
        assert!(processes.changes().is_empty());
        assert!(matches!(processes.running["build"].source, Source::Reported(_)));
        let mut groups = CgroupManager::disabled();
        groups.record_fallback_process("book", adapter.id(), sys::start_time(adapter.id()).unwrap());
        let activity = activity_for(groups, &processes);
        drop(adapter.stdin.take());
        assert!(adapter.wait().unwrap().success());
        assert_eq!(activity.len(), 3);
        for process in activity {
            if process.pid == worker {
                assert_eq!(process.role, ProcessRole::Command);
                assert_eq!(process.turn, Some(1));
                assert_eq!(process.helper.as_deref(), Some("index"));
            } else {
                assert_eq!(process.role, ProcessRole::McpServer);
                assert!(process.turn.is_none() && process.helper.is_none());
            }
        }
    }

    fn activity_for(groups: CgroupManager, processes: &Processes) -> Vec<crowbar_protocol::lever::ActivityProcess> {
        use crate::cgroup::{Inspection, ProcessOwners};
        use crowbar_protocol::lever::ActivityThread;

        let mut rows: [ActivityThread; 1] = [serde_json::from_value(serde_json::json!({
            "thread":"book","title":"Book","working":false,"waiting":false,"outcome":"done",
            "queued":false,"requests":[],"helpers":[],"waits":0,"assignments":0,"processes":[]
        }))
        .unwrap()];
        let book = ProcessOwners {
            commands: processes.command_owners(),
            ..Default::default()
        };
        let owners = HashMap::from([("book".into(), book)]);
        Inspection { groups, owners }.measure(&mut rows);
        let [row] = rows;
        row.processes
    }

    #[test]
    fn machine_activity_follows_an_adopted_worker_to_its_private_session() {
        use std::io::{BufRead, BufReader};
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};

        if !private_process_group_test() {
            return;
        }
        sys::become_subreaper().unwrap();
        let script = r#"import os, sys
if os.fork():
    os.wait()
else:
    os.setsid()
    if os.fork():
        os.wait()
    elif os.fork():
        os._exit(0)
    else:
        os.setpgid(0, 0)
        print(os.getpid(), flush=True)
    sys.stdin.read()
"#;
        let mut harness = Command::new("python3")
            .args(["-c", script])
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(harness.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let worker = line.trim().parse().unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let leader = loop {
            let (parent, _, session) = sys::parent_group_session(worker).unwrap();
            if parent == std::process::id() {
                break session;
            }
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        };
        let mut groups = CgroupManager::disabled();
        groups.record_fallback_process("book", harness.id(), sys::start_time(harness.id()).unwrap());
        assert!(groups.thread_child_pids("book", None, &[]).contains(&worker));
        let processes = Processes::default();
        let activity = activity_for(groups.clone(), &processes);
        let mut conflict = groups.clone();
        conflict.record_fallback_process("trip", leader, sys::start_time(leader).unwrap());
        let foreign_leader = activity_for(conflict, &processes);
        groups.record_fallback_process("trip", worker, sys::start_time(worker).unwrap());
        let foreign_worker = activity_for(groups, &processes);
        drop(harness.stdin.take());
        assert!(harness.wait().unwrap().success());
        let matches: Vec<_> = activity.iter().filter(|p| p.pid == worker).collect();
        assert_eq!(matches.len(), 1);
        assert!(matches[0].cpu_ms.is_some() && matches[0].resident_bytes.is_some());
        assert!(foreign_leader.iter().chain(&foreign_worker).all(|p| p.pid != worker));
    }

    #[test]
    fn an_idle_deadline_checks_a_late_listener_once_and_stop_can_end_each_stage() {
        use std::process::{Command, Stdio};

        let mut processes = Processes::default();
        processes.begin(1);
        processes.check();
        assert!(!processes.stop_group(false, false, false));
        assert!(processes.stop_group(false, false, true));
        let mut job = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
        let scan = checking(&mut processes);
        processes.next = None;
        assert!(!processes.stop_group(false, false, false));
        assert!(processes.stop_group(false, false, true));
        scan.send((children(vec![job.id()], &[]), None)).ok().unwrap();
        assert!(processes.changes().is_empty());
        assert!(processes.stop_group(false, false, false));
        let since = Instant::now();
        assert!(processes.check_before_idle(since));
        assert_eq!(processes.wait(Instant::now()), Some(Duration::ZERO));
        assert!(!processes.check_before_idle(since));
        drop(job.stdin.take());
        assert!(job.wait().unwrap().success());
    }

    #[test]
    fn a_recovered_reports_process_is_not_claimed_by_the_previous_helper() {
        use std::process::{Command, Stdio};

        let mut processes = Processes::default();
        processes.begin(1);
        processes.command(1, Some("earlier"));
        processes.await_report();
        let mut child = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
        let pid = child.id();
        let report = ReportedProcess::from(pid);
        checked(&mut processes, children(vec![pid], &[]));
        assert!(processes.changes().is_empty());
        processes.track_report(2, true);
        processes.reported("check".into(), report, Owner { turn: 2, helper: None });
        assert!(processes.stop("check"));
        checked(&mut processes, children(vec![pid], &[]));
        let mut changes = processes.changes();
        if let Some(job) = processes.running.get("check") {
            wait_for_exit(&job.members[0].fd);
        }
        let exit = child.wait().unwrap();
        checked(&mut processes, Vec::new());
        changes.extend(processes.changes());
        assert!(!exit.success());
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].state, ActState::Stopped);
    }

    #[test]
    fn a_recovered_report_process_uses_its_owned_command_prompt_after_an_independent_command() {
        let mut processes = Processes::default();
        processes.begin(1);
        let opening = processes.await_report();
        let started = sys::boot_ticks() + 2;
        for prompt in &mut processes.prompts {
            prompt.began = started - 1;
        }
        processes.track_report(2, true);
        processes.command(1, Some("independent"));
        processes.note_report(ProcessId { started, pid: 1 }, Some(opening));
        assert_eq!(processes.prompts_at_report[&ProcessId { started, pid: 1 }], 2);
    }

    #[test]
    fn a_report_limit_overrides_a_stale_scan_candidate() {
        use std::process::{Command, Stdio};

        let mut processes = Processes::default();
        processes.begin(1);
        processes.begin(2);
        let mut child = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
        let id = ProcessId {
            started: sys::start_time(child.id()).unwrap(),
            pid: child.id(),
        };
        for prompt in &mut processes.prompts {
            prompt.began = id.started;
        }
        processes.prompts_at_report.insert(id, processes.prompts.len());
        processes.candidates.insert(
            id,
            Owner {
                turn: 1,
                helper: Some("stale".into()),
            },
        );
        let owners = processes.owners(&children(vec![id.pid], &[]));
        assert_eq!(owners.get(&id), Some(&Owner { turn: 2, helper: None }));
        drop(child.stdin.take());
        assert!(child.wait().unwrap().success());
    }

    #[test]
    fn a_helpers_process_scanned_before_report_recovery_keeps_its_owner() {
        independent_command_during_report(PidArrival::BeforeScan, OtherWork::None);
    }

    #[test]
    fn a_helpers_process_first_scanned_after_report_recovery_keeps_its_owner() {
        independent_command_during_report(PidArrival::BeforeRecovery, OtherWork::None);
    }

    #[test]
    fn a_helpers_process_reported_after_a_report_command_opens_keeps_its_owner() {
        for timing in [PidArrival::BeforeScan, PidArrival::BeforeRecovery] {
            independent_command_during_report(timing, OtherWork::Opening);
        }
    }

    #[test]
    fn a_helpers_process_reported_after_an_ineligible_later_prompt_keeps_its_owner() {
        for timing in [PidArrival::BeforeScan, PidArrival::BeforeRecovery] {
            independent_command_during_report(timing, OtherWork::OpeningAndLaterPrompt);
        }
    }

    #[test]
    fn a_helpers_process_first_reported_after_recovery_keeps_its_owner() {
        independent_command_during_report(PidArrival::AfterRecovery, OtherWork::Opening);
    }

    enum PidArrival {
        BeforeScan,
        BeforeRecovery,
        AfterRecovery,
    }

    enum OtherWork {
        None,
        Opening,
        OpeningAndLaterPrompt,
    }

    fn independent_command_during_report(timing: PidArrival, other: OtherWork) {
        use std::process::{Command, Stdio};

        for (already_running, same_tick) in [(false, false), (false, true), (true, false), (true, true)] {
            let mut processes = Processes::default();
            processes.begin(1);
            if already_running {
                processes.command(1, Some("independent"));
            }
            processes.await_report();
            processes.command(1, Some("independent"));
            let mut child = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
            let pid = child.id();
            let started = sys::start_time(pid).unwrap();
            processes.prompts.first_mut().unwrap().began = started - 2;
            processes.prompts[1].began = started - u64::from(!same_tick);
            processes.prompts.last_mut().unwrap().began = started;
            if !matches!(other, OtherWork::None) {
                processes.await_report();
                processes.start_last_prompt_at_for_test(started);
                if matches!(other, OtherWork::OpeningAndLaterPrompt) {
                    processes.command(1, Some("later"));
                    processes.start_last_prompt_at_for_test(started + 1);
                }
            }
            let owner = Owner {
                turn: 1,
                helper: Some("independent".into()),
            };
            if matches!(timing, PidArrival::AfterRecovery) {
                processes.track_report(2, true);
            }
            processes.reported("independent".into(), pid, owner.clone());
            if matches!(timing, PidArrival::BeforeScan) {
                checked(&mut processes, children(vec![pid], &[]));
                assert!(processes.changes().is_empty());
            }
            if !matches!(timing, PidArrival::AfterRecovery) {
                processes.track_report(2, true);
            }
            checked(&mut processes, children(vec![pid], &[]));
            let changes = processes.changes();
            let alive = child.try_wait().unwrap().is_none();
            assert!(child.wait().unwrap().success());
            assert!(alive);
            assert!(
                changes.is_empty(),
                "already running {already_running}, same tick {same_tick}"
            );
            assert_eq!(processes.running["independent"].owner, owner);
        }
    }

    #[test]
    fn an_independent_helpers_server_stays_visible_while_a_report_waits_to_be_saved() {
        use std::process::{Command, Stdio};

        for scan_first in [true, false] {
            let mut processes = Processes::default();
            processes.begin(1);
            processes.await_report();
            processes.command(1, Some("independent"));
            let mut server = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
            let pid = server.id();
            let started = sys::start_time(pid).unwrap();
            let scan = || {
                let mut found = children(vec![pid], &[]);
                found[0].sockets.insert(1, Listener::Tcp(8080));
                found
            };
            let owner = (1, Some("independent".into()));
            if scan_first {
                checked(&mut processes, scan());
                let changes = processes.changes();
                assert_eq!(changes.len(), 1);
                assert_eq!(processes.command_owners().get(&(pid, started)), Some(&owner));
            }
            processes.track_report(2, true);
            checked(&mut processes, scan());
            let changes = processes.changes();
            assert!(server.wait().unwrap().success());
            assert_eq!(changes.len(), usize::from(!scan_first));
            assert_eq!(processes.command_owners().get(&(pid, started)), Some(&owner));
        }
    }

    #[test]
    fn a_helpers_process_precedes_a_report_command_starting_in_the_same_tick() {
        helper_before_report_command(true);
    }

    #[test]
    fn forgetting_a_report_keeps_the_order_of_a_helpers_process_and_the_next_turn() {
        helper_before_report_command(false);
    }

    fn helper_before_report_command(recovered: bool) {
        use std::process::{Command, Stdio};

        let mut processes = Processes::default();
        processes.begin(1);
        processes.await_report();
        processes.command(1, Some("independent"));
        let mut child = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
        let pid = child.id();
        let started = sys::start_time(pid).unwrap();
        let owner = Owner {
            turn: 1,
            helper: Some("independent".into()),
        };
        processes.reported("helper".into(), pid, owner.clone());
        processes.await_report();
        if recovered {
            processes.start_last_prompt_at_for_test(started);
            processes.track_report(2, true);
        } else {
            processes.begin(2);
            processes.start_last_prompt_at_for_test(started);
        }
        checked(&mut processes, children(vec![pid], &[]));
        let changes = processes.changes();
        assert!(child.wait().unwrap().success());
        assert!(changes.is_empty());
        assert_eq!(processes.command_owners()[&(pid, started)], (owner.turn, owner.helper));
    }

    #[test]
    fn a_reported_process_cannot_belong_to_a_turn_that_starts_later_in_the_same_tick() {
        use std::process::{Command, Stdio};

        for earlier in [false, true] {
            let mut processes = Processes::default();
            if earlier {
                processes.begin(1);
            }
            let mut child = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
            let pid = child.id();
            processes.reported("wrong".into(), pid, Owner { turn: 2, helper: None });
            processes.begin(2);
            processes.start_last_prompt_at_for_test(sys::start_time(pid).unwrap());
            assert!(processes.stop("wrong"));
            checked(&mut processes, children(vec![pid], &[]));
            let changes = processes.changes();
            assert!(child.wait().unwrap().success());
            assert_eq!(changes.len(), 1);
            assert_eq!(changes[0].state, ActState::Failed);
        }
    }

    #[test]
    fn a_held_reports_server_inherits_its_shells_turn_across_an_independent_command() {
        use std::io::{BufRead, BufReader, Write};
        use std::process::{Command, Stdio};

        for scan_first in [false, true] {
            let mut processes = Processes::default();
            processes.begin(1);
            processes.await_report();
            let mut shell = Command::new("sh")
                .args(["-c", "exec 3<&0; read start; cat <&3 & echo $!; wait"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let pid = shell.id();
            let began = sys::start_time(pid).unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            while sys::boot_ticks() <= began {
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(1));
            }
            processes.command(1, Some("independent"));
            writeln!(shell.stdin.as_mut().unwrap(), "start").unwrap();
            let mut line = String::new();
            BufReader::new(shell.stdout.take().unwrap())
                .read_line(&mut line)
                .unwrap();
            let server = line.trim().parse().unwrap();
            let started = sys::start_time(server).unwrap();
            let scan = || {
                let mut found = children(vec![pid, server], &[]);
                let listener = found.iter_mut().find(|child| child.process.id.pid == server).unwrap();
                assert_eq!(listener.parent, Some(pid));
                listener.sockets.insert(1, Listener::Local);
                found
            };
            if scan_first {
                checked(&mut processes, scan());
                processes.changes();
            }
            let before = processes.command_owners();
            processes.track_report(2, true);
            checked(&mut processes, scan());
            processes.changes();
            let after = processes.command_owners();
            assert!(shell.wait().unwrap().success());
            assert_eq!(before.get(&(server, started)), None);
            assert_eq!(after.get(&(server, started)), Some(&(2, None)));
        }
    }

    #[test]
    fn a_later_report_command_cannot_claim_an_independent_helpers_earlier_server() {
        use std::process::{Command, Stdio};

        let mut processes = Processes::default();
        processes.begin(1);
        processes.await_report();
        processes.command(1, Some("independent"));
        let mut server = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
        let pid = server.id();
        let started = sys::start_time(pid).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while sys::boot_ticks() <= started {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        processes.await_report();
        let mut later = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
        let other = later.id();
        let other_started = sys::start_time(other).unwrap();
        let scan = || {
            let mut found = children(vec![pid, other], &[]);
            for child in &mut found {
                child.sockets.insert(u64::from(child.process.id.pid), Listener::Local);
            }
            found
        };
        checked(&mut processes, scan());
        let initial = processes.changes();
        let before = processes.command_owners();
        processes.track_report(2, true);
        checked(&mut processes, scan());
        let recovered = processes.changes();
        let after = processes.command_owners();
        assert!(server.wait().unwrap().success());
        assert!(later.wait().unwrap().success());
        assert_eq!(initial.len(), 1);
        assert_eq!(recovered.len(), 1);
        let helper = (1, Some("independent".into()));
        assert_eq!(before.get(&(pid, started)), Some(&helper));
        assert!(!before.contains_key(&(other, other_started)));
        assert_eq!(after.get(&(pid, started)), Some(&helper));
        assert_eq!(after.get(&(other, other_started)), Some(&(2, None)));
    }

    #[test]
    fn a_recovered_opening_cannot_take_a_process_started_after_a_later_independent_command() {
        use std::process::{Command, Stdio};

        let mut processes = Processes::default();
        processes.begin(1);
        processes.await_report();
        processes.command(1, Some("independent"));
        let opening = processes.await_report();
        processes.track_report(2, true);
        processes.command(1, Some("independent"));
        let mut child = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
        let pid = child.id();
        let started = sys::start_time(pid).unwrap();
        for (index, prompt) in processes.prompts.iter_mut().rev().enumerate() {
            prompt.began = started - index as u64;
        }
        let report = ReportedProcess::new(pid, Some(opening));
        processes.reported("check".into(), report, Owner { turn: 2, helper: None });
        assert!(processes.stop("check"));
        checked(&mut processes, children(vec![pid], &[]));
        let changes = processes.changes();
        assert!(child.wait().unwrap().success());
        assert!(
            changes
                .iter()
                .any(|change| change.call == "check" && change.state == ActState::Failed)
        );
    }

    #[test]
    fn a_pid_reported_by_the_wrong_turn_never_receives_a_signal() {
        use std::process::{Command, Stdio};

        let mut other = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
        let pid = other.id();
        let started = sys::start_time(pid).unwrap();
        let mut processes = Processes::default();
        processes.begin(1);
        processes.prompts.last_mut().unwrap().began = started;
        processes.begin(2);
        processes.prompts.last_mut().unwrap().began = started + 1;
        processes.reported("wrong".into(), pid, Owner { turn: 2, helper: None });
        assert!(processes.stop("wrong"));
        assert!(processes.force("wrong"));
        checked(&mut processes, children(vec![pid], &[]));
        let changes = processes.changes();
        drop(other.stdin.take());
        assert!(other.wait().unwrap().success());
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].state, ActState::Failed);
        assert_eq!(
            changes[0].detail.as_deref(),
            Some("Lever couldn’t check how the command ended.")
        );
    }

    #[test]
    fn scoped_stop_never_signals_an_unrelated_or_pre_existing_process() {
        use std::process::{Command, Stdio};

        for member in [false, true] {
            let mut other = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
            let pid = other.id();
            let mut processes = Processes::default();
            processes.begin(1);
            processes.prompts.last_mut().unwrap().began = sys::start_time(pid).unwrap() + u64::from(member);
            processes.reported("job".into(), pid, Owner { turn: 1, helper: None });
            assert!(processes.stop("job"));
            let scan = Scan {
                wake: WakePipe::new().unwrap(),
                receiver: mpsc::channel().1,
                checking: processes.running.keys().cloned().collect(),
            };
            let mut changes = Vec::new();
            let found = if member { children(vec![pid], &[]) } else { Vec::new() };
            processes.observe(scan, found, &mut changes, |_| true);
            drop(other.stdin.take());
            assert!(other.wait().unwrap().success());
            assert!(!processes.has_work());
            assert_eq!(changes.len(), 1);
            assert_eq!(changes[0].state, ActState::Failed);
        }
    }

    #[test]
    fn the_reported_process_belongs_to_the_helper_that_ran_it_even_after_another_command_begins() {
        use std::process::{Command, Stdio};

        for helper in [Some("first"), None] {
            for discovered in [false, true] {
                let mut processes = Processes::default();
                processes.begin(1);
                processes.command(1, helper);
                processes.command(1, Some("second"));
                let mut job = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
                let pid = job.id();
                let scan = || {
                    let mut found = children(vec![pid], &[]);
                    found[0].parent = None;
                    if discovered {
                        found[0].sockets.insert(1, Listener::Tcp(8080));
                    }
                    found
                };
                checked(&mut processes, scan());
                let initial = processes.changes();
                assert_eq!(initial.len(), usize::from(discovered));
                let owner = Owner {
                    turn: 1,
                    helper: helper.map(str::to_owned),
                };
                processes.reported("job".into(), pid, owner.clone());
                checked(&mut processes, scan());
                let changes = processes.changes();
                let started = sys::start_time(pid).unwrap();
                assert_eq!(
                    processes.command_owners().get(&(pid, started)),
                    Some(&(1, helper.map(str::to_owned)))
                );
                drop(job.stdin.take());
                assert!(job.wait().unwrap().success());
                assert!(changes.iter().all(|change| change.call != "job"), "a live job ended");
                assert_eq!(processes.running.len(), 1);
                assert_eq!(processes.running["job"].owner, owner);
                if discovered {
                    assert_eq!(changes[0].tracked_by.as_deref(), Some("job"));
                }
            }
        }
    }

    #[test]
    fn machine_activity_stop_spares_an_adopted_worker_of_another_command() {
        adopted_worker_of_another_command("second", Adoption::StopLeader);
    }

    #[test]
    fn machine_activity_stop_distinguishes_commands_by_the_same_helper() {
        adopted_worker_of_another_command("first", Adoption::StopLeader);
    }

    #[test]
    fn machine_activity_stop_follows_a_verified_adopted_worker_outside_the_leading_command() {
        adopted_worker_of_another_command("second", Adoption::StopOther);
    }

    #[test]
    fn machine_activity_stop_spares_an_adopted_worker_even_when_it_inherits_a_shared_listener() {
        adopted_worker_of_another_command("second", Adoption::Shared);
    }

    #[test]
    fn machine_activity_stop_follows_a_verified_adopted_worker_after_another_scan() {
        adopted_worker_of_another_command("second", Adoption::StopLater);
    }

    #[test]
    fn machine_activity_keeps_another_commands_verified_worker_when_the_leader_exits() {
        adopted_worker_of_another_command("second", Adoption::LeaderExit);
    }

    #[derive(Clone, Copy)]
    enum Adoption {
        LeaderExit,
        StopLater,
        StopLeader,
        StopOther,
        Shared,
    }

    fn private_process_group_test() -> bool {
        const ISOLATED: &str = "LEVER_TEST_PRIVATE_PROCESS_GROUP";
        if std::env::var_os(ISOLATED).is_some() {
            return true;
        }
        let test = std::thread::current();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test.name().unwrap(), "--nocapture", "--test-threads=1"])
            .env(ISOLATED, "1")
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

    fn group_member(group: u32) -> std::process::Child {
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};

        Command::new("cat")
            .process_group(group as i32)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap()
    }

    fn adopted_worker_of_another_command(second: &str, case: Adoption) {
        if !private_process_group_test() {
            return;
        }
        let mut processes = Processes::default();
        processes.begin(1);
        processes.command(1, Some("first"));
        processes.command(1, Some(second));
        let mut leader = group_member(0);
        let mut jobs = [0; 4].map(|_| group_member(leader.id()));
        let [other, parent, worker, own] = jobs.each_ref().map(std::process::Child::id);
        for (name, pid, helper) in [("leader", leader.id(), "first"), ("sibling", other, second)] {
            processes.reported(
                name.into(),
                pid,
                Owner {
                    turn: 1,
                    helper: Some(helper.into()),
                },
            );
        }
        let mut initial = children(vec![leader.id(), other, parent, worker, own], &[]);
        initial[2].parent = Some(other);
        initial[3].parent = Some(parent);
        initial[4].parent = Some(leader.id());
        if matches!(case, Adoption::Shared) {
            initial[0].sockets.insert(7, Listener::Tcp(8080));
        }
        let candidate = initial[3].process.id;
        checked(&mut processes, initial);
        assert!(processes.changes().is_empty());
        assert_eq!(processes.candidates[&candidate].helper.as_deref(), Some(second));
        assert!(
            !processes
                .running
                .values()
                .any(|job| job.members.iter().any(|member| member.id == candidate))
        );
        assert_eq!(
            processes.command_owners().get(&(worker, candidate.started)),
            Some(&(1, Some(second.into())))
        );
        drop(jobs[1].stdin.take());
        assert!(jobs[1].wait().unwrap().success());
        if matches!(case, Adoption::StopLater) {
            checked(&mut processes, children(vec![leader.id(), other, worker, own], &[]));
            processes.changes();
        }
        let stop_leader = !matches!(case, Adoption::StopOther | Adoption::StopLater);
        assert!(processes.stop(if stop_leader { "leader" } else { "sibling" }));
        let mut adopted = children(vec![leader.id(), other, worker, own], &[]);
        let leader_exited = matches!(case, Adoption::LeaderExit);
        if leader_exited {
            drop(leader.stdin.take());
            assert!(leader.wait().unwrap().success());
            adopted[2].sockets.insert(7, Listener::Tcp(8080));
        }
        if matches!(case, Adoption::Shared) {
            adopted[0].sockets.insert(7, Listener::Tcp(8080));
            adopted[2].sockets.insert(7, Listener::Tcp(8080));
        }
        checked(&mut processes, adopted);
        processes.changes();
        let owners = processes.command_owners();
        drop(leader.stdin.take());
        let status = jobs.each_mut().map(|job| {
            drop(job.stdin.take());
            job.wait().unwrap().success()
        });
        assert_eq!(leader.wait().unwrap().success(), leader_exited || !stop_leader);
        assert_eq!(status, [stop_leader, true, stop_leader, !stop_leader]);
        assert_eq!(
            owners.get(&(worker, candidate.started)),
            Some(&(1, Some(second.into())))
        );
    }

    #[test]
    fn machine_activity_stop_uses_the_verified_command_after_two_jobs_shared_a_socket() {
        use std::process::{Command, Stdio};

        for (stop_parent, in_flight) in [(true, false), (false, false), (true, true)] {
            let mut processes = Processes::default();
            processes.begin(1);
            processes.command(1, Some("first"));
            processes.command(1, Some("second"));
            let mut jobs = [0; 3].map(|_| Command::new("cat").stdin(Stdio::piped()).spawn().unwrap());
            let [leader, shell, worker] = jobs.each_ref().map(std::process::Child::id);
            let snapshot = || {
                let mut family = children(vec![leader, shell, worker], &[]);
                family[1].parent = Some(leader);
                family[2].parent = Some(shell);
                for child in &mut family {
                    child.sockets.insert(1, Listener::Tcp(8080));
                }
                family
            };
            let owner = |helper: &str| Owner {
                turn: 1,
                helper: Some(helper.into()),
            };
            processes.reported("parent".into(), leader, owner("first"));
            checked(&mut processes, snapshot());
            assert!(processes.changes().is_empty());
            assert_eq!(processes.running["parent"].members.len(), 3);
            let scan = in_flight.then(|| checking(&mut processes));
            processes.reported("child".into(), shell, owner("second"));
            assert!(processes.stop(if stop_parent { "parent" } else { "child" }));
            if let Some(scan) = scan {
                scan.send((snapshot(), None)).ok().unwrap();
            } else {
                checked(&mut processes, snapshot());
            }
            processes.changes();
            let results = jobs.each_mut().map(|job| {
                drop(job.stdin.take());
                job.wait().unwrap().success()
            });
            assert_eq!(
                results,
                [!stop_parent, stop_parent, stop_parent],
                "parent {stop_parent}, in flight {in_flight}"
            );
        }
    }

    #[test]
    fn machine_activity_keeps_the_nested_commands_worker_across_a_pending_report() {
        nested_worker(NestedReport::FirstScan);
    }

    #[test]
    fn machine_activity_reassigns_a_traced_workers_new_child_to_the_nested_command() {
        nested_worker(NestedReport::Traced);
    }

    #[test]
    fn machine_activity_promotes_the_workers_new_child_when_its_parent_link_is_missing() {
        nested_worker(NestedReport::MissingLink);
    }

    #[test]
    fn machine_activity_keeps_the_nested_family_when_an_intermediate_scan_misses_the_worker() {
        nested_worker(NestedReport::MissingWorker);
    }

    #[test]
    fn machine_activity_reconciles_a_nested_group_after_adoption_before_the_report() {
        if private_process_group_test() {
            nested_worker(NestedReport::AdoptedGroup);
        }
    }

    #[test]
    fn machine_activity_remembers_the_nested_shell_across_adoption_before_the_report() {
        nested_worker(NestedReport::Adopted);
    }

    #[test]
    fn machine_activity_follows_the_nested_worker_past_an_exited_unreaped_builder() {
        if private_process_group_test() {
            nested_worker(NestedReport::Unreaped);
            nested_worker(NestedReport::UnreapedGroup);
        }
    }

    #[derive(Clone, Copy, Debug)]
    enum NestedReport {
        FirstScan,
        Traced,
        MissingLink,
        MissingWorker,
        Adopted,
        AdoptedGroup,
        Unreaped,
        UnreapedGroup,
    }

    fn nested_worker(order: NestedReport) {
        use std::process::{Command, Stdio};

        for stop_parent in [true, false] {
            let mut processes = Processes::default();
            processes.begin(1);
            let spawn = || Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
            let mut jobs = if matches!(order, NestedReport::AdoptedGroup | NestedReport::UnreapedGroup) {
                let outer = spawn();
                let shell = group_member(0);
                let id = shell.id();
                [outer, shell, group_member(id), group_member(id)]
            } else {
                [0; 4].map(|_| spawn())
            };
            let [parent, nested, builder, worker] = jobs.each_ref().map(std::process::Child::id);
            let owner = |name: &str| Owner {
                turn: 1,
                helper: Some(name.into()),
            };
            processes.command(1, Some("outer"));
            processes.reported("parent".into(), parent, owner("outer"));
            let family = || {
                let mut found = children(vec![parent, nested, builder, worker], &[]);
                for (child, ancestor) in found[1..].iter_mut().zip([parent, nested, builder]) {
                    child.parent = Some(ancestor);
                }
                found
            };
            let initial = if matches!(order, NestedReport::FirstScan) {
                children(vec![parent], &[])
            } else {
                family()
            };
            let parent_id = initial[0].process.id;
            checked(&mut processes, initial);
            assert!(processes.changes().is_empty());
            processes.command(1, Some("inner"));
            let identity = family()[3].process.id;
            if !matches!(order, NestedReport::FirstScan) {
                assert_eq!(processes.command_roots.get(&identity), Some(&parent_id));
            }
            let unreaped = matches!(order, NestedReport::Unreaped | NestedReport::UnreapedGroup);
            let late = unreaped
                || matches!(
                    order,
                    NestedReport::Adopted | NestedReport::AdoptedGroup | NestedReport::MissingWorker
                );
            if !late {
                let pending = checking(&mut processes);
                processes.reported("nested".into(), nested, owner("inner"));
                pending.send((family(), None)).ok().unwrap();
                assert!(processes.changes().is_empty());
                assert!(!processes.command_owners().contains_key(&(worker, identity.started)));
            }
            let building = Process::open(builder).unwrap();
            drop(jobs[2].stdin.take());
            if unreaped {
                wait_for_exit(&building.fd);
                assert_eq!(sys::start_time(builder), Some(building.id.started));
            } else {
                assert!(jobs[2].wait().unwrap().success());
            }
            if late {
                let mut orphaned = children(vec![parent, nested, worker], &[]);
                orphaned[1].parent = Some(parent);
                if matches!(order, NestedReport::MissingWorker) {
                    orphaned.pop();
                }
                checked(&mut processes, orphaned);
                processes.changes();
                processes.reported("nested".into(), nested, owner("inner"));
            }
            let mut descendants = [0; 2].map(|_| spawn());
            let [child, independent] = descendants.each_ref().map(std::process::Child::id);
            let birth = sys::start_time(child).unwrap();
            processes.reported("other".into(), independent, owner("separate"));
            let adopted = || {
                let mut found = children(vec![parent, nested, worker, child, independent], &[]);
                found[1].parent = Some(parent);
                if matches!(order, NestedReport::MissingLink) {
                    found[2].parent = None;
                }
                found[3].parent = Some(worker);
                found[4].parent = Some(child);
                found
            };
            checked(&mut processes, adopted());
            processes.changes();
            let owners = processes.command_owners();
            let candidate = processes.candidates[&identity].clone();
            assert!(processes.stop(if stop_parent { "parent" } else { "nested" }));
            checked(&mut processes, adopted());
            processes.changes();
            let status = jobs.each_mut().map(|job| {
                drop(job.stdin.take());
                job.wait().unwrap().success()
            });
            let surviving = descendants.each_mut().map(|job| {
                drop(job.stdin.take());
                job.wait().unwrap().success()
            });
            assert_eq!(status, [!stop_parent, stop_parent, true, stop_parent], "{order:?}");
            assert_eq!(surviving, [stop_parent, true], "outer Stop {stop_parent}, {order:?}");
            assert_eq!(owners.get(&(child, birth)), Some(&(1, Some("inner".into()))));
            assert_eq!(candidate, owner("inner"));
            assert_eq!(
                owners.get(&(worker, identity.started)),
                Some(&(1, Some("inner".into())))
            );
        }
    }

    #[test]
    fn machine_activity_splits_a_discovered_socket_between_two_reported_commands() {
        use std::process::{Command, Stdio};

        for (stop_first, exited) in [(true, false), (false, false), (true, true)] {
            let mut processes = Processes::default();
            processes.begin(1);
            processes.command(1, Some("first"));
            processes.command(1, Some("second"));
            let mut jobs = [0; 4].map(|_| Command::new("cat").stdin(Stdio::piped()).spawn().unwrap());
            let [first, second, worker, sibling] = jobs.each_ref().map(std::process::Child::id);
            let listeners = || {
                let mut found = children(vec![worker, sibling], &[]);
                for (child, parent) in found.iter_mut().zip([first, second]) {
                    child.parent = Some(parent);
                    child.sockets.insert(1, Listener::Tcp(8080));
                }
                found
            };
            let mut initial = listeners();
            let mut holder = exited.then(|| Command::new("cat").stdin(Stdio::piped()).spawn().unwrap());
            if let Some(holder) = &holder {
                let mut third = children(vec![holder.id()], &[]);
                third[0].sockets.insert(1, Listener::Tcp(8080));
                initial.extend(third);
            }
            checked(&mut processes, initial);
            let [server]: [ProcessChange; 1] = processes.changes().try_into().ok().unwrap();
            if let Some(holder) = &mut holder {
                drop(holder.stdin.take());
                let member = processes.running[&server.call]
                    .members
                    .iter()
                    .find(|p| p.id.pid == holder.id())
                    .unwrap();
                wait_for_exit(&member.fd);
            }
            for (name, pid) in [("first", first), ("second", second)] {
                processes.reported(
                    name.into(),
                    pid,
                    Owner {
                        turn: 1,
                        helper: Some(name.into()),
                    },
                );
            }
            assert!(processes.stop(if stop_first { "first" } else { "second" }));
            let mut verified = children(vec![first, second], &[]);
            let workers = listeners();
            let identities = workers.iter().map(|w| w.process.id).collect::<Vec<_>>();
            verified.extend(workers);
            checked(&mut processes, verified);
            let changes = processes.changes();
            if let Some(holder) = &mut holder {
                assert!(holder.wait().unwrap().success());
            }
            let owners = processes.command_owners();
            let status = jobs.each_mut().map(|job| {
                drop(job.stdin.take());
                job.wait().unwrap().success()
            });
            assert_eq!(status, [!stop_first, stop_first, !stop_first, stop_first]);
            let retired = changes.iter().find(|event| event.call == server.call).unwrap();
            assert_eq!(
                retired.detail.as_deref(),
                Some("Listed with the command that started it.")
            );
            for (id, helper) in identities.iter().zip(["first", "second"]) {
                assert_eq!(owners.get(&(id.pid, id.started)), Some(&(1, Some(helper.into()))));
            }
        }
    }

    #[test]
    fn machine_activity_keeps_stop_on_both_holders_while_one_shell_is_pending() {
        pending_shared_listener(1, false);
    }

    #[test]
    fn machine_activity_reports_a_stopped_holder_after_a_later_turns_listener_splits_away() {
        pending_shared_listener(2, false);
    }

    #[test]
    fn machine_activity_preserves_the_stopped_listener_when_stop_escalates_after_exit() {
        pending_shared_listener(2, true);
    }

    fn pending_shared_listener(second_turn: u64, escalate: bool) {
        use std::process::{Command, Stdio};

        let mut processes = Processes::default();
        processes.begin(1);
        processes.command(1, Some("first"));
        let spawn = || Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
        let mut holder = spawn();
        let mut initial = children(vec![holder.id()], &[]);
        initial[0].parent = None;
        initial[0].sockets.insert(7, Listener::Tcp(8080));
        checked(&mut processes, initial);
        let [server]: [ProcessChange; 1] = processes.changes().try_into().ok().unwrap();
        if second_turn != 1 {
            processes.begin(second_turn);
        }
        processes.command(second_turn, Some("second"));
        let [mut shell, mut worker, mut other] = [0; 3].map(|_| spawn());
        let [first, parent, second] = [holder.id(), shell.id(), worker.id()];
        let snapshot = |include_first| {
            let mut jobs = children(vec![parent, second, other.id()], &[]);
            jobs[0].parent = None;
            jobs[1].parent = Some(parent);
            jobs[1].sockets.insert(7, Listener::Tcp(8080));
            jobs[2].parent = None;
            if include_first {
                let mut old = children(vec![first], &[]);
                old[0].parent = None;
                old[0].sockets.insert(7, Listener::Tcp(8080));
                jobs.extend(old);
            }
            jobs
        };
        checked(&mut processes, snapshot(true));
        assert!(processes.changes().is_empty());
        assert_eq!(processes.running[&server.call].members.len(), 2);
        assert!(processes.stop_selected(&server.call));
        let pending = checking(&mut processes);
        processes.reported(
            "shell".into(),
            parent,
            Owner {
                turn: second_turn,
                helper: Some("second".into()),
            },
        );
        pending.send((snapshot(true), None)).ok().unwrap();
        let mut changes = processes.changes();
        drop(holder.stdin.take());
        let first_finished = holder.wait().unwrap().success();
        if escalate {
            assert!(processes.force(&server.call));
        }
        changes.extend(processes.changes());
        let premature = changes.iter().any(|change| change.state == ActState::Stopped);
        checked(&mut processes, snapshot(false));
        changes.extend(processes.changes());
        drop(worker.stdin.take());
        drop(shell.stdin.take());
        drop(other.stdin.take());
        let second_finished = worker.wait().unwrap().success();
        let shell_finished = shell.wait().unwrap().success();
        assert!(other.wait().unwrap().success());
        assert!(!first_finished);
        assert_eq!(second_finished, second_turn != 1);
        assert_eq!(shell_finished, second_turn != 1);
        assert!(!premature);
        checked(&mut processes, Vec::new());
        changes.extend(processes.changes());
        if second_turn != 1 {
            let original = changes.iter().find(|change| change.call == server.call).unwrap();
            assert_eq!(original.state, ActState::Stopped);
        }
        assert_eq!(
            changes
                .iter()
                .filter(|change| change.state == ActState::Stopped)
                .count(),
            1
        );
    }

    #[test]
    fn machine_activity_separates_an_old_listener_from_a_new_turns_worker_for_stop() {
        cross_turn_listener(true, false);
    }

    #[test]
    fn machine_activity_stop_follows_the_new_turns_worker_despite_a_shared_listener() {
        cross_turn_listener(false, false);
    }

    #[test]
    fn machine_activity_checks_both_turns_before_applying_stop_during_verification() {
        cross_turn_listener(true, true);
    }

    #[test]
    fn machine_activity_checks_the_new_workers_stop_during_verification() {
        cross_turn_listener(false, true);
    }

    #[test]
    fn machine_activity_a_shared_socket_cannot_verify_a_shell_report_from_the_wrong_turn() {
        shared_socket(false, true, ShellReport::WrongTurn);
    }

    enum ShellReport {
        Parent,
        Listener,
        WrongTurn,
    }

    fn cross_turn_listener(stop_old: bool, during_verification: bool) {
        for report in [ShellReport::Parent, ShellReport::Listener] {
            shared_socket(stop_old, during_verification, report);
        }
    }

    fn shared_socket(stop_old: bool, during_verification: bool, report: ShellReport) {
        use std::process::{Command, Stdio};

        let mut processes = Processes::default();
        processes.begin(1);
        processes.command(1, Some("first"));
        let spawn = || Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
        let mut old = spawn();
        let first = old.id();
        let old_listener = || {
            let mut jobs = children(vec![first], &[]);
            jobs[0].parent = None;
            jobs[0].sockets.insert(7, Listener::Tcp(8080));
            jobs
        };
        checked(&mut processes, old_listener());
        let [server]: [ProcessChange; 1] = processes.changes().try_into().ok().unwrap();
        processes.begin(2);
        processes.command(2, Some("second"));
        let [mut shell, mut worker] = [spawn(), spawn()];
        let (parent, child) = (shell.id(), worker.id());
        let shell_listens = !matches!(report, ShellReport::Parent);
        let wrong_turn = matches!(report, ShellReport::WrongTurn);
        let snapshot = || {
            let mut jobs = children(vec![parent, child], &[]);
            jobs[0].parent = None;
            jobs[1].parent = Some(parent);
            if shell_listens {
                jobs[0].sockets.insert(7, Listener::Tcp(8080));
            }
            jobs[1].sockets.insert(7, Listener::Tcp(8080));
            jobs.extend(old_listener());
            jobs
        };
        checked(&mut processes, snapshot());
        processes.changes();
        assert_eq!(
            processes.running[&server.call].members.len(),
            2 + usize::from(shell_listens)
        );
        processes.reported(
            "shell".into(),
            parent,
            Owner {
                turn: if wrong_turn { 1 } else { 2 },
                helper: Some("second".into()),
            },
        );
        if !during_verification {
            checked(&mut processes, snapshot());
            processes.changes();
        }
        assert!(processes.stop_selected(if stop_old { &server.call } else { "shell" }));
        let found = snapshot();
        let shell_id = found[0].process.id;
        let id = found[1].process.id;
        let old_id = found[2].process.id;
        checked(&mut processes, found);
        processes.changes();
        let owners = processes.command_owners();
        let status = [&mut old, &mut shell, &mut worker].map(|job| {
            drop(job.stdin.take());
            job.wait().unwrap().success()
        });
        if wrong_turn {
            assert_eq!(status, [true; 3]);
            return;
        }
        assert_eq!(status, [!stop_old, stop_old, stop_old]);
        assert_eq!(owners.get(&(first, old_id.started)), Some(&(1, Some("first".into()))));
        assert_eq!(
            owners.get(&(parent, shell_id.started)),
            Some(&(2, Some("second".into())))
        );
        assert_eq!(owners.get(&(child, id.started)), Some(&(2, Some("second".into()))));
    }

    #[test]
    fn machine_activity_defers_an_adopted_socket_holder_until_its_group_report_is_verified() {
        if !private_process_group_test() {
            return;
        }
        let mut processes = Processes::default();
        processes.begin(1);
        processes.command(1, None);
        let mut first = group_member(0);
        let mut shell = group_member(0);
        let mut worker = group_member(shell.id());
        let report = |processes: &mut Processes, name: &str, pid| {
            processes.reported(name.into(), pid, Owner { turn: 1, helper: None });
        };
        report(&mut processes, "first", first.id());
        let mut initial = children(vec![first.id()], &[]);
        initial[0].sockets.insert(1, Listener::Tcp(8080));
        checked(&mut processes, initial);
        assert!(processes.changes().is_empty());
        assert!(processes.stop("first"));
        let pending = checking(&mut processes);
        report(&mut processes, "second", shell.id());
        let mut found = children(vec![first.id(), shell.id(), worker.id()], &[]);
        found[0].sockets.insert(1, Listener::Tcp(8080));
        found[2].sockets.insert(1, Listener::Tcp(8080));
        pending.send((found, None)).ok().unwrap();
        processes.changes();
        drop(first.stdin.take());
        assert!(!first.wait().unwrap().success());
        let mut verified = children(vec![shell.id(), worker.id()], &[]);
        for child in &mut verified {
            child.sockets.insert(1, Listener::Tcp(8080));
        }
        checked(&mut processes, verified);
        processes.changes();
        drop(shell.stdin.take());
        drop(worker.stdin.take());
        assert!(shell.wait().unwrap().success());
        assert!(worker.wait().unwrap().success());
    }

    #[test]
    fn machine_activity_reserves_the_group_before_another_command_claims_the_socket() {
        if !private_process_group_test() {
            return;
        }
        for stop_first in [true, false] {
            let mut processes = Processes::default();
            processes.begin(1);
            let mut jobs = [group_member(0), group_member(0)];
            let [first, second] = jobs.each_ref().map(std::process::Child::id);
            for (call, pid) in [("first", first), ("second", second)] {
                processes.command(1, Some(call));
                processes.reported(
                    call.into(),
                    pid,
                    Owner {
                        turn: 1,
                        helper: Some(call.into()),
                    },
                );
            }
            let mut initial = children(vec![first, second], &[]);
            initial[0].sockets.insert(7, Listener::Tcp(8080));
            checked(&mut processes, initial);
            assert!(processes.changes().is_empty());
            let mut worker = group_member(second);
            let pid = worker.id();
            let snapshot = || {
                let mut found = children(vec![first, second, pid], &[]);
                found[0].sockets.insert(7, Listener::Tcp(8080));
                found[2].sockets.insert(7, Listener::Tcp(8080));
                found
            };
            let found = snapshot();
            let id = found[2].process.id;
            checked(&mut processes, found);
            processes.changes();
            let owners = processes.command_owners();
            assert!(processes.stop(if stop_first { "first" } else { "second" }));
            let mut found = snapshot();
            found[1].sockets.insert(7, Listener::Tcp(8080));
            checked(&mut processes, found);
            processes.changes();
            let status = jobs.each_mut().map(|job| {
                drop(job.stdin.take());
                job.wait().unwrap().success()
            });
            drop(worker.stdin.take());
            assert_eq!(status, [!stop_first, stop_first]);
            assert_eq!(worker.wait().unwrap().success(), stop_first);
            assert_eq!(owners.get(&(pid, id.started)), Some(&(1, Some("second".into()))));
        }
    }

    #[test]
    fn machine_activity_reconciles_a_shell_exiting_between_scans_after_another_turn_begins() {
        if !private_process_group_test() {
            return;
        }
        let mut processes = Processes::default();
        processes.begin(1);
        processes.command(1, Some("first"));
        let mut shell = group_member(0);
        processes.reported(
            "shell".into(),
            shell.id(),
            Owner {
                turn: 1,
                helper: Some("first".into()),
            },
        );
        checked(&mut processes, children(vec![shell.id()], &[]));
        assert!(processes.changes().is_empty());
        processes.begin(2);
        processes.command(2, Some("second"));
        let mut worker = group_member(shell.id());
        let pid = worker.id();
        let birth = sys::start_time(pid).unwrap();
        drop(shell.stdin.take());
        assert!(shell.wait().unwrap().success());
        let mut changes = processes.changes();
        let mut found = children(vec![pid], &[]);
        found[0].sockets.insert(1, Listener::Tcp(8080));
        checked(&mut processes, found);
        changes.extend(processes.changes());
        let owners = processes.command_owners();
        drop(worker.stdin.take());
        assert!(worker.wait().unwrap().success());
        assert_eq!(owners.get(&(pid, birth)), Some(&(1, Some("first".into()))));
        assert_eq!(changes.iter().find_map(|event| event.start.as_ref()).unwrap().0.turn, 1);
    }

    #[test]
    fn machine_activity_keeps_a_selected_listener_stop_when_its_turn_is_corrected() {
        if !private_process_group_test() {
            return;
        }
        for selected in [true, false] {
            correct_listener_turn(selected);
        }
    }

    fn correct_listener_turn(selected: bool) {
        let mut processes = Processes::default();
        processes.begin(1);
        processes.command(1, Some("first"));
        let mut shell = group_member(0);
        let leader = shell.id();
        processes.reported(
            "shell".into(),
            leader,
            Owner {
                turn: 1,
                helper: Some("first".into()),
            },
        );
        checked(&mut processes, children(vec![leader], &[]));
        assert!(processes.changes().is_empty());
        processes.begin(2);
        processes.command(2, Some("second"));
        let mut worker = group_member(leader);
        let mut other = group_member(0);
        let pid = worker.id();
        let mut initial = children(vec![leader, pid, other.id()], &[]);
        initial[1].parent = None;
        initial[1].sockets.insert(1, Listener::Tcp(8080));
        initial[2].parent = None;
        checked(&mut processes, initial);
        let [server]: [ProcessChange; 1] = processes.changes().try_into().ok().unwrap();
        assert_eq!(server.start.unwrap().0.turn, 2);
        if selected {
            assert!(processes.stop_selected(&server.call));
        } else {
            assert!(processes.stop(&server.call));
        }
        let sender = checking(&mut processes);
        drop(shell.stdin.take());
        assert!(shell.wait().unwrap().success());
        let mut found = children(vec![pid, other.id()], &[]);
        found[0].sockets.insert(1, Listener::Tcp(8080));
        found[1].parent = None;
        sender.send((found, None)).ok().unwrap();
        let mut changes = processes.changes();
        drop(worker.stdin.take());
        drop(other.stdin.take());
        let completed = worker.wait().unwrap().success();
        assert!(other.wait().unwrap().success());
        for _ in 0..2 {
            checked(&mut processes, Vec::new());
            changes.extend(processes.changes());
        }
        assert_eq!(completed, !selected);
        assert_eq!(
            changes.iter().filter(|c| c.state == ActState::Stopped).count(),
            usize::from(selected)
        );
    }

    #[test]
    fn machine_activity_keeps_a_helpers_listener_when_its_shell_exits_during_discovery() {
        discovery_handoff(Discovery::Listener);
    }

    #[test]
    fn machine_activity_stop_follows_a_worker_when_its_shell_exits_during_discovery() {
        discovery_handoff(Discovery::Child);
    }

    #[test]
    fn machine_activity_stop_checks_for_a_late_worker_when_its_shell_exits_during_discovery() {
        discovery_handoff(Discovery::LateWorker);
    }

    #[test]
    fn machine_activity_stop_keeps_a_verified_group_when_the_leader_exits_during_discovery() {
        discovery_handoff(Discovery::Verified);
    }

    #[test]
    fn machine_activity_keeps_a_listener_found_before_its_shell_exits_during_discovery() {
        discovery_handoff(Discovery::EarlierListener);
    }

    #[test]
    fn machine_activity_stop_reaches_a_listener_found_before_its_shell_exits_during_discovery() {
        discovery_handoff(Discovery::EarlierListenerStop);
    }

    #[test]
    fn machine_activity_keeps_stop_from_a_listener_when_the_shell_is_reported_late() {
        discovery_handoff(Discovery::ListenerAlreadyStopped);
    }

    #[test]
    fn machine_activity_stop_follows_a_listener_after_another_holder_exits() {
        discovery_handoff(Discovery::HolderExited);
    }

    #[test]
    fn machine_activity_keeps_the_helper_when_the_shell_exits_between_process_reads() {
        discovery_handoff(Discovery::AlreadyAdopted);
    }

    #[test]
    fn machine_activity_reassigns_an_earlier_listener_when_the_shell_exits_between_process_reads() {
        discovery_handoff(Discovery::EarlierAdopted);
    }

    #[test]
    fn machine_activity_stop_reaches_an_earlier_listener_when_the_shell_exits_between_process_reads() {
        discovery_handoff(Discovery::EarlierAdoptedStop);
    }

    #[test]
    fn machine_activity_reconciles_the_listener_after_an_earlier_scan_verified_the_group() {
        discovery_handoff(Discovery::VerifiedAdopted);
    }

    #[test]
    fn machine_activity_stop_reconciles_the_listener_after_an_earlier_scan_verified_the_group() {
        discovery_handoff(Discovery::VerifiedAdoptedStop);
    }

    #[derive(Clone, Copy, Debug)]
    enum Discovery {
        VerifiedAdopted,
        VerifiedAdoptedStop,
        AlreadyAdopted,
        EarlierAdopted,
        EarlierAdoptedStop,
        HolderExited,
        ListenerAlreadyStopped,
        EarlierListener,
        EarlierListenerStop,
        Listener,
        Child,
        LateWorker,
        Verified,
    }

    fn discover_listener(processes: &mut Processes, case: Discovery, leader: u32, pid: u32) -> Option<String> {
        if !matches!(
            case,
            Discovery::VerifiedAdopted
                | Discovery::VerifiedAdoptedStop
                | Discovery::EarlierAdopted
                | Discovery::EarlierAdoptedStop
                | Discovery::EarlierListener
                | Discovery::EarlierListenerStop
                | Discovery::ListenerAlreadyStopped
                | Discovery::HolderExited
        ) {
            return None;
        }
        let mut holder = matches!(case, Discovery::HolderExited).then(|| group_member(leader));
        let mut pids = vec![pid];
        pids.extend(holder.as_ref().map(std::process::Child::id));
        let mut early = children(pids, &[]);
        for child in &mut early {
            child.parent = None;
            child.sockets.insert(1, Listener::Tcp(8080));
        }
        checked(processes, early);
        let mut changed = processes.changes();
        assert_eq!(changed.len(), 1);
        let server = changed.pop().unwrap();
        assert_eq!(server.start.unwrap().0.helper.as_deref(), Some("second"));
        if matches!(case, Discovery::ListenerAlreadyStopped) {
            assert!(processes.stop(&server.call));
        }
        if let Some(holder) = holder.as_mut() {
            drop(holder.stdin.take());
            assert!(holder.wait().unwrap().success());
        }
        Some(server.call)
    }

    fn discovery_handoff(case: Discovery) {
        if !private_process_group_test() {
            return;
        }
        let mut processes = Processes::default();
        processes.begin(1);
        processes.command(1, Some("first"));
        processes.command(1, Some("second"));
        let mut shell = group_member(0);
        let leader = shell.id();
        let mut worker = group_member(leader);
        let mut other = group_member(leader);
        let pid = worker.id();
        let started = sys::start_time(pid).unwrap();
        let previous = discover_listener(&mut processes, case, leader, pid);
        for (call, pid, helper) in [("shell", leader, "first"), ("other", other.id(), "second")] {
            processes.reported(
                call.into(),
                pid,
                Owner {
                    turn: 1,
                    helper: Some(helper.into()),
                },
            );
        }
        let previously_verified = matches!(case, Discovery::VerifiedAdopted | Discovery::VerifiedAdoptedStop);
        if previously_verified || matches!(case, Discovery::Verified) {
            let mut initial = children(vec![leader, other.id()], &[]);
            if previously_verified {
                let mut listener = children(vec![pid], &[]);
                listener[0].parent = None;
                listener[0].sockets.insert(1, Listener::Tcp(8080));
                initial.extend(listener);
            }
            checked(&mut processes, initial);
            assert!(processes.changes().is_empty());
        }
        let stop = !matches!(
            case,
            Discovery::Listener
                | Discovery::EarlierListener
                | Discovery::AlreadyAdopted
                | Discovery::EarlierAdopted
                | Discovery::VerifiedAdopted
        );
        if stop && !matches!(case, Discovery::ListenerAlreadyStopped) {
            assert!(processes.stop("shell"));
        }
        let sender = checking(&mut processes);
        let between_reads = previously_verified
            || matches!(
                case,
                Discovery::AlreadyAdopted | Discovery::EarlierAdopted | Discovery::EarlierAdoptedStop
            );
        let mut found = match case {
            Discovery::Verified | Discovery::VerifiedAdopted | Discovery::VerifiedAdoptedStop => {
                children(vec![other.id()], &[])
            }
            Discovery::LateWorker
            | Discovery::AlreadyAdopted
            | Discovery::EarlierAdopted
            | Discovery::EarlierAdoptedStop => children(vec![leader, other.id()], &[]),
            _ => {
                let mut group = children(vec![leader, other.id(), pid], &[]);
                group[2].parent = Some(leader);
                group[2].sockets.insert(1, Listener::Tcp(8080));
                group
            }
        };
        drop(shell.stdin.take());
        assert!(shell.wait().unwrap().success());
        if between_reads {
            let mut adopted = children(vec![pid], &[]);
            assert_eq!(adopted[0].parent, Some(std::process::id()));
            adopted[0].sockets.insert(1, Listener::Tcp(8080));
            found.extend(adopted);
        }
        let mut changes = processes.changes();
        sender.send((found, None)).ok().unwrap();
        changes.extend(processes.changes());
        let ended_early = changes.iter().any(|change| change.call == "shell");
        let mut adopted = children(vec![other.id(), pid], &[]);
        if !stop {
            adopted[1].sockets.insert(1, Listener::Tcp(8080));
        }
        checked(&mut processes, adopted);
        changes.extend(processes.changes());
        let owners = processes.command_owners();
        drop(worker.stdin.take());
        drop(other.stdin.take());
        let finished = worker.wait().unwrap().success();
        assert!(other.wait().unwrap().success());
        assert_eq!(finished, !stop, "Stop lost the worker in {case:?}");
        if let Some(previous) = previous {
            let retired = changes.iter().find(|change| change.call == previous).unwrap();
            assert_eq!(retired.tracked_by.as_deref(), Some("shell"));
            assert_eq!(retired.state, ActState::Done);
        }
        if !stop {
            assert_eq!(owners.get(&(pid, started)), Some(&(1, Some("first".into()))));
            let (owner, name) = changes.iter().find_map(|change| change.start.as_ref()).unwrap();
            assert_eq!(owner.helper.as_deref(), Some("first"));
            assert_eq!(name, "Server on port 8080");
        } else {
            assert!(!ended_early, "Stop claimed completion too early in {case:?}");
            checked(&mut processes, Vec::new());
            changes.extend(processes.changes());
            checked(&mut processes, Vec::new());
            changes.extend(processes.changes());
            let ended = changes
                .into_iter()
                .filter(|change| change.call == "shell")
                .map(|change| change.state)
                .collect::<Vec<_>>();
            assert_eq!(ended, [ActState::Stopped]);
        }
    }

    #[test]
    fn a_listener_keeps_the_verified_helper_after_its_shell_exits() {
        use std::process::{Command, Stdio};

        let mut processes = Processes::default();
        processes.begin(1);
        processes.command(1, Some("first"));
        processes.command(1, Some("second"));
        let [mut shell, mut worker] = [0, 1].map(|_| Command::new("cat").stdin(Stdio::piped()).spawn().unwrap());
        let owner = Owner {
            turn: 1,
            helper: Some("first".into()),
        };
        let pid = shell.id();
        let child_pid = worker.id();
        let snapshot = |running| {
            let mut found = children(if running { vec![pid, child_pid] } else { vec![child_pid] }, &[]);
            for child in &mut found {
                if child.process.id.pid == child_pid {
                    child.sockets.insert(1, Listener::Tcp(8080));
                    child.parent = Some(if running { pid } else { std::process::id() });
                } else {
                    child.parent = None;
                }
            }
            found
        };
        processes.reported("shell".into(), pid, owner.clone());
        checked(&mut processes, snapshot(true));
        assert!(processes.changes().is_empty());
        drop(shell.stdin.take());
        assert!(shell.wait().unwrap().success());
        checked(&mut processes, snapshot(false));
        let changes = processes.changes();
        let commands = processes.command_owners();
        assert_eq!(
            commands.get(&(child_pid, sys::start_time(child_pid).unwrap())),
            Some(&(1, Some("first".into())))
        );
        assert!(!commands.keys().any(|&(job, _)| job == pid));
        drop(worker.stdin.take());
        assert!(worker.wait().unwrap().success());
        let server = changes.iter().find_map(|change| change.start.as_ref()).unwrap();
        assert_eq!(server, &(owner, "Server on port 8080".into()));
    }

    #[test]
    fn a_late_terminal_event_covers_a_listener_only_while_the_native_job_is_running() {
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};

        let mut processes = Processes::default();
        processes.begin(1);
        processes.command(1, Some("first"));
        processes.command(1, Some("second"));
        let program = r#"import os, socket, sys
os.setsid()
with socket.socket() as listener:
    listener.bind(("127.0.0.1", 0))
    listener.listen()
    print(listener.getsockname()[1], flush=True)
    sys.stdin.read()"#;
        let argv = ["python3", "-c", program];
        let line = shlex::try_join(argv).unwrap();
        let mut worker = Command::new(argv[0])
            .args(&argv[1..])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let port = BufReader::new(worker.stdout.take().unwrap())
            .lines()
            .next()
            .unwrap()
            .unwrap();
        let pid = worker.id();
        let scan = || children(vec![pid], &[]);
        checked(&mut processes, scan());
        let server = processes.changes();
        assert_eq!(server.len(), 1);
        assert_eq!(server[0].start.as_ref().unwrap().1, format!("Server on port {port}"));
        processes.terminal(std::process::id(), 1, Some("first"), "native", &line);
        checked(&mut processes, scan());
        let joined = processes.changes();
        assert!(!processes.stop("native"));
        processes.terminal_ended("native", 1);
        checked(&mut processes, scan());
        let draining = processes.changes();
        assert!(processes.checking());
        assert!(processes.wait(Instant::now()).is_some());
        checked(&mut processes, scan());
        let again = processes.changes();
        drop(worker.stdin.take());
        assert!(worker.wait().unwrap().success());
        assert_eq!(joined.len(), 1);
        assert_eq!(joined[0].call, server[0].call);
        assert_eq!(joined[0].state, ActState::Done);
        assert!(
            draining.is_empty(),
            "a terminating worker appeared as a separate command"
        );
        assert_eq!(again.len(), 1);
        assert_eq!(again[0].state, ActState::Background);
        assert_eq!(again[0].start.as_ref().unwrap().0.helper.as_deref(), Some("first"));
    }

    #[test]
    fn a_late_shell_report_covers_its_listening_child_and_keeps_stop_scoped() {
        use std::process::{Command, Stdio};

        for in_flight in [false, true] {
            for early_stop in [false, true] {
                let mut processes = Processes::default();
                processes.begin(1);
                processes.command(1, None);
                let mut jobs =
                    ["shell", "worker", "other"].map(|_| Command::new("cat").stdin(Stdio::piped()).spawn().unwrap());
                let [shell, worker, other] = jobs.each_ref().map(std::process::Child::id);
                let scan = || {
                    let mut found = children(vec![shell, worker, other], &[]);
                    found[0].parent = None;
                    found[1].parent = Some(shell);
                    found[1].sockets.insert(1, Listener::Tcp(8080));
                    found[2].parent = Some(shell);
                    found
                };
                let owner = Owner { turn: 1, helper: None };
                processes.reported("other".into(), other, owner.clone());
                let first = checking(&mut processes);
                if in_flight {
                    processes.reported("job".into(), shell, owner.clone());
                }
                first.send((scan(), None)).ok().unwrap();
                let started = processes.changes();
                if !in_flight {
                    if early_stop {
                        assert!(processes.stop(&started[0].call));
                    }
                    processes.reported("job".into(), shell, owner);
                } else if early_stop {
                    assert!(processes.stop("job"));
                }
                checked(&mut processes, scan());
                let joined = processes.changes();
                let count = processes.running.len();
                if !early_stop {
                    assert!(processes.stop("job"));
                    checked(&mut processes, scan());
                    processes.changes();
                }
                let status = jobs.each_mut().map(|child| {
                    drop(child.stdin.take());
                    child.wait().unwrap().success()
                });
                assert_eq!(
                    status,
                    [false, false, true],
                    "pending {in_flight}, early Stop {early_stop}"
                );
                assert_eq!(count, 2);
                if in_flight {
                    assert!(started.is_empty());
                } else {
                    assert_eq!(started.len(), 1);
                    assert!(
                        joined
                            .iter()
                            .any(|c| c.call == started[0].call && c.tracked_by.as_deref() == Some("job"))
                    );
                }
            }
        }
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Transfer {
        None,
        AfterScan,
        DuringCheck,
    }

    #[test]
    fn machine_activity_individual_stop_rechecks_the_owner_after_the_scan() {
        if !sys::in_reaper_test() {
            return;
        }
        for force in [false, true] {
            for placed in [false, true] {
                for transfer in [Transfer::None, Transfer::AfterScan] {
                    let moved = transfer != Transfer::None;
                    let (status, state) = command_stop_after_scan(placed, force, transfer);
                    assert_eq!(
                        status.success(),
                        moved,
                        "placed={placed} force={force} moved={moved} {status}"
                    );
                    assert_eq!(
                        state == ActState::Stopped,
                        !moved,
                        "placed={placed} force={force} moved={moved}"
                    );
                }
            }
        }
    }

    #[test]
    fn machine_activity_individual_stop_honors_a_transfer_during_confirmation() {
        if !sys::in_reaper_test() {
            return;
        }
        let (status, state) = command_stop_after_scan(false, true, Transfer::DuringCheck);
        assert!(
            status.success(),
            "a transferred worker was stopped during confirmation: {status}"
        );
        assert_ne!(state, ActState::Stopped);
    }

    fn command_stop_after_scan(placed: bool, force: bool, at: Transfer) -> (std::process::ExitStatus, ActState) {
        use crate::log::Log;
        use std::fs;

        let root = tempfile::tempdir().unwrap();
        let mut log = Log::open(root.path().join("test.log")).unwrap();
        fs::write(root.path().join("cgroup.procs"), "").unwrap();
        let mut groups = CgroupManager::init(root.path().into(), &mut log);
        let other = groups.prepare_work("other", None, None).unwrap().unwrap();
        let mut harness = group_member(0);
        let mut processes = Processes::default();
        processes.begin(1);
        processes.command(1, None);
        let mut worker = group_member(harness.id());
        let pid = worker.id();
        let original = if placed {
            let dir = groups.prepare_work("thread", None, None).unwrap().unwrap();
            fs::write(dir.join("cgroup.procs"), format!("{pid}\n")).unwrap();
            Some(dir)
        } else {
            groups.record_fallback_process("thread", harness.id(), sys::start_time(harness.id()).unwrap());
            None
        };
        processes.reported("job".into(), pid, Owner { turn: 1, helper: None });
        checked(&mut processes, children(vec![pid], &[]));
        assert!(processes.changes_for(&groups, "thread").is_empty());
        assert!(if force {
            processes.force("job")
        } else {
            processes.stop_selected("job")
        });
        processes.start(&groups, "thread".into(), harness.id(), Vec::new(), &[], false);
        let mut wake = [libc::pollfd {
            fd: processes.scan.as_ref().unwrap().wake.fd(),
            events: libc::POLLIN,
            revents: 0,
        }];
        assert_eq!(sys::poll(&mut wake, 5000).unwrap(), 1);
        let transfer = move || {
            if let Some(original) = original {
                fs::write(original.join("cgroup.procs"), "").unwrap();
            }
            fs::write(other.join("cgroup.procs"), format!("{pid}\n")).unwrap();
        };
        match at {
            Transfer::DuringCheck => sys::AFTER_HARNESS_SCAN.set(Some(Box::new(transfer))),
            Transfer::AfterScan => transfer(),
            Transfer::None => {}
        }
        if at == Transfer::None {
            assert_eq!(groups.thread_id_for_pid(pid).as_deref(), Some("thread"));
        }
        let mut changes = processes.changes_for(&groups, "thread");
        if at != Transfer::None {
            assert_eq!(groups.thread_id_for_pid(pid).as_deref(), Some("other"));
        } else {
            wait_for_exit(&PidFd::open(pid).unwrap());
        }
        checked(&mut processes, Vec::new());
        changes.extend(processes.changes_for(&groups, "thread"));
        drop(worker.stdin.take());
        let status = worker.wait().unwrap();
        assert!(harness.wait().unwrap().success());
        assert!(sys::AFTER_HARNESS_SCAN.take().is_none());
        assert_eq!(changes.len(), 1);
        (status, changes.pop().unwrap().state)
    }

    #[test]
    fn stop_reaches_a_reported_jobs_descendants_and_spares_a_separate_job() {
        stop_descendants(0, false);
    }

    #[test]
    fn machine_activity_stop_follows_a_verified_shell_without_its_own_group_during_discovery() {
        stop_descendants(1, false);
    }

    #[test]
    fn machine_activity_stop_follows_a_worker_after_two_exits_during_discovery() {
        stop_descendants(2, false);
    }

    #[test]
    fn machine_activity_stops_a_verified_worker_when_the_scan_misses_its_parent() {
        stop_descendants(0, true);
    }

    fn stop_descendants(exits: usize, missing_builder: bool) {
        use std::process::{Command, Stdio};

        let mut processes = Processes::default();
        processes.begin(1);
        processes.command(1, None);
        let mut jobs =
            ["shell", "builder", "worker", "other"].map(|_| Command::new("cat").stdin(Stdio::piped()).spawn().unwrap());
        let [root, builder, worker, other] = jobs.each_ref().map(std::process::Child::id);
        for (name, pid) in [("shell", root), ("other", other)] {
            processes.reported(name.into(), pid, Owner { turn: 1, helper: None });
        }
        let scan = || {
            let mut found = children(vec![root, builder, worker, other], &[]);
            found[1].parent = Some(root);
            found[2].parent = Some(builder);
            found[3].parent = Some(root);
            found
        };
        checked(&mut processes, scan());
        assert!(processes.changes().is_empty());
        assert!(processes.stop("shell"));
        let sender = checking(&mut processes);
        let mut found = scan();
        if missing_builder {
            found.remove(1);
        }
        for job in &mut jobs[..exits] {
            drop(job.stdin.take());
            assert!(job.wait().unwrap().success());
        }
        let early = processes.changes();
        sender.send((found, None)).ok().unwrap();
        processes.changes();
        let status = jobs.each_mut().map(|j| {
            drop(j.stdin.take());
            j.wait().unwrap().success()
        });
        assert_eq!(status, [exits > 0, exits > 1 || missing_builder, false, true]);
        assert!(early.is_empty());
    }

    #[test]
    fn a_stopped_group_keeps_only_its_own_adopted_workers_after_the_leader_exits() {
        if !private_process_group_test() {
            return;
        }
        let mut processes = Processes::default();
        processes.begin(1);
        processes.command(1, None);
        let mut leader = group_member(0);
        let root = leader.id();
        let mut jobs = [group_member(root), group_member(root), group_member(0)];
        let [worker, other, separate] = jobs.each_ref().map(std::process::Child::id);
        for (name, pid) in [("job", root), ("other", other)] {
            processes.reported(name.into(), pid, Owner { turn: 1, helper: None });
        }
        assert!(processes.stop("job"));
        checked(&mut processes, children(vec![root, other], &[]));
        let mut states = processes.changes();
        assert!(!leader.wait().unwrap().success());
        states.extend(processes.changes());
        checked(&mut processes, children(vec![worker, other, separate], &[]));
        states.extend(processes.changes());
        let status = jobs.each_mut().map(|j| {
            drop(j.stdin.take());
            j.wait().unwrap().success()
        });
        assert_eq!(status, [false, true, true]);
        assert_eq!(states.iter().filter(|change| change.start.is_some()).count(), 1);
        assert!(states.iter().all(|change| change.call != "other"));
        checked(&mut processes, Vec::new());
        states.extend(processes.changes());
        checked(&mut processes, Vec::new());
        states.extend(processes.changes());
        let ended: Vec<_> = states.iter().filter(|change| change.call == "job").collect();
        assert_eq!(ended.len(), 1);
        assert_eq!(ended[0].state, ActState::Stopped);
    }

    fn draining_job() -> (std::process::Child, impl Iterator<Item = std::io::Result<String>>) {
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};

        let mut job = Command::new("python3")
            .args([
                "-I",
                "-c",
                r#"import signal
signals = {signal.SIGTERM}
signal.pthread_sigmask(signal.SIG_BLOCK, signals)
print("ready", flush=True)
assert signal.sigtimedwait(signals, 4) is not None
print("draining", flush=True)
input()
assert signal.SIGTERM not in signal.sigpending()
"#,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(job.stdout.take().unwrap()).lines();
        assert_eq!(lines.next().unwrap().unwrap(), "ready");
        (job, lines)
    }

    #[test]
    fn machine_activity_individual_stop_cannot_confirm_a_listener_after_one_holder_moves() {
        for late_report in [false, true] {
            transferred_listener(late_report);
        }
    }

    fn transferred_listener(late_report: bool) {
        use crate::log::Log;
        use std::fs;
        use std::io::Write;

        let root = tempfile::tempdir().unwrap();
        let mut log = Log::open(root.path().join("test.log")).unwrap();
        fs::write(root.path().join("cgroup.procs"), "").unwrap();
        let mut groups = CgroupManager::init(root.path().into(), &mut log);
        let current = groups.prepare_work("thread", None, None).unwrap().unwrap();
        let other = groups.prepare_work("other", None, None).unwrap().unwrap();
        let mut processes = Processes::default();
        processes.begin(1);
        processes.command(1, None);
        let leader = late_report.then(|| group_member(0));
        let (mut worker, mut lines) = draining_job();
        let mut moved = group_member(0);
        let pid = worker.id();
        let second = moved.id();
        let listeners = |pids| {
            let mut found = children(pids, &[]);
            for child in &mut found {
                child.sockets.insert(1, Listener::Tcp(8080));
            }
            found
        };
        fs::write(current.join("cgroup.procs"), format!("{pid}\n{second}\n")).unwrap();
        checked(&mut processes, listeners(vec![pid, second]));
        let [server]: [ProcessChange; 1] = processes.changes_for(&groups, "thread").try_into().ok().unwrap();
        assert!(processes.stop_selected(&server.call));
        assert_eq!(processes.running[&server.call].selected.len(), 2);
        fs::write(current.join("cgroup.procs"), format!("{pid}\n")).unwrap();
        fs::write(other.join("cgroup.procs"), format!("{second}\n")).unwrap();
        checked(&mut processes, listeners(vec![pid]));
        assert!(processes.changes_for(&groups, "thread").is_empty());
        assert_eq!(lines.next().unwrap().unwrap(), "draining");
        let target = if let Some(mut leader) = leader {
            let parent = leader.id();
            fs::write(current.join("cgroup.procs"), format!("{parent}\n{pid}\n")).unwrap();
            processes.reported("shell".into(), parent, Owner { turn: 1, helper: None });
            let mut found = listeners(vec![parent, pid]);
            found[0].sockets.clear();
            found[1].parent = Some(parent);
            checked(&mut processes, found);
            let changes = processes.changes_for(&groups, "thread");
            assert_eq!(changes[0].tracked_by.as_deref(), Some("shell"));
            drop(leader.stdin.take());
            assert!(!leader.wait().unwrap().success());
            "shell"
        } else {
            server.call.as_str()
        };
        writeln!(worker.stdin.take().unwrap()).unwrap();
        assert!(worker.wait().unwrap().success());
        let mut changes = Vec::new();
        for _ in 0..2 {
            checked(&mut processes, Vec::new());
            changes.extend(processes.changes_for(&groups, "thread"));
        }
        drop(moved.stdin.take());
        assert!(moved.wait().unwrap().success());
        let ended = changes.iter().find(|change| change.call == target).unwrap();
        assert_eq!(ended.state, ActState::Failed, "late report: {late_report}");
    }

    #[test]
    fn machine_activity_individual_stop_of_a_descendant_cannot_confirm_a_transferred_command() {
        use crate::log::Log;
        use std::fs;
        use std::os::unix::process::ExitStatusExt;

        let root = tempfile::tempdir().unwrap();
        let mut log = Log::open(root.path().join("test.log")).unwrap();
        fs::write(root.path().join("cgroup.procs"), "").unwrap();
        let mut groups = CgroupManager::init(root.path().into(), &mut log);
        let current = groups.prepare_work("thread", None, None).unwrap().unwrap();
        let other = groups.prepare_work("other", None, None).unwrap().unwrap();
        let mut processes = Processes::default();
        processes.begin(1);
        processes.command(1, None);
        let mut command = group_member(0);
        let (mut child, mut lines) = draining_job();
        let pid = command.id();
        let worker = child.id();
        let snapshot = || {
            let mut found = children(vec![pid, worker], &[]);
            found[1].parent = Some(pid);
            found
        };
        fs::write(current.join("cgroup.procs"), format!("{pid}\n{worker}\n")).unwrap();
        processes.reported("job".into(), pid, Owner { turn: 1, helper: None });
        checked(&mut processes, snapshot());
        assert!(processes.changes_for(&groups, "thread").is_empty());
        assert!(processes.stop_selected("job"));
        checked(&mut processes, snapshot());
        fs::write(current.join("cgroup.procs"), format!("{worker}\n")).unwrap();
        fs::write(other.join("cgroup.procs"), format!("{pid}\n")).unwrap();
        assert!(processes.changes_for(&groups, "thread").is_empty());
        assert_eq!(lines.next().unwrap().unwrap(), "draining");
        assert!(processes.force("job"));
        checked(&mut processes, children(vec![worker], &[]));
        let mut changes = processes.changes_for(&groups, "thread");
        drop(child.stdin.take());
        assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGKILL));
        for _ in 0..2 {
            checked(&mut processes, Vec::new());
            changes.extend(processes.changes_for(&groups, "thread"));
        }
        drop(command.stdin.take());
        assert!(command.wait().unwrap().success());
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].state, ActState::Failed);
    }

    #[test]
    fn machine_activity_individual_stop_cannot_confirm_a_surviving_transferred_command() {
        use crate::log::Log;
        use std::fs;
        use std::io::Write;

        let root = tempfile::tempdir().unwrap();
        let mut log = Log::open(root.path().join("test.log")).unwrap();
        fs::write(root.path().join("cgroup.procs"), "").unwrap();
        let mut groups = CgroupManager::init(root.path().into(), &mut log);
        let current = groups.prepare_work("thread", None, None).unwrap().unwrap();
        let other = groups.prepare_work("other", None, None).unwrap().unwrap();
        let mut processes = Processes::default();
        processes.begin(1);
        processes.command(1, None);
        let (mut worker, mut lines) = draining_job();
        let pid = worker.id();
        fs::write(current.join("cgroup.procs"), format!("{pid}\n")).unwrap();
        processes.reported("job".into(), pid, Owner { turn: 1, helper: None });
        checked(&mut processes, children(vec![pid], &[]));
        assert!(processes.changes_for(&groups, "thread").is_empty());
        assert!(processes.stop_selected("job"));
        checked(&mut processes, children(vec![pid], &[]));
        assert!(processes.changes_for(&groups, "thread").is_empty());
        assert_eq!(lines.next().unwrap().unwrap(), "draining");
        fs::write(current.join("cgroup.procs"), "").unwrap();
        fs::write(other.join("cgroup.procs"), format!("{pid}\n")).unwrap();
        assert!(processes.force("job"));
        checked(&mut processes, children(vec![pid], &[]));
        let mut changes = processes.changes_for(&groups, "thread");
        checked(&mut processes, Vec::new());
        changes.extend(processes.changes_for(&groups, "thread"));
        writeln!(worker.stdin.take().unwrap()).unwrap();
        assert!(worker.wait().unwrap().success());
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].state, ActState::Failed);
    }

    #[test]
    fn a_scope_check_during_shutdown_does_not_send_a_second_termination_signal() {
        use std::io::Write;

        let mut processes = Processes::default();
        processes.begin(1);
        let (mut job, mut lines) = draining_job();
        let pid = job.id();
        processes.reported("job".into(), pid, Owner { turn: 1, helper: None });
        assert!(processes.stop("job"));
        let mut check = || {
            checked(&mut processes, children(vec![pid], &[]));
            assert!(processes.changes().is_empty());
        };
        check();
        assert_eq!(lines.next().unwrap().unwrap(), "draining");
        check();
        writeln!(job.stdin.take().unwrap()).unwrap();
        assert!(job.wait().unwrap().success());
    }
}
