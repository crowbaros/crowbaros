//! In-turn event gathering and waiting for Lever (#590).
//!
//! Lever's unified `wait` MCP tool lets a thread wait within its turn for:
//! - `window_opened`: a window visible in the thread's desktop context opens;
//! - `window_closed`: a window visible in the thread's desktop context closes;
//! - `window_drawn`: a shared window commits a visual change (also invoked by
//!   the backwards-compatible shorthand `wait(id, wait_ms?, capture?)`);
//! - `process_exited`: a non-harness process in the thread's own control group
//!   (falling back to its POSIX process group when cgroups are
//!   unavailable) ends, returning its exit code or terminating signal.
//!
//! - `service_started` / `service_failed`: a service of Base starts or fails;
//! - `notification_arrived`: an app's notification comes, never its text;
//! - `file_changed`: a file in the thread's project folder changes
//!   (`machine_events`, #591).
//!
//! Window events carry only desktop-context metadata (`id`, `app_id`, `title`,
//! `workspace`), never window contents, and are delivered to a thread solely
//! from windows visible in that thread's desktop context. All event waits run
//! asynchronously on Lever's `poll(2)` loop and end immediately on Stop.

mod coordinator;
mod draw;
mod spec;
#[cfg(test)]
mod tests;
mod thread;

pub(super) use coordinator::WaitCoordinator;
pub(super) use spec::{EventMatcher, SequencedProcessEvent, format_process_event_json, format_window_event_json};

use super::Service;
use super::machine_events::format_machine_event_json;
use super::shares::CaptureSite;
use super::wire::{Broadcast, Effects, PeerReply, RequestOutcome, error_reply_for_request, mcp_result, ok_reply};
use crate::fulcrum::{self, FulcrumError};
use crate::mcp;
use crate::sys::{self, PidFd, ProcEvents, ProcessExitStatus};
use crate::wayland::ThreadContextWatcher;
use coordinator::{ActiveWait, WatchedPid};
use crowbar_protocol::lever::ErrorCode;
use serde_json::Value;
use spec::{
    DRAW_WAIT_BRIEF_POLL, EventWaitSpec, MAX_ACTIVE_WAITS_PER_THREAD, MAX_PIDFDS_PER_WAIT, PROCESS_RESCAN_INTERVAL,
    ParsedWait, THREAD_CONTEXT_CONNECT_TIMEOUT, format_event_act_detail, format_timeout_json, parse_wait_args,
};
use std::collections::HashSet;
use std::os::fd::RawFd;
use std::time::{Duration, Instant};

impl Service {
    /// Whether Lever reads the service report now: while a turn works, so a
    /// wait in it hears what changed since it began, or while a wait on a
    /// service is set.
    fn wants_services_report(&self) -> bool {
        self.recorded().any_turn_works() || self.waits.has_service_wait() || self.later.has_service_wait()
    }

    /// When Lever next tries again to read the service report.
    pub(super) fn machine_next_timeout(&self) -> Option<Duration> {
        self.waits.machine.next_timeout(self.wants_services_report())
    }

    /// Keeps reading what a wait needs from Base and the projects, and lets
    /// the rest go.
    pub(super) fn sync_machine_sources(&mut self) {
        let wants_report = self.wants_services_report();
        let later = self.later.file_owners();
        let mut waiting: HashSet<String> = self.waits.file_threads();
        waiting.extend(self.later.file_threads());
        let mut wanted: HashSet<String> = self.waits.file_owners();
        wanted.extend(later.iter().cloned());
        self.waits.machine.sync_sources(wants_report, &later, &waiting, &wanted);
    }

    /// Returns all pollable descriptors held by active waits, active draw waits,
    /// and per-thread `crowbar_agent_context_v1` watchers.
    pub(super) fn wait_source_fds(&self) -> Vec<RawFd> {
        let mut fds = self.waits.poll_fds();
        fds.extend(self.later.poll_fds());
        fds.extend(self.root_ask_wake_fd());
        fds.extend(self.recording_wake_fd());
        fds.extend(self.pending_actions.wake_fd());
        fds
    }

    /// Best-effort primes `thread_id`'s per-thread `crowbar_agent_context_v1`
    /// watcher and establishes the turn's event baseline right before a turn's
    /// prompt is dispatched, so windows opened early in the turn before the
    /// first `wait(on: "window_opened")` call are captured rather than absorbed
    /// into a late initial snapshot.
    pub(super) fn prime_turn_waits(&mut self, thread_id: &str) {
        self.drain_fulcrum_events();
        if !self.waits.thread_watchers.contains_key(thread_id)
            && let Some(path) = self.fulcrum.thread_socket_path(thread_id)
        {
            let _ = self.connect_thread_watcher(thread_id, &path);
        }
        self.drain_thread_watchers();
        self.harvest_reaped_orphans();
        // Start watching Base's service report at turn start so in-turn waits see changes since the turn began.
        self.sync_machine_sources();
        self.drain_machine_sources();
        let primed = self.waits.thread_watchers.contains_key(thread_id);
        self.waits.on_turn_started(thread_id, primed);
    }

    /// Ensures a per-thread `ThreadContextWatcher` is connected to `thread_id`'s
    /// Wayland socket. Window waits fail closed whenever this scoped watcher
    /// cannot be established so a thread never receives manager-only events.
    pub(super) fn ensure_thread_context_watcher(&mut self, thread_id: &str) -> Result<(), String> {
        if !self.fulcrum.is_configured() {
            return Err("Window events are not available right now: Fulcrum is not connected.".to_string());
        }
        self.fulcrum.drain_events();
        self.sync_fulcrum_wayland_generation();

        if self.waits.thread_watchers.contains_key(thread_id) {
            return Ok(());
        }

        let sock_path = match self.operation_socket(thread_id, fulcrum::SNAPSHOT_TIMEOUT) {
            Some(Ok(path)) => path,
            Some(Err(err)) => {
                self.sync_fulcrum_wayland_generation();
                return Err(format!("Window events are not available right now: {err}"));
            }
            None => return Err("Window events are not available right now: Fulcrum is not connected.".to_string()),
        };
        self.sync_fulcrum_wayland_generation();

        self.connect_thread_watcher(thread_id, &sock_path)
    }

    fn connect_thread_watcher(&mut self, thread_id: &str, path: &std::path::Path) -> Result<(), String> {
        match ThreadContextWatcher::connect(path, THREAD_CONTEXT_CONNECT_TIMEOUT) {
            Ok(watcher) => {
                self.waits.thread_watchers.insert(thread_id.to_string(), watcher);
                Ok(())
            }
            Err(err) => Err(format!("Window events are not available right now: {err}")),
        }
    }

    /// Handles a `wait` MCP tool call: routes `window_drawn` (including the
    /// legacy `wait(id, wait_ms?, capture?)` form) through an asynchronous,
    /// Stop-cancellable `crowbar_agent_ops_v1.wait`, and handles
    /// `window_opened`, `window_closed`, and `process_exited` asynchronously
    /// via [`WaitCoordinator`].
    pub(super) fn handle_mcp_wait_tool(
        &mut self,
        peer_id: u64,
        thread_id: &str,
        turn: u64,
        subagent_id: Option<String>,
        arguments: &Value,
    ) -> RequestOutcome {
        let parsed = match parse_wait_args(arguments) {
            Ok(p) => p,
            Err(msg) => {
                let broadcasts =
                    self.record_failed_input_parse_act(thread_id, turn, subagent_id.as_deref(), mcp::TOOL_WAIT, &msg);
                return RequestOutcome {
                    reply: Some(mcp_result(false, msg, None)),
                    subscribe: None,
                    broadcasts,
                };
            }
        };

        let uses_desktop = match &parsed {
            ParsedWait::WindowDrawn(_) => true,
            ParsedWait::Event(spec) => spec.matcher.is_window(),
        };
        if uses_desktop && let Err(message) = self.record().keep_turn_private(thread_id, turn) {
            return RequestOutcome {
                reply: Some(mcp_result(false, message, None)),
                ..Default::default()
            };
        }
        match parsed {
            ParsedWait::WindowDrawn(op) => self.start_draw_wait(peer_id, thread_id, turn, subagent_id, op, None),
            ParsedWait::Event(spec) => self.start_event_wait(peer_id, thread_id, turn, subagent_id, spec),
        }
    }

    fn start_event_wait(
        &mut self,
        peer_id: u64,
        thread_id: &str,
        turn: u64,
        subagent_id: Option<String>,
        spec: EventWaitSpec,
    ) -> RequestOutcome {
        let active_for_thread = self.waits.count_for_thread(thread_id);
        if active_for_thread >= MAX_ACTIVE_WAITS_PER_THREAD {
            let msg =
                format!("Too many waits are already active on this thread (limit {MAX_ACTIVE_WAITS_PER_THREAD}).");
            let broadcasts = self.record_wait_act(thread_id, turn, subagent_id.as_deref(), &spec.matcher, false, &msg);
            return RequestOutcome {
                reply: Some(mcp_result(false, msg, None)),
                subscribe: None,
                broadcasts,
            };
        }

        if spec.matcher.is_machine() {
            return self.start_machine_wait(peer_id, thread_id, turn, subagent_id, spec);
        }

        if spec.matcher.is_window() {
            if let Err(msg) = self.ensure_thread_context_watcher(thread_id) {
                let broadcasts =
                    self.record_wait_act(thread_id, turn, subagent_id.as_deref(), &spec.matcher, false, &msg);
                return RequestOutcome {
                    reply: Some(mcp_result(false, msg, None)),
                    subscribe: None,
                    broadcasts,
                };
            }
            self.drain_thread_watchers();
            if let Some(ev) = self.waits.find_buffered_window_match(thread_id, &spec.matcher) {
                let payload = format_window_event_json(&ev);
                let detail = format_event_act_detail(&payload);
                let broadcasts =
                    self.record_wait_act(thread_id, turn, subagent_id.as_deref(), &spec.matcher, true, &detail);
                return RequestOutcome {
                    reply: Some(mcp_result(true, payload.to_string(), None)),
                    subscribe: None,
                    broadcasts,
                };
            }
            let baseline_incomplete = !self.waits.is_window_baseline_primed(thread_id);
            if spec.timeout.is_zero() {
                let payload = format_timeout_json(&spec.matcher, 0, baseline_incomplete);
                let detail = format_event_act_detail(&payload);
                let broadcasts =
                    self.record_wait_act(thread_id, turn, subagent_id.as_deref(), &spec.matcher, true, &detail);
                return RequestOutcome {
                    reply: Some(mcp_result(true, payload.to_string(), None)),
                    subscribe: None,
                    broadcasts,
                };
            }
            let (act_call_id, broadcasts) =
                self.record_wait_in_progress(thread_id, turn, subagent_id.as_deref(), &spec.matcher);
            self.waits.active.push(ActiveWait {
                peer_id,
                thread_id: thread_id.to_string(),
                turn,
                subagent_id,
                matcher: spec.matcher,
                started_at: Instant::now(),
                deadline: spec.timeout,
                baseline_incomplete,
                watched_pids: Vec::new(),
                last_process_scan: Instant::now(),
                act_call_id,
                file_owner: None,
                after_seq: None,
            });
            return RequestOutcome {
                reply: None,
                subscribe: None,
                broadcasts,
            };
        }

        self.harvest_reaped_orphans();
        if let Some(ev) = self.waits.find_buffered_process_match(thread_id, &spec.matcher) {
            let payload = format_process_event_json(&ev);
            let detail = format_event_act_detail(&payload);
            let broadcasts =
                self.record_wait_act(thread_id, turn, subagent_id.as_deref(), &spec.matcher, true, &detail);
            return RequestOutcome {
                reply: Some(mcp_result(true, payload.to_string(), None)),
                subscribe: None,
                broadcasts,
            };
        }

        let (harness_pid, other_harnesses) = self.thread_harness_identity(thread_id);
        let mut watched_pids = Vec::new();
        match &spec.matcher {
            EventMatcher::ProcessExited {
                pid: Some(target_pid), ..
            } => {
                // Capture `(start_time, command)` before membership check so a zombie reaped mid-check retains verified identity for ESRCH.
                let pid_only = self.stopping_process(thread_id, *target_pid);
                let pre_start = sys::start_time(*target_pid);
                let pre_cmd = sys::process_command(*target_pid);
                if !self
                    .cgroups
                    .pid_belongs_to_thread(thread_id, *target_pid, harness_pid, &other_harnesses)
                {
                    let msg = format!("Process {target_pid} is not running in this thread's control group.");
                    let broadcasts =
                        self.record_wait_act(thread_id, turn, subagent_id.as_deref(), &spec.matcher, false, &msg);
                    return RequestOutcome {
                        reply: Some(mcp_result(false, msg, None)),
                        subscribe: None,
                        broadcasts,
                    };
                }
                let proc_start = pre_start.or_else(|| sys::start_time(*target_pid));
                let cmd = pre_cmd.or_else(|| sys::process_command(*target_pid));
                match PidFd::open(*target_pid) {
                    Ok(pidfd) => {
                        if pidfd.has_exited() {
                            self.harvest_reaped_orphans();
                            let status = pidfd.read_exit_status().unwrap_or(ProcessExitStatus {
                                exit_code: None,
                                signal: None,
                            });
                            self.waits
                                .buffer_process_exit(thread_id, *target_pid, proc_start, cmd, status, pid_only);
                            if let Some(ev) = self.waits.find_buffered_process_match(thread_id, &spec.matcher) {
                                let payload = format_process_event_json(&ev);
                                let detail = format_event_act_detail(&payload);
                                let broadcasts = self.record_wait_act(
                                    thread_id,
                                    turn,
                                    subagent_id.as_deref(),
                                    &spec.matcher,
                                    true,
                                    &detail,
                                );
                                return RequestOutcome {
                                    reply: Some(mcp_result(true, payload.to_string(), None)),
                                    subscribe: None,
                                    broadcasts,
                                };
                            }
                            // Filtered out or already delivered: fall through to timeout instead of fabricating a match.
                        } else {
                            watched_pids.push(WatchedPid {
                                pid_only,
                                pidfd,
                                start_time: proc_start,
                                command: cmd,
                            });
                        }
                    }
                    Err(err) if err.raw_os_error() == Some(libc::ESRCH) => {
                        // Exited in the race window between membership check and `pidfd_open`.
                        self.harvest_reaped_orphans();
                        if let Some(ev) = self.waits.find_buffered_process_match(thread_id, &spec.matcher) {
                            let payload = format_process_event_json(&ev);
                            let detail = format_event_act_detail(&payload);
                            let broadcasts = self.record_wait_act(
                                thread_id,
                                turn,
                                subagent_id.as_deref(),
                                &spec.matcher,
                                true,
                                &detail,
                            );
                            return RequestOutcome {
                                reply: Some(mcp_result(true, payload.to_string(), None)),
                                subscribe: None,
                                broadcasts,
                            };
                        }
                        match self.waits.record_esrch_exit(
                            thread_id,
                            *target_pid,
                            proc_start,
                            cmd,
                            pid_only,
                            &spec.matcher,
                        ) {
                            Ok(Some(ev)) => {
                                let payload = format_process_event_json(&ev);
                                let detail = format_event_act_detail(&payload);
                                let broadcasts = self.record_wait_act(
                                    thread_id,
                                    turn,
                                    subagent_id.as_deref(),
                                    &spec.matcher,
                                    true,
                                    &detail,
                                );
                                return RequestOutcome {
                                    reply: Some(mcp_result(true, payload.to_string(), None)),
                                    subscribe: None,
                                    broadcasts,
                                };
                            }
                            Ok(None) => {
                                // Filtered out or already delivered for `(target_pid, proc_start)`: fall through to timeout.
                            }
                            Err(msg) => {
                                let broadcasts = self.record_wait_act(
                                    thread_id,
                                    turn,
                                    subagent_id.as_deref(),
                                    &spec.matcher,
                                    false,
                                    &msg,
                                );
                                return RequestOutcome {
                                    reply: Some(mcp_result(false, msg, None)),
                                    subscribe: None,
                                    broadcasts,
                                };
                            }
                        }
                    }
                    Err(err) => {
                        let msg = format!("Could not watch process {target_pid}: {err}");
                        let broadcasts =
                            self.record_wait_act(thread_id, turn, subagent_id.as_deref(), &spec.matcher, false, &msg);
                        return RequestOutcome {
                            reply: Some(mcp_result(false, msg, None)),
                            subscribe: None,
                            broadcasts,
                        };
                    }
                }
            }
            EventMatcher::ProcessExited { pid: None, .. } => {
                self.attach_thread_child_pidfds(thread_id, harness_pid, &other_harnesses, &mut watched_pids);
            }
            _ => unreachable!(),
        }

        if spec.timeout.is_zero() {
            let payload = format_timeout_json(&spec.matcher, 0, false);
            let detail = format_event_act_detail(&payload);
            let broadcasts =
                self.record_wait_act(thread_id, turn, subagent_id.as_deref(), &spec.matcher, true, &detail);
            return RequestOutcome {
                reply: Some(mcp_result(true, payload.to_string(), None)),
                subscribe: None,
                broadcasts,
            };
        }

        if spec.matcher.is_unfiltered_process() {
            if self.waits.proc_events.is_none() {
                self.waits.proc_events = ProcEvents::open().ok();
            }
            if self.waits.proc_events.is_some() {
                // Open ProcEvents before listing thread_child_pids so no child forked during setup can be missed.
                let (pids, stopping) = self.wait_processes(thread_id, harness_pid, &other_harnesses);
                self.waits.follow_processes(thread_id, harness_pid, &pids, &stopping);
            }
        }
        let (act_call_id, broadcasts) =
            self.record_wait_in_progress(thread_id, turn, subagent_id.as_deref(), &spec.matcher);
        self.waits.active.push(ActiveWait {
            peer_id,
            thread_id: thread_id.to_string(),
            turn,
            subagent_id,
            matcher: spec.matcher,
            started_at: Instant::now(),
            deadline: spec.timeout,
            baseline_incomplete: false,
            watched_pids,
            last_process_scan: Instant::now(),
            act_call_id,
            file_owner: None,
            after_seq: None,
        });
        RequestOutcome {
            reply: None,
            subscribe: None,
            broadcasts,
        }
    }

    /// A wait in a turn on a service, a notification, or a file. It fails
    /// closed: when Lever cannot hear such events now, it says so.
    fn start_machine_wait(
        &mut self,
        peer_id: u64,
        thread_id: &str,
        turn: u64,
        subagent_id: Option<String>,
        mut spec: EventWaitSpec,
    ) -> RequestOutcome {
        let refuse = |this: &mut Self, matcher: &EventMatcher, msg: String| {
            let broadcasts = this.record_wait_act(thread_id, turn, subagent_id.as_deref(), matcher, false, &msg);
            RequestOutcome {
                reply: Some(mcp_result(false, msg, None)),
                subscribe: None,
                broadcasts,
            }
        };
        let mut file_owner = None;
        match &spec.matcher {
            m if m.is_service() => {
                if let Err(msg) = self.waits.machine.ensure_services_report() {
                    return refuse(self, &spec.matcher, msg);
                }
            }
            EventMatcher::FileChanged { path } => {
                let rel = match self
                    .thread_project_root(thread_id)
                    .and_then(|root| super::machine_events::project_path(&root, path.as_deref()))
                {
                    Ok(rel) => rel,
                    Err(msg) => return refuse(self, &spec.matcher, msg),
                };
                spec.matcher = EventMatcher::FileChanged { path: rel.clone() };
                let owner = format!("turn-{}", sys::random_hex(6));
                if let Err(msg) = self.add_file_scope(&owner, thread_id, rel.as_deref()) {
                    return refuse(self, &spec.matcher, msg);
                }
                file_owner = Some(owner);
            }
            _ => {}
        }
        self.drain_machine_sources();
        // Only check pre-existing buffered events for service/notification waits; file waits match only post-watch changes.
        if file_owner.is_none()
            && let Some(ev) = self.waits.find_buffered_machine_match(thread_id, &spec.matcher, None)
        {
            let payload = format_machine_event_json(&ev);
            let detail = format_event_act_detail(&payload);
            let broadcasts =
                self.record_wait_act(thread_id, turn, subagent_id.as_deref(), &spec.matcher, true, &detail);
            return RequestOutcome {
                reply: Some(mcp_result(true, payload.to_string(), None)),
                subscribe: None,
                broadcasts,
            };
        }
        if spec.timeout.is_zero() {
            // Release any file scope added above since timeout=0 parks no wait.
            let payload = format_timeout_json(&spec.matcher, 0, false);
            let detail = format_event_act_detail(&payload);
            let broadcasts =
                self.record_wait_act(thread_id, turn, subagent_id.as_deref(), &spec.matcher, true, &detail);
            let outcome = RequestOutcome {
                reply: Some(mcp_result(true, payload.to_string(), None)),
                subscribe: None,
                broadcasts,
            };
            self.sync_machine_sources();
            return outcome;
        }
        let (act_call_id, broadcasts) =
            self.record_wait_in_progress(thread_id, turn, subagent_id.as_deref(), &spec.matcher);
        self.waits.active.push(ActiveWait {
            peer_id,
            thread_id: thread_id.to_string(),
            turn,
            subagent_id,
            matcher: spec.matcher,
            started_at: Instant::now(),
            deadline: spec.timeout,
            baseline_incomplete: false,
            watched_pids: Vec::new(),
            last_process_scan: Instant::now(),
            act_call_id,
            after_seq: file_owner.is_some().then(|| self.waits.current_seq()),
            file_owner,
        });
        RequestOutcome {
            reply: None,
            subscribe: None,
            broadcasts,
        }
    }

    /// The process of a thread's harness, and those of every other harness
    /// Lever has running or has stopped, the thread's own stopped ones among
    /// them: what tells a thread's own processes from theirs.
    pub(super) fn thread_harness_identity(&self, thread_id: &str) -> (Option<u32>, Vec<u32>) {
        let key = super::HarnessKey::Thread(thread_id.to_string());
        let harness_pid = self
            .thread_harness(thread_id)
            .and_then(crate::harness::protected_harness_pid);
        let mut other_harnesses = self.active_harness_pids(Some(&key));
        other_harnesses.extend(self.departing_pids_of(&key));
        (harness_pid, other_harnesses)
    }

    #[cfg(test)]
    pub(super) fn enumerated_exit_for_test(&mut self, thread: &str, pid: u32, reap: impl FnOnce()) -> bool {
        let (pids, stopping) = self.wait_processes(thread, None, &[]);
        assert!(pids.contains(&pid));
        reap();
        assert!(sys::start_time(pid).is_none());
        self.waits.follow_processes(thread, None, &pids, &stopping);
        self.waits.apply_proc_event(sys::ProcEvent::Exit {
            pid,
            status: ProcessExitStatus {
                exit_code: Some(17),
                signal: None,
            },
        });
        let matcher = |pid| EventMatcher::ProcessExited { pid, command: None };
        self.waits.find_buffered_process_match(thread, &matcher(None)).is_none()
            && self
                .waits
                .find_buffered_process_match(thread, &matcher(Some(pid)))
                .is_some_and(|event| event.status.exit_code == Some(17))
    }

    fn attach_thread_child_pidfds(
        &self,
        thread_id: &str,
        harness_pid: Option<u32>,
        other_harnesses: &[u32],
        watched: &mut Vec<WatchedPid>,
    ) {
        if watched.len() >= MAX_PIDFDS_PER_WAIT {
            return;
        }
        let existing: HashSet<u32> = watched.iter().map(|w| w.pidfd.pid()).collect();
        let (pids, stopping) = self.wait_processes(thread_id, harness_pid, other_harnesses);
        for pid in pids {
            if watched.len() >= MAX_PIDFDS_PER_WAIT {
                break;
            }
            if existing.contains(&pid) {
                continue;
            }
            let pid_only = stopping.contains(&pid);
            let cmd = sys::process_command(pid);
            if sys::is_mcp_bridge_process(pid, cmd.as_deref()) {
                continue;
            }
            let proc_start = sys::start_time(pid);
            if let Ok(pidfd) = PidFd::open(pid) {
                watched.push(WatchedPid {
                    pid_only,
                    pidfd,
                    start_time: proc_start,
                    command: cmd,
                });
            }
        }
    }

    /// Reaps orphaned descendants via `waitpid(WNOHANG)` and records every exit
    /// that belongs to a thread's control group / process group.
    pub(super) fn harvest_reaped_orphans(&mut self) {
        // Read kernel proc events before reaping orphans so fork events capture /proc start_time for deduplication.
        self.waits.read_proc_events();
        self.gather_departing();
        let keep = self.active_harness_pids(None);
        let _cleanup = sys::cleanup_pass();
        let mut exited = HashSet::new();
        let reaped = sys::reap_with_snapshot(&keep, |pid, member, cgroup, protected| {
            let (tid, fallback) = self.cgroups.owner_at_exit(pid, member, cgroup, protected)?;
            let pid_only = fallback.is_some_and(|member| self.stopping_member(&tid, member));
            Some((tid, fallback.is_some(), pid_only))
        });
        self.cgroups.check_reaped_commands(
            &keep,
            reaped.iter().filter_map(|(exit, _)| Some((exit.pid, exit.start_time?))),
        );
        for (orphan, owner) in reaped {
            let Some((tid, fallback, pid_only)) = owner else {
                continue;
            };
            if !sys::is_mcp_bridge_process(orphan.pid, orphan.command.as_deref()) {
                self.waits.buffer_process_exit(
                    &tid,
                    orphan.pid,
                    orphan.start_time,
                    orphan.command,
                    orphan.status,
                    pid_only,
                );
            }
            if fallback || self.cgroups.retired(&tid) {
                exited.insert(tid);
            }
        }
        let empty = self.cgroups.empty_fallback_owners().collect::<Vec<_>>();
        for (thread, group) in empty {
            self.cgroups.prune_empty_fallback_group(&thread, group);
            exited.insert(thread);
        }
        for tid in exited {
            if self.cgroups.retired(&tid) {
                self.retired_child_exited(&tid);
            } else {
                self.cgroups.prune_empty_fallback_groups(&tid, &[]);
            }
        }
        self.finish_stop_harvest();
        self.cgroups.forget_reaped_groups();
    }

    pub(super) fn drain_thread_watchers(&mut self) {
        let tids: Vec<String> = self.waits.thread_watchers.keys().cloned().collect();
        for tid in tids {
            let result = self
                .waits
                .thread_watchers
                .get_mut(&tid)
                .map(ThreadContextWatcher::drain_events);
            match result {
                Some(Ok(events)) => {
                    self.waits.record_thread_window_events(&tid, events);
                }
                Some(Err(_)) => {
                    self.waits.on_thread_watcher_lost(&tid);
                }
                None => {}
            }
        }
    }

    /// Drains all machine event sources (per-thread context watchers, reaped
    /// orphans, ready `pidfd`s, active draw waits, and wait deadlines) and
    /// resolves any completed or expired in-turn waits.
    pub(super) fn process_waits(&mut self) -> Effects {
        self.drain_thread_watchers();
        self.harvest_reaped_orphans();
        self.drain_machine_sources();

        let mut effects = Effects::default();

        if !self.waits.active_draws.is_empty() {
            let active_draws = std::mem::take(&mut self.waits.active_draws);
            let mut remaining_draws = Vec::with_capacity(active_draws.len());
            for mut draw in active_draws {
                let Some(mut result) = draw.pending.try_finish() else {
                    remaining_draws.push(draw);
                    continue;
                };
                self.release_draw_ephemeral_socket(draw.ephemeral_socket.take());
                if matches!(result, Err(FulcrumError::NotShared))
                    && let Some(alias_key) = draw.alias_fallback.take()
                {
                    let wait_ms_u32 = u32::try_from(draw.effective_wait_ms).unwrap_or(u32::MAX);
                    let timeout = Duration::from_millis(draw.effective_wait_ms.max(500) + 4000);
                    let window_id = draw.op.window_id().to_string();
                    match self.start_draw_wait_on_alias(&alias_key, &window_id, wait_ms_u32, timeout) {
                        Ok((eph, mut alias_pending)) => {
                            if let Some(alias_res) = alias_pending.poll_briefly(DRAW_WAIT_BRIEF_POLL) {
                                self.release_draw_ephemeral_socket(Some(eph));
                                result = alias_res;
                            } else {
                                draw.pending = alias_pending;
                                draw.ephemeral_socket = Some(eph);
                                remaining_draws.push(draw);
                                continue;
                            }
                        }
                        Err(err) => result = Err(err),
                    }
                }
                let reply_peer = draw.answer_share.as_ref().map_or(draw.peer_id, |a| a.shell_peer_id);
                let outcome = self.finish_draw_wait_outcome(
                    CaptureSite {
                        peer_id: draw.peer_id,
                        thread_id: &draw.thread_id,
                        turn: draw.turn,
                        subagent_id: draw.subagent_id.as_deref(),
                    },
                    draw.op,
                    draw.answer_share,
                    result,
                );
                effects.broadcasts.extend(outcome.broadcasts);
                effects.replies.extend(self.drain_peer_replies());
                if let Some(msg) = outcome.reply {
                    effects.replies.push(PeerReply {
                        peer_id: reply_peer,
                        message: msg,
                        subscribe: None,
                    });
                }
            }
            self.waits.active_draws = remaining_draws;
        }

        if self.waits.active.is_empty() {
            self.waits.stop_following_idle_threads();
            self.sync_machine_sources();
            return effects;
        }

        struct ObservedProcessExit {
            pid_only: bool,
            thread_id: String,
            pid: u32,
            start_time: Option<u64>,
            command: Option<String>,
            status: ProcessExitStatus,
        }
        let mut newly_exited: Vec<ObservedProcessExit> = Vec::new();
        let mut to_rescan: Vec<(usize, String)> = Vec::new();
        for (idx, wait) in self.waits.active.iter_mut().enumerate() {
            let mut still_running = Vec::with_capacity(wait.watched_pids.len());
            for wp in wait.watched_pids.drain(..) {
                if wp.pidfd.has_exited() {
                    let status = wp.pidfd.read_exit_status().unwrap_or(ProcessExitStatus {
                        exit_code: None,
                        signal: None,
                    });
                    newly_exited.push(ObservedProcessExit {
                        pid_only: wp.pid_only,
                        thread_id: wait.thread_id.clone(),
                        pid: wp.pidfd.pid(),
                        start_time: wp.start_time,
                        command: wp.command,
                        status,
                    });
                } else {
                    still_running.push(wp);
                }
            }
            wait.watched_pids = still_running;
            if wait.matcher.is_unfiltered_process() && wait.last_process_scan.elapsed() >= PROCESS_RESCAN_INTERVAL {
                wait.last_process_scan = Instant::now();
                to_rescan.push((idx, wait.thread_id.clone()));
            }
        }
        for exit in newly_exited {
            self.waits.process_is_over(&exit.thread_id, exit.pid);
            self.waits.buffer_process_exit(
                &exit.thread_id,
                exit.pid,
                exit.start_time,
                exit.command,
                exit.status,
                exit.pid_only,
            );
        }
        for (idx, tid) in to_rescan {
            let (hpid, others) = self.thread_harness_identity(&tid);
            let mut extra = Vec::new();
            let existing: HashSet<u32> = self.waits.active[idx]
                .watched_pids
                .iter()
                .map(|w| w.pidfd.pid())
                .collect();
            let (pids, stopping) = self.wait_processes(&tid, hpid, &others);
            if self.waits.proc_events.is_some() {
                self.waits.follow_processes(&tid, hpid, &pids, &stopping);
            }
            let room = MAX_PIDFDS_PER_WAIT.saturating_sub(self.waits.active[idx].watched_pids.len());
            for pid in pids {
                if extra.len() >= room {
                    break;
                }
                if existing.contains(&pid) {
                    continue;
                }
                let pid_only = stopping.contains(&pid);
                let cmd = sys::process_command(pid);
                if sys::is_mcp_bridge_process(pid, cmd.as_deref()) {
                    continue;
                }
                let proc_start = sys::start_time(pid);
                if let Ok(pidfd) = PidFd::open(pid) {
                    extra.push(WatchedPid {
                        pid_only,
                        pidfd,
                        start_time: proc_start,
                        command: cmd,
                    });
                }
            }
            self.waits.active[idx].watched_pids.extend(extra);
        }

        let active = std::mem::take(&mut self.waits.active);
        let mut remaining = Vec::with_capacity(active.len());
        for wait in active {
            let matched_payload = if wait.matcher.is_window() {
                self.waits
                    .find_buffered_window_match(&wait.thread_id, &wait.matcher)
                    .map(|ev| format_window_event_json(&ev))
            } else if wait.matcher.is_machine() {
                self.waits
                    .find_buffered_machine_match(&wait.thread_id, &wait.matcher, wait.after_seq)
                    .map(|ev| format_machine_event_json(&ev))
            } else {
                self.waits
                    .find_buffered_process_match(&wait.thread_id, &wait.matcher)
                    .map(|ev| format_process_event_json(&ev))
            };
            if let Some(payload) = matched_payload {
                let detail = format_event_act_detail(&payload);
                effects.broadcasts.extend(self.record_wait_ended(&wait, true, &detail));
                effects.replies.push(PeerReply {
                    peer_id: wait.peer_id,
                    message: mcp_result(true, payload.to_string(), None),
                    subscribe: None,
                });
            } else if wait.matcher.is_window() && !self.waits.thread_watchers.contains_key(&wait.thread_id) {
                let msg = "Window events are not available right now: Fulcrum closed this thread's context watcher.";
                effects.broadcasts.extend(self.record_wait_ended(&wait, false, msg));
                effects.replies.push(PeerReply {
                    peer_id: wait.peer_id,
                    message: mcp_result(false, msg.to_string(), None),
                    subscribe: None,
                });
            } else if wait.is_overdue() {
                let waited_ms = wait.started_at.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
                let payload = format_timeout_json(&wait.matcher, waited_ms, wait.baseline_incomplete);
                let detail = format_event_act_detail(&payload);
                effects.broadcasts.extend(self.record_wait_ended(&wait, true, &detail));
                effects.replies.push(PeerReply {
                    peer_id: wait.peer_id,
                    message: mcp_result(true, payload.to_string(), None),
                    subscribe: None,
                });
            } else {
                remaining.push(wait);
            }
        }
        self.waits.active = remaining;
        self.waits.stop_following_idle_threads();
        self.sync_machine_sources();
        effects
    }

    /// Immediately cancels every active in-turn wait (event wait or draw wait)
    /// matching `pred`, replying to its waiting peer(s) with `reason` (e.g. on
    /// Stop, turn end, or archive).
    pub(super) fn cancel_waits(
        &mut self,
        pred: impl Fn(&str, u64, u64) -> bool,
        reason: &str,
        send_reply: bool,
    ) -> Vec<Broadcast> {
        self.cancel_waits_with_reply_filter(pred, reason, |_| send_reply)
    }

    /// Immediately cancels every active wait held by `disconnected_peer_id`,
    /// suppressing replies to the disconnected peer while still replying to any
    /// surviving peer (for example, the shell peer or MCP bridge peer of an
    /// approved draw wait).
    pub(super) fn cancel_waits_for_peer(&mut self, disconnected_peer_id: u64, reason: &str) -> Vec<Broadcast> {
        self.cancel_waits_with_reply_filter(
            |_, _, p| p == disconnected_peer_id,
            reason,
            |p| p != disconnected_peer_id,
        )
    }

    fn cancel_waits_with_reply_filter(
        &mut self,
        pred: impl Fn(&str, u64, u64) -> bool,
        reason: &str,
        reply_to_peer: impl Fn(u64) -> bool,
    ) -> Vec<Broadcast> {
        let mut broadcasts = Vec::new();
        let cancelled = self
            .waits
            .threads
            .extract_if(.., |wait| pred(&wait.thread_id, wait.turn, wait.peer_id))
            .filter(|wait| reply_to_peer(wait.peer_id))
            .map(|wait| PeerReply {
                peer_id: wait.peer_id,
                message: mcp_result(false, reason.to_string(), None),
                subscribe: None,
            })
            .collect::<Vec<_>>();
        self.reply_later_all(cancelled);
        let active = std::mem::take(&mut self.waits.active);
        let mut kept = Vec::with_capacity(active.len());
        for wait in active {
            if pred(&wait.thread_id, wait.turn, wait.peer_id) {
                broadcasts.extend(self.record_wait_ended(&wait, false, reason));
                if reply_to_peer(wait.peer_id) {
                    self.reply_later(PeerReply {
                        peer_id: wait.peer_id,
                        message: mcp_result(false, reason.to_string(), None),
                        subscribe: None,
                    });
                }
            } else {
                kept.push(wait);
            }
        }
        self.waits.active = kept;

        let active_draws = std::mem::take(&mut self.waits.active_draws);
        let mut kept_draws = Vec::with_capacity(active_draws.len());
        for mut draw in active_draws {
            let matches = pred(&draw.thread_id, draw.turn, draw.peer_id)
                || draw
                    .answer_share
                    .as_ref()
                    .is_some_and(|ctx| pred(&draw.thread_id, draw.turn, ctx.shell_peer_id));
            if matches {
                draw.pending.cancel();
                self.release_draw_ephemeral_socket(draw.ephemeral_socket.take());
                if let Some(ctx) = draw.answer_share {
                    let had_waiting = if let Some(waiting) = self.share_cards().take(&ctx.request_id) {
                        broadcasts.extend(self.record_input_act(
                            &draw.thread_id,
                            draw.turn,
                            draw.subagent_id.as_deref(),
                            &draw.op,
                            false,
                            Some(reason),
                        ));
                        // Cancelling the wait does not undo the person's share answer already received.
                        let answered = self.share_cards().answered(waiting, &ctx.answer);
                        broadcasts.push(answered);
                        true
                    } else {
                        false
                    };
                    if reply_to_peer(ctx.shell_peer_id) {
                        self.reply_later(PeerReply {
                            peer_id: ctx.shell_peer_id,
                            message: if had_waiting {
                                ok_reply()
                            } else {
                                error_reply_for_request(ErrorCode::Cancelled, reason, &ctx.request_id)
                            },
                            subscribe: None,
                        });
                    }
                    if had_waiting && reply_to_peer(draw.peer_id) {
                        self.reply_later(PeerReply {
                            peer_id: draw.peer_id,
                            message: mcp_result(false, reason.to_string(), None),
                            subscribe: None,
                        });
                    }
                } else {
                    broadcasts.extend(self.record_input_act(
                        &draw.thread_id,
                        draw.turn,
                        draw.subagent_id.as_deref(),
                        &draw.op,
                        false,
                        Some(reason),
                    ));
                    if reply_to_peer(draw.peer_id) {
                        self.reply_later(PeerReply {
                            peer_id: draw.peer_id,
                            message: mcp_result(false, reason.to_string(), None),
                            subscribe: None,
                        });
                    }
                }
            } else {
                kept_draws.push(draw);
            }
        }
        self.waits.active_draws = kept_draws;
        self.waits.stop_following_idle_threads();
        self.sync_machine_sources();
        broadcasts
    }

    /// Called by Lever's main poll loop whenever any wait descriptor (`pidfd`
    /// or per-thread `crowbar_agent_context_v1` socket) becomes readable.
    pub(super) fn wait_fds_ready(&mut self) -> Effects {
        let effects = self.process_waits();
        self.settle(effects)
    }
}
