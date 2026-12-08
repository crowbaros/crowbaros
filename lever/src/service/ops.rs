//! Peer request routing (`status`, `list`, `resume`, `watch`, `send`) and
//! decomposed turn-initiation flow.

use super::decode::{self, McpCall, ThreadEnd};
use super::discovery::PendingSend;
use super::shares::{AttachedSharePayload, parse_send_shares};
use super::titles::refused_for_thread;
use super::turns::{TurnDispatch, Wanted, WorkingTurn};
use super::wire::{
    ACTIVITY, Broadcast, EventFrame, NO_MODEL_MESSAGE, ReplyFrame, RequestOutcome, THREAD_LIST_SUBSCRIPTION,
    ThreadChange, default_cwd, error_outcome, initial_title, refusal_about, resumed_reply, store_failed,
    thread_summary_wire, thread_updated, unix_now,
};
use super::{HarnessKey, Service};
use crate::channel::PeerProcess;
use crate::fulcrum;
use crate::handoff;
use crate::log::Log;
use crate::store::NewThread;
use crate::sys;
use crate::version::LEVER_VERSION;
use crowbar_protocol::lever::{ClientRequest, Event as WireEvent, Reply as WireReply, SendShare, ThreadSummary};
use serde_json::Value;
use std::path::Path;

#[derive(Clone, Copy)]
pub(super) struct SendOrigin {
    pub(super) peer_id: u64,
    pub(super) is_person: bool,
    pub(super) from_queue: bool,
}

/// Computed ambient desktop context for one surface turn or steer.
#[derive(Default)]
pub(super) struct AmbientContext {
    /// The record kept and sent on the wire (`None` when unchanged or omitted).
    pub(super) record: Option<fulcrum::DesktopContext>,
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

impl Service {
    pub(super) fn answer_request(
        &mut self,
        peer_id: u64,
        is_person: bool,
        is_tool: bool,
        value: &Value,
        log: &mut Log,
    ) -> RequestOutcome {
        self.answer_request_from(peer_id, is_person, is_tool, None, value, log)
    }

    /// Handles a request from the process `pid`, when Lever knows which
    /// process sent it (`SO_PEERCRED`).
    pub(super) fn answer_request_from(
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
        outcome.broadcasts.extend(self.send_held_prompts(log));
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
            if !matches!(op, "mcp-list-tools" | "mcp-call") {
                return error_outcome("unsupported", "This request is not supported on the tool socket.");
            }
        } else {
            if !is_person {
                let is_new_surface = self.surface_peers.insert(peer_id);
                self.maybe_reconnect_fulcrum(is_new_surface);
            }
            if !taken_from_a_client(op, is_person) {
                return error_outcome("unsupported", "This request is not supported.");
            }
            if matches!(op, "waits" | "end-wait") {
                self.load_later_waits(log);
            }
            if decode::writes_settings(op)
                && let Some(outcome) = self.refuse_if_settings_error()
            {
                return outcome;
            }
        }

        let outcome = match decode::request(op, value) {
            Ok(request) => self.handle(peer_id, is_person, request, value, log),
            Err(outcome) => outcome,
        };
        match op {
            "archive" | "delete" => {
                let mut outcome = outcome;
                if let Some(thread) = value.get("thread").and_then(Value::as_str) {
                    outcome.reply = outcome.reply.map(|reply| refusal_about(reply, thread));
                }
                outcome
            }
            "rename" | "regenerate-title" | "mark-unread" | "seen" | "transcript" => refused_for_thread(outcome, value),
            _ => outcome,
        }
    }

    fn handle(
        &mut self,
        peer_id: u64,
        is_person: bool,
        request: ClientRequest,
        value: &Value,
        log: &mut Log,
    ) -> RequestOutcome {
        match request {
            ClientRequest::Answer {
                thread,
                request,
                answer,
                responses,
            } => self.handle_answer(&thread, &request, &answer, responses, log),
            ClientRequest::AnswerShare {
                thread,
                request,
                answer,
            } => self.handle_answer_share(peer_id, &thread, &request, &answer),
            ClientRequest::SetMode { thread, mode } => self.handle_set_mode(peer_id, &thread, &mode, log),
            ClientRequest::SetDefaultMode { mode } => self.handle_set_default_mode(&mode, log),
            ClientRequest::Watch => {
                let (working, waiting) = self.turns.current_activity();
                RequestOutcome {
                    reply: Some(WireReply::Activity { working, waiting }.into()),
                    subscribe: Some(ACTIVITY.to_string()),
                    broadcasts: Vec::new(),
                }
            }
            ClientRequest::Status => self.handle_status(is_person),
            ClientRequest::List { watch, archived } => self.handle_list(watch, archived),
            ClientRequest::Archive { thread, .. } => self.handle_lifecycle(
                peer_id,
                &thread,
                ThreadEnd::Archive {
                    archived: value.get("archived"),
                },
                log,
            ),
            ClientRequest::Delete { thread } => self.handle_lifecycle(peer_id, &thread, ThreadEnd::Delete, log),
            ClientRequest::Rename { thread, title } => self.handle_rename(&thread, &title, log),
            ClientRequest::RegenerateTitle { thread } => self.handle_regenerate_title(&thread, log),
            ClientRequest::MarkUnread { thread } => self.handle_set_unread(&thread, true),
            ClientRequest::Seen { thread } => self.handle_set_unread(&thread, false),
            ClientRequest::Transcript { thread } => self.handle_transcript(&thread),
            ClientRequest::SetTitleModel { titles } => self.handle_set_title_model(titles, log),
            ClientRequest::MakeProject {
                thread,
                name,
                place,
                path,
            } => self.handle_make_project(&thread, name.as_deref(), place.as_deref(), path.as_deref(), log),
            ClientRequest::ListDirs { path } => self.handle_list_dirs(path.as_deref()),
            ClientRequest::Send { .. } => {
                let outcome = self.send_message(peer_id, is_person, value, false, log);
                // Only user-initiated sends lift a Stop wait hold; thread-originated sends do not (ADR 0058).
                if self.request_from_thread() {
                    outcome
                } else {
                    self.lift_holds_on_message(outcome, log)
                }
            }
            ClientRequest::Waits { thread, watch } => self.handle_waits(thread.as_deref(), watch, log),
            ClientRequest::EndWait { wait } => self.handle_end_wait(&wait, log),
            ClientRequest::Unqueue { thread, queued } => self.handle_unqueue(&thread, &queued, log),
            ClientRequest::Resume { thread } => self.handle_resume(peer_id, &thread, log),
            ClientRequest::Stop { thread, turn } => self.handle_stop(&thread, turn, log),
            ClientRequest::StopAll => self.handle_stop_all(log),
            ClientRequest::Models {
                instance,
                refresh,
                include_hidden,
            } => self.handle_models(peer_id, instance.as_deref(), refresh, include_hidden, log),
            ClientRequest::SetFreeModels { instance, enabled } => {
                self.handle_set_free_models(instance.as_deref(), enabled, log)
            }
            ClientRequest::SetModel { thread, model } => self.handle_set_model(peer_id, &thread, &model, log),
            ClientRequest::Commands { thread, instance } => {
                self.handle_commands(thread.as_deref(), instance.as_deref(), log)
            }
            ClientRequest::Efforts { instance, model } => {
                self.handle_efforts(peer_id, instance.as_deref(), &model, log)
            }
            ClientRequest::SetEffort { thread, effort } => self.handle_set_effort(&thread, effort.as_deref(), log),
            ClientRequest::Instances => self.handle_instances(peer_id, is_person),
            ClientRequest::CheckInstances { id } => self.handle_check_instances(peer_id, is_person, id.as_deref()),
            ClientRequest::AddInstance { instance, secrets } => self.handle_add_instance(instance, secrets, log),
            ClientRequest::UpdateInstance { instance } => self.handle_update_instance(instance, log),
            ClientRequest::RemoveInstance { id } => self.handle_remove_instance(&id, log),
            ClientRequest::ResetInstance { id } => self.handle_reset_instance(&id, log),
            ClientRequest::SetInstanceSecret {
                instance,
                name,
                value: secret,
            } => self.handle_set_instance_secret(&instance, &name, secret, log),
            ClientRequest::RemoveInstanceSecret { instance, name } => {
                self.handle_remove_instance_secret(&instance, &name, log)
            }
            ClientRequest::SetNewThread { new_thread } => self.handle_set_new_thread(new_thread, log),
            ClientRequest::SetLastPick { last_pick } => self.handle_set_last_pick(last_pick, log),
            ClientRequest::TerminalText {
                scope,
                text,
                truncated,
                total_bytes,
            } => self.handle_terminal_text(&scope, &text, truncated, total_bytes),
            ClientRequest::Notified { app } => self.handle_notified(&app, log),
            ClientRequest::McpListTools { auth } => self.handle_mcp_list_tools(&auth),
            ClientRequest::McpCall {
                auth,
                session,
                meta_session,
                tool,
                arguments,
            } => self.handle_mcp_call(
                peer_id,
                McpCall {
                    auth: &auth,
                    session: &session,
                    meta_session: meta_session.as_deref(),
                    tool: &tool,
                    arguments: &arguments,
                },
                log,
            ),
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
        let went = match outcome.reply.as_ref().and_then(ReplyFrame::as_reply) {
            Some(
                WireReply::Sent { thread, .. } | WireReply::Steered { thread, .. } | WireReply::Queued { thread, .. },
            ) => Some(thread.clone()),
            _ => None,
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
        let status = crowbar_protocol::lever::StatusInfo {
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
            reply: Some(WireReply::Status(status).into()),
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    fn handle_list(&self, watch: bool, archived: bool) -> RequestOutcome {
        match self.thread_summaries(watch || archived) {
            Ok(threads) => RequestOutcome {
                reply: Some(WireReply::List { threads }.into()),
                subscribe: watch.then(|| THREAD_LIST_SUBSCRIPTION.into()),
                broadcasts: Vec::new(),
            },
            Err(err) => error_outcome("storage-error", &err),
        }
    }

    /// The thread list as a `list` reply and a `threads` event carry it,
    /// with the archived threads or without them.
    fn thread_summaries(&self, with_archived: bool) -> Result<Vec<ThreadSummary>, String> {
        let mut threads = self.store.list_threads()?;
        for thread in &mut threads {
            let has_working_turn = self.turns.working_turns.contains_key(&thread.id);
            let has_working_subagent = self.turns.has_working_subagent(&thread.id);
            let has_waiting_request = self.turns.has_waiting_request(&thread.id);
            self.journal
                .overlay_thread_summary(thread, has_working_turn, has_working_subagent, has_waiting_request);
        }
        Ok(threads
            .iter()
            .filter(|t| with_archived || !t.archived)
            .map(|t| {
                let name = self.resolve_thread_harness_name(t.harness_instance.as_deref(), t.harness_name.as_deref());
                let mut summary = thread_summary_wire(t, name);
                summary.titling = self.titles.is_writing(&t.id);
                summary
            })
            .collect())
    }

    /// A list watch is a metadata-only subscription; it never starts the harness.
    pub(super) fn thread_list_frame(&self) -> Option<EventFrame> {
        let threads = self.thread_summaries(true).ok()?;
        Some(
            WireEvent::Threads {
                threads,
                finished: false,
            }
            .into(),
        )
    }

    fn handle_resume(&mut self, peer_id: u64, thread_id: &str, log: &mut Log) -> RequestOutcome {
        let meta = match self.store.thread_meta(thread_id) {
            Ok(Some(meta)) => meta,
            Ok(None) => return error_outcome("no-thread", &format!("There is no thread {thread_id}.")),
            Err(err) => return error_outcome("storage-error", &err),
        };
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
                    reply: Some(resumed_reply(&record, name)),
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

    fn resolve_send_target(
        &mut self,
        origin: SendOrigin,
        value: &Value,
        parsed: &ParsedSend<'_>,
        queued_share: Option<AttachedSharePayload>,
        pre_thread_id: Option<String>,
        log: &mut Log,
    ) -> Result<SendTarget, RequestOutcome> {
        let SendOrigin {
            peer_id,
            is_person,
            from_queue,
        } = origin;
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

        // Load discovered history before sending so the new message becomes turn N+1.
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
        let steer_pending = !self.turns.working_turns.contains_key(tid) && self.turns.has_pending_steer(tid);
        if !from_queue && (self.has_queued(tid) || steer_pending) {
            return Err(self.queue_message(
                peer_id,
                is_person,
                super::queue::PendingTurnInput {
                    value,
                    thread_id: tid,
                    meta: &meta,
                    text: parsed.text,
                    shares: &parsed.shares,
                    pre_attached: queued_share,
                    wanted,
                },
                log,
            ));
        }
        if busy {
            if woken.is_none()
                && let Some((turn, session_id)) = self.steerable_turn(tid)
            {
                return Err(self.steer_into_turn(
                    peer_id,
                    is_person,
                    turn,
                    &session_id,
                    super::queue::PendingTurnInput {
                        value,
                        thread_id: tid,
                        meta: &meta,
                        text: parsed.text,
                        shares: &parsed.shares,
                        pre_attached: queued_share,
                        wanted,
                    },
                    log,
                ));
            }
            if woken.is_none() && self.queueable_turn(tid) {
                return Err(self.queue_message(
                    peer_id,
                    is_person,
                    super::queue::PendingTurnInput {
                        value,
                        thread_id: tid,
                        meta: &meta,
                        text: parsed.text,
                        shares: &parsed.shares,
                        pre_attached: queued_share,
                        wanted,
                    },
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
        self.send_message_with_shares_and_thread(
            SendOrigin {
                peer_id,
                is_person,
                from_queue,
            },
            value,
            queued_share,
            None,
            log,
        )
    }

    pub(super) fn send_message_with_shares_and_thread(
        &mut self,
        origin: SendOrigin,
        value: &Value,
        queued_share: Option<AttachedSharePayload>,
        pre_thread_id: Option<String>,
        log: &mut Log,
    ) -> RequestOutcome {
        let SendOrigin {
            peer_id,
            is_person,
            from_queue,
        } = origin;
        let parsed = match self.parse_send_request(value) {
            Ok(p) => p,
            Err(outcome) => return outcome,
        };

        // Refuse new turns while the previous turn's ending is still unsaved in SQLite.
        self.save_endings();
        if let Some(tid) = parsed.requested_thread
            && self.journal.has_unsaved_for_thread(tid)
        {
            return error_outcome(
                "storage-error",
                "Lever is still saving how this thread's last turn ended.",
            );
        }

        let target = match self.resolve_send_target(origin, value, &parsed, queued_share.clone(), pre_thread_id, log) {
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

        // Validate and fetch Shares before begin_turn so share failures do not record an unshared turn.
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
                        SendOrigin {
                            peer_id,
                            is_person,
                            from_queue,
                        },
                        value.clone(),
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

        // Read keyring before begin_turn when spawning with sensitive_env so locked keyrings leave no orphaned thread (ADR 0062, #631).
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

        // Persist a new thread's requested Model only after the harness accepts it so a rejected model never sticks.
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
            if self.journal.has_unsaved_turn_ending(tid) {
                let mut outcome = error_outcome(
                    "storage-error",
                    "Lever is still saving how this thread's last turn ended.",
                );
                outcome.broadcasts = broadcasts;
                return outcome;
            }
        }
        // Pass None context to begin_turn; compute ambient context at prompt dispatch so early stops/failures record no phantom context.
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
                // Keep broadcasts from ending the woken harness turn even though begin_turn failed.
                let mut outcome = error_outcome("storage-error", &err);
                outcome.broadcasts = broadcasts;
                return outcome;
            }
        };

        let msg_event = WireEvent::Message {
            thread: target.thread_id.clone(),
            turn,
            text: parsed.text.to_string(),
            context: None,
            origin: None,
        }
        .into();
        if target.mode_changed {
            broadcasts.push(thread_updated(
                &target.thread_id,
                ThreadChange {
                    mode: Some(target.mode.clone()),
                    ..ThreadChange::default()
                },
            ));
        }
        // Persist requested effort upfront; on_effort_set_failed reverts via mirror_effort if unsupported.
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

        // Detach any pre-move idle session so this turn opens a fresh session in the new project folder.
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

        if let Err(err) = self.ensure_harness_with_config(thread_key, &target.instance_id, pre_resolved_cfg, log) {
            broadcasts.extend(self.fail_turn(&target.thread_id, turn, &err, log));
            return RequestOutcome {
                reply: Some(
                    WireReply::Sent {
                        thread: target.thread_id.clone(),
                        turn,
                    }
                    .into(),
                ),
                subscribe: Some(target.thread_id),
                broadcasts,
            };
        }

        if self
            .thread_harness(&target.thread_id)
            .is_some_and(crate::harness::Harness::is_initialized)
        {
            broadcasts.extend(self.dispatch_turn(&target.thread_id, log));
        }

        RequestOutcome {
            reply: Some(
                WireReply::Sent {
                    thread: target.thread_id.clone(),
                    turn,
                }
                .into(),
            ),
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
                record: Some(record),
                prompt: Some(prompt),
                snapshot: Some((seq, snapshot)),
            };
        }
        let prompt = fulcrum::format_desktop_context(&snapshot, Some(thread_id));
        let record = snapshot.lean_baseline();
        let seq = self.turns.next_desktop_context_seq();
        AmbientContext {
            record: Some(record),
            prompt: Some(prompt),
            snapshot: Some((seq, snapshot)),
        }
    }
}

/// Whether Lever takes `op` from a client on the socket it came by: the
/// surface socket, or the person socket when `is_person`. The tool socket's
/// requests are taken from neither.
fn taken_from_a_client(op: &str, is_person: bool) -> bool {
    match op {
        "set-title-model"
        | "add-instance"
        | "update-instance"
        | "remove-instance"
        | "reset-instance"
        | "set-instance-secret"
        | "remove-instance-secret"
        | "set-new-thread"
        | "terminal-text" => is_person,
        "notified" => !is_person,
        "mcp-list-tools" | "mcp-call" => false,
        _ => true,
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
        assert!(sender_is_a_thread(Some(7), None, || false));
        assert!(sender_is_a_thread(Some(7), Some(9), || false));
        assert!(sender_is_a_thread(None, Some(7), || false));
    }
}
