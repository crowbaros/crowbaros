//! Permission requests, session updates, subagent routing, and ID redaction
//! for [`AcpHarness`].

use super::dialect::ChildUpdateBody;
use super::format::{
    content_block_text, extract_model_catalog, harness_commands, lever_request, lever_request_detail, map_tool_kind,
    map_tool_status, request_detail, session_update, tool_detail,
};
use super::pictures::{CallFacts, act_images};
use super::{
    AcpHarness, ChildPrompts, ChildStatus, Covered, PendingRequest, PendingRpc, PendingSubagentCall, Permission,
    PromptFrom, QuestionCall, RunEnd, RunLink,
};
use crate::format::redact_ids;
use crate::harness::{Failure, HarnessEvent, LaunchEvent, LaunchSender, SubagentLaunch};
use agent_client_protocol_schema::MaybeUndefined;
use agent_client_protocol_schema::v1::{
    AGENT_METHOD_NAMES, CLIENT_METHOD_NAMES, CancelRequestNotification, CreateElicitationRequest,
    CreateElicitationResponse, ElicitationAction, ElicitationMode, ElicitationScope, IdleStopReason,
    PermissionOptionKind, RequestId, RequestPermissionOutcome, RequestPermissionRequest, RequestPermissionResponse,
    SessionId, SessionUpdate, StateUpdate, ToolCall, ToolCallStatus, ToolCallUpdate,
};
use crowbar_protocol::lever::FailureCause;
use serde_json::Value;
use std::collections::HashMap;

struct ChildReport {
    title: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

impl super::PromptCalls {
    fn cancelling(&self) -> bool {
        self.stopping || self.cancel_reason.is_some()
    }

    fn progress(&mut self, id: Option<&str>) {
        self.notice = None;
        if !self.cancelling() {
            self.empty_calls.clear();
        } else if let Some(id) = id {
            self.empty_calls.remove(id);
        }
    }
}

impl AcpHarness {
    pub(super) fn is_prompt_worker(&self, id: &str) -> bool {
        self.child_prompts
            .get(id)
            .is_some_and(|prompts| prompts.from == PromptFrom::Worker)
    }

    fn child_prompt_begins(&mut self, child: &str, from: PromptFrom, id: Option<&str>) -> Option<bool> {
        let Some(prompts) = self.child_prompts.get_mut(child) else {
            let last = id.map(str::to_owned);
            self.child_prompts.insert(child.to_owned(), ChildPrompts { from, last });
            return Some(true);
        };
        if prompts.from != from {
            return None;
        }
        let begins = id.is_some() && prompts.last.is_some() && id != prompts.last.as_deref();
        if let Some(id) = id {
            prompts.last = Some(id.to_owned());
        }
        Some(begins)
    }

    fn workers_mut(&mut self, thread: &str) -> Option<&mut super::WorkerTurn> {
        self.pending.values_mut().find_map(|rpc| match rpc {
            PendingRpc::Prompt { thread_id, workers, .. } if thread_id == thread => workers.as_deref_mut(),
            _ => None,
        })
    }

    fn active_workers(&self, thread: &str) -> Option<&super::WorkerTurn> {
        self.pending.values().find_map(|rpc| match rpc {
            PendingRpc::Prompt {
                thread_id,
                workers: Some(workers),
                ..
            } if thread_id == thread && self.thread_to_session.get(thread) == Some(&workers.root) => {
                Some(workers.as_ref())
            }
            _ => None,
        })
    }

    fn child_for_tool(&self, thread: &str, tool: &Value) -> Option<(String, Option<String>)> {
        if let Some(child) = self.dialect.extract_child_meta(tool) {
            return Some(child);
        }
        let id = self.dialect.worker_caller(tool["toolCallId"].as_str()?)?;
        (self.is_prompt_worker(id) && self.active_workers(thread)?.contains(id))
            .then(|| (id.to_owned(), self.child_titles.get(id).cloned()))
    }

    pub(super) fn prompt_calls(&mut self, thread: &str) -> Option<&mut super::PromptCalls> {
        self.pending.values_mut().find_map(|rpc| match rpc {
            PendingRpc::Prompt {
                thread_id,
                prompt_calls,
                ..
            } if thread_id == thread => Some(prompt_calls),
            _ => None,
        })
    }

    pub(super) fn notify_cancel(&mut self, session: &str) {
        let cancel = super::CancelNotification::new(SessionId::new(session.to_string()));
        self.transport
            .send_notification(AGENT_METHOD_NAMES.session_cancel, &cancel);
        let _ = self.transport.process.on_writable();
    }

    fn cancel_failed_prompt(&mut self, thread: &str, session: &str, failure: Failure) {
        if let Some(calls) = self.prompt_calls(thread)
            && !calls.cancelling()
        {
            calls.cancel_reason = Some(Box::new(failure));
            self.notify_cancel(session);
        }
    }

    fn prompt_progress(&mut self, thread: &str) {
        if let Some(calls) = self.prompt_calls(thread) {
            calls.progress(None);
        }
    }

    fn accept_prompt_call(&mut self, thread: &str, session: &str, call: &ToolCall) -> bool {
        let limit = self.dialect.empty_call_limit(call);
        let Some(calls) = self.prompt_calls(thread) else {
            return true;
        };
        let Some((limit, message)) = limit else {
            calls.progress(Some(&call.tool_call_id.0));
            return true;
        };
        if calls.cancelling() {
            return false;
        }
        if calls.empty_calls.len() >= limit && !calls.empty_calls.contains(call.tool_call_id.0.as_ref()) {
            self.cancel_failed_prompt(thread, session, message.into());
            return false;
        }
        calls.empty_calls.insert(call.tool_call_id.0.to_string());
        true
    }

    fn accept_worker_call(&mut self, thread: &str, session: &str, call: &str, update: bool) -> bool {
        if self.dialect.worker_caller(call).is_none() {
            return true;
        }
        if self.thread_to_session.get(thread).is_none_or(|root| root != session) {
            return false;
        }
        self.prompt_calls(thread).is_some_and(|calls| {
            if update {
                calls.worker_statuses.contains_key(call)
            } else {
                !calls.stopping
            }
        })
    }

    fn note_worker_call(&mut self, thread: &str, call: &str, status: Option<ToolCallStatus>) {
        if self.dialect.worker_caller(call).is_some()
            && let Some(calls) = self.prompt_calls(thread)
        {
            let current = calls
                .worker_statuses
                .entry(call.to_owned())
                .or_insert(ToolCallStatus::Pending);
            if let Some(status) = status {
                *current = status;
            }
        }
    }

    pub(super) fn stop_worker_calls(
        &self,
        thread: &str,
        calls: &HashMap<String, ToolCallStatus>,
        workers: Option<&super::WorkerTurn>,
        events: &mut Vec<HarnessEvent>,
    ) {
        for (call, status) in calls {
            if !matches!(status, ToolCallStatus::Pending | ToolCallStatus::InProgress) {
                continue;
            }
            let child = self
                .dialect
                .worker_caller(call)
                .filter(|id| workers.is_some_and(|w| w.contains(id)));
            events.push(if let Some(id) = child {
                HarnessEvent::SubagentAct {
                    thread_id: thread.to_owned(),
                    harness_subagent_id: id.to_owned(),
                    subagent_title: None,
                    harness_call_id: call.clone(),
                    kind: None,
                    title: None,
                    state: Some("failed".into()),
                    detail: None,
                }
            } else {
                HarnessEvent::Act {
                    thread_id: thread.to_owned(),
                    harness_call_id: call.clone(),
                    is_new: false,
                    kind: None,
                    title: None,
                    state: Some("failed".into()),
                    detail: None,
                }
            });
        }
    }

    fn earlier_worker(&self, thread: &str, call: &str) -> bool {
        self.dialect.worker_caller(call).is_some_and(|id| {
            self.thread_subagent_ids.get(thread).is_some_and(|ids| ids.contains(id))
                && !self.active_workers(thread).is_some_and(|workers| workers.contains(id))
        })
    }

    pub(super) fn attach_workers(&mut self, thread: &str, batch: super::WorkerBatch, events: &mut Vec<HarnessEvent>) {
        let known = self.known_ids(Some(thread));
        let mut ids = std::collections::HashSet::new();
        if batch.members.iter().any(|worker| {
            worker.session_id.is_empty()
                || !ids.insert(worker.session_id.as_str())
                || known.contains(&worker.session_id.as_str())
        }) {
            return;
        }
        for worker in &batch.members {
            if !self.register_child(thread, &worker.session_id, Some(&worker.title)) {
                return;
            }
            self.child_prompt_begins(&worker.session_id, PromptFrom::Worker, None);
        }
        let Some(workers) = self.workers_mut(thread) else {
            return;
        };
        workers.attach(&batch.members, batch.reports);
        for worker in batch.members {
            let id = worker.session_id;
            events.push(HarnessEvent::SubagentUpdated {
                thread_id: thread.to_owned(),
                harness_subagent_id: id.clone(),
                title: Some(worker.title.clone()),
                state: Some("working".into()),
                error: None,
                launch: Some(Default::default()),
            });
            let text = self.redact_for_thread(Some(thread), &crate::fulcrum::strip_share_fences(&worker.prompt));
            if !text.trim().is_empty() {
                events.push(HarnessEvent::SubagentMessage {
                    thread_id: thread.to_owned(),
                    harness_subagent_id: id,
                    title: Some(worker.title),
                    role: "prompt".into(),
                    text,
                    begins: true,
                });
            }
        }
    }

    pub(super) fn finish_workers(
        &self,
        thread: &str,
        workers: &super::WorkerTurn,
        stopped: bool,
        events: &mut Vec<HarnessEvent>,
    ) {
        for (id, report) in workers.reports() {
            let reply = report
                .map(|text| self.redact_for_thread(Some(thread), &crate::fulcrum::strip_share_fences(text)))
                .filter(|text| !text.trim().is_empty());
            let (state, error) = if stopped {
                ("stopped", None)
            } else if let Some(text) = reply {
                events.push(HarnessEvent::SubagentMessage {
                    thread_id: thread.to_owned(),
                    harness_subagent_id: id.clone(),
                    title: None,
                    role: "answer".into(),
                    text,
                    begins: false,
                });
                ("done", None)
            } else {
                (
                    "failed",
                    Some("Lever found no report from this worker before the turn ended.".to_owned()),
                )
            };
            events.push(HarnessEvent::SubagentUpdated {
                thread_id: thread.to_owned(),
                harness_subagent_id: id.clone(),
                title: None,
                state: Some(state.into()),
                error,
                launch: None,
            });
        }
    }

    pub(super) fn handle_permission_request(
        &mut self,
        rpc_id: RequestId,
        params: Option<&Value>,
        events: &mut Vec<HarnessEvent>,
    ) {
        let request = params.and_then(|p| serde_json::from_value::<RequestPermissionRequest>(p.clone()).ok());
        let resolved = request.as_ref().and_then(|r| {
            let sid = r.session_id.0.as_ref();
            if let Some(owner) = self.child_to_thread.get(sid).cloned() {
                if self.is_prompt_worker(sid) || self.thread_loading(&owner) {
                    return None;
                }
                let title = self.child_titles.get(sid).cloned();
                return Some((owner, Some(sid.to_string()), title));
            }
            if self.loading_sessions.contains(sid) {
                return None;
            }
            let owner = self.session_to_thread.get(sid).cloned()?;
            let call = r.tool_call.tool_call_id.0.as_ref();
            if !self.accept_worker_call(&owner, sid, call, false) {
                return None;
            }
            if let Some((child_sid, child_title)) = self.child_for_tool(&owner, &params?["toolCall"]) {
                let effective_title = child_title.or_else(|| self.child_titles.get(&child_sid).cloned());
                Some((owner, Some(child_sid), effective_title))
            } else if self
                .prompt_calls(&owner)
                .is_some_and(|calls| calls.cancel_reason.is_some())
            {
                None
            } else {
                Some((owner, None, None))
            }
        });
        let (Some(request), Some((thread_id, harness_subagent_id, subagent_title))) = (request, resolved) else {
            self.transport.send_result_response(
                rpc_id,
                RequestPermissionResponse::new(RequestPermissionOutcome::Cancelled),
            );
            let _ = self.transport.process.on_writable();
            return;
        };
        if let Some(ref child_sid) = harness_subagent_id
            && !self.register_child(&thread_id, child_sid, subagent_title.as_deref())
        {
            self.transport.send_result_response(
                rpc_id,
                RequestPermissionResponse::new(RequestPermissionOutcome::Cancelled),
            );
            let _ = self.transport.process.on_writable();
            return;
        }
        let mut options = Vec::new();
        let mut answers = Vec::new();
        for option in &request.options {
            let ours = match option.kind {
                PermissionOptionKind::AllowOnce => "once",
                PermissionOptionKind::AllowAlways => "always",
                PermissionOptionKind::RejectOnce => "no",
                PermissionOptionKind::RejectAlways => "never",
                _ => continue,
            };
            if options.iter().any(|(o, _): &(String, String)| o == ours) {
                continue;
            }
            options.push((ours.to_string(), option.option_id.0.as_ref().to_string()));
            let name = if let Some(warning) = self.dialect.permission_warning(option) {
                let label = match option.name.trim() {
                    "" => crowbar_protocol::lever::answer_label(ours),
                    name => name,
                };
                format!("{label}\n{warning}")
            } else {
                option.name.clone()
            };
            answers.push((ours.to_string(), name));
        }
        if answers.is_empty() {
            self.transport.send_result_response(
                rpc_id,
                RequestPermissionResponse::new(RequestPermissionOutcome::Cancelled),
            );
            let _ = self.transport.process.on_writable();
            return;
        }
        if harness_subagent_id.is_none() {
            self.prompt_progress(&thread_id);
        }
        let call_id = request.tool_call.tool_call_id.0.as_ref().to_string();
        let lever = params.and_then(|params| self.dialect.lever_call(&params["toolCall"]));
        let fields = lever.as_ref().map_or(request.tool_call.fields, lever_request);
        let image = super::format::image_permission(&fields);
        let covered = match &lever {
            Some(call) if self.dialect.rule_restricts(call.tool) => Covered::Never,
            Some(call) if call.guarded => Covered::WhenWritable,
            Some(_) => Covered::InFullAccess,
            None if image || params.is_some_and(|params| self.dialect.generates_image(&params["toolCall"])) => {
                Covered::Never
            }
            None => Covered::InFullAccess,
        };
        self.thread_tool_ids
            .entry(thread_id.clone())
            .or_default()
            .insert(call_id.clone());
        let kind = fields.kind.map(|k| map_tool_kind(k).to_string());
        // Do not redact request details so the person sees the exact command or diff to approve.
        let (kind, detail, path) = match (&lever, self.dialect.permission_command(&fields)) {
            _ if image => (Some(crate::mcp::TOOL_GENERATE_IMAGE.to_owned()), None, None),
            (Some(call), _) => (kind, lever_request_detail(call, &self.home), None),
            (None, Some(command)) => (kind, Some(command), None),
            (None, None) => {
                let (detail, path) = request_detail(fields.kind, &fields, &self.home);
                (kind, detail, path)
            }
        };
        let raw_title = fields
            .title
            .filter(|t| !t.trim().is_empty())
            .or_else(|| path.clone())
            .or_else(|| detail.as_ref().and_then(|d| d.lines().next().map(str::to_string)))
            .unwrap_or_else(|| "Act".to_string());
        let title = if harness_subagent_id.is_some() {
            self.dialect
                .strip_child_title_prefix(&raw_title, subagent_title.as_deref())
        } else if self.earlier_worker(&thread_id, &call_id) {
            format!("Worker from an earlier turn · {raw_title}")
        } else {
            raw_title
        };
        let handle = self.next_permission;
        self.next_permission += 1;
        self.permissions.insert(
            handle,
            Permission {
                rpc_id,
                request: PendingRequest::Tool { covered, options },
            },
        );
        if self.dialect.worker_caller(&call_id).is_some()
            && let Some(workers) = self.workers_mut(&thread_id)
        {
            workers.requests.push(handle);
        }
        self.note_worker_call(&thread_id, &call_id, None);
        if let Some(child) = harness_subagent_id.as_deref() {
            let parent = params.and_then(|p| self.dialect.child_parent(&p["toolCall"]));
            self.observe_child(&thread_id, child, subagent_title.as_deref(), parent, true, events);
        }
        events.push(HarnessEvent::PermissionRequested {
            thread_id,
            harness_subagent_id,
            subagent_title,
            handle,
            harness_call_id: call_id,
            kind,
            title,
            detail,
            path,
            answers,
            questions: Vec::new(),
        });
    }

    fn question_calls<'a>(
        pending: &'a mut HashMap<i64, PendingRpc>,
        thread: &str,
    ) -> Option<&'a mut HashMap<String, QuestionCall>> {
        pending.values_mut().find_map(|rpc| match rpc {
            PendingRpc::Prompt {
                thread_id,
                question_calls,
                ..
            } if thread_id == thread => Some(question_calls),
            _ => None,
        })
    }

    fn question_request(&mut self, rpc_id: &RequestId, params: &Value) -> Option<HarnessEvent> {
        let request = serde_json::from_value::<CreateElicitationRequest>(params.clone()).ok()?;
        if serde_json::to_value(&request).ok()? != *params || request.meta.is_some() {
            return None;
        }
        let ElicitationMode::Form(form) = request.mode else {
            return None;
        };
        let ElicitationScope::Session(scope) = form.scope else {
            return None;
        };
        let session = scope.session_id.0.as_ref();
        let thread_id = self.session_to_thread.get(session)?.clone();
        let call_id = scope.tool_call_id?.0.to_string();
        if self.thread_to_session.get(&thread_id)? != session || self.thread_loading(&thread_id) {
            return None;
        }
        let forms = self.dialect.question_forms()?;
        let mut questions = forms.questions(&form.requested_schema)?;
        let says_nothing = request.message.trim().is_empty() || forms.generic_message(&request.message);
        let handle = self.next_permission;
        let call = Self::question_calls(&mut self.pending, &thread_id)?.get_mut(&call_id)?;
        if !call.pending || call.handle.is_some() {
            return None;
        }
        call.handle = Some(handle);
        let harness_subagent_id = call.worker.clone();
        let subagent_title = harness_subagent_id
            .as_ref()
            .and_then(|id| self.child_titles.get(id))
            .cloned();
        self.next_permission += 1;
        self.permissions.insert(
            handle,
            Permission {
                rpc_id: rpc_id.clone(),
                request: PendingRequest::Questions(questions.clone()),
            },
        );
        for option in questions.iter_mut().flat_map(|q| &mut q.options) {
            option.id.clone_from(&option.label);
        }
        let title = if says_nothing {
            "Question".into()
        } else {
            request.message
        };
        let title = if self.earlier_worker(&thread_id, &call_id) {
            format!("Worker from an earlier turn · {title}")
        } else {
            title
        };
        Some(HarnessEvent::PermissionRequested {
            thread_id,
            harness_subagent_id,
            subagent_title,
            handle,
            harness_call_id: String::new(),
            kind: Some("question".into()),
            title,
            detail: None,
            path: None,
            answers: vec![("no".into(), "Skip".into())],
            questions,
        })
    }

    pub(super) fn handle_question_form(
        &mut self,
        rpc_id: RequestId,
        params: Option<&Value>,
        events: &mut Vec<HarnessEvent>,
    ) {
        if let Some(event) = params.and_then(|p| self.question_request(&rpc_id, p)) {
            events.push(event);
        } else {
            self.transport
                .send_result_response(rpc_id, CreateElicitationResponse::new(ElicitationAction::Cancel));
        }
    }

    pub(super) fn handle_cancel_request(&mut self, params: Option<&Value>, events: &mut Vec<HarnessEvent>) {
        let Some(cancel) = params.and_then(|p| serde_json::from_value::<CancelRequestNotification>(p.clone()).ok())
        else {
            return;
        };
        let handle = self
            .permissions
            .iter()
            .find(|(_, permission)| permission.rpc_id == cancel.request_id)
            .map(|(handle, _)| *handle);
        if let Some(handle) = handle {
            self.withdraw_permission(handle, events);
        }
    }

    pub(super) fn withdraw_permission(&mut self, handle: u64, events: &mut Vec<HarnessEvent>) {
        if let Some(permission) = self.permissions.remove(&handle) {
            permission.cancel(&mut self.transport);
            let _ = self.transport.process.on_writable();
            events.push(HarnessEvent::PermissionWithdrawn { handle });
        }
    }

    #[must_use]
    pub(super) fn register_child(&mut self, thread_id: &str, child_sid: &str, title: Option<&str>) -> bool {
        if child_sid.is_empty()
            || self.session_to_thread.contains_key(child_sid)
            || self
                .child_to_thread
                .get(child_sid)
                .is_some_and(|owner| owner != thread_id)
        {
            return false;
        }
        self.thread_subagent_ids
            .entry(thread_id.to_string())
            .or_default()
            .insert(child_sid.to_string());
        self.child_to_thread
            .insert(child_sid.to_string(), thread_id.to_string());
        if let Some(clean) = title.map(str::trim).filter(|s| !s.is_empty()) {
            self.child_titles.insert(child_sid.to_string(), clean.to_string());
        }
        true
    }

    fn take_launcher_call(
        &mut self,
        thread_id: &str,
        session_id: &str,
        tc: &ToolCall,
        title: &str,
        raw_update: &Value,
        events: &mut Vec<HarnessEvent>,
    ) -> bool {
        if !self
            .dialect
            .is_subagent_tool(title, tc.kind, tc.raw_input.as_ref(), raw_update)
        {
            return false;
        }
        let call_id = tc.tool_call_id.0.as_ref().to_string();
        let (title, prompt, child_sid) = self
            .dialect
            .extract_subagent_call_fields(tc.raw_input.as_ref(), tc.raw_output.as_ref());
        let key = (session_id.to_string(), call_id.clone());
        let prompt_waits = tc.status != ToolCallStatus::Completed && self.continues_child(tc.raw_input.as_ref());
        if self.pending_subagent_calls.contains_key(&key) {
            return true;
        }
        let id = self.begin_launcher(thread_id, session_id, events);
        self.pending_subagent_calls.insert(
            key,
            PendingSubagentCall {
                thread_id: thread_id.to_string(),
                id,
                assigned_run: None,
                awaiting_start: false,
                observed: false,
                sender_run: self.child_launchers.get(session_id).and_then(|l| l.run),
                title,
                prompt,
                child_session_id: child_sid,
                prompt_waits,
                prompt_given: false,
            },
        );
        self.bind_launcher(thread_id, session_id, &call_id, None, None, events);
        true
    }

    fn continues_child(&self, input: Option<&Value>) -> bool {
        self.dialect.extract_subagent_call_fields(input, None).2.is_some()
    }

    fn take_launcher_update(
        &mut self,
        thread_id: &str,
        session_id: &str,
        launched_by: Option<&str>,
        tcu: &ToolCallUpdate,
        events: &mut Vec<HarnessEvent>,
    ) -> bool {
        let call_id = tcu.tool_call_id.0.as_ref().to_string();
        let key = (session_id.to_string(), call_id.clone());
        let continues = self.continues_child(tcu.fields.raw_input.as_ref());
        let Some(call) = self.pending_subagent_calls.get_mut(&key) else {
            return false;
        };
        if call.thread_id != thread_id {
            return true;
        }
        if call.awaiting_start {
            return true;
        }
        let (new_title, new_prompt, new_child_sid) = self
            .dialect
            .extract_subagent_call_fields(tcu.fields.raw_input.as_ref(), tcu.fields.raw_output.as_ref());
        let launcher_title = tcu
            .fields
            .title
            .as_deref()
            .map(|t| match launched_by {
                Some(parent) => self
                    .dialect
                    .strip_child_title_prefix(t, self.child_titles.get(parent).map(String::as_str)),
                None => t.to_string(),
            })
            .map(|t| t.trim().to_string())
            .filter(|s| !s.is_empty() && !self.dialect.is_launcher_placeholder_title(s));
        if let Some(t) = new_title.or(launcher_title) {
            call.title = Some(t);
        }
        if let Some(p) = new_prompt {
            call.prompt = Some(p);
        }
        if tcu.fields.status == Some(ToolCallStatus::Completed)
            && call.prompt_waits
            && call.assigned_run.is_none()
            && let Some(child) = call.child_session_id.clone()
            && self.child_launchers.get(&child).is_some_and(|launch| {
                launch
                    .runs
                    .iter()
                    .any(|run| run.calls.contains(&key) && launch.shares_failed_attempt(run))
            })
        {
            call.awaiting_start = true;
            self.place_acceptances(thread_id, &child, events);
            return true;
        }
        call.prompt_waits = tcu.fields.status != Some(ToolCallStatus::Completed) && (call.prompt_waits || continues);
        // Ignore later child_session_id values so a launcher cannot hijack another subagent.
        if call.child_session_id.is_none() {
            call.child_session_id = new_child_sid;
        }
        let named_child = call.child_session_id.clone();
        let launch = call.id;
        let sender_run = call.sender_run;
        let refused = named_child
            .as_ref()
            .filter(|child| {
                !call.observed
                    && self.child_launchers.get(*child).is_some_and(|prior| {
                        prior.status == ChildStatus::Ended && prior.run.is_some_and(|run| run < launch)
                    })
            })
            .map(|child| (child.clone(), call.title.clone()));
        let failed = tcu.fields.status == Some(ToolCallStatus::Failed);
        let error = failed.then(|| {
            tool_detail(
                tcu.fields.content.as_deref().unwrap_or(&[]),
                tcu.fields.raw_output.as_ref(),
                tcu.fields.raw_input.as_ref(),
            )
            .map(|d| {
                let mut ids = self.known_ids(Some(thread_id));
                ids.extend(named_child.as_deref());
                redact_ids(&d, ids)
            })
        });
        let child_known = self.bind_launcher(
            thread_id,
            session_id,
            &call_id,
            tcu.fields.status,
            error.clone().flatten(),
            events,
        );
        if matches!(
            tcu.fields.status,
            Some(ToolCallStatus::Completed | ToolCallStatus::Failed)
        ) {
            let unresolved = self.release_launcher(&key, failed, events);
            if failed && !child_known {
                events.push(HarnessEvent::LauncherRefused {
                    thread_id: thread_id.to_owned(),
                    run: sender_run,
                    call: launch,
                    refused,
                    parent: launched_by.map(str::to_owned),
                    harness_call_id: call_id,
                    detail: error.flatten(),
                });
            }
            events.push(HarnessEvent::Launch {
                thread_id: thread_id.to_owned(),
                event: LaunchEvent::Finished {
                    call: launch,
                    unresolved,
                },
            });
            if let Some(child) = named_child {
                self.place_acceptances(thread_id, &child, events);
            }
        }
        true
    }

    fn begin_launcher(&self, thread: &str, session: &str, events: &mut Vec<HarnessEvent>) -> u64 {
        let sender = if self.session_to_thread.get(session).is_some_and(|t| t == thread) {
            self.pending
                .values()
                .find_map(|rpc| match rpc {
                    PendingRpc::Prompt { thread_id, turn, .. } if thread_id == thread => {
                        Some(LaunchSender::Turn(*turn))
                    }
                    _ => None,
                })
                .unwrap_or(LaunchSender::Session)
        } else if let Some(run) = self.child_launchers.get(session).and_then(|launch| launch.run) {
            LaunchSender::Helper(run)
        } else if let Some(turn) = self
            .child_retired_turn
            .get(session)
            .copied()
            .or_else(|| self.retired_root_to_thread.get(session).and_then(|(_, turn)| *turn))
        {
            LaunchSender::Turn(turn)
        } else {
            LaunchSender::Unknown
        };
        let call = SubagentLaunch::next_id();
        events.push(HarnessEvent::Launch {
            thread_id: thread.into(),
            event: LaunchEvent::Sent { call, sender },
        });
        call
    }

    fn start_run(
        &mut self,
        thread: &str,
        child: &str,
        calls: Vec<super::LauncherKey>,
        creator: Option<&str>,
        end: Option<RunEnd>,
        events: &mut Vec<HarnessEvent>,
    ) {
        let implicit = creator.filter(|_| calls.is_empty()).map(|parent| {
            if parent != child
                && self.child_to_thread.get(parent).is_some_and(|owner| owner == thread)
                && self
                    .child_launchers
                    .get(parent)
                    .is_some_and(|launch| launch.status == ChildStatus::Ended)
                && end.is_none()
            {
                let title = self.child_titles.get(parent).cloned();
                self.observe_child(thread, parent, title.as_deref(), None, true, events);
            }
            self.begin_launcher(thread, parent, events)
        });
        let run = SubagentLaunch::next_id();
        let mut sources = Vec::with_capacity(calls.len().max(1));
        sources.extend(implicit);
        for key in &calls {
            if let Some(call) = self.pending_subagent_calls.get_mut(key) {
                call.assigned_run = (calls.len() == 1).then_some(run);
                call.observed = true;
                sources.push(call.id);
            }
        }
        events.push(HarnessEvent::Launch {
            thread_id: thread.into(),
            event: LaunchEvent::Started { run, calls: sources },
        });
        if let Some(call) = implicit {
            events.push(HarnessEvent::Launch {
                thread_id: thread.into(),
                event: LaunchEvent::Finished {
                    call,
                    unresolved: Vec::new(),
                },
            });
        }
        let sender = match calls.as_slice() {
            [] => creator,
            [one] => Some(one.0.as_str()),
            _ => None,
        };
        if let Some(parent) = sender {
            self.set_creator(thread, child, parent);
        }
        let launcher = self.child_launchers.entry(child.to_owned()).or_default();
        if sender.is_none() {
            launcher.parent = None;
        }
        launcher.run = Some(run);
        launcher.start_controls(run);
        launcher.ambiguous = sender.is_none();
        if let Some(previous) = launcher.runs.last_mut() {
            previous.replaced = true;
        }
        if !calls.is_empty() {
            launcher.runs.push(super::ObservedRun {
                id: run,
                link: if calls.len() > 1 {
                    RunLink::Waiting
                } else {
                    RunLink::Matched
                },
                continuing: calls.iter().any(|key| {
                    self.pending_subagent_calls
                        .get(key)
                        .is_some_and(|call| call.prompt_waits)
                }),
                stop_asked: false,
                calls,
                end,
                replaced: false,
            });
        }
    }

    fn pending_launcher(&self, thread: &str, child: &str, created_by: Option<&str>) -> Vec<super::LauncherKey> {
        self.pending_subagent_calls
            .iter()
            .filter_map(|(key, call)| {
                if call.thread_id != thread || call.assigned_run.is_some() {
                    return None;
                }
                let matches = match call.child_session_id.as_deref() {
                    Some(id) => id == child,
                    None => created_by == Some(key.0.as_str()),
                };
                matches.then(|| key.clone())
            })
            .collect()
    }

    fn release_launcher(&mut self, key: &super::LauncherKey, failed: bool, events: &mut Vec<HarnessEvent>) -> Vec<u64> {
        let removed = self.pending_subagent_calls.remove(key);
        let unplaced = removed.filter(|call| call.observed && call.assigned_run.is_none());
        let mut unresolved = Vec::new();
        for (child, launcher) in &mut self.child_launchers {
            for run in &mut launcher.runs {
                if run.unconfirmed_end() {
                    run.calls.retain(|candidate| candidate != key);
                    continue;
                }
                if run.link == RunLink::Waiting
                    && run.calls.contains(key)
                    && let Some(call) = unplaced
                        .as_ref()
                        .filter(|call| call.child_session_id.as_ref().is_none_or(|named| named == child))
                {
                    if failed && (run.end.is_none() || run.stop_asked && run.end == Some(RunEnd::Unsuccessful)) {
                        events.push(HarnessEvent::Launch {
                            thread_id: call.thread_id.clone(),
                            event: LaunchEvent::UncertainFailure {
                                run: run.id,
                                call: call.id,
                            },
                        });
                    } else if !failed || !run.stop_asked && run.end == Some(RunEnd::Unsuccessful) {
                        run.link = RunLink::Indeterminate;
                        unresolved.push(run.id);
                    }
                }
                run.calls.retain(|candidate| candidate != key);
            }
            launcher.runs.retain(|run| !run.calls.is_empty());
        }
        self.match_finished_runs(events);
        unresolved
    }

    fn match_finished_runs(&mut self, events: &mut Vec<HarnessEvent>) {
        let mut remaining = HashMap::new();
        for (child, launcher) in &self.child_launchers {
            for run in launcher.runs.iter().filter(|run| !run.unconfirmed_end()) {
                let unique = run.link == RunLink::Waiting && run.calls.len() == 1 && run.end == Some(RunEnd::Done);
                for candidate in &run.calls {
                    remaining
                        .entry(candidate.clone())
                        .and_modify(|target| *target = None)
                        .or_insert_with(|| unique.then(|| (child.clone(), run.id)));
                }
            }
        }
        for (key, target) in remaining {
            if let Some((child, run)) = target {
                self.report_launch(&child, run, &key, events);
            }
        }
    }

    fn report_launch(&mut self, child: &str, id: u64, key: &super::LauncherKey, events: &mut Vec<HarnessEvent>) {
        let Some(call) = self
            .pending_subagent_calls
            .get_mut(key)
            .filter(|call| call.assigned_run.is_none())
        else {
            return;
        };
        let Some(run) = self.child_launchers.get_mut(child).and_then(|launcher| {
            launcher
                .runs
                .iter_mut()
                .find(|run| run.id == id && run.calls.contains(key))
        }) else {
            return;
        };
        if run.link == RunLink::Waiting {
            call.assigned_run = Some(id);
            run.link = RunLink::Matched;
            run.calls.retain(|candidate| candidate == key);
            let thread = call.thread_id.clone();
            let current = !run.replaced;
            events.push(HarnessEvent::Launch {
                thread_id: thread.clone(),
                event: LaunchEvent::Matched {
                    run: run.id,
                    call: call.id,
                },
            });
            if current {
                if let Some(launcher) = self.child_launchers.get_mut(child) {
                    launcher.ambiguous = false;
                }
                self.set_creator(&thread, child, &key.0);
            }
        }
    }

    fn set_creator(&mut self, thread: &str, child: &str, parent: &str) {
        let launch = self.child_launchers.entry(child.into()).or_default();
        if child != parent && self.child_to_thread.get(parent).is_some_and(|owner| owner == thread) {
            launch.parent = Some(parent.into());
        } else if self.session_to_thread.get(parent).is_some_and(|owner| owner == thread) {
            launch.parent = None;
            self.child_retired_turn.remove(child);
        }
    }

    fn child_launch(&self, session: &str) -> SubagentLaunch {
        let launch = self.child_launchers.get(session);
        SubagentLaunch {
            run: launch.and_then(|l| l.run),
            unfollowed: launch.is_some_and(|l| l.status == ChildStatus::Unfollowed),
            ..Default::default()
        }
    }

    fn bind_launcher(
        &mut self,
        thread_id: &str,
        session_id: &str,
        call_id: &str,
        status: Option<ToolCallStatus>,
        error: Option<String>,
        events: &mut Vec<HarnessEvent>,
    ) -> bool {
        let end = (status == Some(ToolCallStatus::Failed)).then_some("failed");
        let terminal = matches!(status, Some(ToolCallStatus::Completed | ToolCallStatus::Failed));
        let key = (session_id.to_string(), call_id.to_string());
        let Some(call) = self.pending_subagent_calls.get(&key) else {
            return false;
        };
        let Some(cid) = call.child_session_id.clone() else {
            return false;
        };
        if self.session_to_thread.contains_key(&cid)
            || self.child_to_thread.get(&cid).is_some_and(|owner| owner != thread_id)
        {
            return false;
        }
        let title = call.title.clone();
        let prompt = call
            .prompt
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty() && !call.prompt_waits && !call.prompt_given)
            .map(str::to_string);
        let resolved = !call.prompt_waits || end.is_some();
        let had_child = self.child_to_thread.contains_key(&cid);
        let restored = !had_child
            && self
                .thread_subagent_ids
                .get(thread_id)
                .is_some_and(|ids| ids.contains(&cid));
        let mut matches = self
            .child_launchers
            .get(&cid)
            .into_iter()
            .flat_map(|launch| &launch.runs)
            .filter(|run| {
                !run.unconfirmed_end() && run.calls.contains(&key) && call.assigned_run.is_none_or(|id| run.id == id)
            });
        let run = matches.next();
        if matches.next().is_some() || run.is_some_and(|r| r.link == RunLink::Indeterminate) {
            return end.is_none();
        }
        let ended_run = run.filter(|run| run.end.is_some()).map(|run| run.id);
        let owns_run = run.is_some_and(|run| run.link == RunLink::Matched || !call.prompt_waits);
        if had_child && !resolved {
            return true;
        }
        if had_child && end.is_some() && !owns_run {
            return false;
        }
        if let Some(id) = run.map(|run| run.id) {
            self.report_launch(&cid, id, &key, events);
            if terminal && let Some(launch) = self.child_launchers.get_mut(&cid) {
                launch.runs.retain(|run| run.id != id);
            }
        }
        if let Some(run) = ended_run {
            if let Some(text) = prompt
                && self.child_prompt_begins(&cid, PromptFrom::Launcher, None).is_some()
            {
                if let Some(call) = self.pending_subagent_calls.get_mut(&key) {
                    call.prompt_given = true;
                }
                events.push(HarnessEvent::LaunchedPrompt {
                    thread_id: thread_id.to_owned(),
                    run,
                    harness_subagent_id: cid,
                    text,
                });
            }
            return true;
        }
        let title_changed = title.is_some() && self.child_titles.get(&cid) != title.as_ref();
        if !self.register_child(thread_id, &cid, title.as_deref()) {
            return false;
        }
        let launch = self.child_launchers.entry(cid.clone()).or_default();
        if restored {
            launch.status = ChildStatus::Unfollowed;
            if !resolved {
                return true;
            }
        }
        let starts = !had_child || resolved && launch.status != ChildStatus::Active;
        if launch.status != ChildStatus::Unfollowed {
            if end.is_some() {
                launch.status = ChildStatus::Ended;
            } else if starts {
                launch.status = ChildStatus::Active;
            }
        }
        if starts {
            self.start_run(thread_id, &cid, vec![key.clone()], None, RunEnd::of(end), events);
        }
        let state = end
            .map(str::to_string)
            .or_else(|| starts.then(|| "working".to_string()));
        if state.is_some() || title_changed {
            events.push(HarnessEvent::SubagentUpdated {
                thread_id: thread_id.to_string(),
                harness_subagent_id: cid.clone(),
                title: title.clone(),
                state,
                error,
                launch: Some(self.child_launch(&cid)),
            });
        }
        if let Some(text) = prompt
            && self.child_prompt_begins(&cid, PromptFrom::Launcher, None).is_some()
        {
            if let Some(call) = self.pending_subagent_calls.get_mut(&key) {
                call.prompt_given = true;
            }
            events.push(HarnessEvent::SubagentMessage {
                thread_id: thread_id.to_string(),
                harness_subagent_id: cid,
                title,
                role: "prompt".to_string(),
                text,
                begins: true,
            });
        }
        true
    }

    pub(crate) fn handle_child_update_notification(&mut self, params: Option<&Value>, events: &mut Vec<HarnessEvent>) {
        let Some(envelope) = params.and_then(|p| self.dialect.parse_child_update(p)) else {
            return;
        };
        let child_sid = envelope.child_session_id;
        let root_sid = envelope.root_session_id;
        let parent_sid = envelope.parent_session_id;
        let retired_turn = parent_sid
            .and_then(|s| self.child_retired_turn.get(s).copied())
            .or_else(|| {
                let parent_is_child = parent_sid.is_some_and(|s| self.child_to_thread.contains_key(s));
                if parent_is_child {
                    None
                } else {
                    root_sid
                        .and_then(|s| self.retired_root_to_thread.get(s).and_then(|(_, turn)| *turn))
                        .or_else(|| {
                            parent_sid.and_then(|s| self.retired_root_to_thread.get(s).and_then(|(_, turn)| *turn))
                        })
                }
            });
        let thread_id = self
            .child_to_thread
            .get(child_sid)
            .cloned()
            .or_else(|| root_sid.and_then(|s| self.session_to_thread.get(s).cloned()))
            .or_else(|| {
                parent_sid.and_then(|s| {
                    self.session_to_thread
                        .get(s)
                        .or_else(|| self.child_to_thread.get(s))
                        .cloned()
                })
            })
            .or_else(|| root_sid.and_then(|s| self.retired_root_to_thread.get(s).map(|(tid, _)| tid.clone())))
            .or_else(|| parent_sid.and_then(|s| self.retired_root_to_thread.get(s).map(|(tid, _)| tid.clone())));
        let Some(thread_id) = thread_id else {
            return;
        };
        if self.thread_loading(&thread_id) {
            return;
        }
        let had_child = self.child_to_thread.contains_key(child_sid);
        if !self.register_child(&thread_id, child_sid, envelope.title) {
            return;
        }
        if !had_child && let Some(turn) = retired_turn {
            self.child_retired_turn.entry(child_sid.to_string()).or_insert(turn);
        }
        if !had_child && let Some(parent) = parent_sid {
            self.set_creator(&thread_id, child_sid, parent);
        }
        let effective_title = envelope
            .title
            .map(str::to_string)
            .or_else(|| self.child_titles.get(child_sid).cloned());

        let sender = parent_sid.or(root_sid);
        match envelope.body {
            ChildUpdateBody::Status { created, state, error } => {
                let error = if state.as_deref() == Some("failed") {
                    error
                        .map(|raw| self.redact_for_thread(Some(&thread_id), &raw))
                        .or_else(|| Some("The subagent failed.".to_string()))
                } else {
                    None
                };
                self.report_child_status(
                    &thread_id,
                    child_sid,
                    sender,
                    created,
                    ChildReport {
                        title: effective_title,
                        state,
                        error,
                    },
                    events,
                );
            }
            ChildUpdateBody::Update(raw_update) => {
                self.handle_child_session_update(
                    &thread_id,
                    child_sid,
                    effective_title.as_deref(),
                    sender,
                    raw_update,
                    events,
                );
            }
            ChildUpdateBody::Ignored => {}
        }
    }

    fn place_acceptances(&mut self, thread: &str, child: &str, events: &mut Vec<HarnessEvent>) {
        let Some(launch) = self.child_launchers.get(child) else {
            return;
        };
        let accepted = |key: &super::LauncherKey| {
            self.pending_subagent_calls
                .get(key)
                .is_some_and(|call| call.awaiting_start)
        };
        let mut ready = Vec::new();
        for (key, call) in &self.pending_subagent_calls {
            if !call.awaiting_start || call.thread_id != thread || call.child_session_id.as_deref() != Some(child) {
                continue;
            }
            let last_failure = launch
                .runs
                .iter()
                .rfind(|run| run.unconfirmed_end() && run.calls.contains(key));
            if last_failure.is_some_and(|run| !run.replaced) {
                continue;
            }
            let mut next = launch
                .runs
                .iter()
                .filter(|run| !run.unconfirmed_end() && run.calls.contains(key));
            let place = match next.next() {
                None => false,
                Some(run)
                    if next.next().is_some()
                        || run.link == RunLink::Indeterminate
                        || last_failure.is_some_and(|old| run.id < old.id) =>
                {
                    false
                }
                Some(run) if run.calls.len() == 1 => true,
                Some(run) if run.calls.iter().any(|other| other != key && accepted(other)) => false,
                Some(run) if !launch.shares_failed_attempt(run) => true,
                Some(_) => continue,
            };
            ready.push((key.clone(), place));
        }
        for (key, place) in ready {
            let Some(call) = self.pending_subagent_calls.get_mut(&key) else {
                continue;
            };
            let id = call.id;
            if place {
                call.prompt_waits = false;
                self.bind_launcher(thread, &key.0, &key.1, Some(ToolCallStatus::Completed), None, events);
            }
            let unresolved = self.release_launcher(&key, false, events);
            events.push(HarnessEvent::Launch {
                thread_id: thread.into(),
                event: LaunchEvent::Finished { call: id, unresolved },
            });
        }
    }

    fn report_child_status(
        &mut self,
        thread_id: &str,
        child_sid: &str,
        sender: Option<&str>,
        created: bool,
        report: ChildReport,
        events: &mut Vec<HarnessEvent>,
    ) {
        let state = report.state.as_deref();
        let first = self
            .child_launchers
            .get(child_sid)
            .is_none_or(|launch| launch.run.is_none());
        let working = state == Some("working");
        let resumed = working
            && self
                .child_launchers
                .get_mut(child_sid)
                .is_some_and(|launch| std::mem::take(&mut launch.status) != ChildStatus::Active);
        let mut launched = false;
        if first || resumed {
            let sender = if first {
                sender
                    .or_else(|| self.child_launchers.get(child_sid)?.parent.as_deref())
                    .or_else(|| self.child_retired_turn.contains_key(child_sid).then_some(child_sid))
                    .or_else(|| self.thread_to_session.get(thread_id).map(String::as_str))
            } else {
                sender.filter(|_| created)
            }
            .map(str::to_owned);
            let creator = sender.as_deref();
            let calls = self.pending_launcher(thread_id, child_sid, creator);
            if !calls.is_empty()
                || creator.is_some()
                || self
                    .child_launchers
                    .get(child_sid)
                    .is_some_and(|launcher| launcher.ambiguous)
            {
                self.start_run(thread_id, child_sid, calls, creator, RunEnd::of(state), events);
                launched = true;
            } else if resumed && let Some(launcher) = self.child_launchers.get_mut(child_sid) {
                launcher.start_controls(SubagentLaunch::next_id());
            }
        }
        if !working && state.is_some() {
            self.child_launchers.entry(child_sid.into()).or_default().status = ChildStatus::Ended;
            if let Some(run) = self
                .child_launchers
                .get_mut(child_sid)
                .and_then(|launch| launch.runs.last_mut())
                && !run.replaced
            {
                run.end = RunEnd::of(state);
                if run.unconfirmed_end() {
                    events.push(HarnessEvent::Launch {
                        thread_id: thread_id.into(),
                        event: LaunchEvent::Unresolved { run: run.id },
                    });
                } else if run.end == Some(RunEnd::Done) && run.link == RunLink::Waiting && run.calls.len() == 1 {
                    self.match_finished_runs(events);
                }
            }
        }
        events.push(HarnessEvent::SubagentUpdated {
            thread_id: thread_id.into(),
            harness_subagent_id: child_sid.into(),
            title: report.title,
            state: report.state,
            error: report.error,
            launch: launched.then(|| self.child_launch(child_sid)),
        });
        if launched {
            self.place_acceptances(thread_id, child_sid, events);
        }
    }

    fn observe_child(
        &mut self,
        thread: &str,
        child: &str,
        title: Option<&str>,
        parent: Option<&str>,
        new_work: bool,
        events: &mut Vec<HarnessEvent>,
    ) {
        if self.is_prompt_worker(child)
            || self.child_launchers.get(child).is_some_and(|launch| {
                launch.run.is_some()
                    && (launch.status == ChildStatus::Active
                        || !new_work
                        || !launch.ambiguous && self.pending_launcher(thread, child, None).is_empty())
            })
        {
            return;
        }
        self.report_child_status(
            thread,
            child,
            parent,
            false,
            ChildReport {
                title: title.map(str::to_owned),
                state: Some("working".into()),
                error: None,
            },
            events,
        );
    }

    fn handle_child_session_update(
        &mut self,
        thread_id: &str,
        child_sid: &str,
        known_title: Option<&str>,
        parent: Option<&str>,
        raw_update: &Value,
        events: &mut Vec<HarnessEvent>,
    ) {
        let update = session_update(raw_update, self.dialect.as_ref());
        if !matches!(
            update,
            Ok(SessionUpdate::AgentMessageChunk(_)
                | SessionUpdate::UserMessageChunk(_)
                | SessionUpdate::ToolCall(_)
                | SessionUpdate::ToolCallUpdate(_)
                | SessionUpdate::SessionInfoUpdate(_))
        ) || !self.register_child(thread_id, child_sid, known_title)
        {
            return;
        }
        let child_title = known_title
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| self.child_titles.get(child_sid).cloned());

        let new_work = matches!(
            update,
            Ok(SessionUpdate::ToolCall(_) | SessionUpdate::AgentMessageChunk(_) | SessionUpdate::UserMessageChunk(_))
        );
        self.observe_child(thread_id, child_sid, child_title.as_deref(), parent, new_work, events);
        match update {
            Ok(SessionUpdate::AgentMessageChunk(chunk)) => {
                if let Some(text) = content_block_text(&chunk.content) {
                    events.push(HarnessEvent::SubagentMessage {
                        thread_id: thread_id.to_string(),
                        harness_subagent_id: child_sid.to_string(),
                        title: child_title,
                        role: "answer".to_string(),
                        text,
                        begins: false,
                    });
                }
            }
            Ok(SessionUpdate::UserMessageChunk(chunk)) => {
                let id = chunk.message_id.as_ref().map(|id| id.0.as_ref());
                if let Some(text) = content_block_text(&chunk.content)
                    && let Some(begins) = self.child_prompt_begins(child_sid, PromptFrom::Stream, id)
                {
                    events.push(HarnessEvent::SubagentMessage {
                        thread_id: thread_id.to_string(),
                        harness_subagent_id: child_sid.to_string(),
                        title: child_title,
                        role: "prompt".to_string(),
                        text,
                        begins,
                    });
                }
            }
            Ok(SessionUpdate::ToolCall(tc)) => {
                let call_id = tc.tool_call_id.0.as_ref().to_string();
                self.thread_tool_ids
                    .entry(thread_id.to_string())
                    .or_default()
                    .insert(call_id.clone());
                let clean_title = self.dialect.strip_child_title_prefix(&tc.title, child_title.as_deref());
                if self.take_launcher_call(thread_id, child_sid, &tc, &clean_title, raw_update, events) {
                    return;
                }
                let share_key = (thread_id.to_string(), child_sid.to_string(), call_id.clone());
                let mut facts = CallFacts::of(&clean_title, &tc);
                facts.tool_name = raw_update["name"].as_str().map(str::to_owned);
                let detail = (!facts.share)
                    .then(|| tool_detail(&tc.content, tc.raw_output.as_ref(), tc.raw_input.as_ref()))
                    .flatten();
                let images = act_images(
                    thread_id,
                    Some(child_sid),
                    &call_id,
                    facts.report(Some(tc.status), tc.content),
                );
                let edited = facts.edited(thread_id, Some(tc.status));
                // Retain share classification for late updates (cleared in forget_session).
                self.share_tool_calls.insert(share_key, facts);
                self.note_worker_call(thread_id, &call_id, Some(tc.status));
                events.push(HarnessEvent::SubagentAct {
                    thread_id: thread_id.to_string(),
                    harness_subagent_id: child_sid.to_string(),
                    subagent_title: child_title,
                    harness_call_id: call_id,
                    kind: Some(map_tool_kind(tc.kind).to_string()),
                    title: Some(clean_title),
                    state: Some(map_tool_status(tc.status).to_string()),
                    detail,
                });
                events.extend(images.into_iter().chain(edited));
            }
            Ok(SessionUpdate::ToolCallUpdate(tcu)) => {
                let call_id = tcu.tool_call_id.0.as_ref().to_string();
                self.thread_tool_ids
                    .entry(thread_id.to_string())
                    .or_default()
                    .insert(call_id.clone());
                if self.take_launcher_update(thread_id, child_sid, Some(child_sid), &tcu, events) {
                    return;
                }
                let clean_title = tcu
                    .fields
                    .title
                    .map(|t| self.dialect.strip_child_title_prefix(&t, child_title.as_deref()));
                let share_key = (thread_id.to_string(), child_sid.to_string(), call_id.clone());
                let content = tcu.fields.content.unwrap_or_default();
                let facts = self.share_tool_calls.entry(share_key).or_default();
                facts.learn(
                    clean_title.as_deref(),
                    tcu.fields.kind,
                    tcu.fields.locations.as_deref().unwrap_or_default(),
                    tcu.fields.raw_input.as_ref(),
                    &content,
                );
                let process = self.dialect.command_process(facts.tool_name.as_deref(), raw_update);
                let command = process.map(|pid| HarnessEvent::CommandProcess {
                    thread_id: thread_id.to_string(),
                    harness_subagent_id: Some(child_sid.to_string()),
                    harness_call_id: call_id.clone(),
                    pid,
                });
                let detail = (!facts.share && process.is_none())
                    .then(|| tool_detail(&content, tcu.fields.raw_output.as_ref(), tcu.fields.raw_input.as_ref()))
                    .flatten();
                let images = act_images(
                    thread_id,
                    Some(child_sid),
                    &call_id,
                    facts.report(tcu.fields.status, content),
                );
                let edited = facts.edited(thread_id, tcu.fields.status);
                self.note_worker_call(thread_id, &call_id, tcu.fields.status);
                events.push(HarnessEvent::SubagentAct {
                    thread_id: thread_id.to_string(),
                    harness_subagent_id: child_sid.to_string(),
                    subagent_title: child_title,
                    harness_call_id: call_id,
                    kind: tcu.fields.kind.map(|k| map_tool_kind(k).to_string()),
                    title: clean_title,
                    state: process
                        .map(|_| "background".to_owned())
                        .or_else(|| tcu.fields.status.map(|s| map_tool_status(s).to_string())),
                    detail,
                });
                events.extend(command);
                events.extend(images.into_iter().chain(edited));
            }
            Ok(SessionUpdate::SessionInfoUpdate(info)) => {
                if let MaybeUndefined::Value(title) = info.title {
                    let clean = title.trim().to_string();
                    if !clean.is_empty() {
                        self.child_titles.insert(child_sid.to_string(), clean.clone());
                        events.push(HarnessEvent::SubagentUpdated {
                            thread_id: thread_id.to_string(),
                            harness_subagent_id: child_sid.to_string(),
                            title: Some(clean),
                            state: None,
                            error: None,
                            launch: None,
                        });
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn handle_notification(&mut self, value: &Value, events: &mut Vec<HarnessEvent>) {
        let Some(method) = value.get("method").and_then(Value::as_str) else {
            return;
        };
        if method != CLIENT_METHOD_NAMES.session_update {
            return;
        }
        let Some(params) = value.get("params") else {
            return;
        };
        let Some(session_id) = params.get("sessionId").and_then(Value::as_str) else {
            return;
        };
        let Some(raw_update) = params.get("update") else {
            return;
        };
        let loading = self.loading_sessions.contains(session_id) || self.history_loads.contains_key(session_id);
        if raw_update["sessionUpdate"] == "prompt_suggestions_update" {
            if let Some((turn, source)) = &self.session_modes.suggestion_source
                && session_id == source
                && !loading
                && self.session_to_thread.contains_key(session_id)
                && self.dialect.extract_child_meta(raw_update).is_none()
                && self.dialect.extract_child_meta(params).is_none()
                && let Ok(SessionUpdate::PromptSuggestionsUpdate(update)) =
                    session_update(raw_update, self.dialect.as_ref())
            {
                let text = update.suggestions.into_iter().find_map(|suggestion| {
                    let text = suggestion
                        .prompt
                        .into_iter()
                        .map(|block| match block {
                            agent_client_protocol_schema::v1::ContentBlock::Text(t) => Some(t.text),
                            _ => None,
                        })
                        .collect::<Option<String>>()?;
                    (!text.trim().is_empty()).then_some(text)
                });
                events.push(HarnessEvent::PromptSuggestion {
                    session_id: session_id.into(),
                    turn: *turn,
                    text,
                });
            }
            return;
        }
        if loading || self.probe_sessions.iter().any(|s| s == session_id) {
            if let Ok(SessionUpdate::AvailableCommandsUpdate(update)) =
                serde_json::from_value::<SessionUpdate>(raw_update.clone())
            {
                let commands = harness_commands(update.available_commands);
                if !loading {
                    events.push(HarnessEvent::Commands {
                        thread_id: None,
                        commands,
                    });
                } else if let Some(buffer) = self.pending.values_mut().find_map(|rpc| match rpc {
                    PendingRpc::LoadSession(ctx) if ctx.session_id == session_id => Some(&mut ctx.commands),
                    PendingRpc::LoadHistory {
                        session_id: id,
                        commands,
                        ..
                    } if id == session_id => Some(commands),
                    _ => None,
                }) {
                    *buffer = Some(commands);
                }
            } else if let Some(builder) = self.history_loads.get_mut(session_id) {
                builder.push_update(raw_update, self.dialect.as_ref());
            }
            return;
        }
        if let Some(thread_id) = self.child_to_thread.get(session_id).cloned() {
            if !self.is_prompt_worker(session_id) && !self.thread_loading(&thread_id) {
                self.handle_child_session_update(&thread_id, session_id, None, None, raw_update, events);
            }
            return;
        }
        let Some(thread_id) = self.session_to_thread.get(session_id).cloned() else {
            return;
        };
        let is_tool = matches!(
            raw_update["sessionUpdate"].as_str(),
            Some("tool_call" | "tool_call_update")
        );
        if is_tool
            && let Some(call) = raw_update["toolCallId"].as_str()
            && !self.accept_worker_call(
                &thread_id,
                session_id,
                call,
                raw_update["sessionUpdate"] == "tool_call_update",
            )
        {
            return;
        }
        let child = if is_tool {
            self.child_for_tool(&thread_id, raw_update)
        } else {
            self.dialect.extract_child_meta(raw_update)
        };
        if let Some(forms) = self.dialect.question_forms()
            && is_tool
            && let Some(id) = raw_update["toolCallId"].as_str().filter(|id| !id.is_empty())
            && let Some(calls) = Self::question_calls(&mut self.pending, &thread_id)
        {
            let known = raw_update["sessionUpdate"] == "tool_call_update" && calls.contains_key(id);
            let status = raw_update.get("status");
            if forms.is_question_tool(raw_update, known) && status.is_none_or(|s| s == "pending" || s == "in_progress")
            {
                let call = calls.entry(id.to_owned()).or_default();
                call.worker = child.as_ref().map(|(id, _)| id.clone());
                if let Some(status) = status {
                    call.pending = status == "pending";
                }
            } else if let Some(handle) = calls.remove(id).and_then(|call| call.handle) {
                self.withdraw_permission(handle, events);
            }
        }

        if let Some((child_sid, child_title)) = child {
            let parent = self.dialect.child_parent(raw_update);
            self.handle_child_session_update(
                &thread_id,
                &child_sid,
                child_title.as_deref(),
                parent,
                raw_update,
                events,
            );
            return;
        }
        let update = session_update(raw_update, self.dialect.as_ref());
        if matches!(
            &update,
            Ok(SessionUpdate::ToolCall(_) | SessionUpdate::ToolCallUpdate(_))
        ) && let Some(workers) = self.workers_mut(&thread_id)
            && workers.root == session_id
        {
            workers.observe(raw_update);
        }

        match update {
            Ok(SessionUpdate::AgentMessageChunk(chunk)) => {
                if let Some(text) = content_block_text(&chunk.content) {
                    if let Some(cause) = self.dialect.failure_notice(&text)
                        && let Some(calls) = self.prompt_calls(&thread_id)
                    {
                        calls.notice = Some(Box::new(Failure::new(text.trim().to_owned(), Some(cause))));
                        return;
                    }
                    if !text.trim().is_empty() {
                        self.prompt_progress(&thread_id);
                    }
                    events.push(HarnessEvent::TextChunk { thread_id, text });
                } else {
                    let plain = self.render_unknown_update(&thread_id, raw_update);
                    events.push(HarnessEvent::UnknownUpdate {
                        thread_id,
                        raw_json: raw_update.to_string(),
                        plain_text: plain,
                    });
                }
            }
            Ok(SessionUpdate::ToolCall(tc)) => {
                if !self.accept_prompt_call(&thread_id, session_id, &tc) {
                    return;
                }
                let call_id = tc.tool_call_id.0.as_ref().to_string();
                self.thread_tool_ids
                    .entry(thread_id.clone())
                    .or_default()
                    .insert(call_id.clone());
                if self.take_launcher_call(&thread_id, session_id, &tc, &tc.title, raw_update, events) {
                    return;
                }
                let share_key = (thread_id.clone(), session_id.to_string(), call_id.clone());
                let mut facts = CallFacts::of(&tc.title, &tc);
                facts.tool_name = raw_update["name"].as_str().map(str::to_owned);
                let detail = (!facts.share)
                    .then(|| tool_detail(&tc.content, tc.raw_output.as_ref(), tc.raw_input.as_ref()))
                    .flatten();
                let images = act_images(&thread_id, None, &call_id, facts.report(Some(tc.status), tc.content));
                let edited = facts.edited(&thread_id, Some(tc.status));
                // Reset stale share classification if a fresh ToolCall reuses a call ID (Service::sanitize_share_act_detail guards same-turn duplicates).
                self.share_tool_calls.insert(share_key, facts);
                self.note_worker_call(&thread_id, &call_id, Some(tc.status));
                events.push(HarnessEvent::Act {
                    thread_id,
                    harness_call_id: call_id,
                    is_new: true,
                    kind: Some(map_tool_kind(tc.kind).to_string()),
                    title: Some(tc.title),
                    state: Some(map_tool_status(tc.status).to_string()),
                    detail,
                });
                events.extend(images.into_iter().chain(edited));
            }
            Ok(SessionUpdate::ToolCallUpdate(tcu)) => {
                let call_id = tcu.tool_call_id.0.as_ref().to_string();
                if self.dialect.empty_call_interrupted(&tcu.fields) {
                    let known = self
                        .thread_tool_ids
                        .get(&thread_id)
                        .is_some_and(|ids| ids.contains(&call_id));
                    if self
                        .prompt_calls(&thread_id)
                        .is_some_and(|calls| calls.cancelling() && (!known || calls.empty_calls.contains(&call_id)))
                    {
                        return;
                    }
                }
                if let Some(calls) = self.prompt_calls(&thread_id) {
                    calls.progress(Some(&call_id));
                }
                self.thread_tool_ids
                    .entry(thread_id.clone())
                    .or_default()
                    .insert(call_id.clone());
                if self.take_launcher_update(&thread_id, session_id, None, &tcu, events) {
                    return;
                }
                let share_key = (thread_id.clone(), session_id.to_string(), call_id.clone());
                let content = tcu.fields.content.unwrap_or_default();
                let facts = self.share_tool_calls.entry(share_key).or_default();
                facts.learn(
                    tcu.fields.title.as_deref(),
                    tcu.fields.kind,
                    tcu.fields.locations.as_deref().unwrap_or_default(),
                    tcu.fields.raw_input.as_ref(),
                    &content,
                );
                let process = self.dialect.command_process(facts.tool_name.as_deref(), raw_update);
                let command = process.map(|pid| HarnessEvent::CommandProcess {
                    thread_id: thread_id.clone(),
                    harness_subagent_id: None,
                    harness_call_id: call_id.clone(),
                    pid,
                });
                let detail = (!facts.share && process.is_none())
                    .then(|| tool_detail(&content, tcu.fields.raw_output.as_ref(), tcu.fields.raw_input.as_ref()))
                    .flatten();
                let images = act_images(&thread_id, None, &call_id, facts.report(tcu.fields.status, content));
                let edited = facts.edited(&thread_id, tcu.fields.status);
                self.note_worker_call(&thread_id, &call_id, tcu.fields.status);
                events.push(HarnessEvent::Act {
                    thread_id,
                    harness_call_id: call_id,
                    is_new: false,
                    kind: tcu.fields.kind.map(|k| map_tool_kind(k).to_string()),
                    title: tcu.fields.title,
                    state: process
                        .map(|_| "background".to_owned())
                        .or_else(|| tcu.fields.status.map(|s| map_tool_status(s).to_string())),
                    detail,
                });
                events.extend(command);
                events.extend(images.into_iter().chain(edited));
            }
            Ok(SessionUpdate::SubagentUpdate(sub)) => {
                let child_sid = sub.session_id.0.as_ref().to_string();
                if child_sid.is_empty() || self.is_prompt_worker(&child_sid) {
                    return;
                }
                let title = match sub.title {
                    MaybeUndefined::Value(t) if !t.trim().is_empty() => Some(t.trim().to_string()),
                    _ => match sub.description {
                        MaybeUndefined::Value(d)
                            if !d.trim().is_empty() && !self.child_titles.contains_key(&child_sid) =>
                        {
                            Some(d.trim().to_string())
                        }
                        _ => None,
                    },
                };
                if !self.register_child(&thread_id, &child_sid, title.as_deref()) {
                    return;
                }
                let (state, error) = match sub.state {
                    MaybeUndefined::Value(StateUpdate::Running(_) | StateUpdate::RequiresAction(_)) => {
                        (Some("working".to_string()), None)
                    }
                    MaybeUndefined::Value(StateUpdate::Idle(idle)) => match idle.stop_reason {
                        None | Some(IdleStopReason::EndTurn) => (Some("done".to_string()), None),
                        Some(IdleStopReason::Cancelled) => (Some("stopped".to_string()), None),
                        Some(IdleStopReason::Refusal) => (
                            Some("failed".to_string()),
                            Some("The subagent refused to continue.".to_string()),
                        ),
                        Some(IdleStopReason::MaxTokens) => (
                            Some("failed".to_string()),
                            Some("The subagent reached its token limit.".to_string()),
                        ),
                        Some(IdleStopReason::MaxTurnRequests) => (
                            Some("failed".to_string()),
                            Some("The subagent reached its request limit.".to_string()),
                        ),
                        Some(IdleStopReason::Error(err)) => {
                            let raw = err
                                .error
                                .as_deref()
                                .map(|e| e.message.as_str())
                                .filter(|s| !s.trim().is_empty())
                                .unwrap_or("The subagent failed.");
                            let clean = self.redact_for_thread(Some(&thread_id), raw);
                            (Some("failed".to_string()), Some(clean))
                        }
                        Some(_) => (Some("done".to_string()), None),
                    },
                    _ => (None, None),
                };
                let running = state.as_deref().map(|state| state == "working");
                self.report_child_status(
                    &thread_id,
                    &child_sid,
                    Some(session_id),
                    false,
                    ChildReport { title, state, error },
                    events,
                );
                if let Some(launch) = self.child_launchers.get_mut(&child_sid) {
                    if let Some(running) = running {
                        launch.running = running;
                    }
                    match sub.capabilities {
                        MaybeUndefined::Undefined => {}
                        MaybeUndefined::Null => launch.cancel_granted = false,
                        MaybeUndefined::Value(grants) => launch.cancel_granted = grants.cancel.is_some(),
                    }
                }
            }
            Ok(SessionUpdate::SessionMessage(msg)) => {
                let text = match msg.content {
                    MaybeUndefined::Value(blocks) => blocks
                        .iter()
                        .filter_map(content_block_text)
                        .collect::<Vec<_>>()
                        .join("\n"),
                    _ => String::new(),
                };
                if text.is_empty() {
                    return;
                }
                if let MaybeUndefined::Value(rec) = msg.recipient_session_id
                    && !self.is_prompt_worker(rec.0.as_ref())
                    && self.child_to_thread.get(rec.0.as_ref()).map(String::as_str) == Some(thread_id.as_str())
                {
                    let cid = rec.0.as_ref().to_string();
                    let id = Some(msg.message_id.0.as_ref());
                    let Some(begins) = self.child_prompt_begins(&cid, PromptFrom::Message, id) else {
                        return;
                    };
                    let title = self.child_titles.get(&cid).cloned();
                    self.observe_child(&thread_id, &cid, title.as_deref(), Some(session_id), true, events);
                    events.push(HarnessEvent::SubagentMessage {
                        thread_id,
                        harness_subagent_id: cid,
                        title,
                        role: "prompt".to_string(),
                        text,
                        begins,
                    });
                } else if let MaybeUndefined::Value(snd) = msg.sender_session_id
                    && !self.is_prompt_worker(snd.0.as_ref())
                    && self.child_to_thread.get(snd.0.as_ref()).map(String::as_str) == Some(thread_id.as_str())
                {
                    let cid = snd.0.as_ref().to_string();
                    let title = self.child_titles.get(&cid).cloned();
                    self.observe_child(&thread_id, &cid, title.as_deref(), Some(session_id), true, events);
                    events.push(HarnessEvent::SubagentMessage {
                        thread_id,
                        harness_subagent_id: cid,
                        title,
                        role: "answer".to_string(),
                        text,
                        begins: false,
                    });
                }
            }
            Ok(SessionUpdate::SessionInfoUpdate(info)) => {
                if let MaybeUndefined::Value(title) = info.title {
                    let clean = title.trim().to_string();
                    if !clean.is_empty() {
                        events.push(HarnessEvent::TitleUpdated {
                            thread_id: thread_id.clone(),
                            title: clean,
                        });
                    }
                }
                if let Some(raw_msg) = self.dialect.extract_transport_retry_failure(raw_update) {
                    let message = self.redact_for_thread(Some(&thread_id), &raw_msg);
                    let failure = Failure::new(message, Some(FailureCause::Unreachable));
                    self.cancel_failed_prompt(&thread_id, session_id, failure);
                }
            }
            Ok(SessionUpdate::AvailableCommandsUpdate(update)) => {
                events.push(HarnessEvent::Commands {
                    thread_id: Some(thread_id),
                    commands: harness_commands(update.available_commands),
                });
            }
            Ok(SessionUpdate::ConfigOptionUpdate(cfg)) => {
                let before = self.session_modes.confirmed.get(session_id).cloned();
                let full_access = self.session_modes.full_access.contains(session_id);
                let effort_before = self.session_efforts.get(session_id).cloned();
                self.take_effort(session_id, &cfg.config_options);
                let effort_changed = effort_before.as_ref() != self.session_efforts.get(session_id);
                let modes = self.take_modes(session_id, Some(&cfg.config_options));
                let extracted = extract_model_catalog(&cfg.config_options, self.dialect.as_ref());
                let (mut catalog, model_cid) = match extracted {
                    Some((cat, cid)) => (Some(cat), Some(cid)),
                    None => (None, None),
                };
                let mut current_model = None;
                if let Some(cid) = model_cid {
                    self.model_config_id = Some(cid);
                }
                if let Some(cat) = catalog.as_mut() {
                    current_model.clone_from(&cat.default_model);
                    if let Some(ref m) = current_model {
                        self.session_models.insert(session_id.to_string(), m.clone());
                    }
                    if let Some(selector) = modes.as_ref() {
                        cat.modes.clone_from(&selector.modes);
                    }
                }
                let current_mode = modes
                    .and_then(|m| self.mode_to_save(m.current.as_deref(), full_access))
                    .filter(|now| before.as_ref() != Some(now));
                if catalog.is_some() || current_mode.is_some() || effort_changed {
                    events.push(HarnessEvent::CatalogUpdated {
                        thread_id,
                        catalog,
                        current_model,
                        current_mode,
                        effort_changed,
                    });
                }
            }
            Ok(SessionUpdate::CurrentModeUpdate(update)) => {
                let before = self.session_modes.confirmed.get(session_id).cloned();
                let full_access = self.session_modes.full_access.contains(session_id);
                let mode = self.reported_mode(session_id, &update.current_mode_id.0);
                if before.as_deref() != mode {
                    self.invalidate_mode(session_id);
                }
                if self.dialect.requires_mode_confirmation()
                    && let Some(mode) = self.mode_to_save(mode, full_access)
                    && before.as_ref() != Some(&mode)
                {
                    events.push(HarnessEvent::CatalogUpdated {
                        thread_id,
                        catalog: None,
                        current_model: None,
                        current_mode: Some(mode),
                        effort_changed: false,
                    });
                }
            }
            Ok(SessionUpdate::UsageUpdate(update)) => {
                if let Some(cost) = update
                    .cost
                    .and_then(|cost| crowbar_protocol::lever::UsageAmount::new(cost.amount, &cost.currency))
                {
                    events.push(HarnessEvent::Usage {
                        session_id: session_id.into(),
                        usage: crowbar_protocol::lever::ActivityUsage {
                            session_cost: Some(cost),
                            ..Default::default()
                        },
                    });
                }
                events.push(HarnessEvent::ContextUsage {
                    session_id: session_id.to_string(),
                    usage: (update.size > 0).then_some(crate::harness::ContextUsage {
                        used: update.used,
                        window: update.size,
                        compact_at: Some(update.size),
                    }),
                });
            }
            Ok(SessionUpdate::CompactionUpdate(update)) => {
                use crate::harness::CompactionStatus;
                use agent_client_protocol_schema::v1::CompactionStatus as AcpStatus;
                let status = match update.status {
                    AcpStatus::InProgress => CompactionStatus::InProgress,
                    AcpStatus::Completed => CompactionStatus::Completed,
                    AcpStatus::Failed => CompactionStatus::Failed,
                    AcpStatus::Cancelled => CompactionStatus::Cancelled,
                    _ => return,
                };
                events.push(HarnessEvent::Compaction {
                    id: Some(update.compaction_id.0.to_string()),
                    session_id: session_id.into(),
                    status,
                });
            }
            Ok(SessionUpdate::AgentThoughtChunk(chunk)) => {
                if let Some(text) = content_block_text(&chunk.content)
                    && !text.is_empty()
                {
                    if !text.trim().is_empty() {
                        self.prompt_progress(&thread_id);
                    }
                    events.push(HarnessEvent::ThoughtChunk {
                        thread_id,
                        harness_thought_id: None,
                        text,
                    });
                }
            }
            Ok(
                SessionUpdate::UserMessageChunk(_)
                | SessionUpdate::Plan(_)
                | SessionUpdate::PlanUpdate(_)
                | SessionUpdate::PlanRemoved(_)
                | SessionUpdate::Notice(_)
                | SessionUpdate::CompactionSummaryChunk(_)
                | SessionUpdate::SessionMessageChunk(_),
            ) => {}
            Ok(_) | Err(_) => {
                let plain = self.render_unknown_update(&thread_id, raw_update);
                events.push(HarnessEvent::UnknownUpdate {
                    thread_id,
                    raw_json: raw_update.to_string(),
                    plain_text: plain,
                });
            }
        }
    }

    pub(super) fn known_ids(&self, thread_id: Option<&str>) -> Vec<&str> {
        let mut ids: Vec<&str> = Vec::new();
        if let Some(tid) = thread_id {
            ids.extend(self.thread_to_session.get(tid).map(String::as_str));
            ids.extend(
                self.retired_root_to_thread
                    .iter()
                    .filter(|(_, (owner, _))| owner.as_str() == tid)
                    .map(|(sid, _)| sid.as_str()),
            );
            if let Some(tools) = self.thread_tool_ids.get(tid) {
                ids.extend(tools.iter().map(String::as_str));
            }
            if let Some(subs) = self.thread_subagent_ids.get(tid) {
                ids.extend(subs.iter().map(String::as_str));
            }
        } else {
            ids.extend(self.session_to_thread.keys().map(String::as_str));
            ids.extend(self.retired_root_to_thread.keys().map(String::as_str));
            ids.extend(self.child_to_thread.keys().map(String::as_str));
        }
        ids
    }

    pub(crate) fn redact_for_thread(&self, thread_id: Option<&str>, input: &str) -> String {
        redact_ids(input, self.known_ids(thread_id))
    }

    /// Turns an unknown ACP update payload into plain text without exposing
    /// ACP's discriminator tag (`sessionUpdate`), schema field names, metadata,
    /// or harness IDs.
    pub(super) fn render_unknown_update(&self, thread_id: &str, raw: &Value) -> String {
        let Some(obj) = raw.as_object() else {
            return self.redact_for_thread(Some(thread_id), &raw.to_string());
        };
        // Redact the update's own IDs alongside known IDs in one longest-first pass.
        let own_ids: Vec<String> = ["sessionId", "toolCallId"]
            .iter()
            .filter_map(|field| match obj.get(*field) {
                Some(Value::String(id)) => Some(id.clone()),
                Some(Value::Number(id)) => Some(id.to_string()),
                _ => None,
            })
            .collect();
        let mut ids = self.known_ids(Some(thread_id));
        ids.extend(own_ids.iter().map(String::as_str));
        let redact = |said: &str| redact_ids(said, ids.clone());
        for preferred in ["summary", "message", "text", "note", "detail", "title"] {
            if let Some(s) = obj.get(preferred).and_then(Value::as_str)
                && !s.trim().is_empty()
            {
                return redact(s.trim());
            }
        }
        if let Some(content_text) = obj.get("content").and_then(|c| c.get("text")).and_then(Value::as_str)
            && !content_text.trim().is_empty()
        {
            return redact(content_text.trim());
        }
        let mut parts = Vec::new();
        for (k, v) in obj {
            if matches!(
                k.as_str(),
                "sessionUpdate" | "_meta" | "sessionId" | "toolCallId" | "id"
            ) {
                continue;
            }
            match v {
                Value::String(s) if !s.trim().is_empty() => parts.push(s.trim().to_string()),
                Value::Number(n) => parts.push(n.to_string()),
                Value::Bool(b) => parts.push(b.to_string()),
                _ => {}
            }
        }
        if parts.is_empty() {
            "Unrecognized update from harness.".to_string()
        } else {
            redact(&parts.join(" "))
        }
    }
}
