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
    collections::{BTreeMap, HashMap},
    io::Cursor,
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

/// How long after a real human press on the Agent's surface Fulcrum accepts
/// one Share grant from the shell. Each grant consumes the input token.
pub const HUMAN_INPUT_WINDOW: Duration = Duration::from_secs(5);
/// Maximum UTF-8 bytes returned for a clipboard or primary selection read.
pub const CLIPBOARD_TEXT_CAP: usize = 64 * 1024;
/// Maximum raw PNG bytes accepted from the Wayland clipboard pipe before
/// decoding and downscaling.
const CLIPBOARD_IMAGE_RAW_CAP: usize = 16 * 1024 * 1024;
/// Maximum encoded PNG bytes returned for a clipboard image read.
pub const CLIPBOARD_IMAGE_CAP: usize = 4 * 1024 * 1024;
/// Maximum encoded PNG bytes returned for a window or display capture.
pub const CAPTURE_IMAGE_CAP: usize = 6 * 1024 * 1024;
/// Maximum longest-edge dimension (in pixels) for delivered clipboard and
/// capture PNGs (ADR 0044).
pub const MAX_IMAGE_EDGE: u32 = 1920;
/// Duration of the brief accent outline drawn around a captured window or
/// display on every take (ADR 0044).
pub const CAPTURE_OUTLINE_DURATION: Duration = Duration::from_millis(1500);
/// Defensive upper bounds on decoded PNG dimensions and memory so malformed
/// clipboard payloads cannot exhaust compositor memory.
const MAX_IMAGE_DECODE_DIM: u32 = 16_384;
const MAX_IMAGE_DECODE_PIXELS: u64 = 64_000_000;
const MAX_IMAGE_DECODE_BYTES: usize = 64 * 1024 * 1024;
/// Maximum total time Fulcrum waits across a clipboard/selection read.
pub const SHARE_READ_TIMEOUT: Duration = Duration::from_secs(2);
/// Maximum length of a thread identifier accepted on the share ops.
const MAX_THREAD_ID_BYTES: usize = 128;
/// Maximum length of an optional single-use share token.
const MAX_SHARE_TOKEN_BYTES: usize = 128;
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
    /// Pinned to one mapped window for read-only captures.
    Window(SurfaceId),
    /// Pinned to one connected display by name for read-only captures.
    Display(String),
    /// Pinned to one mapped window for Agent input (also satisfies captures).
    UseWindow(SurfaceId),
    /// Pinned to one connected display by name for Agent input on every app window there (also satisfies captures).
    UseDisplay(String),
}

impl ShareTarget {
    pub(crate) fn kind_str(&self) -> &'static str {
        match self {
            ShareTarget::Clipboard => "clipboard",
            ShareTarget::Window(_) => "window",
            ShareTarget::Display(_) => "display",
            ShareTarget::UseWindow(_) => "use_window",
            ShareTarget::UseDisplay(_) => "use_display",
        }
    }

    pub(crate) fn is_use(&self) -> bool {
        matches!(self, ShareTarget::UseWindow(_) | ShareTarget::UseDisplay(_))
    }

    fn target_json(&self) -> String {
        match self {
            ShareTarget::Clipboard => "null".to_string(),
            ShareTarget::Window(surface) | ShareTarget::UseWindow(surface) => quote(&window_id(*surface)),
            ShareTarget::Display(name) | ShareTarget::UseDisplay(name) => quote(name),
        }
    }
}

/// How an Agent input op on a window was authorized.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum UseAuthorization {
    Denied,
    Yolo,
    Window,
    Display(String),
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClipboardSource {
    Person,
    Agent,
}

fn parse_clipboard_source(val: Option<&Value>) -> Result<ClipboardSource, String> {
    match val {
        None | Some(Value::Null) => Ok(ClipboardSource::Person),
        Some(Value::String(s)) if s == "person" => Ok(ClipboardSource::Person),
        Some(Value::String(s)) if s == "agent" => Ok(ClipboardSource::Agent),
        _ => Err("source must be \"person\" or \"agent\"".into()),
    }
}

struct PendingShareRead {
    conn_id: u64,
    thread: String,
    target: ShareTarget,
    source: ClipboardSource,
    deadline: Instant,
    phase: ReadPhase,
}

/// What a transient capture outline highlights on screen (ADR 0044).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CaptureOutlineTarget {
    Window(SurfaceId),
    Display(String),
}

/// One active ~1.5s capture outline drawn by Fulcrum after a take.
pub(crate) struct CaptureOutline {
    pub(crate) id: u64,
    pub(crate) target: CaptureOutlineTarget,
    pub(crate) timer: TimerId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ShareGrant {
    conn_id: u64,
    /// Workspace that was showing when this grant was made (pins `use_display`
    /// shares to the workspace the person was looking at).
    workspace: u32,
}

#[derive(Default)]
pub(crate) struct Shares {
    once: HashMap<(String, ShareTarget, Option<String>), ShareGrant>,
    allowances: HashMap<(String, ShareTarget), ShareGrant>,
    last_human_input: Option<Instant>,
    pub(crate) yolo_mode: bool,
    next_read: u64,
    pending_reads: HashMap<u64, PendingShareRead>,
    next_outline: u64,
    pub(crate) capture_outlines: Vec<CaptureOutline>,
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

    fn is_authorized(&self, conn_id: u64, thread: &str, target: &ShareTarget, token: Option<&str>) -> bool {
        if self.yolo_mode {
            return true;
        }
        let allow_key = (thread.to_string(), target.clone());
        if self
            .allowances
            .get(&allow_key)
            .is_some_and(|bound| bound.conn_id == conn_id)
        {
            return true;
        }
        let once_key = (thread.to_string(), target.clone(), token.map(str::to_string));
        self.once.get(&once_key).is_some_and(|bound| bound.conn_id == conn_id)
    }

    fn authorize(&mut self, conn_id: u64, thread: &str, target: &ShareTarget, token: Option<&str>) -> bool {
        if self.yolo_mode {
            return true;
        }
        let allow_key = (thread.to_string(), target.clone());
        if self
            .allowances
            .get(&allow_key)
            .is_some_and(|bound| bound.conn_id == conn_id)
        {
            return true;
        }
        let once_key = (thread.to_string(), target.clone(), token.map(str::to_string));
        if self.once.get(&once_key).is_some_and(|bound| bound.conn_id == conn_id) {
            self.once.remove(&once_key);
            return true;
        }
        false
    }

    fn has_live_use_window(&self, conn_id: u64, thread: &str, surface: SurfaceId) -> bool {
        let target = ShareTarget::UseWindow(surface);
        let allow_key = (thread.to_string(), target.clone());
        if self
            .allowances
            .get(&allow_key)
            .is_some_and(|bound| bound.conn_id == conn_id)
        {
            return true;
        }
        self.once
            .iter()
            .any(|((t, k, _), bound)| bound.conn_id == conn_id && t == thread && k == &target)
    }

    fn has_live_use_display(&self, conn_id: u64, thread: &str, display: &str, workspace: u32) -> bool {
        let allow_key = (thread.to_string(), ShareTarget::UseDisplay(display.to_string()));
        if self
            .allowances
            .get(&allow_key)
            .is_some_and(|bound| bound.conn_id == conn_id && bound.workspace == workspace)
        {
            return true;
        }
        self.once.iter().any(|((t, k, _), bound)| {
            bound.conn_id == conn_id
                && bound.workspace == workspace
                && t == thread
                && matches!(k, ShareTarget::UseDisplay(name) if name == display)
        })
    }

    /// Checks whether `thread` may capture `target` (window or display).
    /// A live use share for the same window or its display (on the workspace
    /// where `use_display` was granted) also satisfies capture checks without
    /// being consumed (ADR 0046).
    fn is_capture_authorized(
        &self,
        conn_id: u64,
        thread: &str,
        target: &ShareTarget,
        token: Option<&str>,
        window_display_and_workspace: Option<(&str, u32)>,
        current_workspace: u32,
    ) -> bool {
        if self.is_authorized(conn_id, thread, target, token) {
            return true;
        }
        match target {
            ShareTarget::Window(surface) => {
                if self.has_live_use_window(conn_id, thread, *surface) {
                    return true;
                }
                if let Some((display, workspace)) = window_display_and_workspace
                    && self.has_live_use_display(conn_id, thread, display, workspace)
                {
                    return true;
                }
                false
            }
            ShareTarget::Display(name) => self.has_live_use_display(conn_id, thread, name, current_workspace),
            _ => false,
        }
    }

    /// Consumes a one-shot capture share when that was what authorized the capture.
    /// Live use shares are turn-scoped or allowances and are never consumed by captures.
    fn consume_capture_once(
        &mut self,
        conn_id: u64,
        thread: &str,
        target: &ShareTarget,
        token: Option<&str>,
        window_display_and_workspace: Option<(&str, u32)>,
        current_workspace: u32,
    ) {
        if self.yolo_mode {
            return;
        }
        let allow_key = (thread.to_string(), target.clone());
        if self
            .allowances
            .get(&allow_key)
            .is_some_and(|bound| bound.conn_id == conn_id)
        {
            return;
        }
        // If a live use share covers this target, keep any capture once token untouched.
        match target {
            ShareTarget::Window(surface) => {
                if self.has_live_use_window(conn_id, thread, *surface) {
                    return;
                }
                if let Some((display, workspace)) = window_display_and_workspace
                    && self.has_live_use_display(conn_id, thread, display, workspace)
                {
                    return;
                }
            }
            ShareTarget::Display(name) if self.has_live_use_display(conn_id, thread, name, current_workspace) => {
                return;
            }
            _ => {}
        }
        let once_key = (thread.to_string(), target.clone(), token.map(str::to_string));
        if self.once.get(&once_key).is_some_and(|bound| bound.conn_id == conn_id) {
            self.once.remove(&once_key);
        }
    }

    /// Checks whether `thread` may send Agent input to `surface` on
    /// `(window_display, window_workspace)`. Read-only capture shares
    /// (`Window` / `Display`) never satisfy use, and `UseDisplay` shares only
    /// cover the workspace that was showing when granted.
    pub(crate) fn authorize_use(
        &self,
        conn_id: u64,
        thread: &str,
        surface: SurfaceId,
        window_display_and_workspace: Option<(&str, u32)>,
    ) -> UseAuthorization {
        if self.yolo_mode {
            return UseAuthorization::Yolo;
        }
        if self.has_live_use_window(conn_id, thread, surface) {
            return UseAuthorization::Window;
        }
        if let Some((display, workspace)) = window_display_and_workspace
            && self.has_live_use_display(conn_id, thread, display, workspace)
        {
            return UseAuthorization::Display(display.to_string());
        }
        UseAuthorization::Denied
    }

    /// Ends all turn-scoped (`once`) use shares for `thread`.
    pub(crate) fn end_turn_use_shares(&mut self, thread: &str) {
        self.once.retain(|(t, target, _), _| !(t == thread && target.is_use()));
    }

    pub(crate) fn allowances_json(&self) -> String {
        let mut entries: Vec<(&String, &ShareTarget)> = self.allowances.keys().map(|(t, k)| (t, k)).collect();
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

    /// Active turn-scoped (`once`) use shares held in memory, deduplicated by `(thread, target)`.
    pub(crate) fn turn_uses_json(&self) -> String {
        let mut entries: Vec<(&String, &ShareTarget)> = self
            .once
            .keys()
            .filter(|(_, target, _)| target.is_use())
            .map(|(t, k, _)| (t, k))
            .collect();
        entries.sort_by(|(ta, ka), (tb, kb)| ta.cmp(tb).then_with(|| ka.cmp(kb)));
        entries.dedup();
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
        let was_enabled = self.shares.yolo_mode;
        self.shares.yolo_mode = enabled;
        if was_enabled && !enabled {
            self.agent_input_yolo_disabled();
        }
    }

    /// Whether an Agent connection currently has an in-flight asynchronous
    /// clipboard or primary selection read.
    pub(crate) fn agent_has_pending_read(&self, conn_id: u64) -> bool {
        self.shares.pending_reads.values().any(|p| p.conn_id == conn_id)
    }

    /// Whether the Agent's surface is mapped and visible on the current workspace.
    fn is_agent_surface_visible(&self) -> bool {
        let Some(agent) = self.agent_surface() else {
            return false;
        };
        if let Some(window) = self.windows.iter().find(|w| w.surface == agent) {
            return window.workspace == self.workspace;
        }
        true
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
    ///
    /// Only real physical presses (`pressed == true`) on a visible Agent's
    /// surface — excluding bare modifier keys — authorize a single upcoming
    /// `grant_share`. Synthetic Agent input targeting the Agent's surface
    /// invalidates any pending human-input verification, and releases never
    /// create one (so releasing `Super` after `Super+Space` or releasing a drag
    /// from another window cannot open a grant window).
    pub(crate) fn note_seat_input(
        &mut self,
        source: InputSource,
        target: Option<SurfaceId>,
        pressed: bool,
        is_modifier: bool,
    ) {
        if self.locked() {
            return;
        }
        if source != InputSource::Human {
            if target.is_some_and(|surface| self.is_agent_surface_root(surface)) {
                self.shares.clear_human_input();
            }
            return;
        }
        if !pressed {
            return;
        }
        if let Some(surface) = target
            && self.is_agent_surface_root(surface)
            && self.is_agent_surface_visible()
        {
            if !is_modifier {
                self.shares.note_human_input_on_agent();
            }
        } else {
            self.shares.clear_human_input();
        }
    }

    /// Clears human-input verification when no visible Agent's surface remains.
    pub(crate) fn shares_agent_surface_check(&mut self) {
        if !self.is_agent_surface_visible() {
            self.shares.clear_human_input();
        }
    }

    fn cancel_pending_reads(&mut self, predicate: impl Fn(&PendingShareRead) -> bool, code: &str, message: &str) {
        let ids: Vec<u64> = self
            .shares
            .pending_reads
            .iter()
            .filter(|(_, p)| predicate(p))
            .map(|(id, _)| *id)
            .collect();
        for read_id in ids {
            if let Some(pending) = self.take_pending_share_read(read_id) {
                let reply = error_reply_with_code(code, message);
                self.finish_agent_async_reply(pending.conn_id, &reply);
            }
        }
    }

    /// The display name and workspace of `surface` for `use_display` checks.
    /// Unlike `output_of_window`, this never falls back to the first output when
    /// a window sits completely off every display.
    pub(crate) fn window_display_and_workspace_for_use(&self, surface: SurfaceId) -> Option<(String, u32)> {
        let window = self.windows.iter().find(|w| w.surface == surface)?;
        let rect = self.window_rect(window);
        let output = self
            .outputs
            .iter()
            .find(|o| o.rect().contains(window.location.0, window.location.1))
            .or_else(|| {
                self.outputs
                    .iter()
                    .find(|o| crate::windows::intersects(&o.rect(), &rect))
            })?;
        Some((output.name.clone(), window.workspace))
    }

    /// Authorizes Agent use of `surface` for `thread` on `conn_id`.
    pub(crate) fn authorize_window_use(&self, conn_id: u64, thread: &str, surface: SurfaceId) -> UseAuthorization {
        let disp_ws = self.window_display_and_workspace_for_use(surface);
        self.shares.authorize_use(
            conn_id,
            thread,
            surface,
            disp_ws.as_ref().map(|(d, ws)| (d.as_str(), *ws)),
        )
    }

    /// Ends any window-pinned shares/allowances when that window unmaps or closes.
    pub(crate) fn shares_window_closed(&mut self, surface: SurfaceId, was_shown: bool) {
        let target = ShareTarget::Window(surface);
        let use_target = ShareTarget::UseWindow(surface);
        self.shares.once.retain(|(_, t, _), _| *t != target && *t != use_target);
        self.shares
            .allowances
            .retain(|(_, t), _| *t != target && *t != use_target);
        self.cancel_pending_reads(|p| p.target == target, "not_shared", "pinned window closed");
        self.clear_capture_outlines_with_redraw(
            |o| matches!(o.target, CaptureOutlineTarget::Window(s) if s == surface),
            was_shown,
        );
        self.agent_input_window_closed(surface, was_shown);
        self.shares_agent_surface_check();
    }

    /// Ends any display-pinned shares/allowances when that output is removed.
    pub(crate) fn shares_display_removed(&mut self, name: &str) {
        let target = ShareTarget::Display(name.to_string());
        let use_target = ShareTarget::UseDisplay(name.to_string());
        self.shares.once.retain(|(_, t, _), _| *t != target && *t != use_target);
        self.shares
            .allowances
            .retain(|(_, t), _| *t != target && *t != use_target);
        self.cancel_pending_reads(|p| p.target == target, "not_shared", "pinned display removed");
        self.clear_capture_outlines(|o| matches!(&o.target, CaptureOutlineTarget::Display(n) if n == name));
        self.agent_input_display_removed();
    }

    /// Clears human-input verification and aborts in-flight agent share reads on lock.
    pub(crate) fn shares_on_lock(&mut self) {
        self.shares.clear_human_input();
        self.cancel_pending_reads(|_| true, "locked", "the desktop is locked");
        self.clear_capture_outlines(|_| true);
        self.agent_input_on_lock();
    }

    fn outline_target_is_visible(&self, target: &CaptureOutlineTarget) -> bool {
        match target {
            CaptureOutlineTarget::Display(_) => true,
            CaptureOutlineTarget::Window(surface) => self.window_is_shown(*surface),
        }
    }

    fn show_capture_outline(&mut self, target: CaptureOutlineTarget) {
        self.clear_capture_outlines(|o| o.target == target);
        self.shares.next_outline += 1;
        let id = self.shares.next_outline;
        let visible = self.outline_target_is_visible(&target);
        let timer = self
            .event_loop
            .set_timer(Instant::now() + CAPTURE_OUTLINE_DURATION, TimerKey::CaptureOutline(id));
        self.shares.capture_outlines.push(CaptureOutline { id, target, timer });
        if visible {
            self.queue_redraw_all();
        }
    }

    /// Event loop callback when a transient capture outline's ~1.5s timer expires.
    pub(crate) fn capture_outline_expired(&mut self, id: u64) {
        self.clear_capture_outlines(|o| o.id == id);
    }

    fn clear_capture_outlines(&mut self, predicate: impl Fn(&CaptureOutline) -> bool) {
        self.clear_capture_outlines_with_redraw(predicate, false);
    }

    fn clear_capture_outlines_with_redraw(&mut self, predicate: impl Fn(&CaptureOutline) -> bool, force_redraw: bool) {
        let mut removed = Vec::new();
        let mut idx = 0;
        while idx < self.shares.capture_outlines.len() {
            if predicate(&self.shares.capture_outlines[idx]) {
                removed.push(self.shares.capture_outlines.swap_remove(idx));
            } else {
                idx += 1;
            }
        }
        if !removed.is_empty() {
            let mut redraw = force_redraw;
            for outline in removed {
                if self.outline_target_is_visible(&outline.target) {
                    redraw = true;
                }
                self.event_loop.cancel_timer(outline.timer);
            }
            if redraw {
                self.queue_redraw_all();
            }
        }
    }

    /// Returns whether a capture outline is currently active (for tests).
    #[doc(hidden)]
    pub fn has_active_capture_outline(&self) -> bool {
        !self.shares.capture_outlines.is_empty()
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
        self.agent_input_disconnected(conn_id);
    }

    /// Shell control op `grant_share`.
    pub(crate) fn control_grant_share(&mut self, request: &BTreeMap<String, Value>) -> Result<(), String> {
        if self.locked() {
            return Err("cannot grant a share while the desktop is locked".into());
        }
        if !self.is_agent_surface_visible() {
            return Err("cannot grant a share while the Agent's surface is not shown".into());
        }
        if !self.shares.has_recent_human_input(Instant::now()) {
            return Err("share grant requires recent real human input on the Agent's surface".into());
        }
        let Some(consumer) = self.active_agent_conn_id() else {
            return Err("cannot grant a share while no Agent is connected".into());
        };
        let thread = parse_thread_id(request.get("thread"))?;
        let scope = match request.get("scope") {
            Some(Value::String(s)) if s == "once" => ShareScope::Once,
            Some(Value::String(s)) if s == "allowance" => ShareScope::Allowance,
            _ => return Err("scope must be \"once\" or \"allowance\"".into()),
        };
        let target = self.parse_share_target(request.get("kind"), request.get("target"), true)?;
        let token = parse_optional_token(request.get("token"))?;
        if token.is_some() && scope != ShareScope::Once {
            return Err("token is only valid for \"once\" shares".into());
        }
        // Each real human press authorizes at most one grant.
        self.shares.clear_human_input();
        let grant = ShareGrant {
            conn_id: consumer,
            workspace: self.workspace,
        };
        match scope {
            ShareScope::Once => {
                self.shares.once.insert((thread.clone(), target.clone(), token), grant);
            }
            ShareScope::Allowance => {
                self.shares.allowances.insert((thread.clone(), target.clone()), grant);
            }
        }
        log::info!(
            "share granted thread={thread} kind={} scope={scope:?}",
            target.kind_str()
        );
        Ok(())
    }

    /// Shell control op `grant_shares`: atomically grants one clipboard Share
    /// and/or one visual (window or display) Share for a single `thread` from
    /// one real human press on the Agent's surface, consuming the input token
    /// once after validating all targets.
    pub(crate) fn control_grant_shares(&mut self, request: &BTreeMap<String, Value>) -> Result<(), String> {
        if self.locked() {
            return Err("cannot grant a share while the desktop is locked".into());
        }
        if !self.is_agent_surface_visible() {
            return Err("cannot grant a share while the Agent's surface is not shown".into());
        }
        if !self.shares.has_recent_human_input(Instant::now()) {
            return Err("share grant requires recent real human input on the Agent's surface".into());
        }
        let Some(consumer) = self.active_agent_conn_id() else {
            return Err("cannot grant a share while no Agent is connected".into());
        };
        let thread = parse_thread_id(request.get("thread"))?;
        let mut grants: Vec<(ShareTarget, ShareScope, Option<String>)> = Vec::new();
        if let Some(val) = request.get("clipboard_scope")
            && !matches!(val, Value::Null)
        {
            let scope = parse_share_scope(Some(val))?;
            let token = parse_optional_token(request.get("clipboard_token"))?;
            if token.is_some() && scope != ShareScope::Once {
                return Err("clipboard_token is only valid for \"once\" shares".into());
            }
            grants.push((ShareTarget::Clipboard, scope, token));
        }
        let has_visual = request.get("visual_kind").is_some_and(|v| !matches!(v, Value::Null))
            || request.get("visual_target").is_some_and(|v| !matches!(v, Value::Null))
            || request.get("visual_scope").is_some_and(|v| !matches!(v, Value::Null));
        if has_visual {
            let kind_val = request.get("visual_kind");
            match kind_val {
                Some(Value::String(s)) if matches!(s.as_str(), "window" | "display") => {}
                _ => return Err("visual_kind must be \"window\" or \"display\"".into()),
            }
            let target = self.parse_share_target(kind_val, request.get("visual_target"), true)?;
            let scope = parse_share_scope(request.get("visual_scope"))?;
            let token = parse_optional_token(request.get("visual_token"))?;
            if token.is_some() && scope != ShareScope::Once {
                return Err("visual_token is only valid for \"once\" shares".into());
            }
            grants.push((target, scope, token));
        }
        let has_use = request.get("use_kind").is_some_and(|v| !matches!(v, Value::Null))
            || request.get("use_target").is_some_and(|v| !matches!(v, Value::Null))
            || request.get("use_scope").is_some_and(|v| !matches!(v, Value::Null));
        if has_use {
            let kind_val = request.get("use_kind");
            match kind_val {
                Some(Value::String(s)) if matches!(s.as_str(), "use_window" | "use_display") => {}
                _ => return Err("use_kind must be \"use_window\" or \"use_display\"".into()),
            }
            let target = self.parse_share_target(kind_val, request.get("use_target"), true)?;
            let scope = parse_share_scope(request.get("use_scope"))?;
            let token = parse_optional_token(request.get("use_token"))?;
            if token.is_some() && scope != ShareScope::Once {
                return Err("use_token is only valid for \"once\" shares".into());
            }
            grants.push((target, scope, token));
        }
        if grants.is_empty() {
            return Err("grant_shares requires at least one share grant".into());
        }
        // Single real human press authorizes this single atomic batch.
        self.shares.clear_human_input();
        let grant = ShareGrant {
            conn_id: consumer,
            workspace: self.workspace,
        };
        for (target, scope, token) in grants {
            match scope {
                ShareScope::Once => {
                    self.shares.once.insert((thread.clone(), target.clone(), token), grant);
                }
                ShareScope::Allowance => {
                    self.shares.allowances.insert((thread.clone(), target.clone()), grant);
                }
            }
            log::info!(
                "share granted thread={thread} kind={} scope={scope:?}",
                target.kind_str()
            );
        }
        Ok(())
    }

    /// Shell control op `revoke_share`.
    pub(crate) fn control_revoke_share(&mut self, request: &BTreeMap<String, Value>) -> Result<(), String> {
        let thread = parse_thread_id(request.get("thread"))?;
        let token = parse_optional_token(request.get("token"))?;
        match request.get("kind") {
            None | Some(Value::Null) => {
                if request.get("target").is_some_and(|v| !matches!(v, Value::Null)) {
                    return Err("target requires kind".into());
                }
                if token.is_some() {
                    return Err("token requires kind".into());
                }
                self.shares.once.retain(|(t, _, _), _| t != &thread);
                self.shares.allowances.retain(|(t, _), _| t != &thread);
                self.cancel_pending_reads(|p| p.thread == thread, "not_shared", "share was revoked");
                self.agent_input_share_revoked(&thread);
            }
            Some(kind_val) => {
                let kind = match kind_val {
                    Value::String(s) => s.as_str(),
                    _ => return Err("kind must be a string".into()),
                };
                if let Some(tok) = token {
                    let target = self.parse_share_target(Some(kind_val), request.get("target"), false)?;
                    self.shares.once.remove(&(thread.clone(), target.clone(), Some(tok)));
                    if target.is_use() {
                        self.agent_input_share_revoked(&thread);
                    }
                    return Ok(());
                }
                match request.get("target") {
                    None | Some(Value::Null) => {
                        let matches_kind = |target: &ShareTarget| target.kind_str() == kind;
                        if !matches!(kind, "clipboard" | "window" | "display" | "use_window" | "use_display") {
                            return Err(format!("unknown share kind {kind:?}"));
                        }
                        self.shares
                            .once
                            .retain(|(t, k, _), _| !(t == &thread && matches_kind(k)));
                        self.shares
                            .allowances
                            .retain(|(t, k), _| !(t == &thread && matches_kind(k)));
                        self.cancel_pending_reads(
                            // A read of the Agent's own clipboard needs no share, so
                            // revoking the person's clipboard leaves it running.
                            |p| p.thread == thread && p.source == ClipboardSource::Person && matches_kind(&p.target),
                            "not_shared",
                            "share was revoked",
                        );
                        if matches!(kind, "use_window" | "use_display") {
                            self.agent_input_share_revoked(&thread);
                        }
                    }
                    Some(_) => {
                        let target = self.parse_share_target(Some(kind_val), request.get("target"), false)?;
                        self.shares.once.retain(|(t, k, _), _| !(t == &thread && k == &target));
                        self.shares.allowances.remove(&(thread.clone(), target.clone()));
                        self.cancel_pending_reads(
                            |p| p.thread == thread && p.source == ClipboardSource::Person && p.target == target,
                            "not_shared",
                            "share was revoked",
                        );
                        if target.is_use() {
                            self.agent_input_share_revoked(&thread);
                        }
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
        let moved_once: Vec<(ShareTarget, Option<String>, ShareGrant)> = self
            .shares
            .once
            .iter()
            .filter(|((t, _, _), _)| t == &from)
            .map(|((_, k, tok), g)| (k.clone(), tok.clone(), *g))
            .collect();
        for (target, token, grant) in moved_once {
            self.shares.once.remove(&(from.clone(), target.clone(), token.clone()));
            self.shares.once.insert((thread.clone(), target, token), grant);
        }
        let moved_allow: Vec<(ShareTarget, ShareGrant)> = self
            .shares
            .allowances
            .iter()
            .filter(|((t, _), _)| t == &from)
            .map(|((_, k), g)| (k.clone(), *g))
            .collect();
        for (target, grant) in moved_allow {
            self.shares.allowances.remove(&(from.clone(), target.clone()));
            self.shares.allowances.insert((thread.clone(), target), grant);
        }
        for pending in self.shares.pending_reads.values_mut() {
            if pending.thread == from {
                pending.thread = thread.clone();
            }
        }
        self.agent_input_rebind_thread(&from, &thread);
        Ok(())
    }

    /// Shell control op `list_shares`.
    pub(crate) fn control_list_shares_reply(&self) -> String {
        let allowances = self.shares.allowances_json();
        let turn_uses = self.shares.turn_uses_json();
        let active_uses = self.agent_input.active_uses_json();
        let mut out = format!(r#"{{"reply":"shares","allowances":{allowances}"#);
        if turn_uses != "[]" {
            out.push_str(&format!(r#","turn_uses":{turn_uses}"#));
        }
        if active_uses != "[]" {
            out.push_str(&format!(r#","active_uses":{active_uses}"#));
        }
        if self.agent_input.global_stop {
            out.push_str(r#","stopped":true"#);
        }
        out.push('}');
        out
    }

    /// Agent socket op `revoke_thread_shares` (strictly privilege-reducing, so
    /// archiving or deleting a thread from any client immediately ends its
    /// allowances in Fulcrum).
    pub(crate) fn agent_revoke_thread_shares(&mut self, request: &BTreeMap<String, Value>) -> Result<String, String> {
        let thread = parse_thread_id(request.get("thread"))?;
        self.shares.once.retain(|(t, _, _), _| t != &thread);
        self.shares.allowances.retain(|(t, _), _| t != &thread);
        self.cancel_pending_reads(|p| p.thread == thread, "not_shared", "share was revoked");
        self.agent_input_thread_ended(&thread);
        Ok("{\"reply\":\"ok\"}".to_string())
    }

    /// Renders a window capture (optionally cropped to logical `(x, y, w, h)`)
    /// and returns its JSON object fields (excluding outer `{}` and `"reply"`).
    pub(crate) fn render_window_capture_fields(
        &mut self,
        thread: &str,
        surface: SurfaceId,
    ) -> Result<String, (&'static str, String)> {
        self.render_window_capture_fields_cropped(thread, surface, None)
    }

    pub(crate) fn render_window_capture_fields_cropped(
        &mut self,
        thread: &str,
        surface: SurfaceId,
        crop: Option<(i32, i32, i32, i32)>,
    ) -> Result<String, (&'static str, String)> {
        let logical = self
            .windows
            .iter()
            .find(|w| w.surface == surface && !self.is_agent_window(w.surface))
            .map(|w| self.window_rect(w))
            .ok_or(("not_found", "no such window".to_string()))?;
        if logical.width <= 0 || logical.height <= 0 {
            return Err(("not_visible", "window has no visible area".to_string()));
        }
        if let Some((cx, cy, cw, ch)) = crop
            && (cx < 0
                || cy < 0
                || cw <= 0
                || ch <= 0
                || i64::from(cx) + i64::from(cw) > i64::from(logical.width)
                || i64::from(cy) + i64::from(ch) > i64::from(logical.height))
        {
            return Err((
                "invalid_request",
                format!(
                    "crop ({cx},{cy} {cw}x{ch}) is outside window bounds {}x{}",
                    logical.width, logical.height
                ),
            ));
        }
        let Some((scene, scale_120)) = self.window_capture_scene_cropped(surface, crop) else {
            return Err(("capture_failed", "window cannot be captured right now".to_string()));
        };
        let image = self
            .render_capture(&scene)
            .map_err(|err| ("capture_failed", err.to_string()))?;
        let (png_bytes, width, height) = encode_capture_image(&image).map_err(|err| ("capture_failed", err))?;
        let canonical_id = window_id(surface);
        let (app_id, title) = self
            .xdg
            .get(&surface)
            .map(|xdg| (xdg.toplevel.app_id.clone(), xdg.toplevel.title.clone()))
            .unwrap_or_default();
        self.show_capture_outline(CaptureOutlineTarget::Window(surface));
        self.emit_share_take(thread, "window", Some(&canonical_id));
        if !self.window_is_shown(surface) {
            self.nudge_offscreen_window_once(surface);
        }
        let bytes = png_bytes.len();
        let data_base64 = encode_base64(&png_bytes);
        Ok(format!(
            r#""kind":"window","id":{},"app_id":{},"title":{},"width":{width},"height":{height},"logical_width":{},"logical_height":{},"scale":{scale_120},"mime":{},"bytes":{bytes},"data_base64":{}"#,
            quote(&canonical_id),
            quote(&app_id),
            quote(&title),
            logical.width,
            logical.height,
            quote(PNG_MIME),
            quote(&data_base64),
        ))
    }

    /// Agent socket op `capture_window`: renders one mapped non-Agent window
    /// offscreen (on the visible or a hidden workspace, excluding the Agent's
    /// surface, mark overlay, and ask cards), pre-scaled to at most
    /// [`MAX_IMAGE_EDGE`] (1920px) on its longest edge, as PNG.
    pub(crate) fn agent_capture_window(&mut self, conn_id: u64, request: &BTreeMap<String, Value>) -> String {
        let thread = match parse_thread_id(request.get("thread")) {
            Ok(thread) => thread,
            Err(err) => return error_reply_with_code("invalid_request", &err),
        };
        let token = match parse_optional_token(request.get("token")) {
            Ok(token) => token,
            Err(err) => return error_reply_with_code("invalid_request", &err),
        };
        let id_str = match request.get("id") {
            Some(Value::String(s)) if !s.is_empty() => s.clone(),
            _ => return error_reply_with_code("invalid_request", "id must be a non-empty window ID string"),
        };
        let Some(surface) = parse_window_id(&id_str) else {
            return error_reply_with_code("invalid_request", "invalid window ID");
        };
        if self.locked() {
            return error_reply_with_code("locked", "the desktop is locked");
        }
        let exists = self
            .windows
            .iter()
            .any(|w| w.surface == surface && !self.is_agent_window(w.surface));
        if !exists {
            return error_reply_with_code("not_found", "no such window");
        }
        let window_disp_ws = self.window_display_and_workspace_for_use(surface);
        let target = ShareTarget::Window(surface);
        if !self.shares.is_capture_authorized(
            conn_id,
            &thread,
            &target,
            token.as_deref(),
            window_disp_ws.as_ref().map(|(d, ws)| (d.as_str(), *ws)),
            self.workspace,
        ) {
            return error_reply_with_code("not_shared", "window is not shared with this thread");
        }
        let has_crop = ["crop_x", "crop_y", "crop_w", "crop_h"]
            .iter()
            .any(|k| request.get(*k).is_some_and(|v| !matches!(v, Value::Null)));
        let crop = if has_crop {
            let parse_i32 = |k: &str| -> Result<i32, String> {
                match request.get(k) {
                    Some(Value::Number(n)) => i32::try_from(*n).map_err(|_| format!("{k} out of range")),
                    _ => Err(format!("{k} must be a whole number")),
                }
            };
            match (
                parse_i32("crop_x"),
                parse_i32("crop_y"),
                parse_i32("crop_w"),
                parse_i32("crop_h"),
            ) {
                (Ok(cx), Ok(cy), Ok(cw), Ok(ch)) => Some((cx, cy, cw, ch)),
                (Err(e), _, _, _) | (_, Err(e), _, _) | (_, _, Err(e), _) | (_, _, _, Err(e)) => {
                    return error_reply_with_code("invalid_request", &e);
                }
            }
        } else {
            None
        };
        let fields = match self.render_window_capture_fields_cropped(&thread, surface, crop) {
            Ok(fields) => fields,
            Err((code, msg)) => return error_reply_with_code(code, &msg),
        };
        // Consume single-use capture share only once the capture succeeded;
        // live use shares are never consumed by captures.
        self.shares.consume_capture_once(
            conn_id,
            &thread,
            &target,
            token.as_deref(),
            window_disp_ws.as_ref().map(|(d, ws)| (d.as_str(), *ws)),
            self.workspace,
        );
        format!(r#"{{"reply":"capture",{fields}}}"#)
    }

    /// Agent socket op `capture_display`: renders one connected display
    /// offscreen (excluding the Agent's surface, floating mark overlay, any ask
    /// cards, and any active capture outline), pre-scaled to at most
    /// [`MAX_IMAGE_EDGE`] (1920px) on its longest edge, as PNG.
    pub(crate) fn agent_capture_display(&mut self, conn_id: u64, request: &BTreeMap<String, Value>) -> String {
        let thread = match parse_thread_id(request.get("thread")) {
            Ok(thread) => thread,
            Err(err) => return error_reply_with_code("invalid_request", &err),
        };
        let token = match parse_optional_token(request.get("token")) {
            Ok(token) => token,
            Err(err) => return error_reply_with_code("invalid_request", &err),
        };
        let name = match request.get("name") {
            Some(Value::String(s)) if !s.is_empty() => s.clone(),
            _ => return error_reply_with_code("invalid_request", "name must be a non-empty display name string"),
        };
        if self.locked() {
            return error_reply_with_code("locked", "the desktop is locked");
        }
        let Some((output_number, scale_120)) = self
            .outputs
            .iter()
            .find(|o| o.name == name)
            .map(|o| (o.number, o.scale_120))
        else {
            return error_reply_with_code("not_found", &format!("no output {name:?}"));
        };
        let target = ShareTarget::Display(name.clone());
        if !self
            .shares
            .is_capture_authorized(conn_id, &thread, &target, token.as_deref(), None, self.workspace)
        {
            return error_reply_with_code("not_shared", "display is not shared with this thread");
        }
        let Some(scene) = self.display_capture_scene(output_number) else {
            return error_reply_with_code("capture_failed", "display cannot be captured right now");
        };
        let image = match self.render_capture(&scene) {
            Ok(image) => image,
            Err(err) => return error_reply_with_code("capture_failed", err),
        };
        let (png_bytes, width, height) = match encode_capture_image(&image) {
            Ok(encoded) => encoded,
            Err(err) => return error_reply_with_code("capture_failed", &err),
        };
        self.shares
            .consume_capture_once(conn_id, &thread, &target, token.as_deref(), None, self.workspace);
        self.show_capture_outline(CaptureOutlineTarget::Display(name.clone()));
        self.emit_share_take(&thread, "display", Some(&name));
        let bytes = png_bytes.len();
        let data_base64 = encode_base64(&png_bytes);
        format!(
            r#"{{"reply":"capture","kind":"display","name":{},"width":{width},"height":{height},"scale":{scale_120},"mime":{},"bytes":{bytes},"data_base64":{}}}"#,
            quote(&name),
            quote(PNG_MIME),
            quote(&data_base64),
        )
    }

    fn render_capture(&mut self, scene: &crate::scene::Scene) -> Result<crate::image::Image, &'static str> {
        if let Some(mut backend) = self.backend.take() {
            let gpu = backend.capture_scene_gpu(self, scene);
            self.backend = Some(backend);
            if let Some(image) = gpu {
                return Ok(image);
            }
        }
        if self.scene_has_gpu_content(scene) {
            return Err("GPU capture failed for a hardware-rendered surface");
        }
        Ok(self.draw_scene(scene))
    }

    /// Agent socket op `read_clipboard`. Returns `Some(reply)` immediately when
    /// refused, empty, or errored; returns `None` while reading asynchronously
    /// from the Wayland selection source.
    pub(crate) fn agent_read_clipboard(&mut self, conn_id: u64, request: &BTreeMap<String, Value>) -> Option<String> {
        let thread = match parse_thread_id(request.get("thread")) {
            Ok(thread) => thread,
            Err(err) => return Some(error_reply_with_code("invalid_request", &err)),
        };
        let token = match parse_optional_token(request.get("token")) {
            Ok(token) => token,
            Err(err) => return Some(error_reply_with_code("invalid_request", &err)),
        };
        let source = match parse_clipboard_source(request.get("source")) {
            Ok(source) => source,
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
        if self.shares.pending_reads.len() >= MAX_PENDING_READS {
            return Some(error_reply_with_code("busy", "too many pending clipboard reads"));
        }
        if source == ClipboardSource::Person
            && !self
                .shares
                .is_authorized(conn_id, &thread, &ShareTarget::Clipboard, token.as_deref())
        {
            return Some(error_reply_with_code(
                "not_shared",
                "clipboard is not shared with this thread",
            ));
        }
        let source_id = match source {
            ClipboardSource::Person => self.data.selection,
            ClipboardSource::Agent => self.agent_input.threads.get(&thread).and_then(|t| t.clipboard),
        };
        let deadline = Instant::now() + SHARE_READ_TIMEOUT;
        match self.start_clipboard_pipe(source_id, deadline) {
            Ok(Some((read_id, pipe))) => {
                if source == ClipboardSource::Person {
                    self.shares
                        .authorize(conn_id, &thread, &ShareTarget::Clipboard, token.as_deref());
                    self.emit_share_take(&thread, "clipboard", None);
                }
                self.shares.pending_reads.insert(
                    read_id,
                    PendingShareRead {
                        conn_id,
                        thread,
                        target: ShareTarget::Clipboard,
                        source,
                        deadline,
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
                if source == ClipboardSource::Person {
                    self.shares
                        .authorize(conn_id, &thread, &ShareTarget::Clipboard, token.as_deref());
                }
                if include_selection {
                    self.start_selection_stage(conn_id, thread, source, deadline, Some(ClipboardPayload::Empty))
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
        let token = match parse_optional_token(request.get("token")) {
            Ok(token) => token,
            Err(err) => return Some(error_reply_with_code("invalid_request", &err)),
        };
        let source = match parse_clipboard_source(request.get("source")) {
            Ok(source) => source,
            Err(err) => return Some(error_reply_with_code("invalid_request", &err)),
        };
        if self.locked() {
            return Some(error_reply_with_code("locked", "the desktop is locked"));
        }
        if self.shares.pending_reads.len() >= MAX_PENDING_READS {
            return Some(error_reply_with_code("busy", "too many pending selection reads"));
        }
        if source == ClipboardSource::Person
            && !self
                .shares
                .is_authorized(conn_id, &thread, &ShareTarget::Clipboard, token.as_deref())
        {
            return Some(error_reply_with_code(
                "not_shared",
                "primary selection is not shared with this thread",
            ));
        }
        let primary_id = match source {
            ClipboardSource::Person => self.primary.selection,
            ClipboardSource::Agent => self.agent_input.threads.get(&thread).and_then(|t| t.primary),
        };
        let deadline = Instant::now() + SHARE_READ_TIMEOUT;
        match self.start_primary_selection_pipe(primary_id, deadline) {
            Ok(Some((read_id, pipe))) => {
                if source == ClipboardSource::Person {
                    self.shares
                        .authorize(conn_id, &thread, &ShareTarget::Clipboard, token.as_deref());
                    self.emit_share_take(&thread, "selection", None);
                }
                self.shares.pending_reads.insert(
                    read_id,
                    PendingShareRead {
                        conn_id,
                        thread,
                        target: ShareTarget::Clipboard,
                        source,
                        deadline,
                        phase: ReadPhase::Selection { clipboard: None, pipe },
                    },
                );
                None
            }
            Ok(None) => {
                if source == ClipboardSource::Person {
                    self.shares
                        .authorize(conn_id, &thread, &ShareTarget::Clipboard, token.as_deref());
                }
                Some(format_selection_reply(&SelectionPayload::Empty))
            }
            Err(err) => Some(error_reply_with_code("read_failed", &err)),
        }
    }

    fn start_selection_stage(
        &mut self,
        conn_id: u64,
        thread: String,
        source: ClipboardSource,
        deadline: Instant,
        clipboard: Option<ClipboardPayload>,
    ) -> Option<String> {
        if Instant::now() >= deadline {
            return match clipboard {
                Some(clip) => Some(format_clipboard_reply(&clip, Some(&SelectionPayload::Empty))),
                None => Some(error_reply_with_code(
                    "timeout",
                    "primary selection source did not respond in time",
                )),
            };
        }
        let primary_id = match source {
            ClipboardSource::Person => self.primary.selection,
            ClipboardSource::Agent => self.agent_input.threads.get(&thread).and_then(|t| t.primary),
        };
        match self.start_primary_selection_pipe(primary_id, deadline) {
            Ok(Some((read_id, pipe))) => {
                if source == ClipboardSource::Person {
                    self.emit_share_take(&thread, "selection", None);
                }
                self.shares.pending_reads.insert(
                    read_id,
                    PendingShareRead {
                        conn_id,
                        thread,
                        target: ShareTarget::Clipboard,
                        source,
                        deadline,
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

    fn start_clipboard_pipe(
        &mut self,
        source_id: Option<crate::data_device::SourceId>,
        deadline: Instant,
    ) -> Result<Option<(u64, PipeRead)>, String> {
        let Some(source) = source_id.and_then(|id| self.data.sources.get(&id)) else {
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
        let timer = self.event_loop.set_timer(deadline, TimerKey::AgentShareRead(read_id));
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

    fn start_primary_selection_pipe(
        &mut self,
        primary_id: Option<crate::primary_selection::PrimarySourceId>,
        deadline: Instant,
    ) -> Result<Option<(u64, PipeRead)>, String> {
        let Some(source) = primary_id.and_then(|id| self.primary.sources.get(&id)) else {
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
        let timer = self.event_loop.set_timer(deadline, TimerKey::AgentShareRead(read_id));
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
                CLIPBOARD_IMAGE_RAW_CAP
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
                                break Err("clipboard image exceeds the 16 MiB raw input cap".to_string());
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
        let thread = pending.thread;
        let source = pending.source;
        let deadline = pending.deadline;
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
                    decode_and_bound_png(&pipe.bytes).map(|png_bytes| {
                        let bytes = png_bytes.len();
                        let data_base64 = encode_base64(&png_bytes);
                        ClipboardPayload::Image {
                            mime: pipe.mime,
                            data_base64,
                            bytes,
                        }
                    })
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
                        if let Some(reply) = self.start_selection_stage(conn_id, thread, source, deadline, Some(clip)) {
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
            _ => {
                return Err(
                    "kind must be \"clipboard\", \"window\", \"display\", \"use_window\", or \"use_display\"".into(),
                );
            }
        };
        match kind {
            "clipboard" => {
                if target.is_some_and(|v| !matches!(v, Value::Null)) {
                    return Err("clipboard share takes no target".into());
                }
                Ok(ShareTarget::Clipboard)
            }
            "window" | "use_window" => {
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
                if kind == "use_window" {
                    Ok(ShareTarget::UseWindow(surface))
                } else {
                    Ok(ShareTarget::Window(surface))
                }
            }
            "display" | "use_display" => {
                let Some(Value::String(name)) = target else {
                    return Err("display share requires a display name target".into());
                };
                if name.is_empty() {
                    return Err("display share requires a non-empty display name".into());
                }
                if require_live && !self.outputs.iter().any(|o| o.name == *name) {
                    return Err(format!("no output {name:?}"));
                }
                if kind == "use_display" {
                    Ok(ShareTarget::UseDisplay(name.clone()))
                } else {
                    Ok(ShareTarget::Display(name.clone()))
                }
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

pub(crate) fn parse_thread_id(val: Option<&Value>) -> Result<String, String> {
    match val {
        Some(Value::String(s)) if !s.is_empty() && s.len() <= MAX_THREAD_ID_BYTES => Ok(s.clone()),
        _ => Err("thread must be a non-empty string".into()),
    }
}

fn parse_optional_token(val: Option<&Value>) -> Result<Option<String>, String> {
    match val {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if !s.is_empty() && s.len() <= MAX_SHARE_TOKEN_BYTES => Ok(Some(s.clone())),
        _ => Err("token must be a non-empty string".into()),
    }
}

fn parse_share_scope(val: Option<&Value>) -> Result<ShareScope, String> {
    match val {
        Some(Value::String(s)) if s == "once" => Ok(ShareScope::Once),
        Some(Value::String(s)) if s == "allowance" => Ok(ShareScope::Allowance),
        _ => Err("scope must be \"once\" or \"allowance\"".into()),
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

/// Decodes and validates PNG clipboard bytes with bounded memory/dimensions,
/// verifies the trailing `IEND` chunk, downscales any image whose longest edge
/// exceeds [`MAX_IMAGE_EDGE`] (1920px), and verifies the final PNG fits within
/// [`CLIPBOARD_IMAGE_CAP`] (4 MiB). Supports RGB/RGBA, indexed palette, and
/// Grayscale/GrayscaleAlpha PNGs.
fn decode_and_bound_png(bytes: &[u8]) -> Result<Vec<u8>, String> {
    if !bytes.starts_with(&PNG_MAGIC) {
        return Err("clipboard image is not valid PNG data".to_string());
    }
    let mut decoder = png::Decoder::new_with_limits(
        Cursor::new(bytes),
        png::Limits {
            bytes: MAX_IMAGE_DECODE_BYTES,
        },
    );
    decoder.set_transformations(
        png::Transformations::EXPAND | png::Transformations::STRIP_16 | png::Transformations::ALPHA,
    );
    let mut reader = decoder
        .read_info()
        .map_err(|err| format!("clipboard image is not valid PNG data: {err}"))?;
    let info = reader.info();
    let (width, height) = (info.width, info.height);
    if width == 0 || height == 0 {
        return Err("clipboard PNG has zero dimensions".to_string());
    }
    if width > MAX_IMAGE_DECODE_DIM
        || height > MAX_IMAGE_DECODE_DIM
        || u64::from(width) * u64::from(height) > MAX_IMAGE_DECODE_PIXELS
    {
        return Err(format!(
            "clipboard PNG dimensions {width}x{height} exceed decode limits"
        ));
    }
    let rgba_bytes = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| "clipboard PNG size overflow".to_string())?;
    if rgba_bytes > MAX_IMAGE_DECODE_BYTES as u64 {
        return Err("clipboard PNG RGBA buffer exceeds limit".to_string());
    }
    let buf_size = reader
        .output_buffer_size()
        .ok_or_else(|| "clipboard PNG buffer size overflow".to_string())?;
    if buf_size > MAX_IMAGE_DECODE_BYTES {
        return Err("clipboard PNG decoded buffer exceeds limit".to_string());
    }
    let mut decoded = vec![0u8; buf_size];
    let frame = reader
        .next_frame(&mut decoded)
        .map_err(|err| format!("clipboard PNG frame decode failed: {err}"))?;
    if frame.width != width || frame.height != height {
        return Err(format!(
            "clipboard PNG frame dimensions {}x{} do not match header {width}x{height}",
            frame.width, frame.height
        ));
    }
    if frame.bit_depth != png::BitDepth::Eight {
        return Err("clipboard PNG could not be normalized to 8-bit channels".to_string());
    }
    // Validate trailing chunks including `IEND` so truncated tails are rejected.
    reader
        .finish()
        .map_err(|err| format!("clipboard PNG is truncated or malformed: {err}"))?;

    let pixel_count = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| "clipboard PNG size overflow".to_string())?;
    let expected = match frame.color_type {
        png::ColorType::Rgba => pixel_count
            .checked_mul(4)
            .ok_or_else(|| "clipboard PNG size overflow".to_string())?,
        png::ColorType::GrayscaleAlpha => pixel_count
            .checked_mul(2)
            .ok_or_else(|| "clipboard PNG size overflow".to_string())?,
        _ => return Err("clipboard PNG could not be normalized to RGBA8".to_string()),
    };
    if frame.buffer_size() < expected {
        return Err("clipboard PNG frame is truncated".to_string());
    }

    let longest = width.max(height);
    if longest <= MAX_IMAGE_EDGE && bytes.len() <= CLIPBOARD_IMAGE_CAP {
        return Ok(bytes.to_vec());
    }

    let rgba = match frame.color_type {
        png::ColorType::Rgba => {
            decoded.truncate(expected);
            decoded
        }
        png::ColorType::GrayscaleAlpha => {
            let mut expanded = Vec::with_capacity(pixel_count * 4);
            for &[g, a] in decoded[..expected].as_chunks::<2>().0 {
                expanded.extend_from_slice(&[g, g, g, a]);
            }
            expanded
        }
        _ => unreachable!(),
    };

    let (dst_w, dst_h, out_rgba) = if longest > MAX_IMAGE_EDGE {
        let (nw, nh) = scaled_dimensions(width, height, MAX_IMAGE_EDGE);
        let scaled = downscale_rgba_bilinear(&rgba, width, height, nw, nh);
        (nw, nh, scaled)
    } else {
        (width, height, rgba)
    };

    let encoded = encode_rgba_png(&out_rgba, dst_w, dst_h)?;
    if encoded.len() > CLIPBOARD_IMAGE_CAP {
        return Err("clipboard image exceeds the 4 MiB cap after downscaling".to_string());
    }
    Ok(encoded)
}

fn scaled_dimensions(width: u32, height: u32, max_edge: u32) -> (u32, u32) {
    if width >= height {
        let new_h = ((u64::from(height) * u64::from(max_edge) + u64::from(width) / 2) / u64::from(width)).max(1) as u32;
        (max_edge, new_h.min(max_edge))
    } else {
        let new_w =
            ((u64::from(width) * u64::from(max_edge) + u64::from(height) / 2) / u64::from(height)).max(1) as u32;
        (new_w.min(max_edge), max_edge)
    }
}

fn downscale_rgba_bilinear(src: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<u8> {
    let sw = src_w as usize;
    let sh = src_h as usize;
    let dw = dst_w as usize;
    let dh = dst_h as usize;
    let mut dst = vec![0u8; dw * dh * 4];
    let scale_x = src_w as f64 / dst_w as f64;
    let scale_y = src_h as f64 / dst_h as f64;
    for y in 0..dh {
        let sy = ((y as f64 + 0.5) * scale_y - 0.5).clamp(0.0, (sh - 1) as f64);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(sh - 1);
        let fy = sy - y0 as f64;
        for x in 0..dw {
            let sx = ((x as f64 + 0.5) * scale_x - 0.5).clamp(0.0, (sw - 1) as f64);
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(sw - 1);
            let fx = sx - x0 as f64;
            let i00 = (y0 * sw + x0) * 4;
            let i10 = (y0 * sw + x1) * 4;
            let i01 = (y1 * sw + x0) * 4;
            let i11 = (y1 * sw + x1) * 4;
            let out_i = (y * dw + x) * 4;
            for c in 0..4 {
                let top = f64::from(src[i00 + c]) * (1.0 - fx) + f64::from(src[i10 + c]) * fx;
                let bot = f64::from(src[i01 + c]) * (1.0 - fx) + f64::from(src[i11 + c]) * fx;
                dst[out_i + c] = (top * (1.0 - fy) + bot * fy).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    dst
}

/// Converts a premultiplied ARGB8888 compositor [`Image`](crate::image::Image)
/// to straight RGBA8, downscales proportionally when its longest edge exceeds
/// [`MAX_IMAGE_EDGE`] (1920px), and encodes it as PNG within
/// [`CAPTURE_IMAGE_CAP`].
fn encode_capture_image(image: &crate::image::Image) -> Result<(Vec<u8>, u32, u32), String> {
    if image.width <= 0 || image.height <= 0 {
        return Err("capture image has zero dimensions".to_string());
    }
    let src_w = image.width as u32;
    let src_h = image.height as u32;
    let mut rgba = Vec::with_capacity(image.pixels.len() * 4);
    for &px in &image.pixels {
        let a = ((px >> 24) & 0xff) as u8;
        let r = ((px >> 16) & 0xff) as u8;
        let g = ((px >> 8) & 0xff) as u8;
        let b = (px & 0xff) as u8;
        if a == 255 {
            rgba.extend_from_slice(&[r, g, b, 255]);
        } else if a == 0 {
            rgba.extend_from_slice(&[0, 0, 0, 0]);
        } else {
            let unpremul = |c: u8| ((u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8;
            rgba.extend_from_slice(&[unpremul(r), unpremul(g), unpremul(b), a]);
        }
    }
    let longest = src_w.max(src_h);
    let (dst_w, dst_h, out_rgba) = if longest > MAX_IMAGE_EDGE {
        let (nw, nh) = scaled_dimensions(src_w, src_h, MAX_IMAGE_EDGE);
        let scaled = downscale_rgba_bilinear(&rgba, src_w, src_h, nw, nh);
        (nw, nh, scaled)
    } else {
        (src_w, src_h, rgba)
    };
    let mut encoded = encode_rgba_png_with(&out_rgba, dst_w, dst_h, png::Compression::Fast)?;
    if encoded.len() > CAPTURE_IMAGE_CAP {
        encoded = encode_rgba_png_with(&out_rgba, dst_w, dst_h, png::Compression::Balanced)?;
    }
    if encoded.len() > CAPTURE_IMAGE_CAP {
        return Err("capture PNG exceeds size limit".to_string());
    }
    Ok((encoded, dst_w, dst_h))
}

fn encode_rgba_png(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    encode_rgba_png_with(rgba, width, height, png::Compression::Fast)
}

fn encode_rgba_png_with(
    rgba: &[u8],
    width: u32,
    height: u32,
    compression: png::Compression,
) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(compression);
        let mut writer = encoder
            .write_header()
            .map_err(|err| format!("failed to encode PNG header: {err}"))?;
        writer
            .write_image_data(rgba)
            .map_err(|err| format!("failed to encode PNG data: {err}"))?;
    }
    Ok(out)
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
    fn share_once_is_consumed_while_allowance_persists_and_respects_consumer() {
        let mut shares = Shares::default();
        assert!(!shares.authorize(1, "t-1", &ShareTarget::Clipboard, None));

        let grant = ShareGrant {
            conn_id: 1,
            workspace: 1,
        };
        shares.once.insert(("t-1".into(), ShareTarget::Clipboard, None), grant);
        // Wrong consumer connection cannot consume or authorize another peer's grant.
        assert!(!shares.is_authorized(2, "t-1", &ShareTarget::Clipboard, None));
        assert!(!shares.authorize(2, "t-1", &ShareTarget::Clipboard, None));
        assert!(shares.authorize(1, "t-1", &ShareTarget::Clipboard, None));
        assert!(!shares.authorize(1, "t-1", &ShareTarget::Clipboard, None));

        // Token-bound one-shot grants cannot be consumed without the matching token.
        shares
            .once
            .insert(("t-1".into(), ShareTarget::Clipboard, Some("req-a".into())), grant);
        shares
            .once
            .insert(("t-1".into(), ShareTarget::Clipboard, Some("req-b".into())), grant);
        assert!(!shares.authorize(1, "t-1", &ShareTarget::Clipboard, None));
        assert!(!shares.authorize(1, "t-1", &ShareTarget::Clipboard, Some("req-wrong")));
        assert!(shares.authorize(1, "t-1", &ShareTarget::Clipboard, Some("req-a")));
        assert!(!shares.authorize(1, "t-1", &ShareTarget::Clipboard, Some("req-a")));
        assert!(shares.authorize(1, "t-1", &ShareTarget::Clipboard, Some("req-b")));

        shares.allowances.insert(("t-1".into(), ShareTarget::Clipboard), grant);
        assert!(!shares.authorize(2, "t-1", &ShareTarget::Clipboard, None));
        assert!(shares.authorize(1, "t-1", &ShareTarget::Clipboard, None));
        assert!(shares.authorize(1, "t-1", &ShareTarget::Clipboard, Some("any-tok")));
        assert!(!shares.authorize(1, "t-2", &ShareTarget::Clipboard, None));
    }

    #[test]
    fn use_display_share_is_pinned_to_granted_workspace() {
        let mut shares = Shares::default();
        let surf_w1: SurfaceId = 10;
        let surf_w2: SurfaceId = 20;
        shares.allowances.insert(
            ("t-1".into(), ShareTarget::UseDisplay("DP-1".into())),
            ShareGrant {
                conn_id: 1,
                workspace: 1,
            },
        );
        // Same display + granted workspace 1 is authorized for use and capture.
        assert_eq!(
            shares.authorize_use(1, "t-1", surf_w1, Some(("DP-1", 1))),
            UseAuthorization::Display("DP-1".into())
        );
        assert!(shares.is_capture_authorized(1, "t-1", &ShareTarget::Window(surf_w1), None, Some(("DP-1", 1)), 2));
        // Same display on another workspace (workspace 2) is denied for use and window/display capture.
        assert_eq!(
            shares.authorize_use(1, "t-1", surf_w2, Some(("DP-1", 2))),
            UseAuthorization::Denied
        );
        assert!(!shares.is_capture_authorized(1, "t-1", &ShareTarget::Window(surf_w2), None, Some(("DP-1", 2)), 2));
        assert!(!shares.is_capture_authorized(1, "t-1", &ShareTarget::Display("DP-1".into()), None, None, 2));
        assert!(shares.is_capture_authorized(1, "t-1", &ShareTarget::Display("DP-1".into()), None, None, 1));
        // A window off every display (None) is never authorized under use_display.
        assert_eq!(shares.authorize_use(1, "t-1", surf_w1, None), UseAuthorization::Denied);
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

    #[test]
    fn decode_and_bound_png_rejects_corrupt_and_downscales_oversized() {
        // Truncated/corrupt PNG with valid magic must be rejected.
        let fake = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";
        assert!(decode_and_bound_png(fake).is_err());

        // Small valid PNG passes unchanged.
        let small_rgba = vec![255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255];
        let small = encode_rgba_png(&small_rgba, 2, 2).unwrap();
        let kept = decode_and_bound_png(&small).unwrap();
        assert_eq!(kept, small);

        // Complete image data with a truncated IEND tail must be rejected.
        let truncated_tail = &small[..small.len() - 4];
        assert!(
            decode_and_bound_png(truncated_tail).is_err(),
            "PNG with truncated IEND tail must be rejected"
        );

        // Valid grayscale PNG (small and oversized > 1920px) must succeed.
        let mut gray_small = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut gray_small, 2, 2);
            enc.set_color(png::ColorType::Grayscale);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header()
                .unwrap()
                .write_image_data(&[10, 80, 160, 240])
                .unwrap();
        }
        assert_eq!(decode_and_bound_png(&gray_small).unwrap(), gray_small);

        let mut gray_big = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut gray_big, 2400, 1200);
            enc.set_color(png::ColorType::Grayscale);
            enc.set_depth(png::BitDepth::Eight);
            enc.set_compression(png::Compression::Fast);
            enc.write_header()
                .unwrap()
                .write_image_data(&vec![128u8; 2400 * 1200])
                .unwrap();
        }
        let gray_bounded = decode_and_bound_png(&gray_big).unwrap();
        let gray_reader = png::Decoder::new(Cursor::new(&gray_bounded)).read_info().unwrap();
        assert_eq!(gray_reader.info().width, 1920);
        assert_eq!(gray_reader.info().height, 960);

        // Oversized 2400x1200 PNG is downscaled proportionally to 1920x960.
        let big_w = 2400u32;
        let big_h = 1200u32;
        let big_rgba = vec![0x40u8; (big_w * big_h * 4) as usize];
        let big_png = encode_rgba_png(&big_rgba, big_w, big_h).unwrap();
        let bounded = decode_and_bound_png(&big_png).unwrap();
        let decoder = png::Decoder::new(Cursor::new(&bounded));
        let reader = decoder.read_info().unwrap();
        assert_eq!(reader.info().width, 1920);
        assert_eq!(reader.info().height, 960);
    }
}
