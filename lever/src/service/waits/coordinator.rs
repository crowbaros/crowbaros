use super::super::machine_events::{MachineEvent, MachineEvents, Sequenced};
use super::super::shares::{AnswerShareCtx, PendingInputOp};
use super::spec::{
    EventMatcher, MAX_BUFFERED_EVENTS, MAX_PIDFDS_PER_WAIT, PROCESS_RESCAN_INTERVAL, SequencedProcessEvent,
    SequencedWindowEvent,
};
use crate::agent_ops::PendingDrawWait;
use crate::sys::{self, PidFd, ProcEvent, ProcEvents, ProcessExitStatus};
use crate::wayland::{ThreadContextWatcher, WindowEvent};
use std::collections::{HashMap, HashSet, VecDeque};
use std::os::fd::RawFd;
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub(super) struct WatchedPid {
    pub(super) pid_only: bool,
    pub(super) pidfd: PidFd,
    pub(super) start_time: Option<u64>,
    pub(super) command: Option<String>,
}

/// A process Lever follows through the kernel's process events because it is
/// a thread's: a fork by it is the thread's too.
pub(super) struct FollowedProcess {
    pid_only: bool,
    start_time: Option<u64>,
    command: Option<String>,
    /// The thread's harness. Its children are the thread's, and its own end
    /// is not an event.
    harness: bool,
    /// The process is over. It is followed until the kernel's events are
    /// next read to their end, since a fork of its own may still wait there.
    over: bool,
}

/// One in-flight asynchronous event `wait` MCP tool call parked on Lever's poll loop.
pub(super) struct ActiveWait {
    pub(super) peer_id: u64,
    pub(super) thread_id: String,
    pub(super) turn: u64,
    pub(super) subagent_id: Option<String>,
    pub(super) matcher: EventMatcher,
    pub(super) started_at: Instant,
    pub(super) deadline: Duration,
    /// True for a window wait when this thread's scoped context watcher was not
    /// established before the turn started, so early-turn window events before
    /// the late bind could have been absorbed into its initial snapshot.
    pub(super) baseline_incomplete: bool,
    /// Watched `pidfd`s for `process_exited` waits.
    pub(super) watched_pids: Vec<WatchedPid>,
    /// Last time Lever scanned the thread's control group / process group for
    /// newly spawned processes (only used for unfiltered `process_exited` waits).
    pub(super) last_process_scan: Instant,
    /// The act that shows this wait in the thread's record while it is in
    /// progress. The same act takes the wait's outcome when it ends.
    pub(super) act_call_id: String,
    /// For a wait on a file, the scope of the project files it holds.
    pub(super) file_owner: Option<String>,
    /// Events up to this one came before the wait: for a wait on a file,
    /// which hears only what changes once it waits.
    pub(super) after_seq: Option<u64>,
}

impl ActiveWait {
    fn remaining(&self) -> Duration {
        self.deadline.saturating_sub(self.started_at.elapsed())
    }

    pub(super) fn is_overdue(&self) -> bool {
        self.started_at.elapsed() >= self.deadline
    }
}

/// One in-flight asynchronous `window_drawn` (`crowbar_agent_ops_v1.wait`) call
/// parked on Lever's poll loop so Stop cancels it immediately without waiting
/// for Fulcrum's draw timer.
pub(super) struct ActiveDrawWait {
    pub(super) peer_id: u64,
    pub(super) thread_id: String,
    pub(super) turn: u64,
    pub(super) subagent_id: Option<String>,
    pub(super) op: PendingInputOp,
    pub(super) effective_wait_ms: u64,
    pub(super) pending: PendingDrawWait,
    /// `(reconnect_generation, object_id)` of the ephemeral alias socket on
    /// `fulcrum_wayland`, so cleanup never destroys a reused ID after reconnect.
    pub(super) ephemeral_socket: Option<(u64, u32)>,
    /// Pending share alias to retry on if the primary thread socket returns `NotShared`.
    pub(super) alias_fallback: Option<String>,
    /// Present when this draw wait was resumed from an inline Share card approval.
    pub(super) answer_share: Option<AnswerShareCtx>,
}

/// Manages bounded machine-event buffers, per-thread `crowbar_agent_context_v1`
/// watchers, and active in-turn `wait` tool calls (both event waits and
/// cancellable `window_drawn` waits).
#[derive(Default)]
pub(in super::super) struct WaitCoordinator {
    next_seq: u64,
    /// Per-thread `crowbar_agent_context_v1` watchers connected to each thread's
    /// dedicated Fulcrum Wayland socket.
    pub(super) thread_watchers: HashMap<String, ThreadContextWatcher>,
    /// Window events seen on each thread's own `ThreadContextWatcher`.
    thread_window_events: HashMap<String, VecDeque<SequencedWindowEvent>>,
    /// Process exit events attributed to each thread (from subreaper `waitpid`
    /// and `pidfd` completion).
    pub(super) process_events: HashMap<String, VecDeque<SequencedProcessEvent>>,
    /// Sequence watermark established right before each thread's current turn
    /// is dispatched; unfiltered and window waits only match events with
    /// `seq > turn_start_seq[thread_id]`.
    turn_start_seq: HashMap<String, u64>,
    /// Threads whose scoped `crowbar_agent_context_v1` watcher was established
    /// before their current turn was dispatched (complete turn window baseline).
    turn_window_primed: HashSet<String>,
    /// Exact window event sequence numbers already delivered to a wait for each
    /// thread, so resolving one parked wait never discards earlier unmatched
    /// events for another concurrent wait.
    consumed_window_seqs: HashMap<String, HashSet<u64>>,
    /// Exact process event sequence numbers already delivered to a wait for
    /// each thread.
    consumed_process_seqs: HashMap<String, HashSet<u64>>,
    /// Process instances `(pid, start_time)` already delivered for each thread,
    /// kept independently of the 64-event ring buffer so an unreaped zombie can
    /// never be delivered a second time after newer exits evict its buffer slot.
    delivered_process_instances: HashMap<String, HashSet<(u32, u64)>>,
    /// The kernel's process events, open while a `process_exited` wait with
    /// no `pid` is parked. Looking at a thread's processes every
    /// `PROCESS_RESCAN_INTERVAL` misses one that starts, ends and is waited
    /// for by its own parent in between; the kernel reports each.
    pub(super) proc_events: Option<ProcEvents>,
    /// The processes followed for each thread with such a wait, by process ID.
    pub(super) followed: HashMap<String, HashMap<u32, FollowedProcess>>,
    /// Threads whose `followed` may hold a process that ended unseen, because
    /// the kernel dropped events. The next look at the thread puts it right.
    followed_stale: HashSet<String>,
    /// Active in-turn event waits parked awaiting an event, timeout, or Stop.
    pub(super) active: Vec<ActiveWait>,
    /// Active in-turn `window_drawn` waits parked awaiting Fulcrum or Stop.
    pub(super) active_draws: Vec<ActiveDrawWait>,
    pub(super) threads: Vec<super::thread::ThreadWait>,
    /// Events from Base and the threads' projects (#591).
    pub(super) machine: MachineEvents,
}

#[cfg(any(test, feature = "test-support"))]
impl super::super::Service {
    pub fn wait_baseline_before_event_for_test(&mut self, thread: &str) -> Option<u64> {
        self.waits.alloc_seq();
        self.waits.turn_start_seq.get(thread).copied()
    }
}

impl WaitCoordinator {
    /// The sequence number the next event gets, less one: an event that comes
    /// after now has a higher one.
    pub(in super::super) fn current_seq(&self) -> u64 {
        self.next_seq
    }

    pub(in super::super) fn has_unseen_events(&self, thread_id: &str, matcher: &EventMatcher, seen: u64) -> bool {
        match matcher {
            EventMatcher::WindowOpened { .. } | EventMatcher::WindowClosed { .. } => self
                .thread_window_events
                .get(thread_id)
                .and_then(VecDeque::back)
                .is_some_and(|event| event.seq > seen),
            EventMatcher::FileChanged { .. } => self.machine.has_file_event_after(thread_id, seen),
            EventMatcher::ServiceStarted { .. } | EventMatcher::ServiceFailed { .. } => {
                self.machine.has_service_event_after(seen)
            }
            EventMatcher::NotificationArrived { .. } => self.machine.has_notification_after(seen),
            EventMatcher::ProcessExited { .. } => false,
        }
    }

    /// The window events seen for `thread_id` after `seq`, oldest first, with
    /// their sequence numbers. In-turn waits taking them takes nothing here.
    pub(in super::super) fn window_events_after(&self, thread_id: &str, seq: u64) -> Vec<(u64, WindowEvent)> {
        self.thread_window_events.get(thread_id).map_or_default(|buf| {
            buf.iter()
                .filter(|ev| ev.seq > seq)
                .map(|ev| (ev.seq, ev.event.clone()))
                .collect()
        })
    }

    /// The exit Lever saw of `pid`, when it was the process that started at
    /// `start_time`.
    pub(in super::super) fn seen_exit(
        &self,
        thread_id: &str,
        pid: u32,
        start_time: Option<u64>,
    ) -> Option<SequencedProcessEvent> {
        self.process_events
            .get(thread_id)?
            .iter()
            .rev()
            .find(|ev| {
                ev.pid == pid
                    && match (ev.start_time, start_time) {
                        (Some(a), Some(b)) => a == b,
                        _ => true,
                    }
            })
            .cloned()
    }

    /// Whether an in-turn wait on a service is parked.
    pub(in super::super) fn has_service_wait(&self) -> bool {
        self.active.iter().any(|w| w.matcher.is_service())
    }

    /// The threads with an in-turn wait on a file.
    pub(in super::super) fn file_threads(&self) -> HashSet<String> {
        self.active
            .iter()
            .filter(|w| matches!(w.matcher, EventMatcher::FileChanged { .. }))
            .map(|w| w.thread_id.clone())
            .collect()
    }

    /// The scopes of the project files the in-turn waits hold.
    pub(in super::super) fn file_owners(&self) -> HashSet<String> {
        self.active.iter().filter_map(|w| w.file_owner.clone()).collect()
    }

    /// The first event from Base or the thread's project an in-turn wait
    /// matches, after its turn began, and not taken by another wait.
    pub(super) fn find_buffered_machine_match(
        &mut self,
        thread_id: &str,
        matcher: &EventMatcher,
        after_seq: Option<u64>,
    ) -> Option<MachineEvent> {
        let turn_start = self.turn_start_seq.get(thread_id).copied().unwrap_or(0);
        let min_seq = after_seq.map_or(turn_start, |after| after.max(turn_start));
        let consumed = self.machine.consumed.get(thread_id);
        let found = self
            .machine
            .events_after(thread_id, min_seq)
            .into_iter()
            .find(|ev| !consumed.is_some_and(|s| s.contains(&ev.seq)) && matcher.matches_machine_event(&ev.event))
            .cloned()?;
        let taken = self.machine.consumed.entry(thread_id.to_string()).or_default();
        taken.insert(found.seq);
        // Prune consumed sequence numbers already evicted from the event buffers.
        if taken.len() > MAX_BUFFERED_EVENTS * 4 {
            let live: HashSet<u64> = self.machine.events_after(thread_id, 0).iter().map(|e| e.seq).collect();
            if let Some(taken) = self.machine.consumed.get_mut(thread_id) {
                taken.retain(|seq| live.contains(seq));
            }
        }
        Some(found.event)
    }

    pub(in super::super) fn has_thread_watcher(&self, thread_id: &str) -> bool {
        self.thread_watchers.contains_key(thread_id)
    }

    pub(in super::super) fn alloc_seq(&mut self) -> u64 {
        self.next_seq += 1;
        self.next_seq
    }

    /// Reads what Base and the projects say changed, and numbers each new
    /// event.
    pub(in super::super) fn drain_machine_sources(&mut self, project_root: &dyn Fn(&str) -> Result<PathBuf, String>) {
        let next_seq = &mut self.next_seq;
        self.machine.drain_sources(
            &mut || {
                *next_seq += 1;
                *next_seq
            },
            project_root,
        );
    }

    /// Reads all that waits from Base and the projects, even past one
    /// wake's bound, and numbers each new event.
    pub(in super::super) fn drain_machine_sources_fully(
        &mut self,
        project_root: &dyn Fn(&str) -> Result<PathBuf, String>,
    ) {
        let next_seq = &mut self.next_seq;
        self.machine.drain_sources_fully(
            &mut || {
                *next_seq += 1;
                *next_seq
            },
            project_root,
        );
    }

    /// Where Base's service report is.
    pub(in super::super) fn set_services_report(&mut self, path: PathBuf) {
        self.machine.set_report_path(path);
    }

    /// Starts reading Base's service report, when Lever was given one.
    pub(in super::super) fn ensure_services_report(&mut self) -> Result<(), String> {
        self.machine.ensure_services_report()
    }

    /// Keeps that the shell was given a notification by `app`, and says
    /// whether it is the first since Lever started.
    pub(in super::super) fn notified(&mut self, app: String, at: i64) -> bool {
        let seq = self.alloc_seq();
        self.machine.notified(seq, app, at)
    }

    /// Whether the project files a wait covers are watched for `owner`.
    pub(in super::super) fn has_file_scope(&self, owner: &str) -> bool {
        self.machine.has_file_scope(owner)
    }

    /// Watches what a wait on `rel` under `root`, the project folder of
    /// `thread_id`, covers, for `owner`.
    pub(in super::super) fn add_file_scope(
        &mut self,
        owner: &str,
        thread_id: &str,
        root: PathBuf,
        rel: Option<&str>,
    ) -> Result<(), String> {
        self.machine.add_file_scope(owner, thread_id, root, rel)
    }

    /// Stops watching the files of `thread_id`'s waits.
    pub(in super::super) fn forget_thread_file_scopes(&mut self, thread_id: &str) {
        self.machine.forget_thread_file_scopes(thread_id);
    }

    /// Takes the scopes Lever stopped watching because their folder went.
    pub(in super::super) fn take_lost_file_scopes(&mut self) -> HashSet<String> {
        self.machine.take_lost_scopes()
    }

    /// The events from Base and the projects `thread_id` may hear after
    /// `seq`, oldest first.
    pub(in super::super) fn machine_events_after(&self, thread_id: &str, seq: u64) -> Vec<&Sequenced> {
        self.machine.events_after(thread_id, seq)
    }

    fn callers(&self) -> impl Iterator<Item = (&str, u64)> {
        self.active
            .iter()
            .map(|w| (w.thread_id.as_str(), w.turn))
            .chain(self.active_draws.iter().map(|w| (w.thread_id.as_str(), w.turn)))
            .chain(self.threads.iter().map(|w| (w.thread_id.as_str(), w.turn)))
    }

    pub(super) fn count_for_thread(&self, thread: &str) -> usize {
        self.callers().filter(|(id, _)| *id == thread).count()
    }

    pub(in super::super) fn has_work_for_thread(&self, thread_id: &str) -> bool {
        self.callers().any(|(id, _)| id == thread_id)
    }

    pub(in super::super) fn has_work_for_turn(&self, thread_id: &str, turn: u64) -> bool {
        self.callers().any(|owner| owner == (thread_id, turn))
    }

    pub(in super::super) fn active_thread_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.callers().map(|(id, _)| id.to_owned()).collect();
        ids.sort();
        ids.dedup();
        ids
    }

    /// Returns all pollable descriptors held by active waits, active draw waits,
    /// and per-thread `crowbar_agent_context_v1` watchers.
    pub(super) fn poll_fds(&self) -> Vec<RawFd> {
        let mut fds = Vec::new();
        for watcher in self.thread_watchers.values() {
            fds.push(watcher.raw_fd());
        }
        for wait in &self.active {
            for wp in &wait.watched_pids {
                fds.push(wp.pidfd.raw_fd());
            }
        }
        if let Some(events) = &self.proc_events {
            fds.push(events.raw_fd());
        }
        fds.extend(self.machine.poll_fds());
        for draw in &self.active_draws {
            if let Some(fd) = draw.pending.raw_fd() {
                fds.push(fd);
            }
        }
        fds
    }

    /// Earliest wakeup needed by any active wait deadline, draw-wait deadline,
    /// or process rescan.
    pub(in super::super) fn next_timeout(&self) -> Option<Duration> {
        let now = Instant::now();
        let mut earliest = self
            .threads
            .iter()
            .map(|w| w.deadline.saturating_duration_since(now))
            .min();
        for wait in &self.active {
            let rem = wait.remaining();
            earliest = Some(match earliest {
                Some(cur) => cur.min(rem),
                None => rem,
            });
            if wait.matcher.is_unfiltered_process() {
                let rescan = PROCESS_RESCAN_INTERVAL.saturating_sub(wait.last_process_scan.elapsed());
                earliest = Some(match earliest {
                    Some(cur) => cur.min(rescan),
                    None => rescan,
                });
            }
        }
        for draw in &self.active_draws {
            let rem = draw.pending.remaining();
            earliest = Some(match earliest {
                Some(cur) => cur.min(rem),
                None => rem,
            });
        }
        earliest
    }

    /// Advances `thread_id`'s turn baseline when a new turn is about to be
    /// dispatched so earlier turns' events never falsely match unfiltered or
    /// window waits in the new turn.
    pub(super) fn on_turn_started(&mut self, thread_id: &str, window_primed: bool) {
        let seq = self.next_seq;
        self.turn_start_seq.insert(thread_id.to_string(), seq);
        self.consumed_window_seqs.remove(thread_id);
        if window_primed {
            self.turn_window_primed.insert(thread_id.to_string());
        } else {
            self.turn_window_primed.remove(thread_id);
        }
    }

    pub(super) fn is_window_baseline_primed(&self, thread_id: &str) -> bool {
        self.turn_window_primed.contains(thread_id)
    }

    pub(super) fn on_thread_watcher_lost(&mut self, thread_id: &str) {
        self.thread_watchers.remove(thread_id);
        self.turn_window_primed.remove(thread_id);
    }

    /// Resolves an explicit-PID `ESRCH` race after `harvest_reaped_orphans` and
    /// buffered lookup already ran: requires a captured `start_time` so an
    /// already-delivered zombie reaped before `pidfd_open` cannot bypass
    /// `(pid, start_time)` deduplication.
    pub(super) fn record_esrch_exit(
        &mut self,
        thread_id: &str,
        pid: u32,
        start_time: Option<u64>,
        command: Option<String>,
        pid_only: bool,
        matcher: &EventMatcher,
    ) -> Result<Option<SequencedProcessEvent>, String> {
        let Some(st) = start_time else {
            return Err(format!("Process {pid} ended before Lever could verify its identity."));
        };
        self.buffer_process_exit(
            thread_id,
            pid,
            Some(st),
            command,
            ProcessExitStatus {
                exit_code: None,
                signal: None,
            },
            pid_only,
        );
        Ok(self.find_buffered_process_match(thread_id, matcher))
    }

    /// Notes `pids` as `thread_id`'s processes, and `harness_pid` as the
    /// harness whose children are the thread's, for the kernel's process
    /// events to be read against.
    pub(super) fn follow_processes(
        &mut self,
        thread_id: &str,
        harness_pid: Option<u32>,
        pids: &[u32],
        stopping: &HashSet<u32>,
    ) {
        let followed = self.followed.entry(thread_id.to_string()).or_default();
        if self.followed_stale.remove(thread_id) {
            followed.retain(|pid, process| process.harness || pids.contains(pid));
        }
        for &pid in pids {
            let process = followed.entry(pid).or_insert_with(|| FollowedProcess {
                pid_only: false,
                start_time: sys::start_time(pid),
                command: sys::process_command(pid),
                harness: false,
                over: false,
            });
            process.pid_only |= stopping.contains(&pid);
        }
        if let Some(pid) = harness_pid {
            followed.insert(
                pid,
                FollowedProcess {
                    pid_only: false,
                    start_time: None,
                    command: None,
                    harness: true,
                    over: false,
                },
            );
        }
    }

    pub(super) fn read_proc_events(&mut self) {
        let Some(events) = self.proc_events.as_ref() else {
            return;
        };
        let batch = events.read();
        for event in batch.events {
            self.apply_proc_event(event);
        }
        if batch.lost {
            self.followed_stale.extend(self.followed.keys().cloned());
        }
        self.stop_following_processes_that_are_over();
    }

    pub(super) fn process_is_over(&mut self, thread_id: &str, pid: u32) {
        if let Some(process) = self.followed.get_mut(thread_id).and_then(|p| p.get_mut(&pid)) {
            process.over = true;
        }
    }

    /// Run once the kernel's events are read dry: every fork by a process
    /// that was over has been applied by now.
    pub(super) fn stop_following_processes_that_are_over(&mut self) {
        for processes in self.followed.values_mut() {
            processes.retain(|_, process| !process.over);
        }
    }

    pub(super) fn apply_proc_event(&mut self, event: ProcEvent) {
        let thread_of = |followed: &HashMap<String, HashMap<u32, FollowedProcess>>, pid: u32| {
            followed
                .iter()
                .find(|(_, processes)| processes.contains_key(&pid))
                .map(|(thread_id, _)| thread_id.clone())
        };
        match event {
            ProcEvent::Fork { parent, child } => {
                // Drop any stale followed entry for `child` across all threads in case its PID was recycled.
                for processes in self.followed.values_mut() {
                    processes.remove(&child);
                }
                let Some(thread_id) = thread_of(&self.followed, parent) else {
                    return;
                };
                let pid_only = self.followed[&thread_id][&parent].pid_only;
                self.followed.entry(thread_id).or_default().insert(
                    child,
                    FollowedProcess {
                        pid_only,
                        start_time: sys::start_time(child),
                        command: sys::process_command(child),
                        harness: false,
                        over: false,
                    },
                );
            }
            ProcEvent::Exec { pid } => {
                for processes in self.followed.values_mut() {
                    if let Some(process) = processes.get_mut(&pid)
                        && !process.harness
                    {
                        process.command = sys::process_command(pid);
                    }
                }
            }
            ProcEvent::Exit { pid, status } => {
                let Some(thread_id) = thread_of(&self.followed, pid) else {
                    return;
                };
                let Some(process) = self.followed.get(&thread_id).and_then(|p| p.get(&pid)) else {
                    return;
                };
                let harness = process.harness;
                let pid_only = process.pid_only;
                // Prefer cached command fallback when `/proc` is already gone after exit.
                let command = sys::process_command(pid).or_else(|| process.command.clone());
                let start_time = process.start_time.or_else(|| sys::start_time(pid));
                // Keep following a multithreaded process via pidfd after its main thread exits until all threads end.
                if !harness && !sys::is_mcp_bridge_process(pid, command.as_deref()) && sys::has_other_threads(pid) {
                    let holds = |wait: &ActiveWait| wait.watched_pids.iter().any(|wp| wp.pidfd.pid() == pid);
                    let mut held = self.active.iter().any(holds);
                    let mut gone = false;
                    for wait in self
                        .active
                        .iter_mut()
                        .filter(|wait| wait.thread_id == thread_id && wait.matcher.is_unfiltered_process())
                    {
                        if holds(wait) || wait.watched_pids.len() >= MAX_PIDFDS_PER_WAIT {
                            continue;
                        }
                        match PidFd::open(pid) {
                            Ok(pidfd) => {
                                held = true;
                                wait.watched_pids.push(WatchedPid {
                                    pid_only,
                                    pidfd,
                                    start_time,
                                    command: command.clone(),
                                });
                            }
                            Err(err) if err.raw_os_error() == Some(libc::ESRCH) => {
                                gone = true;
                                break;
                            }
                            Err(_) => {}
                        }
                    }
                    // Defer exit recording to the pidfd when other threads keep the process alive.
                    if held || !gone {
                        return;
                    }
                }
                // Mark over rather than removing immediately so trailing fork events in this read batch still attribute.
                self.process_is_over(&thread_id, pid);
                if !harness && !sys::is_mcp_bridge_process(pid, command.as_deref()) {
                    self.buffer_process_exit(&thread_id, pid, start_time, command, status, pid_only);
                }
            }
        }
    }

    /// Stops following a thread's processes once no `process_exited` wait
    /// with no `pid` is parked for it, and closes the kernel's process events
    /// once none is parked at all.
    pub(super) fn stop_following_idle_threads(&mut self) {
        let active = &self.active;
        self.followed.retain(|thread_id, _| {
            active
                .iter()
                .any(|wait| wait.thread_id == *thread_id && wait.matcher.is_unfiltered_process())
        });
        if self.followed.is_empty() {
            self.proc_events = None;
            self.followed_stale.clear();
        }
    }

    /// Drops per-thread watchers, buffers, and baselines when a thread is
    /// archived or deleted.
    pub(in super::super) fn drop_thread(&mut self, thread_id: &str) {
        self.thread_watchers.remove(thread_id);
        self.thread_window_events.remove(thread_id);
        self.process_events.remove(thread_id);
        self.turn_start_seq.remove(thread_id);
        self.turn_window_primed.remove(thread_id);
        self.consumed_window_seqs.remove(thread_id);
        self.consumed_process_seqs.remove(thread_id);
        self.delivered_process_instances.remove(thread_id);
        self.followed.remove(thread_id);
        self.followed_stale.remove(thread_id);
        self.machine.drop_thread(thread_id);
    }

    /// Drops all per-thread Fulcrum context watchers when Fulcrum restarts or
    /// reconnects (their thread sockets have been recreated).
    pub(in super::super) fn on_fulcrum_reconnected(&mut self) {
        self.thread_watchers.clear();
        self.thread_window_events.clear();
        self.consumed_window_seqs.clear();
        self.turn_window_primed.clear();
    }

    pub(super) fn record_thread_window_events(&mut self, thread_id: &str, events: Vec<WindowEvent>) {
        if events.is_empty() {
            return;
        }
        let mut allocated = Vec::with_capacity(events.len());
        for ev in events {
            let seq = self.alloc_seq();
            allocated.push(SequencedWindowEvent { seq, event: ev });
        }
        let buf = self.thread_window_events.entry(thread_id.to_string()).or_default();
        let mut consumed = self.consumed_window_seqs.get_mut(thread_id);
        for ev in allocated {
            while buf.len() >= MAX_BUFFERED_EVENTS {
                if let Some(evicted) = buf.pop_front()
                    && let Some(set) = consumed.as_deref_mut()
                {
                    set.remove(&evicted.seq);
                }
            }
            buf.push_back(ev);
        }
    }

    #[cfg(test)]
    pub(super) fn record_process_exit(
        &mut self,
        thread_id: &str,
        pid: u32,
        start_time: Option<u64>,
        command: Option<String>,
        status: ProcessExitStatus,
    ) {
        self.buffer_process_exit(thread_id, pid, start_time, command, status, false);
    }

    pub(super) fn buffer_process_exit(
        &mut self,
        thread_id: &str,
        pid: u32,
        start_time: Option<u64>,
        command: Option<String>,
        status: ProcessExitStatus,
        pid_only: bool,
    ) {
        // Suppress re-observing delivered `(pid, start_time)` zombies even after eviction from the 64-entry buffer.
        if let Some(st) = start_time
            && self
                .delivered_process_instances
                .get(thread_id)
                .is_some_and(|set| set.contains(&(pid, st)))
        {
            return;
        }
        let consumed = self.consumed_process_seqs.get(thread_id);
        let buf = self.process_events.entry(thread_id.to_string()).or_default();
        // Merge duplicate unconsumed exits (subreaper + pidfd); only suppress consumed matches with identical known start_times.
        if let Some(existing) = buf.iter_mut().rev().find(|e| {
            if e.pid != pid {
                return false;
            }
            let is_consumed = consumed.is_some_and(|s| s.contains(&e.seq));
            match (e.start_time, start_time) {
                (Some(a), Some(b)) => a == b,
                _ => !is_consumed,
            }
        }) {
            existing.pid_only |= pid_only;
            if existing.start_time.is_none() && start_time.is_some() {
                existing.start_time = start_time;
            }
            if existing.status.exit_code.is_none() && existing.status.signal.is_none() {
                existing.status = status;
            }
            if existing.command.is_none() && command.is_some() {
                existing.command = command;
            }
            self.trim_process_exits(thread_id, pid_only);
            return;
        }
        let seq = self.alloc_seq();
        let buf = self.process_events.entry(thread_id.to_string()).or_default();
        buf.push_back(SequencedProcessEvent {
            seq,
            pid,
            pid_only,
            start_time,
            command,
            status,
        });
        self.trim_process_exits(thread_id, pid_only);
    }

    fn trim_process_exits(&mut self, thread_id: &str, pid_only: bool) {
        let Some(buf) = self.process_events.get_mut(thread_id) else {
            return;
        };
        let mut consumed = self.consumed_process_seqs.get_mut(thread_id);
        while buf.len() > MAX_BUFFERED_EVENTS {
            let available = buf
                .iter()
                .position(|event| consumed.as_ref().is_some_and(|set| set.contains(&event.seq)));
            let same = |event: &SequencedProcessEvent| event.pid_only == pid_only;
            let Some(index) = available.or_else(|| {
                (buf.iter().filter(|event| same(event)).count() > MAX_BUFFERED_EVENTS)
                    .then(|| buf.iter().position(same))
                    .flatten()
            }) else {
                break;
            };
            if let Some(evicted) = buf.remove(index)
                && let Some(set) = consumed.as_deref_mut()
            {
                set.remove(&evicted.seq);
            }
        }
    }

    pub(super) fn find_buffered_window_match(
        &mut self,
        thread_id: &str,
        matcher: &EventMatcher,
    ) -> Option<WindowEvent> {
        let min_seq = self.turn_start_seq.get(thread_id).copied().unwrap_or(0);
        let consumed = self.consumed_window_seqs.get(thread_id);
        let buf = self.thread_window_events.get(thread_id)?;
        let found = buf
            .iter()
            .find(|ev| {
                ev.seq > min_seq
                    && !consumed.is_some_and(|s| s.contains(&ev.seq))
                    && matcher.matches_window_event(&ev.event)
            })
            .cloned()?;
        self.consumed_window_seqs
            .entry(thread_id.to_string())
            .or_default()
            .insert(found.seq);
        Some(found.event)
    }

    pub(super) fn find_buffered_process_match(
        &mut self,
        thread_id: &str,
        matcher: &EventMatcher,
    ) -> Option<SequencedProcessEvent> {
        let min_seq = self.turn_start_seq.get(thread_id).copied().unwrap_or(0);
        let consumed = self.consumed_process_seqs.get(thread_id);
        let explicit_pid = matches!(matcher, EventMatcher::ProcessExited { pid: Some(_), .. });
        let buf = self.process_events.get(thread_id)?;
        let is_unconsumed = |ev: &SequencedProcessEvent| !consumed.is_some_and(|s| s.contains(&ev.seq));
        let found = if explicit_pid {
            // For explicit PIDs, prefer current-turn exits, falling back to prior buffered exits (e.g. pre-turn background jobs).
            buf.iter()
                .rev()
                .find(|ev| ev.seq > min_seq && is_unconsumed(ev) && matcher.matches_process_event(ev))
                .or_else(|| {
                    buf.iter()
                        .rev()
                        .find(|ev| is_unconsumed(ev) && matcher.matches_process_event(ev))
                })
                .cloned()?
        } else {
            buf.iter()
                .find(|ev| ev.seq > min_seq && is_unconsumed(ev) && matcher.matches_process_event(ev))
                .cloned()?
        };
        self.consumed_process_seqs
            .entry(thread_id.to_string())
            .or_default()
            .insert(found.seq);
        if let Some(st) = found.start_time {
            let delivered = self
                .delivered_process_instances
                .entry(thread_id.to_string())
                .or_default();
            delivered.insert((found.pid, st));
            // Prune reaped entries from delivered_process_instances while retaining any still-observable zombies.
            if delivered.len() > MAX_BUFFERED_EVENTS * 4 {
                delivered.retain(|&(pid, start)| sys::start_time(pid) == Some(start));
            }
        }
        Some(found)
    }
}
