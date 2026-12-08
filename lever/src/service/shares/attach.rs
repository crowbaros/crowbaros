use super::super::Service;
use super::super::wire::{RequestOutcome, error_outcome, unix_now};
use crate::fulcrum::{self, ClipboardPayload, FulcrumError, SelectionPayload};
use crate::harness::PromptImage;
use crate::log::Log;
use crate::runtime_dir;
use crate::sys;
use crowbar_protocol::lever::{SendShare, ShareAudit};
use serde_json::Value;
use std::ffi::OsStr;
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Time-to-live for volatile capture PNG files written for harnesses without
/// native `prompt_capabilities.image` (ADR 0044).
pub(in super::super) const CAPTURE_TTL: Duration = Duration::from_secs(15 * 60);

/// One volatile capture file tracked for TTL expiry, thread cleanup, and exit cleanup.
pub(in super::super) struct CaptureEntry {
    pub(super) runtime_root: PathBuf,
    pub(super) filename: String,
    pub(super) created_at: Instant,
}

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
pub(in super::super) fn parse_send_shares(value: &Value) -> Result<Vec<SendShare>, RequestOutcome> {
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

impl Service {
    /// Validates `SendShare.share_thread` against cross-thread aliasing:
    /// `share_thread` is only valid when creating a brand-new thread, must be
    /// a `"pending:..."` key, and must not already be aliased to another thread.
    pub(in super::super) fn validate_send_shares(
        &self,
        shares: &[SendShare],
        is_new_thread: bool,
    ) -> Result<(), RequestOutcome> {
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

    /// Reads any attached clipboard/selection shares synchronously from Fulcrum
    /// and collects any visual window/display shares so Lever captures and
    /// encodes them off its poll loop on the thread's Wayland socket.
    pub(in super::super) fn prepare_attached_shares(
        &mut self,
        thread_id: &str,
        shares: &[SendShare],
        _log: &mut Log,
    ) -> Result<PreparedAttachedShares, RequestOutcome> {
        let mut out = AttachedSharePayload {
            thread_id: thread_id.to_string(),
            ..Default::default()
        };
        if shares.is_empty() {
            return Ok(PreparedAttachedShares::Ready(out));
        }
        let has_clipboard = shares.iter().any(|s| s.kind == "clipboard");
        let mut visual_shares = Vec::new();
        if has_clipboard && self.fulcrum_wayland.is_none() {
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
            let once_token = (share.scope == "once" && !is_use)
                .then_some(share.token.as_deref())
                .flatten();
            match share.kind.as_str() {
                "clipboard" => {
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
                        Err(
                            FulcrumError::NotFound(msg)
                            | FulcrumError::NotVisible(msg)
                            | FulcrumError::InUse(msg)
                            | FulcrumError::SteppedIn(msg)
                            | FulcrumError::Stopped(msg)
                            | FulcrumError::InvalidRequest(msg)
                            | FulcrumError::Unavailable(msg),
                        ) => {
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
                "window" | "use_window" | "display" | "use_display" => {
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
        if self.store.is_thread_archived(thread_id).unwrap_or(true) {
            audits.retain(|a| !a.mime.starts_with("image/"));
            return (Vec::new(), Vec::new());
        }
        // Record image fingerprints so any later act echoing the base64 payload is redacted before SQLite.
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
                        mime: Some(&img.image.mime_type),
                    }));
                }
                prompt_images.push(img.image);
            }
            return (prompt_images, captions);
        }
        let mut fallback_blocks = Vec::new();
        for img in images {
            if let Some(path) = self.write_volatile_capture(thread_id, &img.image.mime_type, &img.image.data_base64) {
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
                        mime: Some(&img.image.mime_type),
                    },
                    &path,
                ));
            } else {
                audits.retain(|a| !(a.kind == img.kind && a.target == img.target && a.mime.starts_with("image/")));
                if matches!(img.kind.as_str(), "window" | "display") {
                    self.drop_thread_capture_sessions(thread_id);
                }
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

    /// Time until the next volatile capture file expires under TTL, if any.
    pub(in super::super) fn next_capture_expiry(&self) -> Option<Duration> {
        self.capture_files
            .values()
            .flat_map(|entries| entries.iter())
            .map(|entry| self.capture_ttl.saturating_sub(entry.created_at.elapsed()))
            .min()
    }

    /// Removes volatile capture PNG files older than `capture_ttl`.
    pub(in super::super) fn sweep_expired_captures(&mut self) {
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

    /// Removes all volatile capture PNG files created by this Lever instance.
    pub(in super::super) fn cleanup_all_captures(&mut self) {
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
    fn write_volatile_capture(&mut self, thread_id: &str, mime_type: &str, data_base64: &str) -> Option<PathBuf> {
        let runtime_root = self
            .capture_runtime_override
            .as_deref()
            .and_then(runtime_dir::normalize_abs_dir)
            .or_else(|| volatile_runtime_root(std::env::var_os("XDG_RUNTIME_DIR").as_deref()))?;
        let bytes = fulcrum::decode_base64(data_base64)?;
        let (path, filename) = write_volatile_capture_bytes(&runtime_root, thread_id, mime_type, &bytes)?;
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
}

/// Resolves the verified volatile runtime root from `XDG_RUNTIME_DIR`.
/// Returns `None` when unset, empty, relative, or containing `..` so captures
/// are never written to disk-backed `/tmp`.
fn volatile_runtime_root(xdg_runtime_dir: Option<&OsStr>) -> Option<PathBuf> {
    runtime_dir::volatile_runtime_root(xdg_runtime_dir)
}

fn volatile_capture_extension(mime_type: &str) -> &'static str {
    match mime_type {
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        _ => "png",
    }
}

fn write_volatile_capture_bytes(
    runtime_root: &Path,
    thread_id: &str,
    mime_type: &str,
    bytes: &[u8],
) -> Option<(PathBuf, String)> {
    let uid = sys::current_uid();
    let caps_fd = runtime_dir::open_verified_lever_subdir(runtime_root, uid, "captures", true)?;
    let safe_tid: String = thread_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect();
    let ext = volatile_capture_extension(mime_type);
    let filename = format!("{safe_tid}-{}.{ext}", sys::random_hex(6));
    runtime_dir::create_private_file_at(caps_fd.as_fd(), &filename, bytes, false).ok()?;
    let full_path = runtime_root.join("crowbar-lever").join("captures").join(&filename);
    Some((full_path, filename))
}

pub(super) fn remove_volatile_capture_entry(entry: &CaptureEntry) {
    let uid = sys::current_uid();
    let Some(caps_fd) = runtime_dir::open_verified_lever_subdir(&entry.runtime_root, uid, "captures", false) else {
        return;
    };
    runtime_dir::unlink_at(caps_fd.as_fd(), &entry.filename);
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
    let Some(caps_fd) = runtime_dir::open_verified_lever_subdir(runtime_root, uid, "captures", false) else {
        return;
    };
    runtime_dir::sweep_regular_files_at(caps_fd.as_fd(), uid, |b| {
        b.ends_with(b".png") || b.ends_with(b".jpg") || b.ends_with(b".jpeg") || b.ends_with(b".webp")
    });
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

        let (path, filename) =
            write_volatile_capture_bytes(&rt, "t-cap", "image/png", b"\x89PNG").expect("write capture");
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

        let (orphan, _) = write_volatile_capture_bytes(&rt, "t-old", "image/png", b"\x89PNG").unwrap();
        let (orphan_jpg, _) = write_volatile_capture_bytes(&rt, "t-old-jpg", "image/jpeg", b"\xff\xd8\xff").unwrap();
        assert!(orphan.exists());
        assert!(orphan_jpg.exists());
        assert!(orphan_jpg.to_string_lossy().ends_with(".jpg"));
        sweep_stale_captures_in(&rt);
        assert!(!orphan.exists(), "startup sweep must remove orphaned PNG captures");
        assert!(!orphan_jpg.exists(), "startup sweep must remove orphaned JPEG captures");

        let sym_rt = base.join("sym-runtime");
        std::os::unix::fs::symlink(&rt, &sym_rt).unwrap();
        assert!(
            write_volatile_capture_bytes(&sym_rt, "t-sym", "image/png", b"\x89PNG").is_none(),
            "must refuse writing through a symlinked XDG_RUNTIME_DIR"
        );
        let sym_rt_slash = PathBuf::from(format!("{}/", sym_rt.display()));
        assert!(
            write_volatile_capture_bytes(&sym_rt_slash, "t-sym-slash", "image/png", b"\x89PNG").is_none(),
            "must refuse writing through a trailing-slash symlinked XDG_RUNTIME_DIR"
        );
        let sym_rt_dot = sym_rt.join(".");
        assert!(
            write_volatile_capture_bytes(&sym_rt_dot, "t-sym-dot", "image/png", b"\x89PNG").is_none(),
            "must refuse writing through a trailing `/.` symlinked XDG_RUNTIME_DIR"
        );

        let rt2 = base.join("runtime2");
        std::fs::create_dir_all(&rt2).unwrap();
        std::os::unix::fs::symlink(&rt, rt2.join("crowbar-lever")).unwrap();
        assert!(
            write_volatile_capture_bytes(&rt2, "t-sym2", "image/png", b"\x89PNG").is_none(),
            "must refuse writing through a symlinked crowbar-lever dir"
        );

        let _ = std::fs::remove_dir_all(&base);
    }
}
