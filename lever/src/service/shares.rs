//! Fulcrum-enforced Shares, turn-attached clipboard delivery, paused MCP inline
//! Share requests, volatile capture fallback, and SQLite privacy enforcement
//! (ADR 0044).

use super::Service;
use super::turns::ShareActState;
use super::wire::{
    Broadcast, PeerReply, RequestOutcome, error_outcome, error_outcome_for_request, share_request_event_json, to_wire,
    unix_now,
};
use crate::fulcrum::{self, CapturePayload, ClipboardPayload, FulcrumError, SelectionPayload};
use crate::harness::PromptImage;
use crate::log::Log;
use crate::mcp;
use crate::sys;
use crowbar_ipc::protocol::{McpImageBlock, Reply as WireReply, SendShare, ShareAudit, ShareRequestWire};
use serde_json::{Value, json};
use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Time-to-live for volatile capture PNG files written for harnesses without
/// native `prompt_capabilities.image` (ADR 0044).
pub(super) const CAPTURE_TTL: Duration = Duration::from_secs(15 * 60);
/// Maximum time an inline Share card pauses an MCP tool call before expiring.
pub(super) const SHARE_REQUEST_TIMEOUT: Duration = Duration::from_secs(180);

/// One volatile capture file tracked for TTL expiry, thread cleanup, and exit cleanup.
pub(super) struct CaptureEntry {
    pub(super) path: PathBuf,
    pub(super) created_at: Instant,
}

/// An MCP `read_clipboard`, `read_selection`, `capture_window`, or
/// `capture_display` call paused while waiting for the person to answer an
/// inline Share card in the drawer.
pub(super) struct WaitingShare {
    pub(super) id: String,
    pub(super) peer_id: u64,
    pub(super) thread_id: String,
    pub(super) turn: u64,
    pub(super) kind: String,
    pub(super) target: Option<String>,
    pub(super) tool: String,
    pub(super) record: ShareRequestWire,
    pub(super) created_at: Instant,
}

/// An attached PNG image (clipboard image, window capture, or display capture)
/// held strictly in memory until prompt dispatch (never persisted to SQLite).
#[derive(Clone)]
pub(super) struct AttachedShareImage {
    pub(super) kind: String,
    pub(super) target: Option<String>,
    pub(super) app_id: Option<String>,
    pub(super) title: Option<String>,
    pub(super) width: Option<u32>,
    pub(super) height: Option<u32>,
    pub(super) scale: Option<u32>,
    pub(super) image: PromptImage,
}

/// Share content fetched from Fulcrum once on send (in memory only — never
/// persisted to SQLite) alongside its lightweight audit metadata.
#[derive(Clone, Default)]
pub(super) struct AttachedSharePayload {
    pub(super) thread_id: String,
    pub(super) prompt: Option<String>,
    pub(super) images: Vec<AttachedShareImage>,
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
        match share.kind.as_str() {
            "clipboard" => {
                if share.target.is_some() {
                    return Err(error_outcome("invalid-request", "Clipboard shares take no target."));
                }
            }
            "window" | "display" => {
                if share.target.as_deref().is_none_or(|t| t.trim().is_empty()) {
                    return Err(error_outcome(
                        "invalid-request",
                        &format!("{} shares require a non-empty target.", share.kind),
                    ));
                }
            }
            _ => unreachable!(),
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

fn format_mcp_capture(payload: CapturePayload, now: i64) -> (String, Option<McpImageBlock>, ShareAudit) {
    let summary = fulcrum::format_capture_summary(fulcrum::CaptureMeta {
        kind: &payload.kind,
        target: Some(&payload.target),
        app_id: payload.app_id.as_deref(),
        title: payload.title.as_deref(),
        width: Some(payload.width),
        height: Some(payload.height),
        scale: Some(payload.scale),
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

impl Service {
    /// Validates `SendShare.share_thread` against cross-thread aliasing:
    /// `share_thread` is only valid when creating a brand-new thread, must be
    /// a `"pending:..."` key, and must not already be aliased to another thread.
    pub(super) fn validate_send_shares(&self, shares: &[SendShare], is_new_thread: bool) -> Result<(), RequestOutcome> {
        for share in shares {
            if let Some(alias) = share.share_thread.as_deref() {
                if !is_new_thread {
                    return Err(error_outcome(
                        "invalid-request",
                        "share_thread may only be supplied when starting a new thread.",
                    ));
                }
                if !alias.starts_with("pending:") || alias.len() <= "pending:".len() {
                    return Err(error_outcome(
                        "invalid-request",
                        "share_thread must be a non-empty pending: share key.",
                    ));
                }
                if self.turns.pending_share_aliases.values().any(|used| used == alias) {
                    return Err(error_outcome(
                        "invalid-request",
                        "That pending share key is already bound to another thread.",
                    ));
                }
            }
        }
        Ok(())
    }

    /// Fetches explicit clipboard/selection/window/display shares attached on
    /// `send` from Fulcrum once, wrapping text in escaped untrusted-content
    /// fences, holding images in memory only, and returning only lightweight
    /// audit metadata for SQLite.
    ///
    /// Fails explicitly when the person attached a Share that Fulcrum cannot
    /// satisfy (locked, not shared, missing target, timeout, or unavailable)
    /// rather than silently sending the message without the attachment.
    pub(super) fn fetch_attached_shares(
        &mut self,
        thread_id: &str,
        shares: &[SendShare],
        _log: &mut Log,
    ) -> Result<AttachedSharePayload, RequestOutcome> {
        let mut out = AttachedSharePayload {
            thread_id: thread_id.to_string(),
            ..Default::default()
        };
        if shares.is_empty() {
            return Ok(out);
        }
        if self.fulcrum.is_none() {
            return Err(error_outcome(
                "share-failed",
                "Could not read the attached share: Fulcrum is not connected.",
            ));
        }
        let now = unix_now();
        let mut blocks = Vec::new();
        for share in shares {
            let fulcrum_key = share.share_thread.as_deref().unwrap_or(thread_id).to_string();
            if share.scope == "allowance"
                && out.pending_alias.is_none()
                && let Some(alias) = share.share_thread.as_deref()
                && alias != thread_id
            {
                out.pending_alias = Some(alias.to_string());
            }
            let client = self.fulcrum.as_mut().expect("checked above");
            match share.kind.as_str() {
                "clipboard" => {
                    let read = match client.read_clipboard(&fulcrum_key, true, fulcrum::SHARE_READ_TIMEOUT) {
                        Ok(read) => read,
                        Err(FulcrumError::Locked) => {
                            return Err(error_outcome(
                                "locked",
                                "The desktop is locked; the clipboard cannot be shared right now.",
                            ));
                        }
                        Err(FulcrumError::NotShared) => {
                            return Err(error_outcome(
                                "not-shared",
                                "Fulcrum has no active clipboard share for this message.",
                            ));
                        }
                        Err(FulcrumError::NotFound(msg)) | Err(FulcrumError::Unavailable(msg)) => {
                            return Err(error_outcome(
                                "share-failed",
                                &format!("Could not read the shared clipboard: {msg}"),
                            ));
                        }
                    };
                    match read.clipboard {
                        ClipboardPayload::Empty => {
                            out.audits.push(ShareAudit {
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
                                title: None,
                                app_id: None,
                                width: None,
                                height: None,
                                scale: None,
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
                            out.images.push(AttachedShareImage {
                                kind: "clipboard".to_string(),
                                target: None,
                                app_id: None,
                                title: None,
                                width: None,
                                height: None,
                                scale: None,
                                image: PromptImage {
                                    mime_type: mime.clone(),
                                    data_base64,
                                },
                            });
                            out.audits.push(ShareAudit {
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
                            title: None,
                            app_id: None,
                            width: None,
                            height: None,
                            scale: None,
                            mime,
                            bytes: bytes as u64,
                            truncated,
                            timestamp: now,
                        });
                    }
                }
                "window" => {
                    let target = share.target.as_deref().unwrap_or("");
                    let cap = match client.capture_window(&fulcrum_key, target, fulcrum::SHARE_READ_TIMEOUT) {
                        Ok(cap) => cap,
                        Err(FulcrumError::Locked) => {
                            return Err(error_outcome(
                                "locked",
                                "The desktop is locked; windows cannot be captured right now.",
                            ));
                        }
                        Err(FulcrumError::NotShared) => {
                            return Err(error_outcome(
                                "not-shared",
                                "Fulcrum has no active share for that window.",
                            ));
                        }
                        Err(FulcrumError::NotFound(_)) => {
                            return Err(error_outcome("share-failed", "The shared window is no longer open."));
                        }
                        Err(FulcrumError::Unavailable(msg)) => {
                            return Err(error_outcome(
                                "share-failed",
                                &format!("Could not capture the shared window: {msg}"),
                            ));
                        }
                    };
                    out.images.push(AttachedShareImage {
                        kind: "window".to_string(),
                        target: Some(cap.target.clone()),
                        app_id: cap.app_id.clone(),
                        title: cap.title.clone(),
                        width: Some(cap.width),
                        height: Some(cap.height),
                        scale: Some(cap.scale),
                        image: PromptImage {
                            mime_type: cap.mime.clone(),
                            data_base64: cap.data_base64,
                        },
                    });
                    out.audits.push(ShareAudit {
                        kind: "window".to_string(),
                        target: Some(cap.target),
                        title: cap.title,
                        app_id: cap.app_id,
                        width: Some(cap.width),
                        height: Some(cap.height),
                        scale: Some(cap.scale),
                        mime: cap.mime,
                        bytes: cap.bytes as u64,
                        truncated: false,
                        timestamp: now,
                    });
                }
                "display" => {
                    let target = share.target.as_deref().unwrap_or("");
                    let cap = match client.capture_display(&fulcrum_key, target, fulcrum::SHARE_READ_TIMEOUT) {
                        Ok(cap) => cap,
                        Err(FulcrumError::Locked) => {
                            return Err(error_outcome(
                                "locked",
                                "The desktop is locked; displays cannot be captured right now.",
                            ));
                        }
                        Err(FulcrumError::NotShared) => {
                            return Err(error_outcome(
                                "not-shared",
                                "Fulcrum has no active share for that display.",
                            ));
                        }
                        Err(FulcrumError::NotFound(_)) => {
                            return Err(error_outcome(
                                "share-failed",
                                "The shared display is no longer connected.",
                            ));
                        }
                        Err(FulcrumError::Unavailable(msg)) => {
                            return Err(error_outcome(
                                "share-failed",
                                &format!("Could not capture the shared display: {msg}"),
                            ));
                        }
                    };
                    out.images.push(AttachedShareImage {
                        kind: "display".to_string(),
                        target: Some(cap.target.clone()),
                        app_id: None,
                        title: None,
                        width: Some(cap.width),
                        height: Some(cap.height),
                        scale: Some(cap.scale),
                        image: PromptImage {
                            mime_type: cap.mime.clone(),
                            data_base64: cap.data_base64,
                        },
                    });
                    out.audits.push(ShareAudit {
                        kind: "display".to_string(),
                        target: Some(cap.target),
                        title: None,
                        app_id: None,
                        width: Some(cap.width),
                        height: Some(cap.height),
                        scale: Some(cap.scale),
                        mime: cap.mime,
                        bytes: cap.bytes as u64,
                        truncated: false,
                        timestamp: now,
                    });
                }
                _ => {}
            }
        }
        if !blocks.is_empty() {
            out.prompt = Some(blocks.join("\n\n"));
        }
        Ok(out)
    }

    /// Resolves fetched share images (clipboard PNGs, window captures, display
    /// captures) at prompt-dispatch time once the harness has reported its
    /// `prompt_capabilities.image`: passes native `PromptImage` blocks when
    /// supported (with a brief metadata caption for window/display captures),
    /// or writes `0600` volatile PNG captures under
    /// `$XDG_RUNTIME_DIR/crowbar-lever/captures/` otherwise.
    ///
    /// If volatile storage fails for an image, removes that undelivered image's
    /// audit so recorded metadata never claims an image was shared when it was
    /// not.
    pub(super) fn resolve_share_images(
        &mut self,
        thread_id: &str,
        images: Vec<AttachedShareImage>,
        audits: &mut Vec<ShareAudit>,
    ) -> (Vec<PromptImage>, Vec<String>) {
        if images.is_empty() {
            return (Vec::new(), Vec::new());
        }
        let supports_images = self
            .harness
            .as_ref()
            .is_some_and(|h| h.capabilities().supports_prompt_images);
        if supports_images {
            let mut prompt_images = Vec::with_capacity(images.len());
            let mut captions = Vec::new();
            for img in images {
                if img.kind != "clipboard" {
                    captions.push(fulcrum::format_shared_capture_caption(fulcrum::CaptureMeta {
                        kind: &img.kind,
                        target: img.target.as_deref(),
                        app_id: img.app_id.as_deref(),
                        title: img.title.as_deref(),
                        width: img.width,
                        height: img.height,
                        scale: img.scale,
                    }));
                }
                prompt_images.push(img.image);
            }
            return (prompt_images, captions);
        }
        let mut fallback_blocks = Vec::new();
        for img in images {
            if let Some(path) = self.write_volatile_capture(thread_id, &img.image.data_base64) {
                fallback_blocks.push(fulcrum::format_shared_capture_image_path(
                    fulcrum::CaptureMeta {
                        kind: &img.kind,
                        target: img.target.as_deref(),
                        app_id: img.app_id.as_deref(),
                        title: img.title.as_deref(),
                        width: img.width,
                        height: img.height,
                        scale: img.scale,
                    },
                    &path,
                ));
            } else {
                audits.retain(|a| !(a.kind == img.kind && a.target == img.target && a.mime.starts_with("image/")));
                let what = match img.kind.as_str() {
                    "window" => "window capture",
                    "display" => "display capture",
                    _ => "clipboard image",
                };
                fallback_blocks.push(format!(
                    "[Note: the attached {what} could not be written to volatile capture storage and was not delivered.]"
                ));
            }
        }
        (Vec::new(), fallback_blocks)
    }

    fn read_share_from_fulcrum(
        &mut self,
        thread_id: &str,
        tool: &str,
        target: Option<&str>,
    ) -> Result<(String, Option<McpImageBlock>, ShareAudit), FulcrumError> {
        let alias = self.turns.pending_share_aliases.get(thread_id).cloned();
        let Some(client) = self.fulcrum.as_mut() else {
            return Err(FulcrumError::Unavailable("Fulcrum is not configured.".to_string()));
        };
        let now = unix_now();
        match tool {
            mcp::TOOL_READ_CLIPBOARD => {
                let res = match client.read_clipboard(thread_id, false, fulcrum::SHARE_READ_TIMEOUT) {
                    Ok(ok) => {
                        // Direct lookup succeeded (bind_share finished); prune any stale alias.
                        self.turns.pending_share_aliases.remove(thread_id);
                        Ok(ok)
                    }
                    Err(FulcrumError::NotShared) if alias.is_some() => {
                        client.read_clipboard(alias.as_deref().unwrap(), false, fulcrum::SHARE_READ_TIMEOUT)
                    }
                    other => other,
                }?;
                Ok(format_mcp_clipboard(res.clipboard, now))
            }
            mcp::TOOL_READ_SELECTION => {
                let res = match client.read_selection(thread_id, fulcrum::SHARE_READ_TIMEOUT) {
                    Ok(ok) => {
                        self.turns.pending_share_aliases.remove(thread_id);
                        Ok(ok)
                    }
                    Err(FulcrumError::NotShared) if alias.is_some() => {
                        client.read_selection(alias.as_deref().unwrap(), fulcrum::SHARE_READ_TIMEOUT)
                    }
                    other => other,
                }?;
                let (text, audit) = format_mcp_selection(res, now);
                Ok((text, None, audit))
            }
            mcp::TOOL_CAPTURE_WINDOW => {
                let id = target.ok_or_else(|| FulcrumError::Unavailable("Missing window ID.".to_string()))?;
                let res = match client.capture_window(thread_id, id, fulcrum::SHARE_READ_TIMEOUT) {
                    Ok(ok) => {
                        self.turns.pending_share_aliases.remove(thread_id);
                        Ok(ok)
                    }
                    Err(FulcrumError::NotShared) if alias.is_some() => {
                        client.capture_window(alias.as_deref().unwrap(), id, fulcrum::SHARE_READ_TIMEOUT)
                    }
                    other => other,
                }?;
                Ok(format_mcp_capture(res, now))
            }
            mcp::TOOL_CAPTURE_DISPLAY => {
                let name = target.ok_or_else(|| FulcrumError::Unavailable("Missing display name.".to_string()))?;
                let res = match client.capture_display(thread_id, name, fulcrum::SHARE_READ_TIMEOUT) {
                    Ok(ok) => {
                        self.turns.pending_share_aliases.remove(thread_id);
                        Ok(ok)
                    }
                    Err(FulcrumError::NotShared) if alias.is_some() => {
                        client.capture_display(alias.as_deref().unwrap(), name, fulcrum::SHARE_READ_TIMEOUT)
                    }
                    other => other,
                }?;
                Ok(format_mcp_capture(res, now))
            }
            other => Err(FulcrumError::Unavailable(format!("Unknown share tool: {other}"))),
        }
    }

    fn resolve_share_request_label(&mut self, kind: &str, target: Option<&str>) -> Option<String> {
        let target = target?;
        match kind {
            "display" => Some(target.to_string()),
            "window" => {
                let snap = self
                    .fulcrum
                    .as_mut()
                    .and_then(|client| client.fetch_snapshot(fulcrum::SNAPSHOT_TIMEOUT));
                if let Some(win) = snap.and_then(|s| s.windows.into_iter().find(|w| w.id == target)) {
                    let app = short_app_label(&win.app_id);
                    let title = win.title.trim();
                    if !app.is_empty() && !title.is_empty() && !title.eq_ignore_ascii_case(app) {
                        return Some(format!("{app} — {title}"));
                    }
                    if !title.is_empty() {
                        return Some(title.to_string());
                    }
                    if !app.is_empty() {
                        return Some(app.to_string());
                    }
                }
                Some(target.to_string())
            }
            _ => None,
        }
    }

    /// Handles MCP `read_clipboard`, `read_selection`, `capture_window`, and
    /// `capture_display` tool calls. When Fulcrum reports `NotShared` and a
    /// drawer surface is attached, pauses the tool call and emits an inline
    /// `share-request` card.
    pub(super) fn handle_mcp_share_tool(
        &mut self,
        peer_id: u64,
        thread_id: &str,
        turn: u64,
        tool: &str,
        target: Option<String>,
    ) -> RequestOutcome {
        let kind = match tool {
            mcp::TOOL_READ_SELECTION => "selection",
            mcp::TOOL_CAPTURE_WINDOW => "window",
            mcp::TOOL_CAPTURE_DISPLAY => "display",
            _ => "clipboard",
        };
        match self.read_share_from_fulcrum(thread_id, tool, target.as_deref()) {
            Ok((text, image, audit)) => {
                let payload_hint = (audit.mime != "empty" && image.is_none()).then_some(text.as_str());
                self.turns.record_share_audit(thread_id, kind, audit, payload_hint);
                RequestOutcome {
                    reply: Some(mcp_result_json(true, text, image)),
                    subscribe: None,
                    broadcasts: Vec::new(),
                }
            }
            Err(FulcrumError::Locked) => RequestOutcome {
                reply: Some(mcp_result_json(false, share_locked_message(kind).to_string(), None)),
                subscribe: None,
                broadcasts: Vec::new(),
            },
            Err(FulcrumError::NotFound(msg)) => RequestOutcome {
                reply: Some(mcp_result_json(false, msg, None)),
                subscribe: None,
                broadcasts: Vec::new(),
            },
            Err(FulcrumError::Unavailable(msg)) => RequestOutcome {
                reply: Some(mcp_result_json(false, share_unavailable_message(kind, &msg), None)),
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
                        reply: Some(mcp_result_json(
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
                let label = self.resolve_share_request_label(kind, target.as_deref());
                let id = format!("sh-{}", sys::random_hex(6));
                let record = ShareRequestWire {
                    id: id.clone(),
                    kind: kind.to_string(),
                    target: target.clone(),
                    label,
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
                        target,
                        tool: tool.to_string(),
                        record: record.clone(),
                        created_at: Instant::now(),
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
            return error_outcome_for_request("invalid-request", "Expected a string answer field.", request_id);
        };
        if !matches!(answer, "once" | "allowance" | "no") {
            return error_outcome_for_request(
                "invalid-answer",
                &format!("Share requests offer once, allowance, or no, not {answer}."),
                request_id,
            );
        }
        let Some((tool, kind, target, turn)) = self
            .turns
            .waiting_shares
            .get(request_id)
            .filter(|w| w.thread_id == thread_id)
            .map(|w| (w.tool.clone(), w.kind.clone(), w.target.clone(), w.turn))
        else {
            return error_outcome_for_request("no-request", "That share request no longer waits.", request_id);
        };

        if answer == "no" {
            let waiting = self.turns.waiting_shares.remove(request_id).unwrap();
            let what = share_kind_noun(&kind);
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
        match self.read_share_from_fulcrum(thread_id, &tool, target.as_deref()) {
            Ok((text, image, audit)) => {
                let waiting = self.turns.waiting_shares.remove(request_id).unwrap();
                let payload_hint = (audit.mime != "empty" && image.is_none()).then_some(text.as_str());
                self.turns.record_share_audit(thread_id, &kind, audit, payload_hint);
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
            Err(FulcrumError::NotShared) => error_outcome_for_request(
                "not-shared",
                "Fulcrum has no active share for this thread; approve it in the Agent's surface first.",
                request_id,
            ),
            Err(FulcrumError::NotFound(msg)) => {
                let waiting = self.turns.waiting_shares.remove(request_id).unwrap();
                self.pending_peer_replies.push(PeerReply {
                    peer_id: waiting.peer_id,
                    message: mcp_result_json(false, msg.clone(), None),
                    subscribe: None,
                });
                let mut record = waiting.record;
                record.state = "withdrawn".to_string();
                let mut outcome = error_outcome_for_request("not-found", &msg, request_id);
                outcome.broadcasts.push(Broadcast {
                    thread_id: thread_id.to_string(),
                    message: share_request_event_json(thread_id, turn, &record),
                });
                outcome
            }
            Err(FulcrumError::Locked) => {
                let waiting = self.turns.waiting_shares.remove(request_id).unwrap();
                self.pending_peer_replies.push(PeerReply {
                    peer_id: waiting.peer_id,
                    message: mcp_result_json(false, share_locked_message(&kind).to_string(), None),
                    subscribe: None,
                });
                let mut record = waiting.record;
                record.state = "withdrawn".to_string();
                let mut outcome = error_outcome_for_request("locked", "The desktop is locked.", request_id);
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
                    message: mcp_result_json(false, share_unavailable_message(&kind, &msg), None),
                    subscribe: None,
                });
                let mut record = waiting.record;
                record.state = "withdrawn".to_string();
                let mut outcome = error_outcome_for_request("unavailable", &msg, request_id);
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

    /// Time until the next paused inline Share card expires, if any.
    pub(super) fn next_share_request_timeout(&self) -> Option<Duration> {
        self.turns
            .waiting_shares
            .values()
            .map(|w| self.share_request_timeout.saturating_sub(w.created_at.elapsed()))
            .min()
    }

    /// Withdraws paused inline Share cards whose wait exceeded `share_request_timeout`.
    pub(super) fn expire_waiting_shares(&mut self) -> Vec<Broadcast> {
        let timeout = self.share_request_timeout;
        self.withdraw_waiting_shares(
            |w| w.created_at.elapsed() >= timeout,
            "The share request timed out before the person answered.",
        )
    }

    /// Time until the next volatile capture file expires under TTL, if any.
    pub(super) fn next_capture_expiry(&self) -> Option<Duration> {
        self.capture_files
            .values()
            .flat_map(|entries| entries.iter())
            .map(|entry| self.capture_ttl.saturating_sub(entry.created_at.elapsed()))
            .min()
    }

    /// Removes volatile capture PNG files older than `capture_ttl`.
    pub(super) fn sweep_expired_captures(&mut self) {
        let ttl = self.capture_ttl;
        self.capture_files.retain(|_, entries| {
            entries.retain(|entry| {
                if entry.created_at.elapsed() >= ttl {
                    let _ = std::fs::remove_file(&entry.path);
                    false
                } else {
                    true
                }
            });
            !entries.is_empty()
        });
    }

    /// Revokes a thread's Fulcrum shares and removes any volatile capture files
    /// and queued in-memory share payloads when a thread is archived or deleted.
    pub(super) fn cleanup_thread_shares(&mut self, thread_id: &str) {
        let alias = self.turns.pending_share_aliases.remove(thread_id);
        self.turns.clear_share_audits_for_thread(thread_id);
        self.turns
            .queued_shares
            .retain(|_, payload| payload.thread_id != thread_id);
        if let Some(client) = self.fulcrum.as_mut() {
            client.revoke_thread_shares(thread_id, fulcrum::SNAPSHOT_TIMEOUT);
            if let Some(alias) = alias {
                client.revoke_thread_shares(&alias, fulcrum::SNAPSHOT_TIMEOUT);
            }
        }
        if let Some(entries) = self.capture_files.remove(thread_id) {
            for entry in entries {
                let _ = std::fs::remove_file(entry.path);
            }
        }
    }

    /// Removes all volatile capture PNG files created by this Lever instance.
    pub(super) fn cleanup_all_captures(&mut self) {
        for (_, entries) in self.capture_files.drain() {
            for entry in entries {
                let _ = std::fs::remove_file(entry.path);
            }
        }
    }

    /// Writes a `0600` PNG file into volatile `$XDG_RUNTIME_DIR/crowbar-lever/captures/`
    /// (falling back to a private `0700` UID-owned directory under `temp_dir` when
    /// `XDG_RUNTIME_DIR` is unset) for harnesses that do not advertise native
    /// `prompt_capabilities.image`.
    fn write_volatile_capture(&mut self, thread_id: &str, data_base64: &str) -> Option<PathBuf> {
        let bytes = fulcrum::decode_base64(data_base64)?;
        let path = write_volatile_capture_bytes(
            &volatile_capture_dirs(std::env::var_os("XDG_RUNTIME_DIR").as_deref()),
            thread_id,
            &bytes,
        )?;
        self.capture_files
            .entry(thread_id.to_string())
            .or_default()
            .push(CaptureEntry {
                path: path.clone(),
                created_at: Instant::now(),
            });
        Some(path)
    }

    /// Sanitizes an act's `detail` before persisting to SQLite so raw clipboard
    /// or primary selection contents returned by MCP can never enter the database
    /// or its WAL.
    ///
    /// - Keyed by `(thread_id, scope_id, harness_call_id)` (`""` for root acts,
    ///   subagent ID for child acts) so root and subagent call IDs stay isolated.
    /// - When `is_new` is true (`ToolCall`), resets prior tracking ONLY when
    ///   `prev_turn != turn` to match `Store::upsert_act`, so a call ID reused
    ///   on a later turn records its own fresh `ShareAudit` while duplicate
    ///   same-turn `ToolCall`s keep their classification and consumed state.
    /// - Matches exact/strong payload fingerprints in priority order (even when
    ///   the share title is already known) so concurrent reads bind their own
    ///   exact `ShareAudit` and raw text from the current turn never leaks.
    ///
    /// Returns `(safe_detail, replace_detail)`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn sanitize_share_act_detail(
        &mut self,
        thread_id: &str,
        scope_id: &str,
        turn: u64,
        harness_call_id: &str,
        is_new: bool,
        act_kind: Option<&str>,
        title: Option<&str>,
        state: Option<&str>,
        raw_detail: Option<&str>,
    ) -> (Option<String>, bool) {
        let call_key = (thread_id.to_string(), scope_id.to_string(), harness_call_id.to_string());
        // Match `Store::upsert_act`'s turn-scoping: reset prior classification
        // on `is_new` ONLY when a later turn reuses `harness_call_id`, so a
        // duplicate same-turn `ToolCall` cannot wipe or steal a completed audit.
        if is_new {
            if self
                .turns
                .share_act_calls
                .get(&call_key)
                .is_some_and(|s| s.turn != turn)
            {
                self.turns.share_act_calls.remove(&call_key);
            }
            if self
                .turns
                .known_non_share_acts
                .get(&call_key)
                .is_some_and(|&prev_turn| prev_turn != turn)
            {
                self.turns.known_non_share_acts.remove(&call_key);
            }
        }
        let known_non_share = self.turns.known_non_share_acts.contains_key(&call_key);
        let title_or_prior_kind = title
            .and_then(fulcrum::share_tool_kind)
            .or_else(|| self.turns.share_act_calls.get(&call_key).map(|s| s.kind));
        let mut matched_audit = None;
        let mut fingerprint_only_redaction = false;
        let detected = if let Some(kind) = title_or_prior_kind {
            // Even for a title-recognized Share act, match its own payload first
            // so it consumes its own exact audit rather than stealing a
            // concurrent arbitrary-title call's audit/fingerprint.
            let needs_audit = self
                .turns
                .share_act_calls
                .get(&call_key)
                .is_none_or(|s| !s.audit_consumed && s.pending_audit.is_none());
            if needs_audit
                && let Some(d) = raw_detail
                && let Some((_, audit)) = self
                    .turns
                    .take_matching_share_audit(thread_id, Some(kind), act_kind, true, d)
            {
                matched_audit = Some(audit);
            }
            Some(kind)
        } else if let Some(d) = raw_detail {
            if let Some((kind, audit)) = self.turns.take_matching_share_audit(thread_id, None, act_kind, true, d) {
                matched_audit = Some(audit);
                Some(kind)
            } else if let Some(kind) = self.turns.matches_turn_share_fingerprint(thread_id, d) {
                // Retained turn-wide fingerprint match redacts raw detail
                // without consuming a queued audit belonging to another read.
                fingerprint_only_redaction = true;
                Some(kind)
            } else if d.contains("iVBORw0KGgo") && self.turns.has_pending_share_audit(thread_id) {
                // Defensive SQLite privacy guard: never persist echoed base64 PNG payloads.
                fingerprint_only_redaction = true;
                Some("window")
            } else {
                None
            }
        } else {
            None
        };
        let Some(kind) = detected else {
            if known_non_share {
                return (raw_detail.map(str::to_string), false);
            }
            if self.turns.has_pending_share_audit(thread_id) {
                if title.is_none_or(is_placeholder_act_title) {
                    return (None, false);
                }
                // Concrete non-placeholder title whose detail did not match any
                // pending share payload: record it as non-share so concurrent
                // unrelated acts (e.g., `Run ls`) never lose their output.
                self.turns.known_non_share_acts.insert(call_key, turn);
                return (raw_detail.map(str::to_string), false);
            }
            if let Some(t) = title
                && !is_placeholder_act_title(t)
            {
                self.turns.known_non_share_acts.insert(call_key, turn);
            }
            return (raw_detail.map(str::to_string), false);
        };
        self.turns.known_non_share_acts.remove(&call_key);
        let entry = self.turns.share_act_calls.entry(call_key).or_insert(ShareActState {
            kind,
            turn,
            pending_audit: None,
            audit_consumed: fingerprint_only_redaction,
        });
        entry.kind = kind;
        if let Some(audit) = matched_audit {
            entry.pending_audit = Some(audit);
        }
        if entry.audit_consumed {
            // Preserve any already-saved `ShareAudit` row (or redact a
            // fingerprint-only echo without stealing another read's audit).
            return (None, fingerprint_only_redaction);
        }
        if state == Some("done") {
            entry.audit_consumed = true;
            let audit = entry
                .pending_audit
                .take()
                .or_else(|| self.turns.take_share_audit(thread_id, kind));
            let detail = audit.and_then(|a| serde_json::to_string(&a).ok());
            (detail, true)
        } else {
            (None, true)
        }
    }
}

fn share_kind_noun(kind: &str) -> &'static str {
    match kind {
        "selection" => "primary selection",
        "window" => "window",
        "display" => "display",
        _ => "clipboard",
    }
}

fn share_locked_message(kind: &str) -> &'static str {
    match kind {
        "window" | "display" => "The desktop is locked; captures cannot be taken while locked.",
        _ => "The desktop is locked; clipboard and primary selection cannot be read while locked.",
    }
}

fn share_unavailable_message(kind: &str, msg: &str) -> String {
    match kind {
        "window" => format!("Window capture is not available right now: {msg}"),
        "display" => format!("Display capture is not available right now: {msg}"),
        _ => format!("Clipboard is not available right now: {msg}"),
    }
}

fn short_app_label(app_id: &str) -> &str {
    let trimmed = app_id.trim();
    trimmed.rsplit('.').next().filter(|s| !s.is_empty()).unwrap_or(trimmed)
}

fn is_placeholder_act_title(title: &str) -> bool {
    let trimmed = title.trim();
    trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("tool")
        || trimmed.eq_ignore_ascii_case("act")
        || trimmed.eq_ignore_ascii_case("mcp")
}

fn volatile_capture_dirs(xdg_runtime_dir: Option<&std::ffi::OsStr>) -> (PathBuf, PathBuf) {
    let uid = sys::current_uid();
    match xdg_runtime_dir.filter(|v| !v.is_empty()) {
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
    }
}

fn ensure_private_dir(target: &Path, uid: u32) -> Option<()> {
    if let Ok(meta) = std::fs::symlink_metadata(target) {
        if meta.file_type().is_symlink() || !meta.is_dir() || meta.uid() != uid {
            return None;
        }
    } else {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(target)
            .ok()?;
    }
    let meta = std::fs::symlink_metadata(target).ok()?;
    if meta.file_type().is_symlink() || !meta.is_dir() || meta.uid() != uid {
        return None;
    }
    sys::chmod(target, 0o700).ok()?;
    Some(())
}

fn write_volatile_capture_bytes(dirs: &(PathBuf, PathBuf), thread_id: &str, bytes: &[u8]) -> Option<PathBuf> {
    let uid = sys::current_uid();
    ensure_private_dir(&dirs.0, uid)?;
    ensure_private_dir(&dirs.1, uid)?;
    let safe_tid: String = thread_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect();
    let path = dirs.1.join(format!("{safe_tid}-{}.png", sys::random_hex(6)));
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)
        .ok()?;
    if sys::fchmod(&file, 0o600).is_err() {
        let _ = std::fs::remove_file(&path);
        return None;
    }
    if file.write_all(bytes).is_err() {
        let _ = std::fs::remove_file(&path);
        return None;
    }
    Some(path)
}

/// Startup orphan sweep: removes any leftover `.png` files in this user's
/// verified volatile captures directory from a prior abruptly exited Lever.
pub fn sweep_stale_captures_dir() {
    sweep_stale_captures_in(&volatile_capture_dirs(std::env::var_os("XDG_RUNTIME_DIR").as_deref()));
}

fn sweep_stale_captures_in(dirs: &(PathBuf, PathBuf)) {
    let uid = sys::current_uid();
    for target in [&dirs.0, &dirs.1] {
        let Ok(meta) = std::fs::symlink_metadata(target) else {
            return;
        };
        if meta.file_type().is_symlink() || !meta.is_dir() || meta.uid() != uid {
            return;
        }
    }
    let Ok(entries) = std::fs::read_dir(&dirs.1) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("png")
            && let Ok(meta) = std::fs::symlink_metadata(&path)
            && meta.file_type().is_file()
            && meta.uid() == uid
        {
            let _ = std::fs::remove_file(&path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn volatile_capture_uses_private_uid_fallback_when_xdg_runtime_dir_is_unset() {
        let dirs = volatile_capture_dirs(None);
        let uid = sys::current_uid();
        assert!(dirs.0.ends_with(format!("crowbar-lever-{uid}")));
        assert!(dirs.1.ends_with("captures"));

        let path = write_volatile_capture_bytes(&dirs, "t-fallback", b"\x89PNG").expect("write capture");
        let meta = std::fs::symlink_metadata(&path).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        assert_eq!(meta.uid(), uid);
        let dir_meta = std::fs::symlink_metadata(&dirs.1).unwrap();
        assert_eq!(dir_meta.permissions().mode() & 0o777, 0o700);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn volatile_capture_refuses_symlinked_directory_and_sweeps_stale_files() {
        let base = std::env::temp_dir().join(format!("crowbar-lever-share-test-{}", sys::random_hex(6)));
        let real_target = base.join("real");
        std::fs::create_dir_all(&real_target).unwrap();
        let sym_root = base.join("sym-root");
        std::os::unix::fs::symlink(&real_target, &sym_root).unwrap();
        let sym_dirs = (sym_root.clone(), sym_root.join("captures"));
        assert!(
            write_volatile_capture_bytes(&sym_dirs, "t-sym", b"\x89PNG").is_none(),
            "must refuse writing through a symlinked root directory"
        );

        let clean_root = base.join("clean-root");
        let clean_dirs = (clean_root.clone(), clean_root.join("captures"));
        let orphan = write_volatile_capture_bytes(&clean_dirs, "t-old", b"\x89PNG").unwrap();
        assert!(orphan.exists());
        sweep_stale_captures_in(&clean_dirs);
        assert!(!orphan.exists(), "startup sweep must remove orphaned PNG captures");
        let _ = std::fs::remove_dir_all(&base);
    }
}
