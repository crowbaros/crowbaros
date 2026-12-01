//! Thread-scoped Shares and Allowances enforced by Fulcrum (ADR 0044).
//!
//! The shell grants and revokes Shares over its trusted control channel. A
//! grant is accepted only while the desktop is unlocked, the Agent's surface
//! is mapped, and Fulcrum recently saw real human pointer or keyboard input on
//! the Agent's surface (never synthetic input from any Agent pointer or
//! keyboard).
//!
//! Shares and Allowances live strictly in Fulcrum's memory. Allowances end on
//! explicit revoke, when a pinned window closes or display disappears, when the
//! thread is archived or deleted, or when Lever or Fulcrum disconnects or
//! restarts. Reads on the Agent socket are always refused while locked, even
//! when YOLO mode is enabled.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    os::fd::{AsFd, OwnedFd},
    time::{Duration, Instant},
};

use fulcrum_wire::protocol::{primary_selection_unstable_v1::zwp_primary_selection_source_v1, wayland::wl_data_source};
use rustix::{
    io::Errno,
    pipe::{PipeFlags, pipe_with},
};

use crate::{
    State,
    control::{error_reply_with_code, parse_window_id, window_id},
    event_loop::{TimerId, TimerKey, Token},
    json::{Value, quote},
    log,
    surface::SurfaceId,
};

/// How long after real human input on the Agent's surface Fulcrum accepts a
/// Share grant from the shell.
pub const HUMAN_INPUT_WINDOW: Duration = Duration::from_secs(5);
/// Maximum UTF-8 bytes returned for a clipboard or primary selection read.
pub const CLIPBOARD_TEXT_CAP: usize = 64 * 1024;
/// Maximum raw PNG bytes accepted for a clipboard image read.
pub const CLIPBOARD_IMAGE_CAP: usize = 4 * 1024 * 1024;
/// Maximum time Fulcrum waits for a Wayland selection source to finish writing.
pub const SHARE_READ_TIMEOUT: Duration = Duration::from_secs(2);
/// Maximum length of a thread identifier accepted on the share ops.
const MAX_THREAD_ID_BYTES: usize = 128;
/// Maximum concurrent asynchronous clipboard/selection reads on the Agent socket.
const MAX_PENDING_READS: usize = 8;

const TEXT_MIMES: [&str; 3] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"];
const PNG_MIME: &str = "image/png";
const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

/// Origin of a pointer or keyboard event entering the seat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputSource {
    /// Physical human input device (libinput / nested host window).
    Human,
    /// Synthetic input injected by an Agent pointer or keyboard.
    Agent,
}

/// Target unlocked by a Share or Allowance.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum ShareTarget {
    /// Unlocks both the clipboard and the primary selection.
    Clipboard,
    /// Pinned to one mapped window (Part 3).
    Window(SurfaceId),
    /// Pinned to one connected display by name (Part 3).
    Display(String),
}

impl ShareTarget {
    fn kind_str(&self) -> &'static str {
        match self {
            ShareTarget::Clipboard => "clipboard",
            ShareTarget::Window(_) => "window",
            ShareTarget::Display(_) => "display",
        }
    }

    fn target_json(&self) -> String {
        match self {
            ShareTarget::Clipboard => "null".to_string(),
            ShareTarget::Window(surface) => quote(&window_id(*surface)),
            ShareTarget::Display(name) => quote(name),
        }
    }
}

/// Duration of a Share grant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShareScope {
    Once,
    Allowance,
}

enum ClipboardPayload {
    Empty,
    Text {
        mime: String,
        text: String,
        bytes: usize,
        truncated: bool,
    },
    Image {
        mime: String,
        data_base64: String,
        bytes: usize,
    },
}

enum SelectionPayload {
    Empty,
    Text {
        mime: String,
        text: String,
        bytes: usize,
        truncated: bool,
    },
}

struct PipeRead {
    mime: String,
    is_image: bool,
    fd: OwnedFd,
    timer: TimerId,
    bytes: Vec<u8>,
    truncated: bool,
}

enum ReadPhase {
    Clipboard {
        include_selection: bool,
        pipe: PipeRead,
    },
    Selection {
        /// `Some` when this read is the second stage of `read_clipboard(include_selection: true)`.
        clipboard: Option<ClipboardPayload>,
        pipe: PipeRead,
    },
}

struct PendingShareRead {
    conn_id: u64,
    phase: ReadPhase,
}

#[derive(Default)]
pub(crate) struct Shares {
    once: HashSet<(String, ShareTarget)>,
    allowances: HashSet<(String, ShareTarget)>,
    last_human_input: Option<Instant>,
    pub(crate) yolo_mode: bool,
    next_read: u64,
    pending_reads: HashMap<u64, PendingShareRead>,
}

impl Shares {
    pub(crate) fn note_human_input_on_agent(&mut self) {
        self.last_human_input = Some(Instant::now());
    }

    pub(crate) fn clear_human_input(&mut self) {
        self.last_human_input = None;
    }

    fn has_recent_human_input(&self, now: Instant) -> bool {
        self.last_human_input
            .is_some_and(|at| now.saturating_duration_since(at) <= HUMAN_INPUT_WINDOW)
    }

    fn authorize(&mut self, thread: &str, target: &ShareTarget) -> bool {
        if self.yolo_mode {
            return true;
        }
        let key = (thread.to_string(), target.clone());
        if self.allowances.contains(&key) {
            return true;
        }
        self.once.remove(&key)
    }

    pub(crate) fn allowances_json(&self) -> String {
        let mut entries: Vec<(&String, &ShareTarget)> = self.allowances.iter().map(|(t, k)| (t, k)).collect();
        entries.sort_by(|(ta, ka), (tb, kb)| ta.cmp(tb).then_with(|| ka.cmp(kb)));
        let items: Vec<String> = entries
            .into_iter()
            .map(|(thread, target)| {
                format!(
                    r#"{{"thread":{},"kind":{},"target":{}}}"#,
                    quote(thread),
                    quote(target.kind_str()),
                    target.target_json()
                )
            })
            .collect();
        format!("[{}]", items.join(","))
    }
}

impl State {
    /// Sets machine-wide YOLO mode in Fulcrum's memory (for Ask/YOLO wiring and tests).
    /// Even when enabled, reads are always refused while the desktop is locked.
    pub fn set_yolo_mode(&mut self, enabled: bool) {
        self.shares.yolo_mode = enabled;
    }

    /// Whether a surface (or its root) is currently the Agent's surface.
    pub(crate) fn is_agent_surface_root(&self, surface: SurfaceId) -> bool {
        let Some(agent) = self.agent_surface() else {
            return false;
        };
        let root = self.root_of(surface);
        root == agent || self.toplevel_of(root) == Some(agent)
    }

    /// Records or clears real human input on the Agent's surface.
    pub(crate) fn note_seat_input(&mut self, source: InputSource, target: Option<SurfaceId>, pressed: bool) {
        if source != InputSource::Human || self.locked() {
            return;
        }
        if let Some(surface) = target
            && self.is_agent_surface_root(surface)
        {
            self.shares.note_human_input_on_agent();
        } else if pressed {
            self.shares.clear_human_input();
        }
    }

    /// Clears human-input verification when no Agent's surface remains mapped.
    pub(crate) fn shares_agent_surface_check(&mut self) {
        if self.agent_surface().is_none() {
            self.shares.clear_human_input();
        }
    }

    /// Ends any window-pinned shares/allowances when that window unmaps or closes.
    pub(crate) fn shares_window_closed(&mut self, surface: SurfaceId) {
        let target = ShareTarget::Window(surface);
        self.shares.once.retain(|(_, t)| *t != target);
        self.shares.allowances.retain(|(_, t)| *t != target);
        self.shares_agent_surface_check();
    }

    /// Ends any display-pinned shares/allowances when that output is removed.
    pub(crate) fn shares_display_removed(&mut self, name: &str) {
        let target = ShareTarget::Display(name.to_string());
        self.shares.once.retain(|(_, t)| *t != target);
        self.shares.allowances.retain(|(_, t)| *t != target);
    }

    /// Clears human-input verification and aborts in-flight agent share reads on lock.
    pub(crate) fn shares_on_lock(&mut self) {
        self.shares.clear_human_input();
        let ids: Vec<u64> = self.shares.pending_reads.keys().copied().collect();
        for read_id in ids {
            if let Some(pending) = self.take_pending_share_read(read_id) {
                let reply = error_reply_with_code("locked", "the desktop is locked");
                self.finish_agent_async_reply(pending.conn_id, &reply);
            }
        }
    }

    /// Clears all shares and allowances when Lever's agent socket disconnects or is replaced.
    pub(crate) fn shares_agent_disconnected(&mut self, conn_id: u64) {
        let ids: Vec<u64> = self
            .shares
            .pending_reads
            .iter()
            .filter(|(_, p)| p.conn_id == conn_id)
            .map(|(id, _)| *id)
            .collect();
        for read_id in ids {
            let _ = self.take_pending_share_read(read_id);
        }
        self.shares.once.clear();
        self.shares.allowances.clear();
    }

    /// Shell control op `grant_share`.
    pub(crate) fn control_grant_share(&mut self, request: &BTreeMap<String, Value>) -> Result<(), String> {
        if self.locked() {
            return Err("cannot grant a share while the desktop is locked".into());
        }
        if self.agent_surface().is_none() {
            return Err("cannot grant a share while the Agent's surface is not shown".into());
        }
        if !self.shares.has_recent_human_input(Instant::now()) {
            return Err("share grant requires recent real human input on the Agent's surface".into());
        }
        let thread = parse_thread_id(request.get("thread"))?;
        let scope = match request.get("scope") {
            Some(Value::String(s)) if s == "once" => ShareScope::Once,
            Some(Value::String(s)) if s == "allowance" => ShareScope::Allowance,
            _ => return Err("scope must be \"once\" or \"allowance\"".into()),
        };
        let target = self.parse_share_target(request.get("kind"), request.get("target"), true)?;
        let key = (thread.clone(), target.clone());
        match scope {
            ShareScope::Once => {
                self.shares.once.insert(key);
            }
            ShareScope::Allowance => {
                self.shares.allowances.insert(key);
            }
        }
        log::info!(
            "share granted thread={thread} kind={} scope={scope:?}",
            target.kind_str()
        );
        Ok(())
    }

    /// Shell control op `revoke_share`.
    pub(crate) fn control_revoke_share(&mut self, request: &BTreeMap<String, Value>) -> Result<(), String> {
        let thread = parse_thread_id(request.get("thread"))?;
        match request.get("kind") {
            None | Some(Value::Null) => {
                if request.get("target").is_some_and(|v| !matches!(v, Value::Null)) {
                    return Err("target requires kind".into());
                }
                self.shares.once.retain(|(t, _)| t != &thread);
                self.shares.allowances.retain(|(t, _)| t != &thread);
            }
            Some(kind_val) => {
                let kind = match kind_val {
                    Value::String(s) => s.as_str(),
                    _ => return Err("kind must be a string".into()),
                };
                match request.get("target") {
                    None | Some(Value::Null) => {
                        let matches_kind = |target: &ShareTarget| target.kind_str() == kind;
                        if !matches!(kind, "clipboard" | "window" | "display") {
                            return Err(format!("unknown share kind {kind:?}"));
                        }
                        self.shares.once.retain(|(t, k)| !(t == &thread && matches_kind(k)));
                        self.shares
                            .allowances
                            .retain(|(t, k)| !(t == &thread && matches_kind(k)));
                    }
                    Some(_) => {
                        let target = self.parse_share_target(Some(kind_val), request.get("target"), false)?;
                        let key = (thread.clone(), target);
                        self.shares.once.remove(&key);
                        self.shares.allowances.remove(&key);
                    }
                }
            }
        }
        Ok(())
    }

    /// Shell control op `bind_share`: rebinds an already human-verified
    /// `"pending:..."` share (created when starting a new thread) to the real
    /// thread ID assigned by Lever.
    pub(crate) fn control_bind_share(&mut self, request: &BTreeMap<String, Value>) -> Result<(), String> {
        let from = parse_thread_id(request.get("from"))?;
        let thread = parse_thread_id(request.get("thread"))?;
        if !from.starts_with("pending:") {
            return Err("from must be a pending share key".into());
        }
        if thread.starts_with("pending:") {
            return Err("thread must not be a pending share key".into());
        }
        let moved_once: Vec<ShareTarget> = self
            .shares
            .once
            .iter()
            .filter(|(t, _)| t == &from)
            .map(|(_, k)| k.clone())
            .collect();
        for target in moved_once {
            self.shares.once.remove(&(from.clone(), target.clone()));
            self.shares.once.insert((thread.clone(), target));
        }
        let moved_allow: Vec<ShareTarget> = self
            .shares
            .allowances
            .iter()
            .filter(|(t, _)| t == &from)
            .map(|(_, k)| k.clone())
            .collect();
        for target in moved_allow {
            self.shares.allowances.remove(&(from.clone(), target.clone()));
            self.shares.allowances.insert((thread.clone(), target));
        }
        Ok(())
    }

    /// Shell control op `list_shares`.
    pub(crate) fn control_list_shares_reply(&self) -> String {
        format!(r#"{{"reply":"shares","allowances":{}}}"#, self.shares.allowances_json())
    }

    /// Agent socket op `revoke_thread_shares` (strictly privilege-reducing, so
    /// archiving or deleting a thread from any client immediately ends its
    /// allowances in Fulcrum).
    pub(crate) fn agent_revoke_thread_shares(&mut self, request: &BTreeMap<String, Value>) -> Result<String, String> {
        let thread = parse_thread_id(request.get("thread"))?;
        self.shares.once.retain(|(t, _)| t != &thread);
        self.shares.allowances.retain(|(t, _)| t != &thread);
        Ok("{\"reply\":\"ok\"}".to_string())
    }

    /// Agent socket op `read_clipboard`. Returns `Some(reply)` immediately when
    /// refused, empty, or errored; returns `None` while reading asynchronously
    /// from the Wayland selection source.
    pub(crate) fn agent_read_clipboard(&mut self, conn_id: u64, request: &BTreeMap<String, Value>) -> Option<String> {
        let thread = match parse_thread_id(request.get("thread")) {
            Ok(thread) => thread,
            Err(err) => return Some(error_reply_with_code("invalid_request", &err)),
        };
        let include_selection = match request.get("include_selection") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            _ => {
                return Some(error_reply_with_code(
                    "invalid_request",
                    "include_selection must be a boolean",
                ));
            }
        };
        if self.locked() {
            return Some(error_reply_with_code("locked", "the desktop is locked"));
        }
        if !self.shares.authorize(&thread, &ShareTarget::Clipboard) {
            return Some(error_reply_with_code(
                "not_shared",
                "clipboard is not shared with this thread",
            ));
        }
        if self.shares.pending_reads.len() >= MAX_PENDING_READS {
            return Some(error_reply_with_code("busy", "too many pending clipboard reads"));
        }
        self.emit_share_take(&thread, "clipboard", None);
        match self.start_clipboard_pipe() {
            Ok(Some((read_id, pipe))) => {
                self.shares.pending_reads.insert(
                    read_id,
                    PendingShareRead {
                        conn_id,
                        phase: ReadPhase::Clipboard {
                            include_selection,
                            pipe,
                        },
                    },
                );
                None
            }
            Ok(None) => {
                // Clipboard is empty or offers no supported MIME type.
                if include_selection {
                    self.start_selection_stage(conn_id, Some(ClipboardPayload::Empty))
                } else {
                    Some(format_clipboard_reply(&ClipboardPayload::Empty, None))
                }
            }
            Err(err) => Some(error_reply_with_code("read_failed", &err)),
        }
    }

    /// Agent socket op `read_selection`. Returns `Some(reply)` immediately when
    /// refused, empty, or errored; returns `None` while reading asynchronously
    /// from the Wayland primary selection source.
    pub(crate) fn agent_read_selection(&mut self, conn_id: u64, request: &BTreeMap<String, Value>) -> Option<String> {
        let thread = match parse_thread_id(request.get("thread")) {
            Ok(thread) => thread,
            Err(err) => return Some(error_reply_with_code("invalid_request", &err)),
        };
        if self.locked() {
            return Some(error_reply_with_code("locked", "the desktop is locked"));
        }
        if !self.shares.authorize(&thread, &ShareTarget::Clipboard) {
            return Some(error_reply_with_code(
                "not_shared",
                "primary selection is not shared with this thread",
            ));
        }
        if self.shares.pending_reads.len() >= MAX_PENDING_READS {
            return Some(error_reply_with_code("busy", "too many pending selection reads"));
        }
        self.emit_share_take(&thread, "selection", None);
        self.start_selection_stage(conn_id, None)
    }

    fn start_selection_stage(&mut self, conn_id: u64, clipboard: Option<ClipboardPayload>) -> Option<String> {
        match self.start_primary_selection_pipe() {
            Ok(Some((read_id, pipe))) => {
                self.shares.pending_reads.insert(
                    read_id,
                    PendingShareRead {
                        conn_id,
                        phase: ReadPhase::Selection { clipboard, pipe },
                    },
                );
                None
            }
            Ok(None) => match clipboard {
                Some(clip) => Some(format_clipboard_reply(&clip, Some(&SelectionPayload::Empty))),
                None => Some(format_selection_reply(&SelectionPayload::Empty)),
            },
            Err(err) => match clipboard {
                // If clipboard succeeded and primary selection failed to start, still return clipboard.
                Some(clip) => Some(format_clipboard_reply(&clip, Some(&SelectionPayload::Empty))),
                None => Some(error_reply_with_code("read_failed", &err)),
            },
        }
    }

    fn start_clipboard_pipe(&mut self) -> Result<Option<(u64, PipeRead)>, String> {
        let Some(source) = self.data.selection.and_then(|id| self.data.sources.get(&id)) else {
            return Ok(None);
        };
        let (mime, is_image) = if let Some(text_mime) = TEXT_MIMES
            .into_iter()
            .find(|mime| source.mime_types.iter().any(|m| m == mime))
        {
            (text_mime.to_string(), false)
        } else if source.mime_types.iter().any(|m| m == PNG_MIME) {
            (PNG_MIME.to_string(), true)
        } else {
            return Ok(None);
        };
        let (client_id, object) = (source.client, source.object);
        self.may_hold_descriptor(client_id).map_err(|over| over.to_string())?;
        let (read, write) = pipe_with(PipeFlags::CLOEXEC).map_err(|e| e.to_string())?;
        rustix::fs::fcntl_setfl(&read, rustix::fs::OFlags::NONBLOCK).map_err(|e| e.to_string())?;
        self.shares.next_read += 1;
        let read_id = self.shares.next_read;
        self.event_loop
            .add(read.as_fd(), Token::AgentShareRead(read_id), false)
            .map_err(|e| e.to_string())?;
        let timer = self
            .event_loop
            .set_timer(Instant::now() + SHARE_READ_TIMEOUT, TimerKey::AgentShareRead(read_id));
        if let Some(client) = self.clients.get_mut(&client_id) {
            client.send(
                object,
                wl_data_source::Event::Send {
                    mime_type: mime.clone(),
                    fd: write,
                },
            );
        }
        Ok(Some((
            read_id,
            PipeRead {
                mime,
                is_image,
                fd: read,
                timer,
                bytes: Vec::new(),
                truncated: false,
            },
        )))
    }

    fn start_primary_selection_pipe(&mut self) -> Result<Option<(u64, PipeRead)>, String> {
        let Some(source) = self.primary.selection.and_then(|id| self.primary.sources.get(&id)) else {
            return Ok(None);
        };
        let Some(mime) = TEXT_MIMES
            .into_iter()
            .find(|mime| source.mime_types.iter().any(|m| m == mime))
        else {
            return Ok(None);
        };
        let (client_id, object) = (source.client, source.object);
        self.may_hold_descriptor(client_id).map_err(|over| over.to_string())?;
        let (read, write) = pipe_with(PipeFlags::CLOEXEC).map_err(|e| e.to_string())?;
        rustix::fs::fcntl_setfl(&read, rustix::fs::OFlags::NONBLOCK).map_err(|e| e.to_string())?;
        self.shares.next_read += 1;
        let read_id = self.shares.next_read;
        self.event_loop
            .add(read.as_fd(), Token::AgentShareRead(read_id), false)
            .map_err(|e| e.to_string())?;
        let timer = self
            .event_loop
            .set_timer(Instant::now() + SHARE_READ_TIMEOUT, TimerKey::AgentShareRead(read_id));
        if let Some(client) = self.clients.get_mut(&client_id) {
            client.send(
                object,
                zwp_primary_selection_source_v1::Event::Send {
                    mime_type: mime.to_string(),
                    fd: write,
                },
            );
        }
        Ok(Some((
            read_id,
            PipeRead {
                mime: mime.to_string(),
                is_image: false,
                fd: read,
                timer,
                bytes: Vec::new(),
                truncated: false,
            },
        )))
    }

    /// Event loop callback when a pending agent clipboard/selection pipe is readable.
    pub(crate) fn agent_share_read_ready(&mut self, read_id: u64) {
        if self.locked() {
            if let Some(pending) = self.take_pending_share_read(read_id) {
                let reply = error_reply_with_code("locked", "the desktop is locked");
                self.finish_agent_async_reply(pending.conn_id, &reply);
            }
            return;
        }
        let finished = {
            let Some(pending) = self.shares.pending_reads.get_mut(&read_id) else {
                return;
            };
            let pipe = match &mut pending.phase {
                ReadPhase::Clipboard { pipe, .. } | ReadPhase::Selection { pipe, .. } => pipe,
            };
            let cap = if pipe.is_image {
                CLIPBOARD_IMAGE_CAP
            } else {
                CLIPBOARD_TEXT_CAP
            };
            let mut buffer = [0u8; 8192];
            loop {
                match rustix::io::read(&pipe.fd, &mut buffer) {
                    Ok(0) => break Ok(()),
                    Ok(n) => {
                        if pipe.is_image {
                            if pipe.bytes.len() + n > cap {
                                break Err("clipboard image exceeds the 4 MiB cap".to_string());
                            }
                            pipe.bytes.extend_from_slice(&buffer[..n]);
                        } else {
                            let remaining = cap.saturating_sub(pipe.bytes.len());
                            if n <= remaining {
                                pipe.bytes.extend_from_slice(&buffer[..n]);
                            } else {
                                if remaining > 0 {
                                    pipe.bytes.extend_from_slice(&buffer[..remaining]);
                                }
                                pipe.truncated = true;
                                break Ok(());
                            }
                        }
                    }
                    Err(Errno::AGAIN) => return,
                    Err(Errno::INTR) => continue,
                    Err(err) => break Err(format!("clipboard read failed: {err}")),
                }
            }
        };

        let Some(pending) = self.take_pending_share_read(read_id) else {
            return;
        };
        let conn_id = pending.conn_id;
        match (pending.phase, finished) {
            (
                ReadPhase::Clipboard {
                    include_selection,
                    pipe,
                },
                Ok(()),
            ) => {
                let payload = if pipe.bytes.is_empty() {
                    Ok(ClipboardPayload::Empty)
                } else if pipe.is_image {
                    if !pipe.bytes.starts_with(&PNG_MAGIC) {
                        Err("clipboard image is not valid PNG data".to_string())
                    } else {
                        let bytes = pipe.bytes.len();
                        let data_base64 = encode_base64(&pipe.bytes);
                        Ok(ClipboardPayload::Image {
                            mime: pipe.mime,
                            data_base64,
                            bytes,
                        })
                    }
                } else {
                    truncate_utf8(pipe.bytes, CLIPBOARD_TEXT_CAP, pipe.truncated)
                        .map(|(text, truncated)| {
                            let bytes = text.len();
                            ClipboardPayload::Text {
                                mime: pipe.mime,
                                text,
                                bytes,
                                truncated,
                            }
                        })
                        .map_err(str::to_string)
                };
                match payload {
                    Ok(clip) if include_selection => {
                        if let Some(reply) = self.start_selection_stage(conn_id, Some(clip)) {
                            self.finish_agent_async_reply(conn_id, &reply);
                        }
                    }
                    Ok(clip) => {
                        let reply = format_clipboard_reply(&clip, None);
                        self.finish_agent_async_reply(conn_id, &reply);
                    }
                    Err(err) => {
                        let reply = error_reply_with_code("invalid_clipboard", &err);
                        self.finish_agent_async_reply(conn_id, &reply);
                    }
                }
            }
            (ReadPhase::Clipboard { .. }, Err(err)) => {
                let reply = error_reply_with_code("read_failed", &err);
                self.finish_agent_async_reply(conn_id, &reply);
            }
            (ReadPhase::Selection { clipboard, pipe }, Ok(())) => {
                let selection = if pipe.bytes.is_empty() {
                    Ok(SelectionPayload::Empty)
                } else {
                    truncate_utf8(pipe.bytes, CLIPBOARD_TEXT_CAP, pipe.truncated)
                        .map(|(text, truncated)| {
                            let bytes = text.len();
                            SelectionPayload::Text {
                                mime: pipe.mime,
                                text,
                                bytes,
                                truncated,
                            }
                        })
                        .map_err(str::to_string)
                };
                match (clipboard, selection) {
                    (Some(clip), Ok(sel)) => {
                        let reply = format_clipboard_reply(&clip, Some(&sel));
                        self.finish_agent_async_reply(conn_id, &reply);
                    }
                    (Some(clip), Err(_)) => {
                        let reply = format_clipboard_reply(&clip, Some(&SelectionPayload::Empty));
                        self.finish_agent_async_reply(conn_id, &reply);
                    }
                    (None, Ok(sel)) => {
                        let reply = format_selection_reply(&sel);
                        self.finish_agent_async_reply(conn_id, &reply);
                    }
                    (None, Err(err)) => {
                        let reply = error_reply_with_code("invalid_selection", &err);
                        self.finish_agent_async_reply(conn_id, &reply);
                    }
                }
            }
            (ReadPhase::Selection { clipboard, .. }, Err(err)) => {
                let reply = match clipboard {
                    Some(clip) => format_clipboard_reply(&clip, Some(&SelectionPayload::Empty)),
                    None => error_reply_with_code("read_failed", &err),
                };
                self.finish_agent_async_reply(conn_id, &reply);
            }
        }
    }

    /// Event loop callback when a pending agent clipboard/selection read times out.
    pub(crate) fn agent_share_read_timeout(&mut self, read_id: u64) {
        let Some(pending) = self.take_pending_share_read(read_id) else {
            return;
        };
        let reply = match pending.phase {
            ReadPhase::Selection {
                clipboard: Some(clip), ..
            } => format_clipboard_reply(&clip, Some(&SelectionPayload::Empty)),
            _ => error_reply_with_code("timeout", "clipboard source did not respond in time"),
        };
        self.finish_agent_async_reply(pending.conn_id, &reply);
    }

    fn take_pending_share_read(&mut self, read_id: u64) -> Option<PendingShareRead> {
        let pending = self.shares.pending_reads.remove(&read_id)?;
        let pipe = match &pending.phase {
            ReadPhase::Clipboard { pipe, .. } | ReadPhase::Selection { pipe, .. } => pipe,
        };
        self.event_loop.remove(pipe.fd.as_fd());
        self.event_loop.cancel_timer(pipe.timer);
        Some(pending)
    }

    fn parse_share_target(
        &self,
        kind: Option<&Value>,
        target: Option<&Value>,
        require_live: bool,
    ) -> Result<ShareTarget, String> {
        let kind = match kind {
            Some(Value::String(s)) => s.as_str(),
            _ => return Err("kind must be \"clipboard\", \"window\", or \"display\"".into()),
        };
        match kind {
            "clipboard" => {
                if target.is_some_and(|v| !matches!(v, Value::Null)) {
                    return Err("clipboard share takes no target".into());
                }
                Ok(ShareTarget::Clipboard)
            }
            "window" => {
                let Some(Value::String(id)) = target else {
                    return Err("window share requires a window ID target".into());
                };
                let surface = parse_window_id(id).ok_or_else(|| "invalid window ID".to_string())?;
                if require_live {
                    let exists = self
                        .windows
                        .iter()
                        .any(|w| w.surface == surface && !self.is_agent_window(w.surface));
                    if !exists {
                        return Err("no such shareable window".into());
                    }
                }
                Ok(ShareTarget::Window(surface))
            }
            "display" => {
                let Some(Value::String(name)) = target else {
                    return Err("display share requires a display name target".into());
                };
                if name.is_empty() {
                    return Err("display share requires a non-empty display name".into());
                }
                if require_live && !self.outputs.iter().any(|o| o.name == *name) {
                    return Err(format!("no output {name:?}"));
                }
                Ok(ShareTarget::Display(name.clone()))
            }
            _ => Err(format!("unknown share kind {kind:?}")),
        }
    }

    fn emit_share_take(&mut self, thread: &str, kind: &str, target: Option<&str>) {
        let target_json = target.map_or_else(|| "null".to_string(), quote);
        let fields = format!(
            r#""thread":{},"kind":{},"target":{target_json}"#,
            quote(thread),
            quote(kind)
        );
        self.control_event_with("share_take", &fields);
    }
}

fn parse_thread_id(val: Option<&Value>) -> Result<String, String> {
    match val {
        Some(Value::String(s)) if !s.is_empty() && s.len() <= MAX_THREAD_ID_BYTES => Ok(s.clone()),
        _ => Err("thread must be a non-empty string".into()),
    }
}

fn format_selection_fields(sel: &SelectionPayload) -> String {
    match sel {
        SelectionPayload::Empty => r#""empty":true"#.to_string(),
        SelectionPayload::Text {
            mime,
            text,
            bytes,
            truncated,
        } => format!(
            r#""empty":false,"mime":{},"text":{},"bytes":{bytes},"truncated":{truncated}"#,
            quote(mime),
            quote(text)
        ),
    }
}

fn format_selection_reply(sel: &SelectionPayload) -> String {
    format!(r#"{{"reply":"selection",{}}}"#, format_selection_fields(sel))
}

fn format_clipboard_reply(clip: &ClipboardPayload, selection: Option<&SelectionPayload>) -> String {
    let mut parts = Vec::new();
    match clip {
        ClipboardPayload::Empty => parts.push(r#""empty":true"#.to_string()),
        ClipboardPayload::Text {
            mime,
            text,
            bytes,
            truncated,
        } => {
            parts.push(r#""empty":false"#.to_string());
            parts.push(format!(r#""mime":{}"#, quote(mime)));
            parts.push(format!(r#""text":{}"#, quote(text)));
            parts.push(format!(r#""bytes":{bytes}"#));
            parts.push(format!(r#""truncated":{truncated}"#));
        }
        ClipboardPayload::Image {
            mime,
            data_base64,
            bytes,
        } => {
            parts.push(r#""empty":false"#.to_string());
            parts.push(format!(r#""mime":{}"#, quote(mime)));
            parts.push(format!(r#""data_base64":{}"#, quote(data_base64)));
            parts.push(format!(r#""bytes":{bytes}"#));
        }
    }
    if let Some(sel) = selection {
        parts.push(format!(r#""selection":{{{}}}"#, format_selection_fields(sel)));
    }
    format!(r#"{{"reply":"clipboard",{}}}"#, parts.join(","))
}

fn truncate_utf8(bytes: Vec<u8>, cap: usize, exceeded: bool) -> Result<(String, bool), &'static str> {
    if !exceeded && bytes.len() <= cap {
        return String::from_utf8(bytes)
            .map(|text| (text, false))
            .map_err(|_| "text is not valid UTF-8");
    }
    let slice = &bytes[..bytes.len().min(cap)];
    match std::str::from_utf8(slice) {
        Ok(text) => Ok((text.to_string(), true)),
        Err(err) if err.error_len().is_none() => {
            let valid = std::str::from_utf8(&slice[..err.valid_up_to()]).map_err(|_| "text is not valid UTF-8")?;
            Ok((valid.to_string(), true))
        }
        Err(_) => Err("text is not valid UTF-8"),
    }
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        let n = (u32::from(b0) << 16) | (u32::from(b1) << 8) | u32::from(b2);
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_rfc4648_vectors() {
        assert_eq!(encode_base64(b""), "");
        assert_eq!(encode_base64(b"f"), "Zg==");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert_eq!(encode_base64(b"foo"), "Zm9v");
        assert_eq!(encode_base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(encode_base64(&PNG_MAGIC), "iVBORw0KGgo=");
    }

    #[test]
    fn utf8_truncation_respects_multibyte_boundaries() {
        // 4-byte emoji split at byte 6 -> keeps first 4 bytes cleanly.
        let s = "🦀🦀".as_bytes().to_vec();
        let (text, truncated) = truncate_utf8(s, 6, true).unwrap();
        assert!(truncated);
        assert_eq!(text, "🦀");

        // Exact fit without exceeding is not marked truncated.
        let exact = "hello".as_bytes().to_vec();
        let (text, truncated) = truncate_utf8(exact, 5, false).unwrap();
        assert!(!truncated);
        assert_eq!(text, "hello");

        // Invalid UTF-8 in the interior is rejected.
        assert!(truncate_utf8(vec![0xff, 0xfe, b'a'], 10, false).is_err());
    }

    #[test]
    fn share_once_is_consumed_while_allowance_persists() {
        let mut shares = Shares::default();
        assert!(!shares.authorize("t-1", &ShareTarget::Clipboard));

        shares.once.insert(("t-1".into(), ShareTarget::Clipboard));
        assert!(shares.authorize("t-1", &ShareTarget::Clipboard));
        assert!(!shares.authorize("t-1", &ShareTarget::Clipboard));

        shares.allowances.insert(("t-1".into(), ShareTarget::Clipboard));
        assert!(shares.authorize("t-1", &ShareTarget::Clipboard));
        assert!(shares.authorize("t-1", &ShareTarget::Clipboard));
        assert!(!shares.authorize("t-2", &ShareTarget::Clipboard));
    }

    #[test]
    fn human_input_window_expires_and_clears() {
        let mut shares = Shares::default();
        let now = Instant::now();
        assert!(!shares.has_recent_human_input(now));
        shares.last_human_input = Some(now);
        assert!(shares.has_recent_human_input(now + Duration::from_secs(4)));
        assert!(!shares.has_recent_human_input(now + HUMAN_INPUT_WINDOW + Duration::from_millis(1)));
        shares.clear_human_input();
        assert!(!shares.has_recent_human_input(now));
    }
}
