use super::{PeerState, Service, wire};
use crate::cgroup::EarlierWork;
use crate::log::Log;
use crowbar_protocol::lever::{ActivityAction, ActivityReport, ActivityThread, PendingWork, Reply, StopTarget};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::mpsc;

pub(super) struct Inspection {
    peer: Option<u64>,
    request: u64,
    wake: UnixStream,
    result: mpsc::Receiver<ActivityReport>,
    placements: crate::cgroup::PlacementWatch,
}

impl Inspection {
    pub(super) fn fd(&self) -> std::os::fd::RawFd {
        self.wake.as_raw_fd()
    }

    pub(super) fn cancel(&mut self, peer: u64) {
        if self.peer == Some(peer) {
            self.peer = None;
        }
    }
}

fn reply(request: u64, report: ActivityReport) -> wire::RequestOutcome {
    wire::RequestOutcome {
        reply: Some(Reply::ActivityReport { request, report }.into()),
        ..Default::default()
    }
}

fn failed(request: u64, reason: &str) -> wire::RequestOutcome {
    reply(request, ActivityReport::Unavailable { reason: reason.into() })
}

const UNAVAILABLE: &str = "Could not check Activity. Try again.";

impl PeerState {
    pub(in crate::service) fn collect_activity(&mut self, effects: &mut wire::Effects) {
        self.inspections.retain(|job| {
            let outcome = match job.result.try_recv() {
                Ok(report) if job.placements.current() => reply(job.request, report),
                Err(mpsc::TryRecvError::Empty) => return true,
                Ok(_) | Err(mpsc::TryRecvError::Disconnected) => failed(job.request, UNAVAILABLE),
            };
            effects.push_outcome(job.peer, outcome);
            false
        });
    }
}

enum PreviewFailure {
    Storage(String),
    Changed(&'static str),
}

impl From<String> for PreviewFailure {
    fn from(error: String) -> Self {
        Self::Storage(error)
    }
}

#[derive(Default)]
struct Work {
    hidden: bool,
    starts: Vec<PendingWork>,
    checks: Vec<String>,
    actions: Vec<crowbar_protocol::lever::ActivityScript>,
    assignments: Vec<String>,
    paired: Vec<crowbar_protocol::lever::PairedAssignment>,
    deadlines: Vec<crowbar_protocol::lever::WaitingDeadline>,
    waits: Vec<String>,
    requests: Vec<crowbar_protocol::lever::DecisionLink>,
}

impl Service {
    fn activity_rows(&self) -> Result<Vec<(ActivityThread, Work)>, String> {
        let record = self.recorded();
        let threads = self.thread_summaries(true, None)?;
        let mut outgoing = record.outgoing_deliveries();
        let mut work = HashMap::<String, Work>::new();
        for (thread, start, id) in self.activity_checks() {
            let row = work.entry(thread.to_owned()).or_default();
            row.starts.push(start);
            row.checks.push(id.to_owned());
        }
        for (thread, turn) in self.pending_compactions() {
            work.entry(thread.to_owned())
                .or_default()
                .starts
                .push(PendingWork::Compaction { turn });
        }
        for (thread, script) in self.activity_scripts() {
            work.entry(thread.to_owned()).or_default().actions.push(script);
        }
        for (parent, assignment) in record.activity_paired()? {
            work.entry(parent).or_default().paired.push(assignment);
        }
        for assignment in record.waiting_assignments()? {
            let row = work.entry(assignment.parent).or_default();
            if let Some(deadline) = assignment.deadline {
                row.deadlines.push(crowbar_protocol::lever::WaitingDeadline {
                    task: assignment.task.clone(),
                    deadline,
                });
            }
            row.assignments.push(assignment.task);
        }
        for wait in record.listed_waits(None)?.into_iter().filter(|w| w.held.is_none()) {
            work.entry(wait.thread_id).or_default().waits.push(wait.id);
        }
        let mut seen = HashSet::new();
        for decision in record.decisions(
            &threads,
            self.goal_confirmations(),
            |peer| self.bridge_decision_reason(peer),
            true,
        )? {
            if seen.insert(decision.link.clone()) {
                work.entry(decision.link.thread.clone())
                    .or_default()
                    .requests
                    .push(decision.link);
            }
        }
        let projects = record
            .projects()
            .map_err(|error| error.message().to_owned())?
            .projects
            .into_iter()
            .map(|p| (p.id, p.name))
            .collect::<HashMap<_, _>>();
        let mut rows = Vec::new();
        for summary in threads {
            let thread = summary.thread;
            let mut pending = work.remove(&thread).unwrap_or_default();
            pending.actions.sort_unstable_by(|a, b| a.run.cmp(&b.run));
            pending.hidden = summary.archived || summary.closing.is_some() || record.being_deleted(&thread);
            let project = summary.project.filter(|_| summary.project_choices.is_empty());
            let parent = summary
                .parent
                .filter(|p| !p.independent && p.fleet.is_none())
                .map(|p| p.thread)
                .or_else(|| summary.side.filter(|s| !s.independent).map(|s| s.thread));
            let title = crate::fulcrum::strip_share_fences(&summary.title);
            let row = ActivityThread {
                title: crowbar_protocol::lever::MessageSender::title_line(&title),
                project_name: if summary.project_choices.is_empty() {
                    project.as_ref().and_then(|id| projects.get(id).cloned())
                } else {
                    Some("Project undecided".into())
                },
                project,
                parent,
                attached_work: false,
                retired: false,
                session_processes: false,
                pending: std::mem::take(&mut pending.starts),
                turn: record.working_turn_number(&thread),
                outcome: summary.state,
                working: record.working_turn_number(&thread).is_some()
                    || !pending.actions.is_empty()
                    || (!record.has_moved_command(&thread) && self.has_work_to_stop(&thread)),
                waiting: summary.waiting || summary.result_on_hold,
                queued: summary.queued,
                assignments: pending.assignments.len(),
                waits: pending.waits.len(),
                outgoing: outgoing.remove(&thread).unwrap_or_default(),
                paired: std::mem::take(&mut pending.paired),
                actions: std::mem::take(&mut pending.actions),
                waiting_deadlines: Vec::new(),
                requests: std::mem::take(&mut pending.requests),
                helpers: record.activity_helpers(&thread),
                processes: Vec::new(),
                usage: Default::default(),
                timing: None,
                thread,
            };
            rows.push((row, pending));
        }
        Ok(rows)
    }

    fn activity_preview(
        &self,
        thread: &str,
        rows: Vec<(ActivityThread, Work)>,
    ) -> Result<(String, Vec<StopTarget>), PreviewFailure> {
        let record = self.recorded();
        let mut ids = record.attached_children(thread, None)?;
        ids.sort();
        ids.dedup();
        let mut rows = rows
            .into_iter()
            .map(|(row, work)| (row.thread.clone(), (row, work)))
            .collect::<HashMap<_, _>>();
        let launches = self.launch_setups();
        let mut hash = Sha256::new();
        let mut targets = Vec::new();
        let mut live = false;
        let mut unverified = false;
        for id in std::iter::once(thread).chain(ids.iter().map(String::as_str)) {
            let Some((mut row, work)) = rows.remove(id) else {
                return Err(PreviewFailure::Changed(
                    "A thread in the Stop scope is no longer available.",
                ));
            };
            if work.hidden && thread == id {
                return Err(PreviewFailure::Changed("This thread is no longer in Activity."));
            }
            row.paired.retain(|assignment| !assignment.stopping);
            let queue = record.queued(id)?.into_iter().map(|(_, q)| q.id).collect::<Vec<_>>();
            let mut calls = record.moved_command_calls(id);
            calls.sort();
            let setups: Vec<_> = launches
                .iter()
                .filter(|setup| setup.caller.as_deref() == Some(id))
                .cloned()
                .collect();
            let generation = self.activity_generation(id);
            row.session_processes = row.turn.is_none() && self.session_processes_to_stop(id);
            let active = !setups.is_empty() || row.can_stop() || self.has_work_to_stop(id);
            let (retired, background_processes) = match self.retirement(id) {
                EarlierWork::Empty => (None, Some(0)),
                EarlierWork::Unverified if thread == id || active => return Err(PreviewFailure::Changed(UNAVAILABLE)),
                EarlierWork::Unverified => {
                    unverified = true;
                    (None, None)
                }
                EarlierWork::Present(token, count) => (Some(token), count),
            };
            row.retired = background_processes.is_none();
            let running = retired.is_some() || active;
            live |= running;
            let title = std::mem::take(&mut row.title);
            row.project_name = None;
            for helper in &mut row.helpers {
                helper.title.clear();
            }
            let key = (
                &row,
                work.hidden,
                work.checks,
                work.assignments,
                work.waits,
                &queue,
                &setups,
                retired,
                calls,
                generation,
            );
            hash.update(serde_json::to_vec(&key).map_err(|error| error.to_string())?);
            if running || thread == id {
                targets.push(StopTarget {
                    thread: row.thread,
                    title,
                    turn: row.turn,
                    helpers: row.helpers.len(),
                    outgoing: row.outgoing,
                    paired: row.paired,
                    actions: row.actions,
                    setups,
                    background_processes,
                    session_processes: row.session_processes,
                    pending: row.pending,
                    requests: row.requests.len(),
                    assignments: row.assignments,
                    waits: row.waits,
                    queued: queue.len(),
                });
            }
        }
        if !live && unverified {
            return Err(PreviewFailure::Changed(UNAVAILABLE));
        }
        if !live {
            return Err(PreviewFailure::Changed("This work has finished. Refresh Activity."));
        }
        Ok((format!("{:x}", hash.finalize()), targets))
    }

    pub(super) fn inspect_activity(
        &mut self,
        peer: u64,
        request: u64,
        query: ActivityAction,
        log: &mut Log,
    ) -> wire::RequestOutcome {
        let rows = match self.activity_rows() {
            Ok(rows) => rows,
            Err(error) => {
                wire::store_failed(log, &error);
                return failed(request, UNAVAILABLE);
            }
        };
        self.check_idle_groups();
        if let ActivityAction::Preview { thread } | ActivityAction::Stop { thread, .. } = &query {
            let (preview, targets) = match self.activity_preview(thread, rows) {
                Ok(preview) => preview,
                Err(PreviewFailure::Changed(message)) => return failed(request, message),
                Err(PreviewFailure::Storage(error)) => {
                    wire::store_failed(log, &error);
                    return failed(request, UNAVAILABLE);
                }
            };
            let ActivityAction::Stop { preview: confirmed, .. } = &query else {
                return reply(request, ActivityReport::Preview { preview, targets });
            };
            if confirmed != &preview {
                return failed(request, "The work changed. Review what Stop will affect again.");
            }
            let reviewed = targets.iter().map(|target| target.thread.as_str()).collect();
            let mut outcome = self.stop_in_scope(thread, None, Some(&reviewed), log);
            let result = match outcome.reply.as_ref().and_then(wire::ReplyFrame::as_reply) {
                Some(Reply::Ok) => ActivityReport::Stopped { thread: thread.clone() },
                Some(Reply::Error { message, .. }) => ActivityReport::Unavailable {
                    reason: message.clone(),
                },
                _ => ActivityReport::Unavailable {
                    reason: "Check Activity to see what stopped.".into(),
                },
            };
            outcome.reply = reply(request, result).reply;
            return outcome;
        }
        if self.peers.inspections.len() >= 4 {
            return failed(request, "Activity is busy. Try again shortly.");
        }
        let (tx, result) = mpsc::channel();
        let Ok((wake, signal)) = UnixStream::pair() else {
            return failed(request, UNAVAILABLE);
        };
        let mut parents: HashMap<_, _> = rows
            .iter()
            .filter_map(|(row, _)| Some((row.thread.clone(), row.parent.clone()?)))
            .collect();
        let mut threads: Vec<_> = rows
            .into_iter()
            .filter_map(|(mut row, work)| {
                row.waiting_deadlines = work.deadlines;
                (!work.hidden).then_some(row)
            })
            .collect();
        match self.recorded().activity_usage() {
            Ok(mut reports) => {
                for row in &mut threads {
                    row.usage = reports.remove(&row.thread).unwrap_or_default();
                }
            }
            Err(error) => wire::store_failed(log, &error),
        }
        match self.recorded().activity_timings() {
            Ok(mut timings) => {
                for row in &mut threads {
                    row.timing = timings.remove(&row.thread);
                }
            }
            Err(error) => wire::store_failed(log, &error),
        }
        let scan = self.inspect_processes();
        let placements = scan.placements().clone();
        let setups = self.launch_setups();
        let budgets = self.project_budgets().cloned();
        let worker = std::thread::Builder::new()
            .name("lever-activity".into())
            .spawn(move || {
                scan.measure(&mut threads);
                let mut active = HashSet::new();
                for row in threads.iter().filter(|r| r.can_stop()) {
                    let mut id = row.thread.clone();
                    while let Some(parent) = parents.remove(&id) {
                        active.insert(parent.clone());
                        id = parent;
                    }
                }
                for row in &mut threads {
                    row.attached_work = active.contains(&row.thread);
                }
                threads.sort_by_key(ActivityThread::state);
                let projects = scan.projects(&threads, budgets.as_ref(), setups);
                let _ = tx.send(ActivityReport::Machine { threads, projects });
                drop(signal);
            });
        if worker.is_err() {
            return failed(request, UNAVAILABLE);
        }
        self.peers.inspections.push(Inspection {
            peer: Some(peer),
            request,
            wake,
            result,
            placements,
        });
        wire::RequestOutcome::default()
    }
}
