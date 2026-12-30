mod files;
pub(super) use files::{Change, snapshot};

use super::events::usable_task_title;
use super::{ClaudeHarness, HarnessEvent, RunState, SubagentOwner, configured_dir, is_valid_uuid};
use crate::fulcrum::strip_share_fences;
use crate::harness::SubagentLaunch;
use files::{ReadRequest, Watch};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::TryRecvError;
use std::time::{Duration, Instant};

const MAX_READERS: usize = 1024;
const MAX_WATCHES: usize = 16;
const PREVIEW_WAIT: Duration = Duration::from_secs(3);

pub(super) fn reader_call(session: &str, call: &str) -> String {
    format!("{session}-{call}")
}

pub(super) fn is_reader_id(id: &str) -> bool {
    id.len() == 17 && id.starts_with('a') && id.bytes().all(|b| b.is_ascii_hexdigit())
}

fn agent_id(row: &Value) -> Option<&str> {
    row["agentId"].as_str().filter(|id| is_reader_id(id))
}

fn run_id(value: &Value) -> Option<&str> {
    let id = value.as_str()?;
    (id.starts_with("wf_")
        && (4..=64).contains(&id.len())
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'))
    .then_some(id)
}

pub(super) fn resume_from(input: &Value) -> Option<String> {
    run_id(&input["resumeFromRunId"]).map(str::to_owned)
}

pub(super) fn folder(result: &Value) -> Option<&str> {
    run_id(&result["runId"]).filter(|_| result["status"] == "async_launched" && result["taskType"] == "local_workflow")
}

#[derive(Default)]
pub(super) struct Workflow {
    readers: HashMap<String, Reader>,
    resume: Option<String>,
    watch: Option<Watch>,
    pending_watch: Option<PendingWatch>,
    next: Option<Instant>,
    finishing: Option<Completion>,
    final_read: Option<ReaderScope>,
    reserved: Vec<(String, Change)>,
}

struct Completion {
    update: Option<HarnessEvent>,
    fallback: &'static str,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReaderScope {
    All,
    PendingResume,
    Known,
}

struct PendingWatch {
    after: Vec<String>,
    session: String,
    run: String,
}

struct Reader {
    session: String,
    label: String,
    prompt: Option<String>,
    answer: Option<String>,
    prompted: bool,
    answered_after_act: bool,
    ended: Option<&'static str>,
    pending_end: Option<ReaderEnd>,
    confirming: bool,
}

struct ReaderEnd {
    state: &'static str,
    deadline: Option<Instant>,
}

pub(super) fn bind(harness: &mut ClaudeHarness, thread: &str, launcher: &str, value: &Value) {
    let result = &value["tool_use_result"];
    let Some(run) = folder(result) else { return };
    let Some(session) = harness
        .thread_to_session
        .get(thread)
        .filter(|id| is_valid_uuid(id) && value["session_id"] == **id)
        .cloned()
    else {
        return;
    };
    let Some(parent) = harness.launcher_to_task.get(launcher).cloned() else {
        return;
    };
    if !harness.task_to_thread.get(&parent).is_some_and(|owner| {
        owner.thread == thread
            && owner.state == RunState::Working
            && owner.workflow_folder.is_none()
            && result["taskId"] == owner.native_task
    }) {
        return;
    }
    let Some(workflow) = harness.workflows.get(&parent) else {
        return;
    };
    let resumed = workflow.resumes(run);
    let mut after = Vec::new();
    let mut watched = HashSet::new();
    for (id, workflow) in &harness.workflows {
        let Some(folder) = harness
            .task_to_thread
            .get(id)
            .and_then(|owner| owner.workflow_folder.as_deref())
        else {
            continue;
        };
        if workflow.watching() {
            watched.insert(folder);
        }
        if folder == run {
            if workflow.finishing.is_none() || !resumed {
                return;
            }
            after.push(id.clone());
        }
    }
    if watched.len() >= MAX_WATCHES && !watched.contains(run) {
        return;
    }
    let (Some(workflow), Some(owner)) = (
        harness.workflows.get_mut(&parent),
        harness.task_to_thread.get_mut(&parent),
    ) else {
        return;
    };
    workflow.pending_watch = Some(PendingWatch {
        after,
        session,
        run: run.into(),
    });
    owner.workflow_folder = Some(run.into());
    harness
        .thread_subagent_ids
        .entry(thread.into())
        .or_default()
        .insert(run.into());
    workflow.next = Some(Instant::now());
}

pub(super) fn poll_due(harness: &mut ClaudeHarness, events: &mut Vec<HarnessEvent>) {
    let due = harness
        .workflows
        .iter()
        .filter(|(id, w)| {
            w.timeout() == Some(Duration::ZERO)
                || w.awaiting_resume() && w.reader_scope(harness, id) != ReaderScope::PendingResume
        })
        .map(|(id, _)| id.clone())
        .collect::<Vec<_>>();
    for id in due {
        if let Some(mut workflow) = harness.workflows.remove(&id)
            && !workflow.poll(harness, &id, events)
        {
            harness.workflows.insert(id, workflow);
        }
    }
}

fn flush(harness: &mut ClaudeHarness, id: &str, events: &mut Vec<HarnessEvent>) {
    if let Some(mut workflow) = harness.workflows.remove(id) {
        workflow.watch = None;
        workflow.pending_watch = None;
        workflow.poll(harness, id, events);
    }
}

pub(super) fn finishing_at_exit(harness: &mut ClaudeHarness, events: &mut Vec<HarnessEvent>) -> bool {
    let pending = harness
        .workflows
        .iter()
        .filter(|(_, workflow)| {
            workflow.finishing.is_some() || workflow.readers.values().any(|reader| reader.pending_end.is_some())
        })
        .map(|(id, _)| id.clone())
        .collect::<Vec<_>>();
    if !pending.is_empty() {
        let exited = *harness.workflow_exit.get_or_insert_with(Instant::now);
        let mut reading = false;
        for id in pending {
            if harness
                .workflows
                .get(&id)
                .is_some_and(|workflow| workflow.awaiting_read(exited))
            {
                reading = true;
            } else {
                flush(harness, &id, events);
            }
        }
        if reading {
            return true;
        }
    }
    harness.workflow_exit = None;
    false
}

impl Workflow {
    pub(super) fn new(resume: Option<String>) -> Self {
        Self {
            resume,
            ..Self::default()
        }
    }

    pub(super) fn resumes(&self, folder: &str) -> bool {
        self.resume.as_deref() == Some(folder)
    }

    pub(super) fn timeout(&self) -> Option<Duration> {
        self.next.map(|when| when.saturating_duration_since(Instant::now()))
    }

    pub(super) fn finish(&mut self, update: HarnessEvent) {
        let fallback = match &update {
            HarnessEvent::SubagentUpdated { state: Some(state), .. } if state == "stopped" => "stopped",
            _ => "interrupted",
        };
        self.finishing = Some(Completion {
            update: Some(update),
            fallback,
        });
        self.next = Some(Instant::now());
    }

    fn watching(&self) -> bool {
        self.watch.is_some() || self.pending_watch.is_some()
    }

    fn awaiting_resume(&self) -> bool {
        self.finishing.is_some() && self.next.is_none()
    }

    fn awaiting_read(&self, exited: Instant) -> bool {
        if self.awaiting_resume() {
            return false;
        }
        self.pending_watch.is_some()
            || self.watch.as_ref().is_some_and(|watch| {
                watch
                    .reading_since
                    .is_none_or(|sent| sent.max(exited).elapsed() < Duration::from_secs(1))
            })
    }

    fn reader_scope(&self, harness: &ClaudeHarness, parent: &str) -> ReaderScope {
        let Some(owner) = harness.task_to_thread.get(parent) else {
            return ReaderScope::All;
        };
        let Some(run) = owner.workflow_folder.as_deref() else {
            return ReaderScope::All;
        };
        if self.resumes(run) {
            return ReaderScope::Known;
        }
        if self.finishing.is_none() {
            return ReaderScope::All;
        }
        if harness.workflows.iter().any(|(id, next)| {
            next.resumes(run)
                && harness.task_to_thread.get(id).is_some_and(|other| {
                    other.thread == owner.thread && other.workflow_folder.as_deref().is_none_or(|folder| folder == run)
                })
        }) {
            return ReaderScope::Known;
        }
        if harness
            .pending_subagent_launches
            .values()
            .any(|launch| launch.resume.as_deref() == Some(run))
        {
            return ReaderScope::PendingResume;
        }
        ReaderScope::All
    }

    fn poll(&mut self, harness: &mut ClaudeHarness, parent: &str, events: &mut Vec<HarnessEvent>) -> bool {
        if let Some(start) = self.pending_watch.take() {
            if start.after.iter().any(|id| harness.workflows.contains_key(id)) {
                self.pending_watch = Some(start);
                self.next = Some(Instant::now() + Duration::from_millis(25));
                return false;
            }
            for reader in self.readers.values_mut() {
                if let Some(end) = &mut reader.pending_end {
                    end.deadline = None;
                }
            }
            self.watch = Watch::start(
                configured_dir(&harness.config).join("projects"),
                harness.home.clone(),
                start.session,
                start.run,
            );
        }
        let finishing = self.finishing.is_some() || harness.workflow_exit.is_some();
        let scope = self.reader_scope(harness, parent);
        if self.awaiting_resume() && scope == ReaderScope::Known {
            return true;
        }
        if scope == ReaderScope::All {
            for (id, change) in std::mem::take(&mut self.reserved) {
                self.change(harness, parent, &id, change, events);
            }
        }
        let mut wait_for_resume = false;
        let mut drain = false;
        let mut last = false;
        if let Some(watch) = self.watch.as_mut().filter(|watch| watch.reading_since.is_some()) {
            match watch.results.try_recv() {
                Ok(batch) => {
                    watch.reading_since = None;
                    for (id, change) in batch.changes {
                        if scope == ReaderScope::All || self.readers.contains_key(&id) {
                            self.change(harness, parent, &id, change, events);
                        } else if scope == ReaderScope::PendingResume {
                            self.reserved.push((id, change));
                        }
                    }
                    let complete = self
                        .final_read
                        .is_some_and(|sent| sent == ReaderScope::All || scope != ReaderScope::All);
                    if batch.drained && complete {
                        if batch.journal_partial || !batch.partial_readers.is_empty() {
                            last = true;
                        } else if scope == ReaderScope::PendingResume && !self.reserved.is_empty() {
                            wait_for_resume = true;
                        } else {
                            self.watch = None;
                        }
                    } else if batch.drained && !finishing {
                        for (id, reader) in &mut self.readers {
                            if reader.confirming {
                                let ready = !batch.journal_partial
                                    && !batch.partial_readers.contains(id)
                                    && (reader.prompted || reader.prompt.is_none())
                                    && (reader.answered_after_act || reader.answer.is_none());
                                reader.finish_or_wait(harness, ready, events);
                            }
                        }
                    }
                    drain = !batch.drained;
                }
                Err(TryRecvError::Disconnected) => self.watch = None,
                Err(TryRecvError::Empty) => {}
            }
        } else {
            drain = true;
        }
        if let Some(watch) = self.watch.as_mut().filter(|_| !wait_for_resume) {
            let pending = self
                .readers
                .values()
                .any(|reader| reader.pending_end.is_some() && !reader.confirming);
            if watch.reading_since.is_none() && (drain || pending || finishing) {
                self.final_read = finishing.then_some(scope);
                for reader in self.readers.values_mut() {
                    reader.confirming = reader.pending_end.is_some();
                }
                if !watch.read(ReadRequest {
                    agents: self.readers.keys().cloned().collect(),
                    last,
                    known_only: scope != ReaderScope::All,
                }) {
                    self.watch = None;
                }
            }
            let delay = if finishing || pending || drain { 25 } else { 150 };
            self.next = Some(Instant::now() + Duration::from_millis(delay));
        }
        if self.watch.is_some() && !wait_for_resume {
            return false;
        }
        let can_bind = !finishing
            && harness
                .task_to_thread
                .get(parent)
                .is_some_and(|owner| owner.workflow_folder.is_none());
        self.next = self
            .readers
            .values_mut()
            .filter_map(|reader| reader.finish_or_wait(harness, !can_bind, events))
            .min();
        let Some(completion) = &mut self.finishing else {
            return false;
        };
        for reader in self.readers.values_mut() {
            if reader.ended.is_none() {
                reader.end(harness, completion.fallback, events);
            }
        }
        if let Some(update) = completion.update.take() {
            events.push(update);
        }
        !wait_for_resume
    }

    pub(super) fn progress(
        &mut self,
        harness: &mut ClaudeHarness,
        parent: &str,
        value: &Value,
        events: &mut Vec<HarnessEvent>,
    ) {
        let entries = value["workflow_progress"]
            .as_array()
            .or_else(|| value["patch"]["workflow_progress"].as_array());
        for row in entries.into_iter().flatten().take(MAX_READERS * 2) {
            if row["type"] != "workflow_agent" {
                continue;
            }
            let Some(id) = agent_id(row) else { continue };
            let end = match row["state"].as_str() {
                Some("start" | "progress") => None,
                Some("done") => Some("done"),
                Some("error") if row["skipped"] == true => Some("stopped"),
                Some("error") => Some("failed"),
                _ => continue,
            };
            let label = row["label"].as_str().unwrap_or("");
            let Some(reader) = self.reader(harness, parent, id, label, end.is_none(), events) else {
                continue;
            };
            if let Some(text) = row["promptPreview"].as_str() {
                reader.prompt = Some(text.into());
            }
            if let Some(text) = row["resultPreview"].as_str() {
                reader.answer = Some(text.into());
            }
            if let Some(state) = end {
                if reader.ended.is_none() {
                    reader
                        .pending_end
                        .get_or_insert(ReaderEnd { state, deadline: None })
                        .state = state;
                    if let Some(owner) = harness.task_to_thread.get_mut(&reader.session)
                        && owner.state == RunState::Working
                    {
                        owner.stop = false;
                        owner.state = RunState::Finishing;
                        events.push(HarnessEvent::SubagentUpdated {
                            thread_id: owner.thread.clone(),
                            harness_subagent_id: reader.session.clone(),
                            title: None,
                            state: None,
                            error: None,
                            launch: None,
                        });
                    }
                    self.next = Some(Instant::now());
                } else {
                    reader.end(harness, state, events);
                }
            }
        }
    }

    fn reader<'a>(
        &'a mut self,
        harness: &mut ClaudeHarness,
        parent: &str,
        id: &str,
        label: &str,
        live: bool,
        events: &mut Vec<HarnessEvent>,
    ) -> Option<&'a mut Reader> {
        let group = harness.task_to_thread.get(parent)?;
        let thread = group.thread.clone();
        let known = self.readers.contains_key(id);
        if !known {
            if self.readers.len() >= MAX_READERS {
                return None;
            }
            harness
                .thread_subagent_ids
                .entry(thread.clone())
                .or_default()
                .insert(id.into());
        }
        let title = usable_task_title(Some(&strip_share_fences(label)))
            .map(|label| harness.redact_for_thread(Some(&thread), &label));
        if !known {
            let session = format!("claude-reader-{}", crate::sys::random_hex(16));
            harness.register_subagent(
                session.clone(),
                SubagentOwner {
                    workflow_folder: None,
                    reported: live,
                    ambiguous: false,
                    thread: thread.clone(),
                    retired_turn: group.retired_turn,
                    native_task: id.into(),
                    run: None,
                    control_run: SubagentLaunch::next_id(),
                    parent: Some(parent.into()),
                    stop: false,
                    refused: false,
                    state: RunState::Working,
                },
                events,
            );
            self.readers.insert(
                id.into(),
                Reader {
                    session,
                    label: title
                        .clone()
                        .unwrap_or_else(|| format!("Reader {}", self.readers.len() + 1)),
                    prompt: None,
                    answer: None,
                    prompted: false,
                    answered_after_act: false,
                    ended: None,
                    pending_end: None,
                    confirming: false,
                },
            );
        }
        let reader = self.readers.get_mut(id)?;
        let owner = harness.task_to_thread.get_mut(&reader.session)?;
        let mut changed = !known;
        if live && reader.ended.is_none() && reader.pending_end.is_none() {
            owner.reported = true;
            let stop = harness.workflow_stop && !owner.ambiguous;
            changed |= owner.stop != stop;
            owner.stop = stop;
            if let Some(title) = title {
                changed |= title != reader.label;
                reader.label = title;
            }
        }
        if changed {
            harness.task_titles.insert(reader.session.clone(), reader.label.clone());
            events.push(HarnessEvent::SubagentUpdated {
                thread_id: thread,
                harness_subagent_id: reader.session.clone(),
                title: Some(reader.label.clone()),
                state: Some("working".into()),
                error: None,
                launch: (!known).then(SubagentLaunch::default),
            });
        }
        Some(reader)
    }

    fn change(
        &mut self,
        harness: &mut ClaudeHarness,
        parent: &str,
        id: &str,
        change: Change,
        events: &mut Vec<HarnessEvent>,
    ) {
        if let Change::Started(label) = change {
            self.reader(harness, parent, id, &label, false, events);
            return;
        }
        let Some(reader) = self.readers.get_mut(id) else { return };
        if reader.ended.is_some() && !matches!(change, Change::Ended(_)) {
            return;
        }
        match change {
            Change::Started(_) => {}
            Change::Message { role, text } => reader.message(harness, role, &text, events),
            Change::Act {
                call,
                kind,
                title,
                state,
                detail,
            } => {
                let Some(owner) = harness.task_to_thread.get(&reader.session) else {
                    return;
                };
                if state == "working" {
                    reader.answered_after_act = false;
                }
                let thread = &owner.thread;
                harness
                    .thread_tool_ids
                    .entry(thread.clone())
                    .or_default()
                    .insert(call.clone());
                let clean = |text: String| harness.redact_for_thread(Some(thread), &text);
                events.push(HarnessEvent::SubagentAct {
                    thread_id: thread.clone(),
                    harness_subagent_id: reader.session.clone(),
                    subagent_title: None,
                    harness_call_id: reader_call(&reader.session, &call),
                    kind: kind.map(String::from),
                    title: title.map(clean),
                    state: Some(state.into()),
                    detail: detail.map(clean),
                });
            }
            Change::Ended(state) => reader.end(harness, state, events),
        }
    }
}

impl Reader {
    fn message(&mut self, harness: &ClaudeHarness, role: &str, text: &str, events: &mut Vec<HarnessEvent>) {
        let Some(owner) = harness.task_to_thread.get(&self.session) else {
            return;
        };
        let text = harness.redact_for_thread(Some(&owner.thread), &strip_share_fences(text));
        if text.trim().is_empty() {
            return;
        }
        self.prompted |= role == "prompt";
        self.answered_after_act |= role == "answer";
        events.push(HarnessEvent::SubagentMessage {
            thread_id: owner.thread.clone(),
            harness_subagent_id: self.session.clone(),
            title: None,
            role: role.into(),
            text,
            begins: true,
        });
    }

    fn finish_or_wait(
        &mut self,
        harness: &mut ClaudeHarness,
        ready: bool,
        events: &mut Vec<HarnessEvent>,
    ) -> Option<Instant> {
        let end = self.pending_end.as_mut()?;
        if !ready {
            let now = Instant::now();
            let deadline = *end.deadline.get_or_insert(now + PREVIEW_WAIT);
            if now < deadline {
                return Some(deadline);
            }
        }
        let state = end.state;
        self.end(harness, state, events);
        None
    }

    fn end(&mut self, harness: &mut ClaudeHarness, state: &'static str, events: &mut Vec<HarnessEvent>) {
        let state = if self.pending_end.take().is_some_and(|end| end.state == "stopped") {
            "stopped"
        } else {
            state
        };
        if self.ended.is_some() && !(self.ended == Some("failed") && state == "stopped") {
            return;
        }
        if !self.prompted
            && let Some(prompt) = self.prompt.take()
        {
            self.message(harness, "prompt", &prompt, events);
        }
        if !self.answered_after_act
            && let Some(answer) = self.answer.take()
        {
            self.message(harness, "answer", &answer, events);
        }
        let Some(owner) = harness.task_to_thread.get_mut(&self.session) else {
            return;
        };
        let state = if owner.state == RunState::Stopping && state == "failed" {
            "stopped"
        } else {
            state
        };
        self.ended = Some(state);
        owner.state = RunState::Ended;
        events.push(HarnessEvent::SubagentUpdated {
            thread_id: owner.thread.clone(),
            harness_subagent_id: self.session.clone(),
            title: None,
            state: Some(state.into()),
            error: None,
            launch: None,
        });
    }
}
