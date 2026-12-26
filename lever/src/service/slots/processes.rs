use crate::cgroup::CgroupManager;
use crate::sys::{self, PidFd, ProcessExitStatus, WakePipe};
use crowbar_protocol::lever::ActState;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader};
use std::os::fd::RawFd;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

const RECHECK: Duration = Duration::from_secs(1);

#[derive(Clone, Copy)]
struct Prompt {
    turn: u64,
    began: u64,
    command: bool,
}

#[derive(Default)]
pub(super) struct Processes {
    prompt: Option<Prompt>,
    pub(super) end_on_stop: bool,
    next: Option<Instant>,
    scan: Option<Scan>,
    running: HashMap<String, Running>,
    candidates: HashMap<(u32, u64), Prompt>,
}

struct Running {
    fd: Option<PidFd>,
    verify_since: Option<u64>,
    stopping: bool,
    listener: Option<Listener>,
}

struct Scan {
    wake: WakePipe,
    receiver: Receiver<Vec<Child>>,
    prompt: Prompt,
    checking: HashSet<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Listener {
    Tcp(u16),
    Local,
}

struct Child {
    pid: u32,
    started: u64,
    listener: Option<Listener>,
    orphan: bool,
    name: Option<String>,
    fd: PidFd,
}

pub(in crate::service) struct ProcessChange {
    pub(in crate::service) call: String,
    pub(in crate::service) start: Option<(u64, String)>,
    pub(in crate::service) state: ActState,
    pub(in crate::service) detail: Option<String>,
}

impl Processes {
    pub(super) fn begin(&mut self, turn: u64) {
        self.end_on_stop = false;
        self.prompt = Some(Prompt {
            turn,
            began: sys::boot_ticks(),
            command: false,
        });
    }

    pub(super) fn command(&mut self, turn: u64) {
        if let Some(prompt) = self.prompt.as_mut().filter(|prompt| prompt.turn == turn) {
            prompt.command = true;
        }
    }

    pub(super) fn check(&mut self) {
        if self.prompt.is_some() {
            self.next = Some(Instant::now());
        }
    }

    pub(super) fn reported(&mut self, call: String, pid: u32) {
        self.running.entry(call).or_insert_with(|| Running {
            fd: self.prompt.and_then(|_| PidFd::open(pid).ok()),
            verify_since: self.prompt.map(|prompt| prompt.began),
            stopping: false,
            listener: None,
        });
        self.check();
    }

    pub(super) fn has_work(&self) -> bool {
        !self.running.is_empty()
    }

    pub(super) fn stop(&mut self, call: &str, whole_thread: bool) -> bool {
        self.end_on_stop |= whole_thread;
        let Some(running) = self.running.get_mut(call) else {
            return false;
        };
        running.stopping = true;
        self.check();
        true
    }

    pub(super) fn fds(&self) -> impl Iterator<Item = RawFd> + '_ {
        self.scan.iter().map(|scan| scan.wake.fd()).chain(
            self.running
                .values()
                .filter_map(|job| job.fd.as_ref().map(PidFd::raw_fd)),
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
        let Some(prompt) = self.prompt else { return };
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
                let pids = groups.thread_child_pids(&thread, Some(harness), &others);
                let _ = sender.send(children(pids, terminal_helper));
                notify.wake();
            });
        if worker.is_ok() {
            self.next = None;
            self.scan = Some(Scan {
                wake,
                receiver,
                prompt,
                checking,
            });
        } else {
            self.next = Some(Instant::now() + RECHECK);
        }
    }

    pub(super) fn changes(&mut self) -> Vec<ProcessChange> {
        let mut changes = Vec::new();
        self.running.retain(|call, job| {
            if job.fd.as_ref().is_some_and(|fd| !fd.has_exited()) {
                return true;
            }
            changes.push(job.ended(call, false));
            false
        });
        let Some(scan) = self.scan.take() else { return changes };
        match scan.receiver.try_recv() {
            Ok(children) => self.observe(scan, children, &mut changes),
            Err(TryRecvError::Disconnected) => self.check(),
            Err(TryRecvError::Empty) => self.scan = Some(scan),
        }
        changes
    }

    fn observe(&mut self, scan: Scan, children: Vec<Child>, changes: &mut Vec<ProcessChange>) {
        let mut candidates = HashMap::new();
        self.running.retain(|call, job| {
            if !scan.checking.contains(call) {
                return true;
            }
            let Some(fd) = job.fd.as_ref() else { return false };
            let owned = children
                .iter()
                .find(|child| child.pid == fd.pid() && job.verify_since.is_none_or(|began| child.started >= began));
            if owned.is_none()
                || fd.has_exited()
                || job
                    .listener
                    .is_some_and(|listener| owned.and_then(|c| c.listener) != Some(listener))
            {
                changes.push(job.ended(call, owned.is_some()));
                return false;
            }
            job.verify_since = None;
            if job.stopping {
                let _ = fd.terminate();
            }
            true
        });
        for child in children {
            let key = (child.pid, child.started);
            let prompt = self
                .candidates
                .get(&key)
                .copied()
                .or_else(|| self.prompt.filter(|current| current.began <= child.started))
                .unwrap_or(scan.prompt);
            if child.started < prompt.began {
                continue;
            }
            candidates.insert(key, prompt);
            if self
                .running
                .values()
                .any(|job| job.fd.as_ref().is_some_and(|fd| fd.pid() == child.pid))
            {
                continue;
            }
            let title = if let Some(listener) = child.listener {
                match listener {
                    Listener::Tcp(port) => format!("Server on port {port}"),
                    Listener::Local => "Server on a local socket".into(),
                }
            } else if child.orphan && prompt.command {
                child
                    .name
                    .filter(|name| name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b)))
                    .unwrap_or_else(|| "Background command".to_owned())
            } else {
                continue;
            };
            if child.fd.has_exited() {
                continue;
            }
            let call = format!("process-{}", sys::random_hex(12));
            self.running.insert(
                call.clone(),
                Running {
                    fd: Some(child.fd),
                    verify_since: None,
                    stopping: false,
                    listener: child.listener,
                },
            );
            changes.push(ProcessChange {
                call,
                start: Some((prompt.turn, title)),
                state: ActState::Background,
                detail: None,
            });
        }
        self.candidates = candidates;
        if !self.candidates.is_empty() && self.next.is_none() {
            self.next = Some(Instant::now() + RECHECK);
        }
    }
}

impl Running {
    fn ended(&self, call: &str, owned: bool) -> ProcessChange {
        let status = self
            .fd
            .as_ref()
            .filter(|fd| self.verify_since.is_none() && fd.has_exited())
            .and_then(PidFd::read_exit_status);
        let (state, detail) = if self.stopping && self.fd.is_some() && self.verify_since.is_none() {
            (ActState::Failed, "Stopped.".into())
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
        } else if self.listener.is_some() && owned {
            (ActState::Done, "The server stopped listening.".into())
        } else {
            (ActState::Failed, "Lever couldn’t check how the command ended.".into())
        };
        ProcessChange {
            call: call.into(),
            start: None,
            state,
            detail: Some(detail),
        }
    }
}

fn children(pids: Vec<u32>, terminal_helper: &[&str]) -> Vec<Child> {
    let mut sockets = HashMap::new();
    let mut children = Vec::new();
    for pid in pids {
        let Ok(fd) = PidFd::open(pid) else { continue };
        let Some(started) = sys::start_time(pid) else { continue };
        let name = sys::process_command(pid);
        if sys::is_harness_helper(pid, name.as_deref(), terminal_helper) {
            continue;
        }
        children.push(Child {
            pid,
            name,
            fd,
            started,
            listener: None,
            orphan: sys::parent_pid(pid) == Some(std::process::id()),
        });
        let Ok(entries) = fs::read_dir(format!("/proc/{pid}/fd")) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(link) = fs::read_link(entry.path()) else {
                continue;
            };
            if let Some(inode) = link.to_str().and_then(socket_inode) {
                sockets.insert(inode, children.len() - 1);
            }
        }
    }
    if !sockets.is_empty() {
        for table in ["/proc/net/tcp", "/proc/net/tcp6", "/proc/net/unix"] {
            let Ok(file) = fs::File::open(table) else { continue };
            let parse = if table == "/proc/net/unix" {
                local_listener
            } else {
                tcp_listener
            };
            for row in BufReader::new(file).split(b'\n').map_while(Result::ok) {
                if let Some((inode, listener)) = parse(&String::from_utf8_lossy(&row))
                    && let Some(&child) = sockets.get(&inode)
                {
                    children[child].listener.get_or_insert(listener);
                }
            }
        }
    }
    children
}

fn socket_inode(link: &str) -> Option<u64> {
    link.strip_prefix("socket:[")?.strip_suffix(']')?.parse().ok()
}

fn local_listener(row: &str) -> Option<(u64, Listener)> {
    let mut fields = row.split_whitespace();
    let flags = u32::from_str_radix(fields.nth(3)?, 16).ok()?;
    if flags & 0x10000 == 0 || !matches!(fields.next()?, "0001" | "0005") || fields.next()? != "01" {
        return None;
    }
    Some((fields.next()?.parse().ok()?, Listener::Local))
}

fn tcp_listener(row: &str) -> Option<(u64, Listener)> {
    let mut fields = row.split_whitespace();
    let (_, port) = fields.nth(1)?.rsplit_once(':')?;
    if fields.nth(1)? != "0A" {
        return None;
    }
    let inode = fields.nth(5)?.parse().ok()?;
    Some((inode, Listener::Tcp(u16::from_str_radix(port, 16).ok()?)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn a_scan_in_flight_cannot_attach_a_later_turns_server_to_an_earlier_one() {
        use std::process::{Command, Stdio};

        let mut server = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
        let pid = server.id();
        let started = sys::start_time(pid).unwrap();
        for (second, owner) in [(started + 1, 1), (started, 2), (started - 1, 2)] {
            let mut processes = Processes::default();
            processes.begin(1);
            processes.prompt.as_mut().unwrap().began = started - 2;
            let scan = Scan {
                wake: WakePipe::new().unwrap(),
                receiver: mpsc::channel().1,
                prompt: processes.prompt.unwrap(),
                checking: HashSet::new(),
            };
            processes.begin(2);
            processes.prompt.as_mut().unwrap().began = second;
            let mut found = children(vec![pid], &[]);
            found[0].listener = Some(Listener::Local);
            let mut changes = Vec::new();
            processes.observe(scan, found, &mut changes);
            assert_eq!(changes.len(), 1);
            assert_eq!(changes[0].start.as_ref().unwrap().0, owner);
        }
        drop(server.stdin.take());
        assert!(server.wait().unwrap().success());
    }

    #[test]
    fn scoped_stop_never_signals_an_unrelated_or_pre_existing_process() {
        use std::process::{Command, Stdio};

        for member in [false, true] {
            let mut other = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
            let pid = other.id();
            let mut processes = Processes::default();
            processes.begin(1);
            processes.prompt.as_mut().unwrap().began = sys::start_time(pid).unwrap() + u64::from(member);
            processes.reported("job".into(), pid);
            assert!(processes.stop("job", false));
            let scan = Scan {
                wake: WakePipe::new().unwrap(),
                receiver: mpsc::channel().1,
                prompt: processes.prompt.unwrap(),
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

    proptest! {
        #[test]
        fn local_listeners_exclude_connected_sockets_and_datagrams(
            inode in 1..=u64::MAX, kind in 1..=5u8, state in 1..=4u8, accepts in any::<bool>()
        ) {
            let flags = if accepts { "00010000" } else { "00000000" };
            let row = format!("0000000000000000: 00000002 00000000 {flags} {kind:04X} {state:02X} {inode} some path");
            let listener = accepts && matches!(kind,1 | 5) && state == 1;
            prop_assert_eq!(local_listener(&row), listener.then_some((inode,Listener::Local)));
        }

        #[test]
        fn only_listening_sockets_supply_a_port(
            inode in 1..=u64::MAX, port in 1..=u16::MAX,
            state in prop_oneof![Just(10u8),any::<u8>()], v6 in any::<bool>()
        ) {
            let address = if v6 { "00000000000000000000000000000000" } else { "0100007F" };
            let row = format!("   0: {address}:{port:04X} {address}:0000 {state:02X} 00000000:00000000 00:00000000 00000000  1000 0 {inode} 1");
            prop_assert_eq!(tcp_listener(&row), (state == 10).then_some((inode,Listener::Tcp(port))));
            prop_assert_eq!(socket_inode(&format!("socket:[{inode}]")), Some(inode));
            prop_assert_eq!(socket_inode(&format!("pipe:[{inode}]")), None);
        }
    }
}
