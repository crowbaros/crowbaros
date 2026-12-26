use crate::cgroup::CgroupManager;
use crate::sys::{self, PidFd, ProcessExitStatus, WakePipe};
use crowbar_protocol::lever::ActState;
use std::collections::{HashMap, HashSet};
use std::os::fd::RawFd;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

mod scan;
use scan::{Child, Listener, Process, ProcessId, children};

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
    running: HashMap<String, Running>,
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
}

enum Source {
    Checking,
    Reported(ProcessId),
    Discovered(String),
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Stop {
    None,
    Asked,
    Force,
}

struct Scan {
    wake: WakePipe,
    receiver: Receiver<Vec<Child>>,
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
                        && job.owner == owner
                        && job
                            .members
                            .iter()
                            .any(|member| member.id == id && !member.fd.has_exited())
                })
                .next()
        {
            self.linked.push(ProcessChange {
                call: server,
                start: None,
                state: ActState::Done,
                detail: Some("Listed with the command that started it.".into()),
                tracked_by: Some(call.clone()),
            });
            job.source = Source::Reported(id);
            job
        } else {
            Running {
                owner,
                source: Source::Checking,
                members: process.into_iter().collect(),
                sockets: HashMap::new(),
                stop: Stop::None,
            }
        };
        self.running.insert(call, job);
        self.check();
    }

    pub(super) fn has_work(&self) -> bool {
        !self.running.is_empty()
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

    pub(super) fn could_own(&self, pid: u32, terminal_helper: &[&str]) -> bool {
        self.prompts
            .first()
            .is_some_and(|prompt| sys::start_time(pid).is_some_and(|start| start >= prompt.began))
            && !sys::is_harness_helper(pid, sys::process_command(pid).as_deref(), terminal_helper)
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
        running.stop = Stop::Force;
        self.check();
        true
    }

    pub(super) fn fds(&self) -> impl Iterator<Item = RawFd> + '_ {
        self.scan.iter().map(|scan| scan.wake.fd()).chain(
            self.running
                .values()
                .filter(|job| {
                    !matches!(job.source, Source::Checking) && (job.sockets.is_empty() || self.scan.is_none())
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
        self.scan.is_some() || self.next.is_some_and(|next| next <= Instant::now())
    }

    pub(super) fn start(
        &mut self,
        groups: &CgroupManager,
        thread: String,
        harness: u32,
        others: Vec<u32>,
        terminal_helper: &'static [&'static str],
    ) {
        let Ok(wake) = WakePipe::new() else {
            self.next = Some(Instant::now() + RECHECK);
            return;
        };
        let checking = self.running.keys().cloned().collect();
        let (sender, receiver) = mpsc::channel();
        let notify = wake.sender();
        let groups = groups.clone();
        let worker = std::thread::Builder::new()
            .name("thread-processes".into())
            .spawn(move || {
                let members = || groups.thread_child_pids(&thread, Some(harness), &others);
                let mut found = children(members(), terminal_helper);
                if !found.is_empty() {
                    let confirmed = members();
                    found.retain(|child| {
                        confirmed.binary_search(&child.process.id.pid).is_ok() || child.process.fd.has_exited()
                    });
                }
                let _ = sender.send(found);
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
                Ok(found) => self.observe(scan, found, &mut changes),
                Err(TryRecvError::Disconnected) => self.check(),
                Err(TryRecvError::Empty) => self.scan = Some(scan),
            }
        }
        self.running.retain(|call, job| {
            if matches!(job.source, Source::Checking) || !job.members.iter().any(|p| p.fd.has_exited()) {
                return true;
            }
            if !job.sockets.is_empty() {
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
                let Some(id) = id.filter(|id| owners.get(id) == Some(&job.owner)) else {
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
            let Some(owner) = owners.get(&id) else { return false };
            !pending.contains(&id)
                && !child.process.fd.has_exited()
                && (reported.contains(&id)
                    || !child.sockets.is_empty()
                    || child.parent == Some(std::process::id()) && self.commands.contains(owner))
        });
        self.running.retain(|call, job| {
            if matches!(job.source, Source::Checking) {
                return true;
            }
            let group = children
                .extract_if(.., |child| {
                    job.members.iter().any(|p| p.id == child.process.id) || job.shares(child)
                })
                .collect::<Vec<_>>();
            if group.is_empty() {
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
    fn shares(&self, child: &Child) -> bool {
        child.sockets.keys().any(|key| self.sockets.contains_key(key))
    }

    fn update(
        &mut self,
        mut group: Vec<Child>,
        others: &mut Vec<Child>,
        owners: &mut HashMap<ProcessId, Owner>,
    ) -> Option<String> {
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
    fn signal(&self) {
        if !matches!(self.source, Source::Checking) && self.stop != Stop::None {
            for member in &self.members {
                let _ = member.fd.terminate(self.stop == Stop::Force);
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

    fn checking(processes: &mut Processes) -> mpsc::Sender<Vec<Child>> {
        let (sender, receiver) = mpsc::channel();
        processes.scan = Some(Scan {
            wake: WakePipe::new().unwrap(),
            receiver,
            checking: processes.running.keys().cloned().collect(),
        });
        sender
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
                sender.send(found).ok().unwrap();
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
        checking(&mut processes).send(children(vec![pid], &[])).ok().unwrap();
        assert!(processes.changes().is_empty());
        processes.command(1, Some("helper"));
        processes.begin(2);
        checking(&mut processes).send(children(vec![pid], &[])).ok().unwrap();
        let changes = processes.changes();
        drop(job.stdin.take());
        assert!(job.wait().unwrap().success());
        assert_eq!(changes.len(), 1);
        let owner = &changes[0].start.as_ref().unwrap().0;
        assert_eq!(owner.turn, 1);
        assert_eq!(owner.helper.as_deref(), Some("helper"));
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
                checking(&mut processes).send(listener()).ok().unwrap();
                let began = processes.changes();
                let discovered = &began[0].call;
                if stopped {
                    assert!(processes.stop(discovered));
                }
                let pending = in_flight.then(|| checking(&mut processes));
                processes.reported("command".into(), pid, Owner { turn: 1, helper: None });
                let scan = pending.unwrap_or_else(|| checking(&mut processes));
                scan.send(listener()).ok().unwrap();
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
                checking(&mut processes).send(Vec::new()).ok().unwrap();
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
        use std::process::{Command, Stdio};

        let mut processes = Processes::default();
        processes.begin(1);
        processes.command(1, None);
        let mut leader = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
        let pid = leader.id();
        let one = || children(vec![pid], &[]);
        checking(&mut processes).send(one()).ok().unwrap();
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
        checking(&mut processes).send(group).ok().unwrap();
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
        checking(&mut processes).send(one()).ok().unwrap();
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
        scan.send(children(vec![job.id()], &[])).ok().unwrap();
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
        checking(&mut processes).send(children(vec![pid], &[])).ok().unwrap();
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
}
