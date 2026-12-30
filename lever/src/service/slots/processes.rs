use crate::cgroup::CgroupManager;
use crate::sys::{self, PidFd, ProcessExitStatus, WakePipe};
use crowbar_protocol::lever::ActState;
use std::collections::{HashMap, HashSet};
use std::os::fd::RawFd;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

mod connection;
mod route;
mod scan;
mod terminals;
use connection::Connections;
use scan::{Child, Families, Listener, Process, ProcessId};

pub(super) fn has_commands(mut members: impl FnMut() -> Vec<u32>) -> bool {
    let reported = HashSet::new();
    for _ in 0..3 {
        let (commands, complete) = scan::checked_commands(members(), &[], &reported);
        if !commands.is_empty() {
            return true;
        }
        if complete {
            return false;
        }
    }
    false
}

#[cfg(test)]
fn children(pids: Vec<u32>, terminal_helper: &[&str]) -> Vec<Child> {
    scan::children(pids, terminal_helper, &HashSet::new())
}

const RECHECK: Duration = Duration::from_secs(1);

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(in crate::service) struct Owner {
    pub(in crate::service) turn: u64,
    pub(in crate::service) helper: Option<String>,
}

struct Prompt {
    owner: Owner,
    began: u64,
}

#[derive(Default)]
pub(super) struct Processes {
    prompts: Vec<Prompt>,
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
    signalled: HashSet<ProcessId>,
    stopping_group: Option<StoppingGroup>,
}

struct StoppingGroup {
    leader: ProcessId,
    session: u32,
    confirming: bool,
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
    pub(super) fn begin(&mut self, turn: u64) {
        self.connection = None;
        self.group_stop = GroupStop::None;
        self.prompts.push(Prompt {
            owner: Owner { turn, helper: None },
            began: sys::boot_ticks(),
        });
    }

    pub(super) fn command(&mut self, turn: u64, helper: Option<&str>) {
        let owner = Owner {
            turn,
            helper: helper.map(str::to_owned),
        };
        if !self.prompts.iter().any(|prompt| prompt.owner.turn == turn) {
            return;
        }
        if let Some(last) = self.prompts.last_mut()
            && last.owner != owner
        {
            if last.owner.turn == turn && !self.commands.contains(&last.owner) {
                for candidate in self.candidates.values_mut() {
                    if *candidate == last.owner {
                        *candidate = owner.clone();
                    }
                }
                last.owner = owner.clone();
            } else {
                self.prompts.push(Prompt {
                    owner: owner.clone(),
                    began: sys::boot_ticks(),
                });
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

    pub(super) fn reported(&mut self, call: String, pid: u32, owner: Owner) {
        if self.running.contains_key(&call) {
            return;
        }
        let process = Process::open(pid);
        let job = if let Some(id) = process.as_ref().map(|p| p.id)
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
                signalled: HashSet::new(),
                stopping_group: None,
            }
        };
        self.running.insert(call, job);
        self.check();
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

    pub(super) fn could_own(&self, pids: Vec<u32>, terminal_helper: &[&str]) -> bool {
        self.prompts.first().is_some_and(|prompt| {
            scan::commands(pids, terminal_helper, &self.reported_roots())
                .iter()
                .any(|child| child.process.id.started >= prompt.began)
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

    pub(super) fn stop(&mut self, call: &str) -> bool {
        let Some(running) = self.running.get_mut(call) else {
            return false;
        };
        running.stop = Stop::Asked;
        self.check();
        true
    }

    pub(super) fn force(&mut self, call: &str) -> bool {
        let Some(running) = self.running.get_mut(call) else {
            return false;
        };
        if running.stop != Stop::Force {
            running.signalled.clear();
            running.stop = Stop::Force;
        }
        self.check();
        true
    }

    pub(super) fn fds(&self) -> impl Iterator<Item = RawFd> + '_ {
        self.scan.iter().map(|scan| scan.wake.fd()).chain(
            self.running
                .values()
                .filter(|job| {
                    !matches!(job.source, Source::Checking) && (!job.needs_scan_on_exit() || self.scan.is_none())
                })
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
                let members = || groups.thread_child_pids(&thread, Some(harness), &others);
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

    pub(super) fn changes(&mut self) -> Vec<ProcessChange> {
        let mut changes = std::mem::take(&mut self.linked);
        if let Some(scan) = self.scan.take() {
            match scan.receiver.try_recv() {
                Ok((found, connection)) => {
                    self.connection = connection;
                    self.observe(scan, found, &mut changes);
                }
                Err(TryRecvError::Disconnected) => self.check(),
                Err(TryRecvError::Empty) => self.scan = Some(scan),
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

    fn owners(&self, children: &[Child]) -> HashMap<ProcessId, Owner> {
        let mut owners = HashMap::new();
        let mut by_pid = HashMap::new();
        for child in children {
            let id = child.process.id;
            let owner = self
                .candidates
                .get(&id)
                .or_else(|| {
                    child
                        .parent
                        .and_then(|pid| by_pid.get(&pid))
                        .and_then(|key| owners.get(key))
                })
                .or_else(|| {
                    self.prompts
                        .iter()
                        .rev()
                        .find(|p| p.began <= id.started)
                        .map(|p| &p.owner)
                });
            if let Some(owner) = owner {
                owners.insert(id, owner.clone());
                by_pid.insert(id.pid, id);
            }
        }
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
        for (root, call, turn) in commands {
            let branch = families.branch(vec![root], roots);
            let servers: Vec<_> = self
                .running
                .extract_if(|_, job| job.owner.turn == turn && job.covered_by(&branch))
                .collect();
            if let Some(command) = self.running.get_mut(&call) {
                for id in &branch {
                    if let Some(owner) = owners.get_mut(id)
                        && owner.turn == turn
                    {
                        owner.helper.clone_from(&command.owner.helper);
                    }
                }
                for (name, server) in servers {
                    command.inherit_stop(server);
                    changes.push(ProcessChange::listed_with(name, Some(call.clone())));
                }
            }
            listed.extend(branch);
        }
    }

    fn stopping_members(&self, families: &Families<'_>) -> HashMap<ProcessId, String> {
        let mut stopping = HashMap::new();
        if self.running.values().all(|job| job.stop == Stop::None) {
            return stopping;
        }
        let assigned: HashSet<_> = self
            .running
            .values()
            .flat_map(|job| job.members.iter().map(|p| p.id))
            .collect();
        for (call, job) in &self.running {
            if job.stop == Stop::None || matches!(job.source, Source::Checking) {
                continue;
            }
            let mut roots: Vec<_> = job.members.iter().map(|p| p.id).collect();
            if let Some(group) = &job.stopping_group
                && sys::start_time(group.leader.pid).is_none_or(|birth| birth == group.leader.started)
            {
                roots.extend(families.live.values().filter_map(|child| {
                    let id = child.process.id;
                    (child.parent == Some(std::process::id())
                        && child.group == Some(group.leader.pid)
                        && child.session == Some(group.session)
                        && id.started >= group.leader.started
                        && !assigned.contains(&id))
                    .then_some(id)
                }));
            }
            for id in families.branch(roots, &assigned) {
                stopping.insert(id, call.clone());
            }
        }
        stopping
    }

    fn observe(&mut self, scan: Scan, mut children: Vec<Child>, changes: &mut Vec<ProcessChange>) {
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
            owners.contains_key(&id) && !child.process.fd.has_exited()
        });
        let families = Families::from_children(&children);
        let mut listed = terminals::listed(&families, &mut owners, &self.terminals);
        let previous = std::mem::replace(&mut self.terminal_members, listed.clone());
        reported.extend(&pending);
        self.link_servers(&families, &reported, &mut owners, &mut listed, changes);
        listed.extend(families.branch(pending.iter().copied().collect(), &reported));
        let stopping = self.stopping_members(&families);
        children.retain(|child| {
            let id = child.process.id;
            !pending.contains(&id)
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
                    None => job.members.iter().any(|p| p.id == child.process.id) || job.shares(child),
                })
                .collect::<Vec<_>>();
            if group.is_empty() {
                if let Some(stopping) = &mut job.stopping_group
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
            if let Some(title) = job.update(group, &mut children, &mut owners) {
                changes.push(ProcessChange::began(call.clone(), &job.owner, title));
            }
            job.signal();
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
                signalled: HashSet::new(),
                stopping_group: None,
            };
            let call = format!("process-{}", sys::random_hex(12));
            if let Some(title) = job.update(vec![first], &mut children, &mut owners) {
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
    fn covered_by(&self, ids: &HashSet<ProcessId>) -> bool {
        matches!(self.source, Source::Discovered(_))
            && !self.members.is_empty()
            && self.members.iter().all(|member| ids.contains(&member.id))
    }

    fn inherit_stop(&mut self, server: Self) {
        if server.stop > self.stop {
            self.signalled.clear();
            self.stop = server.stop;
        }
        if server.stop == self.stop {
            self.signalled.extend(server.signalled);
        }
    }

    fn shares(&self, child: &Child) -> bool {
        child.sockets.keys().any(|key| self.sockets.contains_key(key))
    }

    fn update(
        &mut self,
        mut group: Vec<Child>,
        others: &mut Vec<Child>,
        owners: &mut HashMap<ProcessId, Owner>,
    ) -> Option<String> {
        if let Some(stopping) = &mut self.stopping_group {
            stopping.confirming = false;
        } else if self.stop != Stop::None
            && let Source::Reported(leader) = self.source
            && let Some(session) = group.iter().find_map(|child| {
                (child.process.id == leader && child.group == Some(leader.pid))
                    .then_some(child.session)
                    .flatten()
            })
        {
            self.stopping_group = Some(StoppingGroup {
                leader,
                session,
                confirming: false,
            });
        }
        self.sockets.clear();
        self.members.clear();
        let name = group.first_mut().and_then(|child| child.name.take());
        while !group.is_empty() {
            for child in group.drain(..) {
                owners.insert(child.process.id, self.owner.clone());
                self.sockets.extend(child.sockets);
                self.members.push(child.process);
            }
            group.extend(others.extract_if(.., |child| self.shares(child)));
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
        self.stopping_group.is_some() || self.members.len() > 1 || !self.sockets.is_empty()
    }

    fn signal(&mut self) {
        if matches!(self.source, Source::Checking) || self.stop == Stop::None {
            return;
        }
        for member in self.members.iter().rev() {
            if !self.signalled.contains(&member.id) && member.fd.terminate(self.stop == Stop::Force).is_ok() {
                self.signalled.insert(member.id);
            }
        }
    }

    fn ended(&self, call: &str, owned: bool) -> ProcessChange {
        let fd = self.members.first().map(|member| &member.fd);
        let status = fd
            .filter(|fd| !matches!(self.source, Source::Checking) && fd.has_exited())
            .and_then(PidFd::read_exit_status);
        let (state, detail) = if self.stop != Stop::None && fd.is_some() && !matches!(self.source, Source::Checking) {
            (ActState::Stopped, "Stopped.".into())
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
            processes.observe(scan, found, &mut changes);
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
        use std::io::{BufRead, BufReader};
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};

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

        processes.reported("build".into(), worker, Owner { turn: 1, helper: None });
        let found = scan(&processes);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].process.id.pid, worker);
        checked(&mut processes, found);
        assert!(processes.changes().is_empty());
        assert!(matches!(processes.running["build"].source, Source::Reported(_)));
        drop(adapter.stdin.take());
        assert!(adapter.wait().unwrap().success());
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
            processes.observe(scan, found, &mut changes);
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

    #[test]
    fn stop_reaches_a_reported_jobs_descendants_and_spares_a_separate_job() {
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
        checked(&mut processes, scan());
        processes.changes();
        let status = jobs.each_mut().map(|j| {
            drop(j.stdin.take());
            j.wait().unwrap().success()
        });
        assert_eq!(status, [false, false, false, true]);
    }

    #[test]
    fn a_stopped_group_keeps_only_its_own_adopted_workers_after_the_leader_exits() {
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};

        let mut processes = Processes::default();
        processes.begin(1);
        processes.command(1, None);
        let run = |group| {
            Command::new("cat")
                .process_group(group)
                .stdin(Stdio::piped())
                .spawn()
                .unwrap()
        };
        let mut leader = run(0);
        let root = leader.id();
        let mut jobs = [run(root as i32), run(root as i32), run(0)];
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

    #[test]
    fn a_scope_check_during_shutdown_does_not_send_a_second_termination_signal() {
        use std::io::{BufRead, BufReader, Write};
        use std::process::{Command, Stdio};

        let mut processes = Processes::default();
        processes.begin(1);
        let mut job = Command::new("python3")
            .args([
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
