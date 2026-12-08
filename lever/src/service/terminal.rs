//! Reading shared `foot` terminal windows as plain UTF-8 text (ADR 0046, #529).
//!
//! `foot`'s `pipe-visible` and `pipe-scrollback` bindings run `crowbar-foot-pipe`
//! without telling it which window triggered the binding. Lever therefore keeps
//! at most one terminal read in flight across all `foot` windows (with a bounded
//! FIFO wait queue), notes the exact window before pressing the chord through
//! Fulcrum's Agent keyboard, pairs the helper's incoming `terminal-text` frame on
//! the person socket with that window, caps and fences the output like clipboard
//! text, and records only lightweight `ShareAudit` metadata (never raw terminal
//! text) in SQLite.

use super::Service;
use super::shares::{PendingInputOp, WaitingShare, format_input_refusal, mcp_result_json, normalize_window_id};
use super::wire::{
    Broadcast, PeerReply, RequestOutcome, error_outcome, error_outcome_for_request, share_request_event_json, unix_now,
};
use crate::fulcrum::{self, DesktopWindow, FulcrumError};
use crate::mcp;
use crate::sys;
use crate::terminal_pipe::{SCOPE_SCROLLBACK, SCOPE_VISIBLE};
use crowbar_protocol::lever::{ShareAudit, ShareRequestWire};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Default timeout waiting for `crowbar-foot-pipe` to report back after Lever
/// presses a pipe chord in `foot`.
pub(super) const TERMINAL_READ_TIMEOUT: Duration = Duration::from_secs(2);
/// Shorter drain bound for an abandoned in-flight chord (e.g. thread stopped
/// or tool peer disconnected) so a late helper response is discarded rather
/// than mispaired with the next queued `foot` read.
const ABANDONED_DRAIN_TIMEOUT: Duration = Duration::from_millis(500);
/// Maximum number of additional `read_terminal` calls queued behind the single
/// in-flight `foot` pipe read.
pub(super) const MAX_QUEUED_TERMINAL_READS: usize = 8;

/// Chord bound to `pipe-visible` in `/etc/xdg/foot/foot.ini`.
pub(super) const FOOT_CHORD_VISIBLE: &str = "Ctrl+Print";
/// Chord bound to `pipe-scrollback` in `/etc/xdg/foot/foot.ini`.
pub(super) const FOOT_CHORD_SCROLLBACK: &str = "Ctrl+Shift+Print";

/// One `read_terminal` MCP tool call waiting for its turn or for `foot`'s helper.
#[derive(Clone, Debug)]
pub(super) struct TerminalReadRequest {
    pub(super) peer_id: u64,
    pub(super) thread_id: String,
    pub(super) turn: u64,
    pub(super) subagent_id: Option<String>,
    pub(super) window_id: String,
    pub(super) scope: String,
}

/// The single `foot` pipe read currently in flight (chord already pressed in Fulcrum).
#[derive(Debug)]
pub(super) struct ActiveTerminalRead {
    pub(super) req: TerminalReadRequest,
    pub(super) app_id: String,
    pub(super) title: String,
    pub(super) started_at: Instant,
    pub(super) deadline: Duration,
    /// True when the caller stopped/disconnected after the chord was already
    /// pressed: the slot stays occupied briefly so a late helper frame from
    /// that window is discarded instead of paired with the next queued read.
    pub(super) abandoned: bool,
}

/// Tracks the serialized in-flight `foot` pipe read and bounded wait queue.
pub(super) struct TerminalReadTracker {
    pub(super) active: Option<ActiveTerminalRead>,
    pub(super) queued: VecDeque<TerminalReadRequest>,
    pub(super) timeout: Duration,
}

impl Default for TerminalReadTracker {
    fn default() -> Self {
        Self {
            active: None,
            queued: VecDeque::new(),
            timeout: TERMINAL_READ_TIMEOUT,
        }
    }
}

impl TerminalReadTracker {
    pub(super) fn has_work_for_thread(&self, thread_id: &str) -> bool {
        self.active
            .as_ref()
            .is_some_and(|a| !a.abandoned && a.req.thread_id == thread_id)
            || self.queued.iter().any(|q| q.thread_id == thread_id)
    }

    pub(super) fn has_work_for_turn(&self, thread_id: &str, turn: u64) -> bool {
        self.active
            .as_ref()
            .is_some_and(|a| !a.abandoned && a.req.thread_id == thread_id && a.req.turn == turn)
            || self.queued.iter().any(|q| q.thread_id == thread_id && q.turn == turn)
    }

    pub(super) fn next_timeout(&self) -> Option<Duration> {
        self.active
            .as_ref()
            .map(|a| a.deadline.saturating_sub(a.started_at.elapsed()))
    }

    pub(super) fn active_is_overdue(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|a| a.started_at.elapsed() >= a.deadline)
    }
}

/// Returns `true` when `app_id` belongs to `foot`.
pub(super) fn is_foot_app_id(app_id: &str) -> bool {
    matches!(app_id.trim().to_ascii_lowercase().as_str(), "foot" | "footclient")
}

/// Returns `true` when a `key` tool specification matches one of the two
/// `foot` pipe chords (`Control+Print` or `Control+Shift+Print`, under any of
/// Fulcrum's modifier/key synonyms). Refused while a `read_terminal` is in
/// flight so another thread's `key` tool cannot inject a helper frame into the
/// active read.
pub(super) fn is_foot_pipe_chord(spec: &str) -> bool {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return false;
    }
    let parts: Vec<&str> = trimmed.split('+').map(str::trim).filter(|p| !p.is_empty()).collect();
    if parts.len() < 2 {
        return false;
    }
    let Some(main_key) = parts.last().map(|s| s.to_ascii_lowercase()) else {
        return false;
    };
    if !matches!(main_key.as_str(), "print" | "sys_req") {
        return false;
    }
    let mut has_ctrl = false;
    for part in &parts[..parts.len() - 1] {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" | "control_l" | "lctrl" => has_ctrl = true,
            "shift" | "shift_l" | "lshift" => {}
            _ => return false,
        }
    }
    has_ctrl
}

fn chord_for_scope(scope: &str) -> &'static str {
    if scope == SCOPE_SCROLLBACK {
        FOOT_CHORD_SCROLLBACK
    } else {
        FOOT_CHORD_VISIBLE
    }
}

fn non_foot_error(window_id: &str, app_id: &str) -> String {
    let label = app_id.trim();
    if label.is_empty() {
        format!(
            "Window {window_id} is not a foot terminal; only foot windows can be read as text. Use capture(id=\"{window_id}\") instead."
        )
    } else {
        format!(
            "Window {window_id} ({label}) is not a foot terminal; only foot windows can be read as text. Use capture(id=\"{window_id}\") instead."
        )
    }
}

fn timeout_error(window_id: &str, scope: &str) -> String {
    if scope == SCOPE_SCROLLBACK {
        format!(
            "Timed out waiting for foot window {window_id} to return scrollback text. foot ignores pipe-scrollback while a full-screen program (such as vim, less, or htop) is running, or if its key bindings were changed. Try read_terminal with scope=\"visible\", or use capture(id=\"{window_id}\") instead."
        )
    } else {
        format!(
            "Timed out waiting for foot window {window_id} to return visible terminal text (foot's pipe-visible binding may have been changed or the window stopped responding). Use capture(id=\"{window_id}\") instead."
        )
    }
}

/// Parses and validates arguments for the `read_terminal` MCP tool.
pub(super) fn parse_read_terminal_args(arguments: &Value) -> Result<(String, String), String> {
    let map = arguments
        .as_object()
        .ok_or_else(|| "read_terminal arguments must be a JSON object.".to_string())?;
    if let Some(extra) = map.keys().find(|k| !matches!(k.as_str(), "id" | "scope")) {
        return Err(format!("read_terminal does not accept the '{extra}' argument."));
    }
    let id = map
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "read_terminal requires a non-empty string 'id' argument.".to_string())?
        .to_string();
    if id.len() > 64 {
        return Err("read_terminal 'id' exceeds 64 bytes.".to_string());
    }
    if !super::coords::is_valid_window_id(&id) {
        return Err(format!(
            "{id:?} is not a window ID (window IDs look like \"0x5\" from desktop_context). Call desktop_context to find a foot window ID first."
        ));
    }
    let scope = match map.get("scope") {
        None | Some(Value::Null) => SCOPE_VISIBLE.to_string(),
        Some(Value::String(s)) if matches!(s.as_str(), SCOPE_VISIBLE | SCOPE_SCROLLBACK) => s.clone(),
        _ => {
            return Err(format!(
                "read_terminal 'scope' must be '{SCOPE_VISIBLE}' or '{SCOPE_SCROLLBACK}'."
            ));
        }
    };
    Ok((id, scope))
}

impl Service {
    /// Overrides the timeout for waiting on `crowbar-foot-pipe` (for tests).
    pub fn set_terminal_read_timeout_for_test(&mut self, timeout: Duration) {
        self.terminal_reads.timeout = timeout;
    }

    fn resolve_foot_window(&mut self, window_id: &str) -> Result<DesktopWindow, String> {
        if self.fulcrum_wayland.is_none() {
            return Err("Terminal reading is not available right now: Fulcrum is not connected.".to_string());
        }
        let Some(snapshot) = self.fetch_fulcrum_snapshot() else {
            return Err(
                "Terminal reading is not available right now: could not query open windows from Fulcrum.".to_string(),
            );
        };
        let norm = normalize_window_id(window_id);
        let Some(win) = snapshot
            .windows
            .into_iter()
            .find(|w| normalize_window_id(&w.id) == norm)
        else {
            return Err(format!(
                "Window {window_id} is no longer open or cannot be targeted. Call desktop_context to see the current windows."
            ));
        };
        if !is_foot_app_id(&win.app_id) {
            return Err(non_foot_error(window_id, &win.app_id));
        }
        Ok(win)
    }

    fn press_foot_pipe_chord(&mut self, thread_id: &str, window_id: &str, scope: &str) -> Result<(), FulcrumError> {
        let alias = self.turns.pending_share_aliases.get(thread_id).cloned();
        let key = chord_for_scope(scope);
        let timeout = Duration::from_secs(4);
        let op = crate::agent_ops::ThreadInputOp::Key {
            window_id,
            key,
            wait_ms: 0,
        };
        match self.with_thread_wayland_socket(thread_id, thread_id, |path| {
            crate::agent_ops::send_input_op_on_socket(path, &op, timeout)
        }) {
            Ok(_) => Ok(()),
            Err(FulcrumError::NotShared) if let Some(alias_key) = alias.as_deref() => self
                .with_thread_wayland_socket(thread_id, alias_key, |path| {
                    crate::agent_ops::send_input_op_on_socket(path, &op, timeout)
                })
                .map(|_| ()),
            Err(err) => Err(err),
        }
    }

    /// Probes whether `thread_id` currently holds a `use_window` grant on
    /// `window_id` before queueing behind an in-flight read. Uses a zero-ms
    /// `wait` op so no keystroke is sent; if the person has stepped in on
    /// that window, Fulcrum returns `stepped-in` and the read fails cleanly.
    fn verify_foot_use_share(&mut self, thread_id: &str, window_id: &str) -> Result<(), FulcrumError> {
        let alias = self.turns.pending_share_aliases.get(thread_id).cloned();
        let timeout = Duration::from_secs(4);
        let op = crate::agent_ops::ThreadInputOp::Wait { window_id, wait_ms: 0 };
        match self.with_thread_wayland_socket(thread_id, thread_id, |path| {
            crate::agent_ops::send_input_op_on_socket(path, &op, timeout)
        }) {
            Ok(_) => Ok(()),
            Err(FulcrumError::NotShared) if let Some(alias_key) = alias.as_deref() => self
                .with_thread_wayland_socket(thread_id, alias_key, |path| {
                    crate::agent_ops::send_input_op_on_socket(path, &op, timeout)
                })
                .map(|_| ()),
            Err(err) => Err(err),
        }
    }

    fn pause_read_terminal_for_share(&mut self, req: TerminalReadRequest) -> Broadcast {
        let target = Some(req.window_id.clone());
        let label = self.resolve_share_request_label(&req.thread_id, "use_window", target.as_deref());
        let share_id = format!("sh-{}", sys::random_hex(6));
        let record = ShareRequestWire {
            id: share_id.clone(),
            kind: "use_window".to_string(),
            target: target.clone(),
            label,
            state: "waiting".to_string(),
            answer: None,
        };
        let thread_id = req.thread_id.clone();
        let turn = req.turn;
        let op = PendingInputOp::ReadTerminal {
            id: req.window_id,
            scope: req.scope,
        };
        self.turns.waiting_shares.insert(
            share_id.clone(),
            WaitingShare {
                id: share_id,
                peer_id: req.peer_id,
                thread_id: thread_id.clone(),
                turn,
                subagent_id: req.subagent_id,
                kind: "use_window".to_string(),
                target,
                tool: mcp::TOOL_READ_TERMINAL.to_string(),
                input_op: Some(op),
                record: record.clone(),
                created_at: Instant::now(),
                resolving: false,
            },
        );
        Broadcast {
            thread_id: thread_id.clone(),
            message: share_request_event_json(&thread_id, turn, &record),
        }
    }

    /// Handles MCP `read_terminal` tool calls.
    pub(super) fn handle_mcp_read_terminal(
        &mut self,
        peer_id: u64,
        thread_id: &str,
        turn: u64,
        subagent_id: Option<String>,
        window_id: String,
        scope: String,
    ) -> RequestOutcome {
        self.turns.fulcrum_turn_active.insert(thread_id.to_string());
        let win = match self.resolve_foot_window(&window_id) {
            Ok(win) => win,
            Err(msg) => {
                return RequestOutcome {
                    reply: Some(mcp_result_json(false, msg, None)),
                    subscribe: None,
                    broadcasts: Vec::new(),
                };
            }
        };

        let req = TerminalReadRequest {
            peer_id,
            thread_id: thread_id.to_string(),
            turn,
            subagent_id,
            window_id,
            scope,
        };

        if self.terminal_reads.active.is_some() {
            if self.terminal_reads.queued.len() >= MAX_QUEUED_TERMINAL_READS {
                return RequestOutcome {
                    reply: Some(mcp_result_json(
                        false,
                        "Too many terminal reads are already queued; wait a moment and try again.".to_string(),
                        None,
                    )),
                    subscribe: None,
                    broadcasts: Vec::new(),
                };
            }
            self.terminal_reads.queued.push_back(req);
            return RequestOutcome {
                reply: None,
                subscribe: None,
                broadcasts: Vec::new(),
            };
        }

        match self.press_foot_pipe_chord(&req.thread_id, &req.window_id, &req.scope) {
            Ok(()) => {
                let deadline = self.terminal_reads.timeout;
                self.terminal_reads.active = Some(ActiveTerminalRead {
                    req,
                    app_id: win.app_id,
                    title: win.title,
                    started_at: Instant::now(),
                    deadline,
                    abandoned: false,
                });
                RequestOutcome {
                    reply: None,
                    subscribe: None,
                    broadcasts: Vec::new(),
                }
            }
            Err(FulcrumError::NotShared) => {
                if self.surface_peers.is_empty() {
                    let msg = format_input_refusal(&FulcrumError::NotShared, "use_window", false);
                    return RequestOutcome {
                        reply: Some(mcp_result_json(false, msg, None)),
                        subscribe: None,
                        broadcasts: Vec::new(),
                    };
                }
                let broadcast = self.pause_read_terminal_for_share(req);
                RequestOutcome {
                    reply: None,
                    subscribe: None,
                    broadcasts: vec![broadcast],
                }
            }
            Err(err) => {
                let msg = format_input_refusal(&err, "use_window", true);
                RequestOutcome {
                    reply: Some(mcp_result_json(false, msg, None)),
                    subscribe: None,
                    broadcasts: Vec::new(),
                }
            }
        }
    }

    /// Resumes a paused `read_terminal` inline share request once the person
    /// grants `"once"` or `"allowance"`.
    pub(super) fn handle_answer_share_read_terminal(
        &mut self,
        request_id: &str,
        thread_id: &str,
        answer: &str,
        window_id: &str,
        scope: &str,
    ) -> RequestOutcome {
        let win = match self.resolve_foot_window(window_id) {
            Ok(win) => win,
            Err(msg) => {
                let Some(waiting) = self.turns.waiting_shares.remove(request_id) else {
                    return error_outcome_for_request("no-request", "That share request no longer waits.", request_id);
                };
                let turn = waiting.turn;
                self.pending_peer_replies.push(PeerReply {
                    peer_id: waiting.peer_id,
                    message: mcp_result_json(false, msg, None),
                    subscribe: None,
                });
                let mut record = waiting.record;
                record.state = "answered".to_string();
                record.answer = Some(answer.to_string());
                self.turns.heard_from(thread_id);
                return RequestOutcome {
                    reply: Some(json!({ "reply": "ok" })),
                    subscribe: None,
                    broadcasts: vec![Broadcast {
                        thread_id: thread_id.to_string(),
                        message: share_request_event_json(thread_id, turn, &record),
                    }],
                };
            }
        };

        if self.terminal_reads.active.is_some() {
            // Verify Fulcrum's grant before answering the share card so unverified answer-share cannot bypass Fulcrum.
            match self.verify_foot_use_share(thread_id, window_id) {
                Ok(()) => {
                    let Some(waiting) = self.turns.waiting_shares.remove(request_id) else {
                        return error_outcome_for_request(
                            "no-request",
                            "That share request no longer waits.",
                            request_id,
                        );
                    };
                    let turn = waiting.turn;
                    if self.terminal_reads.queued.len() >= MAX_QUEUED_TERMINAL_READS {
                        self.pending_peer_replies.push(PeerReply {
                            peer_id: waiting.peer_id,
                            message: mcp_result_json(
                                false,
                                "Too many terminal reads are already queued; wait a moment and try again.".to_string(),
                                None,
                            ),
                            subscribe: None,
                        });
                    } else {
                        self.terminal_reads.queued.push_back(TerminalReadRequest {
                            peer_id: waiting.peer_id,
                            thread_id: thread_id.to_string(),
                            turn,
                            subagent_id: waiting.subagent_id,
                            window_id: window_id.to_string(),
                            scope: scope.to_string(),
                        });
                    }
                    let mut record = waiting.record;
                    record.state = "answered".to_string();
                    record.answer = Some(answer.to_string());
                    self.turns.heard_from(thread_id);
                    return RequestOutcome {
                        reply: Some(json!({ "reply": "ok" })),
                        subscribe: None,
                        broadcasts: vec![Broadcast {
                            thread_id: thread_id.to_string(),
                            message: share_request_event_json(thread_id, turn, &record),
                        }],
                    };
                }
                Err(FulcrumError::NotShared) => {
                    return error_outcome_for_request(
                        "not-shared",
                        "Fulcrum has no active use share for this thread; answer the share card in the Agent's surface first.",
                        request_id,
                    );
                }
                Err(err) => {
                    let Some(waiting) = self.turns.waiting_shares.remove(request_id) else {
                        return error_outcome_for_request(
                            "no-request",
                            "That share request no longer waits.",
                            request_id,
                        );
                    };
                    let turn = waiting.turn;
                    let msg = format_input_refusal(&err, "use_window", true);
                    self.pending_peer_replies.push(PeerReply {
                        peer_id: waiting.peer_id,
                        message: mcp_result_json(false, msg, None),
                        subscribe: None,
                    });
                    let mut record = waiting.record;
                    record.state = "answered".to_string();
                    record.answer = Some(answer.to_string());
                    self.turns.heard_from(thread_id);
                    return RequestOutcome {
                        reply: Some(json!({ "reply": "ok" })),
                        subscribe: None,
                        broadcasts: vec![Broadcast {
                            thread_id: thread_id.to_string(),
                            message: share_request_event_json(thread_id, turn, &record),
                        }],
                    };
                }
            }
        }

        match self.press_foot_pipe_chord(thread_id, window_id, scope) {
            Ok(()) => {
                let Some(waiting) = self.turns.waiting_shares.remove(request_id) else {
                    return error_outcome_for_request("no-request", "That share request no longer waits.", request_id);
                };
                let turn = waiting.turn;
                let deadline = self.terminal_reads.timeout;
                self.terminal_reads.active = Some(ActiveTerminalRead {
                    req: TerminalReadRequest {
                        peer_id: waiting.peer_id,
                        thread_id: thread_id.to_string(),
                        turn,
                        subagent_id: waiting.subagent_id,
                        window_id: window_id.to_string(),
                        scope: scope.to_string(),
                    },
                    app_id: win.app_id,
                    title: win.title,
                    started_at: Instant::now(),
                    deadline,
                    abandoned: false,
                });
                let mut record = waiting.record;
                record.state = "answered".to_string();
                record.answer = Some(answer.to_string());
                self.turns.heard_from(thread_id);
                RequestOutcome {
                    reply: Some(json!({ "reply": "ok" })),
                    subscribe: None,
                    broadcasts: vec![Broadcast {
                        thread_id: thread_id.to_string(),
                        message: share_request_event_json(thread_id, turn, &record),
                    }],
                }
            }
            Err(FulcrumError::NotShared) => error_outcome_for_request(
                "not-shared",
                "Fulcrum has no active use share for this thread; answer the share card in the Agent's surface first.",
                request_id,
            ),
            Err(err) => {
                let Some(waiting) = self.turns.waiting_shares.remove(request_id) else {
                    return error_outcome_for_request("no-request", "That share request no longer waits.", request_id);
                };
                let turn = waiting.turn;
                let msg = format_input_refusal(&err, "use_window", true);
                self.pending_peer_replies.push(PeerReply {
                    peer_id: waiting.peer_id,
                    message: mcp_result_json(false, msg, None),
                    subscribe: None,
                });
                let mut record = waiting.record;
                record.state = "answered".to_string();
                record.answer = Some(answer.to_string());
                self.turns.heard_from(thread_id);
                RequestOutcome {
                    reply: Some(json!({ "reply": "ok" })),
                    subscribe: None,
                    broadcasts: vec![Broadcast {
                        thread_id: thread_id.to_string(),
                        message: share_request_event_json(thread_id, turn, &record),
                    }],
                }
            }
        }
    }

    /// Handles `op: "terminal-text"` sent by `crowbar-foot-pipe` on Lever's
    /// person socket, pairing it with the single in-flight `foot` read.
    pub(super) fn handle_terminal_text(&mut self, value: &Value) -> RequestOutcome {
        let Some(obj) = value.as_object() else {
            return error_outcome("invalid-request", "Expected a JSON object.");
        };
        let Some(scope) = obj
            .get("scope")
            .and_then(Value::as_str)
            .filter(|s| matches!(*s, SCOPE_VISIBLE | SCOPE_SCROLLBACK))
        else {
            return error_outcome(
                "invalid-request",
                "terminal-text requires scope 'visible' or 'scrollback'.",
            );
        };
        let Some(text) = obj.get("text").and_then(Value::as_str) else {
            return error_outcome("invalid-request", "terminal-text requires a string text field.");
        };
        let truncated = match obj.get("truncated") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            _ => return error_outcome("invalid-request", "terminal-text truncated must be a boolean."),
        };
        let total_bytes = match obj.get("total_bytes") {
            None | Some(Value::Null) => text.len() as u64,
            Some(v) => match v.as_u64() {
                Some(n) => n,
                None => return error_outcome("invalid-request", "terminal-text total_bytes must be an integer."),
            },
        };

        let matches_active = self
            .terminal_reads
            .active
            .as_ref()
            .is_some_and(|a| a.req.scope == scope);
        if !matches_active {
            // Ignore unsolicited or mismatched-scope pipe output (e.g., manual chord press) without storing.
            return RequestOutcome {
                reply: Some(json!({ "reply": "ok", "accepted": false })),
                subscribe: None,
                broadcasts: Vec::new(),
            };
        }

        let Some(active) = self.terminal_reads.active.take() else {
            return RequestOutcome {
                reply: Some(json!({ "reply": "ok", "accepted": false })),
                subscribe: None,
                broadcasts: Vec::new(),
            };
        };
        if active.abandoned {
            let broadcasts = self.advance_terminal_read_queue();
            return RequestOutcome {
                reply: Some(json!({ "reply": "ok", "accepted": false })),
                subscribe: None,
                broadcasts,
            };
        }

        let (fenced, was_truncated) = fulcrum::format_shared_terminal_text(text, scope, truncated);
        let bytes = total_bytes.max(text.len() as u64);
        let mime = if bytes == 0 && text.is_empty() {
            "empty".to_string()
        } else {
            format!("text/plain;scope={scope}")
        };
        let audit = ShareAudit {
            kind: "window".to_string(),
            target: Some(active.req.window_id.clone()),
            title: (!active.title.is_empty()).then_some(active.title),
            app_id: (!active.app_id.is_empty()).then_some(active.app_id),
            width: None,
            height: None,
            scale: None,
            mime,
            bytes,
            truncated: was_truncated,
            timestamp: unix_now(),
        };
        self.turns
            .record_share_audit(&active.req.thread_id, "terminal", audit, Some(&fenced), None);
        self.turns.heard_from(&active.req.thread_id);
        self.pending_peer_replies.push(PeerReply {
            peer_id: active.req.peer_id,
            message: mcp_result_json(true, fenced, None),
            subscribe: None,
        });
        let broadcasts = self.advance_terminal_read_queue();
        RequestOutcome {
            reply: Some(json!({ "reply": "ok", "accepted": true })),
            subscribe: None,
            broadcasts,
        }
    }

    /// Expires an unanswered in-flight `foot` read once its deadline passes.
    /// A live read that times out enters the short `abandoned` drain period
    /// before advancing the queue, so a late helper frame from that window is
    /// discarded rather than paired with the next queued `foot` window. Once
    /// the drain window expires, the next queued read starts.
    pub(super) fn expire_terminal_reads(&mut self) -> Vec<Broadcast> {
        if !self.terminal_reads.active_is_overdue() {
            return Vec::new();
        }
        let Some(mut active) = self.terminal_reads.active.take() else {
            return Vec::new();
        };
        if !active.abandoned {
            let msg = timeout_error(&active.req.window_id, &active.req.scope);
            self.turns.heard_from(&active.req.thread_id);
            self.pending_peer_replies.push(PeerReply {
                peer_id: active.req.peer_id,
                message: mcp_result_json(false, msg, None),
                subscribe: None,
            });
            active.abandoned = true;
            let drain = ABANDONED_DRAIN_TIMEOUT.min(self.terminal_reads.timeout);
            active.deadline = active.started_at.elapsed().saturating_add(drain);
            self.terminal_reads.active = Some(active);
            return Vec::new();
        }
        self.advance_terminal_read_queue()
    }

    /// Cancels any active or queued `read_terminal` calls matching `which`.
    /// An already-pressed active chord is marked `abandoned` and given a short
    /// drain window so a late helper frame from that window is discarded instead
    /// of paired with the next queued `foot` window.
    pub(super) fn cancel_terminal_reads(
        &mut self,
        which: impl Fn(&TerminalReadRequest) -> bool,
        reason: &str,
        notify_peers: bool,
    ) {
        let mut remaining = VecDeque::with_capacity(self.terminal_reads.queued.len());
        while let Some(req) = self.terminal_reads.queued.pop_front() {
            if which(&req) {
                if notify_peers {
                    self.turns.heard_from(&req.thread_id);
                    self.pending_peer_replies.push(PeerReply {
                        peer_id: req.peer_id,
                        message: mcp_result_json(false, reason.to_string(), None),
                        subscribe: None,
                    });
                }
            } else {
                remaining.push_back(req);
            }
        }
        self.terminal_reads.queued = remaining;

        if let Some(active) = self.terminal_reads.active.as_mut()
            && !active.abandoned
            && which(&active.req)
        {
            active.abandoned = true;
            let drain = ABANDONED_DRAIN_TIMEOUT.min(self.terminal_reads.timeout);
            let elapsed = active.started_at.elapsed();
            active.deadline = active.deadline.min(elapsed.saturating_add(drain));
            if notify_peers {
                self.turns.heard_from(&active.req.thread_id);
                self.pending_peer_replies.push(PeerReply {
                    peer_id: active.req.peer_id,
                    message: mcp_result_json(false, reason.to_string(), None),
                    subscribe: None,
                });
            }
        }
    }

    fn advance_terminal_read_queue(&mut self) -> Vec<Broadcast> {
        let mut broadcasts = Vec::new();
        while self.terminal_reads.active.is_none() {
            let Some(req) = self.terminal_reads.queued.pop_front() else {
                break;
            };
            let win = match self.resolve_foot_window(&req.window_id) {
                Ok(win) => win,
                Err(msg) => {
                    self.turns.heard_from(&req.thread_id);
                    self.pending_peer_replies.push(PeerReply {
                        peer_id: req.peer_id,
                        message: mcp_result_json(false, msg, None),
                        subscribe: None,
                    });
                    continue;
                }
            };
            match self.press_foot_pipe_chord(&req.thread_id, &req.window_id, &req.scope) {
                Ok(()) => {
                    let deadline = self.terminal_reads.timeout;
                    self.terminal_reads.active = Some(ActiveTerminalRead {
                        req,
                        app_id: win.app_id,
                        title: win.title,
                        started_at: Instant::now(),
                        deadline,
                        abandoned: false,
                    });
                }
                Err(FulcrumError::NotShared) => {
                    if self.surface_peers.is_empty() {
                        let msg = format_input_refusal(&FulcrumError::NotShared, "use_window", false);
                        self.turns.heard_from(&req.thread_id);
                        self.pending_peer_replies.push(PeerReply {
                            peer_id: req.peer_id,
                            message: mcp_result_json(false, msg, None),
                            subscribe: None,
                        });
                    } else {
                        broadcasts.push(self.pause_read_terminal_for_share(req));
                    }
                }
                Err(err) => {
                    let msg = format_input_refusal(&err, "use_window", true);
                    self.turns.heard_from(&req.thread_id);
                    self.pending_peer_replies.push(PeerReply {
                        peer_id: req.peer_id,
                        message: mcp_result_json(false, msg, None),
                        subscribe: None,
                    });
                }
            }
        }
        broadcasts
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parse_read_terminal_args_validates_window_id_and_scope() {
        assert_eq!(
            parse_read_terminal_args(&json!({ "id": "0x2a" })).unwrap(),
            ("0x2a".to_string(), "visible".to_string())
        );
        assert_eq!(
            parse_read_terminal_args(&json!({ "id": "0x2a", "scope": "scrollback" })).unwrap(),
            ("0x2a".to_string(), "scrollback".to_string())
        );
        assert!(parse_read_terminal_args(&json!({ "id": "Virtual-1" })).is_err());
        assert!(parse_read_terminal_args(&json!({ "id": "0x2a", "scope": "all" })).is_err());
        assert!(parse_read_terminal_args(&json!({ "id": "0x2a", "extra": 1 })).is_err());
        assert!(parse_read_terminal_args(&json!({})).is_err());
    }

    #[test]
    fn is_foot_app_id_matches_only_foot() {
        assert!(is_foot_app_id("foot"));
        assert!(is_foot_app_id("footclient"));
        assert!(is_foot_app_id("FOOT"));
        assert!(!is_foot_app_id("com.crowbaros.StudioSettings"));
        assert!(!is_foot_app_id("chromium"));
        assert!(!is_foot_app_id("foot-wrapper"));
    }

    #[test]
    fn is_foot_pipe_chord_matches_both_pipe_chords_across_aliases() {
        assert!(is_foot_pipe_chord("Control+Print"));
        assert!(is_foot_pipe_chord("Ctrl+Print"));
        assert!(is_foot_pipe_chord("Control+Shift+Print"));
        assert!(is_foot_pipe_chord("Shift+Ctrl+Print"));
        assert!(is_foot_pipe_chord("control_l + lshift + print"));
        assert!(is_foot_pipe_chord("Ctrl+Sys_Req"));
        assert!(!is_foot_pipe_chord("Print"));
        assert!(!is_foot_pipe_chord("Shift+Print"));
        assert!(!is_foot_pipe_chord("Alt+Print"));
        assert!(!is_foot_pipe_chord("Control+Alt+Print"));
        assert!(!is_foot_pipe_chord("Super+Control+Print"));
        assert!(!is_foot_pipe_chord("Ctrl+c"));
        assert!(!is_foot_pipe_chord(""));
    }
}
