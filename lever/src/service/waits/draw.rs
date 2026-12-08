use super::super::Service;
use super::super::shares::{
    AnswerShareCtx, CaptureSite, InputOpCall, PendingInputOp, PostInputOutcome, describe_input_done,
    format_input_refusal,
};
use super::super::wire::{
    Broadcast, PeerReply, RequestOutcome, act_event, error_outcome_for_request, mcp_result, ok_reply,
    share_request_event, subagent_act_event, unix_now,
};
use super::coordinator::{ActiveDrawWait, ActiveWait};
use super::spec::{
    DRAW_SOCKET_SETUP_TIMEOUT, DRAW_WAIT_BRIEF_POLL, EventMatcher, MAX_ACTIVE_WAITS_PER_THREAD, ParsedWait,
    parse_wait_args,
};
use crate::agent_ops::PendingDrawWait;
use crate::fulcrum::{FulcrumError, InputDonePayload};
use crate::mcp;
use crate::store::{ActPatch, SubagentActPatch};
use crate::sys;
use crowbar_protocol::lever::{ActState, ErrorCode, ShareRequestState};
use serde_json::Value;
use std::time::Duration;

struct WaitActUpdate<'a> {
    call_id: &'a str,
    title: &'a str,
    state: ActState,
    detail: Option<&'a str>,
}

impl Service {
    /// Handles a `wait` MCP tool call: routes `window_drawn` (including the
    /// legacy `wait(id, wait_ms?, capture?)` form) through an asynchronous,
    /// Stop-cancellable `crowbar_agent_ops_v1.wait`, and handles
    /// `window_opened`, `window_closed`, and `process_exited` asynchronously
    /// via [`super::WaitCoordinator`].
    pub(in super::super) fn handle_mcp_wait_tool(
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

        match parsed {
            ParsedWait::WindowDrawn(op) => self.start_draw_wait(peer_id, thread_id, turn, subagent_id, op, None),
            ParsedWait::Event(spec) => self.start_event_wait(peer_id, thread_id, turn, subagent_id, spec),
        }
    }

    pub(super) fn active_waits_for_thread(&self, thread_id: &str) -> usize {
        self.waits.active.iter().filter(|w| w.thread_id == thread_id).count()
            + self
                .waits
                .active_draws
                .iter()
                .filter(|w| w.thread_id == thread_id)
                .count()
    }

    /// Starts an asynchronous, cancellable `crowbar_agent_ops_v1.wait` on
    /// `thread_id`'s Wayland socket (falling back to a pending share alias if
    /// `NotShared`). Polls briefly for an immediate reply or refusal before
    /// parking on Lever's main poll loop so Stop always preempts it promptly.
    pub(in super::super) fn start_draw_wait(
        &mut self,
        peer_id: u64,
        thread_id: &str,
        turn: u64,
        subagent_id: Option<String>,
        op: PendingInputOp,
        answer_share: Option<AnswerShareCtx>,
    ) -> RequestOutcome {
        let site = CaptureSite {
            peer_id,
            thread_id,
            turn,
        };
        self.turns.mark_fulcrum_turn(thread_id.to_string());
        if self.active_waits_for_thread(thread_id) >= MAX_ACTIVE_WAITS_PER_THREAD {
            let msg =
                format!("Too many waits are already active on this thread (limit {MAX_ACTIVE_WAITS_PER_THREAD}).");
            return self.finish_draw_wait_outcome(
                site,
                subagent_id,
                op,
                answer_share,
                Err(FulcrumError::InvalidRequest(msg)),
            );
        }
        let PendingInputOp::Wait {
            ref id,
            wait_ms,
            capture,
        } = op
        else {
            unreachable!("start_draw_wait only handles PendingInputOp::Wait");
        };
        let window_id = id.clone();
        let effective_wait_ms = match (wait_ms, capture) {
            (Some(ms), _) => ms,
            (None, true) => 500,
            (None, false) => 300,
        };
        let wait_ms_u32 = u32::try_from(effective_wait_ms).unwrap_or(u32::MAX);
        let timeout = Duration::from_millis(effective_wait_ms.max(500) + 4000);
        let alias = self.turns.pending_share_alias(thread_id).cloned();

        let primary_path = match self
            .fulcrum_wayland
            .as_mut()
            .map(|mgr| mgr.ensure_thread_socket(thread_id, DRAW_SOCKET_SETUP_TIMEOUT))
        {
            Some(Ok(path)) => {
                self.sync_fulcrum_wayland_generation();
                path
            }
            Some(Err(err)) => {
                self.sync_fulcrum_wayland_generation();
                return self.finish_draw_wait_outcome(
                    site,
                    subagent_id,
                    op,
                    answer_share,
                    Err(FulcrumError::Unavailable(err)),
                );
            }
            None => {
                return self.finish_draw_wait_outcome(
                    site,
                    subagent_id,
                    op,
                    answer_share,
                    Err(FulcrumError::Unavailable("Fulcrum is not configured.".to_string())),
                );
            }
        };

        let mut pending = match PendingDrawWait::start(&primary_path, &window_id, wait_ms_u32, timeout) {
            Ok(p) => p,
            Err(err) => {
                return self.finish_draw_wait_outcome(site, subagent_id, op, answer_share, Err(err));
            }
        };

        match pending.poll_briefly(DRAW_WAIT_BRIEF_POLL) {
            Some(Err(FulcrumError::NotShared)) if let Some(alias_key) = alias => {
                match self.start_draw_wait_on_alias(&alias_key, &window_id, wait_ms_u32, timeout) {
                    Ok((eph, mut alias_pending)) => {
                        if let Some(res) = alias_pending.poll_briefly(DRAW_WAIT_BRIEF_POLL) {
                            self.release_draw_ephemeral_socket(Some(eph));
                            return self.finish_draw_wait_outcome(site, subagent_id, op, answer_share, res);
                        }
                        self.waits.active_draws.push(ActiveDrawWait {
                            peer_id,
                            thread_id: thread_id.to_string(),
                            turn,
                            subagent_id,
                            op,
                            effective_wait_ms,
                            pending: alias_pending,
                            ephemeral_socket: Some(eph),
                            alias_fallback: None,
                            answer_share,
                        });
                        RequestOutcome {
                            reply: None,
                            subscribe: None,
                            broadcasts: Vec::new(),
                        }
                    }
                    Err(err) => self.finish_draw_wait_outcome(site, subagent_id, op, answer_share, Err(err)),
                }
            }
            Some(res) => self.finish_draw_wait_outcome(site, subagent_id, op, answer_share, res),
            None => {
                self.waits.active_draws.push(ActiveDrawWait {
                    peer_id,
                    thread_id: thread_id.to_string(),
                    turn,
                    subagent_id,
                    op,
                    effective_wait_ms,
                    pending,
                    ephemeral_socket: None,
                    alias_fallback: alias,
                    answer_share,
                });
                RequestOutcome {
                    reply: None,
                    subscribe: None,
                    broadcasts: Vec::new(),
                }
            }
        }
    }

    pub(super) fn start_draw_wait_on_alias(
        &mut self,
        alias_key: &str,
        window_id: &str,
        wait_ms: u32,
        timeout: Duration,
    ) -> Result<((u64, u32), PendingDrawWait), FulcrumError> {
        let Some(mgr) = self.fulcrum_wayland.as_mut() else {
            return Err(FulcrumError::Unavailable("Fulcrum is not configured.".to_string()));
        };
        let (eph_id, path) = mgr
            .create_ephemeral_socket(alias_key, DRAW_SOCKET_SETUP_TIMEOUT)
            .map_err(FulcrumError::Unavailable)?;
        let generation = mgr.reconnect_generation();
        self.sync_fulcrum_wayland_generation();
        match PendingDrawWait::start(&path, window_id, wait_ms, timeout) {
            Ok(pending) => Ok(((generation, eph_id), pending)),
            Err(err) => {
                self.release_draw_ephemeral_socket(Some((generation, eph_id)));
                Err(err)
            }
        }
    }

    pub(super) fn release_draw_ephemeral_socket(&mut self, ephemeral_socket: Option<(u64, u32)>) {
        if let Some((generation, id)) = ephemeral_socket
            && let Some(mgr) = self.fulcrum_wayland.as_mut()
            && mgr.reconnect_generation() == generation
        {
            mgr.destroy_ephemeral_socket(id);
        }
    }

    pub(super) fn finish_draw_wait_outcome(
        &mut self,
        site: CaptureSite<'_>,
        subagent_id: Option<String>,
        op: PendingInputOp,
        answer_share: Option<AnswerShareCtx>,
        result: Result<InputDonePayload, FulcrumError>,
    ) -> RequestOutcome {
        let CaptureSite {
            peer_id,
            thread_id,
            turn,
        } = site;
        let Some(ctx) = answer_share else {
            return self.finish_input_op_result(
                InputOpCall {
                    peer_id,
                    thread_id,
                    turn,
                    subagent_id,
                    tool: mcp::TOOL_WAIT,
                },
                op,
                result,
            );
        };
        let kind = op.share_kind();
        let (ok, text) = match result {
            Ok(done) => {
                if op.wants_capture() {
                    return self.start_post_input_capture(
                        site,
                        PostInputOutcome {
                            subagent_id,
                            op,
                            drawn: done.drawn,
                        },
                        Some(ctx),
                    );
                }
                (true, describe_input_done(&op, done.drawn))
            }
            Err(FulcrumError::NotShared) => {
                if let Some(w) = self.turns.waiting_share_mut(&ctx.request_id) {
                    w.resolving = false;
                }
                return error_outcome_for_request(
                    ErrorCode::NotShared,
                    "Fulcrum has no active use share for this thread; answer the share card in the Agent's surface first.",
                    &ctx.request_id,
                );
            }
            Err(err) => (false, format_input_refusal(&err, kind, true)),
        };
        let err_ref = (!ok).then_some(text.as_str());
        let mut broadcasts = self.record_input_act(thread_id, turn, subagent_id.as_deref(), &op, ok, err_ref);
        if let Some(waiting) = self.turns.take_waiting_share(&ctx.request_id) {
            self.pending_peer_replies.push(PeerReply {
                peer_id: waiting.peer_id,
                message: mcp_result(ok, text, None),
                subscribe: None,
            });
            let mut record = waiting.record;
            record.state = ShareRequestState::Answered;
            record.answer = Some(ctx.answer);
            self.turns.heard_from(thread_id);
            broadcasts.push(Broadcast {
                thread_id: thread_id.to_string(),
                message: share_request_event(thread_id, turn, &record),
            });
        } else {
            self.pending_peer_replies.push(PeerReply {
                peer_id,
                message: mcp_result(ok, text, None),
                subscribe: None,
            });
        }
        RequestOutcome {
            reply: Some(ok_reply()),
            subscribe: None,
            broadcasts,
        }
    }

    /// Records a wait that ended at once, as one finished act.
    pub(super) fn record_wait_act(
        &mut self,
        thread_id: &str,
        turn: u64,
        subagent_id: Option<&str>,
        matcher: &EventMatcher,
        ok: bool,
        detail: &str,
    ) -> Vec<Broadcast> {
        let call_id = format!("wait-{}", sys::random_hex(6));
        let state = if ok { ActState::Done } else { ActState::Failed };
        self.upsert_wait_act(
            thread_id,
            turn,
            subagent_id,
            WaitActUpdate {
                call_id: &call_id,
                title: &matcher.act_title(),
                state,
                detail: Some(detail),
            },
        )
    }

    /// Records a wait that Lever has parked as an act that works, so the
    /// thread's record shows what it waits for until the wait ends
    /// (ADR 0052). Returns the act's call ID for [`Self::record_wait_ended`].
    pub(super) fn record_wait_in_progress(
        &mut self,
        thread_id: &str,
        turn: u64,
        subagent_id: Option<&str>,
        matcher: &EventMatcher,
    ) -> (String, Vec<Broadcast>) {
        let call_id = format!("wait-{}", sys::random_hex(6));
        let broadcasts = self.upsert_wait_act(
            thread_id,
            turn,
            subagent_id,
            WaitActUpdate {
                call_id: &call_id,
                title: &matcher.act_title_in_progress(),
                state: ActState::Working,
                detail: None,
            },
        );
        (call_id, broadcasts)
    }

    pub(super) fn record_wait_ended(&mut self, wait: &ActiveWait, ok: bool, detail: &str) -> Vec<Broadcast> {
        let state = if ok { ActState::Done } else { ActState::Failed };
        self.upsert_wait_act(
            &wait.thread_id,
            wait.turn,
            wait.subagent_id.as_deref(),
            WaitActUpdate {
                call_id: &wait.act_call_id,
                title: &wait.matcher.act_title(),
                state,
                detail: Some(detail),
            },
        )
    }

    fn upsert_wait_act(
        &mut self,
        thread_id: &str,
        turn: u64,
        subagent_id: Option<&str>,
        update: WaitActUpdate<'_>,
    ) -> Vec<Broadcast> {
        let WaitActUpdate {
            call_id,
            title,
            state,
            detail,
        } = update;
        if let Some(sub_id) = subagent_id {
            let patch = SubagentActPatch {
                subagent_id: sub_id,
                thread_id,
                harness_call_id: call_id,
                kind: Some("wait"),
                title: Some(title),
                state: Some(&state),
                detail,
                replace_detail: true,
            };
            return match self.store.upsert_subagent_act(&patch, unix_now()) {
                Ok(record) => vec![Broadcast {
                    thread_id: thread_id.to_string(),
                    message: subagent_act_event(thread_id, turn, sub_id, &record),
                }],
                Err(_) => Vec::new(),
            };
        }
        let patch = ActPatch {
            thread_id,
            turn_number: turn,
            harness_call_id: call_id,
            is_new: true,
            kind: Some("wait"),
            title: Some(title),
            state: Some(&state),
            detail,
            replace_detail: true,
        };
        match self.store.upsert_act(&patch, unix_now()) {
            Ok((actual_turn, record)) => vec![Broadcast {
                thread_id: thread_id.to_string(),
                message: act_event(thread_id, actual_turn, &record),
            }],
            Err(_) => Vec::new(),
        }
    }
}
