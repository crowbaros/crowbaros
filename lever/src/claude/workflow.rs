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

fn agent_id(row: &Value) -> Option<&str> {
    let id = row["agentId"].as_str()?;
    (id.len() == 17 && id.starts_with('a') && id.bytes().all(|b| b.is_ascii_hexdigit())).then_some(id)
}

pub(super) fn folder(result: &Value) -> Option<&str> {
    let id = result["runId"].as_str()?;
    (result["status"] == "async_launched"
        && result["taskType"] == "local_workflow"
        && id.starts_with("wf_")
        && (4..=64).contains(&id.len())
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'))
    .then_some(id)
}

#[derive(Default)]
pub(super) struct Workflow {
    readers: HashMap<String, Reader>,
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

impl ClaudeHarness {
    pub(super) fn bind_workflow(&mut self, thread: &str, launcher: &str, value: &Value) {
        let result = &value["tool_use_result"];
        let Some(run) = folder(result) else { return };
        let Some(session) = self
            .thread_to_session
            .get(thread)
            .filter(|id| is_valid_uuid(id) && value["session_id"] == **id)
        else {
            return;
        };
        let Some(parent) = self.launcher_to_task.get(launcher) else {
            return;
        };
        if !self.task_to_thread.get(parent).is_some_and(|owner| {
            owner.thread == thread && owner.state == RunState::Working && result["taskId"] == owner.native_task
        }) || self.workflows.values().filter(|w| w.watch.is_some()).count() >= 16
        {
            return;
        }
        let Some(workflow) = self.workflows.get_mut(parent).filter(|w| w.watch.is_none()) else {
            return;
        };
        workflow.watch = Watch::start(
            configured_dir(&self.config).join("projects"),
            self.home.clone(),
            session.clone(),
            run.into(),
        );
        if workflow.watch.is_some() {
            self.thread_subagent_ids
                .entry(thread.into())
                .or_default()
                .insert(run.into());
            workflow.next = Some(Instant::now());
        }
    }

    pub(super) fn poll_workflows(&mut self, events: &mut Vec<HarnessEvent>) {
        let due = self
            .workflows
            .iter()
            .filter(|(_, w)| w.timeout() == Some(Duration::ZERO))
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for id in due {
            if let Some(mut workflow) = self.workflows.remove(&id)
                && !workflow.poll(self, &id, events)
            {
                self.workflows.insert(id, workflow);
            }
        }
    }
}

impl Workflow {
    pub(super) fn timeout(&self) -> Option<Duration> {
        self.next.map(|when| when.saturating_duration_since(Instant::now()))
    }

    pub(super) fn finish(&mut self, update: HarnessEvent) {
        self.finishing = Some(update);
        self.next = Some(Instant::now());
    }

    fn poll(&mut self, harness: &mut ClaudeHarness, parent: &str, events: &mut Vec<HarnessEvent>) -> bool {
        let mut drain = false;
        if let Some(watch) = self.watch.as_mut().filter(|watch| watch.reading) {
            match watch.results.try_recv() {
                Ok(batch) => {
                    watch.reading = false;
                    for (id, change) in batch.changes {
                        self.change(harness, parent, &id, change, events);
                    }
                    if batch.drained {
                        for reader in self.readers.values_mut() {
                            if reader.confirming
                                && let Some(state) = reader.pending_end
                            {
                                reader.end(harness, state, events);
                            }
                        }
                        if self.final_read {
                            self.watch = None;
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
            let pending = self.readers.values().any(|reader| reader.pending_end.is_some());
            if !watch.reading && (drain || pending || self.finishing.is_some()) {
                self.final_read = self.finishing.is_some();
                for reader in self.readers.values_mut() {
                    reader.confirming = reader.pending_end.is_some();
                }
                if !watch.read(self.readers.keys().cloned().collect()) {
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
            let Some(reader) = self.reader(harness, parent, id, label, true, events) else {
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
                    if let Some(owner) = harness.task_to_thread.get_mut(&reader.session) {
                        owner.stop = false;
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
        let title = usable_task_title(Some(label)).map(|label| harness.redact_for_thread(Some(&thread), &label));
        let known = self.readers.contains_key(id);
        if !known {
            if self.readers.len() >= MAX_READERS {
                return None;
            }
            let session = format!("claude-reader-{}", crate::sys::random_hex(16));
            harness
                .thread_subagent_ids
                .entry(thread.clone())
                .or_default()
                .insert(id.into());
            harness.register_subagent(
                session.clone(),
                SubagentOwner {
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
            let stop = harness.workflow_stop && !owner.ambiguous;
            changed |= owner.stop != stop;
            owner.stop = stop;
            if let Some(title) = title {
                changed |= title != reader.label;
                reader.label = title;
            }
        }
        if changed {
            events.push(HarnessEvent::SubagentUpdated {
                thread_id: thread,
                harness_subagent_id: reader.session.clone(),
                title: Some(reader.label.clone()),
                state: Some("working".into()),
                error: None,
                launch: None,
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
                    harness_call_id: format!("{}-{call}", reader.session),
                    kind: kind.map(String::from),
                    title: title.map(clean),
                    state: Some(state.into()),
                    detail: detail.map(clean),
                });
            }
            Change::Ended { state, result } => {
                if result.is_some() {
                    reader.answer = result;
                }
                reader.end(harness, state, events);
            }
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
