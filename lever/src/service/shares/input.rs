use super::super::Service;
use super::super::coords::map_capture_point;
use super::super::wire::{
    Broadcast, RequestOutcome, act_event, mcp_result, share_request_event, subagent_act_event, unix_now,
};
use super::{
    CaptureSite, InputOpCall, PostInputOutcome, VisualCaptureRequest, WaitingShare, ZoomRegion, share_kind_noun,
    share_locked_message, share_unavailable_message,
};
use crate::fulcrum::{self, CapturePayload, ClipboardPayload, FulcrumError, InputDonePayload, SelectionPayload};
use crate::mcp;
use crate::store::{ActPatch, SubagentActPatch};
use crate::sys;
use crate::wayland::UnchangedCapture;
use crowbar_protocol::lever::{ActState, McpImageBlock, ShareAudit, ShareRequestState, ShareRequestWire};
use std::time::{Duration, Instant};

/// A parsed input or zoom tool call stored while waiting on an inline Share card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) enum PendingInputOp {
    Click {
        id: String,
        x: i32,
        y: i32,
        button: String,
        count: u32,
        wait_ms: Option<u64>,
        capture: bool,
    },
    Drag {
        id: String,
        from_x: i32,
        from_y: i32,
        to_x: i32,
        to_y: i32,
        button: String,
        wait_ms: Option<u64>,
        capture: bool,
    },
    Scroll {
        id: String,
        x: i32,
        y: i32,
        dx: i32,
        dy: i32,
        wait_ms: Option<u64>,
        capture: bool,
    },
    Type {
        id: String,
        text: String,
        wait_ms: Option<u64>,
        capture: bool,
    },
    Key {
        id: String,
        key: String,
        wait_ms: Option<u64>,
        capture: bool,
    },
    Wait {
        id: String,
        wait_ms: Option<u64>,
        capture: bool,
    },
    Zoom {
        id: String,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    },
    ReadTerminal {
        id: String,
        scope: String,
    },
}

impl PendingInputOp {
    pub(in super::super) fn window_id(&self) -> &str {
        match self {
            Self::Click { id, .. }
            | Self::Drag { id, .. }
            | Self::Scroll { id, .. }
            | Self::Type { id, .. }
            | Self::Key { id, .. }
            | Self::Wait { id, .. }
            | Self::Zoom { id, .. }
            | Self::ReadTerminal { id, .. } => id,
        }
    }

    pub(in super::super) fn share_kind(&self) -> &'static str {
        match self {
            Self::Zoom { .. } => "window",
            _ => "use_window",
        }
    }

    pub(in super::super) fn wants_capture(&self) -> bool {
        match self {
            Self::Click { capture, .. }
            | Self::Drag { capture, .. }
            | Self::Scroll { capture, .. }
            | Self::Type { capture, .. }
            | Self::Key { capture, .. }
            | Self::Wait { capture, .. } => *capture,
            Self::Zoom { .. } | Self::ReadTerminal { .. } => false,
        }
    }
}

fn format_mcp_clipboard(payload: ClipboardPayload, now: i64) -> (String, Option<McpImageBlock>, ShareAudit) {
    match payload {
        ClipboardPayload::Empty => (
            "The clipboard is currently empty.".to_string(),
            None,
            ShareAudit {
                kind: "clipboard".to_string(),
                target: None,
                title: None,
                app_id: None,
                width: None,
                height: None,
                scale: None,
                mime: "empty".to_string(),
                bytes: 0,
                truncated: false,
                timestamp: now,
            },
        ),
        ClipboardPayload::Text {
            mime,
            text,
            bytes,
            truncated,
        } => {
            let body = if truncated {
                format!("{text}\n[Truncated at 64 KiB]")
            } else {
                text
            };
            (
                body,
                None,
                ShareAudit {
                    kind: "clipboard".to_string(),
                    target: None,
                    title: None,
                    app_id: None,
                    width: None,
                    height: None,
                    scale: None,
                    mime,
                    bytes: bytes as u64,
                    truncated,
                    timestamp: now,
                },
            )
        }
        ClipboardPayload::Image {
            mime,
            data_base64,
            bytes,
        } => (
            format!("Shared clipboard image ({mime}, {bytes} bytes)."),
            Some(McpImageBlock {
                data: data_base64,
                mime_type: mime.clone(),
            }),
            ShareAudit {
                kind: "clipboard".to_string(),
                target: None,
                title: None,
                app_id: None,
                width: None,
                height: None,
                scale: None,
                mime,
                bytes: bytes as u64,
                truncated: false,
                timestamp: now,
            },
        ),
    }
}

fn format_mcp_selection(payload: SelectionPayload, now: i64) -> (String, ShareAudit) {
    match payload {
        SelectionPayload::Empty => (
            "The primary selection is currently empty.".to_string(),
            ShareAudit {
                kind: "selection".to_string(),
                target: None,
                title: None,
                app_id: None,
                width: None,
                height: None,
                scale: None,
                mime: "empty".to_string(),
                bytes: 0,
                truncated: false,
                timestamp: now,
            },
        ),
        SelectionPayload::Text {
            mime,
            text,
            bytes,
            truncated,
        } => {
            let body = if truncated {
                format!("{text}\n[Truncated at 64 KiB]")
            } else {
                text
            };
            (
                body,
                ShareAudit {
                    kind: "selection".to_string(),
                    target: None,
                    title: None,
                    app_id: None,
                    width: None,
                    height: None,
                    scale: None,
                    mime,
                    bytes: bytes as u64,
                    truncated,
                    timestamp: now,
                },
            )
        }
    }
}

pub(in super::super) fn format_mcp_capture(
    payload: CapturePayload,
    now: i64,
) -> (String, Option<McpImageBlock>, ShareAudit) {
    let summary = fulcrum::format_capture_summary(fulcrum::CaptureMeta {
        kind: &payload.kind,
        target: Some(&payload.target),
        app_id: payload.app_id.as_deref(),
        title: payload.title.as_deref(),
        width: Some(payload.width),
        height: Some(payload.height),
        scale: Some(payload.scale),
        mime: Some(&payload.mime),
    });
    let text = format!("Captured {summary} ({} bytes).", payload.bytes);
    let image = Some(McpImageBlock {
        data: payload.data_base64,
        mime_type: payload.mime.clone(),
    });
    let audit = ShareAudit {
        kind: payload.kind,
        target: Some(payload.target),
        title: payload.title,
        app_id: payload.app_id,
        width: Some(payload.width),
        height: Some(payload.height),
        scale: Some(payload.scale),
        mime: payload.mime,
        bytes: payload.bytes as u64,
        truncated: false,
        timestamp: now,
    };
    (text, image, audit)
}

pub(in super::super) fn format_mcp_unchanged(
    unchanged: UnchangedCapture,
    now: i64,
) -> (String, Option<McpImageBlock>, ShareAudit) {
    let text = fulcrum::format_unchanged_capture(
        &unchanged.kind,
        &unchanged.target,
        unchanged.app_id.as_deref(),
        unchanged.title.as_deref(),
    );
    let audit = ShareAudit {
        kind: unchanged.kind,
        target: Some(unchanged.target),
        title: unchanged.title,
        app_id: unchanged.app_id,
        width: None,
        height: None,
        scale: None,
        mime: "unchanged".to_string(),
        bytes: 0,
        truncated: false,
        timestamp: now,
    };
    (text, None, audit)
}

fn effective_wait_ms(wait_ms: Option<u64>, capture: bool, is_wait: bool) -> u32 {
    let ms = match (wait_ms, capture) {
        (Some(ms), _) => ms,
        (None, true) => 500,
        (None, false) if is_wait => 300,
        (None, false) => 0,
    };
    u32::try_from(ms).unwrap_or(u32::MAX)
}

impl Service {
    pub(super) fn read_share_from_fulcrum(
        &mut self,
        thread_id: &str,
        tool: &str,
        target: Option<&str>,
        token: Option<&str>,
    ) -> Result<(String, Option<McpImageBlock>, ShareAudit), FulcrumError> {
        let alias = self.turns.pending_share_alias(thread_id).cloned();
        if self.fulcrum_wayland.is_none() {
            return Err(FulcrumError::Unavailable("Fulcrum is not configured.".to_string()));
        }
        let now = unix_now();
        match tool {
            mcp::TOOL_READ_CLIPBOARD => {
                let source = target.filter(|s| *s == "agent");
                let res = match self.with_thread_wayland_socket(thread_id, thread_id, |path| {
                    crate::agent_ops::read_clipboard_on_socket(path, false, token, source, fulcrum::SHARE_READ_TIMEOUT)
                }) {
                    Ok(ok) => Ok(ok),
                    Err(FulcrumError::NotShared)
                        if let Some(alias_key) = alias.as_deref()
                            && source.is_none() =>
                    {
                        self.with_thread_wayland_socket(thread_id, alias_key, |path| {
                            crate::agent_ops::read_clipboard_on_socket(
                                path,
                                false,
                                token,
                                None,
                                fulcrum::SHARE_READ_TIMEOUT,
                            )
                        })
                    }
                    other => other,
                }?;
                // Fall back to the pending share alias for the Agent clipboard until the shell binds the new thread.
                let res = match (&res.clipboard, source, alias.as_deref()) {
                    (ClipboardPayload::Empty, Some(_), Some(alias_key)) => {
                        self.with_thread_wayland_socket(thread_id, alias_key, |path| {
                            crate::agent_ops::read_clipboard_on_socket(
                                path,
                                false,
                                token,
                                source,
                                fulcrum::SHARE_READ_TIMEOUT,
                            )
                        })?
                    }
                    _ => res,
                };
                self.ensure_unlocked_after_read()?;
                let (text, image, mut audit) = format_mcp_clipboard(res.clipboard, now);
                if source.is_some() {
                    audit.target = Some("agent".to_string());
                }
                Ok((text, image, audit))
            }
            mcp::TOOL_READ_SELECTION => {
                let source = target.filter(|s| *s == "agent");
                let res = match self.with_thread_wayland_socket(thread_id, thread_id, |path| {
                    crate::agent_ops::read_selection_on_socket(path, token, source, fulcrum::SHARE_READ_TIMEOUT)
                }) {
                    Ok(ok) => Ok(ok),
                    Err(FulcrumError::NotShared)
                        if let Some(alias_key) = alias.as_deref()
                            && source.is_none() =>
                    {
                        self.with_thread_wayland_socket(thread_id, alias_key, |path| {
                            crate::agent_ops::read_selection_on_socket(path, token, None, fulcrum::SHARE_READ_TIMEOUT)
                        })
                    }
                    other => other,
                }?;
                let res = match (&res, source, alias.as_deref()) {
                    (SelectionPayload::Empty, Some(_), Some(alias_key)) => {
                        self.with_thread_wayland_socket(thread_id, alias_key, |path| {
                            crate::agent_ops::read_selection_on_socket(path, token, source, fulcrum::SHARE_READ_TIMEOUT)
                        })?
                    }
                    _ => res,
                };
                self.ensure_unlocked_after_read()?;
                let (text, mut audit) = format_mcp_selection(res, now);
                if source.is_some() {
                    audit.target = Some("agent".to_string());
                }
                Ok((text, None, audit))
            }
            mcp::TOOL_READ_TREE => {
                let Some(window_id) = target else {
                    return Err(FulcrumError::InvalidRequest("Missing window ID.".to_string()));
                };
                let (text, audit) = self.read_tree_tool(thread_id, window_id)?;
                Ok((text, None, audit))
            }
            other => Err(FulcrumError::Unavailable(format!("Unknown share tool: {other}"))),
        }
    }

    /// Handles MCP `read_clipboard`, `read_selection`, `capture_window`, and
    /// `capture_display` tool calls. When Fulcrum reports `NotShared` and a
    /// drawer surface is attached, pauses the tool call and emits an inline
    /// `share-request` card.
    pub(in super::super) fn handle_mcp_share_tool(
        &mut self,
        peer_id: u64,
        thread_id: &str,
        turn: u64,
        tool: &str,
        target: Option<String>,
        fresh: bool,
    ) -> RequestOutcome {
        let kind = match tool {
            mcp::TOOL_READ_SELECTION => "selection",
            mcp::TOOL_CAPTURE_WINDOW | mcp::TOOL_CAPTURE | mcp::TOOL_READ_TREE => "window",
            mcp::TOOL_CAPTURE_DISPLAY => "display",
            _ => "clipboard",
        };
        if matches!(
            tool,
            mcp::TOOL_CAPTURE_WINDOW | mcp::TOOL_CAPTURE | mcp::TOOL_CAPTURE_DISPLAY
        ) {
            let Some(target) = target else {
                return RequestOutcome {
                    reply: Some(mcp_result(
                        false,
                        if kind == "display" {
                            "Missing display name.".to_string()
                        } else {
                            "Missing window ID.".to_string()
                        },
                        None,
                    )),
                    subscribe: None,
                    broadcasts: Vec::new(),
                };
            };
            return self.start_mcp_visual_capture(
                CaptureSite {
                    peer_id,
                    thread_id,
                    turn,
                },
                VisualCaptureRequest {
                    tool,
                    kind,
                    target,
                    fresh,
                },
                None,
            );
        }
        match self.read_share_from_fulcrum(thread_id, tool, target.as_deref(), None) {
            Ok((text, image, audit)) => {
                let payload_hint = (audit.mime != "empty" && (image.is_none() || matches!(kind, "window" | "display")))
                    .then_some(text.as_str());
                let extra_payload = image.as_ref().map(|img| img.data.as_str());
                self.turns
                    .record_share_audit(thread_id, kind, audit, payload_hint, extra_payload);
                RequestOutcome {
                    reply: Some(mcp_result(true, text, image)),
                    subscribe: None,
                    broadcasts: Vec::new(),
                }
            }
            Err(FulcrumError::Locked) => RequestOutcome {
                reply: Some(mcp_result(false, share_locked_message(kind).to_string(), None)),
                subscribe: None,
                broadcasts: Vec::new(),
            },
            Err(
                FulcrumError::NotFound(msg)
                | FulcrumError::NotVisible(msg)
                | FulcrumError::InUse(msg)
                | FulcrumError::SteppedIn(msg)
                | FulcrumError::Stopped(msg)
                | FulcrumError::InvalidRequest(msg),
            ) => RequestOutcome {
                reply: Some(mcp_result(false, msg, None)),
                subscribe: None,
                broadcasts: Vec::new(),
            },
            // A tree that cannot be read says why in its own words.
            Err(FulcrumError::Unavailable(msg)) if tool == mcp::TOOL_READ_TREE => RequestOutcome {
                reply: Some(mcp_result(false, msg, None)),
                subscribe: None,
                broadcasts: Vec::new(),
            },
            Err(FulcrumError::Unavailable(msg)) => RequestOutcome {
                reply: Some(mcp_result(false, share_unavailable_message(kind, &msg), None)),
                subscribe: None,
                broadcasts: Vec::new(),
            },
            Err(FulcrumError::NotShared) => {
                if self.surface_peers.is_empty() {
                    let what = share_kind_noun(kind);
                    let ask_what = match kind {
                        "window" => "share that window",
                        "display" => "share that display",
                        _ => "share the clipboard",
                    };
                    return RequestOutcome {
                        reply: Some(mcp_result(
                            false,
                            format!(
                                "The {what} is not shared with this thread and no Agent's surface is attached. Ask the person to open the Agent's surface and {ask_what}."
                            ),
                            None,
                        )),
                        subscribe: None,
                        broadcasts: Vec::new(),
                    };
                }
                let label = self.resolve_share_request_label(thread_id, kind, target.as_deref());
                let id = format!("sh-{}", sys::random_hex(6));
                let record = ShareRequestWire {
                    id: id.clone(),
                    kind: kind.to_string(),
                    target: target.clone(),
                    label,
                    state: ShareRequestState::Waiting,
                    answer: None,
                };
                self.turns.hold_share_request(
                    id.clone(),
                    WaitingShare {
                        id,
                        peer_id,
                        thread_id: thread_id.to_string(),
                        turn,
                        subagent_id: None,
                        kind: kind.to_string(),
                        target,
                        tool: tool.to_string(),
                        input_op: None,
                        record: record.clone(),
                        created_at: Instant::now(),
                        resolving: false,
                    },
                );
                RequestOutcome {
                    reply: None,
                    subscribe: None,
                    broadcasts: vec![Broadcast {
                        thread_id: thread_id.to_string(),
                        message: share_request_event(thread_id, turn, &record),
                    }],
                }
            }
        }
    }

    /// Executes one Agent input op over `crowbar_agent_ops_v1` on the thread's
    /// Wayland socket, mapping capture pixel coordinates to window-local
    /// logical coordinates. Any requested post-wait capture is taken afterward
    /// on the thread's Wayland socket off Lever's poll loop.
    pub(super) fn execute_input_op(
        &mut self,
        thread_id: &str,
        op: &PendingInputOp,
    ) -> Result<InputDonePayload, FulcrumError> {
        let alias = self.turns.pending_share_alias(thread_id).cloned();
        let coords = self.turns.last_window_capture(thread_id, op.window_id());
        if let PendingInputOp::Key { key, .. } = op
            && self.terminal_reads.active.is_some()
            && is_foot_pipe_chord(key)
        {
            return Err(FulcrumError::InvalidRequest(
                "A terminal read is in progress; cannot send foot's terminal-pipe chord right now. Use read_terminal or retry in a moment.".to_string(),
            ));
        }
        if self.fulcrum_wayland.is_none() {
            return Err(FulcrumError::Unavailable("Fulcrum is not configured.".to_string()));
        }

        let wire_op = match op {
            PendingInputOp::Click {
                id,
                x,
                y,
                button,
                count,
                wait_ms,
                capture,
            } => {
                let (lx, ly) = map_capture_point(id, *x, *y, coords).map_err(FulcrumError::InvalidRequest)?;
                let wait_ms = effective_wait_ms(*wait_ms, *capture, false);
                crate::agent_ops::ThreadInputOp::Click {
                    window_id: id,
                    x: lx,
                    y: ly,
                    button,
                    count: *count,
                    wait_ms,
                }
            }
            PendingInputOp::Drag {
                id,
                from_x,
                from_y,
                to_x,
                to_y,
                button,
                wait_ms,
                capture,
            } => {
                let (lfx, lfy) =
                    map_capture_point(id, *from_x, *from_y, coords).map_err(FulcrumError::InvalidRequest)?;
                let (ltx, lty) = map_capture_point(id, *to_x, *to_y, coords).map_err(FulcrumError::InvalidRequest)?;
                let wait_ms = effective_wait_ms(*wait_ms, *capture, false);
                crate::agent_ops::ThreadInputOp::Drag {
                    window_id: id,
                    from_x: lfx,
                    from_y: lfy,
                    to_x: ltx,
                    to_y: lty,
                    button,
                    wait_ms,
                }
            }
            PendingInputOp::Scroll {
                id,
                x,
                y,
                dx,
                dy,
                wait_ms,
                capture,
            } => {
                let (lx, ly) = map_capture_point(id, *x, *y, coords).map_err(FulcrumError::InvalidRequest)?;
                let wait_ms = effective_wait_ms(*wait_ms, *capture, false);
                crate::agent_ops::ThreadInputOp::Scroll {
                    window_id: id,
                    x: lx,
                    y: ly,
                    dx: *dx,
                    dy: *dy,
                    wait_ms,
                }
            }
            PendingInputOp::Type {
                id,
                text,
                wait_ms,
                capture,
            } => crate::agent_ops::ThreadInputOp::Text {
                window_id: id,
                text,
                wait_ms: effective_wait_ms(*wait_ms, *capture, false),
            },
            PendingInputOp::Key {
                id,
                key,
                wait_ms,
                capture,
            } => crate::agent_ops::ThreadInputOp::Key {
                window_id: id,
                key,
                wait_ms: effective_wait_ms(*wait_ms, *capture, false),
            },
            PendingInputOp::Wait { id, wait_ms, capture } => crate::agent_ops::ThreadInputOp::Wait {
                window_id: id,
                wait_ms: effective_wait_ms(*wait_ms, *capture, true),
            },
            PendingInputOp::Zoom { .. } | PendingInputOp::ReadTerminal { .. } => unreachable!(),
        };
        let (wait_ms, capture) = match op {
            PendingInputOp::Click { wait_ms, capture, .. }
            | PendingInputOp::Drag { wait_ms, capture, .. }
            | PendingInputOp::Scroll { wait_ms, capture, .. }
            | PendingInputOp::Type { wait_ms, capture, .. }
            | PendingInputOp::Key { wait_ms, capture, .. }
            | PendingInputOp::Wait { wait_ms, capture, .. } => (*wait_ms, *capture),
            PendingInputOp::Zoom { .. } | PendingInputOp::ReadTerminal { .. } => (None, false),
        };
        let effective_ms = u64::from(effective_wait_ms(
            wait_ms,
            capture,
            matches!(op, PendingInputOp::Wait { .. }),
        ));
        let pacing_budget_ms = match op {
            PendingInputOp::Type { text, .. } => ((text.chars().count() as u64).saturating_mul(30)).min(12_000),
            PendingInputOp::Drag { .. } => 1_200,
            PendingInputOp::Click { .. } | PendingInputOp::Scroll { .. } => 800,
            PendingInputOp::Key { .. }
            | PendingInputOp::Wait { .. }
            | PendingInputOp::Zoom { .. }
            | PendingInputOp::ReadTerminal { .. } => 0,
        };
        let timeout = Duration::from_millis(effective_ms.max(500) + pacing_budget_ms + 4000);

        match self.with_thread_wayland_socket(thread_id, thread_id, |path| {
            crate::agent_ops::send_input_op_on_socket(path, &wire_op, timeout)
        }) {
            Ok(ok) => Ok(ok),
            Err(FulcrumError::NotShared) if let Some(alias_key) = alias.as_deref() => {
                self.with_thread_wayland_socket(thread_id, alias_key, |path| {
                    crate::agent_ops::send_input_op_on_socket(path, &wire_op, timeout)
                })
            }
            other => other,
        }
    }

    /// Records one Agent input act (including exact typed text for `type`) in
    /// Lever's SQLite thread record and broadcasts it to subscribed peers.
    pub(in super::super) fn record_input_act(
        &mut self,
        thread_id: &str,
        turn: u64,
        subagent_id: Option<&str>,
        op: &PendingInputOp,
        ok: bool,
        error_text: Option<&str>,
    ) -> Vec<Broadcast> {
        let win_label = self
            .resolve_share_request_label(thread_id, "use_window", Some(op.window_id()))
            .unwrap_or_else(|| op.window_id().to_string());
        let (title, detail) = format_input_act_record(op, &win_label, error_text);
        let call_id = format!("input-{}", sys::random_hex(6));
        let state = if ok { ActState::Done } else { ActState::Failed };
        if let Some(sub_id) = subagent_id {
            let patch = SubagentActPatch {
                subagent_id: sub_id,
                thread_id,
                harness_call_id: &call_id,
                kind: Some("input"),
                title: Some(&title),
                state: Some(&state),
                detail: detail.as_deref(),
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
            harness_call_id: &call_id,
            is_new: true,
            kind: Some("input"),
            title: Some(&title),
            state: Some(&state),
            detail: detail.as_deref(),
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

    /// Records a failed input tool call whose arguments were rejected before
    /// constructing a `PendingInputOp`, so it does not vanish from the work list.
    pub(in super::super) fn record_failed_input_parse_act(
        &mut self,
        thread_id: &str,
        turn: u64,
        subagent_id: Option<&str>,
        tool: &str,
        error_text: &str,
    ) -> Vec<Broadcast> {
        let title = format!("Input {tool} failed");
        let call_id = format!("input-{}", sys::random_hex(6));
        if let Some(sub_id) = subagent_id {
            let patch = SubagentActPatch {
                subagent_id: sub_id,
                thread_id,
                harness_call_id: &call_id,
                kind: Some("input"),
                title: Some(&title),
                state: Some(&ActState::Failed),
                detail: Some(error_text),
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
            harness_call_id: &call_id,
            is_new: true,
            kind: Some("input"),
            title: Some(&title),
            state: Some(&ActState::Failed),
            detail: Some(error_text),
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

    /// Handles MCP `click`, `double_click`, `drag`, `scroll`, `type`, `key`,
    /// `wait`, and `zoom` tool calls.
    pub(in super::super) fn handle_mcp_input_tool(
        &mut self,
        peer_id: u64,
        thread_id: &str,
        turn: u64,
        subagent_id: Option<String>,
        tool: &str,
        op: PendingInputOp,
    ) -> RequestOutcome {
        self.turns.mark_fulcrum_turn(thread_id.to_string());
        if let PendingInputOp::Zoom {
            id,
            x,
            y,
            width,
            height,
        } = op
        {
            return self.start_mcp_zoom_capture(
                CaptureSite {
                    peer_id,
                    thread_id,
                    turn,
                },
                id,
                ZoomRegion { x, y, width, height },
                None,
            );
        }
        let res = self.execute_input_op(thread_id, &op);
        self.finish_input_op_result(
            InputOpCall {
                peer_id,
                thread_id,
                turn,
                subagent_id,
                tool,
            },
            op,
            res,
        )
    }

    /// Completes an Agent input or draw-wait op result: launches post-wait
    /// capture when requested, pauses on an inline share card on `NotShared`
    /// when a surface is attached, or records the act and replies.
    pub(in super::super) fn finish_input_op_result(
        &mut self,
        call: InputOpCall<'_>,
        op: PendingInputOp,
        result: Result<InputDonePayload, FulcrumError>,
    ) -> RequestOutcome {
        let InputOpCall {
            peer_id,
            thread_id,
            turn,
            subagent_id,
            tool,
        } = call;
        let kind = op.share_kind();
        let target = Some(op.window_id().to_string());
        match result {
            Ok(done) => {
                if op.wants_capture() {
                    return self.start_post_input_capture(
                        CaptureSite {
                            peer_id,
                            thread_id,
                            turn,
                        },
                        PostInputOutcome {
                            subagent_id,
                            op,
                            drawn: done.drawn,
                        },
                        None,
                    );
                }
                let text = describe_input_done(&op, done.drawn);
                let broadcasts = self.record_input_act(thread_id, turn, subagent_id.as_deref(), &op, true, None);
                RequestOutcome {
                    reply: Some(mcp_result(true, text, None)),
                    subscribe: None,
                    broadcasts,
                }
            }
            Err(FulcrumError::NotShared) => {
                if self.surface_peers.is_empty() {
                    let msg = format_input_refusal(&FulcrumError::NotShared, kind, false);
                    let broadcasts =
                        self.record_input_act(thread_id, turn, subagent_id.as_deref(), &op, false, Some(&msg));
                    return RequestOutcome {
                        reply: Some(mcp_result(false, msg, None)),
                        subscribe: None,
                        broadcasts,
                    };
                }
                let label = self.resolve_share_request_label(thread_id, kind, target.as_deref());
                let id = format!("sh-{}", sys::random_hex(6));
                let record = ShareRequestWire {
                    id: id.clone(),
                    kind: kind.to_string(),
                    target: target.clone(),
                    label,
                    state: ShareRequestState::Waiting,
                    answer: None,
                };
                self.turns.hold_share_request(
                    id.clone(),
                    WaitingShare {
                        id,
                        peer_id,
                        thread_id: thread_id.to_string(),
                        turn,
                        subagent_id,
                        kind: kind.to_string(),
                        target,
                        tool: tool.to_string(),
                        input_op: Some(op),
                        record: record.clone(),
                        created_at: Instant::now(),
                        resolving: false,
                    },
                );
                RequestOutcome {
                    reply: None,
                    subscribe: None,
                    broadcasts: vec![Broadcast {
                        thread_id: thread_id.to_string(),
                        message: share_request_event(thread_id, turn, &record),
                    }],
                }
            }
            Err(err) => {
                let msg = format_input_refusal(&err, kind, true);
                let broadcasts = self.record_input_act(thread_id, turn, subagent_id.as_deref(), &op, false, Some(&msg));
                RequestOutcome {
                    reply: Some(mcp_result(false, msg, None)),
                    subscribe: None,
                    broadcasts,
                }
            }
        }
    }
}

pub(in super::super) fn describe_input_done(op: &PendingInputOp, drawn: bool) -> String {
    let drawn_suffix = if drawn { " (window updated)" } else { "" };
    match op {
        PendingInputOp::Click {
            id,
            x,
            y,
            button,
            count,
            ..
        } => {
            if *count == 2 {
                format!("Double-clicked ({x}, {y}) in window {id}{drawn_suffix}.")
            } else if button == "left" {
                format!("Clicked ({x}, {y}) in window {id}{drawn_suffix}.")
            } else {
                format!("{button}-clicked ({x}, {y}) in window {id}{drawn_suffix}.")
            }
        }
        PendingInputOp::Drag {
            id,
            from_x,
            from_y,
            to_x,
            to_y,
            ..
        } => format!("Dragged from ({from_x}, {from_y}) to ({to_x}, {to_y}) in window {id}{drawn_suffix}."),
        PendingInputOp::Scroll { id, x, y, dx, dy, .. } => {
            format!("Scrolled ({dx}, {dy}) at ({x}, {y}) in window {id}{drawn_suffix}.")
        }
        PendingInputOp::Type { id, text, .. } => {
            format!("Typed {} bytes in window {id}{drawn_suffix}.", text.len())
        }
        PendingInputOp::Key { id, key, .. } => {
            format!("Pressed {key} in window {id}{drawn_suffix}.")
        }
        PendingInputOp::Wait { id, .. } => {
            if drawn {
                format!("Window {id} drew a new frame.")
            } else {
                format!("Waited for window {id} (no new frame arrived before timeout).")
            }
        }
        PendingInputOp::Zoom { id, .. } => format!("Zoomed window {id}."),
        PendingInputOp::ReadTerminal { id, .. } => format!("Read terminal window {id}."),
    }
}

fn format_input_act_record(op: &PendingInputOp, win_label: &str, error_text: Option<&str>) -> (String, Option<String>) {
    let title = match op {
        PendingInputOp::Click {
            x, y, button, count, ..
        } => {
            if *count == 2 {
                format!("Double-clicked {win_label} ({x}, {y})")
            } else if button == "left" {
                format!("Clicked {win_label} ({x}, {y})")
            } else {
                format!("{button}-clicked {win_label} ({x}, {y})")
            }
        }
        PendingInputOp::Drag {
            from_x,
            from_y,
            to_x,
            to_y,
            ..
        } => format!("Dragged {win_label} ({from_x}, {from_y}) -> ({to_x}, {to_y})"),
        PendingInputOp::Scroll { dx, dy, .. } => format!("Scrolled {win_label} ({dx}, {dy})"),
        PendingInputOp::Type { .. } => format!("Typed in {win_label}"),
        PendingInputOp::Key { key, .. } => format!("Pressed {key} in {win_label}"),
        PendingInputOp::Wait { .. } => format!("Waited for {win_label}"),
        PendingInputOp::Zoom { .. } => format!("Zoomed {win_label}"),
        PendingInputOp::ReadTerminal { .. } => format!("Read terminal {win_label}"),
    };
    let detail = match (op, error_text) {
        (PendingInputOp::Type { text, .. }, None) => Some(text.clone()),
        (PendingInputOp::Type { text, .. }, Some(err)) => Some(format!("{text}\n[Refused: {err}]")),
        (PendingInputOp::Key { key, .. }, None) => Some(key.clone()),
        (_, Some(err)) => Some(err.to_string()),
        _ => None,
    };
    (title, detail)
}

pub(in super::super) fn format_input_refusal(err: &FulcrumError, kind: &str, surface_attached: bool) -> String {
    match err {
        FulcrumError::NotShared => {
            if surface_attached {
                "That window is not shared for use with this thread. Ask the person to share the use of that window in the Agent's surface before trying again.".to_string()
            } else if kind == "window" {
                "That window is not shared with this thread and no Agent's surface is attached. Ask the person to open the Agent's surface and share that window.".to_string()
            } else {
                "That window is not shared for use with this thread and no Agent's surface is attached. Ask the person to open the Agent's surface and share the use of that window.".to_string()
            }
        }
        FulcrumError::Locked => {
            "The desktop is locked; input into the person's windows is refused while locked. Wait until the person unlocks the desktop.".to_string()
        }
        FulcrumError::NotVisible(msg) => {
            let trimmed = msg.trim_end_matches('.');
            format!("That window cannot be targeted right now: {trimmed}. Call desktop_context to check its state.")
        }
        FulcrumError::NotFound(_) => {
            "That window is no longer open or cannot be targeted. Call desktop_context to see the current windows.".to_string()
        }
        FulcrumError::InUse(_) => {
            "Another thread is currently using that window. Wait until the other thread finishes before acting there.".to_string()
        }
        FulcrumError::SteppedIn(_) => {
            "The person stepped in to this window; Agent input is held while they are working there. Some or all of this input may already have reached the window. Look again before going on.".to_string()
        }
        FulcrumError::Stopped(_) => {
            "The person stopped the Agent's hands across every window. Do not send further input until the person's next message.".to_string()
        }
        FulcrumError::InvalidRequest(msg) => {
            let trimmed = msg.trim_end_matches('.');
            format!("Invalid input request: {trimmed}. Check the window's latest capture size or key name and try again.")
        }
        FulcrumError::Unavailable(msg) => {
            format!("Window input is not available right now: {msg}")
        }
    }
}

/// Returns `true` when a `key` tool specification matches one of the two
/// `foot` pipe chords (`Control+Print` or `Control+Shift+Print`, under any of
/// Fulcrum's modifier/key synonyms). Refused while a `read_terminal` is in
/// flight so another thread's `key` tool cannot inject a helper frame into the
/// active read.
fn is_foot_pipe_chord(spec: &str) -> bool {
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

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn format_input_refusal_trims_trailing_period_without_double_period() {
        let with_dot = format_input_refusal(
            &FulcrumError::InvalidRequest("point out of bounds.".to_string()),
            "use_window",
            true,
        );
        assert!(
            !with_dot.contains(".."),
            "refusal message must not contain duplicate period: {with_dot}"
        );
        assert!(with_dot.contains("Invalid input request: point out of bounds. Check"));

        let without_dot = format_input_refusal(
            &FulcrumError::InvalidRequest("point out of bounds".to_string()),
            "use_window",
            true,
        );
        assert!(without_dot.contains("Invalid input request: point out of bounds. Check"));
    }
}
