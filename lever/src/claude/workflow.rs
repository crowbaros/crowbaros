mod files;
pub(super) use files::{Change, snapshot};

use super::events::usable_task_title;
use super::{ClaudeHarness, HarnessEvent, RunState, SubagentOwner, configured_dir, is_valid_uuid};
use crate::fulcrum::strip_share_fences;
use crate::harness::SubagentLaunch;
use files::Watch;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::mpsc::TryRecvError;
use std::time::{Duration, Instant};

const MAX_READERS: usize = 1024;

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
    next: Option<Instant>,
    finishing: Option<HarnessEvent>,
    final_read: bool,
}

struct Reader {
    session: String,
    label: String,
    prompt: Option<String>,
    answer: Option<String>,
    prompted: bool,
    answered: bool,
    ended: Option<&'static str>,
    pending_end: Option<&'static str>,
    confirming: bool,
}

pub(super) fn bind(
    harness: &mut ClaudeHarness,
    thread: &str,
    launcher: &str,
    value: &Value,
    events: &mut Vec<HarnessEvent>,
) {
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
    if let Some((previous, workflow)) = harness.workflows.iter().find(|(id, _)| {
        harness
            .task_to_thread
            .get(*id)
            .is_some_and(|owner| owner.workflow_folder.as_deref() == Some(run))
    }) {
        if workflow.finishing.is_none() {
            return;
        }
        flush(harness, &previous.clone(), events);
    }
    if harness.workflows.values().filter(|w| w.watch.is_some()).count() >= 16 {
        return;
    }
    let (Some(workflow), Some(owner)) = (
        harness.workflows.get_mut(&parent),
        harness.task_to_thread.get_mut(&parent),
    ) else {
        return;
    };
    workflow.watch = Watch::start(
        configured_dir(&harness.config).join("projects"),
        harness.home.clone(),
        session,
        run.into(),
        workflow.resumes(run),
    );
    if workflow.watch.is_some() {
        owner.workflow_folder = Some(run.into());
        harness
            .thread_subagent_ids
            .entry(thread.into())
            .or_default()
            .insert(run.into());
        workflow.next = Some(Instant::now());
    }
}

pub(super) fn poll_due(harness: &mut ClaudeHarness, events: &mut Vec<HarnessEvent>) {
    let due = harness
        .workflows
        .iter()
        .filter(|(_, w)| w.timeout() == Some(Duration::ZERO))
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
        workflow.poll(harness, id, events);
    }
}

pub(super) fn finishing_at_exit(harness: &mut ClaudeHarness, events: &mut Vec<HarnessEvent>) -> bool {
    let pending = harness
        .workflows
        .iter()
        .filter(|(_, workflow)| workflow.finishing.is_some())
        .map(|(id, _)| id.clone())
        .collect::<Vec<_>>();
    if !pending.is_empty() {
        let started = harness.workflow_exit.get_or_insert_with(Instant::now);
        if started.elapsed() < Duration::from_secs(1) {
            return true;
        }
        for id in pending {
            flush(harness, &id, events);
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
        self.finishing = Some(update);
        self.next = Some(Instant::now());
    }

    fn poll(&mut self, harness: &mut ClaudeHarness, parent: &str, events: &mut Vec<HarnessEvent>) -> bool {
        let mut drain = false;
        let mut last = false;
        if let Some(watch) = self.watch.as_mut().filter(|watch| watch.reading) {
            match watch.results.try_recv() {
                Ok(batch) => {
                    watch.reading = false;
                    for (id, change) in batch.changes {
                        self.change(harness, parent, &id, change, events);
                    }
                    if batch.drained && self.final_read {
                        if batch.journal_partial || !batch.partial_readers.is_empty() {
                            last = true;
                        } else {
                            self.watch = None;
                        }
                    } else if batch.drained && !batch.journal_partial {
                        for (id, reader) in &mut self.readers {
                            if reader.confirming
                                && !batch.partial_readers.contains(id)
                                && (reader.prompted || reader.prompt.is_none())
                                && (reader.answered || reader.answer.is_none())
                                && let Some(state) = reader.pending_end
                            {
                                reader.end(harness, state, events);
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
        if let Some(watch) = self.watch.as_mut() {
            let pending = self
                .readers
                .values()
                .any(|reader| reader.pending_end.is_some() && !reader.confirming);
            if !watch.reading && (drain || pending || self.finishing.is_some()) {
                self.final_read = self.finishing.is_some();
                for reader in self.readers.values_mut() {
                    reader.confirming = reader.pending_end.is_some();
                }
                if !watch.read(self.readers.keys().cloned().collect(), last) {
                    self.watch = None;
                }
            }
            let delay = if self.finishing.is_some() || pending || drain {
                25
            } else {
                150
            };
            self.next = Some(Instant::now() + Duration::from_millis(delay));
        }
        if self.watch.is_some() {
            return false;
        }
        self.next = None;
        for reader in self.readers.values_mut() {
            if let Some(state) = reader.pending_end {
                reader.end(harness, state, events);
            }
        }
        let Some(update) = self.finishing.take() else {
            return false;
        };
        let fallback = match &update {
            HarnessEvent::SubagentUpdated { state: Some(state), .. } if state == "stopped" => "stopped",
            _ => "interrupted",
        };
        for reader in self.readers.values_mut() {
            if reader.ended.is_none() {
                reader.end(harness, fallback, events);
            }
        }
        events.push(update);
        true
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
            let follow = self.watch.is_some();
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
                if follow && reader.ended.is_none() {
                    reader.pending_end = Some(state);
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
                    answered: false,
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
        self.answered |= role == "answer";
        events.push(HarnessEvent::SubagentMessage {
            thread_id: owner.thread.clone(),
            harness_subagent_id: self.session.clone(),
            title: None,
            role: role.into(),
            text,
            begins: true,
        });
    }

    fn end(&mut self, harness: &mut ClaudeHarness, state: &'static str, events: &mut Vec<HarnessEvent>) {
        let state = if self.pending_end.take() == Some("stopped") {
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
        if !self.answered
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
