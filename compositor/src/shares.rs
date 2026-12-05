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
    time::{Duration, Instant},
};

use crate::{
    State,
    control::{parse_window_id, window_id},
    event_loop::{TimerId, TimerKey},
    json::{Value, quote},
    log,
    surface::SurfaceId,
};

/// How long after a real human press on the Agent's surface Fulcrum accepts
/// one Share grant from the shell. Each grant consumes the input token.
pub const HUMAN_INPUT_WINDOW: Duration = Duration::from_secs(5);
/// Duration of the brief accent outline drawn around a captured window or
/// display on every take (ADR 0044).
pub const CAPTURE_OUTLINE_DURATION: Duration = Duration::from_millis(1500);
/// Maximum length of a thread identifier accepted on the share ops.
const MAX_THREAD_ID_BYTES: usize = 128;
/// Maximum length of an optional single-use share token.
const MAX_SHARE_TOKEN_BYTES: usize = 128;

/// Origin of a pointer or keyboard event entering the seat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputSource {
    /// Physical human input device (libinput / nested host window).
    Human,
    /// Synthetic input injected by an Agent pointer or keyboard.
    Agent,
    /// Input from a source that is not a physical device. Nothing makes it
    /// yet: Fulcrum serves no virtual keyboard or pointer protocol. It is
    /// here so the seat already refuses such input wherever only the person's
    /// own hand may act, as on an ask.
    Virtual,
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
    /// The thread opened the window, and uses it with no share.
    Owned,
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
    session_id: u64,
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
    /// Monotonic generation identifying the currently connected Agent (Lever)
    /// over `--agent-wayland-socket`.
    pub(crate) agent_session: u64,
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

    /// Allocation-free order-independent fingerprint of share/allowance/YOLO
    /// state for skipping no-op capture reconciliation passes.
    pub(crate) fn state_fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.yolo_mode.hash(&mut h);
        self.agent_session.hash(&mut h);
        self.once.len().hash(&mut h);
        self.allowances.len().hash(&mut h);
        let mut once_xor = 0u64;
        for (k, v) in &self.once {
            let mut eh = std::collections::hash_map::DefaultHasher::new();
            k.hash(&mut eh);
            v.session_id.hash(&mut eh);
            v.workspace.hash(&mut eh);
            once_xor ^= eh.finish();
        }
        once_xor.hash(&mut h);
        let mut allow_xor = 0u64;
        for (k, v) in &self.allowances {
            let mut eh = std::collections::hash_map::DefaultHasher::new();
            k.hash(&mut eh);
            v.session_id.hash(&mut eh);
            v.workspace.hash(&mut eh);
            allow_xor ^= eh.finish();
        }
        allow_xor.hash(&mut h);
        h.finish()
    }

    pub(crate) fn has_recent_human_input(&self, now: Instant) -> bool {
        self.last_human_input
            .is_some_and(|at| now.saturating_duration_since(at) <= HUMAN_INPUT_WINDOW)
    }

    pub(crate) fn is_authorized_clipboard(&self, session_id: u64, thread: &str, token: Option<&str>) -> bool {
        self.is_authorized(session_id, thread, &ShareTarget::Clipboard, token)
    }

    pub(crate) fn authorize_clipboard(&mut self, session_id: u64, thread: &str, token: Option<&str>) -> bool {
        self.authorize(session_id, thread, &ShareTarget::Clipboard, token)
    }

    fn is_authorized(&self, session_id: u64, thread: &str, target: &ShareTarget, token: Option<&str>) -> bool {
        if self.yolo_mode {
            return true;
        }
        let allow_key = (thread.to_string(), target.clone());
        if self
            .allowances
            .get(&allow_key)
            .is_some_and(|bound| bound.session_id == session_id)
        {
            return true;
        }
        let once_key = (thread.to_string(), target.clone(), token.map(str::to_string));
        self.once
            .get(&once_key)
            .is_some_and(|bound| bound.session_id == session_id)
    }

    fn authorize(&mut self, session_id: u64, thread: &str, target: &ShareTarget, token: Option<&str>) -> bool {
        if self.yolo_mode {
            return true;
        }
        let allow_key = (thread.to_string(), target.clone());
        if self
            .allowances
            .get(&allow_key)
            .is_some_and(|bound| bound.session_id == session_id)
        {
            return true;
        }
        let once_key = (thread.to_string(), target.clone(), token.map(str::to_string));
        if self
            .once
            .get(&once_key)
            .is_some_and(|bound| bound.session_id == session_id)
        {
            self.once.remove(&once_key);
            return true;
        }
        false
    }

    fn has_live_use_window(&self, session_id: u64, thread: &str, surface: SurfaceId) -> bool {
        let target = ShareTarget::UseWindow(surface);
        let allow_key = (thread.to_string(), target.clone());
        if self
            .allowances
            .get(&allow_key)
            .is_some_and(|bound| bound.session_id == session_id)
        {
            return true;
        }
        self.once
            .iter()
            .any(|((t, k, _), bound)| bound.session_id == session_id && t == thread && k == &target)
    }

    fn has_live_use_display(&self, session_id: u64, thread: &str, display: &str, workspace: u32) -> bool {
        let allow_key = (thread.to_string(), ShareTarget::UseDisplay(display.to_string()));
        if self
            .allowances
            .get(&allow_key)
            .is_some_and(|bound| bound.session_id == session_id && bound.workspace == workspace)
        {
            return true;
        }
        self.once.iter().any(|((t, k, _), bound)| {
            bound.session_id == session_id
                && bound.workspace == workspace
                && t == thread
                && matches!(k, ShareTarget::UseDisplay(name) if name == display)
        })
    }

    /// Checks whether `thread` may capture `target` (window or display) on a
    /// thread's Wayland socket (ADR 0047). Accepts YOLO mode, a live capture
    /// Allowance or any matching one-shot capture Share, or a live use Share
    /// for the same window or its display (on the workspace where `use_display`
    /// was granted).
    pub(crate) fn is_capture_authorized_wayland(
        &self,
        thread: &str,
        target: &ShareTarget,
        window_display_and_workspace: Option<(&str, u32)>,
        current_workspace: u32,
    ) -> bool {
        let session_id = self.agent_session;
        if self.yolo_mode {
            return true;
        }
        let allow_key = (thread.to_string(), target.clone());
        if self
            .allowances
            .get(&allow_key)
            .is_some_and(|bound| bound.session_id == session_id)
        {
            return true;
        }
        if self
            .once
            .iter()
            .any(|((t, k, _), bound)| bound.session_id == session_id && t == thread && k == target)
        {
            return true;
        }
        match target {
            ShareTarget::Window(surface) => {
                if self.has_live_use_window(session_id, thread, *surface) {
                    return true;
                }
                if let Some((display, workspace)) = window_display_and_workspace
                    && self.has_live_use_display(session_id, thread, display, workspace)
                {
                    return true;
                }
                false
            }
            ShareTarget::Display(name) => self.has_live_use_display(session_id, thread, name, current_workspace),
            _ => false,
        }
    }

    /// Whether `thread` may see the window `surface` under a share that is
    /// not used up by a take: YOLO mode, a window allowance, or a live use
    /// share for the window or its display.
    pub(crate) fn has_standing_window_share(
        &self,
        thread: &str,
        surface: SurfaceId,
        window_display_and_workspace: Option<(&str, u32)>,
    ) -> bool {
        let session_id = self.agent_session;
        self.yolo_mode
            || self
                .allowances
                .get(&(thread.to_string(), ShareTarget::Window(surface)))
                .is_some_and(|bound| bound.session_id == session_id)
            || self.has_live_use_window(session_id, thread, surface)
            || window_display_and_workspace
                .is_some_and(|(display, workspace)| self.has_live_use_display(session_id, thread, display, workspace))
    }

    /// Consumes one matching one-shot capture share when that was what
    /// authorized a Wayland capture. Allowances, YOLO mode, and live use
    /// shares are never consumed by captures.
    pub(crate) fn consume_capture_once_wayland(
        &mut self,
        thread: &str,
        target: &ShareTarget,
        window_display_and_workspace: Option<(&str, u32)>,
        current_workspace: u32,
    ) {
        let session_id = self.agent_session;
        if self.yolo_mode {
            return;
        }
        let allow_key = (thread.to_string(), target.clone());
        if self
            .allowances
            .get(&allow_key)
            .is_some_and(|bound| bound.session_id == session_id)
        {
            return;
        }
        match target {
            ShareTarget::Window(surface) => {
                if self.has_live_use_window(session_id, thread, *surface) {
                    return;
                }
                if let Some((display, workspace)) = window_display_and_workspace
                    && self.has_live_use_display(session_id, thread, display, workspace)
                {
                    return;
                }
            }
            ShareTarget::Display(name) if self.has_live_use_display(session_id, thread, name, current_workspace) => {
                return;
            }
            _ => {}
        }
        // Prefer an untokened once grant if present; otherwise consume the
        // lexicographically smallest matching token for deterministic behavior.
        let key_to_remove = if self
            .once
            .get(&(thread.to_string(), target.clone(), None))
            .is_some_and(|b| b.session_id == session_id)
        {
            Some((thread.to_string(), target.clone(), None))
        } else {
            self.once
                .iter()
                .filter(|((t, k, _), b)| b.session_id == session_id && t == thread && k == target)
                .map(|(k, _)| k.clone())
                .min()
        };
        if let Some(key) = key_to_remove {
            self.once.remove(&key);
        }
    }

    /// Checks whether `thread` may send Agent input to `surface` on
    /// `(window_display, window_workspace)`. Read-only capture shares
    /// (`Window` / `Display`) never satisfy use, and `UseDisplay` shares only
    /// cover the workspace that was showing when granted.
    pub(crate) fn authorize_use(
        &self,
        thread: &str,
        surface: SurfaceId,
        window_display_and_workspace: Option<(&str, u32)>,
    ) -> UseAuthorization {
        let session_id = self.agent_session;
        if self.yolo_mode {
            return UseAuthorization::Yolo;
        }
        if self.has_live_use_window(session_id, thread, surface) {
            return UseAuthorization::Window;
        }
        if let Some((display, workspace)) = window_display_and_workspace
            && self.has_live_use_display(session_id, thread, display, workspace)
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

    /// Whether the Agent's surface is mapped and visible on the current workspace.
    pub(crate) fn is_agent_surface_visible(&self) -> bool {
        let Some(agent) = self.agent_surface() else {
            return false;
        };
        if self.windows.iter().any(|w| w.surface == agent) {
            return self.window_is_shown(agent);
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
        self.ask_track_agent_surface();
    }

    /// The display name and workspace of `surface` for `use_display` checks.
    /// Unlike `output_of_window`, this never falls back to the first output when
    /// a window sits completely off every display.
    pub(crate) fn window_display_and_workspace_for_use(&self, surface: SurfaceId) -> Option<(String, u32)> {
        let window = self.windows.iter().find(|w| w.surface == surface)?;
        // A window in an Agent's workspace is on a display only while the
        // person looks at it there.
        if crate::agent_workspaces::is_agent_workspace(window.workspace) {
            let number = self.display_of_window(surface)?;
            let output = self.outputs.iter().find(|o| o.number == number)?;
            return Some((output.name.clone(), window.workspace));
        }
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

    /// Authorizes Agent use of `surface` for `thread`.
    pub(crate) fn authorize_window_use(&self, thread: &str, surface: SurfaceId) -> UseAuthorization {
        if self.thread_owns_window(thread, surface) {
            return UseAuthorization::Owned;
        }
        let disp_ws = self.window_display_and_workspace_for_use(surface);
        self.shares
            .authorize_use(thread, surface, disp_ws.as_ref().map(|(d, ws)| (d.as_str(), *ws)))
    }

    /// Returns the active Agent session ID when Lever is connected over
    /// `--agent-wayland-socket`.
    pub(crate) fn active_agent_session_id(&self) -> Option<u64> {
        self.has_lever_wayland_client().then_some(self.shares.agent_session)
    }

    /// Ends any window-pinned shares/allowances when that window unmaps or closes.
    pub(crate) fn shares_window_closed(&mut self, surface: SurfaceId, was_shown: bool) {
        let target = ShareTarget::Window(surface);
        let use_target = ShareTarget::UseWindow(surface);
        self.shares.once.retain(|(_, t, _), _| *t != target && *t != use_target);
        self.shares
            .allowances
            .retain(|(_, t), _| *t != target && *t != use_target);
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
        self.clear_capture_outlines(|o| matches!(&o.target, CaptureOutlineTarget::Display(n) if n == name));
        self.agent_input_display_removed();
    }

    /// Clears human-input verification and cancels Agent input waits on lock.
    pub(crate) fn shares_on_lock(&mut self) {
        self.shares.clear_human_input();
        self.clear_capture_outlines(|_| true);
        self.agent_input_on_lock();
    }

    fn outline_target_is_visible(&self, target: &CaptureOutlineTarget) -> bool {
        match target {
            CaptureOutlineTarget::Display(_) => true,
            CaptureOutlineTarget::Window(surface) => self.window_is_shown(*surface),
        }
    }

    pub(crate) fn show_capture_outline(&mut self, target: CaptureOutlineTarget) {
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

    /// Clears any transient single-capture outline on `target` when a standing
    /// stream outline takes over, so ending the stream removes the outline at once.
    pub(crate) fn clear_transient_capture_outline(&mut self, target: &CaptureOutlineTarget) {
        self.clear_capture_outlines(|o| o.target == *target);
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

    /// Returns whether a capture outline is currently active (for tests),
    /// either from a recent single capture or from a live capture stream.
    #[doc(hidden)]
    pub fn has_active_capture_outline(&self) -> bool {
        !self.shares.capture_outlines.is_empty() || self.has_open_capture_stream()
    }

    /// Clears shares and allowances when Lever's Wayland manager connection
    /// ends or is replaced.
    pub(crate) fn shares_lever_wayland_disconnected(&mut self) {
        if self.has_lever_wayland_client() {
            return;
        }
        self.shares.once.clear();
        self.shares.allowances.clear();
        self.shares.agent_session = self.shares.agent_session.wrapping_add(1);
        // A root allowance ends when Lever restarts (ADR 0054).
        self.root_allowances_lever_gone();
        self.agent_input_all_disconnected();
        self.reconcile_capture_state();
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
        let Some(session_id) = self.active_agent_session_id() else {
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
            session_id,
            workspace: self.workspace_showing_for(&target),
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
        let Some(session_id) = self.active_agent_session_id() else {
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
        for (target, scope, token) in grants {
            let grant = ShareGrant {
                session_id,
                workspace: self.workspace_showing_for(&target),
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
        }
        Ok(())
    }

    /// The workspace a share is pinned to: the one its display shows, which
    /// is an Agent's workspace while the person visits one there, and
    /// otherwise the person's.
    fn workspace_showing_for(&self, target: &ShareTarget) -> u32 {
        match target {
            ShareTarget::Display(name) | ShareTarget::UseDisplay(name) => self
                .outputs
                .iter()
                .find(|output| output.name == *name)
                .map_or(self.workspace, |output| self.workspace_on_output(output.number)),
            _ => self.workspace,
        }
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
                        if matches!(kind, "use_window" | "use_display") {
                            self.agent_input_share_revoked(&thread);
                        }
                    }
                    Some(_) => {
                        let target = self.parse_share_target(Some(kind_val), request.get("target"), false)?;
                        self.shares.once.retain(|(t, k, _), _| !(t == &thread && k == &target));
                        self.shares.allowances.remove(&(thread.clone(), target.clone()));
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
        self.agent_input_rebind_thread(&from, &thread);
        Ok(())
    }

    /// Shell control op `list_shares`.
    pub(crate) fn control_list_shares_reply(&self) -> String {
        let allowances = self.shares.allowances_json();
        let turn_uses = self.shares.turn_uses_json();
        let active_uses = self.agent_input.active_uses_json();
        let active_streams = self.active_streams_json();
        let mut out = format!(r#"{{"reply":"shares","allowances":{allowances}"#);
        if turn_uses != "[]" {
            out.push_str(&format!(r#","turn_uses":{turn_uses}"#));
        }
        if active_uses != "[]" {
            out.push_str(&format!(r#","active_uses":{active_uses}"#));
        }
        if active_streams != "[]" {
            out.push_str(&format!(r#","active_streams":{active_streams}"#));
        }
        if self.agent_input.global_stop {
            out.push_str(r#","stopped":true"#);
        }
        out.push('}');
        out
    }

    /// Revokes all shares, allowances, and Agent input state for `thread`.
    pub(crate) fn revoke_thread_shares_for_thread(&mut self, thread: &str) {
        self.shares.once.retain(|(t, _, _), _| t != thread);
        self.shares.allowances.retain(|(t, _), _| t != thread);
        // The thread ended, or was archived or deleted: its root allowance
        // ends with it, and its ask for one.
        self.end_root_allowance(thread, true);
        self.agent_input_thread_ended(thread);
    }

    /// Renders a capture scene into CPU pixels (for shared-memory capture
    /// buffers), using the GPU backend when available and falling back to the
    /// CPU renderer for non-GPU scenes.
    pub(crate) fn render_capture(&mut self, scene: &crate::scene::Scene) -> Result<crate::image::Image, &'static str> {
        if let Some(mut backend) = self.backend.take() {
            let gpu = backend.capture_scene_gpu(self, scene);
            self.backend = Some(backend);
            if let Some(image) = gpu {
                self.captures.shm_draws += 1;
                self.captures.gpu_readbacks += 1;
                return Ok(image);
            }
        }
        if let Some(gles) = self.dmabufs.gpu_context() {
            let mut renderer = self
                .capture_renderer
                .take()
                .unwrap_or_else(|| crate::render::Renderer::new(gles));
            let rendered = renderer.draw_to_image(self, scene);
            self.capture_renderer = Some(renderer);
            if let Ok(image) = rendered {
                self.captures.shm_draws += 1;
                self.captures.gpu_readbacks += 1;
                return Ok(image);
            }
        }
        if self.scene_has_gpu_content(scene) {
            return Err("GPU capture failed for a hardware-rendered surface");
        }
        self.captures.shm_draws += 1;
        Ok(self.draw_scene(scene))
    }

    /// Draws a capture scene straight into an already-prepared GPU dma-buf
    /// render `target` inside `draw_damage`, with zero CPU pixel readback (ADR 0047).
    pub(crate) fn render_capture_to_dmabuf_target(
        &mut self,
        target: &fulcrum_sys::gles::Target,
        scene: &crate::scene::Scene,
        draw_damage: &[crate::geometry::Rect],
    ) -> Result<(), &'static str> {
        let mut drew = false;
        if let Some(mut backend) = self.backend.take() {
            drew = backend.render_scene_to_target(self, scene, target, draw_damage);
            self.backend = Some(backend);
        }
        if !drew && let Some(gles) = self.dmabufs.gpu_context() {
            let mut renderer = self
                .capture_renderer
                .take()
                .unwrap_or_else(|| crate::render::Renderer::new(gles));
            renderer.draw(self, scene, target, draw_damage);
            self.capture_renderer = Some(renderer);
            drew = true;
        }
        if !drew {
            return Err("no GPU renderer available for dma-buf capture");
        }
        self.captures.dmabuf_draws += 1;
        Ok(())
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

    pub(crate) fn emit_share_take(&mut self, thread: &str, kind: &str, target: Option<&str>) {
        let target_json = target.map_or_else(|| "null".to_string(), quote);
        let fields = format!(
            r#""thread":{},"kind":{},"target":{target_json}"#,
            quote(thread),
            quote(kind)
        );
        self.control_event_with("share_take", &fields);
        self.notify_thread_share_take(thread, kind, target);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn share_once_is_consumed_while_allowance_persists_and_respects_consumer() {
        let mut shares = Shares::default();
        assert!(!shares.authorize(1, "t-1", &ShareTarget::Clipboard, None));

        let grant = ShareGrant {
            session_id: 1,
            workspace: 1,
        };
        shares.once.insert(("t-1".into(), ShareTarget::Clipboard, None), grant);
        // Wrong consumer session cannot consume or authorize another peer's grant.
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
        let mut shares = Shares {
            agent_session: 1,
            ..Default::default()
        };
        let surf_w1: SurfaceId = 10;
        let surf_w2: SurfaceId = 20;
        shares.allowances.insert(
            ("t-1".into(), ShareTarget::UseDisplay("DP-1".into())),
            ShareGrant {
                session_id: 1,
                workspace: 1,
            },
        );
        // Same display + granted workspace 1 is authorized for use and capture.
        assert_eq!(
            shares.authorize_use("t-1", surf_w1, Some(("DP-1", 1))),
            UseAuthorization::Display("DP-1".into())
        );
        assert!(shares.is_capture_authorized_wayland("t-1", &ShareTarget::Window(surf_w1), Some(("DP-1", 1)), 2));
        // Same display on another workspace (workspace 2) is denied for use and window/display capture.
        assert_eq!(
            shares.authorize_use("t-1", surf_w2, Some(("DP-1", 2))),
            UseAuthorization::Denied
        );
        assert!(!shares.is_capture_authorized_wayland("t-1", &ShareTarget::Window(surf_w2), Some(("DP-1", 2)), 2));
        assert!(!shares.is_capture_authorized_wayland("t-1", &ShareTarget::Display("DP-1".into()), None, 2));
        assert!(shares.is_capture_authorized_wayland("t-1", &ShareTarget::Display("DP-1".into()), None, 1));
        // A window off every display (None) is never authorized under use_display.
        assert_eq!(shares.authorize_use("t-1", surf_w1, None), UseAuthorization::Denied);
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
