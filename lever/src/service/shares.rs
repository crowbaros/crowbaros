//! Fulcrum-enforced Shares, turn-attached clipboard delivery, paused MCP inline
//! Share requests, volatile capture fallback, and SQLite privacy enforcement
//! (ADR 0044).

use super::Service;
use super::wire::{Broadcast, PeerReply, RequestOutcome, error_outcome, share_request_event_json, to_wire, unix_now};
use crate::fulcrum::{self, ClipboardPayload, FulcrumError, SelectionPayload};
use crate::harness::PromptImage;
use crate::log::Log;
use crate::mcp;
use crate::sys;
use crowbar_ipc::protocol::{McpImageBlock, Reply as WireReply, SendShare, ShareAudit, ShareRequestWire};
use serde_json::{Value, json};
use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::PathBuf;

/// An MCP `read_clipboard` / `read_selection` call paused while waiting for
/// the person to answer an inline Share card in the drawer.
pub(super) struct WaitingShare {
    pub(super) id: String,
    pub(super) peer_id: u64,
    pub(super) thread_id: String,
    pub(super) turn: u64,
    pub(super) kind: String,
    pub(super) tool: String,
    pub(super) record: ShareRequestWire,
}

/// Share content fetched from Fulcrum once on send (in memory only — never
/// persisted to SQLite) alongside its lightweight audit metadata.
#[derive(Default)]
pub(super) struct AttachedSharePayload {
    pub(super) prompt: Option<String>,
    pub(super) images: Vec<PromptImage>,
    pub(super) audits: Vec<ShareAudit>,
    pub(super) pending_alias: Option<String>,
}

/// Parses optional `"shares": [...]` from a `send` request.
pub(super) fn parse_send_shares(value: &Value) -> Result<Vec<SendShare>, RequestOutcome> {
    let Some(raw) = value.get("shares") else {
        return Ok(Vec::new());
    };
    if raw.is_null() {
        return Ok(Vec::new());
    }
    let shares: Vec<SendShare> = serde_json::from_value(raw.clone())
        .map_err(|_| error_outcome("invalid-request", "Expected shares to be a list of share objects."))?;
    for share in &shares {
        if !matches!(share.kind.as_str(), "clipboard" | "window" | "display") {
            return Err(error_outcome(
                "invalid-request",
                &format!("Unsupported share kind {}.", share.kind),
            ));
        }
        if !matches!(share.scope.as_str(), "once" | "allowance") {
            return Err(error_outcome(
                "invalid-request",
                &format!("Unsupported share scope {}.", share.scope),
            ));
        }
    }
    Ok(shares)
}

fn mcp_result_json(ok: bool, text: String, image: Option<McpImageBlock>) -> Value {
    to_wire(&WireReply::McpResult { ok, text, image })
}

fn format_mcp_clipboard(payload: ClipboardPayload, now: i64) -> (String, Option<McpImageBlock>, ShareAudit) {
    match payload {
        ClipboardPayload::Empty => (
            "The clipboard is currently empty.".to_string(),
            None,
            ShareAudit {
                kind: "clipboard".to_string(),
                target: None,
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
                    mime,
                    bytes: bytes as u64,
                    truncated,
                    timestamp: now,
                },
            )
        }
    }
}

impl Service {
    /// Fetches explicit clipboard/selection shares attached on `send` from
    /// Fulcrum once, wrapping text in escaped untrusted-content fences and
    /// returning only lightweight audit metadata for SQLite.
    pub(super) fn fetch_attached_shares(
        &mut self,
        thread_id: &str,
        shares: &[SendShare],
        _log: &mut Log,
    ) -> AttachedSharePayload {
        let mut out = AttachedSharePayload::default();
        let Some(clip_share) = shares.iter().find(|s| s.kind == "clipboard") else {
            return out;
        };
        let fulcrum_key = clip_share.share_thread.as_deref().unwrap_or(thread_id).to_string();
        if clip_share.scope == "allowance"
            && let Some(alias) = clip_share.share_thread.as_deref()
            && alias != thread_id
        {
            out.pending_alias = Some(alias.to_string());
        }
        let Some(client) = self.fulcrum.as_mut() else {
            return out;
        };
        let Ok(read) = client.read_clipboard(&fulcrum_key, true, fulcrum::SHARE_READ_TIMEOUT) else {
            return out;
        };
        let now = unix_now();
        let mut blocks = Vec::new();
        match read.clipboard {
            ClipboardPayload::Empty => {
                out.audits.push(ShareAudit {
                    kind: "clipboard".to_string(),
                    target: None,
                    mime: "empty".to_string(),
                    bytes: 0,
                    truncated: false,
                    timestamp: now,
                });
            }
            ClipboardPayload::Text {
                mime,
                text,
                bytes,
                truncated,
            } => {
                blocks.push(fulcrum::format_shared_clipboard_text(&text, truncated));
                out.audits.push(ShareAudit {
                    kind: "clipboard".to_string(),
                    target: None,
                    mime,
                    bytes: bytes as u64,
                    truncated,
                    timestamp: now,
                });
            }
            ClipboardPayload::Image {
                mime,
                data_base64,
                bytes,
            } => {
                out.images.push(PromptImage {
                    mime_type: mime.clone(),
                    data_base64,
                });
                out.audits.push(ShareAudit {
                    kind: "clipboard".to_string(),
                    target: None,
                    mime,
                    bytes: bytes as u64,
                    truncated: false,
                    timestamp: now,
                });
            }
        }
        if let Some(SelectionPayload::Text {
            mime,
            text,
            bytes,
            truncated,
        }) = read.selection
            && !text.is_empty()
        {
            blocks.push(fulcrum::format_shared_selection_text(&text, truncated));
            out.audits.push(ShareAudit {
                kind: "selection".to_string(),
                target: None,
                mime,
                bytes: bytes as u64,
                truncated,
                timestamp: now,
            });
        }
        if !blocks.is_empty() {
            out.prompt = Some(blocks.join("\n\n"));
        }
        out
    }

    /// Resolves fetched clipboard images at prompt-dispatch time (once the
    /// harness has reported its `prompt_capabilities.image`): passes native
    /// `PromptImage` blocks when supported, or writes `0600` volatile PNG
    /// captures under `$XDG_RUNTIME_DIR/crowbar-lever/captures/` otherwise.
    pub(super) fn resolve_share_images(
        &mut self,
        thread_id: &str,
        images: Vec<PromptImage>,
    ) -> (Vec<PromptImage>, Vec<String>) {
        if images.is_empty() {
            return (Vec::new(), Vec::new());
        }
        let supports_images = self
            .harness
            .as_ref()
            .is_some_and(|h| h.capabilities().supports_prompt_images);
        if supports_images {
            return (images, Vec::new());
        }
        let mut fallback_blocks = Vec::new();
        for img in images {
            if let Some(path) = self.write_volatile_capture(thread_id, &img.data_base64) {
                fallback_blocks.push(fulcrum::format_shared_clipboard_image_path(&path));
            }
        }
        (Vec::new(), fallback_blocks)
    }

    fn read_share_from_fulcrum(
        &mut self,
        thread_id: &str,
        tool: &str,
    ) -> Result<(String, Option<McpImageBlock>, ShareAudit), FulcrumError> {
        let alias = self.turns.pending_share_aliases.get(thread_id).cloned();
        let Some(client) = self.fulcrum.as_mut() else {
            return Err(FulcrumError::Unavailable("Fulcrum is not configured.".to_string()));
        };
        let now = unix_now();
        match tool {
            mcp::TOOL_READ_CLIPBOARD => {
                let res = match client.read_clipboard(thread_id, false, fulcrum::SHARE_READ_TIMEOUT) {
                    Err(FulcrumError::NotShared) if alias.is_some() => {
                        client.read_clipboard(alias.as_deref().unwrap(), false, fulcrum::SHARE_READ_TIMEOUT)
                    }
                    other => other,
                }?;
                Ok(format_mcp_clipboard(res.clipboard, now))
            }
            mcp::TOOL_READ_SELECTION => {
                let res = match client.read_selection(thread_id, fulcrum::SHARE_READ_TIMEOUT) {
                    Err(FulcrumError::NotShared) if alias.is_some() => {
                        client.read_selection(alias.as_deref().unwrap(), fulcrum::SHARE_READ_TIMEOUT)
                    }
                    other => other,
                }?;
                let (text, audit) = format_mcp_selection(res, now);
                Ok((text, None, audit))
            }
            other => Err(FulcrumError::Unavailable(format!("Unknown share tool: {other}"))),
        }
    }

    /// Handles MCP `read_clipboard` and `read_selection` tool calls.
    /// When Fulcrum reports `NotShared` and a drawer surface is attached,
    /// pauses the tool call and emits an inline `share-request` card.
    pub(super) fn handle_mcp_share_tool(
        &mut self,
        peer_id: u64,
        thread_id: &str,
        turn: u64,
        tool: &str,
    ) -> RequestOutcome {
        let kind = if tool == mcp::TOOL_READ_SELECTION {
            "selection"
        } else {
            "clipboard"
        };
        match self.read_share_from_fulcrum(thread_id, tool) {
            Ok((text, image, audit)) => {
                self.turns.record_share_audit(thread_id, kind, audit);
                RequestOutcome {
                    reply: Some(mcp_result_json(true, text, image)),
                    subscribe: None,
                    broadcasts: Vec::new(),
                }
            }
            Err(FulcrumError::Locked) => RequestOutcome {
                reply: Some(mcp_result_json(
                    false,
                    "The desktop is locked; clipboard and primary selection cannot be read while locked.".to_string(),
                    None,
                )),
                subscribe: None,
                broadcasts: Vec::new(),
            },
            Err(FulcrumError::Unavailable(msg)) => RequestOutcome {
                reply: Some(mcp_result_json(
                    false,
                    format!("Clipboard is not available right now: {msg}"),
                    None,
                )),
                subscribe: None,
                broadcasts: Vec::new(),
            },
            Err(FulcrumError::NotShared) => {
                if self.surface_peers.is_empty() {
                    let what = if kind == "selection" {
                        "primary selection"
                    } else {
                        "clipboard"
                    };
                    return RequestOutcome {
                        reply: Some(mcp_result_json(
                            false,
                            format!(
                                "The {what} is not shared with this thread and no Agent's surface is attached. Ask the person to open the Agent's surface and share the clipboard."
                            ),
                            None,
                        )),
                        subscribe: None,
                        broadcasts: Vec::new(),
                    };
                }
                let id = format!("sh-{}", sys::random_hex(6));
                let record = ShareRequestWire {
                    id: id.clone(),
                    kind: kind.to_string(),
                    target: None,
                    state: "waiting".to_string(),
                    answer: None,
                };
                self.turns.waiting_shares.insert(
                    id.clone(),
                    WaitingShare {
                        id,
                        peer_id,
                        thread_id: thread_id.to_string(),
                        turn,
                        kind: kind.to_string(),
                        tool: tool.to_string(),
                        record: record.clone(),
                    },
                );
                RequestOutcome {
                    reply: None,
                    subscribe: None,
                    broadcasts: vec![Broadcast {
                        thread_id: thread_id.to_string(),
                        message: share_request_event_json(thread_id, turn, &record),
                    }],
                }
            }
        }
    }

    /// Handles `op: "answer-share"` from the drawer's inline Share card.
    pub(super) fn handle_answer_share(&mut self, value: &Value) -> RequestOutcome {
        let Some(thread_id) = value.get("thread").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            return error_outcome("invalid-request", "Expected a non-empty string thread field.");
        };
        let Some(request_id) = value.get("request").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            return error_outcome("invalid-request", "Expected a non-empty string request field.");
        };
        let Some(answer) = value.get("answer").and_then(Value::as_str) else {
            return error_outcome("invalid-request", "Expected a string answer field.");
        };
        if !matches!(answer, "once" | "allowance" | "no") {
            return error_outcome(
                "invalid-answer",
                &format!("Share requests offer once, allowance, or no, not {answer}."),
            );
        }
        let Some((tool, kind, turn)) = self
            .turns
            .waiting_shares
            .get(request_id)
            .filter(|w| w.thread_id == thread_id)
            .map(|w| (w.tool.clone(), w.kind.clone(), w.turn))
        else {
            return error_outcome("no-request", "That share request no longer waits.");
        };

        if answer == "no" {
            let waiting = self.turns.waiting_shares.remove(request_id).unwrap();
            let what = if kind == "selection" {
                "primary selection"
            } else {
                "clipboard"
            };
            self.pending_peer_replies.push(PeerReply {
                peer_id: waiting.peer_id,
                message: mcp_result_json(false, format!("The person chose not to share the {what}."), None),
                subscribe: None,
            });
            let mut record = waiting.record;
            record.state = "answered".to_string();
            record.answer = Some("no".to_string());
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

        // Verify the grant against Fulcrum before completing the paused MCP call:
        // Fulcrum's trust boundary remains authoritative even if a client calls
        // `answer-share` without a human-verified grant on the shell socket.
        match self.read_share_from_fulcrum(thread_id, &tool) {
            Ok((text, image, audit)) => {
                let waiting = self.turns.waiting_shares.remove(request_id).unwrap();
                self.turns.record_share_audit(thread_id, &kind, audit);
                self.pending_peer_replies.push(PeerReply {
                    peer_id: waiting.peer_id,
                    message: mcp_result_json(true, text, image),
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
            Err(FulcrumError::NotShared) => error_outcome(
                "not-shared",
                "Fulcrum has no active share for this thread; approve it in the Agent's surface first.",
            ),
            Err(FulcrumError::Locked) => {
                let waiting = self.turns.waiting_shares.remove(request_id).unwrap();
                self.pending_peer_replies.push(PeerReply {
                    peer_id: waiting.peer_id,
                    message: mcp_result_json(
                        false,
                        "The desktop is locked; clipboard and primary selection cannot be read while locked."
                            .to_string(),
                        None,
                    ),
                    subscribe: None,
                });
                let mut record = waiting.record;
                record.state = "withdrawn".to_string();
                let mut outcome = error_outcome("locked", "The desktop is locked.");
                outcome.broadcasts.push(Broadcast {
                    thread_id: thread_id.to_string(),
                    message: share_request_event_json(thread_id, turn, &record),
                });
                outcome
            }
            Err(FulcrumError::Unavailable(msg)) => {
                let waiting = self.turns.waiting_shares.remove(request_id).unwrap();
                self.pending_peer_replies.push(PeerReply {
                    peer_id: waiting.peer_id,
                    message: mcp_result_json(false, format!("Clipboard is not available right now: {msg}"), None),
                    subscribe: None,
                });
                let mut record = waiting.record;
                record.state = "withdrawn".to_string();
                let mut outcome = error_outcome("unavailable", &msg);
                outcome.broadcasts.push(Broadcast {
                    thread_id: thread_id.to_string(),
                    message: share_request_event_json(thread_id, turn, &record),
                });
                outcome
            }
        }
    }

    /// Withdraws all paused MCP share requests matching `which`, replying
    /// `reason` to each paused tool peer so it unblocks cleanly.
    pub(super) fn withdraw_waiting_shares(
        &mut self,
        which: impl Fn(&WaitingShare) -> bool,
        reason: &str,
    ) -> Vec<Broadcast> {
        let mut ids: Vec<String> = self
            .turns
            .waiting_shares
            .iter()
            .filter(|(_, w)| which(w))
            .map(|(id, _)| id.clone())
            .collect();
        ids.sort();
        let mut broadcasts = Vec::new();
        for id in ids {
            if let Some(mut waiting) = self.turns.waiting_shares.remove(&id) {
                self.pending_peer_replies.push(PeerReply {
                    peer_id: waiting.peer_id,
                    message: mcp_result_json(false, reason.to_string(), None),
                    subscribe: None,
                });
                waiting.record.state = "withdrawn".to_string();
                waiting.record.answer = None;
                broadcasts.push(Broadcast {
                    thread_id: waiting.thread_id.clone(),
                    message: share_request_event_json(&waiting.thread_id, waiting.turn, &waiting.record),
                });
            }
        }
        broadcasts
    }

    /// Revokes a thread's Fulcrum shares and removes any volatile capture files
    /// when a thread is archived or deleted.
    pub(super) fn cleanup_thread_shares(&mut self, thread_id: &str) {
        let alias = self.turns.pending_share_aliases.remove(thread_id);
        self.turns.clear_share_audits_for_thread(thread_id);
        if let Some(client) = self.fulcrum.as_mut() {
            client.revoke_thread_shares(thread_id, fulcrum::SNAPSHOT_TIMEOUT);
            if let Some(alias) = alias {
                client.revoke_thread_shares(&alias, fulcrum::SNAPSHOT_TIMEOUT);
            }
        }
        if let Some(paths) = self.capture_files.remove(thread_id) {
            for path in paths {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    /// Removes all volatile capture PNG files created by this Lever instance.
    pub(super) fn cleanup_all_captures(&mut self) {
        for (_, paths) in self.capture_files.drain() {
            for path in paths {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    /// Writes a `0600` PNG file into volatile `$XDG_RUNTIME_DIR/crowbar-lever/captures/`
    /// (falling back to a private `0700` UID-owned directory under `temp_dir` when
    /// `XDG_RUNTIME_DIR` is unset) for harnesses that do not advertise native
    /// `prompt_capabilities.image`.
    fn write_volatile_capture(&mut self, thread_id: &str, data_base64: &str) -> Option<PathBuf> {
        use std::os::unix::fs::MetadataExt;

        let bytes = fulcrum::decode_base64(data_base64)?;
        let uid = sys::current_uid();
        let (root_dir, dir) = match std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
            Some(rt) => {
                let root = PathBuf::from(rt).join("crowbar-lever");
                let caps = root.join("captures");
                (root, caps)
            }
            None => {
                let root = std::env::temp_dir().join(format!("crowbar-lever-{uid}"));
                let caps = root.join("captures");
                (root, caps)
            }
        };
        for target in [&root_dir, &dir] {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(target)
                .ok()?;
            let meta = std::fs::symlink_metadata(target).ok()?;
            if meta.file_type().is_symlink() || !meta.is_dir() || meta.uid() != uid {
                return None;
            }
            let _ = sys::chmod(target, 0o700);
        }
        let safe_tid: String = thread_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
            .collect();
        let path = dir.join(format!("{safe_tid}-{}.png", sys::random_hex(6)));
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&path)
            .ok()?;
        let _ = sys::fchmod(&file, 0o600);
        if file.write_all(&bytes).is_err() {
            let _ = std::fs::remove_file(&path);
            return None;
        }
        self.capture_files
            .entry(thread_id.to_string())
            .or_default()
            .push(path.clone());
        Some(path)
    }

    /// Sanitizes an act's `detail` before persisting to SQLite so raw clipboard
    /// or primary selection contents returned by MCP can never enter the database.
    /// For completed `read_clipboard` / `read_selection` acts, replaces the
    /// detail with Lever's lightweight [`ShareAudit`] JSON metadata.
    pub(super) fn sanitize_share_act_detail(
        &mut self,
        thread_id: &str,
        harness_call_id: &str,
        title: Option<&str>,
        state: Option<&str>,
        raw_detail: Option<&str>,
    ) -> Option<String> {
        let detected = title.and_then(fulcrum::share_tool_kind).or_else(|| {
            self.turns
                .share_act_calls
                .get(&(thread_id.to_string(), harness_call_id.to_string()))
                .copied()
        });
        let Some(kind) = detected else {
            return raw_detail.map(str::to_string);
        };
        self.turns
            .share_act_calls
            .insert((thread_id.to_string(), harness_call_id.to_string()), kind);
        if state == Some("done") {
            self.turns
                .take_share_audit(thread_id, kind)
                .and_then(|audit| serde_json::to_string(&audit).ok())
        } else {
            None
        }
    }
}
