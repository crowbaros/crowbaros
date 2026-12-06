//! Peer request routing (`status`, `list`, `resume`, `watch`, `send`) and
//! decomposed turn-initiation flow.

use super::discovery::PendingSend;
use super::shares::{AttachedSharePayload, parse_send_shares};
use super::titles::refused_for_thread;
use super::turns::{TurnDispatch, Wanted, WorkingTurn};
use super::wire::{
    ACTIVITY, Broadcast, NO_MODEL_MESSAGE, RequestOutcome, THREAD_LIST_SUBSCRIPTION, default_cwd, error_outcome,
    initial_title, refusal_about, store_failed, thread_record_json, thread_summary_json, unix_now,
};
use super::{HarnessKey, Service};
use crate::channel::{Channel, DispatchResult, PeerProcess, RequestDispatcher};
use crate::fulcrum;
use crate::handoff;
use crate::log::Log;
use crate::store::NewThread;
use crate::sys;
use crate::version::LEVER_VERSION;
use crowbar_ipc::protocol::SendShare;
use serde_json::{Value, json};
use std::path::Path;

/// Computed ambient desktop context for one surface turn or steer.
#[derive(Default)]
pub(super) struct AmbientContext {
    /// Persisted / wire JSON record (`None` when unchanged or omitted).
    pub(super) record: Option<Value>,
    /// Fenced `<desktop-context>` prompt block (`None` when unchanged or omitted).
    pub(super) prompt: Option<String>,
    /// Sequenced snapshot to cache in `last_sent_desktop_context` once dispatched/taken.
    pub(super) snapshot: Option<(u64, fulcrum::DesktopContext)>,
}

/// Validated fields from a `send` request.
struct ParsedSend<'a> {
    text: &'a str,
    requested_thread: Option<&'a str>,
    requested_cwd: Option<&'a str>,
    requested_instance: Option<&'a str>,
    requested_model: Option<&'a str>,
    requested_mode: Option<&'a str>,
    requested_effort: Option<&'a str>,
    shares: Vec<SendShare>,
}

/// Resolved target thread state ready to begin a new turn.
struct SendTarget {
    thread_id: String,
    instance_id: String,
    harness_name: String,
    cwd: String,
    existing_session_id: Option<String>,
    desired_model: Option<String>,
    desired_effort: Option<String>,
    mode: String,
    new_thread: bool,
    mode_changed: bool,
    effort_changed: bool,
    needs_handoff: bool,
    woken: Option<u64>,
}

impl RequestDispatcher for Service {
    type Broadcast = Broadcast;

    fn dispatch_request(
        &mut self,
        peer_id: u64,
        channel: Channel,
        peer: Option<PeerProcess>,
        request: &Value,
        log: &mut Log,
    ) -> DispatchResult<Broadcast> {
        let outcome = self.handle_request_from(peer_id, channel.is_person, channel.is_tool, peer, request, log);
        DispatchResult {
            reply: outcome.reply,
            subscribe: outcome.subscribe,
            broadcasts: outcome.broadcasts,
        }
    }
}

impl Service {
    pub fn handle_request(
        &mut self,
        peer_id: u64,
        is_person: bool,
        is_tool: bool,
        value: &Value,
        log: &mut Log,
    ) -> RequestOutcome {
        self.handle_request_from(peer_id, is_person, is_tool, None, value, log)
    }

    /// Handles a request from the process `pid`, when Lever knows which
    /// process sent it (`SO_PEERCRED`).
    pub fn handle_request_from(
        &mut self,
        peer_id: u64,
        is_person: bool,
        is_tool: bool,
        peer: Option<PeerProcess>,
        value: &Value,
        log: &mut Log,
    ) -> RequestOutcome {
        self.request_peer = peer;
        let mut outcome = self.handle_op(peer_id, is_person, is_tool, value, log);
        self.request_peer = None;
        outcome.broadcasts.extend(self.drain_queues(log));
        // An answer can free a prompt that waited on it.
        outcome.broadcasts.extend(self.send_held_prompts(log));
        // An answer or a Stop can leave a harness with nothing to do.
        self.refresh_idle_timers();
        outcome.broadcasts.extend(self.turns.activity_changed());
        outcome
    }

    fn handle_op(
        &mut self,
        peer_id: u64,
        is_person: bool,
        is_tool: bool,
        value: &Value,
        log: &mut Log,
    ) -> RequestOutcome {
        let Some(op) = value.as_object().and_then(|o| o.get("op")).and_then(Value::as_str) else {
            return error_outcome("invalid-request", "Expected a JSON object with a string op field.");
        };

        if is_tool {
            return match op {
                "mcp-list-tools" => self.handle_mcp_list_tools(value),
                "mcp-call" => self.handle_mcp_call(peer_id, value, log),
                _ => error_outcome("unsupported", "This request is not supported on the tool socket."),
            };
        }
        if !is_person {
            let is_new_surface = self.surface_peers.insert(peer_id);
            self.maybe_reconnect_fulcrum(is_new_surface);
        }

        match op {
            "answer" => self.handle_answer(value, log),
            "answer-share" => self.handle_answer_share(peer_id, value),
            "set-mode" => self.handle_set_mode(peer_id, value, log),
            "set-default-mode" => self.handle_set_default_mode(value, log),
            "watch" => {
                let (working, waiting) = self.turns.current_activity();
                RequestOutcome {
                    reply: Some(json!({ "reply": "activity", "working": working, "waiting": waiting })),
                    subscribe: Some(ACTIVITY.to_string()),
                    broadcasts: Vec::new(),
                }
            }
            "status" => self.handle_status(is_person),
            "list" => self.handle_list(value),
            "archive" | "delete" => {
                let mut outcome = self.handle_lifecycle(peer_id, op, value, log);
                if let Some(thread) = value.get("thread").and_then(Value::as_str) {
                    outcome.reply = outcome.reply.map(|reply| refusal_about(reply, thread));
                }
                outcome
            }
            "rename" => refused_for_thread(self.handle_rename(value, log), value),
            "regenerate-title" => refused_for_thread(self.handle_regenerate_title(value, log), value),
            "mark-unread" => refused_for_thread(self.handle_set_unread(value, true), value),
            "seen" => refused_for_thread(self.handle_set_unread(value, false), value),
            "transcript" => refused_for_thread(self.handle_transcript(value), value),
            "set-title-model" if is_person => self.handle_set_title_model(value, log),
            "make-project" => self.handle_make_project(value, log),
            "list-dirs" => self.handle_list_dirs(value),
            "send" => {
                let outcome = self.send_message(peer_id, is_person, value, false, log);
                // The person's next message lifts the hold a Stop put on the
                // thread's waits; one from inside a thread does not (ADR 0058).
                if self.request_from_thread() {
                    outcome
                } else {
                    self.lift_holds_on_message(outcome, log)
                }
            }
            "waits" => self.handle_waits(value, log),
            "end-wait" => self.handle_end_wait(value, log),
            "unqueue" => self.handle_unqueue(value, log),
            "resume" => self.handle_resume(peer_id, value, log),
            "stop" => self.handle_stop(value, log),
            "stop-all" => self.handle_stop_all(log),
            "models" => self.handle_models(peer_id, value, log),
            "set-free-models" => self.handle_set_free_models(value, log),
            "set-model" => self.handle_set_model(peer_id, value, log),
            "commands" => self.handle_commands(value, log),
            "efforts" => self.handle_efforts(peer_id, value, log),
            "set-effort" => self.handle_set_effort(value, log),
            "instances" => self.handle_instances(peer_id, is_person),
            "check-instances" => self.handle_check_instances(peer_id, is_person, value),
            "add-instance" if is_person => self.handle_add_instance(value, log),
            "update-instance" if is_person => self.handle_update_instance(value, log),
            "remove-instance" if is_person => self.handle_remove_instance(value, log),
            "reset-instance" if is_person => self.handle_reset_instance(value, log),
            "set-instance-secret" if is_person => self.handle_set_instance_secret(value, log),
            "remove-instance-secret" if is_person => self.handle_remove_instance_secret(value, log),
            "set-new-thread" if is_person => self.handle_set_new_thread(value, log),
            "set-last-pick" => self.handle_set_last_pick(value, log),
            "terminal-text" if is_person => self.handle_terminal_text(value),
            // Only the shell's account reaches the surface socket.
            "notified" if !is_person => self.handle_notified(value, log),
            _ => error_outcome("unsupported", "This request is not supported."),
        }
    }

    /// Whether the request in hand came from inside a thread's control group:
    /// from the Agent, not the person.
    pub(super) fn request_from_thread(&self) -> bool {
        self.request_peer.is_some_and(|peer| {
            sender_is_a_thread(peer.start_time, crate::sys::start_time(peer.pid), || {
                self.cgroups.thread_id_for_pid(peer.pid).is_some()
            })
        })
    }

    /// Lifts the hold on the waits of the thread a message went to, once
    /// Lever took it: as a turn, into one, or behind one. One whose reply
    /// waits on a capture it carries lifts it once it goes with the capture.
    pub(super) fn lift_holds_on_message(&mut self, mut outcome: RequestOutcome, log: &mut Log) -> RequestOutcome {
        let went = match outcome.reply.as_ref() {
            Some(reply) => matches!(reply["reply"].as_str(), Some("sent" | "steered" | "queued"))
                .then(|| reply["thread"].as_str().map(str::to_string))
                .flatten(),
            // Its reply waits on a capture it carries, or on the thread's
            // history: it lifts the hold once it goes, there.
            None => None,
        };
        if let Some(thread) = went {
            outcome.broadcasts.extend(self.lift_waits(&thread, log));
        }
        outcome
    }

    fn handle_status(&self, is_person: bool) -> RequestOutcome {
        let settings_error = self.instances.settings.error().map(|err| {
            if is_person {
                err.to_string()
            } else {
                super::instances::SURFACE_SETTINGS_ERROR.to_string()
            }
        });
        let status = crowbar_ipc::protocol::StatusInfo {
            lever_version: LEVER_VERSION.to_string(),
            harness_started: !self.harnesses.is_empty(),
            harnesses: self.enabled_harness_infos(),
            free_hosted_models: self.free_hosted_models(),
            models_chosen: self.models_chosen(),
            default_mode: Some(self.default_mode()),
            new_thread: self.new_thread_start().clone(),
            last_pick: self.last_pick().clone(),
            settings_path: None,
            settings_error,
        };
        RequestOutcome {
            reply: Some(super::wire::to_wire(&crowbar_ipc::protocol::Reply::Status(status))),
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    fn handle_list(&self, value: &Value) -> RequestOutcome {
        for field in ["watch", "archived"] {
            if value.get(field).is_some_and(|v| !v.is_boolean()) {
                return error_outcome("invalid-request", "Expected watch and archived to be booleans.");
            }
        }
        let watch = value.get("watch").and_then(Value::as_bool).unwrap_or(false);
        let archived = value.get("archived").and_then(Value::as_bool).unwrap_or(false);
        match self.store.list_threads() {
            Ok(mut threads) => {
                for thread in &mut threads {
                    let has_working_turn = self.turns.working_turns.contains_key(&thread.id);
                    let has_working_subagent = self.turns.has_working_subagent(&thread.id);
                    let has_waiting_request = self.turns.has_waiting_request(&thread.id);
                    self.journal.overlay_thread_summary(
                        thread,
                        has_working_turn,
                        has_working_subagent,
                        has_waiting_request,
                    );
                }
                RequestOutcome {
                    reply: Some(json!({
                        "reply": "list",
                        "threads": threads
                            .iter()
                            .filter(|t| watch || archived || !t.archived)
                            .map(|t| {
                                let name = self.resolve_thread_harness_name(
                                    t.harness_instance.as_deref(),
                                    t.harness_name.as_deref(),
                                );
                                let mut summary = thread_summary_json(t, name);
                                if self.titles.is_writing(&t.id) {
                                    summary["titling"] = json!(true);
                                }
                                summary
                            })
                            .collect::<Vec<_>>(),
                    })),
                    subscribe: watch.then(|| THREAD_LIST_SUBSCRIPTION.into()),
                    broadcasts: Vec::new(),
                }
            }
            Err(err) => error_outcome("storage-error", &err),
        }
    }

    /// A list watch is a metadata-only subscription; it never starts the harness.
    pub fn thread_list_event(&self) -> Option<Value> {
        let mut reply = self.handle_list(&json!({"watch":true})).reply?;
        if reply["reply"] != "list" {
            return None;
        }
        reply.as_object_mut()?.remove("reply");
        reply["event"] = json!("threads");
        Some(reply)
    }

    fn handle_resume(&mut self, peer_id: u64, value: &Value, log: &mut Log) -> RequestOutcome {
        let Some(thread_id) = value.get("thread").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            return error_outcome("invalid-request", "Expected a non-empty string thread field.");
        };
        let meta = match self.store.thread_meta(thread_id) {
            Ok(Some(meta)) => meta,
            Ok(None) => return error_outcome("no-thread", &format!("There is no thread {thread_id}.")),
            Err(err) => return error_outcome("storage-error", &err),
        };
        // A thread discovered from a harness's own store reads its history from
        // the harness into Lever's record when opened, before answering.
        if meta.needs_history
            && let Some(session_id) = meta.harness_session_id.as_deref().filter(|s| !s.is_empty())
        {
            if let Err((code, msg)) = self.ensure_history_load(thread_id, session_id, &meta.cwd, log) {
                if matches!(
                    code.as_str(),
                    "instance-off" | "instance-removed" | "not-installed" | "unsupported-version" | "locked"
                ) {
                    return self.resume_from_store(thread_id);
                }
                return error_outcome(&code, &msg);
            }
            self.discovery.pending_resumes.push((peer_id, thread_id.to_string()));
            return RequestOutcome {
                reply: None,
                subscribe: None,
                broadcasts: Vec::new(),
            };
        }
        self.resume_from_store(thread_id)
    }

    pub(super) fn resume_from_store(&self, thread_id: &str) -> RequestOutcome {
        match self.store.get_thread(thread_id) {
            Ok(Some(mut record)) => {
                // As in `list`: whoever resumes the thread now was not
                // watching when its turn ended, and no event will say so again.
                self.journal.overlay_thread_record(thread_id, &mut record);
                record.working = record.turns.last().is_some_and(|turn| turn.state == "working")
                    || record
                        .turns
                        .iter()
                        .any(|turn| turn.subagents.iter().any(|sub| sub.state == "working"));
                let mut waiting_shares: Vec<_> = self
                    .turns
                    .waiting_shares
                    .values()
                    .filter(|w| w.thread_id == thread_id)
                    .collect();
                waiting_shares.sort_by(|a, b| a.id.cmp(&b.id));
                for waiting in waiting_shares {
                    if let Some(turn) = record.turns.iter_mut().find(|t| t.turn == waiting.turn) {
                        turn.share_requests.push(waiting.record.clone());
                    }
                }
                let name = self
                    .resolve_thread_harness_name(record.harness_instance.as_deref(), record.harness_name.as_deref());
                RequestOutcome {
                    reply: Some(thread_record_json(&record, name)),
                    subscribe: Some(thread_id.to_string()),
                    broadcasts: Vec::new(),
                }
            }
            Ok(None) => error_outcome("no-thread", &format!("There is no thread {thread_id}.")),
            Err(err) => error_outcome("storage-error", &err),
        }
    }

    fn parse_send_request<'a>(&self, value: &'a Value) -> Result<ParsedSend<'a>, RequestOutcome> {
        let Some(text) = value
            .get("text")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        else {
            return Err(error_outcome(
                "invalid-request",
                "Expected a non-empty string text field.",
            ));
        };
        let requested_thread = match value.get("thread") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if !s.is_empty() => Some(s.as_str()),
            _ => {
                return Err(error_outcome(
                    "invalid-request",
                    "Expected thread to be a string or null.",
                ));
            }
        };
        let requested_cwd = match value.get("cwd") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if Path::new(s).is_absolute() => Some(s.as_str()),
            _ => return Err(error_outcome("invalid-request", "Expected cwd to be an absolute path.")),
        };
        let requested_instance = match value.get("instance") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if !s.trim().is_empty() => Some(s.as_str()),
            _ => {
                return Err(error_outcome(
                    "invalid-request",
                    "Expected instance to be a non-empty string or null.",
                ));
            }
        };
        let requested_model = match value.get("model") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if !s.trim().is_empty() => Some(s.as_str()),
            _ => {
                return Err(error_outcome(
                    "invalid-request",
                    "Expected model to be a non-empty string or null.",
                ));
            }
        };
        let requested_mode = match value.get("mode") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => {
                if !crate::harness::is_mode(s) {
                    return Err(error_outcome("invalid-mode", &format!("There is no mode {s}.")));
                }
                Some(s.as_str())
            }
            _ => {
                return Err(error_outcome(
                    "invalid-request",
                    "Expected mode to be a string or null.",
                ));
            }
        };
        let requested_effort = match value.get("effort") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if !s.trim().is_empty() => Some(s.as_str()),
            _ => {
                return Err(error_outcome(
                    "invalid-request",
                    "Expected effort to be a non-empty string or null.",
                ));
            }
        };
        let shares = parse_send_shares(value)?;
        Ok(ParsedSend {
            text,
            requested_thread,
            requested_cwd,
            requested_instance,
            requested_model,
            requested_mode,
            requested_effort,
            shares,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_send_target(
        &mut self,
        peer_id: u64,
        is_person: bool,
        value: &Value,
        parsed: &ParsedSend<'_>,
        from_queue: bool,
        queued_share: Option<AttachedSharePayload>,
        pre_thread_id: Option<String>,
        log: &mut Log,
    ) -> Result<SendTarget, RequestOutcome> {
        let woken = parsed
            .requested_thread
            .and_then(|tid| self.turns.harness_turn_to_take_over(tid));
        let Some(tid) = parsed.requested_thread else {
            let instance_id = match parsed.requested_instance {
                Some(id) => id.to_string(),
                None => match self.default_instance_id() {
                    Some(id) => id,
                    None => return Err(error_outcome("no-harness", "No harness is available.")),
                },
            };
            let inst = self.resolve_send_instance(&instance_id, false, None)?;
            if let Some(m) = parsed.requested_mode {
                self.check_mode(Some(&instance_id), m)?;
            }
            let nt = self.new_thread_start().clone();
            let lp = self.last_pick().clone();
            let nt_matches_instance = nt.instance.is_none() || nt.instance.as_deref() == Some(&instance_id);
            let desired_model = parsed
                .requested_model
                .map(str::to_string)
                .or_else(|| nt_matches_instance.then(|| nt.model.clone()).flatten())
                .or_else(|| {
                    (lp.instance.as_deref() == Some(&instance_id))
                        .then(|| lp.model.clone())
                        .flatten()
                });
            let desired_effort = parsed
                .requested_effort
                .map(str::to_string)
                .or_else(|| {
                    (nt_matches_instance && (nt.model.is_none() || nt.model == desired_model))
                        .then(|| nt.effort.clone())
                        .flatten()
                })
                .or_else(|| {
                    (lp.instance.as_deref() == Some(&instance_id) && lp.model == desired_model && nt.model.is_none())
                        .then(|| lp.effort.clone())
                        .flatten()
                });
            let tid = pre_thread_id.unwrap_or_else(|| format!("t-{}", sys::random_hex(6)));
            let cwd = parsed.requested_cwd.map(str::to_string).unwrap_or_else(default_cwd);
            let mode = parsed
                .requested_mode
                .map(str::to_string)
                .unwrap_or_else(|| self.default_mode());
            let effort_changed = desired_effort.is_some();
            return Ok(SendTarget {
                thread_id: tid,
                instance_id,
                harness_name: inst.name,
                cwd,
                existing_session_id: None,
                desired_model,
                desired_effort,
                mode,
                new_thread: true,
                mode_changed: false,
                effort_changed,
                needs_handoff: false,
                woken: None,
            });
        };

        let meta = match self.store.thread_meta(tid) {
            Ok(Some(meta)) => meta,
            Ok(None) => return Err(error_outcome("no-thread", &format!("There is no thread {tid}."))),
            Err(err) => return Err(error_outcome("storage-error", &err)),
        };

        let Some(instance_id) = self.resolve_thread_instance(&meta) else {
            return Err(error_outcome("no-harness", "No harness is available."));
        };
        if let Some(req_inst) = parsed.requested_instance
            && req_inst != instance_id
        {
            return Err(error_outcome(
                "unsupported",
                "Moving a thread to another harness is not supported yet.",
            ));
        }
        let inst = self.resolve_send_instance(&instance_id, true, meta.harness_name.as_deref())?;
        if let Some(m) = parsed.requested_mode {
            self.check_mode(Some(&instance_id), m)?;
        }

        // If a client sends directly to an unopened discovered thread before
        // calling `resume`, load its history into Lever's record first so the
        // new message becomes turn N+1.
        if !from_queue
            && meta.needs_history
            && let Some(session_id) = meta.harness_session_id.as_deref().filter(|s| !s.is_empty())
        {
            if let Err((code, msg)) = self.ensure_history_load(tid, session_id, &meta.cwd, log) {
                return Err(error_outcome(&code, &msg));
            }
            self.discovery.pending_sends.push(PendingSend {
                peer_id,
                is_person,
                thread_id: tid.to_string(),
                value: value.clone(),
                stopped: false,
                from_thread: self.request_from_thread(),
            });
            return Err(RequestOutcome {
                reply: None,
                subscribe: None,
                broadcasts: Vec::new(),
            });
        }

        let busy = if woken.is_some() {
            self.session_change_pending(tid)
        } else {
            meta.working_turn.is_some() || self.thread_busy(tid)
        };
        let wanted = Wanted {
            mode: parsed.requested_mode,
            model: parsed.requested_model,
            effort: parsed.requested_effort,
        };
        // A message for a thread with messages waiting waits behind them.
        let steer_pending = !self.turns.working_turns.contains_key(tid) && self.turns.has_pending_steer(tid);
        if !from_queue && (self.has_queued(tid) || steer_pending) {
            return Err(self.queue_message(
                peer_id,
                is_person,
                value,
                tid,
                &meta,
                parsed.text,
                &parsed.shares,
                queued_share,
                wanted,
                log,
            ));
        }
        if busy {
            // A message sent while the person's turn works is taken into that
            // turn, where the harness can, and otherwise waits behind it.
            if woken.is_none()
                && let Some((turn, session_id)) = self.steerable_turn(tid)
            {
                return Err(self.steer_into_turn(
                    peer_id,
                    is_person,
                    value,
                    tid,
                    turn,
                    &session_id,
                    &meta,
                    parsed.text,
                    &parsed.shares,
                    queued_share,
                    wanted,
                    log,
                ));
            }
            if woken.is_none() && self.queueable_turn(tid) {
                return Err(self.queue_message(
                    peer_id,
                    is_person,
                    value,
                    tid,
                    &meta,
                    parsed.text,
                    &parsed.shares,
                    queued_share,
                    wanted,
                    log,
                ));
            }
            return Err(error_outcome("working", "This thread is already working on a turn."));
        }
        if self.subagent_request_holds_prompt(tid) {
            return Err(error_outcome(
                "subagent-asks",
                "A subagent of this thread waits for your answer. Answer its request, or stop the thread, first.",
            ));
        }

        let mode_changed = parsed.requested_mode.is_some_and(|m| m != meta.mode);
        let effort_changed = parsed
            .requested_effort
            .is_some_and(|e| meta.effort.as_deref() != Some(e));
        let model = parsed.requested_model.map(str::to_string).or(meta.model).or_else(|| {
            self.catalog
                .instance(&instance_id)
                .and_then(|c| c.model_catalog.as_ref())
                .and_then(|c| c.default_model.clone())
        });
        let effort = parsed.requested_effort.map(str::to_string).or(meta.effort);
        let mode = parsed.requested_mode.map(str::to_string).unwrap_or(meta.mode);
        Ok(SendTarget {
            thread_id: tid.to_string(),
            instance_id,
            harness_name: inst.name,
            cwd: meta.cwd,
            existing_session_id: meta.harness_session_id,
            desired_model: model,
            desired_effort: effort,
            mode,
            new_thread: false,
            mode_changed,
            effort_changed,
            needs_handoff: meta.needs_handoff,
            woken,
        })
    }

    /// Sends a message to a thread, or begins one. `from_queue` is `true` when
    /// draining a queued message as its own turn (so its ambient desktop
    /// context delta is computed freshly at drain time).
    pub(super) fn send_message(
        &mut self,
        peer_id: u64,
        is_person: bool,
        value: &Value,
        from_queue: bool,
        log: &mut Log,
    ) -> RequestOutcome {
        self.send_message_with_shares(peer_id, is_person, value, from_queue, None, log)
    }

    pub(super) fn send_message_with_shares(
        &mut self,
        peer_id: u64,
        is_person: bool,
        value: &Value,
        from_queue: bool,
        queued_share: Option<AttachedSharePayload>,
        log: &mut Log,
    ) -> RequestOutcome {
        self.send_message_with_shares_and_thread(peer_id, is_person, value, from_queue, queued_share, None, log)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn send_message_with_shares_and_thread(
        &mut self,
        peer_id: u64,
        is_person: bool,
        value: &Value,
        from_queue: bool,
        queued_share: Option<AttachedSharePayload>,
        pre_thread_id: Option<String>,
        log: &mut Log,
    ) -> RequestOutcome {
        let parsed = match self.parse_send_request(value) {
            Ok(p) => p,
            Err(outcome) => return outcome,
        };

        // A thread whose last turn has ended, with that end still to be
        // saved, is not working, and is not free either: the record must
        // have how the turn ended before the next one begins.
        self.save_endings();
        if let Some(tid) = parsed.requested_thread
            && self.journal.has_unsaved_for_thread(tid)
        {
            return error_outcome(
                "storage-error",
                "Lever is still saving how this thread's last turn ended.",
            );
        }

        let target = match self.resolve_send_target(
            peer_id,
            is_person,
            value,
            &parsed,
            from_queue,
            queued_share.clone(),
            pre_thread_id,
            log,
        ) {
            Ok(target) => target,
            Err(outcome) => return outcome,
        };
        if self.any_free_models_stale_for(&target.instance_id) {
            return error_outcome(
                "working",
                "Lever is restarting the harness after its settings changed; try again when active turns finish.",
            );
        }
        if self
            .catalog
            .instance(&target.instance_id)
            .and_then(|c| c.model_catalog.as_ref())
            .is_some_and(|c| {
                c.supported
                    && c.models.is_empty()
                    && self
                        .instance_config(&target.instance_id)
                        .is_none_or(|i| i.models.added.is_empty())
            })
        {
            return error_outcome("no-model", NO_MODEL_MESSAGE);
        }
        if let Some(effort) = parsed.requested_effort
            && let Err(outcome) = self.check_effort(Some(&target.instance_id), target.desired_model.as_deref(), effort)
        {
            return outcome;
        }

        // Validate and fetch explicit Shares before creating a turn in SQLite
        // so an invalid `share_thread`, locked desktop, or failed Fulcrum read
        // fails cleanly without starting an unshared turn.
        let attached = if let Some(pre) = queued_share {
            pre
        } else if !is_person && !parsed.shares.is_empty() {
            if let Err(outcome) = self.validate_send_shares(&parsed.shares, target.new_thread) {
                return outcome;
            }
            match self.prepare_attached_shares(&target.thread_id, &parsed.shares, log) {
                Ok(super::shares::PreparedAttachedShares::Ready(attached)) => attached,
                Ok(super::shares::PreparedAttachedShares::NeedsVisuals {
                    pre_attached,
                    visual_shares,
                }) => {
                    return self.start_send_visual_captures(
                        peer_id,
                        is_person,
                        value.clone(),
                        from_queue,
                        target.thread_id,
                        pre_attached,
                        visual_shares,
                    );
                }
                Err(outcome) => return outcome,
            }
        } else {
            AttachedSharePayload::default()
        };

        // If this send needs to start a harness process for an instance with
        // `sensitive_env`, read the keyring BEFORE recording the thread or
        // turn in SQLite so a locked keyring refuses cleanly and leaves no
        // thread behind (Issue #631 / ADR 0062).
        let thread_key = HarnessKey::Thread(target.thread_id.clone());
        let needs_spawn = !self.harnesses.contains_key(&thread_key)
            || (self.harnesses.get(&thread_key).is_some_and(|s| s.env_stale)
                && !self.slot_has_active_work(&thread_key));
        let pre_resolved_cfg = if needs_spawn
            && self
                .instance_config(&target.instance_id)
                .is_some_and(|inst| !inst.sensitive_env.is_empty())
        {
            match self.resolve_harness_config(&target.instance_id) {
                Ok(cfg) => {
                    if self
                        .instances
                        .probed
                        .get(&target.instance_id)
                        .is_some_and(|p| p.keyring_locked)
                    {
                        self.apply_unlocked_secret_probe(&target.instance_id, &[], None);
                        self.request_keyring_probe();
                    }
                    Some(cfg)
                }
                Err(crate::keyring::KeyringError::Locked(msg)) => {
                    self.request_keyring_probe();
                    return error_outcome("locked", &msg);
                }
                Err(crate::keyring::KeyringError::Failed(msg)) => {
                    return error_outcome("keyring-error", &msg);
                }
            }
        } else {
            None
        };

        let now = unix_now();
        let title = initial_title(parsed.text);

        // A new thread's requested Model is persisted only after the harness
        // accepts it (in `SessionReady` or `ModelSet`), so a rejected `--model`
        // does not stick on later turns.
        let thread = target.new_thread.then_some(NewThread {
            title: &title,
            cwd: &target.cwd,
            harness_instance: Some(target.instance_id.as_str()),
            harness_name: Some(target.harness_name.as_str()),
            mode: &target.mode,
        });
        let mut broadcasts = Vec::new();
        if let (Some(tid), Some(turn)) = (parsed.requested_thread, target.woken) {
            broadcasts.extend(self.end_harness_turn(tid, turn, log));
            // The record must have how that turn ended before the next one
            // begins, as for any turn.
            if self.journal.has_unsaved_turn_ending(tid) {
                let mut outcome = error_outcome(
                    "storage-error",
                    "Lever is still saving how this thread's last turn ended.",
                );
                outcome.broadcasts = broadcasts;
                return outcome;
            }
        }
        // Start turns with `NULL` context; ambient desktop context is computed,
        // saved, and published in `continue_turn` at the prompt dispatch
        // boundary so turns stopped or failed before dispatch never record
        // phantom context.
        let turn = match self.store.begin_turn(
            &target.thread_id,
            thread,
            parsed.text,
            None,
            parsed.requested_mode.filter(|_| !target.new_thread),
            now,
        ) {
            Ok(turn) => {
                self.turns.held_stops.remove(&target.thread_id);
                turn
            }
            Err(err) => {
                store_failed(log, &err);
                // The turn the harness began has ended all the same.
                let mut outcome = error_outcome("storage-error", &err);
                outcome.broadcasts = broadcasts;
                return outcome;
            }
        };

        let msg_event = json!({
            "event": "message",
            "thread": target.thread_id,
            "turn": turn,
            "text": parsed.text,
        });
        if target.mode_changed {
            broadcasts.push(Broadcast {
                thread_id: target.thread_id.clone(),
                message: json!({ "event": "thread-updated", "thread": target.thread_id, "mode": target.mode }),
            });
        }
        // The effort a message asks for is the thread's from this turn on.
        // Where the thread's Model turns out not to offer it, the thread
        // takes the effort the harness has it at.
        if target.effort_changed {
            broadcasts.extend(self.save_effort(&target.thread_id, target.desired_effort.as_deref(), log));
        }
        if target.new_thread {
            self.update_last_pick(
                Some(&target.instance_id),
                target.desired_model.as_deref(),
                target.desired_effort.as_deref().map(Some),
                log,
            );
        } else if parsed.requested_model.is_some() || parsed.requested_effort.is_some() {
            self.update_last_pick(
                Some(&target.instance_id),
                parsed.requested_model,
                parsed.requested_effort.map(Some),
                log,
            );
        }
        broadcasts.push(Broadcast {
            thread_id: target.thread_id.clone(),
            message: msg_event,
        });
        if target.new_thread {
            broadcasts.extend(self.ask_for_first_title(
                &target.thread_id,
                super::titles::FirstTitleAt::FirstMessage,
                log,
            ));
        }

        let handoff_prompt = if target.needs_handoff && !target.new_thread {
            self.store.get_thread(&target.thread_id).ok().flatten().and_then(|rec| {
                handoff::render_thread_handoff(&rec, &target.cwd, Some(turn), handoff::MAX_HANDOFF_BYTES)
            })
        } else {
            None
        };

        // Detach any pre-move session that stayed mapped while idle so this
        // turn opens a fresh session in the project's folder.
        self.flush_pending_session_reset(&target.thread_id);

        if let Some(alias) = attached.pending_alias
            && let Some(evicted_alias) = self.turns.insert_pending_share_alias(target.thread_id.clone(), alias)
            && let Some(mgr) = self.fulcrum_wayland.as_mut()
        {
            mgr.revoke_thread_shares(&evicted_alias, fulcrum::SNAPSHOT_TIMEOUT);
            self.sync_fulcrum_wayland_generation();
        }

        let handoff_pending = handoff_prompt.is_some();
        self.clear_idle_since(&thread_key);
        if !is_person || !attached.audits.is_empty() {
            self.turns.fulcrum_turn_active.insert(target.thread_id.clone());
        }
        self.turns.working_turns.insert(
            target.thread_id.clone(),
            WorkingTurn {
                turn,
                message: parsed.text.to_string(),
                from_surface: !is_person,
                handoff_prompt,
                handoff_pending,
                share_prompt: attached.prompt,
                share_images: attached.images,
                share_audits: attached.audits,
                cwd: target.cwd,
                existing_session_id: target.existing_session_id,
                desired_model: target.desired_model,
                desired_effort: target.desired_effort,
                mode: target.mode,
                dispatch: TurnDispatch::WaitingForInit,
                unsaved: false,
                stop_asked: None,
                heard_before_prompt: false,
            },
        );

        // Ensure this thread's own harness process is running, then dispatch session/prompt.
        if let Err(err) = self.ensure_harness_with_config(thread_key, &target.instance_id, pre_resolved_cfg, log) {
            broadcasts.extend(self.fail_turn(&target.thread_id, turn, &err, log));
            return RequestOutcome {
                reply: Some(json!({ "reply": "sent", "thread": target.thread_id, "turn": turn })),
                subscribe: Some(target.thread_id),
                broadcasts,
            };
        }

        if self
            .thread_harness(&target.thread_id)
            .is_some_and(|h| h.is_initialized())
        {
            broadcasts.extend(self.dispatch_turn(&target.thread_id, log));
        }

        RequestOutcome {
            reply: Some(json!({
                "reply": "sent",
                "thread": target.thread_id,
                "turn": turn,
            })),
            subscribe: Some(target.thread_id),
            broadcasts,
        }
    }

    /// Computes the ambient desktop context to push on a turn or steer from the
    /// Agent's surface: a lean baseline on the first turn of a harness session
    /// (or after a session reset, project handoff, harness restart, or Lever
    /// restart), a compact delta when workspace/active/windows changed, or
    /// empty when nothing changed, for terminal (`is_person`) clients, or when
    /// Fulcrum is away.
    pub(super) fn ambient_desktop_context(
        &mut self,
        is_person: bool,
        thread_id: &str,
        session_id: Option<&str>,
    ) -> AmbientContext {
        if is_person {
            return AmbientContext::default();
        }
        let Some(snapshot) = self.fetch_fulcrum_snapshot() else {
            return AmbientContext::default();
        };
        if let Some(sid) = session_id
            && let Some(prev) = self.turns.last_desktop_context(thread_id, sid)
        {
            let delta = fulcrum::compute_delta(prev, &snapshot);
            if delta.is_empty() {
                return AmbientContext::default();
            }
            let prompt = fulcrum::format_desktop_context_delta(&snapshot, &delta, Some(thread_id));
            let record = fulcrum::delta_context_record(&snapshot, delta);
            let seq = self.turns.next_desktop_context_seq();
            return AmbientContext {
                record: serde_json::to_value(&record).ok(),
                prompt: Some(prompt),
                snapshot: Some((seq, snapshot)),
            };
        }
        let prompt = fulcrum::format_desktop_context(&snapshot, Some(thread_id));
        let record = snapshot.lean_baseline();
        let seq = self.turns.next_desktop_context_seq();
        AmbientContext {
            record: serde_json::to_value(&record).ok(),
            prompt: Some(prompt),
            snapshot: Some((seq, snapshot)),
        }
    }
}

/// Whether a message's sender counts as a thread's, not the person's: it is
/// in a thread's control group, or it is not the process that connected any
/// more (it is gone, or its ID is another's now), and so cannot be told from
/// a thread's. Such a sender lifts no hold (ADR 0058).
fn sender_is_a_thread(
    started_at_connect: Option<u64>,
    started_now: Option<u64>,
    in_thread: impl FnOnce() -> bool,
) -> bool {
    match (started_at_connect, started_now) {
        (Some(then), Some(now)) if then == now => in_thread(),
        _ => true,
    }
}

#[cfg(test)]
mod sender_tests {
    use super::sender_is_a_thread;

    #[test]
    fn only_the_process_that_connected_and_is_in_no_thread_counts_as_the_person() {
        assert!(!sender_is_a_thread(Some(7), Some(7), || false));
        assert!(sender_is_a_thread(Some(7), Some(7), || true));
        // Gone, or its ID given to another process since it connected.
        assert!(sender_is_a_thread(Some(7), None, || false));
        assert!(sender_is_a_thread(Some(7), Some(9), || false));
        assert!(sender_is_a_thread(None, Some(7), || false));
    }
}
