//! Fulcrum-enforced Shares, turn-attached clipboard delivery, paused MCP inline
//! Share requests, volatile capture fallback, and SQLite privacy enforcement
//! (ADR 0044).

use super::Service;
use super::turns::{ShareActState, ShareAuditMatch, map_capture_point, map_capture_rect};
use super::wire::{
    Broadcast, PeerReply, RequestOutcome, act_event_json, error_outcome, error_outcome_for_request,
    share_request_event_json, subagent_act_event_json, to_wire, unix_now,
};
use crate::fulcrum::{self, CapturePayload, ClipboardPayload, FulcrumError, InputDonePayload, SelectionPayload};
use crate::harness::PromptImage;
use crate::log::Log;
use crate::mcp;
use crate::store::{ActPatch, SubagentActPatch};
use crate::sys;
use crowbar_ipc::protocol::{McpImageBlock, Reply as WireReply, SendShare, ShareAudit, ShareRequestWire};
use serde_json::{Value, json};
use std::ffi::{CStr, CString, OsStr};
use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Time-to-live for volatile capture PNG files written for harnesses without
/// native `prompt_capabilities.image` (ADR 0044).
pub(super) const CAPTURE_TTL: Duration = Duration::from_secs(15 * 60);
/// Maximum time an inline Share card pauses an MCP tool call before expiring.
pub(super) const SHARE_REQUEST_TIMEOUT: Duration = Duration::from_secs(180);

/// One volatile capture file tracked for TTL expiry, thread cleanup, and exit cleanup.
pub(super) struct CaptureEntry {
    pub(super) runtime_root: PathBuf,
    pub(super) filename: String,
    pub(super) created_at: Instant,
}

/// A parsed input or zoom tool call stored while waiting on an inline Share card.
#[derive(Clone, Debug)]
pub(super) enum PendingInputOp {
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
    pub(super) fn window_id(&self) -> &str {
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

    pub(super) fn share_kind(&self) -> &'static str {
        match self {
            Self::Zoom { .. } => "window",
            _ => "use_window",
        }
    }
}

/// An MCP `read_clipboard`, `read_selection`, `capture_window`,
/// `capture_display`, `capture`, `zoom`, or input tool call paused while
/// waiting for the person to answer an inline Share card in the drawer.
pub(super) struct WaitingShare {
    pub(super) id: String,
    pub(super) peer_id: u64,
    pub(super) thread_id: String,
    pub(super) turn: u64,
    pub(super) subagent_id: Option<String>,
    pub(super) kind: String,
    pub(super) target: Option<String>,
    pub(super) tool: String,
    pub(super) input_op: Option<PendingInputOp>,
    pub(super) record: ShareRequestWire,
    pub(super) created_at: Instant,
}

/// An attached PNG image (clipboard image, window capture, or display capture)
/// held strictly in memory until prompt dispatch (never persisted to SQLite).
#[derive(Clone)]
pub(super) struct AttachedShareImage {
    pub(super) kind: String,
    pub(super) use_share: bool,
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
        if !matches!(
            share.kind.as_str(),
            "clipboard" | "window" | "display" | "use_window" | "use_display"
        ) {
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
            "window" | "display" | "use_window" | "use_display" => {
                if share.target.as_deref().is_none_or(|t| t.trim().is_empty()) {
                    return Err(error_outcome(
                        "invalid-request",
                        &format!("{} shares require a non-empty target.", share.kind),
                    ));
                }
            }
            other => {
                return Err(error_outcome(
                    "invalid-request",
                    &format!("Unsupported share kind {other}."),
                ));
            }
        }
    }
    Ok(shares)
}

pub(super) fn mcp_result_json(ok: bool, text: String, image: Option<McpImageBlock>) -> Value {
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
            let is_use = matches!(share.kind.as_str(), "use_window" | "use_display");
            if (share.scope == "allowance" || is_use)
                && out.pending_alias.is_none()
                && let Some(alias) = share.share_thread.as_deref()
                && alias != thread_id
            {
                out.pending_alias = Some(alias.to_string());
            }
            let client = self.fulcrum.as_mut().expect("checked above");
            let once_token = (share.scope == "once" && !is_use)
                .then_some(share.token.as_deref())
                .flatten();
            match share.kind.as_str() {
                "clipboard" => {
                    let read = match client.read_clipboard(
                        &fulcrum_key,
                        true,
                        once_token,
                        None,
                        fulcrum::SHARE_READ_TIMEOUT,
                    ) {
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
                        Err(FulcrumError::NotFound(msg))
                        | Err(FulcrumError::NotVisible(msg))
                        | Err(FulcrumError::InUse(msg))
                        | Err(FulcrumError::SteppedIn(msg))
                        | Err(FulcrumError::Stopped(msg))
                        | Err(FulcrumError::InvalidRequest(msg))
                        | Err(FulcrumError::Unavailable(msg)) => {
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
                                use_share: false,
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
                "window" | "use_window" => {
                    let target = share.target.as_deref().unwrap_or("");
                    let cap = match client.capture_window(&fulcrum_key, target, once_token, fulcrum::SHARE_READ_TIMEOUT)
                    {
                        Ok(cap) => cap,
                        Err(FulcrumError::Locked) => {
                            return Err(error_outcome(
                                "locked",
                                "The desktop is locked; windows cannot be captured or used right now.",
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
                        Err(FulcrumError::NotVisible(msg)) => {
                            return Err(error_outcome(
                                "share-failed",
                                &format!("That window cannot be captured right now: {msg}"),
                            ));
                        }
                        Err(FulcrumError::InUse(msg))
                        | Err(FulcrumError::SteppedIn(msg))
                        | Err(FulcrumError::Stopped(msg))
                        | Err(FulcrumError::InvalidRequest(msg))
                        | Err(FulcrumError::Unavailable(msg)) => {
                            return Err(error_outcome(
                                "share-failed",
                                &format!("Could not capture the shared window: {msg}"),
                            ));
                        }
                    };
                    self.turns.remember_window_capture(thread_id, &cap.target, &cap);
                    out.images.push(AttachedShareImage {
                        kind: "window".to_string(),
                        use_share: share.kind == "use_window",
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
                        kind: share.kind.clone(),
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
                "display" | "use_display" => {
                    let target = share.target.as_deref().unwrap_or("");
                    let cap =
                        match client.capture_display(&fulcrum_key, target, once_token, fulcrum::SHARE_READ_TIMEOUT) {
                            Ok(cap) => cap,
                            Err(FulcrumError::Locked) => {
                                return Err(error_outcome(
                                    "locked",
                                    "The desktop is locked; displays cannot be captured or used right now.",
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
                            Err(FulcrumError::NotVisible(_)) => {
                                return Err(error_outcome(
                                    "share-failed",
                                    "The shared display is not currently visible.",
                                ));
                            }
                            Err(FulcrumError::InUse(msg))
                            | Err(FulcrumError::SteppedIn(msg))
                            | Err(FulcrumError::Stopped(msg))
                            | Err(FulcrumError::InvalidRequest(msg))
                            | Err(FulcrumError::Unavailable(msg)) => {
                                return Err(error_outcome(
                                    "share-failed",
                                    &format!("Could not capture the shared display: {msg}"),
                                ));
                            }
                        };
                    out.images.push(AttachedShareImage {
                        kind: "display".to_string(),
                        use_share: share.kind == "use_display",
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
                        kind: share.kind.clone(),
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
        // Never write volatile fallback PNGs or deliver buffered images after
        // a thread has been archived or deleted.
        if self.store.is_thread_archived(thread_id).unwrap_or(true) {
            audits.retain(|a| !a.mime.starts_with("image/"));
            return (Vec::new(), Vec::new());
        }
        // Record fingerprints for every delivered image so an act echoing its
        // base64 payload later in the turn is always redacted before SQLite.
        for img in &images {
            self.turns
                .record_turn_share_fingerprint(thread_id, &img.kind, &img.image.data_base64);
        }
        let supports_images = self
            .thread_harness(thread_id)
            .is_some_and(|h| h.capabilities().supports_prompt_images);
        if supports_images {
            let mut prompt_images = Vec::with_capacity(images.len());
            let mut captions = Vec::new();
            for img in images {
                if img.kind != "clipboard" {
                    let meta_kind = match (img.kind.as_str(), img.use_share) {
                        ("window", true) => "use_window",
                        ("display", true) => "use_display",
                        (k, _) => k,
                    };
                    captions.push(fulcrum::format_shared_capture_caption(fulcrum::CaptureMeta {
                        kind: meta_kind,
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
                let meta_kind = match (img.kind.as_str(), img.use_share) {
                    ("window", true) => "use_window",
                    ("display", true) => "use_display",
                    (k, _) => k,
                };
                fallback_blocks.push(fulcrum::format_shared_capture_image_path(
                    fulcrum::CaptureMeta {
                        kind: meta_kind,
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
        token: Option<&str>,
    ) -> Result<(String, Option<McpImageBlock>, ShareAudit), FulcrumError> {
        let alias = self.turns.pending_share_aliases.get(thread_id).cloned();
        let Some(client) = self.fulcrum.as_mut() else {
            return Err(FulcrumError::Unavailable("Fulcrum is not configured.".to_string()));
        };
        let now = unix_now();
        match tool {
            mcp::TOOL_READ_CLIPBOARD => {
                let source = target.filter(|s| *s == "agent");
                let res = match client.read_clipboard(thread_id, false, token, source, fulcrum::SHARE_READ_TIMEOUT) {
                    Ok(ok) => Ok(ok),
                    Err(FulcrumError::NotShared) if alias.is_some() && source.is_none() => client.read_clipboard(
                        alias.as_deref().unwrap(),
                        false,
                        token,
                        None,
                        fulcrum::SHARE_READ_TIMEOUT,
                    ),
                    other => other,
                }?;
                // Until the shell binds a new thread's pending share, the
                // Agent's own clipboard lives under the alias its input used.
                let res = match (&res.clipboard, source, alias.as_deref()) {
                    (ClipboardPayload::Empty, Some(_), Some(alias)) => {
                        client.read_clipboard(alias, false, token, source, fulcrum::SHARE_READ_TIMEOUT)?
                    }
                    _ => res,
                };
                let (text, image, mut audit) = format_mcp_clipboard(res.clipboard, now);
                if source.is_some() {
                    audit.target = Some("agent".to_string());
                }
                Ok((text, image, audit))
            }
            mcp::TOOL_READ_SELECTION => {
                let source = target.filter(|s| *s == "agent");
                let res = match client.read_selection(thread_id, token, source, fulcrum::SHARE_READ_TIMEOUT) {
                    Ok(ok) => Ok(ok),
                    Err(FulcrumError::NotShared) if alias.is_some() && source.is_none() => {
                        client.read_selection(alias.as_deref().unwrap(), token, None, fulcrum::SHARE_READ_TIMEOUT)
                    }
                    other => other,
                }?;
                let res = match (&res, source, alias.as_deref()) {
                    (SelectionPayload::Empty, Some(_), Some(alias)) => {
                        client.read_selection(alias, token, source, fulcrum::SHARE_READ_TIMEOUT)?
                    }
                    _ => res,
                };
                let (text, mut audit) = format_mcp_selection(res, now);
                if source.is_some() {
                    audit.target = Some("agent".to_string());
                }
                Ok((text, None, audit))
            }
            mcp::TOOL_CAPTURE_WINDOW | mcp::TOOL_CAPTURE => {
                let id = target.ok_or_else(|| FulcrumError::Unavailable("Missing window ID.".to_string()))?;
                let res = match client.capture_window(thread_id, id, token, fulcrum::SHARE_READ_TIMEOUT) {
                    Ok(ok) => Ok(ok),
                    Err(FulcrumError::NotShared) if alias.is_some() => {
                        client.capture_window(alias.as_deref().unwrap(), id, token, fulcrum::SHARE_READ_TIMEOUT)
                    }
                    other => other,
                }?;
                self.turns.remember_window_capture(thread_id, &res.target, &res);
                Ok(format_mcp_capture(res, now))
            }
            mcp::TOOL_CAPTURE_DISPLAY => {
                let name = target.ok_or_else(|| FulcrumError::Unavailable("Missing display name.".to_string()))?;
                let res = match client.capture_display(thread_id, name, token, fulcrum::SHARE_READ_TIMEOUT) {
                    Ok(ok) => Ok(ok),
                    Err(FulcrumError::NotShared) if alias.is_some() => {
                        client.capture_display(alias.as_deref().unwrap(), name, token, fulcrum::SHARE_READ_TIMEOUT)
                    }
                    other => other,
                }?;
                Ok(format_mcp_capture(res, now))
            }
            other => Err(FulcrumError::Unavailable(format!("Unknown share tool: {other}"))),
        }
    }

    pub(super) fn resolve_share_request_label(
        &mut self,
        thread_id: &str,
        kind: &str,
        target: Option<&str>,
    ) -> Option<String> {
        let target = target?;
        match kind {
            "display" | "use_display" => Some(target.to_string()),
            "window" | "use_window" => {
                let norm_target = normalize_window_id(target);
                let cached = self
                    .turns
                    .latest_desktop_context_for_thread(thread_id)
                    .and_then(|s| s.windows.iter().find(|w| normalize_window_id(&w.id) == norm_target))
                    .cloned();
                let win = cached.or_else(|| {
                    self.fulcrum
                        .as_mut()
                        .and_then(|client| client.fetch_snapshot(fulcrum::SNAPSHOT_TIMEOUT))
                        .and_then(|s| {
                            s.windows
                                .into_iter()
                                .find(|w| normalize_window_id(&w.id) == norm_target)
                        })
                });
                if let Some(win) = win {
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
            mcp::TOOL_CAPTURE_WINDOW | mcp::TOOL_CAPTURE => "window",
            mcp::TOOL_CAPTURE_DISPLAY => "display",
            _ => "clipboard",
        };
        match self.read_share_from_fulcrum(thread_id, tool, target.as_deref(), None) {
            Ok((text, image, audit)) => {
                let payload_hint = (audit.mime != "empty" && (image.is_none() || matches!(kind, "window" | "display")))
                    .then_some(text.as_str());
                let extra_payload = image.as_ref().map(|img| img.data.as_str());
                self.turns
                    .record_share_audit(thread_id, kind, audit, payload_hint, extra_payload);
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
            Err(FulcrumError::NotFound(msg))
            | Err(FulcrumError::NotVisible(msg))
            | Err(FulcrumError::InUse(msg))
            | Err(FulcrumError::SteppedIn(msg))
            | Err(FulcrumError::Stopped(msg))
            | Err(FulcrumError::InvalidRequest(msg)) => RequestOutcome {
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
                let label = self.resolve_share_request_label(thread_id, kind, target.as_deref());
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
                        subagent_id: None,
                        kind: kind.to_string(),
                        target,
                        tool: tool.to_string(),
                        input_op: None,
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

    /// Executes one Agent input or zoom op against Fulcrum, mapping capture pixel
    /// coordinates to window-local logical coordinates and caching fresh captures.
    fn execute_input_op(
        &mut self,
        thread_id: &str,
        op: &PendingInputOp,
        token: Option<&str>,
    ) -> Result<(String, Option<McpImageBlock>, Option<ShareAudit>), FulcrumError> {
        let alias = self.turns.pending_share_aliases.get(thread_id).cloned();
        let coords = self.turns.last_window_capture(thread_id, op.window_id());
        let now = unix_now();
        if let PendingInputOp::Key { key, .. } = op
            && self.terminal_reads.active.is_some()
            && super::terminal::is_foot_pipe_chord(key)
        {
            return Err(FulcrumError::InvalidRequest(
                "A terminal read is in progress; cannot send foot's terminal-pipe chord right now. Use read_terminal or retry in a moment.".to_string(),
            ));
        }
        let Some(client) = self.fulcrum.as_mut() else {
            return Err(FulcrumError::Unavailable("Fulcrum is not configured.".to_string()));
        };

        if let PendingInputOp::Zoom {
            id,
            x,
            y,
            width,
            height,
        } = op
        {
            let crop = map_capture_rect(id, *x, *y, *width, *height, coords).map_err(FulcrumError::InvalidRequest)?;
            let res = match client.capture_window_cropped(thread_id, id, token, Some(crop), fulcrum::SHARE_READ_TIMEOUT)
            {
                Ok(ok) => Ok(ok),
                Err(FulcrumError::NotShared) if alias.is_some() => client.capture_window_cropped(
                    alias.as_deref().unwrap(),
                    id,
                    token,
                    Some(crop),
                    fulcrum::SHARE_READ_TIMEOUT,
                ),
                other => other,
            }?;
            let (base_text, image, audit) = format_mcp_capture(res, now);
            let text = format!("Zoomed region ({x}, {y}, {width}x{height}): {base_text}");
            return Ok((text, image, Some(audit)));
        }

        // Map pixel coordinates before talking to Fulcrum so out-of-bounds or
        // uncached coordinates are cleanly refused instead of silently clamped.
        let mapped_point = match op {
            PendingInputOp::Click { id, x, y, .. } | PendingInputOp::Scroll { id, x, y, .. } => {
                Some(map_capture_point(id, *x, *y, coords).map_err(FulcrumError::InvalidRequest)?)
            }
            _ => None,
        };
        let mapped_drag = match op {
            PendingInputOp::Drag {
                id,
                from_x,
                from_y,
                to_x,
                to_y,
                ..
            } => {
                let from = map_capture_point(id, *from_x, *from_y, coords).map_err(FulcrumError::InvalidRequest)?;
                let to = map_capture_point(id, *to_x, *to_y, coords).map_err(FulcrumError::InvalidRequest)?;
                Some((from, to))
            }
            _ => None,
        };

        let build_req = |tid: &str| -> (Value, Duration) {
            let mut req = match op {
                PendingInputOp::Click { id, button, count, .. } => {
                    let (lx, ly) = mapped_point.unwrap();
                    json!({
                        "op": "input_click",
                        "thread": tid,
                        "id": id,
                        "x": lx,
                        "y": ly,
                        "button": button,
                        "count": count,
                    })
                }
                PendingInputOp::Drag { id, button, .. } => {
                    let ((lfx, lfy), (ltx, lty)) = mapped_drag.unwrap();
                    json!({
                        "op": "input_drag",
                        "thread": tid,
                        "id": id,
                        "from_x": lfx,
                        "from_y": lfy,
                        "to_x": ltx,
                        "to_y": lty,
                        "button": button,
                    })
                }
                PendingInputOp::Scroll { id, dx, dy, .. } => {
                    let (lx, ly) = mapped_point.unwrap();
                    json!({
                        "op": "input_scroll",
                        "thread": tid,
                        "id": id,
                        "x": lx,
                        "y": ly,
                        "dx": dx,
                        "dy": dy,
                    })
                }
                PendingInputOp::Type { id, text, .. } => {
                    json!({
                        "op": "input_text",
                        "thread": tid,
                        "id": id,
                        "text": text,
                    })
                }
                PendingInputOp::Key { id, key, .. } => {
                    json!({
                        "op": "input_key",
                        "thread": tid,
                        "id": id,
                        "key": key,
                    })
                }
                PendingInputOp::Wait { id, .. } => {
                    json!({
                        "op": "input_wait",
                        "thread": tid,
                        "id": id,
                    })
                }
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
            if let Some(ms) = wait_ms {
                req["wait_ms"] = json!(ms);
            }
            if capture {
                req["capture"] = json!(true);
            }
            let pacing_budget_ms = match op {
                PendingInputOp::Type { text, .. } => ((text.chars().count() as u64).saturating_mul(30)).min(12_000),
                PendingInputOp::Drag { .. } => 1_200,
                PendingInputOp::Click { .. } | PendingInputOp::Scroll { .. } => 800,
                PendingInputOp::Key { .. }
                | PendingInputOp::Wait { .. }
                | PendingInputOp::Zoom { .. }
                | PendingInputOp::ReadTerminal { .. } => 0,
            };
            let timeout = Duration::from_millis(wait_ms.unwrap_or(500) + pacing_budget_ms + 4000);
            (req, timeout)
        };

        let (req, timeout) = build_req(thread_id);
        let done: InputDonePayload = match client.send_input_op(&req, timeout) {
            Ok(ok) => Ok(ok),
            Err(FulcrumError::NotShared) if alias.is_some() => {
                let (alias_req, alias_timeout) = build_req(alias.as_deref().unwrap());
                client.send_input_op(&alias_req, alias_timeout)
            }
            other => other,
        }?;

        let summary = describe_input_done(op, done.drawn);
        if let Some(cap) = done.capture {
            self.turns.remember_window_capture(thread_id, &cap.target, &cap);
            let (cap_text, image, audit) = format_mcp_capture(cap, now);
            Ok((format!("{summary} {cap_text}"), image, Some(audit)))
        } else {
            Ok((summary, None, None))
        }
    }

    /// Records one Agent input act (including exact typed text for `type`) in
    /// Lever's SQLite thread record and broadcasts it to subscribed peers.
    fn record_input_act(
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
        let state = if ok { "done" } else { "failed" };
        if let Some(sub_id) = subagent_id {
            let patch = SubagentActPatch {
                subagent_id: sub_id,
                thread_id,
                harness_call_id: &call_id,
                kind: Some("input"),
                title: Some(&title),
                state: Some(state),
                detail: detail.as_deref(),
                replace_detail: true,
            };
            return match self.store.upsert_subagent_act(&patch, unix_now()) {
                Ok(record) => vec![Broadcast {
                    thread_id: thread_id.to_string(),
                    message: subagent_act_event_json(thread_id, turn, sub_id, &record),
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
            state: Some(state),
            detail: detail.as_deref(),
            replace_detail: true,
        };
        match self.store.upsert_act(&patch, unix_now()) {
            Ok((actual_turn, record)) => vec![Broadcast {
                thread_id: thread_id.to_string(),
                message: act_event_json(thread_id, actual_turn, &record),
            }],
            Err(_) => Vec::new(),
        }
    }

    /// Records a failed input tool call whose arguments were rejected before
    /// constructing a `PendingInputOp`, so it does not vanish from the work list.
    pub(super) fn record_failed_input_parse_act(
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
                state: Some("failed"),
                detail: Some(error_text),
                replace_detail: true,
            };
            return match self.store.upsert_subagent_act(&patch, unix_now()) {
                Ok(record) => vec![Broadcast {
                    thread_id: thread_id.to_string(),
                    message: subagent_act_event_json(thread_id, turn, sub_id, &record),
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
            state: Some("failed"),
            detail: Some(error_text),
            replace_detail: true,
        };
        match self.store.upsert_act(&patch, unix_now()) {
            Ok((actual_turn, record)) => vec![Broadcast {
                thread_id: thread_id.to_string(),
                message: act_event_json(thread_id, actual_turn, &record),
            }],
            Err(_) => Vec::new(),
        }
    }

    /// Handles MCP `click`, `double_click`, `drag`, `scroll`, `type`, `key`,
    /// `wait`, and `zoom` tool calls.
    pub(super) fn handle_mcp_input_tool(
        &mut self,
        peer_id: u64,
        thread_id: &str,
        turn: u64,
        subagent_id: Option<String>,
        tool: &str,
        op: PendingInputOp,
    ) -> RequestOutcome {
        self.turns.fulcrum_turn_active.insert(thread_id.to_string());
        let kind = op.share_kind();
        let target = Some(op.window_id().to_string());
        match self.execute_input_op(thread_id, &op, None) {
            Ok((text, image, audit)) => {
                if let Some(audit) = audit {
                    let extra_payload = image.as_ref().map(|img| img.data.as_str());
                    self.turns
                        .record_share_audit(thread_id, "window", audit, Some(text.as_str()), extra_payload);
                }
                let broadcasts = if matches!(op, PendingInputOp::Zoom { .. }) {
                    Vec::new()
                } else {
                    self.record_input_act(thread_id, turn, subagent_id.as_deref(), &op, true, None)
                };
                RequestOutcome {
                    reply: Some(mcp_result_json(true, text, image)),
                    subscribe: None,
                    broadcasts,
                }
            }
            Err(FulcrumError::NotShared) => {
                if self.surface_peers.is_empty() {
                    let msg = format_input_refusal(&FulcrumError::NotShared, kind, false);
                    let broadcasts = if matches!(op, PendingInputOp::Zoom { .. }) {
                        Vec::new()
                    } else {
                        self.record_input_act(thread_id, turn, subagent_id.as_deref(), &op, false, Some(&msg))
                    };
                    return RequestOutcome {
                        reply: Some(mcp_result_json(false, msg, None)),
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
                        subagent_id,
                        kind: kind.to_string(),
                        target,
                        tool: tool.to_string(),
                        input_op: Some(op),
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
            Err(err) => {
                let msg = format_input_refusal(&err, kind, true);
                let broadcasts = if matches!(op, PendingInputOp::Zoom { .. }) {
                    Vec::new()
                } else {
                    self.record_input_act(thread_id, turn, subagent_id.as_deref(), &op, false, Some(&msg))
                };
                RequestOutcome {
                    reply: Some(mcp_result_json(false, msg, None)),
                    subscribe: None,
                    broadcasts,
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
        self.turns.fulcrum_turn_active.insert(thread_id.to_string());
        let Some((tool, kind, target, turn, subagent_id, input_op)) = self
            .turns
            .waiting_shares
            .get(request_id)
            .filter(|w| w.thread_id == thread_id)
            .map(|w| {
                (
                    w.tool.clone(),
                    w.kind.clone(),
                    w.target.clone(),
                    w.turn,
                    w.subagent_id.clone(),
                    w.input_op.clone(),
                )
            })
        else {
            return error_outcome_for_request("no-request", "That share request no longer waits.", request_id);
        };

        if answer == "no" {
            let waiting = self.turns.waiting_shares.remove(request_id).unwrap();
            let what = share_kind_noun(&kind);
            let refusal = if kind == "use_window" || kind == "use_display" {
                format!(
                    "The person chose not to share the use of that {what}. Ask before trying again or explain what needs to be done."
                )
            } else {
                format!("The person chose not to share the {what}.")
            };
            let mut broadcasts = Vec::new();
            if let Some(op) = input_op.as_ref()
                && !matches!(op, PendingInputOp::Zoom { .. } | PendingInputOp::ReadTerminal { .. })
            {
                broadcasts.extend(self.record_input_act(
                    thread_id,
                    turn,
                    subagent_id.as_deref(),
                    op,
                    false,
                    Some(&refusal),
                ));
            }
            self.pending_peer_replies.push(PeerReply {
                peer_id: waiting.peer_id,
                message: mcp_result_json(false, refusal, None),
                subscribe: None,
            });
            let mut record = waiting.record;
            record.state = "answered".to_string();
            record.answer = Some("no".to_string());
            self.turns.heard_from(thread_id);
            broadcasts.push(Broadcast {
                thread_id: thread_id.to_string(),
                message: share_request_event_json(thread_id, turn, &record),
            });
            return RequestOutcome {
                reply: Some(json!({ "reply": "ok" })),
                subscribe: None,
                broadcasts,
            };
        }

        if let Some(op) = input_op {
            if let PendingInputOp::ReadTerminal { id, scope } = op {
                return self.handle_answer_share_read_terminal(request_id, thread_id, answer, &id, &scope);
            }
            let exec_result = if answer == "once" {
                match self.execute_input_op(thread_id, &op, Some(request_id)) {
                    Err(FulcrumError::NotShared) => self.execute_input_op(thread_id, &op, None),
                    other => other,
                }
            } else {
                self.execute_input_op(thread_id, &op, None)
            };
            return match exec_result {
                Ok((text, image, audit)) => {
                    let waiting = self.turns.waiting_shares.remove(request_id).unwrap();
                    if let Some(audit) = audit {
                        let extra_payload = image.as_ref().map(|img| img.data.as_str());
                        self.turns
                            .record_share_audit(thread_id, "window", audit, Some(text.as_str()), extra_payload);
                    }
                    let mut broadcasts = if matches!(op, PendingInputOp::Zoom { .. }) {
                        Vec::new()
                    } else {
                        self.record_input_act(thread_id, turn, subagent_id.as_deref(), &op, true, None)
                    };
                    self.pending_peer_replies.push(PeerReply {
                        peer_id: waiting.peer_id,
                        message: mcp_result_json(true, text, image),
                        subscribe: None,
                    });
                    let mut record = waiting.record;
                    record.state = "answered".to_string();
                    record.answer = Some(answer.to_string());
                    self.turns.heard_from(thread_id);
                    broadcasts.push(Broadcast {
                        thread_id: thread_id.to_string(),
                        message: share_request_event_json(thread_id, turn, &record),
                    });
                    RequestOutcome {
                        reply: Some(json!({ "reply": "ok" })),
                        subscribe: None,
                        broadcasts,
                    }
                }
                Err(FulcrumError::NotShared) => {
                    let msg = if matches!(op, PendingInputOp::Zoom { .. }) {
                        "Fulcrum has no active capture or use share for this thread; answer the share card in the Agent's surface first."
                    } else {
                        "Fulcrum has no active use share for this thread; answer the share card in the Agent's surface first."
                    };
                    error_outcome_for_request("not-shared", msg, request_id)
                }
                Err(err) => {
                    // The person's share grant itself succeeded in Fulcrum (it was not
                    // `NotShared`), so mark the card answered and return `ok` to the shell
                    // so the shell does NOT revoke the grant/allowance the person just gave.
                    // Report the act failure cleanly to the waiting MCP tool call.
                    let waiting = self.turns.waiting_shares.remove(request_id).unwrap();
                    let msg = format_input_refusal(&err, &kind, true);
                    let mut broadcasts = if matches!(op, PendingInputOp::Zoom { .. }) {
                        Vec::new()
                    } else {
                        self.record_input_act(thread_id, turn, subagent_id.as_deref(), &op, false, Some(&msg))
                    };
                    self.pending_peer_replies.push(PeerReply {
                        peer_id: waiting.peer_id,
                        message: mcp_result_json(false, msg, None),
                        subscribe: None,
                    });
                    let mut record = waiting.record;
                    record.state = "answered".to_string();
                    record.answer = Some(answer.to_string());
                    self.turns.heard_from(thread_id);
                    broadcasts.push(Broadcast {
                        thread_id: thread_id.to_string(),
                        message: share_request_event_json(thread_id, turn, &record),
                    });
                    RequestOutcome {
                        reply: Some(json!({ "reply": "ok" })),
                        subscribe: None,
                        broadcasts,
                    }
                }
            };
        }

        // Verify the grant against Fulcrum before completing the paused MCP call:
        // Fulcrum's trust boundary remains authoritative even if a client calls
        // `answer-share` without a human-verified grant on the shell socket.
        // For one-shot answers, try the request-bound token first and fall back
        // to an untokened grant for older callers.
        let read_result = if answer == "once" {
            match self.read_share_from_fulcrum(thread_id, &tool, target.as_deref(), Some(request_id)) {
                Err(FulcrumError::NotShared) => self.read_share_from_fulcrum(thread_id, &tool, target.as_deref(), None),
                other => other,
            }
        } else {
            self.read_share_from_fulcrum(thread_id, &tool, target.as_deref(), None)
        };
        match read_result {
            Ok((text, image, audit)) => {
                let waiting = self.turns.waiting_shares.remove(request_id).unwrap();
                let payload_hint = (audit.mime != "empty"
                    && (image.is_none() || matches!(kind.as_str(), "window" | "display")))
                .then_some(text.as_str());
                let extra_payload = image.as_ref().map(|img| img.data.as_str());
                self.turns
                    .record_share_audit(thread_id, &kind, audit, payload_hint, extra_payload);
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
            Err(FulcrumError::NotFound(msg)) | Err(FulcrumError::NotVisible(msg)) => {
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
            Err(FulcrumError::InUse(msg))
            | Err(FulcrumError::SteppedIn(msg))
            | Err(FulcrumError::Stopped(msg))
            | Err(FulcrumError::InvalidRequest(msg))
            | Err(FulcrumError::Unavailable(msg)) => {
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
                if let Some(op) = waiting.input_op.as_ref()
                    && !matches!(op, PendingInputOp::Zoom { .. } | PendingInputOp::ReadTerminal { .. })
                {
                    broadcasts.extend(self.record_input_act(
                        &waiting.thread_id,
                        waiting.turn,
                        waiting.subagent_id.as_deref(),
                        op,
                        false,
                        Some(reason),
                    ));
                }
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
                    remove_volatile_capture_entry(entry);
                    false
                } else {
                    true
                }
            });
            !entries.is_empty()
        });
    }

    /// Tells Fulcrum a turn ended so turn-scoped (`once`) use shares and active
    /// window ownership for `thread_id` (and any pending alias) end immediately.
    pub(super) fn end_turn_in_fulcrum(&mut self, thread_id: &str) {
        self.turns
            .suppressed_input_act_calls
            .retain(|(tid, _)| tid != thread_id);
        if !self.turns.fulcrum_turn_active.remove(thread_id) {
            return;
        }
        let alias = self.turns.pending_share_aliases.get(thread_id).cloned();
        if let Some(client) = self.fulcrum.as_mut() {
            let mut ok = client.end_turn(thread_id, fulcrum::SNAPSHOT_TIMEOUT);
            if let Some(alias) = alias {
                ok &= client.end_turn(&alias, fulcrum::SNAPSHOT_TIMEOUT);
            }
            if !ok {
                // Keep thread marked active so the next turn end or cleanup retries.
                self.turns.fulcrum_turn_active.insert(thread_id.to_string());
            }
        }
    }

    /// Revokes a thread's Fulcrum shares and removes any volatile capture files
    /// and buffered in-memory share payloads when a thread is archived or deleted.
    pub(super) fn cleanup_thread_shares(&mut self, thread_id: &str) {
        let alias = self.turns.pending_share_aliases.remove(thread_id);
        self.turns.fulcrum_turn_active.remove(thread_id);
        self.turns
            .suppressed_input_act_calls
            .retain(|(tid, _)| tid != thread_id);
        self.turns.clear_share_audits_for_thread(thread_id);
        self.turns.clear_window_captures_for_thread(thread_id);
        self.turns
            .queued_shares
            .retain(|_, payload| payload.thread_id != thread_id);
        if let Some(active) = self.turns.working_turns.get_mut(thread_id) {
            active.share_prompt = None;
            active.share_images.clear();
            active.share_audits.clear();
        }
        for steer in &mut self.turns.pending_steers {
            if steer.thread_id == thread_id {
                steer.share_prompt = None;
                steer.share_images.clear();
                steer.pre_strip_shares.clear();
            }
        }
        if let Some(client) = self.fulcrum.as_mut() {
            client.revoke_thread_shares(thread_id, fulcrum::SNAPSHOT_TIMEOUT);
            if let Some(alias) = alias {
                client.revoke_thread_shares(&alias, fulcrum::SNAPSHOT_TIMEOUT);
            }
        }
        if let Some(entries) = self.capture_files.remove(thread_id) {
            for entry in entries {
                remove_volatile_capture_entry(&entry);
            }
        }
    }

    /// Removes all volatile capture PNG files created by this Lever instance.
    pub(super) fn cleanup_all_captures(&mut self) {
        for (_, entries) in self.capture_files.drain() {
            for entry in entries {
                remove_volatile_capture_entry(&entry);
            }
        }
    }

    /// Writes a `0600` PNG file into volatile `$XDG_RUNTIME_DIR/crowbar-lever/captures/`
    /// (requiring an absolute, UID-owned, non-symlink `XDG_RUNTIME_DIR` — never
    /// falling back to disk-backed `/tmp`) for harnesses that do not advertise
    /// native `prompt_capabilities.image`.
    fn write_volatile_capture(&mut self, thread_id: &str, data_base64: &str) -> Option<PathBuf> {
        let runtime_root = self
            .capture_runtime_override
            .as_deref()
            .and_then(normalize_runtime_root)
            .or_else(|| volatile_runtime_root(std::env::var_os("XDG_RUNTIME_DIR").as_deref()))?;
        let bytes = fulcrum::decode_base64(data_base64)?;
        let (path, filename) = write_volatile_capture_bytes(&runtime_root, thread_id, &bytes)?;
        self.capture_files
            .entry(thread_id.to_string())
            .or_default()
            .push(CaptureEntry {
                runtime_root,
                filename,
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
        let mut ambiguous_audit = false;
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
            if needs_audit && let Some(d) = raw_detail {
                match self
                    .turns
                    .take_matching_share_audit(thread_id, Some(kind), act_kind, true, d)
                {
                    ShareAuditMatch::Matched(_, audit) => matched_audit = Some(audit),
                    ShareAuditMatch::Ambiguous => ambiguous_audit = true,
                    ShareAuditMatch::None => {}
                }
            }
            Some(kind)
        } else if let Some(d) = raw_detail {
            match self.turns.take_matching_share_audit(thread_id, None, act_kind, true, d) {
                ShareAuditMatch::Matched(kind, audit) => {
                    matched_audit = Some(audit);
                    Some(kind)
                }
                ShareAuditMatch::Ambiguous => {
                    ambiguous_audit = true;
                    fingerprint_only_redaction = true;
                    Some("window")
                }
                ShareAuditMatch::None => {
                    if let Some(kind) = self.turns.matches_turn_share_fingerprint(thread_id, d) {
                        // Retained turn-wide fingerprint match redacts raw detail
                        // without consuming a queued audit belonging to another read.
                        fingerprint_only_redaction = true;
                        Some(kind)
                    } else if crate::store::contains_base64_png_payload(d) {
                        // Unconditional SQLite privacy guard: never persist echoed
                        // base64 PNG payloads, even after audits have been consumed.
                        if let Some((kind, audit)) = self.turns.take_pending_image_share_audit(thread_id) {
                            matched_audit = Some(audit);
                            Some(kind)
                        } else {
                            fingerprint_only_redaction = true;
                            Some("window")
                        }
                    } else {
                        None
                    }
                }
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
            ambiguous_audit,
            audit_consumed: fingerprint_only_redaction,
        });
        entry.kind = kind;
        if let Some(audit) = matched_audit {
            entry.pending_audit = Some(audit);
            entry.ambiguous_audit = false;
        } else if ambiguous_audit {
            entry.ambiguous_audit = true;
        }
        if entry.audit_consumed {
            // Preserve any already-saved `ShareAudit` row (or redact a
            // fingerprint-only echo without stealing another read's audit).
            return (None, fingerprint_only_redaction);
        }
        if state == Some("done") {
            entry.audit_consumed = true;
            let is_ambiguous = entry.ambiguous_audit;
            let audit = entry.pending_audit.take().or_else(|| {
                (!is_ambiguous)
                    .then(|| self.turns.take_share_audit(thread_id, kind))
                    .flatten()
            });
            let detail = audit.and_then(|a| serde_json::to_string(&a).ok());
            (detail, true)
        } else {
            (None, true)
        }
    }
}

fn describe_input_done(op: &PendingInputOp, drawn: bool) -> String {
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

pub(super) fn format_input_refusal(err: &FulcrumError, kind: &str, surface_attached: bool) -> String {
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

fn share_kind_noun(kind: &str) -> &'static str {
    match kind {
        "selection" => "primary selection",
        "window" | "use_window" => "window",
        "display" | "use_display" => "display",
        _ => "clipboard",
    }
}

fn share_locked_message(kind: &str) -> &'static str {
    match kind {
        "window" | "display" => "The desktop is locked; captures cannot be taken while locked.",
        "use_window" | "use_display" => "The desktop is locked; windows cannot be used while locked.",
        _ => "The desktop is locked; clipboard and primary selection cannot be read while locked.",
    }
}

fn share_unavailable_message(kind: &str, msg: &str) -> String {
    match kind {
        "window" => format!("Window capture is not available right now: {msg}"),
        "display" => format!("Display capture is not available right now: {msg}"),
        "use_window" | "use_display" => format!("Window input is not available right now: {msg}"),
        _ => format!("Clipboard is not available right now: {msg}"),
    }
}

fn short_app_label(app_id: &str) -> &str {
    let trimmed = app_id.trim();
    trimmed.rsplit('.').next().filter(|s| !s.is_empty()).unwrap_or(trimmed)
}

pub(super) fn normalize_window_id(id: &str) -> String {
    let trimmed = id.trim();
    if let Some(hex) = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X"))
        && let Ok(num) = u64::from_str_radix(hex, 16)
    {
        return format!("0x{num:x}");
    }
    trimmed.to_string()
}

fn is_placeholder_act_title(title: &str) -> bool {
    let trimmed = title.trim();
    trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("tool")
        || trimmed.eq_ignore_ascii_case("act")
        || trimmed.eq_ignore_ascii_case("mcp")
}

/// Normalizes an absolute runtime root path by removing trailing `/` and `/.`
/// components (rejecting `..` components) so `O_NOFOLLOW` on Linux never
/// follows a symlinked directory when the path ends with `/` or `/.`.
fn normalize_runtime_root(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    let mut normalized = PathBuf::new();
    for comp in path.components() {
        match comp {
            std::path::Component::RootDir => normalized.push(comp.as_os_str()),
            std::path::Component::Normal(part) => normalized.push(part),
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir | std::path::Component::Prefix(_) => return None,
        }
    }
    let bytes = normalized.as_os_str().as_bytes();
    let mut end = bytes.len();
    while end > 1 && bytes[end - 1] == b'/' {
        end -= 1;
    }
    Some(PathBuf::from(OsStr::from_bytes(&bytes[..end])))
}

/// Resolves the verified volatile runtime root from `XDG_RUNTIME_DIR`.
/// Returns `None` when unset, empty, relative, or containing `..` so captures
/// are never written to disk-backed `/tmp`.
fn volatile_runtime_root(xdg_runtime_dir: Option<&OsStr>) -> Option<PathBuf> {
    let rt = xdg_runtime_dir.filter(|v| !v.is_empty())?;
    normalize_runtime_root(Path::new(rt))
}

fn cstring_from_os(s: &OsStr) -> Option<CString> {
    CString::new(s.as_bytes()).ok()
}

fn verify_dir_fd(fd: RawFd, uid: u32) -> bool {
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut stat) } != 0 {
        return false;
    }
    (stat.st_mode & libc::S_IFMT) == libc::S_IFDIR && stat.st_uid == uid
}

fn open_verified_root_dir(root: &Path, uid: u32) -> Option<OwnedFd> {
    let clean = normalize_runtime_root(root)?;
    let meta = std::fs::symlink_metadata(&clean).ok()?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return None;
    }
    let c_root = cstring_from_os(clean.as_os_str())?;
    let fd = unsafe {
        libc::open(
            c_root.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return None;
    }
    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
    verify_dir_fd(owned.as_raw_fd(), uid).then_some(owned)
}

fn open_verified_subdir(parent: RawFd, name: &CStr, uid: u32, create_mode: Option<libc::mode_t>) -> Option<OwnedFd> {
    if let Some(mode) = create_mode {
        let rc = unsafe { libc::mkdirat(parent, name.as_ptr(), mode) };
        if rc != 0 && std::io::Error::last_os_error().raw_os_error() != Some(libc::EEXIST) {
            return None;
        }
    }
    let fd = unsafe {
        libc::openat(
            parent,
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return None;
    }
    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
    if !verify_dir_fd(owned.as_raw_fd(), uid) {
        return None;
    }
    if let Some(mode) = create_mode
        && unsafe { libc::fchmod(owned.as_raw_fd(), mode) } != 0
    {
        return None;
    }
    Some(owned)
}

fn open_captures_dir_fd(runtime_root: &Path, uid: u32, create: bool) -> Option<OwnedFd> {
    let mode = create.then_some(0o700);
    let root_fd = open_verified_root_dir(runtime_root, uid)?;
    let lever_fd = open_verified_subdir(root_fd.as_raw_fd(), c"crowbar-lever", uid, mode)?;
    open_verified_subdir(lever_fd.as_raw_fd(), c"captures", uid, mode)
}

fn write_volatile_capture_bytes(runtime_root: &Path, thread_id: &str, bytes: &[u8]) -> Option<(PathBuf, String)> {
    let uid = sys::current_uid();
    let caps_fd = open_captures_dir_fd(runtime_root, uid, true)?;
    let safe_tid: String = thread_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect();
    let filename = format!("{safe_tid}-{}.png", sys::random_hex(6));
    let c_name = CString::new(filename.as_bytes()).ok()?;
    let fd = unsafe {
        libc::openat(
            caps_fd.as_raw_fd(),
            c_name.as_ptr(),
            libc::O_CREAT | libc::O_EXCL | libc::O_WRONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o600 as libc::c_uint,
        )
    };
    if fd < 0 {
        return None;
    }
    let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
    if sys::fchmod(&file, 0o600).is_err() || file.write_all(bytes).is_err() {
        unsafe {
            libc::unlinkat(caps_fd.as_raw_fd(), c_name.as_ptr(), 0);
        }
        return None;
    }
    let full_path = runtime_root.join("crowbar-lever").join("captures").join(&filename);
    Some((full_path, filename))
}

fn remove_volatile_capture_entry(entry: &CaptureEntry) {
    let uid = sys::current_uid();
    let Some(caps_fd) = open_captures_dir_fd(&entry.runtime_root, uid, false) else {
        return;
    };
    let Ok(c_name) = CString::new(entry.filename.as_bytes()) else {
        return;
    };
    unsafe {
        libc::unlinkat(caps_fd.as_raw_fd(), c_name.as_ptr(), 0);
    }
}

/// Startup orphan sweep: removes any leftover `.png` files in this user's
/// verified volatile captures directory from a prior abruptly exited Lever.
pub fn sweep_stale_captures_dir() {
    if let Some(root) = volatile_runtime_root(std::env::var_os("XDG_RUNTIME_DIR").as_deref()) {
        sweep_stale_captures_in(&root);
    }
}

fn sweep_stale_captures_in(runtime_root: &Path) {
    let uid = sys::current_uid();
    let Some(caps_fd) = open_captures_dir_fd(runtime_root, uid, false) else {
        return;
    };
    let dup_fd = unsafe { libc::fcntl(caps_fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
    if dup_fd < 0 {
        return;
    }
    let dir = unsafe { libc::fdopendir(dup_fd) };
    if dir.is_null() {
        unsafe {
            libc::close(dup_fd);
        }
        return;
    }
    let mut names = Vec::new();
    loop {
        let entry = unsafe { libc::readdir(dir) };
        if entry.is_null() {
            break;
        }
        let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
        if name.to_bytes().ends_with(b".png") {
            names.push(name.to_owned());
        }
    }
    unsafe {
        libc::closedir(dir);
    }
    for name in names {
        let mut stat: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstatat(caps_fd.as_raw_fd(), name.as_ptr(), &mut stat, libc::AT_SYMLINK_NOFOLLOW) } == 0
            && (stat.st_mode & libc::S_IFMT) == libc::S_IFREG
            && stat.st_uid == uid
        {
            unsafe {
                libc::unlinkat(caps_fd.as_raw_fd(), name.as_ptr(), 0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    #[test]
    fn volatile_capture_requires_absolute_xdg_runtime_dir_and_never_falls_back_to_tmp() {
        assert!(volatile_runtime_root(None).is_none());
        assert!(volatile_runtime_root(Some(OsStr::new(""))).is_none());
        assert!(volatile_runtime_root(Some(OsStr::new("relative/runtime"))).is_none());
        assert_eq!(
            volatile_runtime_root(Some(OsStr::new("/run/user/1000"))),
            Some(PathBuf::from("/run/user/1000"))
        );
    }

    #[test]
    fn volatile_capture_uses_verified_dirfd_refuses_symlinks_and_sweeps_orphans() {
        let uid = sys::current_uid();
        let base = std::env::temp_dir().join(format!("crowbar-lever-share-test-{}", sys::random_hex(6)));
        let rt = base.join("runtime");
        std::fs::create_dir_all(&rt).unwrap();

        let (path, filename) = write_volatile_capture_bytes(&rt, "t-cap", b"\x89PNG").expect("write capture");
        let meta = std::fs::symlink_metadata(&path).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        assert_eq!(meta.uid(), uid);
        let dir_meta = std::fs::symlink_metadata(rt.join("crowbar-lever").join("captures")).unwrap();
        assert_eq!(dir_meta.permissions().mode() & 0o777, 0o700);

        remove_volatile_capture_entry(&CaptureEntry {
            runtime_root: rt.clone(),
            filename,
            created_at: Instant::now(),
        });
        assert!(!path.exists(), "dirfd unlinkat must remove capture file");

        let (orphan, _) = write_volatile_capture_bytes(&rt, "t-old", b"\x89PNG").unwrap();
        assert!(orphan.exists());
        sweep_stale_captures_in(&rt);
        assert!(!orphan.exists(), "startup sweep must remove orphaned PNG captures");

        // Symlinked runtime root (with or without a trailing slash) must be refused.
        let sym_rt = base.join("sym-runtime");
        std::os::unix::fs::symlink(&rt, &sym_rt).unwrap();
        assert!(
            write_volatile_capture_bytes(&sym_rt, "t-sym", b"\x89PNG").is_none(),
            "must refuse writing through a symlinked XDG_RUNTIME_DIR"
        );
        let sym_rt_slash = PathBuf::from(format!("{}/", sym_rt.display()));
        assert!(
            write_volatile_capture_bytes(&sym_rt_slash, "t-sym-slash", b"\x89PNG").is_none(),
            "must refuse writing through a trailing-slash symlinked XDG_RUNTIME_DIR"
        );
        let sym_rt_dot = sym_rt.join(".");
        assert!(
            write_volatile_capture_bytes(&sym_rt_dot, "t-sym-dot", b"\x89PNG").is_none(),
            "must refuse writing through a trailing `/.` symlinked XDG_RUNTIME_DIR"
        );

        // Symlinked `crowbar-lever` subdir must also be refused.
        let rt2 = base.join("runtime2");
        std::fs::create_dir_all(&rt2).unwrap();
        std::os::unix::fs::symlink(&rt, rt2.join("crowbar-lever")).unwrap();
        assert!(
            write_volatile_capture_bytes(&rt2, "t-sym2", b"\x89PNG").is_none(),
            "must refuse writing through a symlinked crowbar-lever dir"
        );

        let _ = std::fs::remove_dir_all(&base);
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
