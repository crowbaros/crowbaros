//! Decomposed JSON-RPC response handlers for [`AcpHarness`].

use super::discovery::{MAX_LIST_PAGES, session_info_to_external};
use super::format::{ModeSelector, extract_effort, extract_model_catalog, extract_modes, model_option};
use super::history::HistoryBuilder;
use super::{AcpHarness, PendingRpc};
use crate::format::redact_ids;
use crate::harness::{EffortTarget, FULL_ACCESS, Failure, HarnessEvent, ModelCatalog, TurnOutcome};
use agent_client_protocol_schema::ProtocolVersion;
use agent_client_protocol_schema::v1::{
    AGENT_METHOD_NAMES, CloseSessionRequest, Error as AcpError, ErrorCode, InitializeResponse, ListSessionsRequest,
    ListSessionsResponse, LoadSessionResponse, NewSessionResponse, PromptResponse, SessionConfigId,
    SessionConfigOption, SessionId, SetSessionConfigOptionRequest, SetSessionConfigOptionResponse, StopReason,
};
use serde::Deserialize;
use serde_json::Value;

fn prompt_stop(value: &Value) -> Option<StopReason> {
    if !value["error"].is_null() {
        return None;
    }
    PromptResponse::deserialize(&value["result"])
        .ok()
        .map(|response| response.stop_reason)
}

fn prompt_steer_result(steer: u64, stop: Option<StopReason>) -> HarnessEvent {
    if stop == Some(StopReason::EndTurn) {
        HarnessEvent::SteerAnswered { steer, taken: Ok(()) }
    } else {
        HarnessEvent::SteerUncertain { steer }
    }
}

impl AcpHarness {
    pub(super) fn handle_response(&mut self, value: Value, events: &mut Vec<HarnessEvent>) {
        let Some(id) = value.get("id").and_then(Value::as_i64) else {
            return;
        };
        let Some(mut pending) = self.pending.remove(&id) else {
            if let Some(steer) = self.pending.values_mut().find_map(|rpc| match rpc {
                PendingRpc::Prompt { steer, .. } if steer.as_ref().is_some_and(|s| s.previous == id) => steer.take(),
                _ => None,
            }) {
                let stop = if self.transport.process.wants_write() {
                    None
                } else {
                    prompt_stop(&value)
                };
                events.push(prompt_steer_result(steer.number, stop));
            }
            return;
        };

        if let PendingRpc::Prompt { steer, .. } = &mut pending
            && let Some(steer) = steer.take()
        {
            let stop = prompt_stop(&value);
            events.push(prompt_steer_result(steer.number, stop));
            if stop.is_none() {
                self.pending.insert(steer.previous, pending);
                return;
            }
        }
        if let PendingRpc::Prompt { question_calls, .. } = &pending {
            for handle in question_calls.values().filter_map(|call| call.handle) {
                self.withdraw_permission(handle, events);
            }
        }
        if let PendingRpc::Prompt {
            thread_id,
            workers,
            prompt_calls,
            ..
        } = &mut pending
        {
            let stopped = prompt_calls.stopping
                || prompt_stop(&value) == Some(StopReason::Cancelled)
                || AcpError::deserialize(&value["error"]).is_ok_and(|error| error.code == ErrorCode::RequestCancelled);
            if stopped {
                self.stop_worker_calls(thread_id, &prompt_calls.worker_statuses, workers.as_deref(), events);
            }
            if let Some(workers) = workers {
                for handle in workers.requests.drain(..) {
                    self.withdraw_permission(handle, events);
                }
                if !stopped && workers.read_reports() {
                    self.pending.insert(id, pending);
                    self.transport.inbox.push_front(value);
                    return;
                }
                self.finish_workers(thread_id, workers, stopped, events);
            }
        }
        if let PendingRpc::SetModel { session_id, .. }
        | PendingRpc::SetMode { session_id, .. }
        | PendingRpc::SetEffort { session_id, .. } = &pending
        {
            self.invalidate_mode(session_id);
        }

        // A result that carries `"error": null` beside it is still a result.
        if let Some(err_val) = value.get("error").filter(|v| !v.is_null()) {
            self.handle_error_response(pending, err_val, events);
            return;
        }

        let result = value.get("result").cloned().unwrap_or(Value::Null);
        match pending {
            PendingRpc::DeleteSession { thread_id, session_id } => {
                self.retired_root_to_thread.remove(&session_id);
                events.push(HarnessEvent::SessionDeleted {
                    thread_id,
                    result: Ok(()),
                });
            }
            PendingRpc::Initialize => self.on_initialize_result(result, events),
            PendingRpc::CheckLimited { thread_id, turn, step } => {
                if !self.session_modes.limited.as_mut().is_some_and(|limited| {
                    limited
                        .advance(turn, step, result, &mut self.transport, &mut self.pending)
                        .is_some()
                }) {
                    events.push(super::review::failed(&thread_id, turn));
                }
            }
            PendingRpc::ResumeLimited {
                thread_id,
                turn,
                session_id,
            } => self.limited_resumed(thread_id, turn, session_id, result, events),
            PendingRpc::ProbeModels { cwd } => self.on_probe_models_result(cwd, result, events),
            PendingRpc::CloseProbe => {}
            PendingRpc::NewSession {
                thread_id,
                turn,
                afresh,
                epoch,
            } => self.on_new_session_result(thread_id, turn, afresh, epoch, result, events),
            PendingRpc::LoadSession(ctx) => self.on_load_session_result(ctx, result, events),
            PendingRpc::LoadHistory {
                thread_id,
                session_id,
                commands,
            } => {
                self.on_load_history_result(thread_id, session_id, commands, result, events);
            }
            PendingRpc::ListSessions { page, prev_cursor } => {
                self.on_list_sessions_result(page, prev_cursor, result, events);
            }
            PendingRpc::SetModel {
                thread_id,
                turn,
                session_id,
                model,
            } => self.on_set_model_result(thread_id, turn, session_id, model, result, events),
            PendingRpc::SetMode {
                thread_id,
                turn,
                session_id,
                mode,
            } => self.on_set_mode_result(thread_id, turn, session_id, mode, result, events),
            PendingRpc::SetEffort {
                thread_id,
                turn,
                session_id,
                effort,
            } => self.on_set_effort_result(thread_id, turn, session_id, effort, result, events),
            PendingRpc::ProbeEffortSession { target } => self.on_probe_effort_session_result(target, result, events),
            PendingRpc::ProbeEffortModel { target, session_id } => {
                self.on_probe_effort_model_result(target, session_id, result, events);
            }
            PendingRpc::Steer { steer, .. } => {
                events.push(HarnessEvent::SteerAnswered {
                    steer,
                    taken: self.dialect.parse_steer_response(&result),
                });
            }
            PendingRpc::Prompt {
                thread_id,
                session_id,
                turn,
                prompt_calls,
                ..
            } => self.on_prompt_result(thread_id, session_id, turn, result, prompt_calls, events),
        }
    }

    fn handle_error_response(&mut self, pending: PendingRpc, err_val: &Value, events: &mut Vec<HarnessEvent>) {
        let error = serde_json::from_value::<AcpError>(err_val.clone()).ok();
        let cancelled = error.as_ref().is_some_and(|e| e.code == ErrorCode::RequestCancelled);
        let raw_msg = match error {
            Some(error) => match &pending {
                PendingRpc::NewSession { .. }
                | PendingRpc::ProbeModels { .. }
                | PendingRpc::ProbeEffortSession { .. } => self.dialect.new_session_error_message(error),
                _ => error.message,
            },
            None => "The harness reported an error.".to_string(),
        };
        let no_models = self.dialect.is_no_models_error(err_val, &raw_msg);
        let failure = |message: String| Failure {
            resets_at: self.dialect.usage_reset_at(err_val, std::time::SystemTime::now()),
            ..Failure::new(message, self.dialect.failure_cause(err_val))
        };

        match pending {
            PendingRpc::DeleteSession { thread_id, .. } => {
                let message = self.redact_for_thread(Some(&thread_id), &raw_msg);
                events.push(HarnessEvent::SessionDeleted {
                    thread_id,
                    result: Err(message),
                });
            }
            PendingRpc::CheckLimited { thread_id, turn, .. } | PendingRpc::ResumeLimited { thread_id, turn, .. } => {
                events.push(super::review::rejected(
                    &thread_id,
                    turn,
                    self.dialect.failure_cause(err_val),
                ));
            }
            PendingRpc::Initialize => events.push(HarnessEvent::InitializeFailed {
                failure: self.redact_for_thread(None, &raw_msg).into(),
            }),
            PendingRpc::ProbeModels { cwd } => {
                self.probing_models.remove(&cwd);
                let result = if no_models {
                    Ok(ModelCatalog {
                        efforts: Default::default(),
                        switches: Default::default(),
                        supported: true,
                        models: Vec::new(),
                        default_model: None,
                        modes: Vec::new(),
                        forbidden: Vec::new(),
                        access_source: None,
                        requires_mode: false,
                    })
                } else {
                    Err(self.redact_for_thread(None, &raw_msg))
                };
                events.push(HarnessEvent::ModelsProbed { cwd, result });
            }
            PendingRpc::CloseProbe => {}
            PendingRpc::NewSession {
                thread_id, turn, epoch, ..
            } => {
                if epoch == self.current_session_gen(&thread_id) {
                    let message = self.redact_for_thread(Some(&thread_id), &raw_msg);
                    events.push(HarnessEvent::SessionFailed {
                        thread_id,
                        turn,
                        failure: failure(message),
                        no_models,
                    });
                }
            }
            PendingRpc::LoadSession(ctx) => {
                self.loading_sessions.remove(&ctx.session_id);
                if ctx.epoch == self.current_session_gen(&ctx.thread_id) {
                    self.request_new_session(&ctx.thread_id, ctx.turn, &ctx.cwd, true, &ctx.mcp_servers, ctx.epoch);
                }
            }
            PendingRpc::LoadHistory {
                thread_id, session_id, ..
            } => {
                self.history_loads.remove(&session_id);
                // Redact `session_id` explicitly since an un-imported history load is not yet bound to `thread_id`.
                let message = redact_ids(
                    &self.redact_for_thread(Some(&thread_id), &raw_msg),
                    vec![session_id.as_str()],
                );
                events.push(HarnessEvent::HistoryLoadFailed { thread_id, message });
            }
            PendingRpc::ListSessions { .. } => {
                self.listing_sessions = false;
                self.live_sessions_acc.clear();
                self.live_sessions_seen.clear();
                events.push(HarnessEvent::SessionsListed(
                    Err(self.redact_for_thread(None, &raw_msg)),
                ));
            }
            PendingRpc::SetModel { thread_id, turn, .. } => {
                let message = self.redact_for_thread(Some(&thread_id), &raw_msg);
                events.push(HarnessEvent::ModelSetFailed {
                    thread_id,
                    turn,
                    message,
                });
            }
            PendingRpc::SetMode { thread_id, turn, .. } => {
                let message = self.redact_for_thread(Some(&thread_id), &raw_msg);
                events.push(HarnessEvent::ModeSetFailed {
                    thread_id,
                    turn,
                    message,
                });
            }
            PendingRpc::SetEffort { thread_id, turn, .. } => {
                let message = self.redact_for_thread(Some(&thread_id), &raw_msg);
                events.push(HarnessEvent::EffortSetFailed {
                    thread_id,
                    turn,
                    message,
                });
            }
            PendingRpc::ProbeEffortSession { target } => {
                self.probing_efforts.remove(&target);
                events.push(HarnessEvent::EffortsProbed {
                    target,
                    result: Err(self.redact_for_thread(None, &raw_msg)),
                });
            }
            PendingRpc::ProbeEffortModel { target, session_id } => {
                self.probing_efforts.remove(&target);
                self.close_probe(SessionId::new(session_id));
                events.push(HarnessEvent::EffortsProbed {
                    target,
                    result: Err(self.redact_for_thread(None, &raw_msg)),
                });
            }
            PendingRpc::Prompt {
                thread_id,
                turn,
                prompt_calls,
                ..
            } if cancelled => {
                let outcome = match prompt_calls.cancel_reason {
                    Some(message) => TurnOutcome::Failed(*message),
                    None => TurnOutcome::Stopped,
                };
                events.push(HarnessEvent::PromptFinished {
                    thread_id,
                    turn,
                    outcome,
                });
            }
            PendingRpc::Prompt { thread_id, turn, .. } => {
                let message = self.redact_for_thread(Some(&thread_id), &raw_msg);
                events.push(HarnessEvent::PromptFinished {
                    thread_id,
                    turn,
                    outcome: TurnOutcome::Failed(failure(message)),
                });
            }
            PendingRpc::Steer { thread_id, steer } => {
                let message = self.redact_for_thread(Some(&thread_id), &raw_msg);
                events.push(HarnessEvent::SteerAnswered {
                    steer,
                    taken: Err(format!("The Agent did not take your message into its turn: {message}")),
                });
            }
        }
    }

    pub(super) fn limited_resumed(
        &mut self,
        thread_id: String,
        turn: u64,
        session_id: String,
        result: Value,
        events: &mut Vec<HarnessEvent>,
    ) {
        let Some(limited) = self.session_modes.limited.as_ref().filter(|r| r.selections(&result)) else {
            events.push(super::review::failed(&thread_id, turn));
            return;
        };
        let model = limited.target.model.clone();
        let Ok(options) = serde_json::from_value::<Vec<_>>(result["configOptions"].clone()) else {
            events.push(super::review::failed(&thread_id, turn));
            return;
        };
        if !self.bind_session(&thread_id, &session_id) {
            events.push(super::review::failed(&thread_id, turn));
            return;
        }
        self.take_effort(&session_id, &options);
        self.session_modes
            .confirmed
            .insert(session_id.clone(), crate::harness::LIMITED_ACCESS.id());
        self.session_models.insert(session_id.clone(), model.clone());
        events.push(HarnessEvent::SessionReady {
            thread_id,
            session_id,
            afresh: false,
            catalog: None,
            current_model: Some(model),
        });
    }

    fn on_initialize_result(&mut self, result: Value, events: &mut Vec<HarnessEvent>) {
        if self
            .session_modes
            .limited
            .as_ref()
            .is_some_and(|r| !r.supported(&result))
        {
            events.push(HarnessEvent::InitializeFailed {
                failure: crate::harness::task_failure::SUPPORT.into(),
            });
            return;
        }
        match serde_json::from_value::<InitializeResponse>(result) {
            Ok(resp) if resp.protocol_version == ProtocolVersion::V1 => {
                self.initialized = true;
                self.caps = super::AcpCapabilities {
                    load_session: resp.agent_capabilities.load_session,
                    list_sessions: resp.agent_capabilities.session_capabilities.list.is_some(),
                    close_session: resp.agent_capabilities.session_capabilities.close.is_some(),
                    delete_session: resp.agent_capabilities.session_capabilities.delete.is_some(),
                    prompt_images: resp.agent_capabilities.prompt_capabilities.image,
                    embedded_context: resp.agent_capabilities.prompt_capabilities.embedded_context,
                    steering: self.dialect.steering_supported(resp.meta.as_ref()),
                    prompt_steering: self.dialect.steers_with_prompt(resp.agent_info.as_ref()),
                };
                self.dialect.on_initialize(resp.agent_info.as_ref());
                events.push(HarnessEvent::Initialized);
            }
            Ok(_) => events.push(HarnessEvent::InitializeFailed {
                failure: "The harness uses an unsupported protocol version.".into(),
            }),
            Err(_) => events.push(HarnessEvent::InitializeFailed {
                failure: "The harness returned an invalid initialization response.".into(),
            }),
        }
    }

    fn on_probe_models_result(&mut self, cwd: String, result: Value, events: &mut Vec<HarnessEvent>) {
        self.probing_models.remove(&cwd);
        match serde_json::from_value::<NewSessionResponse>(result) {
            Ok(resp) => {
                let extracted = resp
                    .config_options
                    .as_deref()
                    .and_then(|opts| extract_model_catalog(opts, self.dialect.as_ref()));
                let (mut catalog, model_cid) = match extracted {
                    Some((cat, cid)) => (cat, Some(cid)),
                    None => (
                        ModelCatalog {
                            efforts: Default::default(),
                            switches: Default::default(),
                            supported: false,
                            models: Vec::new(),
                            default_model: None,
                            modes: Vec::new(),
                            forbidden: Vec::new(),
                            access_source: None,
                            requires_mode: false,
                        },
                        None,
                    ),
                };
                if let Some(selector) = resp
                    .config_options
                    .as_deref()
                    .and_then(|opts| extract_modes(opts, self.dialect.as_ref()))
                {
                    self.mode_config_id = Some(selector.config_id);
                    catalog.modes = selector.modes;
                }
                if let Some(cid) = model_cid {
                    self.model_config_id = Some(cid);
                }
                self.close_probe(resp.session_id);
                events.push(HarnessEvent::ModelsProbed {
                    cwd,
                    result: Ok(catalog),
                });
            }
            Err(_) => events.push(HarnessEvent::ModelsProbed {
                cwd,
                result: Err("The harness returned an invalid session response.".to_string()),
            }),
        }
    }

    fn on_new_session_result(
        &mut self,
        thread_id: String,
        turn: u64,
        afresh: bool,
        epoch: u64,
        result: Value,
        events: &mut Vec<HarnessEvent>,
    ) {
        if epoch != self.current_session_gen(&thread_id) {
            if let Ok(resp) = serde_json::from_value::<NewSessionResponse>(result)
                && !resp.session_id.0.is_empty()
            {
                self.close_probe(resp.session_id);
            }
            return;
        }
        match serde_json::from_value::<NewSessionResponse>(result) {
            // Reject empty session IDs because sessions must be uniquely identifiable and reloadable.
            Ok(resp) if !resp.session_id.0.is_empty() => {
                let sid = resp.session_id.0.as_ref().to_string();
                let extracted = resp
                    .config_options
                    .as_deref()
                    .and_then(|opts| extract_model_catalog(opts, self.dialect.as_ref()));
                let (mut catalog, model_cid) = match extracted {
                    Some((cat, cid)) => (Some(cat), Some(cid)),
                    None => (None, None),
                };
                let current_model = catalog.as_ref().and_then(|c| c.default_model.clone());
                if let Some(cid) = model_cid {
                    self.model_config_id = Some(cid);
                }
                if self.bind_session(&thread_id, &sid) {
                    if let Some(ref m) = current_model {
                        self.session_models.insert(sid.clone(), m.clone());
                    }
                    self.take_effort(&sid, resp.config_options.as_deref().unwrap_or(&[]));
                    let modes = self.take_modes(&sid, resp.config_options.as_deref());
                    if let (Some(cat), Some(selector)) = (catalog.as_mut(), modes.as_ref()) {
                        cat.modes.clone_from(&selector.modes);
                    }
                    events.push(HarnessEvent::SessionReady {
                        thread_id,
                        session_id: sid,
                        afresh,
                        catalog,
                        current_model,
                    });
                } else {
                    events.push(HarnessEvent::SessionFailed {
                        thread_id,
                        turn,
                        failure: "The harness gave this thread a session that another thread is using.".into(),
                        no_models: false,
                    });
                }
            }
            _ => events.push(HarnessEvent::SessionFailed {
                thread_id,
                turn,
                failure: "The harness could not start a thread.".into(),
                no_models: false,
            }),
        }
    }

    fn on_load_session_result(
        &mut self,
        ctx: super::LoadSessionContext,
        result: Value,
        events: &mut Vec<HarnessEvent>,
    ) {
        let super::LoadSessionContext {
            commands,
            thread_id,
            turn,
            session_id,
            cwd,
            mcp_servers,
            epoch,
        } = ctx;
        self.loading_sessions.remove(&session_id);
        if epoch != self.current_session_gen(&thread_id) {
            if self.caps.close_session {
                let close = CloseSessionRequest::new(SessionId::new(session_id));
                let id = self.transport.send_request(AGENT_METHOD_NAMES.session_close, &close);
                self.pending.insert(id, PendingRpc::CloseProbe);
                let _ = self.transport.process.on_writable();
            }
            return;
        }
        match serde_json::from_value::<LoadSessionResponse>(result) {
            Ok(resp) if self.bind_session(&thread_id, &session_id) => {
                let extracted = resp
                    .config_options
                    .as_deref()
                    .and_then(|opts| extract_model_catalog(opts, self.dialect.as_ref()));
                let (mut catalog, model_cid) = match extracted {
                    Some((cat, cid)) => (Some(cat), Some(cid)),
                    None => (None, None),
                };
                let current_model = catalog.as_ref().and_then(|c| c.default_model.clone());
                if let Some(cid) = model_cid {
                    self.model_config_id = Some(cid);
                }
                if let Some(ref m) = current_model {
                    self.session_models.insert(session_id.clone(), m.clone());
                }
                self.take_effort(&session_id, resp.config_options.as_deref().unwrap_or(&[]));
                let modes = self.take_modes(&session_id, resp.config_options.as_deref());
                if let (Some(cat), Some(selector)) = (catalog.as_mut(), modes.as_ref()) {
                    cat.modes.clone_from(&selector.modes);
                }
                if let Some(commands) = commands {
                    events.push(HarnessEvent::Commands {
                        thread_id: Some(thread_id.clone()),
                        commands,
                    });
                }
                events.push(HarnessEvent::SessionReady {
                    thread_id,
                    session_id,
                    afresh: false,
                    catalog,
                    current_model,
                });
            }
            _ => self.request_new_session(&thread_id, turn, &cwd, true, &mcp_servers, epoch),
        }
    }

    fn on_load_history_result(
        &mut self,
        thread_id: String,
        session_id: String,
        commands: Option<Vec<crate::harness::HarnessCommand>>,
        result: Value,
        events: &mut Vec<HarnessEvent>,
    ) {
        let builder = self.history_loads.remove(&session_id);
        match serde_json::from_value::<LoadSessionResponse>(result) {
            Ok(resp) if self.bind_session(&thread_id, &session_id) => {
                let extracted = resp
                    .config_options
                    .as_deref()
                    .and_then(|opts| extract_model_catalog(opts, self.dialect.as_ref()));
                let (mut catalog, model_cid) = match extracted {
                    Some((cat, cid)) => (Some(cat), Some(cid)),
                    None => (None, None),
                };
                let current_model = catalog.as_ref().and_then(|c| c.default_model.clone());
                if let Some(cid) = model_cid {
                    self.model_config_id = Some(cid);
                }
                if let Some(ref m) = current_model {
                    self.session_models.insert(session_id.clone(), m.clone());
                }
                self.take_effort(&session_id, resp.config_options.as_deref().unwrap_or(&[]));
                let effort = self.session_efforts.get(&session_id).map(|e| e.current.clone());
                // `session/load` reports the harness default mode rather than the session's, so keep the thread's mode.
                let modes = self.take_modes(&session_id, resp.config_options.as_deref());
                if let (Some(cat), Some(selector)) = (catalog.as_mut(), modes.as_ref()) {
                    cat.modes.clone_from(&selector.modes);
                }
                let (mut history, tool_ids, subagent_ids) = builder
                    .unwrap_or_else(HistoryBuilder::new)
                    .finish(current_model.clone(), effort);
                if !tool_ids.is_empty() {
                    self.thread_tool_ids
                        .entry(thread_id.clone())
                        .or_default()
                        .extend(tool_ids);
                }
                if !subagent_ids.is_empty() {
                    for cid in &subagent_ids {
                        let _ = self.register_child(&thread_id, cid, None);
                    }
                }
                if let Some(ref title) = history.title
                    && title.trim().is_empty()
                {
                    history.title = None;
                }
                if let Some(commands) = commands {
                    events.push(HarnessEvent::Commands {
                        thread_id: Some(thread_id.clone()),
                        commands,
                    });
                }
                events.push(HarnessEvent::HistoryLoaded {
                    thread_id,
                    history,
                    catalog,
                });
            }
            Ok(_) => events.push(HarnessEvent::HistoryLoadFailed {
                thread_id,
                message: "The session is already in use by another thread.".to_string(),
            }),
            Err(_) => events.push(HarnessEvent::HistoryLoadFailed {
                thread_id,
                message: "The harness returned an invalid session response.".to_string(),
            }),
        }
    }

    fn on_list_sessions_result(
        &mut self,
        page: usize,
        prev_cursor: Option<String>,
        result: Value,
        events: &mut Vec<HarnessEvent>,
    ) {
        match serde_json::from_value::<ListSessionsResponse>(result) {
            Ok(resp) => {
                let mut added = 0;
                for info in &resp.sessions {
                    if let Some(ext) = session_info_to_external(info)
                        && self.live_sessions_seen.insert(ext.harness_session_id.clone())
                    {
                        self.live_sessions_acc.push(ext);
                        added += 1;
                    }
                }
                let next = resp
                    .next_cursor
                    .filter(|c| !c.is_empty() && Some(c) != prev_cursor.as_ref());
                if added > 0
                    && page + 1 < MAX_LIST_PAGES
                    && let Some(cursor) = next
                {
                    let req = ListSessionsRequest::new().cursor(cursor.clone());
                    let id = self.transport.send_request(AGENT_METHOD_NAMES.session_list, &req);
                    self.pending.insert(
                        id,
                        PendingRpc::ListSessions {
                            page: page + 1,
                            prev_cursor: Some(cursor),
                        },
                    );
                    let _ = self.transport.process.on_writable();
                } else {
                    self.listing_sessions = false;
                    let sessions = std::mem::take(&mut self.live_sessions_acc);
                    self.live_sessions_seen.clear();
                    events.push(HarnessEvent::SessionsListed(Ok(sessions)));
                }
            }
            Err(_) => {
                self.listing_sessions = false;
                self.live_sessions_acc.clear();
                self.live_sessions_seen.clear();
                events.push(HarnessEvent::SessionsListed(Err(
                    "The harness returned an invalid session list response.".to_string(),
                )));
            }
        }
    }

    fn on_set_model_result(
        &mut self,
        thread_id: String,
        turn: Option<u64>,
        session_id: String,
        model: String,
        result: Value,
        events: &mut Vec<HarnessEvent>,
    ) {
        match serde_json::from_value::<SetSessionConfigOptionResponse>(result) {
            Ok(resp) => {
                let extracted = extract_model_catalog(&resp.config_options, self.dialect.as_ref());
                let (mut catalog, model_cid) = match extracted {
                    Some((cat, cid)) => (Some(cat), Some(cid)),
                    None => (None, None),
                };
                let applied = catalog.as_ref().and_then(|c| c.default_model.clone()).unwrap_or(model);
                if let Some(cid) = model_cid {
                    self.model_config_id = Some(cid);
                }
                if let (Some(cat), Some(selector)) = (
                    catalog.as_mut(),
                    self.take_modes(&session_id, Some(&resp.config_options)),
                ) {
                    cat.modes = selector.modes;
                }
                self.take_effort(&session_id, &resp.config_options);
                self.session_models.insert(session_id, applied.clone());
                events.push(HarnessEvent::ModelSet {
                    thread_id,
                    turn,
                    model: applied,
                    catalog,
                });
            }
            Err(_) => events.push(HarnessEvent::ModelSetFailed {
                thread_id,
                turn,
                message: "The harness returned an invalid configuration response.".to_string(),
            }),
        }
    }

    fn publish_config_offers(
        &mut self,
        thread_id: &str,
        options: &[SessionConfigOption],
        modes: Option<ModeSelector>,
        events: &mut Vec<HarnessEvent>,
    ) {
        let catalog = extract_model_catalog(options, self.dialect.as_ref()).map(|(mut catalog, id)| {
            self.model_config_id = Some(id);
            if let Some(selector) = modes {
                catalog.modes = selector.modes;
            }
            catalog
        });
        let effort_changed = extract_effort(options).is_some();
        if catalog.is_some() || effort_changed {
            events.push(HarnessEvent::CatalogUpdated {
                thread_id: thread_id.into(),
                catalog,
                current_model: None,
                current_mode: None,
                effort_changed,
            });
        }
    }

    fn on_set_mode_result(
        &mut self,
        thread_id: String,
        turn: Option<u64>,
        session_id: String,
        mode: String,
        result: Value,
        events: &mut Vec<HarnessEvent>,
    ) {
        match serde_json::from_value::<SetSessionConfigOptionResponse>(result) {
            Ok(resp) => {
                self.take_effort(&session_id, &resp.config_options);
                if mode == FULL_ACCESS {
                    self.session_modes.full_access.insert(session_id.clone());
                }
                let modes = self.take_modes(&session_id, Some(&resp.config_options));
                let confirmed = modes.as_ref().map_or_else(
                    || !self.dialect.requires_mode_confirmation(),
                    |selector| selector.current.as_deref() == Some(mode.as_str()),
                );
                if confirmed {
                    self.publish_config_offers(&thread_id, &resp.config_options, modes, events);
                    self.session_modes.confirmed.insert(session_id, mode);
                    events.push(HarnessEvent::ModeSet { thread_id, turn });
                } else {
                    self.invalidate_mode(&session_id);
                    self.session_modes.full_access.remove(&session_id);
                    events.push(HarnessEvent::ModeSetFailed {
                        thread_id,
                        turn,
                        message: "The harness did not take this thread's mode.".to_string(),
                    });
                }
            }
            Err(_) => events.push(HarnessEvent::ModeSetFailed {
                thread_id,
                turn,
                message: "The harness returned an invalid configuration response.".to_string(),
            }),
        }
    }

    fn on_set_effort_result(
        &mut self,
        thread_id: String,
        turn: u64,
        session_id: String,
        effort: String,
        result: Value,
        events: &mut Vec<HarnessEvent>,
    ) {
        match serde_json::from_value::<SetSessionConfigOptionResponse>(result) {
            Ok(resp) => {
                // Trust ok response for effort because OpenCode replies with the stale effort while another session runs, updating via notification.
                let modes = self.take_modes(&session_id, Some(&resp.config_options));
                let told = match extract_effort(&resp.config_options) {
                    Some((selector, cid)) => {
                        self.session_effort_config_ids.insert(session_id.clone(), cid);
                        Some(selector)
                    }
                    None => self.session_efforts.get(&session_id).cloned(),
                };
                if let Some(mut selector) = told {
                    selector.current = effort;
                    self.session_efforts.insert(session_id, selector);
                }
                self.publish_config_offers(&thread_id, &resp.config_options, modes, events);
                events.push(HarnessEvent::EffortSet { thread_id, turn });
            }
            Err(_) => events.push(HarnessEvent::EffortSetFailed {
                thread_id,
                turn,
                message: "The harness returned an invalid configuration response.".to_string(),
            }),
        }
    }

    fn on_probe_effort_session_result(&mut self, target: EffortTarget, result: Value, events: &mut Vec<HarnessEvent>) {
        match serde_json::from_value::<NewSessionResponse>(result) {
            Ok(resp) if !resp.session_id.0.is_empty() => {
                let options = resp.config_options.as_deref().unwrap_or(&[]);
                let at_model = model_option(options)
                    .and_then(|(_, select)| (select.current_value.0.as_ref() == target.model).then_some(()))
                    .is_some();
                if at_model {
                    let efforts = extract_effort(options).map_or_default(|(s, _)| s.options);
                    self.probing_efforts.remove(&target);
                    self.close_probe(resp.session_id);
                    events.push(HarnessEvent::EffortsProbed {
                        target,
                        result: Ok(efforts),
                    });
                } else {
                    let config_id = model_option(options)
                        .map(|(option, _)| option.id.0.as_ref().to_string())
                        .or_else(|| self.model_config_id.clone())
                        .unwrap_or_else(|| "model".to_string());
                    let session_id = resp.session_id.0.as_ref().to_string();
                    self.remember_probe_session(session_id.clone());
                    let req = SetSessionConfigOptionRequest::new(
                        resp.session_id,
                        SessionConfigId::new(config_id),
                        target.model.as_str(),
                    );
                    let id = self
                        .transport
                        .send_request(AGENT_METHOD_NAMES.session_set_config_option, &req);
                    self.pending
                        .insert(id, PendingRpc::ProbeEffortModel { target, session_id });
                    let _ = self.transport.process.on_writable();
                }
            }
            _ => {
                self.probing_efforts.remove(&target);
                events.push(HarnessEvent::EffortsProbed {
                    target,
                    result: Err("The harness returned an invalid session response.".to_string()),
                });
            }
        }
    }

    fn on_probe_effort_model_result(
        &mut self,
        target: EffortTarget,
        session_id: String,
        result: Value,
        events: &mut Vec<HarnessEvent>,
    ) {
        self.probing_efforts.remove(&target);
        let outcome = match serde_json::from_value::<SetSessionConfigOptionResponse>(result) {
            Ok(resp)
                if model_option(&resp.config_options)
                    .is_some_and(|(_, select)| select.current_value.0.as_ref() == target.model) =>
            {
                Ok(extract_effort(&resp.config_options).map_or_default(|(s, _)| s.options))
            }
            Ok(_) => Err("The harness did not confirm the requested Model.".into()),
            Err(_) => Err("The harness returned an invalid configuration response.".to_string()),
        };
        self.close_probe(SessionId::new(session_id));
        events.push(HarnessEvent::EffortsProbed {
            target,
            result: outcome,
        });
    }

    fn on_prompt_result(
        &mut self,
        thread_id: String,
        session_id: String,
        turn: u64,
        result: Value,
        calls: super::PromptCalls,
        events: &mut Vec<HarnessEvent>,
    ) {
        match serde_json::from_value::<PromptResponse>(result) {
            Ok(resp) => {
                if let Some(usage) = resp.usage {
                    events.push(HarnessEvent::Usage {
                        session_id,
                        usage: crowbar_protocol::lever::ActivityUsage {
                            tokens: Some(crowbar_protocol::lever::ReportedTokens::Result(usage.total_tokens)),
                            ..Default::default()
                        },
                    });
                }
                let outcome = match resp.stop_reason {
                    StopReason::EndTurn => calls
                        .notice
                        .map_or(TurnOutcome::Done, |notice| TurnOutcome::Failed(*notice)),
                    StopReason::Cancelled => match calls.cancel_reason {
                        Some(message) => TurnOutcome::Failed(*message),
                        None => TurnOutcome::Stopped,
                    },
                    StopReason::Refusal => TurnOutcome::Failed("The harness refused to continue.".into()),
                    StopReason::MaxTokens => TurnOutcome::Failed("The turn reached its token limit.".into()),
                    StopReason::MaxTurnRequests => TurnOutcome::Failed("The turn reached its request limit.".into()),
                    _ => TurnOutcome::Failed("The turn ended unexpectedly.".into()),
                };
                events.push(HarnessEvent::PromptFinished {
                    thread_id,
                    turn,
                    outcome,
                });
            }
            Err(_) => events.push(HarnessEvent::PromptFinished {
                thread_id,
                turn,
                outcome: TurnOutcome::Failed("The harness returned an invalid turn response.".into()),
            }),
        }
    }
}
