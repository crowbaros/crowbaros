//! Incoming NDJSON stream-json message handling for [`ClaudeHarness`].

use super::switches::refusal;
use super::*;
use crate::harness::{LIMITED_ACCESS, OwnTurnSource};

pub(super) fn usable_task_title(value: Option<&str>) -> Option<String> {
    let value = value?.trim();
    let first = value.lines().next()?.trim();
    let mut words = first.split_whitespace();
    let command = words.next().unwrap_or("");
    let argument = words.next().unwrap_or("");
    let assignment = command.split_once('=').is_some_and(|(name, value)| {
        !name.is_empty() && !value.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    });
    let command_like = first.starts_with("#!")
        || first.contains(" && ")
        || first.contains(" || ")
        || first.starts_with("./")
        || first.starts_with('/')
        || first.starts_with('~')
        || assignment
        || matches!(command, "bash" | "sh" | "zsh" | "cd" | "cat" | "env" | "export" | "set")
            && (argument.starts_with('.')
                || argument.starts_with('/')
                || argument.starts_with('~')
                || argument.starts_with('-')
                || first.contains('='));
    if first.is_empty() || value.contains('\n') || first.chars().count() > 120 || command_like {
        return None;
    }
    Some(first.to_string())
}

fn command_ids(value: &Value) -> Option<Vec<&str>> {
    let id = match value.get("user_message_uuid") {
        Some(id) => Some(id.as_str()?),
        None => None,
    };
    let Some(ids) = value.get("user_message_uuids") else {
        return Some(id.into_iter().collect());
    };
    let ids = ids.as_array()?;
    if ids.is_empty() || id.is_some_and(|id| !ids.iter().any(|entry| entry == id)) {
        return None;
    }
    ids.iter().map(Value::as_str).collect()
}

fn result_usage(value: &Value) -> Option<crowbar_protocol::lever::ActivityUsage> {
    use crowbar_protocol::lever::{ActivityUsage, ReportedTokens, UsageAmount};
    let usage = &value["usage"];
    let total = || {
        let mut count = usage["input_tokens"]
            .as_u64()?
            .checked_add(usage["output_tokens"].as_u64()?)?;
        for key in ["cache_creation_input_tokens", "cache_read_input_tokens"] {
            if let Some(tokens) = usage.get(key) {
                count = count.checked_add(tokens.as_u64()?)?;
            }
        }
        Some(ReportedTokens::Result(count))
    };
    let report = ActivityUsage {
        tokens: total(),
        result_estimate: value["total_cost_usd"]
            .as_f64()
            .and_then(|n| UsageAmount::new(n, "USD")),
        session_cost: None,
    };
    (!report.is_unknown()).then_some(report)
}

fn context_usage(body: &Value) -> Option<crate::harness::ContextUsage> {
    let used = body["totalTokens"].as_u64()?;
    let window = body["maxTokens"].as_u64().filter(|n| *n > 0)?;
    let compact_at = body["autoCompactThreshold"]
        .as_u64()
        .filter(|_| body["isAutoCompactEnabled"] == true);
    Some(crate::harness::ContextUsage {
        used,
        window,
        compact_at,
    })
}

impl ClaudeHarness {
    pub(super) fn reset_main_stream(&mut self) {
        self.main_stream_saw_text = false;
        self.main_stream_saw_thinking = false;
        self.main_active_thought_id = None;
    }

    fn next_main_thought_id(&mut self) -> String {
        self.main_thought_seq += 1;
        format!("claude-think-{}-{}", crate::sys::random_hex(4), self.main_thought_seq)
    }

    pub(super) fn forget_context_request(&mut self) {
        self.pending_controls
            .retain(|_, control| !matches!(control, PendingControl::Context { .. }));
    }

    fn read_context(&mut self, thread: &str) {
        if self.options.unsaved || self.limited.is_some() {
            return;
        }
        let Some(session_id) = self.thread_to_session.get(thread).cloned() else {
            return;
        };
        let Some(transport) = self.transport.as_mut() else {
            return;
        };
        let id = transport.next_request_id();
        transport.send_json(&protocol::control_request_line(
            &id,
            json!({"subtype":"get_context_usage","detail":"summary"}),
        ));
        self.pending_controls.insert(id, PendingControl::Context { session_id });
    }

    fn main_schedule_hook(&self, value: &Value) -> bool {
        let Some(session) = self
            .options
            .thread_id
            .as_ref()
            .and_then(|thread| self.thread_to_session.get(thread))
        else {
            return false;
        };
        let req = &value["request"];
        let input = &req["input"];
        req["subtype"] == "hook_callback"
            && value["parent_tool_use_id"].is_null()
            && caller::main_only(value)
            && value.get("session_id").is_none_or(|s| s == session)
            && caller::main_only(req)
            && caller::main_only(input)
            && req.get("parent_tool_use_id").is_none()
            && input.get("parent_tool_use_id").is_none()
            && input["session_id"] == *session
    }

    pub(super) fn main_has_wait_owner(&self) -> bool {
        matches!(
            (&self.active_turn, self.own_turn),
            (Some(_), OwnTurn::None) | (None, OwnTurn::Working)
        )
    }

    pub(super) fn check_schedule(
        &self,
        name: &str,
        input: &Value,
        check: &dyn Fn(u64) -> Result<(), String>,
    ) -> Result<(), String> {
        if schedule::creates_job(name, input) {
            if !self.main_has_wait_owner() {
                return Err(caller::DENIED.into());
            }
            let turn = self
                .active_turn
                .as_ref()
                .map(|(turn, _)| *turn)
                .or_else(|| self.caller.own_turn());
            check(turn.ok_or(caller::DENIED)?)?;
            if self.schedule.retiring {
                return Err(
                    "This session ends after the project move. Use set_wait for work that should continue.".into(),
                );
            }
            if name == "CronCreate" && input["durable"] == true {
                return Err("Project jobs can run in other threads. Use set_wait for reminders and anything that must outlast a restart.".into());
            }
        }
        Ok(())
    }

    fn observe_schedule(&mut self, value: &Value, check: &dyn Fn(u64) -> Result<(), String>) {
        if self.is_probe_slot
            || self.options.unsaved
            || self.options.limited.is_some()
            || !value["parent_tool_use_id"].is_null()
            || !caller::main_only(value)
            || !caller::main_only(&value["message"])
        {
            return;
        }
        let Some(thread) = self.options.thread_id.as_deref() else {
            return;
        };
        let Some(session) = self.thread_to_session.get(thread) else {
            return;
        };
        if value["type"] == "control_request" {
            let req = &value["request"];
            if self.main_schedule_hook(value) {
                self.schedule.hook(thread, req, jiff::Timestamp::now().as_millisecond());
            }
            return;
        }
        if value["session_id"] != *session {
            return;
        }
        match value["type"].as_str() {
            Some("command_lifecycle") => self.schedule.lifecycle(value),
            Some("result") => self.schedule.finished(),
            Some("assistant")
                if self.main_session_works()
                    && !self.stop_requested
                    && value.get("parent_tool_use_id") == Some(&Value::Null)
                    && value["message"]["role"] == "assistant" =>
            {
                for block in value["message"]["content"].as_array().into_iter().flatten() {
                    if block["type"] != "tool_use" || !caller::main_only(block) {
                        continue;
                    }
                    let (Some(id), Some(name)) =
                        (block["id"].as_str().filter(|s| !s.is_empty()), block["name"].as_str())
                    else {
                        continue;
                    };
                    if self.thread_tool_ids.get(thread).is_some_and(|known| known.contains(id))
                        || !matches!(name, "CronCreate" | "CronDelete" | "CronList" | "ScheduleWakeup")
                    {
                        continue;
                    }
                    let input = &block["input"];
                    if self.check_schedule(name, input, check).is_err() {
                        continue;
                    }
                    let prompt = input["prompt"]
                        .as_str()
                        .map_or_default(|text| self.redact_for_thread(Some(thread), text));
                    self.schedule.call(id, name, input, prompt);
                }
            }
            Some("user")
                if self.main_session_works()
                    && !self.stop_requested
                    && value.get("parent_tool_use_id") == Some(&Value::Null)
                    && value["message"]["role"] == "user" =>
            {
                let Some(blocks) = value["message"]["content"].as_array() else {
                    return;
                };
                for block in blocks {
                    if block["type"] == "tool_result"
                        && let Some(id) = block["tool_use_id"].as_str()
                        && caller::main_only(block)
                    {
                        let success = blocks.len() == 1 && block.get("is_error").is_none_or(|error| error == false);
                        self.schedule.result(
                            thread,
                            id,
                            success.then_some(&value["tool_use_result"]),
                            jiff::Timestamp::now().as_millisecond(),
                        );
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn handle_message(&mut self, value: Value, events: &mut Vec<HarnessEvent>) {
        self.handle_checked_message(value, events, &|_| Err(caller::DENIED.into()));
    }

    pub(super) fn handle_checked_message(
        &mut self,
        value: Value,
        events: &mut Vec<HarnessEvent>,
        check: &dyn Fn(u64) -> Result<(), String>,
    ) {
        let Some(msg_type) = value.get("type").and_then(Value::as_str) else {
            return;
        };
        if self.limited.is_some() && self.handle_limited(&value, events) {
            return;
        }
        if msg_type == "result" && !self.session_initialized && self.startup_result(&value, events) {
            return;
        }
        if !self.accepts_late_steer_frame(msg_type, &value) {
            return;
        }
        self.observe_schedule(&value, check);
        match msg_type {
            "control_response" => self.handle_control_response(&value, events),
            "control_request" => self.handle_control_request(&value, events, check),
            "control_cancel_request" => self.handle_control_cancel(&value, events),
            "stream_event" => self.handle_stream_event(&value, events),
            "rate_limit_event"
                if caller::main_event(&value)
                    && value.get("session_id").is_none_or(|id| {
                        self.active_thread_id()
                            .and_then(|thread| self.thread_to_session.get(thread))
                            .is_some_and(|session| id == session)
                    }) =>
            {
                let session = self
                    .active_thread_id()
                    .and_then(|thread| self.thread_to_session.get(thread));
                if self.main_session_works() {
                    let model = session.and_then(|id| self.session_models.get(id));
                    self.api_failure.rate_limit(
                        &value["rate_limit_info"],
                        session.map(String::as_str),
                        self.signed_in_as.as_deref(),
                        model.map(String::as_str),
                    );
                } else {
                    self.api_failure = failure::ApiFailure::default();
                }
            }
            "assistant" => {
                if let Some(thread) = &self.options.thread_id {
                    self.caller
                        .observe(&value, self.thread_tool_ids.entry(thread.clone()).or_default());
                }
                self.handle_assistant_message(&value, events);
            }
            "user" => {
                for block in value["message"]["content"].as_array().into_iter().flatten() {
                    if block["type"] == "tool_result"
                        && let Some(id) = block["tool_use_id"].as_str()
                    {
                        self.caller.finish(id);
                    }
                }
                self.handle_user_message(&value, events);
            }
            "system" => self.handle_system_message(&value, events),
            "conversation_reset" => self.reset_steer_session(&value, events),
            "command_lifecycle" => self.handle_command_lifecycle(&value, events),
            "prompt_suggestion" => {
                if self.active_turn.is_none()
                    && let Some((turn, session_id)) = &self.suggestion_source
                    && value["session_id"] == *session_id
                    && let Some(text) = value["suggestion"].as_str()
                {
                    events.push(HarnessEvent::PromptSuggestion {
                        session_id: session_id.clone(),
                        turn: *turn,
                        text: Some(text.into()),
                    });
                }
            }
            "result" => self.handle_result_message(&value, events),
            _ => {}
        }
    }

    fn handle_limited(&mut self, msg: &Value, events: &mut Vec<HarnessEvent>) -> bool {
        let (Some(limited), Some(transport)) = (&mut self.limited, &mut self.transport) else {
            return true;
        };
        let message = match limited.check(msg, transport) {
            Ok(review::Progress::Forward) => return false,
            Ok(review::Progress::Checking) => return true,
            Ok(review::Progress::StartupFailure) => {
                if self.startup_result(msg, events) {
                    return true;
                }
                review::INCOMPLETE
            }
            Ok(review::Progress::Verified {
                session_id,
                effort,
                catalog,
            }) => {
                if let Some(spawn) = self.pending_session.take() {
                    self.resuming_existing = false;
                    self.session_current_effort.insert(session_id.clone(), effort);
                    let start = PendingSessionStart {
                        thread_id: spawn.thread_id,
                        session_id,
                        afresh: false,
                        catalog: *catalog,
                        mode: LIMITED_ACCESS.id(),
                    };
                    let model = self.options.limited.as_ref().map(|limited| limited.model.clone());
                    self.session_ready(start, model, events);
                }
                return true;
            }
            Err(message) => message,
        };
        if let Some(spawn) = self.pending_session.take() {
            events.push(HarnessEvent::SessionFailed {
                thread_id: spawn.thread_id,
                turn: spawn.turn,
                failure: message.into(),
                no_models: false,
            });
        } else if let Some((turn, thread_id)) = self.active_turn.take() {
            events.push(HarnessEvent::PromptFinished {
                thread_id,
                turn,
                outcome: TurnOutcome::Failed(message.into()),
            });
        }
        self.session_modes.clear();
        if let Some(transport) = self.transport.take() {
            self.depart(transport);
        }
        self.refused = Some(format!(
            "did not keep to its read-only session: {}",
            review::message_name(msg)
        ));
        events.push(HarnessEvent::Exited);
        true
    }

    fn check_session_switches(&mut self, start: PendingSessionStart, turn: u64, events: &mut Vec<HarnessEvent>) {
        if self.options.unsaved {
            self.session_checked(start, &Value::Null, events);
        } else {
            self.read_settings(PendingControl::StartSession(turn, Box::new(start)));
        }
    }

    fn unread(&self, thread_id: &str, refused: Option<&str>) -> String {
        let reason = refused.map_or_default(|refused| {
            let reason = self.redact_for_thread(Some(thread_id), refused);
            format!(" Its reason: {reason}")
        });
        format!("Claude Code did not say which switches are on. Nothing was sent.{reason}")
    }

    fn startup_result(&mut self, result: &Value, events: &mut Vec<HarnessEvent>) -> bool {
        let probe = self.is_probe_slot && !self.initialized && self.transport.is_some();
        if !probe && self.pending_session.is_none() || !failure::startup_error(result) {
            return false;
        }
        let reason = result["startup_failure_reason"].as_str();
        let detail = failure::result_error(result);
        if (reason == Some("resume_target_not_found") || reason.is_none() && is_missing_session_text(&detail))
            && self.perform_missing_resume_retry(events)
        {
            return true;
        }
        let mut ids = self.known_ids(self.options.thread_id.as_deref());
        ids.extend(result["session_id"].as_str());
        ids.extend(self.limited.as_ref().map(review::Limited::session_id));
        ids.extend(self.pending_controls.values().filter_map(|control| match control {
            PendingControl::InitializeThread { session_id, .. } => Some(session_id.as_str()),
            PendingControl::StartSession(_, start) => Some(start.session_id.as_str()),
            _ => None,
        }));
        let detail = super::format::redact_claude_text(&detail, ids);
        let failure = failure::startup(reason, detail);
        if failure.message.is_empty() {
            return false;
        }
        self.pending_controls.clear();
        self.caller.close();
        if let Some(spawn) = self.pending_session.take() {
            if failure.passing.is_some() {
                self.startup_output
                    .set(self.transport.as_ref().map(|t| t.process.off_protocol()));
            }
            self.start_failed(spawn.thread_id, spawn.turn, failure, events);
        } else {
            if let Some(transport) = self.transport.take() {
                self.depart(transport);
            }
            events.push(HarnessEvent::InitializeFailed { failure });
        }
        true
    }

    fn start_failed(
        &mut self,
        thread_id: String,
        turn: u64,
        message: impl Into<Failure>,
        events: &mut Vec<HarnessEvent>,
    ) {
        self.pending_session = None;
        self.resuming_existing = false;
        if let Some(transport) = self.transport.take() {
            self.depart(transport);
        }
        events.push(HarnessEvent::SessionFailed {
            thread_id,
            turn,
            failure: message.into(),
            no_models: false,
        });
    }

    fn session_checked(&mut self, mut start: PendingSessionStart, body: &Value, events: &mut Vec<HarnessEvent>) {
        self.switches.start(body);
        self.keep_known_name(&mut start.catalog, body);
        let models = self.switches.listed_as(body);
        for model in &models {
            let offers = self.switches.offers(model, body);
            start.catalog.switches.insert(model.clone(), offers);
        }
        let default = start.catalog.default_model.clone();
        let current = if default.as_ref().is_some_and(|default| models.contains(default)) {
            default
        } else {
            models.into_iter().next().or(default)
        };
        self.session_ready(start, current, events);
    }

    fn read_fast_state(&mut self, thread_id: &str, turn: &Value, events: &mut Vec<HarnessEvent>) {
        let session = self.thread_to_session.get(thread_id);
        let offers = session.and_then(|session| self.offered_in(session));
        if let Some((off, note)) = offers.and_then(|offers| self.switches.refused_fast(offers, turn)) {
            self.send_switches(thread_id, off, false);
            events.push(HarnessEvent::SwitchesChanged {
                thread_id: thread_id.to_owned(),
                typed: false,
                note: Some(note),
            });
        }
    }

    fn read_account(&mut self, request: AccountRequest, body: &Value, events: &mut Vec<HarnessEvent>) {
        let Some(account) = initialize_account(body) else {
            return;
        };
        self.signed_in_as.clone_from(&account.signed_in_as);
        events.push(HarnessEvent::AccountChecked {
            request,
            authenticated: account.authenticated,
            signed_in_as: account.signed_in_as,
        });
    }

    fn finish_probe(&mut self, events: &mut Vec<HarnessEvent>) {
        if self.probing_switches() {
            return;
        }
        self.initialized = true;
        events.push(HarnessEvent::Initialized);
        if std::mem::take(&mut self.wanted_probe_models) {
            self.enqueue_probe_models_result();
        }
        for target in std::mem::take(&mut self.probing_efforts) {
            self.enqueue_probe_efforts_result(target);
        }
    }

    fn handle_control_response(&mut self, value: &Value, events: &mut Vec<HarnessEvent>) {
        let Some(resp) = value.get("response") else {
            return;
        };
        let Some(req_id) = resp.get("request_id").and_then(Value::as_str) else {
            return;
        };
        let Some(pending) = self.pending_controls.remove(req_id) else {
            return;
        };
        let ok = resp.get("subtype").and_then(Value::as_str) == Some("success");
        let body = resp.get("response").unwrap_or(&Value::Null);
        let err_msg = resp
            .get("error")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Claude Code rejected the request.");
        let refused = (!ok).then_some(err_msg);
        let settings = (ok && body["applied"].is_object()).then_some(body);

        match pending {
            PendingControl::Context { session_id } => {
                events.push(HarnessEvent::ContextUsage {
                    session_id,
                    usage: if ok { context_usage(body) } else { None },
                });
            }
            PendingControl::InitializeProbe(request) => {
                if !ok {
                    if let Some(t) = self.transport.take() {
                        self.depart(t);
                    }
                    events.push(HarnessEvent::InitializeFailed {
                        failure: err_msg.to_owned().into(),
                    });
                    return;
                }
                if let Some(msg) = check_claude_version(body) {
                    if let Some(t) = self.transport.take() {
                        self.depart(t);
                    }
                    events.push(HarnessEvent::InitializeFailed { failure: msg.into() });
                    return;
                }
                self.read_account(request, body, events);
                self.cached_catalog = Some(parse_initialize_catalog(body));
                self.cached_commands = Some(parse_initialize_commands(body));
                self.switches.read_models(body);
                self.probe_switches();
                self.finish_probe(events);
            }
            PendingControl::ProbeModel(model) => {
                self.model_probed(model, ok);
                self.finish_probe(events);
            }
            PendingControl::ProbeSwitches(model) => {
                self.switches_probed(&model, settings);
                self.finish_probe(events);
            }
            PendingControl::StartSession(turn, start) => {
                if let Some(settings) = settings {
                    self.session_checked(*start, settings, events);
                } else {
                    let message = self.unread(&start.thread_id, refused);
                    self.start_failed(start.thread_id, turn, message, events);
                }
            }
            PendingControl::CheckModel {
                thread_id,
                turn,
                session_id,
                model,
                read,
            } => {
                let Some(settings) = settings else {
                    self.session_models.remove(&session_id);
                    events.push(HarnessEvent::ModelSetFailed {
                        turn,
                        message: self.unread(&thread_id, refused),
                        thread_id,
                    });
                    return;
                };
                self.switches.read_ultracode(read, settings);
                self.learn_switches(&model, settings);
                self.sync_session_effort(&session_id, &model);
                if self.session_models.get(&session_id) != Some(&model) {
                    self.api_failure = failure::ApiFailure::default();
                }
                self.session_models.insert(session_id, model.clone());
                events.push(HarnessEvent::ModelSet {
                    thread_id,
                    turn,
                    model,
                    catalog: self.cached_catalog.clone(),
                });
            }
            PendingControl::SwitchesSent {
                thread_id,
                asked,
                number,
                typed,
            } => {
                self.switches.answered(number, ok);
                if !ok {
                    let reason = self.redact_for_thread(Some(&thread_id), err_msg);
                    events.push(HarnessEvent::SwitchesChanged {
                        thread_id,
                        typed,
                        note: Some(format!("{} Its reason: {reason}", refusal(&asked))),
                    });
                }
            }
            PendingControl::SetSwitches {
                thread_id,
                turn,
                number,
            } => {
                if ok {
                    self.switches.took_fast(number);
                    self.read_settings(PendingControl::VerifySwitches {
                        thread_id,
                        turn,
                        number,
                    });
                } else {
                    self.switches.answered(number, false);
                    events.push(HarnessEvent::SwitchesSetFailed {
                        thread_id: thread_id.clone(),
                        turn,
                        message: self.redact_for_thread(Some(&thread_id), err_msg),
                    });
                }
            }
            PendingControl::VerifySwitches {
                thread_id,
                turn,
                number,
            } => {
                let settled = settings
                    .ok_or_else(|| self.unread(&thread_id, refused))
                    .and_then(|settings| self.switches.settle(number, settings));
                events.push(match settled {
                    Ok(()) => HarnessEvent::SwitchesSet { thread_id, turn },
                    Err(message) => HarnessEvent::SwitchesSetFailed {
                        thread_id,
                        turn,
                        message,
                    },
                });
            }
            PendingControl::ReadSwitches { thread_id, read, typed } => {
                if settings.is_some_and(|settings| self.switches.read_ultracode(read, settings)) {
                    events.push(HarnessEvent::SwitchesChanged {
                        thread_id,
                        typed,
                        note: None,
                    });
                }
            }
            PendingControl::InitializeThread {
                request,
                thread_id,
                turn,
                session_id,
                afresh,
                requested_hooks,
            } => {
                if !ok {
                    if is_missing_session_text(err_msg) && self.perform_missing_resume_retry(events) {
                        return;
                    }
                    let message = self.redact_for_thread(Some(&thread_id), err_msg);
                    self.start_failed(thread_id, turn, message, events);
                    return;
                }
                if let Some(msg) = check_claude_version(body) {
                    self.start_failed(thread_id, turn, msg, events);
                    return;
                }
                self.resuming_existing = false;
                self.workflow_stop = body["claude_code_version"]
                    .as_str()
                    .and_then(crate::version::parse_semver)
                    .is_some_and(|version| version >= (2, 1, 358));
                self.caller
                    .initialize(&session_id, requested_hooks, body["claude_code_version"].as_str());
                self.read_account(request, body, events);
                let parsed = parse_initialize_catalog(body);
                let commands = parse_initialize_commands(body);
                let mode = body
                    .get("current_permission_mode")
                    .and_then(Value::as_str)
                    .and_then(from_claude_mode)
                    .unwrap_or("ask-first")
                    .to_string();
                self.cached_commands = Some(commands.clone());
                if !commands.is_empty() {
                    events.push(HarnessEvent::Commands {
                        thread_id: Some(thread_id.clone()),
                        commands,
                    });
                }
                self.switches.read_models(body);
                self.check_session_switches(
                    PendingSessionStart {
                        thread_id,
                        session_id,
                        afresh,
                        catalog: parsed,
                        mode,
                    },
                    turn,
                    events,
                );
            }
            PendingControl::SetModel {
                thread_id,
                turn,
                session_id,
                model,
                before,
            } => {
                if ok {
                    self.name_model(&model, body["model"].as_str());
                    if self.session_models.get(&session_id) != Some(&model) {
                        self.forget_typed_switches();
                        self.send_switches(&thread_id, self.switches.all_off(), false);
                    }
                    let read = self.switches.number();
                    self.read_settings(PendingControl::CheckModel {
                        thread_id,
                        turn,
                        session_id,
                        model,
                        read,
                    });
                } else {
                    self.session_models.extend(before.map(|before| (session_id, before)));
                    events.push(HarnessEvent::ModelSetFailed {
                        thread_id: thread_id.clone(),
                        turn,
                        message: self.redact_for_thread(Some(&thread_id), err_msg),
                    });
                }
            }
            PendingControl::SetMode {
                thread_id,
                turn,
                session_id,
                mode,
            } => {
                if ok {
                    self.session_modes.insert(session_id, mode);
                    events.push(HarnessEvent::ModeSet { thread_id, turn });
                } else {
                    events.push(HarnessEvent::ModeSetFailed {
                        thread_id: thread_id.clone(),
                        turn,
                        message: self.redact_for_thread(Some(&thread_id), err_msg),
                    });
                }
            }
            PendingControl::SetEffort {
                thread_id,
                turn,
                session_id,
                effort,
                ultracode,
            } => {
                if let Some(ultracode) = ultracode {
                    self.switches.answered(ultracode, ok);
                }
                if ok {
                    self.session_current_effort.insert(session_id.clone(), effort.clone());
                    if let Some(sel) = self.session_efforts.get_mut(&session_id) {
                        sel.current = effort;
                    }
                    events.push(HarnessEvent::EffortSet { thread_id, turn });
                } else {
                    events.push(HarnessEvent::EffortSetFailed {
                        thread_id: thread_id.clone(),
                        turn,
                        message: self.redact_for_thread(Some(&thread_id), err_msg),
                    });
                }
            }
            PendingControl::CancelPrompt { uuid } => {
                if ok && body["cancelled"] == true {
                    self.prompt_not_taken(&uuid, None, events);
                }
            }
            PendingControl::Interrupt { cancel_queued, prompt } => {
                if let Some(cancelled) = body.get("cancelled").and_then(Value::as_array) {
                    for uuid_val in cancelled {
                        let Some(uuid) = uuid_val.as_str() else {
                            continue;
                        };
                        if let Some(pos) = self.pending_steers.iter().position(|s| s.uuid == uuid) {
                            let steer = self.pending_steers.remove(pos);
                            events.push(HarnessEvent::SteerAnswered {
                                steer: steer.steer_id,
                                taken: Err("Stopped before the message was taken.".to_string()),
                            });
                        } else if prompt.as_deref() == Some(uuid) {
                            self.prompt_not_taken(uuid, None, events);
                        }
                    }
                }
                if cancel_queued && let Some(still_queued) = body.get("still_queued").and_then(Value::as_array) {
                    if let Some(uuid) = prompt.as_deref()
                        && self.prompt_uuid.as_deref() == Some(uuid)
                        && !self.prompt_taken
                        && self.pending_prompt.stopping
                        && still_queued.iter().any(|message| message == uuid)
                    {
                        self.withdraw_prompt();
                    }
                    let mut to_cancel = Vec::new();
                    for uuid_val in still_queued {
                        if let Some(uuid) = uuid_val.as_str()
                            && let Some(steer) = self
                                .pending_steers
                                .iter_mut()
                                .find(|s| s.uuid == uuid && !s.cancel_sent)
                        {
                            steer.cancel_sent = true;
                            to_cancel.push((steer.steer_id, steer.uuid.clone()));
                        }
                    }
                    for (steer_id, uuid) in to_cancel {
                        if let Some(transport) = self.transport.as_mut() {
                            let cancel_req = transport.next_request_id();
                            transport.send_json(&cancel_async_message_request(&cancel_req, &uuid));
                            self.pending_controls
                                .insert(cancel_req, PendingControl::CancelAsyncMessage { steer_id, uuid });
                        }
                    }
                }
                self.flush_deferred_turn_finish(events);
            }
            PendingControl::CancelAsyncMessage { steer_id, uuid } => {
                if let Some(pos) = self
                    .pending_steers
                    .iter()
                    .position(|s| s.steer_id == steer_id || s.uuid == uuid)
                {
                    let confirmed_cancelled = ok && body["cancelled"] == true;
                    let steer = self.pending_steers.remove(pos);
                    let stopped =
                        self.stop_requested || matches!(self.deferred_turn_finish, Some((_, _, TurnOutcome::Stopped)));
                    if confirmed_cancelled {
                        let msg = if stopped {
                            "Stopped before the message was taken."
                        } else {
                            "The turn ended before the message was taken."
                        };
                        events.push(HarnessEvent::SteerAnswered {
                            steer: steer.steer_id,
                            taken: Err(msg.to_string()),
                        });
                    } else if stopped {
                        events.push(HarnessEvent::SteerAnswered {
                            steer: steer.steer_id,
                            taken: Err("Stopped before the message was taken.".to_string()),
                        });
                    } else {
                        events.push(HarnessEvent::SteerUnconfirmed {
                            steer: steer.steer_id,
                            taken: true,
                        });
                    }
                }
                self.flush_deferred_turn_finish(events);
            }
            PendingControl::MoveToBackground {
                call_id, task_id, stop, ..
            } => {
                if ok && body["backgrounded"] == true {
                    self.step_work.moved(call_id.clone(), task_id);
                    if stop {
                        self.stop_moved_tasks(Some(&call_id));
                    }
                }
            }
            PendingControl::StopTask(session) => {
                if !ok
                    && let Some(session) = session
                    && let Some(owner) = self.task_to_thread.get_mut(&session)
                    && owner.state == RunState::Stopping
                {
                    owner.state = RunState::Working;
                    owner.refused = true;
                    events.push(HarnessEvent::SubagentUpdated {
                        thread_id: owner.thread.clone(),
                        harness_subagent_id: session,
                        title: None,
                        state: None,
                        error: None,
                        launch: None,
                    });
                }
            }
        }
    }

    pub(super) fn session_ready(
        &mut self,
        start: PendingSessionStart,
        current_model: Option<String>,
        events: &mut Vec<HarnessEvent>,
    ) {
        let PendingSessionStart {
            thread_id,
            session_id,
            afresh,
            catalog,
            mode,
        } = start;
        self.pending_session = None;
        self.api_failure = failure::ApiFailure::default();
        self.session_initialized = true;
        self.cached_catalog = Some(catalog.clone());
        self.thread_to_session.insert(thread_id.clone(), session_id.clone());
        self.session_to_thread.insert(session_id.clone(), thread_id.clone());
        self.session_modes.insert(session_id.clone(), mode);
        if let Some(ref m) = current_model {
            self.session_models.insert(session_id.clone(), m.clone());
            self.sync_session_effort(&session_id, m);
        }

        events.push(HarnessEvent::SessionReady {
            thread_id,
            session_id,
            afresh,
            catalog: Some(catalog),
            current_model,
        });
    }

    fn schedule_request(&mut self, value: &Value, check: &dyn Fn(u64) -> Result<(), String>) -> Result<(), String> {
        let req = &value["request"];
        let input = &req["input"];
        if !self.main_schedule_hook(value) || !self.main_session_works() || self.stop_requested {
            return Err(caller::DENIED.into());
        }
        let name = input["tool_name"].as_str().ok_or(caller::DENIED)?;
        if let Err(reason) = self.check_schedule(name, &input["tool_input"], check) {
            self.schedule.refuse(req);
            return Err(reason);
        }
        if !self.schedule.pending(req) {
            return Err(caller::DENIED.into());
        }
        Ok(())
    }

    fn handle_control_request(
        &mut self,
        value: &Value,
        events: &mut Vec<HarnessEvent>,
        check: &dyn Fn(u64) -> Result<(), String>,
    ) {
        let Some(request_id) = value.get("request_id").and_then(Value::as_str) else {
            return;
        };
        let Some(req) = value.get("request") else {
            self.send_json(&error_control_response(request_id, "Missing request payload."));
            return;
        };
        if req["subtype"] == "hook_callback" && self.options.limited.is_none() {
            if req["callback_id"] == caller::SCHEDULE || req["callback_id"] == caller::SCHEDULE_STOP {
                let input = &req["input"];
                let response = if req["callback_id"] == caller::SCHEDULE_STOP {
                    if self.main_schedule_hook(value) && caller::main_event(value) && caller::main_event(req) {
                        self.caller.stop_hook(input);
                    }
                    json!({})
                } else if let Err(reason) = self.schedule_request(value, check) {
                    json!({"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny",
                        "permissionDecisionReason":reason}})
                } else {
                    self.schedule.hooks.push(request_id.into());
                    return;
                };
                self.send_json(&json!({"type":"control_response","response":{
                    "subtype":"success","request_id":request_id,"response":response
                }}));
                return;
            }
            let rejected = !caller::main_event(value)
                || value
                    .get("session_id")
                    .is_some_and(|id| id != &req["input"]["session_id"]);
            if rejected || self.stop_requested && !self.caller.submitted_report() {
                self.caller.end();
            }
            let (response, reference) = self.caller.callback(req);
            if rejected && req["callback_id"] == caller::PROMPT {
                self.caller.end();
            }
            if let Some(reference) = reference
                && !self.caller.submitted_report()
                && !self.schedule.submitted_job()
                && let Some((turn, thread_id)) = &self.active_turn
            {
                events.push(HarnessEvent::TurnBound {
                    thread_id: thread_id.clone(),
                    turn: *turn,
                    reference,
                });
            }
            self.send_json(&json!({"type":"control_response","response":{
                "subtype":"success","request_id":request_id,"response":response
            }}));
            return;
        }
        if req["subtype"] == "can_use_tool" && self.options.limited.is_none() && !self.caller.permits(req) {
            self.send_json(&deny_control_response(
                request_id,
                caller::DENIED,
                false,
                req["tool_use_id"].as_str(),
            ));
            return;
        }
        let Some(can_use) = parse_can_use_tool(request_id, req) else {
            self.send_json(&error_control_response(
                request_id,
                "Unsupported control request subtype.",
            ));
            return;
        };
        if self.options.limited.is_some() {
            self.send_json(&deny_control_response(
                request_id,
                "This session is read-only.",
                false,
                can_use.tool_use_id.as_deref(),
            ));
            return;
        }
        let route = self
            .permission_owners()
            .route(can_use, value, self.reader_permissions.len());
        self.route_permission(route, events);
    }

    fn permission_owners(&self) -> permissions::Owners<'_> {
        permissions::Owners {
            thread: self.active_thread_id(),
            calls: &self.tool_owner_subagent,
            tasks: &self.task_to_thread,
            workflows: &self.workflows,
        }
    }

    pub(super) fn check_reader_permissions(&mut self, events: &mut Vec<HarnessEvent>) {
        for deferred in std::mem::take(&mut self.reader_permissions) {
            let route = self.permission_owners().retry(deferred);
            self.route_permission(route, events);
        }
    }

    fn route_permission(&mut self, route: permissions::Route, events: &mut Vec<HarnessEvent>) {
        match route {
            permissions::Route::Show(req, id) => self.handle_can_use_tool(req, id, events),
            permissions::Route::Wait(deferred) => self.reader_permissions.push(deferred),
            permissions::Route::Refuse(req) => self.send_json(&deny_control_response(
                &req.request_id,
                "Claude Code didn’t identify a working helper for this request.",
                false,
                req.tool_use_id.as_deref(),
            )),
        }
    }

    fn handle_can_use_tool(
        &mut self,
        req: CanUseToolRequest,
        harness_subagent_id: Option<String>,
        events: &mut Vec<HarnessEvent>,
    ) {
        if harness_subagent_id.is_none() && req.agent_id.is_none() && matches!(self.own_turn, OwnTurn::Abandoned(_)) {
            self.send_json(&deny_control_response(
                &req.request_id,
                "The person stopped this work.",
                true,
                req.tool_use_id.as_deref(),
            ));
            return;
        }

        let tool = crowbar_mcp_tool_name(&req.tool_name);
        if tool == Some(crate::mcp::TOOL_SET_WAIT) && harness_subagent_id.is_none() && !self.main_has_wait_owner() {
            self.send_json(&deny_control_response(
                &req.request_id,
                "Lever couldn’t check who requested the wait.",
                false,
                req.tool_use_id.as_deref(),
            ));
            return;
        }

        // Auto-allow Fulcrum-guarded/root/read-only MCP tools so Claude never double-asks.
        if let Some(tool) = tool
            && crate::mcp::needs_no_second_ask(tool, &self.action_permissions)
        {
            self.send_json(&allow_control_response(
                &req.request_id,
                req.input,
                None,
                req.tool_use_id.as_deref(),
            ));
            return;
        }

        let Some(thread_id) = self.active_thread_id().map(str::to_string) else {
            self.send_json(&deny_control_response(
                &req.request_id,
                "No thread session owns this request.",
                true,
                req.tool_use_id.as_deref(),
            ));
            return;
        };

        let subagent_title = harness_subagent_id
            .as_deref()
            .and_then(|sid| self.task_titles.get(sid).cloned());

        let handle = self.next_permission;
        self.next_permission += 1;

        match req.tool_name.as_str() {
            "AskUserQuestion" => {
                let parsed = parse_ask_user_question(&req.input);
                let single_choice_ids = if parsed.questions.len() == 1 && !parsed.questions[0].multi_select {
                    parsed.questions[0].options.iter().map(|o| o.id.clone()).collect()
                } else {
                    Vec::new()
                };
                self.permissions.insert(
                    handle,
                    PendingPermission::Question {
                        request_id: req.request_id,
                        tool_use_id: req.tool_use_id,
                        orig_input: req.input,
                        questions: parsed.questions.clone(),
                        raw_question_keys: parsed.raw_question_keys,
                        single_choice_ids,
                    },
                );
                events.push(HarnessEvent::PermissionRequested {
                    thread_id,
                    harness_subagent_id,
                    subagent_title,
                    handle,
                    harness_call_id: String::new(),
                    kind: Some("question".to_string()),
                    title: parsed.title,
                    detail: parsed.detail,
                    path: None,
                    answers: parsed.answers,
                    questions: parsed.questions,
                });
            }
            "ExitPlanMode" => {
                let (title, detail) = format_exit_plan_mode(
                    &req.input,
                    &self.plans_dir,
                    &self.tracked_plan_files,
                    req.blocked_path.as_deref(),
                );
                self.permissions.insert(
                    handle,
                    PendingPermission::Plan {
                        request_id: req.request_id,
                        tool_use_id: req.tool_use_id,
                        orig_input: req.input,
                    },
                );
                events.push(HarnessEvent::PermissionRequested {
                    thread_id,
                    harness_subagent_id,
                    subagent_title,
                    handle,
                    harness_call_id: String::new(),
                    kind: Some("plan".to_string()),
                    title,
                    detail,
                    path: None,
                    answers: vec![
                        ("once".to_string(), "Approve plan".to_string()),
                        ("no".to_string(), "Refuse".to_string()),
                    ],
                    questions: Vec::new(),
                });
            }
            _ => {
                let call_id = req.tool_use_id.clone().unwrap_or_default();
                if !call_id.is_empty() {
                    self.thread_tool_ids
                        .entry(thread_id.clone())
                        .or_default()
                        .insert(call_id.clone());
                }
                let fmt =
                    format_permission_request(&req.tool_name, &req.input, &self.home, req.display_name.as_deref());
                let session_updates = session_permission_updates(&req.permission_suggestions);
                let mut answers = vec![("once".to_string(), "Allow once".to_string())];
                if !session_updates.is_empty() {
                    answers.push(("always".to_string(), "Always allow".to_string()));
                }
                answers.push(("no".to_string(), "Refuse".to_string()));
                self.caller.wait_for_permission(&call_id, handle);
                let call_id = match &harness_subagent_id {
                    Some(session)
                        if !call_id.is_empty()
                            && self
                                .task_to_thread
                                .get(session)
                                .is_some_and(|owner| owner.parent.is_some()) =>
                    {
                        workflow::reader_call(session, &call_id)
                    }
                    _ => call_id,
                };
                self.permissions.insert(
                    handle,
                    PendingPermission::Tool {
                        request_id: req.request_id,
                        tool_use_id: req.tool_use_id,
                        orig_input: req.input,
                        session_updates,
                    },
                );
                events.push(HarnessEvent::PermissionRequested {
                    thread_id,
                    harness_subagent_id,
                    subagent_title,
                    handle,
                    harness_call_id: call_id,
                    kind: Some(fmt.kind.to_string()),
                    title: fmt.title,
                    detail: fmt.detail,
                    path: fmt.path,
                    answers,
                    questions: Vec::new(),
                });
            }
        }
    }

    fn handle_control_cancel(&mut self, value: &Value, events: &mut Vec<HarnessEvent>) {
        let Some(cancel_id) = value.get("request_id").and_then(Value::as_str) else {
            return;
        };
        self.reader_permissions
            .retain(|pending| pending.request.request_id != cancel_id);
        let handle = self.permissions.iter().find_map(|(h, perm)| {
            let rid = match perm {
                PendingPermission::Tool { request_id, .. }
                | PendingPermission::Plan { request_id, .. }
                | PendingPermission::Question { request_id, .. } => request_id.as_str(),
            };
            (rid == cancel_id).then_some(*h)
        });
        if let Some(handle) = handle {
            if let Some(PendingPermission::Tool {
                tool_use_id: Some(id), ..
            }) = self.permissions.remove(&handle)
            {
                self.caller.finish(&id);
            }
            events.push(HarnessEvent::PermissionWithdrawn { handle });
        }
    }

    fn handle_stream_event(&mut self, value: &Value, events: &mut Vec<HarnessEvent>) {
        let Some(thread_id) = self.active_thread_id().map(str::to_string) else {
            return;
        };
        let parent_id = value.get("parent_tool_use_id").and_then(Value::as_str);
        if parent_id.is_none() && !self.main_session_heard() {
            return;
        }
        if let Some(pid) = parent_id
            && !self.launcher_to_task.contains_key(pid)
        {
            self.buffered_child_messages
                .entry(pid.to_string())
                .or_default()
                .push(value.clone());
            return;
        }
        let Some(ev) = value.get("event") else {
            return;
        };
        let Some(ev_type) = ev.get("type").and_then(Value::as_str) else {
            return;
        };
        if parent_id.is_none() && ev_type.starts_with("content_block") {
            self.api_failure.heard_from_model();
        }
        match ev_type {
            "message_start" => {
                if let Some(pid) = parent_id {
                    self.subagent_stream_saw_text.remove(pid);
                } else {
                    self.reset_main_stream();
                }
            }
            "content_block_start" => {
                if parent_id.is_none()
                    && ev
                        .get("content_block")
                        .and_then(|b| b.get("type"))
                        .and_then(Value::as_str)
                        == Some("thinking")
                {
                    self.main_active_thought_id = Some(self.next_main_thought_id());
                }
            }
            "content_block_stop" => {
                if parent_id.is_none() {
                    self.main_active_thought_id = None;
                }
            }
            "content_block_delta" => {
                let Some(delta) = ev.get("delta") else {
                    return;
                };
                match delta.get("type").and_then(Value::as_str) {
                    Some("text_delta") => {
                        if let Some(text) = delta.get("text").and_then(Value::as_str)
                            && !text.is_empty()
                        {
                            if let Some(pid) = parent_id {
                                if let Some(task_id) = self.launcher_to_task.get(pid).cloned() {
                                    self.subagent_stream_saw_text.insert(pid.to_string(), true);
                                    let title = self.task_titles.get(&task_id).cloned();
                                    events.push(HarnessEvent::SubagentMessage {
                                        thread_id,
                                        harness_subagent_id: task_id,
                                        title,
                                        role: "answer".to_string(),
                                        text: text.to_string(),
                                        begins: false,
                                    });
                                }
                            } else {
                                self.main_stream_saw_text = true;
                                events.push(HarnessEvent::TextChunk {
                                    thread_id,
                                    text: text.to_string(),
                                });
                            }
                        }
                    }
                    Some("thinking_delta") if parent_id.is_none() => {
                        if let Some(thinking) = delta.get("thinking").and_then(Value::as_str)
                            && !thinking.is_empty()
                        {
                            self.main_stream_saw_thinking = true;
                            let id = match &self.main_active_thought_id {
                                Some(id) => id.clone(),
                                None => {
                                    let id = self.next_main_thought_id();
                                    self.main_active_thought_id = Some(id.clone());
                                    id
                                }
                            };
                            events.push(HarnessEvent::ThoughtChunk {
                                thread_id,
                                harness_thought_id: Some(id),
                                text: thinking.to_string(),
                            });
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn handle_assistant_message(&mut self, value: &Value, events: &mut Vec<HarnessEvent>) {
        let Some(thread_id) = self.active_thread_id().map(str::to_string) else {
            return;
        };
        let parent_id = value.get("parent_tool_use_id").and_then(Value::as_str);
        if parent_id.is_none() && !self.main_session_heard() {
            return;
        }
        if parent_id.is_none() {
            if value["is_api_error_message"] == true {
                self.api_failure.reported(value);
                return;
            }
            if value["aborted"] != true {
                self.api_failure.heard_from_model();
            }
        }
        if let Some(pid) = parent_id
            && !self.launcher_to_task.contains_key(pid)
        {
            self.buffered_child_messages
                .entry(pid.to_string())
                .or_default()
                .push(value.clone());
            return;
        }
        let child_task = parent_id.and_then(|pid| self.launcher_to_task.get(pid).cloned());
        let child_title = child_task.as_deref().and_then(|tid| self.task_titles.get(tid).cloned());

        let Some(blocks) = value
            .get("message")
            .and_then(|m| m.get("content"))
            .and_then(Value::as_array)
        else {
            return;
        };

        let already_streamed = if let Some(pid) = parent_id {
            self.subagent_stream_saw_text.remove(pid).unwrap_or(false)
        } else {
            std::mem::take(&mut self.main_stream_saw_text)
        };
        let already_streamed_thinking = if parent_id.is_none() {
            std::mem::take(&mut self.main_stream_saw_thinking)
        } else {
            true
        };

        for block in blocks {
            let Some(kind) = block.get("type").and_then(Value::as_str) else {
                continue;
            };
            match kind {
                "thinking" if parent_id.is_none() && !already_streamed_thinking => {
                    if let Some(thinking) = block.get("thinking").and_then(Value::as_str)
                        && !thinking.is_empty()
                    {
                        let id = self.next_main_thought_id();
                        events.push(HarnessEvent::ThoughtChunk {
                            thread_id: thread_id.clone(),
                            harness_thought_id: Some(id),
                            text: thinking.to_string(),
                        });
                    }
                }
                "text" => {
                    let Some(text) = block.get("text").and_then(Value::as_str) else {
                        continue;
                    };
                    if text.is_empty() || already_streamed {
                        continue;
                    }
                    if let (Some(_), Some(task_id)) = (parent_id, child_task.as_ref()) {
                        events.push(HarnessEvent::SubagentMessage {
                            thread_id: thread_id.clone(),
                            harness_subagent_id: task_id.clone(),
                            title: child_title.clone(),
                            role: "answer".to_string(),
                            text: text.to_string(),
                            begins: false,
                        });
                    } else {
                        events.push(HarnessEvent::TextChunk {
                            thread_id: thread_id.clone(),
                            text: text.to_string(),
                        });
                    }
                }
                "tool_use" => {
                    let call_id = block.get("id").and_then(Value::as_str).unwrap_or("").to_string();
                    let name = block.get("name").and_then(Value::as_str).unwrap_or("");
                    let input = block.get("input").cloned().unwrap_or_else(|| json!({}));
                    if call_id.is_empty() || name.is_empty() {
                        continue;
                    }
                    if let Some(ref task_id) = child_task {
                        self.tool_owner_subagent
                            .entry(call_id.clone())
                            .or_insert_with(|| task_id.clone());
                    }
                    if matches!(name, "AskUserQuestion" | "ExitPlanMode" | "EnterPlanMode") {
                        continue;
                    }
                    if matches!(name, "Agent" | "Task" | "Workflow") {
                        let title = input
                            .get("description")
                            .or_else(|| input.get("subagent_type"))
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                        let prompt = input
                            .get("prompt")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                        self.pending_subagent_launches.insert(
                            call_id,
                            PendingSubagentLaunch {
                                title,
                                prompt,
                                resume: if name == "Workflow" {
                                    workflow::resume_from(&input)
                                } else {
                                    None
                                },
                            },
                        );
                        continue;
                    }

                    let fmt = format_tool_call(name, &input, &self.home, None);
                    let from_lever = crowbar_mcp_tool_name(name).is_some();
                    self.tool_titles
                        .insert(call_id.clone(), (fmt.title.clone(), from_lever));
                    self.picture_calls.remove(&call_id);
                    self.edit_calls.remove(&call_id);
                    if fmt.kind == "edit"
                        && let Some(path) = fmt.path.as_deref()
                    {
                        self.edit_calls.insert(call_id.clone(), opened_file(path, &self.home));
                    }
                    if name == "Read" {
                        if let Some(path) = fmt.path.as_deref() {
                            self.picture_calls
                                .insert(call_id.clone(), Some(opened_file(path, &self.home)));
                        }
                    } else if crowbar_mcp_tool_name(name).is_none() {
                        self.picture_calls.insert(call_id.clone(), None);
                    }
                    if name == "Write"
                        && let Some(ref p) = fmt.path
                        && let Some(content) = input.get("content").and_then(Value::as_str)
                    {
                        let p_path = Path::new(p);
                        let norm_plans = normalize_lexical(&self.plans_dir);
                        let norm_file = normalize_lexical(p_path);
                        if (!norm_plans.is_absolute() || p_path.is_absolute())
                            && norm_file.starts_with(&norm_plans)
                            && norm_file != norm_plans
                        {
                            self.pending_plan_writes
                                .insert(call_id.clone(), (norm_file, content.to_string()));
                        }
                    } else if name == "Edit"
                        && let Some(ref p) = fmt.path
                    {
                        let norm = normalize_lexical(Path::new(p)).to_string_lossy().into_owned();
                        self.tracked_plan_files.remove(p);
                        self.tracked_plan_files.remove(&norm);
                    }

                    let is_new = self.emitted_tool_ids.insert(call_id.clone());
                    if is_new
                        && !self.stop_requested
                        && let Some(tool) = crowbar_mcp_tool_name(name)
                        && match tool {
                            crate::mcp::TOOL_SET_WAIT => {
                                (child_task.is_some() || self.main_has_wait_owner())
                                    && caller::main_only(&value["message"])
                                    && caller::main_only(block)
                            }
                            crate::mcp::TOOL_REQUEST_SECRET
                            | crate::mcp::TOOL_REQUEST_THREAD
                            | crate::mcp::TOOL_KEEP_NOTE => self.main_session_works(),
                            _ => self.main_session_works() && crate::mcp::names_read_caller(tool, &input),
                        }
                        && let Some(session) = self.thread_to_session.get(&thread_id)
                        && child_task.as_ref().is_none_or(|task| {
                            self.task_to_thread
                                .get(task)
                                .is_some_and(|owner| owner.state == RunState::Working)
                        })
                    {
                        self.caller
                            .observe_request(value, &call_id, session, child_task.as_deref(), tool, &input);
                    }
                    if let Some(ref task_id) = child_task {
                        events.push(HarnessEvent::SubagentAct {
                            thread_id: thread_id.clone(),
                            harness_subagent_id: task_id.clone(),
                            subagent_title: child_title.clone(),
                            harness_call_id: call_id,
                            kind: Some(fmt.kind.to_string()),
                            title: Some(fmt.title),
                            state: Some("working".to_string()),
                            detail: fmt.detail,
                        });
                    } else {
                        events.push(HarnessEvent::Act {
                            thread_id: thread_id.clone(),
                            harness_call_id: call_id,
                            is_new,
                            kind: Some(fmt.kind.to_string()),
                            title: Some(fmt.title),
                            state: Some("working".to_string()),
                            detail: fmt.detail,
                        });
                    }
                }
                _ => {}
            }
        }
    }

    pub(super) fn register_subagent(
        &mut self,
        session: String,
        mut owner: SubagentOwner,
        events: &mut Vec<HarnessEvent>,
    ) {
        let conflicts = self
            .task_to_thread
            .iter()
            .filter(|(_, other)| other.native_task == owner.native_task && !other.ended(&self.task_to_thread))
            .map(|(sid, _)| sid.clone())
            .collect::<Vec<_>>();
        if !owner.ended(&self.task_to_thread) {
            owner.ambiguous = !conflicts.is_empty();
            for sid in conflicts {
                let Some(other) = self.task_to_thread.get_mut(&sid).filter(|other| !other.ambiguous) else {
                    continue;
                };
                other.ambiguous = true;
                events.push(HarnessEvent::SubagentUpdated {
                    thread_id: other.thread.clone(),
                    harness_subagent_id: sid,
                    title: None,
                    state: None,
                    error: None,
                    launch: None,
                });
            }
        }
        self.task_to_thread.insert(session, owner);
    }

    fn begin_subagent_run(
        &mut self,
        thread: &str,
        native_task: &str,
        launcher: &str,
        run: Option<&str>,
        retired_turn: Option<u64>,
        events: &mut Vec<HarnessEvent>,
    ) -> Option<String> {
        if self.launcher_to_task.contains_key(launcher) {
            return None;
        }
        if let Some(previous) = self.latest_subagents.get(native_task)
            && let Some(owner) = self.task_to_thread.get_mut(previous)
        {
            if (launcher.is_empty() || run.is_some()) && owner.run.as_deref() == run {
                return None;
            }
            if owner.state != RunState::Ended {
                self.caller.retire_subagent(previous);
                let state = if owner.state == RunState::Stopping {
                    "stopped"
                } else {
                    "interrupted"
                };
                owner.state = RunState::Ended;
                let update = HarnessEvent::SubagentUpdated {
                    thread_id: owner.thread.clone(),
                    harness_subagent_id: previous.clone(),
                    title: None,
                    state: Some(state.into()),
                    error: None,
                    launch: None,
                };
                if let Some(workflow) = self.workflows.get_mut(previous) {
                    workflow.finish(update);
                } else {
                    events.push(update);
                }
            }
        }
        let known = self.thread_subagent_ids.entry(thread.to_string()).or_default();
        let session = if known.contains(native_task) {
            format!("claude-run-{}", crate::sys::random_hex(16))
        } else {
            native_task.to_owned()
        };
        known.insert(session.clone());
        self.latest_subagents.insert(native_task.into(), session.clone());
        if !launcher.is_empty() {
            self.launcher_to_task.insert(launcher.into(), session.clone());
        }
        self.register_subagent(
            session.clone(),
            SubagentOwner {
                workflow_folder: None,
                reported: true,
                ambiguous: false,
                control_run: crate::harness::SubagentLaunch::next_id(),
                parent: None,
                stop: false,
                refused: false,
                thread: thread.into(),
                retired_turn,
                native_task: native_task.into(),
                run: run.map(str::to_owned),
                state: RunState::Working,
            },
            events,
        );
        Some(session)
    }

    fn stale_subagent_event(&self, value: &Value) -> bool {
        let Some(task) = value["task_id"].as_str() else {
            return false;
        };
        let Some(current) = self.latest_subagents.get(task) else {
            return false;
        };
        if let Some(session) = value["tool_use_id"]
            .as_str()
            .and_then(|id| self.launcher_to_task.get(id))
        {
            return self.task_to_thread.get(session).is_some_and(|owner| {
                owner.native_task == task
                    && (session != current
                        || value["subtype"] == "task_started" && owner.run.as_deref() == value["run_id"].as_str())
            });
        }
        value["run_id"].as_str().is_some_and(|run| {
            self.task_to_thread
                .iter()
                .any(|(id, owner)| id != current && owner.native_task == task && owner.run.as_deref() == Some(run))
        })
    }

    fn current_subagent_run(&self, value: &Value) -> Option<String> {
        let native = value["task_id"].as_str().filter(|id| !id.is_empty());
        let launcher = value["tool_use_id"].as_str().filter(|id| !id.is_empty());
        let session = match launcher {
            Some(call) => self.launcher_to_task.get(call)?,
            None => self.latest_subagents.get(native?)?,
        };
        let owner = self.task_to_thread.get(session)?;
        (owner.state != RunState::Ended
            && native.is_none_or(|id| id == owner.native_task)
            && value["run_id"]
                .as_str()
                .is_none_or(|run| owner.run.as_deref().is_none_or(|id| id == run)))
        .then(|| session.clone())
    }

    fn handle_user_message(&mut self, value: &Value, events: &mut Vec<HarnessEvent>) {
        let is_replay = value["isReplay"] == true || value["is_replay"] == true;
        if !is_replay
            && let Some(uuid) = value.get("uuid").and_then(Value::as_str)
            && let Some(pos) = self.matching_steer(value, uuid)
        {
            self.accept_steer(pos, events);
        }

        let Some(thread_id) = self.active_thread_id().map(str::to_string) else {
            return;
        };
        let parent_id = value.get("parent_tool_use_id").and_then(Value::as_str);
        if let Some(pid) = parent_id
            && !self.launcher_to_task.contains_key(pid)
        {
            self.buffered_child_messages
                .entry(pid.to_string())
                .or_default()
                .push(value.clone());
            return;
        }
        let Some(blocks) = value
            .get("message")
            .and_then(|m| m.get("content"))
            .and_then(Value::as_array)
        else {
            return;
        };

        for block in blocks {
            if block.get("type").and_then(Value::as_str) != Some("tool_result") {
                continue;
            }
            let Some(call_id) = block.get("tool_use_id").and_then(Value::as_str) else {
                continue;
            };
            let is_error = block.get("is_error").and_then(Value::as_bool).unwrap_or(false);
            if let Some((plan_path, content)) = self.pending_plan_writes.remove(call_id)
                && !is_error
            {
                self.tracked_plan_files
                    .insert(plan_path.to_string_lossy().into_owned(), content);
            }
            self.step_work.answered(call_id);
            if !is_replay && !is_error && blocks.len() == 1 {
                workflow::bind(self, &thread_id, call_id, value);
            }
            if let Some(launch) = self.pending_subagent_launches.get(call_id) {
                if !is_replay && is_error && launch.resume.is_some() {
                    self.pending_subagent_launches.remove(call_id);
                }
                continue;
            }
            if self.launcher_to_task.contains_key(call_id) {
                continue;
            }
            if !self.emitted_tool_ids.contains(call_id) {
                continue;
            }
            let reason = self.step_work.reason(call_id);
            let state = match (reason.is_some(), is_error) {
                (true, _) => "background",
                (_, true) => "failed",
                _ => "done",
            };
            let (title, from_lever) = self
                .tool_titles
                .get(call_id)
                .map_or(("", false), |(title, from_lever)| (title.as_str(), *from_lever));
            let detail = if let Some(reason) = reason {
                Some(reason.to_owned())
            } else {
                format_tool_result_detail(title, from_lever, block.get("content"), is_error)
                    .map(|d| self.redact_for_thread(Some(&thread_id), &d))
            };

            let images = self
                .picture_calls
                .remove(call_id)
                .filter(|_| !is_error)
                .map_or_else(Vec::new, |file| {
                    tool_result_images(block.get("content"), file.as_deref())
                });

            let subagent_id = self
                .tool_owner_subagent
                .get(call_id)
                .cloned()
                .or_else(|| parent_id.and_then(|pid| self.launcher_to_task.get(pid).cloned()));
            let harness_subagent_id = subagent_id.clone();
            if let Some(task_id) = subagent_id {
                let sub_title = self.task_titles.get(&task_id).cloned();
                events.push(HarnessEvent::SubagentAct {
                    thread_id: thread_id.clone(),
                    harness_subagent_id: task_id,
                    subagent_title: sub_title,
                    harness_call_id: call_id.to_string(),
                    kind: None,
                    title: None,
                    state: Some(state.to_string()),
                    detail,
                });
            } else {
                events.push(HarnessEvent::Act {
                    thread_id: thread_id.clone(),
                    harness_call_id: call_id.to_string(),
                    is_new: false,
                    kind: None,
                    title: None,
                    state: Some(state.to_string()),
                    detail,
                });
            }
            if !images.is_empty() {
                events.push(HarnessEvent::ActImages {
                    thread_id: thread_id.clone(),
                    harness_subagent_id,
                    harness_call_id: call_id.to_string(),
                    images,
                });
            }
            if let Some(path) = self.edit_calls.remove(call_id)
                && !is_error
            {
                events.push(HarnessEvent::FilesEdited {
                    thread_id: thread_id.clone(),
                    paths: vec![path],
                });
            }
        }
    }

    fn handle_system_message(&mut self, value: &Value, events: &mut Vec<HarnessEvent>) {
        let Some(subtype) = value.get("subtype").and_then(Value::as_str) else {
            return;
        };
        let Some(thread_id) = self.active_thread_id().map(str::to_string) else {
            return;
        };
        let Some(session_id) = self.thread_to_session.get(&thread_id).cloned() else {
            return;
        };

        if matches!(
            subtype,
            "task_started" | "task_progress" | "task_updated" | "task_notification"
        ) && (self.stale_subagent_event(value)
            || (matches!(subtype, "task_started" | "task_updated") && self.step_work.finished(value)))
        {
            return;
        }

        match subtype {
            "api_retry"
                if value["parent_tool_use_id"].is_null()
                    && self.main_session_works()
                    && !self.stop_requested
                    && self.api_failure.gives_up_on(value) =>
            {
                self.interrupt(self.pending_prompt.behind_report.is_none());
            }
            "init" => {
                if !self.accept_steer_init(value, events) {
                    return;
                }
                let prompted = self.active_turn.is_some() && self.prompt_taken;
                let prompt = self
                    .active_turn
                    .as_ref()
                    .filter(|_| prompted)
                    .map(|(turn, _)| *turn)
                    .zip(self.prompt_uuid.as_deref());
                if caller::main_steer(value)
                    && let Some(session) = value["session_id"]
                        .as_str()
                        .filter(|session| !session.trim().is_empty())
                {
                    self.main_stream_session = Some(session.to_owned());
                }
                self.caller.init(value, prompt);
                if !prompted && self.own_turn == OwnTurn::None && self.options.limited.is_none() && !self.is_probe_slot
                {
                    let report = self.caller.report_source().is_some() || self.schedule.submitted_job();
                    if report {
                        self.pending_prompt.behind_report = self.active_turn.take();
                    }
                    self.reset_main_stream();
                    self.own_turn = if !report && self.deferred_turn_finish.is_some() {
                        OwnTurn::Unattributed
                    } else {
                        OwnTurn::Starting
                    };
                    self.begin_own_turn(events);
                }
                self.read_fast_state(&thread_id, value, events);
            }
            "background_tasks_changed" => {
                if let Some(tasks) = value["tasks"].as_array() {
                    let working = tasks.iter().any(|task| task["ambient"] != true);
                    if self.background_work != working {
                        self.background_work = working;
                        self.background_work_changed_at = Some(std::time::Instant::now());
                    }
                }
            }
            "compact_boundary" if value["parent_tool_use_id"].is_null() => {
                self.forget_context_request();
                events.push(HarnessEvent::Compaction {
                    status: crate::harness::CompactionStatus::Completed,
                    session_id,
                    id: None,
                });
            }
            "status" => {
                if value["parent_tool_use_id"].is_null()
                    && value.get("status").and_then(Value::as_str) == Some("compacting")
                {
                    events.push(HarnessEvent::Compaction {
                        status: crate::harness::CompactionStatus::InProgress,
                        session_id: session_id.clone(),
                        id: None,
                    });
                }
                if let Some(raw_mode) = value.get("permissionMode") {
                    let Some(mode) = raw_mode.as_str().and_then(from_claude_mode) else {
                        self.revoke_background_access(None);
                        return;
                    };
                    let changed = self.session_modes.get(&session_id).map(String::as_str) != Some(mode);
                    if changed {
                        self.revoke_background_access(None);
                        self.session_modes.insert(session_id, mode.to_string());
                        events.push(HarnessEvent::CatalogUpdated {
                            thread_id,
                            catalog: None,
                            current_model: None,
                            current_mode: Some(mode.to_string()),
                            effort_changed: false,
                        });
                    }
                }
            }
            "task_started" => {
                let retired_turn = self.caller.task_started(value);
                if (value["is_backgrounded"] != true
                    || value["tool_use_id"]
                        .as_str()
                        .is_some_and(|id| self.emitted_tool_ids.contains(id)))
                    && let Some(update) = self.step_work.started(value)
                {
                    self.command_update(&thread_id, update, events);
                }
                self.free_step();
                if value.get("task_type").and_then(Value::as_str).is_some_and(|task_type| {
                    !matches!(
                        task_type,
                        "local_agent" | "local_workflow" | "remote_agent" | "in_process_teammate" | "teammate"
                    )
                }) {
                    return;
                }
                let tool_use_id = value.get("tool_use_id").and_then(Value::as_str).unwrap_or("");
                let raw_task_id = value
                    .get("task_id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(tool_use_id);
                if raw_task_id.is_empty() {
                    return;
                }
                let Some(task_id) = self.begin_subagent_run(
                    &thread_id,
                    raw_task_id,
                    tool_use_id,
                    value["run_id"].as_str(),
                    retired_turn,
                    events,
                ) else {
                    return;
                };
                let launch = self.pending_subagent_launches.remove(tool_use_id);
                let workflow = value["task_type"] == "local_workflow";
                if workflow {
                    let resume = launch.as_ref().and_then(|launch| launch.resume.clone());
                    self.workflows.insert(task_id.clone(), workflow::Workflow::new(resume));
                } else if let Some(owner) = self.task_to_thread.get_mut(&task_id) {
                    owner.stop = value["task_type"] == "local_agent"
                        && value["task_id"] == raw_task_id
                        && value.get("session_id").is_none_or(|id| id == &session_id);
                }

                let desc = value
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let prompt = value
                    .get("prompt")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .or_else(|| launch.as_ref().and_then(|l| l.prompt.clone()));
                let prompt = prompt.filter(|_| !workflow);
                let title = workflow
                    .then(|| usable_task_title(value["workflow_name"].as_str()))
                    .flatten()
                    .or_else(|| usable_task_title(desc.as_deref()))
                    .or_else(|| usable_task_title(launch.as_ref().and_then(|l| l.title.as_deref())))
                    .or_else(|| usable_task_title(prompt.as_deref().and_then(|p| p.lines().next())))
                    .unwrap_or_else(|| "Subagent".to_string());
                self.task_titles.insert(task_id.clone(), title.clone());

                events.push(HarnessEvent::SubagentUpdated {
                    thread_id: thread_id.clone(),
                    harness_subagent_id: task_id.clone(),
                    title: Some(title.clone()),
                    state: Some("working".to_string()),
                    error: None,
                    launch: None,
                });

                if let Some(prompt_text) = prompt {
                    events.push(HarnessEvent::SubagentMessage {
                        thread_id,
                        harness_subagent_id: task_id,
                        title: Some(title),
                        role: "prompt".to_string(),
                        text: prompt_text,
                        begins: true,
                    });
                }

                if !tool_use_id.is_empty()
                    && let Some(buffered) = self.buffered_child_messages.remove(tool_use_id)
                {
                    for msg in buffered {
                        self.handle_message(msg, events);
                    }
                }
            }
            "task_progress" | "task_updated" => {
                if subtype == "task_updated" {
                    self.caller.task_updated(value);
                }
                if let Some(update) = self.step_work.updated(value) {
                    self.command_update(&thread_id, update, events);
                }
                let Some(task_id) = self.current_subagent_run(value) else {
                    return;
                };
                if let Some(mut workflow) = self.workflows.remove(&task_id) {
                    if value["session_id"] == session_id
                        && value["task_id"].is_string()
                        && value["tool_use_id"].is_string()
                    {
                        workflow.progress(self, &task_id, value, events);
                    }
                    self.workflows.insert(task_id, workflow);
                    self.check_reader_permissions(events);
                    return;
                }
                let new_title = value
                    .get("patch")
                    .and_then(|p| p.get("description"))
                    .or_else(|| value.get("description"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                if let Some(t) = new_title.as_deref().and_then(|title| usable_task_title(Some(title)))
                    && self.task_titles.get(&task_id) != Some(&t)
                {
                    self.task_titles.insert(task_id.clone(), t.clone());
                    events.push(HarnessEvent::SubagentUpdated {
                        thread_id,
                        harness_subagent_id: task_id,
                        title: Some(t),
                        state: None,
                        error: None,
                        launch: None,
                    });
                }
            }
            "task_notification" => {
                self.caller.task_notification(value, self.step_work.finished(value));
                if let Some(update) = self.step_work.ended(value) {
                    self.command_update(&thread_id, update, events);
                }
                let Some(task_id) = self.current_subagent_run(value) else {
                    return;
                };
                let Some(owner) = self.task_to_thread.get_mut(&task_id) else {
                    return;
                };
                self.caller.retire_subagent(&task_id);
                let raw_status = value.get("status").and_then(Value::as_str).unwrap_or("completed");
                let state = if owner.state == RunState::Stopping || raw_status == "stopped" {
                    "stopped"
                } else if raw_status == "failed" {
                    "failed"
                } else {
                    "done"
                };
                owner.state = RunState::Ended;
                let summary = value
                    .get("summary")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| self.redact_for_thread(Some(&thread_id), s));
                let error = (state == "failed").then_some(summary).flatten();
                let update = HarnessEvent::SubagentUpdated {
                    thread_id,
                    harness_subagent_id: task_id.clone(),
                    title: None,
                    state: Some(state.to_string()),
                    error,
                    launch: None,
                };
                if let Some(workflow) = self.workflows.get_mut(&task_id) {
                    workflow.finish(update);
                } else {
                    events.push(update);
                }
            }
            _ => {}
        }
    }

    fn handle_command_lifecycle(&mut self, value: &Value, events: &mut Vec<HarnessEvent>) {
        if !caller::main_event(value) {
            self.caller.end();
        }
        let Some(cmd_uuid) = value.get("command_uuid").and_then(Value::as_str) else {
            if value["state"] == "started" {
                self.caller.end();
            }
            return;
        };
        let Some(state) = value.get("state").and_then(Value::as_str) else {
            return;
        };
        match state {
            "started" => {
                if self.prompt_uuid.as_deref() == Some(cmd_uuid) {
                    if self.pending_prompt.behind_report.is_some() {
                        let outcome = if self.stop_requested {
                            TurnOutcome::Stopped
                        } else {
                            TurnOutcome::Done
                        };
                        if let Some(thread_id) = self.active_thread_id() {
                            events.push(HarnessEvent::OwnTurnFinished {
                                thread_id: thread_id.into(),
                                outcome,
                            });
                        }
                        self.resume_pending_prompt();
                    }
                    if self.own_turn != OwnTurn::None {
                        self.reset_main_stream();
                    }
                    if !self.prompt_taken
                        && let Some((turn, thread_id)) = &self.active_turn
                    {
                        events.push(HarnessEvent::PromptAccepted {
                            thread_id: thread_id.clone(),
                            turn: *turn,
                        });
                    }
                    self.prompt_taken = true;
                    self.own_turn = OwnTurn::None;
                    if let Some(request) = self.pending_prompt.request.take() {
                        self.caller.begin_background_request(request);
                    }
                    if self.pending_prompt.stopping {
                        self.stop_requested = true;
                        self.interrupt(true);
                    }
                }
                let pending = self.matching_steer(value, cmd_uuid);
                self.caller
                    .started(cmd_uuid, value["session_id"].as_str(), pending.is_some());
                if let Some(pos) = pending {
                    self.accept_steer(pos, events);
                }
            }
            "cancelled" | "discarded" | "refused" => {
                let reason = ["reason", "error", "message"]
                    .iter()
                    .find_map(|key| value[*key].as_str())
                    .map(str::trim)
                    .filter(|reason| !reason.is_empty());
                self.prompt_not_taken(cmd_uuid, reason, events);
                if let Some(pos) = self.matching_steer(value, cmd_uuid) {
                    let steer = self.pending_steers.remove(pos);
                    let tid = self.active_thread_id().map(str::to_string);
                    let clean = self.redact_for_thread(
                        tid.as_deref(),
                        reason.unwrap_or("The harness could not take that steer."),
                    );
                    events.push(HarnessEvent::SteerAnswered {
                        steer: steer.steer_id,
                        taken: Err(clean),
                    });
                    self.flush_deferred_turn_finish(events);
                }
            }
            _ => {}
        }
    }

    pub(super) fn stop_deferred_prompt(&mut self, turn: Option<u64>) {
        if let Some((id, _, outcome)) = &mut self.deferred_turn_finish
            && turn.is_none_or(|turn| turn == *id)
        {
            *outcome = TurnOutcome::Stopped;
        }
    }

    pub(super) fn main_session_id(&self) -> Option<&str> {
        let thread = self
            .deferred_turn_finish
            .as_ref()
            .map(|(_, thread, _)| thread.as_str())
            .or_else(|| self.active_thread_id())?;
        self.thread_to_session.get(thread).map(String::as_str)
    }

    fn accepts_late_steer_frame(&self, kind: &str, value: &Value) -> bool {
        if let Some(late) = &self.pending_prompt.late_steers
            && kind == "result"
        {
            return self.matches_steer_session(value)
                && command_ids(value).is_some_and(|ids| ids.iter().all(|id| late.commands.contains(*id)));
        }
        if (self.pending_prompt.late_steers.is_some() || self.deferred_turn_finish.is_some())
            && matches!(kind, "stream_event" | "assistant")
            && value["parent_tool_use_id"].is_null()
            && value.get("session_id").is_some()
        {
            return self.matches_steer_session(value);
        }
        true
    }

    fn reset_steer_session(&mut self, value: &Value, events: &mut Vec<HarnessEvent>) {
        if (self.pending_prompt.late_steers.is_none() && self.deferred_turn_finish.is_none())
            || !self.matches_steer_session(value)
        {
            return;
        }
        let Some(ids) = command_ids(value) else {
            return;
        };
        let [command] = ids.as_slice() else {
            return;
        };
        if value["new_conversation_id"]
            .as_str()
            .is_none_or(|id| id.trim().is_empty())
        {
            return;
        }
        if let Some(pos) = self.pending_steers.iter().position(|steer| steer.uuid == *command) {
            self.accept_steer(pos, events);
        }
        if let Some(late) = &mut self.pending_prompt.late_steers
            && late.commands.contains(*command)
        {
            late.stream = SteerStream::AwaitingInit((*command).to_owned());
        }
    }

    fn accept_steer_init(&mut self, value: &Value, events: &mut Vec<HarnessEvent>) -> bool {
        let late = self.pending_prompt.late_steers.as_ref();
        if late.is_none() && self.deferred_turn_finish.is_none() {
            return true;
        }
        let Some(ids) = command_ids(value) else {
            return false;
        };
        if !caller::main_steer(value) {
            return false;
        }
        if let Some(SteerStream::AwaitingInit(command)) = late.map(|late| &late.stream) {
            let Some(session) = value["session_id"].as_str().filter(|id| !id.trim().is_empty()) else {
                return false;
            };
            if ids.as_slice() != [command.as_str()]
                || Some(session) == self.steer_session()
                || Some(session) == self.main_session_id()
            {
                return false;
            }
        } else if !self.matches_steer_session(value) {
            return ids.is_empty() && value.get("session_id").is_none();
        }
        if !ids.iter().all(|id| {
            late.is_some_and(|late| late.commands.contains(*id))
                || self.pending_steers.iter().any(|steer| steer.uuid == *id)
        }) {
            return false;
        }
        for id in &ids {
            if let Some(pos) = self.pending_steers.iter().position(|steer| steer.uuid == *id) {
                self.accept_steer(pos, events);
            }
        }
        if !ids.is_empty()
            && let Some(late) = &mut self.pending_prompt.late_steers
        {
            late.stream = SteerStream::Main;
        }
        true
    }

    fn steer_session(&self) -> Option<&str> {
        self.main_stream_session.as_deref().or_else(|| self.main_session_id())
    }

    fn matches_steer_session(&self, value: &Value) -> bool {
        let Some(session) = self.steer_session() else {
            return false;
        };
        if value["type"] == "command_lifecycle"
            && value.get("session_id").is_none()
            && matches!(value["state"].as_str(), Some("cancelled" | "discarded" | "refused"))
        {
            return caller::main_steer(value);
        }
        let joined_result = match self.pending_prompt.late_steers.as_ref().map(|late| &late.stream) {
            Some(SteerStream::AwaitingInit(_)) => return false,
            Some(SteerStream::JoinedCallback) => caller::callback_result(value),
            Some(SteerStream::Main) | None => false,
        };
        (caller::main_steer(value) || joined_result)
            && match value.get("session_id") {
                Some(id) => id == session,
                None => value["type"] == "result",
            }
    }

    fn matching_steer(&self, value: &Value, uuid: &str) -> Option<usize> {
        let pos = self.pending_steers.iter().position(|steer| steer.uuid == uuid)?;
        self.matches_steer_session(value).then_some(pos)
    }

    fn accept_steer(&mut self, pos: usize, events: &mut Vec<HarnessEvent>) {
        let steer = self.pending_steers.remove(pos);
        events.push(HarnessEvent::SteerAnswered {
            steer: steer.steer_id,
            taken: Ok(()),
        });
        if let Some(late) = &mut self.pending_prompt.late_steers {
            late.commands.insert(steer.uuid);
        } else if self.active_turn.is_none()
            && matches!(self.own_turn, OwnTurn::None | OwnTurn::Unattributed)
            && let Some((turn, thread, outcome)) = self.deferred_turn_finish.take()
        {
            let stopped = outcome == TurnOutcome::Stopped;
            let stream = if self.own_turn == OwnTurn::Unattributed {
                SteerStream::JoinedCallback
            } else {
                SteerStream::Main
            };
            self.own_turn = OwnTurn::None;
            self.active_turn = Some((turn, thread));
            self.prompt_uuid = Some(steer.uuid.clone());
            self.prompt_taken = true;
            self.pending_prompt = PendingPrompt {
                late_steers: Some(LateSteers {
                    prior: outcome,
                    commands: HashSet::from([steer.uuid]),
                    stream,
                }),
                ..Default::default()
            };
            self.suggestion_source = None;
            if stopped {
                self.stop_main_run(false);
            }
        }
        self.flush_deferred_turn_finish(events);
    }

    pub(super) fn flush_deferred_turn_finish(&mut self, events: &mut Vec<HarnessEvent>) {
        if self.pending_steers.is_empty()
            && let Some((turn, thread_id, outcome)) = self.deferred_turn_finish.take()
        {
            events.push(HarnessEvent::PromptFinished {
                thread_id,
                turn,
                outcome,
            });
            self.begin_own_turn(events);
        }
    }

    pub(super) fn revoke_background_access(&mut self, turn: Option<u64>) {
        self.pending_prompt
            .request
            .take_if(|request| turn.is_none_or(|turn| turn == request.turn));
        self.caller.revoke_background_request(turn);
    }

    pub(super) fn stop_main_run(&mut self, whole_thread: bool) {
        if self.active_turn.is_none()
            && !matches!(
                self.own_turn,
                OwnTurn::Starting | OwnTurn::Unattributed | OwnTurn::Working
            )
        {
            return;
        }
        self.stop_requested = true;
        if !self.prompt_taken
            && (self.active_turn.is_some() || whole_thread && self.pending_prompt.behind_report.is_some())
        {
            self.pending_prompt.stopping = true;
        }
        self.interrupt(whole_thread || self.pending_prompt.behind_report.is_none());
        if let Some((active, _)) = self.active_turn {
            for control in self.pending_controls.values_mut() {
                if let PendingControl::MoveToBackground { turn, stop, .. } = control
                    && *turn == Some(active)
                {
                    *stop = true;
                }
            }
        }
    }

    pub(super) fn withdraw_prompt(&mut self) {
        if self.pending_prompt.cancel_sent {
            return;
        }
        self.pending_prompt.stopping = true;
        self.pending_prompt.request = None;
        if self.pending_prompt.behind_report.is_none() {
            self.stop_requested = true;
        }
        if let (Some(transport), Some(uuid)) = (&mut self.transport, &self.prompt_uuid) {
            self.pending_prompt.cancel_sent = true;
            let req_id = transport.next_request_id();
            transport.send_json(&cancel_async_message_request(&req_id, uuid));
            self.pending_controls
                .insert(req_id, PendingControl::CancelPrompt { uuid: uuid.clone() });
        }
    }

    fn resume_pending_prompt(&mut self) {
        if let Some(prompt) = self.pending_prompt.behind_report.take() {
            self.active_turn = Some(prompt);
            self.stop_requested = self.pending_prompt.stopping;
            self.api_failure = failure::ApiFailure::default();
            if let Some(uuid) = self.prompt_uuid.as_deref() {
                self.caller.begin(uuid);
            }
        }
    }

    fn interrupt(&mut self, cancel_queued: bool) {
        self.caller.interrupt();
        let Some(transport) = self.transport.as_mut() else {
            return;
        };
        let req_id = transport.next_request_id();
        transport.send_json(&interrupt_request(&req_id, cancel_queued));
        let prompt = self.prompt_uuid.clone().filter(|_| !self.prompt_taken);
        self.pending_controls
            .insert(req_id, PendingControl::Interrupt { cancel_queued, prompt });
    }

    pub(super) fn stop_task(&mut self, task_id: &str) {
        self.send_task_stop(task_id, None);
    }

    pub(super) fn send_task_stop(&mut self, task_id: &str, session: Option<String>) {
        self.caller.stop_task(task_id);
        let Some(transport) = self.transport.as_mut() else {
            return;
        };
        let req_id = transport.next_request_id();
        transport.send_json(&stop_task_request(&req_id, task_id));
        self.pending_controls.insert(req_id, PendingControl::StopTask(session));
    }

    pub(super) fn stop_moved_tasks(&mut self, only: Option<&str>) {
        for control in self.pending_controls.values_mut() {
            if let PendingControl::MoveToBackground { call_id, stop, .. } = control
                && only.is_none_or(|id| id == call_id)
            {
                *stop = true;
            }
        }
        for task_id in self.step_work.take_to_stop(only) {
            self.stop_task(&task_id);
        }
    }

    pub(super) fn free_step(&mut self) {
        let waits = self.pending_steers.iter().any(|s| s.hurried && !s.cancel_sent)
            || (self.prompt_hurried && !self.prompt_taken && self.active_turn.is_some());
        if !waits || self.stop_requested || self.limited.is_some() {
            return;
        }
        let Some(transport) = self.transport.as_mut() else {
            return;
        };
        for (call_id, task_id) in self.step_work.take_waited_on() {
            let req_id = transport.next_request_id();
            transport.send_json(&background_task_request(&req_id, &call_id));
            self.pending_controls.insert(
                req_id,
                PendingControl::MoveToBackground {
                    call_id,
                    task_id,
                    turn: self.active_turn.as_ref().map(|(turn, _)| *turn),
                    stop: false,
                },
            );
        }
    }

    fn command_update(&self, thread_id: &str, update: background::CommandUpdate, events: &mut Vec<HarnessEvent>) {
        let background::CommandUpdate { call_id, state, detail } = update;
        if !self.emitted_tool_ids.contains(&call_id) {
            return;
        }
        let detail = self.redact_for_thread(Some(thread_id), &detail);
        let state = Some(state.into());
        events.push(if let Some(owner) = self.tool_owner_subagent.get(&call_id) {
            HarnessEvent::SubagentAct {
                thread_id: thread_id.to_owned(),
                harness_subagent_id: owner.clone(),
                subagent_title: None,
                harness_call_id: call_id,
                kind: None,
                title: None,
                state,
                detail: Some(detail),
            }
        } else {
            HarnessEvent::Act {
                thread_id: thread_id.to_owned(),
                harness_call_id: call_id,
                is_new: false,
                kind: None,
                title: None,
                state,
                detail: Some(detail),
            }
        });
    }

    pub(super) fn send_cancel_for_pending_steers(&mut self) {
        let mut to_cancel = Vec::new();
        for steer in &mut self.pending_steers {
            if !steer.cancel_sent {
                steer.cancel_sent = true;
                to_cancel.push((steer.steer_id, steer.uuid.clone()));
            }
        }
        for (steer_id, uuid) in to_cancel {
            if let Some(transport) = self.transport.as_mut() {
                let req_id = transport.next_request_id();
                transport.send_json(&cancel_async_message_request(&req_id, &uuid));
                self.pending_controls
                    .insert(req_id, PendingControl::CancelAsyncMessage { steer_id, uuid });
            }
        }
    }

    fn matches_pending_prompt(&self, value: &Value) -> bool {
        let Some(command) = self.prompt_uuid.as_deref() else {
            return true;
        };
        command_ids(value).is_some_and(|ids| match ids.as_slice() {
            [] => !self.own_turn.starting(),
            [id] => *id == command,
            _ => false,
        })
    }

    pub(super) fn take_stop_or_failure(&mut self) -> Option<TurnOutcome> {
        let prior = self.pending_prompt.late_steers.take().map(|late| late.prior);
        if std::mem::take(&mut self.stop_requested) {
            Some(TurnOutcome::Stopped)
        } else {
            prior.filter(|outcome| *outcome != TurnOutcome::Done)
        }
    }

    fn handle_result_message(&mut self, value: &Value, events: &mut Vec<HarnessEvent>) {
        self.step_work.step_ended();
        self.reset_main_stream();
        let ends_own_turn = value["origin"]["kind"] == "task-notification"
            || matches!(self.own_turn, OwnTurn::Working | OwnTurn::Abandoned(_));
        if self.active_turn.is_some() && !self.prompt_taken && (ends_own_turn || !self.matches_pending_prompt(value)) {
            self.own_turn = OwnTurn::None;
            return;
        }
        let own_turn = std::mem::take(&mut self.own_turn);
        let (turn, thread_id) = match self.active_turn.take() {
            Some((turn, thread_id)) => (Some(turn), thread_id),
            None => match self.active_thread_id() {
                Some(thread_id) if own_turn == OwnTurn::Working => (None, thread_id.to_string()),
                _ => {
                    self.send_cancel_for_pending_steers();
                    return;
                }
            },
        };
        self.read_fast_state(&thread_id, value, events);
        if let Some(session_id) = self.thread_to_session.get(&thread_id)
            && value["session_id"].as_str().is_none_or(|id| id == session_id)
            && value["parent_tool_use_id"].is_null()
            && let Some(usage) = result_usage(value)
        {
            events.push(HarnessEvent::Usage {
                session_id: session_id.clone(),
                usage,
            });
        }
        if self.pending_prompt.behind_report.is_none() && self.switches.take_said_command() {
            let read = self.switches.ask_ultracode();
            self.read_settings(PendingControl::ReadSwitches {
                thread_id: thread_id.clone(),
                read,
                typed: true,
            });
        }
        self.caller.result(value);

        let is_error = value.get("is_error").and_then(Value::as_bool).unwrap_or(false);
        let subtype = value.get("subtype").and_then(Value::as_str).unwrap_or("success");

        let outcome = if let Some(outcome) = self.take_stop_or_failure() {
            outcome
        } else if is_error || subtype != "success" {
            let detail = failure::result_error(value);
            let raw_msg = if detail.is_empty() {
                "Claude Code did not finish the turn."
            } else {
                &detail
            };
            let message = self.redact_for_thread(Some(&thread_id), raw_msg);
            TurnOutcome::Failed(self.api_failure.end(value, message, jiff::Timestamp::now().as_second()))
        } else {
            TurnOutcome::Done
        };
        if !matches!(outcome, TurnOutcome::Failed(_)) {
            self.api_failure = failure::ApiFailure::default();
        }
        if matches!(outcome, TurnOutcome::Done) {
            if let Some(turn) = turn
                && self.options.prompt_suggestions
            {
                self.suggestion_source = self.thread_to_session.get(&thread_id).map(|sid| (turn, sid.clone()));
            }
            self.read_context(&thread_id);
        }
        let Some(turn) = turn else {
            events.push(HarnessEvent::OwnTurnFinished { thread_id, outcome });
            self.resume_pending_prompt();
            return;
        };
        self.finish_prompt(turn, thread_id, outcome, events);
    }

    fn finish_prompt(&mut self, turn: u64, thread_id: String, outcome: TurnOutcome, events: &mut Vec<HarnessEvent>) {
        self.deferred_turn_finish = Some((turn, thread_id, outcome));
        self.send_cancel_for_pending_steers();
        self.flush_deferred_turn_finish(events);
    }

    /// Ends the turn of a message Claude Code let go before it began it. No
    /// `result` answers such a message.
    fn prompt_not_taken(&mut self, uuid: &str, reason: Option<&str>, events: &mut Vec<HarnessEvent>) {
        if self.prompt_taken || self.prompt_uuid.as_deref() != Some(uuid) {
            return;
        }
        if let Some((turn, thread_id)) = self.pending_prompt.behind_report.take() {
            let outcome = if self.pending_prompt.stopping {
                TurnOutcome::Stopped
            } else {
                let reason = reason.unwrap_or("Claude Code did not take the message.");
                TurnOutcome::Failed(
                    crate::harness::Failure::from(self.redact_for_thread(Some(&thread_id), reason)).refused_prompt(),
                )
            };
            self.pending_prompt = PendingPrompt::default();
            self.prompt_uuid = None;
            events.push(HarnessEvent::PromptFinished {
                turn,
                thread_id,
                outcome,
            });
            return;
        }
        let Some((turn, thread_id)) = self.active_turn.take() else {
            return;
        };
        self.pending_prompt = PendingPrompt::default();
        self.prompt_uuid = None;
        if !self.caller.submitted_report() {
            self.caller.end();
        }
        if self.stop_requested || self.api_failure.gave_up() {
            self.drop_own_turn();
        } else if self.own_turn == OwnTurn::Working {
            self.own_turn = OwnTurn::Starting;
        }
        let outcome = if self.stop_requested {
            self.api_failure = failure::ApiFailure::default();
            TurnOutcome::Stopped
        } else {
            let reason = reason.unwrap_or("Claude Code did not take the message.");
            let message = self.redact_for_thread(Some(&thread_id), reason);
            TurnOutcome::Failed(
                self.api_failure
                    .end(&Value::Null, message, jiff::Timestamp::now().as_second())
                    .refused_prompt(),
            )
        };
        self.finish_prompt(turn, thread_id, outcome, events);
    }

    pub(super) fn main_session_works(&self) -> bool {
        match self.own_turn {
            OwnTurn::Working => true,
            OwnTurn::Abandoned(_) => false,
            OwnTurn::None | OwnTurn::Starting | OwnTurn::Unattributed => self.active_turn.is_some(),
        }
    }

    fn main_session_heard(&self) -> bool {
        self.main_session_works() || (self.deferred_turn_finish.is_some() && self.own_turn.starting())
    }

    fn begin_own_turn(&mut self, events: &mut Vec<HarnessEvent>) {
        if !self.own_turn.starting() || self.active_turn.is_some() || self.deferred_turn_finish.is_some() {
            return;
        }
        let Some(thread_id) = self.active_thread_id().map(str::to_string) else {
            return;
        };
        self.own_turn = OwnTurn::Working;
        self.stop_requested = false;
        self.suggestion_source = None;
        self.forget_context_request();
        self.api_failure = super::failure::ApiFailure::default();
        let (message, source) = if let Some(heading) = self.schedule.heading() {
            self.caller.scheduled();
            (heading, OwnTurnSource::Scheduled)
        } else {
            (
                String::new(),
                self.caller.report_source().unwrap_or(OwnTurnSource::Callback),
            )
        };
        events.push(HarnessEvent::OwnTurnBegan {
            thread_id,
            message,
            source,
        });
    }

    pub(super) fn drop_own_turn(&mut self) {
        if matches!(
            self.own_turn,
            OwnTurn::Starting | OwnTurn::Unattributed | OwnTurn::Working
        ) {
            self.own_turn = OwnTurn::Abandoned(std::time::Instant::now());
        }
    }

    pub(super) fn active_thread_id(&self) -> Option<&str> {
        self.options
            .thread_id
            .as_deref()
            .or_else(|| self.pending_session.as_ref().map(|s| s.thread_id.as_str()))
    }

    pub(super) fn send_json(&mut self, value: &Value) {
        if let Some(transport) = self.transport.as_mut() {
            transport.send_json(value);
        }
    }

    pub(super) fn reset_thread_ephemeral(&mut self) {
        self.api_failure = failure::ApiFailure::default();
        self.suggestion_source = None;
        self.caller.close();
        self.active_turn = None;
        self.pending_prompt = PendingPrompt::default();
        self.prompt_uuid = None;
        self.prompt_taken = false;
        self.prompt_hurried = false;
        self.step_work = background::StepWork::default();
        self.own_turn = OwnTurn::None;
        self.background_work = false;
        self.background_work_changed_at = None;
        self.schedule = schedule::Schedule::default();
        self.deferred_turn_finish = None;
        self.stop_requested = false;
        self.main_stream_session = None;
        self.reset_main_stream();
        self.pending_steers.clear();
        self.pending_controls.clear();
        self.permissions.clear();
        self.reader_permissions.clear();
        self.emitted_tool_ids.clear();
        self.tool_titles.clear();
        self.picture_calls.clear();
        self.edit_calls.clear();
        self.pending_plan_writes.clear();
        self.pending_subagent_launches.clear();
        self.launcher_to_task.clear();
        self.task_to_thread.clear();
        self.workflows.clear();
        self.workflow_exit = None;
        self.workflow_stop = false;
        self.task_titles.clear();
        self.latest_subagents.clear();
        self.subagent_stream_saw_text.clear();
        self.tool_owner_subagent.clear();
        self.buffered_child_messages.clear();
        self.session_initialized = false;
    }
}

fn is_missing_session_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("no conversation found")
}

/// Missing `claude_code_version` is tolerated here because
/// `probe_program_version` already enforces `--version` before launch.
fn check_claude_version(body: &Value) -> Option<String> {
    let raw = body.get("claude_code_version").and_then(Value::as_str)?;
    let parsed = crate::version::parse_semver(raw)?;
    (parsed < MIN_CLAUDE_CODE_VERSION).then(|| {
        format!(
            "Version {raw} is older than Lever supports (requires {}.{}.{} or newer).",
            MIN_CLAUDE_CODE_VERSION.0, MIN_CLAUDE_CODE_VERSION.1, MIN_CLAUDE_CODE_VERSION.2
        )
    })
}
