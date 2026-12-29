use super::super::Service;
use super::super::wire::{RequestOutcome, error_outcome, unix_now};
use crate::fulcrum::{self, ClipboardPayload, FulcrumError, SelectionPayload};
use crate::harness::PromptImage;
use crowbar_protocol::lever::{
    ErrorCode, SHARE_KIND_CLIPBOARD, SHARE_KIND_DISPLAY, SHARE_KIND_SELECTION, SHARE_KIND_USE_DISPLAY,
    SHARE_KIND_USE_WINDOW, SHARE_KIND_WINDOW, SecretValue, SendShare, ShareAudit, share_kind_is_capture,
    share_kind_is_use,
};
use std::collections::BTreeMap;

/// An attached PNG image (clipboard image, window capture, or display capture)
/// held strictly in memory until prompt dispatch (never persisted to SQLite).
#[derive(Clone)]
pub(in super::super) struct AttachedShareImage {
    pub(in super::super) kind: String,
    pub(in super::super) use_share: bool,
    pub(in super::super) target: Option<String>,
    pub(in super::super) app_id: Option<String>,
    pub(in super::super) title: Option<String>,
    pub(in super::super) width: Option<u32>,
    pub(in super::super) height: Option<u32>,
    pub(in super::super) scale: Option<u32>,
    pub(in super::super) image: PromptImage,
}

/// Share content fetched from Fulcrum once on send (in memory only — never
/// persisted to SQLite) alongside its lightweight audit metadata.
#[derive(Clone, Default)]
pub(in super::super) struct AttachedSharePayload {
    pub(in super::super) thread_id: String,
    pub(in super::super) prompt: Option<String>,
    pub(in super::super) images: Vec<AttachedShareImage>,
    pub(in super::super) audits: Vec<ShareAudit>,
    pub(in super::super) pending_alias: Option<String>,
}

/// Result of preparing attached shares on `send`/`steer`/`queue`: clipboard
/// shares are read synchronously, while visual window/display shares are
/// handed off to [`CaptureWorker`] off the poll loop.
pub(in super::super) enum PreparedAttachedShares {
    Ready(AttachedSharePayload),
    NeedsVisuals {
        pre_attached: AttachedSharePayload,
        visual_shares: Vec<SendShare>,
    },
}

/// Parses optional `"shares": [...]` from a `send` request.
impl Service {
    /// Validates `SendShare.share_thread` against cross-thread aliasing:
    /// `share_thread` is only valid when creating a brand-new thread, must be
    /// a `"pending:..."` key, and must not already be aliased to another thread.
    pub(in super::super) fn validate_send_shares(
        &mut self,
        shares: &[SendShare],
        is_new_thread: bool,
    ) -> Result<(), RequestOutcome> {
        for share in shares {
            if let Some(alias) = share.share_thread.as_deref() {
                if !is_new_thread {
                    return Err(error_outcome(
                        ErrorCode::InvalidRequest,
                        "share_thread may only be supplied when starting a new thread.",
                    ));
                }
                if !alias.starts_with("pending:") || alias.len() <= "pending:".len() {
                    return Err(error_outcome(
                        ErrorCode::InvalidRequest,
                        "share_thread must be a non-empty pending: share key.",
                    ));
                }
                if self.share_cards().share_alias_in_use(alias) {
                    return Err(error_outcome(
                        ErrorCode::InvalidRequest,
                        "That pending share key is already bound to another thread.",
                    ));
                }
            }
        }
        Ok(())
    }

    /// Reads any attached clipboard/selection shares synchronously from Fulcrum
    /// and collects any visual window/display shares so Lever captures and
    /// encodes them off its poll loop on the thread's Wayland socket.
    pub(in super::super) fn prepare_attached_shares(
        &mut self,
        thread_id: &str,
        shares: &[SendShare],
        secrets: &BTreeMap<String, SecretValue>,
    ) -> Result<PreparedAttachedShares, RequestOutcome> {
        let mut out = AttachedSharePayload {
            thread_id: thread_id.to_string(),
            ..Default::default()
        };
        if shares.is_empty() {
            return Ok(PreparedAttachedShares::Ready(out));
        }
        let has_clipboard = shares.iter().any(|s| s.kind == SHARE_KIND_CLIPBOARD);
        let mut visual_shares = Vec::new();
        if has_clipboard && !self.fulcrum.is_configured() {
            return Err(error_outcome(
                ErrorCode::ShareFailed,
                "Could not read the attached share: Fulcrum is not connected.",
            ));
        }
        let now = unix_now();
        let mut blocks = Vec::new();
        let check = |text: &str| {
            if secrets.values().any(|value| text.contains(value.as_str())) {
                return Err(error_outcome(
                    ErrorCode::Refused,
                    "The clipboard or selection contains an attached secret. Remove the clipboard share before sending.",
                ));
            }
            Ok(())
        };
        for share in shares {
            let fulcrum_key = share.share_thread.as_deref().unwrap_or(thread_id).to_string();
            let is_use = share_kind_is_use(&share.kind);
            if (share.scope == "allowance" || is_use)
                && out.pending_alias.is_none()
                && let Some(alias) = share.share_thread.as_deref()
                && alias != thread_id
            {
                out.pending_alias = Some(alias.to_string());
            }
            let once_token = (share.scope == "once" && !is_use)
                .then_some(share.token.as_deref())
                .flatten();
            match share.kind.as_str() {
                SHARE_KIND_CLIPBOARD => {
                    let read = match self
                        .with_thread_wayland_socket(thread_id, &fulcrum_key, |path| {
                            crate::agent_ops::read_clipboard_on_socket(
                                path,
                                true,
                                once_token,
                                None,
                                fulcrum::SHARE_READ_TIMEOUT,
                            )
                        })
                        .and_then(|read| self.ensure_unlocked_after_read().map(|()| read))
                    {
                        Ok(read) => read,
                        Err(FulcrumError::Locked) => {
                            return Err(error_outcome(
                                ErrorCode::Locked,
                                "The desktop is locked; the clipboard cannot be shared right now.",
                            ));
                        }
                        Err(FulcrumError::NotShared) => {
                            return Err(error_outcome(
                                ErrorCode::NotShared,
                                "Fulcrum has no active clipboard share for this message.",
                            ));
                        }
                        Err(
                            FulcrumError::NotFound(msg)
                            | FulcrumError::NotVisible(msg)
                            | FulcrumError::PersonOnly(msg)
                            | FulcrumError::InUse(msg)
                            | FulcrumError::SteppedIn(msg)
                            | FulcrumError::Stopped(msg)
                            | FulcrumError::InvalidRequest(msg)
                            | FulcrumError::Unavailable(msg),
                        ) => {
                            return Err(error_outcome(
                                ErrorCode::ShareFailed,
                                &format!("Could not read the shared clipboard: {msg}"),
                            ));
                        }
                    };
                    match read.clipboard {
                        ClipboardPayload::Empty => {
                            out.audits.push(ShareAudit {
                                kind: SHARE_KIND_CLIPBOARD.to_string(),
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
                            check(&text)?;
                            blocks.push(fulcrum::format_shared_clipboard_text(&text, truncated));
                            out.audits.push(ShareAudit {
                                kind: SHARE_KIND_CLIPBOARD.to_string(),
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
                                kind: SHARE_KIND_CLIPBOARD.to_string(),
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
                                kind: SHARE_KIND_CLIPBOARD.to_string(),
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
                        check(&text)?;
                        blocks.push(fulcrum::format_shared_selection_text(&text, truncated));
                        out.audits.push(ShareAudit {
                            kind: SHARE_KIND_SELECTION.to_string(),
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
                SHARE_KIND_WINDOW | SHARE_KIND_USE_WINDOW | SHARE_KIND_DISPLAY | SHARE_KIND_USE_DISPLAY => {
                    visual_shares.push(share.clone());
                }
                _ => {}
            }
        }
        if !blocks.is_empty() {
            out.prompt = Some(blocks.join("\n\n"));
        }
        if visual_shares.is_empty() {
            Ok(PreparedAttachedShares::Ready(out))
        } else {
            Ok(PreparedAttachedShares::NeedsVisuals {
                pre_attached: out,
                visual_shares,
            })
        }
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
    pub(in super::super) fn resolve_share_images(
        &mut self,
        thread_id: &str,
        images: Vec<AttachedShareImage>,
        audits: &mut Vec<ShareAudit>,
    ) -> (Vec<PromptImage>, Vec<String>) {
        if images.is_empty() {
            return (Vec::new(), Vec::new());
        }
        // Fail closed for archived/deleted threads so queued images are never written or audited.
        if self.recorded().archived(thread_id).unwrap_or(true) {
            audits.retain(|a| !a.mime.starts_with("image/"));
            return (Vec::new(), Vec::new());
        }
        // Record image fingerprints so any later act echoing the base64 payload is redacted before SQLite.
        for img in &images {
            self.share_cards()
                .image_attached(thread_id, &img.kind, &img.image.data_base64);
        }
        self.save_shared_pictures();
        let supports_images = self
            .thread_harness(thread_id)
            .is_some_and(|h| h.capabilities().supports_prompt_images);
        if supports_images {
            let mut prompt_images = Vec::with_capacity(images.len());
            let mut captions = Vec::new();
            for img in images {
                if img.kind != SHARE_KIND_CLIPBOARD {
                    let meta_kind = match (img.kind.as_str(), img.use_share) {
                        (SHARE_KIND_WINDOW, true) => SHARE_KIND_USE_WINDOW,
                        (SHARE_KIND_DISPLAY, true) => SHARE_KIND_USE_DISPLAY,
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
                        mime: Some(&img.image.mime_type),
                    }));
                }
                prompt_images.push(img.image);
            }
            return (prompt_images, captions);
        }
        let mut fallback_blocks = Vec::new();
        for img in images {
            if let Some(path) =
                self.captures
                    .write_volatile_capture(thread_id, &img.image.mime_type, &img.image.data_base64)
            {
                let meta_kind = match (img.kind.as_str(), img.use_share) {
                    (SHARE_KIND_WINDOW, true) => SHARE_KIND_USE_WINDOW,
                    (SHARE_KIND_DISPLAY, true) => SHARE_KIND_USE_DISPLAY,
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
                        mime: Some(&img.image.mime_type),
                    },
                    &path,
                ));
            } else {
                audits.retain(|a| !(a.kind == img.kind && a.target == img.target && a.mime.starts_with("image/")));
                if share_kind_is_capture(&img.kind) {
                    self.drop_thread_capture_sessions(thread_id);
                }
                let what = match img.kind.as_str() {
                    SHARE_KIND_WINDOW => "window capture",
                    SHARE_KIND_DISPLAY => "display capture",
                    _ => "clipboard image",
                };
                fallback_blocks.push(format!(
                    "[Note: the attached {what} could not be written to volatile capture storage and was not delivered.]"
                ));
            }
        }
        (Vec::new(), fallback_blocks)
    }
}
